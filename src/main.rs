//! MacDock in Rust: dock (and, as the port goes on, menu bar and genie) on plain Win32. Every window's
//! procedure only queues events; the App below handles them and runs one frame loop paced by DwmFlush
//! that sleeps in GetMessage once nothing moves.

#![windows_subsystem = "windows"]
// the json! in config.rs writes out the whole config object: one more key than the default limit allows
#![recursion_limit = "256"]

mod backdrop;
mod badges;
mod config;
mod display;
mod dock;
mod dock_snow;
mod dropfiles;
mod fan;
mod ai_usage;
mod apps;
mod spotlight;
mod claude_oauth;
mod fly_ai;
mod fly_battery;
mod fly_beautify;
mod fly_cal;
mod fly_cc;
mod fly_notif;
mod fly_settings;
mod fly_tray;
mod launchpad;
mod lunar;
mod fly_wifi;
mod flyout;
mod genie;
mod i18n;
mod island;
mod genie_gpu;
mod gfx;
mod menu;
mod menubar;
mod power;
mod shell;
mod snow;
mod switcher;
mod sysctl;
mod taskbar;
mod tile;
mod tray;
mod update;
mod wallpaper;
mod widget_cfg;
mod widget_data;
mod widgets;
mod fly_widgets;
mod hang;
mod preview;
mod screenshot;
mod winkey;
mod wireless;
mod watchdog;

use std::cell::RefCell;

use windows::core::w;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

use config::Config;
use dock::{Act, Dock, DockEv};

pub enum Ev {
    Dock(HWND, DockEv),
    Genie(genie::GenieEv),
    /// the menu bar window it came from (the primary bar or one on another screen)
    Bar(isize, menubar::BarEv),
    /// the flyout window it came from (a closing one still sends a deactivate)
    Fly(isize, flyout::FlyEv),
    Foreground(isize),
    MinimizeStart(isize),
    MoveSizeEnd(isize),
    Settings(fly_settings::Change),
    /// Alt+Space
    Spotlight,
    Screenshot,
    Island(island::IslandEv),
    BeautifyCfg(Box<config::Config>),
}

thread_local! {
    static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
}

/// Which kind of event, for hang.log: 1 Dock .. 9 Spotlight.
fn ev_kind(e: &Ev) -> u32 {
    match e {
        Ev::Dock(..) => 1,
        Ev::Genie(_) => 2,
        Ev::Bar(..) => 3,
        Ev::Fly(..) => 4,
        Ev::Foreground(_) => 5,
        Ev::MinimizeStart(_) => 6,
        Ev::MoveSizeEnd(_) => 7,
        Ev::Settings(_) => 8,
        Ev::Spotlight => 9,
        Ev::Screenshot => 11,
        Ev::Island(_) => 10,
        Ev::BeautifyCfg(_) => 12,
    }
}

pub fn push(e: Ev) {
    EVENTS.with(|q| q.borrow_mut().push(e));
}

/// Our windows must never take focus from the user's app; a menu may have lifted the flag.
pub fn ensure_no_activate(h: HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        if ex & WS_EX_NOACTIVATE.0 as isize == 0 {
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
        }
    }
}

const EVENT_SYSTEM_FOREGROUND: u32 = 3;
const EVENT_SYSTEM_MOVESIZEEND: u32 = 0xB;
const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x16;
const WINEVENT_SKIPOWNPROCESS: u32 = 2;

unsafe extern "system" fn on_win_event(_: HWINEVENTHOOK, ev: u32, h: HWND, obj: i32, _: i32, _: u32, _: u32) {
    if obj != 0 || h.0.is_null() {
        return;
    }
    match ev {
        EVENT_SYSTEM_FOREGROUND => push(Ev::Foreground(h.0 as isize)),
        EVENT_SYSTEM_MINIMIZESTART => push(Ev::MinimizeStart(h.0 as isize)),
        EVENT_SYSTEM_MOVESIZEEND => push(Ev::MoveSizeEnd(h.0 as isize)),
        _ => {}
    }
}

struct App {
    dock: Dock,
    secondary: Vec<Dock>,
    wallpaper: wallpaper::Slideshow,
    genie: Option<genie::Genie>,
    bar: Option<menubar::MenuBar>,
    island: Option<island::Island>,
    /// the menu bar on every other screen; they draw the state the main bar sampled
    secondary_bars: Vec<menubar::MenuBar>,
    fly: Option<flyout::Flyout>,
    /// which bar a flyout is open under (dropped under the main bar when nothing says otherwise)
    fly_bar: Option<isize>,
    /// the Settings window, which lives beside the drop-down flyouts
    win: Option<flyout::Flyout>,
    /// the window in win is Edit Widgets, not Settings
    win_widgets: bool,
    fullscreen: bool,
    explorer_pid: Option<u32>,
    /// menu bar, widgets, Alt+Tab, Claude login as this process started them (changing them needs a restart)
    started: [bool; 4],
}

impl App {
    fn awake(&self) -> bool {
        self.dock.awake
            || self.secondary.iter().any(|d| d.awake)
            || self.genie.as_ref().is_some_and(|g| g.busy())
            || self.fly.as_ref().is_some_and(|f| f.animating())
            || self.win.as_ref().is_some_and(|f| f.animating())
            || self.island.as_ref().is_some_and(|i| i.awake())
    }

    /// The dock icon a window belongs to, in screen pixels.
    fn icon_for(&mut self, h: HWND, source: Option<HWND>) -> genie::R {
        use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
        let mon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
        let dock = self.secondary.iter_mut().find(|d| source.map_or(d.display.id == mon, |src| d.hwnd == src)).unwrap_or(&mut self.dock);
        let (x, y, w, hh) = dock.icon_rect_for(h);
        let d = dock.dpi;
        genie::R { x: x * d, y: y * d, w: w * d, h: hh * d }
    }

    /// Show desktop (Win+D, the three-finger swipe down) lifts the desktop window into the topmost band,
    /// above topmost windows that were lower in it: dock, menu bar and widgets vanish and only the wallpaper
    /// is left. Put ours back on top of it while the desktop is up, and the widgets back down after.
    fn keep_over_desktop(&mut self, fg: HWND) {
        let up = is_desktop(fg) && desktop_raised();
        unsafe {
            if up {
                let f = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                for d in std::iter::once(&self.dock).chain(&self.secondary) {
                    let _ = SetWindowPos(d.hwnd, HWND_TOPMOST, 0, 0, 0, 0, f);
                }
                if let Some(b) = self.bar.as_ref() {
                    let _ = SetWindowPos(b.hwnd, HWND_TOPMOST, 0, 0, 0, 0, f);
                }
                if let Some(isl) = self.island.as_ref() {
                    let _ = SetWindowPos(isl.hwnd, HWND_TOPMOST, 0, 0, 0, 0, f);
                }
                for b in &self.secondary_bars {
                    let _ = SetWindowPos(b.hwnd, HWND_TOPMOST, 0, 0, 0, 0, f);
                }
            }
        }
        widgets::set_raised(up);
    }

