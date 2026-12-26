//! %APPDATA%\MacDock\config.json, shared with the C# build (same keys, same defaults as Config.cs).

use serde_json::{json, Map, Value};

#[derive(Clone)]
pub struct Config {
    pub wallpaper_enabled: bool,
    pub wallpaper_source: String,
    pub wallpaper_selected: Vec<String>,
    /// Checkbox mode: while off every picture in the source is in the slideshow and the list stays
    /// empty; turning a card off records the remaining ones explicitly and flips this on.
    pub wallpaper_custom_selection: bool,
    pub wallpaper_interval_mins: u32,
    pub wallpaper_shuffle: bool,
    pub wallpaper_force_override: bool,
    pub pinned: Vec<String>,
    pub icon_size: f64,
    pub magnify: f64,
    /// Gap between the dock and the bottom of the screen, in DIPs (0: the plate touches the edge).
    pub dock_gap: f64,
    pub hide_taskbar: bool,
    pub hide_desktop_icons: bool,
    pub menu_bar: bool,
    pub genie: bool,
    /// Put every app icon on a macOS-style squircle tile.
    pub icon_tiles: bool,
    /// Slide the dock away until the pointer touches the bottom edge (no space reserved for it).
    pub auto_hide: bool,
    /// Automatically hide the dock when the foreground window on its monitor is maximized.
    pub auto_hide_when_maximized: bool,
    /// Red unread badges from window titles and Action Center toasts.
    pub badges: bool,
    /// Host the notification-area icons behind a ^ item in the menu bar.
    pub tray_icons: bool,
    /// A maximized window under the menu bar turns the bar solid (dark or light by theme), as macOS does; off keeps
    /// the bar as it is over every window.
    pub menu_bar_solid: bool,
    /// Automatically hide the top menu bar until the pointer touches the top edge of the screen.
    pub menu_bar_auto_hide: bool,
    /// Claude Code / Codex token burn and limits in the menu bar, read from their local logs.
    pub ai_usage: bool,
    /// Tokens per 5-hour Claude block that count as 100% (Claude Code logs no limit itself). None = no %.
    pub claude_limit_5h: Option<u64>,
    /// Ask Anthropic's usage endpoint (with Claude Code's own login) for Claude's real 5-hour / weekly limits.
    pub claude_usage_oauth: bool,
    /// Dock item key → image or exe the user picked as its icon (right-click → Change Icon…).
    pub icon_overrides: Map<String, Value>,
    /// Up to 3 apps that ran unpinned and quit, newest first, shown after a divider like macOS
    /// ({Key, Launch, Exe, Aumid, Name}).
    pub recent: Vec<Value>,
    pub show_recents: bool,
    /// Ask GitHub for a newer MacDock release at start and every 6 hours (nothing installs without a click).
    pub update_check: bool,
    /// Hovering an app with two or more windows fans their snapshots out above its icon.
    pub window_fan: bool,
    /// A tap of the Windows key opens Spotlight instead of Start.
    pub win_spotlight: bool,
    /// Middle-click anywhere to trigger Windows screen snip (ms-screenclip:).
    pub middle_click_screenshot: bool,
    /// Christmas touches (snow, festive dock dots, calendar countdown): "auto" (December only), "on", "off"
    pub seasonal: String,
    /// snow drifting through the menu bar while the Christmas theme is on
    pub snow: bool,
    /// A Downloads folder item before the Trash; click lists the newest files.
    pub downloads_stack: bool,
    /// A Batteries tile before Downloads: the charge of wireless mice, keyboards and headsets (wireless.rs).
    pub dock_batteries: bool,
    /// A Power button tile before the Trash: click for Sleep, Restart, Shut Down and Lock Screen.
    pub dock_power: bool,
    /// The battery percentage next to the battery icon (off like macOS; still shown at 20% or less).
    pub battery_percent: bool,
    /// Show a dock on secondary monitors, in addition to the primary monitor.
    pub secondary_docks: bool,
    /// macOS-style widgets on the desktop (clock, date, battery, system).
    pub desktop_widgets: bool,
    // the widget layout is its own "Widgets" object (widget_cfg.rs), written by the widget window
    /// macOS-style Alt+Tab: one icon per app in a frosted panel (replaces the Windows switcher).
    pub app_switcher: bool,
    /// Alt+Tab lists only the windows on the monitor it opens on (and the current virtual desktop always).
    pub switcher_this_screen: bool,
    /// Alt+Tab lists each window on its own (titled, in Z-order) instead of one icon per app.
    pub switcher_per_window: bool,
    /// How long the Genie minimize takes, in ms (restoring takes a little less).
    pub genie_ms: f64,
    /// Multiplier on how fast icons grow and shrink under the pointer.
    pub magnify_speed: f64,
    /// How long a hidden dock lingers after the pointer leaves, in ms.
    pub hide_delay_ms: f64,
    /// Multiplier on how fast an auto-hiding dock slides in and out.
    pub hide_speed: f64,
    /// Snap instead of animating: magnification, auto-hide and a very short minimize.
    pub reduce_motion: bool,
    /// The dock's glass shows the app windows behind it, captured live (backdrop.rs). Off: the wallpaper only,
    /// for GPUs or drivers that struggle with window capture.
    pub live_glass: bool,
    /// An app's icon bounces while it starts, as on macOS (#18: some want it still).
    pub launch_bounce: bool,
    /// Play open/close transition animations for apps / Launchpad.
    pub launch_transition: bool,
    /// A colour laid over the dock's glass: "none" (clear, the default), "auto" (dark in Windows dark mode,
    /// light otherwise), "dark", "light" or "color" (dock_tint_color).
    pub dock_tint: String,
    /// For "color": blue, purple, pink, orange, green, or any "#RRGGBB".
    pub dock_tint_color: String,
    /// How strong the tint is, 0 to 1.
    pub dock_tint_strength: f64,
    /// Interface language: "auto" (follow Windows), "en", "id" or "zh-CN".
    pub language: String,
    pub interface_font: String,
    /// All apps: "apps" (the macOS 26 Apps window, the default) or "classic" (the full-screen Launchpad).
    pub launchpad_style: String,
    /// Hide Windows administrative micro-tools & CLI sub-shortcuts from Launchpad and the Apps window.
    pub launchpad_hide_tools: bool,
    /// Dynamic Island capsule at the top center of the primary screen.
    pub dynamic_island: bool,
    /// Dynamic Island style: "pill" (floating capsule) or "notch" (flush with the top edge).
    pub island_style: String,
    /// Show live CPU/GPU/RAM telemetry on Dynamic Island when idle
    pub island_telemetry: bool,
    /// Show Notification Center icon & flyout in the menu bar
    pub notif_center: bool,
    /// Show live network upload/download speed beside the network icon
    pub net_speed: bool,
    /// Show Chinese Lunar calendar date alongside the Gregorian date
    pub show_lunar: bool,
    /// Launchpad adjustable backdrop
    pub launchpad_backdrop_preset: String,
    pub launchpad_blur: f64,
    pub launchpad_dim: f64,
    pub launchpad_vibrancy: f64,
    pub launchpad_aurora: bool,
    pub launchpad_aurora_strength: f64,
    pub launchpad_tint_color: String,
    /// Dock glassification & liveliness beautification
    pub dock_preset: String,
    pub dock_radius: f64,
    pub dock_blur_passes: u32,
    pub dock_refraction: f64,
    pub dock_specular: f64,
    pub dock_glass_opacity: f64,
    pub dock_shadow_depth: f64,
    pub dock_vibrancy: f64,
    pub dock_bounce_power: f64,
    pub dock_hover_glow: bool,
    pub dock_glass_plate: bool,
    pub dock_icon_shadow: bool,
    pub dock_icon_reflection: bool,
    pub dock_reflection_opacity: f64,
    /// Keys we don't know (written by a newer build) survive a save.
    extra: Map<String, Value>,
}

