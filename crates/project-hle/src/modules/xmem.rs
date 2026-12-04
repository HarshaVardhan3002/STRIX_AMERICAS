//! `xmem.dll`: console memory, served from host memory. The GPU side works
//! from CPU addresses (unified memory), so memory types and bandwidth
//! classes change nothing here; what constrains addresses (alignment,
//! 2 MiB pages, address-bit limits) is honoured.
#![allow(non_snake_case)]
// Title code calls these through its import table, passing pointers the real
// API would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::alloc::{Layout, alloc, dealloc};
use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

use windows_sys::Win32::Foundation::{ERROR_COMMITMENT_LIMIT, HANDLE};
use windows_sys::Win32::System::Memory::{
    MEM_ADDRESS_REQUIREMENTS, MEM_COMMIT, MEM_EXTENDED_PARAMETER, MEM_PRESERVE_PLACEHOLDER,
    MEM_RELEASE, MEM_REPLACE_PLACEHOLDER, MEM_RESERVE, MEM_RESERVE_PLACEHOLDER,
    MEMORY_BASIC_INFORMATION, MemExtendedParameterAddressRequirements, PAGE_NOACCESS,
    PAGE_READWRITE, ResetWriteWatch, VirtualAlloc, VirtualAlloc2, VirtualFree, VirtualQueryEx,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::core::BOOL;

use crate::{HleModule, hle_export};

mod bind;
mod sections;
mod used;

const MIB: usize = 1 << 20;

/// Standard memory the title has handed to the system.
static TRANSFERRED: AtomicUsize = AtomicUsize::new(0);

// Console additions to the host's flags.
/// 2 MiB pages; the host reads this bit as large pages, which need a
/// privilege.
const PAGES_2M: u32 = 0x2000_0000;
/// With `PAGES_2M`: 64 KiB pages; the host reads it as AWE memory.
const PAGES_64K_BIT: u32 = 0x40_0000;
const PAGES_64K: u32 = PAGES_2M | PAGES_64K_BIT;
/// The host's protection constants and `PAGE_GUARD`. Above them the console
/// adds GPU access bits (0x800-0x40000). Write-combining and uncached are
/// dropped too: our GPU side reads this memory through the CPU.
const HOST_PROTECTION: u32 = 0x1ff;
/// XMem flags of memory both processors reach: all of ours.
const GRAPHICS: u64 = 3;
/// XMem flag bit of 32-bit graphics memory.
const ADDRESS_32BIT: u64 = 4;
/// The host's write watching (not in windows-sys' memory module).
const MEM_WRITE_WATCH: u32 = 0x20_0000;

/// The addresses XMem `flags` allow, first and last: the low 4 GiB for
/// 32-bit memory; else from 4 GiB (kept for 32-bit requests, which the
/// title's big pools would otherwise crowd out) up to 46 down to 40 bits
/// from the field at bit 12, or 40 bits without one: the console keeps
/// title memory there, and its ray-tracing structures must be (
/// the title's BVH builder refuses one above; the title asks for its GPU heap
/// with no field). Decision 0001.
fn address_range(flags: u64) -> (usize, usize) {
    let space = Some(project_gpu::um::SPACE);
    let bits = match (flags & ADDRESS_32BIT, flags >> 12 & 7) {
        (0, 0) => 40,
        (0, field) => 47 - field,
        _ => return (space.map_or(0, |s| s.0), u32::MAX as usize),
    };
    (
        1 << 32,
        ((1 << bits) - 1).min(space.map_or(usize::MAX, |s| s.1 - 1)),
    )
}

pub(crate) extern "system" fn XMemVirtualAlloc(
    base: *mut c_void,
    size: usize,
    kind: u32,
    flags: u64,
    protect: u32,
) -> *mut c_void {
    let (lowest, highest) = address_range(flags);
    // A reservation of 2 MiB pages may take physical pages later too, a
    // cluster of 32 at a time (`XMemMapPhysicalPages`); it stays a plain
    // reservation until then, since the title may as well commit it.
    let reserved_2m = base.is_null()
        && kind & (PAGES_2M | PAGES_64K_BIT) == PAGES_2M
        && kind & MEM_COMMIT == 0;
    let mut requirements = MEM_ADDRESS_REQUIREMENTS {
        LowestStartingAddress: lowest as *mut c_void,
        HighestEndingAddress: highest as *mut c_void,
        Alignment: if kind & (PAGES_2M | PAGES_64K_BIT) == PAGES_2M {
            2 * MIB
        } else {
            0
        },
    };
    let asked = protect;
    let mut protect = match protect & HOST_PROTECTION {
        0 => PAGE_NOACCESS,
        p => p,
    };
    // A reservation of 64 KiB pages takes physical pages later
    // (`XMemMapPhysicalPages`); on the host only a placeholder can.
    // shortcut: committing part of such a reservation later would fail
    // (the title's 23 calls never do); replace that part of the
    // placeholder then.
    let placeholder = kind & PAGES_64K == PAGES_64K && kind & MEM_COMMIT == 0;
    if placeholder {
        if kind & MEM_REPLACE_PLACEHOLDER != 0 {
            // Part of a placeholder the title split: it stays one.
            return base;
        }
        protect = PAGE_NOACCESS;
    }
    let combined = asked & 0x400 != 0;
    let mut kind = kind & !(PAGES_2M | PAGES_64K_BIT);
    if placeholder {
        kind |= MEM_RESERVE | MEM_RESERVE_PLACEHOLDER;
    }
    let backed = !placeholder
        && base.is_null()
        && kind & MEM_COMMIT != 0
        && kind & MEM_RESERVE_PLACEHOLDER == 0
        && protect == PAGE_READWRITE
        && size >= PAGE
        && size.is_multiple_of(4096);
    let reserved = kind & MEM_RESERVE_PLACEHOLDER != 0;
    let spanned = base.is_null() && (backed || reserved);
    let asked_size = size;
    let size = if spanned {
        size.next_multiple_of(project_gpu::um::CELL)
    } else {
        size
    };
    if spanned {
        requirements.Alignment = project_gpu::um::CELL;
    }
    let mut parameter = MEM_EXTENDED_PARAMETER::default();
    parameter.Anonymous1._bitfield = MemExtendedParameterAddressRequirements as u64;
    parameter.Anonymous2.Pointer = (&raw mut requirements).cast();
    // Address requirements apply to reservations at an address of our choice.
    let constrained = base.is_null();
    if constrained {
        kind |= MEM_RESERVE;
        // The GPU side copies only the pages the title wrote since its last
        // copy (`project_gpu`, decision 0007); placeholders cannot be
        // watched (their physical-page views are copied whole).
        if kind & MEM_RESERVE_PLACEHOLDER == 0 {
            kind |= MEM_WRITE_WATCH;
        }
    }
    let before = if !base.is_null() && kind & MEM_COMMIT != 0 {
        used::committed_in(base as usize, size)
    } else {
        0
    };
    // SAFETY: the title's own arguments, cleaned of console bits; the
    // parameter points at `requirements`, which outlives the call.
    let at = unsafe {
        VirtualAlloc2(
            GetCurrentProcess(),
            base,
            size,
            kind,
            protect,
            if constrained {
                &mut parameter
            } else {
                std::ptr::null_mut()
            },
            constrained.into(),
        )
    };
    if at.is_null() {
        let error = std::io::Error::last_os_error();
        if kind & MEM_COMMIT != 0 {
            commit_refused(size, "virtual memory", error);
        } else {
            tracing::warn!(
                size,
                kind = format_args!("{kind:#x}"),
                flags = format_args!("{flags:#x}"),
                %error,
                "XMemVirtualAlloc refused"
            );
        }
    }
    if base.is_null() {
        tracing::debug!(
            size,
            kind = format_args!("{kind:#x}"),
            flags = format_args!("{flags:#x}"),
            at = format_args!("{at:p}"),
            "XMemVirtualAlloc"
        );
    }
    if !at.is_null() && !placeholder {
        project_gpu::title_memory_allocated(at as usize, size);
    }
    if !at.is_null() && spanned {
        project_gpu::um::span(at as usize, size);
        if reserved {
            project_gpu::um::lazy::reserved(at as usize, size);
        }
    }
    if !at.is_null() && !base.is_null() && kind & MEM_COMMIT != 0 {
        project_gpu::um::lazy::eager(at as usize, size, true);
    }
    if !at.is_null() && backed {
        back(at as usize, asked_size.next_multiple_of(4096), combined);
    }
    if !at.is_null() && base.is_null() && kind & MEM_RESERVE_PLACEHOLDER != 0 {
        PLACEHOLDERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(at as usize, size);
    }
    if !at.is_null() && reserved_2m {
        RESERVED_2M
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(at as usize, (size, false));
    }
    if !at.is_null() && kind & MEM_COMMIT != 0 {
        used::committed(size, before);
    }
    if !at.is_null() && placeholder && combined {
        COMBINED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(at as usize, size);
    }
    let size = asked_size;
    // (The launch title asks for its 32-bit heap with kind 0x42000,
    // without the 64 KiB page bits: not `placeholder` above, though the host
    // makes a placeholder of it all the same.)
    if !at.is_null() && constrained && kind & MEM_COMMIT == 0 && flags & ADDRESS_32BIT != 0 {
        LOW_RESERVATIONS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((at as usize, size));
    }
    note_protection(asked, kind, flags, at as usize, size);
    at
}

static BACKED: Mutex<BTreeMap<usize, (usize, u32)>> = Mutex::new(BTreeMap::new());

/// The title's placeholder reservations (for physical pages): base and
/// bytes. In the sections model their pages become placeholders of their
/// own, which are joined again when the title releases the reservation.
static PLACEHOLDERS: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

/// The title's reservations of 2 MiB pages without commitment: base, bytes,
/// and whether physical pages were mapped there (it is a placeholder
/// reservation since, in `PLACEHOLDERS` too).
static RESERVED_2M: Mutex<BTreeMap<usize, (usize, bool)>> = Mutex::new(BTreeMap::new());

/// The 2 MiB reservation at `at`, made ready for physical pages: on the
/// first mapping there, the plain reservation (nothing in it committed) is
/// released and made again a placeholder at the same address, as those
/// for 64 KiB pages are from the start. `None`: not such a reservation;
/// `Some(false)`: it cannot take physical pages here.
fn mappable_2m(at: usize) -> Option<bool> {
    let mut reserved = RESERVED_2M.lock().unwrap_or_else(|e| e.into_inner());
    let (&base, entry) = reserved
        .range_mut(..=at)
        .next_back()
        .filter(|(base, (len, _))| at - **base < *len)?;
    if entry.1 {
        return Some(true);
    }
    let len = entry.0;
    if project_gpu::um::active() {
        // shortcut: the unified model's placeholders are spans of the
        // card's address space, made at reservation; not done afterwards.
        tracing::warn!(
            at = format_args!("{at:#x}"),
            "XMemMapPhysicalPages into a reservation of 2 MiB pages: not yet in the unified model"
        );
        return Some(false);
    }
    // SAFETY: plain data filled in by the query of our own process.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    unsafe {
        VirtualQueryEx(
            GetCurrentProcess(),
            base as *const c_void,
            &mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if info.State != MEM_RESERVE || info.RegionSize < len {
        tracing::warn!(
            at = format_args!("{base:#x}"),
            "XMemMapPhysicalPages: the title committed part of its 2 MiB reservation; physical pages cannot go there"
        );
        return Some(false);
    }
    project_gpu::title_memory_freed(base, len);
    // SAFETY: the title's reservation, of which nothing is committed or in
    // use; made again at once at the same address.
    let again = unsafe {
        VirtualFree(base as *mut c_void, 0, MEM_RELEASE);
        VirtualAlloc2(
            GetCurrentProcess(),
            base as *mut c_void,
            len,
            MEM_RESERVE | MEM_RESERVE_PLACEHOLDER,
            PAGE_NOACCESS,
            std::ptr::null_mut(),
            0,
        )
    };
    if again as usize != base {
        tracing::error!(
            at = format_args!("{base:#x}"),
            error = %std::io::Error::last_os_error(),
            "XMemMapPhysicalPages: the 2 MiB reservation could not be made a placeholder; the title has lost it"
        );
        reserved.remove(&base);
        return Some(false);
    }
    entry.1 = true;
    PLACEHOLDERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(base, len);
    tracing::info!(
        at = format_args!("{base:#x}"),
        mb = len >> 20,
        "physical pages in a reservation of 2 MiB pages"
    );
    Some(true)
}

/// Each 2 MiB cluster's first page, as the title names them for a
/// reservation of 2 MiB pages, as its 32 pages.
fn clusters(first_pages: &[usize]) -> Vec<usize> {
    first_pages
        .iter()
        .flat_map(|&p| (0..CLUSTER).map(move |k| p + k * FRAMES))
        .collect()
}

/// 64 KiB pages in a 2 MiB page.
const CLUSTER: usize = 2 * MIB / PAGE;

/// The title's reservations for physical pages that it asked for as
/// write-combined: base and bytes.
static COMBINED: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());

fn combined_at(at: usize) -> bool {
    COMBINED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .range(..=at)
        .next_back()
        .is_some_and(|(&base, &size)| at - base < size)
}

fn back(at: usize, size: usize, combined: bool) {
    // Sections model: the memory stays the plain committed memory it is,
    // write-watched for the GPU side's copies.
    if !project_gpu::um::active() {
        return;
    }
    let Some((id, _)) = project_gpu::um::pool(size as u64, combined, combined) else {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            size,
            "unified memory: no pool for committed graphics memory; copies there as before"
        );
        project_gpu::um::refuse();
        return;
    };
    if !project_gpu::um::alias(id, 0, size, at) {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            size,
            "unified memory: committed graphics memory not shown by the driver; copies there as before"
        );
        project_gpu::um::pool_gone(id);
        project_gpu::um::refuse();
        return;
    }
    unsafe { ResetWriteWatch(at as *const c_void, size) };
    BACKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(at, (size, id));
}

