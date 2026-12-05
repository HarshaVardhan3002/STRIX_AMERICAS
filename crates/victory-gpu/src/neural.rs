//! NVIDIA DLSS 5 Neural Rendering (`nvngx_dlssnr.dll`) on AMD Radeon GPUs,
//! through RedDukeDev's `dlss5nr_runtime.dll`
//! (github.com/RedDukeDev/dlss5-nr-amd-custom, MIT) over ZLUDA.
//!
//! Off unless enabled via `VICTORY_DLSS5=<scale>` (`0.25..=1.0`, e.g. `0.5`
//! for 1080p network on a 4K image) or turned on live in the F1 overlay menu.
//!
//! Execution paths:
//! 1. **In-frame post-upscale** ([`record_in_frame`] / [`prepare_in_frame_sync_hook`]):
//!    called from `victory_hle::modules::fidelityfx` right after upscaling
//!    (FSR or DLSS 5 SR) with full scene guides (depth, motion vectors,
//!    exposure, HDR, reset) and before the title's HUD is drawn. Motion
//!    tracking (`follow_motion=1`) prevents async lag on moving objects.
//! 2. **Present-time fallback** ([`record`] / [`record_queue`]):
//!    called from `crate::host` when no PC upscaler pass ran this frame
//!    (native console upscaler or menus).
//!
//! Environment variables:
//! - `VICTORY_DLSS5`: resolution scale (`0` = off, `0.25..=1.0`).
//! - `VICTORY_DLSS5_DIR`: runtime folder (`dlss5nr` or `OptiScaler\dlss5nr`
//!   beside `victory.exe` when unset).
//! - `VICTORY_DLSS5_MODE`: `async` (default, near-zero perf loss) or `sync` /
//!   `linear` (`dlss5nr_process_queue`, zero lag).
//! - `VICTORY_DLSS5_STRENGTH`: `detail_strength` (`0.0..=2.0`, default `1.0`).
//! - `VICTORY_DLSS5_STYLE`: `0`/`default`, `1`/`natural`, `2`/`cinematic`.
//! - `VICTORY_DLSS5_FOLLOW_MOTION`: `1` (default) or `0`.
//! - `VICTORY_DLSS5_COLOUR_STRENGTH`: `0.0..=4.0`.
//! - `VICTORY_DLSS5_INTENSITY`, `VICTORY_DLSS5_LOCAL_TONE`,
//!   `VICTORY_DLSS5_LOCAL_STRUCTURE`: `0.0..=1.0`.
//! - `VICTORY_DLSS5_HISTORY`: `0` (default) or `1`.
//! - `VICTORY_DLSS5_BLEND_FRAMES`: `0..=8`.
//! - `VICTORY_DLSS5_PRESET`: `0` (default), `1` (large), `2` (small).

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::dlss5_runtime::{self, LogFn};

// The runtime's C interface (`runtime/include/dlss5nr.h`).
#[repr(C)]
struct CreateInfo {
    struct_size: u32,
    device: *mut c_void,
    runtime_dir: *const u16,
    snippet_path: *const u16,
    data_dir: *const u16,
    log: Option<LogFn>,
    log_user: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Settings {
    struct_size: u32,
    enabled: i32,
    resolution_scale: f32,
    style: i32,
    intensity: f32,
    local_tone: f32,
    local_structure: f32,
    skin_structure: f32,
    detail_strength: f32,
    max_ratio: f32,
    max_age: i32,
    encoding: i32,
    colour_strength: f32,
    exposure_mode: i32,
    exposure: f32,
    composition: i32,
    follow_motion: i32,
    network_history: i32,
    show_tracking: i32,
    passes: i32,
    keep_local_tone: i32,
    blend_frames: i32,
    network_preset: i32,
}

#[repr(C)]
struct Frame {
    struct_size: u32,
    command_list: *mut c_void,
    input: *mut c_void,
    input_state: u32,
    output: *mut c_void,
    output_state: u32,
    width: u32,
    height: u32,
    depth: *mut c_void,
    depth_state: u32,
    motion: *mut c_void,
    motion_state: u32,
    depth_width: u32,
    depth_height: u32,
    motion_width: u32,
    motion_height: u32,
    motion_scale_x: f32,
    motion_scale_y: f32,
    depth_inverted: i32,
    exposure: *mut c_void,
    exposure_state: u32,
    pre_exposure: f32,
    hdr: i32,
    reset: i32,
}

#[repr(C)]
struct Status {
    struct_size: u32,
    state: i32,
    message: [u8; 256],
    network_width: u32,
    network_height: u32,
    evaluation_ms: f32,
    evaluations_per_second: f32,
    result_age: u32,
    native_kernels: u32,
    results: u32,
    result_latency: u32,
}

type CreateFn = unsafe extern "C" fn(*const CreateInfo, *mut *mut c_void) -> i32;
type DefaultsFn = unsafe extern "C" fn(*mut Settings);
type SetFn = unsafe extern "C" fn(*mut c_void, *const Settings);
type ProcessFn = unsafe extern "C" fn(*mut c_void, *const Frame) -> i32;
type ProcessQueueFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *const Frame) -> i32;
type PresentFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type StatusFn = unsafe extern "C" fn(*mut c_void, *mut Status);

