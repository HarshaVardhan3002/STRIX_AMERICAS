//! Phase 2 (docs/WINDOWS.md): the title's physical pages in place, on
//! native Windows. Each section the runtime makes for physical pages is
//! opened as a heap of the card's (`OpenExistingHeapFromFileMapping`: the
//! heap is the section itself and locks nothing) with one buffer over all
//! of it, so that title memory a run of views shows is a range of that
//! buffer: the card reads and writes the title's bytes there and no host
//! copy stands between, as in the unified model.
//!
//! Only with `PROJECT_MEMORY=inplace`, and only on a card that shares the
//! PC's memory (`UMA`, [`shares_memory`]): the card sees what the processor
//! wrote, and the processor what the card wrote, at the bounds of submitted
//! work, as with any write-back memory of the PC's. Elsewhere physical
//! pages are copied as in the sections model.
//!
//! What differs from the unified model: card addresses are not title
//! addresses, so a range is placed only if one run of views shows all of
//! it (views that continue each other in one section, `crate::inplace`'s
//! runs), and the answer is per section. Memory the title committed itself
//! (not physical pages) is still copied.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::{K64, Placed};

/// A section opened as the card's memory: its heap, the buffer over all of
/// it and that buffer's card address, its bytes, and buffers that start
/// further in (`phase_buffer`) by 64 KiB steps.
struct Opened {
    heap: ID3D12Heap,
    buffer: ID3D12Resource,
    gpu: u64,
    bytes: u64,
    phases: BTreeMap<u64, ID3D12Resource>,
}

/// By section handle: what is opened (`None` once the card refused to open
/// it: not asked again while the section lives), and the number of the
/// section each handle names (`crate::inplace::title_memory_section`), so
/// that the opener keeps only what it opened of the section still there.
/// Never held while asking for the views' lock: placing holds that one
/// first.
struct Table {
    opened: BTreeMap<usize, Option<Opened>>,
    made: BTreeMap<usize, u64>,
}

static OPENED: Mutex<Table> = Mutex::new(Table {
    opened: BTreeMap::new(),
    made: BTreeMap::new(),
});

fn table() -> std::sync::MutexGuard<'static, Table> {
    OPENED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Since the start: sections opened, sections refused, ranges placed,
/// ranges asked for that no single run of views shows.
static STATS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Whether physical pages are in place in this run.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if crate::um::model() != crate::um::Model::InPlace {
            return false;
        }
        let Some(host) = crate::host::host() else {
            return false;
        };
        let shared = shares_memory(&host.device);
        if shared {
            tracing::info!(
                "title memory in place: the card reads and writes the title's physical pages where they are"
            );
        } else {
            tracing::warn!(
                "PROJECT_MEMORY=inplace needs a card that shares the PC's memory (an integrated one); \
                 physical pages are copied as with PROJECT_MEMORY=sections"
            );
        }
        shared
    })
}

/// Whether the card shares the PC's memory (`UMA`). Then it reads and
/// writes a section about as fast as its own memory (the Radeon 8060S:
/// 236 against 244 GB/s read, `tests::bandwidth`); a card of its own
/// would reach it over the bus. Coherence is not asked for: a section's
/// heap is write-back memory of the PC's, as a readback heap is, and
/// Direct3D keeps such memory coherent between the processor and the card
/// at the bounds of submitted work on every card (it has no call to flush
/// it). `CacheCoherentUMA` only says whether write-back is the fast kind
/// for uploads; the 8060S says no, and
/// `tests::the_cards_writes_and_the_titles_meet_in_the_section` checks
/// both ways on the card.
fn shares_memory(device: &ID3D12Device) -> bool {
    crate::host::feature(
        device,
        D3D12_FEATURE_ARCHITECTURE1,
        D3D12_FEATURE_DATA_ARCHITECTURE1::default(),
    )
    .is_some_and(|a| a.UMA.as_bool())
}

/// The section with this handle was made or let go: what was opened of the
/// handle before is of another section. The heap itself stays while
/// anything placed in it does.
pub(crate) fn forget(section: usize) {
    let mut t = table();
    t.opened.remove(&section);
    t.made.remove(&section);
}