/// Allowed ranges (min, max) of the numeric settings.
pub const ICON_SIZE: (f64, f64) = (16.0, 128.0);
pub const MAGNIFY: (f64, f64) = (1.0, 3.0);
pub const GENIE_MS: (f64, f64) = (150.0, 1500.0);
pub const HIDE_DELAY_MS: (f64, f64) = (0.0, 2000.0);
pub const SPEED: (f64, f64) = (0.25, 4.0);
/// Settings slider range for the gap under the dock, in DIPs
pub const DOCK_GAP: (f64, f64) = (0.0, 24.0);

impl Config {
    /// Per-frame smoothing factor for a rate (1/s) scaled by a speed setting; 1 = jump there now.
    pub fn ease(&self, dt: f64, rate: f64, speed: f64) -> f64 {
        if self.reduce_motion {
            1.0
        } else {
            1.0 - (-dt * rate * speed).exp()
        }
    }

    /// Genie length in seconds for a minimize (false) or a restore (true).
    /// The Christmas theme is on now: always, never, or (auto) through December.
    pub fn festive(&self) -> bool {
        match self.seasonal.as_str() {
            "on" => true,
            "off" => false,
            _ => unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wMonth == 12,
        }
    }

    /// Snow is falling: the theme is on, snow is wanted and motion is not reduced.
    pub fn snowing(&self) -> bool {
        self.snow && !self.reduce_motion && self.festive()
    }

    pub fn genie_secs(&self, restore: bool) -> f64 {
        let s = if self.reduce_motion { 0.15 } else { self.genie_ms / 1000.0 };
        if restore { s * 0.5 / 0.56 } else { s }
    }
}

pub fn dir() -> String {
    format!("{}\\MacDock", std::env::var("APPDATA").unwrap_or_default())
}

pub fn path() -> String {
    format!("{}\\config.json", dir())
}

/// The dock's Apps item (macOS 26's Launchpad icon): opens the Apps window, or the full-screen Launchpad.
pub const APPS_ITEM: &str = "macdock:apps";

/// Values of DockTint, in the order Settings shows them.
pub const TINTS: [&str; 5] = ["none", "auto", "dark", "light", "color"];
/// Named DockTintColor values, in the order Settings shows them (macOS accent colours).
pub const TINT_COLORS: [(&str, (u8, u8, u8)); 5] =
    [("blue", (10, 132, 255)), ("purple", (191, 90, 242)), ("pink", (255, 55, 95)), ("orange", (255, 159, 10)), ("green", (48, 209, 88))];

