//! The title's thread affinity on a PC of more cores than the console's.
//!
//! The title's `SetThreadAffinityMask` and its kin reach the host as asked
//! by default; each distinct mask is logged, so a run shows what the title
//! asks for. A console's processor has 8 cores; a mask meant for one core
//! per bit lands here on logical processors, two of which share a core on
//! a processor with SMT (Strix Halo: 16 cores, 32 logical processors), so
//! seven threads the title meant for seven cores can share four.
//! `PROJECT_TITLE_CORES` chooses otherwise:
//!
//! - `asked` (the default): as the title asks.
//! - `spread`: bit `i` of a mask, and ideal processor `i`, is the first
//!   logical processor of core `i` (a mask cannot say which it meant: the
//!   log of `asked` shows what the title asks, to choose by).
//! - `free`: masks are answered as set and left out; the scheduler places
//!   the title's threads over all cores, as the published guidance for
//!   PC titles advises (`hybrid-cpu-performance`: "let threads float across
//!   all cores").

#![allow(non_snake_case)]

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::{LazyLock, Mutex};

use windows_sys::Win32::System::SystemInformation::{
    GROUP_AFFINITY, GetLogicalProcessorInformationEx, RelationProcessorCore,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessAffinityMask, SetThreadAffinityMask as HostSetThreadAffinityMask,
    SetThreadGroupAffinity as HostSetThreadGroupAffinity,
    SetThreadIdealProcessor as HostSetThreadIdealProcessor,
};

use crate::{HleModule, hle_export};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Asked,
    Spread,
    Free,
}

fn mode() -> Mode {
    static MODE: LazyLock<Mode> = LazyLock::new(|| {
        let mode = match std::env::var("PROJECT_TITLE_CORES").as_deref() {
            Ok("spread") => Mode::Spread,
            Ok("free") => Mode::Free,
            Ok("asked") | Err(_) => Mode::Asked,
            Ok(other) => {
                tracing::warn!(
                    value = other,
                    "PROJECT_TITLE_CORES: asked, spread or free; asked it is"
                );
                Mode::Asked
            }
        };
        let cores = cores();
        tracing::info!(
            ?mode,
            cores = cores.len(),
            logical = cores.iter().map(|c| c.count_ones()).sum::<u32>(),
            "the title's thread affinity (PROJECT_TITLE_CORES)"
        );
        mode
    });
    *MODE
}

