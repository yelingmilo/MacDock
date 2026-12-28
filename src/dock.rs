//! The dock (port of DockWindow.cs): frosted plate, cosine magnification, launch and attention bounces,
//! running dots, unread badges, hover label, Trash, drag to reorder or remove, context menus, auto-hide and
//! an AppBar so maximized windows stop above it. One layered window that tiny-skia paints straight into.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LineCap, LineJoin, LinearGradient, Mask, Paint, Pattern, PathBuilder,
    Pixmap, PixmapPaint, Point, Rect, SpreadMode, Stroke, Transform,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use crate::display::Display;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_SHIFT};
use windows::Win32::UI::Shell::{SHEmptyRecycleBinW, ABE_BOTTOM, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::badges;
use crate::config::{Config, APPS_ITEM};
use crate::gfx::{self, Font, Surface};
use crate::menu::{self, Anchor, Entry};
use crate::shell::{self, eq_ic, AppWindow, Shell};
use crate::{push, taskbar, tile, Ev};

// macOS: the glass above and below a tile is ~35% of the tile (tiles fill ~88% of their box)
const PAD: f64 = 13.0;
const RADIUS: f64 = 24.0;
const PAD_X: f64 = 8.0;
const CB_APPBAR: u32 = WM_APP + 1;
const TIMER_REFRESH: usize = 1;
const TIMER_DISPLAY: usize = 2;
const TIMER_EDGE: usize = 3;
const TIMER_TOASTS: usize = 4;
const TIMER_BACKDROP: usize = 5;
const TIMER_BACKDROP_RECHECK: usize = 6;
/// slideshows, Spotlight and live wallpapers change the desktop without telling anyone
const TIMER_WALLPAPER: usize = 7;
/// after a wallpaper change: look again while the new one fades in
const TIMER_WALLPAPER_SETTLE: usize = 8;
const TIMER_SLIDESHOW: usize = 10;
/// Christmas: a step of the brushed-off snow growing back
const TIMER_SNOW: usize = 9;
const TIMER_PREVIEW: usize = 11;
/// one-shot: the glass cool-down is over, drop the capture sessions even if no frame runs
const TIMER_GLASS_COLD: usize = 12;
/// changes behind the plate (video, a window dragged) repaint at most this often; hover and magnify stay at full rate
const BACKDROP_FPS: f64 = 30.0;
/// How close the pointer must get before the live glass is worth capturing at all; it keeps capturing while the
/// pointer is on its way to the plate, and cools down a few seconds after it leaves.
const GLASS_MARGIN: i32 = 150;
const ABN_POSCHANGED: usize = 1;
const ABN_FULLSCREENAPP: usize = 2;
const HSHELL_FLASH: usize = 0x8006;
const SPI_SETDESKWALLPAPER: usize = 0x14;
const TRASH: &str = "shell:RecycleBinFolder";
const WM_MOUSELEAVE: u32 = 0x02A3;
const ATTENTION_HOP: f64 = 0.5;
const ATTENTION_CYCLE: f64 = 1.1;
const LAUNCH_PERIOD: f64 = 0.62;
/// seconds the pointer rests on an app before its live window preview opens
const PREVIEW_DWELL: f64 = 0.4;

// ------------------------------------------------------------------ window messages → events
// The window procedure only queues events; the main loop handles them. That keeps re-entrant calls
// (UpdateLayeredWindow, ShowWindow… send messages synchronously) away from the dock's state.

pub enum DockEv {
    Wake,
    Down,
    Up,
    RightUp,
    Wheel(i32),
    CaptureLost,
    Refresh,
    DisplayChanged,
    DisplaySettled,
    Edge,
    Toasts,
    Wallpaper,
    WallpaperCheck,
    WallpaperSettle,
    Flash(isize),
    AppBar(usize, isize),
    /// something behind the plate changed (true: windows moved; false: a window drew)
    Backdrop(bool),
    BackdropTick,
    BackdropReady, // the capture worker finished new strips
    /// look again shortly after windows changed: a window opening is still cloaked during its animation
    BackdropRecheck,
    /// files are being dragged over the dock (true) or left / were dropped (false)
    DragFiles(bool),
    /// files dropped at screen px (x, y)
    DropFiles(Vec<String>, i32, i32),
    /// a card of the window fan was clicked: bring this window up
    FanPick(isize),
    WallpaperTick,
    PreviewCheck,
    /// the pointer stayed away long enough: the glass captures can go
    GlassCold,
}

/// What the dock wants done by the app around it.
pub enum Act {
    Quit,
    Fullscreen,
    /// minimize these windows (the genie animates `fg` into its icon first)
    Minimize { fg: HWND, wins: Vec<HWND> },
    /// restore these minimized windows (back to front) and bring `front` forward
    Restore { front: HWND, minimized: Vec<HWND> },
    OpenSettings,
    OpenBeautify,
    OpenLaunchpad,
}

thread_local! {
    static TRACKING: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    static PRIMARY_HWND: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    static SHELLHOOK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn fresh_used(layer: &Option<([u32; 6], Pixmap, i32, i32)>, key: &[u32; 6]) -> bool {
    layer.as_ref().is_some_and(|l| &l.0 == key)
}


fn ev(h: HWND, e: DockEv) {
    push(Ev::Dock(h, e));
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            if TRACKING.get() != h.0 as isize {
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                TRACKING.set(h.0 as isize);
            }
            ev(h, DockEv::Wake);
        }
        WM_MOUSELEAVE => {
            if TRACKING.get() == h.0 as isize { TRACKING.set(0); }
            ev(h, DockEv::Wake);
        }
        WM_LBUTTONDOWN => ev(h, DockEv::Down),
        WM_LBUTTONUP => ev(h, DockEv::Up),
        WM_RBUTTONUP => ev(h, DockEv::RightUp),
        WM_MOUSEWHEEL => {
            let delta = ((w.0 >> 16) as u16 as i16) as i32;
            ev(h, DockEv::Wheel(-delta));
            return LRESULT(0);
        }
        WM_MOUSEHWHEEL => {
            let delta = ((w.0 >> 16) as u16 as i16) as i32;
            ev(h, DockEv::Wheel(delta));
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => ev(h, DockEv::CaptureLost),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        crate::preview::WM_PREVIEW_POINTER => ev(h, DockEv::Wake),
        WM_TIMER => match w.0 {
            TIMER_REFRESH => ev(h, DockEv::Refresh),
            TIMER_DISPLAY => ev(h, DockEv::DisplaySettled),
            TIMER_EDGE => ev(h, DockEv::Edge),
            TIMER_TOASTS => ev(h, DockEv::Toasts),
            TIMER_WALLPAPER => ev(h, DockEv::WallpaperCheck),
            TIMER_WALLPAPER_SETTLE => ev(h, DockEv::WallpaperSettle),
            TIMER_SLIDESHOW => ev(h, DockEv::WallpaperTick),
            TIMER_SNOW => ev(h, DockEv::Wake),
            TIMER_PREVIEW => {
                let _ = KillTimer(h, TIMER_PREVIEW);
                ev(h, DockEv::PreviewCheck);
            }
            TIMER_GLASS_COLD => {
                let _ = KillTimer(h, TIMER_GLASS_COLD);
                ev(h, DockEv::GlassCold);
            }
            TIMER_BACKDROP_RECHECK => {
                let _ = KillTimer(h, TIMER_BACKDROP_RECHECK);
                ev(h, DockEv::BackdropRecheck);
            }
            TIMER_BACKDROP => {
                let _ = KillTimer(h, TIMER_BACKDROP);
                ev(h, DockEv::BackdropTick);
            }
            _ => {}
        },
        WM_DISPLAYCHANGE => ev(h, DockEv::DisplayChanged),
        // we size the window ourselves on every frame; don't let Windows apply its suggested rect
        WM_DPICHANGED => {
            ev(h, DockEv::DisplayChanged);
            return LRESULT(0);
        }
        WM_SETTINGCHANGE if w.0 == SPI_SETDESKWALLPAPER => ev(h, DockEv::Wallpaper),
        CB_APPBAR => ev(h, DockEv::AppBar(w.0, l.0)),
        crate::backdrop::WM_BACKDROP if w.0 == 2 => ev(h, DockEv::BackdropReady),
        crate::backdrop::WM_BACKDROP => ev(h, DockEv::Backdrop(w.0 == 1)),
        crate::fan::WM_FAN_PICK => ev(h, DockEv::FanPick(w.0 as isize)),
        // the session is ending and we may not get another chance: put the taskbar back now
        WM_ENDSESSION if w.0 != 0 => {
            taskbar::restore(false);
            crate::genie::restore_system_animation();
        }
        WM_DESTROY if PRIMARY_HWND.get() == h.0 as isize => PostQuitMessage(0),
        // HSHELL_FLASH: an app flashes its taskbar button (FlashWindowEx) asking for attention. It is
        // HSHELL_REDRAW (6, the title changed) plus the high bit, so compare it whole: masked, every title change
        // of a window in the background bounced its icon (a terminal with a spinner in its title: forever).
        m if m != 0 && m == SHELLHOOK.get() => {
            if w.0 == HSHELL_FLASH {
                ev(h, DockEv::Flash(l.0));
            }
        }
        _ => {}
    }
    DefWindowProcW(h, msg, w, l)
}

pub fn create_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let class = w!("MacDockRs");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class, w!("MacDock"), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None,
        )
        .unwrap()
    }
}

// ------------------------------------------------------------------ dock items

struct Item {
    key: String,
    name: String,
    launch: Option<String>,
    aumid: Option<String>,
    profile_directory: Option<String>,
    exe: Option<String>,
    trash: bool,
    stack: bool,       // the Downloads stack
    batteries: bool,   // the wireless batteries tile (wireless.rs)
    power: bool,       // the power button tile (Sleep / Restart / Shut Down / Lock)
    /// width in icon widths: 1 for an icon, more for a dock widget (which does not magnify)
    wide: f64,
    sep_before: bool,  // a divider goes before this item
    icon: Option<Rc<Pixmap>>,
    wins: Vec<AppWindow>,
    // animation state, DIPs
    scale: f64,
    presence: f64,
    leaving: bool,
    x: f64,
    size: f64,
    bounce_t: f64,
    launching: bool,
    launch_started: Instant,
    wins_at_launch: usize,
    attention: bool,
    attention_bounce: bool,
    attention_started: Instant,
    /// the last flash of this app's request; a flash soon after its bounces ended is the same request
    attention_last: Option<Instant>,
    dot: f64,
    /// the running dot is drawn dark: the glass right under it is light
    dot_dark: bool,
    badge: u32,
    badge_text: Option<(u32, Pixmap)>,
}

impl Item {
    fn new(key: String, name: String, icon: Option<Rc<Pixmap>>, presence: f64) -> Item {
        Item {
            key, name, launch: None, aumid: None, profile_directory: None, exe: None, trash: false, stack: false, batteries: false, power: false, wide: 1.0, sep_before: false, icon, wins: Vec::new(),
            scale: 1.0, presence, leaving: false, x: 0.0, size: 0.0, bounce_t: 0.0,
            launching: false, launch_started: Instant::now(), wins_at_launch: 0,
            attention: false, attention_bounce: false, attention_started: Instant::now(), attention_last: None,
            dot: 0.0, dot_dark: false, badge: 0, badge_text: None,
        }
    }

    fn running(&self) -> bool {
        !self.wins.is_empty()
    }

    fn pinned(&self) -> bool {
        self.key.starts_with("pin:")
    }

    fn match_score(&self, w: &AppWindow) -> Option<u8> {
        let same_exe = self.exe.as_deref().zip(w.exe.as_deref())
            .is_some_and(|(a, b)| eq_ic(a, b) || launcher_of(a, b));
        if let Some(profile) = &self.profile_directory {
            if !same_exe { return None; }
            if let Some(actual) = &w.profile_directory {
                return eq_ic(profile, actual).then_some(4);
            }
            // Chromium also uses normalized profile directory names in window AppIDs.
            if let Some((_, suffix)) = w.window_aumid.as_deref().and_then(|s| s.rsplit_once('.')) {
                if eq_ic(&profile.replace(' ', ""), suffix) { return Some(4); }
            }
        }
        if let Some(pin) = &self.aumid {
            if w.window_aumid.as_deref().is_some_and(|id| eq_ic(pin, id)) { return Some(3); }
            if w.window_aumid.is_none() && w.aumid.as_deref().is_some_and(|id| eq_ic(pin, id)) { return Some(2); }
        }
        if self.profile_directory.is_some() && (w.window_aumid.is_some() || w.profile_directory.is_some()) { return None; }
        if same_exe { return Some(1); }
        None
    }

}

/// The Apps icon, drawn: nine coloured squares on a light tile, the way macOS 26 draws it. A full square at
/// 256 px, which `tile::make` shapes and shadows like every other icon.
fn apps_icon() -> Option<Pixmap> {
    let n = 256.0;
    let mut pm = Pixmap::new(256, 256)?;
    let mut bg = Paint::default();
    bg.shader = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(0.0, n),
        vec![GradientStop::new(0.0, Color::from_rgba8(0xFD, 0xFD, 0xFE, 255)), GradientStop::new(1.0, Color::from_rgba8(0xD6, 0xDA, 0xE2, 255))],
        SpreadMode::Pad,
        Transform::identity(),
    )?;
    pm.fill_rect(Rect::from_xywh(0.0, 0.0, n, n)?, &bg, Transform::identity(), None);
    const COLOURS: [(u8, u8, u8); 9] = [
        (0xFF, 0x45, 0x3A), (0xFF, 0x9F, 0x0A), (0xFF, 0xD6, 0x0A),
        (0x30, 0xD1, 0x58), (0x40, 0xC8, 0xE0), (0x0A, 0x84, 0xFF),
        (0x5E, 0x5C, 0xE6), (0xBF, 0x5A, 0xF2), (0xFF, 0x37, 0x5F),
    ];
    let (size, gap) = (50.0, 17.0);
    let start = (n - (3.0 * size + 2.0 * gap)) / 2.0;
    for (k, &(r, g, b)) in COLOURS.iter().enumerate() {
        let (x, y) = (start + (k % 3) as f32 * (size + gap), start + (k / 3) as f32 * (size + gap));
        let Some(path) = gfx::rrect(x, y, size, size, 14.0) else { continue };
        let mut p = Paint::default();
        p.anti_alias = true;
        // a little lighter at the top, like a lit glass chip (pixels are BGRA here, as Windows hands icons over)
        let lift = |c: u8| c.saturating_add(((255 - c) as f32 * 0.22) as u8);
        p.shader = LinearGradient::new(
            Point::from_xy(0.0, y),
            Point::from_xy(0.0, y + size),
            vec![GradientStop::new(0.0, Color::from_rgba8(lift(b), lift(g), lift(r), 255)), GradientStop::new(1.0, Color::from_rgba8(b, g, r, 255))],
            SpreadMode::Pad,
            Transform::identity(),
        )?;
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
    Some(pm)
}

/// Squirrel apps are pinned through …\App\Update.exe while their windows belong to …\App\app-1.2.3\App.exe:
/// the launcher's folder owns everything below it (same rule as DockItem.LauncherOf).
fn best_pinned_match(items: &[Item], w: &AppWindow) -> Option<usize> {
    let (mut high, mut owner) = (0, None);
    for (i, it) in items.iter().enumerate().filter(|(_, it)| it.pinned()) {
        if let Some(score) = it.match_score(w) {
            if score > high { high = score; owner = Some(i); }
            else if score == high { owner = None; }
        }
    }
    owner
}

fn running_identity(w: &AppWindow) -> String {
    if let Some(profile) = &w.profile_directory {
        let app = w.aumid.as_deref().or(w.exe.as_deref()).unwrap_or("unknown");
        return format!("{}#profile:{}", app, profile).to_lowercase();
    }
    w.aumid.clone().or(w.exe.clone()).unwrap_or_else(|| w.pid.to_string()).to_lowercase()
}

fn launcher_of(pinned: &str, running: &str) -> bool {
    let p = std::path::Path::new(pinned);
    let (Some(dir), Some(file)) = (p.parent(), p.file_name()) else { return false };
    let prefix = format!("{}\\", dir.to_string_lossy());
    if running.len() <= prefix.len() || !running.is_char_boundary(prefix.len()) || !eq_ic(&running[..prefix.len()], &prefix) {
        return false;
    }
    let file = file.to_string_lossy();
    let run_file = std::path::Path::new(running).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    eq_ic(&file, "Update.exe") || eq_ic(&file, &run_file)
}

pub fn approach(v: f64, target: f64, k: f64) -> f64 {
    let v = v + (target - v) * k;
    if (target - v).abs() < 0.002 { target } else { v }
}

/// Primary screen size in DIPs and its scale. Read fresh each time: monitors come and go.
pub fn primary_screen() -> (f64, f64, f64) {
    Display::primary().dimensions()
}

fn now_secs(t: Instant, base: Instant) -> f64 {
    t.saturating_duration_since(base).as_secs_f64()
}

// ------------------------------------------------------------------ the dock

pub struct Dock {
    pub hwnd: HWND,
    pub cfg: Config,
    pub display: Display,
    pub config_dirty: bool,
    shell: Shell,
    pub dpi: f64,
    screen_w: f64,
    screen_h: f64,
    fit_b: f64,
    win_w: f64,
    win_h: f64,
    items: Vec<Item>,
    icons: HashMap<String, (String, Option<Rc<Pixmap>>)>, // name + icon per item key, kept across app restarts
    surface: Option<Surface>,
    drawn: Vec<u64>, // everything the last rendered frame depended on; same again = skip the frame
    frost: Option<Pixmap>,
    glass: Option<Pixmap>, // the wallpaper at half the screen's pixels, lightly blurred: what Liquid Glass shows
    system_dark: bool,
    wall_settle: u8, // looks left while a new wallpaper fades in
    wall_sig: (u64, u8), // gfx::wallpaper_sig at the last desktop render, and quiet checks since then
    backdrop: Option<crate::backdrop::Backdrop>, // live captures of the windows behind the plate
    backdrop_gen: u64,
    bd_due: (bool, bool), // backdrop events waiting for the next allowed repaint: (frames, layout)
    bd_last: f64,
    bd_timer: bool,
    glass_timer: bool, // the one-shot cool-down timer is armed
    wall_strip: Option<(windows::Win32::Foundation::RECT, usize, Pixmap)>, // the wallpaper under the plate, scaled once
    over: Option<Pixmap>, // icons, rim, labels: everything drawn over the glass
    glass_layer: Option<([u32; 6], Pixmap, i32, i32)>, // the finished glass, kept while the plate and what is behind stay put
    behind: Option<(windows::Win32::Foundation::RECT, u64, usize, Pixmap)>, // the composed backdrop, kept while nothing behind changes
    refl_scratch: Option<Pixmap>, // tiny reusable scratch buffer for icon reflections (0 per-frame allocs)
    clip_mask_cache: Option<([u32; 5], Mask)>, // cached horizontal scroll fade mask
    label: Option<(String, Pixmap)>,
    label_alpha: f64,
    menu_up: bool, // a dock menu is open: no hover label over it
    drag_files: bool, // files are dragged over the dock: publish drop zones
    label_at: (f64, f64, f64, f64),
    hovered: Option<usize>,
    plate_left: f64,
    plate_w: f64,
    seps: Vec<f64>,
    running_now: HashMap<String, serde_json::Value>, // unpinned apps running at the last refresh
    clock: Instant,
    last_t: f64,
    pub awake: bool,
    hidden: bool, // game mode: a fullscreen app is in front
    sig: String,
    refreshes: u32,
    appbar: bool,
    reserved: Option<windows::Win32::Foundation::RECT>,
    // auto-hide
    hide: f64,
    maximized_covered: bool,
    peek_until: Instant,
    last_near: Instant,
    // press / drag
    pressed: Option<String>,
    press_pt: (f64, f64),
    dragging: bool,
    drag_out: bool,
    drag_x: f64,
    // horizontal scroll when dock content exceeds max visible plate width
    scroll_x: f64,
    scroll_target: f64,
    scroll_max: f64,
    scroll_drag: bool,
    scroll_drag_moved: bool,
    scroll_drag_origin: f64,
    // the last foreground window that isn't ours
    pub last_app: HWND,
    // badges
    seen: Option<badges::Seen>,
    /// icon size / magnification / tiles changed while a slider was dragged: cut the icons again on release
    look_pending: bool,
    toasts: Vec<(String, i64)>,
    toast_job: Option<Arc<Mutex<Option<Vec<(String, i64)>>>>>,
    /// the item the pointer rests on, since when, and whether its preview was opened this time
    preview_hover: Option<(String, Instant, bool)>,
    preview_leave: Option<Instant>,
    preview_timer: bool,
    /// Christmas: the snow lying on the plate, brushed off by the pointer
    snow: crate::dock_snow::Pile,
    /// the device list generation and icon px the batteries tile was last drawn for
    batt_drawn: (u64, u32),
    /// icon px the power tile was last drawn for
    power_icon_px: u32,
    /// The Trash and Downloads tiles as the shell worker last resolved them (see shell_tiles), and its generation.
    tiles_seen: u64,
    dl_dir: Option<String>,
    dl_icon: Option<Rc<Pixmap>>,
    trash_icon: Option<Rc<Pixmap>>,
}