    /// Returns false to quit.
    fn act(&mut self, a: Act, source: HWND) -> bool {
        match a {
            Act::Quit => return false,
            Act::OpenSettings => self.open_settings(),
            Act::OpenBeautify => self.open_beautify(),
            Act::OpenLaunchpad => self.open_launchpad(),
            Act::Fullscreen => self.update_fullscreen(),
            Act::Minimize { fg, wins } => {
                let icon = self.icon_for(fg, Some(source));
                match self.genie.as_mut() {
                    Some(g) => g.minimize_from_dock(fg, wins, icon),
                    None => genie::minimize_all(&wins),
                }
            }
            Act::Restore { front, minimized } => {
                let icon = self.icon_for(front, Some(source));
                match self.genie.as_mut() {
                    Some(g) => g.restore(front, minimized, icon),
                    None => genie::restore_async(front, minimized),
                }
            }
        }
        true
    }

    fn update_maximized(&mut self) {
        let on_primary = self.dock.config().auto_hide_when_maximized && window_maximized_on(self.dock.display.id);
        self.dock.set_maximized_covered(on_primary);
        for d in &mut self.secondary {
            let on = d.config().auto_hide_when_maximized && window_maximized_on(d.display.id);
            d.set_maximized_covered(on);
        }
    }

    fn update_fullscreen(&mut self) {
        let full_rect = foreground_fullscreen_rect();
        let full = full_rect.is_some();
        for d in &mut self.secondary {
            d.set_fullscreen_hidden(full);
        }
        // the menu bars, screen by screen: one game leaves the other screens' bars in place
        for b in &mut self.secondary_bars {
            b.set_hidden(full_rect == Some(b.monitor_rect()));
        }
        let on = full_rect == Some(self.dock.display.rect);
        if on != self.fullscreen {
            self.fullscreen = on;
            self.dock.set_fullscreen_hidden(on);
            if let Some(g) = self.genie.as_mut() {
                g.pause(on); // game mode: nothing of ours in the input path
            }
            ai_usage::set_paused(on);
            snow::pause(on);
            screenshot::set_paused(on);
            widgets::pause(on);
            if let Some(b) = self.bar.as_mut() {
                b.set_hidden(on);
            }
            if let Some(isl) = self.island.as_mut() {
                isl.set_hidden(on);
            }
            if on && self.genie.is_none() {
                // Genie's pause(true) already drops the device; without Genie, only ask the driver to
                // reclaim what it can
                gfx::trim_ui_d3d();
            }
            if !on {
                taskbar::keep_hidden(); // Explorer re-shows it as the fullscreen app leaves
            }
        }
        self.update_maximized();
        // the same refresh asks whether a maximized window sits under the bar (its solid mode, if on)
        if let Some(b) = self.bar.as_mut() {
            b.poll_covered();
        }
        for b in &mut self.secondary_bars {
            b.poll_covered();
        }
        self.mirror_bars();
    }

    fn close_flyout(&mut self) {
        let was_notif = self.fly.as_ref().is_some_and(|f| f.kind == menubar::Extra::Notifications);
        if let Some(mut f) = self.fly.take() {
            f.close();
        }
        self.for_each_bar(|b| {
            b.set_open_extra(None);
            if was_notif {
                b.refresh_notif_badge();
            }
        });
        self.fly_bar = None;
    }

    /// Open a menu bar extra under the button ending at `right_px` of the bar window `owner`, or close it if it is
    /// the one open. All in screen px: a bar on another monitor sits at that screen's origin.
    fn toggle_flyout(&mut self, kind: menubar::Extra, right_px: i32, top_px: i32, dpi: f64, owner: isize) {
        let same = self.fly.as_ref().is_some_and(|f| f.kind == kind) && self.fly_bar == Some(owner);
        self.close_flyout();
        if same {
            return;
        }
        let content: Box<dyn flyout::Content> = match kind {
            menubar::Extra::Battery => Box::new(fly_battery::BatteryFly::new()),
            menubar::Extra::Wifi => Box::new(fly_wifi::WifiFly::new()),
            menubar::Extra::ControlCenter => Box::new(fly_cc::ControlCenter::new()),
            menubar::Extra::Tray => Box::new(fly_tray::TrayFly::new()),
            menubar::Extra::Ai => Box::new(fly_ai::AiFly::new()),
            menubar::Extra::Calendar => Box::new(fly_cal::CalFly::new()),
            menubar::Extra::Notifications => Box::new(fly_notif::NotifFly::new()),
            menubar::Extra::Settings => return self.open_settings(),
            menubar::Extra::Launchpad => self.all_apps(),
            menubar::Extra::Spotlight => Box::new(spotlight::Spotlight::new(!self.dock.config().reduce_motion)),
        };
        let h = HWND(owner as *mut _);
        let Some(b) = self.bar_mut(h) else { return };
        b.set_open_extra(Some(kind));
        let top = top_px + if kind.centred() { (40.0 * dpi) as i32 } else { 0 };
        self.fly_bar = Some(owner);
        self.fly = Some(flyout::Flyout::open(kind, content, right_px, top, dpi));
    }

    /// Where the main bar's button for `e` sits in screen px: (window, right edge, the bar's bottom, dpi).
    fn extra_anchor(&self, e: menubar::Extra) -> Option<(isize, i32, i32, f64)> {
        let b = self.bar.as_ref()?;
        let (_, r) = b.extra_span(e)?;
        let (ox, oy) = b.origin();
        Some((b.hwnd.0 as isize, ox + r, oy + b.bottom_px(), b.dpi()))
    }

    fn bar_mut(&mut self, h: HWND) -> Option<&mut menubar::MenuBar> {
        if self.bar.as_ref().is_some_and(|b| b.hwnd == h) {
            return self.bar.as_mut();
        }
        self.secondary_bars.iter_mut().find(|b| b.hwnd == h)
    }

    /// Every menu bar, the main one first.
    fn for_each_bar(&mut self, mut f: impl FnMut(&mut menubar::MenuBar)) {
        if let Some(b) = self.bar.as_mut() {
            f(b);
        }
        for b in &mut self.secondary_bars {
            f(b);
        }
    }

    /// Hand the state the main bar sampled to the other screens' bars (no polling of their own).
    fn mirror_bars(&mut self) {
        if self.secondary_bars.is_empty() {
            return;
        }
        let Some(src) = self.bar.as_ref() else { return };
        let st = src.state();
        for b in &mut self.secondary_bars {
            b.apply_state(&st);
        }
    }