#[cfg(test)]
mod tint_tests {
    use super::*;
    #[test]
    fn tint_defaults_clear_and_parses_colours() {
        let mut c = Config::default();
        assert_eq!(c.dock_tint_rgba(true), None, "clear glass by default, as in 0.7.0");
        c.dock_tint = "auto".into();
        assert_eq!(c.dock_tint_rgba(true), Some((36, 31, 28, 89)));
        assert_eq!(c.dock_tint_rgba(false), Some((249, 247, 245, 89)));
        c.dock_tint = "color".into();
        c.dock_tint_color = "#FF8000".into();
        c.dock_tint_strength = 1.0;
        assert_eq!(c.dock_tint_rgba(false), Some((255, 128, 0, 255)));
        c.dock_tint_strength = 0.0;
        assert_eq!(c.dock_tint_rgba(false), None);
        assert_eq!(tint_rgb("Purple"), Some((191, 90, 242)));
        assert_eq!(tint_rgb("#12345"), None);
        assert_eq!(tint_rgb("nope"), None);
        let v = Config::from_value(Some(serde_json::json!({"DockTint": "dark", "DockTintColor": "#00ff00", "DockTintStrength": 3.0, "AppsInDock": true}))).unwrap();
        assert_eq!((v.dock_tint.as_str(), v.dock_tint_color.as_str(), v.dock_tint_strength), ("dark", "#00ff00", 1.0));
        let back = Config::from_value(Some(v.to_value())).unwrap();
        assert_eq!(back.dock_tint, "dark");
    }
}

/// A DockTintColor as RGB: a name from TINT_COLORS or "#RRGGBB".
pub fn tint_rgb(s: &str) -> Option<(u8, u8, u8)> {
    if let Some(&(_, c)) = TINT_COLORS.iter().find(|(n, _)| n.eq_ignore_ascii_case(s)) {
        return Some(c);
    }
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some((p(0)?, p(2)?, p(4)?))
}

impl Config {
    /// The colour laid over the dock's glass (RGBA), or None for clear glass.
    pub fn dock_tint_rgba(&self, system_dark: bool) -> Option<(u8, u8, u8, u8)> {
        const DARK: (u8, u8, u8) = (36, 31, 28);
        const LIGHT: (u8, u8, u8) = (249, 247, 245);
        let rgb = match self.dock_tint.as_str() {
            "auto" => if system_dark { DARK } else { LIGHT },
            "dark" => DARK,
            "light" => LIGHT,
            "color" => tint_rgb(&self.dock_tint_color)?,
            _ => return None,
        };
        let a = (self.dock_tint_strength.clamp(0.0, 1.0) * 255.0).round() as u8;
        (a > 0).then_some((rgb.0, rgb.1, rgb.2, a))
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            pinned: [
                r"shell:AppsFolder\Microsoft.Windows.Explorer",
                APPS_ITEM,
                r"shell:AppsFolder\Chrome",
                r"shell:AppsFolder\Microsoft.OutlookForWindows_8wekyb3d8bbwe!Microsoft.OutlookforWindows",
                r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
                r"shell:AppsFolder\Microsoft.VisualStudioCode",
                r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            icon_size: 52.0,
            magnify: 1.75,
            dock_gap: 6.0,
            hide_taskbar: true,
            hide_desktop_icons: false,
            menu_bar: true,
            genie: true,
            icon_tiles: true,
            auto_hide: false,
            auto_hide_when_maximized: false,
            badges: true,
            tray_icons: true,
            menu_bar_solid: false,
            menu_bar_auto_hide: false,
            ai_usage: true,
            claude_limit_5h: None,
            claude_usage_oauth: false,
            icon_overrides: Map::new(),
            recent: Vec::new(),
            show_recents: true,
            update_check: true,
            window_fan: true,
            win_spotlight: false,
            middle_click_screenshot: true,
            seasonal: "auto".into(),
            snow: true,
            downloads_stack: false,
            dock_batteries: true,
            dock_power: true,
            desktop_widgets: true,
            app_switcher: true,
            switcher_this_screen: false, // opt in: existing multi-monitor setups keep the all-screens list
            switcher_per_window: false, // opt in: the one-icon-per-app list stays the default
            battery_percent: true,
            secondary_docks: true,
            genie_ms: 560.0,
            magnify_speed: 1.0,
            hide_delay_ms: 350.0,
            hide_speed: 1.0,
            reduce_motion: false,
            live_glass: true,
            launch_bounce: true,
            launch_transition: true,
            dock_tint: "none".into(),
            dock_tint_color: "blue".into(),
            dock_tint_strength: 0.35,
            language: "auto".into(),
            interface_font: "auto".into(),
            launchpad_style: "classic".into(),
            launchpad_hide_tools: true,
            dynamic_island: true,
            island_style: "pill".into(),
            island_telemetry: true,
            notif_center: true,
            net_speed: true,
            show_lunar: true,
            launchpad_backdrop_preset: "frosted".into(),
            launchpad_blur: 9.0,
            launchpad_dim: 0.35,
            launchpad_vibrancy: 1.15,
            launchpad_aurora: true,
            launchpad_aurora_strength: 0.28,
            launchpad_tint_color: String::new(),
            dock_preset: "liquid".into(),
            dock_radius: 24.0,
            dock_blur_passes: 2,
            dock_refraction: 0.90,
            dock_specular: 1.00,
            dock_glass_opacity: 0.08,
            dock_shadow_depth: 1.00,
            dock_vibrancy: 1.10,
            dock_bounce_power: 1.00,
            dock_hover_glow: true,
            dock_glass_plate: true,
            dock_icon_shadow: true,
            dock_icon_reflection: true,
            dock_reflection_opacity: 0.62,
            wallpaper_enabled: false,
            wallpaper_source: String::new(),
            wallpaper_selected: Vec::new(),
            wallpaper_custom_selection: false,
            wallpaper_interval_mins: 30,
            wallpaper_shuffle: true,
            wallpaper_force_override: false,
            extra: Map::new(),
        }
    }
}

