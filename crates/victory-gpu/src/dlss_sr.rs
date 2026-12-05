//! NVIDIA DLSS 5 Super Resolution (`nvngx_dlss.dll`) on AMD Radeon GPUs,
//! through RedDukeDev's `dlss5nr_runtime.dll` (`dlss5nr_upscaler_*`,
//! github.com/RedDukeDev/dlss5-nr-amd-custom, MIT) over ZLUDA.
//!
//! Runs in place of AMD FidelityFX inside `victory_hle::modules::fidelityfx`
//! when enabled via:
//! - `VICTORY_DLSS_SR=1` (or a preset name: `j`, `k`, `l`, `m`, or `0` to force off), or
//! - `VICTORY_FSR_VERSION=5` / `dlss` / `dlss5`, or
//! - selecting **DLSS 5 SR** live in the F1 overlay menu (or launcher).
//!
//! Additional environment variables:
//! - `VICTORY_DLSS5_DIR`: folder holding `dlss5nr_runtime.dll`, `nvngx_dlss.dll`,
//!   `zluda\`, `kernels\`, `cache\` (defaults to `dlss5nr` or `OptiScaler\dlss5nr`
//!   beside `victory.exe`).
//! - `VICTORY_DLSS_SR_PRESET`: `0`/`auto`, `j` (10), `k` (11), `l` (12), `m` (13).
//! - `VICTORY_DLSS_SR_SHARPNESS`: `0.0..=1.0` (overrides title sharpness when set).
//!
//! Because `dlss5nr_upscaler_evaluate` executes on the D3D12 command queue
//! (submitting its own format conversions, HIP/ZLUDA network evaluation, and
//! GPU fence sync), `victory_gpu::external::record_with_split` splits the
//! title's command list right at the upscaler dispatch and runs evaluation on
//! the drawing queue between the two halves.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device, ID3D12Resource};
use windows::core::Interface;

use crate::dlss5_runtime::{self, LogFn};

const UPSCALER_SUPER_RESOLUTION: i32 = 0;

// `enum dlss5nr_upscaler_flags` from dlss5nr.h
const FLAG_HDR: u32 = 1;
const FLAG_MOTION_LOW_RES: u32 = 2;
const FLAG_MOTION_JITTERED: u32 = 4;
const FLAG_DEPTH_INVERTED: u32 = 8;
const FLAG_AUTO_EXPOSURE: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Dlss5nrResource {
    resource: *mut c_void,
    state: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Dlss5nrPoint {
    x: u32,
    y: u32,
}

#[repr(C)]
struct Dlss5nrUpscalerCreateInfo {
    struct_size: u32,
    device: *mut c_void,
    kind: i32,
    runtime_dir: *const u16,
    snippet_path: *const u16,
    data_dir: *const u16,
    log: Option<LogFn>,
    log_user: *mut c_void,
    render_width: u32,
    render_height: u32,
    output_width: u32,
    output_height: u32,
    flags: u32,
    quality: i32,
    preset: i32,
}

#[repr(C)]
struct Dlss5nrUpscalerFrame {
    struct_size: u32,
    color: Dlss5nrResource,
    depth: Dlss5nrResource,
    motion: Dlss5nrResource,
    output: Dlss5nrResource,
    diffuse_albedo: Dlss5nrResource,
    specular_albedo: Dlss5nrResource,
    normals: Dlss5nrResource,
    roughness: Dlss5nrResource,
    hit_distance: Dlss5nrResource,
    jitter_x: f32,
    jitter_y: f32,
    motion_scale_x: f32,
    motion_scale_y: f32,
    pre_exposure: f32,
    exposure_scale: f32,
    sharpness: f32,
    reset: i32,
    world_to_view: *const f32,
    view_to_clip: *const f32,
    exposure: Dlss5nrResource,
    reactive_mask: Dlss5nrResource,
    transparency_mask: Dlss5nrResource,
    render_width: u32,
    render_height: u32,
    color_origin: Dlss5nrPoint,
    depth_origin: Dlss5nrPoint,
    motion_origin: Dlss5nrPoint,
    guide_origin: Dlss5nrPoint,
    mask_origin: Dlss5nrPoint,
    output_origin: Dlss5nrPoint,
}

#[repr(C)]
struct Dlss5nrUpscalerStatus {
    struct_size: u32,
    message: [u8; 256],
    native_kernels: u32,
    evaluation_ms: f32,
    gpu_synchronised: i32,
}

type CreateFn = unsafe extern "C" fn(*const Dlss5nrUpscalerCreateInfo, *mut *mut c_void) -> i32;
type DestroyFn = unsafe extern "C" fn(*mut c_void);
type EvaluateFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *const Dlss5nrUpscalerFrame) -> i32;
type StatusFn = unsafe extern "C" fn(*mut c_void, *mut Dlss5nrUpscalerStatus);
type LastErrorFn = unsafe extern "C" fn() -> *const c_char;