impl Dock {
    fn b(&self) -> f64 {
        self.cfg.icon_size.min(self.fit_b)
    }
    /// Distance from the plate to the bottom of the screen (Settings: Distance from the screen edge). The window,
    /// the AppBar strip and everything drawn on the plate are placed from it, so they all move together.
    fn bottom_gap(&self) -> f64 {
        self.cfg.dock_gap
    }
    fn gap(&self) -> f64 {
        (self.b() * 0.14).round()
    }
    fn plate_h(&self) -> f64 {
        self.b() + PAD * 2.0
    }
    /// Maximum visible plate width in DIPs before horizontal scrolling engages.
    fn max_plate_w(&self) -> f64 {
        (self.screen_w * 0.72).clamp(360.0, (self.screen_w - 64.0).max(360.0))
    }
    /// Horizontal DIP bounds of the interactive/visible icon viewport.
    fn visible_x_bounds(&self) -> (f64, f64) {
        if self.scroll_max > 0.5 {
            (self.plate_left + 6.0, self.plate_left + self.plate_w - 6.0)
        } else {
            (0.0, self.win_w)
        }
    }
    fn win_x(&self) -> f64 {
        self.display.rect.left as f64 / self.dpi + (self.screen_w - self.win_w) / 2.0
    }
    fn win_y(&self) -> f64 {
        self.reserved.unwrap_or(self.display.rect).bottom as f64 / self.dpi - self.win_h
    }
    fn icon_px(&self) -> u32 {
        ((self.cfg.icon_size * self.cfg.magnify * self.dpi).ceil() as u32).clamp(32, 144)
    }

    pub fn new(hwnd: HWND, cfg: Config, display: Display) -> Dock {
        if display.primary { PRIMARY_HWND.set(hwnd.0 as isize); }
        let (screen_w, screen_h, dpi) = display.dimensions();
        let now = Instant::now();
        Dock {
            hwnd, cfg, display, config_dirty: false, shell: Shell::default(), dpi, screen_w, screen_h, fit_b: f64::MAX,
            win_w: 1.0, win_h: 1.0, items: Vec::new(), icons: HashMap::new(), surface: None, drawn: Vec::new(), frost: None, glass: None, system_dark: crate::sysctl::system_dark(), wall_settle: 0, wall_sig: (0, 0), backdrop: crate::backdrop::Backdrop::new(hwnd, display.primary), backdrop_gen: 0, bd_due: (false, false), bd_last: 0.0, bd_timer: false, behind: None, refl_scratch: None, clip_mask_cache: None, glass_layer: None, over: None, wall_strip: None,
            glass_timer: false,
            label: None, label_alpha: 0.0, menu_up: false, drag_files: false, label_at: (0.0, 0.0, 0.0, 0.0), hovered: None, plate_left: 0.0,
            plate_w: 0.0, seps: Vec::new(), running_now: HashMap::new(), clock: now, last_t: 0.0, awake: false, hidden: false,
            sig: String::new(), refreshes: 0, appbar: false, reserved: None,
            hide: 0.0, maximized_covered: false, peek_until: now, last_near: now,
            pressed: None, press_pt: (0.0, 0.0), dragging: false, drag_out: false, drag_x: 0.0,
            scroll_x: 0.0, scroll_target: 0.0, scroll_max: 0.0, scroll_drag: false, scroll_drag_moved: false, scroll_drag_origin: 0.0,
            last_app: unsafe { GetForegroundWindow() },
            seen: None, toasts: Vec::new(), toast_job: None, look_pending: false, preview_hover: None, preview_leave: None, preview_timer: false, snow: crate::dock_snow::Pile::new(), batt_drawn: (u64::MAX, 0), power_icon_px: 0, tiles_seen: 0, dl_dir: None, dl_icon: None, trash_icon: None,
        }
    }

    pub fn start(&mut self) {
        self.load_frost();
        if self.cfg.badges {
            self.seen = Some(badges::Seen::load());
        }
        self.refresh(true);
        unsafe {
            SetTimer(self.hwnd, TIMER_REFRESH, 700, None);
            SetTimer(self.hwnd, TIMER_WALLPAPER, 5_000, None);
            SetTimer(self.hwnd, TIMER_SLIDESHOW, 60_000, None);
            if self.cfg.auto_hide || self.cfg.auto_hide_when_maximized {
                SetTimer(self.hwnd, TIMER_EDGE, 60, None);
            }
            if self.cfg.badges {
                SetTimer(self.hwnd, TIMER_TOASTS, 3000, None);
            }
            let m = RegisterWindowMessageW(w!("SHELLHOOK"));
            SHELLHOOK.set(m);
            let _ = RegisterShellHookWindow(self.hwnd);
        }
        self.wake();
        self.frame();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        if self.should_reserve() {
            self.reserve();
        }
    }

