//! Physical pages in the sections model (docs/WINDOWS.md): native Windows,
//! where the card driver cannot show its memory at the title's addresses.
//!
//! An allocation of physical pages is a pagefile-backed section, with a view
//! of all of it for the runtime's own writes (DirectStorage). Each 64 KiB
//! page the title maps is a view of its own in place of a placeholder, so
//! unmapping or replacing one page never touches the pages beside it: no
//! other page is briefly missing while another thread may read it. All of
//! it under `PHYSICAL`, as the unified model's binding is.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MEM_PRESERVE_PLACEHOLDER, MEM_RELEASE, MEM_REPLACE_PLACEHOLDER,
    MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile3, PAGE_READWRITE, SEC_COMMIT, UnmapViewOfFile,
    UnmapViewOfFile2, VirtualFree,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::PAGE;

const MEM_COALESCE_PLACEHOLDERS: u32 = 1;

/// A section of `bytes` (whole pages) and a view of all of it, or the error
/// that refused it.
pub(super) fn open(bytes: usize) -> Result<(HANDLE, usize), std::io::Error> {
    // SAFETY: a pagefile-backed section with no name and default security.
    let handle = unsafe {
        CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            std::ptr::null(),
            PAGE_READWRITE | SEC_COMMIT,
            (bytes as u64 >> 32) as u32,
            bytes as u32,
            std::ptr::null(),
        )
    };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the section just made, anywhere in our address space.
    let view = unsafe {
        MapViewOfFile3(
            handle,
            GetCurrentProcess(),
            std::ptr::null(),
            0,
            bytes,
            0,
            PAGE_READWRITE,
            std::ptr::null_mut(),
            0,
        )
    };
    if view.Value.is_null() {
        let error = std::io::Error::last_os_error();
        // SAFETY: ours, unused.
        unsafe { CloseHandle(handle) };
        return Err(error);
    }
    Ok((handle, view.Value as usize))
}

/// Lets go of the runtime's view and handle of a section. Views the title
/// still has keep the pages (the kernel's reference).
pub(super) fn close(handle: HANDLE, view: usize) {
    // SAFETY: what `open` made, used by no one any more.
    unsafe {
        if view != 0 {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: view as *mut c_void,
            });
        }
        CloseHandle(handle);
    }
}

/// Shows page `offset` (bytes) of `section` at `at`, a page of a
/// placeholder or, with `replacing`, of a view this module made. False if
/// the host refuses; `at` is then a placeholder, whatever it showed before.
pub(super) fn map(at: usize, section: HANDLE, offset: usize, replacing: bool) -> bool {
    if replacing {
        unmap(at);
    } else {
        // A page inside a larger placeholder is split off it first. If it is
        // one already the call fails, and nothing changes.
        // SAFETY: the title's placeholder; splitting changes no memory.
        unsafe { VirtualFree(at as *mut c_void, PAGE, MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER) };
    }
    // SAFETY: a placeholder of exactly one page at `at`, and a live section.
    let view = unsafe {
        MapViewOfFile3(
            section,
            GetCurrentProcess(),
            at as *const c_void,
            offset as u64,
            PAGE,
            MEM_REPLACE_PLACEHOLDER,
            PAGE_READWRITE,
            std::ptr::null_mut(),
            0,
        )
    };
    if view.Value as usize == at {
        return true;
    }
    tracing::warn!(
        at = format_args!("{at:#x}"),
        offset,
        error = %std::io::Error::last_os_error(),
        "physical pages: the host did not map a page in place of the title's placeholder"
    );
    false
}

/// Takes the view at `at` away, leaving a placeholder of its page.
pub(super) fn unmap(at: usize) -> bool {
    // SAFETY: a view this module made at `at`.
    let done = unsafe {
        UnmapViewOfFile2(
            GetCurrentProcess(),
            MEMORY_MAPPED_VIEW_ADDRESS {
                Value: at as *mut c_void,
            },
            MEM_PRESERVE_PLACEHOLDER,
        )
    } != 0;
    if !done {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            error = %std::io::Error::last_os_error(),
            "physical pages: a view not unmapped"
        );
    }
    done
}

/// Releases a reservation of `len` bytes at `base` that this module split
/// into placeholders of a page, with no view left in it: joined again, then
/// released as one.
pub(super) fn release(base: usize, len: usize) -> bool {
    // SAFETY: the title's reservation, placeholders only; joining a
    // reservation that was never split fails and changes nothing.
    unsafe {
        VirtualFree(base as *mut c_void, len, MEM_RELEASE | MEM_COALESCE_PLACEHOLDERS);
        VirtualFree(base as *mut c_void, 0, MEM_RELEASE) != 0
    }
}