    /// Give every other screen its own menu bar (or take it away), following the display list.
    fn reconcile_bars(&mut self) {
        if self.bar.is_none() {
            for mut b in self.secondary_bars.drain(..) {
                b.shutdown();
            }
            return;
        }
        let want = display::secondary();
        self.secondary_bars.retain_mut(|b| {
            if let Some(d) = want.iter().find(|d| d.id == b.display().id) {
                if b.display() != *d {
                    b.apply_display(*d);
                }
                true
            } else {
                b.shutdown();
                false
            }
        });
        let (solid, reduce) = {
            let c = self.dock.config();
            (c.menu_bar_solid, c.reduce_motion)
        };
        for d in want {
            if self.secondary_bars.iter().any(|b| b.display().id == d.id) {
                continue;
            }
            let mut b = menubar::MenuBar::new_secondary(menubar::create_window(), d);
            b.set_solid_option(solid);
            b.set_reduce_motion(reduce);
            b.set_auto_hide(self.dock.config().menu_bar_auto_hide);
            b.start_secondary();
            self.secondary_bars.push(b);
        }
        self.mirror_bars();
    }

    /// The Settings panel, centred near the top of the screen. It stays up until closed with Esc or a click
    /// outside, so the dock can be watched while sliders move.
    fn open_settings(&mut self) {
        if let Some(w) = self.win.as_mut().filter(|_| !self.win_widgets) {
            return w.raise();
        }
        if let Some(mut w) = self.win.take() {
            w.close();
        }
        self.win_widgets = false;
        self.close_flyout();
        let mut s = fly_settings::Settings::new(self.dock.config());
        s.set_started(self.started);
        let (top, dpi) = match self.bar.as_ref() {
            Some(b) => (b.bottom_px() + (40.0 * b.dpi()) as i32, b.dpi()),
            None => ((80.0 * self.dock.dpi) as i32, self.dock.dpi),
        };
        self.win = Some(flyout::Flyout::open(menubar::Extra::Settings, Box::new(s), 0, top, dpi));
    }

    /// Edit Widgets, in the window slot Settings uses (one of the two at a time).
    fn open_widget_editor(&mut self, sel: usize) {
        if let Some(w) = self.win.as_mut().filter(|_| self.win_widgets) {
            return w.raise();
        }
        if let Some(mut w) = self.win.take() {
            w.close();
        }
        self.close_flyout();
        let (top, dpi) = match self.bar.as_ref() {
            Some(b) => (b.bottom_px() + (40.0 * b.dpi()) as i32, b.dpi()),
            None => ((80.0 * self.dock.dpi) as i32, self.dock.dpi),
        };
        let content = Box::new(fly_widgets::EditWidgets::new(sel));
        self.win = Some(flyout::Flyout::open(menubar::Extra::Settings, content, 0, top, dpi));
        self.win_widgets = true;
    }

    /// Dock Beautification popover (Glass / Lively), in the window slot.
    fn open_beautify(&mut self) {
        if let Some(mut w) = self.win.take() {
            w.close();
        }
        self.close_flyout();
        let (top, dpi) = match self.bar.as_ref() {
            Some(b) => (b.bottom_px() + (40.0 * b.dpi()) as i32, b.dpi()),
            None => ((80.0 * self.dock.dpi) as i32, self.dock.dpi),
        };
        let cfg = self.dock.config().clone();
        let content = Box::new(fly_beautify::BeautifyFly::new(cfg, |new_cfg| {
            push(Ev::BeautifyCfg(Box::new(new_cfg)));
        }));
        self.win = Some(flyout::Flyout::open(menubar::Extra::Settings, content, 0, top, dpi));
        self.win_widgets = false;
    }

    /// Spotlight from Alt+Space or the menu bar's magnifier (works without the menu bar too).
    fn open_spotlight(&mut self) {
        let anchor = self.extra_anchor(menubar::Extra::Spotlight);
        if let Some((h, right, top, dpi)) = anchor {
            return self.toggle_flyout(menubar::Extra::Spotlight, right, top, dpi, h);
        }
        // the same key again closes it, as with the menu bar (a Windows key pressed by mistake is one more tap)
        let open = self.fly.as_ref().is_some_and(|f| f.kind == menubar::Extra::Spotlight);
        self.close_flyout();
        if open {
            return;
        }
        let content = Box::new(spotlight::Spotlight::new(!self.dock.config().reduce_motion));
        self.fly = Some(flyout::Flyout::open(menubar::Extra::Spotlight, content, 0, (80.0 * self.dock.dpi) as i32, self.dock.dpi));
    }

    /// Launchpad from the dock's menu (works without the menu bar too).
    fn open_launchpad(&mut self) {
        let anchor = self.extra_anchor(menubar::Extra::Launchpad);
        if let Some((h, right, top, dpi)) = anchor {
            return self.toggle_flyout(menubar::Extra::Launchpad, right, top, dpi, h);
        }
        self.close_flyout();
        let dpi = self.dock.dpi;
        let content = self.all_apps();
        self.fly = Some(flyout::Flyout::open(menubar::Extra::Launchpad, content, 0, (80.0 * dpi) as i32, dpi));
    }

    /// Every app, in the style picked in Settings: the Apps window (macOS 26) or the full-screen Launchpad.
    fn all_apps(&self) -> Box<dyn flyout::Content> {
        let c = self.dock.config();
        let anim = !c.reduce_motion && c.launch_transition;
        if c.launchpad_style == "classic" {
            Box::new(launchpad::Launchpad::new(anim))
        } else {
            Box::new(apps::Apps::new(anim))
        }
    }