/// Write config.json through a temporary file and a rename, so a crash or power cut mid-write never leaves a
/// half-written file (which the next start would read as no config at all).
fn write_atomic(s: &str) {
    let tmp = format!("{}.tmp", path());
    if std::fs::write(&tmp, s).is_ok() && std::fs::rename(&tmp, path()).is_err() {
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::write(path(), s);
    }
}

impl Config {
    pub fn load() -> Config {
        let Some(c) = Self::from_value(std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')).ok())) else {
            let mut c = Config::default();
            c.extra.insert("AppsInDock".into(), Value::Bool(true));
            c.save();
            return c;
        };
        c
    }

    fn from_value(value: Option<Value>) -> Option<Config> {
        let mut c = Config::default();
        let Some(Value::Object(mut v)) = value else { return None };
        let mut b = |k: &str, d: &mut bool| {
            if let Some(x) = v.remove(k).and_then(|x| x.as_bool()) {
                *d = x;
            }
        };
        b("HideTaskbar", &mut c.hide_taskbar);
        b("HideDesktopIcons", &mut c.hide_desktop_icons);
        b("MenuBar", &mut c.menu_bar);
        b("Genie", &mut c.genie);
        b("IconTiles", &mut c.icon_tiles);
        b("AutoHide", &mut c.auto_hide);
        b("AutoHideWhenMaximized", &mut c.auto_hide_when_maximized);
        b("Badges", &mut c.badges);
        b("TrayIcons", &mut c.tray_icons);
        b("MenuBarSolidWhenMaximized", &mut c.menu_bar_solid);
        b("MenuBarAutoHide", &mut c.menu_bar_auto_hide);
        b("AiUsage", &mut c.ai_usage);
        b("ClaudeUsageOAuth", &mut c.claude_usage_oauth);
        b("ShowRecents", &mut c.show_recents);
        b("UpdateCheck", &mut c.update_check);
        b("WindowFan", &mut c.window_fan);
        b("WinKeySpotlight", &mut c.win_spotlight);
        b("MiddleClickScreenshot", &mut c.middle_click_screenshot);
        b("Snow", &mut c.snow);
        b("DownloadsStack", &mut c.downloads_stack);
        b("DockBatteries", &mut c.dock_batteries);
        b("DockPower", &mut c.dock_power);
        b("BatteryPercent", &mut c.battery_percent);
        b("SecondaryDocks", &mut c.secondary_docks);
        b("DesktopWidgets", &mut c.desktop_widgets);
        b("AppSwitcher", &mut c.app_switcher);
        b("SwitcherThisScreen", &mut c.switcher_this_screen);
        b("SwitcherPerWindow", &mut c.switcher_per_window);
        b("ReduceMotion", &mut c.reduce_motion);
        // "DockLiquidGlass" is the name people guessed for it (#12); LiveGlass wins when both are there
        b("DockLiquidGlass", &mut c.live_glass);
        b("LiveGlass", &mut c.live_glass);
        b("LaunchBounce", &mut c.launch_bounce);
        b("LaunchTransition", &mut c.launch_transition);
        b("WallpaperEnabled", &mut c.wallpaper_enabled);
        b("WallpaperShuffle", &mut c.wallpaper_shuffle);
        b("WallpaperForceOverride", &mut c.wallpaper_force_override);
        b("WallpaperCustomSelection", &mut c.wallpaper_custom_selection);
        b("LaunchpadHideTools", &mut c.launchpad_hide_tools);
        b("DynamicIsland", &mut c.dynamic_island);
        b("IslandTelemetry", &mut c.island_telemetry);
        b("NotificationCenter", &mut c.notif_center);
        b("NetSpeed", &mut c.net_speed);
        b("ShowLunar", &mut c.show_lunar);
        b("LaunchpadAurora", &mut c.launchpad_aurora);
        b("DockHoverGlow", &mut c.dock_hover_glow);
        b("DockGlassPlate", &mut c.dock_glass_plate);
        b("DockIconShadow", &mut c.dock_icon_shadow);
        b("DockIconReflection", &mut c.dock_icon_reflection);
        if let Some(s) = v.remove("WallpaperSource").and_then(|x| x.as_str().map(String::from)) {
            c.wallpaper_source = s;
        }
        if let Some(n) = v.remove("WallpaperIntervalMins").and_then(|x| x.as_u64()) {
            c.wallpaper_interval_mins = match n { 1 | 5 | 15 | 30 | 60 => n as u32, _ => 30 };
        }
        if let Some(Value::Array(a)) = v.remove("WallpaperSelected") {
            c.wallpaper_selected = a.into_iter().filter_map(|x| x.as_str().map(String::from)).collect();
        }
        if let Some(s) = v.remove("Seasonal").and_then(|x| x.as_str().map(String::from)) {
            if ["auto", "on", "off"].contains(&s.as_str()) {
                c.seasonal = s;
            }
        }
        let mut f = |k: &str, d: &mut f64, lo: f64, hi: f64| {
            if let Some(x) = v.remove(k).and_then(|x| x.as_f64()) {
                *d = x.clamp(lo, hi);
            }
        };
        f("GenieDuration", &mut c.genie_ms, GENIE_MS.0, GENIE_MS.1);
        f("MagnifySpeed", &mut c.magnify_speed, SPEED.0, SPEED.1);
        f("AutoHideDelay", &mut c.hide_delay_ms, HIDE_DELAY_MS.0, HIDE_DELAY_MS.1);
        f("AutoHideSpeed", &mut c.hide_speed, SPEED.0, SPEED.1);
        f("DockTintStrength", &mut c.dock_tint_strength, 0.0, 1.0);
        f("LaunchpadBlur", &mut c.launchpad_blur, 0.0, 24.0);
        f("LaunchpadDim", &mut c.launchpad_dim, 0.0, 0.80);
        f("LaunchpadVibrancy", &mut c.launchpad_vibrancy, 0.5, 2.0);
        f("LaunchpadAuroraStrength", &mut c.launchpad_aurora_strength, 0.0, 0.75);
        f("DockRadius", &mut c.dock_radius, 8.0, 36.0);
        f("DockRefraction", &mut c.dock_refraction, 0.0, 1.5);
        f("DockSpecular", &mut c.dock_specular, 0.0, 2.0);
        f("DockGlassOpacity", &mut c.dock_glass_opacity, 0.0, 0.50);
        f("DockShadowDepth", &mut c.dock_shadow_depth, 0.0, 2.0);
        f("DockVibrancy", &mut c.dock_vibrancy, 0.5, 2.0);
        f("DockBouncePower", &mut c.dock_bounce_power, 0.0, 1.6);
        f("DockReflectionOpacity", &mut c.dock_reflection_opacity, 0.0, 1.0);
        if let Some(n) = v.remove("DockBlurPasses").and_then(|x| x.as_u64()) {
            c.dock_blur_passes = (n as u32).clamp(0, 6);
        }
        if let Some(s) = v.remove("LaunchpadStylePreset").and_then(|x| x.as_str().map(String::from)) {
            if ["frosted", "clear", "aurora", "midnight", "custom"].contains(&s.as_str()) {
                c.launchpad_backdrop_preset = s;
            }
        }
        if let Some(s) = v.remove("LaunchpadTintColor").and_then(|x| x.as_str().map(String::from)) {
            c.launchpad_tint_color = s.trim().to_string();
        }
        if let Some(s) = v.remove("DockStylePreset").and_then(|x| x.as_str().map(String::from)) {
            if ["liquid", "frosted_dark", "aurora", "amber", "ice", "custom"].contains(&s.as_str()) {
                c.dock_preset = s;
            }
        }
        if let Some(Value::String(face)) = v.remove("InterfaceFont") {
            c.interface_font = face;
        }
        if let Some(l) = v.remove("Language").and_then(|x| x.as_str().map(String::from)) {
            if crate::i18n::LANGUAGES.iter().any(|&(code, _)| code == l) {
                c.language = l;
            }
        }
        if let Some(s) = v.remove("DockTint").and_then(|x| x.as_str().map(String::from)) {
            if TINTS.contains(&s.as_str()) {
                c.dock_tint = s;
            }
        }
        if let Some(s) = v.remove("DockTintColor").and_then(|x| x.as_str().map(String::from)) {
            if tint_rgb(&s).is_some() {
                c.dock_tint_color = s;
            }
        }
        if let Some(l) = v.remove("LaunchpadStyle").and_then(|x| x.as_str().map(String::from)) {
            if ["apps", "classic"].contains(&l.as_str()) {
                c.launchpad_style = l;
            }
        }
        if let Some(s) = v.remove("IslandStyle").and_then(|x| x.as_str().map(String::from)) {
            if ["pill", "notch"].contains(&s.as_str()) {
                c.island_style = s;
            }
        }
        if let Some(Value::Array(r)) = v.remove("Recent") {
            c.recent = r.into_iter().filter(|x| x.get("Key").and_then(|k| k.as_str()).is_some()).collect();
        }
        c.claude_limit_5h = v.remove("ClaudeLimit5h").and_then(|x| x.as_u64()).filter(|x| *x > 0);
        if let Some(Value::Object(o)) = v.remove("IconOverrides") {
            c.icon_overrides = o;
        }
        if let Some(Value::Array(p)) = v.remove("Pinned") {
            c.pinned = p.iter().filter_map(|s| s.as_str().map(String::from)).collect();
        }
        if let Some(x) = v.remove("IconSize").and_then(|x| x.as_f64()) {
            c.icon_size = x.clamp(ICON_SIZE.0, ICON_SIZE.1);
        }
        if let Some(x) = v.remove("Magnify").and_then(|x| x.as_f64()) {
            c.magnify = x.clamp(MAGNIFY.0, MAGNIFY.1);
        }
        if let Some(x) = v.remove("DockGap").and_then(|x| x.as_f64()) {
            c.dock_gap = x.clamp(DOCK_GAP.0, DOCK_GAP.1);
        }
        c.extra = v;
        // docks set up before the Apps item existed get it once, after Finder (File Explorer) as on macOS;
        // removed later, it stays removed
        if !c.extra.contains_key("AppsInDock") {
            if !c.pinned.iter().any(|p| p == APPS_ITEM) {
                c.pinned.insert(c.pinned.len().min(1), APPS_ITEM.into());
            }
            c.extra.insert("AppsInDock".into(), Value::Bool(true));
            c.save();
        }
        Some(c)
    }