struct Api {
    create: CreateFn,
    defaults: DefaultsFn,
    set: SetFn,
    process: ProcessFn,
    process_queue: Option<ProcessQueueFn>,
    present: PresentFn,
    status: StatusFn,
}

/// Live-editable settings for DLSS 5 Neural Rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    /// Network resolution scale (`0.0` = off, `0.25..=1.0`).
    pub scale: f32,
    /// `true` = linear/sync (`dlss5nr_process_queue`), `false` = async (`dlss5nr_process`).
    pub sync_mode: bool,
    /// `0` Default, `1` Natural, `2` Cinematic.
    pub style: i32,
    /// Detail strength (`0.0..=2.0`, default `1.0`).
    pub detail_strength: f32,
    /// Follow scene motion vectors in async mode.
    pub follow_motion: bool,
    /// Network preset (`0` Default, `1` Large, `2` Small/Fast).
    pub network_preset: i32,
    /// Async cross-fade blend frames (`0..=8`, default `4`).
    pub blend_frames: i32,
}

/// Latest status snapshot for the overlay UI.
#[derive(Clone, Debug)]
pub struct StatusSnapshot {
    pub state: i32,
    pub message: String,
    pub network_size: (u32, u32),
    pub evaluation_ms: f32,
    pub evaluations_per_second: f32,
    pub result_age: u32,
    pub native_kernels: u32,
    pub results: u32,
    pub result_latency: u32,
    pub in_frame: bool,
}

/// Scene guides for in-frame post-upscale neural rendering.
pub struct InFrameInputs {
    pub color: (ID3D12Resource, u32),
    pub size: [u32; 2],
    pub depth: (ID3D12Resource, u32, [u32; 2]),
    pub motion: (ID3D12Resource, u32, [u32; 2]),
    pub motion_scale: [f32; 2],
    pub depth_inverted: bool,
    pub exposure: Option<(ID3D12Resource, u32)>,
    pub pre_exposure: f32,
    pub hdr: bool,
    pub reset: bool,
}

struct Live {
    context: usize,
    base_defaults: Settings,
    applied_gen: u64,
    output: Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)>,
    copy_alloc: Option<ID3D12CommandAllocator>,
    copy_list: Option<ID3D12GraphicsCommandList>,
}

// SAFETY: the runtime's context and helper objects are accessed strictly under `LIVE`.
unsafe impl Send for Live {}

static API: OnceLock<Option<Api>> = OnceLock::new();
static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static REFUSED: AtomicBool = AtomicBool::new(false);
static CONFIG: OnceLock<Mutex<Config>> = OnceLock::new();
static CONFIG_GEN: AtomicU64 = AtomicU64::new(1);
static LAST_IN_FRAME: Mutex<Option<Instant>> = Mutex::new(None);
/// Latched true once in-frame HDR post-upscale NR has run in this session.
/// Prevents present-time SDR (`RGBA8`) fallback during pause/menu frames from
/// thrashing the DLSS 5 runtime's HDR↔SDR encoding state and causing flicker.
static IN_FRAME_SEEN: AtomicBool = AtomicBool::new(false);
static LAST_STATUS: Mutex<Option<StatusSnapshot>> = Mutex::new(None);

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