    pub fn shutdown(&mut self) {
        crate::preview::hide_for(self.hwnd.0 as isize);
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_PREVIEW);
            let _ = KillTimer(self.hwnd, TIMER_GLASS_COLD);
        }
        self.unreserve();
        unsafe {
            let _ = DeregisterShellHookWindow(self.hwnd);
        }
    }

    pub fn wake(&mut self) {
        if !self.awake {
            self.awake = true;
            self.last_t = self.clock.elapsed().as_secs_f64();
        }
    }

    // -------------------------------------------------------------- AppBar

    fn appbar_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: CB_APPBAR,
            uEdge: ABE_BOTTOM,
            ..Default::default()
        }
    }

    /// Reserve the strip at the bottom so maximized windows stop above the dock.
    fn reserve(&mut self) {
        let t = ((self.plate_h() + self.bottom_gap() * 2.0) * self.dpi).round() as i32;
        let mut d = self.appbar_data();
        unsafe {
            if !self.appbar {
                if crate::taskbar::appbar_message(ABM_NEW, &mut d) == 0 {
                    return;
                }
                self.appbar = true;
            }
            d.rc = self.display.bottom_strip(t);
            crate::taskbar::appbar_message(ABM_QUERYPOS, &mut d);
            d.rc.top = d.rc.bottom - t;
            let requested = d.rc;
            if self.reserved != Some(requested) && crate::taskbar::appbar_message(ABM_SETPOS, &mut d) != 0 {
                self.reserved = Some(d.rc);
                self.wake();
            }
        }
    }

    /// Explorer owns AppBar registrations; a new shell starts with an empty list.
    pub fn shell_restarted(&mut self) {
        self.appbar = false;
        self.reserved = None;
        if self.should_reserve() {
            self.reserve();
        }
    }

    pub fn ensure_reservation(&mut self) {
        if self.reserved.is_none() && self.should_reserve() {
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
            self.reserved = None;
        }
    }

    // -------------------------------------------------------------- auto-hide

    pub fn auto_hide(&self) -> bool {
        self.cfg.auto_hide
    }

    pub fn effective_auto_hide(&self) -> bool {
        self.cfg.auto_hide || (self.cfg.auto_hide_when_maximized && self.maximized_covered)
    }

    pub fn should_reserve(&self) -> bool {
        !self.cfg.auto_hide && !self.cfg.auto_hide_when_maximized
    }

    pub fn set_maximized_covered(&mut self, covered: bool) {
        if covered == self.maximized_covered {
            return;
        }
        self.maximized_covered = covered;
        if self.cfg.auto_hide_when_maximized && !self.cfg.auto_hide {
            if !covered {
                self.last_near = Instant::now();
            }
            self.wake();
        }
    }

    /// Change a setting owned by another part of the app (the menu bar) through the dock's config, so the
    /// dock's next save doesn't write the old value back.
    pub fn update_config(&mut self, f: impl FnOnce(&mut Config)) -> &Config {
        f(&mut self.cfg);
        self.persist();
        &self.cfg
    }

    fn persist(&mut self) {
        self.cfg.save();
        self.config_dirty = true;
    }

    pub fn mirror_config(&mut self, cfg: &Config, relayout: bool) {
        let old = std::mem::replace(&mut self.cfg, cfg.clone());
        self.settings_changed(&old, relayout);
        if old.pinned != cfg.pinned || old.recent != cfg.recent || old.icon_overrides != cfg.icon_overrides {
            self.refresh(false);
            for i in 0..self.items.len() {
                let key = &self.items[i].key;
                if old.icon_overrides.get(key) != cfg.icon_overrides.get(key) { self.reload_icon(i); }
            }
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// The Settings panel changed the config (already saved): redo what depends on what changed. `relayout`
    /// is false while a size slider is still being dragged (icons are cut again once it is let go).
    pub fn settings_changed(&mut self, old: &Config, relayout: bool) {
        if old.live_glass != self.cfg.live_glass || old.dock_glass_plate != self.cfg.dock_glass_plate {
            // off: stop every capture and release glass buffers; on: the next frame rebuilds them
            if let Some(b) = self.backdrop.as_mut() {
                b.clear();
            }
            self.behind = None;
            self.wall_strip = None;
            self.glass_layer = None;
            self.backdrop_gen += 1;
            self.drawn.clear();
            self.wake();
        }
        if (&old.dock_tint, &old.dock_tint_color, old.dock_tint_strength, old.dock_icon_shadow, old.dock_shadow_depth, old.dock_icon_reflection, old.dock_reflection_opacity)
            != (&self.cfg.dock_tint, &self.cfg.dock_tint_color, self.cfg.dock_tint_strength, self.cfg.dock_icon_shadow, self.cfg.dock_shadow_depth, self.cfg.dock_icon_reflection, self.cfg.dock_reflection_opacity)
        {
            self.drawn.clear();
            self.wake();
        }
        if old.auto_hide != self.cfg.auto_hide || old.auto_hide_when_maximized != self.cfg.auto_hide_when_maximized {
            let on = self.cfg.auto_hide;
            self.apply_auto_hide(on);
        }
        if old.interface_font != self.cfg.interface_font || old.language != self.cfg.language {
            self.label = None;
            for item in &mut self.items { item.badge_text = None; }
        }
        if old.badges != self.cfg.badges {
            unsafe {
                if self.cfg.badges {
                    self.seen = Some(badges::Seen::load());
                    SetTimer(self.hwnd, TIMER_TOASTS, 3000, None);
                } else {
                    let _ = KillTimer(self.hwnd, TIMER_TOASTS);
                    self.seen = None;
                    for it in &mut self.items {
                        it.badge = 0;
                        it.badge_text = None;
                    }
                }
            }
            self.update_badges();
        }
        if old.show_recents != self.cfg.show_recents || old.downloads_stack != self.cfg.downloads_stack || old.dock_batteries != self.cfg.dock_batteries || old.dock_power != self.cfg.dock_power {
            self.refresh(false);
        }
        // the gap moves the window and the AppBar strip, so it is laid out again like a size change
        let look = old.icon_size != self.cfg.icon_size || old.magnify != self.cfg.magnify || old.icon_tiles != self.cfg.icon_tiles || old.dock_gap != self.cfg.dock_gap;
        if relayout && (look || self.look_pending) {
            self.look_pending = false;
            self.apply_display();
        } else if look {
            self.look_pending = true;
        }
        self.drawn.clear();
        self.wake();
    }

    pub fn set_auto_hide(&mut self, on: bool) {
        self.cfg.auto_hide = on;
        self.persist();
        self.apply_auto_hide(on);
    }

    fn apply_auto_hide(&mut self, _on: bool) {
        unsafe {
            if self.should_reserve() {
                self.reserve();
            } else {
                self.unreserve();
            }
            if self.cfg.auto_hide || self.cfg.auto_hide_when_maximized {
                SetTimer(self.hwnd, TIMER_EDGE, 60, None);
            } else {
                let _ = KillTimer(self.hwnd, TIMER_EDGE);
            }
        }
        self.wake();
    }

    /// The pointer is on the bottom edge of this screen (where the hidden dock waits).
    fn at_bottom_edge(&self) -> bool {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        self.display.at_bottom(p)
    }

    /// Show the dock for a moment even when hidden: a genie aiming at it, an app asking for attention.
    pub fn peek(&mut self, seconds: f64) {
        if !self.effective_auto_hide() {
            return;
        }
        let until = Instant::now() + Duration::from_secs_f64(seconds);
        if until > self.peek_until {
            self.peek_until = until;
        }
        self.wake();
    }

    fn slide(&self) -> f64 {
        self.hide * (self.plate_h() + self.bottom_gap() + 3.0)
    }

    // -------------------------------------------------------------- display changes

    pub fn apply_display(&mut self) {
        self.drawn.clear();
        (self.screen_w, self.screen_h, self.dpi) = self.display.dimensions();
        self.fit_b = f64::MAX;
        self.fit_icons();
        if self.should_reserve() {
            self.reserve();
        }
        self.fit_window();
        self.load_frost();
        // icons were cut for the old scale
        self.icons.clear();
        let px = self.icon_px();
        for i in 0..self.items.len() {
            let it = &self.items[i];
            // Trash and Downloads keep their old icons until the shell worker sends ones at the new size
            let icon = if it.trash || it.stack {
                it.icon.clone()
            } else if it.batteries {
                let (devs, gen) = crate::wireless::devices();
                self.batt_drawn = (gen, px);
                crate::wireless::card(px, &devs).map(Rc::new)
            } else if it.power {
                self.power_icon_px = px;
                power_icon(px).map(Rc::new)
            } else {
                it.launch.clone().and_then(|src| self.app_icon(&it.key, &src, it.exe.clone().as_deref()))
            };
            self.items[i].icon = icon;
            self.items[i].badge_text = None;
        }
        self.label = None;
        self.wake();
    }

    /// Read the desktop again, cheaply, and rebuild the glass only if it changed.
    fn reload_frost_if_changed(&mut self) -> bool {
        // Checked every 5 s. Rendering the desktop to compare costs ~40 ms per dock, so do it only when the
        // wallpaper's fingerprint moved, and every 12th check anyway (1 min) for a live wallpaper app drawing on
        // the desktop, which changes no fingerprint (#13: the glass kept an old picture for minutes).
        let sig = gfx::wallpaper_sig();
        if sig == self.wall_sig.0 && self.wall_sig.1 < 12 {
            self.wall_sig.1 += 1;
            return false;
        }
        // just moved: look once more next time too, in case this render caught the new picture mid fade
        self.wall_sig = (sig, if sig == self.wall_sig.0 { 0 } else { 12 });
        let fh = (240.0 * self.screen_h / self.screen_w).round().max(1.0) as u32;
        let now = gfx::wallpaper_on(Some(self.display.rect), 240, fh);
        let changed = now.as_ref().map(|p| p.data()) != self.frost.as_ref().map(|p| p.data());
        if changed {
            self.load_frost();
        }
        changed
    }

    fn load_frost(&mut self) {
        // 240 px wide: light enough blur that the wallpaper still reads through the glass, as on macOS
        let fh = (240.0 * self.screen_h / self.screen_w).round().max(1.0) as u32;
        self.frost = gfx::wallpaper_on(Some(self.display.rect), 240, fh);
        let gw = (self.screen_w * self.dpi / 4.0).round().clamp(160.0, 960.0) as u32;
        let gh = (self.screen_h * self.dpi / 4.0).round().clamp(90.0, 540.0) as u32;
        self.glass = gfx::wallpaper_on(Some(self.display.rect), gw, gh).map(|mut p| {
            gfx::blur(&mut p, 1.0);
            p
        });
        self.drawn.clear();
        self.wake();
    }

    pub fn set_fullscreen_hidden(&mut self, on: bool) {
        if self.hidden == on { return; }
        self.hidden = on;
        self.drawn.clear();
        unsafe {
            let _ = ShowWindow(self.hwnd, if on { SW_HIDE } else { SW_SHOWNOACTIVATE });
            // game mode: poll slowly until the fullscreen app goes away
            SetTimer(self.hwnd, TIMER_REFRESH, if on { 3000 } else { 700 }, None);
        }
        if on {
            crate::preview::hide();
            self.preview_leave = None;
            self.preview_timer = false;
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_PREVIEW);
            }
            self.awake = false;
            self.surface = None; // its pixels are big; it comes back on the next frame
            self.behind = None;
            self.glass_layer = None;
            self.over = None;
            self.wall_strip = None;
            self.frost = None;
            self.glass = None;
            gfx::trim_working_set();
        } else {
            self.wake();
        }
    }

    // -------------------------------------------------------------- items

    /// The shell icon for an item, put on a squircle tile when tiles are on (fetched big, tiled at draw size).
    fn app_icon(&self, key: &str, spec: &str, exe: Option<&str>) -> Option<Rc<Pixmap>> {
        // A display change reloads every icon of every dock on the UI thread, and a slow shell lookup or PNG
        // decode there made the dock stop answering (hang.log, 4 Dec 2026). Same inputs, same pixels: reuse them.
        thread_local! {
            static DONE: std::cell::RefCell<HashMap<(String, Option<String>, Option<String>, u32, bool), Rc<Pixmap>>> =
                std::cell::RefCell::new(HashMap::new());
        }
        let over = self.cfg.icon_overrides.get(key).and_then(|v| v.as_str()).map(String::from);
        let ck = (spec.to_lowercase(), exe.map(str::to_lowercase), over, self.icon_px(), self.cfg.icon_tiles);
        if let Some(pm) = DONE.with(|d| d.borrow().get(&ck).cloned()) {
            return Some(pm);
        }
        let pm = self.app_icon_uncached(key, spec, exe)?;
        DONE.with(|d| {
            let mut d = d.borrow_mut();
            if d.len() >= 96 {
                d.clear();
            }
            d.insert(ck, pm.clone());
        });
        Some(pm)
    }

    fn app_icon_uncached(&self, key: &str, spec: &str, exe: Option<&str>) -> Option<Rc<Pixmap>> {
        let px = self.icon_px();
        if spec == APPS_ITEM && !self.cfg.icon_overrides.contains_key(key) {
            return apps_icon().and_then(|raw| tile::make(&raw, px)).map(Rc::new);
        }
        // a picked icon is drawn as it is (already shaped, e.g. a macOS-style PNG), only trimmed and fitted
        if let Some(path) = self.cfg.icon_overrides.get(key).and_then(|v| v.as_str()) {
            let lower = path.to_lowercase();
            let raw = if lower.ends_with(".exe") || lower.ends_with(".dll") || lower.ends_with(".lnk") {
                shell::icon(path, 256)
            } else {
                gfx::image_file(path, 256)
            };
            if let Some(t) = raw.and_then(|r| tile::fit(&r, px)) {
                return Some(Rc::new(t));
            }
        }
        let ask = if self.cfg.icon_tiles { 256 } else { px };
        let raw = shell::icon(spec, ask)
            .or_else(|| exe.and_then(|e| shell::icon(e, ask)))
            .or_else(|| shell::link_target(spec).and_then(|t| shell::icon(&t, ask)))?;
        if self.cfg.icon_tiles {
            if let Some(t) = tile::make(&raw, px) {
                return Some(Rc::new(t));
            }
        }
        shell::has_visible_pixels(&raw).then(|| Rc::new(raw))
    }

    fn pinned_item(&mut self, spec: &str) -> Item {
        let key = format!("pin:{}", spec.to_lowercase());
        let mut it = Item::new(key.clone(), String::new(), None, 1.0);
        it.launch = Some(spec.to_string());
        if spec == APPS_ITEM {
            it.name = "Apps".to_string();
            it.icon = self.app_icon(&key, spec, None);
            return it;
        }
        const APPS: &str = "shell:AppsFolder\\";
        if spec.len() > APPS.len() && spec.is_char_boundary(APPS.len()) && eq_ic(&spec[..APPS.len()], APPS) {
            let aumid = spec[APPS.len()..].to_string();
            if let Some(t) = shell::link_target(spec).filter(|t| t.to_lowercase().ends_with(".exe")) {
                it.exe = Some(t);
            }
            if eq_ic(&aumid, "Microsoft.Windows.Explorer") {
                it.exe = Some(format!("{}\\explorer.exe", std::env::var("WINDIR").unwrap_or("C:\\Windows".into())));
            }
            it.aumid = Some(aumid);
        } else if spec.to_lowercase().ends_with(".lnk") {
            it.aumid = shell::item_aumid(spec);
            it.exe = shell::link_target(spec);
            let (shortcut_aumid, profile) = shell::shortcut_identity(spec);
            it.aumid = shortcut_aumid.or(it.aumid);
            it.profile_directory = profile;
        } else {
            it.exe = Some(spec.to_string());
        }
        let (name, icon) = self.icons.get(&key).filter(|(_, ic)| ic.is_some()).cloned().unwrap_or_else(|| {
            let mut name = shell::display_name(spec)
                .unwrap_or_else(|| shell::friendly_name(it.exe.as_deref(), it.aumid.as_deref(), spec));
            if it.exe.is_some() && name.to_lowercase().ends_with(".exe") {
                name = shell::friendly_name(it.exe.as_deref(), None, &name);
            }
            let icon = self.app_icon(&key, spec, it.exe.as_deref());
            (name, icon)
        });
        if icon.is_some() {
            self.icons.insert(key, (name.clone(), icon.clone()));
        }
        it.name = name;
        it.icon = icon;
        it
    }

    fn running_item(&mut self, key: String, w: &AppWindow) -> Item {
        let launch = shell::best_launch_spec(w.aumid.as_deref(), w.exe.as_deref());
        let src = launch.clone().unwrap_or_default();
        let (name, icon) = self.icons.get(&key).filter(|(_, ic)| ic.is_some()).cloned().unwrap_or_else(|| {
            let name = shell::friendly_name(w.exe.as_deref(), w.aumid.as_deref(), &w.title);
            let icon = self.app_icon(&key, &src, w.exe.as_deref());
            (name, icon)
        });
        if icon.is_some() {
            self.icons.insert(key.clone(), (name.clone(), icon.clone()));
        }
        let mut it = Item::new(key, name, icon, 0.0);
        it.aumid = w.aumid.clone();
        it.exe = w.exe.clone();
        it.launch = launch;
        it
    }

    fn refresh(&mut self, initial: bool) {
        self.drawn.clear();
        let wins = self.shell.app_windows();
        let old_order: Vec<String> = self.items.iter().map(|i| i.key.clone()).collect();
        let mut old: HashMap<String, Item> = self.items.drain(..).map(|i| (i.key.clone(), i)).collect();

        let mut next: Vec<Item> = Vec::new();
        for spec in self.cfg.pinned.clone() {
            let key = format!("pin:{}", spec.to_lowercase());
            if next.iter().any(|i| i.key == key) {
                continue;
            }
            let mut it = old.remove(&key).unwrap_or_else(|| self.pinned_item(&spec));
            it.wins.clear();
            next.push(it);
        }
        let pinned_n = next.len();

        // recent apps: an unpinned app that was running and is gone joins the front of the list
        let mut cur: HashMap<String, serde_json::Value> = HashMap::new();
        for w in &wins {
            if best_pinned_match(&next, w).is_some() {
                continue;
            }
            let key = format!("run:{}", running_identity(w));
            if cur.contains_key(&key) {
                continue;
            }
            let rec = self.running_now.remove(&key).unwrap_or_else(|| {
                let launch = shell::best_launch_spec(w.aumid.as_deref(), w.exe.as_deref());
                serde_json::json!({
                    "Key": key, "Launch": launch, "Exe": w.exe, "Aumid": w.aumid,
                    "Name": shell::friendly_name(w.exe.as_deref(), w.aumid.as_deref(), &w.title),
                })
            });
            cur.insert(key, rec);
        }
        let quit: Vec<serde_json::Value> = self.running_now.drain().map(|(_, r)| r).filter(|r| r["Launch"].is_string()).collect();
        self.running_now = cur;
        if self.display.primary {
            let pinned_l: Vec<String> = self.cfg.pinned.iter().map(|p| p.to_lowercase()).collect();
            let before = self.cfg.recent.clone();
            for r in quit {
                self.cfg.recent.retain(|x| x["Key"] != r["Key"]);
                self.cfg.recent.insert(0, r);
            }
            self.cfg.recent.retain(|x| !x["Launch"].as_str().is_some_and(|l| pinned_l.contains(&l.to_lowercase())));
            self.cfg.recent.truncate(3);
            if self.cfg.recent != before {
                self.persist();
            }
        }
        if self.cfg.show_recents {
            for r in self.cfg.recent.clone() {
                let Some(key) = r["Key"].as_str().map(String::from) else { continue };
                if next.iter().any(|i| i.key == key) {
                    continue;
                }
                let mut it = old.remove(&key).unwrap_or_else(|| self.recent_item(&r));
                it.wins.clear();
                next.push(it);
            }
        }

        for w in wins {
            if let Some(owner) = best_pinned_match(&next, &w) {
                if next[owner].icon.is_none() {
                    if let Some(exe) = w.exe.clone() {
                        next[owner].exe = Some(exe.clone());
                        let spec = next[owner].launch.clone().unwrap_or_else(|| exe.clone());
                        if let Some(ic) = self.app_icon(&next[owner].key, &spec, Some(&exe)) {
                            self.icons.insert(next[owner].key.clone(), (next[owner].name.clone(), Some(ic.clone())));
                            next[owner].icon = Some(ic);
                        }
                    }
                }
                next[owner].wins.push(w);
                continue;
            }
            let key = format!("run:{}", running_identity(&w));
            if let Some(existing) = next.iter_mut().find(|i| i.key == key) {
                existing.wins.push(w);
                continue;
            }
            let mut it = old.remove(&key).unwrap_or_else(|| self.running_item(key, &w));
            it.wins.clear();
            it.wins.push(w);
            next.push(it);
        }
        // running apps keep the order they first appeared in instead of reshuffling by focus
        let pos = |k: &str| old_order.iter().position(|o| o == k).unwrap_or(usize::MAX);
        next[pinned_n..].sort_by_key(|i| pos(&i.key));

        // Trash (empty ↔ full) and the Downloads folder come from a worker, re-read every ~30 s
        let configured = if self.cfg.downloads_stack { self.cfg.extra_str("DownloadsFolder") } else { None };
        let fresh = shell_tiles(configured, self.icon_px(), Duration::from_secs(28), self.tiles_seen, initial);
        let tiles_new = fresh.is_some();
        if let Some(t) = fresh {
            self.tiles_seen = t.gen;
            self.dl_dir = t.downloads;
            self.dl_icon = t.downloads_icon.map(Rc::new);
            self.trash_icon = t.trash_icon.map(Rc::new);
            self.wake();
        }
        let mut trash = old.remove("trash").unwrap_or_else(|| {
            let mut t = Item::new("trash".into(), "Recycle Bin".into(), self.trash_icon.clone(), 1.0);
            t.trash = true;
            t.launch = Some(TRASH.into());
            t
        });
        if tiles_new && self.trash_icon.is_some() {
            trash.icon = self.trash_icon.clone();
        }
        self.refreshes += 1;
        // wireless batteries: a tile before Downloads while a device is there to show
        crate::wireless::want(self.cfg.dock_batteries);
        if self.cfg.dock_batteries {
            let (devs, gen) = crate::wireless::devices();
            if !devs.is_empty() {
                let px = self.icon_px();
                let mut b = old.remove("batteries").unwrap_or_else(|| {
                    let mut b = Item::new("batteries".into(), String::new(), None, 1.0);
                    b.batteries = true;
                    b
                });
                if b.icon.is_none() || self.batt_drawn != (gen, px) {
                    b.wide = crate::wireless::card_wide(&devs);
                    b.icon = crate::wireless::card(px, &devs).map(Rc::new);
                    b.name = crate::wireless::label(&devs);
                    self.batt_drawn = (gen, px);
                    self.wake();
                }
                next.push(b);
            }
        }
        if self.cfg.downloads_stack {
            if let Some(dir) = self.dl_dir.clone() {
                let mut d = old.remove("downloads").unwrap_or_else(|| {
                    let mut d = Item::new("downloads".into(), "Downloads".into(), self.dl_icon.clone(), 1.0);
                    d.stack = true;
                    d
                });
                if tiles_new && self.dl_icon.is_some() {
                    d.icon = self.dl_icon.clone();
                }
                d.launch = Some(dir);
                next.push(d);
            }
        }
        if self.cfg.dock_power {
            let px = self.icon_px();
            let mut p = old.remove("power").unwrap_or_else(|| {
                let mut p = Item::new("power".into(), "Power".into(), None, 1.0);
                p.power = true;
                p
            });
            if p.icon.is_none() || self.power_icon_px != px {
                p.icon = power_icon(px).map(Rc::new);
                self.power_icon_px = px;
            }
            next.push(p);
        }
        // dividers: after the pinned apps (before recent / running ones) and before Downloads + Trash
        let tail = next.len();
        next.push(trash);
        for it in &mut next {
            it.sep_before = false;
        }
        if pinned_n > 0 && pinned_n < tail {
            next[pinned_n].sep_before = true;
        }
        let first_tail = next[..tail].iter().position(|i| i.batteries || i.stack || i.power).unwrap_or(tail);
        next[first_tail].sep_before = true;

        for it in &mut next {
            it.leaving = false;
            if initial {
                it.presence = 1.0;
            }
            if it.launching && (it.wins.len() > it.wins_at_launch || it.launch_started.elapsed().as_secs_f64() > 10.0) {
                it.launching = false;
            }
        }
        // items that vanished shrink away in place before they are dropped
        for (i, key) in old_order.iter().enumerate() {
            if let Some(mut gone) = old.remove(key) {
                gone.leaving = true;
                gone.wins.clear();
                let at = i.min(next.len() - 1);
                next.insert(at, gone);
            }
        }
        self.items = next;

        let sig: String = self.items.iter().map(|i| {
            format!("{}{}{}{}|", i.key, if i.running() { "*" } else { "" }, if i.leaving { "-" } else { "" }, if i.launching { "^" } else { "" })
        }).collect();
        if sig != self.sig {
            self.sig = sig;
            self.fit_icons();
            self.fit_window();
            self.wake();
        }
        // Evict stale icon pixmaps for apps no longer on the dock to keep memory bounded
        if self.icons.len() > self.items.len() + 8 {
            let live: std::collections::HashSet<&str> = self.items.iter().map(|i| i.key.as_str()).collect();
            self.icons.retain(|k, _| live.contains(k.as_str()));
            self.icons.shrink_to_fit();
        }
        self.update_badges();
        if self.items.iter().any(|i| i.launching) {
            self.wake();
        }
    }

    /// Keep icons at their configured size; overflowing icons scroll inside the capped plate.
    fn fit_icons(&mut self) {
        let next = f64::MAX;
        if next != self.fit_b {
            self.fit_b = next;
            if self.should_reserve() {
                self.reserve(); // the plate got shorter or taller
            }
            for it in &mut self.items {
                it.badge_text = None;
            }
        }
    }

    /// The window only needs to be as wide as the capped dock plate plus room for magnification/labels.
    fn fit_window(&mut self) {
        let (b, gap) = (self.b(), self.gap());
        let raw_w = self.items.iter().map(|i| i.wide).sum::<f64>() * (b * self.cfg.magnify + gap) + PAD_X * 2.0 + 2.0 * gap + 320.0;
        let capped_w = self.max_plate_w() + 200.0;
        self.win_w = self.screen_w.min(raw_w.min(capped_w));
        self.win_h = self.bottom_gap() + self.plate_h() + b * (self.cfg.magnify - 1.0) + 64.0;
    }

    // -------------------------------------------------------------- badges

    /// Read the Action Center off the UI thread; the result is picked up on a later refresh.
    fn poll_toasts(&mut self) {
        if let Some(job) = &self.toast_job {
            let done = job.lock().ok().and_then(|mut g| g.take());
            match done {
                Some(list) => {
                    self.toasts = list;
                    self.toast_job = None;
                    self.update_badges();
                }
                None => return, // still reading
            }
        }
        if self.hidden {
            return;
        }
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        if std::thread::Builder::new()
            .name("toasts".into())
            .spawn(move || {
                let list = badges::toasts();
                if let Ok(mut g) = out.lock() {
                    *g = Some(list);
                }
            })
            .is_ok()
        {
            self.toast_job = Some(slot);
        }
    }

    /// Badge = the larger of a "(N)" window title and Action Center toasts since the app was last in front.
    fn update_badges(&mut self) {
        let Some(seen) = self.seen.as_mut() else { return };
        let fg = unsafe { GetForegroundWindow() };
        let mut changed = false;
        for it in &mut self.items {
            if it.trash || it.stack || it.batteries || it.power {
                continue;
            }
            let mut n = it.wins.iter().map(|w| badges::from_title(&w.title)).max().unwrap_or(0);
            if let Some(a) = &it.aumid {
                // the app is in front: whatever it showed has been seen
                let front = it.wins.iter().any(|w| w.hwnd == fg);
                let at = seen.at(a);
                let mut fresh = self.toasts.iter().filter(|t| t.1 > at && eq_ic(&t.0, a)).count() as u32;
                if front && fresh > 0 {
                    seen.mark(a);
                    fresh = 0;
                }
                n = n.max(fresh);
            }
            if n != it.badge {
                it.badge = n;
                changed = true;
            }
        }
        if changed {
            self.wake();
        }
    }

    // -------------------------------------------------------------- attention

    fn wants_attention(&mut self, h: HWND) {
        if h.0.is_null() || h == unsafe { GetForegroundWindow() } {
            return;
        }
        let Some(it) = self.items.iter_mut().find(|i| !i.leaving && i.wins.iter().any(|w| w.hwnd == h)) else { return };
        // FlashWindowEx with a timer flashes the button about once a second until the app is opened: bounce a
        // few times for that request, not again after every flash
        let same = it.attention_last.is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        it.attention_last = Some(Instant::now());
        if it.attention || same {
            return;
        }
        it.attention = true;
        it.attention_started = Instant::now();
        self.peek(ATTENTION_CYCLE * 5.0);
        self.wake();
    }

    // -------------------------------------------------------------- input

    fn cursor(&self) -> (f64, f64) {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        (p.x as f64 / self.dpi - self.win_x(), p.y as f64 / self.dpi - self.win_y())
    }

    fn item_at(&self, x: f64) -> Option<usize> {
        let (vl, vr) = self.visible_x_bounds();
        if x < vl || x > vr {
            return None;
        }
        let g = self.gap() / 2.0;
        self.items.iter().position(|i| {
            !i.leaving
                && x >= (i.x - g).max(vl)
                && x < (i.x + i.size * i.wide + g).min(vr)
        })
    }

    fn index_of(&self, key: &str) -> Option<usize> {
        self.items.iter().position(|i| i.key == key)
    }

    fn on_wheel(&mut self, delta: i32) {
        if self.scroll_max <= 0.5 || delta == 0 {
            return;
        }
        crate::fan::hide();
        crate::preview::hide();
        self.preview_leave = None;
        self.preview_timer = false;
        unsafe { let _ = KillTimer(self.hwnd, TIMER_PREVIEW); }
        let step = (self.b() + self.gap()) * 1.6;
        self.scroll_target = (self.scroll_target + (delta as f64 / 120.0) * step).clamp(0.0, self.scroll_max);
        self.last_near = Instant::now();
        self.wake();
    }

    fn on_capture_lost(&mut self) {
        self.scroll_drag = false;
        self.scroll_drag_moved = false;
        self.pressed = None;
        self.dragging = false;
        self.drag_out = false;
        self.wake();
    }

    fn on_down(&mut self) {
        crate::fan::hide();
        crate::preview::hide();
        self.preview_leave = None;
        self.preview_timer = false;
        unsafe { let _ = KillTimer(self.hwnd, TIMER_PREVIEW); }
        let p = self.cursor();
        self.press_pt = p;
        self.dragging = false;
        self.drag_out = false;
        self.scroll_drag = false;
        self.scroll_drag_moved = false;
        self.scroll_drag_origin = self.scroll_target;

        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
        let in_plate = p.0 >= self.plate_left
            && p.0 <= self.plate_left + self.plate_w
            && p.1 >= self.win_h - self.bottom_gap() - self.plate_h() - 6.0
            && p.1 <= self.win_h + 2.0;
        let on_left_arrow = self.scroll_max > 0.5 && self.scroll_x > 1.0 && p.0 >= self.plate_left && p.0 < self.plate_left + 22.0;
        let on_right_arrow = self.scroll_max > 0.5 && self.scroll_x < self.scroll_max - 1.0 && p.0 > self.plate_left + self.plate_w - 22.0 && p.0 <= self.plate_left + self.plate_w;

        if self.scroll_max > 0.5 && in_plate && (shift || on_left_arrow || on_right_arrow) {
            self.pressed = None;
            self.scroll_drag = true;
            unsafe { SetCapture(self.hwnd); }
            self.wake();
            return;
        }

        self.pressed = self.item_at(p.0).map(|i| self.items[i].key.clone());
        if self.pressed.is_none() && self.scroll_max > 0.5 && in_plate {
            self.scroll_drag = true;
        }
        if self.pressed.is_some() || self.scroll_drag {
            unsafe {
                SetCapture(self.hwnd);
            }
        }
        self.wake();
    }

    /// Called every frame while an item is pressed or the dock is being drag-scrolled.
    fn track_drag(&mut self) {
        let (mx, my) = self.cursor();
        if self.scroll_drag {
            let dx = mx - self.press_pt.0;
            if dx.abs() > 4.0 {
                self.scroll_drag_moved = true;
            }
            if self.scroll_drag_moved {
                self.scroll_target = (self.scroll_drag_origin - dx).clamp(0.0, self.scroll_max);
                self.scroll_x = self.scroll_target;
            }
            return;
        }
        let Some(key) = self.pressed.clone() else { return };
        let Some(from) = self.index_of(&key) else {
            self.pressed = None;
            return;
        };
        if !self.dragging {
            let (dx, dy) = ((mx - self.press_pt.0).abs(), (my - self.press_pt.1).abs());
            if !self.items[from].pinned() && self.scroll_max > 0.5 && dx > 6.0 && dx >= dy {
                // Dragging horizontally on any non-pinned icon pans the scrollable dock
                self.pressed = None;
                self.scroll_drag = true;
                self.scroll_drag_moved = true;
                self.scroll_drag_origin = self.scroll_target;
                self.scroll_target = (self.scroll_drag_origin - (mx - self.press_pt.0)).clamp(0.0, self.scroll_max);
                self.scroll_x = self.scroll_target;
                return;
            }
            if self.items[from].pinned() && (dx > 8.0 || dy > 8.0) {
                self.dragging = true;
            } else {
                return;
            }
        }
        self.drag_x = mx;
        self.drag_out = my < self.win_h - self.bottom_gap() - self.plate_h() - 60.0;
        // Gently auto-scroll when dragging a pinned icon near the edges of an overflowing dock
        if self.scroll_max > 0.5 && !self.drag_out {
            if mx < self.plate_left + 32.0 {
                self.scroll_target = (self.scroll_target - 8.0).clamp(0.0, self.scroll_max);
            } else if mx > self.plate_left + self.plate_w - 32.0 {
                self.scroll_target = (self.scroll_target + 8.0).clamp(0.0, self.scroll_max);
            }
        }
        // reorder as the dragged icon passes a neighbour's centre
        for oi in 0..self.items.len() {
            let other = &self.items[oi];
            if oi == from || !other.pinned() || other.leaving {
                continue;
            }
            let c = other.x + other.size / 2.0;
            if (oi > from && self.drag_x > c) || (oi < from && self.drag_x < c) {
                let it = self.items.remove(from);
                self.items.insert(oi, it);
                break;
            }
        }
    }

    fn on_up(&mut self) -> Option<Act> {
        unsafe {
            let _ = ReleaseCapture();
        }
        if self.scroll_drag {
            let moved = self.scroll_drag_moved;
            self.scroll_drag = false;
            self.scroll_drag_moved = false;
            self.wake();
            if !moved && self.scroll_max > 0.5 {
                let (mx, _) = self.cursor();
                let page = (self.b() + self.gap()) * 3.0;
                if mx >= self.plate_left && mx < self.plate_left + 22.0 && self.scroll_x > 1.0 {
                    self.scroll_target = (self.scroll_target - page).clamp(0.0, self.scroll_max);
                } else if mx > self.plate_left + self.plate_w - 22.0 && mx <= self.plate_left + self.plate_w && self.scroll_x < self.scroll_max - 1.0 {
                    self.scroll_target = (self.scroll_target + page).clamp(0.0, self.scroll_max);
                }
            }
            return None;
        }
        let key = self.pressed.take()?;
        self.wake();
        let idx = self.index_of(&key)?;
        if self.dragging {
            self.dragging = false;
            if self.drag_out {
                self.unpin(idx);
            } else {
                self.cfg.pinned = self.items.iter().filter(|i| i.pinned() && !i.leaving).filter_map(|i| i.launch.clone()).collect();
                self.persist();
            }
            return None;
        }
        let (mx, my) = self.cursor();
        if my < 0.0 || my > self.win_h + 2.0 || self.item_at(mx) != Some(idx) {
            return None;
        }
        self.click(idx)
    }

    fn click(&mut self, i: usize) -> Option<Act> {
        self.wake();
        let it = &mut self.items[i];
        if it.trash {
            shell::launch(TRASH);
            return None;
        }
        if it.stack {
            self.downloads_menu(i);
            return None;
        }
        if it.batteries {
            self.batteries_menu(i);
            return None;
        }
        if it.power {
            self.power_menu(i);
            return None;
        }
        if it.launch.as_deref() == Some(APPS_ITEM) {
            return Some(Act::OpenLaunchpad);
        }
        let it = &mut self.items[i];
        if !it.running() {
            let l = it.launch.clone()?;
            shell::launch(&l);
            it.launching = true;
            it.launch_started = Instant::now();
            it.wins_at_launch = 0;
            return None;
        }
        // the app the user was in, even if the dock itself somehow got focus
        let mut fg = unsafe { GetForegroundWindow() };
        if shell::window_pid(fg) == std::process::id() {
            fg = self.last_app;
        }
        // a just-minimized last window can still be "foreground" while iconic: that one wants restoring
        if !unsafe { IsIconic(fg) }.as_bool() && it.wins.iter().any(|w| w.hwnd == fg) {
            return Some(Act::Minimize { fg, wins: it.wins.iter().map(|w| w.hwnd).collect() });
        }
        let minimized: Vec<HWND> = it.wins.iter().map(|w| w.hwnd).filter(|&h| unsafe { IsIconic(h) }.as_bool()).collect();
        let front = minimized.first().copied().unwrap_or(it.wins[0].hwnd);
        Some(Act::Restore { front, minimized })
    }

    /// Screen rect (DIPs) of the dock icon that owns a window, for the genie to aim at.
    pub fn icon_rect_for(&mut self, hwnd: HWND) -> (f64, f64, f64, f64) {
        self.peek(1.4); // a hidden dock slides up to catch the window
        let b = self.b();
        let plate_bottom = self.win_h - self.bottom_gap();
        let (wx, wy) = (self.win_x(), self.win_y());
        match self.items.iter().find(|i| !i.leaving && i.wins.iter().any(|w| w.hwnd == hwnd)) {
            Some(it) => (wx + it.x, wy + plate_bottom - PAD - it.size, it.size, it.size),
            None => (wx + self.win_w / 2.0 - b / 2.0, wy + plate_bottom - PAD - b, b, b),
        }
    }

    fn unpin(&mut self, i: usize) {
        let Some(l) = self.items[i].launch.clone() else { return };
        self.cfg.pinned.retain(|p| !eq_ic(p, &l));
        self.persist();
        self.items[i].leaving = true;
        self.refresh(false);
    }

    /// Keep an app (shell:AppsFolder\… or a path) in the dock, at the end of the pinned ones.
    pub fn pin(&mut self, spec: &str) {
        if self.cfg.pinned.iter().any(|p| eq_ic(p, spec)) {
            return;
        }
        self.cfg.pinned.push(spec.to_string());
        self.persist();
        self.refresh(true);
        self.wake();
    }

    fn keep(&mut self, i: usize) {
        let it = &self.items[i];
        let Some(l) = shell::best_launch_spec(it.aumid.as_deref(), it.exe.as_deref()).or_else(|| it.launch.clone()) else { return };
        self.cfg.pinned.push(l);
        self.persist();
        // it reappears as a pinned item right away, in the same spot of the running list's order
        self.items.remove(i);
        self.refresh(true);
    }

    fn context_menu(&mut self) -> Option<Act> {
        crate::fan::hide();
        crate::preview::hide();
        self.preview_leave = None;
        self.preview_timer = false;
        unsafe { let _ = KillTimer(self.hwnd, TIMER_PREVIEW); }
        let (mx, my) = self.cursor();
        let on_plate = my >= self.win_h - self.bottom_gap() - self.plate_h() - 4.0;
        let idx = self.item_at(mx).filter(|&i| self.items[i].size > 0.5 && (on_plate || my >= self.win_h - self.bottom_gap() - PAD - self.items[i].size - 4.0));
        let dpi = self.dpi;
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        enum Do {
            Hide,
            QuitDock,
            Settings,
            Beautify,
            Launchpad,
            OpenTrash,
            EmptyTrash,
            Activate(HWND),
            Launch,
            Unpin,
            Keep,
            Explorer,
            QuitApp,
            ChangeIcon,
            ResetIcon,
            HideStack,
            ForgetRecent,
            ToggleRecents,
            ToggleStack,
            ToggleBatteries,
            HideBatteries,
            TogglePower,
            HidePower,
            BtSettings,
            AddShortcut,
            ToggleDesktopIcons,
        }
        let mut entries: Vec<Entry> = Vec::new();
        let mut acts: Vec<Option<Do>> = Vec::new();
        let mut add = |e: Entry, d: Option<Do>| {
            entries.push(e);
            acts.push(d);
        };
        let anchor;
        match idx {
            None => {
                // the plate between icons (the divider on macOS): dock settings
                add(Entry::item(if self.cfg.auto_hide { "Turn Hiding Off" } else { "Turn Hiding On" }), Some(Do::Hide));
                add(Entry::Sep, None);
                add(Entry::item("Show Recent Apps").checked(self.cfg.show_recents), Some(Do::ToggleRecents));
                add(Entry::item("Show Downloads Stack").checked(self.cfg.downloads_stack), Some(Do::ToggleStack));
                add(Entry::item("Show Batteries").checked(self.cfg.dock_batteries), Some(Do::ToggleBatteries));
                add(Entry::item("Show Power Button").checked(self.cfg.dock_power), Some(Do::TogglePower));
                add(Entry::Sep, None);
                add(Entry::item("Hide Desktop Icons").checked(self.cfg.hide_desktop_icons), Some(Do::ToggleDesktopIcons));
                add(Entry::Sep, None);
                add(Entry::item("Add Shortcut…"), Some(Do::AddShortcut));
                add(Entry::item("Launchpad"), Some(Do::Launchpad));
                add(Entry::item("Beautify Dock…"), Some(Do::Beautify));
                add(Entry::item("Dock Settings…"), Some(Do::Settings));
                if !self.cfg.menu_bar {
                    add(Entry::Sep, None);
                    add(Entry::item("Quit MacDock"), Some(Do::QuitDock));
                }
                anchor = Anchor::Point(p.x, p.y);
            }
            Some(i) => {
                let it = &self.items[i];
                if it.stack {
                    add(Entry::item("Open Downloads"), Some(Do::Launch));
                    add(Entry::item("Remove from Dock"), Some(Do::HideStack));
                } else if it.batteries {
                    add(Entry::item("Bluetooth & devices…"), Some(Do::BtSettings));
                    add(Entry::item("Remove from Dock"), Some(Do::HideBatteries));
                } else if it.power {
                    add(Entry::item("Remove from Dock"), Some(Do::HidePower));
                } else if it.trash {
                    add(Entry::item("Open"), Some(Do::OpenTrash));
                    add(Entry::item("Empty Recycle Bin"), Some(Do::EmptyTrash));
                } else if it.launch.as_deref() == Some(APPS_ITEM) {
                    add(Entry::item("Open"), Some(Do::Launch));
                    add(Entry::Sep, None);
                    add(Entry::item("Add Shortcut…"), Some(Do::AddShortcut));
                    add(Entry::item("MacDock Settings…"), Some(Do::Settings));
                    if it.pinned() {
                        add(Entry::item("Remove from Dock"), Some(Do::Unpin));
                    }
                } else {
                    for w in it.wins.iter().take(12) {
                        let t: String = if w.title.chars().count() > 48 { w.title.chars().take(47).chain(Some('…')).collect() } else { w.title.clone() };
                        add(Entry::named(t), Some(Do::Activate(w.hwnd)));
                    }
                    if it.running() {
                        add(Entry::Sep, None);
                    }
                    if it.launch.is_some() {
                        add(Entry::item(if it.running() { "New Window" } else { "Open" }), Some(Do::Launch));
                    }
                    if !it.pinned() && !it.running() && self.cfg.recent.iter().any(|r| r["Key"] == it.key.as_str()) {
                        add(Entry::item("Remove from Recents"), Some(Do::ForgetRecent));
                    }
                    if it.pinned() {
                        add(Entry::item("Remove from Dock"), Some(Do::Unpin));
                    } else if it.launch.is_some() {
                        add(Entry::item("Keep in Dock"), Some(Do::Keep));
                    }
                    if it.exe.as_ref().is_some_and(|e| std::path::Path::new(e).exists()) {
                        add(Entry::item("Show in Explorer"), Some(Do::Explorer));
                    }
                    add(Entry::item("Change Icon…"), Some(Do::ChangeIcon));
                    if self.cfg.icon_overrides.contains_key(&it.key) {
                        add(Entry::item("Reset Icon"), Some(Do::ResetIcon));
                    }
                    add(Entry::Sep, None);
                    add(Entry::item("Add Shortcut…"), Some(Do::AddShortcut));
                    add(Entry::item("Dock Settings…"), Some(Do::Settings));
                    if it.running() {
                        add(Entry::Sep, None);
                        add(Entry::item("Quit"), Some(Do::QuitApp));
                    }
                }
                // centred above the icon, its bottom a little over the icon's top
                let slide = self.slide();
                let top = self.win_y() + self.win_h - self.bottom_gap() - PAD - it.size + slide - 6.0;
                anchor = Anchor::Above(((self.win_x() + it.x + it.size * it.wide / 2.0) * dpi).round() as i32, (top * dpi).round() as i32);
            }
        }
        let chosen = self.popup(&entries, anchor, dpi);
        self.wake();
        let d = chosen.and_then(|c| acts.get_mut(c).and_then(|a| a.take()))?;
        let i = idx.unwrap_or(0);
        match d {
            Do::Hide => self.set_auto_hide(!self.cfg.auto_hide),
            Do::QuitDock => return Some(Act::Quit),
            Do::Settings => return Some(Act::OpenSettings),
            Do::Beautify => return Some(Act::OpenBeautify),
            Do::Launchpad => return Some(Act::OpenLaunchpad),
            Do::OpenTrash => shell::launch(TRASH),
            Do::EmptyTrash => {
                unsafe {
                    let _ = SHEmptyRecycleBinW(HWND::default(), PCWSTR::null(), 0);
                }
                // the full ↔ empty icon arrives with the next refresh
                shell_tiles_stale();
            }
            Do::Activate(h) => shell::activate(h),
            Do::Launch => {
                if self.items[i].launch.as_deref() == Some(APPS_ITEM) {
                    return Some(Act::OpenLaunchpad);
                }
                if let Some(l) = self.items[i].launch.clone() {
                    shell::launch(&l);
                }
            }
            Do::Unpin => self.unpin(i),
            Do::Keep => self.keep(i),
            Do::Explorer => {
                if let Some(e) = self.items[i].exe.clone() {
                    shell::show_in_explorer(&e);
                }
            }
            Do::QuitApp => {
                for w in &self.items[i].wins {
                    shell::close(w.hwnd);
                }
            }
            Do::ChangeIcon => {
                if let Some(path) = shell::pick_icon_file(self.hwnd) {
                    let key = self.items[i].key.clone();
                    self.cfg.icon_overrides.insert(key, path.into());
                    self.persist();
                    self.reload_icon(i);
                }
            }
            Do::ToggleRecents => {
                self.cfg.show_recents = !self.cfg.show_recents;
                self.persist();
                self.refresh(false);
            }
            Do::ToggleStack => {
                self.cfg.downloads_stack = !self.cfg.downloads_stack;
                self.persist();
                self.refresh(false);
            }
            Do::HideStack => {
                self.cfg.downloads_stack = false;
                self.persist();
                self.items[i].leaving = true;
                self.refresh(false);
            }
            Do::ToggleBatteries => {
                self.cfg.dock_batteries = !self.cfg.dock_batteries;
                self.persist();
                self.refresh(false);
            }
            Do::HideBatteries => {
                self.cfg.dock_batteries = false;
                self.persist();
                self.items[i].leaving = true;
                self.refresh(false);
            }
            Do::TogglePower => {
                self.cfg.dock_power = !self.cfg.dock_power;
                self.persist();
                self.refresh(false);
            }
            Do::HidePower => {
                self.cfg.dock_power = false;
                self.persist();
                self.items[i].leaving = true;
                self.refresh(false);
            }
            Do::BtSettings => shell::launch("ms-settings:bluetooth"),
            Do::AddShortcut => {
                if let Some(path) = shell::pick_shortcut_file(self.hwnd) {
                    self.pin(&path);
                }
            }
            Do::ToggleDesktopIcons => {
                self.cfg.hide_desktop_icons = !self.cfg.hide_desktop_icons;
                self.persist();
                taskbar::set_desktop_icons_hidden(self.cfg.hide_desktop_icons);
            }
            Do::ForgetRecent => {
                let key = self.items[i].key.clone();
                self.cfg.recent.retain(|r| r["Key"] != key.as_str());
                self.persist();
                self.refresh(false);
            }
            Do::ResetIcon => {
                let key = self.items[i].key.clone();
                self.cfg.icon_overrides.remove(&key);
                self.persist();
                self.reload_icon(i);
            }
        }
        None
    }

    /// Take in what changed behind the plate; repaint only when the strip under it really changed.
    fn backdrop_tick(&mut self) {
        let (frames, layout) = std::mem::take(&mut self.bd_due);
        self.bd_last = self.clock.elapsed().as_secs_f64();
        let Some(b) = self.backdrop.as_mut().filter(|_| self.cfg.live_glass && self.cfg.dock_glass_plate) else { return };
        if frames {
            b.handled(false);
        }
        if layout {
            b.handled(true);
            unsafe { SetTimer(self.hwnd, TIMER_BACKDROP_RECHECK, 400, None) };
        }
        let ch = !self.hidden && b.update(b.region());
        if ch {
            self.backdrop_gen += 1;
            self.wake();
        }
    }

    /// Whether the pointer is near the plate (screen pixels): only then is the live glass worth its memory.
    fn glass_hot(&self) -> bool {
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) }.is_err() {
            return false;
        }
        let mut r = RECT::default();
        if unsafe { GetWindowRect(self.hwnd, &mut r) }.is_err() {
            return false;
        }
        let margin = (GLASS_MARGIN as f64 * self.dpi).round() as i32;
        p.x >= r.left - margin && p.x <= r.right + margin && p.y >= r.top - margin && p.y <= r.bottom + margin
    }

    /// Two cheap calls per frame, no capture: visiting the plate brings the live glass up, leaving it drops the
    /// captures a few seconds later. Nothing here runs while the dock is hidden.
    fn glass_tick(&mut self) {
        let hidden = self.hidden;
        // while the dock is slid away nothing of the glass is on screen, so nothing should be captured for it
        let hot = !hidden && self.hide < 0.6 && self.glass_hot();
        let Some(b) = self.backdrop.as_mut().filter(|_| self.cfg.live_glass && self.cfg.dock_glass_plate) else { return };
        if hidden {
            b.hover(false);
            if self.glass_timer {
                self.glass_timer = false;
                unsafe { let _ = KillTimer(self.hwnd, TIMER_GLASS_COLD); }
            }
            if !b.is_cleared() {
                b.clear();
                self.backdrop_gen += 1;
            }
            return;
        }
        let was = b.is_cold();
        b.hover(hot);
        if hot || b.is_cold() || b.is_cleared() {
            if self.glass_timer {
                self.glass_timer = false;
                unsafe { let _ = KillTimer(self.hwnd, TIMER_GLASS_COLD); }
            }
        } else if !self.glass_timer {
            // the pointer just left: come back when the cool-down ends, even if not a single frame is drawn meanwhile
            self.glass_timer = true;
            unsafe { SetTimer(self.hwnd, TIMER_GLASS_COLD, 4200, None) };
        }
        if b.is_cold() && !b.is_cleared() {
            b.clear();
            self.backdrop_gen += 1;
            self.wake();
        } else if was && !b.is_cold() {
            // the sessions are gone: the next frame asks for them again
            self.backdrop_gen += 1;
            self.wake();
        }
    }

    fn recent_item(&mut self, r: &serde_json::Value) -> Item {
        let s = |k: &str| r[k].as_str().map(String::from);
        let key = s("Key").unwrap_or_default();
        let launch = s("Launch").unwrap_or_default();
        let (name, icon) = self.icons.get(&key).cloned().unwrap_or_else(|| {
            (s("Name").unwrap_or_default(), self.app_icon(&key, &launch, s("Exe").as_deref()))
        });
        self.icons.insert(key.clone(), (name.clone(), icon.clone()));
        let mut it = Item::new(key, name, icon, 0.0);
        it.aumid = s("Aumid");
        it.exe = s("Exe");
        it.launch = Some(launch);
        it
    }

    /// Show a dock menu with the hover label cleared first (it would show through behind the menu).
    fn popup(&mut self, entries: &[Entry], anchor: Anchor, dpi: f64) -> Option<usize> {
        self.menu_up = true;
        self.label_alpha = 0.0;
        self.frame();
        let chosen = menu::popup(self.hwnd, entries, anchor, dpi);
        self.menu_up = false;
        chosen
    }

    /// Files dropped on the dock: shortcuts (.lnk/.exe/.url) dropped on the plate or utility tiles are pinned;
    /// files on an app icon open with that app; files on the Trash go to the Recycle Bin.
    fn drop_files(&mut self, files: &[String], x: i32, y: i32) {
        self.wake();
        let _ = y;
        let pin_shortcuts = |dock: &mut Self, list: &[String]| {
            for f in list {
                if crate::dropfiles::is_pinnable_shortcut(f) {
                    dock.pin(f);
                }
            }
        };
        let Some(i) = self.item_at(x as f64 / self.dpi - self.win_x()) else {
            pin_shortcuts(self, files);
            return;
        };
        let (is_trash, is_utility) = {
            let it = &self.items[i];
            (it.trash, it.stack || it.batteries || it.power || it.launch.as_deref() == Some(APPS_ITEM))
        };
        if is_trash {
            crate::dropfiles::recycle(files);
            return;
        }
        if is_utility {
            pin_shortcuts(self, files);
            return;
        }
        let it = &mut self.items[i];
        let aumid = it.aumid.clone().or_else(|| {
            it.launch.as_deref().filter(|l| l.len() > 17 && l.is_char_boundary(17) && l[..17].eq_ignore_ascii_case("shell:AppsFolder\\")).map(|l| l[17..].to_string())
        });
        let target = it.exe.clone().or_else(|| it.launch.clone());
        crate::dropfiles::open_with(target.as_deref(), aumid.as_deref(), files);
        if !it.running() {
            it.launching = true;
        }
    }

    /// The Downloads stack: its newest files in a menu above the icon (macOS "List" view); click opens one.
    fn downloads_menu(&mut self, i: usize) {
        let Some(dir) = self.items[i].launch.clone() else { return };
        // listed on a worker: the folder can be on a network share or a drive that just went away, and the UI thread
        // must not wait on that for more than a moment
        let (tx, rx) = std::sync::mpsc::channel();
        let d = dir.clone();
        std::thread::spawn(move || {
            let mut files: Vec<(std::time::SystemTime, String, String)> = std::fs::read_dir(&d)
                .map(|rd| rd.flatten().filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini") {
                        return None;
                    }
                    let md = e.metadata().ok()?;
                    let t = md.created().or_else(|_| md.modified()).ok()?;
                    Some((t, name, e.path().to_string_lossy().into_owned()))
                }).collect())
                .unwrap_or_default();
            files.sort_by(|a, b| b.0.cmp(&a.0));
            files.truncate(15);
            let _ = tx.send(files);
        });
        let files = rx.recv_timeout(Duration::from_millis(1500)).unwrap_or_default();
        let mut entries: Vec<Entry> = files.iter().map(|f| {
            let t: String = if f.1.chars().count() > 44 { f.1.chars().take(43).chain(Some('…')).collect() } else { f.1.clone() };
            Entry::named(t)
        }).collect();
        if entries.is_empty() {
            entries.push(Entry::item("No files").enabled(false));
        }
        entries.push(Entry::Sep);
        entries.push(Entry::item("Open in Explorer"));
        let it = &self.items[i];
        let top = self.win_y() + self.win_h - self.bottom_gap() - PAD - it.size + self.slide() - 6.0;
        let anchor = Anchor::Above(((self.win_x() + it.x + it.size * it.wide / 2.0) * self.dpi).round() as i32, (top * self.dpi).round() as i32);
        let n = entries.len();
        let chosen = self.popup(&entries, anchor, self.dpi);
        self.wake();
        match chosen {
            Some(c) if c == n - 1 => shell::launch(&dir),
            Some(c) if c < files.len() => shell::launch(&files[c].2),
            _ => {}
        }
    }

    /// The Batteries tile was clicked: every device with its charge, like the macOS Batteries widget.
    fn batteries_menu(&mut self, i: usize) {
        let (devs, _) = crate::wireless::devices();
        let mut entries: Vec<Entry> = devs.iter().map(|d| Entry::named(d.name.clone()).gesture(&d.status())).collect();
        if entries.is_empty() {
            entries.push(Entry::item("No wireless devices found").enabled(false));
        }
        entries.push(Entry::Sep);
        entries.push(Entry::item("Bluetooth & devices…"));
        let it = &self.items[i];
        let top = self.win_y() + self.win_h - self.bottom_gap() - PAD - it.size + self.slide() - 6.0;
        let anchor = Anchor::Above(((self.win_x() + it.x + it.size * it.wide / 2.0) * self.dpi).round() as i32, (top * self.dpi).round() as i32);
        let n = entries.len();
        let chosen = self.popup(&entries, anchor, self.dpi);
        self.wake();
        if chosen == Some(n - 1) {
            shell::launch("ms-settings:bluetooth");
        }
    }

    /// The Power tile was clicked: show Sleep, Restart, Shut Down and Lock Screen above it.
    fn power_menu(&mut self, i: usize) {
        enum ActPower { Sleep, Restart, ShutDown, Lock }
        let entries = [
            Entry::item("Sleep"),
            Entry::item("Restart…"),
            Entry::item("Shut Down…"),
            Entry::Sep,
            Entry::item("Lock Screen").gesture("Win+L"),
        ];
        let acts = [Some(ActPower::Sleep), Some(ActPower::Restart), Some(ActPower::ShutDown), None, Some(ActPower::Lock)];
        let it = &self.items[i];
        let top = self.win_y() + self.win_h - self.bottom_gap() - PAD - it.size + self.slide() - 6.0;
        let anchor = Anchor::Above(((self.win_x() + it.x + it.size * it.wide / 2.0) * self.dpi).round() as i32, (top * self.dpi).round() as i32);
        let chosen = self.popup(&entries, anchor, self.dpi);
        self.wake();
        let Some(Some(act)) = chosen.and_then(|c| acts.get(c)) else { return };
        match act {
            ActPower::Sleep => unsafe {
                let _ = SetSuspendState(false, false, false);
            },
            ActPower::Restart => {
                if confirm_dialog(self.hwnd, crate::i18n::t("Restart now?")) {
                    shell::run_hidden("shutdown.exe", "/r /t 0");
                }
            }
            ActPower::ShutDown => {
                if confirm_dialog(self.hwnd, crate::i18n::t("Shut down now?")) {
                    shell::run_hidden("shutdown.exe", "/s /t 0");
                }
            }
            ActPower::Lock => unsafe {
                let _ = LockWorkStation();
            },
        }
    }

    /// Fetch item `i`'s icon again (after its override changed) and redraw.
    fn reload_icon(&mut self, i: usize) {
        let it = &self.items[i];
        let key = it.key.clone();
        let spec = it.launch.clone().or_else(|| it.exe.clone()).unwrap_or_default();
        let exe = it.exe.clone();
        let icon = self.app_icon(&key, &spec, exe.as_deref());
        if let Some(e) = self.icons.get_mut(&key) {
            e.1 = icon.clone();
        }
        self.items[i].icon = icon;
        self.drawn.clear();
        self.wake();
    }

    // -------------------------------------------------------------- frame

    pub fn frame(&mut self) {
        if self.hidden {
            self.awake = false;
            return;
        }
        if self.pressed.is_some() || self.scroll_drag {
            self.track_drag();
        }
        self.glass_tick();
        let t = self.clock.elapsed().as_secs_f64();
        let dt = (t - self.last_t).clamp(0.0, 0.05);
        self.last_t = t;
        let now = Instant::now();

        let (b, gap, plate_h, mag) = (self.b(), self.gap(), self.plate_h(), self.cfg.magnify);
        let (mx, my) = self.cursor();
        let plate_bottom = self.win_h - self.bottom_gap();
        let plate_top = plate_bottom - plate_h;
        let tallest = self.items.iter().map(|i| i.size).fold(b, f64::max);
        let mut hovering = self.hide < 0.5
            && mx >= self.plate_left
            && mx <= self.plate_left + self.plate_w
            && my >= plate_bottom - PAD - tallest - 6.0
            && my <= self.win_h + 2.0;
        if self.dragging {
            hovering = my >= plate_top - 70.0;
        }

        let hiding = self.effective_auto_hide();
        let kh = self.cfg.ease(dt, 13.0, self.cfg.hide_speed);
        if hiding {
            if hovering || self.dragging || self.scroll_drag || self.pressed.is_some() || self.at_bottom_edge() || crate::fan::is_open() || crate::preview::contains_cursor() {
                self.last_near = now;
            }
            // linger a moment after the pointer leaves, like macOS
            let show = now < self.peek_until || now_secs(now, self.last_near) < self.cfg.hide_delay_ms / 1000.0;
            self.hide = approach(self.hide, if show { 0.0 } else { 1.0 }, kh);
        } else {
            self.hide = approach(self.hide, 0.0, kh);
        }

        // magnification targets come from the resting layout so they don't feed back on themselves
        let max_pw = self.max_plate_w();
        let rest_w = self.width(|_| 1.0) + PAD_X * 2.0;
        let rest_plate_w = rest_w.min(max_pw);
        let rest_max_scroll = (rest_w - rest_plate_w).max(0.0);
        let rest_plate_left = (self.win_w - rest_plate_w) / 2.0;
        let mut x = rest_plate_left + PAD_X - self.scroll_x.min(rest_max_scroll);
        let r = b * 2.9;
        let (k, kp) = (self.cfg.ease(dt, 17.0, self.cfg.magnify_speed), self.cfg.ease(dt, 9.0, 1.0));
        let mut settled = !self.dragging && !self.scroll_drag && self.pressed.is_none();
        let fg = unsafe { GetForegroundWindow() };
        for it in &mut self.items {
            if it.sep_before {
                x += gap + 1.0;
            }
            let center = x + b * it.wide * it.presence / 2.0;
            x += (b * it.wide + gap) * it.presence;
            let mut target = 1.0;
            if hovering && !self.scroll_drag && it.wide <= 1.0 {
                let d = (mx - center).abs();
                if d < r {
                    target = 1.0 + (mag - 1.0) * ((std::f64::consts::PI * d / r).cos() + 1.0) / 2.0;
                }
            }
            it.scale = approach(it.scale, target, k);
            it.presence = approach(it.presence, if it.leaving { 0.0 } else { 1.0 }, kp);
            if it.attention {
                // stop once the user goes to the app, or after a few bounces like macOS does for a request
                if it.wins.iter().any(|w| w.hwnd == fg) || it.attention_started.elapsed().as_secs_f64() > ATTENTION_CYCLE * 5.0 {
                    it.attention = false;
                }
            }
            if it.scale != target || (!it.leaving && it.presence != 1.0) || (it.launching && self.cfg.launch_bounce) || it.attention || it.bounce_t > 0.0 {
                settled = false;
            }
        }
        self.items.retain(|i| !(i.leaving && i.presence < 0.02));

        let content_w = self.width(|i| i.scale);
        let total_w = content_w + PAD_X * 2.0;
        self.plate_w = total_w.min(max_pw);
        self.plate_left = (self.win_w - self.plate_w) / 2.0;
        self.scroll_max = (total_w - self.plate_w).max(0.0);
        self.scroll_target = self.scroll_target.clamp(0.0, self.scroll_max);
        if self.scroll_drag {
            self.scroll_x = self.scroll_target;
        } else {
            let ks = self.cfg.ease(dt, 18.0, 1.0);
            self.scroll_x = approach(self.scroll_x, self.scroll_target, ks).clamp(0.0, self.scroll_max);
            if (self.scroll_x - self.scroll_target).abs() > 0.05 {
                settled = false;
            } else {
                self.scroll_x = self.scroll_target;
            }
        }

        // place icons left to right, shifted by scroll_x
        let (vis_l, vis_r) = self.visible_x_bounds();
        self.hovered = None;
        self.seps.clear();
        let mut x = self.plate_left + PAD_X - self.scroll_x;
        for (idx, it) in self.items.iter_mut().enumerate() {
            if it.sep_before {
                self.seps.push(x + gap * 0.5);
                x += gap + 1.0;
            }
            let size = b * it.scale * it.presence;
            it.x = x;
            it.size = size;
            if it.attention || it.attention_bounce {
                let prev = it.bounce_t % ATTENTION_CYCLE;
                it.bounce_t += dt;
                it.attention_bounce = true;
                let cur = it.bounce_t % ATTENTION_CYCLE;
                if !it.attention && cur < prev {
                    it.bounce_t = 0.0;
                    it.attention_bounce = false;
                }
            } else if (it.launching && self.cfg.launch_bounce) || it.bounce_t > 0.0 {
                let prev = it.bounce_t % LAUNCH_PERIOD;
                it.bounce_t += dt;
                let cur = it.bounce_t % LAUNCH_PERIOD;
                if !it.launching && cur < prev {
                    it.bounce_t = 0.0;
                }
            }
            let want = if it.running() { 1.0 } else { 0.0 };
            it.dot = approach(it.dot, want, kp);
            if it.dot != want {
                settled = false;
            }
            if hovering && !self.dragging && !self.scroll_drag && mx >= vis_l && mx <= vis_r
                && mx >= (x - gap / 2.0).max(vis_l) && mx < (x + size * it.wide + gap / 2.0).min(vis_r)
            {
                self.hovered = Some(idx);
            }
            x += (b * it.scale * it.wide + gap) * it.presence;
        }

        if self.drag_files {
            // where dropped files can go, in screen px (magnified icons rise above the plate)
            use crate::dropfiles::Zone;
            let (d, wx, wy) = (self.dpi, self.win_x(), self.win_y() + self.slide());
            let mut zones: Vec<(i32, i32, i32, i32, Zone)> = self.items.iter()
                .filter(|it| !it.leaving && it.x + it.size * it.wide > vis_l && it.x < vis_r)
                .map(|it| {
                    let g = gap / 2.0;
                    let zone = if it.trash {
                        Zone::Trash
                    } else if it.stack || it.batteries || it.power || it.launch.as_deref() == Some(APPS_ITEM) {
                        Zone::Pin
                    } else {
                        Zone::Open
                    };
                    (
                        ((wx + (it.x - g).max(vis_l)) * d).round() as i32,
                        ((wy + plate_bottom - PAD - it.size - 8.0) * d).round() as i32,
                        ((wx + (it.x + it.size * it.wide + g).min(vis_r)) * d).round() as i32,
                        ((wy + self.win_h) * d).round() as i32,
                        zone,
                    )
                })
                .collect();
            // Fallback: anywhere on the dock plate accepts dropped shortcuts (.lnk/.exe/.url) to pin them
            zones.push((
                ((wx + self.plate_left - 8.0) * d).round() as i32,
                ((wy + plate_top - 8.0) * d).round() as i32,
                ((wx + self.plate_left + self.plate_w + 8.0) * d).round() as i32,
                ((wy + self.win_h) * d).round() as i32,
                Zone::Pin,
            ));
            crate::dropfiles::set_zones(self.hwnd, zones);
        }

        self.fan_tick(plate_bottom);
        if self.cfg.festive() && self.cfg.snow {
            let p = crate::dock_snow::Plate { left: self.plate_left as f32, top: plate_top as f32, width: self.plate_w as f32, radius: RADIUS as f32 };
            let near = mx >= self.plate_left - 24.0 && mx <= self.plate_left + self.plate_w + 24.0 && my >= plate_top - 40.0 && my <= self.win_h + 2.0;
            if near && self.hide < 0.5 && !self.dragging && self.pressed.is_none() {
                self.snow.brush(mx as f32, my as f32, p);
            } else {
                self.snow.pointer_left();
            }
            self.snow.step(dt as f32, self.win_h as f32, now);
            if self.snow.falling() {
                settled = false;
            }
        }
        // growing back runs on a slow timer, so the dock can sleep in between
        let grow = self.cfg.festive() && self.cfg.snow && self.snow.growing();
        if grow != self.snow.timer {
            self.snow.timer = grow;
            unsafe {
                if grow {
                    SetTimer(self.hwnd, TIMER_SNOW, crate::dock_snow::GROW_MS, None);
                } else {
                    let _ = KillTimer(self.hwnd, TIMER_SNOW);
                }
            }
        }
        let preview_over = crate::preview::contains_cursor();
        if crate::preview::is_open() {
            // Every coordinate here is a physical screen pixel: the icon rect is
            // GetWindowRect(dock) plus the DIP icon offset times the DPI scale,
            // and the preview rect comes straight from GetWindowRect. Comparing
            // DIPs with physical pixels made the keep-alive dead at 125 %+.
            let keep = self.preview_keep_rect(plate_bottom).is_some_and(cursor_inside);
            if keep {
                self.preview_leave = None;
                if self.preview_timer {
                    unsafe { let _ = KillTimer(self.hwnd, TIMER_PREVIEW); }
                    self.preview_timer = false;
                }
            } else if preview_over {
                self.preview_leave = None;
            } else {
                let left = self.preview_leave.get_or_insert(now);
                let elapsed = left.elapsed();
                if elapsed >= Duration::from_millis(300) {
                    // Re-check with a fresh cursor read right before hiding.
                    let still_out = !self.preview_keep_rect(plate_bottom).is_some_and(cursor_inside)
                        && !crate::preview::contains_cursor();
                    if still_out {
                        crate::preview::hide();
                    }
                    self.preview_leave = None;
                    self.preview_timer = false;
                } else if !self.preview_timer {
                    let remaining = 300u32.saturating_sub(elapsed.as_millis() as u32).max(1);
                    unsafe { SetTimer(self.hwnd, TIMER_PREVIEW, remaining, None); }
                    self.preview_timer = true;
                }
            }
        } else {
            self.preview_leave = None;
            if self.preview_timer {
                unsafe { let _ = KillTimer(self.hwnd, TIMER_PREVIEW); }
            }
            self.preview_timer = false;
        }
        let want = if self.hovered.is_some() && !self.menu_up && !crate::fan::is_open() && !crate::preview::is_open() { 1.0 } else { 0.0 };
        self.label_alpha = approach(self.label_alpha, want, 1.0 - (-dt * 22.0).exp());
        if self.label_alpha != want {
            settled = false;
        }

        self.render(plate_top, plate_bottom);

        // nothing moving and the pointer is away: stop ticking until something wakes us
        let hide_target = if hiding && now >= self.peek_until && now_secs(now, self.last_near) >= 0.35 { 1.0 } else { 0.0 };
        if settled && self.hide == hide_target && !hovering && self.items.iter().all(|i| !i.leaving) {
            self.awake = false; // sleep in GetMessage until the pointer, a timer or a launch wakes us
            self.over = None;
            self.behind = None;
            self.wall_strip = None;
            self.refl_scratch = None;
            if self.hide >= 1.0 {
                // Fully slid off-screen (auto-hide): drop heavy offscreen buffers until next wake
                self.surface = None;
                self.glass_layer = None;
                self.clip_mask_cache = None;
                self.frost = None;
                self.glass = None;
            }
            gfx::trim_working_set();
        }
    }

    /// The union of the owner icon's rect, the preview window and the corridor
    /// between them, all in physical screen pixels, padded by 8 px a side. While
    /// the cursor is inside it the preview stays up no matter what the dock's
    /// own hover state says.
    fn preview_keep_rect(&self, plate_bottom: f64) -> Option<RECT> {
        let preview = crate::preview::window_rect()?;
        let key = crate::preview::owner_key()?;
        let item = self.items.iter().find(|it| it.key == key && !it.leaving)?;
        let mut dock = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut dock).ok()? };
        let d = self.dpi;
        let top = plate_bottom - PAD - item.size;
        let icon = RECT {
            left: dock.left + (item.x * d).round() as i32,
            top: dock.top + (top * d).round() as i32,
            right: dock.left + ((item.x + item.size * item.wide) * d).round() as i32,
            bottom: dock.top + ((top + item.size) * d).round() as i32,
        };
        let pad = (8.0 * d).round() as i32;
        Some(RECT {
            left: icon.left.min(preview.left) - pad,
            top: icon.top.min(preview.top) - pad,
            right: icon.right.max(preview.right) + pad,
            bottom: icon.bottom.max(preview.bottom) + pad,
        })
    }

    /// Rest on an app with two or more windows and they fan out above its icon (once per visit).
    fn fan_tick(&mut self, plate_bottom: f64) {
        let cand = self
            .hovered
            .filter(|_| self.cfg.window_fan && !self.menu_up && !self.dragging && self.pressed.is_none() && self.hide < 0.05)
            .filter(|&i| !self.items[i].leaving && !self.items[i].wins.is_empty());
        let Some(i) = cand else {
            self.preview_hover = None;
            return;
        };
        let key = self.items[i].key.clone();
        if crate::preview::is_open() && crate::preview::owner_key().as_deref() != Some(key.as_str()) {
            let it = &self.items[i];
            let (d, wx, wy) = (self.dpi, self.win_x(), self.win_y() + self.slide());
            let top = plate_bottom - PAD - it.size;
            let anchor = windows::Win32::Foundation::RECT {
                left: ((wx + it.x) * d).round() as i32,
                top: ((wy + top) * d).round() as i32,
                right: ((wx + it.x + it.size) * d).round() as i32,
                bottom: ((wy + top + it.size) * d).round() as i32,
            };
            crate::fan::hide();
            crate::preview::show(
                &it.key,
                &it.wins.iter().map(|w| (w.hwnd.0 as isize, w.title.clone())).collect::<Vec<_>>(),
                anchor,
                self.display.rect,
                d as f32,
                self.hwnd.0 as isize,
            );
            self.preview_hover = Some((key, Instant::now(), true));
            return;
        }
        match &mut self.preview_hover {
            Some((k, since, done)) if *k == key => {
                if *done || since.elapsed().as_secs_f64() < PREVIEW_DWELL {
                    return;
                }
                *done = true;
            }
            _ => {
                self.preview_hover = Some((key, Instant::now(), false));
                return;
            }
        }
        let it = &self.items[i];
        if crate::preview::open_for(&it.key) {
            return;
        }
        let (d, wx, wy) = (self.dpi, self.win_x(), self.win_y() + self.slide());
        let top = plate_bottom - PAD - it.size;
        let anchor = windows::Win32::Foundation::RECT {
            left: ((wx + it.x) * d).round() as i32,
            top: ((wy + top) * d).round() as i32,
            right: ((wx + it.x + it.size) * d).round() as i32,
            bottom: ((wy + top + it.size) * d).round() as i32,
        };
        crate::fan::hide();
        crate::preview::hide();
        crate::preview::show(
            &it.key,
            &it.wins.iter().map(|w| (w.hwnd.0 as isize, w.title.clone())).collect::<Vec<_>>(),
            anchor,
            self.display.rect,
            d as f32,
            self.hwnd.0 as isize,
        );
    }

    fn frame_key(&self, plate_top: f64, plate_bottom: f64, win_x: f64, win_y: f64, slide: f64, px: (u32, u32)) -> Vec<u64> {
        let f = |v: f64| v.to_bits();
        let mut k = vec![
            px.0 as u64, px.1 as u64, f(win_x), f(win_y), f(slide), f(plate_top), f(plate_bottom), f(self.plate_left),
            f(self.plate_w), f(self.seps.iter().sum::<f64>() + self.seps.len() as f64 * 1e5), f(self.label_alpha), f(self.label_at.0), f(self.label_at.1),
            self.hovered.map_or(u64::MAX, |h| h as u64),
            self.label.as_ref().map_or(0, |l| l.1.data().as_ptr() as u64),
            self.frost.as_ref().map_or(0, |p| p.data().as_ptr() as u64),
            self.dragging as u64 | (self.drag_out as u64) << 1 | (self.scroll_drag as u64) << 2, f(self.drag_x), f(self.scroll_x), f(self.scroll_max),
        ];
        for it in &self.items {
            let pressed = self.pressed.as_deref() == Some(it.key.as_str());
            k.extend([
                f(it.x), f(it.size), f(it.presence), f(it.dot), f(it.bounce_t),
                it.attention_bounce as u64 | (pressed as u64) << 1 | (it.badge as u64) << 2,
                it.icon.as_ref().map_or(0, |i| Rc::as_ptr(i) as u64),
                it.badge_text.as_ref().map_or(0, |t| t.1.data().as_ptr() as u64),
            ]);
        }
        k.push(self.snow.gen);
        k.push(
            (self.cfg.dock_blur_passes as u64)
                | ((self.cfg.dock_refraction.to_bits() as u64) << 8)
                ^ ((self.cfg.dock_specular.to_bits() as u64) << 16)
                ^ ((self.cfg.dock_vibrancy.to_bits() as u64) << 24)
                ^ ((self.cfg.dock_glass_opacity.to_bits() as u64) << 32)
                ^ ((self.cfg.dock_radius.to_bits() as u64) << 40)
                ^ ((self.cfg.dock_shadow_depth.to_bits() as u64) << 48)
                ^ ((self.cfg.dock_bounce_power.to_bits() as u64) << 12)
                ^ ((self.cfg.dock_hover_glow as u64) << 20)
                ^ ((self.cfg.dock_icon_shadow as u64) << 22)
                ^ ((self.cfg.dock_glass_plate as u64) << 23)
                ^ ((self.cfg.dock_icon_reflection as u64) << 21)
                ^ ((self.cfg.dock_reflection_opacity.to_bits() as u64) << 28),
        );
        k.push(self.backdrop_gen); // last: a frame differing only here redraws just the glass
        k
    }

    fn width(&self, scale: impl Fn(&Item) -> f64) -> f64 {
        let (b, gap) = (self.b(), self.gap());
        let mut w = 0.0;
        for it in &self.items {
            if it.sep_before {
                w += gap + 1.0;
            }
            w += (b * scale(it) * it.wide + gap) * it.presence;
        }
        (w - gap).max(0.0)
    }

    fn render(&mut self, plate_top: f64, plate_bottom: f64) {
        let dpi = self.dpi;
        let (pw, ph) = ((self.win_w * dpi).round() as u32, (self.win_h * dpi).round() as u32);
        if self.surface.as_ref().map(|s| (s.w, s.h)) != Some((pw, ph)) {
            self.surface = Surface::new(pw.max(1), ph.max(1));
            self.drawn.clear();
            if self.frost.is_none() || self.glass.is_none() {
                self.load_frost();
            }
        }
        // Cache the filtered label while the same icon is hovered.
        if let Some(i) = self.hovered {
            let item = &self.items[i];
            let name = if item.key == "trash" || item.key == "downloads" || item.key == "power" || item.launch.as_deref() == Some(APPS_ITEM) {
                crate::i18n::t(&item.name)
            } else {
                &item.name
            };
            if self.label.as_ref().map(|l| l.0.as_str()) != Some(name) {
                let font = Font { face: gfx::ui_face(), px: (14.0 * dpi).round() as i32, weight: 400 };
                self.label = gfx::smooth_text(name, font).map(|p| (name.to_string(), p));
            }
        }
        // badge numbers, rasterized at the largest size they get drawn at
        let b = self.b();
        let badge_h = b * 0.38;
        let badge_px = (badge_h * 0.64 * dpi * self.cfg.magnify).round() as i32;
        for it in &mut self.items {
            if it.badge > 0 && it.badge_text.as_ref().map(|t| t.0) != Some(it.badge) {
                let s = if it.badge > 999 { "999+".to_string() } else { it.badge.to_string() };
                it.badge_text = gfx::text_ex(&s, Font { face: gfx::ui_face(), px: badge_px.max(6), weight: 600 }, (255, 255, 255)).map(|p| (it.badge, p));
            }
        }

        let (win_x, win_y) = (self.win_x(), self.win_y());
        let slide = self.slide();
        let pressed_key = self.pressed.clone();

        // Re-rendering the plate costs ~10 ms of CPU on battery; when nothing it depends on has changed
        // (pointer resting on the dock, or the dock awake only because something else animates), skip it.
        let key = self.frame_key(plate_top, plate_bottom, win_x, win_y, slide, (pw, ph));
        if !self.drawn.is_empty() && key == self.drawn {
            return;
        }
        // only what is behind the plate changed: keep the icon layer, redraw just the glass under it
        let mut only_backdrop = self.over.is_some() && key.len() == self.drawn.len() && key[..key.len() - 1] == self.drawn[..key.len() - 1];
        self.drawn = key;
        let Some(surface) = self.surface.as_mut() else { return };
        let mut pm = surface.pixmap();
        pm.fill(Color::TRANSPARENT);

        let base = Transform::from_scale(dpi as f32, dpi as f32).pre_translate(0.0, slide as f32);
        let (pl, pt, pwid, phgt) = (self.plate_left as f32, plate_top as f32, self.plate_w as f32, (plate_bottom - plate_top) as f32);
        let rad = (self.cfg.dock_radius as f32).clamp(8.0, (phgt * 0.5).max(8.0));
        let plate = gfx::rrect(pl, pt, pwid, phgt, rad);
        // colours are (b, g, r, a): the surface is BGRA
        let white = |a: u8| Color::from_rgba8(255, 255, 255, a);

        if !self.cfg.dock_glass_plate {
            self.behind = None;
            self.wall_strip = None;
            self.glass_layer = None;
        }
        if let Some(plate) = plate.as_ref().filter(|_| self.cfg.dock_glass_plate) {
            // soft drop shadow: stacked, growing, faint pills (cheap stand-in for a blur, redrawn every frame).
            // Only the ring outside the plate is filled: the glass covers the rest.
            let sh_alpha = (self.cfg.dock_shadow_depth.clamp(0.0, 1.0) * 14.0).round() as u8;
            if sh_alpha > 0 {
                for i in 1..=6 {
                    let g = i as f32 * 1.15;
                    let ring = gfx::rrect(pl - g, pt - g + 1.5, pwid + g * 2.0, phgt + g * 2.0, rad + g).map(|outer| {
                        let mut pb = PathBuilder::new();
                        pb.push_path(&outer);
                        pb.push_path(plate);
                        pb.finish()
                    });
                    if let Some(p) = ring.flatten() {
                        let mut paint = Paint::default();
                        paint.anti_alias = true;
                        paint.set_color(Color::from_rgba8(0, 0, 0, sh_alpha));
                        pm.fill_path(&p, &paint, FillRule::EvenOdd, base, None);
                    }
                }
            }
            // what is behind the plate, in screen px: the wallpaper, then every app window there, live
            let region = windows::Win32::Foundation::RECT {
                left: (win_x * dpi).floor() as i32,
                top: ((win_y + plate_top) * dpi).floor() as i32,
                right: ((win_x + self.win_w) * dpi).ceil() as i32,
                bottom: ((win_y + plate_bottom) * dpi).ceil() as i32,
            };
            let glass_id = self.glass.as_ref().map_or(0, |g| g.data().as_ptr() as usize) ^ ((self.cfg.dock_blur_passes as usize) << 56);
            let cached = self.behind.as_ref().is_some_and(|c| c.0 == region && c.1 == self.backdrop_gen && c.2 == glass_id)
                && self.backdrop.as_ref().filter(|_| self.cfg.live_glass && self.cfg.dock_glass_plate).is_none_or(|b| b.region() == region);
            if !cached {
                self.behind = None;
            }
            let fresh = if cached { None } else { self.glass.as_ref().and_then(|g| {
                if self.wall_strip.as_ref().is_none_or(|w| w.0 != region || w.1 != glass_id) {
                    let mut strip = Pixmap::new((region.right - region.left).max(1) as u32, (region.bottom - region.top).max(1) as u32)?;
                    let (sx, sy) = ((self.screen_w * dpi) as f32 / g.width() as f32, (self.screen_h * dpi) as f32 / g.height() as f32);
                    strip.draw_pixmap(
                        0, 0, g.as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() },
                        Transform::from_scale(sx, sy).post_translate((self.display.rect.left - region.left) as f32, (self.display.rect.top - region.top) as f32), None,
                    );
                    self.wall_strip = Some((region, glass_id, strip));
                }
                let mut comp = self.wall_strip.as_ref()?.2.clone();
                if let Some(b) = self.backdrop.as_mut().filter(|_| self.cfg.live_glass && self.cfg.dock_glass_plate) {
                    if self.hidden {
                        b.clear();
                    } else {
                        if !b.is_cold() && (region != b.region() || b.is_cleared()) {
                            b.update(region);
                        }
                        b.draw(region, &mut comp);
                    }
                }
                gfx::soften_passes(&mut comp, self.cfg.dock_blur_passes.min(6) as u8);
                Some(comp)
            }) };
            if let Some(c) = fresh {
                self.behind = Some((region, self.backdrop_gen, glass_id, c));
            }
            let d = dpi as f32;
            let gp_hash = ((self.cfg.dock_refraction as f32).to_bits())
                ^ ((self.cfg.dock_specular as f32).to_bits().rotate_left(7))
                ^ ((self.cfg.dock_vibrancy as f32).to_bits().rotate_left(13))
                ^ ((self.cfg.dock_glass_opacity as f32).to_bits().rotate_left(19))
                ^ (rad.to_bits().rotate_left(23));
            let gkey = [
                (pl * d * 16.0) as u32, ((pt + slide as f32) * d * 16.0) as u32, (pwid * d * 16.0) as u32, (phgt * d * 16.0) as u32,
                ((win_x * dpi * 16.0) as u32) ^ ((win_y * dpi * 16.0) as u32).rotate_left(16) ^ gp_hash,
                (self.backdrop_gen as u32) ^ (glass_id as u32),
            ];
            if !fresh_used(&self.glass_layer, &gkey) || self.glass_layer.is_none() {
                let gparams = gfx::GlassParams {
                    refract: (0.9 * self.cfg.dock_refraction as f32).clamp(0.0, 1.8),
                    specular: (150.0 * self.cfg.dock_specular as f32).clamp(0.0, 255.0),
                    vibrancy: (self.cfg.dock_vibrancy as f32).clamp(0.5, 2.0),
                };
                let wash_top = (self.cfg.dock_glass_opacity.clamp(0.0, 1.0) * 68.0).round() as u8;
                let wash_bot = (self.cfg.dock_glass_opacity.clamp(0.0, 1.0) * 24.0).round() as u8;
                self.glass_layer = self.behind.as_ref().map(|c| &c.3).and_then(|g| {
                    gfx::liquid_glass_ex(
                        g, pl * d, (pt + slide as f32) * d, pwid * d, phgt * d, rad * d, 16.0 * d,
                        ((win_x * dpi) as f32, (win_y * dpi) as f32), (region.left as f32, region.top as f32),
                        gparams,
                    )
                }).map(|(mut p, x, y)| {
                    gfx::white_wash(&mut p, (pt + slide as f32) * d - y as f32, phgt * d, wash_top, wash_bot);
                    (gkey, p, x, y)
                });
            }
            let glass = self.glass_layer.as_ref();
            if let Some((_, layer, gx, gy)) = glass {
                gfx::blit_over(&mut pm, layer, *gx, *gy);
            } else if let Some(fr) = &self.frost {
                let (fx, fy) = ((self.screen_w / fr.width() as f64) as f32, (self.screen_h / fr.height() as f64) as f32);
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.shader = Pattern::new(
                    fr.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0,
                    Transform::from_scale(fx, fy).post_translate((self.display.rect.left as f64 / dpi - win_x) as f32, (self.display.rect.top as f64 / dpi - win_y - slide) as f32),
                );
                pm.fill_path(plate, &paint, FillRule::Winding, base, None);
            }
            // the tint the user picked (Settings → Dock → Glass tint); none by default: clear glass as in 0.7.0
            if let Some((r, g, b, a)) = self.cfg.dock_tint_rgba(self.system_dark) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(Color::from_rgba8(b, g, r, a)); // the surface is BGRA
                pm.fill_path(plate, &paint, FillRule::Winding, base, None);
            }
        }
        // The running dot is light on dark glass and dark on light glass, as on macOS. Decide it per icon from
        // the glass just drawn right under the dot: one guess from the whole wallpaper strip missed a light patch
        // behind the plate (issue #8), and could not follow windows moving behind the live glass.
        {
            let (w, h) = (pm.width() as i32, pm.height() as i32);
            let px = pm.data_mut();
            let cy = ((plate_bottom - 3.5 + slide) * dpi).round() as i32;
            let r = (3.0 * dpi).round().max(1.0) as i32;
            for it in self.items.iter_mut().filter(|i| i.size >= 0.5 && i.x + i.size * i.wide > self.plate_left && i.x < self.plate_left + self.plate_w) {
                let cx = ((it.x + it.size / 2.0) * dpi).round() as i32;
                let dark = dot_dark_on(px, w, h, cx, cy, r, it.dot_dark).unwrap_or(!self.system_dark);
                if dark != it.dot_dark {
                    it.dot_dark = dark;
                    only_backdrop = false;
                }
            }
        }
        // everything over the glass goes on its own layer, kept for frames where only the backdrop changed
        let mut over = self.over.take().filter(|o| (o.width(), o.height()) == (pw, ph)).or_else(|| Pixmap::new(pw.max(1), ph.max(1)));
        if let (false, Some(over)) = (only_backdrop, over.as_mut()) {
        over.fill(Color::TRANSPARENT);
        let mut pm = over.as_mut();
        if self.cfg.dock_glass_plate && plate.is_some() {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            let grad = |a: u8, b: u8| LinearGradient::new(
                Point::from_xy(0.0, pt), Point::from_xy(0.0, pt + phgt),
                vec![GradientStop::new(0.0, white(a)), GradientStop::new(1.0, white(b))],
                SpreadMode::Pad, Transform::identity(),
            );
            // macOS edge: a faint dark outline for separation, and a thin light rim just inside it,
            // brightest along the top like light catching glass
            let hair = Stroke { width: 1.0 / dpi as f32, ..Default::default() };
            if let Some(edge) = gfx::rrect(pl, pt, pwid, phgt, rad) {
                let mut dark = Paint::default();
                dark.anti_alias = true;
                dark.set_color(Color::from_rgba8(0, 0, 0, 0x38));
                pm.stroke_path(&edge, &dark, &hair, base, None);
            }
            let inset = 1.0 / dpi as f32;
            let rim_top = (102.0 * self.cfg.dock_specular.clamp(0.0, 2.0)).round().clamp(0.0, 220.0) as u8;
            let rim_bot = (20.0 * self.cfg.dock_specular.clamp(0.0, 2.0)).round().clamp(0.0, 120.0) as u8;
            if let (Some(g), Some(rim)) = (grad(rim_top, rim_bot), gfx::rrect(pl + inset, pt + inset, pwid - inset * 2.0, phgt - inset * 2.0, (rad - inset).max(1.0))) {
                paint.shader = g;
                pm.stroke_path(&rim, &paint, &hair, base, None);
            }
            if self.cfg.festive() && self.cfg.snow {
                // Christmas: snow lying along the top of the dock (the pointer brushes it off)
                self.snow.draw(&mut pm, base, crate::dock_snow::Plate { left: pl, top: pt, width: pwid, radius: rad }, !self.system_dark);
            }
        }
        // When icons overflow the capped plate width, build a horizontal alpha-fade clip mask
        // spanning the full height (so magnified icons above the plate aren't cut vertically).
        let can_left = self.scroll_max > 0.5 && self.scroll_x > 1.0;
        let can_right = self.scroll_max > 0.5 && self.scroll_x < self.scroll_max - 1.0;
        if self.scroll_max > 0.5 {
            let mkey = [
                pw.max(1),
                ph.max(1),
                (can_left as u32) | ((can_right as u32) << 1),
                (self.plate_left * dpi * 4.0).round() as u32,
                (self.plate_w * dpi * 4.0).round() as u32,
            ];
            if self.clip_mask_cache.as_ref().is_none_or(|(k, _)| *k != mkey) {
                self.clip_mask_cache = Mask::new(pw.max(1), ph.max(1)).map(|mut m| {
                    let w = m.width() as usize;
                    let h = m.height() as usize;
                    let cl = ((self.plate_left + 6.0) * dpi) as f64;
                    let cr = ((self.plate_left + self.plate_w - 6.0) * dpi) as f64;
                    let fade = (24.0 * dpi).max(1.0);
                    let mut row = vec![0u8; w];
                    for (px_x, cell) in row.iter_mut().enumerate() {
                        let xf = px_x as f64 + 0.5;
                        if xf < cl || xf > cr {
                            *cell = 0;
                        } else {
                            let mut a = 1.0f64;
                            if can_left && xf < cl + fade {
                                a = a.min(((xf - cl) / fade).clamp(0.0, 1.0));
                            }
                            if can_right && xf > cr - fade {
                                a = a.min(((cr - xf) / fade).clamp(0.0, 1.0));
                            }
                            *cell = (a * 255.0).round() as u8;
                        }
                    }
                    let data = m.data_mut();
                    for y in 0..h {
                        data[y * w..(y + 1) * w].copy_from_slice(&row);
                    }
                    (mkey, m)
                });
            }
        } else {
            self.clip_mask_cache = None;
        }
        let mask_ref = self.clip_mask_cache.as_ref().map(|(_, m)| m);

        for &sx in &self.seps {
            if self.scroll_max > 0.5 && (sx < self.plate_left + 4.0 || sx > self.plate_left + self.plate_w - 4.0) {
                continue;
            }
            if let Some(r) = Rect::from_xywh(sx as f32, pt + 11.0, 1.0, phgt - 22.0) {
                let mut paint = Paint::default();
                paint.set_color(if self.system_dark { white(0x70) } else { Color::from_rgba8(32, 32, 32, 0x50) });
                pm.fill_rect(r, &paint, base, mask_ref);
            }
        }

        // the dragged icon is drawn last so it floats over its neighbours
        let order: Vec<usize> = {
            let mut v: Vec<usize> = (0..self.items.len()).collect();
            if let Some(k) = &pressed_key {
                if let Some(p) = v.iter().position(|&i| &self.items[i].key == k) {
                    let x = v.remove(p);
                    v.push(x);
                }
            }
            v
        };
        let mut badges_to_draw = Vec::new();
        let festive = self.cfg.festive();
        for &idx in &order {
            let it = &self.items[idx];
            if it.size < 0.5 {
                continue;
            }
            let is_pressed = pressed_key.as_deref() == Some(it.key.as_str());
            let bp = self.cfg.dock_bounce_power.clamp(0.0, 1.8) as f64;
            let bounce = {
                // same as bounce_of, inlined: self is partly borrowed
                if it.attention_bounce {
                    let cur = it.bounce_t % ATTENTION_CYCLE;
                    if cur < ATTENTION_HOP { b * 0.9 * bp * (std::f64::consts::PI * cur / ATTENTION_HOP).sin() } else { 0.0 }
                } else if it.bounce_t > 0.0 {
                    b * 0.55 * bp * (std::f64::consts::PI * (it.bounce_t % LAUNCH_PERIOD) / LAUNCH_PERIOD).sin().abs()
                } else {
                    0.0
                }
            };
            let ix = if is_pressed && self.dragging { self.drag_x - it.size / 2.0 } else { it.x };
            let iy = plate_bottom - PAD - it.size - bounce;
            let unclipped = is_pressed && self.dragging;
            if !unclipped && self.scroll_max > 0.5 && (ix + it.size * it.wide < self.plate_left - 4.0 || ix > self.plate_left + self.plate_w + 4.0) {
                continue;
            }
            let item_mask = if unclipped { None } else { mask_ref };
            let opacity = if is_pressed {
                if self.dragging { if self.drag_out { 0.45 } else { 0.9 } } else { 0.6 }
            } else {
                (it.presence * 1.3).min(1.0)
            };
            if self.hovered == Some(idx) && self.cfg.dock_hover_glow && !self.dragging {
                let gcx = (ix + it.size * it.wide / 2.0) as f32;
                let gcy = (iy + it.size * 0.58) as f32;
                let grad_r = (it.size * 0.72) as f32;
                let ga = (85.0 * opacity as f32).round() as u8;
                if let Some(rg) = tiny_skia::RadialGradient::new(
                    Point::from_xy(gcx, gcy),
                    Point::from_xy(gcx, gcy),
                    grad_r,
                    vec![
                        GradientStop::new(0.0, Color::from_rgba8(255, 255, 255, ga)),
                        GradientStop::new(0.55, Color::from_rgba8(255, 215, 160, ga / 2)),
                        GradientStop::new(1.0, Color::from_rgba8(255, 255, 255, 0)),
                    ],
                    SpreadMode::Pad,
                    Transform::identity(),
                ) {
                    if let Some(gp) = PathBuilder::from_circle(gcx, gcy, grad_r) {
                        let mut gpaint = Paint::default();
                        gpaint.shader = rg;
                        gpaint.blend_mode = tiny_skia::BlendMode::Screen;
                        pm.fill_path(&gp, &gpaint, FillRule::Winding, base, item_mask);
                    }
                }
            }
            if it.icon.is_none() {
                // Fallback squircle tile with app initial so a broken/iconless shortcut never turns invisible.
                let pad = (it.size * 0.08) as f32;
                let sz = (it.size - pad as f64 * 2.0).max(4.0) as f32;
                let rx = (ix as f32) + pad;
                let ry = (iy as f32) + pad;
                let rr = (sz * 0.24).max(3.0);
                if let Some(rp) = gfx::rrect(rx, ry, sz, sz, rr) {
                    let mut fp = Paint::default();
                    fp.anti_alias = true;
                    fp.set_color(Color::from_rgba8(140, 110, 95, (235.0 * opacity as f32).round() as u8));
                    pm.fill_path(&rp, &fp, FillRule::Winding, base, item_mask);
                    let mut rp_rim = Paint::default();
                    rp_rim.anti_alias = true;
                    rp_rim.set_color(Color::from_rgba8(255, 255, 255, (72.0 * opacity as f32).round() as u8));
                    pm.stroke_path(&rp, &rp_rim, &Stroke { width: 1.0, ..Default::default() }, base, item_mask);
                }
                let ch: String = it.name.chars().find(|c| !c.is_whitespace()).unwrap_or('?').to_uppercase().collect();
                let fpx = ((sz * 0.52) * dpi as f32).round().max(10.0) as i32;
                if let Some(glyph) = gfx::text_ex(&ch, Font { face: gfx::ui_face(), px: fpx, weight: 600 }, (255, 255, 255)) {
                    let gw = glyph.width() as f32 / dpi as f32;
                    let gh = glyph.height() as f32 / dpi as f32;
                    let gx = rx + (sz - gw) * 0.5;
                    let gy = ry + (sz - gh) * 0.5;
                    let gtf = base.pre_translate(gx, gy).pre_scale(1.0 / dpi as f32, 1.0 / dpi as f32);
                    pm.draw_pixmap(0, 0, glyph.as_ref(), &PixmapPaint { opacity: opacity as f32, quality: FilterQuality::Bilinear, ..Default::default() }, gtf, item_mask);
                }
            }
            if let Some(ic) = &it.icon {
                // Luminous, zero-alloc glass-shelf reflection beneath each dock icon
                if self.cfg.dock_icon_reflection && self.cfg.dock_reflection_opacity > 0.01 && opacity > 0.05 && !unclipped {
                    let bounce_fade = (1.0 - bounce / (b * 0.65).max(1.0)).clamp(0.0, 1.0);
                    let refl_alpha = (self.cfg.dock_reflection_opacity.clamp(0.0, 1.0) * opacity * bounce_fade) as f32;
                    let refl_y = plate_bottom - PAD + bounce * 0.16 + 0.3;
                    let avail_h = (plate_bottom - 0.8 - refl_y).max(0.0);
                    if refl_alpha > 0.01 && avail_h > 1.5 && ic.width() > 0 && ic.height() > 0 {
                        let persp_y = 0.78f64;
                        let src_dip = (avail_h / persp_y).min(it.size * 0.45);
                        let step: usize = if ic.width() > 72 { 2 } else { 1 };
                        let iw = ic.width() as usize;
                        let ih = ic.height() as usize;
                        let rw = (iw / step).max(1) as u32;
                        let src_rows = ((src_dip / it.size) * ih as f64).ceil().clamp(1.0, ih as f64) as usize;
                        let rh = (src_rows / step).max(1) as u32;
                        if self.refl_scratch.as_ref().is_none_or(|p| p.width() != rw || p.height() != rh) {
                            self.refl_scratch = Pixmap::new(rw, rh);
                        }
                        if let Some(refl_pm) = self.refl_scratch.as_mut() {
                            let src_data = ic.data();
                            let dst_data = refl_pm.data_mut();
                            let denom = rh as f32;
                            let rwu = rw as usize;
                            for ry in 0..rh as usize {
                                let sy = ih.saturating_sub(1 + ry * step);
                                let t = (1.0 - (ry as f32 + 0.5) / denom).clamp(0.0, 1.0);
                                // Bright, translucent glass falloff (t^1.35) so reflection stays crisp and luminous
                                let k = ((t.powf(1.35) * refl_alpha).clamp(0.0, 1.0) * 256.0).round() as u32;
                                let s_row = &src_data[sy * iw * 4..(sy + 1) * iw * 4];
                                let d_row = &mut dst_data[ry * rwu * 4..(ry + 1) * rwu * 4];
                                if step == 1 {
                                    for i in 0..rwu * 4 {
                                        d_row[i] = ((s_row[i] as u32 * k) >> 8) as u8;
                                    }
                                } else {
                                    for rx in 0..rwu {
                                        let si = rx * step * 4;
                                        let di = rx * 4;
                                        d_row[di] = ((s_row[si] as u32 * k) >> 8) as u8;
                                        d_row[di + 1] = ((s_row[si + 1] as u32 * k) >> 8) as u8;
                                        d_row[di + 2] = ((s_row[si + 2] as u32 * k) >> 8) as u8;
                                        d_row[di + 3] = ((s_row[si + 3] as u32 * k) >> 8) as u8;
                                    }
                                }
                            }
                            let sx = (it.size / rw as f64) as f32;
                            let sy = ((it.size / ih as f64) * step as f64 * persp_y) as f32;
                            let rtf = base
                                .pre_translate(ix as f32, refl_y as f32)
                                .pre_scale(sx, sy);
                            let rpp = PixmapPaint {
                                opacity: 1.0,
                                quality: FilterQuality::Bilinear,
                                ..Default::default()
                            };
                            pm.draw_pixmap(0, 0, refl_pm.as_ref(), &rpp, rtf, item_mask);
                        }
                    }
                }
                // Soft multi-layer drop shadow under each dock icon (toggleable + scaled by DockShadowDepth, 0 extra RAM)
                let sh_str = if self.cfg.dock_icon_shadow { self.cfg.dock_shadow_depth.clamp(0.0, 2.0) } else { 0.0 };
                if sh_str > 0.05 && opacity > 0.05 {
                    let mut sp = Paint::default();
                    sp.anti_alias = true;
                    let sz = it.size;
                    // 2 soft diffused squircle layers tucked cleanly behind the icon silhouette
                    for (dy, pad, a_base) in [(0.075, 0.06, 26.0), (0.045, 0.09, 36.0)] {
                        let sw = (sz * (1.0 - 2.0 * pad)) as f32;
                        let sh = (sz * (1.0 - 2.0 * pad)) as f32;
                        let sx = (ix + sz * pad) as f32;
                        let sy = (iy + sz * (pad + dy)) as f32;
                        let sr = (sw * 0.24).max(2.0);
                        if let Some(rp) = gfx::rrect(sx, sy, sw, sh, sr) {
                            let al = (a_base * sh_str.min(1.4) * opacity).round().clamp(0.0, 90.0) as u8;
                            sp.set_color(Color::from_rgba8(0, 0, 0, al));
                            pm.fill_path(&rp, &sp, FillRule::Winding, base, item_mask);
                        }
                    }
                    // Subtle grounding contact shadow right under the icon's bottom edge
                    let cw = (sz * 0.68) as f32;
                    let ch = (sz * 0.11).max(3.0) as f32;
                    let cx = (ix + (sz - cw as f64) * 0.5) as f32;
                    let cy = (iy + sz * 0.91) as f32;
                    if let Some(cp) = gfx::rrect(cx, cy, cw, ch, ch * 0.5) {
                        let al = (34.0 * sh_str.min(1.4) * opacity).round().clamp(0.0, 85.0) as u8;
                        sp.set_color(Color::from_rgba8(0, 0, 0, al));
                        pm.fill_path(&cp, &sp, FillRule::Winding, base, item_mask);
                    }
                }
                let s = (it.size / ic.height() as f64) as f32;
                let tf = base.pre_translate(ix as f32, iy as f32).pre_scale(s, s);
                let pp = PixmapPaint { opacity: opacity as f32, quality: FilterQuality::Bilinear, ..Default::default() };
                pm.draw_pixmap(0, 0, ic.as_ref().as_ref(), &pp, tf, item_mask);
            }
            let a = it.dot * it.presence;
            if a > 0.01 {
                // macOS: a small light dot on dark glass, a dark one on light glass
                if let Some(c) = PathBuilder::from_circle((ix + it.size / 2.0) as f32, (plate_bottom - 3.5) as f32, 2.2) {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    if festive {
                        // Christmas: fairy lights in red, green and gold along the dock (BGRA)
                        let (b, g, r) = [(0x3A, 0x3A, 0xE8), (0x58, 0xB8, 0x2E), (0x40, 0xC4, 0xF5)][idx % 3];
                        paint.set_color(Color::from_rgba8(b, g, r, (0xF0 as f64 * a) as u8));
                    } else if it.dot_dark {
                        paint.set_color(Color::from_rgba8(0x22, 0x1C, 0x1C, (0xC0 as f64 * a) as u8));
                    } else {
                        paint.set_color(Color::from_rgba8(0xF2, 0xF2, 0xF2, (0xE0 as f64 * a) as u8));
                    }
                    pm.fill_path(&c, &paint, FillRule::Winding, base, item_mask);
                }
            }
            if it.badge > 0 {
                badges_to_draw.push((idx, ix, iy, opacity, unclipped));
            }
        }

        // badges over every icon (a neighbour's corner overlaps them), under the label
        for (idx, ix, iy, op, unclipped) in badges_to_draw {
            let it = &self.items[idx];
            let Some((_, txt)) = &it.badge_text else { continue };
            let item_mask = if unclipped { None } else { mask_ref };
            let s = it.size / b; // scaled with the icon
            let h = badge_h * s;
            let text_scale = s / self.cfg.magnify; // text was rasterized for the fully magnified size
            let (tw, th) = (txt.width() as f64 / dpi * text_scale, txt.height() as f64 / dpi * text_scale);
            let bw = (tw + 2.0 * 0.26 * h).max(h);
            let bx = ix + it.size * 0.94 - bw * 0.72;
            let by = iy + it.size * 0.05 - h * 0.32;
            if let Some(pill) = gfx::rrect(bx as f32, by as f32, bw as f32, h as f32, (h / 2.0) as f32) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                // soft shadow: a slightly bigger, faint dark pill one pixel down
                if let Some(sh) = gfx::rrect((bx - 0.5) as f32, (by + 0.5) as f32, (bw + 1.0) as f32, (h + 1.0) as f32, (h / 2.0 + 0.5) as f32) {
                    paint.set_color(Color::from_rgba8(0, 0, 0, (0x30 as f64 * op) as u8));
                    pm.fill_path(&sh, &paint, FillRule::Winding, base, item_mask);
                }
                paint.set_color(Color::from_rgba8(0x30, 0x3B, 0xFF, (255.0 * op) as u8)); // macOS system red
                pm.fill_path(&pill, &paint, FillRule::Winding, base, item_mask);
            }
            let tx = bx + (bw - tw) / 2.0;
            let ty = by + (h - th) / 2.0 - h * 0.02;
            let k = (text_scale / dpi) as f32; // pixmap pixels → DIPs, then to the badge's scale
            let tf = base.pre_translate(tx as f32, ty as f32).pre_scale(k, k);
            let pp = PixmapPaint { opacity: op as f32, quality: FilterQuality::Bilinear, ..Default::default() };
            pm.draw_pixmap(0, 0, txt.as_ref(), &pp, tf, item_mask);
        }

        // Subtle left/right chevrons on the plate edges when more icons are hidden off-edge
        if can_left || can_right {
            let cy = pt + phgt * 0.5;
            let mut stroke = Stroke::default();
            stroke.width = 2.0;
            stroke.line_cap = LineCap::Round;
            stroke.line_join = LineJoin::Round;
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(if self.system_dark { white(0xCC) } else { Color::from_rgba8(28, 28, 28, 0xAA) });
            if can_left {
                let cx = pl + 11.5;
                let mut pb = PathBuilder::new();
                pb.move_to(cx + 3.0, cy - 6.0);
                pb.line_to(cx - 2.5, cy);
                pb.line_to(cx + 3.0, cy + 6.0);
                if let Some(p) = pb.finish() {
                    pm.stroke_path(&p, &paint, &stroke, base, None);
                }
            }
            if can_right {
                let cx = pl + pwid - 11.5;
                let mut pb = PathBuilder::new();
                pb.move_to(cx - 3.0, cy - 6.0);
                pb.line_to(cx + 2.5, cy);
                pb.line_to(cx - 3.0, cy + 6.0);
                if let Some(p) = pb.finish() {
                    pm.stroke_path(&p, &paint, &stroke, base, None);
                }
            }
        }

        // tooltip label above the hovered icon; fades out where it was
        if let (Some(i), Some((_, txt))) = (self.hovered, &self.label) {
            let it = &self.items[i];
            let (lw, lh) = (txt.width() as f64 / dpi + 22.0, txt.height() as f64 / dpi + 10.0);
            let lx = (it.x + it.size * it.wide / 2.0 - lw / 2.0).clamp(4.0, (self.win_w - lw - 4.0).max(4.0));
            self.label_at = (lx, plate_bottom - PAD - it.size - lh - 10.0, lw, lh);
        }
        if self.label_alpha > 0.01 {
            if let Some((_, txt)) = &self.label {
                let (lx, ly, lw, lh) = self.label_at;
                let la = self.label_alpha;
                if let Some(bg) = gfx::rrect(lx as f32, ly as f32, lw as f32, lh as f32, 7.0) {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(Color::from_rgba8(0x2A, 0x26, 0x26, (0xD8 as f64 * la) as u8));
                    pm.fill_path(&bg, &paint, FillRule::Winding, base, None);
                    paint.set_color(white((0x40 as f64 * la) as u8));
                    pm.stroke_path(&bg, &paint, &Stroke { width: 0.8, ..Default::default() }, base, None);
                }
                let tf = Transform::from_translate(((lx + 11.0) * dpi).round() as f32, ((ly + 5.0 + slide) * dpi).round() as f32);
                pm.draw_pixmap(0, 0, txt.as_ref(), &PixmapPaint { opacity: la as f32, ..Default::default() }, tf, None);
            }
        }

        if self.cfg.festive() && self.cfg.snow {
            self.snow.draw_flakes(&mut pm, base, self.win_h as f32, !self.system_dark);
        }
        }
        if let Some(o) = &over {
            gfx::over_sparse(pm.data_mut(), o.data());
        }
        self.over = over;
        surface.present(self.hwnd, (win_x * dpi).round() as i32, (win_y * dpi).round() as i32);
    }

    // -------------------------------------------------------------- events

    pub fn on_foreground(&mut self, h: HWND) {
        if !h.0.is_null() {
            self.last_app = h;
            self.update_badges();
        }
    }

    pub fn handle(&mut self, e: DockEv) -> Option<Act> {
        match e {
            DockEv::Wake => self.wake(),
            DockEv::Down => self.on_down(),
            DockEv::Up => return self.on_up(),
            DockEv::RightUp => return self.context_menu(),
            DockEv::Wheel(delta) => self.on_wheel(delta),
            DockEv::CaptureLost => self.on_capture_lost(),
            DockEv::Refresh => {
                self.glass_tick();
                let dark = crate::sysctl::system_dark();
                if self.system_dark != dark {
                    self.system_dark = dark;
                    self.drawn.clear();
                    self.wake();
                }
                if self.display.primary && self.cfg.hide_taskbar {
                    taskbar::keep_hidden();
                }
                if !self.hidden {
                    crate::ensure_no_activate(self.hwnd);
                    self.refresh(false);
                    // safety net for window changes no event told us about
                    ev(self.hwnd, DockEv::BackdropRecheck);
                }
            }
            DockEv::Toasts => self.poll_toasts(),
            DockEv::DragFiles(on) => {
                self.drag_files = on;
                if !on {
                    crate::dropfiles::set_zones(self.hwnd, Vec::new());
                }
                self.wake();
            }
            DockEv::DropFiles(files, x, y) => self.drop_files(&files, x, y),
            DockEv::FanPick(v) => {
                let h = HWND(v as *mut _);
                if !unsafe { IsWindow(h) }.as_bool() {
                    return None;
                }
                // a minimized one comes back out of the icon with the genie; one on screen just comes forward
                if unsafe { IsIconic(h) }.as_bool() {
                    return Some(Act::Restore { front: h, minimized: vec![h] });
                }
                shell::activate(h);
            }
            DockEv::PreviewCheck => {
                self.preview_timer = false;
                self.wake();
            }
            DockEv::GlassCold => {
                self.glass_tick();
                self.over = None;
                gfx::trim_working_set();
            }
            DockEv::Edge => {
                if !self.hidden && ((self.hide > 0.0 && self.at_bottom_edge()) || (self.hide < 1.0 && !self.awake)) {
                    self.wake();
                }
            }
            DockEv::Wallpaper => {
                // Windows says so as the new wallpaper starts to fade in: what is drawn now is still mostly the
                // old one, so look again a few times while it settles
                gfx::forget_desktop();
                self.load_frost();
                self.wall_settle = 4;
                unsafe { SetTimer(self.hwnd, TIMER_WALLPAPER_SETTLE, 700, None) };
            }
            DockEv::WallpaperSettle => {
                gfx::forget_desktop();
                let _ = self.reload_frost_if_changed();
                self.wall_settle = self.wall_settle.saturating_sub(1);
                if self.wall_settle == 0 {
                    unsafe { let _ = KillTimer(self.hwnd, TIMER_WALLPAPER_SETTLE); }
                }
            }
            DockEv::WallpaperTick => {}
            DockEv::WallpaperCheck => {
                // a render of the desktop takes ~40 ms: not while the dock is animating, or hidden
                if !self.hidden && !self.awake && self.reload_frost_if_changed() {
                    // the desktop changed without a word (slideshow, Spotlight): tell the menu bar and widgets,
                    // and the other docks, as Windows would have
                    tell_wallpaper_changed(self.hwnd);
                }
            }
            DockEv::Backdrop(layout) => {
                if layout {
                    self.bd_due.1 = true;
                } else {
                    self.bd_due.0 = true;
                }
                let wait = self.bd_last + 1.0 / BACKDROP_FPS - self.clock.elapsed().as_secs_f64();
                if wait <= 0.0 {
                    self.backdrop_tick();
                } else if !self.bd_timer {
                    // until the timer fires, the capture thread posts nothing more (its pending flag stays set)
                    self.bd_timer = true;
                    unsafe { SetTimer(self.hwnd, TIMER_BACKDROP, (wait * 1000.0).ceil() as u32, None) };
                }
            }
            DockEv::BackdropRecheck => {
                if let Some(b) = self.backdrop.as_mut().filter(|_| self.cfg.live_glass && self.cfg.dock_glass_plate) {
                    if !self.hidden && b.update(b.region()) {
                        self.backdrop_gen += 1;
                        self.wake();
                    }
                }
            }
            DockEv::BackdropTick => {
                self.bd_timer = false;
                self.backdrop_tick();
            }
            DockEv::BackdropReady => {
                if let Some(b) = self.backdrop.as_mut().filter(|_| self.cfg.live_glass && self.cfg.dock_glass_plate) {
                    if b.take() && !self.hidden {
                        self.backdrop_gen += 1;
                        self.wake();
                    }
                }
            }
            DockEv::Flash(h) => self.wants_attention(HWND(h as *mut _)),
            // Windows sends a burst while monitors come and go: settle first
            DockEv::DisplayChanged => unsafe {
                SetTimer(self.hwnd, TIMER_DISPLAY, 400, None);
            },
            DockEv::DisplaySettled => {
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_DISPLAY);
                }
                self.apply_display();
            }
            DockEv::AppBar(ABN_POSCHANGED, _) => {
                if self.should_reserve() {
                    self.reserve();
                }
            }
            DockEv::AppBar(ABN_FULLSCREENAPP, _) => return Some(Act::Fullscreen),
            DockEv::AppBar(..) => {}
        }
        None
    }
}