    /// A string setting this build has no field for (read-only, kept as it is on save).
    pub fn extra_str(&self, key: &str) -> Option<String> {
        self.extra.get(key).and_then(|v| v.as_str()).map(String::from)
    }

    fn to_value(&self) -> Value {
        let mut m = self.extra.clone();
        let fields = json!({
            "Pinned": self.pinned,
            "IconSize": self.icon_size,
            "Magnify": self.magnify,
            "HideTaskbar": self.hide_taskbar,
            "MenuBar": self.menu_bar,
            "Genie": self.genie,
            "IconTiles": self.icon_tiles,
            "AutoHide": self.auto_hide,
            "Badges": self.badges,
            "TrayIcons": self.tray_icons,
            "AiUsage": self.ai_usage,
            "ClaudeLimit5h": self.claude_limit_5h,
            "ClaudeUsageOAuth": self.claude_usage_oauth,
            "IconOverrides": self.icon_overrides,
            "Recent": self.recent,
            "ShowRecents": self.show_recents,
            "UpdateCheck": self.update_check,
            "WindowFan": self.window_fan,
            "WinKeySpotlight": self.win_spotlight,
            "Seasonal": self.seasonal,
            "Snow": self.snow,
            "DownloadsStack": self.downloads_stack,
            "DockBatteries": self.dock_batteries,
            "DockPower": self.dock_power,
            "BatteryPercent": self.battery_percent,
            "SecondaryDocks": self.secondary_docks,
            "DesktopWidgets": self.desktop_widgets,
            "AppSwitcher": self.app_switcher,
            "SwitcherThisScreen": self.switcher_this_screen,
            "SwitcherPerWindow": self.switcher_per_window,
            "GenieDuration": self.genie_ms,
            "MagnifySpeed": self.magnify_speed,
            "AutoHideDelay": self.hide_delay_ms,
            "AutoHideSpeed": self.hide_speed,
            "ReduceMotion": self.reduce_motion,
            "LiveGlass": self.live_glass,
            "LaunchBounce": self.launch_bounce,
            "DockTint": self.dock_tint,
            "DockTintColor": self.dock_tint_color,
            "DockTintStrength": self.dock_tint_strength,
            "Language": self.language,
            "InterfaceFont": self.interface_font,
            "LaunchpadStyle": self.launchpad_style,
            "WallpaperEnabled": self.wallpaper_enabled,
            "WallpaperSource": self.wallpaper_source,
            "WallpaperSelected": self.wallpaper_selected,
            "WallpaperCustomSelection": self.wallpaper_custom_selection,
            "WallpaperIntervalMins": self.wallpaper_interval_mins,
            "WallpaperShuffle": self.wallpaper_shuffle,
            "WallpaperForceOverride": self.wallpaper_force_override,
        });
        if let Value::Object(f) = fields {
            m.extend(f);
        }
        // written apart: one more key in the json! above overflows the macro's recursion limit
        m.insert("DockGap".into(), json!(self.dock_gap));
        m.insert("MenuBarSolidWhenMaximized".into(), json!(self.menu_bar_solid));
        m.insert("LaunchpadHideTools".into(), json!(self.launchpad_hide_tools));
        m.insert("DynamicIsland".into(), json!(self.dynamic_island));
        m.insert("IslandStyle".into(), json!(self.island_style));
        m.insert("AutoHideWhenMaximized".into(), json!(self.auto_hide_when_maximized));
        m.insert("MenuBarAutoHide".into(), json!(self.menu_bar_auto_hide));
        m.insert("LaunchTransition".into(), json!(self.launch_transition));
        m.insert("MiddleClickScreenshot".into(), json!(self.middle_click_screenshot));
        m.insert("HideDesktopIcons".into(), json!(self.hide_desktop_icons));
        m.insert("IslandTelemetry".into(), json!(self.island_telemetry));
        m.insert("NotificationCenter".into(), json!(self.notif_center));
        m.insert("NetSpeed".into(), json!(self.net_speed));
        m.insert("ShowLunar".into(), json!(self.show_lunar));
        m.insert("LaunchpadStylePreset".into(), json!(self.launchpad_backdrop_preset));
        m.insert("LaunchpadBlur".into(), json!(self.launchpad_blur));
        m.insert("LaunchpadDim".into(), json!(self.launchpad_dim));
        m.insert("LaunchpadVibrancy".into(), json!(self.launchpad_vibrancy));
        m.insert("LaunchpadAurora".into(), json!(self.launchpad_aurora));
        m.insert("LaunchpadAuroraStrength".into(), json!(self.launchpad_aurora_strength));
        m.insert("LaunchpadTintColor".into(), json!(self.launchpad_tint_color));
        m.insert("DockStylePreset".into(), json!(self.dock_preset));
        m.insert("DockRadius".into(), json!(self.dock_radius));
        m.insert("DockBlurPasses".into(), json!(self.dock_blur_passes));
        m.insert("DockRefraction".into(), json!(self.dock_refraction));
        m.insert("DockSpecular".into(), json!(self.dock_specular));
        m.insert("DockGlassOpacity".into(), json!(self.dock_glass_opacity));
        m.insert("DockShadowDepth".into(), json!(self.dock_shadow_depth));
        m.insert("DockVibrancy".into(), json!(self.dock_vibrancy));
        m.insert("DockBouncePower".into(), json!(self.dock_bounce_power));
        m.insert("DockHoverGlow".into(), json!(self.dock_hover_glow));
        m.insert("DockGlassPlate".into(), json!(self.dock_glass_plate));
        m.insert("DockIconShadow".into(), json!(self.dock_icon_shadow));
        m.insert("DockIconReflection".into(), json!(self.dock_icon_reflection));
        m.insert("DockReflectionOpacity".into(), json!(self.dock_reflection_opacity));
        Value::Object(m)
    }

