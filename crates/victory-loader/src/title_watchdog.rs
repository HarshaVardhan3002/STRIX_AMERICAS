//! The title's hang watchdog left harmless (`VICTORY_TITLE_WATCHDOG=0`; on,
//! as the title has it, by default).
//!
//! In the title's executable (1.0.2.1) a watchdog thread ends the process
//! on purpose when the title's main thread has not advanced for about 30
//! one-second ticks (`minidump.rs` writes its dumps). It does so in two
//! places: the handler it calls (`mov dword ptr [0], imm32`, a write to
//! address 0) and, if the handler returns or is unset, a fallback right after
//! the call (`mov dword ptr [0], 0 ; int3`). Jumping over the call and the
//! fallback returns the loop to its normal path, and the handler's write
//! becomes an eleven-byte no-op in case something else calls it.
//!
//! Why: anything that holds the title still for half a minute is taken for a
//! hang and ends the run, the frame recorder above all (`VICTORY_RECORD` with
//! `VICTORY_RECORD_ALWAYS=1` drains the card and copies its memory out while
//! the title waits: 32 s for one frame on an RX 7900 XTX with 12 GB in use,
//! 2026-12-02, and the title's crash reporter ran). A real hang then stays a
//! hang instead of a crash.
//!
//! The two sites and their bytes are from a GPL-3.0 community loader
//! (its hook module,
//! `WATCHDOG`, GPL-3.0); each site's bytes are compared before anything is
//! written, so another build is left alone and said so.

/// One site: where it is (image RVA), what must be there, what goes there.
pub struct Site {
    pub what: &'static str,
    pub at: usize,
    pub expect: &'static [u8],
    pub new: &'static [u8],
}

/// The two places the watchdog ends the process (1.0.2.1).
pub const SITES: [Site; 2] = [
    Site {
        what: "skip the call to the handler and the fallback fault",
        at: 0x2215c27,
        // mov rax, [rip + disp32] (the handler pointer)
        expect: &[0x48, 0x8b, 0x05, 0x1a, 0x07, 0xfa, 0x04],
        // jmp +0x18 (the loop's normal continuation), then no-ops
        new: &[0xeb, 0x18, 0x90, 0x90, 0x90, 0x90, 0x90],
    },
    Site {
        what: "the handler's deliberate fault",
        at: 0x23cf683,
        // mov dword ptr [0], 0x4d8bd421
        expect: &[0xc7, 0x04, 0x25, 0, 0, 0, 0, 0x21, 0xd4, 0x8b, 0x4d],
        // an eleven-byte no-op
        new: &[0x66, 0x66, 0x2e, 0x0f, 0x1f, 0x84, 0, 0, 0, 0, 0],
    },
];

/// Whether `VICTORY_TITLE_WATCHDOG` asks for the watchdog to be left harmless
/// (`0` or `off`; unset or anything else: the title's own).
pub fn asked() -> bool {
    parse(std::env::var("VICTORY_TITLE_WATCHDOG").ok().as_deref())
}

pub fn parse(set: Option<&str>) -> bool {
    matches!(set.map(str::trim), Some("0" | "off" | "false"))
}

/// What became of the patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patched {
    Done,
    /// A site's bytes are not the ones expected: nothing written.
    Differs,
    Failed(&'static str),
}

/// Whether every site's bytes in `image` are the expected ones.
pub fn matches(image: &[u8]) -> bool {
    SITES.iter().all(|s| image.get(s.at..s.at + s.expect.len()).is_some_and(|b| b == s.expect))
}

/// Writes both sites in the image of `size` bytes at `base`, or neither.
///
/// # Safety
/// The image stays mapped and no thread runs its code yet.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize) -> Patched {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let done = (|| {
        if SITES.iter().any(|s| s.at.checked_add(s.expect.len()).is_none_or(|end| end > size)) {
            return Patched::Failed("outside the image");
        }
        // Both checked before either is written.
        for s in &SITES {
            // SAFETY: inside the mapped image (checked above).
            let there = unsafe { std::slice::from_raw_parts((base + s.at) as *const u8, s.expect.len()) };
            if there != s.expect {
                return Patched::Differs;
            }
        }
        for s in &SITES {
            let at = base + s.at;
            let mut old = 0;
            // SAFETY: the site's bytes inside the mapped image, made writable
            // for this write and put back; nothing runs them yet.
            unsafe {
                if VirtualProtect(at as *const _, s.new.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                    return Patched::Failed("Windows would not make it writable");
                }
                std::ptr::copy_nonoverlapping(s.new.as_ptr(), at as *mut u8, s.new.len());
                VirtualProtect(at as *const _, s.new.len(), old, &mut old);
                FlushInstructionCache(GetCurrentProcess(), at as *const _, s.new.len());
            }
        }
        Patched::Done
    })();
    match done {
        Patched::Done => tracing::info!(
            "title watchdog: left harmless, a stall of 30 s no longer ends the run (VICTORY_TITLE_WATCHDOG=0)"
        ),
        Patched::Differs => {
            tracing::warn!("title watchdog: not patched, the title's bytes there are not the ones expected (another build?)")
        }
        Patched::Failed(why) => tracing::warn!(why, "title watchdog: not patched"),
    }
    done
}

/// Applies the patch if `VICTORY_TITLE_WATCHDOG` asks for it.
///
/// # Safety
/// Same as [`apply`].
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) -> Option<Patched> {
    if !asked() {
        return None;
    }
    // SAFETY: caller's contract.
    Some(unsafe { apply(base, size) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_zero_or_off_disarms() {
        assert!(!parse(None));
        assert!(!parse(Some("1")));
        assert!(!parse(Some("")));
        assert!(parse(Some("0")));
        assert!(parse(Some(" off ")));
    }

    #[test]
    fn replacements_keep_each_sites_length() {
        for s in &SITES {
            assert_eq!(s.expect.len(), s.new.len(), "{}", s.what);
        }
        // The jump lands 0x18 past the end of the two-byte jmp, inside the
        // loop's code; the rest are single-byte no-ops.
        assert_eq!(SITES[0].new[..2], [0xeb, 0x18]);
        assert!(SITES[0].new[2..].iter().all(|&b| b == 0x90));
    }

    #[test]
    fn another_build_is_left_alone() {
        let mut image = vec![0u8; SITES[1].at + 16];
        assert!(!matches(&image));
        for s in &SITES {
            image[s.at..s.at + s.expect.len()].copy_from_slice(s.expect);
        }
        assert!(matches(&image));
        image[SITES[1].at] ^= 1;
        assert!(!matches(&image));
    }

    #[cfg(windows)]
    #[test]
    fn applied_to_an_image_of_ours_both_or_neither() {
        let mut image = vec![0u8; SITES[1].at + 16];
        for s in &SITES {
            image[s.at..s.at + s.expect.len()].copy_from_slice(s.expect);
        }
        let mut other = image.clone();
        other[SITES[0].at] ^= 1;
        let (base, size) = (other.as_mut_ptr() as usize, other.len());
        // SAFETY: our own buffer stands for the image; nothing runs it.
        assert_eq!(unsafe { apply(base, size) }, Patched::Differs);
        assert_eq!(&other[SITES[1].at..SITES[1].at + SITES[1].expect.len()], SITES[1].expect);
        let (base, size) = (image.as_mut_ptr() as usize, image.len());
        // SAFETY: as above.
        assert_eq!(unsafe { apply(base, size) }, Patched::Done);
        for s in &SITES {
            assert_eq!(&image[s.at..s.at + s.new.len()], s.new);
        }
    }
}