fn parse_style(s: &str) -> Option<i32> {
    match s.trim().to_ascii_lowercase().as_str() {
        "0" | "default" => Some(0),
        "1" | "natural" => Some(1),
        "2" | "cinematic" => Some(2),
        _ => None,
    }
}

fn parse_scale(s: &str) -> Option<f32> {
    let v = s.trim().parse::<f32>().ok()?;
    Some(if v <= 0.0 { 0.0 } else { v.clamp(0.25, 1.0) })
}

fn config_cell() -> &'static Mutex<Config> {
    CONFIG.get_or_init(|| {
        let scale = std::env::var("VICTORY_DLSS5")
            .ok()
            .and_then(|v| parse_scale(&v))
            .or_else(|| crate::overlay::saved("dlss5_scale").and_then(|v| parse_scale(&v)))
            .unwrap_or(0.0);
        let sync_mode = std::env::var("VICTORY_DLSS5_MODE")
            .ok()
            .or_else(|| crate::overlay::saved("dlss5_mode"))
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "sync" | "linear" | "1"));
        let style = std::env::var("VICTORY_DLSS5_STYLE")
            .ok()
            .and_then(|v| parse_style(&v))
            .or_else(|| crate::overlay::saved("dlss5_style").and_then(|v| parse_style(&v)))
            .unwrap_or(0);
        let detail_strength = std::env::var("VICTORY_DLSS5_STRENGTH")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .or_else(|| crate::overlay::saved("dlss5_strength").and_then(|v| v.trim().parse::<f32>().ok()))
            .map_or(1.0, |v| v.clamp(0.0, 2.0));
        let follow_motion = std::env::var("VICTORY_DLSS5_FOLLOW_MOTION")
            .ok()
            .or_else(|| crate::overlay::saved("dlss5_follow_motion"))
            .map_or(true, |v| v.trim() != "0");
        let network_preset = std::env::var("VICTORY_DLSS5_PRESET")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .or_else(|| crate::overlay::saved("dlss5_preset").and_then(|v| v.trim().parse::<i32>().ok()))
            .map_or(0, |v| v.clamp(0, 2));
        let blend_frames = std::env::var("VICTORY_DLSS5_BLEND_FRAMES")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .or_else(|| crate::overlay::saved("dlss5_blend").and_then(|v| v.trim().parse::<i32>().ok()))
            .map_or(4, |v| v.clamp(0, 8));
        Mutex::new(Config {
            scale,
            sync_mode,
            style,
            detail_strength,
            follow_motion,
            network_preset,
            blend_frames,
        })
    })
}

/// Returns the current live DLSS 5 Neural Rendering configuration.
pub fn config() -> Config {
    *config_cell().lock().unwrap_or_else(|e| e.into_inner())
}

/// Updates the live DLSS 5 Neural Rendering configuration (takes effect on the next frame).
pub fn set_config(cfg: Config) {
    let mut guard = config_cell().lock().unwrap_or_else(|e| e.into_inner());
    let next = Config {
        scale: if cfg.scale <= 0.0 { 0.0 } else { cfg.scale.clamp(0.25, 1.0) },
        sync_mode: cfg.sync_mode,
        style: cfg.style.clamp(0, 2),
        detail_strength: cfg.detail_strength.clamp(0.0, 2.0),
        follow_motion: cfg.follow_motion,
        network_preset: cfg.network_preset.clamp(0, 2),
        blend_frames: cfg.blend_frames.clamp(0, 8),
    };
    if *guard != next {
        *guard = next;
        CONFIG_GEN.fetch_add(1, Relaxed);
    }
}

/// The network's resolution scale (`0.0` when off).
pub fn scale() -> f32 {
    config().scale
}

/// Whether DLSS 5 Neural Rendering is currently enabled and not refused.
pub fn on() -> bool {
    scale() > 0.0 && !REFUSED.load(Relaxed)
}

/// Whether linear/sync mode (`dlss5nr_process_queue`) is selected.
pub fn sync_mode() -> bool {
    config().sync_mode
}

/// Whether DLSS 5 Neural Rendering previously failed to start this run.
pub fn refused() -> bool {
    REFUSED.load(Relaxed)
}