/// What the shell worker found for the Trash and Downloads tiles.
#[derive(Default)]
struct ShellTiles {
    gen: u64,
    downloads: Option<String>,
    downloads_icon: Option<Pixmap>,
    trash_icon: Option<Pixmap>,
}

struct TileState {
    /// (configured Downloads folder, icon px) of the last request
    key: Option<(Option<String>, u32)>,
    busy: bool,
    done: Option<Instant>,
    last: Option<ShellTiles>,
}

static TILES: Mutex<TileState> = Mutex::new(TileState { key: None, busy: false, done: None, last: None });

/// The Trash and Downloads tiles, resolved on a worker thread. The Downloads folder can be on a drive that is gone or
/// on a network share, where even the existence check stalls for seconds, and the dock's refresh runs on the UI
/// thread every 700 ms: that froze 0.6.3 on 6 Dec 2026 (hang.log: Dock::refresh → Path::is_dir). A new lookup starts
/// when the last answer is older than `max_age` or was for another folder or icon size, never two at once, so a
/// stuck one only keeps the old answer. Returns the newest answer when it is newer than `seen`. `wait` (the first
/// refresh) waits up to 300 ms so the tiles are there from the start.
fn shell_tiles(configured: Option<String>, px: u32, max_age: Duration, seen: u64, wait: bool) -> Option<ShellTiles> {
    let lock = || TILES.lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut t = lock();
        let key = (configured.clone(), px);
        let stale = t.key.as_ref() != Some(&key) || t.done.is_none_or(|d| d.elapsed() >= max_age);
        if stale && !t.busy {
            t.busy = true;
            t.key = Some(key);
            // each part is published as soon as it is known, so a stalled Downloads drive cannot hold up the Trash
            fn publish(f: impl FnOnce(&mut ShellTiles)) {
                let mut t = TILES.lock().unwrap_or_else(|e| e.into_inner());
                let mut l = t.last.take().unwrap_or_default();
                l.gen += 1;
                f(&mut l);
                t.last = Some(l);
            }
            std::thread::spawn(move || {
                let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
                let trash_icon = shell::icon(TRASH, px);
                publish(|l| l.trash_icon = trash_icon);
                let downloads = configured.filter(|d| std::path::Path::new(d).is_dir()).or_else(downloads_dir);
                let downloads_icon = downloads.as_deref().and_then(|d| shell::icon(d, px));
                publish(|l| {
                    l.downloads = downloads;
                    l.downloads_icon = downloads_icon;
                });
                let mut t = TILES.lock().unwrap_or_else(|e| e.into_inner());
                t.busy = false;
                t.done = Some(Instant::now());
            });
        }
    }
    let end = Instant::now() + Duration::from_millis(if wait { 300 } else { 0 });
    loop {
        {
            let t = lock();
            if !t.busy || Instant::now() >= end {
                let l = t.last.as_ref().filter(|l| l.gen != seen)?;
                return Some(ShellTiles { gen: l.gen, downloads: l.downloads.clone(), downloads_icon: l.downloads_icon.clone(), trash_icon: l.trash_icon.clone() });
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Makes the next refresh look the tiles up again (after emptying the Recycle Bin).
fn shell_tiles_stale() {
    TILES.lock().unwrap_or_else(|e| e.into_inner()).done = None;
}

/// The user's Downloads folder (FOLDERID_Downloads, so a moved folder is found too).
fn downloads_dir() -> Option<String> {
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KNOWN_FOLDER_FLAG(0), None) {
            let s = p.to_string().ok();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const std::ffi::c_void));
            if let Some(s) = s.filter(|s| std::path::Path::new(s).is_dir()) {
                return Some(s);
            }
        }
        let s = format!("{}\\Downloads", std::env::var("USERPROFILE").ok()?);
        std::path::Path::new(&s).is_dir().then_some(s)
    }
}