    fn on_settings(&mut self, ch: fly_settings::Change) -> bool {
        use fly_settings::{Change, Key};
        let old = self.dock.config().clone();
        let mut done = true;
        match ch {
            Change::Open => {
                self.open_settings();
                return true;
            }
            Change::EditWidgets(sel) => {
                self.open_widget_editor(sel);
                return true;
            }
            Change::Restart => {
                restart();
                return false;
            }
            Change::OpenConfig => {
                shell::launch(&config::path());
                return true;
            }
            Change::ResetAnimations => {
                self.dock.update_config(fly_settings::reset_animations);
            }
            Change::ResetAll => {
                // one change at a time, so each gets the same follow-up as when it is set by hand
                for (k, v) in fly_settings::defaults_differing(self.dock.config()) {
                    self.on_settings(Change::Set(k, v, true));
                }
                return true;
            }
            Change::WallpaperSource(path) => {
                // a new source starts with every picture in it, the same state the settings panel
                // just put its own copy into
                self.dock.update_config(|c| {
                    c.wallpaper_source = path;
                    wallpaper::apply_select_all(c);
                });
                let cfg = self.dock.config().clone();
                self.wallpaper.show(&cfg);
            }
            Change::WallpaperNext => {
                let cfg = self.dock.config().clone();
                self.wallpaper.next(&cfg);
            }
            Change::WallpaperSelectAll => {
                self.dock.update_config(wallpaper::apply_select_all);
            }
            Change::WallpaperClear => {
                self.dock.update_config(wallpaper::apply_clear);
            }
            Change::WallpaperToggle(entry, all) => {
                // the pictures come along from the panel's cache, so this never lists the source
                self.dock.update_config(|c| wallpaper::apply_toggle_with(c, &entry, &all));
            }
            Change::Set(k, v, d) => {
                done = d;
                let mut changed = false;
                self.dock.update_config(|c| changed = fly_settings::apply(c, k, v));
                if !changed && !done {
                    return true;
                }
                let c = self.dock.config().clone();
                match k {
                    Key::WinSpotlight => winkey::set(c.win_spotlight),
                    Key::MiddleClickScreenshot => screenshot::set(c.middle_click_screenshot),
                    Key::Genie => {
                        if c.genie && self.genie.is_none() {
                            let mut g = genie::Genie::new();
                            g.start();
                            self.genie = Some(g);
                        } else if !c.genie {
                            if let Some(mut g) = self.genie.take() {
                                g.stop();
                            }
                        }
                    }
                    Key::InterfaceFont => {
                        gfx::set_interface_font(&c.interface_font);
                        self.for_each_bar(|b| b.redraw());
                    }
                    Key::Language => {
                        i18n::set(&c.language);
                        if let Some(w) = &self.win {
                            let title = shell::wide(i18n::t("MacDock Settings"));
                            unsafe { let _ = SetWindowTextW(w.hwnd, windows::core::PCWSTR(title.as_ptr())); }
                        }
                        self.for_each_bar(|b| b.redraw());
                    }
                    Key::HideTaskbar => {
                        if c.hide_taskbar {
                            taskbar::hide();
                        } else {
                            taskbar::restore(false);
                        }
                    }
                    Key::HideDesktopIcons => {
                        taskbar::set_desktop_icons_hidden(c.hide_desktop_icons);
                    }
                    Key::AutoHideWhenMaximized => {
                        self.update_maximized();
                    }
                    Key::MenuBarSolid => {
                        let v = c.menu_bar_solid;
                        self.for_each_bar(|b| b.set_solid_option(v));
                    }
                    Key::MenuBarAutoHide => {
                        let v = c.menu_bar_auto_hide;
                        self.for_each_bar(|b| b.set_auto_hide(v));
                        if let Some(isl) = self.island.as_mut() {
                            isl.update_settings(&c.island_style, c.menu_bar && !v, c.reduce_motion);
                        }
                    }
                    Key::ReduceMotion => {
                        let v = c.reduce_motion;
                        self.for_each_bar(|b| b.set_reduce_motion(v));
                        if let Some(isl) = self.island.as_mut() {
                            isl.update_settings(&c.island_style, c.menu_bar && !c.menu_bar_auto_hide, c.reduce_motion);
                        }
                    }
                    Key::LaunchpadHideTools => {
                        launchpad::set_hide_tools(c.launchpad_hide_tools);
                    }
                    Key::LaunchpadTintColor | Key::LaunchpadDim | Key::LaunchpadBlur | Key::LaunchpadAurora => {
                        flyout::set_backdrop_cfg(flyout::BackdropCfg {
                            blur: c.launchpad_blur as f32,
                            dim: (c.launchpad_dim.clamp(0.0, 1.0) * 255.0).round() as u8,
                            vibrancy: c.launchpad_vibrancy as f32,
                            aurora: c.launchpad_aurora,
                            tint: config::parse_hex_rgb(&c.launchpad_tint_color),
                        });
                    }
                    Key::DynamicIsland => {
                        if c.dynamic_island && self.island.is_none() {
                            let mut isl = island::Island::new(island::create_window(), c.island_style.clone(), c.menu_bar && !c.menu_bar_auto_hide, c.reduce_motion);
                            isl.start();
                            if self.fullscreen {
                                isl.set_hidden(true);
                            }
                            self.island = Some(isl);
                        } else if !c.dynamic_island {
                            if let Some(mut isl) = self.island.take() {
                                isl.shutdown();
                            }
                        }
                    }
                    Key::IslandStyle => {
                        if let Some(isl) = self.island.as_mut() {
                            isl.update_settings(&c.island_style, c.menu_bar && !c.menu_bar_auto_hide, c.reduce_motion);
                        }
                    }
                    Key::BatteryPct | Key::AiUsage | Key::TrayIcons => {
                        let (o, on) = match k {
                            Key::BatteryPct => (menubar::BarOpt::BatteryPercent, c.battery_percent),
                            Key::AiUsage => (menubar::BarOpt::AiUsage, c.ai_usage),
                            _ => (menubar::BarOpt::TrayIcons, c.tray_icons),
                        };
                        self.for_each_bar(|b| b.set_option(o, on));
                        if k == Key::AiUsage && on && c.menu_bar {
                            ai_usage::start(c.claude_limit_5h, c.claude_usage_oauth, || {});
                        }
                    }
                    _ => {}
                }
                // turning the slideshow on, changing how often it moves or letting it override a
                // dynamic wallpaper should put a picture up at once instead of after the first interval
                if matches!(k, Key::WallpaperEnabled | Key::WallpaperInterval | Key::WallpaperForceOverride)
                    && c.wallpaper_enabled
                {
                    self.wallpaper.show(&c);
                } else if k == Key::WallpaperEnabled || k == Key::WallpaperForceOverride {
                    // handing the desktop back: an app that Force override stopped may paint again
                    wallpaper::control_wallpaper_engine(wallpaper::ControlCmd::Play);
                }
            }
        }
        self.dock.settings_changed(&old, done);
        if old.secondary_docks != self.dock.cfg.secondary_docks {
            self.reconcile_displays();
        }
        self.sync_config(self.dock.hwnd, done);
        self.apply_genie_timing();
        snow::set(self.dock.cfg.snowing());
        true
    }

    fn reconcile_displays(&mut self) {
        self.dock.display = display::Display::primary();
        let wanted = if self.dock.cfg.secondary_docks { display::secondary() } else { Vec::new() };
        self.secondary.retain_mut(|dock| {
            if let Some(d) = wanted.iter().find(|d| d.id == dock.display.id) {
                if *d != dock.display { dock.display = *d; dock.apply_display(); }
                true
            } else {
                destroy_dock(dock);
                false
            }
        });
        for d in wanted {
            if self.secondary.iter().any(|dock| dock.display.id == d.id) { continue; }
            let hwnd = dock::create_window();
            dropfiles::register(hwnd);
            let mut dock = Dock::new(hwnd, self.dock.cfg.clone(), d);
            dock.start();
            self.secondary.push(dock);
        }
        self.reconcile_bars();
        if let Some(isl) = self.island.as_mut() {
            isl.display_changed();
        }
    }