/// Latest status snapshot for the F1 overlay / F3 HUD.
pub fn status() -> Option<StatusSnapshot> {
    LAST_STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether in-frame neural rendering has run in this session (suppresses
/// present-time SDR fallback to avoid HDR↔SDR encoding thrash on pause/menus).
pub(crate) fn in_frame_recent() -> bool {
    IN_FRAME_SEEN.load(Relaxed)
        || LAST_IN_FRAME
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
}

fn note_in_frame() {
    IN_FRAME_SEEN.store(true, Relaxed);
    *LAST_IN_FRAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

fn api() -> Option<&'static Api> {
    API.get_or_init(|| {
        // SAFETY: exported signatures match `runtime/include/dlss5nr.h`.
        unsafe {
            Some(Api {
                create: dlss5_runtime::symbol(c"dlss5nr_create")?,
                defaults: dlss5_runtime::symbol(c"dlss5nr_default_settings")?,
                set: dlss5_runtime::symbol(c"dlss5nr_set_settings")?,
                process: dlss5_runtime::symbol(c"dlss5nr_process")?,
                process_queue: dlss5_runtime::symbol(c"dlss5nr_process_queue"),
                present: dlss5_runtime::symbol(c"dlss5nr_present")?,
                status: dlss5_runtime::symbol(c"dlss5nr_get_status")?,
            })
        }
    })
    .as_ref()
}

fn build_settings(base: Settings, cfg: Config) -> Settings {
    let mut s = base;
    s.struct_size = size_of::<Settings>() as u32;
    s.enabled = i32::from(cfg.scale > 0.0);
    s.resolution_scale = if cfg.scale > 0.0 { cfg.scale.clamp(0.25, 1.0) } else { 0.5 };
    s.style = cfg.style.clamp(0, 2);
    s.detail_strength = cfg.detail_strength.clamp(0.0, 2.0);
    s.follow_motion = i32::from(cfg.follow_motion);
    s.network_preset = cfg.network_preset.clamp(0, 2);
    // Smoothly cross-fade new async results to avoid visible flicker when the
    // network finishes a new evaluation.
    s.blend_frames = if cfg.sync_mode { 0 } else { cfg.blend_frames.clamp(0, 8) };

    if let Some(v) = env_f32("VICTORY_DLSS5_INTENSITY") {
        s.intensity = v.clamp(0.0, 1.0);
    }
    if let Some(v) = env_f32("VICTORY_DLSS5_LOCAL_TONE") {
        s.local_tone = v.clamp(0.0, 1.0);
    }
    if let Some(v) = env_f32("VICTORY_DLSS5_LOCAL_STRUCTURE") {
        s.local_structure = v.clamp(0.0, 1.0);
    }
    if let Some(v) = env_f32("VICTORY_DLSS5_COLOUR_STRENGTH") {
        s.colour_strength = v.clamp(0.0, 4.0);
    }
    if let Some(v) = env_i32("VICTORY_DLSS5_HISTORY") {
        s.network_history = i32::from(v != 0);
    }
    s
}

fn env_f32(name: &str) -> Option<f32> {
    std::env::var(name).ok().and_then(|v| v.trim().parse::<f32>().ok())
}

fn env_i32(name: &str) -> Option<i32> {
    std::env::var(name).ok().and_then(|v| v.trim().parse::<i32>().ok())
}

fn start(device: &ID3D12Device) -> Option<Live> {
    let api = api()?;
    dlss5_runtime::ensure_arch_env();
    let d = dlss5_runtime::dir();
    let dw = dlss5_runtime::wide(&d);
    let info = CreateInfo {
        struct_size: size_of::<CreateInfo>() as u32,
        device: device.as_raw(),
        runtime_dir: dw.as_ptr(),
        snippet_path: null(),
        data_dir: null(),
        log: Some(dlss5_runtime::log_nr),
        log_user: null_mut(),
    };
    let mut context = null_mut();
    // SAFETY: live device and stack-allocated create info / wide string.
    if unsafe { (api.create)(&info, &mut context) } != 0 || context.is_null() {
        tracing::warn!(dir = %d.display(), "DLSS 5 neural rendering: the runtime refused to start; off");
        return None;
    }
    let mut defaults: Settings = unsafe { std::mem::zeroed() };
    defaults.struct_size = size_of::<Settings>() as u32;
    // SAFETY: fills runtime defaults.
    unsafe { (api.defaults)(&mut defaults) };

    let cfg = config();
    let cfg_gen = CONFIG_GEN.load(Relaxed);
    let settings = build_settings(defaults, cfg);
    // SAFETY: live context and settings.
    unsafe { (api.set)(context, &settings) };
    tracing::info!(
        dir = %d.display(),
        scale = cfg.scale,
        mode = if cfg.sync_mode { "sync" } else { "async" },
        style = cfg.style,
        strength = cfg.detail_strength,
        follow_motion = cfg.follow_motion,
        "DLSS 5 neural rendering: runtime started (network loads asynchronously)"
    );
    Some(Live {
        context: context as usize,
        base_defaults: defaults,
        applied_gen: cfg_gen,
        output: None,
        copy_alloc: None,
        copy_list: None,
    })
}

fn sync_settings(live: &mut Live, api: &Api) {
    let cfg_gen = CONFIG_GEN.load(Relaxed);
    if live.applied_gen == cfg_gen {
        return;
    }
    let cfg = config();
    let settings = build_settings(live.base_defaults, cfg);
    // SAFETY: live context under `LIVE`.
    unsafe { (api.set)(live.context as *mut c_void, &settings) };
    live.applied_gen = cfg_gen;
}

/// Allocates or reuses the intermediate UAV output texture of `(size, format)`.
fn output(device: &ID3D12Device, live: &mut Live, size: (u32, u32), format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    if let Some((t, s, f)) = &live.output
        && *s == size
        && *f == format
    {
        return Some(t.clone());
    }
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: creating a plain 2D UAV texture on the host device.
    let made = unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut texture,
        )
    };
    if let Err(e) = made {
        once!(warn, error = %e, format = format.0, "DLSS 5 neural rendering: no texture for the result; off");
        REFUSED.store(true, Relaxed);
        return None;
    }
    let texture = texture?;
    live.output = Some((texture.clone(), size, format));
    Some(texture)
}

