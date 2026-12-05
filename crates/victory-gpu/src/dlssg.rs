//! NVIDIA's frame generation (DLSS-G, `nvngx_dlssg.dll`) on AMD cards, through
//! `victory_dlssg.dll`: a bridge over RedDukeDev's NVAPI stand-in, ZLUDA and
//! an NGX host (github.com/RedDukeDev/dlss5-nr-amd-custom, MIT), with the
//! fixes this needs on Windows and RDNA 3. Experimental, off unless asked
//! for: `VICTORY_DLSSG=<n>`, n generated frames for each real one (1 to 5;
//! 3 is "4x"). Only with the PC upscaler (it has the depth and motion
//! vectors), and in place of FidelityFX frame generation (which stays off).
//!
//! - `VICTORY_DLSSG_DIR`: the folder with `victory_dlssg.dll` and what it
//!   loads (`nvapi64.dll`, `zluda_real.dll`, `zluda_nvapi.dll`, `nvcuda.dll`,
//!   `nvngx.dll`, `cubin_fatbin_map.txt`, `fg_conv.hsaco`, `fg_custom.hsaco`,
//!   `ptx_override\`); `dlssg` beside the program when unset.
//! - `VICTORY_DLSSG_DLL`: NVIDIA's `nvngx_dlssg.dll`, the user's own, 310.9.16
//!   or newer (the Lite model); `nvngx_dlssg.dll` in that folder when unset.
//! - `VICTORY_DLSSG_LITE=0`: the full model in place of FG Lite (slower).
//!
//! Pieces: [`capture`], called by the upscaler bridge where FidelityFX's
//! prepare pass is: copies of the depth and motion vectors into textures of
//! the bridge's own, on the title's list, numbered like the prepare passes
//! (which present a copy is for is known when its list is submitted:
//! [`submitted`]). [`generate`], called by the presenter before the real
//! frame: the generated frames into the bridge's textures, which the
//! presenter shows one after the other ([`pace`]) before the real one.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

#[repr(C)]
struct VdgInit {
    dir: *const u16,
    dlssg: *const u16,
    width: u32,
    height: u32,
    format: u32,
    multi: u32,
    lite: u32,
    queue: *mut c_void,
}

#[repr(C)]
struct VdgCapture {
    depth: *mut c_void,
    motion: *mut c_void,
    depth_state: u32,
    motion_state: u32,
}

#[repr(C)]
struct VdgFrame {
    color: *mut c_void,
    color_state: u32,
    hudless: *mut c_void,
    hudless_state: u32,
    render_w: u32,
    render_h: u32,
    motion_scale_x: f32,
    motion_scale_y: f32,
    jitter_x: f32,
    jitter_y: f32,
    near_plane: f32,
    far_plane: f32,
    fov: f32,
    depth_inverted: u32,
    hdr: u32,
    reset: u32,
}

type Init = unsafe extern "C" fn(*mut c_void, *const VdgInit) -> i32;
type Capture = unsafe extern "C" fn(*mut c_void, *const VdgCapture) -> i32;
type Generate = unsafe extern "C" fn(*const VdgFrame, i32, i32, u64, *mut u64) -> i32;
type Output = unsafe extern "C" fn(i32, u32) -> *mut c_void;
type Real = unsafe extern "C" fn(i32) -> *mut c_void;
type Take = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, i32) -> u64;
type Wait = unsafe extern "C" fn(*mut c_void, u64);
type Status = unsafe extern "C" fn() -> *const std::ffi::c_char;

struct Api {
    init: Init,
    capture: Capture,
    generate: Generate,
    output: Output,
    real: Real,
    take: Take,
    wait: Wait,
    status: Status,
}

/// What a capture was given besides the textures, for the generation.
#[derive(Clone, Copy)]
struct Values {
    render: [u32; 2],
    motion_scale: [f32; 2],
    jitter: [f32; 2],
    near: f32,
    far: f32,
    fov: f32,
    inverted: bool,
    reset: bool,
}

struct Live {
    size: (u32, u32),
    format: DXGI_FORMAT,
}