    // Propagate a saved change before another screen handles input and saves its copy.
    fn sync_config(&mut self, source: HWND, relayout: bool) {
        let cfg = if source == self.dock.hwnd {
            if !std::mem::take(&mut self.dock.config_dirty) || self.secondary.is_empty() { return; }
            self.dock.cfg.clone()
        } else {
            let Some(d) = self.secondary.iter_mut().find(|d| d.hwnd == source) else { return };
            if !std::mem::take(&mut d.config_dirty) { return; }
            self.dock.mirror_config(&d.cfg, relayout);
            self.dock.cfg.clone()
        };
        for d in &mut self.secondary { if d.hwnd != source { d.mirror_config(&cfg, relayout); } }
    }

    fn apply_genie_timing(&mut self) {
        let c = self.dock.config();
        flyout::set_motion(!c.reduce_motion);
        flyout::set_launch_motion(c.launch_transition);
        let secs = (c.genie_secs(false), c.genie_secs(true));
        if let Some(g) = self.genie.as_mut() {
            g.secs = secs;
        }
    }

    fn handle(&mut self, e: Ev) -> bool {
        match e {
            Ev::Dock(source, de) => {
                let primary = source == self.dock.hwnd;
                if primary && matches!(de, DockEv::WallpaperTick) {
                    let cfg = self.dock.config().clone();
                    self.wallpaper.tick(&cfg, self.fullscreen);
                    // this 60 s tick is the only timer MacDock runs: ride it to hand an idle Genie
                    // GPU device back instead of adding one
                    if let Some(g) = self.genie.as_mut() {
                        g.maybe_drop_idle_gpu(false);
                    }
                }
                if !primary && matches!(de, DockEv::DisplayChanged) {
                    // A DPI change can be delivered only to the window on the affected monitor.
                    self.dock.handle(DockEv::DisplayChanged);
                    return true;
                }
                if primary && matches!(de, DockEv::DisplaySettled) { self.reconcile_displays(); }
                if primary && matches!(de, DockEv::Backdrop(true)) {
                    for d in &mut self.secondary { d.handle(DockEv::Backdrop(true)); }
                }
                if primary && matches!(de, DockEv::Refresh) {
                    if let Some(pid) = taskbar::explorer_pid() {
                        if self.explorer_pid != Some(pid) {
                            self.explorer_pid = Some(pid);
                            if let Some(b) = self.bar.as_mut() {
                                b.shell_restarted();
                            }
                            for b in &mut self.secondary_bars {
                                b.shell_restarted();
                            }
                            self.dock.shell_restarted();
                            if self.dock.config().hide_desktop_icons {
                                taskbar::set_desktop_icons_hidden(true);
                            }
                            for d in &mut self.secondary { d.shell_restarted(); }
                        }
                        if let Some(b) = self.bar.as_mut() {
                            b.ensure_reservation();
                        }
                        for b in &mut self.secondary_bars {
                            b.ensure_reservation();
                        }
                        self.dock.ensure_reservation();
                        for d in &mut self.secondary { d.ensure_reservation(); }
                    }
                    // Explorer's ABN_FULLSCREENAPP is unreliable with its taskbar hidden: ask on every refresh
                    self.update_fullscreen();
                    // the Christmas theme turns itself on and off with December
                    snow::set(self.dock.config().snowing());
                }
                let action = if primary { self.dock.handle(de) } else {
                    let Some(d) = self.secondary.iter_mut().find(|d| d.hwnd == source) else { return true };
                    d.handle(de)
                };
                self.sync_config(source, true);
                if let Some(a) = action { return self.act(a, source); }
            }
            Ev::Foreground(h) => {
                self.update_maximized();
                if let Some(isl) = self.island.as_mut() {
                    if isl.hwnd.0 as isize != h {
                        isl.collapse_if_expanded();
                    }
                }
                for d in &mut self.secondary { d.on_foreground(HWND(h as *mut _)); }
                self.keep_over_desktop(HWND(h as *mut _));
                self.dock.on_foreground(HWND(h as *mut _));
                if let Some(b) = self.bar.as_mut() {
                    b.on_foreground(HWND(h as *mut _));
                }
                self.mirror_bars();
                if let Some(g) = self.genie.as_mut() {
                    g.on_foreground_or_moved(HWND(h as *mut _));
                }
            }
            Ev::MoveSizeEnd(h) => {
                self.update_maximized();
                if let Some(g) = self.genie.as_mut() {
                    g.on_foreground_or_moved(HWND(h as *mut _));
                }
            }
            Ev::MinimizeStart(h) => {
                if self.genie.is_some() {
                    let icon = self.icon_for(HWND(h as *mut _), None);
                    self.genie.as_mut().unwrap().on_minimize_start(HWND(h as *mut _), icon);
                }
            }
            Ev::Bar(h, be) => {
                let auto = self.dock.auto_hide();
                let Some(b) = self.bar_mut(HWND(h as *mut _)) else { return true };
                b.auto_hide_dock = auto;
                let act = b.handle(be);
                let (ox, oy) = b.origin();
                let (dpi, bottom) = (b.dpi(), b.bottom_px());
                match act {
                    Some(menubar::BarAct::Quit) => return false,
                    Some(menubar::BarAct::Restart) => {
                        restart();
                        return false;
                    }
                    Some(menubar::BarAct::ToggleAutoHide) => {
                        let on = !self.dock.auto_hide();
                        self.dock.set_auto_hide(on);
                    }
                    Some(menubar::BarAct::Fullscreen) => self.update_fullscreen(),
                    Some(menubar::BarAct::Option(o, on)) => {
                        let (lim, oauth) = {
                            let c = self.dock.update_config(|c| match o {
                                menubar::BarOpt::BatteryPercent => c.battery_percent = on,
                                menubar::BarOpt::AiUsage => c.ai_usage = on,
                                menubar::BarOpt::TrayIcons => c.tray_icons = on,
                            });
                            (c.claude_limit_5h, c.claude_usage_oauth)
                        };
                        self.for_each_bar(|b| b.set_option(o, on));
                        if o == menubar::BarOpt::AiUsage && on {
                            ai_usage::start(lim, oauth, || {});
                        }
                    }
                    Some(menubar::BarAct::Flyout(kind, _, r)) => self.toggle_flyout(kind, ox + r, oy + bottom, dpi, h),
                    Some(menubar::BarAct::OpenSettings) => self.open_settings(),
                    None => {}
                }
                self.mirror_bars();
            }
            Ev::Fly(h, fe) if self.win.as_ref().is_some_and(|w| w.hwnd.0 as isize == h) => {
                // the Settings window: only its red light (or Esc) ends it
                if let Some(cmd) = self.win.as_mut().and_then(|w| w.handle(fe)) {
                    if matches!(cmd, flyout::Cmd::Close) {
                        if let Some(mut w) = self.win.take() {
                            w.close();
                        }
                    }
                }
            }
            Ev::Fly(h, fe) => {
                if let Some(cmd) = self.fly.as_mut().filter(|f| f.hwnd.0 as isize == h).and_then(|f| f.handle(fe)) {
                    self.close_flyout();
                    match cmd {
                        flyout::Cmd::Launch(t) => shell::launch(&t),
                        flyout::Cmd::Pin(t) => self.dock.pin(&t),
                        flyout::Cmd::Copy(s) => {
                            shell::copy_text(&s);
                        }
                        flyout::Cmd::Settings => self.open_settings(),
                        flyout::Cmd::OpenWifi => {
                            let anchor = self.extra_anchor(menubar::Extra::Wifi);
                            if let Some((h, right, top, dpi)) = anchor {
                                self.toggle_flyout(menubar::Extra::Wifi, right, top, dpi, h);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ev::Settings(ch) => return self.on_settings(ch),
            Ev::Spotlight => self.open_spotlight(),
            Ev::Screenshot => screenshot::start_capture(),
            Ev::BeautifyCfg(cfg) => {
                let c = *cfg;
                self.dock.mirror_config(&c, false);
                for d in &mut self.secondary {
                    d.mirror_config(&c, false);
                }
            }
            Ev::Genie(ge) => {
                if let Some(g) = self.genie.as_mut() {
                    g.handle(ge);
                }
            }
            Ev::Island(ie) => {
                if let Some(isl) = self.island.as_mut() {
                    isl.handle(ie);
                }
            }
        }
        self.sync_config(self.dock.hwnd, true);
        true
    }
}

fn destroy_dock(d: &mut Dock) {
    d.shutdown();
    dropfiles::unregister(d.hwnd);
    unsafe { let _ = DestroyWindow(d.hwnd); }
}

#[cfg(test)]
mod monitor_tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive Windows desktop with an extended display"]
    fn secondary_toggle_preserves_primary_and_does_not_quit() {
        let displays = display::secondary();
        assert!(!displays.is_empty(), "connect an extended display");
        unsafe { let _ = windows::Win32::System::Ole::OleInitialize(None); }
        let hwnd = dock::create_window();
        let mut cfg = Config::default();
        cfg.auto_hide = true; // do not reserve work area or alter the running shell in this test
        cfg.hide_taskbar = false;
        cfg.badges = false;
        let mut app = App { dock: Dock::new(hwnd, cfg, display::Display::primary()), secondary: Vec::new(),
            genie: None, bar: None, island: None, secondary_bars: Vec::new(), fly: None, fly_bar: None, win: None, win_widgets: false, fullscreen: false, explorer_pid: None, wallpaper: wallpaper::Slideshow::new(), started: [false; 4] };
        app.reconcile_displays();
        assert_eq!(app.secondary.len(), displays.len());
        let first = app.secondary[0].hwnd;
        app.reconcile_displays();
        assert_eq!(app.secondary[0].hwnd, first);
        app.dock.cfg.secondary_docks = false;
        app.reconcile_displays();
        assert!(app.secondary.is_empty());
        unsafe {
            assert!(!IsWindow(first).as_bool());
            assert!(IsWindow(hwnd).as_bool());
            assert!(!PeekMessageW(&mut MSG::default(), HWND::default(), WM_QUIT, WM_QUIT, PM_NOREMOVE).as_bool());
            DestroyWindow(hwnd).unwrap();
            windows::Win32::System::Ole::OleUninitialize();
        }
    }
}

/// Start a fresh copy that waits for this one to quit (the caller then returns false to end the loop).
fn restart() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--restart").spawn();
    }
}

/// Below medium integrity (a Low Mandatory Label on the exe or its folder carries over to the process).
fn low_integrity() -> bool {
    use windows::Win32::Security::{GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = windows::Win32::Foundation::HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut buf = [0u8; 128];
        let mut n = 0u32;
        let ok = GetTokenInformation(tok, TokenIntegrityLevel, Some(buf.as_mut_ptr() as *mut _), buf.len() as u32, &mut n).is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(tok);
        if !ok {
            return false;
        }
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let count = *GetSidSubAuthorityCount(label.Label.Sid) as u32;
        *GetSidSubAuthority(label.Label.Sid, count - 1) < 0x2000
    }
}

fn class_of(h: HWND) -> String {
    let mut cls = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut cls) } as usize;
    String::from_utf16_lossy(&cls[..n])
}

