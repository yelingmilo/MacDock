//! The Apps window, as macOS 26 replaced Launchpad with it: a floating Liquid Glass window with a
//! Frequently Used panel on the left and categorized apps (All, Office, Developer, ...) on the right.
//! Scrolls vertically (wheel or two fingers); type to search, arrows and Enter to launch, right-click to keep
//! one in the dock. The app list and icons are the Launchpad's (read once on a worker, kept between opens).

use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::flyout::{white, Cmd, Content, Ui, ACCENT, MARGIN};
use crate::i18n::t;
use crate::launchpad::{classify, ease_out, refresh, App, BLINK_MS, CATALOG, CATS, NOTIFY, RESULTS_IN_MS};

/// Where the apps opened from here are remembered, newest first.
fn recents_path() -> String {
    format!("{}\\apps_recent.txt", crate::config::dir())
}

pub(crate) fn load_recents() -> Vec<String> {
    std::fs::read_to_string(recents_path()).map(|s| s.lines().filter(|l| !l.is_empty()).map(String::from).collect()).unwrap_or_default()
}

pub(crate) fn remember(spec: &str) {
    let mut r = load_recents();
    r.retain(|s| s != spec);
    r.insert(0, spec.to_string());
    r.truncate(14);
    let _ = std::fs::create_dir_all(crate::config::dir());
    let _ = std::fs::write(recents_path(), r.join("\n"));
}

const DEFAULT_W: f32 = 640.0;
const PAD: (f32, f32) = (16.0, 12.0);
const DEFAULT_H: f32 = 384.0;
const COLS: usize = 5;
const LABEL_SIZE: f32 = 13.5;
const CHIP_SIZE: f32 = 13.5;
const HEAD_LINE: f32 = 31.0;
const CHIP_Y: f32 = 39.0;
const CHIP_H: f32 = 28.0;
const GRID_Y: f32 = 76.0;
const CELL_H: f32 = 88.0;
const ICON: f32 = 46.0;
const PANEL_GAP: f32 = 12.0;
const RECENT_CELL_H: f32 = 72.0;
const RECENT_ICON: f32 = 38.0;
/// a mouse wheel notch scrolls this far; touchpad units move the list this many DIPs each
const NOTCH: f32 = CELL_H;
const TOUCH: f32 = 0.55;
const TOUCH_END_MS: u128 = 90;

const ID_SEARCH: u32 = 1;
const ID_MORE: u32 = 2;
const ID_BACKDROP: u32 = 3;
const ID_SWITCH_CLASSIC: u32 = 4;
const ID_COLOR_BASE: u32 = 9000; // 9000..9008 background color swatches
const ID_SL_DIM: u32 = 9010;
const ID_CHIP_ALL: u32 = 9;
const ID_CHIP: u32 = 10; // 10..49 the category chips
const ID_RECENT: u32 = 50; // 50..99 frequently used apps in the left panel
const ID_APP: u32 = 100; // 100.. the right-pane grid cells, an index into `shown`

pub struct Apps {
    work_area: Option<(windows::Win32::Foundation::RECT, f64)>,
    width: f32,
    height: f32, // content height, excluding padding
    cols: usize,
    dark: bool,
    theme_checked: Instant,
    apps: Vec<App>,
    cat_of: Vec<usize>,
    /// the categories that have apps, in order
    cats: Vec<usize>,
    recent_specs: Vec<String>,
    query: String,
    /// the category chip picked (an index into CATS), or None for All
    cat: Option<usize>,
    /// left panel: frequently used apps
    recent: Vec<usize>,
    /// right panel: apps matching the active category or search query
    shown: Vec<usize>,
    /// keyboard selection in the right panel
    sel: usize,
    kb: bool,
    /// the right list's scroll in DIPs, where it eases to, and the furthest it goes
    scroll: f32,
    target: f32,
    max_scroll: f32,
    /// the chip row scrolls sideways when it is wider than the right pane
    chip_scroll: f32,
    chip_max: f32,
    over_chips: bool,
    /// the last touchpad scroll: the list follows the fingers until they stop
    touch: Option<Instant>,
    focus: bool,
    focus_t: f32,
    blink: Instant,
    changed: Option<Instant>,
    last_tick: Option<Instant>,
    motion: bool,
    bp_open: bool,
    bp_tint: (u8, u8, u8),
    bp_dim: f64,
}

impl Apps {
    pub fn new(motion: bool) -> Apps {
        let mut a = Apps::empty(Vec::new(), load_recents(), motion);
        let (area, dpi) = crate::display::cursor_work_area();
        a.fit_work_area(area, dpi);
        let cfg = crate::config::Config::load();
        a.bp_tint = crate::config::parse_hex_rgb(&cfg.launchpad_tint_color);
        a.bp_dim = cfg.launchpad_dim.clamp(0.0, 0.85);
        a.pick_up();
        refresh();
        a
    }