fn barrier(resource: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: std::mem::ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// Records in-frame post-upscale DLSS 5 Neural Rendering (async mode) directly
/// onto the title's command list, with full depth, motion vectors, and exposure,
/// then copies the enhanced result back into `inputs.color`.
///
/// Returns `true` if recorded.
pub fn record_in_frame(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    inputs: &InFrameInputs,
) -> bool {
    if !on() || sync_mode() {
        return false;
    }
    let Some(api) = api() else {
        REFUSED.store(true, Relaxed);
        return false;
    };
    let mut guard = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        match start(device) {
            Some(live) => *guard = Some(live),
            None => {
                REFUSED.store(true, Relaxed);
                return false;
            }
        }
    }
    let live = guard.as_mut().unwrap();
    sync_settings(live, api);

    // SAFETY: live texture.
    let desc = unsafe { inputs.color.0.GetDesc() };
    let size = (inputs.size[0], inputs.size[1]);
    let Some(out) = output(device, live, size, desc.Format) else {
        return false;
    };

    let (exp_ptr, exp_state) = match &inputs.exposure {
        Some((r, s)) => (r.as_raw(), *s),
        None => (null_mut(), 0),
    };
    let frame = Frame {
        struct_size: size_of::<Frame>() as u32,
        command_list: list.as_raw(),
        input: inputs.color.0.as_raw(),
        input_state: inputs.color.1,
        output: out.as_raw(),
        output_state: 0, // D3D12_RESOURCE_STATE_COMMON
        width: size.0,
        height: size.1,
        depth: inputs.depth.0.as_raw(),
        depth_state: inputs.depth.1,
        motion: inputs.motion.0.as_raw(),
        motion_state: inputs.motion.1,
        depth_width: inputs.depth.2[0],
        depth_height: inputs.depth.2[1],
        motion_width: inputs.motion.2[0],
        motion_height: inputs.motion.2[1],
        motion_scale_x: inputs.motion_scale[0],
        motion_scale_y: inputs.motion_scale[1],
        depth_inverted: i32::from(inputs.depth_inverted),
        exposure: exp_ptr,
        exposure_state: exp_state,
        pre_exposure: if inputs.pre_exposure > 0.0 { inputs.pre_exposure } else { 1.0 },
        hdr: i32::from(inputs.hdr),
        reset: i32::from(inputs.reset),
    };

    // SAFETY: live context, open command list, live resources in reported states.
    let code = unsafe { (api.process)(live.context as *mut c_void, &frame) };
    if code != 0 {
        once!(warn, code, "DLSS 5 neural rendering (in-frame): a frame was refused");
        return false;
    }

    // Copy enhanced result `out` (in COMMON) back into `inputs.color` (in `inputs.color.1`).
    let color_state = D3D12_RESOURCE_STATES(inputs.color.1 as i32);
    // SAFETY: open command list and live textures; transitions are balanced.
    unsafe {
        let mut pre = Vec::with_capacity(2);
        pre.push(barrier(&out, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE));
        if color_state != D3D12_RESOURCE_STATE_COPY_DEST {
            pre.push(barrier(&inputs.color.0, color_state, D3D12_RESOURCE_STATE_COPY_DEST));
        }
        list.ResourceBarrier(&pre);
        list.CopyResource(&inputs.color.0, &out);
        let mut post = Vec::with_capacity(2);
        post.push(barrier(&out, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON));
        if color_state != D3D12_RESOURCE_STATE_COPY_DEST {
            post.push(barrier(&inputs.color.0, D3D12_RESOURCE_STATE_COPY_DEST, color_state));
        }
        list.ResourceBarrier(&post);
    }
    note_in_frame();
    true
}

