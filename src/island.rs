//! Dynamic Island: a native macOS/iPhone-inspired floating capsule at the top center of the primary screen.
//!
//! Features:
//! - Pill (floating capsule) and Notch (flush top-edge) styles with damped spring morphing animations.
//! - Live Media activity with rounded album art, dominant-color accent glow, animated equalizer bars, and
//!   one-click Previous / Play-Pause / Next controls via Windows SMTC (`widget_data::media`).
//! - Auto-dismissing Live HUD capsules for system volume changes, AC power/charging changes, and alerts.
//! - Built-in Focus (Pomodoro) timer with 5/15/25 min presets and live compact countdown.
//! - File Drop Shelf (`WM_DROPFILES` -> `CF_HDROP` clipboard) for quick drag-and-paste file staging.
//! - 0% CPU sleep when idle; automatically hides during fullscreen apps/games.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, DROPFILES, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::display::Display;
use crate::gfx::{self, Font, Surface};
use crate::i18n::t;
use crate::widget_data::{self, Media};
use crate::{push, Ev};

const CANVAS_W: f32 = 420.0;
const CANVAS_H: f32 = 186.0;
const PAD_TOP_PILL: f32 = 2.0;
const SHADOW_PAD: f32 = 14.0;
const TIMER_POLL: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const CF_HDROP: u32 = 15;

pub enum IslandEv {
    Move(i32, i32),
    Leave,
    Down(i32, i32),
    Up(i32, i32),
    RightUp,
    Timer(usize),
    DropFiles(Vec<String>),
    Wheel(i32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Media,
    Pomodoro,
    Shelf,
    Notes,
}

impl Tab {
    fn step(self, dir: i32) -> Self {
        let all = [Tab::Media, Tab::Pomodoro, Tab::Shelf, Tab::Notes];
        let idx = all.iter().position(|&t| t == self).unwrap_or(0) as i32;
        let next = (idx + dir).rem_euclid(all.len() as i32) as usize;
        all[next]
    }
}

#[derive(Clone, Debug)]
enum Hud {
    Volume(f32),
    Charging(u8, bool),
    ShelfAdded(usize),
    PomodoroDone,
    Copied,
}

#[derive(Clone, Copy, Debug)]
struct Hit {
    id: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Hit {
    fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

const ID_BODY: u32 = 1;
const ID_COLLAPSE: u32 = 2;
const ID_TAB_MEDIA: u32 = 10;
const ID_TAB_POMO: u32 = 11;
const ID_TAB_SHELF: u32 = 12;
const ID_MEDIA_PREV: u32 = 20;
const ID_MEDIA_PLAY: u32 = 21;
const ID_MEDIA_NEXT: u32 = 22;
const ID_MEDIA_SOURCE: u32 = 23;
const ID_MEDIA_SEEK: u32 = 24;
const ID_POMO_TOGGLE: u32 = 30;
const ID_POMO_RESET: u32 = 31;
const ID_POMO_5: u32 = 32;
const ID_POMO_15: u32 = 33;
const ID_POMO_25: u32 = 34;
const ID_SHELF_COPY: u32 = 40;
const ID_SHELF_CLEAR: u32 = 41;
const ID_TAB_NOTES: u32 = 14;
const ID_NOTES_EDIT: u32 = 55;
const ID_NOTES_COPY: u32 = 56;

/// Critically/slightly under-damped 1D spring for fluid macOS/iOS capsule morphing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spring1D {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl Spring1D {
    pub(crate) fn new(v: f32) -> Self {
        Self { value: v, velocity: 0.0, target: v }
    }

    pub(crate) fn snap(&mut self, v: f32) {
        self.value = v;
        self.target = v;
        self.velocity = 0.0;
    }

    pub(crate) fn step(&mut self, dt: f32, stiffness: f32, damping: f32) -> bool {
        let dt = dt.clamp(0.001, 0.033);
        let disp = self.value - self.target;
        let accel = -stiffness * disp - damping * self.velocity;
        self.velocity += accel * dt;
        self.value += self.velocity * dt;
        if (self.value - self.target).abs() < 0.08 && self.velocity.abs() < 0.25 {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        true
    }

    pub(crate) fn active(&self) -> bool {
        (self.value - self.target).abs() >= 0.08 || self.velocity.abs() >= 0.25
    }
}

/// Pomodoro focus timer state.
#[derive(Clone, Debug)]
pub(crate) struct Pomodoro {
    pub total_secs: u32,
    pub remaining_secs: u32,
    pub running: bool,
    last_tick: Option<Instant>,
}

impl Pomodoro {
    pub(crate) fn new(mins: u32) -> Self {
        let s = mins * 60;
        Self { total_secs: s, remaining_secs: s, running: false, last_tick: None }
    }

    pub(crate) fn set_mins(&mut self, mins: u32) {
        self.total_secs = mins * 60;
        self.remaining_secs = self.total_secs;
        self.running = false;
        self.last_tick = None;
    }

    pub(crate) fn toggle(&mut self) {
        if self.remaining_secs == 0 {
            self.remaining_secs = self.total_secs;
        }
        self.running = !self.running;
        self.last_tick = if self.running { Some(Instant::now()) } else { None };
    }

    pub(crate) fn reset(&mut self) {
        self.remaining_secs = self.total_secs;
        self.running = false;
        self.last_tick = None;
    }

    /// Returns true once when the timer reaches 00:00.
    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        if !self.running {
            return false;
        }
        let Some(prev) = self.last_tick else {
            self.last_tick = Some(now);
            return false;
        };
        let elapsed = now.duration_since(prev).as_secs() as u32;
        if elapsed == 0 {
            return false;
        }
        self.last_tick = Some(prev + Duration::from_secs(elapsed as u64));
        if elapsed >= self.remaining_secs {
            self.remaining_secs = 0;
            self.running = false;
            self.last_tick = None;
            return true;
        }
        self.remaining_secs -= elapsed;
        false
    }

    pub(crate) fn progress(&self) -> f32 {
        if self.total_secs == 0 {
            return 0.0;
        }
        1.0 - (self.remaining_secs as f32 / self.total_secs as f32).clamp(0.0, 1.0)
    }

    pub(crate) fn label(&self) -> String {
        format!("{:02}:{:02}", self.remaining_secs / 60, self.remaining_secs % 60)
    }
}

/// Extract a vivid accent RGB from an album-art pixmap for the Dynamic Island glow & spectrum.
pub(crate) fn dominant_accent(pm: &Pixmap) -> (u8, u8, u8) {
    let data = pm.data();
    let mut best_score = 0.0f32;
    let mut best_rgb = (90u8, 175u8, 255u8);
    let step = (data.len() / 4 / 128).max(1);
    for px in data.chunks_exact(4).step_by(step) {
        let a = px[3];
        if a < 180 {
            continue;
        }
        // tiny_skia premultiplied RGBA
        let af = a as f32 / 255.0;
        let r = (px[0] as f32 / af).min(255.0);
        let g = (px[1] as f32 / af).min(255.0);
        let b = (px[2] as f32 / af).min(255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let sat = if max > 1.0 { (max - min) / max } else { 0.0 };
        let lum = (0.299 * r + 0.587 * g + 0.114 * b) / 255.0;
        // Prefer saturated, mid-bright colors that glow nicely on obsidian
        let score = sat * (1.0 - (lum - 0.58).abs() * 1.4);
        if score > best_score && lum > 0.22 {
            best_score = score;
            best_rgb = (r as u8, g as u8, b as u8);
        }
    }
    // Lift very dark accents slightly so they stay legible on dark glass
    let (r, g, b) = best_rgb;
    (r.max(70), g.max(70), b.max(70))
}

/// Shared hit-rect geometry stored on the window so `WM_NCHITTEST` passes clicks outside the capsule through.
// ---------- Default idle telemetry: CPU%, GPU%, RAM% (0% CPU when hidden/disabled)

static GPU_PCT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);
static GPU_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn start_gpu_watcher() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("island-gpu".into()).spawn(|| {
            use windows::Win32::System::Performance::{
                PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
                PdhGetFormattedCounterArrayW, PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W,
                PDH_FMT_DOUBLE,
            };
            let mut query: isize = 0;
            let mut counter: isize = 0;
            let ok = unsafe {
                PdhOpenQueryW(None, 0, &mut query) == 0
                    && PdhAddEnglishCounterW(
                        query,
                        w!("\\GPU Engine(*)\\Utilization Percentage"),
                        0,
                        &mut counter,
                    ) == 0
            };
            if !ok {
                if query != 0 {
                    unsafe { let _ = PdhCloseQuery(query); }
                }
                return;
            }
            unsafe { let _ = PdhCollectQueryData(query); }
            let mut buf: Vec<u8> = Vec::new();
            loop {
                std::thread::sleep(Duration::from_millis(1500));
                if !GPU_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
                    continue;
                }
                unsafe {
                    if PdhCollectQueryData(query) != 0 {
                        continue;
                    }
                    let mut size: u32 = 0;
                    let mut count: u32 = 0;
                    let _ = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
                    if size == 0 {
                        GPU_PCT.store(0, std::sync::atomic::Ordering::Relaxed);
                        continue;
                    }
                    if buf.len() < size as usize {
                        buf.resize(size as usize, 0);
                    }
                    let status = PdhGetFormattedCounterArrayW(
                        counter,
                        PDH_FMT_DOUBLE,
                        &mut size,
                        &mut count,
                        Some(buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
                    );
                    if status == 0 {
                        let items = std::slice::from_raw_parts(
                            buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
                            count as usize,
                        );
                        let mut sum = 0.0f64;
                        for it in items {
                            if it.FmtValue.CStatus == 0 {
                                let v = it.FmtValue.Anonymous.doubleValue;
                                if v.is_finite() && v > 0.0 {
                                    sum += v;
                                }
                            }
                        }
                        let pct = sum.round().clamp(0.0, 100.0) as u8;
                        GPU_PCT.store(pct, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
        });
    });
}

fn sample_cpu_pct(prev: &mut Option<(u64, u64)>) -> u8 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    let (mut id, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    if unsafe { GetSystemTimes(Some(&mut id), Some(&mut k), Some(&mut u)) }.is_err() {
        return 0;
    }
    let (idle, total) = (ft(id), ft(k).saturating_add(ft(u)));
    let pct = match *prev {
        Some((pi, pt)) if total > pt => {
            let dt = total - pt;
            let busy = dt.saturating_sub(idle.saturating_sub(pi));
            ((busy as f64 / dt as f64) * 100.0).round().clamp(0.0, 100.0) as u8
        }
        _ => 0,
    };
    *prev = Some((idle, total));
    pct
}

fn sample_ram_pct() -> u8 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() {
        m.dwMemoryLoad.min(100) as u8
    } else {
        0
    }
}

fn metric_color(pct: u8) -> (u8, u8, u8) {
    if pct >= 85 {
        (255, 92, 92)
    } else if pct >= 60 {
        (255, 196, 68)
    } else {
        (90, 220, 140)
    }
}

#[repr(C)]
struct WindowHitBox {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

pub struct Island {
    pub hwnd: HWND,
    display: Display,
    dpi: f32,
    style: String, // "pill" or "notch"
    menu_bar: bool,
    reduce_motion: bool,
    hidden: bool,
    surface: Option<Surface>,
    shadow_cache: Option<((u32, i32, i32, i32, bool), (Pixmap, f32, f32))>,