fn is_desktop(h: HWND) -> bool {
    matches!(class_of(h).as_str(), "Progman" | "WorkerW")
}

/// The desktop sits above every app window (show desktop is on), not at the bottom as usual. The first
/// visible, uncloaked, non-topmost window from the top tells: the desktop itself, or an app.
fn desktop_raised() -> bool {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    unsafe {
        let me = std::process::id();
        let mut h = GetTopWindow(None).unwrap_or_default();
        while !h.0.is_null() {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4);
            if IsWindowVisible(h).as_bool() && cloaked == 0 && shell::window_pid(h) != me {
                if is_desktop(h) {
                    return true;
                }
                if ex & WS_EX_TOPMOST.0 as isize == 0 && ex & WS_EX_TOOLWINDOW.0 as isize == 0 {
                    return false;
                }
            }
            h = GetWindow(h, GW_HWNDNEXT).unwrap_or_default();
        }
        false
    }
}

fn window_maximized_on(mon: windows::Win32::Graphics::Gdi::HMONITOR) -> bool {
    use windows::Win32::Foundation::{BOOL, LPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONULL};

    struct Ctx {
        mon: HMONITOR,
        my_pid: u32,
        found: bool,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        if ctx.found {
            return BOOL(0);
        }
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() {
            return BOOL(1);
        }
        if MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) != ctx.mon {
            return BOOL(1);
        }
        if shell::window_pid(hwnd) == ctx.my_pid {
            return BOOL(1);
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if ex & WS_EX_TOOLWINDOW.0 as isize != 0 {
            return BOOL(1);
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4).is_ok() && cloaked != 0 {
            return BOOL(1);
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut cls) as usize;
        let cls = String::from_utf16_lossy(&cls[..n]);
        if ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&cls.as_str()) {
            return BOOL(1);
        }
        ctx.found = true;
        BOOL(0)
    }

    let mut ctx = Ctx { mon, my_pid: std::process::id(), found: false };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.found
}

