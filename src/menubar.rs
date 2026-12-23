//! macOS-style menu bar (port of MenuBarWindow.cs): Windows logo menu, the active app's name, generic app
//! menus that send real shortcuts to it, then status items (tray chevron, battery, network, search, Control
//! Center) and the clock. One layered window across the top of the primary screen with an acrylic accent
//! behind it, reserved as an AppBar so maximized windows stop under it. Drawn only when something changes.

use std::collections::HashMap;
use std::time::Instant;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{HMONITOR, MonitorFromWindow, MONITOR_DEFAULTTONULL};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SetSuspendState, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, TrackMouseEvent, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::{IShellDispatch4, Shell as CLSID_Shell, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::display::Display;
use crate::gfx::{self, Font, Surface};
use crate::menu::{self, Entry};
use crate::shell::{self, Shell};
use crate::{push, Ev};

const H: f64 = 30.0;
const FONT_PX: f64 = 14.0;
const GLYPH_PX: f64 = 15.0;
const PAD_X: f64 = 9.0; // inside each button
const GAP: f64 = 1.0; // between buttons
const SIDE: f64 = 10.0; // from the screen edges
const CB_APPBAR: u32 = WM_APP + 21;
/// an update worker finished (update::take_install has its result)
const WM_UPDATE_DONE: u32 = WM_APP + 22;
const TIMER_TICK: usize = 1;
const TIMER_DISPLAY: usize = 2;
/// a new wallpaper has faded in: read the desktop again
const TIMER_WALLPAPER: usize = 3;
/// the solid-menu-bar crossfade (about 150 ms of 16 ms steps)
const TIMER_SOLID: usize = 4;
const TIMER_AUTO_HIDE: usize = 5;
const SOLID_STEP: f32 = 16.0 / 150.0;
const WM_MOUSELEAVE: u32 = 0x02A3;

const VK_CONTROL: u8 = 0x11;
const VK_SHIFT: u8 = 0x10;
const VK_LWIN: u8 = 0x5B;
const VK_D: u8 = 0x44;
const VK_F11: u8 = 0x7A;

pub enum BarEv {
    UpdateDone,
    Move(i32),
    Leave,
    Up(i32),
    RightUp(i32),
    Timer(usize),
    AppBar(usize, isize),
    Display,
    Wallpaper,
}

/// What the bar asks the app to do.
pub enum BarAct {
    Quit,
    /// an update was put in place: start it and quit
    Restart,
    ToggleAutoHide,
    Fullscreen,
    /// a menu bar setting was switched; the app saves it to config.json
    Option(BarOpt, bool),
    /// open (or close, if it is the open one) a menu bar extra under the item spanning these screen px
    Flyout(Extra, i32, i32),
    OpenSettings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarOpt {
    BatteryPercent,
    AiUsage,
    TrayIcons,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Extra {
    Tray,
    Ai,
    Battery,
    Wifi,
    ControlCenter,
    Calendar,
    Settings,
    Launchpad,
    Spotlight,
    Notifications,
}

impl Extra {
    /// A panel of its own in the middle of the screen, not a drop-down under its menu bar item.
    pub fn centred(self) -> bool {
        matches!(self, Extra::Settings | Extra::Launchpad | Extra::Spotlight)
    }

    /// A window of its own (traffic lights, stays open, can be dragged), not a drop-down.
    pub fn is_window(self) -> bool {
        self == Extra::Settings
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Logo,
    App,
    Menu(&'static str),
    Chevron,
    Ai,
    Battery,
    NetSpeed,
    Net,
    Apps,
    Search,
    Cc,
    Notif,
    Clock,
    Desktop,
}

struct Slot {
    item: Item,
    x: f64, // DIPs, button left
    w: f64, // button width (with padding)
}

// ------------------------------------------------------------------ status sources

fn power() -> Option<(u8, bool, bool)> {
    let mut ps = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut ps).ok()? };
    if ps.BatteryFlag == 128 || ps.BatteryLifePercent > 100 {
        return None; // no battery
    }
    let on_ac = ps.ACLineStatus == 1;
    Some((ps.BatteryLifePercent, on_ac, on_ac && ps.BatteryFlag & 8 != 0))
}

/// What the network icon shows.
#[derive(Clone, Copy, PartialEq)]
pub enum Net {
    Wifi(u8), // bars 0-3
    Wired,
    /// connected, but no internet (local network only, or a captive portal not signed in yet)
    WifiLimited,
    WiredLimited,
    /// nothing connected
    Off,
}

pub mod net {
    use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};

    /// Connected SSID and its signal bars (0-3). Cheap: no scan.
    pub fn current() -> Option<(String, u8)> {
        let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
        if !p.IsWlanConnectionProfile().ok()? {
            return None;
        }
        let ssid = p.WlanConnectionProfileDetails().ok()?.GetConnectedSsid().ok()?.to_string();
        let bars = p.GetSignalBars().ok().and_then(|r| r.Value().ok()).map(bars).unwrap_or(3);
        (!ssid.is_empty()).then_some((ssid, bars))
    }

    pub fn bars(signal: u8) -> u8 {
        match signal {
            4.. => 3,
            2 | 3 => 2,
            1 => 1,
            _ => 0,
        }
    }

    /// The best connected network right now as (is Wi-Fi, reaches the internet); None when nothing is connected.
    pub fn link() -> Option<(bool, bool)> {
        use windows::Networking::Connectivity::ConnectionProfile;
        let rate = |p: &ConnectionProfile| -> Option<(bool, bool, i32)> {
            let l = p.GetNetworkConnectivityLevel().ok()?;
            (l != NetworkConnectivityLevel::None).then(|| (p.IsWlanConnectionProfile().unwrap_or(false), l == NetworkConnectivityLevel::InternetAccess, l.0))
        };
        if let Some((w, i, _)) = NetworkInformation::GetInternetConnectionProfile().ok().and_then(|p| rate(&p)) {
            return Some((w, i));
        }
        // no internet profile: is anything connected at all (a LAN without internet, a Wi-Fi behind a portal)?
        let all = NetworkInformation::GetConnectionProfiles().ok()?;
        (0..all.Size().unwrap_or(0)).filter_map(|i| all.GetAt(i).ok()).filter_map(|p| rate(&p)).max_by_key(|r| (r.2, r.0)).map(|(w, i, _)| (w, i))
    }

    /// On a wired (or other non-Wi-Fi) connection.
    pub fn wired() -> bool {
        let Ok(p) = NetworkInformation::GetInternetConnectionProfile() else { return false };
        !p.IsWlanConnectionProfile().unwrap_or(true)
            && !p.IsWwanConnectionProfile().unwrap_or(true)
            && p.GetNetworkConnectivityLevel().map(|l| l != NetworkConnectivityLevel::None).unwrap_or(false)
    }
}

fn read_net() -> Net {
    match net::link() {
        None => Net::Off,
        Some((true, true)) => Net::Wifi(net::current().map_or(3, |c| c.1)),
        Some((false, true)) => Net::Wired,
        Some((true, false)) => Net::WifiLimited,
        Some((false, false)) => Net::WiredLimited,
    }
}

/// The network icon's state, read every 5 s on a thread of its own. The WinRT calls take ~7 ms on the UI
/// thread (measured 27 Nov 2026), which held up a dock frame every 5 s; here they hold up nothing.
static NET: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);


// ---------- Live network throughput (64-bit GetIfTable2, 0 external crates)

static NET_RX_BPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static NET_TX_BPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static NOTIF_UNREAD_CACHE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static NOTIF_CENTER_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static NET_SPEED_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[repr(C)]
struct MibIfRow2 {
    interface_luid: u64,
    interface_index: u32,
    interface_guid: [u8; 16],
    alias: [u16; 257],
    description: [u16; 257],
    physical_address_length: u32,
    physical_address: [u8; 32],
    permanent_physical_address: [u8; 32],
    mtu: u32,
    if_type: u32,
    tunnel_type: u32,
    media_type: u32,
    physical_medium_type: u32,
    access_type: u32,
    direction_type: u32,
    flags: u8,
    oper_status: u32,
    admin_status: u32,
    media_connect_state: u32,
    network_guid: [u8; 16],
    connection_type: u32,
    transmit_link_speed: u64,
    receive_link_speed: u64,
    in_octets: u64,
    in_ucast_pkts: u64,
    in_nucast_pkts: u64,
    in_discards: u64,
    in_errors: u64,
    in_unknown_protos: u64,
    in_ucast_octets: u64,
    in_multicast_octets: u64,
    in_broadcast_octets: u64,
    out_octets: u64,
    out_ucast_pkts: u64,
    out_nucast_pkts: u64,
    out_discards: u64,
    out_errors: u64,
    out_ucast_octets: u64,
    out_multicast_octets: u64,
    out_broadcast_octets: u64,
    out_qlen: u64,
}

#[repr(C)]
struct MibIfTable2 {
    num_entries: u32,
    _pad: u32,
    table: [MibIfRow2; 1],
}

#[link(name = "iphlpapi")]
extern "system" {
    fn GetIfTable2(table: *mut *mut MibIfTable2) -> u32;
    fn FreeMibTable(memory: *mut std::ffi::c_void);
}

fn read_net_octets() -> Option<(u64, u64)> {
    unsafe {
        let mut ptr: *mut MibIfTable2 = std::ptr::null_mut();
        if GetIfTable2(&mut ptr) != 0 || ptr.is_null() {
            return None;
        }
        let n = (*ptr).num_entries as usize;
        let rows = std::slice::from_raw_parts((*ptr).table.as_ptr(), n);
        let (mut rx, mut tx) = (0u64, 0u64);
        for r in rows {
            if r.if_type == 24 || r.oper_status != 1 || (r.flags & 0x02) != 0 || r.tunnel_type != 0 {
                continue;
            }
            if (r.flags & 0x01) == 0 && (r.flags & 0x04) == 0 {
                continue;
            }
            rx = rx.saturating_add(r.in_octets);
            tx = tx.saturating_add(r.out_octets);
        }
        FreeMibTable(ptr as *mut std::ffi::c_void);
        Some((rx, tx))
    }
}

fn fmt_speed(bps: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let v = bps as f64;
    if v < KB {
        format!("{bps}B/s")
    } else if v < 10.0 * KB {
        format!("{:.1}K", v / KB)
    } else if v < MB {
        format!("{:.0}K", v / KB)
    } else if v < 10.0 * MB {
        format!("{:.1}M", v / MB)
    } else if v < GB {
        format!("{:.0}M", v / MB)
    } else {
        format!("{:.1}G", v / GB)
    }
}

fn watch_net() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("net-watch".into()).spawn(|| {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            let mut tick_count: u32 = 0;
            let mut prev_octets: Option<(u64, u64, Instant)> = None;
            loop {
                if tick_count % 5 == 0 {
                    let c = match read_net() {
                        Net::Wifi(b) => b.min(3),
                        Net::Wired => 4,
                        Net::Off => 5,
                        Net::WifiLimited => 6,
                        Net::WiredLimited => 7,
                    };
                    NET.store(c, std::sync::atomic::Ordering::Relaxed);
                    if NOTIF_CENTER_ON.load(std::sync::atomic::Ordering::Relaxed) {
                        let u = crate::badges::unread_notifications();
                        NOTIF_UNREAD_CACHE.store(u, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                if NET_SPEED_ON.load(std::sync::atomic::Ordering::Relaxed) {
                    let now = Instant::now();
                    if let Some((rx, tx)) = read_net_octets() {
                        if let Some((prx, ptx, pt)) = prev_octets {
                            let dt = now.duration_since(pt).as_secs_f64();
                            if dt >= 0.3 && dt <= 10.0 && rx >= prx && tx >= ptx {
                                NET_RX_BPS.store(((rx - prx) as f64 / dt) as u64, std::sync::atomic::Ordering::Relaxed);
                                NET_TX_BPS.store(((tx - ptx) as f64 / dt) as u64, std::sync::atomic::Ordering::Relaxed);
                            } else {
                                NET_RX_BPS.store(0, std::sync::atomic::Ordering::Relaxed);
                                NET_TX_BPS.store(0, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                        prev_octets = Some((rx, tx, now));
                    }
                }
                tick_count = tick_count.wrapping_add(1);
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    });
}

/// The last state the watcher read, or None before its first read.
fn net_now() -> Option<Net> {
    match NET.load(std::sync::atomic::Ordering::Relaxed) {
        b @ 0..=3 => Some(Net::Wifi(b)),
        4 => Some(Net::Wired),
        5 => Some(Net::Off),
        6 => Some(Net::WifiLimited),
        7 => Some(Net::WiredLimited),
        _ => None,
    }
}

fn clock_text(show_lunar: bool) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let t = unsafe { GetLocalTime() };
    let lunar = if show_lunar { crate::lunar::today_short() } else { String::new() };
    if crate::i18n::lang() == crate::i18n::Lang::ZhCn {
        let day = ["日", "一", "二", "三", "四", "五", "六"][t.wDayOfWeek as usize % 7];
        if !lunar.is_empty() {
            return format!("{}月{}日 {lunar} 周{day}  {}", t.wMonth, t.wDay, crate::i18n::hm(t.wHour, t.wMinute));
        }
        return format!("{}月{}日 周{day}   {}", t.wMonth, t.wDay, crate::i18n::hm(t.wHour, t.wMinute));
    }
    if !lunar.is_empty() {
        return format!(
            "{} {} {} · {lunar}  {}",
            DAYS[t.wDayOfWeek as usize % 7], t.wDay, MONTHS[(t.wMonth as usize + 11) % 12], crate::i18n::hm(t.wHour, t.wMinute)
        );
    }
    format!(
        "{} {} {}   {}",
        DAYS[t.wDayOfWeek as usize % 7], t.wDay, MONTHS[(t.wMonth as usize + 11) % 12], crate::i18n::hm(t.wHour, t.wMinute)
    )
}

// ------------------------------------------------------------------ input and system helpers

/// Press the keys in order, release them in reverse.
pub fn key(vks: &[u8]) {
    unsafe {
        for &vk in vks {
            keybd_event(vk, 0, KEYBD_EVENT_FLAGS(0), 0);
        }
        for &vk in vks.iter().rev() {
            keybd_event(vk, 0, KEYEVENTF_KEYUP, 0);
        }
    }
}

/// Show the desktop (every window out of the way), or put them all back if it already is: the shell's own
/// toggle, which is what Win+D runs too, so the two stay in step. No state of our own to keep in sync.
fn toggle_desktop() {
    unsafe {
        if let Ok(shell) = CoCreateInstance::<_, IShellDispatch4>(&CLSID_Shell, None, CLSCTX_ALL) {
            if shell.ToggleDesktop().is_ok() {
                return;
            }
        }
    }
    key(&[VK_LWIN, VK_D]);
}

fn confirm(owner: HWND, q: &str) -> bool {
    let t = shell::wide(q);
    unsafe {
        MessageBoxW(owner, windows::core::PCWSTR(t.as_ptr()), w!("MacDock"), MB_OKCANCEL | MB_ICONQUESTION | MB_TOPMOST) == IDOK
    }
}

fn inform(owner: HWND, msg: &str) {
    let t = shell::wide(msg);
    unsafe {
        MessageBoxW(owner, windows::core::PCWSTR(t.as_ptr()), w!("MacDock"), MB_OK | MB_ICONINFORMATION | MB_TOPMOST);
    }
}

const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// Where Task Manager's Startup apps page (and Settings > Apps > Startup) records an entry it turned off.
const STARTUP_APPROVED: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");

/// The command line in the Run key, if there is one.
fn run_value() -> Option<String> {
    unsafe {
        let mut buf = [0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, w!("MacDock"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)).ok().ok()?;
        let n = (len as usize / 2).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

/// Turned off in Task Manager's Startup apps: the Run value is still there, but Windows skips it (#25: the menu
/// said "Open MacDock at Login" was on while nothing started). The first byte is odd when it is off.
fn startup_disabled() -> bool {
    unsafe {
        let mut buf = [0u8; 16];
        let mut len = buf.len() as u32;
        RegGetValueW(HKEY_CURRENT_USER, STARTUP_APPROVED, w!("MacDock"), RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)).is_ok()
            && len > 0
            && buf[0] & 1 == 1
    }
}

fn at_login() -> bool {
    run_value().is_some() && !startup_disabled()
}

fn set_run_value(k: HKEY) {
    if let Ok(exe) = std::env::current_exe() {
        let v = shell::wide(&format!("\"{}\"", exe.display()));
        unsafe {
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            let _ = RegSetValueExW(k, w!("MacDock"), 0, REG_SZ, Some(bytes));
        }
    }
}

/// Clear Task Manager's "off" mark, so the Run value counts again.
fn clear_startup_disabled() {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, STARTUP_APPROVED, 0, KEY_SET_VALUE, &mut k).is_ok() {
            let _ = RegDeleteValueW(k, w!("MacDock"));
            let _ = RegCloseKey(k);
        }
    }
}

fn toggle_login() {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE | KEY_QUERY_VALUE, &mut k).is_err() {
            return;
        }
        if at_login() {
            let _ = RegDeleteValueW(k, w!("MacDock"));
        } else {
            set_run_value(k);
            clear_startup_disabled();
        }
        let _ = RegCloseKey(k);
    }
}

/// At start: when "Open MacDock at Login" is enabled, keep its Run value pointed at the currently
/// running exe (so running a newer build from a different folder automatically updates autostart).
pub fn heal_login() {
    if !at_login() {
        return;
    }
    let Some(cmd) = run_value() else { return };
    let reg_path = cmd.trim().trim_matches('"');
    let Ok(cur) = std::env::current_exe() else { return };
    let cur_str = cur.to_string_lossy();
    if !reg_path.is_empty() && reg_path.eq_ignore_ascii_case(&cur_str) {
        return;
    }
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE, &mut k).is_ok() {
            set_run_value(k);
            let _ = RegCloseKey(k);
        }
    }
}

// ------------------------------------------------------------------ window

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let x = (l.0 & 0xFFFF) as i16 as i32;
    match msg {
        WM_MOUSEMOVE => push(Ev::Bar(h.0 as isize, BarEv::Move(x))),
        WM_MOUSELEAVE => push(Ev::Bar(h.0 as isize, BarEv::Leave)),
        WM_LBUTTONUP => push(Ev::Bar(h.0 as isize, BarEv::Up(x))),
        WM_RBUTTONUP => push(Ev::Bar(h.0 as isize, BarEv::RightUp(x))),
        WM_TIMER => push(Ev::Bar(h.0 as isize, BarEv::Timer(w.0))),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_DISPLAYCHANGE => push(Ev::Bar(h.0 as isize, BarEv::Display)),
        WM_SETTINGCHANGE if w.0 == SPI_SETDESKWALLPAPER.0 as usize => push(Ev::Bar(h.0 as isize, BarEv::Wallpaper)),
        WM_DPICHANGED => {
            push(Ev::Bar(h.0 as isize, BarEv::Display));
            return LRESULT(0); // we place ourselves
        }
        CB_APPBAR => push(Ev::Bar(h.0 as isize, BarEv::AppBar(w.0, l.0))),
        WM_UPDATE_DONE => push(Ev::Bar(h.0 as isize, BarEv::UpdateDone)),
        _ => {}
    }
    DefWindowProcW(h, msg, w, l)
}

