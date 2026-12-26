//! MacDock Settings: every setting in one floating window, applied as it changes.
//!
//! The window keeps its own copy of the config for drawing and sends each change to the app as
//! `Ev::Settings`; the app writes it into the dock's config (the one that gets saved) and redoes what
//! depends on it. Menu bar, desktop widgets, the Alt+Tab switcher and the Claude login option are set up at
//! start, so changing them lights up "Restart MacDock". Close / minimize / full screen are macOS traffic
//! lights; the title row drags the window.

use crate::config::{self, Config};
use crate::flyout::{white, Cmd, Content, Ui, ACCENT, ACCENT4};
use crate::i18n::{t, LANGUAGES};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyMenu, SetMenuInfo, TrackPopupMenu, MENUINFO, MIM_MAXHEIGHT, TPM_BOTTOMALIGN, MF_CHECKED, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD};
use crate::{push, Ev};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    IconSize,
    Magnify,
    AutoHide,
    AutoHideWhenMaximized,
    Recents,
    WindowFan,
    Downloads,
    Batteries,
    Power,
    Tiles,
    Badges,
    HideTaskbar,
    HideDesktopIcons,
    MenuBar,
    Widgets,
    Switcher,
    ThisScreen,
    PerWindow,
    WinSpotlight,
    MiddleClickScreenshot,
    BatteryPct,
    SecondaryDocks,
    AiUsage,
    ClaudeOAuth,
    TrayIcons,
    Genie,
    GenieMs,
    MagnifySpeed,
    HideDelay,
    HideSpeed,
    ReduceMotion,
    LiveGlass,
    DockGlassPlate,
    LaunchBounce,
    LaunchTransition,
    /// index into config::TINTS
    DockTint,
    /// index into config::TINT_COLORS
    DockTintColor,
    DockTintStrength,
    DockIconShadow,
    DockShadowDepth,
    DockIconReflection,
    DockReflectionOpacity,
    LaunchpadTintColor,
    LaunchpadDim,
    LaunchpadBlur,
    LaunchpadAurora,
    /// the gap between the dock and the bottom of the screen, in DIPs
    DockGap,
    /// 0 auto, 1 English, 2 Indonesian, 3 Simplified Chinese
    Language,
    InterfaceFont,
    /// 0 the Apps window, 1 the classic full-screen Launchpad
    LaunchpadStyle,
    /// 0 auto (December), 1 on, 2 off
    Seasonal,
    Snow,
    /// the menu bar goes solid while a maximized window is under it
    MenuBarSolid,
    MenuBarAutoHide,
    WallpaperEnabled,
    WallpaperShuffle,
    WallpaperForceOverride,
    WallpaperInterval,
    LaunchpadHideTools,
    DynamicIsland,
    IslandStyle,
}

pub enum Change {
    /// a switch (value 0/1), a slider value or a choice; `done` is false while a slider is still being dragged
    Set(Key, f64, bool),
    ResetAnimations,
    /// every setting in this window back to its default (pinned apps, icons and widget layout stay)
    ResetAll,
    Restart,
    OpenConfig,
    Open,
    /// the Edit Widgets window, with this tile picked (usize::MAX: none)
    EditWidgets(usize),
    WallpaperSource(String),
    WallpaperNext,
    WallpaperSelectAll,
    WallpaperClear,
    /// one card flipped, with the pictures as Settings has them cached so the handler doesn't
    /// have to list the folder or read the ZIP again
    WallpaperToggle(String, Vec<String>),
}

const STYLES: [&str; 2] = ["apps", "classic"];
const STYLE_NAMES: [&str; 2] = ["Apps window", "Full screen"];
const ISLAND_STYLES: [&str; 2] = ["pill", "notch"];
const ISLAND_STYLE_NAMES: [&str; 2] = ["Pill", "Notch"];
const SEASONS: [&str; 3] = ["auto", "on", "off"];
const SEASON_NAMES: [&str; 3] = ["December", "On", "Off"];
/// the choice rows, in the order their option ids are numbered (ID_CHOICE + 10 * row + option)
const CHOICES: [Key; 7] = [Key::LaunchpadStyle, Key::Seasonal, Key::DockTint, Key::DockTintColor, Key::WallpaperInterval, Key::IslandStyle, Key::LaunchpadTintColor];
const TINT_NAMES: [&str; 5] = ["None", "Auto", "Dark", "Light", "Colour"];
const TINT_COLOR_NAMES: [&str; 6] = ["Blue", "Purple", "Pink", "Orange", "Green", "Custom…"];
/// Tint colour option that opens the Windows colour picker (any colour)
const TINT_CUSTOM: usize = 5;
/// Launchpad tint swatches: 0 = Default/None, 1..=5 = preset colours, 6 = Custom picker
const LP_TINT_CUSTOM: usize = 6;
/// A picked colour travels as a value: CUSTOM_RGB + 0xRRGGBB
const CUSTOM_RGB: f64 = 1000.0;

/// Write a change into a config. Returns false if nothing changed.
pub fn apply(c: &mut Config, k: Key, v: f64) -> bool {
    let on = v >= 0.5;
    let before = (c.icon_size, c.magnify, c.genie_ms, c.magnify_speed, c.hide_delay_ms, c.hide_speed, c.dock_gap);
    let flag = match k {
        Key::IconSize => {
            c.icon_size = v.round().clamp(config::ICON_SIZE.0, config::ICON_SIZE.1);
            None
        }
        Key::Magnify => {
            c.magnify = ((v * 20.0).round() / 20.0).clamp(config::MAGNIFY.0, config::MAGNIFY.1);
            None
        }
        Key::GenieMs => {
            c.genie_ms = ((v / 10.0).round() * 10.0).clamp(config::GENIE_MS.0, config::GENIE_MS.1);
            None
        }
        Key::MagnifySpeed => {
            c.magnify_speed = ((v * 20.0).round() / 20.0).clamp(config::SPEED.0, config::SPEED.1);
            None
        }
        Key::HideDelay => {
            c.hide_delay_ms = ((v / 10.0).round() * 10.0).clamp(config::HIDE_DELAY_MS.0, config::HIDE_DELAY_MS.1);
            None
        }
        Key::HideSpeed => {
            c.hide_speed = ((v * 20.0).round() / 20.0).clamp(config::SPEED.0, config::SPEED.1);
            None
        }
        Key::InterfaceFont => {
            let fonts = crate::gfx::interface_fonts();
            let face = &fonts[(v.round() as usize).min(fonts.len() - 1)];
            let changed = &c.interface_font != face;
            c.interface_font.clone_from(face);
            return changed;
        }
        Key::Language => {
            let l = LANGUAGES[(v.round() as usize).min(LANGUAGES.len() - 1)].0;
            let changed = c.language != l;
            c.language = l.into();
            return changed;
        }
        Key::LaunchpadStyle => {
            let l = STYLES[(v.round() as usize).min(STYLES.len() - 1)];
            let changed = c.launchpad_style != l;
            c.launchpad_style = l.into();
            return changed;
        }
        Key::IslandStyle => {
            let s = ISLAND_STYLES[(v.round() as usize).min(ISLAND_STYLES.len() - 1)];
            let changed = c.island_style != s;
            c.island_style = s.into();
            return changed;
        }
        Key::Seasonal => {
            let s = SEASONS[(v.round() as usize).min(SEASONS.len() - 1)];
            let changed = c.seasonal != s;
            c.seasonal = s.into();
            return changed;
        }
        Key::DockTint => {
            let s = config::TINTS[(v.round() as usize).min(config::TINTS.len() - 1)];
            let changed = c.dock_tint != s;
            c.dock_tint = s.into();
            return changed;
        }
        Key::DockTintColor => {
            let s = if v >= CUSTOM_RGB {
                format!("#{:06X}", (v - CUSTOM_RGB).round() as u32 & 0xFF_FFFF)
            } else if (v.round() as usize) < config::TINT_COLORS.len() {
                config::TINT_COLORS[v.round() as usize].0.to_string()
            } else {
                return false; // "Custom…" itself: the picker sends the colour
            };
            let changed = c.dock_tint_color != s || c.dock_tint != "color";
            c.dock_tint_color = s;
            c.dock_tint = "color".into(); // picking a colour is asking for it
            return changed;
        }
        Key::DockGap => {
            c.dock_gap = v.round().clamp(config::DOCK_GAP.0, config::DOCK_GAP.1);
            None
        }
        Key::DockTintStrength => {
            let s = ((v * 20.0).round() / 20.0).clamp(0.0, 1.0);
            let changed = c.dock_tint_strength != s;
            c.dock_tint_strength = s;
            return changed;
        }
        Key::DockGlassPlate => Some(&mut c.dock_glass_plate),
        Key::DockIconShadow => Some(&mut c.dock_icon_shadow),
        Key::DockShadowDepth => {
            let s = ((v * 20.0).round() / 20.0).clamp(0.0, 1.0);
            let changed = c.dock_shadow_depth != s;
            c.dock_shadow_depth = s;
            return changed;
        }
        Key::DockIconReflection => Some(&mut c.dock_icon_reflection),
        Key::DockReflectionOpacity => {
            let s = ((v * 20.0).round() / 20.0).clamp(0.0, 1.0);
            let changed = c.dock_reflection_opacity != s;
            c.dock_reflection_opacity = s;
            return changed;
        }
        Key::LaunchpadTintColor => {
            let s = if v >= CUSTOM_RGB {
                format!("#{:06X}", (v - CUSTOM_RGB).round() as u32 & 0xFF_FFFF)
            } else {
                let idx = v.round() as usize;
                if idx == 0 {
                    String::new()
                } else if idx <= config::TINT_COLORS.len() {
                    let (r, g, b) = config::TINT_COLORS[idx - 1].1;
                    format!("#{:02X}{:02X}{:02X}", r, g, b)
                } else {
                    return false;
                }
            };
            let changed = c.launchpad_tint_color != s;
            c.launchpad_tint_color = s;
            if !c.launchpad_tint_color.is_empty() && c.launchpad_dim < 0.05 {
                c.launchpad_dim = 0.35;
            }
            return changed;
        }
        Key::LaunchpadDim => {
            let s = ((v * 20.0).round() / 20.0).clamp(0.0, 0.85);
            let changed = c.launchpad_dim != s;
            c.launchpad_dim = s;
            return changed;
        }
        Key::LaunchpadBlur => {
            let s = ((v * 20.0).round() / 20.0).clamp(0.0, 2.0);
            let changed = c.launchpad_blur != s;
            c.launchpad_blur = s;
            return changed;
        }
        Key::LaunchpadAurora => Some(&mut c.launchpad_aurora),
        Key::WallpaperInterval => {
            // the minutes live in the config, so the option order here is free to change
            let interval = INTERVALS[(v.round() as usize).min(INTERVALS.len() - 1)];
            let changed = c.wallpaper_interval_mins != interval;
            c.wallpaper_interval_mins = interval;
            return changed;
        }
        Key::Snow => Some(&mut c.snow),
        Key::AutoHide => Some(&mut c.auto_hide),
        Key::AutoHideWhenMaximized => Some(&mut c.auto_hide_when_maximized),
        Key::Recents => Some(&mut c.show_recents),
        Key::WindowFan => Some(&mut c.window_fan),
        Key::Downloads => Some(&mut c.downloads_stack),
        Key::Batteries => Some(&mut c.dock_batteries),
        Key::Power => Some(&mut c.dock_power),
        Key::Tiles => Some(&mut c.icon_tiles),
        Key::Badges => Some(&mut c.badges),
        Key::HideTaskbar => Some(&mut c.hide_taskbar),
        Key::HideDesktopIcons => Some(&mut c.hide_desktop_icons),
        Key::MenuBar => Some(&mut c.menu_bar),
        Key::Widgets => Some(&mut c.desktop_widgets),
        Key::Switcher => Some(&mut c.app_switcher),
        Key::ThisScreen => Some(&mut c.switcher_this_screen),
        Key::PerWindow => Some(&mut c.switcher_per_window),
        Key::WinSpotlight => Some(&mut c.win_spotlight),
        Key::MiddleClickScreenshot => Some(&mut c.middle_click_screenshot),
        Key::BatteryPct => Some(&mut c.battery_percent),
        Key::SecondaryDocks => Some(&mut c.secondary_docks),
        Key::AiUsage => Some(&mut c.ai_usage),
        Key::ClaudeOAuth => Some(&mut c.claude_usage_oauth),
        Key::TrayIcons => Some(&mut c.tray_icons),
        Key::MenuBarSolid => Some(&mut c.menu_bar_solid),
        Key::MenuBarAutoHide => Some(&mut c.menu_bar_auto_hide),
        Key::Genie => Some(&mut c.genie),
        Key::ReduceMotion => Some(&mut c.reduce_motion),
        Key::LiveGlass => Some(&mut c.live_glass),
        Key::LaunchBounce => Some(&mut c.launch_bounce),
        Key::LaunchTransition => Some(&mut c.launch_transition),
        Key::WallpaperEnabled => Some(&mut c.wallpaper_enabled),
        Key::WallpaperShuffle => Some(&mut c.wallpaper_shuffle),
        Key::WallpaperForceOverride => Some(&mut c.wallpaper_force_override),
        Key::LaunchpadHideTools => Some(&mut c.launchpad_hide_tools),
        Key::DynamicIsland => Some(&mut c.dynamic_island),
    };
    match flag {
        Some(f) => {
            let changed = *f != on;
            *f = on;
            changed
        }
        None => before != (c.icon_size, c.magnify, c.genie_ms, c.magnify_speed, c.hide_delay_ms, c.hide_speed, c.dock_gap),
    }
}