    fn empty(apps: Vec<App>, recent_specs: Vec<String>, motion: bool) -> Apps {
        Apps {
            work_area: None, width: DEFAULT_W, height: DEFAULT_H, cols: COLS, dark: crate::sysctl::dark(), theme_checked: Instant::now(),
            apps, cat_of: Vec::new(), cats: Vec::new(), recent_specs, query: String::new(), cat: None, recent: Vec::new(),
            shown: Vec::new(), sel: 0, kb: false, scroll: 0.0, target: 0.0, max_scroll: 0.0, chip_scroll: 0.0,
            chip_max: 0.0, over_chips: false, touch: None, focus: true, focus_t: 1.0, blink: Instant::now(),
            changed: None, last_tick: None, motion, bp_open: false, bp_tint: (0, 0, 0), bp_dim: 0.40,
        }
    }

    fn content_w(&self) -> f32 {
        (self.width - 2.0 * PAD.0).max(320.0)
    }

    fn left_w(&self) -> f32 {
        (self.content_w() * 0.27).clamp(152.0, 206.0)
    }

    fn right_x(&self) -> f32 {
        self.left_w() + PANEL_GAP
    }

    fn right_w(&self) -> f32 {
        (self.content_w() - self.right_x()).max(160.0)
    }

    fn fit_work_area(&mut self, area: windows::Win32::Foundation::RECT, dpi: f64) {
        self.work_area = Some((area, dpi));
        self.width = ((area.right - area.left) as f64 / (2.0 * dpi)) as f32;
        self.height = (((area.bottom - area.top) as f64 / (2.0 * dpi)) as f32 - 2.0 * PAD.1).max(1.0);
        let cell_width = 96.0;
        self.cols = (self.right_w() / cell_width).round().max(1.0) as usize;
        self.filter();
    }

    fn ink(&self, alpha: u8) -> (u8, u8, u8, u8) {
        if self.dark { white(alpha) } else { (24, 28, 36, alpha) }
    }

    fn pick_up(&mut self) {
        self.apps = CATALOG.lock().map(|c| c.clone()).unwrap_or_default();
        self.sort_out();
    }

    fn sort_out(&mut self) {
        self.cat_of = self.apps.iter().map(|a| classify(&a.name, &a.spec)).collect();
        self.cats = (0..CATS.len()).filter(|c| self.cat_of.contains(c)).collect();
        if self.cat.is_some_and(|c| !self.cats.contains(&c)) {
            self.cat = None;
        }
        self.filter();
    }

    fn filter(&mut self) {
        let q = self.query.trim().to_lowercase();
        self.recent = self.recent_specs.iter().filter_map(|s| self.apps.iter().position(|a| &a.spec == s)).take(10).collect();
        if !q.is_empty() {
            let mut hits: Vec<(u8, usize)> = self.apps.iter().enumerate().filter_map(|(i, a)| a.search_rank(&q).map(|r| (r, i))).collect();
            hits.sort();
            self.shown = hits.into_iter().map(|h| h.1).collect();
        } else if let Some(c) = self.cat {
            self.shown = (0..self.apps.len()).filter(|&i| self.cat_of[i] == c).collect();
        } else {
            self.shown = (0..self.apps.len()).collect();
        }
        let n = self.shown.len();
        self.sel = self.sel.min(n.saturating_sub(1));
        self.max_scroll = (self.list_h() - (self.height - GRID_Y)).max(0.0);
        self.target = self.target.clamp(0.0, self.max_scroll);
        self.scroll = self.scroll.clamp(0.0, self.max_scroll);
    }

    fn list_h(&self) -> f32 {
        4.0 + self.shown.len().div_ceil(self.cols) as f32 * CELL_H + 8.0
    }

    /// Where cell `i` of `shown` sits in the right-pane list (DIPs from the list's top).
    fn cell_xy(&self, i: usize, rw: f32) -> (f32, f32) {
        let cell_w = rw / self.cols as f32;
        ((i % self.cols) as f32 * cell_w, 4.0 + (i / self.cols) as f32 * CELL_H)
    }

    fn app_of(&self, i: usize) -> Option<usize> {
        self.shown.get(i).copied()
    }

    fn recent_app_of(&self, i: usize) -> Option<usize> {
        if !self.recent.is_empty() {
            self.recent.get(i).copied()
        } else if self.recent_specs.is_empty() {
            (i < 6 && i < self.apps.len()).then_some(i)
        } else {
            None
        }
    }

    fn changed_now(&mut self) {
        self.target = 0.0;
        self.scroll = 0.0;
        self.sel = 0;
        if self.motion {
            self.changed = Some(Instant::now());
        }
    }

    fn set_query(&mut self, q: String) {
        self.query = q;
        self.focus = true;
        self.kb = !self.query.is_empty();
        self.blink = Instant::now();
        self.filter();
        self.changed_now();
    }

    fn set_cat(&mut self, c: Option<usize>) {
        self.cat = c;
        self.query.clear();
        self.kb = false;
        self.filter();
        self.changed_now();
    }

    fn launch(&self, ai: usize) -> Cmd {
        let spec = self.apps[ai].spec.clone();
        if spec == "macdock:settings" {
            return Cmd::Settings;
        }
        remember(&spec);
        Cmd::Launch(spec)
    }

    fn move_sel(&mut self, d: i32) {
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        if !self.kb {
            self.kb = true;
            return;
        }
        self.sel = (self.sel as i32 + d).clamp(0, n as i32 - 1) as usize;
        let (_, y) = self.cell_xy(self.sel, self.right_w());
        let view = self.height - GRID_Y;
        if y < self.target {
            self.target = (y - 4.0).max(0.0);
        } else if y + CELL_H > self.target + view {
            self.target = (y + CELL_H - view + 8.0).min(self.max_scroll);
        }
        if !self.motion {
            self.scroll = self.target;
        }
    }