/// Whether the running dot centred at (cx, cy) should be dark, from the glass under it in a BGRA premultiplied
/// buffer w x h (a 3-row band 2r+1 wide). None where nothing opaque is under it. ~0.49 is where both dots stand
/// out equally; the gap around it (was_dark) keeps a dot from flickering over a moving backdrop.
fn dot_dark_on(px: &[u8], w: i32, h: i32, cx: i32, cy: i32, r: i32, was_dark: bool) -> Option<bool> {
    let (mut sum, mut n) = (0.0, 0);
    for y in (cy - 1).max(0)..=(cy + 1).min(h - 1) {
        for x in (cx - r).max(0)..=(cx + r).min(w - 1) {
            let i = (y * w + x) as usize * 4;
            let a = px[i + 3] as f64;
            if a >= 128.0 {
                sum += (0.0722 * px[i] as f64 + 0.7152 * px[i + 1] as f64 + 0.2126 * px[i + 2] as f64) / a;
                n += 1;
            }
        }
    }
    let l = (n > 0).then(|| sum / n as f64)?;
    Some(if was_dark { l > 0.45 } else { l > 0.53 })
}



#[cfg(test)]
mod dot_tests {
    #[test]
    fn running_dot_follows_the_glass_under_it() {
        let (w, h) = (40, 10);
        let fill = |b: u8, g: u8, r: u8, a: u8| (0..w * h).flat_map(|_| [b, g, r, a]).collect::<Vec<u8>>();
        let dark = |px: &[u8], was| super::dot_dark_on(px, w, h, 20, 5, 3, was);
        // light glass (issue #8: a pale wallpaper) gets the dark dot, dark glass the light one
        assert_eq!(dark(&fill(235, 235, 235, 255), false), Some(true));
        assert_eq!(dark(&fill(30, 30, 30, 255), true), Some(false));
        // premultiplied: half-transparent white still reads as white
        assert_eq!(dark(&fill(128, 128, 128, 128), false), Some(true));
        // green weighs most (BGRA): bright green is light, bright blue is not
        assert_eq!(dark(&fill(0, 220, 0, 255), false), Some(true));
        assert_eq!(dark(&fill(220, 0, 0, 255), false), Some(false));
        // mid grey near the switch point keeps whatever it was
        assert_eq!(dark(&fill(126, 126, 126, 255), true), Some(true));
        assert_eq!(dark(&fill(126, 126, 126, 255), false), Some(false));
        // nothing opaque under it: no opinion
        assert_eq!(dark(&fill(0, 0, 0, 0), false), None);
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive Windows desktop with an extended display"]
    fn secondary_window_lands_on_its_monitor() {
        use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
        use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); }
        let screens = crate::display::secondary();
        assert!(!screens.is_empty(), "connect a second monitor in Extend mode");
        for screen in screens {
            let hwnd = create_window();
            let mut cfg = Config::default();
            cfg.auto_hide = true;
            let mut dock = Dock::new(hwnd, cfg, screen);
            // Render while hidden (never show, register an AppBar or change user settings).
            dock.fit_window();
            dock.frame();
            let mut rect = windows::Win32::Foundation::RECT::default();
            unsafe { GetWindowRect(hwnd, &mut rect).unwrap(); }
            let actual = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
            assert_eq!(actual, screen.id);
            assert_eq!(rect.bottom, screen.rect.bottom);
            assert!(((rect.left + rect.right) - (screen.rect.left + screen.rect.right)).abs() <= 2);
            unsafe { DestroyWindow(hwnd).unwrap(); }
        }
    }
}