struct Api {
    create: CreateFn,
    destroy: DestroyFn,
    evaluate: EvaluateFn,
    status: StatusFn,
    last_error: LastErrorFn,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    output: [u32; 2],
    flags: u32,
    quality: i32,
    preset: i32,
}

struct Live {
    handle: usize,
    key: Key,
}

// SAFETY: `handle` is an opaque runtime pointer accessed strictly under `LIVE`.
unsafe impl Send for Live {}

static API: OnceLock<Option<Api>> = OnceLock::new();
static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static REFUSED: AtomicBool = AtomicBool::new(false);
static PRESET_OVERRIDE: AtomicI32 = AtomicI32::new(-1);
static LAST_STATUS: Mutex<Option<StatusSnapshot>> = Mutex::new(None);
static EVAL_COUNT: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct StatusSnapshot {
    pub native_kernels: u32,
    pub evaluation_ms: f32,
    pub gpu_synchronised: bool,
    pub preset: i32,
}

/// Inputs for one DLSS 5 Super Resolution frame, with textures already
/// transitioned to their D3D12 resource states on the preceding command list.
pub struct DlssSrInputs {
    pub color: (ID3D12Resource, u32),
    pub depth: (ID3D12Resource, u32),
    pub motion: (ID3D12Resource, u32),
    pub output: (ID3D12Resource, u32),
    pub exposure: Option<(ID3D12Resource, u32)>,
    pub reactive_mask: Option<(ID3D12Resource, u32)>,
    pub transparency_mask: Option<(ID3D12Resource, u32)>,
    pub render_size: [u32; 2],
    pub output_size: [u32; 2],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub pre_exposure: f32,
    pub sharpness: f32,
    pub reset: bool,
    pub ffx_flags: u32,
}

fn api() -> Option<&'static Api> {
    API.get_or_init(|| {
        // SAFETY: exported signatures match `runtime/include/dlss5nr.h`.
        unsafe {
            Some(Api {
                create: dlss5_runtime::symbol(c"dlss5nr_upscaler_create")?,
                destroy: dlss5_runtime::symbol(c"dlss5nr_upscaler_destroy")?,
                evaluate: dlss5_runtime::symbol(c"dlss5nr_upscaler_evaluate")?,
                status: dlss5_runtime::symbol(c"dlss5nr_upscaler_get_status")?,
                last_error: dlss5_runtime::symbol(c"dlss5nr_upscaler_last_error")?,
            })
        }
    })
    .as_ref()
}

/// Parses a preset string (`auto`/`0`, `j`/`10`, `k`/`11`, `l`/`12`, `m`/`13`, or `1..=13`).
pub fn parse_preset(s: &str) -> Option<i32> {
    let t = s.trim().to_ascii_lowercase();
    match t.as_str() {
        "0" | "auto" | "default" => Some(0),
        "a" => Some(1),
        "b" => Some(2),
        "c" => Some(3),
        "d" => Some(4),
        "e" => Some(5),
        "f" => Some(6),
        "j" => Some(10),
        "k" => Some(11),
        "l" => Some(12),
        "m" => Some(13),
        _ => t.parse::<i32>().ok().filter(|&n| (0..=13).contains(&n)),
    }
}

/// Human-readable label for a DLSS preset number.
pub fn preset_label(preset: i32) -> &'static str {
    match preset {
        0 => "Auto",
        10 => "Preset J",
        11 => "Preset K",
        12 => "Preset L",
        13 => "Preset M",
        _ => "Custom",
    }
}

/// Initial preset from environment or saved overlay setting.
fn initial_preset() -> i32 {
    static INIT: OnceLock<i32> = OnceLock::new();
    *INIT.get_or_init(|| {
        if let Ok(v) = std::env::var("VICTORY_DLSS_SR_PRESET")
            && let Some(p) = parse_preset(&v)
        {
            return p;
        }
        if let Ok(v) = std::env::var("VICTORY_DLSS_SR")
            && let Some(p) = parse_preset(&v)
            && p >= 10
        {
            return p;
        }
        if let Some(v) = crate::overlay::saved("dlss_sr_preset")
            && let Some(p) = parse_preset(&v)
        {
            return p;
        }
        // 0 = library default (Preset K on DLSS 4/5 transformer model)
        0
    })
}