fn unback(at: usize) {
    let Some((size, id)) = BACKED.lock().unwrap_or_else(|e| e.into_inner()).remove(&at) else {
        return;
    };
    project_gpu::um::unalias(at, size);
    project_gpu::um::pool_gone(id);
}

/// What the title asks its memory to be (the console's protection, with the
/// bits that say how each processor reaches it: 0x200 uncached, 0x400
/// write-combined, 0x800 and on the GPU's): said for the 1st, 2nd, 4th.. time of
/// each, with how much so far. (For placing it: memory the CPU reaches
/// uncached or write-combined is memory it does not read.)
fn note_protection(protect: u32, kind: u32, flags: u64, at: usize, size: usize) {
    type Seen = std::collections::HashMap<(u32, u32, u64), (u64, usize)>;
    static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
    let (n, bytes) = {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let e = seen
            .get_or_insert_with(Default::default)
            .entry((protect, kind, flags))
            .or_default();
        *e = (e.0 + 1, e.1 + size);
        *e
    };
    if n.is_power_of_two() {
        tracing::info!(
            "title memory asked for as protection {protect:#x}, kind {kind:#x}, flags {flags:#x}: {n} times, {} MB, last {at:#x}+{size:#x}",
            bytes >> 20
        );
    }
}

/// `MEMORY_BASIC_INFORMATION` (the console's first 0x30 bytes are the
/// same), then the XMem flags and tag.
#[repr(C)]
pub(crate) struct BasicInformation {
    host: MEMORY_BASIC_INFORMATION,
    flags: u64,
    tag_code: u32,
    tag: [u8; 4],
}

// shortcut: every committed page reports graphics memory and no tag, since
// all of it is GPU-reachable here (the title's BVH builder, the
// only caller, wants graphics memory); remember the flags of
// `XMemVirtualAlloc` regions if a title tells CPU-only memory apart.
pub(crate) extern "system" fn XMemVirtualQuery(
    process: HANDLE,
    address: *const c_void,
    out: *mut BasicInformation,
) -> BOOL {
    let size = size_of::<MEMORY_BASIC_INFORMATION>();
    // SAFETY: the title passes room for the whole structure; the host
    // fails on a null one.
    unsafe {
        if VirtualQueryEx(process, address, out.cast(), size) == 0 {
            return 0;
        }
        let info = &mut *out;
        let page = address as usize & !(PAGE - 1);
        if info.host.State != MEM_COMMIT
            && process == GetCurrentProcess()
            && project_gpu::um::lazy::state(page) == project_gpu::um::lazy::Kind::Pending
        {
            const MEM_PRIVATE: u32 = 0x2_0000;
            info.host.BaseAddress = page as *mut c_void;
            info.host.RegionSize = project_gpu::um::lazy::bound_run(page, 1 << 30).max(PAGE);
            info.host.State = MEM_COMMIT;
            info.host.Protect = PAGE_READWRITE;
            info.host.Type = MEM_PRIVATE;
        }
        info.flags = if info.host.State == MEM_COMMIT {
            GRAPHICS
        } else {
            0
        };
        info.tag_code = 0;
        info.tag = [0; 4];
    }
    1
}

// `XMemAlloc` attributes: alignment as log2 (5 bits at 24, 4 bytes and up
// from 2), then the memory type, then bit 33: a 32-bit address.
const ALIGNMENT_SHIFT: u64 = 24;
const ALLOC_32BIT: u64 = 1 << 33;
/// Our block header: the block's size and alignment, just below the
/// pointer handed out.
const HEADER: usize = 2 * size_of::<usize>();

fn layout(size: usize, attributes: u64) -> Option<Layout> {
    // An alignment of at least 16 leaves room for the header.
    let align = 1usize << (attributes >> ALIGNMENT_SHIFT & 0x1f).max(4);
    Layout::from_size_align(size.checked_add(align)?, align).ok()
}

type AllocRoutine = extern "system" fn(usize, u64) -> *mut c_void;
type FreeRoutine = extern "system" fn(*mut c_void, u64);