    expanded: bool,
    hovered: bool,
    hover_id: Option<u32>,
    pressed_id: Option<u32>,
    tracking: bool,
    tab: Tab,

    w_spring: Spring1D,
    h_spring: Spring1D,
    last_frame: Option<Instant>,
    eq_phase: f32,

    media: Option<Media>,
    media_gen: u64,
    media_paused_until: Option<Instant>,
    art_cache: Option<(u64, u32, Pixmap)>,
    last_eq_draw: Option<Instant>,
    accent: (u8, u8, u8),

    last_vol: Option<f32>,
    last_ac: Option<bool>,
    battery_pct: Option<u8>,
    charging: bool,
    clock_text: String,

    hud: Option<(Hud, Instant)>,
    pomo: Pomodoro,
    shelf: Vec<String>,
    shelf_copied_until: Option<Instant>,


    hits: Vec<Hit>,
    win_x: i32,
    win_y: i32,
    offset_x: f32,
    offset_y: f32,
    drag: Option<DragState>,
    poll_ms: u32,
    telemetry: bool,
    cpu_pct: u8,
    gpu_pct: Option<u8>,
    ram_pct: u8,
    cpu_prev: Option<(u64, u64)>,
}

struct DragState {
    start_cursor: POINT,
    start_off_x: f32,
    start_off_y: f32,
    active: bool,
}

pub fn create_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = w!("MacDockDynamicIsland");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: cls,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        let hwnd = CreateWindowExW(ex, cls, w!("MacDock Island"), WS_POPUP, 0, 0, 1, 1, None, None, hinst, None).unwrap();
        let box_ptr = Box::into_raw(Box::new(WindowHitBox { left: 0, top: 0, right: 0, bottom: 0 }));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, box_ptr as isize);
        DragAcceptFiles(hwnd, true);
        hwnd
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowHitBox;
            if !ptr.is_null() {
                let mut pt = POINT {
                    x: (lparam.0 & 0xFFFF) as i16 as i32,
                    y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                let _ = ScreenToClient(hwnd, &mut pt);
                let hb = &*ptr;
                if pt.x >= hb.left && pt.x <= hb.right && pt.y >= hb.top && pt.y <= hb.bottom {
                    return LRESULT(HTCLIENT as isize);
                }
            }
            return LRESULT(HTTRANSPARENT as isize);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            push(Ev::Island(IslandEv::Move(x, y)));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            push(Ev::Island(IslandEv::Leave));
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            push(Ev::Island(IslandEv::Down(x, y)));
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            push(Ev::Island(IslandEv::Up(x, y)));
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            push(Ev::Island(IslandEv::RightUp));
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if delta != 0 {
                push(Ev::Island(IslandEv::Wheel(delta)));
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            push(Ev::Island(IslandEv::Timer(wparam.0)));
            return LRESULT(0);
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut paths = Vec::new();
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; len as usize + 1];
                    let got = DragQueryFileW(hdrop, i, Some(&mut buf));
                    if got > 0 {
                        paths.push(String::from_utf16_lossy(&buf[..got as usize]));
                    }
                }
            }
            DragFinish(hdrop);
            if !paths.is_empty() {
                push(Ev::Island(IslandEv::DropFiles(paths)));
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut WindowHitBox;
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

impl Island {
    pub fn new(hwnd: HWND, style: String, menu_bar: bool, reduce_motion: bool) -> Self {
        let display = Display::primary();
        let dpi = display.scale as f32;
        let mut s = Self {
            hwnd,
            display,
            dpi,
            style,
            menu_bar,
            reduce_motion,
            hidden: false,
            surface: None,
            shadow_cache: None,
            expanded: false,
            hovered: false,
            hover_id: None,
            pressed_id: None,
            tracking: false,
            tab: Tab::Media,
            w_spring: Spring1D::new(172.0),
            h_spring: Spring1D::new(32.0),
            last_frame: None,
            eq_phase: 0.0,
            media: None,
            media_gen: 0,
            media_paused_until: None,
            art_cache: None,
            last_eq_draw: None,
            accent: (10, 132, 255),
            last_vol: crate::sysctl::volume(),
            last_ac: None,
            battery_pct: None,
            charging: false,
            clock_text: current_clock(),
            hud: None,
            pomo: Pomodoro::new(25),
            shelf: Vec::new(),
            shelf_copied_until: None,

            hits: Vec::new(),
            win_x: 0,
            win_y: 0,
            offset_x: 0.0,
            offset_y: 0.0,
            drag: None,
            poll_ms: 0,
            telemetry: true,
            cpu_pct: 0,
            gpu_pct: None,
            ram_pct: sample_ram_pct(),
            cpu_prev: None,
        };
        s.poll_power(false);
        s
    }

    pub fn start(&mut self) {
        if self.telemetry {
            GPU_ACTIVE.store(true, std::sync::atomic::Ordering::Relaxed);
            start_gpu_watcher();
        }
        self.reposition();
        self.poll_data();
        let (tw, th) = self.target_size();
        self.w_spring.snap(tw);
        self.h_spring.snap(th);
        self.sync_poll_timer();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.draw();
        self.sync_poll_timer();
    }

    pub fn shutdown(&mut self) {
        let _ = widget_data::media(false);
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_POLL);
            let _ = DestroyWindow(self.hwnd);
        }
    }

    pub fn set_telemetry(&mut self, on: bool) {
        if self.telemetry == on {
            return;
        }
        self.telemetry = on;
        GPU_ACTIVE.store(on && !self.hidden, std::sync::atomic::Ordering::Relaxed);
        if on && !self.hidden {
            start_gpu_watcher();
        }
        self.sync_targets();
        self.draw();
    }

    pub fn update_settings(&mut self, style: &str, menu_bar: bool, reduce_motion: bool) {
        let pos_changed = self.style != style || self.menu_bar != menu_bar;
        self.style = style.to_string();
        self.menu_bar = menu_bar;
        self.reduce_motion = reduce_motion;
        if pos_changed {
            self.reposition();
        }
        self.sync_targets();
        self.draw();
    }

    pub fn display_changed(&mut self) {
        self.display = Display::primary();
        self.dpi = self.display.scale as f32;
        self.surface = None;
        self.reposition();
        self.draw();
    }