    pub fn apply_dock_preset(&mut self, preset: &str) {
        self.dock_preset = preset.into();
        match preset {
            "liquid" => {
                self.dock_tint = "none".into();
                self.dock_tint_strength = 0.0;
                self.dock_blur_passes = 1;
                self.dock_refraction = 1.05;
                self.dock_specular = 1.25;
                self.dock_glass_opacity = 0.06;
                self.dock_radius = 24.0;
                self.dock_vibrancy = 1.15;
                self.dock_shadow_depth = 1.0;
            }
            "frosted_dark" => {
                self.dock_tint = "dark".into();
                self.dock_tint_strength = 0.48;
                self.dock_blur_passes = 4;
                self.dock_refraction = 0.55;
                self.dock_specular = 0.75;
                self.dock_glass_opacity = 0.08;
                self.dock_radius = 20.0;
                self.dock_vibrancy = 1.05;
                self.dock_shadow_depth = 1.3;
            }
            "aurora" => {
                self.dock_tint = "color".into();
                self.dock_tint_color = "blue".into();
                self.dock_tint_strength = 0.24;
                self.dock_blur_passes = 3;
                self.dock_refraction = 0.95;
                self.dock_specular = 1.35;
                self.dock_glass_opacity = 0.10;
                self.dock_radius = 26.0;
                self.dock_vibrancy = 1.55;
                self.dock_shadow_depth = 1.1;
            }
            "amber" => {
                self.dock_tint = "color".into();
                self.dock_tint_color = "orange".into();
                self.dock_tint_strength = 0.20;
                self.dock_blur_passes = 2;
                self.dock_refraction = 0.85;
                self.dock_specular = 1.15;
                self.dock_glass_opacity = 0.12;
                self.dock_radius = 22.0;
                self.dock_vibrancy = 1.30;
                self.dock_shadow_depth = 1.0;
            }
            "ice" => {
                self.dock_tint = "light".into();
                self.dock_tint_strength = 0.36;
                self.dock_blur_passes = 3;
                self.dock_refraction = 0.90;
                self.dock_specular = 1.35;
                self.dock_glass_opacity = 0.14;
                self.dock_radius = 26.0;
                self.dock_vibrancy = 1.25;
                self.dock_shadow_depth = 0.85;
            }
            _ => {}
        }
    }