/// The allocation and free routines the title's exe exports as
/// `__XMemAllocationHooks__` (the title does): `XMemAlloc` and
/// `XMemFree` call them, for the title's own calls and its middleware's;
/// the `…Default` exports do not.
fn hooks() -> [usize; 2] {
    static AT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let at = match AT.get() {
        Some(&at) => at,
        // Looked up once the title is mapped, which is before it runs.
        None => match crate::runtime::main_image() {
            Some(base) => *AT.get_or_init(|| {
                use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
                // SAFETY: a mapped image and a NUL-terminated name.
                let at = unsafe {
                    GetProcAddress(base as _, c"__XMemAllocationHooks__".as_ptr().cast())
                }
                .map_or(0, |f| f as usize);
                tracing::info!(found = at != 0, "xmem allocation hooks");
                at
            }),
            None => 0,
        },
    };
    if at == 0 {
        return [0; 2];
    }
    // SAFETY: the export is two routine pointers.
    unsafe { (at as *const [usize; 2]).read() }
}

/// The title's general allocator, for middleware too: its hook if it has
/// one, else [`XMemAllocDefault`].
pub(crate) extern "system" fn XMemAlloc(size: usize, attributes: u64) -> *mut c_void {
    match hooks()[0] {
        0 => XMemAllocDefault(size, attributes),
        hook => {
            // SAFETY: the title's own routine of this type.
            let alloc: AllocRoutine = unsafe { std::mem::transmute(hook) };
            alloc(size, attributes)
        }
    }
}

/// See [`XMemAlloc`].
pub(crate) extern "system" fn XMemFree(address: *mut c_void, attributes: u64) {
    match hooks()[1] {
        0 => XMemFreeDefault(address, attributes),
        hook => {
            // SAFETY: the title's own routine of this type.
            let free: FreeRoutine = unsafe { std::mem::transmute(hook) };
            free(address, attributes)
        }
    }
}

/// The system allocator behind [`XMemAlloc`].
pub(crate) extern "system" fn XMemAllocDefault(size: usize, attributes: u64) -> *mut c_void {
    if attributes & ALLOC_32BIT == 0 && size >= PAGE {
        let align = 1usize << (attributes >> ALIGNMENT_SHIFT & 0x1f).max(4);
        if align <= project_gpu::um::CELL
            && let Some(total) = size.checked_add(align)
        {
            let block = allocate_unified(total);
            if !block.is_null() {
                unsafe {
                    let user = block.cast::<u8>().add(align);
                    user.sub(HEADER)
                        .cast::<[usize; 2]>()
                        .write([UNIFIED_BLOCK, align]);
                    return user.cast();
                }
            }
        }
    }
    if attributes & ALLOC_32BIT != 0 {
        return XMemVirtualAlloc(
            std::ptr::null_mut(),
            size,
            MEM_RESERVE | MEM_COMMIT,
            GRAPHICS | ADDRESS_32BIT,
            PAGE_READWRITE,
        );
    }
    let Some(layout) = layout(size, attributes) else {
        return std::ptr::null_mut();
    };
    // shortcut: the host heap's addresses lie above 2^40, unlike the
    // console's; nothing seen builds ray-tracing structures in this memory
    // (the title uses its GPU heap). Sub-allocate from a
    // reservation below 2^40 if one does.
    // SAFETY: the layout has a non-zero size.
    let block = unsafe { alloc(layout) };
    if block.is_null() {
        tracing::warn!(size, "XMemAllocDefault: the host heap is out of memory");
        return block.cast();
    }
    used::block(layout.size() as isize);
    // SAFETY: the block holds the alignment (at least the header) and then
    // `size` bytes.
    unsafe {
        let user = block.add(layout.align());
        user.sub(HEADER)
            .cast::<[usize; 2]>()
            .write([layout.size(), layout.align()]);
        user.cast()
    }
}

/// Frees what [`XMemAllocDefault`] returned, given the same attributes.
pub(crate) extern "system" fn XMemFreeDefault(address: *mut c_void, attributes: u64) {
    if address.is_null() {
        return;
    }
    // SAFETY: the address came from `XMemAlloc` with these attributes: a
    // whole reservation, or a header-prefixed block.
    unsafe {
        if attributes & ALLOC_32BIT != 0 {
            used::freeing(address as usize, 0, MEM_RELEASE);
            VirtualFree(address, 0, MEM_RELEASE);
            return;
        }
        let user = address.cast::<u8>();
        let [size, align] = user.sub(HEADER).cast::<[usize; 2]>().read();
        if size == UNIFIED_BLOCK {
            let block = user.sub(align);
            project_gpu::title_memory_freed(block as usize, 0);
            unback(block as usize);
            project_gpu::um::span_gone(block as usize);
            used::freeing(block as usize, 0, MEM_RELEASE);
            VirtualFree(block.cast(), 0, MEM_RELEASE);
            return;
        }
        used::block(-(size as isize));
        dealloc(
            user.sub(align),
            Layout::from_size_align_unchecked(size, align),
        );
    }
}

/// A retail console has no tools memory.
pub(crate) extern "system" fn XMemIsToolsMemAvailable() -> BOOL {
    0
}

// Physical pages: on the console, 64 KiB frames a title maps into its own
// reservations, at more than one address if it likes. Here each allocation
// is a pagefile-backed section, its pages are 64 KiB slices of it, and a
// mapping is a view of consecutive slices in place of a host placeholder.

const PAGE: usize = 64 << 10;

const UNIFIED_HANDLE: usize = 0x7556_0000_0000;

const UNIFIED_BLOCK: usize = usize::MAX;

struct Section {
    handle: HANDLE,
    /// The unified model's pool; unused in the sections model.
    um: u32,
    /// A section of the host's (the sections model), not a pool of the
    /// card driver's.
    native: bool,
    pages: usize,
    home: Mutex<Home>,
}

/// Where a section's pool lies: it may still move to the card until its
/// pages are first mapped or written, since nothing holds an address of it
/// before that.
struct Home {
    /// The driver's view of the whole pool.
    window: usize,
    settled: bool,
}

impl Section {
    /// Where bytes of `n` pages from page `index` on can be written,
    /// whether or not the pages are mapped anywhere.
    fn window(&self, index: usize, n: usize) -> Option<usize> {
        let mut home = self.home.lock().unwrap_or_else(|e| e.into_inner());
        home.settled = true;
        (index + n <= self.pages && home.window != 0).then(|| home.window + index * PAGE)
    }

    /// Called before pages of the section are first mapped, at `at`: memory
    /// the title maps write-combined is the card's own, as its committed
    /// write-combined memory is (`back`).
    fn settle(&self, at: usize) {
        let mut home = self.home.lock().unwrap_or_else(|e| e.into_inner());
        if std::mem::replace(&mut home.settled, true) || self.native || !combined_at(at) {
            return;
        }
        if let Some(window) = project_gpu::um::pool_to_card(self.um) {
            home.window = window;
            project_gpu::um::lazy::warm_pool(self.um);
        }
    }
}

// SAFETY: a section handle may be used from any thread.
unsafe impl Send for Section {}
// SAFETY: as above.
unsafe impl Sync for Section {}

impl Drop for Section {
    fn drop(&mut self) {
        project_gpu::title_memory_section_gone(self.handle as usize);
        if self.native {
            let view = self.home.get_mut().unwrap_or_else(|e| e.into_inner()).window;
            sections::close(self.handle, view);
            project_gpu::title_memory_section_bytes((self.pages * PAGE) as u64, false);
            used::physical(-((self.pages * PAGE) as isize));
        } else {
            project_gpu::um::pool_gone(self.um);
        }
    }
}

/// Where a page lives, or what a view starts with: a section and a page
/// index in it.
#[derive(Clone)]
struct Slice {
    section: Arc<Section>,
    index: usize,
}

#[derive(Default)]
struct Physical {
    /// What each mapped 64 KiB page of title memory shows, by its address:
    /// what keeps its section alive while it is mapped.
    views: HashMap<usize, Slice>,
}

/// The title's pages by number.
struct Pages {
    next_page: usize,
    pages: HashMap<usize, Slice>,
}

impl Slice {
    /// The addresses the title sees this page at.
    fn shown(&self) -> Vec<usize> {
        project_gpu::page_shown_at(self.section.handle as usize, (self.index * PAGE) as u64)
    }
}

/// The views, changed by the title's mapping calls; held for as long as
/// those take (the host maps, commits and unmaps under it).
static PHYSICAL: LazyLock<Mutex<Physical>> = LazyLock::new(Default::default);

fn physical() -> MutexGuard<'static, Physical> {
    PHYSICAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's pages. Apart from the views: DirectStorage looks pages up at
/// every request, from 24 workers, and used to wait there for the title's
/// mapping calls (12,000 waits of 1 to 170 ms in a load of 90 s). Written
/// only where the title allocates or frees pages. Taken after [`PHYSICAL`]
/// where both are.
static PAGES: LazyLock<RwLock<Pages>> = LazyLock::new(|| {
    RwLock::new(Pages {
        // Page numbers are opaque to titles; 0 stays unused.
        next_page: 0x10_0000,
        pages: HashMap::new(),
    })
});

fn page_table() -> RwLockReadGuard<'static, Pages> {
    PAGES.read().unwrap_or_else(|e| e.into_inner())
}

fn page_table_mut() -> RwLockWriteGuard<'static, Pages> {
    PAGES.write().unwrap_or_else(|e| e.into_inner())
}