static API: OnceLock<Option<Api>> = OnceLock::new();
static LIVE: Mutex<Option<Live>> = Mutex::new(None);
/// The bridge refused once: not asked again this run.
static REFUSED: AtomicBool = AtomicBool::new(false);
/// Captures not yet shown: (number, the bridge's slot, the values).
static CAPTURES: Mutex<VecDeque<(u64, i32, Values)>> = Mutex::new(VecDeque::new());
static CAPTURE_ID: AtomicU64 = AtomicU64::new(0);
/// The capture whose list was submitted last, and the last one shown.
static SUBMITTED: AtomicU64 = AtomicU64::new(0);
static SHOWN: AtomicU64 = AtomicU64::new(0);
/// The time between real presents (microseconds, smoothed), for the pacing.
static INTERVAL_US: AtomicU64 = AtomicU64::new(33_000);
static LAST_REAL: Mutex<Option<Instant>> = Mutex::new(None);
/// What [`pace`] slept since the last real frame (microseconds): taken out of the interval, which is the time a real
/// frame takes to make, so that the waits do not lengthen the interval they are measured by.
static SLEPT_US: AtomicU64 = AtomicU64::new(0);

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// Generated frames per real one asked for (`VICTORY_DLSSG`), 0 when off.
pub fn multi() -> u32 {
    static N: OnceLock<u32> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("VICTORY_DLSSG")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .map_or(0, |n| n.min(5))
    })
}

pub fn on() -> bool {
    multi() > 0 && !REFUSED.load(Relaxed)
}

fn dir() -> PathBuf {
    std::env::var_os("VICTORY_DLSSG_DIR").map(PathBuf::from).unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("dlssg")))
            .unwrap_or_else(|| PathBuf::from("dlssg"))
    })
}

fn wide(p: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn api() -> Option<&'static Api> {
    API.get_or_init(|| {
        use windows::Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
        };
        let path = dir().join("victory_dlssg.dll");
        let w = wide(&path);
        // SAFETY: loading a DLL by full path.
        let module = match unsafe {
            LoadLibraryExW(windows::core::PCWSTR(w.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
        } {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "DLSS frame generation: the bridge did not load; off");
                return None;
            }
        };
        let find = |name: &std::ffi::CStr| {
            // SAFETY: an export of the module just loaded.
            unsafe { GetProcAddress(module, windows::core::PCSTR(name.as_ptr().cast())) }
        };
        // What `GetProcAddress` gives for a name it finds.
        type Proc = unsafe extern "system" fn() -> isize;
        // SAFETY: the bridge's exports, with these signatures (victory_dlssg.cpp).
        unsafe {
            Some(Api {
                init: std::mem::transmute::<Proc, Init>(find(c"vdg_init")?),
                capture: std::mem::transmute::<Proc, Capture>(find(c"vdg_capture")?),
                generate: std::mem::transmute::<Proc, Generate>(find(c"vdg_generate")?),
                output: std::mem::transmute::<Proc, Output>(find(c"vdg_output")?),
                real: std::mem::transmute::<Proc, Real>(find(c"vdg_real")?),
                take: std::mem::transmute::<Proc, Take>(find(c"vdg_take")?),
                wait: std::mem::transmute::<Proc, Wait>(find(c"vdg_wait")?),
                status: std::mem::transmute::<Proc, Status>(find(c"vdg_status")?),
            })
        }
    })
    .as_ref()
}

fn status(api: &Api) -> String {
    // SAFETY: the bridge's status line, a C string it keeps.
    unsafe {
        let s = (api.status)();
        if s.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(s).to_string_lossy().into_owned()
        }
    }
}

/// The bridge made for the presented picture's size and format, the first
/// time; a later size or format turns generation off (the bridge's feature is
/// made once).
fn ready(device: &ID3D12Device, queue: &ID3D12CommandQueue, size: (u32, u32), format: DXGI_FORMAT) -> bool {
    if !on() {
        return false;
    }
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = live.as_ref() {
        if l.size != size || l.format != format {
            once!(warn, made = ?l.size, now = ?size, "DLSS frame generation: the picture's size or format changed; generation stops (restart to have it again)");
            return false;
        }
        return true;
    }
    let Some(api) = api() else {
        REFUSED.store(true, Relaxed);
        return false;
    };
    let d = dir();
    let dll = std::env::var_os("VICTORY_DLSSG_DLL").map(PathBuf::from).unwrap_or_else(|| d.join("nvngx_dlssg.dll"));
    let (dw, lw) = (wide(&d), wide(&dll));
    let init = VdgInit {
        dir: dw.as_ptr(),
        dlssg: lw.as_ptr(),
        width: size.0,
        height: size.1,
        format: format.0 as u32,
        multi: multi(),
        lite: u32::from(std::env::var("VICTORY_DLSSG_LITE").map_or(true, |v| v != "0")),
        queue: queue.as_raw(),
    };
    let started = Instant::now();
    // SAFETY: the host's device and queue, live; strings that outlive the call.
    let made = unsafe { (api.init)(device.as_raw(), &init) } != 0;
    if !made {
        tracing::warn!(status = status(api), dir = %d.display(), dll = %dll.display(), "DLSS frame generation: the bridge refused; off");
        REFUSED.store(true, Relaxed);
        return false;
    }
    tracing::info!(
        status = status(api),
        size = ?size,
        format = format.0,
        multi = multi(),
        seconds = started.elapsed().as_secs_f32(),
        "DLSS frame generation: ready"
    );
    *live = Some(Live { size, format });
    true
}