/// The logical processors of each core of group 0, as masks, in order.
fn cores() -> &'static [usize] {
    static CORES: LazyLock<Vec<usize>> = LazyLock::new(|| {
        let mut bytes = 0u32;
        // SAFETY: a size query, then the call into a buffer of that size.
        unsafe {
            GetLogicalProcessorInformationEx(
                RelationProcessorCore,
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
        // SAFETY: as above.
        let ok = unsafe {
            GetLogicalProcessorInformationEx(
                RelationProcessorCore,
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let mut cores = Vec::new();
        let mut at = 0usize;
        while ok != 0 && at + size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() <= bytes as usize
        {
            // SAFETY: a record inside the buffer; each says its own size.
            let info = unsafe {
                &*buffer
                    .as_ptr()
                    .cast::<u8>()
                    .add(at)
                    .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()
            };
            if info.Size == 0 {
                break;
            }
            // SAFETY: records of RelationProcessorCore are processor records.
            let core = unsafe { &info.Anonymous.Processor };
            let group: GROUP_AFFINITY = core.GroupMask[0];
            if group.Group == 0 && group.Mask != 0 {
                cores.push(group.Mask);
            }
            at += info.Size as usize;
        }
        cores.sort_by_key(|m| m.trailing_zeros());
        cores
    });
    &CORES
}

/// `mask` spread over cores (`Mode::Spread`), given the cores' masks: each
/// bit `i` becomes the first logical processor of core `i`. Kept as it is
/// where the host has no SMT or the mask names more bits than there are
/// cores.
pub(crate) fn spread(mask: usize, cores: &[usize]) -> usize {
    let smt = cores.iter().any(|c| c.count_ones() > 1);
    let highest = usize::BITS - mask.leading_zeros();
    if !smt || mask == 0 || highest as usize > cores.len() {
        return mask;
    }
    (0..highest as usize)
        .filter(|i| mask >> i & 1 != 0)
        .map(|i| 1usize << cores[i].trailing_zeros())
        .fold(0, |a, b| a | b)
}

/// Logs a mask the first time the title asks for it.
fn seen(what: &'static str, mask: usize, given: usize) {
    static SEEN: Mutex<Option<HashSet<(&'static str, usize)>>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashSet::new);
    if seen.len() < 64 && seen.insert((what, mask)) {
        tracing::info!(
            call = what,
            asked = format_args!("{mask:#x}"),
            given = format_args!("{given:#x}"),
            "the title's thread affinity"
        );
    }
}

fn process_mask() -> usize {
    let (mut process, mut system) = (0usize, 0usize);
    // SAFETY: our own process; two out values.
    unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) };
    process
}

pub(crate) extern "system" fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize {
    let given = match mode() {
        Mode::Asked => mask,
        Mode::Spread => spread(mask, cores()),
        Mode::Free => {
            seen("SetThreadAffinityMask", mask, 0);
            // As if set: the mask the thread had (all of the process's).
            return process_mask();
        }
    };
    seen("SetThreadAffinityMask", mask, given);
    // SAFETY: the title's thread handle.
    unsafe { HostSetThreadAffinityMask(thread, given) }
}

pub(crate) extern "system" fn SetThreadGroupAffinity(
    thread: *mut c_void,
    affinity: *const GROUP_AFFINITY,
    previous: *mut GROUP_AFFINITY,
) -> i32 {
    if affinity.is_null() {
        // SAFETY: as the title asks; the host fails it.
        return unsafe { HostSetThreadGroupAffinity(thread, affinity, previous) };
    }
    // SAFETY: checked non-null; the title's structure.
    let mut asked = unsafe { *affinity };
    match mode() {
        Mode::Asked => seen("SetThreadGroupAffinity", asked.Mask, asked.Mask),
        Mode::Spread if asked.Group == 0 => {
            let given = spread(asked.Mask, cores());
            seen("SetThreadGroupAffinity", asked.Mask, given);
            asked.Mask = given;
        }
        Mode::Spread => {}
        Mode::Free => {
            seen("SetThreadGroupAffinity", asked.Mask, 0);
            if !previous.is_null() {
                // SAFETY: the title's out structure.
                unsafe {
                    previous.write(GROUP_AFFINITY {
                        Mask: process_mask(),
                        Group: 0,
                        Reserved: [0; 3],
                    })
                };
            }
            return 1;
        }
    }
    // SAFETY: the title's thread handle and out structure; ours in.
    unsafe { HostSetThreadGroupAffinity(thread, &asked, previous) }
}

pub(crate) extern "system" fn SetThreadIdealProcessor(thread: *mut c_void, ideal: u32) -> u32 {
    // (`MAXIMUM_PROCESSORS` asks for the current one without a change.)
    let given = match mode() {
        Mode::Spread if (ideal as usize) < cores().len() && ideal != 64 => {
            let given = spread(1 << ideal, cores()).trailing_zeros();
            seen("SetThreadIdealProcessor", ideal as usize, given as usize);
            given
        }
        _ => ideal,
    };
    // SAFETY: the title's thread handle.
    unsafe { HostSetThreadIdealProcessor(thread, given) }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "cores",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-processthreads-*",
            "api-ms-win-core-processtopology-*",
        ],
        exports: vec![
            hle_export!(SetThreadAffinityMask),
            hle_export!(SetThreadGroupAffinity),
            hle_export!(SetThreadIdealProcessor),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strix Halo: 16 cores of two logical processors each.
    fn strix() -> Vec<usize> {
        (0..16).map(|c| 0b11usize << (2 * c)).collect()
    }

    #[test]
    fn a_core_per_bit_spreads_over_cores() {
        let cores = strix();
        assert_eq!(spread(0x7f, &cores), 0x1555, "seven cores, one thread each");
        assert_eq!(spread(1 << 5, &cores), 1 << 10);
        assert_eq!(spread(0b11, &cores), 0b101, "cores 0 and 1");
        // More bits than cores: as asked.
        assert_eq!(spread(1 << 20, &cores), 1 << 20);
        // No SMT: as asked.
        let plain: Vec<usize> = (0..8).map(|c| 1usize << c).collect();
        assert_eq!(spread(0x7f, &plain), 0x7f);
    }

    #[test]
    fn this_pcs_cores_are_known() {
        let cores = cores();
        assert!(!cores.is_empty());
        let all = cores.iter().fold(0, |a, b| a | b);
        assert_eq!(
            all & process_mask(),
            all,
            "every core's processors are ours"
        );
    }
}