/// `count` is in and out (pages wanted, pages given); all or nothing here.
pub(crate) extern "system" fn XMemAllocatePhysicalPages(
    flags: u64,
    count: *mut usize,
    pages: *mut usize,
) -> BOOL {
    if count.is_null() || pages.is_null() {
        return 0;
    }
    // SAFETY: checked non-null.
    let n = unsafe { *count };
    let Some(size) = n.checked_mul(PAGE).filter(|&s| s > 0) else {
        return 0;
    };
    let native = !project_gpu::um::active();
    let (handle, id, window) = if native {
        match sections::open(size) {
            Ok((handle, window)) => (handle, u32::MAX, window),
            Err(error) => {
                commit_refused(size, "physical pages", error);
                // SAFETY: checked non-null.
                unsafe { count.write(0) };
                return 0;
            }
        }
    } else {
        let Some((id, window)) = project_gpu::um::pool(size as u64, false, true) else {
            project_gpu::um::refuse();
            tracing::warn!(
                mb = size >> 20,
                flags = format_args!("{flags:#x}"),
                "XMemAllocatePhysicalPages: the card driver could not back the pages"
            );
            // SAFETY: checked non-null.
            unsafe { count.write(0) };
            return 0;
        };
        ((UNIFIED_HANDLE | id as usize) as HANDLE, id, window)
    };
    tracing::info!(
        mb = size >> 20,
        flags = format_args!("{flags:#x}"),
        native,
        "XMemAllocatePhysicalPages"
    );
    project_gpu::title_memory_section(handle as usize);
    if native {
        project_gpu::title_memory_section_bytes(size as u64, true);
        used::physical(size as isize);
    } else {
        project_gpu::um::lazy::warm_pool(id);
    }
    let section = Arc::new(Section {
        handle,
        um: id,
        native,
        pages: n,
        home: Mutex::new(Home {
            window,
            settled: false,
        }),
    });
    let mut table = page_table_mut();
    let first = table.next_page;
    table.next_page += n * FRAMES;
    for index in 0..n {
        let slice = Slice {
            section: section.clone(),
            index,
        };
        table.pages.insert(first + index * FRAMES, slice);
    }
    // Title memory is touched without our locks: a fault there may wait for
    // a mapping call, which takes them.
    drop(table);
    for index in 0..n {
        // SAFETY: the title passes room for `n` page numbers.
        unsafe { pages.add(index).write(first + index * FRAMES) };
    }
    1
}

/// Page numbers count 4 KiB frames, so a 64 KiB page's is a multiple of
/// 16: the title keeps them as 21-bit `number >> 4` and rebuilds
/// them with `<< 4` (128 GiB of pages at most).
const FRAMES: usize = PAGE >> 12;

/// Pages still mapped stay readable through their views until unmapped.
pub(crate) extern "system" fn XMemFreePhysicalPages(n: usize, pages: *const usize) -> BOOL {
    if pages.is_null() {
        return 0;
    }
    // SAFETY: the title passes `n` page numbers.
    let numbers = unsafe { std::slice::from_raw_parts(pages, n) }.to_vec();
    let mut table = page_table_mut();
    // Dropped without the lock: the last page of a section unmaps its window.
    let gone: Vec<Slice> = numbers
        .iter()
        .filter_map(|number| table.pages.remove(number))
        .collect();
    drop(table);
    // TRUE only if every page was freed (XMemFreePhysicalPages in the
    // published documentation): a number not allocated, or freed twice,
    // makes it FALSE; the others are freed all the same.
    let all = gone.len() == n;
    if !all {
        tracing::warn!(
            asked = n,
            freed = gone.len(),
            "XMemFreePhysicalPages: some page numbers were not allocated"
        );
    }
    drop(gone);
    all.into()
}

/// A view of our own on consecutive slices of one section, committed and
/// writable, unmapped when dropped.
/// The pages behind bytes `[offset, offset + len)` of `pages` (64 KiB
/// each), as runs of consecutive slices of one section: each run's first
/// slice and its length in pages. One look at the page table. `None`
/// if a page is unknown or `pages` ends early.
fn runs(pages: &[usize], offset: usize, len: usize) -> Option<Vec<(Slice, usize)>> {
    let end = offset.checked_add(len)?;
    let pages = pages.get(offset / PAGE..end.div_ceil(PAGE))?;
    let table = page_table();
    let mut runs: Vec<(Slice, usize)> = Vec::new();
    for page in pages {
        let Some(slice) = table.pages.get(page) else {
            tracing::warn!(
                page,
                offset,
                len,
                "a physical page the title does not own (any more)"
            );
            return None;
        };
        match runs.last_mut() {
            Some((first, n))
                if Arc::ptr_eq(&first.section, &slice.section)
                    && slice.index == first.index + *n =>
            {
                *n += 1;
            }
            _ => runs.push((slice.clone(), 1)),
        }
    }
    Some(runs)
}

/// Whether the title owns every page under bytes `[offset, offset + len)`.
pub(crate) fn pages_known(pages: &[usize], offset: usize, len: usize) -> bool {
    let table = page_table();
    pages
        .get(offset / PAGE..(offset + len).div_ceil(PAGE))
        .is_some_and(|pages| pages.iter().all(|page| table.pages.contains_key(page)))
}

/// Where the title sees the pages under bytes `[offset, offset + len)` now,
/// in order (for the streaming trace: whether that changed while a request
/// wrote them).
pub(crate) fn pages_shown(pages: &[usize], offset: usize, len: usize) -> Vec<(usize, usize)> {
    let numbers = pages
        .get(offset / PAGE..(offset + len).div_ceil(PAGE))
        .unwrap_or_default();
    let slices: Vec<Slice> = {
        let table = page_table();
        numbers
            .iter()
            .filter_map(|n| table.pages.get(n))
            .cloned()
            .collect()
    };
    let mut at: Vec<(usize, usize)> = slices
        .iter()
        .flat_map(|slice| slice.shown())
        .map(|at| (at, PAGE))
        .collect();
    at.sort_unstable();
    at
}

/// Copies `data` into physical pages, from `offset` bytes into the first,
/// whether or not they are mapped anywhere (DirectStorage destinations).
/// False if a page is unknown.
pub(crate) fn write_physical(pages: &[usize], offset: usize, data: &[u8]) -> bool {
    let Some(runs) = runs(pages, offset, data.len()) else {
        return false;
    };
    let (mut within, mut done) = (offset % PAGE, 0);
    for (slice, n) in &runs {
        let k = (n * PAGE - within).min(data.len() - done);
        let Some(at) = slice.section.window(slice.index, *n) else {
            return false;
        };
        // SAFETY: bytes of the pool's view, which `runs` holds; the title's
        // other uses of them race as on the console.
        unsafe {
            std::ptr::copy_nonoverlapping(data[done..].as_ptr(), (at + within) as *mut u8, k)
        };
        (within, done) = (0, done + k);
    }
    true
}

/// Bytes `[offset, offset + len)` of physical pages, writable in place
/// until dropped: DirectStorage decodes into it instead of a buffer it
/// would then copy.
pub(crate) struct PageWindow {
    at: usize,
    #[expect(dead_code, reason = "held for the view")]
    section: Arc<Section>,
    len: usize,
}

impl PageWindow {
    pub(crate) fn on_card(&self) -> bool {
        project_gpu::um::window_on_card(self.at, self.len)
    }

    pub(crate) fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: bytes of the pool's view, which the section holds, ours
        // alone as far as the runtime goes (other views alias them, as the
        // console's do).
        unsafe { std::slice::from_raw_parts_mut(self.at as *mut u8, self.len) }
    }
}

/// A window on bytes `[offset, offset + len)` of `pages` when they are
/// consecutive pages of one allocation (how titles usually hand them out);
/// `None` otherwise (pages of several allocations, out of order, or
/// unknown), which `write_physical` then handles or reports.
pub(crate) fn page_window(pages: &[usize], offset: usize, len: usize) -> Option<PageWindow> {
    let runs = runs(pages, offset, len)?;
    let [(slice, n)] = runs.as_slice() else {
        return None;
    };
    Some(PageWindow {
        at: slice.section.window(slice.index, *n)? + offset % PAGE,
        section: slice.section.clone(),
        len,
    })
}

/// The title addresses that show bytes `[offset, offset + len)` of `pages`
/// now, byte for byte, as runs (address, bytes) in address order: a write
/// to the pages through a view of our own ([`page_window`],
/// [`write_physical`]) lands there too, and nothing that watches those
/// addresses sees it. Empty if no view shows them. Byte for byte, not by
/// whole pages: the title packs several small textures into one page and
/// fills each with a request of its own.
pub(crate) fn shown_at(pages: &[usize], offset: usize, len: usize) -> Vec<(usize, usize)> {
    let Some(end) = offset.checked_add(len) else {
        return Vec::new();
    };
    let first = offset / PAGE;
    let Some(touched) = pages.get(first..end.div_ceil(PAGE)) else {
        return Vec::new();
    };
    let slices: Vec<Option<Slice>> = {
        let table = page_table();
        touched
            .iter()
            .map(|page| table.pages.get(page).cloned())
            .collect()
    };
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    for (i, slice) in slices.iter().enumerate() {
        let Some(slice) = slice else { continue };
        // The bytes of this page that the write covers.
        let lo = if i == 0 { offset % PAGE } else { 0 };
        let hi = (end - (first + i) * PAGE).min(PAGE);
        pieces.extend(slice.shown().into_iter().map(|at| (at + lo, hi - lo)));
    }
    pieces.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (at, bytes) in pieces {
        match runs.last_mut() {
            Some((start, n)) if *start + *n == at => *n += bytes,
            _ => runs.push((at, bytes)),
        }
    }
    runs
}