/// The runtime made section `section` (number `generation`): opened on a
/// thread of ours ahead of its first use, if physical pages are in place.
/// Opening takes the driver about 0.1 ms per MiB (`tests::bandwidth`: 45
/// to 66 ms for 512 MiB), too long for the first draw that reads the
/// pages, and not the title's to wait for when it allocates them.
pub(crate) fn made(section: usize, generation: u64) {
    use std::sync::mpsc;
    static OPENER: Mutex<Option<mpsc::Sender<(usize, usize, u64)>>> = Mutex::new(None);
    if !on() {
        return;
    }
    table().made.insert(section, generation);
    let Some(own) = own_handle(section) else {
        return; // opened at its first use instead
    };
    let mut opener = OPENER.lock().unwrap_or_else(|e| e.into_inner());
    let sender = opener.get_or_insert_with(|| {
        let (sender, receiver) = mpsc::channel::<(usize, usize, u64)>();
        let _ = std::thread::Builder::new()
            .name("project-section-opener".into())
            .spawn(move || {
                for (section, own, generation) in receiver {
                    opened_ahead(section, own, generation);
                }
            });
        sender
    });
    if let Err(mpsc::SendError((_, own, _))) = sender.send((section, own, generation)) {
        // SAFETY: our own handle.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(own as _) };
    }
}

/// A handle of our own to the section `section` refers to: the runtime may
/// close its own meanwhile (and the number may then name another section).
fn own_handle(section: usize) -> Option<usize> {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut own = std::ptr::null_mut();
    // SAFETY: a live handle of this process; a failure leaves `own` null.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            section as _,
            GetCurrentProcess(),
            &mut own,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;
    (duplicated && !own.is_null()).then_some(own as usize)
}

/// On the opener thread: section `section` opened through our handle
/// `own`, kept if the handle still names the section it named when made.
fn opened_ahead(section: usize, own: usize, generation: u64) {
    let mut t = table();
    // Made anew or let go since, the number differs or is gone.
    if !t.opened.contains_key(&section) && t.made.get(&section) == Some(&generation) {
        let o = open(own, section);
        t.opened.insert(section, o);
    }
    drop(t);
    // SAFETY: our own handle; the heap, if opened, holds the section.
    unsafe { windows_sys::Win32::Foundation::CloseHandle(own as _) };
}

/// Opens the section `handle` refers to as the card's memory (`section`:
/// the runtime's handle, to name it). The handle must be valid: the
/// caller holds the views (`crate::inplace::with_run`) or a handle of its
/// own.
fn open(handle: usize, section: usize) -> Option<Opened> {
    let host = crate::host::host()?;
    let opened = (|| -> windows::core::Result<Opened> {
        let device: ID3D12Device3 = host.device.cast()?;
        // SAFETY: a live section handle; a refusal is an error code.
        let heap: ID3D12Heap =
            unsafe { device.OpenExistingHeapFromFileMapping(HANDLE(handle as *mut c_void))? };
        // SAFETY: a live heap.
        let bytes = unsafe { heap.GetDesc() }.SizeInBytes;
        let buffer = super::place(&host.device, &heap, 0, bytes)?;
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        crate::host::name(&buffer, || {
            format!("title section {section:#x} in place ({bytes:#x} bytes)")
        });
        Ok(Opened {
            heap,
            buffer,
            gpu,
            bytes,
            phases: BTreeMap::new(),
        })
    })();
    match opened {
        Ok(o) => {
            STATS[0].fetch_add(1, Ordering::Relaxed);
            Some(o)
        }
        Err(error) => {
            if STATS[1].fetch_add(1, Ordering::Relaxed) < 16 {
                tracing::warn!(
                    %error,
                    section = format_args!("{section:#x}"),
                    "title memory in place: the card did not open a section; its pages are copied"
                );
            }
            None
        }
    }
}