/// Builds a [`crate::host::QueueHook`] for in-frame linear/sync DLSS 5 Neural
/// Rendering (`dlss5nr_process_queue`), running on the drawing queue with full
/// depth, motion vectors, and exposure, then copying the result back into
/// `inputs.color`.
pub fn prepare_in_frame_sync_hook(
    device: &ID3D12Device,
    inputs: InFrameInputs,
) -> Option<crate::host::QueueHook> {
    if !on() || !sync_mode() {
        return None;
    }
    let runtime_api = api()?;
    let process_queue = runtime_api.process_queue?;
    let dev = device.clone();
    note_in_frame();
    Some(Box::new(move |queue: &ID3D12CommandQueue| {
        let mut guard = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            match start(&dev) {
                Some(live) => *guard = Some(live),
                None => {
                    REFUSED.store(true, Relaxed);
                    return;
                }
            }
        }
        let live = guard.as_mut().unwrap();
        sync_settings(live, runtime_api);

        // SAFETY: live texture.
        let desc = unsafe { inputs.color.0.GetDesc() };
        let size = (inputs.size[0], inputs.size[1]);
        let Some(out) = output(&dev, live, size, desc.Format) else {
            return;
        };
        let (exp_ptr, exp_state) = match &inputs.exposure {
            Some((r, s)) => (r.as_raw(), *s),
            None => (null_mut(), 0),
        };
        let frame = Frame {
            struct_size: size_of::<Frame>() as u32,
            command_list: null_mut(),
            input: inputs.color.0.as_raw(),
            input_state: inputs.color.1,
            output: out.as_raw(),
            output_state: 0,
            width: size.0,
            height: size.1,
            depth: inputs.depth.0.as_raw(),
            depth_state: inputs.depth.1,
            motion: inputs.motion.0.as_raw(),
            motion_state: inputs.motion.1,
            depth_width: inputs.depth.2[0],
            depth_height: inputs.depth.2[1],
            motion_width: inputs.motion.2[0],
            motion_height: inputs.motion.2[1],
            motion_scale_x: inputs.motion_scale[0],
            motion_scale_y: inputs.motion_scale[1],
            depth_inverted: i32::from(inputs.depth_inverted),
            exposure: exp_ptr,
            exposure_state: exp_state,
            pre_exposure: if inputs.pre_exposure > 0.0 { inputs.pre_exposure } else { 1.0 },
            hdr: i32::from(inputs.hdr),
            reset: i32::from(inputs.reset),
        };
        // SAFETY: live context, direct queue at boundary, live resources.
        let code = unsafe { process_queue(live.context as *mut c_void, queue.as_raw(), &frame) };
        if code != 0 {
            once!(warn, code, "DLSS 5 neural rendering (sync in-frame): a frame was refused");
            return;
        }
        // Copy `out` back into `inputs.color` on the queue using a tiny dedicated list.
        if live.copy_alloc.is_none() {
            // SAFETY: creating a direct command allocator and list.
            let made: windows::core::Result<_> = unsafe {
                (|| {
                    let alloc: ID3D12CommandAllocator = dev.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                    let cl: ID3D12GraphicsCommandList = dev.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)?;
                    cl.Close()?;
                    Ok((alloc, cl))
                })()
            };
            if let Ok((a, l)) = made {
                live.copy_alloc = Some(a);
                live.copy_list = Some(l);
            }
        }
        if let (Some(alloc), Some(cl)) = (&live.copy_alloc, &live.copy_list) {
            let color_state = D3D12_RESOURCE_STATES(inputs.color.1 as i32);
            // SAFETY: recording and submitting the copy-back list on the direct queue.
            unsafe {
                if alloc.Reset().is_ok() && cl.Reset(alloc, None).is_ok() {
                    let mut pre = Vec::with_capacity(2);
                    pre.push(barrier(&out, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE));
                    if color_state != D3D12_RESOURCE_STATE_COPY_DEST {
                        pre.push(barrier(&inputs.color.0, color_state, D3D12_RESOURCE_STATE_COPY_DEST));
                    }
                    cl.ResourceBarrier(&pre);
                    cl.CopyResource(&inputs.color.0, &out);
                    let mut post = Vec::with_capacity(2);
                    post.push(barrier(&out, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON));
                    if color_state != D3D12_RESOURCE_STATE_COPY_DEST {
                        post.push(barrier(&inputs.color.0, D3D12_RESOURCE_STATE_COPY_DEST, color_state));
                    }
                    cl.ResourceBarrier(&post);
                    if cl.Close().is_ok()
                        && let Ok(cmd) = cl.cast::<ID3D12CommandList>()
                    {
                        queue.ExecuteCommandLists(&[Some(cmd)]);
                    }
                }
            }
        }
    }))
}