/// DirectStorage has put bytes `[offset, offset + len)` of `pages` into memory,
/// through a view of our own: the GPU side is told where the title sees them,
/// so that what it copied there before they arrived (a texture uploaded when
/// its view was written holds whatever the pages held then) is copied again.
/// Call when the bytes are there.
pub(crate) fn pages_written(pages: &[usize], offset: usize, len: usize) {
    if len == 0 {
        return;
    }
    for (at, bytes) in shown_at(pages, offset, len) {
        project_gpu::stream_completed(at, bytes);
    }
}

/// What the title's mapping calls cost since the last asking, for the
/// streaming log, counted only while that log is on: calls, pages,
/// milliseconds in all, the longest one's and waiting for the lock; the same
/// of the GPU's page-mapping copies ([`plan_aliases`]; calls and
/// milliseconds).
static MAPPING: [std::sync::atomic::AtomicU64; 7] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 7];

pub(crate) fn map_costs() -> Option<String> {
    let n: [u64; 7] = std::array::from_fn(|i| MAPPING[i].swap(0, Ordering::Relaxed));
    let time = |i: usize| matches!(i, 2 | 3 | 4 | 6);
    (n[0] + n[5] > 0).then(|| {
        let all: Vec<String> = n
            .iter()
            .enumerate()
            .map(|(i, &n)| if time(i) { n / 1_000_000 } else { n })
            .map(|n| n.to_string())
            .collect();
        all.join("\t")
    })
}

/// Counts a mapping call when dropped.
struct Costed {
    started: std::time::Instant,
    /// `None`: a copy of mappings.
    pages: Option<usize>,
    waited: u64,
}

impl Costed {
    fn begin(pages: Option<usize>) -> Option<Costed> {
        super::dstorage::stream_log::on().then(|| Costed {
            started: std::time::Instant::now(),
            pages,
            waited: 0,
        })
    }
}

impl Drop for Costed {
    fn drop(&mut self) {
        let ns = self.started.elapsed().as_nanos() as u64;
        let Some(pages) = self.pages else {
            MAPPING[5].fetch_add(1, Ordering::Relaxed);
            MAPPING[6].fetch_add(ns, Ordering::Relaxed);
            return;
        };
        for (i, n) in [1, pages as u64, ns].into_iter().enumerate() {
            MAPPING[i].fetch_add(n, Ordering::Relaxed);
        }
        MAPPING[3].fetch_max(ns, Ordering::Relaxed);
        MAPPING[4].fetch_add(self.waited, Ordering::Relaxed);
    }
}

/// The title's streaming thread runs below normal priority, as do sixteen
/// workers of ours when pipelines are made; on the console nothing else wants
/// its core. Called where that thread maps and submits: lifts a thread that is
/// below normal to above it.
pub(crate) fn lift_thread() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    // SAFETY: plain calls on this thread.
    unsafe {
        let thread = GetCurrentThread();
        if matches!(GetThreadPriority(thread), -2..0) {
            SetThreadPriority(thread, THREAD_PRIORITY_ABOVE_NORMAL);
        }
    }
}

/// The title's reservations of 64 KiB pages for 32-bit graphics memory:
/// base and bytes (one, of 185 MB, in the launch title).
static LOW_RESERVATIONS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Maps `n` pages at `address`, in place of what is mapped there; null
/// `pages` unmaps. Returns `address`, or null if a page or the host fails.
pub(crate) extern "system" fn XMemMapPhysicalPages(
    address: *mut c_void,
    n: usize,
    pages: *const usize,
) -> *mut c_void {
    let base = address as usize;
    // Read before any lock is taken: a fault in title memory may wait for
    // the mapping call that holds them.
    // SAFETY: the title passes `n` page numbers, or null.
    let pages =
        (!pages.is_null()).then(|| unsafe { std::slice::from_raw_parts(pages, n) }.to_vec());
    let mut costed = Costed::begin(Some(n));
    let _called = project_gpu::timeline::span("the title's XMemMapPhysicalPages");
    let mut physical = physical();
    if let Some(costed) = &mut costed {
        costed.waited = costed.started.elapsed().as_nanos() as u64;
    }
    let _changing = project_gpu::title_memory_remapping();
    if base % PAGE != 0 || n == 0 {
        tracing::warn!(
            address = format_args!("{base:#x}"),
            n,
            "XMemMapPhysicalPages: not whole pages"
        );
        return std::ptr::null_mut();
    }
    // Into a reservation of 2 MiB pages, `n` counts 2 MiB pages and each
    // number is the first of a cluster of 32.
    let (n, pages) = match mappable_2m(base) {
        None => (n, pages),
        Some(false) => return std::ptr::null_mut(),
        Some(true) if !base.is_multiple_of(2 * MIB) => {
            tracing::warn!(
                address = format_args!("{base:#x}"),
                "XMemMapPhysicalPages: not a whole 2 MiB page"
            );
            return std::ptr::null_mut();
        }
        Some(true) => (n * CLUSTER, pages.map(|p| clusters(&p))),
    };
    let ops = match &pages {
        Some(numbers) => {
            let table = page_table();
            let ops = numbers
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    table
                        .pages
                        .get(p)
                        .cloned()
                        .map(|s| Op::new(base + i * PAGE, Some(s)))
                })
                .collect::<Option<Vec<_>>>();
            let Some(ops) = ops else {
                tracing::warn!("XMemMapPhysicalPages: unknown page");
                return std::ptr::null_mut();
            };
            ops
        }
        None => (0..n).map(|i| Op::new(base + i * PAGE, None)).collect(),
    };
    if bind::apply(&mut physical, ops) {
        address
    } else {
        std::ptr::null_mut()
    }
}

/// One page at each address; null `pages`, or a page number 0, unmaps
/// (the title passes 0 for addresses to clear).
pub(crate) extern "system" fn XMemMapPhysicalPagesScatter(
    addresses: *const *mut c_void,
    n: usize,
    pages: *const usize,
) -> BOOL {
    if addresses.is_null() {
        return 0;
    }
    lift_thread();
    if n > 1 {
        let wanted: Vec<(usize, usize)> = (0..n)
            .map(|i| unsafe {
                (
                    *addresses.add(i) as usize,
                    if pages.is_null() { 0 } else { *pages.add(i) },
                )
            })
            .collect();
        if wanted.iter().all(|(at, _)| at % PAGE == 0) {
            let mut i = 0;
            while i < n {
                let (base, page) = wanted[i];
                let mut j = i + 1;
                while j < n
                    && j - i < GROUP
                    && wanted[j].0 == base + (j - i) * PAGE
                    && (wanted[j].1 == 0) == (page == 0)
                {
                    j += 1;
                }
                let numbers =
                    (page != 0).then(|| wanted[i..j].iter().map(|v| v.1).collect::<Vec<_>>());
                if XMemMapPhysicalPages(
                    base as *mut _,
                    j - i,
                    numbers.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                )
                .is_null()
                {
                    return 0;
                }
                i = j;
            }
            return 1;
        }
    }
    for i in 0..n {
        // SAFETY: the title passes `n` addresses and, unless null, `n` pages.
        let (address, page) = unsafe {
            (
                *addresses.add(i),
                if pages.is_null() || *pages.add(i) == 0 {
                    std::ptr::null()
                } else {
                    pages.add(i)
                },
            )
        };
        if XMemMapPhysicalPages(address, 1, page).is_null() {
            return 0;
        }
    }
    1
}

/// The GPU's page-mapping copies (`project_gpu`, queue
/// `CopyPageMappingsBatchX`): the title maps pages into a pool view, then
/// has the GPU map them into its tiled heap. Each range `(to, from, len)`
/// shows at `to` the physical pages shown at `from` (`from` 0 unmaps).
/// Looked up now, done when what returns is called; false if a source page
/// is not mapped physical memory.
pub(crate) fn plan_aliases(ranges: &[(u64, u64, u64)]) -> Box<dyn FnOnce() -> bool + Send> {
    let pages: Vec<(usize, Option<usize>)> = ranges
        .iter()
        .flat_map(|&(to, from, len)| {
            (0..len as usize)
                .step_by(PAGE)
                .map(move |k| (to as usize + k, (from != 0).then_some(from as usize + k)))
        })
        .collect();
    if pages
        .iter()
        .any(|p| p.0 % PAGE != 0 || p.1.is_some_and(|from| from % PAGE != 0))
    {
        tracing::warn!("a page-mapping copy of not whole pages");
        return Box::new(|| false);
    }
    let mut found = true;
    let planned: Vec<(usize, Option<Slice>)> = {
        let physical = physical();
        let mut given: HashMap<usize, Option<Slice>> = HashMap::new();
        pages
            .iter()
            .map(|&(to, from)| {
                let slice = from.and_then(|from| match given.get(&from) {
                    Some(slice) => slice.clone(),
                    None => physical.views.get(&from).cloned(),
                });
                found &= from.is_none() || slice.is_some();
                given.insert(to, slice.clone());
                (to, slice)
            })
            .collect()
    };
    Box::new(move || {
        let _costed = Costed::begin(None);
        lift_thread();
        let mut ok = found;
        let mut at = 0;
        while at < planned.len() {
            let mut physical = physical();
            let mut ops: Vec<Op> = Vec::new();
            let mut touched = std::collections::HashSet::new();
            for (to, slice) in &planned[at..] {
                if ops.len() == GROUP || !touched.insert(*to) {
                    break;
                }
                ops.push(Op::new(*to, slice.clone()));
                at += 1;
            }
            let _changing = project_gpu::title_memory_remapping();
            ok &= bind::apply(&mut physical, ops);
        }
        ok
    })
}