#[cfg(test)]
mod item_identity_tests {
    use super::{best_pinned_match, launcher_of, Item};
    use crate::shell::AppWindow;
    use windows::Win32::Foundation::HWND;

    fn item(key: &str, aumid: Option<&str>, exe: Option<&str>) -> Item {
        let mut item = Item::new(key.to_string(), key.to_string(), None, 1.0);
        item.aumid = aumid.map(str::to_string);
        item.exe = exe.map(str::to_string);
        if key.ends_with("brave-default") { item.profile_directory = Some("Default".into()); }
        if key.ends_with("brave-work") { item.profile_directory = Some("Profile 1".into()); }
        item
    }

    fn window(aumid: Option<&str>, exe: Option<&str>) -> AppWindow {
        AppWindow {
            hwnd: HWND::default(), pid: 1,
            exe: exe.map(str::to_string), aumid: aumid.map(str::to_string), window_aumid: aumid.map(str::to_string), profile_directory: None, title: String::new(),
        }
    }

    #[test]
    fn window_aumid_beats_shared_process_executable() {
        let items = [
            item("pin:brave-default", Some("Brave.Default"), Some(r"C:\\Brave\\brave.exe")),
            item("pin:brave-work", Some("Brave.Work"), Some(r"C:\\Brave\\brave.exe")),
        ];
        let mut work = window(Some("Brave.Default"), Some(r"C:\\Brave\\brave.exe"));
        work.window_aumid = Some("Brave.Default".into());
        work.profile_directory = Some("Profile 1".into());
        assert_eq!(best_pinned_match(&items, &work), Some(1));
        let mut default = window(Some("Brave.Default"), Some(r"C:\\Brave\\brave.exe"));
        default.profile_directory = Some("Default".into());
        assert_eq!(best_pinned_match(&items, &default), Some(0));
    }