/// Present-time fallback (async mode): records the presented picture `input`
/// through the network on `list`; returns the enhanced texture (in COMMON
/// state) to present in its place, or `None` if in-frame NR already ran or
/// NR is off/refused.
pub(crate) fn record(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    input: &ID3D12Resource,
    state: u32,
    size: (u32, u32),
    format: DXGI_FORMAT,
) -> Option<ID3D12Resource> {
    if !on() || sync_mode() || in_frame_recent() {
        return None;
    }
    let Some(api) = api() else {
        REFUSED.store(true, Relaxed);
        return None;
    };
    let mut guard = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        match start(device) {
            Some(live) => *guard = Some(live),
            None => {
                REFUSED.store(true, Relaxed);
                return None;
            }
        }
    }
    let live = guard.as_mut()?;
    sync_settings(live, api);
    let out = output(device, live, size, format)?;
    let frame = Frame {
        struct_size: size_of::<Frame>() as u32,
        command_list: list.as_raw(),
        input: input.as_raw(),
        input_state: state,
        output: out.as_raw(),
        output_state: 0,
        width: size.0,
        height: size.1,
        depth: null_mut(),
        depth_state: 0,
        motion: null_mut(),
        motion_state: 0,
        depth_width: 0,
        depth_height: 0,
        motion_width: 0,
        motion_height: 0,
        motion_scale_x: 1.0,
        motion_scale_y: 1.0,
        depth_inverted: 0,
        exposure: null_mut(),
        exposure_state: 0,
        pre_exposure: 1.0,
        hdr: i32::from(matches!(format, DXGI_FORMAT_R16G16B16A16_FLOAT)),
        reset: 0,
    };
    // SAFETY: live context, open list, live textures in given states.
    let code = unsafe { (api.process)(live.context as *mut c_void, &frame) };
    if code != 0 {
        once!(warn, code, "DLSS 5 neural rendering: a frame was refused; shown without it");
        return None;
    }
    Some(out)
}