/// Pages changed under the locks at once.
const GROUP: usize = 64;

/// A page of address space to unmap and, with a slice, map anew.
struct Op {
    at: usize,
    slice: Option<Slice>,
}

impl Op {
    fn new(at: usize, slice: Option<Slice>) -> Op {
        Op { at, slice }
    }
}

/// Reports memory the host would not give: at the Windows commit limit to
/// `crashes.log`, since the title usually faults soon after on the null it
/// gets; otherwise as a warning.
fn commit_refused(len: usize, what: &str, error: std::io::Error) {
    if error.raw_os_error() == Some(ERROR_COMMITMENT_LIMIT as i32) {
        let mut info = PERFORMANCE_INFORMATION {
            cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
            ..Default::default()
        };
        // SAFETY: the buffer and size describe a writable PERFORMANCE_INFORMATION.
        let queried = unsafe { K32GetPerformanceInfo(&mut info, info.cb) } != 0;
        project_loader::log_crash(&commit_limit_message(
            len,
            what,
            &error,
            queried.then_some(&info),
        ));
    } else {
        tracing::warn!(len, %error, "committing {what} failed");
    }
}

fn commit_limit_message(
    len: usize,
    what: &str,
    error: &std::io::Error,
    info: Option<&PERFORMANCE_INFORMATION>,
) -> String {
    let mut message = format!(
        "Project: Windows commit limit reached while committing {len} bytes of {what}: {error}.\n"
    );
    if let Some(info) = info {
        use std::fmt::Write;

        let committed = info.CommitTotal * info.PageSize / MIB;
        let limit = info.CommitLimit * info.PageSize / MIB;
        let _ = writeln!(
            message,
            "System commit: {committed} MiB of {limit} MiB in use."
        );
    }
    message.push_str(
        "Close other applications or increase the Windows paging file size, then retry.\n",
    );
    message
}

/// The oldest layout we know; newer titles pass other flag values (Minecraft
/// 0x20000001) and read the same leading fields.
#[repr(C)]
#[derive(Debug, Default)]
pub(crate) struct WorkingSet {
    pub title_limit: usize,
    pub title_used: usize,
    pub tools_limit: usize,
    pub tools_used: usize,
    pub stack_used: u32,
    pub physical_pages: u32,
    pub gpu_optimal_limit: usize,
    pub gpu_optimal_used: usize,
    pub tools_gpu_optimal_limit: usize,
    pub tools_gpu_optimal_used: usize,
    pub kernel_pool_used: u32,
    pub kernel_pool_limit: u32,
}

/// The title's budget and what it uses (`used`: natively its own memory,
/// under Wine the process's commit). No tools memory: a retail console.
// shortcut: all fields are filled whatever the flags ask for, and use is
// not split by bandwidth class (GPU-optimal use reads 0); track
// allocations per class if a title budgets from that field.
pub(crate) extern "system" fn XMemGetWorkingSetStatistics(
    _which: u32,
    out: *mut WorkingSet,
) -> BOOL {
    if out.is_null() {
        return 0;
    }
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    let (gpu_optimal, standard) = project_gpu::console::current().title_memory();
    // Natively the title's own memory (`used`); `PROJECT_TITLE_USED=process`
    // and the unified model: the process's commit.
    static OWN: LazyLock<bool> =
        LazyLock::new(|| std::env::var("PROJECT_TITLE_USED").as_deref() != Ok("process"));
    let own = (*OWN).then(used::title_used).flatten();
    let stats = WorkingSet {
        title_limit: gpu_optimal + standard - TRANSFERRED.load(Ordering::Relaxed),
        title_used: own.map_or(counters.PagefileUsage, |(used, _)| used),
        physical_pages: own.map_or(0, |(_, parts)| (parts[0] / PAGE) as u32),
        gpu_optimal_limit: gpu_optimal,
        ..Default::default()
    };
    // What the title is told, logged at the first asking and at every
    // 1,024th, with its parts and the process's commit beside it (`used`).
    static ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let asked = ASKED.fetch_add(1, Ordering::Relaxed);
    if asked.is_multiple_of(1024) {
        let [pages, committed, blocks, heaps] = own.map_or([0; 4], |(_, parts)| parts);
        tracing::info!(
            asked = asked + 1,
            which = _which,
            limit_mb = stats.title_limit >> 20,
            used_mb = stats.title_used >> 20,
            process_mb = counters.PagefileUsage >> 20,
            physical_pages_mb = pages >> 20,
            committed_mb = committed >> 20,
            blocks_mb = blocks >> 20,
            heaps_mb = heaps >> 20,
            "the title asks how much memory it uses"
        );
    }
    // SAFETY: checked non-null; the title passes room for the structure.
    unsafe { out.write(stats) };
    1
}

/// Hands title memory (standard, in 2 MiB pages) to the system. The other
/// transfers involve tools memory, which a retail console has none of.
pub(crate) extern "system" fn XMemTransferMemory(kind: u32, size: usize) -> BOOL {
    const TITLE_TO_SYSTEM: u32 = 0;
    tracing::info!(kind, size, "XMemTransferMemory");
    if size == 0 {
        return 1;
    }
    let Some(size) = size.checked_next_multiple_of(2 * MIB) else {
        return 0;
    };
    let standard = project_gpu::console::current().title_memory().1;
    let moved = kind == TITLE_TO_SYSTEM
        && TRANSFERRED
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |t| {
                t.checked_add(size).filter(|&t| t <= standard)
            })
            .is_ok();
    moved.into()
}

/// The title's own `VirtualFree`. What the GPU side noted of the memory goes
/// first: the address may be other memory's the moment it is free.
extern "system" fn title_virtual_free(address: *mut c_void, size: usize, kind: u32) -> BOOL {
    const MEM_COALESCE_PLACEHOLDERS: u32 = 1;
    // Splitting and joining placeholders changes nothing they show.
    if kind & (MEM_PRESERVE_PLACEHOLDER | MEM_COALESCE_PLACEHOLDERS) == 0 {
        if kind & MEM_RELEASE != 0 {
            unback(address as usize);
            project_gpu::um::span_gone(address as usize);
            COMBINED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(address as usize));
            RESERVED_2M
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(address as usize));
        }
        used::freeing(address as usize, size, kind);
        project_gpu::um::lazy::eager(address as usize, size, false);
        project_gpu::title_memory_freed(address as usize, size);
    }
    if !project_gpu::um::active()
        && let Some(done) = sections_free(address as usize, kind)
    {
        return done;
    }
    // SAFETY: the title's own arguments.
    unsafe { VirtualFree(address, size, kind) }
}

/// The title's `VirtualFree` in a placeholder reservation of its, in the
/// sections model; `None` for what the host is to do as asked.
///
/// Its pages are placeholders of a page each there (`sections`), so the
/// title's own splitting and joining has nothing left to do and shows it
/// nothing: answered as done. Releasing the reservation unmaps what is
/// still mapped in it, joins the placeholders again and releases them.
fn sections_free(at: usize, kind: u32) -> Option<BOOL> {
    const MEM_COALESCE_PLACEHOLDERS: u32 = 1;
    let (base, len) = PLACEHOLDERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .range(..=at)
        .next_back()
        .filter(|&(&base, &len)| at - base < len)
        .map(|(&base, &len)| (base, len))?;
    if kind & (MEM_PRESERVE_PLACEHOLDER | MEM_COALESCE_PLACEHOLDERS) != 0 {
        return Some(1);
    }
    if kind & MEM_RELEASE == 0 || at != base {
        return None;
    }
    PLACEHOLDERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&base);
    let gone: Vec<Slice> = {
        let mut physical = physical();
        let _changing = project_gpu::title_memory_remapping();
        let mapped: Vec<usize> = physical
            .views
            .keys()
            .copied()
            .filter(|page| (base..base + len).contains(page))
            .collect();
        if !mapped.is_empty() {
            project_gpu::title_memory_unmapping(base, len);
        }
        mapped
            .into_iter()
            .filter_map(|page| {
                sections::unmap(page);
                physical.views.remove(&page)
            })
            .collect()
    };
    // The last view of a section may go here: dropped without the locks.
    drop(gone);
    Some(sections::release(base, len).into())
}