    #[test]
    fn shared_executable_fallback_is_unpinned_when_identity_is_ambiguous() {
        let items = [
            item("pin:brave-default", Some("Brave.Default"), Some(r"C:\\Brave\\brave.exe")),
            item("pin:brave-work", Some("Brave.Work"), Some(r"C:\\Brave\\brave.exe")),
        ];
        assert_eq!(best_pinned_match(&items, &window(None, Some(r"C:\\Brave\\brave.exe"))), None);
    }

    #[test]
    fn profile_match_requires_same_executable_and_unambiguous_profile() {
        let mut different_app = window(None, Some(r"C:\\Other\\app.exe"));
        different_app.profile_directory = Some("Profile 1".into());
        let items = [
            item("pin:brave-default", None, Some(r"C:\\Brave\\brave.exe")),
            item("pin:brave-work", None, Some(r"C:\\Brave\\brave.exe")),
        ];
        assert_eq!(best_pinned_match(&items, &different_app), None);
        let mut work = window(None, Some(r"C:\\Brave\\brave.exe"));
        work.profile_directory = Some("Profile 1".into());
        assert_eq!(best_pinned_match(&items, &work), Some(1));
    }

    #[test]
    fn launcher_fallback_still_matches_squirrel_apps() {
        assert!(launcher_of(r"C:\\App\\Update.exe", r"C:\\App\\app-1.2.3\\App.exe"));
        assert!(!launcher_of(r"C:\\App\\Update.exe", r"C:\\Other\\App.exe"));
    }
}