pub fn create_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("MacDockMenuBar"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            w!("MacDockMenuBar"), w!("MacDock Menu Bar"), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None,
        )
        .unwrap()
    }
}

/// The hint under the "Show Desktop" button. One window shared by every bar: there is one pointer, so only one
/// bar can point at its button at a time.
static TIP: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn tip_wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, msg, w, l)
}

fn tip_window() -> HWND {
    let h = TIP.load(Ordering::Relaxed);
    if h != 0 {
        return HWND(h as *mut _);
    }
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tip_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("MacDockMenuBarTip"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            w!("MacDockMenuBarTip"),
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        )
        .unwrap_or_default();
        if !hwnd.0.is_null() {
            TIP.store(hwnd.0 as isize, Ordering::Relaxed);
        }
        hwnd
    }
}

fn hide_tip() {
    let h = TIP.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = ShowWindow(HWND(h as *mut _), SW_HIDE);
        }
    }
}

// ------------------------------------------------------------------ the bar

pub struct MenuBar {
    pub hwnd: HWND,
    shell: Shell,
    /// the screen this bar belongs to: the primary one for the main bar, its own monitor otherwise
    display: Display,
    /// the main bar: it is the one that samples the system (clock, battery, network), the others mirror it
    primary: bool,
    dpi: f64,
    screen_w: f64,
    screen_h: f64,
    appbar: bool,
    hidden: bool,
    tray: bool,
    ai: bool,
    battery_pct: bool,
    ai_gen: u64,
    ai_label: String,
    ai_pct: Option<f64>,
    ai_available: bool,
    ai_active: bool,
    surface: Option<Surface>,
    dark_text: bool, // the wallpaper behind the bar is bright, so the content is drawn black
    slots: Vec<Slot>,
    hover: Option<usize>,
    open: Option<usize>,  // its menu or flyout is up
    target: HWND,         // the last foreground window that isn't ours
    app_name: String,
    names: HashMap<u32, String>,
    clock: String,
    update: bool, // a newer release is out: dot on the logo, item in its menu
    battery: Option<(u8, bool, bool)>,
    net: Net,
    tracking: bool,
    dirty: bool,
    pub auto_hide_dock: bool,
    solid_opt: bool,      // Settings: go solid while a maximized window is under the bar
    covered: bool,        // such a window is under the bar now
    solid_mix: f32,       // 0 = the usual bar, 1 = solid; crossfades to `covered`
    solid_dark: bool,     // the colour the solid bar takes: dark in Windows dark mode
    reduce_motion: bool,  // snap instead of crossfading
    auto_hide_opt: bool,  // Settings: auto-hide the menu bar until cursor touches top edge
    edge_hidden: bool,    // currently hidden by auto_hide_opt
    last_top: Instant,
    notif_center: bool,
    net_speed: bool,
    show_lunar: bool,
    net_rx: u64,
    net_tx: u64,
    notif_unread: usize,
    notif_tick: u32,
}

/// What the main bar has already sampled: the other monitors' bars draw this instead of asking Windows (and the
/// network stack) again for every screen.
#[derive(Clone)]
pub struct BarState {
    app_name: String,
    clock: String,
    battery: Option<(u8, bool, bool)>,
    net: Net,
    update: bool,
    ai_label: String,
    ai_pct: Option<f64>,
    ai_available: bool,
    ai_active: bool,
    dark_text: bool,
    tray: bool,
    ai: bool,
    battery_pct: bool,
    target: HWND,
    notif_center: bool,
    net_speed: bool,
    show_lunar: bool,
    net_rx: u64,
    net_tx: u64,
    notif_unread: usize,
}