/// A FidelityFX resource state as the Direct3D 12 state it means.
fn d3d12_state(ffx: u32) -> Option<u32> {
    Some(match ffx {
        0x1 | 0x80 => 0,
        0x2 => 0x8,
        0x4 => 0x40,
        0x8 => 0x80,
        0xc => 0xc0,
        0x10 => 0x800,
        0x20 => 0x400,
        0x100 => 0x4,
        0x200 => 0x10,
        _ => return None,
    })
}

/// Copies of this frame's depth and motion vectors for the generation, on the
/// title's list, where FidelityFX's prepare pass would go. False if not
/// recorded (off, the bridge not made yet).
pub fn capture(list: &crate::external::Recording<'_>, inputs: &crate::framegen::PrepareInputs) -> bool {
    if !on() || LIVE.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        return false;
    }
    let Some(api) = api() else { return false };
    let (Some(ds), Some(ms)) = (d3d12_state(inputs.depth.state), d3d12_state(inputs.motion.state)) else {
        once!(warn, depth = inputs.depth.state, motion = inputs.motion.state, "DLSS frame generation: depth or motion vectors in a state it cannot copy from");
        return false;
    };
    let c = VdgCapture {
        depth: inputs.depth.resource,
        motion: inputs.motion.resource,
        depth_state: ds,
        motion_state: ms,
    };
    // SAFETY: the title's open host list and its live textures, in these states.
    let slot = unsafe { (api.capture)(list.commands().as_raw(), &c) };
    if slot < 0 {
        once!(warn, status = status(api), "DLSS frame generation: a capture failed");
        return false;
    }
    // Numbers of the prepare passes' kind (a list carries one), high, so FidelityFX's are not taken for them.
    let id = (1 << 62) | (CAPTURE_ID.fetch_add(1, Relaxed) + 1);
    let values = Values {
        render: inputs.render_size,
        motion_scale: inputs.motion_scale,
        jitter: inputs.jitter,
        near: inputs.near,
        far: inputs.far,
        fov: inputs.fov,
        // FidelityFX's upscaler flag for inverted depth (bit 3)
        inverted: inputs.upscaler_flags & (1 << 3) != 0,
        reset: inputs.reset,
    };
    let mut captures = CAPTURES.lock().unwrap_or_else(|e| e.into_inner());
    captures.push_back((id, slot, values));
    while captures.len() > 3 {
        captures.pop_front();
    }
    list.prepared(id);
    true
}

/// The list with capture `id` is being submitted (a number of [`capture`]'s;
/// FidelityFX's are told apart by the high bit).
pub(crate) fn submitted(id: u64) -> bool {
    if id & (1 << 62) == 0 {
        return false;
    }
    SUBMITTED.store(id, Relaxed);
    true
}

/// What the presenter shows for a present: the frames generated before a real
/// frame, then that real frame, all the bridge's textures (in COMMON state).
pub(crate) struct Shown {
    pub generated: Vec<ID3D12Resource>,
    pub real: ID3D12Resource,
}

/// A generation handed to the worker: the capture's slot and values, the set
/// the real frame was taken into, the point of the take, and its number.
struct Job {
    slot: i32,
    values: Values,
    set: i32,
    take: u64,
    seq: u64,
    hdr: bool,
}

/// Finished generations: number, frames made and the point on the bridge's
/// queue they are done at.
static RESULTS: Mutex<VecDeque<(u64, i32, u64)>> = Mutex::new(VecDeque::new());
static FINISHED: std::sync::Condvar = std::sync::Condvar::new();
static WORKER: OnceLock<Mutex<std::sync::mpsc::Sender<Job>>> = OnceLock::new();
/// The generation started at the last present (set and number), shown at the next one.
static PENDING: Mutex<Option<(i32, u64)>> = Mutex::new(None);
static SEQ: AtomicU64 = AtomicU64::new(0);