fn foreground_fullscreen_rect() -> Option<RECT> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || shell::window_pid(fg) == std::process::id() {
            return None;
        }
        let ex = GetWindowLongPtrW(fg, GWL_EXSTYLE);
        if ex & WS_EX_TOOLWINDOW.0 as isize != 0
            || ex & WS_EX_NOACTIVATE.0 as isize != 0
            || ex & WS_EX_TRANSPARENT.0 as isize != 0
        {
            return None;
        }
        // screenshot / screen tool overlays cover the screen for a moment; hiding for them made dock and bar
        // blink away on every Win+Shift+S. Tool windows (no taskbar button) are never a game either.
        if GetWindowLongPtrW(fg, GWL_EXSTYLE) & WS_EX_TOOLWINDOW.0 as isize != 0 {
            return None;
        }
        const OVERLAYS: [&str; 12] = [
            "ScreenClippingHost.exe", "SnippingTool.exe", "ScreenSketch.exe", "ShareX.exe", "Lightshot.exe",
            "Greenshot.exe", "PowerToys.ScreenRuler.exe", "PowerToys.PowerOCR.exe", "PowerToys.ColorPickerUI.exe",
            "QuickLook.exe", "Quicker.exe", "Argus.exe",
        ];
        if shell::exe_name(shell::window_pid(fg)).is_some_and(|n| OVERLAYS.iter().any(|o| shell::eq_ic(o, &n))) {
            return None;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, &mut cls) as usize;
        let cls = String::from_utf16_lossy(&cls[..n]);
        if ["Progman", "WorkerW", "Shell_TrayWnd"].contains(&cls.as_str()) {
            return None;
        }
        // anything with a title bar is not fullscreen, even when it covers the whole screen because no AppBar
        // space is reserved; a fullscreen app sits exactly on the monitor without one. Not IsZoomed: Chrome and
        // Edge keep WS_MAXIMIZE when a maximized window goes fullscreen (F11, YouTube), only the caption goes.
        if GetWindowLongPtrW(fg, GWL_STYLE) & WS_CAPTION.0 as isize == WS_CAPTION.0 as isize {
            return None;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return None;
        }
        Some(r)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 4 && args[1] == "--watchdog" {
        if let (Ok(pid), Ok(orig_state)) = (args[2].parse::<u32>(), args[3].parse::<isize>()) {
            watchdog::run(pid, orig_state);
        }
        return;
    }
    if std::env::args().any(|a| a == "--restore") {
        // escape hatch if the dock was killed while the taskbar was hidden
        taskbar::restore(true);
        taskbar::restore_desktop_icons(true);
        genie::restore_system_animation();
        return;
    }
    // no console in a windows-subsystem exe: keep the last panic where it can be read
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::create_dir_all(config::dir());
        let bt = std::backtrace::Backtrace::force_capture();
        let _ = std::fs::write(format!("{}\\panic.log", config::dir()), format!("{info}\n{bt}"));
        taskbar::restore(true);
        taskbar::restore_desktop_icons(true);
        genie::restore_system_animation();
    }));
    // one dock at a time; the C# build uses the same name, so the two never run together
    // after "Restart MacDock" the old process may still be shutting down: wait for it a few seconds
    let tries = if std::env::args().any(|a| a == "--restart") { 200 } else { 1 }; // up to 20 s
    // Owning the mutex is what counts, not its name existing: a copy stuck on its way out (one thread caught in a
    // driver, 25 Nov 2026) still holds the name open after the thread that owned it is gone, and that is
    // WAIT_ABANDONED here, free to take, where testing the name alone kept every new copy out until a reboot.
    let mut _single = None;
    for i in 0..tries {
        if let Ok(m) = unsafe { CreateMutexW(None, false, w!("MacDock.Singleton")) } {
            use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
            let w = unsafe { windows::Win32::System::Threading::WaitForSingleObject(m, 0) };
            if w == WAIT_OBJECT_0 || w == WAIT_ABANDONED {
                _single = Some(Ok::<_, windows::core::Error>(m));
                break;
            }
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(m);
            }
        }
        if i + 1 < tries {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    if _single.is_none() {
        return;
    }
    menubar::heal_login();
    let cfg = Config::load();
    i18n::set(&cfg.language);
    gfx::set_interface_font(&cfg.interface_font);
    launchpad::set_hide_tools(cfg.launchpad_hide_tools);
    if low_integrity() {
        // Explorer refuses AppBars from a low-integrity process and %APPDATA% is read-only to it: this happens
        // when the exe sits in a folder with a Low Mandatory Label (e.g. a sandboxed build folder)
        unsafe {
            MessageBoxW(
                None,
                windows::core::PCWSTR(shell::wide(i18n::t("MacDock is running at low integrity, so it cannot reserve screen space or save settings.

Copy macdock.exe to a normal folder (for example %LOCALAPPDATA%\\Programs\\MacDock) and start it from there.")).as_ptr()),
                w!("MacDock"),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = windows::Win32::System::Ole::OleInitialize(None); // drag and drop onto the dock
    }
    if cfg.hide_desktop_icons {
        taskbar::set_desktop_icons_hidden(true);
    }
    let watchdog = if cfg.hide_taskbar {
        taskbar::hide();
        watchdog::WatchdogGuard::spawn(taskbar::original_state())
    } else {
        None
    };
    let hwnd = dock::create_window();
    dropfiles::register(hwnd);
    let genie = cfg.genie.then(genie::Genie::new);
    let bar = cfg.menu_bar.then(|| {
        let mut b = menubar::MenuBar::new(menubar::create_window(), cfg.tray_icons, cfg.ai_usage, cfg.battery_percent);
        b.set_solid_option(cfg.menu_bar_solid);
        b.set_reduce_motion(cfg.reduce_motion);
        b.set_extras_config(cfg.notif_center, cfg.net_speed, cfg.show_lunar);
        b
    });
    let island = cfg.dynamic_island.then(|| {
        let mut isl = island::Island::new(island::create_window(), cfg.island_style.clone(), cfg.menu_bar && !cfg.menu_bar_auto_hide, cfg.reduce_motion);
        isl.set_telemetry(cfg.island_telemetry);
        isl
    });
    flyout::set_backdrop_cfg(flyout::BackdropCfg {
        blur: cfg.launchpad_blur as f32,
        dim: (cfg.launchpad_dim.clamp(0.0, 1.0) * 255.0).round() as u8,
        vibrancy: cfg.launchpad_vibrancy as f32,
        aurora: cfg.launchpad_aurora,
        tint: config::parse_hex_rgb(&cfg.launchpad_tint_color),
    });
    if cfg.menu_bar && cfg.ai_usage {
        ai_usage::start(cfg.claude_limit_5h, cfg.claude_usage_oauth, || {});
    }
    let want_widgets = cfg.desktop_widgets;
    let want_switcher = cfg.app_switcher;
    let started = [cfg.menu_bar, want_widgets, want_switcher, cfg.claude_usage_oauth];
    // read before `cfg` moves into the dock: the TaskbarCreated handler below still needs it
    let hide_taskbar = cfg.hide_taskbar;
    let mut app = App { dock: Dock::new(hwnd, cfg, display::Display::primary()), secondary: Vec::new(), genie, bar, island, secondary_bars: Vec::new(), fly: None, fly_bar: None, win: None, win_widgets: false, fullscreen: false, explorer_pid: taskbar::explorer_pid(), wallpaper: wallpaper::Slideshow::new(), started };
    app.apply_genie_timing();
    // Backdrop is built lazily at 1/2-res on Launchpad open and freed on close to keep RSS < 20 MB.
    if let Some(b) = app.bar.as_mut() {
        b.set_auto_hide(app.dock.config().menu_bar_auto_hide);
        b.start(); // reserve the top strip before the dock measures the work area
    }
    if let Some(isl) = app.island.as_mut() {
        isl.start();
    }
    app.dock.start();
    app.reconcile_displays(); // the other screens' docks and menu bars, drawn from the main bar's sampling
    if want_widgets {
        widgets::start(); // after the bar and dock reserved their strips, so the work area is final
    }
    if want_switcher {
        switcher::start();
        fan::start();
    }
    winkey::set(app.dock.config().win_spotlight);
    screenshot::set(app.dock.config().middle_click_screenshot);
    snow::set(app.dock.config().snowing());
    update::cleanup();
    if app.dock.config().update_check {
        update::start(); // the menu's "Check for Updates" still works when this is off
    }
    hang::watch(hwnd);
    if std::env::args().any(|a| a == "--settings") {
        app.open_settings();
    }
    if let Some(g) = app.genie.as_mut() {
        g.start();
    }
    // Reclaim one-time startup pages (WIC/COM/icon decode) once initial paint settles so RSS stays < 20 MB.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(1600));
        gfx::trim_working_set_now();
    });
    let hooks: Vec<HWINEVENTHOOK> = [EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MINIMIZESTART]
        .iter()
        .map(|&e| unsafe { SetWinEventHook(e, e, None, Some(on_win_event), 0, 0, WINEVENT_SKIPOWNPROCESS) })
        .collect();
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };

    unsafe {
        // Spotlight on Alt+Space (macOS has Cmd+Space; Win+Space is taken by the keyboard layouts)
        use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, MOD_ALT, MOD_NOREPEAT, VK_SPACE};
        let _ = RegisterHotKey(HWND::default(), 1, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32);
        let mut msg = MSG::default();
        'run: loop {
            if !app.awake() {
                // asleep: block until something happens
                hang::mark(hang::IDLE, 0, 0);
                if !GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                    break;
                }
                if msg.message == WM_HOTKEY {
                    if msg.wParam.0 == screenshot::HOTKEY_ID {
                        push(Ev::Screenshot);
                    } else {
                        push(Ev::Spotlight);
                    }
                }
                if taskbar_created != 0 && msg.message == taskbar_created && hide_taskbar {
                    taskbar::keep_hidden();
                    tray::broadcast();
                }
                hang::mark(hang::DISPATCH, msg.message, msg.hwnd.0 as isize);
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                if msg.message == WM_HOTKEY {
                    if msg.wParam.0 == screenshot::HOTKEY_ID {
                        push(Ev::Screenshot);
                    } else {
                        push(Ev::Spotlight);
                    }
                }
                if taskbar_created != 0 && msg.message == taskbar_created && hide_taskbar {
                    taskbar::keep_hidden();
                    tray::broadcast();
                }
                hang::mark(hang::DISPATCH, msg.message, msg.hwnd.0 as isize);
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            loop {
                let events: Vec<Ev> = EVENTS.with(|q| q.borrow_mut().drain(..).collect());
                if events.is_empty() {
                    break;
                }
                for e in events {
                    hang::mark(hang::EVENT, ev_kind(&e), 0);
                    if !app.handle(e) {
                        break 'run;
                    }
                }
            }
            if app.awake() {
                let t0 = std::time::Instant::now();
                hang::mark(hang::FRAME, 0, 0);
                if app.dock.awake {
                    app.dock.frame();
                }
                for d in &mut app.secondary { if d.awake { d.frame(); } }
                // an opening or moving flyout steps with the screen too
                for f in [app.fly.as_mut(), app.win.as_mut()].into_iter().flatten() {
                    if f.animating() {
                        f.anim_tick();
                    }
                }
                if let Some(isl) = app.island.as_mut() {
                    if isl.awake() {
                        isl.frame();
                    }
                }
                let t1 = std::time::Instant::now();
                hang::mark(hang::GENIE, 0, 0);
                if let Some(g) = app.genie.as_mut() {
                    g.frame();
                }
                let t2 = std::time::Instant::now();
                hang::mark(hang::FLUSH, 0, 0);
                let _ = DwmFlush(); // pace to the compositor, one frame per refresh
                genie::loop_times((t1 - t0).as_secs_f64() * 1e3, t2.elapsed().as_secs_f64() * 1e3);
            }
        }
        for h in hooks {
            let _ = UnhookWinEvent(h);
        }
        if let Some(g) = app.genie.as_mut() {
            g.stop();
        }
        if let Some(isl) = app.island.as_mut() {
            isl.shutdown();
        }
        if let Some(b) = app.bar.as_mut() {
            b.shutdown();
        }
        for b in &mut app.secondary_bars {
            b.shutdown();
        }
        for d in &mut app.secondary { destroy_dock(d); }
        preview::hide();
        app.dock.shutdown();
        dropfiles::unregister(hwnd);
        taskbar::restore(false);
        taskbar::restore_desktop_icons(false);
        if let Some(w) = &watchdog {
            w.mark_clean_exit();
        }
        let _ = DestroyWindow(hwnd);
    }
    // Our own clean-up is done (taskbar back, AppBars removed, config saved as it changed), so end here without the
    // DLL detach a return from main runs. On 25 Nov 2026 a quit for an update left this thread spinning at 100% of
    // a core in user mode after main returned, unkillable ("no running instance of the task") and holding the
    // mutex, so neither the update nor any later start could run until a reboot. ExitProcess kills the other
    // threads before DLL_PROCESS_DETACH, and a graphics driver's detach waiting on one of them is the usual way
    // that happens. Release the mutex first so a restart waiting on it starts at once.
    if let Some(Ok(m)) = _single {
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(m);
            let _ = windows::Win32::Foundation::CloseHandle(m);
        }
    }
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
}