    fn title(&self) -> &'static str {
        match self.cat {
            Some(c) => t(CATS[c].0),
            None => t("Applications"),
        }
    }

    fn draw_header(&mut self, ui: &mut Ui) {
        let cw = ui.w;
        let my = 14.0;
        // the Apps "A": three thin strokes
        let c = self.ink(0xD9);
        ui.line(2.5, my + 7.5, 9.0, my - 7.0, 1.6, c);
        ui.line(9.0, my - 7.0, 15.5, my + 7.5, 1.6, c);
        ui.line(1.0, my + 3.0, 17.0, my + 3.0, 1.6, c);
        let (fx, fw) = (24.0, cw - 24.0 - 66.0);
        let hov = ui.hit(ID_SEARCH, fx, 0.0, fw, 28.0);
        if hov {
            ui.fill(fx, 0.0, fw, 28.0, 8.0, self.ink(0x0C));
        }
        let caret_on = self.focus && (self.blink.elapsed().as_millis() / BLINK_MS) % 2 == 0;
        let caret = (ACCENT.0, ACCENT.1, ACCENT.2, 255);
        let tx = fx + 6.0;
        let max = fw - 14.0;
        if self.query.is_empty() {
            let a = if self.cat.is_some() { 0xF2 } else { (0xF2 as f32 - 0x40 as f32 * ease_out(self.focus_t)) as u8 };
            ui.smooth_label_mid(tx, my, self.title(), 17.0, self.ink(a), Some(max));
            if caret_on {
                ui.fill(tx - 1.5, my - 9.0, 1.5, 18.0, 0.0, caret);
            }
        } else {
            let end = ui.smooth_label_mid(tx, my, &self.query, 17.0, self.ink(0xF5), Some(max));
            if caret_on {
                ui.fill(tx + end.min(max) + 1.0, my - 9.0, 1.5, 18.0, 0.0, caret);
            }
        }
        // Palette button right next to "…": background color & Launchpad mode
        let (px, pw) = (cw - 56.0, 26.0);
        let hov_bp = ui.hit(ID_BACKDROP, px, 1.0, pw, 26.0);
        if hov_bp || self.bp_open {
            let bg = if self.bp_open { (ACCENT.0, ACCENT.1, ACCENT.2, 0xCC) } else { self.ink(if ui.pressed == Some(ID_BACKDROP) { 0x30 } else { 0x1A }) };
            ui.fill(px, 1.0, pw, 26.0, 13.0, bg);
        }
        ui.glyph(px + pw / 2.0, my, '\u{E790}', 12.5, if self.bp_open { (255, 255, 255, 255) } else { self.ink(0xD9) });
        // "…": MacDock's settings
        let (mx, mw) = (cw - 26.0, 26.0);
        if ui.hit(ID_MORE, mx, 1.0, mw, 26.0) {
            ui.fill(mx, 1.0, mw, 26.0, 13.0, self.ink(if ui.pressed == Some(ID_MORE) { 0x30 } else { 0x1A }));
        }
        for k in 0..3 {
            ui.circle(mx + 8.0 + 5.0 * k as f32, my, 1.3, self.ink(0xD9));
        }
        ui.line(0.0, HEAD_LINE, cw, HEAD_LINE, 1.0, self.ink(0x1F));
    }

    fn draw_color_popover(&self, ui: &mut Ui) {
        let zh = crate::i18n::is_zh();
        let pw = 236.0;
        let ph = 156.0;
        let px = (ui.w - pw).max(0.0);
        let py = 32.0;
        ui.fill(px, py, pw, ph, 12.0, (24, 26, 32, 244));
        ui.outline(px, py, pw, ph, 12.0, 1.0, (255, 255, 255, 42));
        let lx = px + 12.0;
        let iw = pw - 24.0;
        ui.text_mid(lx, py + 16.0, if zh { "启动台背景颜色" } else { "Background Color" }, 12.0, 600, (245, 245, 245, 255), iw);
        let swatches: [((u8, u8, u8), (u8, u8, u8, u8)); 8] = [
            ((0, 0, 0), (140, 140, 148, 255)),
            ((24, 59, 107), (107, 59, 24, 255)),
            ((61, 31, 94), (94, 31, 61, 255)),
            ((18, 72, 62), (62, 72, 18, 255)),
            ((90, 34, 48), (48, 34, 90, 255)),
            ((78, 47, 20), (20, 47, 78, 255)),
            ((37, 99, 235), (235, 99, 37, 255)),
            ((215, 224, 240), (240, 224, 215, 255)),
        ];
        let sw_sz = 20.0;
        let sw_gap = (iw - 8.0 * sw_sz) / 7.0;
        let sw_y = py + 34.0;
        for (i, (rgb, bgra)) in swatches.iter().enumerate() {
            let sx = lx + i as f32 * (sw_sz + sw_gap);
            let active = self.bp_tint == *rgb;
            let hov = ui.hit(ID_COLOR_BASE + i as u32, sx - 2.0, sw_y - 2.0, sw_sz + 4.0, sw_sz + 4.0);
            ui.fill(sx, sw_y, sw_sz, sw_sz, sw_sz / 2.0, *bgra);
            if i == 0 {
                ui.line(sx + 4.0, sw_y + sw_sz - 4.0, sx + sw_sz - 4.0, sw_y + 4.0, 1.4, (255, 255, 255, 220));
            }
            if active || hov {
                ui.outline(sx - 2.0, sw_y - 2.0, sw_sz + 4.0, sw_sz + 4.0, (sw_sz + 4.0) / 2.0, if active { 1.8 } else { 1.0 }, (255, 255, 255, if active { 255 } else { 180 }));
            }
        }
        let dim_y = py + 68.0;
        ui.text_mid(lx, dim_y, if zh { "背景不透明度" } else { "Background Opacity" }, 11.5, 500, (235, 235, 235, 255), iw - 42.0);
        let pct = format!("{:.0}%", self.bp_dim * 100.0);
        let pw_txt = ui.text_w(&pct, 11.0, 500);
        ui.text_mid(lx + iw - pw_txt, dim_y, &pct, 11.0, 500, (190, 195, 205, 255), 0.0);
        crate::fly_settings::slider(ui, ID_SL_DIM, lx, py + 82.0, iw, (self.bp_dim / 0.85).clamp(0.0, 1.0) as f32);
        let btn_y = py + 114.0;
        let hov_sw = ui.hit(ID_SWITCH_CLASSIC, lx, btn_y, iw, 28.0);
        ui.fill(lx, btn_y, iw, 28.0, 8.0, (255, 255, 255, if hov_sw { 48 } else { 26 }));
        ui.text_mid(lx + 10.0, btn_y + 14.0, if zh { "切换为全屏启动台模式" } else { "Switch to Full-Screen Launchpad" }, 11.5, 500, (242, 242, 242, 255), iw - 20.0);
    }

    fn set_dim(&mut self, fx: f32, save: bool) {
        self.bp_dim = (((fx.clamp(0.0, 1.0) as f64 * 0.85) * 20.0).round() / 20.0).clamp(0.0, 0.85);
        if save {
            let mut cfg = crate::config::Config::load();
            cfg.launchpad_dim = self.bp_dim;
            cfg.save();
            crate::flyout::set_backdrop_cfg(crate::flyout::BackdropCfg {
                blur: cfg.launchpad_blur as f32,
                dim: (cfg.launchpad_dim.clamp(0.0, 1.0) * 255.0).round() as u8,
                vibrancy: cfg.launchpad_vibrancy as f32,
                aurora: cfg.launchpad_aurora,
                tint: self.bp_tint,
            });
        }
    }


    fn draw_recent_box(&mut self, ui: &mut Ui) {
        let lw = self.left_w();
        let box_y = CHIP_Y;
        let box_h = (self.height - box_y).max(80.0);
        let box_bg = self.ink(if self.dark { 0x10 } else { 0x0A });
        ui.fill(0.0, box_y, lw, box_h, 12.0, box_bg);
        ui.outline(0.0, box_y, lw, box_h, 12.0, 1.0, self.ink(0x1E));
        ui.text(12.0, box_y + 10.0, t("Frequently Used"), 12.5, 600, self.ink(0xBA), lw - 24.0);
        ui.line(10.0, box_y + 30.0, lw - 10.0, box_y + 30.0, 1.0, self.ink(0x14));

        let inner_x = 6.0;
        let inner_y = box_y + 36.0;
        let cell_w = (lw - 12.0) / 2.0;
        let max_rows = ((box_h - 42.0) / RECENT_CELL_H).floor().max(1.0) as usize;
        let count = if !self.recent.is_empty() {
            self.recent.len()
        } else if self.recent_specs.is_empty() {
            self.apps.len().min(6)
        } else {
            0
        };
        let show_n = count.min(max_rows * 2).min((ID_APP - ID_RECENT) as usize);
        for i in 0..show_n {
            let Some(ai) = self.recent_app_of(i) else { break };
            let a = &self.apps[ai];
            let id = ID_RECENT + i as u32;
            let cx = inner_x + (i % 2) as f32 * cell_w;
            let cy = inner_y + (i / 2) as f32 * RECENT_CELL_H;
            let hov = ui.hit(id, cx + 2.0, cy, cell_w - 4.0, RECENT_CELL_H - 4.0);
            if hov {
                ui.fill(cx + 2.0, cy, cell_w - 4.0, RECENT_CELL_H - 4.0, 8.0, self.ink(0x16));
            }
            let ix = cx + (cell_w - RECENT_ICON) / 2.0;
            let iy = cy + 5.0;
            match &a.icon {
                Some(img) => ui.image(img, ix, iy, RECENT_ICON, RECENT_ICON),
                None => ui.fill(ix + RECENT_ICON * 0.08, iy + RECENT_ICON * 0.08, RECENT_ICON * 0.84, RECENT_ICON * 0.84, RECENT_ICON * 0.22, self.ink(0x1F)),
            }
            if ui.pressed == Some(id) {
                ui.fill(ix + RECENT_ICON * 0.06, iy + RECENT_ICON * 0.06, RECENT_ICON * 0.88, RECENT_ICON * 0.88, RECENT_ICON * 0.22, (0, 0, 0, 0x55));
            }
            ui.app_label(cx + cell_w / 2.0, iy + RECENT_ICON + 5.0, a.display_name(), 11.5, self.ink(0xEB), cell_w - 6.0);
        }
    }

    fn draw_chips(&mut self, ui: &mut Ui) {
        let rx = self.right_x();
        let rw = self.right_w();
        let mut labels: Vec<(u32, Option<usize>, &'static str)> = vec![(ID_CHIP_ALL, None, t("All"))];
        for &c in &self.cats {
            labels.push((ID_CHIP + c as u32, Some(c), t(CATS[c].0)));
        }
        let widths: Vec<f32> = labels.iter().map(|(_, _, lbl)| ui.smooth_label_width(lbl, CHIP_SIZE) + 16.0).collect();
        let gap = 6.0;
        let total: f32 = widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1)) as f32;
        self.chip_max = (total - rw).max(0.0);
        self.chip_scroll = self.chip_scroll.clamp(0.0, self.chip_max);
        let fade = [0.0, 0.0, if self.chip_scroll > 1.0 { 16.0 } else { 0.0 }, if self.chip_scroll < self.chip_max - 1.0 { 16.0 } else { 0.0 }];
        let (sel, query_empty, scroll) = (self.cat, self.query.is_empty(), self.chip_scroll);
        let mut over = false;
        ui.layer(rx, CHIP_Y - 2.0, rw, CHIP_H + 4.0, 1.0, 1.0, fade, |ui| {
            let mut x = rx - scroll;
            for (k, &(id, cat_opt, lbl)) in labels.iter().enumerate() {
                let w = widths[k];
                let hov = ui.hit(id, x, CHIP_Y, w, CHIP_H);
                over |= hov;
                let on = query_empty && sel == cat_opt;
                let pressed = ui.pressed == Some(id);
                let bg = self.ink(if on { 0x52 } else if pressed { 0x33 } else if hov { 0x28 } else { 0x17 });
                ui.fill(x, CHIP_Y, w, CHIP_H, 6.0, bg);
                ui.smooth_label_mid(x + 8.0, CHIP_Y + CHIP_H / 2.0, lbl, CHIP_SIZE, self.ink(if on { 0xFF } else { 0xD9 }), None);
                x += w + gap;
            }
        });
        self.over_chips = over;
    }

    fn draw_cell(&self, ui: &mut Ui, i: usize, x: f32, y: f32, cell_w: f32) {
        let Some(ai) = self.app_of(i) else { return };
        let a = &self.apps[ai];
        let id = ID_APP + i as u32;
        let ix = x + (cell_w - ICON) / 2.0;
        let iy = y + 4.0;
        ui.hit(id, x + 4.0, y, cell_w - 8.0, CELL_H - 4.0);
        if self.kb && i == self.sel {
            ui.fill(x + 4.0, y - 1.0, cell_w - 8.0, CELL_H - 2.0, 10.0, self.ink(0x2E));
        }
        match &a.icon {
            Some(img) => ui.image(img, ix, iy, ICON, ICON),
            None => ui.fill(ix + ICON * 0.08, iy + ICON * 0.08, ICON * 0.84, ICON * 0.84, ICON * 0.22, self.ink(0x1F)),
        }
        if ui.pressed == Some(id) {
            ui.fill(ix + ICON * 0.06, iy + ICON * 0.06, ICON * 0.88, ICON * 0.88, ICON * 0.22, (0, 0, 0, 0x55));
        }
        ui.app_label(x + cell_w / 2.0, iy + ICON + 7.0, a.display_name(), LABEL_SIZE, self.ink(0xF0), cell_w - 8.0);
    }

    fn draw_grid(&mut self, ui: &mut Ui) {
        let rx = self.right_x();
        let rw = self.right_w();
        let cell_w = rw / self.cols as f32;
        let view = self.height - GRID_Y;
        if self.shown.is_empty() {
            let msg = t(if self.apps.is_empty() { "Loading apps…" } else { "No Results" });
            let mw = ui.text_w(msg, 15.0, 500);
            ui.text_mid(rx + (rw - mw) / 2.0, GRID_Y + view / 2.0 - 10.0, msg, 15.0, 500, self.ink(0x99), 0.0);
            return;
        }
        let e = self.changed.map_or(1.0, |c| ease_out(c.elapsed().as_secs_f32() * 1000.0 / RESULTS_IN_MS));
        let scroll = self.scroll;
        let fade = [if scroll > 1.0 { 14.0 } else { 0.0 }, 18.0, 0.0, 0.0];
        let n = self.shown.len();
        let this = &*self;
        ui.layer(rx - 4.0, GRID_Y, rw + 8.0, view + 6.0, 0.2 + 0.8 * e, 0.97 + 0.03 * e, fade, |ui| {
            let base = GRID_Y - scroll;
            for i in 0..n {
                let (x, y) = this.cell_xy(i, rw);
                let y = base + y;
                if y + CELL_H < GRID_Y - 2.0 {
                    continue;
                }
                if y > GRID_Y + view {
                    break;
                }
                this.draw_cell(ui, i, rx + x, y, cell_w);
            }
        });
        if self.max_scroll > 0.0 && (self.touch.is_some() || (self.scroll - self.target).abs() > 0.5) {
            let frac = view / (view + self.max_scroll);
            let bh = (view * frac).max(28.0);
            let by = GRID_Y + (view - bh) * (self.scroll / self.max_scroll).clamp(0.0, 1.0);
            ui.fill(rx + rw + 4.0, by, 4.0, bh, 2.0, self.ink(0x55));
        }
    }

    fn scroll_by(&mut self, d: f32, touch: bool) {
        if touch {
            self.touch = Some(Instant::now());
            let over = self.scroll < 0.0 || self.scroll > self.max_scroll;
            let k = if over { 0.3 } else { 1.0 };
            self.scroll = (self.scroll + d * k).clamp(-80.0, self.max_scroll + 80.0);
            self.target = self.scroll;
        } else {
            self.target = (self.target + d).clamp(0.0, self.max_scroll);
            if !self.motion {
                self.scroll = self.target;
            }
        }
        self.last_tick = None;
    }
}

