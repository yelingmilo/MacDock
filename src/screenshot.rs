//! Global middle-click screenshot (Settings › "Middle-click anywhere to take a screenshot", off by default).
//!
//! Installs a lightweight low-level mouse hook (`WH_MOUSE_LL`) on a dedicated thread the first time the
//! setting is turned on. Non-middle-button events are passed straight through immediately; middle-button
//! presses/releases are swallowed and trigger Windows' built-in screen snip (`ms-screenclip:`) on the main
//! thread with zero persistent bitmap/buffer memory.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const HOTKEY_ID: usize = 3;

static ON: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);
static MAIN_THREAD: AtomicU32 = AtomicU32::new(0);
static LAST_MS: AtomicU64 = AtomicU64::new(0);

/// Call on the main thread at startup and whenever the setting changes.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
    if !on || INSTALLED.swap(true, Ordering::Relaxed) {
        return;
    }
    MAIN_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    std::thread::spawn(|| unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let Ok(hook) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0) else {
            INSTALLED.store(false, Ordering::Relaxed);
            return;
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
    });
}

/// Pause while a fullscreen game/app is in the foreground.
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code < 0 || !ON.load(Ordering::Relaxed) || PAUSED.load(Ordering::Relaxed) {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }
    let msg = wp.0 as u32;
    if msg != WM_MBUTTONDOWN && msg != WM_MBUTTONUP {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }
    let m = &*(lp.0 as *const MSLLHOOKSTRUCT);
    if m.flags & LLMHF_INJECTED != 0 {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }
    if msg == WM_MBUTTONUP {
        let now = now_ms();
        let prev = LAST_MS.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= 350 && LAST_MS.compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            let _ = PostThreadMessageW(MAIN_THREAD.load(Ordering::Relaxed), WM_HOTKEY, WPARAM(HOTKEY_ID), LPARAM(0));
        }
    }
    LRESULT(1)
}