/// Title memory `[start, start + len)` in place, if physical pages are
/// (`on`) and one run of views shows all of it.
pub(crate) fn place_for(start: u64, len: u64, window: bool) -> Option<Placed> {
    if !on() {
        return None;
    }
    place(start, len, window)
}

/// [`place_for`] whether or not physical pages are in place in this run.
fn place(start: u64, len: u64, window: bool) -> Option<Placed> {
    let want = len.max(1);
    let placed = super::with_run(start as usize, want as usize, |section, offset| {
        let mut t = table();
        let o = t
            .opened
            .entry(section)
            .or_insert_with(|| open(section, section))
            .as_ref()?;
        (offset + want <= o.bytes).then(|| Placed {
            buffer: o.buffer.clone(),
            heap: o.heap.clone(),
            gpu: o.gpu + offset,
            bias: offset,
        })
    });
    match placed {
        Some(placed) => {
            super::counted(window, len);
            STATS[2].fetch_add(1, Ordering::Relaxed);
            Some(placed)
        }
        None => {
            STATS[3].fetch_add(1, Ordering::Relaxed);
            None
        }
    }
}

/// Where the card reads title memory `[at, at + len)` in place, whether or
/// not physical pages are in place in this run: the offset of `at` in the
/// section one run of views shows the range from, and the card address of
/// that byte (the section opened if it was not). For the runtime's tests
/// and for diagnostics; counts nothing.
#[doc(hidden)]
pub fn title_memory_in_place_at(at: usize, len: usize) -> Option<(u64, u64)> {
    super::with_run(at, len, |section, offset| {
        let mut t = table();
        let o = t
            .opened
            .entry(section)
            .or_insert_with(|| open(section, section))
            .as_ref()?;
        (offset + len.max(1) as u64 <= o.bytes).then_some((offset, o.gpu + offset))
    })
}

/// A buffer `steps` 64 KiB steps into the opened section whose heap is
/// `heap` (as `crate::um::phase_buffer` makes them for the unified model).
pub(crate) fn phase_buffer(heap: &ID3D12Heap, steps: u64) -> Option<ID3D12Resource> {
    let mut t = table();
    let o = t
        .opened
        .values_mut()
        .flatten()
        .find(|o| o.heap.as_raw() == heap.as_raw())?;
    if let Some(buffer) = o.phases.get(&steps) {
        return Some(buffer.clone());
    }
    let offset = steps.checked_mul(K64 as u64)?;
    if offset >= o.bytes {
        return None;
    }
    let host = crate::host::host()?;
    let buffer = super::place(&host.device, &o.heap, offset, o.bytes - offset).ok()?;
    o.phases.insert(steps, buffer.clone());
    Some(buffer)
}