pub fn reset_animations(c: &mut Config) {
    let d = Config::default();
    c.genie_ms = d.genie_ms;
    c.magnify_speed = d.magnify_speed;
    c.hide_delay_ms = d.hide_delay_ms;
    c.hide_speed = d.hide_speed;
    c.reduce_motion = d.reduce_motion;
    c.launch_bounce = d.launch_bounce;
}

/// The settings in this window whose value differs from the default, with the default value.
pub fn defaults_differing(c: &Config) -> Vec<(Key, f64)> {
    let d = Config::default();
    ALL.iter().filter_map(|&k| {
        let v = value_of(&d, k);
        (value_of(c, k) != v).then_some((k, v))
    }).collect()
}

/// Set up once at start: a change only takes effect after a restart.
fn needs_restart(k: Key) -> bool {
    matches!(k, Key::MenuBar | Key::Widgets | Key::Switcher | Key::ClaudeOAuth)
}

/// The restart-only settings, in the order `Settings::started` keeps them.
fn restart_state(c: &Config) -> [bool; 4] {
    [c.menu_bar, c.desktop_widgets, c.app_switcher, c.claude_usage_oauth]
}

enum Row {
    Dropdown(Key),
    Switch(Key, &'static str),
    Slider(Key, &'static str, f64, f64),
    /// a segmented control: one of these options
    Choice(Key, &'static str, &'static [&'static str]),
    /// grey explanation under the rows above
    Note(&'static str),
    /// colour dots for a choice, the last one opening the colour picker
    Swatches(Key, &'static str),
}

const ID_RESTART: u32 = 100;
const ID_CONFIG: u32 = 101;
const ID_RESET: u32 = 102;
const ID_RESET_ALL: u32 = 103;
const ID_WIDGETS: u32 = 104;
const ID_CLOSE: u32 = 110;
const ID_MIN: u32 = 111;
const ID_ZOOM: u32 = 112;
const ID_CHOICE: u32 = 200; // 200 + option index
const ID_LANGUAGE: u32 = 113;
const ID_FONT: u32 = 114;
const ID_WALLPAPER_FOLDER: u32 = 130;
const ID_WALLPAPER_ZIP: u32 = 131;
/// Minutes offered by the interval choice, in the order the row shows them.
const INTERVALS: [u32; 5] = [1, 5, 15, 30, 60];
const ID_WALLPAPER_ALL: u32 = 132;
const ID_WALLPAPER_CLEAR: u32 = 133;
const ID_WALLPAPER_NEXT: u32 = 134;
const ID_WALLPAPER_PREV: u32 = 150;
const ID_WALLPAPER_NEXT_PAGE: u32 = 151;
/// one per wallpaper card: 1000 + its index in the list
const ID_WALLPAPER_ENTRY: u32 = 1000;
/// the grid is 3 × 3 cards, one page at a time
const WALLPAPER_PAGE_SIZE: usize = 9;

const W: f32 = 700.0;
const COL_GAP: f32 = 22.0;
const SWITCH_H: f32 = 36.0;
const SLIDER_H: f32 = 56.0;
const CHOICE_H: f32 = 44.0;
const GROUP_R: f32 = 10.0;
const INSET: f32 = 12.0;
/// the title row, which drags the window
const TITLE_H: f32 = 22.0;

/// The sidebar's pages: title, icon (Segoe Fluent glyph) and its tile colour.
const PANES: [(&str, char, (u8, u8, u8)); 7] = [
    ("Dock", '\u{E75B}', (10, 132, 255)),
    ("Appearance", '\u{E790}', (191, 90, 242)),
    ("Menu Bar", '\u{E700}', (90, 96, 110)),
    ("Desktop", '\u{E7F4}', (48, 176, 199)),
    ("Animation", '\u{E945}', (255, 149, 0)),
    ("General", '\u{E713}', (142, 142, 147)),
    ("Wallpaper", '\u{E91B}', (64, 156, 255)),
];
const ID_PANE: u32 = 120; // 120 + page
const SIDE_W: f32 = 168.0;
/// every page gets the same height, so the window doesn't jump when switching
const PANE_H: f32 = 520.0;

/// A page's groups: (title, rows); rows that do nothing in the current setup are left out.
fn pane_groups(p: usize, c: &Config, live: Option<&'static str>) -> Vec<(&'static str, Vec<Row>)> {
    let mut v: Vec<(&'static str, Vec<Row>)> = Vec::new();
    match p {
        0 => {
            v.push(("", vec![
                Row::Slider(Key::IconSize, "Size", 32.0, 96.0),
                Row::Slider(Key::Magnify, "Magnification", 1.0, 3.0),
                Row::Slider(Key::DockGap, "Distance from the screen edge", config::DOCK_GAP.0, config::DOCK_GAP.1),
            ]));
            v.push(("", vec![
                Row::Switch(Key::AutoHide, "Automatically hide the dock"),
                Row::Switch(Key::AutoHideWhenMaximized, "Auto-hide dock when a window is maximized"),
                Row::Switch(Key::Recents, "Show recent apps"),
                Row::Switch(Key::WindowFan, "Fan out windows on hover"),
                Row::Switch(Key::Downloads, "Show Downloads stack"),
                Row::Switch(Key::Batteries, "Wireless device batteries"),
                Row::Switch(Key::Power, "Show power button"),
                Row::Switch(Key::Badges, "Notification badges"),
            ]));
        }
        1 => {
            let mut glass = vec![
                Row::Switch(Key::DockGlassPlate, "Show dock glass background"),
            ];
            if c.dock_glass_plate {
                glass.push(Row::Switch(Key::LiveGlass, "Show windows through the glass"));
                glass.push(Row::Choice(Key::DockTint, "Glass tint", &TINT_NAMES));
                if c.dock_tint == "color" { glass.push(Row::Swatches(Key::DockTintColor, "Tint colour")); }
                if c.dock_tint != "none" { glass.push(Row::Slider(Key::DockTintStrength, "Tint strength", 0.0, 1.0)); }
            }
            glass.push(Row::Switch(Key::Tiles, "Icons on rounded tiles"));
            glass.push(Row::Switch(Key::DockIconShadow, "Dock icon shadow"));
            if c.dock_icon_shadow { glass.push(Row::Slider(Key::DockShadowDepth, "Icon shadow depth", 0.0, 1.0)); }
            glass.push(Row::Switch(Key::DockIconReflection, "Dock icon reflection"));
            if c.dock_icon_reflection { glass.push(Row::Slider(Key::DockReflectionOpacity, "Icon reflection brightness", 0.0, 1.0)); }
            v.push(("Glass", glass));
            v.push(("", vec![Row::Dropdown(Key::InterfaceFont)]));
            v.push(("Launchpad", vec![
                Row::Choice(Key::LaunchpadStyle, "All apps", &STYLE_NAMES),
                Row::Switch(Key::LaunchpadHideTools, "Hide system tools in Launchpad"),
                Row::Swatches(Key::LaunchpadTintColor, "Background colour"),
                Row::Slider(Key::LaunchpadDim, "Background opacity", 0.0, 0.85),
                Row::Slider(Key::LaunchpadBlur, "Background blur", 0.0, 2.0),
                Row::Switch(Key::LaunchpadAurora, "Aurora glow"),
            ]));
            let mut xmas = vec![Row::Choice(Key::Seasonal, "Christmas theme", &SEASON_NAMES)];
            if c.seasonal != "off" { xmas.push(Row::Switch(Key::Snow, "Snow in the menu bar")); }
            v.push(("Christmas", xmas));
        }
        2 => {
            let mut bar = vec![Row::Switch(Key::MenuBar, "Menu bar")];
            if c.menu_bar {
                bar.push(Row::Switch(Key::BatteryPct, "Battery percentage"));
                bar.push(Row::Switch(Key::TrayIcons, "Tray icons in the menu bar"));
                bar.push(Row::Switch(Key::AiUsage, "AI usage in the menu bar"));
                if c.ai_usage { bar.push(Row::Switch(Key::ClaudeOAuth, "Claude limits from your Claude login")); }
                bar.push(Row::Switch(Key::MenuBarSolid, "Solid menu bar when a window is maximized"));
                bar.push(Row::Switch(Key::MenuBarAutoHide, "Automatically hide the menu bar"));
            }
            v.push(("", bar));
            let mut isl = vec![Row::Switch(Key::DynamicIsland, "Dynamic Island")];
            if c.dynamic_island {
                isl.push(Row::Choice(Key::IslandStyle, "Island style", &ISLAND_STYLE_NAMES));
            }
            v.push(("Dynamic Island", isl));
            v.push(("", vec![Row::Switch(Key::HideTaskbar, "Hide the Windows taskbar")]));
        }
        3 => {
            v.push(("", vec![Row::Switch(Key::Widgets, "Desktop widgets"), Row::Switch(Key::HideDesktopIcons, "Hide desktop icons")]));
            let mut tab = vec![Row::Switch(Key::Switcher, "Mac-style Alt+Tab")];
            if c.app_switcher {
                tab.push(Row::Switch(Key::ThisScreen, "Alt+Tab: windows on this screen only"));
                tab.push(Row::Switch(Key::PerWindow, "Alt+Tab: one entry per window"));
            }
            v.push(("", tab));
            v.push(("", vec![Row::Switch(Key::WinSpotlight, "Windows key opens Spotlight"), Row::Switch(Key::MiddleClickScreenshot, "Middle-click anywhere to take a screenshot"), Row::Switch(Key::SecondaryDocks, "Docks on secondary monitors")]));
        }
        4 => {
            let mut a = vec![Row::Switch(Key::Genie, "Genie effect when minimizing")];
            if c.genie { a.push(Row::Slider(Key::GenieMs, "Minimize duration", config::GENIE_MS.0, 1200.0)); }
            v.push(("", a));
            v.push(("", vec![
                Row::Slider(Key::MagnifySpeed, "Magnification speed", config::SPEED.0, 3.0),
                Row::Slider(Key::HideSpeed, "Dock show / hide speed", config::SPEED.0, 3.0),
                Row::Slider(Key::HideDelay, "Hide delay", 0.0, 1500.0),
            ]));
            v.push(("", vec![
                Row::Switch(Key::LaunchBounce, "Bounce icons while apps open"),
                Row::Switch(Key::LaunchTransition, "Play app & Launchpad open animations"),
                Row::Switch(Key::ReduceMotion, "Reduce motion"),
                Row::Note("Reduce motion snaps the dock instead of animating it. Turn the Genie effect off to minimize with the Windows animation."),
            ]));
        }
        6 => {
            v.push(("Wallpaper", vec![
                Row::Switch(Key::WallpaperEnabled, "Use MacDock wallpaper slideshow"),
                Row::Choice(Key::WallpaperInterval, "Interval", &["1 min", "5 min", "15 min", "30 min", "60 min"]),
                Row::Switch(Key::WallpaperShuffle, "Shuffle (off: list order)"),
                Row::Switch(Key::WallpaperForceOverride, "Force override dynamic wallpaper"),
            ]));
            let status: &'static str = match (live, c.wallpaper_force_override) {
                (None, _) => "No dynamic wallpaper software detected: MacDock's pictures go straight onto the desktop.",
                (Some("Wallpaper Engine"), true) => {
                    "Wallpaper Engine is running. Force override keeps the Windows wallpaper on MacDock's pictures, but Wallpaper Engine still draws over it: close it or pause its wallpaper to see them."
                }
                (Some("Wallpaper Engine"), false) => {
                    "Wallpaper Engine is running, so MacDock leaves the wallpaper alone. Close it or pause its wallpaper, or turn on Force override, to use MacDock's pictures."
                }
                (Some("Lively Wallpaper"), true) => {
                    "Lively Wallpaper is running. Force override keeps the Windows wallpaper on MacDock's pictures, but Lively still draws over it: close it or pause its wallpaper to see them."
                }
                (Some("Lively Wallpaper"), false) => {
                    "Lively Wallpaper is running, so MacDock leaves the wallpaper alone. Close it or pause its wallpaper, or turn on Force override, to use MacDock's pictures."
                }
                (Some(_), true) => {
                    "Another app is running a dynamic wallpaper. Force override keeps the Windows wallpaper on MacDock's pictures, but that app still draws over it: close it to see them."
                }
                (Some(_), false) => {
                    "Another app is running a dynamic wallpaper, so MacDock leaves the wallpaper alone. Close it, or turn on Force override, to use MacDock's pictures."
                }
            };
            v.push(("Dynamic wallpaper", vec![Row::Note(&status)]));
        }
        _ => v.push(("", vec![Row::Dropdown(Key::Language)])),
    }
    v
}

// Dimensions and coordinates are in screen pixels, including on monitors above the primary.
fn font_menu_layout(anchor_y: i32, top: i32, bottom: i32, dpi: u32) -> (i32, u32, bool) {
    let px = |dip: i32| (dip * dpi as i32 + 48) / 96;
    let field_top = anchor_y - px(26);
    let above = (field_top - top - px(8)).max(0);
    let below = (bottom - anchor_y - px(8)).max(0);
    let limit = px(280);
    if below < limit && above > below {
        (field_top, above.min(limit).max(1) as u32, true)
    } else {
        (anchor_y, below.min(limit).max(1) as u32, false)
    }
}

fn font_name(index: usize) -> &'static str {
    if index == 0 { t("Auto") } else { &crate::gfx::interface_fonts()[index] }
}

pub struct Settings {
    cfg: Config,
    /// the restart-only settings as this process started with them
    started: [bool; 4],
    /// "Reset to Defaults" was clicked once: the next click on it resets
    confirm_reset: bool,
    /// the sidebar page shown
    pane: usize,
    /// the page of the wallpaper grid on screen
    wallpaper_page: usize,
    /// the part of the panel on screen (top, height in DIPs), so only the cards in it are decoded
    view: (f32, f32),
    /// the pictures in the source, listed once per source change: a folder can hold thousands of
    /// files and a ZIP has to be read whole to be listed, so neither walk may happen per frame
    cached_wp_source: String,
    cached_wp_entries: Vec<String>,
    /// the dynamic wallpaper app in the way, looked for at most every few seconds
    cached_live_wp: Option<&'static str>,
    live_wp_checked_at: Option<std::time::Instant>,
}

impl Settings {
    pub fn new(cfg: &Config) -> Settings {
        Settings {
            cfg: cfg.clone(),
            started: restart_state(cfg),
            confirm_reset: false,
            pane: 0,
            wallpaper_page: 0,
            view: (0.0, 900.0),
            cached_wp_source: String::new(),
            cached_wp_entries: Vec::new(),
            cached_live_wp: None,
            live_wp_checked_at: None,
        }
    }

    /// List the pictures only when the source changed, then read them from memory.
    fn refresh_wp_entries(&mut self) {
        if self.cached_wp_source != self.cfg.wallpaper_source {
            self.cached_wp_source = self.cfg.wallpaper_source.clone();
            self.cached_wp_entries = crate::wallpaper::list_entries(&self.cfg.wallpaper_source);
        }
    }

    /// The dynamic wallpaper app covering the desktop, refreshed at most once every five seconds:
    /// finding out takes a window enumeration and a process lookup, which a redraw should not pay
    /// for every frame.
    fn live_wallpaper(&mut self) -> Option<&'static str> {
        let stale = self
            .live_wp_checked_at
            .map_or(true, |at| at.elapsed() >= std::time::Duration::from_secs(5));
        if stale {
            self.cached_live_wp = crate::wallpaper::detect_live_wallpaper();
            self.live_wp_checked_at = Some(std::time::Instant::now());
        }
        self.cached_live_wp
    }

    /// The nine cards of the page on screen and the counts in the header, copied out so the rest of
    /// the panel can be drawn without holding on to the cache.
    fn wallpaper_page_view(&mut self) -> (Vec<String>, usize, usize, usize) {
        self.refresh_wp_entries();
        let total = self.cached_wp_entries.len();
        let selected = if self.cfg.wallpaper_custom_selection {
            let picked: std::collections::HashSet<&str> =
                self.cfg.wallpaper_selected.iter().map(String::as_str).collect();
            self.cached_wp_entries.iter().filter(|e| picked.contains(e.as_str())).count()
        } else {
            total
        };
        if total == 0 {
            return (Vec::new(), 0, 1, 0);
        }
        let pages = total.div_ceil(WALLPAPER_PAGE_SIZE).max(1);
        self.wallpaper_page = self.wallpaper_page.min(pages - 1);
        let first = self.wallpaper_page * WALLPAPER_PAGE_SIZE;
        let end = (first + WALLPAPER_PAGE_SIZE).min(total);
        (self.cached_wp_entries[first..end].to_vec(), total, pages, selected)
    }

    /// The restart-only settings this process is actually running with.
    pub fn set_started(&mut self, started: [bool; 4]) {
        self.started = started;
    }

    fn restart_due(&self) -> bool {
        restart_state(&self.cfg) != self.started
    }

    fn value(&self, k: Key) -> f64 {
        value_of(&self.cfg, k)
    }

    fn label(&self, k: Key) -> String {
        let v = self.value(k);
        match k {
            Key::IconSize | Key::DockGap => crate::i18n::fmt!("{v:.0} px", "{v:.0} 像素"),
            Key::Magnify => {
                if v <= 1.001 {
                    t("Off").into()
                } else {
                    format!("{v:.2}×")
                }
            }
            Key::GenieMs | Key::HideDelay => crate::i18n::fmt!("{:.2} s", "{:.2} 秒", v / 1000.0),
            Key::MagnifySpeed | Key::HideSpeed => format!("{v:.2}×"),
            Key::DockTintStrength | Key::DockShadowDepth | Key::DockReflectionOpacity | Key::LaunchpadDim => format!("{:.0}%", v * 100.0),
            Key::LaunchpadBlur => format!("{:.0}%", v * 50.0),
            _ => String::new(),
        }
    }

    /// A slider's min and max as drawn; None for switches and choices.
    fn range(k: Key) -> Option<(f64, f64)> {
        let mut every = Config::default();
        (every.dock_tint, every.seasonal) = ("color".into(), "on".into());
        (every.menu_bar, every.ai_usage, every.app_switcher, every.genie) = (true, true, true, true);
        (every.dock_icon_shadow, every.dock_icon_reflection) = (true, true);
        (0..PANES.len()).flat_map(|p| pane_groups(p, &every, None)).flat_map(|(_, rows)| rows).find_map(|r| match r {
            Row::Slider(key, _, lo, hi) if key == k => Some((lo, hi)),
            _ => None,
        })
    }

    fn key_of(id: u32) -> Option<Key> {
        ALL.get(id.checked_sub(1)? as usize).copied()
    }

    fn slider_of(id: u32) -> Option<(Key, f64, f64)> {
        let k = Self::key_of(id)?;
        Self::range(k).map(|(lo, hi)| (k, lo, hi))
    }

    fn set(&mut self, k: Key, v: f64, done: bool) {
        if apply(&mut self.cfg, k, v) || done {
            if k == Key::Language {
                crate::i18n::set(&self.cfg.language); // this window redraws before the app sees the change
            }
            if k == Key::InterfaceFont { crate::gfx::set_interface_font(&self.cfg.interface_font); }
            push(Ev::Settings(Change::Set(k, v, done)));
        }
    }

    fn slide(&mut self, id: u32, fx: f32, done: bool) {
        let Some((k, lo, hi)) = Self::slider_of(id) else { return };
        self.set(k, lo + (hi - lo) * fx.clamp(0.0, 1.0) as f64, done);
    }

    fn group(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32, title: &str, rows: &[Row]) -> f32 {
        let top = if title.is_empty() { y } else {
            ui.text(x + 4.0, y, t(title), 12.0, 600, white(0x99), 0.0);
            y + 22.0
        };
        let h: f32 = rows
            .iter()
            .map(|r| match r {
                Row::Switch(..) => SWITCH_H,
                Row::Slider(..) => SLIDER_H,
                Row::Dropdown(_) | Row::Choice(..) | Row::Swatches(..) => CHOICE_H,
                Row::Note(s) => note_h(ui, t(s), w),
            })
            .sum();
        ui.fill(x, top, w, h, GROUP_R, white(0x0F));
        let mut ry = top;
        let n = rows.len();
        for (i, r) in rows.iter().enumerate() {
            match *r {
                Row::Switch(k, label) => {
                    let label = t(label);
                    ui.text_mid(x + INSET, ry + SWITCH_H / 2.0, label, 13.0, 400, white(0xEB), w - 90.0);
                    if needs_restart(k) {
                        let lw = ui.text_w(label, 13.0, 400);
                        ui.text_mid(x + INSET + lw + 6.0, ry + SWITCH_H / 2.0 + 1.0, t("restart"), 10.5, 400, white(0x66), 0.0);
                    }
                    ui.switch(id_of(k), x + w - INSET - 36.0, ry + (SWITCH_H - 20.0) / 2.0, self.value(k) >= 0.5);
                    ry += SWITCH_H;
                }
                Row::Slider(k, label, lo, hi) => {
                    ui.text_mid(x + INSET, ry + 17.0, t(label), 13.0, 400, white(0xEB), w - 110.0);
                    let val = self.label(k);
                    let vw = ui.text_w(&val, 12.0, 400);
                    ui.text_mid(x + w - INSET - vw, ry + 17.0, &val, 12.0, 400, white(0x8C), 0.0);
                    let f = ((self.value(k) - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
                    slider(ui, id_of(k), x + INSET, ry + 30.0, w - 2.0 * INSET, f);
                    ry += SLIDER_H;
                }
                Row::Dropdown(key) => {
                    let selected = self.value(key) as usize;
                    let (id, caption, name) = if key == Key::InterfaceFont {
                        (ID_FONT, "Interface font", font_name(selected))
                    } else {
                        (ID_LANGUAGE, "Language", t(LANGUAGES[selected].1))
                    };
                    let cy = ry + CHOICE_H / 2.0;
                    ui.text_mid(x + INSET, cy, t(caption), 13.0, 400, white(0xEB), 0.0);
                    let width = if key == Key::InterfaceFont {
                        w - 2.0 * INSET - ui.text_w(t(caption), 13.0, 400) - 12.0
                    } else { 132.0 };
                    let left = x + w - INSET - width;
                    let hover = ui.hit(id, left, cy - 13.0, width, 26.0);
                    ui.fill(left, cy - 13.0, width, 26.0, 7.0, white(if hover { 0x42 } else { 0x28 }));
                    ui.text_mid(left + 10.0, cy, name, 12.0, 500, white(0xEB), width - 36.0);
                    ui.glyph(left + width - 14.0, cy, '\u{E70D}', 10.0, white(0xC0));
                    ry += CHOICE_H;
                }
                Row::Choice(k, label, opts) => {
                    ui.text_mid(x + INSET, ry + CHOICE_H / 2.0, t(label), 13.0, 400, white(0xEB), 0.0);
                    let cur = self.value(k).round() as usize;
                    // segments shrink their padding to leave room for the label (five options: Glass tint)
                    let text_w: Vec<f32> = opts.iter().map(|o| ui.text_w(t(o), 12.0, 500)).collect();
                    let room = w - 2.0 * INSET - ui.text_w(t(label), 13.0, 400) - 16.0;
                    let pad = ((room - text_w.iter().sum::<f32>()) / opts.len() as f32).clamp(10.0, 22.0);
                    let seg_w: Vec<f32> = text_w.iter().map(|tw| tw + pad).collect();
                    let total: f32 = seg_w.iter().sum();
                    let (sx, sy, sh) = (x + w - INSET - total, ry + (CHOICE_H - 26.0) / 2.0, 26.0);
                    ui.fill(sx, sy, total, sh, 7.0, white(0x1A));
                    let mut cx = sx;
                    for (j, o) in opts.iter().enumerate() {
                        let sw = seg_w[j];
                        let row = CHOICES.iter().position(|&key| key == k).unwrap() as u32;
                        let hov = ui.hit(ID_CHOICE + 10 * row + j as u32, cx, sy, sw, sh);
                        if j == cur {
                            ui.fill(cx + 2.0, sy + 2.0, sw - 4.0, sh - 4.0, 5.5, white(0x5C));
                        } else if hov {
                            ui.fill(cx + 2.0, sy + 2.0, sw - 4.0, sh - 4.0, 5.5, white(0x24));
                        }
                        ui.text_mid(cx + pad / 2.0, sy + sh / 2.0, t(o), 12.0, 500, white(if j == cur { 0xFF } else { 0xB3 }), 0.0);
                        cx += sw;
                    }
                    ry += CHOICE_H;
                }
                Row::Swatches(k, label) => {
                    let cy = ry + CHOICE_H / 2.0;
                    ui.text_mid(x + INSET, cy, t(label), 13.0, 400, white(0xEB), 0.0);
                    let row = CHOICES.iter().position(|&key| key == k).unwrap() as u32;
                    let cur = self.value(k).round() as usize;
                    let is_lp = k == Key::LaunchpadTintColor;
                    let custom = if is_lp {
                        let rgb = config::parse_hex_rgb(&self.cfg.launchpad_tint_color);
                        (cur == LP_TINT_CUSTOM && rgb != (0, 0, 0)).then_some(rgb)
                    } else {
                        config::tint_rgb(&self.cfg.dock_tint_color).filter(|_| cur == TINT_CUSTOM)
                    };
                    const R: f32 = 9.0;
                    const STEP: f32 = 28.0;
                    let n = if is_lp { LP_TINT_CUSTOM + 1 } else { TINT_COLOR_NAMES.len() };
                    let x0 = x + w - INSET - R - (n - 1) as f32 * STEP;
                    for j in 0..n {
                        let cx = x0 + j as f32 * STEP;
                        let hov = ui.hit(ID_CHOICE + 10 * row + j as u32, cx - R - 3.0, cy - R - 3.0, 2.0 * R + 6.0, 2.0 * R + 6.0);
                        if hov || j == cur { ui.circle(cx, cy, R + 3.0, white(if j == cur { 0xD0 } else { 0x40 })); }
                        if is_lp && j == 0 {
                            ui.circle(cx, cy, R, (110, 114, 122, 255));
                            ui.line(cx - 5.0, cy + 5.0, cx + 5.0, cy - 5.0, 1.5, white(0xEB));
                        } else if (!is_lp && j < config::TINT_COLORS.len()) || (is_lp && j <= config::TINT_COLORS.len()) {
                            let idx = if is_lp { j - 1 } else { j };
                            let (r, g, b) = config::TINT_COLORS[idx].1;
                            ui.circle(cx, cy, R, (r, g, b, 255));
                        } else if let Some((r, g, b)) = custom {
                            ui.circle(cx, cy, R, (r, g, b, 255));
                        } else {
                            // the picker: a ring of the named colours around a plus
                            for (q, (_, (r, g, b))) in config::TINT_COLORS.iter().enumerate() {
                                let a = q as f32 / config::TINT_COLORS.len() as f32 * std::f32::consts::TAU;
                                ui.circle(cx + 4.5 * a.cos(), cy + 4.5 * a.sin(), 4.6, (*r, *g, *b, 255));
                            }
                            ui.glyph(cx, cy, '\u{E710}', 8.0, white(0xFF));
                        }
                        if j == cur && !(is_lp && j == 0) { ui.circle(cx, cy, 3.0, white(0xFF)); }
                    }
                    ry += CHOICE_H;
                }
                Row::Note(s) => {
                    let s = t(s);
                    let nh = note_h(ui, s, w);
                    ui.text_wrap(x + INSET, ry + 8.0, s, 11.5, 400, white(0x80), w - 2.0 * INSET);
                    ry += nh;
                }
            }
            if i + 1 < n && !matches!(rows[i + 1], Row::Note(_)) {
                ui.fill(x + INSET, ry - 0.5, w - 2.0 * INSET, 1.0, 0.0, white(0x14));
            }
        }
        ry
    }
}

/// A setting's value as the window shows it: a switch as 0/1, a choice as its index.
fn value_of(c: &Config, k: Key) -> f64 {
    let b = |x: bool| if x { 1.0 } else { 0.0 };
    match k {
        Key::IconSize => c.icon_size,
        Key::Magnify => c.magnify,
        Key::GenieMs => c.genie_ms,
        Key::MagnifySpeed => c.magnify_speed,
        Key::HideDelay => c.hide_delay_ms,
        Key::HideSpeed => c.hide_speed,
        Key::InterfaceFont => crate::gfx::interface_font_index(&c.interface_font) as f64,
        Key::Language => LANGUAGES.iter().position(|&(code, _)| code == c.language).unwrap_or(0) as f64,
        Key::LaunchpadStyle => STYLES.iter().position(|l| *l == c.launchpad_style).unwrap_or(0) as f64,
        Key::Seasonal => SEASONS.iter().position(|l| *l == c.seasonal).unwrap_or(0) as f64,
        Key::DockTint => config::TINTS.iter().position(|l| *l == c.dock_tint).unwrap_or(0) as f64,
        // a #RRGGBB from config.json highlights none of the named ones
        Key::DockTintColor => config::TINT_COLORS.iter().position(|(n, _)| n.eq_ignore_ascii_case(&c.dock_tint_color)).map_or(TINT_CUSTOM as f64, |i| i as f64),
        Key::DockTintStrength => c.dock_tint_strength,
        Key::DockIconShadow => b(c.dock_icon_shadow),
        Key::DockShadowDepth => c.dock_shadow_depth,
        Key::DockIconReflection => b(c.dock_icon_reflection),
        Key::DockReflectionOpacity => c.dock_reflection_opacity,
        Key::LaunchpadTintColor => {
            if c.launchpad_tint_color.is_empty() {
                0.0
            } else {
                let rgb = config::parse_hex_rgb(&c.launchpad_tint_color);
                config::TINT_COLORS.iter().position(|(_, c_rgb)| *c_rgb == rgb)
                    .map_or(LP_TINT_CUSTOM as f64, |i| (i + 1) as f64)
            }
        }
        Key::LaunchpadDim => c.launchpad_dim,
        Key::LaunchpadBlur => c.launchpad_blur,
        Key::LaunchpadAurora => b(c.launchpad_aurora),
        Key::DockGap => c.dock_gap,
        Key::Snow => b(c.snow),
        Key::AutoHide => b(c.auto_hide),
        Key::AutoHideWhenMaximized => b(c.auto_hide_when_maximized),
        Key::Recents => b(c.show_recents),
        Key::WindowFan => b(c.window_fan),
        Key::Downloads => b(c.downloads_stack),
        Key::Batteries => b(c.dock_batteries),
        Key::Power => b(c.dock_power),
        Key::Tiles => b(c.icon_tiles),
        Key::Badges => b(c.badges),
        Key::HideTaskbar => b(c.hide_taskbar),
        Key::HideDesktopIcons => b(c.hide_desktop_icons),
        Key::MenuBar => b(c.menu_bar),
        Key::Widgets => b(c.desktop_widgets),
        Key::Switcher => b(c.app_switcher),
        Key::ThisScreen => b(c.switcher_this_screen),
        Key::PerWindow => b(c.switcher_per_window),
        Key::WinSpotlight => b(c.win_spotlight),
        Key::MiddleClickScreenshot => b(c.middle_click_screenshot),
        Key::BatteryPct => b(c.battery_percent),
        Key::SecondaryDocks => b(c.secondary_docks),
        Key::AiUsage => b(c.ai_usage),
        Key::ClaudeOAuth => b(c.claude_usage_oauth),
        Key::TrayIcons => b(c.tray_icons),
        Key::MenuBarSolid => b(c.menu_bar_solid),
        Key::MenuBarAutoHide => b(c.menu_bar_auto_hide),
        Key::Genie => b(c.genie),
        Key::ReduceMotion => b(c.reduce_motion),
        Key::LiveGlass => b(c.live_glass),
        Key::DockGlassPlate => b(c.dock_glass_plate),
        Key::LaunchBounce => b(c.launch_bounce),
        Key::LaunchTransition => b(c.launch_transition),
        Key::WallpaperEnabled => b(c.wallpaper_enabled),
        Key::WallpaperShuffle => b(c.wallpaper_shuffle),
        Key::WallpaperForceOverride => b(c.wallpaper_force_override),
        Key::WallpaperInterval => match c.wallpaper_interval_mins { 1 => 0.0, 5 => 1.0, 15 => 2.0, 60 => 4.0, _ => 3.0 },
        Key::LaunchpadHideTools => b(c.launchpad_hide_tools),
        Key::DynamicIsland => b(c.dynamic_island),
        Key::IslandStyle => ISLAND_STYLES.iter().position(|s| *s == c.island_style).unwrap_or(0) as f64,
    }
}

fn note_h(ui: &Ui, s: &str, w: f32) -> f32 {
    let lines = ui.wrapped_lines(s, 11.5, 400, w - 2.0 * INSET);
    lines.len() as f32 * ui.line_h(11.5, 400) + 16.0
}

const ALL: [Key; 61] = [
    Key::IconSize, Key::Magnify, Key::AutoHide, Key::AutoHideWhenMaximized, Key::Recents, Key::WindowFan, Key::Downloads, Key::Batteries, Key::Power, Key::Tiles, Key::Badges,
    Key::HideTaskbar, Key::MenuBar, Key::Widgets, Key::Switcher, Key::ThisScreen, Key::PerWindow, Key::WinSpotlight, Key::BatteryPct, Key::AiUsage, Key::ClaudeOAuth,
    Key::TrayIcons, Key::SecondaryDocks, Key::Genie, Key::GenieMs, Key::MagnifySpeed, Key::HideDelay, Key::HideSpeed, Key::ReduceMotion,
    Key::Language, Key::InterfaceFont, Key::LaunchpadStyle, Key::Seasonal, Key::Snow, Key::LiveGlass, Key::DockGlassPlate, Key::LaunchBounce,
    Key::DockTint, Key::DockTintColor, Key::DockTintStrength, Key::DockIconShadow, Key::DockShadowDepth, Key::DockIconReflection, Key::DockReflectionOpacity,
    Key::LaunchpadTintColor, Key::LaunchpadDim, Key::LaunchpadBlur, Key::LaunchpadAurora, Key::DockGap, Key::MenuBarSolid,
    Key::WallpaperEnabled, Key::WallpaperShuffle, Key::WallpaperForceOverride, Key::WallpaperInterval,
    Key::LaunchpadHideTools, Key::DynamicIsland, Key::IslandStyle,
    Key::MenuBarAutoHide, Key::LaunchTransition, Key::MiddleClickScreenshot, Key::HideDesktopIcons,
];

fn id_of(k: Key) -> u32 {
    ALL.iter().position(|&x| x == k).unwrap_or(0) as u32 + 1
}

const KNOB: f32 = 9.0;

/// macOS settings slider: thin track, accent fill up to a white knob.
pub(crate) fn slider(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, f: f32) {
    // the spot spans the track exactly, so the press fraction is the value
    ui.hit(id, x, y - 6.0, w, 2.0 * KNOB + 12.0);
    let cy = y + KNOB;
    ui.fill(x, cy - 2.0, w, 4.0, 2.0, white(0x33));
    let kx = x + w * f;
    ui.fill(x, cy - 2.0, (kx - x).max(4.0), 4.0, 2.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
    let kx = kx.clamp(x + KNOB, x + w - KNOB);
    ui.circle(kx, cy + 1.0, KNOB, (0, 0, 0, 0x40));
    ui.circle(kx, cy, KNOB, white(255));
}

pub(crate) fn button(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, text: &str, primary: bool) {
    let hov = ui.hit(id, x, y, w, 30.0);
    let fill = match (primary, hov) {
        (true, false) => (ACCENT.0, ACCENT.1, ACCENT.2, 255),
        (true, true) => (0x30, 0x98, 0xFF, 255),
        (false, false) => white(0x1C),
        (false, true) => white(0x2A),
    };
    ui.fill(x, y, w, 30.0, 8.0, fill);
    let tw = ui.text_w(text, 13.0, 500);
    ui.text_mid(x + (w - tw) / 2.0, y + 15.0, text, 13.0, 500, white(0xF2), 0.0);
}

/// A button for a step that cannot be undone, asking to be clicked again.
pub(crate) fn button_red(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, text: &str) {
    let hov = ui.hit(id, x, y, w, 30.0);
    ui.fill(x, y, w, 30.0, 8.0, if hov { (0xFF, 0x4D, 0x45, 255) } else { (0xE5, 0x3E, 0x36, 255) });
    let tw = ui.text_w(text, 13.0, 500);
    ui.text_mid(x + (w - tw) / 2.0, y + 15.0, text, 13.0, 500, white(0xFF), 0.0);
}

/// Close, minimize, zoom: macOS window buttons at the left of the title row, their marks shown on hover.
pub(crate) fn traffic_lights(ui: &mut Ui, cy: f32) {
    const R: f32 = 6.0;
    const STEP: f32 = 20.0;
    let x0 = 2.0 + R;
    // one hover for the group, like macOS: all three marks show together
    let over: Vec<bool> = (0..3).map(|i| ui.hit(ID_CLOSE + i, x0 + i as f32 * STEP - R - 2.0, cy - R - 3.0, 2.0 * R + 4.0, 2.0 * R + 6.0)).collect();
    let hov = over.iter().any(|&h| h);
    let colors = [(0xFF, 0x5F, 0x57, 255), (0xFE, 0xBC, 0x2E, 255), (0x28, 0xC8, 0x40, 255)];
    let mark = (0x4D, 0x00, 0x00, 0xCC);
    for (i, c) in colors.iter().enumerate() {
        let cx = x0 + i as f32 * STEP;
        ui.circle(cx, cy, R, *c);
        if !hov {
            continue;
        }
        let d = 2.6;
        match i {
            0 => {
                ui.line(cx - d, cy - d, cx + d, cy + d, 1.2, mark);
                ui.line(cx - d, cy + d, cx + d, cy - d, 1.2, mark);
            }
            1 => ui.line(cx - 3.2, cy, cx + 3.2, cy, 1.2, mark),
            _ => {
                ui.line(cx - 3.2, cy, cx + 3.2, cy, 1.2, mark);
                ui.line(cx, cy - 3.2, cx, cy + 3.2, 1.2, mark);
            }
        }
    }
}

impl Content for Settings {
    fn width(&self) -> f32 {
        W
    }

    fn padding(&self) -> (f32, f32) {
        (20.0, 14.0)
    }

    fn drag_area(&self, _x: f32, y: f32) -> bool {
        y < TITLE_H + 4.0
    }

    fn redraw_on_move(&self) -> bool {
        false // rows light up per spot; a slider being dragged redraws through the press
    }

    fn opened(&mut self, hwnd: isize) {
        crate::wallpaper::thumb_sink(hwnd);
    }

    fn closing(&mut self) {
        crate::wallpaper::clear_thumb_cache();
    }

    fn data(&mut self) {
        crate::wallpaper::thumbnail_pump();
    }

    fn visible(&mut self, top: f32, height: f32) {
        self.view = (top, height);
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let cw = ui.w;
        traffic_lights(ui, TITLE_H / 2.0);
        let ver = format!("v{}", crate::update::CURRENT);
        let vw = ui.text_w(&ver, 11.5, 400);
        ui.text_mid(cw - vw, TITLE_H / 2.0, &ver, 11.5, 400, white(0x66), 0.0);
        let top = TITLE_H + 14.0;

        // sidebar: one page at a time, like System Settings
        let mut sy = top;
        for (i, &(name, icon, (r, g, b))) in PANES.iter().enumerate() {
            let hov = ui.hit(ID_PANE + i as u32, 0.0, sy, SIDE_W, 30.0);
            if i == self.pane {
                ui.fill(0.0, sy, SIDE_W, 30.0, 7.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
            } else if hov {
                ui.fill(0.0, sy, SIDE_W, 30.0, 7.0, white(0x14));
            }
            ui.fill(8.0, sy + 5.0, 20.0, 20.0, 5.5, (r, g, b, 255));
            ui.glyph(18.0, sy + 15.0, icon, 11.0, white(0xFF));
            ui.text_mid(38.0, sy + 15.0, t(name), 13.0, if i == self.pane { 600 } else { 400 }, white(if i == self.pane { 0xFF } else { 0xE0 }), SIDE_W - 44.0);
            sy += 32.0;
        }
        let due = self.restart_due();
        let bottom = top + PANE_H;
        if due {
            let msg = t("Restart MacDock to apply the menu bar, widgets and Alt+Tab changes.");
            let mh = ui.wrapped_lines(msg, 11.5, 400, SIDE_W - 8.0).len() as f32 * ui.line_h(11.5, 400);
            ui.text_wrap(4.0, bottom - 40.0 - mh - 8.0, msg, 11.5, 400, white(0xD9), SIDE_W - 8.0);
            button(ui, ID_RESTART, 0.0, bottom - 30.0, SIDE_W, t("Restart MacDock"), true);
        }

        // the page
        let x = SIDE_W + COL_GAP;
        let pw = cw - x;
        ui.text(x + 4.0, top - 4.0, t(PANES[self.pane].0), 20.0, 700, white(0xF2), 0.0);
        let mut y = top + 34.0;
        // the dynamic wallpaper app is looked for here, once per redraw at most every five seconds
        let live = self.live_wallpaper();
        for (title, rows) in pane_groups(self.pane, &self.cfg.clone(), live) {
            y = self.group(ui, x, y, pw, title, &rows) + 16.0;
        }
        let bw = (pw - 10.0) / 2.0;
        match self.pane {
            3 => {
                button(ui, ID_WIDGETS, x, y, pw, t("Edit Widgets…"), false);
                y += 40.0;
            }
            4 => {
                button(ui, ID_RESET, x, y, bw, t("Reset Animations"), false);
                y += 40.0;
            }
            5 => {
                y += ui.text_wrap(x + 4.0, y, t("Changes apply right away and are saved to config.json."), 11.5, 400, white(0x80), pw - 8.0) + 10.0;
                button(ui, ID_RESTART, x, y, bw, t("Restart MacDock"), due);
                button(ui, ID_CONFIG, x + bw + 10.0, y, bw, t("Open config.json"), false);
                y += 40.0;
                if self.confirm_reset {
                    button_red(ui, ID_RESET_ALL, x, y, bw, t("Click again to reset"));
                } else {
                    button(ui, ID_RESET_ALL, x, y, bw, t("Reset to Defaults"), false);
                }
                y += 40.0;
            }
            6 if !self.cfg.wallpaper_enabled => {
                // Off means Windows (or Wallpaper Engine, Lively, …) owns the wallpaper: one clear
                // sentence instead of a source picker and a grid nobody can use from here.
                let hint = crate::i18n::fmt!(
                    "Wallpaper is managed by Windows or an external app such as Wallpaper Engine, so the MacDock slideshow is off. Turn the switch above on to rotate your own pictures.",
                    "当前由外部壁纸软件（如 Wallpaper Engine）或 Windows 系统管理壁纸，MacDock 壁纸轮播已完全关闭。如需轮播自己的图片，请打开上方的开关。"
                );
                ui.text_wrap(x + 4.0, y, &hint, 12.0, 400, white(0x9A), pw - 8.0);
                y += ui.wrapped_lines(&hint, 12.0, 400, pw - 8.0).len() as f32 * ui.line_h(12.0, 400) + 8.0;
            }
            6 => {
                let source = if self.cfg.wallpaper_source.is_empty() {
                    t("No wallpaper source selected").to_string()
                } else {
                    self.cfg.wallpaper_source.clone()
                };
                ui.text_wrap(x + 4.0, y, &source, 11.0, 400, white(0x99), pw - 8.0);
                y += 34.0;
                let bw2 = (pw - 20.0) / 3.0;
                button(ui, ID_WALLPAPER_FOLDER, x, y, bw2, t("Choose Folder"), false);
                button(ui, ID_WALLPAPER_ZIP, x + bw2 + 10.0, y, bw2, t("Choose ZIP"), false);
                button(ui, ID_WALLPAPER_NEXT, x + 2.0 * (bw2 + 10.0), y, bw2, t("Next"), true);
                y += 40.0;
                let bw2 = (pw - 10.0) / 2.0;
                button(ui, ID_WALLPAPER_ALL, x, y, bw2, t("Select All"), false);
                button(ui, ID_WALLPAPER_CLEAR, x + bw2 + 10.0, y, bw2, t("Clear"), false);
                y += 40.0;
                // the pictures come from the cache: listing a folder or reading a ZIP per frame is
                // what made the panel stall while the mouse moved
                let (page, total, pages, selected_count) = self.wallpaper_page_view();
                if total > 0 {
                    // "12 of 240 selected" — the slider counts what the slideshow will actually use
                    let count = crate::i18n::fmt!("{} of {} selected", "已选 {} / {} 张", selected_count, total);
                    ui.text_mid(x + 4.0, y + 6.0, &count, 11.5, 400, white(0x99), pw - 8.0);
                    y += 22.0;
                }
                if total == 0 {
                    y += ui.text_wrap(x + 4.0, y, t("Choose a folder or a ZIP to see the pictures in it."), 11.5, 400, white(0x80), pw - 8.0) + 6.0;
                } else {
                    // 3 × 3 screen-shaped cards per page
                    let gap = 8.0;
                    let card_w = (pw - 16.0) / 3.0;
                    let img_h = (card_w - 8.0) * 9.0 / 16.0;
                    let card_h = 98.0;
                    let (vt, vh) = self.view;
                    for (slot, entry) in page.iter().enumerate() {
                        let cx = x + (slot % 3) as f32 * (card_w + gap);
                        let cy = y + (slot / 3) as f32 * (card_h + gap);
                        let selected = crate::wallpaper::is_entry_selected(&self.cfg, entry);
                        let hov = ui.hit(ID_WALLPAPER_ENTRY + slot as u32, cx, cy, card_w, card_h);
                        // only the pictures the panel can actually show are worth decoding
                        let seen = cy + card_h >= vt - 80.0 && cy <= vt + vh + 80.0;
                        let bg = white(if selected { 0x1E } else if hov { 0x16 } else { 0x10 });
                        ui.fill(cx, cy, card_w, card_h, 9.0, bg);
                        if seen {
                            match crate::wallpaper::thumbnail(&self.cfg.wallpaper_source, entry) {
                                Some(pm) => ui.image_rounded(&pm, cx + 4.0, cy + 4.0, card_w - 8.0, img_h, (cx + 4.0, cy + 4.0, card_w - 8.0, img_h), 7.0),
                                None => ui.fill(cx + 4.0, cy + 4.0, card_w - 8.0, img_h, 7.0, white(0x1A)),
                            }
                        } else {
                            ui.fill(cx + 4.0, cy + 4.0, card_w - 8.0, img_h, 7.0, white(0x1A));
                        }
                        let name = entry.rsplit(['/', '\\']).next().unwrap_or(entry);
                        ui.text_mid(cx + 6.0, cy + card_h - 8.0, name, 10.0, 400, white(0xC8), card_w - 12.0);
                        if selected {
                            ui.outline(cx - 1.0, cy - 1.0, card_w + 2.0, card_h + 2.0, 10.0, 2.0, ACCENT4);
                            ui.circle(cx + card_w - 11.0, cy + 11.0, 8.0, ACCENT4);
                            ui.glyph(cx + card_w - 11.0, cy + 11.0, '\u{E73E}', 9.0, white(0xFF));
                        } else {
                            // never selected: a calm outline and an empty ring, so the selected ones
                            // stay the only thing carrying weight
                            ui.outline(cx, cy, card_w, card_h, 9.0, 1.0, white(if hov { 0x44 } else { 0x2A }));
                            ui.circle(cx + card_w - 12.0, cy + 12.0, 8.0, white(0x50));
                            ui.circle(cx + card_w - 12.0, cy + 12.0, 6.0, bg);
                        }
                    }
                    let rows = page.len().div_ceil(3).max(1) as f32;
                    y += rows * (card_h + gap) + 4.0;
                    // pager: nine pictures a page, so a folder of two hundred stays two clicks deep
                    let bw3 = 88.0;
                    button(ui, ID_WALLPAPER_PREV, x, y, bw3, t("Previous"), false);
                    let label = crate::i18n::fmt!("Page {} of {}", "第 {} / {} 页", self.wallpaper_page + 1, pages);
                    let lw = ui.text_w(&label, 11.5, 400);
                    ui.text_mid(x + (pw - lw) / 2.0, y + 15.0, &label, 11.5, 400, white(0x99), 0.0);
                    button(ui, ID_WALLPAPER_NEXT_PAGE, x + pw - bw3, y, bw3, t("Next Page"), false);
                    y += 40.0;
                }
            }
            _ => {}
        }
        y.max(bottom)
    }

    fn press(&mut self, id: u32, fx: f32) {
        self.slide(id, fx, false);
    }

    fn drag(&mut self, id: u32, fx: f32) {
        self.slide(id, fx, false);
    }

    fn release(&mut self, id: u32, fx: f32) {
        self.slide(id, fx, true);
    }

    fn click_at(&mut self, id: u32, fx: f32, owner: HWND, anchor: (i32, i32)) -> Cmd {
        if id == ID_WALLPAPER_FOLDER {
            if let Some(path) = crate::shell::pick_wallpaper_folder(owner) {
                self.cfg.wallpaper_source = path.clone();
                crate::wallpaper::apply_select_all(&mut self.cfg);
                self.wallpaper_page = 0;
                push(Ev::Settings(Change::WallpaperSource(path)));
            }
            return Cmd::None;
        }
        if id == ID_WALLPAPER_ZIP {
            if let Some(path) = crate::shell::pick_wallpaper_zip(owner) {
                self.cfg.wallpaper_source = path.clone();
                crate::wallpaper::apply_select_all(&mut self.cfg);
                self.wallpaper_page = 0;
                push(Ev::Settings(Change::WallpaperSource(path)));
            }
            return Cmd::None;
        }
        let (key, options): (Key, Vec<&str>) = match id {
            ID_LANGUAGE => (Key::Language, LANGUAGES.iter().map(|&(_, name)| t(name)).collect()),
            ID_FONT => (Key::InterfaceFont, (0..crate::gfx::interface_fonts().len()).map(font_name).collect()),
            _ if id == ID_CHOICE + 10 * CHOICES.iter().position(|&k| k == Key::DockTintColor).unwrap() as u32 + TINT_CUSTOM as u32 => {
                if let Some(rgb) = pick_colour(owner, config::tint_rgb(&self.cfg.dock_tint_color).unwrap_or((10, 132, 255))) {
                    self.set(Key::DockTintColor, CUSTOM_RGB + ((rgb.0 as u32) << 16 | (rgb.1 as u32) << 8 | rgb.2 as u32) as f64, true);
                }
                return Cmd::None;
            }
            _ if id == ID_CHOICE + 10 * CHOICES.iter().position(|&k| k == Key::LaunchpadTintColor).unwrap() as u32 + LP_TINT_CUSTOM as u32 => {
                let cur_rgb = config::parse_hex_rgb(&self.cfg.launchpad_tint_color);
                let init = if cur_rgb == (0, 0, 0) { (24, 59, 107) } else { cur_rgb };
                if let Some(rgb) = pick_colour(owner, init) {
                    self.set(Key::LaunchpadTintColor, CUSTOM_RGB + ((rgb.0 as u32) << 16 | (rgb.1 as u32) << 8 | rgb.2 as u32) as f64, true);
                }
                return Cmd::None;
            }
            _ => return self.click(id, fx),
        };
        let selected = self.value(key) as usize;
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return Cmd::None };
            for (index, name) in options.iter().enumerate() {
                let label = crate::shell::wide(name);
                let flags = if index == selected { MF_STRING | MF_CHECKED } else { MF_STRING };
                if AppendMenuW(menu, flags, index + 1, PCWSTR(label.as_ptr())).is_err() {
                    let _ = DestroyMenu(menu);
                    return Cmd::None;
                }
            }
            let mut flags = TPM_RETURNCMD | TPM_NONOTIFY;
            let mut y = anchor.1;
            if id == ID_FONT {
                let dpi = GetDpiForWindow(owner).max(96);
                let monitor = MonitorFromPoint(POINT { x: anchor.0, y }, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                let height = if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                    let (edge, height, upwards) = font_menu_layout(y, mi.rcWork.top, mi.rcWork.bottom, dpi);
                    y = edge;
                    if upwards { flags |= TPM_BOTTOMALIGN; }
                    height
                } else {
                    280 * dpi / 96
                };
                let info = MENUINFO { cbSize: std::mem::size_of::<MENUINFO>() as u32, fMask: MIM_MAXHEIGHT, cyMax: height, ..Default::default() };
                if SetMenuInfo(menu, &info).is_err() {
                    let _ = DestroyMenu(menu);
                    return Cmd::None;
                }
            }
            let choice = TrackPopupMenu(menu, flags, anchor.0, y, 0, owner, None).0;
            let _ = DestroyMenu(menu);
            if choice > 0 {
                self.set(key, (choice - 1) as f64, true);
            }
        }
        Cmd::None
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        // a second click on Reset to Defaults confirms it; anything else in between cancels
        let confirming = std::mem::take(&mut self.confirm_reset);
        match id {
            ID_RESET_ALL if !confirming => self.confirm_reset = true,
            ID_RESET_ALL => {
                for (k, v) in defaults_differing(&self.cfg) {
                    apply(&mut self.cfg, k, v);
                }
                crate::i18n::set(&self.cfg.language);
                push(Ev::Settings(Change::ResetAll));
            }
            ID_CLOSE => return Cmd::Close,
            ID_MIN => return Cmd::Minimize,
            ID_ZOOM => return Cmd::Zoom,
            ID_RESTART => push(Ev::Settings(Change::Restart)),
            _ if (ID_PANE..ID_PANE + PANES.len() as u32).contains(&id) => self.pane = (id - ID_PANE) as usize,
            ID_CONFIG => push(Ev::Settings(Change::OpenConfig)),
            ID_WIDGETS => push(Ev::Settings(Change::EditWidgets(usize::MAX))),
            ID_RESET => {
                reset_animations(&mut self.cfg);
                push(Ev::Settings(Change::ResetAnimations));
            }
            ID_WALLPAPER_ALL => {
                crate::wallpaper::apply_select_all(&mut self.cfg);
                push(Ev::Settings(Change::WallpaperSelectAll));
            }
            ID_WALLPAPER_CLEAR => {
                crate::wallpaper::apply_clear(&mut self.cfg);
                push(Ev::Settings(Change::WallpaperClear));
            }
            ID_WALLPAPER_NEXT => push(Ev::Settings(Change::WallpaperNext)),
            ID_WALLPAPER_PREV => self.wallpaper_page = self.wallpaper_page.saturating_sub(1),
            ID_WALLPAPER_NEXT_PAGE => self.wallpaper_page += 1,
            _ if (ID_WALLPAPER_ENTRY..ID_WALLPAPER_ENTRY + WALLPAPER_PAGE_SIZE as u32).contains(&id) => {
                // the nine cards on this page, in the same order the grid drew them
                let idx = self.wallpaper_page * WALLPAPER_PAGE_SIZE + (id - ID_WALLPAPER_ENTRY) as usize;
                // the list is the one the grid drew: a click must not scan the folder again
                self.refresh_wp_entries();
                if let Some(entry) = self.cached_wp_entries.get(idx).cloned() {
                    let all = self.cached_wp_entries.clone();
                    crate::wallpaper::apply_toggle_with(&mut self.cfg, &entry, &all);
                    push(Ev::Settings(Change::WallpaperToggle(entry, all)));
                }
            }
            _ if (ID_CHOICE..ID_CHOICE + 10 * CHOICES.len() as u32).contains(&id) => {
                let offset = id - ID_CHOICE;
                self.set(CHOICES[(offset / 10) as usize], (offset % 10) as f64, true)
            }
            _ => {
                if let Some(k) = Self::key_of(id).filter(|&k| Self::range(k).is_none()) {
                    let v = if self.value(k) >= 0.5 { 0.0 } else { 1.0 };
                    self.set(k, v, true);
                }
            }
        }
        Cmd::None
    }
}

/// The Windows colour picker, opened on `start`; the picked colour, or None when cancelled.
fn pick_colour(owner: HWND, start: (u8, u8, u8)) -> Option<(u8, u8, u8)> {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CHOOSECOLORW, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT};
    thread_local! {
        // the picker's 16 custom colour slots, kept while MacDock runs
        static SLOTS: std::cell::RefCell<[COLORREF; 16]> = const { std::cell::RefCell::new([COLORREF(0xFFFFFF); 16]) };
    }
    let bgr = |(r, g, b): (u8, u8, u8)| COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16);
    SLOTS.with(|slots| {
        let mut slots = slots.borrow_mut();
        let mut cc = CHOOSECOLORW {
            lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: owner,
            rgbResult: bgr(start),
            lpCustColors: slots.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
            ..Default::default()
        };
        unsafe { ChooseColorW(&mut cc) }.as_bool().then(|| {
            let c = cc.rgbResult.0;
            ((c & 0xFF) as u8, (c >> 8 & 0xFF) as u8, (c >> 16 & 0xFF) as u8)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_colour_from_the_picker() {
        let mut c = Config::default();
        assert!(apply(&mut c, Key::DockTintColor, CUSTOM_RGB + 0x12AB34 as f64));
        assert_eq!((c.dock_tint.as_str(), c.dock_tint_color.as_str()), ("color", "#12AB34"));
        assert_eq!(value_of(&c, Key::DockTintColor), TINT_CUSTOM as f64);
        assert!(!apply(&mut c, Key::DockTintColor, TINT_CUSTOM as f64), "Custom… alone changes nothing");
        assert!(apply(&mut c, Key::DockTintColor, 1.0));
        assert_eq!(c.dock_tint_color, "purple");
    }

    #[test]
    fn switches_toggle_and_sliders_clamp() {
        let mut c = Config::default();
        assert!(apply(&mut c, Key::SecondaryDocks, 0.0));
        assert!(!c.secondary_docks);
        assert!(apply(&mut c, Key::SecondaryDocks, 1.0));
        assert!(c.secondary_docks);
        assert!(apply(&mut c, Key::AutoHide, 1.0));
        assert!(c.auto_hide);
        assert!(!apply(&mut c, Key::AutoHide, 1.0));
        apply(&mut c, Key::GenieMs, 99999.0);
        assert_eq!(c.genie_ms, config::GENIE_MS.1);
        apply(&mut c, Key::IconSize, 47.6);
        assert_eq!(c.icon_size, 48.0);
        assert!(apply(&mut c, Key::Language, 2.0));
        assert_eq!(c.language, "id");
        assert!(apply(&mut c, Key::Language, 3.0));
        assert_eq!(c.language, "zh-CN");
        c.reduce_motion = true;
        reset_animations(&mut c);
        assert!(!c.reduce_motion);
        assert_eq!(c.genie_ms, 560.0);
    }

    #[test]
    fn font_menu_fits_the_work_area() {
        assert_eq!(font_menu_layout(100, 0, 900, 96), (100, 280, false));
        assert_eq!(font_menu_layout(830, 0, 900, 96), (804, 280, true));
        assert_eq!(font_menu_layout(-90, -400, 0, 144), (-129, 259, true));
        assert_eq!(font_menu_layout(140, 0, 300, 96), (140, 152, false));
    }

    #[test]
    fn reset_all_brings_every_setting_back() {
        let mut c = Config::default();
        assert!(defaults_differing(&c).is_empty());
        c.pinned = vec!["x.exe".into()];
        apply(&mut c, Key::IconSize, 80.0);
        apply(&mut c, Key::WindowFan, 0.0);
        apply(&mut c, Key::Language, 2.0);
        apply(&mut c, Key::ReduceMotion, 1.0);
        let diff = defaults_differing(&c);
        assert_eq!(diff.len(), 4);
        for (k, v) in diff {
            apply(&mut c, k, v);
        }
        assert!(defaults_differing(&c).is_empty());
        assert_eq!(c.pinned, vec!["x.exe".to_string()]); // not a setting of this window
    }

    #[test]
    fn dock_gap_rounds_and_clamps() {
        let mut c = Config::default();
        assert_eq!(c.dock_gap, 6.0, "the default keeps the dock where it was");
        assert!(apply(&mut c, Key::DockGap, 0.4));
        assert_eq!(c.dock_gap, 0.0);
        assert!(apply(&mut c, Key::DockGap, 99.0));
        assert_eq!(c.dock_gap, config::DOCK_GAP.1);
    }

    #[test]
    fn every_key_has_an_id() {
        for (i, k) in ALL.iter().enumerate() {
            assert_eq!(id_of(*k), i as u32 + 1);
            assert_eq!(Settings::key_of(i as u32 + 1), Some(*k));
        }
        assert!(ALL.len() < ID_RESTART as usize);
    }

    /// Render the window to target/settings.png and settings_id.png (cargo test snapshot -- --ignored).
    #[test]
    #[ignore]
    fn snapshot() {
        for (lang, file) in [("en", "settings"), ("id", "settings_id"), ("zh-CN", "settings_zh_cn")] {
            crate::i18n::set(lang);
            let mut s = Settings::new(&Config::default());
            s.cfg.menu_bar = false; // show the restart state
            s.cfg.language = lang.into();
            let (w, h, px) = crate::flyout::snapshot(&mut s, 1.25);
            let path = format!(r"{}\target\{file}.png", env!("CARGO_MANIFEST_DIR"));
            assert!(crate::gfx::save_png(&path, w, h, &px));
            if crate::gfx::interface_fonts().len() > 1 {
                assert!(apply(&mut s.cfg, Key::InterfaceFont, 1.0));
                crate::gfx::set_interface_font(&s.cfg.interface_font);
                assert_eq!(crate::gfx::ui_face(), s.cfg.interface_font);
                let (_, _, alternate) = crate::flyout::snapshot(&mut s, 1.25);
                assert_ne!(alternate.as_slice(), px.as_slice(), "font selection should repaint Settings");
                crate::gfx::set_interface_font("auto");
            }
        }
        crate::i18n::set("en");
    }

    /// Render the wallpaper pane to target/pane6.png and target/pane6_off.png
    /// (cargo test pane_six_snapshot -- --ignored), to check the grid and the "off" state by eye.
    #[test]
    #[ignore]
    fn pane_six_snapshot() {
        let dir = std::env::temp_dir().join(format!("macdock-pane6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("make the folder");
        let (iw, ih) = (640u32, 360u32);
        for i in 0..10u32 {
            let mut px = vec![0u8; (iw * ih * 4) as usize];
            for (n, p) in px.chunks_mut(4).enumerate() {
                let x = (n as u32 % iw) as u32;
                let y = (n as u32 / iw) as u32;
                p.copy_from_slice(&[
                    (x / 2 + i * 20) as u8,
                    (y / 3 + i * 10) as u8,
                    (200u32.saturating_sub(i * 15)) as u8,
                    255,
                ]);
            }
            let path = dir.join(format!("{i:02}.png"));
            assert!(crate::gfx::save_png(path.to_str().expect("utf-8 path"), iw, ih, &px));
        }
        let mut c = Config::default();
        c.wallpaper_enabled = true;
        c.wallpaper_source = dir.to_string_lossy().into_owned();
        crate::gfx::set_interface_font(&c.interface_font);
        let mut s = Settings::new(&c);
        s.pane = 6;
        // the first pass queues the pictures, the second draws whatever the worker finished
        let _ = crate::flyout::snapshot(&mut s, 1.0);
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let (w, h, px) = crate::flyout::snapshot(&mut s, 1.0);
        let path = format!(r"{}\target\pane6.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, w, h, &px));

        // the "off" state: one sentence, no picker, no grid
        s.cfg.wallpaper_enabled = false;
        let (w, h, px) = crate::flyout::snapshot(&mut s, 1.0);
        let path = format!(r"{}\target\pane6_off.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, w, h, &px));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