    pub fn apply_launchpad_preset(&mut self, preset: &str) {
        self.launchpad_backdrop_preset = preset.into();
        match preset {
            "frosted" => {
                self.launchpad_blur = 9.0;
                self.launchpad_dim = 0.35;
                self.launchpad_vibrancy = 1.15;
                self.launchpad_aurora = false;
                self.launchpad_aurora_strength = 0.25;
                self.launchpad_tint_color.clear();
            }
            "clear" => {
                self.launchpad_blur = 3.0;
                self.launchpad_dim = 0.18;
                self.launchpad_vibrancy = 1.25;
                self.launchpad_aurora = false;
                self.launchpad_aurora_strength = 0.15;
                self.launchpad_tint_color.clear();
            }
            "aurora" => {
                self.launchpad_blur = 12.0;
                self.launchpad_dim = 0.32;
                self.launchpad_vibrancy = 1.45;
                self.launchpad_aurora = true;
                self.launchpad_aurora_strength = 0.42;
                self.launchpad_tint_color = "#183B6B".into();
            }
            "midnight" => {
                self.launchpad_blur = 16.0;
                self.launchpad_dim = 0.58;
                self.launchpad_vibrancy = 1.10;
                self.launchpad_aurora = true;
                self.launchpad_aurora_strength = 0.22;
                self.launchpad_tint_color = "#0D1326".into();
            }
            _ => {}
        }
    }

