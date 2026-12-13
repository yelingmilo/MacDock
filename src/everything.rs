use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

const IPC_QUERY_W: usize = 2;
const WM_QUERY: u32 = WM_APP + 61;
const TIMER_QUERY: usize = 1;
const DEBOUNCE_MS: u32 = 70;
const MAX_RESULTS: usize = 6;
const MAX_REPLY_BYTES: usize = 256 * 1024;

#[derive(Clone)]
pub(crate) struct ResultItem {
    pub full_path: String,
    pub name: String,
}

struct Pending {
    query: String,
    everything: isize,
    generation: u64,
}

static WORKER_STARTED: AtomicBool = AtomicBool::new(false);
static WORKER_HWND: AtomicIsize = AtomicIsize::new(0);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static CURRENT_QUERY: Mutex<String> = Mutex::new(String::new());
static RESULTS: Mutex<Vec<ResultItem>> = Mutex::new(Vec::new());
static ACTIVE_GENERATION: AtomicU64 = AtomicU64::new(0);
static ACTIVE_REPLY_ID: AtomicU64 = AtomicU64::new(0);
static START_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// Queue one search. If Everything is not already running, this returns with no worker or blocking IPC call.
pub(crate) fn query_async(query: &str) {
    let query = query.trim();
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    ACTIVE_GENERATION.store(generation, Ordering::Release);
    *CURRENT_QUERY.lock().unwrap_or_else(|e| e.into_inner()) = query.to_lowercase();
    RESULTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    if query.chars().count() < 2 {
        return;
    }
    let Ok(everything) = (unsafe { FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), None) })
    else {
        return;
    };
    let pending = Pending {
        query: query.to_owned(),
        everything: everything.0 as isize,
        generation,
    };
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(pending);
    start_worker();
    let hwnd = WORKER_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), WM_QUERY, WPARAM(0), LPARAM(0));
        }
    }
}

pub(crate) fn results_for(query: &str) -> Vec<ResultItem> {
    if CURRENT_QUERY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_str()
        != query.trim().to_lowercase()
    {
        return Vec::new();
    }
    RESULTS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn start_worker() {
    if WORKER_STARTED.load(Ordering::Acquire) {
        return;
    }
    let _guard = START_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if WORKER_STARTED.load(Ordering::Acquire) {
        return;
    }
    WORKER_STARTED.store(true, Ordering::Release);
    if std::thread::Builder::new()
        .name("everything-ipc".into())
        .spawn(worker)
        .is_err()
    {
        WORKER_STARTED.store(false, Ordering::Release);
    }
}

fn worker() {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("MacDockEverythingIPC");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            HWND::default(),
            HMENU::default(),
            instance,
            None,
        ) else {
            WORKER_STARTED.store(false, Ordering::Release);
            return;
        };
        WORKER_HWND.store(hwnd.0 as isize, Ordering::Release);
        if PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            let _ = SetTimer(hwnd, TIMER_QUERY, DEBOUNCE_MS, None);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        WORKER_HWND.store(0, Ordering::Release);
        WORKER_STARTED.store(false, Ordering::Release);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_QUERY => {
            let _ = KillTimer(hwnd, TIMER_QUERY);
            let _ = SetTimer(hwnd, TIMER_QUERY, DEBOUNCE_MS, None);
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == TIMER_QUERY => {
            let _ = KillTimer(hwnd, TIMER_QUERY);
            send_query(hwnd);
            return LRESULT(0);
        }
        WM_COPYDATA => {
            if lp.0 == 0 {
                return LRESULT(0);
            }
            let data = &*(lp.0 as *const COPYDATASTRUCT);
            if data.dwData == ACTIVE_REPLY_ID.load(Ordering::Acquire) as u32 as usize
                && !data.lpData.is_null()
            {
                if let Some(items) = parse_list(data.lpData.cast(), data.cbData as usize) {
                    if ACTIVE_GENERATION.load(Ordering::Acquire)
                        == ACTIVE_QUERY_GENERATION.load(Ordering::Acquire)
                    {
                        let query = CURRENT_QUERY
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        let items: Vec<_> = items
                            .into_iter()
                            .filter(|item| {
                                crate::launchpad::rank(&item.name, &query).is_some()
                                    || crate::launchpad::rank(&item.full_path, &query).is_some()
                            })
                            .collect();
                        *RESULTS.lock().unwrap_or_else(|e| e.into_inner()) = items;
                        crate::launchpad::notify();
                    }
                }
                return LRESULT(1);
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

static ACTIVE_QUERY_GENERATION: AtomicU64 = AtomicU64::new(0);

unsafe fn send_query(hwnd: HWND) {
    let Some(pending) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    if pending.generation != ACTIVE_GENERATION.load(Ordering::Acquire) {
        return;
    }
    ACTIVE_QUERY_GENERATION.store(pending.generation, Ordering::Release);
    ACTIVE_REPLY_ID.store(pending.generation as u32 as u64, Ordering::Release);
    let mut wide: Vec<u16> = pending.query.encode_utf16().collect();
    wide.push(0);
    let mut bytes = Vec::with_capacity(28 + wide.len() * 2);
    bytes.extend_from_slice(&(hwnd.0 as usize).to_le_bytes());
    bytes.extend_from_slice(&(pending.generation as usize).to_le_bytes());
    for value in [
        4u32, // EVERYTHING_IPC_MATCHPATH
        0u32,
        MAX_RESULTS as u32,
    ] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    for unit in wide {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let copy = COPYDATASTRUCT {
        dwData: IPC_QUERY_W,
        cbData: bytes.len() as u32,
        lpData: bytes.as_mut_ptr().cast(),
    };
    let mut result = 0usize;
    let _ = SendMessageTimeoutW(
        HWND(pending.everything as *mut _),
        WM_COPYDATA,
        WPARAM(hwnd.0 as usize),
        LPARAM(&copy as *const _ as isize),
        SMTO_ABORTIFHUNG,
        120,
        Some(&mut result),
    );
}

unsafe fn parse_list(data: *const u8, size: usize) -> Option<Vec<ResultItem>> {
    const HEADER: usize = 28;
    const ITEM: usize = 12;
    if data.is_null() || size < HEADER || size > MAX_REPLY_BYTES {
        return None;
    }
    let read = |offset: usize| -> Option<u32> {
        if offset.checked_add(4)? > size {
            return None;
        }
        Some(data.add(offset).cast::<u32>().read_unaligned().to_le())
    };
    let count = (read(20)? as usize).min(MAX_RESULTS);
    let strings_start = HEADER.checked_add(count.checked_mul(ITEM)?)?;
    if strings_start > size {
        return None;
    }
    let read_string = |offset: u32| -> Option<String> {
        let offset = offset as usize;
        if offset < strings_start || offset >= size || offset % 2 != 0 {
            return None;
        }
        let available = (size - offset) / 2;
        let units = std::slice::from_raw_parts(data.add(offset).cast::<u16>(), available);
        let end = units.iter().position(|&u| u == 0)?;
        Some(String::from_utf16_lossy(&units[..end]))
    };
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        let entry = HEADER + i * ITEM;
        let name = read_string(read(entry + 4)?)?;
        let dir = read_string(read(entry + 8)?)?;
        let full_path = if dir.is_empty() {
            name.clone()
        } else if dir.ends_with('\\') || dir.ends_with('/') {
            format!("{dir}{name}")
        } else {
            format!("{dir}\\{name}")
        };
        items.push(ResultItem { full_path, name });
    }
    Some(items)
}