fn worker() -> &'static Mutex<std::sync::mpsc::Sender<Job>> {
    WORKER.get_or_init(|| {
        let (send, receive) = std::sync::mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("DLSS frame generation".into())
            .spawn(move || {
                for job in receive {
                    let started = Instant::now();
                    let n = api().map_or(0, |api| {
                        let v = job.values;
                        let frame = VdgFrame {
                            color: null_mut(),
                            color_state: 0,
                            hudless: null_mut(),
                            hudless_state: 0,
                            render_w: v.render[0],
                            render_h: v.render[1],
                            motion_scale_x: v.motion_scale[0],
                            motion_scale_y: v.motion_scale[1],
                            jitter_x: v.jitter[0],
                            jitter_y: v.jitter[1],
                            near_plane: v.near,
                            far_plane: v.far,
                            fov: v.fov,
                            depth_inverted: u32::from(v.inverted),
                            hdr: u32::from(job.hdr),
                            reset: u32::from(v.reset),
                        };
                        let mut done = 0u64;
                        // SAFETY: a frame description that outlives the call; the bridge's own textures.
                        let n = unsafe { (api.generate)(&frame, job.slot, job.set, job.take, &mut done) };
                        if n < 0 {
                            once!(warn, status = status(api), "DLSS frame generation: the generation failed");
                        }
                        let mut results = RESULTS.lock().unwrap_or_else(|e| e.into_inner());
                        results.push_back((job.seq, n.max(0), done));
                        while results.len() > 8 {
                            results.pop_front();
                        }
                        n
                    });
                    once!(info, generated = n, "DLSS frame generation: first frames generated on the worker");
                    add(Part::Generate, started.elapsed());
                    FINISHED.notify_all();
                }
            })
            .expect("a thread for DLSS frame generation");
        Mutex::new(send)
    })
}

/// A present's frames with generation on. This real frame (`color`) is taken
/// and its generation started on the worker; what is shown now is what the
/// last present started: its generated frames, then its real frame (one real
/// frame later than without generation). `None`: show `color` as it is (no
/// generation running, the bridge not made, the first frame).
pub(crate) fn frame(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    color: &ID3D12Resource,
    color_state: u32,
    size: (u32, u32),
    format: DXGI_FORMAT,
) -> Option<Shown> {
    // the time between real frames, for the pacing
    let now = Instant::now();
    {
        let mut last = LAST_REAL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(before) = last.replace(now) {
            let slept = SLEPT_US.swap(0, Relaxed);
            let us = (now.duration_since(before).as_micros() as u64).saturating_sub(slept).clamp(1_000, 200_000);
            let old = INTERVAL_US.load(Relaxed);
            INTERVAL_US.store((old * 7 + us) / 8, Relaxed);
        }
    }
    if !ready(device, queue, size, format) {
        return None;
    }
    let api = api()?;
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let previous = pending.take();
    // this frame's generation, if a capture of its depth and motion vectors was submitted
    let id = SUBMITTED.load(Relaxed);
    let capture = if id != 0 && id != SHOWN.swap(id, Relaxed) {
        let captures = CAPTURES.lock().unwrap_or_else(|e| e.into_inner());
        captures.iter().find(|(i, _, _)| *i == id).map(|(_, slot, v)| (*slot, *v))
    } else {
        None
    };
    if let Some((slot, values)) = capture {
        let set = previous.map_or(0, |(s, _)| 1 - s);
        let started = Instant::now();
        // SAFETY: the host's queue; the real frame's texture, live, in its state.
        let take = unsafe { (api.take)(queue.as_raw(), color.as_raw(), color_state, set) };
        add(Part::Take, started.elapsed());
        if take != 0 {
            let seq = SEQ.fetch_add(1, Relaxed) + 1;
            let job = Job { slot, values, set, take, seq, hdr: matches!(format, DXGI_FORMAT_R16G16B16A16_FLOAT) };
            if worker().lock().unwrap_or_else(|e| e.into_inner()).send(job).is_ok() {
                *pending = Some((set, seq));
            }
        }
    }
    drop(pending);
    let (set, seq) = previous?;
    // the last present's generation: its frames once the worker has recorded them (a frame's time ago, as a rule)
    let waited = Instant::now();
    let mut results = RESULTS.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = Instant::now() + Duration::from_millis(500);
    let (n, done) = loop {
        if let Some(&(_, n, done)) = results.iter().find(|(s, _, _)| *s == seq) {
            break (n, done);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            once!(warn, "DLSS frame generation: a generation took over half a second; shown without its frames");
            break (0, 0);
        }
        results = FINISHED.wait_timeout(results, left).unwrap_or_else(|e| e.into_inner()).0;
    };
    drop(results);
    add(Part::WaitResult, waited.elapsed());
    // the host's queue waits (on the GPU) for the generation before it copies the frames
    // SAFETY: the host's queue; a point the bridge's queue signals.
    unsafe { (api.wait)(queue.as_raw(), done) };
    let texture = |raw: *mut c_void| {
        // SAFETY: a live ID3D12Resource of the bridge's; borrowed and cloned (a reference of our own).
        (!raw.is_null()).then(|| unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.cloned()).flatten()
    };
    // SAFETY: the bridge's own textures of set `set`.
    let real = texture(unsafe { (api.real)(set) })?;
    let generated = (0..n.max(0) as u32)
        // SAFETY: as above.
        .filter_map(|i| texture(unsafe { (api.output)(set, i) }))
        .collect();
    Some(Shown { generated, real })
}

