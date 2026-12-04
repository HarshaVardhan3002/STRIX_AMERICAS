//! How much memory the title itself uses, for `XMemGetWorkingSetStatistics`
//! in the sections model (native Windows).
//!
//! The process's commit is not that figure: the runtime's own memory, the
//! card driver's and the host's are in it (27 GB in run 60's gameplay
//! against the title's limit of 13.5 GB, under Wine), and natively the
//! title's physical pages are not, since a section is charged to the PC
//! rather than to the process. A title that budgets its streaming from it
//! believes it is far over its limit, or far under it. So what the title
//! asked for is counted here as it asks: its physical pages, the memory it
//! commits through `XMemVirtualAlloc` and `VirtualAlloc`, its `XMemAlloc`
//! blocks, and the process heaps (`malloc` and `new`, the host's and the
//! driver's few heaps with them). Not counted: its stacks and its image.
//!
//! The unified model (Linux) keeps the process's commit: its lazily
//! committed memory is not committed on the host when the title commits it.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Memory::{
    GetProcessHeaps, HEAP_SUMMARY, HeapSummary, MEM_COMMIT, MEM_RELEASE, MEMORY_BASIC_INFORMATION,
    VirtualQueryEx,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const MEM_PRIVATE: u32 = 0x2_0000;
const MEM_DECOMMIT: u32 = 0x4000;

/// Physical pages, committed memory, `XMemAlloc` blocks; bytes.
static COUNTS: [AtomicIsize; 3] = [const { AtomicIsize::new(0) }; 3];

fn counting() -> bool {
    !project_gpu::um::active()
}

fn add(which: usize, bytes: isize) {
    if counting() {
        COUNTS[which].fetch_add(bytes, Ordering::Relaxed);
    }
}

/// Physical pages allocated (`bytes` > 0) or gone.
pub(super) fn physical(bytes: isize) {
    add(0, bytes);
}

/// An `XMemAlloc` block from the runtime's heap, made or freed.
pub(super) fn block(bytes: isize) {
    add(2, bytes);
}

fn query(at: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    // SAFETY: plain data, filled in by the query of our own process.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let got = unsafe {
        VirtualQueryEx(
            GetCurrentProcess(),
            at as *const c_void,
            &mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    (got != 0 && info.RegionSize != 0).then_some(info)
}

/// Bytes of `[at, at + len)` committed as the process's own memory (views
/// of sections are physical pages, counted apart).
pub(super) fn committed_in(at: usize, len: usize) -> usize {
    if !counting() || len == 0 {
        return 0;
    }
    let end = at.saturating_add(len);
    let mut here = at;
    let mut bytes = 0;
    while here < end {
        let Some(info) = query(here) else { break };
        let region_end = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if info.State == MEM_COMMIT && info.Type == MEM_PRIVATE {
            bytes += region_end.min(end) - here;
        }
        here = region_end;
    }
    bytes
}

/// The title committed `len` bytes of which `before` were committed already.
pub(super) fn committed(len: usize, before: usize) {
    add(
        1,
        len.next_multiple_of(4096).saturating_sub(before) as isize,
    );
}

/// Before the title's `VirtualFree(at, len, kind)`: what it decommits or
/// releases of its own committed memory.
pub(super) fn freeing(at: usize, len: usize, kind: u32) {
    if !counting() {
        return;
    }
    let bytes = if kind & MEM_RELEASE != 0 {
        // All of the allocation that starts at `at`.
        let mut here = at;
        let mut bytes = 0;
        while let Some(info) = query(here) {
            if info.AllocationBase as usize != at {
                break;
            }
            if info.State == MEM_COMMIT && info.Type == MEM_PRIVATE {
                bytes += info.RegionSize;
            }
            here = info.BaseAddress as usize + info.RegionSize;
        }
        bytes
    } else if kind & MEM_DECOMMIT != 0 {
        committed_in(at, len)
    } else {
        0
    };
    add(1, -(bytes as isize));
}

/// The process heaps' committed bytes, asked at most every 250 ms (the
/// title may ask for its figures every frame).
fn heaps() -> usize {
    static LAST: Mutex<Option<(Instant, usize)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((when, bytes)) = *last
        && when.elapsed() < Duration::from_millis(250)
    {
        return bytes;
    }
    let mut handles: Vec<HANDLE> = vec![std::ptr::null_mut(); 256];
    // SAFETY: room for `handles.len()` handles.
    let n = unsafe { GetProcessHeaps(handles.len() as u32, handles.as_mut_ptr()) } as usize;
    let mut bytes = 0;
    for &heap in &handles[..n.min(handles.len())] {
        let mut summary = HEAP_SUMMARY {
            cb: size_of::<HEAP_SUMMARY>() as u32,
            cbAllocated: 0,
            cbCommitted: 0,
            cbReserved: 0,
            cbMaxReserve: 0,
        };
        // SAFETY: a heap of this process and a sized structure.
        if unsafe { HeapSummary(heap, 0, &mut summary) } != 0 {
            bytes += summary.cbCommitted;
        }
    }
    *last = Some((Instant::now(), bytes));
    bytes
}

/// The title's own use, and its parts (physical pages, committed memory,
/// blocks, heaps); `None` in the unified model.
pub(super) fn title_used() -> Option<(usize, [usize; 4])> {
    if !counting() {
        return None;
    }
    let count = |i: usize| COUNTS[i].load(Ordering::Relaxed).max(0) as usize;
    let parts = [count(0), count(1), count(2), heaps()];
    Some((parts.iter().sum(), parts))
}