/// Currently active DLSS Super Resolution preset.
pub fn preset() -> i32 {
    let over = PRESET_OVERRIDE.load(Relaxed);
    if over >= 0 { over } else { initial_preset() }
}

/// Changes the DLSS Super Resolution preset live (takes effect on the next frame).
pub fn set_preset(p: i32) {
    PRESET_OVERRIDE.store(p.clamp(0, 13), Relaxed);
}

/// Whether DLSS 5 Super Resolution was requested at startup (env or saved setting).
fn startup_requested() -> bool {
    static REQ: OnceLock<bool> = OnceLock::new();
    *REQ.get_or_init(|| {
        if let Ok(v) = std::env::var("VICTORY_DLSS_SR") {
            let t = v.trim().to_ascii_lowercase();
            return !matches!(t.as_str(), "" | "0" | "false" | "off" | "no");
        }
        if let Ok(v) = std::env::var("VICTORY_FSR_VERSION") {
            let t = v.trim().to_ascii_lowercase();
            if matches!(t.as_str(), "5" | "dlss" | "dlss5" | "dlss_sr") {
                return true;
            }
        }
        crate::overlay::saved("fsr_version").is_some_and(|v| v == "5")
    })
}

/// Whether DLSS 5 Super Resolution should serve the current upscaler dispatch.
pub fn active() -> bool {
    if REFUSED.load(Relaxed) {
        return false;
    }
    match crate::overlay::fsr_version_chosen() {
        Some(5) => true,
        Some(_) => false,
        None => startup_requested(),
    }
}

/// Whether DLSS 5 Super Resolution previously failed to initialize this run.
pub fn refused() -> bool {
    REFUSED.load(Relaxed)
}

