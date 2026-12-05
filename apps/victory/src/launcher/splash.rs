//! A small window for a start by another launcher ([`super::direct`]): what
//! is being prepared before the title starts, and how far along it is.
//! Closing it stops the preparing (it goes on where it stopped next time)
//! and starts the game at once.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_WINDOW, CreateSolidBrush, DT_LEFT, DT_NOPREFIX, DT_WORDBREAK, DeleteObject,
    DrawTextW, EndPaint, FillRect, HBRUSH, InvalidateRect, PAINTSTRUCT, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetClientRect, GetMessageW, GetSystemMetrics, IDC_ARROW, LoadCursorW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SWP_NOSIZE,
    SWP_NOZORDER, SetWindowPos, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_PAINT,
    WNDCLASSW, WS_CAPTION, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
};

static TEXT: Mutex<String> = Mutex::new(String::new());
static WINDOW: AtomicUsize = AtomicUsize::new(0);
/// The window was closed by hand: the preparing stops, the game starts.
static CLOSED: AtomicBool = AtomicBool::new(false);
/// Ours, to close the window without it counting as closed by hand.
const GONE: u32 = WM_APP + 1;
const WIDTH: i32 = 620;
const HEIGHT: i32 = 210;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Shows the window, on a thread of its own.
pub(super) fn open(text: &str) {
    *TEXT.lock().unwrap_or_else(|e| e.into_inner()) = text.to_owned();
    std::thread::spawn(|| {
        // SAFETY: a window class and a window of this thread, and its loop.
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = wide("VictoryPreparing");
            let description = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_WINDOW + 1) as usize as HBRUSH,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&description);
            let title = wide("Preparing the game");
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                WIDTH,
                HEIGHT,
                null_mut(),
                null_mut(),
                instance,
                null::<c_void>(),
            );
            if window.is_null() {
                return;
            }
            let (x, y) = (
                (GetSystemMetrics(SM_CXSCREEN) - WIDTH) / 2,
                (GetSystemMetrics(SM_CYSCREEN) - HEIGHT) / 2,
            );
            SetWindowPos(window, null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
            WINDOW.store(window as usize, Ordering::Release);
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            WINDOW.store(0, Ordering::Release);
        }
    });
}

/// What the window says now.
pub(super) fn say(text: &str) {
    *TEXT.lock().unwrap_or_else(|e| e.into_inner()) = text.to_owned();
    let window = WINDOW.load(Ordering::Acquire) as HWND;
    if !window.is_null() {
        // SAFETY: our window, or one gone (the call then fails).
        unsafe { InvalidateRect(window, null(), 1) };
    }
}

/// Whether it was closed by hand.
pub(super) fn closed() -> bool {
    CLOSED.load(Ordering::Acquire)
}

/// Closes the window (the game starts).
pub(super) fn close() {
    let window = WINDOW.load(Ordering::Acquire) as HWND;
    if !window.is_null() {
        // SAFETY: our window; its own thread destroys it.
        unsafe { PostMessageW(window, GONE, 0, 0) };
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: the calls of a window procedure on its own window.
    unsafe {
        match message {
            WM_PAINT => {
                let mut paint: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(window, &mut paint);
                let mut area: RECT = std::mem::zeroed();
                GetClientRect(window, &mut area);
                let brush = CreateSolidBrush(0x0020_1a18);
                FillRect(dc, &area, brush);
                DeleteObject(brush);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, 0x00f0_e8e0);
                let mut inner = RECT {
                    left: area.left + 20,
                    top: area.top + 18,
                    right: area.right - 20,
                    bottom: area.bottom - 12,
                };
                let mut text: Vec<u16> =
                    TEXT.lock().unwrap_or_else(|e| e.into_inner()).encode_utf16().collect();
                DrawTextW(
                    dc,
                    text.as_mut_ptr(),
                    text.len() as i32,
                    &mut inner,
                    DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
                );
                EndPaint(window, &paint);
                0
            }
            WM_CLOSE => {
                CLOSED.store(true, Ordering::Release);
                super::cancel();
                DestroyWindow(window);
                0
            }
            GONE => {
                DestroyWindow(window);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(window, message, w, l),
        }
    }
}