impl MenuBar {
    pub fn new(hwnd: HWND, tray: bool, ai: bool, battery_pct: bool) -> MenuBar {
        let b = power();
        let n = read_net();
        watch_net();
        let mut bar = MenuBar::bare(hwnd, Display::primary());
        bar.tray = tray;
        bar.ai = ai;
        bar.battery_pct = battery_pct;
        bar.battery = b;
        bar.net = n;
        bar
    }

    /// A bar on another monitor: it draws the state the main bar has already sampled (no timer, no polling).
    pub fn new_secondary(hwnd: HWND, display: Display) -> MenuBar {
        MenuBar::bare(hwnd, display)
    }

    fn bare(hwnd: HWND, display: Display) -> MenuBar {
        let (sw, sh, dpi) = display.dimensions();
        MenuBar {
            hwnd, shell: Shell::default(), display, primary: display.primary, dpi, screen_w: sw, screen_h: sh,
            appbar: false, hidden: false, tray: false, battery_pct: false,
            ai: false, ai_gen: u64::MAX, ai_label: String::new(), ai_pct: None, ai_available: false, ai_active: false,
            surface: None, dark_text: false, slots: Vec::new(), hover: None, open: None, target: HWND::default(),
            app_name: "File Explorer".into(), names: HashMap::new(), clock: clock_text(true), update: false, battery: None, net: Net::Off,
            tracking: false, dirty: true, auto_hide_dock: false,
            solid_opt: false, covered: false, solid_mix: 0.0, solid_dark: false, reduce_motion: false,
            auto_hide_opt: false, edge_hidden: false, last_top: Instant::now(),
            notif_center: true, net_speed: true, show_lunar: true,
            net_rx: 0, net_tx: 0, notif_unread: 0, notif_tick: 0,
        }
    }

    pub fn start(&mut self) {
        self.load_frost();
        unsafe {
            SetTimer(self.hwnd, TIMER_TICK, 1000, None);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.place();
        self.on_foreground(unsafe { GetForegroundWindow() });
        self.render();
    }

    /// Another monitor's bar: placed on its screen and drawn, but nothing of its own is sampled.
    pub fn start_secondary(&mut self) {
        self.place();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.dirty = true;
        self.render();
    }

    pub fn shutdown(&mut self) {
        self.unreserve();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn px(&self, v: f64) -> i32 {
        (v * self.dpi).round() as i32
    }

    /// Stretch across this bar's screen and reserve its strip.
    fn place(&mut self) {
        let d = if self.primary { Display::primary() } else { Display::get(self.display.id).unwrap_or(self.display) };
        self.display = d;
        (self.screen_w, self.screen_h, self.dpi) = d.dimensions();
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, d.rect.left, d.rect.top, self.px(self.screen_w), self.px(H), SWP_NOACTIVATE);
        }
        self.surface = None;
        self.dirty = true;
        if !self.hidden && !self.auto_hide_opt {
            self.reserve();
        }
    }

    /// A display was added, removed, moved or rescaled: refit this bar to it.
    pub fn apply_display(&mut self, d: Display) {
        self.display = d;
        self.place();
        self.render();
    }