    pub fn set_hidden(&mut self, hidden: bool) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        GPU_ACTIVE.store(self.telemetry && !hidden, std::sync::atomic::Ordering::Relaxed);
        if hidden {
            self.expanded = false;
            self.surface = None;
            self.shadow_cache = None;
            self.media = None;
            self.media_gen = 0;
            self.media_paused_until = None;
            self.art_cache = None;
            self.last_eq_draw = None;
            self.sync_poll_timer();
            unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
            crate::gfx::trim_working_set();
        } else {
            self.sync_poll_timer();
            unsafe { let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); }
            self.draw();
        }
    }

    fn show_compact_media(&self) -> bool {
        let Some(ref m) = self.media else { return false };
        if m.playing {
            return true;
        }
        self.media_paused_until.is_some_and(|until| self.hovered || Instant::now() < until)
    }

    fn sync_poll_timer(&mut self) {
        let want = if self.hidden {
            0
        } else if self.expanded
            || self.hud.is_some()
            || self.pomo.running
            || self.show_compact_media()
        {
            350
        } else {
            1500
        };
        if want == self.poll_ms {
            return;
        }
        self.poll_ms = want;
        unsafe {
            if want == 0 {
                let _ = KillTimer(self.hwnd, TIMER_POLL);
            } else {
                SetTimer(self.hwnd, TIMER_POLL, want, None);
            }
        }
    }

    pub fn collapse_if_expanded(&mut self) {
        if self.expanded {
            self.expanded = false;
            self.sync_targets();
            self.draw();
        }
    }

    pub fn awake(&self) -> bool {
        if self.hidden {
            return false;
        }
        self.w_spring.active()
            || self.h_spring.active()
            || self.media.as_ref().is_some_and(|m| m.playing)
            || self.hud.is_some()
    }

    pub fn frame(&mut self) {
        if self.hidden {
            return;
        }
        let now = Instant::now();
        let dt = self.last_frame.map_or(0.016, |t| (now - t).as_secs_f32()).min(0.05);
        self.last_frame = Some(now);

        if let Some((_, until)) = self.hud {
            if now >= until {
                self.hud = None;
                self.sync_targets();
            }
        }
        if let Some(until) = self.shelf_copied_until {
            if now >= until {
                self.shelf_copied_until = None;
            }
        }

        if let Some(until) = self.media_paused_until {
            if !self.hovered && now >= until {
                self.media_paused_until = None;
                self.sync_targets();
            }
        }
        let springs_moving = self.w_spring.active() || self.h_spring.active();
        if self.reduce_motion {
            let (tw, th) = self.target_size();
            self.w_spring.snap(tw);
            self.h_spring.snap(th);
        } else {
            self.w_spring.step(dt, 290.0, 25.0);
            self.h_spring.step(dt, 290.0, 25.0);
        }
        let playing = self.media.as_ref().is_some_and(|m| m.playing);
        if playing {
            self.eq_phase = (self.eq_phase + dt * 6.5) % 628.0;
        }
        // When springs are settled and only the tiny equalizer is animating, cap redraws at ~18 FPS
        if !springs_moving && !self.w_spring.active() && !self.h_spring.active() && self.hud.is_none() && playing {
            if self.last_eq_draw.is_some_and(|t| now.duration_since(t) < Duration::from_millis(55)) {
                return;
            }
            self.last_eq_draw = Some(now);
        }
        self.draw();
    }

    pub fn handle(&mut self, ev: IslandEv) {
        match ev {
            IslandEv::Move(x, y) => {
                if let Some(d) = self.drag.as_mut() {
                    let mut pt = POINT::default();
                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                        let dx_px = pt.x - d.start_cursor.x;
                        let dy_px = pt.y - d.start_cursor.y;
                        if !d.active && (dx_px.abs() >= 5 || dy_px.abs() >= 5) {
                            d.active = true;
                            self.pressed_id = None;
                        }
                        if d.active {
                            self.offset_x = d.start_off_x + dx_px as f32 / self.dpi;
                            self.offset_y = d.start_off_y + dy_px as f32 / self.dpi;
                            self.reposition();
                            return;
                        }
                    }
                }
                if !self.tracking {
                    self.tracking = true;
                    unsafe {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: self.hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                let (dx, dy) = (x as f32 / self.dpi, y as f32 / self.dpi);
                let prev_hov = self.hovered;
                let prev_id = self.hover_id;
                self.hovered = true;
                self.hover_id = self.hit_test(dx, dy);
                if prev_hov != self.hovered || prev_id != self.hover_id {
                    self.sync_targets();
                    self.draw();
                }
            }
            IslandEv::Leave => {
                if self.drag.as_ref().is_some_and(|d| d.active) {
                    return;
                }
                self.tracking = false;
                self.hovered = false;
                self.hover_id = None;
                self.pressed_id = None;
                if self.media_paused_until.is_some_and(|until| Instant::now() >= until) {
                    self.media_paused_until = None;
                }
                self.sync_targets();
                self.draw();
            }
            IslandEv::Down(x, y) => {
                let (dx, dy) = (x as f32 / self.dpi, y as f32 / self.dpi);
                self.pressed_id = self.hit_test(dx, dy);
                if self.style != "notch" && self.pressed_id == Some(ID_BODY) {
                    let mut pt = POINT::default();
                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                        unsafe { SetCapture(self.hwnd); }
                        self.drag = Some(DragState {
                            start_cursor: pt,
                            start_off_x: self.offset_x,
                            start_off_y: self.offset_y,
                            active: false,
                        });
                    }
                }
                self.draw();
            }
            IslandEv::Up(x, y) => {
                if self.drag.is_some() {
                    unsafe { let _ = ReleaseCapture(); }
                }
                if self.drag.take().is_some_and(|d| d.active) {
                    self.pressed_id = None;
                    self.draw();
                    return;
                }
                let (dx, dy) = (x as f32 / self.dpi, y as f32 / self.dpi);
                let hit = self.hit_test(dx, dy);
                let pressed = self.pressed_id.take();
                if let Some(id) = hit {
                    if pressed.is_none() || pressed == Some(id) {
                        if id == ID_MEDIA_SEEK {
                            if let Some(hr) = self.hits.iter().find(|h| h.id == ID_MEDIA_SEEK).copied() {
                                let ratio = ((dx - hr.x) / hr.w.max(1.0)).clamp(0.0, 1.0);
                                if let Some(m) = self.media.as_mut() {
                                    if m.dur_ms > 0 {
                                        m.pos_ms = (m.dur_ms as f64 * ratio as f64).round() as u64;
                                        m.updated_at = Instant::now();
                                    }
                                }
                                widget_data::media_seek(ratio);
                            }
                        } else {
                            self.on_click(id);
                        }
                    }
                }
                self.draw();
            }
            IslandEv::RightUp => {
                if self.expanded {
                    self.expanded = false;
                } else {
                    self.expanded = true;
                }
                self.sync_targets();
                self.draw();
            }
            IslandEv::Timer(TIMER_POLL) => {
                if !self.hidden {
                    self.poll_data();
                    self.sync_poll_timer();
                }
            }
            IslandEv::Timer(_) => {}
            IslandEv::DropFiles(paths) => {
                let added = self.add_shelf_files(paths);
                if added > 0 {
                    if self.expanded {
                        self.tab = Tab::Shelf;
                    } else {
                        self.show_hud(Hud::ShelfAdded(added), 2200);
                    }
                    self.sync_targets();
                    self.draw();
                }
            }
            IslandEv::Wheel(delta) => {
                let dir = if delta > 0 { 1 } else { -1 };
                if self.expanded {
                    // Scroll up/down smoothly cycles tabs when expanded
                    self.tab = self.tab.step(-dir);
                    self.draw();
                } else {
                    // Scroll up/down smoothly adjusts system volume with live HUD
                    let cur = self.last_vol.or_else(crate::sysctl::volume).unwrap_or(0.5);
                    let next = (cur + dir as f32 * 0.04).clamp(0.0, 1.0);
                    crate::sysctl::set_volume(next);
                    self.last_vol = Some(next);
                    self.show_hud(Hud::Volume(next), 1600);
                    self.draw();
                }
            }
        }
    }

    fn on_click(&mut self, id: u32) {
        match id {
            ID_BODY => {
                if !self.expanded {
                    self.expanded = true;
                    // Auto-pick the most relevant tab when opening
                    if self.media.as_ref().is_some_and(|m| m.playing) {
                        self.tab = Tab::Media;
                    } else if self.pomo.running {
                        self.tab = Tab::Pomodoro;
                    } else if !self.shelf.is_empty() {
                        self.tab = Tab::Shelf;
                    }
                    self.sync_targets();
                }
            }
            ID_COLLAPSE => {
                self.expanded = false;
                self.sync_targets();
            }
            ID_TAB_MEDIA => self.tab = Tab::Media,
            ID_TAB_POMO => self.tab = Tab::Pomodoro,
            ID_TAB_SHELF => self.tab = Tab::Shelf,
            ID_TAB_NOTES => self.tab = Tab::Notes,
            ID_NOTES_EDIT => {
                widget_data::edit_file(&widget_data::notes_path(), "");
            }
            ID_NOTES_COPY => {
                let (text, _) = widget_data::notes();
                if !text.trim().is_empty() && crate::shell::copy_text(&text) {
                    self.show_hud(Hud::Copied, 1200);
                }
            }
            ID_MEDIA_PREV => {
                widget_data::media_cmd(0);
                if self.media_paused_until.is_some() {
                    self.media_paused_until = Some(Instant::now() + Duration::from_secs(12));
                }
            }
            ID_MEDIA_PLAY => {
                widget_data::media_cmd(1);
                if let Some(m) = self.media.as_mut() {
                    m.playing = !m.playing;
                    m.updated_at = Instant::now();
                    if m.playing {
                        self.media_paused_until = None;
                    } else {
                        self.media_paused_until = Some(Instant::now() + Duration::from_secs(12));
                    }
                    self.sync_targets();
                    self.sync_poll_timer();
                }
            }
            ID_MEDIA_NEXT => {
                widget_data::media_cmd(2);
                if self.media_paused_until.is_some() {
                    self.media_paused_until = Some(Instant::now() + Duration::from_secs(12));
                }
            }
            ID_MEDIA_SOURCE => widget_data::media_cycle_source(1),
            ID_POMO_TOGGLE => {
                self.pomo.toggle();
                self.sync_targets();
            }
            ID_POMO_RESET => {
                self.pomo.reset();
                self.sync_targets();
            }
            ID_POMO_5 => self.pomo.set_mins(5),
            ID_POMO_15 => self.pomo.set_mins(15),
            ID_POMO_25 => self.pomo.set_mins(25),
            ID_SHELF_COPY => {
                if copy_files_to_clipboard(&self.shelf) {
                    self.shelf_copied_until = Some(Instant::now() + Duration::from_millis(1600));
                }
            }
            ID_SHELF_CLEAR => {
                self.shelf.clear();
                self.shelf_copied_until = None;
            }
            _ => {}
        }
    }

    fn add_shelf_files(&mut self, paths: Vec<String>) -> usize {
        let mut seen: HashSet<String> = self.shelf.iter().cloned().collect();
        let mut added = 0;
        for p in paths {
            if seen.insert(p.clone()) {
                self.shelf.push(p);
                added += 1;
            }
        }
        if self.shelf.len() > 24 {
            let drop_n = self.shelf.len() - 24;
            self.shelf.drain(0..drop_n);
        }
        added
    }

    fn show_hud(&mut self, hud: Hud, ms: u64) {
        self.hud = Some((hud, Instant::now() + Duration::from_millis(ms)));
        self.sync_targets();
    }

    fn poll_power(&mut self, trigger_hud: bool) {
        let mut st = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut st) }.is_ok() {
            let pct = if st.BatteryLifePercent <= 100 { Some(st.BatteryLifePercent) } else { None };
            let ac = st.ACLineStatus == 1;
            self.battery_pct = pct;
            self.charging = ac && pct.is_some();
            if let Some(prev) = self.last_ac {
                if trigger_hud && prev != ac && pct.is_some() {
                    self.show_hud(Hud::Charging(pct.unwrap_or(100), ac), 2200);
                }
            }
            self.last_ac = Some(ac);
        }
    }

    fn poll_data(&mut self) {
        let mut dirty = false;
        let now = Instant::now();

        // 1. Clock
        let clk = current_clock();
        if clk != self.clock_text {
            self.clock_text = clk;
            dirty = true;
        }

        // 2. Media session
        let (media, gen) = widget_data::media(true);
        if gen != self.media_gen {
            let was_playing = self.media.as_ref().is_some_and(|m| m.playing);
            self.media_gen = gen;
            self.art_cache = None;
            if let Some(ref m) = media {
                if let Some(ref art) = m.art {
                    self.accent = dominant_accent(art);
                } else {
                    self.accent = (10, 132, 255);
                }
                if m.playing {
                    self.media_paused_until = None;
                } else if was_playing {
                    self.media_paused_until = Some(now + Duration::from_secs(12));
                }
            } else {
                self.media_paused_until = None;
            }
            self.media = media;
            self.sync_targets();
            dirty = true;
        }
        if let Some(until) = self.media_paused_until {
            if !self.hovered && now >= until {
                self.media_paused_until = None;
                self.sync_targets();
                dirty = true;
            }
        }

        // 3. Volume HUD detection
        if let Some(vol) = crate::sysctl::volume() {
            if let Some(prev) = self.last_vol {
                if (vol - prev).abs() >= 0.015 {
                    self.last_vol = Some(vol);
                    if !self.expanded {
                        self.show_hud(Hud::Volume(vol), 1800);
                    }
                    dirty = true;
                }
            } else {
                self.last_vol = Some(vol);
            }
        }

        // 4. AC / Battery HUD detection
        let prev_pct = self.battery_pct;
        let prev_chg = self.charging;
        self.poll_power(true);
        if prev_pct != self.battery_pct || prev_chg != self.charging {
            dirty = true;
        }

        // 5. Pomodoro tick
        let prev_rem = self.pomo.remaining_secs;
        if self.pomo.tick(now) {
            unsafe { let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONASTERISK); }
            self.show_hud(Hud::PomodoroDone, 3200);
            dirty = true;
        } else if self.pomo.remaining_secs != prev_rem {
            dirty = true;
        }

        // 6. HUD expiry
        if let Some((_, until)) = self.hud {
            if now >= until {
                self.hud = None;
                self.sync_targets();
                dirty = true;
            }
        }

        // 7. System telemetry (CPU / GPU / RAM) when enabled & visible
        if self.telemetry && !self.hidden {
            let cpu = sample_cpu_pct(&mut self.cpu_prev);
            let ram = sample_ram_pct();
            let raw_gpu = GPU_PCT.load(std::sync::atomic::Ordering::Relaxed);
            let gpu = if raw_gpu <= 100 { Some(raw_gpu) } else { None };
            if cpu != self.cpu_pct || ram != self.ram_pct || gpu != self.gpu_pct {
                self.cpu_pct = cpu;
                self.ram_pct = ram;
                self.gpu_pct = gpu;
                dirty = true;
            }
        }

        if dirty {
            self.draw();
        }
    }

    fn target_size(&self) -> (f32, f32) {
        if self.expanded {
            return (388.0, 154.0);
        }
        let extra_w = if self.hovered { 12.0 } else { 0.0 };
        let extra_h = if self.hovered { 2.0 } else { 0.0 };
        if self.hud.is_some() {
            return (242.0 + extra_w, 38.0 + extra_h);
        }
        if self.show_compact_media() {
            return (316.0 + extra_w, 36.0 + extra_h);
        }
        if self.pomo.running {
            return (196.0 + extra_w, 34.0 + extra_h);
        }
        if self.telemetry {
            (244.0 + extra_w, 32.0 + extra_h)
        } else {
            (172.0 + extra_w, 32.0 + extra_h)
        }
    }

    fn sync_targets(&mut self) {
        let (tw, th) = self.target_size();
        self.w_spring.target = tw;
        self.h_spring.target = th;
        if self.reduce_motion {
            self.w_spring.snap(tw);
            self.h_spring.snap(th);
        }
        self.last_frame = None;
    }

    fn canvas_dims(&self) -> (f32, f32) {
        if self.expanded || self.w_spring.value > 332.0 || self.h_spring.value > 46.0 {
            (CANVAS_W, CANVAS_H)
        } else {
            (360.0, 66.0)
        }
    }

    fn reposition(&mut self) {
        let r = self.display.rect;
        let (canvas_w, canvas_h) = self.canvas_dims();
        let cw = (canvas_w * self.dpi).ceil() as i32;
        let ch = (canvas_h * self.dpi).ceil() as i32;
        let base_cx = r.left + (r.right - r.left - cw) / 2;
        let top_dip = if self.style == "notch" { 0.0 } else { PAD_TOP_PILL };
        let base_cy = r.top + (top_dip * self.dpi).round() as i32;
        let (cx, cy) = if self.style == "notch" {
            (base_cx, base_cy)
        } else {
            let ox = (self.offset_x * self.dpi).round() as i32;
            let oy = (self.offset_y * self.dpi).round() as i32;
            let max_x = (r.right - cw).max(r.left);
            let max_y = (r.bottom - ch).max(r.top);
            ((base_cx + ox).clamp(r.left, max_x), (base_cy + oy).clamp(r.top, max_y))
        };
        self.win_x = cx;
        self.win_y = cy;
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, cx, cy, cw, ch, SWP_NOACTIVATE);
        }
    }

    fn hit_test(&self, dx: f32, dy: f32) -> Option<u32> {
        // Reverse order so specific buttons win over the body hit region
        self.hits.iter().rev().find(|h| h.contains(dx, dy)).map(|h| h.id)
    }

    fn draw(&mut self) {
        if self.hidden {
            return;
        }
        let d = self.dpi;
        let (canvas_w, canvas_h) = self.canvas_dims();
        let cw_px = (canvas_w * d).ceil() as u32;
        let ch_px = (canvas_h * d).ceil() as u32;
        let resized = self.surface.as_ref().is_none_or(|s| s.w != cw_px || s.h != ch_px);
        if resized {
            self.reposition();
        }
        let mut surf = match self.surface.take() {
            Some(s) if s.w == cw_px && s.h == ch_px => s,
            _ => match Surface::new(cw_px, ch_px) {
                Some(s) => s,
                None => return,
            },
        };
        surf.bytes().fill(0);

        let w = self.w_spring.value.clamp(120.0, canvas_w - 2.0 * SHADOW_PAD);
        let h = self.h_spring.value.clamp(28.0, canvas_h - SHADOW_PAD - 6.0);
        let x = (canvas_w - w) / 2.0;
        let notch = self.style == "notch";
        let y = if notch { 0.0 } else { 4.0 };
        let rad = if self.expanded { 24.0 } else { (h / 2.0).min(19.0) };

        // Update WM_NCHITTEST box in physical pixels
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut WindowHitBox;
            if !ptr.is_null() {
                (*ptr).left = ((x - 2.0) * d).floor() as i32;
                (*ptr).top = ((y - 2.0_f32).max(0.0) * d).floor() as i32;
                (*ptr).right = ((x + w + 2.0) * d).ceil() as i32;
                (*ptr).bottom = ((y + h + 2.0) * d).ceil() as i32;
            }
        }

        self.hits.clear();
        self.hits.push(Hit { id: ID_BODY, x, y, w, h });

        let mut pm = surf.pixmap();

        // 1. Drop shadow (cached when collapsed & settled to avoid per-frame blur allocations)
        let settled_collapsed = !self.expanded && !self.w_spring.active() && !self.h_spring.active();
        if settled_collapsed {
            let skey = (cw_px, (w * d).round() as i32, (h * d).round() as i32, (rad * d).round() as i32, notch);
            if self.shadow_cache.as_ref().is_none_or(|(k, _)| *k != skey) {
                self.shadow_cache = gfx::rrect_shadow(x * d, (y + 3.0) * d, w * d, h * d, rad * d, 9.0 * d, (0, 0, 0, 125))
                    .map(|sh| (skey, sh));
            }
            if let Some((_, (sh, sx, sy))) = &self.shadow_cache {
                gfx::blit_over(&mut pm, sh, sx.round() as i32, sy.round() as i32);
            }
        } else if let Some((sh, sx, sy)) = gfx::rrect_shadow(x * d, (y + 3.0) * d, w * d, h * d, rad * d, 9.0 * d, (0, 0, 0, 125)) {
            gfx::blit_over(&mut pm, &sh, sx.round() as i32, sy.round() as i32);
        }

        // 2. Obsidian capsule body (notch has flat top corners)
        let body_path = if notch {
            notch_path(x * d, y * d, w * d, h * d, rad * d)
        } else {
            gfx::rrect(x * d, y * d, w * d, h * d, rad * d)
        };
        if let Some(ref path) = body_path {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color(Color::from_rgba8(14, 15, 20, 245));
            pm.fill_path(path, &p, FillRule::Winding, Transform::identity(), None);

            // Subtle ambient border glow tinted with album art accent when media is active
            let playing = self.media.as_ref().is_some_and(|m| m.playing);
            let compact_media = self.show_compact_media();
            let (br, bg, bb, ba) = if playing {
                (self.accent.0, self.accent.1, self.accent.2, if self.hovered || self.expanded { 135 } else { 90 })
            } else if compact_media {
                (self.accent.0, self.accent.1, self.accent.2, if self.hovered { 95 } else { 58 })
            } else {
                (255, 255, 255, if self.hovered || self.expanded { 58 } else { 36 })
            };
            p.set_color(Color::from_rgba8(br, bg, bb, ba));
            let stroke = Stroke { width: 1.0 * d, ..Default::default() };
            pm.stroke_path(path, &p, &stroke, Transform::identity(), None);
        }

        // 3. Content
        let show_expanded = self.expanded && h > 95.0;
        if show_expanded {
            self.draw_expanded(&mut pm, x, y, w, h);
        } else {
            self.draw_compact(&mut pm, x, y, w, h);
        }

        surf.present(self.hwnd, self.win_x, self.win_y);
        self.surface = Some(surf);
    }

    fn draw_cached_art(&mut self, pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, sz: f32, r: f32) -> bool {
        let d = self.dpi;
        let sz_px = (sz * d).round().max(1.0) as u32;
        let need_build = self.art_cache.as_ref().is_none_or(|(g, s, _)| *g != self.media_gen || *s != sz_px);
        if need_build {
            let built = self.media.as_ref().and_then(|m| m.art.as_ref()).and_then(|src| {
                make_rounded_thumb(src, sz_px, r * d)
            });
            self.art_cache = built.map(|p| (self.media_gen, sz_px, p));
        }
        if let Some((_, _, ref thumb)) = self.art_cache {
            gfx::blit_over(pm, thumb, (x * d).round() as i32, (y * d).round() as i32);
            true
        } else {
            false
        }
    }

    fn draw_compact(&mut self, pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, w: f32, h: f32) {
        let d = self.dpi;
        let cy = y + h / 2.0;

        // Priority 1: Live HUD toast
        if let Some((ref hud, _)) = self.hud {
            match hud {
                Hud::Volume(v) => {
                    let pct = (v * 100.0).round() as u32;
                    draw_glyph(pm, (x + 18.0) * d, cy * d, if pct == 0 { '\u{E74F}' } else { '\u{E767}' }, 13.0 * d, (240, 244, 255));
                    let bar_x = x + 36.0;
                    let bar_w = (w - 86.0).max(40.0);
                    fill_rrect(pm, bar_x * d, (cy - 3.0) * d, bar_w * d, 6.0 * d, 3.0 * d, (255, 255, 255, 45));
                    fill_rrect(pm, bar_x * d, (cy - 3.0) * d, (bar_w * v.clamp(0.0, 1.0)).max(4.0) * d, 6.0 * d, 3.0 * d, (10, 132, 255, 255));
                    draw_text_mid(pm, (bar_x + bar_w + 8.0) * d, cy * d, &format!("{pct}%"), 11.5 * d, 600, (240, 244, 255), None);
                }
                Hud::Charging(pct, ac) => {
                    let col = if *ac { (52, 211, 106) } else { (255, 180, 60) };
                    draw_glyph(pm, (x + 18.0) * d, cy * d, if *ac { '\u{E945}' } else { '\u{E83F}' }, 13.0 * d, col);
                    let lbl = if *ac {
                        format!("{} {}%", t("Charging"), pct)
                    } else {
                        format!("{} {}%", t("Battery"), pct)
                    };
                    draw_text_mid(pm, (x + 34.0) * d, cy * d, &lbl, 12.0 * d, 600, (240, 244, 255), Some((w - 48.0) * d));
                }
                Hud::ShelfAdded(n) => {
                    draw_glyph(pm, (x + 18.0) * d, cy * d, '\u{E8B7}', 13.0 * d, (100, 190, 255));
                    let lbl = format!("+{} {}", n, t("files staged"));
                    draw_text_mid(pm, (x + 34.0) * d, cy * d, &lbl, 12.0 * d, 600, (240, 244, 255), Some((w - 48.0) * d));
                }
                Hud::PomodoroDone => {
                    draw_glyph(pm, (x + 18.0) * d, cy * d, '\u{EA8F}', 13.0 * d, (255, 159, 10));
                    draw_text_mid(pm, (x + 34.0) * d, cy * d, t("Focus Complete!"), 12.0 * d, 600, (255, 220, 160), Some((w - 48.0) * d));
                }
                Hud::Copied => {
                    draw_glyph(pm, (x + 18.0) * d, cy * d, '\u{E73E}', 13.0 * d, (52, 211, 106));
                    draw_text_mid(pm, (x + 34.0) * d, cy * d, t("Copied to clipboard"), 12.0 * d, 600, (210, 250, 220), Some((w - 48.0) * d));
                }
            }
            return;
        }

        // Priority 2: Now Playing live activity with inline Prev / Play-Pause / Next controls
        if self.show_compact_media() {
            let (title, playing) = match self.media.as_ref() {
                Some(m) => (m.title.clone(), m.playing),
                None => return,
            };
            let art_sz = 22.0;
            let ax = x + 8.0;
            let ay = cy - art_sz / 2.0;
            if !self.draw_cached_art(pm, ax, ay, art_sz, 5.5) {
                fill_rrect(pm, ax * d, ay * d, art_sz * d, art_sz * d, 5.5 * d, (self.accent.0, self.accent.1, self.accent.2, 205));
                draw_glyph(pm, (ax + art_sz / 2.0) * d, cy * d, '\u{E8D6}', 11.0 * d, (255, 255, 255));
            }

            // Inline transport controls on the right: Previous / Play-Pause / Next
            let btn_sz = 22.0;
            let btn_gap = 3.0;
            let by = cy - btn_sz / 2.0;
            let bx_next = x + w - 8.0 - btn_sz;
            let bx_play = bx_next - btn_gap - btn_sz;
            let bx_prev = bx_play - btn_gap - btn_sz;
            let btns = [
                (ID_MEDIA_PREV, '\u{E892}', bx_prev),
                (ID_MEDIA_PLAY, if playing { '\u{E769}' } else { '\u{E768}' }, bx_play),
                (ID_MEDIA_NEXT, '\u{E893}', bx_next),
            ];
            for (id, glyph, bx) in btns {
                // Generous vertical hit box spanning the capsule height for effortless clicks
                self.hits.push(Hit { id, x: bx - 1.0, y: y + 2.0, w: btn_sz + 2.0, h: (h - 4.0).max(btn_sz) });
                let primary = id == ID_MEDIA_PLAY;
                let hov = self.hover_id == Some(id);
                let pressed = self.pressed_id == Some(id);
                let bg = if primary {
                    let a = if pressed { 195 } else if hov { 250 } else { 225 };
                    (255, 255, 255, a)
                } else {
                    let a = if pressed { 65 } else if hov { 48 } else { 18 };
                    (255, 255, 255, a)
                };
                fill_rrect(pm, bx * d, by * d, btn_sz * d, btn_sz * d, (btn_sz / 2.0) * d, bg);
                let fg = if primary { (16, 18, 24) } else { (242, 246, 255) };
                draw_glyph(pm, (bx + btn_sz / 2.0) * d, cy * d, glyph, 10.5 * d, fg);
            }

            // Compact 3-bar equalizer just left of the transport buttons while playing
            let eq_reserve = if playing {
                let eq_x = bx_prev - 18.0;
                draw_eq(pm, eq_x * d, cy * d, self.eq_phase, self.accent, d, 3);
                22.0
            } else {
                6.0
            };

            // Track title in the middle
            let tx = ax + art_sz + 7.0;
            let max_tw = (bx_prev - eq_reserve - tx).max(36.0);
            let title_col = if playing { (245, 247, 252) } else { (195, 202, 215) };
            draw_text_mid(pm, tx * d, cy * d, &title, 11.8 * d, 600, title_col, Some(max_tw * d));
            return;
        }

        // Priority 3: Active Pomodoro timer
        if self.pomo.running {
            fill_circle(pm, (x + 16.0) * d, cy * d, 4.5 * d, (255, 120, 70, 255));
            draw_text_mid(pm, (x + 28.0) * d, cy * d, t("Focus"), 12.0 * d, 500, (220, 225, 235), Some(70.0 * d));
            let lbl = self.pomo.label();
            let lw = measure_w(&lbl, 12.5 * d, 700);
            draw_text_mid(pm, (x + w - 14.0) * d - lw, cy * d, &lbl, 12.5 * d, 700, (255, 165, 100), None);
            return;
        }

        // Priority 4: Idle compact pill — live CPU / GPU / RAM telemetry (or clock + battery fallback)
        if self.telemetry {
            let gpu_str = match self.gpu_pct {
                Some(g) => format!("{g}%"),
                None => "--".to_string(),
            };
            let gpu_col = match self.gpu_pct {
                Some(g) => metric_color(g),
                None => (160, 168, 180),
            };
            let items = [
                ("CPU", format!("{}%", self.cpu_pct), metric_color(self.cpu_pct)),
                ("GPU", gpu_str, gpu_col),
                ("RAM", format!("{}%", self.ram_pct), metric_color(self.ram_pct)),
            ];
            let slot_w = (w - 22.0) / 3.0;
            for (idx, (lbl, val, col)) in items.iter().enumerate() {
                let sx = x + 11.0 + idx as f32 * slot_w;
                fill_circle(pm, (sx + 3.5) * d, cy * d, 2.7 * d, (col.0, col.1, col.2, 235));
                draw_text_mid(pm, (sx + 9.5) * d, cy * d, lbl, 9.8 * d, 600, (165, 174, 190), None);
                let lw = measure_w(lbl, 9.8 * d, 600) / d;
                draw_text_mid(pm, (sx + 12.0 + lw) * d, cy * d, val, 11.0 * d, 700, (242, 246, 252), None);
            }
        } else {
            draw_text_mid(pm, (x + 15.0) * d, cy * d, &self.clock_text, 12.5 * d, 600, (242, 245, 250), None);
            if let Some(pct) = self.battery_pct {
                let col = if self.charging { (52, 211, 106) } else if pct <= 20 { (255, 85, 85) } else { (210, 215, 225) };
                let txt = if self.charging { format!("⚡{pct}%") } else { format!("{pct}%") };
                let tw = measure_w(&txt, 11.5 * d, 600);
                draw_text_mid(pm, (x + w - 14.0) * d - tw, cy * d, &txt, 11.5 * d, 600, col, None);
            } else {
                let col = if !self.shelf.is_empty() { (100, 190, 255, 230) } else { (52, 211, 106, 210) };
                fill_circle(pm, (x + w - 16.0) * d, cy * d, 3.8 * d, col);
            }
        }
    }

    fn draw_expanded(&mut self, pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, w: f32, h: f32) {
        let d = self.dpi;

        // Top tab bar (Music | Focus | Shelf) + Collapse button
        let tab_y = y + 10.0;
        let tab_h = 24.0;
        let tabs = [
            (ID_TAB_MEDIA, Tab::Media, t("Music")),
            (ID_TAB_POMO, Tab::Pomodoro, t("Focus")),
            (ID_TAB_SHELF, Tab::Shelf, t("Shelf")),
            (ID_TAB_NOTES, Tab::Notes, t("Notes")),
        ];
        let mut tx = x + 12.0;
        for (id, tab, label) in tabs {
            let tw = (measure_w(label, 11.0 * d, 600) / d + 16.0).max(48.0);
            self.hits.push(Hit { id, x: tx, y: tab_y, w: tw, h: tab_h });
            let active = self.tab == tab;
            let hov = self.hover_id == Some(id);
            let bg = if active {
                (255, 255, 255, 42)
            } else if hov {
                (255, 255, 255, 22)
            } else {
                (255, 255, 255, 0)
            };
            if bg.3 > 0 {
                fill_rrect(pm, tx * d, tab_y * d, tw * d, tab_h * d, 12.0 * d, bg);
            }
            let fg = if active { (255, 255, 255) } else { (175, 182, 196) };
            let lw = measure_w(label, 11.5 * d, 600);
            draw_text_mid(pm, (tx + tw / 2.0) * d - lw / 2.0, (tab_y + tab_h / 2.0) * d, label, 11.5 * d, 600, fg, None);
            tx += tw + 4.0;
        }

        // Collapse button (top-right)
        let cx = x + w - 34.0;
        self.hits.push(Hit { id: ID_COLLAPSE, x: cx, y: tab_y, w: 24.0, h: 24.0 });
        let chov = self.hover_id == Some(ID_COLLAPSE);
        fill_rrect(pm, cx * d, tab_y * d, 24.0 * d, 24.0 * d, 12.0 * d, (255, 255, 255, if chov { 38 } else { 18 }));
        draw_glyph(pm, (cx + 12.0) * d, (tab_y + 12.0) * d, '\u{E70E}', 10.5 * d, (210, 215, 225));

        // Subtle divider
        fill_rrect(pm, (x + 14.0) * d, (y + 40.0) * d, (w - 28.0) * d, 1.0 * d, 0.0, (255, 255, 255, 22));

        let body_y = y + 48.0;
        let body_h = h - 56.0;
        match self.tab {
            Tab::Media => self.draw_tab_media(pm, x + 16.0, body_y, w - 32.0, body_h),
            Tab::Pomodoro => self.draw_tab_pomo(pm, x + 16.0, body_y, w - 32.0, body_h),
            Tab::Shelf => self.draw_tab_shelf(pm, x + 16.0, body_y, w - 32.0, body_h),
            Tab::Notes => self.draw_tab_notes(pm, x + 16.0, body_y, w - 32.0, body_h),
        }
    }

    fn draw_tab_media(&mut self, pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, w: f32, h: f32) {
        let d = self.dpi;
        let has_seek = self.media.as_ref().is_some_and(|m| m.dur_ms > 0);
        let art_sz = if has_seek { 58.0 } else { 64.0 };
        let ay = if has_seek { y + 4.0 } else { y + (h - art_sz) / 2.0 };

        if self.media.is_some() {
            if !self.draw_cached_art(pm, x, ay, art_sz, 11.0) {
                fill_rrect(pm, x * d, ay * d, art_sz * d, art_sz * d, 11.0 * d, (self.accent.0, self.accent.1, self.accent.2, 160));
                draw_glyph(pm, (x + art_sz / 2.0) * d, (ay + art_sz / 2.0) * d, '\u{E8D6}', 22.0 * d, (255, 255, 255));
            }
            if let Some(ref m) = self.media {
                let tx = x + art_sz + 14.0;
                let tw = (w - art_sz - 16.0).max(100.0);
                draw_text_mid(pm, tx * d, (ay + 12.0) * d, &m.title, 13.5 * d, 600, (248, 250, 255), Some((tw - 34.0) * d));
                draw_text_mid(pm, tx * d, (ay + 29.0) * d, &m.artist, 11.0 * d, 400, (165, 173, 188), Some((tw - 10.0) * d));
                if m.playing {
                    draw_eq(pm, (x + w - 26.0) * d, (ay + 12.0) * d, self.eq_phase, self.accent, d, 4);
                }
            }
        } else {
            fill_rrect(pm, x * d, ay * d, art_sz * d, art_sz * d, 12.0 * d, (255, 255, 255, 20));
            draw_glyph(pm, (x + art_sz / 2.0) * d, (ay + art_sz / 2.0) * d, '\u{E8D6}', 22.0 * d, (140, 148, 162));
            let tx = x + art_sz + 14.0;
            draw_text_mid(pm, tx * d, (ay + 20.0) * d, t("Not Playing"), 14.0 * d, 600, (220, 225, 235), None);
            draw_text_mid(pm, tx * d, (ay + 38.0) * d, &self.clock_text, 11.5 * d, 400, (140, 148, 162), None);
        }

        // Transport controls (Prev / Play-Pause / Next)
        let playing = self.media.as_ref().is_some_and(|m| m.playing);
        let btn_y = if has_seek { ay + 40.0 } else { ay + 44.0 };
        let btn_sz = if has_seek { 28.0 } else { 30.0 };
        let bx0 = x + art_sz + 14.0;
        let btns = [
            (ID_MEDIA_PREV, '\u{E892}', bx0),
            (ID_MEDIA_PLAY, if playing { '\u{E769}' } else { '\u{E768}' }, bx0 + 42.0),
            (ID_MEDIA_NEXT, '\u{E893}', bx0 + 84.0),
        ];
        for (id, glyph, bx) in btns {
            self.hits.push(Hit { id, x: bx, y: btn_y, w: btn_sz, h: btn_sz });
            let primary = id == ID_MEDIA_PLAY;
            let hov = self.hover_id == Some(id);
            let bg = if primary {
                (255, 255, 255, if hov { 245 } else { 220 })
            } else {
                (255, 255, 255, if hov { 45 } else { 22 })
            };
            fill_rrect(pm, bx * d, btn_y * d, btn_sz * d, btn_sz * d, 15.0 * d, bg);
            let fg = if primary { (16, 18, 24) } else { (240, 244, 252) };
            draw_glyph(pm, (bx + btn_sz / 2.0) * d, (btn_y + btn_sz / 2.0) * d, glyph, 12.5 * d, fg);
        }

        // Source-switcher pill on the right when multiple players are active
        if let Some(ref m) = self.media {
            if m.session_count > 1 {
                let raw_name = if m.source_name.is_empty() { "Source" } else { &m.source_name };
                let short: String = raw_name.chars().take(10).collect();
                let lbl = format!("⇄ {short}");
                let lw = (measure_w(&lbl, 10.5 * d, 600) / d + 16.0).clamp(58.0, 120.0);
                let sx = x + w - lw;
                let sy = btn_y + 4.0;
                let sh = 22.0;
                self.hits.push(Hit { id: ID_MEDIA_SOURCE, x: sx, y: sy, w: lw, h: sh });
                let hov = self.hover_id == Some(ID_MEDIA_SOURCE);
                fill_rrect(pm, sx * d, sy * d, lw * d, sh * d, 11.0 * d, (255, 255, 255, if hov { 42 } else { 20 }));
                draw_text_mid(pm, (sx + 8.0) * d, (sy + sh / 2.0) * d, &lbl, 10.5 * d, 600, (220, 228, 242), Some((lw - 14.0) * d));
            }
        }

        // Interactive SMTC seek bar & timestamps
        if let Some(ref m) = self.media {
            if m.dur_ms > 0 {
                let pos_ms = if m.playing {
                    (m.pos_ms + m.updated_at.elapsed().as_millis() as u64).min(m.dur_ms)
                } else {
                    m.pos_ms.min(m.dur_ms)
                };
                let ratio = (pos_ms as f32 / m.dur_ms as f32).clamp(0.0, 1.0);
                let cur_s = fmt_time(pos_ms);
                let dur_s = fmt_time(m.dur_ms);
                let row_y = y + 83.0;
                let cur_w = (measure_w(&cur_s, 10.0 * d, 500) / d).max(28.0);
                let dur_w = (measure_w(&dur_s, 10.0 * d, 500) / d).max(28.0);
                let bar_x = x + cur_w + 8.0;
                let bar_w = (w - cur_w - dur_w - 16.0).max(60.0);
                let bar_h = 4.5;
                let hov = self.hover_id == Some(ID_MEDIA_SEEK);
                let track_h = if hov { 6.5 } else { bar_h };
                let track_y = row_y - track_h / 2.0;

                draw_text_mid(pm, x * d, row_y * d, &cur_s, 10.0 * d, 500, (175, 184, 200), None);
                draw_text_mid(pm, (x + w - dur_w) * d, row_y * d, &dur_s, 10.0 * d, 500, (150, 160, 178), None);
                // Generous vertical hit region around the thin progress bar
                self.hits.push(Hit { id: ID_MEDIA_SEEK, x: bar_x, y: row_y - 9.0, w: bar_w, h: 18.0 });
                fill_rrect(pm, bar_x * d, track_y * d, bar_w * d, track_h * d, (track_h / 2.0) * d, (255, 255, 255, 38));
                let fill_w = (bar_w * ratio).max(track_h);
                fill_rrect(pm, bar_x * d, track_y * d, fill_w * d, track_h * d, (track_h / 2.0) * d, (self.accent.0, self.accent.1, self.accent.2, 245));
                if hov {
                    let knob_x = (bar_x + bar_w * ratio).clamp(bar_x, bar_x + bar_w);
                    fill_circle(pm, knob_x * d, row_y * d, 5.5 * d, (255, 255, 255, 255));
                }
            }
        }
    }

    fn draw_tab_pomo(&mut self, pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, w: f32, _h: f32) {
        let d = self.dpi;
        let lbl = self.pomo.label();
        draw_text_mid(pm, x * d, (y + 24.0) * d, &lbl, 28.0 * d, 700, (250, 252, 255), None);

        // Preset chips (5m / 15m / 25m) on the right
        let presets = [(ID_POMO_5, 5u32, "5m"), (ID_POMO_15, 15, "15m"), (ID_POMO_25, 25, "25m")];
        let mut px = x + w - 134.0;
        for (id, mins, text) in presets {
            let pw = 40.0;
            let ph = 24.0;
            let py = y + 12.0;
            self.hits.push(Hit { id, x: px, y: py, w: pw, h: ph });
            let active = self.pomo.total_secs == mins * 60;
            let hov = self.hover_id == Some(id);
            let bg = if active { (255, 130, 65, 210) } else if hov { (255, 255, 255, 38) } else { (255, 255, 255, 20) };
            fill_rrect(pm, px * d, py * d, pw * d, ph * d, 12.0 * d, bg);
            let tw = measure_w(text, 11.0 * d, 600);
            draw_text_mid(pm, (px + pw / 2.0) * d - tw / 2.0, (py + ph / 2.0) * d, text, 11.0 * d, 600, (255, 255, 255), None);
            px += pw + 6.0;
        }

        // Progress bar
        let bar_y = y + 50.0;
        fill_rrect(pm, x * d, bar_y * d, w * d, 5.0 * d, 2.5 * d, (255, 255, 255, 30));
        let prog = self.pomo.progress();
        if prog > 0.005 {
            fill_rrect(pm, x * d, bar_y * d, (w * prog).max(5.0) * d, 5.0 * d, 2.5 * d, (255, 130, 65, 255));
        }

        // Start/Pause & Reset buttons
        let by = y + 66.0;
        let bh = 28.0;
        let bw1 = 104.0;
        self.hits.push(Hit { id: ID_POMO_TOGGLE, x, y: by, w: bw1, h: bh });
        let h1 = self.hover_id == Some(ID_POMO_TOGGLE);
        let bg1 = if self.pomo.running {
            (255, 159, 10, if h1 { 255 } else { 225 })
        } else {
            (10, 132, 255, if h1 { 255 } else { 225 })
        };
        fill_rrect(pm, x * d, by * d, bw1 * d, bh * d, 14.0 * d, bg1);
        let s1 = t(if self.pomo.running { "Pause" } else { "Start" });
        let sw1 = measure_w(s1, 12.0 * d, 600);
        draw_text_mid(pm, (x + bw1 / 2.0) * d - sw1 / 2.0, (by + bh / 2.0) * d, s1, 12.0 * d, 600, (255, 255, 255), None);

        let rx = x + bw1 + 10.0;
        let bw2 = 76.0;
        self.hits.push(Hit { id: ID_POMO_RESET, x: rx, y: by, w: bw2, h: bh });
        let h2 = self.hover_id == Some(ID_POMO_RESET);
        fill_rrect(pm, rx * d, by * d, bw2 * d, bh * d, 14.0 * d, (255, 255, 255, if h2 { 45 } else { 24 }));
        let s2 = t("Reset");
        let sw2 = measure_w(s2, 12.0 * d, 600);
        draw_text_mid(pm, (rx + bw2 / 2.0) * d - sw2 / 2.0, (by + bh / 2.0) * d, s2, 12.0 * d, 600, (235, 240, 248), None);
    }

    fn draw_tab_shelf(&mut self, pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, w: f32, h: f32) {
        let d = self.dpi;
        if self.shelf.is_empty() {
            fill_rrect(pm, x * d, (y + 6.0) * d, w * d, (h - 14.0) * d, 12.0 * d, (255, 255, 255, 14));
            let msg = t("Drop files here to stage");
            let mw = measure_w(msg, 12.5 * d, 500);
            draw_text_mid(pm, (x + w / 2.0) * d - mw / 2.0, (y + h / 2.0) * d, msg, 12.5 * d, 500, (165, 175, 190), None);
            return;
        }

        // List up to 2 most recent filenames + count
        for (i, path) in self.shelf.iter().rev().take(2).enumerate() {
            let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
            let ry = y + 12.0 + i as f32 * 22.0;
            draw_glyph(pm, (x + 8.0) * d, ry * d, '\u{E8A5}', 12.0 * d, (110, 190, 255));
            draw_text_mid(pm, (x + 24.0) * d, ry * d, name, 12.0 * d, 500, (235, 240, 248), Some((w - 30.0) * d));
        }
        if self.shelf.len() > 2 {
            let more = format!("+{} {}", self.shelf.len() - 2, t("more"));
            draw_text_mid(pm, (x + 24.0) * d, (y + 52.0) * d, &more, 10.5 * d, 500, (145, 155, 170), None);
        }

        // Copy All & Clear buttons
        let by = y + 66.0;
        let bh = 28.0;
        let bw1 = 116.0;
        self.hits.push(Hit { id: ID_SHELF_COPY, x, y: by, w: bw1, h: bh });
        let h1 = self.hover_id == Some(ID_SHELF_COPY);
        let copied = self.shelf_copied_until.is_some();
        let bg1 = if copied { (52, 199, 89, 235) } else { (10, 132, 255, if h1 { 255 } else { 225 }) };
        fill_rrect(pm, x * d, by * d, bw1 * d, bh * d, 14.0 * d, bg1);
        let s1 = t(if copied { "Copied!" } else { "Copy Files" });
        let sw1 = measure_w(s1, 12.0 * d, 600);
        draw_text_mid(pm, (x + bw1 / 2.0) * d - sw1 / 2.0, (by + bh / 2.0) * d, s1, 12.0 * d, 600, (255, 255, 255), None);

        let rx = x + bw1 + 10.0;
        let bw2 = 74.0;
        self.hits.push(Hit { id: ID_SHELF_CLEAR, x: rx, y: by, w: bw2, h: bh });
        let h2 = self.hover_id == Some(ID_SHELF_CLEAR);
        fill_rrect(pm, rx * d, by * d, bw2 * d, bh * d, 14.0 * d, (255, 255, 255, if h2 { 45 } else { 24 }));
        let s2 = t("Clear Shelf");
        let sw2 = measure_w(s2, 12.0 * d, 600);
        draw_text_mid(pm, (rx + bw2 / 2.0) * d - sw2 / 2.0, (by + bh / 2.0) * d, s2, 12.0 * d, 600, (235, 240, 248), None);
    }

    fn draw_tab_notes(&mut self, pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, w: f32, h: f32) {
        let d = self.dpi;
        let (note_arc, _) = widget_data::notes();
        let lines: Vec<&str> = note_arc.lines().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();

        if lines.is_empty() {
            fill_rrect(pm, x * d, (y + 4.0) * d, w * d, (h - 32.0) * d, 10.0 * d, (255, 255, 255, 14));
            let msg = t("Click to write a note");
            let mw = measure_w(msg, 12.0 * d, 500);
            self.hits.push(Hit { id: ID_NOTES_EDIT, x, y: y + 4.0, w, h: h - 32.0 });
            draw_text_mid(pm, (x + w / 2.0) * d - mw / 2.0, (y + (h - 28.0) / 2.0) * d, msg, 12.0 * d, 500, (165, 175, 190), None);
        } else {
            let row_h = 21.0;
            let row_gap = 4.0;
            for (i, line) in lines.iter().enumerate() {
                let ry = y + 2.0 + i as f32 * (row_h + row_gap);
                draw_glyph(pm, (x + 8.0) * d, (ry + row_h / 2.0) * d, '\u{E70B}', 10.0 * d, (255, 196, 86));
                draw_text_mid(pm, (x + 22.0) * d, (ry + row_h / 2.0) * d, line, 11.5 * d, 500, (235, 240, 248), Some((w - 28.0) * d));
            }
        }

        // Bottom Open in Notepad & Copy buttons
        let by = y + 78.0;
        let bh = 24.0;
        let bw1 = 104.0;
        self.hits.push(Hit { id: ID_NOTES_EDIT, x, y: by, w: bw1, h: bh });
        let h1 = self.hover_id == Some(ID_NOTES_EDIT);
        fill_rrect(pm, x * d, by * d, bw1 * d, bh * d, 12.0 * d, (255, 190, 60, if h1 { 235 } else { 195 }));
        let s1 = t("Open in Notepad");
        let sw1 = measure_w(s1, 11.0 * d, 600);
        draw_text_mid(pm, (x + bw1 / 2.0) * d - sw1 / 2.0, (by + bh / 2.0) * d, s1, 11.0 * d, 600, (22, 18, 10), None);

        let rx = x + bw1 + 8.0;
        let bw2 = 68.0;
        self.hits.push(Hit { id: ID_NOTES_COPY, x: rx, y: by, w: bw2, h: bh });
        let h2 = self.hover_id == Some(ID_NOTES_COPY);
        fill_rrect(pm, rx * d, by * d, bw2 * d, bh * d, 12.0 * d, (255, 255, 255, if h2 { 42 } else { 20 }));
        let s2 = t("Copy");
        let sw2 = measure_w(s2, 11.0 * d, 600);
        draw_text_mid(pm, (rx + bw2 / 2.0) * d - sw2 / 2.0, (by + bh / 2.0) * d, s2, 11.0 * d, 600, (230, 236, 245), None);
    }
}