/// Waits until generated frame `index` (of `count`, then the real one at
/// `count`) is due: the frames spread over one real frame's time, from the
/// moment the real frame was ready.
pub(crate) fn pace(index: usize, count: usize) {
    if count == 0 {
        return;
    }
    let started = LAST_REAL.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(Instant::now);
    let step = Duration::from_micros(INTERVAL_US.load(Relaxed)) / (count as u32 + 1);
    let due = started + step * index as u32;
    let now = Instant::now();
    if due > now {
        let wait = due - now;
        std::thread::sleep(wait);
        SLEPT_US.fetch_add(wait.as_micros() as u64, Relaxed);
        add(Part::Pace, wait);
    }
}

// ---- what the F3 panel shows, and where the time goes ----------------------------------------------------------

/// Presents counted for the panel's rates: real ones and generated ones, since `RATE_SINCE`.
static REAL_PRESENTS: AtomicU64 = AtomicU64::new(0);
static GENERATED_PRESENTS: AtomicU64 = AtomicU64::new(0);
static RATE_SINCE: Mutex<Option<(Instant, Option<crate::overlay::ui::Generation>)>> = Mutex::new(None);

/// A real frame was presented after `generated` generated ones; the panel's rates (presented and real frames a
/// second, over the last second), for [`crate::host`] to hand to the panel.
pub(crate) fn presented(generated: usize) -> Option<crate::overlay::ui::Generation> {
    report();
    REAL_PRESENTS.fetch_add(1, Relaxed);
    GENERATED_PRESENTS.fetch_add(generated as u64, Relaxed);
    let mut since = RATE_SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let (start, last) = since.get_or_insert((now, None));
    let seconds = now.duration_since(*start).as_secs_f64();
    if seconds >= 1.0 {
        let real = REAL_PRESENTS.swap(0, Relaxed) as f64;
        let made = GENERATED_PRESENTS.swap(0, Relaxed) as f64;
        *last = Some(crate::overlay::ui::Generation {
            presented_fps: (real + made) / seconds,
            real_fps: real / seconds,
            measured: true,
            share: if real > 0.0 { (made / real).min(1.0) } else { 0.0 },
            hudless: 0.0,
        });
        *start = now;
    }
    *last
}

/// Where the time goes, microseconds summed since the last report: the present thread's parts of a frame (the
/// take, the wait for the worker's result, the copies and presents of the generated frames, the pacing) and the
/// worker's generation.
pub(crate) enum Part {
    Take,
    WaitResult,
    ShowGenerated,
    Pace,
    Generate,
}
static PARTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static REPORTED: Mutex<Option<Instant>> = Mutex::new(None);
static REPORT_FRAMES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn add(part: Part, took: Duration) {
    PARTS[part as usize].fetch_add(took.as_micros() as u64, Relaxed);
}

/// Every five seconds, one line: the parts per real frame.
fn report() {
    REPORT_FRAMES.fetch_add(1, Relaxed);
    let mut reported = REPORTED.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let start = *reported.get_or_insert(now);
    if now.duration_since(start) < Duration::from_secs(5) {
        return;
    }
    *reported = Some(now);
    let frames = REPORT_FRAMES.swap(0, Relaxed).max(1) as f64;
    let ms = |p: Part| PARTS[p as usize].swap(0, Relaxed) as f64 / 1000.0 / frames;
    tracing::info!(
        take = format!("{:.2}", ms(Part::Take)),
        wait_for_worker = format!("{:.2}", ms(Part::WaitResult)),
        show_generated = format!("{:.2}", ms(Part::ShowGenerated)),
        pacing = format!("{:.2}", ms(Part::Pace)),
        worker_generating = format!("{:.2}", ms(Part::Generate)),
        interval = format!("{:.1}", INTERVAL_US.load(Relaxed) as f64 / 1000.0),
        "DLSS frame generation: per real frame, ms (present thread: take, waiting for the worker, showing the generated frames, pacing; the worker: generating)"
    );
}
