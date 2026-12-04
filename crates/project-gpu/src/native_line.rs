//! One line every 5 s in every build for the native Windows run
//! (docs/WINDOWS.md): the title's physical pages as sections and views, the
//! commit they and the process charge, and what of title memory the card
//! reads where it is. (The copy and memory lines of `crate::copystat` are in
//! diagnostics builds only; copies per frame are on the frame line.)

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The process's committed private bytes.
fn private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.PagefileUsage as u64
}

/// The PC's commit charge and its limit, in bytes.
fn system_commit() -> (u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    unsafe { GlobalMemoryStatusEx(&mut m) };
    (
        m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile),
        m.ullTotalPageFile,
    )
}

/// The most this run committed (private bytes and the sections of its
/// physical pages), and the most the PC had committed, seen so far.
static COMMIT_PEAK: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// What the run commits now: private bytes, the sections of its physical
/// pages, and the PC's commit charge and limit; the peaks updated.
fn commit_now() -> (u64, u64, u64, u64) {
    let private = private_bytes();
    let (sections, _) = crate::inplace::section_bytes();
    let (system, limit) = system_commit();
    COMMIT_PEAK[0].fetch_max(private + sections, Relaxed);
    COMMIT_PEAK[1].fetch_max(system, Relaxed);
    (private, sections, system, limit)
}

/// The run's commit peaks (its own, the PC's), looked at once more now.
pub(crate) fn commit_peaks() -> (u64, u64) {
    commit_now();
    (COMMIT_PEAK[0].load(Relaxed), COMMIT_PEAK[1].load(Relaxed))
}

/// The line.
pub(crate) fn line() {
    let mb = |v: u64| v >> 20;
    let (private, sections, system, limit) = commit_now();
    let (_, sections_peak) = crate::inplace::section_bytes();
    let [known, views, runs, pages, twice] = crate::inplace::census();
    static MOST_VIEWS: AtomicU64 = AtomicU64::new(0);
    let most = MOST_VIEWS
        .fetch_max(views as u64, Relaxed)
        .max(views as u64);
    let [windows, window_bytes, buffers, buffer_bytes] = crate::inplace::in_place_now();
    // PROJECT_MEMORY=inplace (phase 2): sections the card has open now;
    // since the start, sections it refused, ranges placed, and ranges asked
    // for that no single run of views shows (copied instead).
    let [open, refused, placed, unplaced] = crate::inplace::sections::counts();
    tracing::info!(
        target: "stats",
        sections = known,
        section_mb = mb(sections),
        section_peak_mb = mb(sections_peak),
        views,
        views_peak = most,
        view_runs = runs,
        pages_shown = pages,
        pages_shown_twice = twice,
        private_mb = mb(private),
        commit_mb = mb(private + sections),
        commit_peak_mb = mb(COMMIT_PEAK[0].load(Relaxed)),
        pc_commit_mb = mb(system),
        pc_commit_limit_mb = mb(limit),
        in_place_windows = windows,
        in_place_windows_mb = mb(window_bytes),
        in_place_buffers = buffers,
        in_place_buffers_mb = mb(buffer_bytes),
        sections_open = open,
        sections_refused = refused,
        ranges_placed = placed,
        ranges_not_one_run = unplaced,
        "title memory"
    );
}