fn reserve_unified(size: usize, kind: u32) -> *mut c_void {
    let space = project_gpu::um::SPACE;
    let mut requirements = MEM_ADDRESS_REQUIREMENTS {
        LowestStartingAddress: (1usize << 32) as *mut c_void,
        HighestEndingAddress: (space.1 - 1) as *mut c_void,
        Alignment: project_gpu::um::CELL,
    };
    let mut parameter = MEM_EXTENDED_PARAMETER::default();
    parameter.Anonymous1._bitfield = MemExtendedParameterAddressRequirements as u64;
    parameter.Anonymous2.Pointer = (&raw mut requirements).cast();
    unsafe {
        VirtualAlloc2(
            GetCurrentProcess(),
            std::ptr::null_mut(),
            size.next_multiple_of(project_gpu::um::CELL),
            kind,
            PAGE_READWRITE,
            &mut parameter,
            1,
        )
    }
}

fn allocate_unified(size: usize) -> *mut c_void {
    let at = reserve_unified(size, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH);
    if !at.is_null() {
        used::committed(size.next_multiple_of(project_gpu::um::CELL), 0);
        project_gpu::title_memory_allocated(at as usize, size);
        project_gpu::um::span(at as usize, size.next_multiple_of(project_gpu::um::CELL));
        back(at as usize, size.next_multiple_of(4096), false);
    }
    at
}