/// For the title memory line: sections opened now; since the start,
/// sections refused, ranges placed, ranges no single run showed.
pub(crate) fn counts() -> [u64; 4] {
    let open = table().opened.values().flatten().count() as u64;
    [
        open,
        STATS[1].load(Ordering::Relaxed),
        STATS[2].load(Ordering::Relaxed),
        STATS[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::ID3DBlob;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::s;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Memory as mem;

    /// A pagefile-backed section of `bytes`, committed, as the runtime
    /// makes them for physical pages.
    fn section(bytes: usize) -> usize {
        // SAFETY: a plain section; a failure is a null handle.
        let h = unsafe {
            mem::CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                mem::PAGE_READWRITE | mem::SEC_COMMIT,
                (bytes >> 32) as u32,
                bytes as u32,
                std::ptr::null(),
            )
        };
        assert!(!h.is_null(), "no section");
        h as usize
    }

    /// A view of `bytes` of `section` from `offset` on.
    fn view(section: usize, offset: usize, bytes: usize) -> *mut u8 {
        // SAFETY: a live section; a failure is a null address.
        let at = unsafe {
            mem::MapViewOfFile(
                section as _,
                mem::FILE_MAP_READ | mem::FILE_MAP_WRITE,
                (offset >> 32) as u32,
                offset as u32,
                bytes,
            )
        };
        assert!(!at.Value.is_null(), "no view");
        at.Value.cast()
    }

    fn unview(at: *mut u8) {
        // SAFETY: a view of ours.
        unsafe {
            mem::UnmapViewOfFile(mem::MEMORY_MAPPED_VIEW_ADDRESS { Value: at.cast() });
        }
    }

    const KERNEL: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), UAV(u0), UAV(u1)"
cbuffer C : register(b0) { uint count; uint mode; uint threads; uint seed; };
RWByteAddressBuffer src : register(u0);
RWByteAddressBuffer dst : register(u1);
[RootSignature(RS)]
[numthreads(256, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    // count: 16-byte steps. 0: read src; 1: write dst; 2: dst's word k is
    // k ^ seed.
    if (mode == 0) {
        uint acc = 0;
        for (uint i = id.x; i < count; i += threads) {
            uint4 v = src.Load4(i * 16);
            acc ^= v.x ^ v.y ^ v.z ^ v.w;
        }
        if (acc == seed) dst.Store(0, acc);
    } else {
        for (uint i = id.x; i < count; i += threads) {
            uint4 v = uint4(4 * i, 4 * i + 1, 4 * i + 2, 4 * i + 3);
            dst.Store4(i * 16, mode == 2 ? v ^ seed : v + seed);
        }
    }
}
"#;

    /// The card's queue and the kernel above, for the tests.
    struct Gpu {
        device: ID3D12Device,
        queue: ID3D12CommandQueue,
        allocator: ID3D12CommandAllocator,
        list: ID3D12GraphicsCommandList,
        fence: ID3D12Fence,
        done: std::cell::Cell<u64>,
        root: ID3D12RootSignature,
        pso: ID3D12PipelineState,
    }

    impl Gpu {
        fn new() -> Option<Gpu> {
            let device = crate::host::host()?.device.clone();
            // SAFETY: plain creation with valid descriptions.
            unsafe {
                let queue: ID3D12CommandQueue = device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                        ..Default::default()
                    })
                    .ok()?;
                let allocator: ID3D12CommandAllocator = device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                    .ok()?;
                let list: ID3D12GraphicsCommandList = device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                    .ok()?;
                list.Close().ok()?;
                let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
                let mut code: Option<ID3DBlob> = None;
                D3DCompile(
                    KERNEL.as_ptr().cast(),
                    KERNEL.len(),
                    s!("bandwidth"),
                    None,
                    None,
                    s!("main"),
                    s!("cs_5_1"),
                    0,
                    0,
                    &mut code,
                    None,
                )
                .ok()?;
                let code = code?;
                let bytes = std::slice::from_raw_parts(
                    code.GetBufferPointer().cast::<u8>(),
                    code.GetBufferSize(),
                );
                let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).ok()?;
                let pso: ID3D12PipelineState = device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE {
                            pShaderBytecode: bytes.as_ptr().cast(),
                            BytecodeLength: bytes.len(),
                        },
                        ..Default::default()
                    })
                    .ok()?;
                Some(Gpu {
                    device,
                    queue,
                    allocator,
                    list,
                    fence,
                    done: std::cell::Cell::new(0),
                    root,
                    pso,
                })
            }
        }

        /// Records with `f` into a fresh list, runs it and waits for it.
        fn run(&self, f: impl FnOnce(&ID3D12GraphicsCommandList)) {
            // SAFETY: the list is closed and its last run is done.
            unsafe {
                self.allocator.Reset().unwrap();
                self.list.Reset(&self.allocator, None).unwrap();
                f(&self.list);
                self.list.Close().unwrap();
                self.queue
                    .ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
                let done = self.done.get() + 1;
                self.done.set(done);
                self.queue.Signal(&self.fence, done).unwrap();
                let event = CreateEventW(None, false, false, None).unwrap();
                self.fence.SetEventOnCompletion(done, event).unwrap();
                WaitForSingleObject(event, INFINITE);
                let _ = windows::Win32::Foundation::CloseHandle(event);
            }
            // SAFETY: a live device.
            let removed = unsafe { self.device.GetDeviceRemovedReason() };
            assert!(removed.is_ok(), "the device was removed: {removed:?}");
        }

        /// The kernel in `mode` over `count` 16-byte steps.
        fn kernel(
            &self,
            l: &ID3D12GraphicsCommandList,
            src: u64,
            dst: u64,
            count: u32,
            mode: u32,
            seed: u32,
        ) {
            const GROUPS: u32 = 2048;
            // SAFETY: an open list; buffers the caller keeps alive.
            unsafe {
                l.SetComputeRootSignature(&self.root);
                l.SetPipelineState(&self.pso);
                let constants = [count, mode, GROUPS * 256, seed];
                l.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                l.SetComputeRootUnorderedAccessView(1, src);
                l.SetComputeRootUnorderedAccessView(2, dst);
                l.Dispatch(GROUPS, 1, 1);
            }
        }
    }

    fn buffer(
        device: &ID3D12Device,
        kind: D3D12_HEAP_PROPERTIES,
        bytes: u64,
        state: D3D12_RESOURCE_STATES,
        uav: bool,
    ) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if uav {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation.
        unsafe {
            device
                .CreateCommittedResource(&kind, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
                .unwrap();
        }
        made.unwrap()
    }

    fn heap(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
        D3D12_HEAP_PROPERTIES {
            Type: kind,
            ..Default::default()
        }
    }

    /// Bytes `[at, at + len)` of a readback buffer, after the copies into it.
    fn read_back(buffer: &ID3D12Resource, len: usize) -> Vec<u8> {
        let mut at = std::ptr::null_mut();
        // SAFETY: a readback buffer of at least `len` bytes, no work on it.
        unsafe {
            buffer.Map(0, None, Some(&mut at)).unwrap();
            let bytes = std::slice::from_raw_parts(at.cast::<u8>(), len).to_vec();
            buffer.Unmap(0, Some(&D3D12_RANGE::default()));
            bytes
        }
    }

    /// A section's pages in place: the card reads what the processor
    /// wrote through the title's view and writes what the processor then
    /// reads, through that view and through another view of the same page;
    /// a range two runs of views show is not placed; a section let go is
    /// not opened again.
    #[test]
    fn the_cards_writes_and_the_titles_meet_in_the_section() {
        let Some(gpu) = Gpu::new() else {
            return; // no host GPU here
        };
        const BYTES: usize = 4 << 20;
        let s = section(BYTES);
        let whole = view(s, 0, BYTES);
        // Page 1 again at another address, and pages 2 and 5 side by side
        // at a third (two runs).
        let again = view(s, K64, K64);
        let apart = [view(s, 2 * K64, K64), view(s, 5 * K64, K64)];
        crate::inplace::title_memory_section(s);
        crate::inplace::title_memory_view(whole as usize, BYTES, s, 0);
        crate::inplace::title_memory_view(again as usize, K64, s, K64 as u64);
        crate::inplace::title_memory_view(apart[0] as usize, K64, s, 2 * K64 as u64);
        crate::inplace::title_memory_view(apart[1] as usize, K64, s, 5 * K64 as u64);

        let start = whole as u64 + K64 as u64;
        let len = 2 << 20;
        let placed = place(start, len, false).expect("one run shows the range");
        assert_eq!(placed.bias, K64 as u64);
        assert_eq!(
            placed.gpu,
            unsafe { placed.buffer.GetGPUVirtualAddress() } + K64 as u64
        );
        // Pages 2 and 5 are no one run, even where their views lie side by
        // side.
        assert!(place(apart[0] as u64, 2 * K64 as u64, false).is_none());
        assert!(place(apart[0] as u64, K64 as u64, false).is_some());

        // The processor writes, the card reads.
        let words = len as usize / 4;
        // SAFETY: inside the view.
        let title = unsafe { std::slice::from_raw_parts_mut(start as *mut u32, words) };
        for (k, w) in title.iter_mut().enumerate() {
            *w = (k as u32).wrapping_mul(2_654_435_761);
        }
        let back = buffer(
            &gpu.device,
            heap(D3D12_HEAP_TYPE_READBACK),
            len,
            D3D12_RESOURCE_STATE_COPY_DEST,
            false,
        );
        gpu.run(|l| unsafe { l.CopyBufferRegion(&back, 0, &placed.buffer, placed.bias, len) });
        let seen = read_back(&back, len as usize);
        assert!(
            seen.chunks_exact(4)
                .enumerate()
                .all(|(k, w)| u32::from_le_bytes(w.try_into().unwrap())
                    == (k as u32).wrapping_mul(2_654_435_761)),
            "the card reads what the title wrote"
        );

        // The card writes, the processor reads, at both views of page 1.
        const SEED: u32 = 0x5EC7_1000;
        gpu.run(|l| gpu.kernel(l, 0, placed.gpu, (len / 16) as u32, 2, SEED));
        assert!(
            title.iter().enumerate().all(|(k, &w)| w == k as u32 ^ SEED),
            "the title reads what the card wrote"
        );
        // SAFETY: the second view of page 1 (the range's first page).
        let other = unsafe { std::slice::from_raw_parts(again.cast::<u32>(), K64 / 4) };
        assert!(
            other.iter().enumerate().all(|(k, &w)| w == k as u32 ^ SEED),
            "and so does its other view"
        );

        // Let go: the record is gone, nothing is placed there any more.
        for at in [whole, again, apart[0], apart[1]] {
            crate::inplace::views_gone(at as usize, if at == whole { BYTES } else { K64 });
        }
        crate::inplace::title_memory_section_gone(s);
        assert!(place(start, len, false).is_none());
        assert!(!table().opened.contains_key(&s));
        drop(placed);
        for at in [whole, again, apart[0], apart[1]] {
            unview(at);
        }
        // SAFETY: our handle.
        unsafe { CloseHandle(s as _) };
    }

    /// Opened ahead (`made`, on the opener thread): kept while the handle
    /// names the section it named when made, not once it names another,
    /// and then used by placing.
    #[test]
    fn a_section_opened_ahead_is_kept_only_while_it_is_the_same() {
        let Some(_) = crate::host::host() else {
            return;
        };
        let s = section(1 << 20);
        let at = view(s, 0, 1 << 20);
        crate::inplace::title_memory_section(s);
        // As `made` would with physical pages in place (`on`): the number,
        // a handle of our own, the opener's work.
        table().made.insert(s, 41);
        opened_ahead(s, own_handle(s).unwrap(), 40);
        assert!(
            !table().opened.contains_key(&s),
            "another section's number: not kept"
        );
        opened_ahead(s, own_handle(s).unwrap(), 41);
        assert!(
            matches!(table().opened.get(&s), Some(Some(_))),
            "the same section: opened"
        );
        crate::inplace::title_memory_view(at as usize, 1 << 20, s, 0);
        let placed = place(at as u64 + 4096, 8192, false).expect("placed in the opened section");
        assert_eq!(placed.bias, 4096);
        crate::inplace::views_gone(at as usize, 1 << 20);
        crate::inplace::title_memory_section_gone(s);
        assert!(!table().made.contains_key(&s) && !table().opened.contains_key(&s));
        drop(placed);
        unview(at);
        // SAFETY: our handle.
        unsafe { CloseHandle(s as _) };
    }

    /// One timing per repetition of `record` (seconds), the first left out
    /// as a warm-up.
    fn timed(gpu: &Gpu, reps: u32, record: impl Fn(&ID3D12GraphicsCommandList)) -> Vec<f64> {
        let mut queries: Option<ID3D12QueryHeap> = None;
        // SAFETY: plain creation.
        unsafe {
            gpu.device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 2 * reps,
                        NodeMask: 0,
                    },
                    &mut queries,
                )
                .unwrap();
        }
        let queries = queries.unwrap();
        let stamps = buffer(
            &gpu.device,
            heap(D3D12_HEAP_TYPE_READBACK),
            u64::from(16 * reps),
            D3D12_RESOURCE_STATE_COPY_DEST,
            false,
        );
        let between = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::ManuallyDrop::new(None),
                }),
            },
        };
        gpu.run(|l| {
            for r in 0..reps {
                // SAFETY: an open list and a live query heap.
                unsafe {
                    l.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 2 * r);
                    record(l);
                    l.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 2 * r + 1);
                    l.ResourceBarrier(std::slice::from_ref(&between));
                }
            }
            // SAFETY: as above.
            unsafe {
                l.ResolveQueryData(
                    &queries,
                    D3D12_QUERY_TYPE_TIMESTAMP,
                    0,
                    2 * reps,
                    &stamps,
                    0,
                )
            };
        });
        // SAFETY: a live queue.
        let hz = unsafe { gpu.queue.GetTimestampFrequency() }.unwrap() as f64;
        let ticks = read_back(&stamps, 16 * reps as usize);
        let tick = |i: usize| u64::from_le_bytes(ticks[8 * i..8 * i + 8].try_into().unwrap());
        (1..reps as usize)
            .map(|r| tick(2 * r + 1).saturating_sub(tick(2 * r)) as f64 / hz)
            .collect()
    }

    fn rate(bytes: u64, seconds: &[f64]) -> String {
        let best = seconds.iter().copied().fold(f64::INFINITY, f64::min);
        let mut sorted = seconds.to_vec();
        sorted.sort_by(f64::total_cmp);
        let middle = sorted[sorted.len() / 2];
        format!(
            "{:7.1} GB/s best, {:7.1} GB/s middle",
            bytes as f64 / best / 1e9,
            bytes as f64 / middle / 1e9
        )
    }

    /// The measurement docs/WINDOWS.md's phase 3 asks for, which also
    /// decides how much phase 2 is worth on a PC: how fast the card reads
    /// and writes the title's sections in place (the PC's memory), against
    /// its own memory (the part the firmware gives the graphics) and against
    /// the PC's memory the driver hands out; what copying between them
    /// costs (the sections model's copies); and the processor on a section.
    /// Ignored: a measurement, not a check. Run it alone:
    /// `cargo test --release -p project-gpu --lib -- --ignored --exact inplace::sections::tests::bandwidth --nocapture`
    #[test]
    #[ignore]
    fn bandwidth() {
        let Some(gpu) = Gpu::new() else {
            eprintln!("no host GPU here");
            return;
        };
        const BYTES: u64 = 512 << 20;
        const REPS: u32 = 9;
        let steps = (BYTES / 16) as u32;
        let arch = crate::host::feature(
            &gpu.device,
            D3D12_FEATURE_ARCHITECTURE1,
            D3D12_FEATURE_DATA_ARCHITECTURE1::default(),
        )
        .unwrap_or_default();
        eprintln!(
            "card: shares the PC's memory {}, cache-coherently {}; {} MiB per buffer, {} timed runs each",
            arch.UMA.as_bool(),
            arch.CacheCoherentUMA.as_bool(),
            BYTES >> 20,
            REPS - 1
        );
        let card = buffer(
            &gpu.device,
            heap(D3D12_HEAP_TYPE_DEFAULT),
            BYTES,
            D3D12_RESOURCE_STATE_COMMON,
            true,
        );
        let driver_shared = buffer(
            &gpu.device,
            D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
            BYTES,
            D3D12_RESOURCE_STATE_COMMON,
            true,
        );
        let sink = buffer(
            &gpu.device,
            heap(D3D12_HEAP_TYPE_DEFAULT),
            1 << 16,
            D3D12_RESOURCE_STATE_COMMON,
            true,
        );
        // The title's section: its pages written once first (the title's
        // memory is in use, not fresh zero pages).
        let s = section(BYTES as usize);
        let v = view(s, 0, BYTES as usize);
        let started = std::time::Instant::now();
        // SAFETY: the view holds BYTES bytes.
        unsafe { std::ptr::write_bytes(v, 0x5a, BYTES as usize) };
        let first_touch = started.elapsed().as_secs_f64();
        let device3: ID3D12Device3 = gpu.device.cast().unwrap();
        // Opening and placing, timed apart: on a fresh section (as the
        // runtime makes them) and on this one, written.
        let open = |section: usize| {
            let started = std::time::Instant::now();
            // SAFETY: a live section handle.
            let heap: ID3D12Heap =
                unsafe { device3.OpenExistingHeapFromFileMapping(HANDLE(section as *mut c_void)) }
                    .unwrap();
            let opened = started.elapsed().as_secs_f64() * 1e3;
            let started = std::time::Instant::now();
            let buffer = super::super::place(&gpu.device, &heap, 0, BYTES).unwrap();
            let placed = started.elapsed().as_secs_f64() * 1e3;
            (heap, buffer, opened, placed)
        };
        let fresh = section(BYTES as usize);
        let (h, b, fresh_open, fresh_place) = open(fresh);
        drop((b, h));
        // SAFETY: our handle.
        unsafe { CloseHandle(fresh as _) };
        let (section_heap, in_place, written_open, written_place) = open(s);
        eprintln!(
            "opening {} MiB as the card's memory: a fresh section {fresh_open:.2} ms, then {fresh_place:.2} ms to place its buffer; a written one {written_open:.2} + {written_place:.2} ms",
            BYTES >> 20
        );
        // SAFETY: live buffers.
        let (card_va, shared_va, section_va, sink_va) = unsafe {
            (
                card.GetGPUVirtualAddress(),
                driver_shared.GetGPUVirtualAddress(),
                in_place.GetGPUVirtualAddress(),
                sink.GetGPUVirtualAddress(),
            )
        };
        eprintln!(
            "the processor wrote the section first at {:.1} GB/s (new pages)",
            BYTES as f64 / first_touch / 1e9
        );
        eprintln!("card reads and writes (compute):");
        for (name, va) in [
            ("its own memory (firmware share)", card_va),
            ("PC memory from the driver", shared_va),
            ("the title's section in place", section_va),
        ] {
            let read = timed(&gpu, REPS, |l| gpu.kernel(l, va, sink_va, steps, 0, 7));
            let write = timed(&gpu, REPS, |l| gpu.kernel(l, va, va, steps, 1, 7));
            eprintln!(
                "  {name:34} read {}; write {}",
                rate(BYTES, &read),
                rate(BYTES, &write)
            );
        }
        eprintln!("copies (what the sections model does instead of reading in place):");
        for (name, from, to) in [
            ("section -> card's own memory", &in_place, &card),
            ("card's own memory -> section", &card, &in_place),
            ("card's own memory -> card's own", &card, &card),
        ] {
            let half = BYTES / 2;
            let same = std::ptr::eq(from, to);
            let copied = timed(&gpu, REPS, |l| unsafe {
                l.CopyBufferRegion(to, if same { half } else { 0 }, from, 0, half)
            });
            eprintln!("  {name:34} {}", rate(half, &copied));
        }
        // The processor on the section, now that the card has used it.
        let words = BYTES as usize / 8;
        // SAFETY: the view holds BYTES bytes; no work runs on it.
        let title = unsafe { std::slice::from_raw_parts_mut(v.cast::<u64>(), words) };
        let mut best = [f64::INFINITY; 2];
        for _ in 0..5 {
            let started = std::time::Instant::now();
            title.fill(0x0123_4567_89ab_cdef);
            best[0] = best[0].min(started.elapsed().as_secs_f64());
            let started = std::time::Instant::now();
            let sum = title.iter().fold(0u64, |a, &w| a.wrapping_add(w));
            std::hint::black_box(sum);
            best[1] = best[1].min(started.elapsed().as_secs_f64());
        }
        eprintln!(
            "the processor on the section (one thread): write {:.1} GB/s, read {:.1} GB/s",
            BYTES as f64 / best[0] / 1e9,
            BYTES as f64 / best[1] / 1e9
        );
        drop((in_place, section_heap));
        unview(v);
        // SAFETY: our handle.
        unsafe { CloseHandle(s as _) };
    }
}