fn fmt_time(ms: u64) -> String {
    let total = ms / 1000;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn current_clock() -> String {
    let st = unsafe { GetLocalTime() };
    format!("{:02}:{:02}", st.wHour, st.wMinute)
}

/// Place file paths onto the Windows clipboard as `CF_HDROP` so the user can Ctrl+V directly into apps.
fn copy_files_to_clipboard(paths: &[String]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let mut wide: Vec<u16> = Vec::new();
    for p in paths {
        wide.extend(p.encode_utf16());
        wide.push(0);
    }
    wide.push(0); // double null terminator

    let header_sz = std::mem::size_of::<DROPFILES>();
    let total_bytes = header_sz + wide.len() * 2;
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        let df = ptr as *mut DROPFILES;
        (*df).pFiles = header_sz as u32;
        (*df).fWide = true.into();
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr.add(header_sz), wide.len() * 2);
        let _ = GlobalUnlock(hmem);
        let ok = SetClipboardData(CF_HDROP, HANDLE(hmem.0)).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

// ------------------------------------------------------------------ drawing helpers

fn notch_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h);
    let mut pb = PathBuilder::new();
    pb.move_to(x, y);
    pb.line_to(x + w, y);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.close();
    pb.finish()
}

fn fill_rrect(pm: &mut tiny_skia::PixmapMut, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: (u8, u8, u8, u8)) {
    if let Some(path) = gfx::rrect(x, y, w, h, r) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(Color::from_rgba8(rgba.0, rgba.1, rgba.2, rgba.3));
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

fn fill_circle(pm: &mut tiny_skia::PixmapMut, cx: f32, cy: f32, r: f32, rgba: (u8, u8, u8, u8)) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(Color::from_rgba8(rgba.0, rgba.1, rgba.2, rgba.3));
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_eq(pm: &mut tiny_skia::PixmapMut, x: f32, cy: f32, phase: f32, rgb: (u8, u8, u8), d: f32, bars: usize) {
    let mut p = Paint::default();
    p.anti_alias = true;
    p.set_color(Color::from_rgba8(rgb.0, rgb.1, rgb.2, 235));
    let stroke = Stroke { width: 2.2 * d, line_cap: LineCap::Round, ..Default::default() };
    for i in 0..bars {
        let wave = ((phase + i as f32 * 1.45).sin() * 0.5 + 0.5) * 0.72 + 0.28;
        let half_h = (6.5 * wave) * d;
        let bx = x + i as f32 * 5.0 * d;
        let mut pb = PathBuilder::new();
        pb.move_to(bx, cy - half_h);
        pb.line_to(bx, cy + half_h);
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, &p, &stroke, Transform::identity(), None);
        }
    }
}