impl Content for Apps {
    fn width(&self) -> f32 {
        self.width + 2.0 * MARGIN
    }

    fn centered_work_area(&self) -> Option<(windows::Win32::Foundation::RECT, f64)> {
        self.work_area
    }

    fn padding(&self) -> (f32, f32) {
        PAD
    }

    fn glass(&self) -> Option<f32> {
        Some(self.height)
    }

    fn motion(&self) -> bool {
        self.motion
    }

    fn animating(&self) -> bool {
        self.touch.is_some()
            || (self.scroll - self.target).abs() > 0.3
            || (self.focus_t - if self.focus { 1.0 } else { 0.0 }).abs() > 0.001
            || self.changed.is_some()
    }

    fn period_ms(&self) -> u32 {
        BLINK_MS as u32 / 2
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.theme_checked).as_millis() >= 250 {
            self.dark = crate::sysctl::dark();
            self.theme_checked = now;
        }
        let dt = self.last_tick.map_or(0.016, |t| (now - t).as_secs_f32()).min(0.05);
        self.last_tick = Some(now);
        let goal = if self.focus { 1.0 } else { 0.0 };
        self.focus_t = if !self.motion || (self.focus_t - goal).abs() < 0.001 { goal } else { goal + (self.focus_t - goal) * (-dt * 16.0).exp() };
        if self.changed.is_some_and(|c| c.elapsed().as_secs_f32() * 1000.0 > RESULTS_IN_MS) {
            self.changed = None;
        }
        if self.touch.is_some_and(|t| t.elapsed().as_millis() > TOUCH_END_MS) {
            self.touch = None;
            self.target = self.scroll.clamp(0.0, self.max_scroll);
        }
        if self.touch.is_none() {
            if (self.scroll - self.target).abs() <= 0.3 {
                self.scroll = self.target;
            } else {
                self.scroll = self.target + (self.scroll - self.target) * (-dt * 15.0).exp();
            }
        }
    }

    fn opened(&mut self, hwnd: isize) {
        NOTIFY.store(hwnd, Ordering::Relaxed);
    }

    fn closing(&mut self) {
        NOTIFY.store(0, Ordering::Relaxed);
        self.apps.clear();
        crate::launchpad::trim_icons();
        crate::gfx::trim_working_set_now();
    }

    fn data(&mut self) {
        self.pick_up();
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let dim_f = (self.bp_dim / 0.85).clamp(0.0, 1.0);
        let tint = if self.bp_tint != (0, 0, 0) {
            let a = (95.0 + dim_f * 155.0).round() as u8;
            (self.bp_tint.2, self.bp_tint.1, self.bp_tint.0, a)
        } else if self.dark {
            let a = (90.0 + dim_f * 155.0).round() as u8;
            (24, 27, 32, a)
        } else {
            let a = (115.0 + dim_f * 135.0).round() as u8;
            (248, 249, 252, a)
        };
        if self.bp_tint != (0, 0, 0) {
            let luma = (self.bp_tint.0 as u32 * 299 + self.bp_tint.1 as u32 * 587 + self.bp_tint.2 as u32 * 114) / 1000;
            self.dark = luma < 150;
        }
        ui.fill(-PAD.0, -PAD.1, self.width, self.height + 2.0 * PAD.1, crate::flyout::GLASS_R, tint);
        self.draw_header(ui);
        self.draw_recent_box(ui);
        self.draw_chips(ui);
        self.draw_grid(ui);
        if self.bp_open {
            self.draw_color_popover(ui);
        }
        self.height
    }

    fn hover(&mut self, id: Option<u32>) {
        self.over_chips = id.is_some_and(|i| i == ID_CHIP_ALL || (ID_CHIP..ID_RECENT).contains(&i));
    }

    fn press(&mut self, id: u32, fx: f32) {
        if id == ID_SL_DIM {
            self.set_dim(fx, false);
        }
    }

    fn drag(&mut self, id: u32, fx: f32) {
        if id == ID_SL_DIM {
            self.set_dim(fx, false);
        }
    }

    fn release(&mut self, id: u32, fx: f32) {
        if id == ID_SL_DIM {
            self.set_dim(fx, true);
        }
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            ID_SEARCH => {
                self.focus = true;
                self.blink = Instant::now();
                Cmd::None
            }
            ID_BACKDROP => {
                self.bp_open = !self.bp_open;
                Cmd::None
            }
            ID_SL_DIM => Cmd::None,
            ID_SWITCH_CLASSIC => {
                let mut cfg = crate::config::Config::load();
                cfg.launchpad_style = "classic".into();
                cfg.save();
                self.bp_open = false;
                Cmd::Close
            }
            id if (ID_COLOR_BASE..ID_COLOR_BASE + 8).contains(&id) => {
                let colors: [(u8, u8, u8); 8] = [
                    (0, 0, 0),
                    (24, 59, 107),
                    (61, 31, 94),
                    (18, 72, 62),
                    (90, 34, 48),
                    (78, 47, 20),
                    (37, 99, 235),
                    (215, 224, 240),
                ];
                let rgb = colors[(id - ID_COLOR_BASE) as usize];
                self.bp_tint = rgb;
                let mut cfg = crate::config::Config::load();
                cfg.launchpad_tint_color = if rgb == (0, 0, 0) {
                    String::new()
                } else {
                    format!("#{:02X}{:02X}{:02X}", rgb.0, rgb.1, rgb.2)
                };
                if rgb != (0, 0, 0) && cfg.launchpad_dim < 0.15 {
                    cfg.launchpad_dim = 0.40;
                    self.bp_dim = 0.40;
                }
                cfg.save();
                crate::flyout::set_backdrop_cfg(crate::flyout::BackdropCfg {
                    blur: cfg.launchpad_blur as f32,
                    dim: (cfg.launchpad_dim.clamp(0.0, 1.0) * 255.0).round() as u8,
                    vibrancy: cfg.launchpad_vibrancy as f32,
                    aurora: cfg.launchpad_aurora,
                    tint: rgb,
                });
                Cmd::None
            }
            ID_MORE => Cmd::Settings,
            ID_CHIP_ALL => {
                self.set_cat(None);
                Cmd::None
            }
            _ if (ID_CHIP..ID_RECENT).contains(&id) => {
                let c = (id - ID_CHIP) as usize;
                self.set_cat(if self.cat == Some(c) { None } else { Some(c) });
                Cmd::None
            }
            _ if (ID_RECENT..ID_APP).contains(&id) => match self.recent_app_of((id - ID_RECENT) as usize) {
                Some(ai) => self.launch(ai),
                None => Cmd::None,
            },
            _ => match id.checked_sub(ID_APP).and_then(|i| self.app_of(i as usize)) {
                Some(ai) => self.launch(ai),
                None => Cmd::None,
            },
        }
    }

    fn right_click(&mut self, id: u32) -> Cmd {
        let ai = if (ID_RECENT..ID_APP).contains(&id) {
            self.recent_app_of((id - ID_RECENT) as usize)
        } else if id >= ID_APP {
            self.app_of((id - ID_APP) as usize)
        } else {
            None
        };
        match ai {
            Some(ai) => {
                if self.apps[ai].spec == "macdock:settings" {
                    Cmd::Settings
                } else {
                    Cmd::Pin(self.apps[ai].spec.clone())
                }
            }
            None => Cmd::None,
        }
    }

    fn wheel(&mut self, delta: i32) {
        let touch = delta % 120 != 0 || self.touch.is_some();
        if self.over_chips && self.chip_max > 0.0 {
            self.chip_scroll = (self.chip_scroll - delta as f32 * if touch { TOUCH } else { NOTCH / 120.0 }).clamp(0.0, self.chip_max);
            return;
        }
        let d = -delta as f32 * if touch { TOUCH } else { NOTCH / 120.0 };
        self.scroll_by(d, touch && self.motion);
    }

    fn hwheel(&mut self, delta: i32) {
        if self.chip_max > 0.0 {
            self.chip_scroll = (self.chip_scroll + delta as f32 * TOUCH).clamp(0.0, self.chip_max);
        }
    }

    fn char(&mut self, c: char) -> Cmd {
        match c {
            '\u{8}' => {
                let mut q = self.query.clone();
                q.pop();
                self.set_query(q);
            }
            '\r' => {
                if let Some(ai) = self.app_of(self.sel).filter(|_| self.kb || !self.query.is_empty()) {
                    return self.launch(ai);
                }
            }
            '\t' => {}
            c if !c.is_control() && self.query.chars().count() < 40 => {
                let q = format!("{}{c}", self.query);
                self.set_query(q);
            }
            _ => {}
        }
        Cmd::None
    }

    fn key(&mut self, vk: u32) -> Cmd {
        match vk {
            0x25 => self.move_sel(-1),
            0x27 => self.move_sel(1),
            0x26 => self.move_sel(-(self.cols as i32)),
            0x28 => self.move_sel(self.cols as i32),
            0x21 => self.scroll_by(-(self.height - GRID_Y) * 0.8, false),
            0x22 => self.scroll_by((self.height - GRID_Y) * 0.8, false),
            0x24 => self.scroll_by(-self.max_scroll - 100.0, false),
            0x23 => self.scroll_by(self.max_scroll + 100.0, false),
            _ => {}
        }
        Cmd::None
    }

    fn escape(&mut self) -> Cmd {
        if !self.query.is_empty() {
            self.set_query(String::new());
            self.focus = true;
            Cmd::None
        } else if self.cat.is_some() {
            self.set_cat(None);
            Cmd::None
        } else if self.focus {
            self.focus = false;
            Cmd::None
        } else {
            Cmd::Close
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(names: &[&str], recent: &[&str]) -> Apps {
        let list = names.iter().map(|n| App { name: n.to_string(), spec: format!("shell:AppsFolder\\{n}"), icon: None }).collect();
        let rec = recent.iter().map(|n| format!("shell:AppsFolder\\{n}")).collect();
        let mut a = Apps::empty(list, rec, false);
        a.sort_out();
        a
    }

    #[test]
    fn categories_from_names() {
        assert_eq!(CATS[classify("Visual Studio Code", "")].0, "Developer");
        assert_eq!(CATS[classify("Discord", "")].0, "Social");
        assert_eq!(CATS[classify("微信", "Tencent.WeChat")].0, "Social");
        assert_eq!(CATS[classify("Spotify", "")].0, "Media");
        assert_eq!(CATS[classify("Steam", "")].0, "Games");
        assert_eq!(CATS[classify("Google Chrome", "")].0, "Office");
        assert_eq!(CATS[classify("Adobe Photoshop 2025", "")].0, "Media");
        assert_eq!(CATS[classify("Task Manager", "")].0, "Utilities");
        // short keys match whole words only
        assert_eq!(CATS[classify("Activity Tracker", "")].0, "Other");
    }

    #[test]
    fn recents_first_then_all_and_categories_filter() {
        let mut a = apps(&["Discord", "Notepad", "Spotify", "Steam", "Zed"], &["Spotify", "Gone App"]);
        assert_eq!(a.recent.len(), 1, "unknown recents are skipped");
        assert_eq!(a.apps[a.recent[0]].name, "Spotify");
        assert_eq!(a.shown.len(), 5);
        // only categories with apps get a chip
        assert!(!a.cats.contains(&5), "no Utilities apps");
        a.set_cat(Some(0));
        assert_eq!(a.recent.len(), 1, "left panel keeps recents across categories");
        assert_eq!(a.shown.iter().map(|&i| a.apps[i].name.as_str()).collect::<Vec<_>>(), ["Discord"]);
        assert!(matches!(a.escape(), Cmd::None));
        assert_eq!(a.cat, None);
        a.set_query("st".into());
        assert_eq!(a.apps[a.shown[0]].name, "Steam");
        assert!(matches!(a.char('\r'), Cmd::Launch(s) if s.ends_with("Steam")));
    }

    #[test]
    fn quarter_screen_layout_and_theme() {
        use windows::Win32::Foundation::RECT;
        let mut a = apps(&["Calculator"], &[]);
        let area = RECT { left: -2560, top: 0, right: 0, bottom: 1440 };
        a.fit_work_area(area, 1.5);
        assert_eq!(a.centered_work_area(), Some((area, 1.5)));
        assert_eq!(((a.width() - 2.0 * MARGIN) * 1.5).round(), 1280.0);
        assert_eq!(((a.glass().unwrap() + 2.0 * PAD.1) * 1.5).round(), 720.0);
        assert!(a.cols >= COLS);
        // Sample the composited background away from text and icons.
        let sample = |a: &mut Apps, dark| {
            a.dark = dark;
            let (w, _, px) = crate::flyout::snapshot_glass(a, 1.0);
            (px[((350 * w + 100) * 4) as usize], a.ink(255).0)
        };
        let (paper, ink) = sample(&mut a, false);
        assert!(paper > ink + 100);
        let (paper, ink) = sample(&mut a, true);
        assert!(ink > paper + 100);
    }

    #[test]
    fn scrolling_stays_in_range() {
        let names: Vec<String> = (0..80).map(|i| format!("App {i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let mut a = apps(&refs, &[]);
        assert!(a.max_scroll > 0.0);
        a.wheel(-120 * 50);
        assert_eq!(a.target, a.max_scroll);
        a.wheel(120 * 100);
        assert_eq!(a.target, 0.0);
        // keyboard selection scrolls the selected row into view
        for _ in 0..40 {
            a.key(0x28);
        }
        let (_, y) = a.cell_xy(a.sel, a.right_w());
        assert!(y + CELL_H <= a.target + (a.height - GRID_Y) + 8.5 && y >= a.target - 0.5, "y {y} target {}", a.target);
    }

    /// The Apps window with the real app list on a dark backdrop: target/apps.png
    /// (cargo test apps_snapshot -- --ignored).
    #[test]
    #[ignore]
    fn apps_snapshot() {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let cfg = crate::config::Config::load();
        crate::i18n::set(&cfg.language);
        crate::gfx::set_interface_font(&cfg.interface_font);
        crate::launchpad::load_now();
        let mut a = Apps::empty(Vec::new(), load_recents(), false);
        let (area, dpi) = crate::display::cursor_work_area();
        a.fit_work_area(area, dpi);
        a.pick_up();
        assert!(a.apps.len() > 10, "only {} apps", a.apps.len());
        let (w, h, px) = crate::flyout::snapshot_glass(&mut a, dpi as f32);
        let path = format!(r"{}\target\apps.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, w, h, &px));
    }
}