/// Present-time fallback (linear/sync mode): runs `dlss5nr_process_queue`
/// directly on `queue` when no in-frame pass ran.
pub(crate) fn record_queue(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    input: &ID3D12Resource,
    state: u32,
    size: (u32, u32),
    format: DXGI_FORMAT,
) -> Option<ID3D12Resource> {
    if !on() || !sync_mode() || in_frame_recent() {
        return None;
    }
    let Some(api) = api() else {
        REFUSED.store(true, Relaxed);
        return None;
    };
    let process_queue = api.process_queue?;
    let mut guard = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        match start(device) {
            Some(live) => *guard = Some(live),
            None => {
                REFUSED.store(true, Relaxed);
                return None;
            }
        }
    }
    let live = guard.as_mut()?;
    sync_settings(live, api);
    let out = output(device, live, size, format)?;
    let frame = Frame {
        struct_size: size_of::<Frame>() as u32,
        command_list: null_mut(),
        input: input.as_raw(),
        input_state: state,
        output: out.as_raw(),
        output_state: 0,
        width: size.0,
        height: size.1,
        depth: null_mut(),
        depth_state: 0,
        motion: null_mut(),
        motion_state: 0,
        depth_width: 0,
        depth_height: 0,
        motion_width: 0,
        motion_height: 0,
        motion_scale_x: 1.0,
        motion_scale_y: 1.0,
        depth_inverted: 0,
        exposure: null_mut(),
        exposure_state: 0,
        pre_exposure: 1.0,
        hdr: i32::from(matches!(format, DXGI_FORMAT_R16G16B16A16_FLOAT)),
        reset: 0,
    };
    // SAFETY: live context, direct queue, live textures in given states.
    let code = unsafe { process_queue(live.context as *mut c_void, queue.as_raw(), &frame) };
    if code != 0 {
        once!(warn, code, "DLSS 5 neural rendering (sync): a frame was refused; shown without it");
        return None;
    }
    Some(out)
}

/// After the present: notifies the runtime that all work for this frame has
/// been submitted to `queue`, and periodically refreshes status telemetry.
pub(crate) fn presented(queue: &ID3D12CommandQueue) {
    let guard = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(live) = guard.as_ref() else { return };
    let Some(api) = api() else { return };
    // SAFETY: live context and the queue the lists went to.
    unsafe { (api.present)(live.context as *mut c_void, queue.as_raw()) };

    static LAST_POLL: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last_poll = LAST_POLL.lock().unwrap_or_else(|e| e.into_inner());
    if last_poll.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
        *last_poll = Some(Instant::now());
        let mut st: Status = unsafe { std::mem::zeroed() };
        st.struct_size = size_of::<Status>() as u32;
        // SAFETY: live context.
        unsafe { (api.status)(live.context as *mut c_void, &mut st) };
        let msg_len = st.message.iter().position(|&b| b == 0).unwrap_or(st.message.len());
        let message = String::from_utf8_lossy(&st.message[..msg_len]).into_owned();
        let snap = StatusSnapshot {
            state: st.state,
            message: message.clone(),
            network_size: (st.network_width, st.network_height),
            evaluation_ms: st.evaluation_ms,
            evaluations_per_second: st.evaluations_per_second,
            result_age: st.result_age,
            native_kernels: st.native_kernels,
            results: st.results,
            result_latency: st.result_latency,
            in_frame: in_frame_recent(),
        };
        *LAST_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);

        static LAST_LOG: Mutex<Option<Instant>> = Mutex::new(None);
        let mut last_log = LAST_LOG.lock().unwrap_or_else(|e| e.into_inner());
        if last_log.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
            *last_log = Some(Instant::now());
            tracing::info!(
                state = st.state,
                message,
                network = ?(st.network_width, st.network_height),
                evaluation_ms = st.evaluation_ms,
                evaluations_per_second = st.evaluations_per_second,
                results = st.results,
                native_kernels = st.native_kernels,
                in_frame = in_frame_recent(),
                "DLSS 5 neural rendering: status"
            );
        }
        if st.state == 2 {
            REFUSED.store(true, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_and_scale_parsing() {
        assert_eq!(parse_style("default"), Some(0));
        assert_eq!(parse_style("Natural"), Some(1));
        assert_eq!(parse_style("2"), Some(2));
        assert_eq!(parse_style("bad"), None);

        assert_eq!(parse_scale("0"), Some(0.0));
        assert_eq!(parse_scale("0.1"), Some(0.25));
        assert_eq!(parse_scale("0.5"), Some(0.5));
        assert_eq!(parse_scale("1.5"), Some(1.0));
    }
}