fn make_rounded_thumb(src: &Pixmap, sz_px: u32, r_px: f32) -> Option<Pixmap> {
    let mut out = Pixmap::new(sz_px, sz_px)?;
    let mut mask = tiny_skia::Mask::new(sz_px, sz_px);
    if let Some(ref mut m) = mask {
        if let Some(path) = gfx::rrect(0.0, 0.0, sz_px as f32, sz_px as f32, r_px) {
            m.fill_path(&path, FillRule::Winding, true, Transform::identity());
        }
    }
    let sx = sz_px as f32 / src.width().max(1) as f32;
    let sy = sz_px as f32 / src.height().max(1) as f32;
    let t = Transform::from_scale(sx, sy);
    let paint = PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
    out.draw_pixmap(0, 0, src.as_ref(), &paint, t, mask.as_ref());
    Some(out)
}

fn measure_w(s: &str, px: f32, weight: i32) -> f32 {
    let f = Font { face: gfx::ui_face(), px: px.round() as i32, weight };
    gfx::measure(s, f).0 as f32
}

fn draw_text_mid(pm: &mut tiny_skia::PixmapMut, x: f32, cy: f32, s: &str, px: f32, weight: i32, rgb: (u8, u8, u8), max_w: Option<f32>) {
    let f = Font { face: gfx::ui_face(), px: px.round() as i32, weight };
    let shown = match max_w {
        Some(mw) if mw > 8.0 => truncate_text(s, f, mw),
        _ => s.to_string(),
    };
    if let Some(img) = gfx::text_ex(&shown, f, rgb) {
        let ty = (cy - img.height() as f32 / 2.0).round() as i32;
        gfx::blit_over(pm, &img, x.round() as i32, ty);
    }
}