/// True when the physical cursor is inside `rect` (also physical screen pixels).
fn cursor_inside(rect: RECT) -> bool {
    let mut p = POINT::default();
    unsafe {
        if GetCursorPos(&mut p).is_err() {
            return false;
        }
    }
    p.x >= rect.left && p.x < rect.right && p.y >= rect.top && p.y < rect.bottom
}

/// Post the wallpaper-changed broadcast to MacDock's other windows (not `me`).
fn tell_wallpaper_changed(me: HWND) {
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::Win32::Foundation::BOOL {
        let me = HWND(l.0 as *mut _);
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if h != me && pid == windows::Win32::System::Threading::GetCurrentProcessId() {
            let _ = PostMessageW(h, WM_SETTINGCHANGE, WPARAM(SPI_SETDESKWALLPAPER), LPARAM(0));
        }
        true.into()
    }
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(me.0 as isize));
    }
}

#[cfg(test)]
mod apps_icon_tests {
    /// The drawn Apps icon as the dock shows it: target/apps_icon.png
    #[test]
    #[ignore]
    fn apps_icon_snapshot() {
        let t = crate::tile::make(&super::apps_icon().unwrap(), 128).unwrap();
        let path = format!(r"{}\target\apps_icon.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, t.width(), t.height(), t.data()));
    }
}

fn confirm_dialog(owner: HWND, question: &str) -> bool {
    let t = shell::wide(question);
    unsafe {
        MessageBoxW(owner, PCWSTR(t.as_ptr()), w!("MacDock"), MB_OKCANCEL | MB_ICONQUESTION | MB_TOPMOST) == IDOK
    }
}

/// Clean macOS-style rounded-square Power button icon drawn with tiny-skia.
fn power_icon(px: u32) -> Option<Pixmap> {
    let s = px.max(32);
    let mut pm = Pixmap::new(s, s)?;
    let sf = s as f32;
    let pad = sf * 0.06;
    let w = sf - pad * 2.0;
    let r = w * 0.23;

    // Rounded-square background tile
    let bg = gfx::rrect(pad, pad, w, w, r)?;
    let mut bg_paint = Paint::default();
    bg_paint.shader = LinearGradient::new(
        Point::from_xy(0.0, pad),
        Point::from_xy(0.0, pad + w),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(72, 76, 86, 255)),
            GradientStop::new(1.0, Color::from_rgba8(34, 37, 44, 255)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )?;
    bg_paint.anti_alias = true;
    pm.fill_path(&bg, &bg_paint, FillRule::Winding, Transform::identity(), None);

    // Subtle top rim highlight
    let mut rim_paint = Paint::default();
    rim_paint.set_color_rgba8(255, 255, 255, 42);
    rim_paint.anti_alias = true;
    let rim_stroke = Stroke { width: (sf * 0.02).max(1.0), ..Stroke::default() };
    pm.stroke_path(&bg, &rim_paint, &rim_stroke, Transform::identity(), None);

    // Power glyph: open circle arc + vertical stem
    let cx = sf * 0.5;
    let cy = sf * 0.52;
    let radius = sf * 0.22;
    let stroke_w = (sf * 0.072).max(2.0);
    let mut glyph_paint = Paint::default();
    glyph_paint.set_color_rgba8(245, 247, 250, 255);
    glyph_paint.anti_alias = true;
    let glyph_stroke = Stroke {
        width: stroke_w,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Stroke::default()
    };

    // Open ring from -45 deg (top-right gap) around to 225 deg (top-left gap)
    let mut pb = PathBuilder::new();
    let steps = 40;
    let start = -52.0_f32.to_radians();
    let end = 232.0_f32.to_radians();
    for k in 0..=steps {
        let a = start + (end - start) * (k as f32 / steps as f32);
        let x = cx + radius * a.cos();
        let y = cy + radius * a.sin();
        if k == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    if let Some(arc) = pb.finish() {
        pm.stroke_path(&arc, &glyph_paint, &glyph_stroke, Transform::identity(), None);
    }

    // Vertical stem at top center
    let mut sb = PathBuilder::new();
    sb.move_to(cx, cy - radius * 1.15);
    sb.line_to(cx, cy - radius * 0.15);
    if let Some(stem) = sb.finish() {
        pm.stroke_path(&stem, &glyph_paint, &glyph_stroke, Transform::identity(), None);
    }

    Some(pm)
}