/// Latest telemetry snapshot for the overlay / HUD.
pub fn status() -> Option<StatusSnapshot> {
    LAST_STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Converts FidelityFX creation flags to `dlss5nr_upscaler_flags`.
fn dlss_flags(ffx_flags: u32) -> u32 {
    let mut out = 0u32;
    if ffx_flags & (1 << 0) != 0 {
        out |= FLAG_HDR;
    }
    // FFX bit 1 is DISPLAY_RESOLUTION_MOTION_VECTORS; DLSS flag is the inverse (LOW_RES).
    if ffx_flags & (1 << 1) == 0 {
        out |= FLAG_MOTION_LOW_RES;
    }
    if ffx_flags & (1 << 2) != 0 {
        out |= FLAG_MOTION_JITTERED;
    }
    if ffx_flags & (1 << 3) != 0 {
        out |= FLAG_DEPTH_INVERTED;
    }
    if ffx_flags & (1 << 5) != 0 {
        out |= FLAG_AUTO_EXPOSURE;
    }
    out
}

/// Maps render/output dimensions to NVIDIA's `PerfQualityValue`.
fn quality_for(render: [u32; 2], output: [u32; 2]) -> i32 {
    if output[0] == 0 {
        return 1; // Balanced
    }
    let ratio = render[0] as f32 / output[0] as f32;
    if ratio >= 0.99 {
        5 // DLAA
    } else if ratio >= 0.62 {
        2 // MaxQuality
    } else if ratio >= 0.55 {
        1 // Balanced
    } else if ratio >= 0.45 {
        0 // MaxPerf
    } else {
        3 // UltraPerformance
    }
}

fn sharpness_override() -> Option<f32> {
    static S: OnceLock<Option<f32>> = OnceLock::new();
    *S.get_or_init(|| {
        std::env::var("VICTORY_DLSS_SR_SHARPNESS")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .map(|s| s.clamp(0.0, 1.0))
    })
}

fn last_error(api: &Api) -> String {
    // SAFETY: returns a thread-local C string owned by the runtime.
    unsafe {
        let p = (api.last_error)();
        if p.is_null() {
            String::new()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

/// Ensures the DLSS 5 Super Resolution upscaler is created for `inputs`, and
/// returns a [`crate::host::QueueHook`] that executes `dlss5nr_upscaler_evaluate`
/// on the drawing queue at the command-list split boundary.
///
/// Returns `None` if DLSS 5 SR is inactive or failed to initialize (caller
/// should fall back to FidelityFX).
pub fn prepare_hook(device: &ID3D12Device, inputs: DlssSrInputs) -> Option<(crate::host::QueueHook, i32)> {
    if !active() {
        return None;
    }
    let Some(api) = api() else {
        REFUSED.store(true, Relaxed);
        return None;
    };

    let flags = dlss_flags(inputs.ffx_flags);
    let quality = quality_for(inputs.render_size, inputs.output_size);
    let cur_preset = preset();
    let key = Key {
        output: inputs.output_size,
        flags,
        quality,
        preset: cur_preset,
    };

    // Ensure the upscaler instance exists and matches `key`.
    let mut need_reset = inputs.reset;
    {
        let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        let needs_create = match live.as_ref() {
            Some(l) if l.key == key => false,
            Some(_) => {
                // Drain in-flight GPU work before destroying the old upscaler.
                crate::external::finish_submitted();
                if let Some(old) = live.take() {
                    // SAFETY: GPU has finished all frames that used `old.handle`.
                    unsafe { (api.destroy)(old.handle as *mut c_void) };
                }
                need_reset = true;
                true
            }
            None => true,
        };
        if needs_create {
            dlss5_runtime::ensure_arch_env();
            let d = dlss5_runtime::dir();
            let dw = dlss5_runtime::wide(&d);
            let info = Dlss5nrUpscalerCreateInfo {
                struct_size: size_of::<Dlss5nrUpscalerCreateInfo>() as u32,
                device: device.as_raw(),
                kind: UPSCALER_SUPER_RESOLUTION,
                runtime_dir: dw.as_ptr(),
                snippet_path: null(),
                data_dir: null(),
                log: Some(dlss5_runtime::log_sr),
                log_user: null_mut(),
                render_width: inputs.render_size[0],
                render_height: inputs.render_size[1],
                output_width: inputs.output_size[0],
                output_height: inputs.output_size[1],
                flags,
                quality,
                preset: cur_preset,
            };
            let started = Instant::now();
            let mut handle = null_mut();
            // SAFETY: live device and stack-allocated create info / wide string.
            let code = crate::external::measured_card("DLSS 5 Super Resolution", || unsafe {
                (api.create)(&info, &mut handle)
            });
            if code != 0 || handle.is_null() {
                let err = last_error(api);
                tracing::warn!(
                    code,
                    error = %err,
                    dir = %d.display(),
                    render = ?inputs.render_size,
                    output = ?inputs.output_size,
                    preset = cur_preset,
                    "DLSS 5 super resolution: failed to initialize; falling back to FSR"
                );
                REFUSED.store(true, Relaxed);
                return None;
            }
            tracing::info!(
                render = ?inputs.render_size,
                output = ?inputs.output_size,
                quality,
                preset = preset_label(cur_preset),
                flags = format_args!("{flags:#x}"),
                seconds = started.elapsed().as_secs_f32(),
                "DLSS 5 super resolution: ready"
            );
            *live = Some(Live { handle: handle as usize, key });
            need_reset = true;
        }
    }

    let sharpness = sharpness_override().unwrap_or(inputs.sharpness);
    let hook: crate::host::QueueHook = Box::new(move |queue: &ID3D12CommandQueue| {
        let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(l) = live.as_ref() else { return };

        let to_res = |opt: &Option<(ID3D12Resource, u32)>| match opt {
            Some((r, s)) => Dlss5nrResource { resource: r.as_raw(), state: *s },
            None => Dlss5nrResource::default(),
        };

        let frame = Dlss5nrUpscalerFrame {
            struct_size: size_of::<Dlss5nrUpscalerFrame>() as u32,
            color: Dlss5nrResource { resource: inputs.color.0.as_raw(), state: inputs.color.1 },
            depth: Dlss5nrResource { resource: inputs.depth.0.as_raw(), state: inputs.depth.1 },
            motion: Dlss5nrResource { resource: inputs.motion.0.as_raw(), state: inputs.motion.1 },
            output: Dlss5nrResource { resource: inputs.output.0.as_raw(), state: inputs.output.1 },
            diffuse_albedo: Dlss5nrResource::default(),
            specular_albedo: Dlss5nrResource::default(),
            normals: Dlss5nrResource::default(),
            roughness: Dlss5nrResource::default(),
            hit_distance: Dlss5nrResource::default(),
            jitter_x: inputs.jitter[0],
            jitter_y: inputs.jitter[1],
            motion_scale_x: inputs.motion_scale[0],
            motion_scale_y: inputs.motion_scale[1],
            pre_exposure: if inputs.pre_exposure > 0.0 { inputs.pre_exposure } else { 1.0 },
            exposure_scale: 1.0,
            sharpness,
            reset: i32::from(need_reset),
            world_to_view: null(),
            view_to_clip: null(),
            exposure: to_res(&inputs.exposure),
            reactive_mask: to_res(&inputs.reactive_mask),
            transparency_mask: to_res(&inputs.transparency_mask),
            render_width: inputs.render_size[0],
            render_height: inputs.render_size[1],
            color_origin: Dlss5nrPoint::default(),
            depth_origin: Dlss5nrPoint::default(),
            motion_origin: Dlss5nrPoint::default(),
            guide_origin: Dlss5nrPoint::default(),
            mask_origin: Dlss5nrPoint::default(),
            output_origin: Dlss5nrPoint::default(),
        };

        // SAFETY: `l.handle` is live under `LIVE`; `queue` is the host direct
        // queue at a command-list boundary; all resources in `inputs` are held
        // alive by this closure and in the exact states reported.
        let code = unsafe { (api.evaluate)(l.handle as *mut c_void, queue.as_raw(), &frame) };
        if code != 0 {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!(code, "DLSS 5 super resolution: evaluate returned an error");
            });
            return;
        }

        let n = EVAL_COUNT.fetch_add(1, Relaxed) + 1;
        if n == 1 || n.is_multiple_of(60) {
            let mut st: Dlss5nrUpscalerStatus = unsafe { std::mem::zeroed() };
            st.struct_size = size_of::<Dlss5nrUpscalerStatus>() as u32;
            // SAFETY: `l.handle` is live under `LIVE`.
            unsafe { (api.status)(l.handle as *mut c_void, &mut st) };
            *LAST_STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(StatusSnapshot {
                native_kernels: st.native_kernels,
                evaluation_ms: st.evaluation_ms,
                gpu_synchronised: st.gpu_synchronised != 0,
                preset: l.key.preset,
            });
            if n == 1 || n == 60 {
                tracing::info!(
                    frame = n,
                    evaluation_ms = st.evaluation_ms,
                    native_kernels = st.native_kernels,
                    gpu_synchronised = st.gpu_synchronised != 0,
                    preset = preset_label(l.key.preset),
                    "DLSS 5 super resolution: evaluation status"
                );
            }
        }
    });

    Some((hook, cur_preset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_parsing_and_labels() {
        assert_eq!(parse_preset("auto"), Some(0));
        assert_eq!(parse_preset("0"), Some(0));
        assert_eq!(parse_preset("j"), Some(10));
        assert_eq!(parse_preset("K"), Some(11));
        assert_eq!(parse_preset("l"), Some(12));
        assert_eq!(parse_preset("M"), Some(13));
        assert_eq!(parse_preset("11"), Some(11));
        assert_eq!(parse_preset("99"), None);
        assert_eq!(preset_label(0), "Auto");
        assert_eq!(preset_label(11), "Preset K");
        assert_eq!(preset_label(13), "Preset M");
    }

    #[test]
    fn ffx_flags_translation() {
        // HDR + display-res motion vectors + inverted depth + auto exposure
        let ffx = (1 << 0) | (1 << 1) | (1 << 3) | (1 << 5);
        assert_eq!(dlss_flags(ffx), FLAG_HDR | FLAG_DEPTH_INVERTED | FLAG_AUTO_EXPOSURE);

        // HDR + low-res (bit 1 clear) + jittered motion vectors
        let ffx_low = (1 << 0) | (1 << 2);
        assert_eq!(dlss_flags(ffx_low), FLAG_HDR | FLAG_MOTION_LOW_RES | FLAG_MOTION_JITTERED);
    }

    #[test]
    fn quality_mapping() {
        assert_eq!(quality_for([3840, 2160], [3840, 2160]), 5); // DLAA
        assert_eq!(quality_for([2560, 1440], [3840, 2160]), 2); // Quality
        assert_eq!(quality_for([2258, 1270], [3840, 2160]), 1); // Balanced
        assert_eq!(quality_for([1920, 1080], [3840, 2160]), 0); // Performance
        assert_eq!(quality_for([1280, 720], [3840, 2160]), 3); // Ultra Perf
    }
}