    fn appbar_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: CB_APPBAR,
            uEdge: ABE_TOP,
            ..Default::default()
        }
    }

    fn reserve(&mut self) {
        let mut d = self.appbar_data();
        unsafe {
            if !self.appbar {
                if crate::taskbar::appbar_message(ABM_NEW, &mut d) == 0 {
                    return; // refused (e.g. we run at low integrity); maximized windows will slide under us
                }
                self.appbar = true;
            }
            let (l, t) = (self.display.rect.left, self.display.rect.top);
            d.rc = RECT { left: l, top: t, right: l + self.px(self.screen_w), bottom: t + self.px(H) };
            crate::taskbar::appbar_message(ABM_QUERYPOS, &mut d);
            d.rc.bottom = d.rc.top + self.px(H);
            crate::taskbar::appbar_message(ABM_SETPOS, &mut d);
        }
    }

    /// Explorer owns AppBar registrations; a new shell starts with an empty list.
    pub fn shell_restarted(&mut self) {
        self.appbar = false;
        if !self.hidden && !self.auto_hide_opt {
            self.reserve();
        }
    }

    pub fn ensure_reservation(&mut self) {
        if !self.appbar && !self.hidden && !self.auto_hide_opt {
            self.reserve();
        }
    }

    fn unreserve(&mut self) {
        if self.appbar {
            let mut d = self.appbar_data();
            unsafe {
                crate::taskbar::appbar_message(ABM_REMOVE, &mut d);
            }
            self.appbar = false;
        }
    }

    /// Out of the way while a fullscreen app (a game, a video) is in front.
    pub fn set_hidden(&mut self, on: bool) {
        if on == self.hidden {
            return;
        }
        self.hidden = on;
        unsafe {
            if on {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                hide_tip();
                if self.primary {
                    let _ = KillTimer(self.hwnd, TIMER_TICK);
                }
                if self.auto_hide_opt {
                    let _ = KillTimer(self.hwnd, TIMER_AUTO_HIDE);
                }
                self.surface = None;
                crate::gfx::trim_working_set();
            } else {
                if self.primary {
                    SetTimer(self.hwnd, TIMER_TICK, 1000, None);
                    self.tick();
                }
                if self.auto_hide_opt {
                    self.last_top = Instant::now();
                    SetTimer(self.hwnd, TIMER_AUTO_HIDE, 80, None);
                }
                if !self.auto_hide_opt || !self.edge_hidden {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    self.dirty = true;
                    self.render();
                }
            }
        }
    }

    pub fn on_foreground(&mut self, h: HWND) {
        if h.0.is_null() {
            return;
        }
        let pid = shell::window_pid(h);
        if pid == std::process::id() {
            return;
        }
        self.target = h;
        let name = match self.names.get(&pid) {
            Some(n) => n.clone(),
            None => {
                let (exe, aumid) = self.shell.process_info(pid);
                let aumid = shell::window_aumid(h).or(aumid);
                let is = |suffix: &str| exe.as_deref().is_some_and(|e| e.to_lowercase().ends_with(suffix));
                let name = if is("\\explorer.exe") {
                    "File Explorer".to_string()
                } else {
                    shell::friendly_name(exe.as_deref(), aumid.as_deref(), "File Explorer")
                };
                // a bare exe name ("notepad") reads better capitalized, like a real app name
                let mut c = name.chars();
                let name = match c.next() {
                    Some(f) if f.is_lowercase() => f.to_uppercase().chain(c).collect(),
                    _ => name,
                };
                // ApplicationFrameHost hosts many UWP apps under one pid: don't cache those
                if !is("applicationframehost.exe") {
                    if self.names.len() >= 64 {
                        self.names.clear();
                        self.names.shrink_to_fit();
                    }
                    self.names.insert(pid, name.clone());
                }
                name
            }
        };
        if name != self.app_name {
            self.app_name = name;
            self.dirty = true;
            self.render();
        }
    }

    /// Clock every second; battery too; the network every 5 s.
    fn tick(&mut self) {
        let c = clock_text(self.show_lunar);
        if c != self.clock {
            self.clock = c;
            self.dirty = true;
        }
        let u = crate::update::available().is_some();
        if u != self.update {
            self.update = u;
            self.dirty = true;
        }
        let b = power();
        if b != self.battery {
            self.battery = b;
            self.dirty = true;
        }
        if self.ai {
            self.read_ai();
        }
        if let Some(n) = net_now().filter(|n| *n != self.net) {
            self.net = n;
            self.dirty = true;
        }
        if self.net_speed {
            let rx = NET_RX_BPS.load(std::sync::atomic::Ordering::Relaxed);
            let tx = NET_TX_BPS.load(std::sync::atomic::Ordering::Relaxed);
            if rx != self.net_rx || tx != self.net_tx {
                self.net_rx = rx;
                self.net_tx = tx;
                self.dirty = true;
            }
        }
        NOTIF_CENTER_ON.store(self.notif_center, std::sync::atomic::Ordering::Relaxed);
        if self.notif_center {
            let u = NOTIF_UNREAD_CACHE.load(std::sync::atomic::Ordering::Relaxed);
            if u != self.notif_unread {
                self.notif_unread = u;
                self.dirty = true;
            }
            self.notif_tick = self.notif_tick.wrapping_add(1);
        }
    }

    /// Pick up a new AI usage summary: ring = the limit closest to running out, text = burn rate while busy.
    fn read_ai(&mut self) {
        let g = crate::ai_usage::generation();
        if g == self.ai_gen {
            return;
        }
        self.ai_gen = g;
        let Some(s) = crate::ai_usage::summary() else { return };
        let rate = s.active_rate();
        let pct = s.worst_pct();
        let label = if let Some(r) = rate {
            crate::i18n::fmt!("{}/s", "{}/秒", crate::ai_usage::compact(r))
        } else {
            pct.map(|p| format!("{p:.0}%")).unwrap_or_default()
        };
        let available = s.providers().next().is_some();
        if label != self.ai_label || pct != self.ai_pct || available != self.ai_available || rate.is_some() != self.ai_active {
            self.ai_label = label;
            self.ai_pct = pct;
            self.ai_available = available;
            self.ai_active = rate.is_some();
            self.dirty = true;
        }
    }

    pub fn handle(&mut self, e: BarEv) -> Option<BarAct> {
        match e {
            BarEv::Move(x) => {
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                    self.tracking = true;
                }
                let h = self.slot_at(x);
                if h != self.hover {
                    self.hover = h;
                    self.dirty = true;
                    self.hover_tip();
                }
            }
            BarEv::Leave => {
                self.tracking = false;
                hide_tip();
                if self.hover.is_some() {
                    self.hover = None;
                    self.dirty = true;
                }
            }
            BarEv::Up(x) => {
                let i = self.slot_at(x)?;
                return self.click(i);
            }
            BarEv::RightUp(x) => {
                let i = self.slot_at(x)?;
                match self.slots[i].item {
                    Item::Battery => shell::launch("ms-settings:batterysaver"),
                    Item::Net => shell::launch("ms-settings:network-wifi"),
                    _ => {}
                }
            }
            BarEv::Timer(TIMER_TICK) => self.tick(),
            BarEv::Timer(TIMER_DISPLAY) => {
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_DISPLAY);
                }
                self.place();
            }
            BarEv::Timer(TIMER_WALLPAPER) => {
                unsafe { let _ = KillTimer(self.hwnd, TIMER_WALLPAPER); }
                crate::gfx::forget_desktop();
                crate::flyout::forget_backdrop();
                self.load_frost();
            }
            BarEv::Timer(TIMER_SOLID) => self.step_solid(),
            BarEv::Timer(TIMER_AUTO_HIDE) => self.step_auto_hide(),
            BarEv::Timer(_) => {}
            BarEv::Display => unsafe {
                // let Windows settle (several messages arrive per change), then refit once
                SetTimer(self.hwnd, TIMER_DISPLAY, 400, None);
            },
            BarEv::AppBar(1 /* ABN_POSCHANGED */, _) => {
                if !self.hidden && !self.auto_hide_opt {
                    self.reserve();
                }
            }
            BarEv::AppBar(2 /* ABN_FULLSCREENAPP */, _) => return Some(BarAct::Fullscreen),
            BarEv::AppBar(..) => {}
            BarEv::UpdateDone => return self.update_done(),
            BarEv::Wallpaper => {
                crate::gfx::forget_desktop();
                crate::flyout::forget_backdrop();
                self.load_frost();
                unsafe { SetTimer(self.hwnd, TIMER_WALLPAPER, 3500, None) };
                self.render();
            }
        }
        self.render();
        None
    }

    /// Settings: the solid mode is on or off. Off, a bar that is solid right now goes back to the usual look.
    pub fn set_solid_option(&mut self, on: bool) {
        self.solid_opt = on;
        if !on {
            self.set_covered(false);
            self.render();
        }
    }

    /// Settings: Reduce motion snaps the solid bar instead of crossfading it.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
    }

    pub fn set_auto_hide(&mut self, on: bool) {
        if self.auto_hide_opt == on {
            return;
        }
        self.auto_hide_opt = on;
        if on {
            self.unreserve();
            self.last_top = Instant::now();
            if !self.hidden {
                unsafe { SetTimer(self.hwnd, TIMER_AUTO_HIDE, 80, None); }
            }
        } else {
            unsafe { let _ = KillTimer(self.hwnd, TIMER_AUTO_HIDE); }
            self.edge_hidden = false;
            if !self.hidden {
                self.reserve();
                unsafe { let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); }
                self.dirty = true;
                self.render();
            }
        }
    }

    fn step_auto_hide(&mut self) {
        if !self.auto_hide_opt || self.hidden {
            return;
        }
        let mut p = windows::Win32::Foundation::POINT::default();
        unsafe { let _ = GetCursorPos(&mut p); }
        let bar_h = self.px(H);
        let in_bar = !self.edge_hidden
            && p.x >= self.display.rect.left
            && p.x < self.display.rect.right
            && p.y >= self.display.rect.top
            && p.y < self.display.rect.top + bar_h + 4;
        if self.display.at_top(p) || in_bar || self.open.is_some() {
            self.last_top = Instant::now();
        }
        let want_hide = self.last_top.elapsed() >= Duration::from_millis(400);
        if want_hide != self.edge_hidden {
            self.edge_hidden = want_hide;
            unsafe {
                if want_hide {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                    hide_tip();
                    self.surface = None;
                    crate::gfx::trim_working_set();
                } else {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    self.dirty = true;
                    self.render();
                }
            }
        }
    }

    /// Once per refresh (main.rs, next to the fullscreen check): is a maximized window under the bar? Asks Windows
    /// only while the option is on, and only for the foreground window's rect; no hooks, no timer of its own.
    pub fn poll_covered(&mut self) {
        if !self.solid_opt || self.hidden {
            return;
        }
        let covered = unsafe { covers_bar(self.display.id, self.display.rect, self.px(H)) };
        self.set_covered(covered);
        self.render();
    }

    fn set_covered(&mut self, on: bool) {
        if on == self.covered {
            return;
        }
        self.covered = on;
        if on {
            self.solid_dark = crate::sysctl::system_dark();
        }
        if self.reduce_motion {
            self.solid_mix = if on { 1.0 } else { 0.0 };
            self.dirty = true;
        } else {
            unsafe { SetTimer(self.hwnd, TIMER_SOLID, 16, None) };
        }
    }

    /// One frame of the crossfade; the timer stops once the bar has reached its state.
    fn step_solid(&mut self) {
        let target = if self.covered { 1.0 } else { 0.0 };
        self.solid_mix = if self.solid_mix < target { (self.solid_mix + SOLID_STEP).min(target) } else { (self.solid_mix - SOLID_STEP).max(target) };
        self.dirty = true;
        if self.solid_mix == target {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_SOLID);
            }
        }
    }

    /// Draw again from scratch (the interface language changed).
    pub fn redraw(&mut self) {
        self.dirty = true;
        self.render();
    }

    /// A menu bar option changed in the Settings panel.
    pub fn set_option(&mut self, o: BarOpt, on: bool) {
        let f = match o {
            BarOpt::BatteryPercent => &mut self.battery_pct,
            BarOpt::AiUsage => &mut self.ai,
            BarOpt::TrayIcons => &mut self.tray,
        };
        if *f == on {
            return;
        }
        *f = on;
        if o == BarOpt::AiUsage && on {
            self.ai_gen = u64::MAX;
        }
        self.dirty = true;
        self.render();
    }

    pub fn set_extras_config(&mut self, notif_center: bool, net_speed: bool, show_lunar: bool) {
        let mut dirty = false;
        if self.notif_center != notif_center {
            self.notif_center = notif_center;
            dirty = true;
        }
        if self.net_speed != net_speed {
            self.net_speed = net_speed;
            NET_SPEED_ON.store(net_speed, std::sync::atomic::Ordering::Relaxed);
            dirty = true;
        }
        if self.show_lunar != show_lunar {
            self.show_lunar = show_lunar;
            self.clock = clock_text(show_lunar);
            dirty = true;
        }
        if dirty {
            self.dirty = true;
            self.render();
        }
    }

    pub fn refresh_notif_badge(&mut self) {
        if !self.notif_center {
            return;
        }
        let u = crate::badges::unread_notifications();
        if u != self.notif_unread {
            self.notif_unread = u;
            self.dirty = true;
            self.render();
        }
    }

    /// The extra under this item has closed (or opened): keep its button lit while it is up.
    pub fn set_open_extra(&mut self, e: Option<Extra>) {
        let want = e.and_then(|e| {
            self.slots.iter().position(|s| {
                matches!((s.item, e), (Item::Chevron, Extra::Tray) | (Item::Ai, Extra::Ai) | (Item::Battery, Extra::Battery) | (Item::Net, Extra::Wifi) | (Item::Cc, Extra::ControlCenter) | (Item::Clock, Extra::Calendar) | (Item::Apps, Extra::Launchpad) | (Item::Search, Extra::Spotlight) | (Item::Notif, Extra::Notifications))
            })
        });
        if want != self.open {
            self.open = want;
            self.dirty = true;
            self.render();
        }
    }

    /// Screen px span of an extra's button, for placing its flyout.
    pub fn extra_span(&self, e: Extra) -> Option<(i32, i32)> {
        let item = match e {
            Extra::Tray => Item::Chevron,
            Extra::Ai => Item::Ai,
            Extra::Battery => Item::Battery,
            Extra::Wifi => Item::Net,
            Extra::ControlCenter => Item::Cc,
            Extra::Calendar => Item::Clock,
            Extra::Settings => Item::Logo,
            Extra::Launchpad => Item::Apps,
            Extra::Spotlight => Item::Search,
            Extra::Notifications => Item::Notif,
        };
        self.slots.iter().find(|s| s.item == item).map(|s| (self.px(s.x), self.px(s.x + s.w)))
    }

    /// The hint under the "Show Desktop" button while the pointer is on it.
    fn hover_tip(&mut self) {
        let on = self.hover.is_some_and(|i| matches!(self.slots[i].item, Item::Desktop));
        let Some((sx, sw)) = self.slots.iter().find(|s| s.item == Item::Desktop).map(|s| (s.x, s.w)).filter(|_| on) else {
            hide_tip();
            return;
        };
        let dpi = self.dpi;
        let text = crate::i18n::fmt!("Show Desktop", "显示桌面");
        let f = Font { face: gfx::ui_face(), px: (12.0 * dpi).round() as i32, weight: 400 };
        let Some(t) = gfx::smooth_text(&text, f) else { return };
        let (pad_x, pad_y) = ((9.0 * dpi).round() as i32, (4.0 * dpi).round() as i32);
        let (w, h) = (t.width() as i32 + pad_x * 2, t.height() as i32 + pad_y * 2);
        let tip = tip_window();
        if tip.0.is_null() || w < 2 || h < 2 {
            return;
        }
        let Some(mut surf) = Surface::new(w as u32, h as u32) else { return };
        {
            let mut pm = surf.pixmap();
            if let Some(p) = gfx::rrect(0.0, 0.0, w as f32, h as f32, 6.0 * dpi as f32) {
                let mut paint = Paint::default();
                paint.set_color_rgba8(28, 28, 30, 240);
                paint.anti_alias = true;
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
            pm.draw_pixmap(pad_x, pad_y, t.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        let (l, t) = (self.display.rect.left, self.display.rect.top);
        let x = (l + ((sx + sw) * dpi) as i32 - w).max(l);
        let y = t + self.px(H) + (2.0 * dpi).round() as i32;
        unsafe {
            let _ = SetWindowPos(tip, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
            let _ = ShowWindow(tip, SW_SHOWNOACTIVATE);
        }
        surf.present(tip, x, y);
    }

    pub fn dpi(&self) -> f64 {
        self.dpi
    }

    pub fn bottom_px(&self) -> i32 {
        self.px(H)
    }

    /// The bar's left edge in screen px (its monitor's left).
    pub fn origin(&self) -> (i32, i32) {
        (self.display.rect.left, self.display.rect.top)
    }

    /// The whole screen this bar sits on, in screen px.
    pub fn monitor_rect(&self) -> RECT {
        self.display.rect
    }

    /// The display this bar was last fitted to.
    pub fn display(&self) -> Display {
        self.display
    }

    /// The state to hand to the other monitors' bars.
    pub fn state(&self) -> BarState {
        BarState {
            app_name: self.app_name.clone(),
            clock: self.clock.clone(),
            battery: self.battery,
            net: self.net,
            update: self.update,
            ai_label: self.ai_label.clone(),
            ai_pct: self.ai_pct,
            ai_available: self.ai_available,
            ai_active: self.ai_active,
            dark_text: self.dark_text,
            tray: self.tray,
            ai: self.ai,
            battery_pct: self.battery_pct,
            target: self.target,
            notif_center: self.notif_center,
            net_speed: self.net_speed,
            show_lunar: self.show_lunar,
            net_rx: self.net_rx,
            net_tx: self.net_tx,
            notif_unread: self.notif_unread,
        }
    }

    /// Draw what the main bar sampled instead of sampling it again.
    pub fn apply_state(&mut self, s: &BarState) {
        let mut dirty = false;
        if self.app_name != s.app_name {
            self.app_name = s.app_name.clone();
            dirty = true;
        }
        if self.clock != s.clock {
            self.clock = s.clock.clone();
            dirty = true;
        }
        if self.battery != s.battery {
            self.battery = s.battery;
            dirty = true;
        }
        if self.net != s.net {
            self.net = s.net;
            dirty = true;
        }
        if self.update != s.update {
            self.update = s.update;
            dirty = true;
        }
        if self.ai_label != s.ai_label {
            self.ai_label = s.ai_label.clone();
            dirty = true;
        }
        if self.ai_pct != s.ai_pct {
            self.ai_pct = s.ai_pct;
            dirty = true;
        }
        if self.ai_available != s.ai_available {
            self.ai_available = s.ai_available;
            dirty = true;
        }
        if self.ai_active != s.ai_active {
            self.ai_active = s.ai_active;
            dirty = true;
        }
        if self.dark_text != s.dark_text {
            self.dark_text = s.dark_text;
            dirty = true;
        }
        if self.tray != s.tray {
            self.tray = s.tray;
            dirty = true;
        }
        if self.ai != s.ai {
            self.ai = s.ai;
            dirty = true;
        }
        if self.battery_pct != s.battery_pct {
            self.battery_pct = s.battery_pct;
            dirty = true;
        }
        if self.notif_center != s.notif_center { self.notif_center = s.notif_center; dirty = true; }
        if self.net_speed != s.net_speed { self.net_speed = s.net_speed; dirty = true; }
        if self.show_lunar != s.show_lunar { self.show_lunar = s.show_lunar; dirty = true; }
        if self.net_rx != s.net_rx || self.net_tx != s.net_tx { self.net_rx = s.net_rx; self.net_tx = s.net_tx; dirty = true; }
        if self.notif_unread != s.notif_unread { self.notif_unread = s.notif_unread; dirty = true; }
        self.target = s.target;
        if dirty {
            self.dirty = true;
            self.render();
        }
    }

    fn slot_at(&self, x_px: i32) -> Option<usize> {
        let x = x_px as f64 / self.dpi;
        self.slots.iter().position(|s| x >= s.x - GAP && x < s.x + s.w + GAP)
    }

    fn click(&mut self, i: usize) -> Option<BarAct> {
        let s = &self.slots[i];
        let (l, r) = (self.px(s.x), self.px(s.x + s.w));
        match s.item {
            Item::Logo | Item::App | Item::Menu(_) => return self.show_menu(i),
            Item::Chevron => return Some(BarAct::Flyout(Extra::Tray, l, r)),
            Item::Ai => return Some(BarAct::Flyout(Extra::Ai, l, r)),
            Item::Battery => return Some(BarAct::Flyout(Extra::Battery, l, r)),
            Item::Net | Item::NetSpeed => return Some(BarAct::Flyout(Extra::Wifi, l, r)),
            Item::Cc => return Some(BarAct::Flyout(Extra::ControlCenter, l, r)),
            Item::Search => return Some(BarAct::Flyout(Extra::Spotlight, l, r)),
            Item::Apps => return Some(BarAct::Flyout(Extra::Launchpad, l, r)),
            Item::Notif => return Some(BarAct::Flyout(Extra::Notifications, l, r)),
            Item::Clock => return Some(BarAct::Flyout(Extra::Calendar, l, r)),
            Item::Desktop => {
                hide_tip();
                toggle_desktop();
                return None;
            }
        }
    }

    // -------------------------------------------------------------- menus

    fn show_menu(&mut self, mut i: usize) -> Option<BarAct> {
        loop {
            let (entries, acts) = self.menu_entries(self.slots[i].item);
            self.open = Some(i);
            self.dirty = true;
            self.render();
            let (l, t) = (self.display.rect.left, self.display.rect.top);
            let result = menu::bar_popup(self.hwnd, &entries, l + self.px(self.slots[i].x), t + self.px(H) + 1, self.dpi);
            self.open = None;
            self.hover = None;
            self.dirty = true;
            if let menu::MenuResult::BarClick(x) = result {
                if let Some(next) = self.slot_at(x).filter(|&next| next != i) {
                    if matches!(self.slots[next].item, Item::Logo | Item::App | Item::Menu(_)) {
                        i = next;
                        continue;
                    }
                    self.render();
                    return self.click(next);
                }
            }
            self.render();
            return match result {
                menu::MenuResult::Chosen(row) => self.run(acts.into_iter().nth(row)?),
                _ => None,
            };
        }
    }

    fn menu_entries(&self, item: Item) -> (Vec<Entry>, Vec<Do>) {
        let app = self.display_app_name().to_string();
        match item {
            Item::Logo => self.system_menu(),
            Item::App => split(vec![
                (Entry::item(crate::i18n::fill("Hide {}", &app)), Do::HideApp),
                (Entry::item("Hide Others"), Do::HideOthers),
                (Entry::Sep, Do::None),
                (Entry::item(crate::i18n::fill("Quit {}", &app)), Do::QuitApp),
            ]),
            Item::Menu("File") => split(vec![
                (Entry::item("New Window").gesture("Ctrl+N"), Do::Keys(&[VK_CONTROL, b'N'])),
                (Entry::item("New Tab").gesture("Ctrl+T"), Do::Keys(&[VK_CONTROL, b'T'])),
                (Entry::item("Open…").gesture("Ctrl+O"), Do::Keys(&[VK_CONTROL, b'O'])),
                (Entry::Sep, Do::None),
                (Entry::item("Save").gesture("Ctrl+S"), Do::Keys(&[VK_CONTROL, b'S'])),
                (Entry::item("Save As…").gesture("Ctrl+Shift+S"), Do::Keys(&[VK_CONTROL, VK_SHIFT, b'S'])),
                (Entry::item("Print…").gesture("Ctrl+P"), Do::Keys(&[VK_CONTROL, b'P'])),
                (Entry::Sep, Do::None),
                (Entry::item("Close Window").gesture("Alt+F4"), Do::CloseWindow),
            ]),
            Item::Menu("Edit") => split(vec![
                (Entry::item("Undo").gesture("Ctrl+Z"), Do::Keys(&[VK_CONTROL, b'Z'])),
                (Entry::item("Redo").gesture("Ctrl+Y"), Do::Keys(&[VK_CONTROL, b'Y'])),
                (Entry::Sep, Do::None),
                (Entry::item("Cut").gesture("Ctrl+X"), Do::Keys(&[VK_CONTROL, b'X'])),
                (Entry::item("Copy").gesture("Ctrl+C"), Do::Keys(&[VK_CONTROL, b'C'])),
                (Entry::item("Paste").gesture("Ctrl+V"), Do::Keys(&[VK_CONTROL, b'V'])),
                (Entry::item("Select All").gesture("Ctrl+A"), Do::Keys(&[VK_CONTROL, b'A'])),
                (Entry::Sep, Do::None),
                (Entry::item("Find…").gesture("Ctrl+F"), Do::Keys(&[VK_CONTROL, b'F'])),
                (Entry::Sep, Do::None),
                (Entry::item("Emoji & Symbols").gesture("Win+."), Do::Keys(&[VK_LWIN, 0xBE])),
            ]),
            Item::Menu("View") => split(vec![
                (Entry::item("Enter Full Screen").gesture("F11"), Do::Keys(&[VK_F11])),
                (Entry::Sep, Do::None),
                (Entry::item("Zoom In").gesture("Ctrl+="), Do::Keys(&[VK_CONTROL, 0xBB])),
                (Entry::item("Zoom Out").gesture("Ctrl+-"), Do::Keys(&[VK_CONTROL, 0xBD])),
                (Entry::item("Actual Size").gesture("Ctrl+0"), Do::Keys(&[VK_CONTROL, b'0'])),
            ]),
            Item::Menu("Window") => split(vec![
                (Entry::item("Minimize").gesture("Win+↓"), Do::Minimize),
                (Entry::item("Zoom"), Do::Zoom),
                (Entry::Sep, Do::None),
                (Entry::item("Move to Left Half").gesture("Win+←"), Do::Keys(&[VK_LWIN, 0x25])),
                (Entry::item("Move to Right Half").gesture("Win+→"), Do::Keys(&[VK_LWIN, 0x27])),
                (Entry::Sep, Do::None),
                (Entry::item("Mission Control").gesture("Win+Tab"), Do::KeysNow(&[VK_LWIN, 0x09])),
            ]),
            Item::Menu(_) => split(vec![
                (Entry::item(crate::i18n::fill("{} Help", &app)).gesture("F1"), Do::Keys(&[0x70])),
                (Entry::item("Windows Tips"), Do::Launch("ms-get-started:")),
            ]),
            _ => unreachable!("only menu titles have entries"),
        }
    }

    fn system_menu(&self) -> (Vec<Entry>, Vec<Do>) {
        split(vec![
            (Entry::item("About This PC"), Do::Launch("ms-settings:about")),
            match crate::update::available() {
                Some((v, _)) => (Entry::item(crate::i18n::fill("Update Available: MacDock {}…", &v.to_string())), Do::OpenUpdate),
                None => (Entry::item("Check for MacDock Updates…"), Do::CheckUpdate),
            },
            (Entry::Sep, Do::None),
            (Entry::item("System Settings…"), Do::Launch("ms-settings:")),
            (Entry::item("Microsoft Store…"), Do::Launch("ms-windows-store:")),
            (Entry::Sep, Do::None),
            (Entry::item("Force Quit…").gesture("Ctrl+Shift+Esc"), Do::Launch("taskmgr.exe")),
            (Entry::Sep, Do::None),
            (Entry::item("Sleep"), Do::Sleep),
            (Entry::item("Restart…"), Do::Restart),
            (Entry::item("Shut Down…"), Do::ShutDown),
            (Entry::Sep, Do::None),
            (Entry::item("Lock Screen").gesture("Win+L"), Do::Lock),
            (Entry::Sep, Do::None),
            (Entry::item("Show Battery Percentage").checked(self.battery_pct), Do::Opt(BarOpt::BatteryPercent)),
            (Entry::item("Show AI Usage").checked(self.ai), Do::Opt(BarOpt::AiUsage)),
            (Entry::item("Show Tray Icons").checked(self.tray), Do::Opt(BarOpt::TrayIcons)),
            (Entry::Sep, Do::None),
            (Entry::item("Automatically Hide Dock").checked(self.auto_hide_dock), Do::AutoHide),
            (Entry::item("Open MacDock at Login").checked(at_login()), Do::Login),
            (Entry::item("MacDock Settings…"), Do::Settings),
            (Entry::item("Quit MacDock"), Do::Quit),
        ])
    }

    fn target_ok(&self) -> bool {
        !self.target.0.is_null() && unsafe { IsWindow(self.target) }.as_bool()
    }

    fn run(&mut self, d: Do) -> Option<BarAct> {
        match d {
            Do::None => {}
            Do::Keys(k) => {
                // hand focus back to the app the user was in, then send it the shortcut
                if self.target_ok() {
                    shell::activate(self.target);
                    std::thread::sleep(Duration::from_millis(90));
                    key(k);
                }
            }
            Do::KeysNow(k) => key(k),
            Do::Launch(t) => shell::launch(t),
            Do::HideApp | Do::QuitApp | Do::HideOthers => {
                if self.target_ok() {
                    let pid = shell::window_pid(self.target);
                    for w in self.shell.app_windows() {
                        match d {
                            Do::HideApp if w.pid == pid => shell::minimize(w.hwnd),
                            Do::HideOthers if w.pid != pid => shell::minimize(w.hwnd),
                            Do::QuitApp if w.pid == pid => shell::close(w.hwnd),
                            _ => {}
                        }
                    }
                }
            }
            Do::CloseWindow => {
                if self.target_ok() {
                    shell::close(self.target);
                }
            }
            Do::Minimize => {
                if self.target_ok() {
                    shell::minimize(self.target);
                }
            }
            Do::Zoom => {
                if self.target_ok() {
                    let cmd = if unsafe { IsZoomed(self.target) }.as_bool() { SC_RESTORE } else { SC_MAXIMIZE };
                    unsafe {
                        let _ = PostMessageW(self.target, WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
                    }
                }
            }
            Do::Sleep => unsafe {
                let _ = SetSuspendState(false, false, false);
            },
            Do::Restart => {
                if confirm(self.hwnd, crate::i18n::t("Restart now?")) {
                    shell::run_hidden("shutdown.exe", "/r /t 0");
                }
            }
            Do::ShutDown => {
                if confirm(self.hwnd, crate::i18n::t("Shut down now?")) {
                    shell::run_hidden("shutdown.exe", "/s /t 0");
                }
            }
            Do::Lock => unsafe {
                let _ = LockWorkStation();
            },
            Do::AutoHide => return Some(BarAct::ToggleAutoHide),
            Do::Opt(o) => {
                let f = match o {
                    BarOpt::BatteryPercent => &mut self.battery_pct,
                    BarOpt::AiUsage => &mut self.ai,
                    BarOpt::TrayIcons => &mut self.tray,
                };
                *f = !*f;
                let on = *f;
                if o == BarOpt::AiUsage && on {
                    self.ai_gen = u64::MAX; // read the summary again on the next tick
                }
                self.dirty = true;
                self.render();
                return Some(BarAct::Option(o, on));
            }
            Do::Login => toggle_login(),
            Do::Settings => return Some(BarAct::OpenSettings),
            Do::OpenUpdate => {
                if let Some((v, url)) = crate::update::available() {
                    return self.offer_update(&v, &url);
                }
            }
            Do::CheckUpdate => {
                let cur = crate::update::CURRENT;
                match crate::update::check() {
                    Ok(Some((v, url))) => {
                        self.update = true;
                        return self.offer_update(&v, &url);
                    }
                    Ok(None) => inform(self.hwnd, &crate::i18n::fmt!("MacDock {cur} is the latest version.", "MacDock {cur} 已是最新版本。")),
                    Err(e) => inform(self.hwnd, &crate::i18n::fmt!("Could not check for updates: {e}.", "检查更新失败：{e}。")),
                }
                self.update = crate::update::available().is_some();
                self.dirty = true;
                self.render();
            }
            Do::Quit => return Some(BarAct::Quit),
        }
        None
    }

    /// "Install and restart" (the exe is swapped in place, see update::install), or the release page.
    fn offer_update(&mut self, v: &str, url: &str) -> Option<BarAct> {
        let cur = crate::update::CURRENT;
        let q = crate::i18n::fmt!("MacDock {v} is available (you have {cur}).

Install it now? MacDock downloads it, checks it and restarts.

Yes: install and restart
No: open the release page", "发现新版本 MacDock {v}，当前版本为 {cur}。

是否立即安装？MacDock 将下载并校验更新，然后重新启动。

是：安装并重启
否：打开发布页面");
        let t = shell::wide(&q);
        let answer = unsafe { MessageBoxW(self.hwnd, windows::core::PCWSTR(t.as_ptr()), w!("MacDock"), MB_YESNOCANCEL | MB_ICONQUESTION | MB_TOPMOST) };
        if answer == IDNO {
            shell::launch(url);
        }
        if answer != IDYES {
            return None;
        }
        // the download takes seconds: a worker does it and posts WM_UPDATE_DONE back, so the bar and dock keep going
        let (h, v, url) = (self.hwnd.0 as isize, v.to_string(), url.to_string());
        if !crate::update::begin_install() {
            return None; // one is already on its way
        }
        std::thread::spawn(move || {
            let r = crate::update::install(&v);
            crate::update::finish_install(r.map(|()| v.clone()).map_err(|e| (v, url, e)));
            unsafe {
                let _ = PostMessageW(HWND(h as *mut _), WM_UPDATE_DONE, WPARAM(0), LPARAM(0));
            }
        });
        None
    }

    fn update_done(&mut self) -> Option<BarAct> {
        match crate::update::take_install()? {
            Ok(_) => Some(BarAct::Restart),
            Err((v, url, e)) => {
                if confirm(self.hwnd, &crate::i18n::fmt!("Could not install MacDock {v}: {e}.

Open the release page to update by hand?", "安装 MacDock {v} 失败：{e}。

是否打开发布页面手动更新？")) {
                    shell::launch(&url);
                }
                None
            }
        }
    }

    // -------------------------------------------------------------- layout and drawing

    fn display_app_name(&self) -> &str {
        if self.app_name == "File Explorer" { crate::i18n::t("File Explorer") } else { &self.app_name }
    }

    fn font(&self, weight: i32) -> Font {
        Font { face: gfx::ui_face(), px: (FONT_PX * self.dpi).round() as i32, weight }
    }

    fn glyph_font(&self, px: f64) -> Font {
        Font { face: gfx::ICONS, px: (px * self.dpi).round() as i32, weight: 400 }
    }

    fn text_w(&self, s: &str, f: Font) -> f64 {
        gfx::smooth_text_width(s, f) / self.dpi
    }

    fn battery_text(&self) -> String {
        match self.battery {
            // macOS hides the number by default; we still show it when the battery runs low
            Some((pct, ac, _)) if self.battery_pct || (pct <= 20 && !ac) => format!("{pct}%"),
            _ => String::new(),
        }
    }

    /// Content width (DIPs) of each item.
    fn content_w(&self, it: Item) -> f64 {
        match it {
            Item::Logo => 13.0,
            Item::App => self.text_w(self.display_app_name(), self.font(600)),
            Item::Menu(m) => self.text_w(crate::i18n::t(m), self.font(400)),
            Item::Chevron => self.text_w("\u{E70E}", self.glyph_font(11.0)),
            Item::Ai => 14.0 + if self.ai_label.is_empty() { 0.0 } else { 5.0 + self.text_w(&self.ai_label, self.font(400)) },
            Item::Battery => {
                let show_pct = !self.battery_text().is_empty();
                let plugged = self.battery.is_some_and(|(_, ac, _)| ac);
                if show_pct && plugged { 34.0 } else { 28.0 }
            }
            Item::NetSpeed => 44.0,
            Item::Net => if matches!(self.net, Net::WifiLimited | Net::WiredLimited) { 17.0 + NET_BANG } else { 17.0 },
            Item::Search => self.text_w("\u{E721}", self.glyph_font(GLYPH_PX)),
            Item::Apps => self.text_w("\u{F0E2}", self.glyph_font(GLYPH_PX)),
            Item::Cc => 17.0,
            Item::Notif => 15.0,
            Item::Clock => self.text_w(&self.clock, self.font(400)),
            Item::Desktop => 17.0,
        }
    }

    fn layout(&mut self) {
        let mut slots = Vec::new();
        let mut x = SIDE;
        for it in [Item::Logo, Item::App, Item::Menu("File"), Item::Menu("Edit"), Item::Menu("View"), Item::Menu("Window"), Item::Menu("Help")] {
            let w = self.content_w(it) + PAD_X * 2.0;
            slots.push(Slot { item: it, x: x + GAP, w });
            x += w + GAP * 2.0;
        }
        let mut right = vec![];
        if self.tray {
            right.push(Item::Chevron);
        }
        if self.ai && self.ai_available {
            right.push(Item::Ai);
        }
        if self.battery.is_some() {
            right.push(Item::Battery);
        }
        if self.net_speed {
            right.push(Item::NetSpeed);
        }
        right.extend([Item::Net, Item::Apps, Item::Search, Item::Cc]);
        if self.notif_center {
            right.push(Item::Notif);
        }
        right.extend([Item::Clock, Item::Desktop]);
        let mut x = self.screen_w - SIDE;
        for it in right.into_iter().rev() {
            let pad = if it == Item::NetSpeed { 2.0 } else { PAD_X };
            let w = self.content_w(it) + pad * 2.0;
            if it == Item::NetSpeed {
                // Hug right up against the network icon for a cohesive cluster
                x += PAD_X - 2.0;
            }
            x -= w + GAP;
            slots.push(Slot { item: it, x, w });
            x -= GAP;
        }
        self.slots = slots;
    }

    pub fn render(&mut self) {
        if !self.dirty || self.hidden {
            return;
        }
        self.dirty = false;
        self.layout();
        let (w, h) = (self.px(self.screen_w).max(1) as u32, self.px(H).max(1) as u32);
        if self.surface.as_ref().is_none_or(|s| s.w != w || s.h != h) {
            self.surface = Surface::new(w, h);
        }
        let Some(mut sf) = self.surface.take() else { return };
        let dpi = self.dpi as f32;
        // the content colour: white over the wallpaper, or the opposite of the solid colour once it is mostly solid
        let text_dark = if self.solid_mix >= 0.5 { !self.solid_dark } else { self.dark_text };
        {
            let mut pm = sf.pixmap();
            // macOS 26: no bar at all, the content sits on the wallpaper. The bar's own pixels stay at alpha 1 so
            // the whole strip still takes clicks; hover / open highlights go on that layer, under the content.
            pm.fill(Color::from_rgba8(0, 0, 0, 1));
            if self.solid_mix > 0.0 {
                // a maximized window under the bar: a solid bar fades in over it, dark or light by the system theme
                let v = if self.solid_dark { 30 } else { 246 };
                pm.fill(Color::from_rgba8(v, v, v, (self.solid_mix * 255.0).round().max(1.0) as u8));
            }
        }
        let mut content = Pixmap::new(w, h).unwrap();
        for (i, s) in self.slots.iter().enumerate() {
            let lit = if self.open == Some(i) { 0x40 } else if self.hover == Some(i) { 0x30 } else { 0 };
            if lit > 0 {
                if let Some(p) = gfx::rrect(s.x as f32 * dpi, 3.0 * dpi, s.w as f32 * dpi, (H as f32 - 6.0) * dpi, 5.0 * dpi) {
                    let mut paint = Paint::default();
                    if text_dark {
                        paint.set_color_rgba8(0, 0, 0, lit / 2);
                    } else {
                        paint.set_color_rgba8(255, 255, 255, lit);
                    }
                    paint.anti_alias = true;
                    sf.pixmap().fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            let cx = (s.x + PAD_X) as f32 * dpi; // content left
            let mid = H as f32 / 2.0 * dpi;
            match s.item {
                Item::Logo => {
                    draw_logo(&mut content, cx, mid, dpi);
                    if self.update {
                        // update available: a small blue dot on the logo's top-right corner, like a badge
                        if let Some(p) = tiny_skia::PathBuilder::from_circle(cx + 13.0 * dpi, mid - 6.5 * dpi, 3.2 * dpi) {
                            let mut paint = Paint::default();
                            paint.set_color_rgba8(0xFF, 0x84, 0x0A, 0xFF); // BGRA: #0A84FF
                            paint.anti_alias = true;
                            content.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                        }
                    }
                }
                Item::App => self.draw_text(&mut content, self.display_app_name(), self.font(600), cx, mid),
                Item::Menu(m) => self.draw_text(&mut content, crate::i18n::t(m), self.font(400), cx, mid),
                Item::Chevron => self.draw_text(&mut content, "\u{E70E}", self.glyph_font(11.0), cx, mid),
                Item::Ai => {
                    draw_ai_ring(&mut content, cx + 7.0 * dpi, mid, 6.0 * dpi, dpi, self.ai_pct, self.ai_active);
                    if !self.ai_label.is_empty() {
                        self.draw_text(&mut content, &self.ai_label, self.font(400), cx + 19.0 * dpi, mid);
                    }
                }
                Item::Battery => {
                    let show_pct = !self.battery_text().is_empty();
                    if let Some((pct, ac, charging)) = self.battery {
                        draw_battery_inner(
                            &mut content,
                            cx,
                            mid - 6.5 * dpi + 0.5 * dpi,
                            28.0 * dpi,
                            13.0 * dpi,
                            dpi,
                            pct,
                            ac,
                            charging,
                            show_pct,
                        );
                    }
                }
                Item::NetSpeed => {
                    let up = format!("↑{}", fmt_speed(self.net_tx));
                    let dn = format!("↓{}", fmt_speed(self.net_rx));
                    let sf = Font { face: gfx::ui_face(), px: (8.5 * self.dpi).round().max(8.0) as i32, weight: 600 };
                    let right_edge = (s.x + s.w - 2.0) as f32 * dpi;
                    let uw = gfx::smooth_text_width(&up, sf) as f32;
                    let dw = gfx::smooth_text_width(&dn, sf) as f32;
                    self.draw_text(&mut content, &up, sf, (right_edge - uw).max(s.x as f32 * dpi), mid - 4.8 * dpi);
                    self.draw_text(&mut content, &dn, sf, (right_edge - dw).max(s.x as f32 * dpi), mid + 5.2 * dpi);
                }
                Item::Net => match self.net {
                    Net::Wired => self.draw_text(&mut content, "\u{E839}", self.glyph_font(GLYPH_PX), cx, mid),
                    Net::Wifi(b) => draw_wifi(&mut content, cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi, b, false),
                    Net::WifiLimited => {
                        draw_wifi(&mut content, cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi, 0, true);
                        draw_bang(&mut content, cx + (17.0 + NET_BANG as f32 * 0.55) * dpi, mid - 6.25 * dpi, 12.5 * dpi);
                    }
                    Net::WiredLimited => {
                        self.draw_text(&mut content, "\u{E839}", self.glyph_font(GLYPH_PX), cx, mid);
                        draw_bang(&mut content, cx + (17.0 + NET_BANG as f32 * 0.55) * dpi, mid - 6.25 * dpi, 12.5 * dpi);
                    }
                    Net::Off => draw_wifi_slashed(&mut content, cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi),
                },
                Item::Search => self.draw_text(&mut content, "\u{E721}", self.glyph_font(GLYPH_PX), cx, mid),
                Item::Apps => self.draw_text(&mut content, "\u{F0E2}", self.glyph_font(GLYPH_PX), cx, mid),
                Item::Cc => draw_cc(&mut content, cx, mid, dpi),
                Item::Notif => {
                    self.draw_text(&mut content, "\u{EA8F}", self.glyph_font(GLYPH_PX), cx, mid);
                    if self.notif_unread > 0 {
                        if let Some(p) = tiny_skia::PathBuilder::from_circle(cx + 12.0 * dpi, mid - 5.5 * dpi, 3.0 * dpi) {
                            let mut paint = Paint::default();
                            paint.set_color_rgba8(0x45, 0x3B, 0xFF, 0xFF);
                            paint.anti_alias = true;
                            content.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                        }
                    }
                }
                Item::Clock => self.draw_text(&mut content, &self.clock, self.font(400), cx, mid),
                Item::Desktop => draw_show_desktop(&mut content, cx, mid, dpi),
            }
        }
        if text_dark {
            // bright wallpaper: the white glyphs turn black (coloured ones, like a charging battery, stay)
            for px in content.pixels_mut() {
                let (r, g, b) = (px.red(), px.green(), px.blue());
                if r.max(g).max(b) - r.min(g).min(b) < 24 {
                    *px = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 0, px.alpha()).unwrap();
                }
            }
        } else {
            // dark wallpaper: white content with a soft shadow, like macOS
            let mut shadow = content.clone();
            for px in shadow.pixels_mut() {
                *px = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 0, (px.alpha() as u16 * 110 / 255) as u8).unwrap();
            }
            gfx::blur(&mut shadow, 2.0 * dpi);
            sf.pixmap().draw_pixmap(0, (0.5 * dpi).round() as i32, shadow.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        sf.pixmap().draw_pixmap(0, 0, content.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        sf.present(self.hwnd, self.display.rect.left, self.display.rect.top);
        self.surface = Some(sf);
    }

    /// Look at the wallpaper's top strip: bright means black content, as macOS does.
    fn load_frost(&mut self) {
        if !self.primary {
            return; // the main bar reads the wallpaper; this one draws what it found
        }
        let fw = 128u32;
        let fh = (fw as f64 * self.screen_h / self.screen_w).round().max(1.0) as u32;
        if let Some(fr) = gfx::wallpaper(fw, fh) {
            let rows = ((fh as f64 * H / self.screen_h).ceil() as u32 + 1).min(fh);
            let d = fr.data();
            let n = (rows * fw) as usize;
            let sum: f64 = (0..n).map(|p| p * 4).map(|i| 0.0722 * d[i] as f64 + 0.7152 * d[i + 1] as f64 + 0.2126 * d[i + 2] as f64).sum();
            self.dark_text = n > 0 && sum / n as f64 / 255.0 > 0.62;
        }
        self.dirty = true;
    }

    fn draw_text(&self, pm: &mut Pixmap, s: &str, f: Font, x: f32, mid: f32) {
        if let Some(t) = gfx::smooth_text(s, f) {
            let y = (mid - t.height() as f32 / 2.0).round() as i32;
            pm.draw_pixmap(x.round() as i32, y, t.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
}

enum Do {
    None,
    Keys(&'static [u8]),
    KeysNow(&'static [u8]),
    Launch(&'static str),
    HideApp,
    HideOthers,
    QuitApp,
    CloseWindow,
    Minimize,
    Zoom,
    Sleep,
    Restart,
    ShutDown,
    Lock,
    AutoHide,
    Opt(BarOpt),
    Login,
    Settings,
    OpenUpdate,
    CheckUpdate,
    Quit,
}

fn split(v: Vec<(Entry, Do)>) -> (Vec<Entry>, Vec<Do>) {
    v.into_iter().unzip()
}

// ------------------------------------------------------------------ glyphs (pixels)

fn white(a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(255, 255, 255, a);
    p.anti_alias = true;
    p
}

/// The foreground window is a window of this monitor's width that reaches this bar's bottom edge: a maximized one
/// (Windows keeps it under the AppBar space). GetWindowRect includes the invisible resize border, hence the slack.
unsafe fn covers_bar(mon: HMONITOR, m: RECT, bar_px: i32) -> bool {
    let fg = GetForegroundWindow();
    if fg.0.is_null() || shell::window_pid(fg) == std::process::id() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
        return false;
    }
    if GetWindowLongPtrW(fg, GWL_EXSTYLE) & WS_EX_TOOLWINDOW.0 as isize != 0 {
        return false;
    }
    let mut cls = [0u16; 64];
    let n = GetClassNameW(fg, &mut cls) as usize;
    let cls = String::from_utf16_lossy(&cls[..n]);
    if ["Progman", "WorkerW", "Shell_TrayWnd"].contains(&cls.as_str()) {
        return false;
    }
    // the window has to be on this bar's screen, not on another one
    if MonitorFromWindow(fg, MONITOR_DEFAULTTONULL) != mon {
        return false;
    }
    let mut r = RECT::default();
    if GetWindowRect(fg, &mut r).is_err() {
        return false;
    }
    const SLACK: i32 = 16; // the invisible border of a maximized window
    r.left <= m.left + SLACK && r.right >= m.right - SLACK && r.top <= m.top + bar_px + 2 && r.bottom > m.top + bar_px
}

fn draw_logo(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    let s = 13.0 * dpi;
    let cell = s / 2.0;
    let m = 0.6 * dpi;
    for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        if let Some(r) = Rect::from_xywh(x + i * cell + m, mid - s / 2.0 + j * cell + m, cell - 2.0 * m, cell - 2.0 * m) {
            pm.fill_rect(r, &white(255), Transform::identity(), None);
        }
    }
}

/// A screen on a stand with a window on it: "show desktop". Stroked rather than a font glyph, so it reads the
/// same whatever the interface font is.
fn draw_show_desktop(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    let stroke = Stroke { width: (1.3 * dpi).max(1.0), line_join: LineJoin::Round, line_cap: LineCap::Round, ..Default::default() };
    let (w, h) = (16.0 * dpi, 9.5 * dpi);
    let top = mid - (h + 3.0 * dpi) / 2.0;
    let inset = stroke.width / 2.0;
    if let Some(p) = gfx::rrect(x + inset, top + inset, w - stroke.width, h - stroke.width, 2.0 * dpi) {
        pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
    }
    // the stand: a short post and the foot
    let mut pb = PathBuilder::new();
    pb.move_to(x + w / 2.0, top + h);
    pb.line_to(x + w / 2.0, top + h + 1.6 * dpi + inset);
    pb.move_to(x + w / 2.0 - 2.6 * dpi, top + h + 1.6 * dpi + inset);
    pb.line_to(x + w / 2.0 + 2.6 * dpi, top + h + 1.6 * dpi + inset);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
    }
    // the window that is about to be pushed aside
    if let Some(p) = gfx::rrect(x + 3.2 * dpi, top + 2.4 * dpi, 6.4 * dpi, 4.2 * dpi, 0.9 * dpi) {
        pm.fill_path(&p, &white(220), FillRule::Winding, Transform::identity(), None);
    }
}

/// Two switch pills, knob left in the top one and right in the bottom one.
fn draw_cc(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    let (w, h, gap) = (17.0 * dpi, 7.0 * dpi, 2.0 * dpi);
    let top = mid - (h * 2.0 + gap) / 2.0;
    let stroke = Stroke { width: 1.3 * dpi, ..Default::default() };
    for i in 0..2 {
        let y = top + i as f32 * (h + gap);
        let sw = stroke.width / 2.0;
        if let Some(p) = gfx::rrect(x + sw, y + sw, w - stroke.width, h - stroke.width, h / 2.0 - sw) {
            pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
        }
        let r = 1.8 * dpi;
        let cx = if i == 0 { x + 1.2 * dpi + stroke.width + r } else { x + w - 1.2 * dpi - stroke.width - r };
        if let Some(c) = PathBuilder::from_circle(cx, y + h / 2.0, r) {
            pm.fill_path(&c, &white(255), FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// Wi-Fi as a dot and two arcs (macOS style); missing bars dimmed.
pub fn draw_wifi(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, bars: u8, off: bool) {
    let (cx, cy) = (x + w / 2.0, y + h * 0.95);
    let width = (h * 0.14).max(1.2);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let s45 = std::f32::consts::FRAC_1_SQRT_2;
    for i in 1..=2u8 {
        let r = h * (0.08 + 0.40 * i as f32);
        // a quarter circle from -45° to +45° around straight up, as one cubic
        let (x0, y0, x1) = (cx - r * s45, cy - r * s45, cx + r * s45);
        let k = 0.5523 * r;
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.cubic_to(x0 + k * s45, y0 - k * s45, x1 - k * s45, y0 - k * s45, x1, y0);
        let lit = !off && bars > i;
        if let Some(p) = pb.finish() {
            pm.stroke_path(&p, &white(if lit { 255 } else { 0x4D }), &stroke, Transform::identity(), None);
        }
    }
    let dot = (h * 0.12).max(1.2);
    if let Some(c) = PathBuilder::from_circle(cx, cy - dot, dot) {
        pm.fill_path(&c, &white(if !off && bars >= 1 { 255 } else { 0x4D }), FillRule::Winding, Transform::identity(), None);
    }
}

/// Room (DIPs) for the "!" after a network icon that has no internet.
const NET_BANG: f64 = 5.0;

/// A small "!" centred on x, top at y, h tall: connected, but no internet.
pub fn draw_bang(pm: &mut Pixmap, x: f32, y: f32, h: f32) {
    let width = (h * 0.16).max(1.4);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let mut pb = PathBuilder::new();
    pb.move_to(x, y + h * 0.12);
    pb.line_to(x, y + h * 0.58);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
    }
    if let Some(c) = PathBuilder::from_circle(x, y + h * 0.86, width * 0.62) {
        pm.fill_path(&c, &white(255), FillRule::Winding, Transform::identity(), None);
    }
}

/// Wi-Fi with nothing connected: the dimmed fan crossed out.
pub fn draw_wifi_slashed(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32) {
    draw_wifi(pm, x, y, w, h, 0, true);
    let width = (h * 0.14).max(1.2);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let (cx, s) = (x + w / 2.0, h * 0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s, y + h * 0.02);
    pb.line_to(cx + s, y + h * 1.0);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
    }
}

/// AI usage: a ring filled to the worst limit's percentage (colour by level), a dot in the middle while tokens burn.
fn draw_ai_ring(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, dpi: f32, pct: Option<f64>, live: bool) {
    let sw = 1.9 * dpi;
    let ring = |pm: &mut Pixmap, from: f32, to: f32, paint: &Paint| {
        let mut pb = PathBuilder::new();
        let n = ((to - from) / 0.12).ceil().max(2.0) as usize;
        for i in 0..=n {
            let t = from + (to - from) * i as f32 / n as f32;
            let (x, y) = (cx + r * t.sin(), cy - r * t.cos());
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if let Some(p) = pb.finish() {
            let st = Stroke { width: sw, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
            pm.stroke_path(&p, paint, &st, Transform::identity(), None);
        }
    };
    let tau = std::f32::consts::TAU;
    ring(pm, 0.0, tau, &white(0x55));
    if let Some(p) = pct.filter(|p| *p > 0.0) {
        let (r_, g, b) = crate::fly_ai::level(p);
        let mut paint = Paint::default();
        paint.set_color_rgba8(b, g, r_, 255); // surfaces are BGRA
        paint.anti_alias = true;
        ring(pm, 0.0, tau * (p.min(100.0) / 100.0) as f32, &paint);
    }
    if live {
        if let Some(c) = PathBuilder::from_circle(cx, cy, 2.2 * dpi) {
            pm.fill_path(&c, &white(0xF0), FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// macOS battery: outline, fill by charge, terminal nub, bolt while plugged in.
/// Compact macOS/iOS-style battery pill with percentage digits rendered cleanly inside the battery body.
#[allow(clippy::too_many_arguments)]
pub fn draw_battery_inner(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    dpi: f32,
    pct: u8,
    plugged: bool,
    charging: bool,
    show_pct: bool,
) {
    if !show_pct {
        draw_battery(pm, x, y, w, h, pct, plugged, charging);
        return;
    }
    let bw = (w.ceil() as u32 + 2).max(4);
    let bh = (h.ceil() as u32 + 2).max(4);
    let Some(mut tmp) = Pixmap::new(bw, bh) else {
        draw_battery(pm, x, y, w, h, pct, plugged, charging);
        return;
    };
    let nub_w = (w * 0.065).max(1.5);
    let body_w = w - nub_w - w * 0.03;
    let stroke = (h * 0.085).max(1.0);
    let r = h * 0.30;

    // Outer border & terminal nub
    if let Some(p) = gfx::rrect(stroke / 2.0, stroke / 2.0, body_w - stroke, h - stroke, r) {
        tmp.stroke_path(&p, &white(0xA6), &Stroke { width: stroke, ..Default::default() }, Transform::identity(), None);
    }
    let nub_h = h * 0.36;
    if let Some(p) = gfx::rrect(w - nub_w, (h - nub_h) / 2.0, nub_w, nub_h, nub_w / 2.0) {
        tmp.fill_path(&p, &white(0xA6), FillRule::Winding, Transform::identity(), None);
    }

    let inset = stroke + (h * 0.07).max(0.8);
    let (iw, ih) = (body_w - 2.0 * inset, h - 2.0 * inset);
    let ir = (r - inset + stroke / 2.0).max(0.8);

    // Subtle track inside empty portion
    if let Some(p) = gfx::rrect(inset, inset, iw, ih, ir) {
        tmp.fill_path(&p, &white(0x36), FillRule::Winding, Transform::identity(), None);
    }

    // Charge fill bar
    let fill_w = (iw * pct as f32 / 100.0).max(if pct > 0 { ih * 0.45 } else { 0.0 });
    let colored = charging || (pct <= 20 && !plugged);
    let (cr, cg, cb, ca) = if charging {
        (0x34u8, 0xC7u8, 0x59u8, 0xF0u8)
    } else if pct <= 10 && !plugged {
        (0xFF, 0x45, 0x3A, 0xF0)
    } else if pct <= 20 && !plugged {
        (0xFF, 0x9F, 0x0A, 0xF0)
    } else {
        (255, 255, 255, 0xE6)
    };
    if fill_w > 0.0 {
        if let Some(p) = gfx::rrect(inset, inset, fill_w, ih, ir) {
            let mut paint = Paint::default();
            paint.set_color_rgba8(cb, cg, cr, ca);
            paint.anti_alias = true;
            tmp.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    // Centered percentage digits inside battery body
    let txt = format!("{pct}");
    let fpx = if pct >= 100 { (8.2 * dpi).round().max(7.0) as i32 } else { (9.2 * dpi).round().max(8.0) as i32 };
    let font = Font { face: gfx::ui_face(), px: fpx, weight: 700 };
    if let Some(glyph) = gfx::smooth_text(&txt, font) {
        let tx = ((body_w - glyph.width() as f32) / 2.0).round() as i32;
        let ty = ((h - glyph.height() as f32) / 2.0).round() as i32;
        if !colored {
            // Knock out digits where they overlap the bright white fill bar, draw crisp white over empty track
            let (gw, gh) = (glyph.width() as i32, glyph.height() as i32);
            let fill_right = (inset + fill_w).round() as i32;
            let (tw_i, th_i) = (tmp.width() as i32, tmp.height() as i32);
            let gdata = glyph.data();
            let tdata = tmp.data_mut();
            for gy in 0..gh {
                let dy = ty + gy;
                if dy < 0 || dy >= th_i { continue; }
                for gx in 0..gw {
                    let dx = tx + gx;
                    if dx < 0 || dx >= tw_i { continue; }
                    let ta = gdata[((gy * gw + gx) * 4 + 3) as usize] as u32;
                    if ta == 0 { continue; }
                    let idx = ((dy * tw_i + dx) * 4) as usize;
                    if dx < fill_right {
                        // Cut out through the white fill so wallpaper/solid bar shows through crisply
                        let inv = 255 - ta;
                        tdata[idx] = ((tdata[idx] as u32 * inv) / 255) as u8;
                        tdata[idx + 1] = ((tdata[idx + 1] as u32 * inv) / 255) as u8;
                        tdata[idx + 2] = ((tdata[idx + 2] as u32 * inv) / 255) as u8;
                        tdata[idx + 3] = ((tdata[idx + 3] as u32 * inv) / 255) as u8;
                    } else {
                        // Bright white digit over dark/empty track
                        let inv = 255 - ta;
                        tdata[idx] = (ta + (tdata[idx] as u32 * inv) / 255).min(255) as u8;
                        tdata[idx + 1] = (ta + (tdata[idx + 1] as u32 * inv) / 255).min(255) as u8;
                        tdata[idx + 2] = (ta + (tdata[idx + 2] as u32 * inv) / 255).min(255) as u8;
                        tdata[idx + 3] = (ta + (tdata[idx + 3] as u32 * inv) / 255).min(255) as u8;
                    }
                }
            }
        } else {
            // Colored fill (charging green / low orange-red): crisp white digits on top
            tmp.draw_pixmap(tx, ty, glyph.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }

    pm.draw_pixmap(x.round() as i32, y.round() as i32, tmp.as_ref(), &PixmapPaint::default(), Transform::identity(), None);

    // Compact charging bolt right beside the terminal nub so it never overlaps the digits
    if plugged {
        let (bh_b, bw_b) = (h * 0.72, h * 0.72 * 0.56);
        let (cx, cy) = (x + w + 3.0 * dpi, y + h / 2.0);
        let mut pb = PathBuilder::new();
        pb.move_to(cx + bw_b * 0.12, cy - bh_b / 2.0);
        pb.line_to(cx - bw_b * 0.50, cy + bh_b * 0.08);
        pb.line_to(cx - bw_b * 0.02, cy + bh_b * 0.08);
        pb.line_to(cx - bw_b * 0.12, cy + bh_b / 2.0);
        pb.line_to(cx + bw_b * 0.50, cy - bh_b * 0.08);
        pb.line_to(cx + bw_b * 0.02, cy - bh_b * 0.08);
        pb.close();
        if let Some(p) = pb.finish() {
            pm.fill_path(&p, &white(255), FillRule::Winding, Transform::identity(), None);
        }
    }
}

pub fn draw_battery(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, pct: u8, plugged: bool, charging: bool) {
    let nub_w = (w * 0.07).max(1.5);
    let body_w = w - nub_w - w * 0.03;
    let stroke = (h * 0.085).max(1.0);
    let r = h * 0.3;
    if let Some(p) = gfx::rrect(x + stroke / 2.0, y + stroke / 2.0, body_w - stroke, h - stroke, r) {
        pm.stroke_path(&p, &white(0x8C), &Stroke { width: stroke, ..Default::default() }, Transform::identity(), None);
    }
    let nub_h = h * 0.36;
    if let Some(p) = gfx::rrect(x + w - nub_w, y + (h - nub_h) / 2.0, nub_w, nub_h, nub_w / 2.0) {
        pm.fill_path(&p, &white(0x8C), FillRule::Winding, Transform::identity(), None);
    }
    let inset = stroke + (h * 0.09).max(1.0);
    let (iw, ih) = (body_w - 2.0 * inset, h - 2.0 * inset);
    let fill_w = (iw * pct as f32 / 100.0).max(if pct > 0 { ih * 0.5 } else { 0.0 });
    let (cr, cg, cb) = if charging {
        (0x34, 0xC7, 0x59)
    } else if pct <= 10 && !plugged {
        (0xFF, 0x45, 0x3A)
    } else if pct <= 20 && !plugged {
        (0xFF, 0x9F, 0x0A)
    } else {
        (255, 255, 255)
    };
    let ir = (r - inset + stroke / 2.0).max(0.5);
    if fill_w > 0.0 {
        if let Some(p) = gfx::rrect(x + inset, y + inset, fill_w, ih, ir) {
            let mut paint = Paint::default();
            paint.set_color_rgba8(cb, cg, cr, 255);
            paint.anti_alias = true;
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
    if plugged {
        let (bh, bw) = (h * 0.86, h * 0.86 * 0.56);
        let (cx, cy) = (x + stroke / 2.0 + (body_w - stroke) / 2.0, y + h / 2.0);
        let mut pb = PathBuilder::new();
        pb.move_to(cx + bw * 0.12, cy - bh / 2.0);
        pb.line_to(cx - bw * 0.50, cy + bh * 0.08);
        pb.line_to(cx - bw * 0.02, cy + bh * 0.08);
        pb.line_to(cx - bw * 0.12, cy + bh / 2.0);
        pb.line_to(cx + bw * 0.50, cy - bh * 0.08);
        pb.line_to(cx + bw * 0.02, cy - bh * 0.08);
        pb.close();
        if let Some(p) = pb.finish() {
            let mut rim = Paint::default();
            rim.set_color_rgba8(0, 0, 0, 0xA0);
            rim.anti_alias = true;
            let s = Stroke { width: (h * 0.14).max(1.2), line_join: tiny_skia::LineJoin::Round, ..Default::default() };
            pm.stroke_path(&p, &rim, &s, Transform::identity(), None);
            pm.fill_path(&p, &white(255), FillRule::Winding, Transform::identity(), None);
        }
    }
}

#[cfg(test)]
mod net_icon_tests {
    use super::*;

    /// The network icon states side by side on a dark strip, to target/net_icons.png
    /// (cargo test net_icons_snapshot -- --ignored).
    #[test]
    #[ignore]
    fn net_icons_snapshot() {
        let s = 4.0f32; // big, to judge the shapes
        let (w, h) = ((5.0 * 30.0 * s) as u32, (24.0 * s) as u32);
        let mut pm = Pixmap::new(w, h).unwrap();
        pm.fill(Color::from_rgba8(40, 44, 52, 255));
        let (y, ih) = (6.0 * s, 12.5 * s);
        draw_wifi(&mut pm, 6.0 * s, y, 17.0 * s, ih, 3, false);
        draw_wifi(&mut pm, 36.0 * s, y, 17.0 * s, ih, 0, true);
        draw_bang(&mut pm, (36.0 + 17.0 + NET_BANG as f32 * 0.55) * s, y, ih);
        draw_wifi_slashed(&mut pm, 66.0 * s, y, 17.0 * s, ih);
        draw_wifi(&mut pm, 96.0 * s, y, 17.0 * s, ih, 1, false);
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let path = format!(r"{}/target/net_icons.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, w, h, pm.data()));
    }
}
