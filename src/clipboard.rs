use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, GetClipboardData, OpenClipboard,
    RemoveClipboardFormatListener,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

const MAX_ENTRIES: usize = 30;
const MAX_CHARS: usize = 4096;
const MAX_ENTRY_BYTES: usize = 4096;

#[derive(Clone)]
pub(crate) struct Entry {
    pub full: Arc<str>,
    pub preview: Arc<str>,
}

static HISTORY: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());

pub fn register(hwnd: HWND) {
    unsafe {
        let _ = AddClipboardFormatListener(hwnd);
    }
}

pub fn unregister(hwnd: HWND) {
    unsafe {
        let _ = RemoveClipboardFormatListener(hwnd);
    }
}

/// Called only for WM_CLIPBOARDUPDATE; no timer or worker polls the clipboard.
pub fn on_update(hwnd: HWND) {
    let text = unsafe {
        if OpenClipboard(hwnd).is_err() {
            return;
        }
        let result = read_unicode_text();
        let _ = CloseClipboard();
        result
    };
    let Some(full) = text else { return };
    if full.trim().is_empty() {
        return;
    }
    let first_line = full.lines().next().unwrap_or_default();
    let preview = first_line.chars().take(80).collect::<String>();
    let entry = Entry {
        full: Arc::from(full),
        preview: Arc::from(preview),
    };
    {
        let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
        history.retain(|old| old.full != entry.full);
        history.push_front(entry);
        history.truncate(MAX_ENTRIES);
    }
    crate::launchpad::notify();
}

unsafe fn read_unicode_text() -> Option<String> {
    let data = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
    let data = HGLOBAL(data.0);
    let size = GlobalSize(data);
    let ptr = GlobalLock(data).cast::<u16>();
    if ptr.is_null() || size < 2 {
        if !ptr.is_null() {
            let _ = GlobalUnlock(data);
        }
        return None;
    }
    let units = std::slice::from_raw_parts(ptr, (size / 2).min(MAX_CHARS + 1));
    let len = units
        .iter()
        .position(|&u| u == 0)
        .unwrap_or(units.len())
        .min(MAX_CHARS);
    let mut text = String::with_capacity(MAX_ENTRY_BYTES);
    let mut chars = 0;
    for decoded in char::decode_utf16(units[..len].iter().copied()) {
        let c = decoded.unwrap_or(char::REPLACEMENT_CHARACTER);
        if chars >= MAX_CHARS || text.len() + c.len_utf8() > MAX_ENTRY_BYTES {
            break;
        }
        text.push(c);
        chars += 1;
    }
    let _ = GlobalUnlock(data);
    Some(text)
}

pub(crate) fn snapshot() -> Vec<Entry> {
    HISTORY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

pub(crate) fn get(index: usize) -> Option<Entry> {
    HISTORY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(index)
        .cloned()
}