fn draw_glyph(pm: &mut tiny_skia::PixmapMut, cx: f32, cy: f32, ch: char, px: f32, rgb: (u8, u8, u8)) {
    let s = ch.to_string();
    let f = Font { face: "Segoe Fluent Icons", px: px.round() as i32, weight: 400 };
    if let Some(img) = gfx::text_ex(&s, f, rgb) {
        let gx = (cx - img.width() as f32 / 2.0).round() as i32;
        let gy = (cy - img.height() as f32 / 2.0).round() as i32;
        gfx::blit_over(pm, &img, gx, gy);
    }
}

fn truncate_text(s: &str, f: Font, max_w: f32) -> String {
    if (gfx::measure(s, f).0 as f32) <= max_w {
        return s.to_string();
    }
    let mut out = String::new();
    for ch in s.chars() {
        let mut cand = out.clone();
        cand.push(ch);
        cand.push('…');
        if (gfx::measure(&cand, f).0 as f32) > max_w {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_to_target() {
        let mut s = Spring1D::new(172.0);
        s.target = 388.0;
        assert!(s.active());
        for _ in 0..120 {
            s.step(0.016, 290.0, 25.0);
        }
        assert!(!s.active());
        assert!((s.value - 388.0).abs() < 0.1);
    }

    #[test]
    fn pomodoro_counts_down_and_completes() {
        let mut p = Pomodoro::new(1);
        assert_eq!(p.label(), "01:00");
        p.toggle();
        let t0 = p.last_tick.unwrap();
        assert!(!p.tick(t0 + Duration::from_secs(30)));
        assert_eq!(p.label(), "00:30");
        assert!((p.progress() - 0.5).abs() < 0.01);
        assert!(p.tick(t0 + Duration::from_secs(60)));
        assert_eq!(p.label(), "00:00");
        assert!(!p.running);
    }

    #[test]
    fn dominant_accent_extracts_vivid_color() {
        let mut pm = Pixmap::new(16, 16).unwrap();
        pm.fill(Color::from_rgba8(220, 60, 140, 255));
        let (r, g, b) = dominant_accent(&pm);
        assert!(r > 200 && b > 120);
        assert!(g < 100);
    }
}