extern "system" fn title_virtual_alloc(
    address: *mut c_void,
    size: usize,
    kind: u32,
    protect: u32,
) -> *mut c_void {
    let backed = address.is_null()
        && kind & MEM_COMMIT != 0
        && kind & !(MEM_COMMIT | MEM_RESERVE | MEM_WRITE_WATCH | 0x10_0000) == 0
        && protect == PAGE_READWRITE
        && size >= PAGE;
    if backed {
        let at = allocate_unified(size);
        if !at.is_null() {
            return at;
        }
    }
    let before = if !address.is_null() && kind & MEM_COMMIT != 0 {
        used::committed_in(address as usize, size)
    } else {
        0
    };
    let at = unsafe { VirtualAlloc(address, size, kind, protect) };
    if !at.is_null() && kind & MEM_COMMIT != 0 {
        used::committed(size, before);
    }
    if !at.is_null() && !address.is_null() && kind & MEM_COMMIT != 0 {
        project_gpu::um::lazy::eager(at as usize, size, true);
    }
    at
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "xmem",
        dlls: &[
            "xmem.dll",
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-memory-*",
        ],
        exports: vec![
            crate::HleExport {
                name: "VirtualFree",
                address: title_virtual_free as *const () as usize,
            },
            crate::HleExport {
                name: "VirtualAlloc",
                address: title_virtual_alloc as *const () as usize,
            },
            hle_export!(XMemAlloc),
            hle_export!(XMemFree),
            hle_export!(XMemAllocDefault),
            hle_export!(XMemFreeDefault),
            hle_export!(XMemIsToolsMemAvailable),
            hle_export!(XMemAllocatePhysicalPages),
            hle_export!(XMemFreePhysicalPages),
            hle_export!(XMemMapPhysicalPages),
            hle_export!(XMemMapPhysicalPagesScatter),
            hle_export!(XMemVirtualAlloc),
            hle_export!(XMemVirtualQuery),
            hle_export!(XMemGetWorkingSetStatistics),
            hle_export!(XMemTransferMemory),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(address: *const c_void) -> BasicInformation {
        // SAFETY: plain data; zero is a valid value.
        let mut info: BasicInformation = unsafe { std::mem::zeroed() };
        // SAFETY: a pseudo handle needs no closing.
        let process = unsafe { GetCurrentProcess() };
        assert_eq!(XMemVirtualQuery(process, address, &mut info), 1);
        info
    }

    #[test]
    fn alloc_honours_alignment_and_frees() {
        for (field, align) in [(0, 16), (4, 16), (0xc, 4096), (0x10, 64 * 1024)] {
            let attributes = field << ALIGNMENT_SHIFT | 1 << 29; // a graphics type
            let p = XMemAlloc(100, attributes);
            assert!(!p.is_null());
            assert_eq!(p as usize % align, 0, "field {field:#x}");
            // SAFETY: 100 bytes were allocated.
            unsafe { p.cast::<u8>().write_bytes(0xab, 100) };
            XMemFree(p, attributes);
        }
        let p = XMemAlloc(4096, ALLOC_32BIT);
        assert!(!p.is_null() && (p as usize) < 1 << 32);
        XMemFree(p, ALLOC_32BIT);
    }

    #[test]
    fn virtual_alloc_meets_console_constraints() {
        const GPU_READ_WRITE: u32 = 0x2000;
        let p = XMemVirtualAlloc(
            std::ptr::null_mut(),
            4 * MIB,
            PAGES_2M | MEM_RESERVE | MEM_COMMIT,
            GRAPHICS | 7 << 12, // 40-bit addresses
            PAGE_READWRITE | GPU_READ_WRITE,
        );
        assert!(!p.is_null());
        assert_eq!(p as usize % (2 * MIB), 0);
        assert!((p as usize) < 1 << 40);
        let info = query(p);
        assert_eq!(info.host.State, MEM_COMMIT);
        assert_eq!(info.host.Protect, PAGE_READWRITE);
        assert_eq!(info.flags & GRAPHICS, GRAPHICS);
        // Write-watched, for the GPU side's copies.
        let (mut found, mut count, mut granularity) = ([0usize; 4], 4, 0);
        // SAFETY: room for `count` addresses.
        let watched = unsafe {
            windows_sys::Win32::System::Memory::GetWriteWatch(
                0,
                p,
                4 * MIB,
                found.as_mut_ptr().cast(),
                &mut count,
                &mut granularity,
            )
        };
        assert_eq!(watched, 0);
        // SAFETY: our own reservation.
        assert_ne!(unsafe { VirtualFree(p, 0, MEM_RELEASE) }, 0);
        assert_eq!(query(p).flags, 0);
        // No address field: above the 32-bit range and below 2^40, where
        // the console keeps it.
        let p = XMemVirtualAlloc(
            std::ptr::null_mut(),
            16 << 30,
            MEM_RESERVE,
            GRAPHICS,
            PAGE_NOACCESS,
        );
        assert!(!p.is_null() && (p as usize) >= 1 << 32, "{p:p}");
        assert!((p as usize) + (16 << 30) <= 1 << 40, "{p:p}");
        // SAFETY: our own reservation.
        assert_ne!(unsafe { VirtualFree(p, 0, MEM_RELEASE) }, 0);
    }

    /// The sections model (native Windows): one physical page shown at two
    /// addresses, replaced, unmapped, written through the runtime's own
    /// window, and the reservation released.
    #[test]
    fn physical_pages_in_sections() {
        use windows_sys::Win32::System::Memory::{MEM_FREE, MEM_MAPPED};
        if project_gpu::um::active() {
            eprintln!("unified memory: the sections model is not in use; skipped");
            return;
        }
        let host = |at: usize| {
            // SAFETY: plain data filled in by the query.
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: our process, a valid out pointer.
            unsafe {
                VirtualQueryEx(
                    GetCurrentProcess(),
                    at as *const c_void,
                    &mut info,
                    size_of_val(&info),
                )
            };
            info
        };
        let base = XMemVirtualAlloc(
            std::ptr::null_mut(),
            16 * PAGE,
            PAGES_64K | MEM_RESERVE,
            GRAPHICS,
            PAGE_READWRITE,
        ) as usize;
        assert_ne!(base, 0);
        let mut n = 4usize;
        let mut pages = [0usize; 4];
        assert_eq!(XMemAllocatePhysicalPages(0, &mut n, pages.as_mut_ptr()), 1);
        assert_eq!(n, 4);
        let at = |k: usize| (base + k * PAGE) as *mut c_void;
        let word = |k: usize, off: usize| (base + k * PAGE + off) as *mut u64;

        // Pages 0 and 1 at the first two places; page 0 again at the third.
        assert_eq!(XMemMapPhysicalPages(at(0), 2, pages.as_ptr()), at(0));
        assert_eq!(XMemMapPhysicalPages(at(2), 1, pages.as_ptr()), at(2));
        assert_eq!(host(base).Type, MEM_MAPPED);
        assert_eq!(host(base).RegionSize, PAGE, "a view of its own per page");
        // Views of pages that continue each other are one run the card can
        // read in place (`PROJECT_MEMORY=inplace`); page 0 again after them
        // is not part of it.
        if let Some((offset, gpu)) = project_gpu::title_memory_in_place_at(base, 2 * PAGE) {
            assert_eq!(offset, 0);
            assert_ne!(gpu, 0);
            assert_eq!(
                project_gpu::title_memory_in_place_at(base + PAGE, PAGE),
                Some((PAGE as u64, gpu + PAGE as u64))
            );
        } else {
            panic!("pages 0 and 1 side by side are one run in place");
        }
        assert_eq!(project_gpu::title_memory_in_place_at(base, 3 * PAGE), None);
        // SAFETY: mapped read-write above.
        unsafe {
            word(0, 8).write_volatile(0x5345_4354_494f_4e53);
            word(1, 0).write_volatile(1);
            assert_eq!(word(2, 8).read_volatile(), 0x5345_4354_494f_4e53);
        }

        // Page 3 in place of page 0 at the first place: the alias keeps it.
        assert_eq!(XMemMapPhysicalPages(at(0), 1, pages[3..].as_ptr()), at(0));
        // SAFETY: as above.
        unsafe {
            assert_eq!(word(0, 8).read_volatile(), 0, "a fresh page");
            assert_eq!(word(2, 8).read_volatile(), 0x5345_4354_494f_4e53);
            assert_eq!(word(1, 0).read_volatile(), 1, "the neighbour stays");
        }

        // Unmapped, the second place is a placeholder again.
        assert_eq!(XMemMapPhysicalPages(at(1), 1, std::ptr::null()), at(1));
        assert_eq!(host(base + PAGE).State, MEM_RESERVE);

        // The runtime's own writes (DirectStorage) land in the pages, and
        // the scatter form maps as the plain one does.
        assert!(write_physical(&pages, 3 * PAGE + 16, &7u64.to_le_bytes()));
        // SAFETY: as above.
        assert_eq!(unsafe { word(0, 16).read_volatile() }, 7);
        let mut window = page_window(&pages, 0, PAGE).expect("one section's pages");
        window.bytes()[24..32].copy_from_slice(&9u64.to_le_bytes());
        drop(window);
        let places = [at(5), at(6)];
        let scattered = [pages[0], pages[1]];
        assert_eq!(
            XMemMapPhysicalPagesScatter(places.as_ptr(), 2, scattered.as_ptr()),
            1
        );
        // SAFETY: as above.
        unsafe {
            assert_eq!(word(2, 24).read_volatile(), 9);
            assert_eq!(word(5, 24).read_volatile(), 9);
            assert_eq!(word(6, 0).read_volatile(), 1);
        }

        // The title's own split of the reservation changes nothing it sees,
        // and its release takes the views and the placeholders.
        assert_ne!(
            title_virtual_free(at(8), PAGE, MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER),
            0
        );
        assert_eq!(XMemFreePhysicalPages(4, pages.as_ptr()), 1);
        // SAFETY: still mapped: freed pages stay until unmapped.
        assert_eq!(unsafe { word(5, 24).read_volatile() }, 9);
        assert_ne!(title_virtual_free(at(0), 0, MEM_RELEASE), 0);
        assert_eq!(host(base).State, MEM_FREE);
        assert_eq!(host(base + 6 * PAGE).State, MEM_FREE);
    }

    /// The published example (XMemMapPhysicalPages): the same pages in a
    /// reservation of 64 KiB pages and in one of 2 MiB pages, by the first
    /// page of each 2 MiB cluster, read the same; unmapped, the reservation
    /// stays; the pages free; the reservations release.
    #[test]
    fn physical_pages_in_2mb_reservations() {
        if project_gpu::um::active() {
            eprintln!("unified memory: not yet there; skipped");
            return;
        }
        let mut count = 64usize;
        let mut pages = [0usize; 64];
        assert_eq!(XMemAllocatePhysicalPages(0, &mut count, pages.as_mut_ptr()), 1);
        let rw = XMemVirtualAlloc(
            std::ptr::null_mut(),
            4 * MIB,
            PAGES_64K | MEM_RESERVE,
            0,
            PAGE_READWRITE,
        );
        let ro = XMemVirtualAlloc(
            std::ptr::null_mut(),
            4 * MIB,
            PAGES_2M | MEM_RESERVE,
            0,
            PAGE_READWRITE,
        );
        assert!(!rw.is_null() && !ro.is_null());
        assert_eq!(ro as usize % (2 * MIB), 0);
        assert_eq!(XMemMapPhysicalPages(rw, 64, pages.as_ptr()), rw);
        let firsts = [pages[0], pages[32]];
        assert_eq!(XMemMapPhysicalPages(ro, 2, firsts.as_ptr()), ro);
        // SAFETY: both mapped read-write, 4 MiB each.
        unsafe {
            std::ptr::write_bytes(rw.cast::<u8>(), 0x17, 4 * MIB);
            let a = std::slice::from_raw_parts(rw.cast::<u8>(), 4 * MIB);
            let b = std::slice::from_raw_parts(ro.cast::<u8>(), 4 * MIB);
            assert!(a == b, "the two mappings show the same pages");
            ro.cast::<u8>().add(3 * MIB + 5).write_volatile(0x42);
            assert_eq!(rw.cast::<u8>().add(3 * MIB + 5).read_volatile(), 0x42);
        }
        // Not on a 2 MiB boundary: refused.
        let inside = (ro as usize + PAGE) as *mut c_void;
        assert!(XMemMapPhysicalPages(inside, 1, firsts.as_ptr()).is_null());
        assert_eq!(XMemMapPhysicalPages(ro, 2, std::ptr::null()), ro);
        assert_eq!(XMemMapPhysicalPages(rw, 64, std::ptr::null()), rw);
        assert_eq!(XMemFreePhysicalPages(64, pages.as_ptr()), 1);
        assert_eq!(XMemFreePhysicalPages(1, pages.as_ptr()), 0, "freed twice");
        assert_ne!(title_virtual_free(ro, 0, MEM_RELEASE), 0);
        assert_ne!(title_virtual_free(rw, 0, MEM_RELEASE), 0);
        assert!(RESERVED_2M.lock().unwrap().get(&(ro as usize)).is_none());
    }

    /// Natively the title is told its own memory: what it commits, maps
    /// and frees moves the figure by as much.
    #[test]
    fn the_title_is_told_its_own_memory() {
        if project_gpu::um::active() {
            eprintln!("unified memory: the process's commit; skipped");
            return;
        }
        // (Other tests run beside this one: their memory moves the
        // figure too, so only parts of it are compared.)
        let parts = || used::title_used().unwrap().1;
        let before = parts();
        let p = XMemVirtualAlloc(
            std::ptr::null_mut(),
            8 * MIB,
            MEM_RESERVE,
            0,
            PAGE_READWRITE,
        );
        assert!(!p.is_null());
        let committed = parts()[1];
        assert_eq!(title_virtual_alloc(p, 2 * MIB, MEM_COMMIT, PAGE_READWRITE), p);
        assert_eq!(parts()[1] - committed, 2 * MIB);
        // Committed again: no change.
        assert_eq!(title_virtual_alloc(p, 2 * MIB, MEM_COMMIT, PAGE_READWRITE), p);
        assert_eq!(parts()[1] - committed, 2 * MIB);
        assert_ne!(title_virtual_free(p, MIB, 0x4000), 0);
        assert_eq!(parts()[1] - committed, MIB);
        assert_ne!(title_virtual_free(p, 0, MEM_RELEASE), 0);
        assert_eq!(parts()[1], committed);
        let mut count = 4usize;
        let mut pages = [0usize; 4];
        let physical = parts()[0];
        assert_eq!(XMemAllocatePhysicalPages(0, &mut count, pages.as_mut_ptr()), 1);
        assert_eq!(parts()[0] - physical, 4 * PAGE);
        assert_eq!(XMemFreePhysicalPages(4, pages.as_ptr()), 1);
        assert_eq!(parts()[0], physical);
        let mut stats = WorkingSet::default();
        assert_eq!(XMemGetWorkingSetStatistics(0x2000_0001, &mut stats), 1);
        assert!(stats.title_used > 0 && stats.title_used >= before[3]);
    }

    #[test]
    fn transfers_shrink_the_title_budget() {
        let mut before = WorkingSet::default();
        assert_eq!(XMemGetWorkingSetStatistics(0x2000_0001, &mut before), 1);
        assert!(before.title_used > 0);
        assert_eq!(XMemTransferMemory(0, 128 * MIB - 1), 1);
        assert_eq!(XMemTransferMemory(2, MIB), 0, "no tools memory");
        let standard = project_gpu::console::current().title_memory().1;
        assert_eq!(XMemTransferMemory(0, standard), 0, "over budget");
        let mut after = WorkingSet::default();
        XMemGetWorkingSetStatistics(0x2000_0001, &mut after);
        assert_eq!(before.title_limit - after.title_limit, 128 * MIB);
    }

    #[test]
    fn statistics_have_the_console_layout() {
        assert_eq!(size_of::<WorkingSet>(), 0x50);
        assert_eq!(size_of::<BasicInformation>(), 0x40);
        assert_eq!(std::mem::offset_of!(WorkingSet, gpu_optimal_limit), 0x28);
    }

    #[test]
    fn commit_limit_report_includes_request_and_system_commit() {
        let error = std::io::Error::from_raw_os_error(ERROR_COMMITMENT_LIMIT as i32);
        let info = PERFORMANCE_INFORMATION {
            CommitTotal: 512,
            CommitLimit: 768,
            PageSize: 4096,
            ..Default::default()
        };
        let report = commit_limit_message(4 * MIB, "physical pages", &error, Some(&info));
        assert!(report.contains("4194304 bytes of physical pages"));
        assert!(report.contains("2 MiB of 3 MiB in use"));
        let fallback = commit_limit_message(4 * MIB, "virtual memory", &error, None);
        assert!(fallback.contains("4194304 bytes of virtual memory"));
        for report in [&report, &fallback] {
            assert!(report.contains("os error 1455"));
            assert!(report.contains("Windows paging file size"));
        }
        assert!(!fallback.contains("System commit:"));
    }
}