    pub fn save(&self) {
        let mut val = self.to_value();
        // the widget window writes its layout on its own: keep what is on disk, not the copy read at start
        if let Some(Value::Object(disk_map)) = read_disk() {
            if let Value::Object(ref mut m) = val {
                for key in ["Widgets", "WidgetItems", "WidgetPosition", "WidgetOffset"] {
                    match disk_map.get(key) {
                        Some(v) => m.insert(key.to_string(), v.clone()),
                        None => m.remove(key),
                    };
                }
            }
        }
        let _ = std::fs::create_dir_all(dir());
        if let Ok(s) = serde_json::to_string_pretty(&val) {
            write_atomic(&s);
        }
    }

}

/// The Alt+Tab "this screen only" switch as it is on disk now (read per Alt+Tab, so it applies at once).
pub fn switcher_this_screen() -> bool {
    read_disk().and_then(|v| v.get("SwitcherThisScreen").and_then(Value::as_bool)).unwrap_or(Config::default().switcher_this_screen)
}

/// The Alt+Tab "one entry per window" switch as it is on disk now (read per Alt+Tab, so it applies at once).
pub fn switcher_per_window() -> bool {
    read_disk().and_then(|v| v.get("SwitcherPerWindow").and_then(Value::as_bool)).unwrap_or(Config::default().switcher_per_window)
}

/// config.json as it is on disk now.
pub fn read_disk() -> Option<Value> {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')).ok())
}

/// Set one top-level key in config.json, leaving the rest as it is on disk.
pub fn save_key(key: &str, value: Value) {
    let mut disk = read_disk().unwrap_or_else(|| Config::default().to_value());
    if let Value::Object(ref mut m) = disk {
        m.insert(key.into(), value);
    }
    let _ = std::fs::create_dir_all(dir());
    if let Ok(s) = serde_json::to_string_pretty(&disk) {
        write_atomic(&s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_font_round_trips() {
        let mut cfg = Config::default();
        assert_eq!(cfg.interface_font, "auto");
        cfg.interface_font = "测试字体".into();
        assert_eq!(Config::from_value(Some(cfg.to_value())).unwrap().interface_font, "测试字体");
    }

    #[test]
    fn language_choices_round_trip() {
        for &(code, _) in crate::i18n::LANGUAGES {
            let mut cfg = Config::default();
            cfg.language = code.into();
            assert_eq!(Config::from_value(Some(cfg.to_value())).unwrap().language, code);
        }
    }

    #[test]
    fn secondary_docks_default_true_and_round_trip() {
        let default = Config::default();
        assert!(default.secondary_docks);
        assert_eq!(default.to_value()["SecondaryDocks"], Value::Bool(true));

        let parsed = Config::from_value(Some(json!({ "SecondaryDocks": false, "AppsInDock": true }))).unwrap();
        assert!(!parsed.secondary_docks);
        let legacy = Config::from_value(Some(json!({ "MenuBar": true, "AppsInDock": true }))).unwrap();
        assert!(legacy.secondary_docks);
        assert_eq!(Config::from_value(Some(json!({ "SecondaryDocks": "false", "AppsInDock": true }))).unwrap().secondary_docks, true);
        let legacy_saved = legacy.to_value();
        assert_eq!(legacy_saved["SecondaryDocks"], Value::Bool(true));
    }

    #[test]
    fn menu_bar_solid_is_off_by_default_and_saved_under_its_name() {
        assert!(!Config::default().menu_bar_solid);
        let on = Config::from_value(Some(json!({ "MenuBarSolidWhenMaximized": true, "AppsInDock": true }))).unwrap();
        assert!(on.menu_bar_solid);
        assert_eq!(on.to_value()["MenuBarSolidWhenMaximized"], Value::Bool(true));
    }

    #[test]
    fn live_glass_default_on_and_takes_the_guessed_name() {
        assert!(Config::default().live_glass);
        let off = Config::from_value(Some(json!({ "LiveGlass": false, "AppsInDock": true }))).unwrap();
        assert!(!off.live_glass);
        // #12 wrote "DockLiquidGlass": it now works, and is saved back under the real name
        let guessed = Config::from_value(Some(json!({ "DockLiquidGlass": false, "AppsInDock": true }))).unwrap();
        assert!(!guessed.live_glass);
        let saved = guessed.to_value();
        assert_eq!(saved["LiveGlass"], Value::Bool(false));
        assert!(saved.get("DockLiquidGlass").is_none());
        let both = Config::from_value(Some(json!({ "DockLiquidGlass": false, "LiveGlass": true, "AppsInDock": true }))).unwrap();
        assert!(both.live_glass);
    }
}

/// Parses `#RRGGBB` into `(r, g, b)`; returns `(0, 0, 0)` when empty or invalid.
pub fn parse_hex_rgb(hex: &str) -> (u8, u8, u8) {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&h[0..2], 16),
            u8::from_str_radix(&h[2..4], 16),
            u8::from_str_radix(&h[4..6], 16),
        ) {
            return (r, g, b);
        }
    }
    (0, 0, 0)
}
