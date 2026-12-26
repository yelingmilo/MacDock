//! Interactive Dock Beautification popover (Glass / Lively tabs):
//! Lets users customize Liquid Glass blur, refraction, specular rim, opacity, corner radius,
//! shadow depth, vibrancy, bounce power, and hover glow aura with instant live preview.

use crate::config::Config;
use crate::flyout::{white, Cmd, Content, Ui, ACCENT4};

const W: f32 = 344.0;

const ID_TAB_GLASS: u32 = 1;
const ID_TAB_LIVELY: u32 = 2;
const ID_RESET: u32 = 3;

const ID_PRESET_BASE: u32 = 10; // 10..15

const ID_SL_BLUR: u32 = 20;
const ID_SL_REFRACT: u32 = 21;
const ID_SL_SPECULAR: u32 = 22;
const ID_SL_OPACITY: u32 = 23;
const ID_SL_RADIUS: u32 = 24;
const ID_SL_SHADOW: u32 = 25;

const ID_SL_VIBRANCY: u32 = 30;
const ID_SL_BOUNCE: u32 = 31;
const ID_TOG_GLOW: u32 = 32;
const ID_TOG_ADAPTIVE: u32 = 33;
const ID_TOG_REFLECTION: u32 = 34;
const ID_SL_REFLECTION: u32 = 35;
const ID_TOG_SHADOW: u32 = 36;
const ID_TOG_GLASS_PLATE: u32 = 37;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Glass,
    Lively,
}

pub struct BeautifyFly {
    cfg: Config,
    tab: Tab,
    on_change: Box<dyn FnMut(Config)>,
}

impl BeautifyFly {
    pub fn new(cfg: Config, on_change: impl FnMut(Config) + 'static) -> Self {
        Self { cfg, tab: Tab::Glass, on_change: Box::new(on_change) }
    }

    fn emit(&mut self) {
        self.cfg.save();
        (self.on_change)(self.cfg.clone());
    }

    fn draw_slider(&self, ui: &mut Ui, id: u32, y: f32, w: f32, label: &str, val_str: &str, norm: f32) -> f32 {
        ui.text_mid(2.0, y + 9.0, label, 12.0, 500, white(0xE8), w - 64.0);
        let vw = ui.text_w(val_str, 11.5, 600);
        ui.text_mid(w - 2.0 - vw, y + 9.0, val_str, 11.5, 600, white(0xA8), 0.0);

        let sy = y + 20.0;
        let sh = 18.0;
        let hov = ui.hit(id, 0.0, sy, w, sh);
        let ty = sy + sh / 2.0 - 2.5;
        ui.fill(0.0, ty, w, 5.0, 2.5, white(0x28));
        let fill_w = (w * norm.clamp(0.0, 1.0)).max(5.0);
        ui.fill(0.0, ty, fill_w, 5.0, 2.5, ACCENT4);
        let kx = (w * norm.clamp(0.0, 1.0)).clamp(7.0, w - 7.0);
        let kr = if hov { 7.5 } else { 6.5 };
        ui.circle(kx, sy + sh / 2.0, kr, white(0xFF));
        y + 42.0
    }

    fn draw_toggle(&self, ui: &mut Ui, id: u32, y: f32, w: f32, label: &str, on: bool) -> f32 {
        let row_h = 30.0;
        if ui.hit(id, 0.0, y, w, row_h) {
            ui.fill(0.0, y, w, row_h, 8.0, white(0x18));
        }
        ui.text_mid(6.0, y + row_h / 2.0, label, 12.5, 400, white(0xEB), w - 58.0);
        let (tw, th) = (36.0, 20.0);
        let (tx, ty) = (w - tw - 4.0, y + (row_h - th) / 2.0);
        ui.fill(tx, ty, tw, th, th / 2.0, if on { ACCENT4 } else { white(0x34) });
        ui.circle(if on { tx + tw - 10.0 } else { tx + 10.0 }, ty + th / 2.0, 7.5, white(0xFF));
        y + row_h + 6.0
    }
}

impl Content for BeautifyFly {
    fn width(&self) -> f32 {
        W + 2.0 * 14.0 + 2.0 * 13.0
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let w = ui.w;
        let zh = crate::i18n::is_zh();
        let mut y = 2.0;

        let title = if zh { "程序坞美化" } else { "Beautify Dock" };
        ui.text_mid(4.0, y + 13.0, title, 14.5, 600, white(0xF6), w - 90.0);

        let reset_lbl = if zh { "恢复默认" } else { "Reset" };
        let rw = (ui.text_w(reset_lbl, 11.0, 500) + 14.0).max(56.0);
        let rx = w - rw;
        let hov_r = ui.hit(ID_RESET, rx, y + 1.0, rw, 23.0);
        ui.fill(rx, y + 1.0, rw, 23.0, 11.5, white(if hov_r { 0x32 } else { 0x1A }));
        let rlw = ui.text_w(reset_lbl, 11.0, 500);
        ui.text_mid(rx + (rw - rlw) / 2.0, y + 12.5, reset_lbl, 11.0, 500, white(0xD8), 0.0);
        y += 32.0;

        let tab_h = 28.0;
        ui.fill(0.0, y, w, tab_h, 9.0, white(0x14));
        let half = (w - 4.0) / 2.0;
        for (idx, (id, tab, lbl)) in [
            (ID_TAB_GLASS, Tab::Glass, if zh { "玻璃化" } else { "Glass" }),
            (ID_TAB_LIVELY, Tab::Lively, if zh { "生动化" } else { "Lively" }),
        ]
        .iter()
        .enumerate()
        {
            let tx = 2.0 + idx as f32 * half;
            let active = self.tab == *tab;
            let hov = ui.hit(*id, tx, y + 2.0, half, tab_h - 4.0);
            if active {
                ui.fill(tx, y + 2.0, half, tab_h - 4.0, 7.0, ACCENT4);
            } else if hov {
                ui.fill(tx, y + 2.0, half, tab_h - 4.0, 7.0, white(0x1E));
            }
            let lw = ui.text_w(lbl, 12.0, 600);
            ui.text_mid(tx + (half - lw) / 2.0, y + tab_h / 2.0, lbl, 12.0, 600, white(if active { 0xFF } else { 0xC8 }), 0.0);
        }
        y += tab_h + 12.0;

        match self.tab {
            Tab::Glass => {
                y = self.draw_toggle(
                    ui,
                    ID_TOG_GLASS_PLATE,
                    y,
                    w,
                    if zh { "显示程序坞玻璃底板" } else { "Show Dock Glass Plate" },
                    self.cfg.dock_glass_plate,
                );
                if self.cfg.dock_glass_plate {
                let presets = [
                    ("clear", if zh { "清透液态" } else { "Clear Glass" }, (140, 210, 255)),
                    ("frosted", if zh { "深邃磨砂" } else { "Frosted Dark" }, (110, 120, 145)),
                    ("aurora", if zh { "极光幻彩" } else { "Aurora" }, (165, 115, 255)),
                    ("warm", if zh { "暖金琥珀" } else { "Warm Amber" }, (255, 180, 90)),
                    ("pastel", if zh { "冰晶粉蓝" } else { "Pastel Ice" }, (180, 230, 255)),
                ];
                let cols = 3;
                let gap = 6.0;
                let pw = (w - gap * (cols as f32 - 1.0)) / cols as f32;
                let ph = 26.0;
                for (i, (preset, lbl, dot)) in presets.iter().enumerate() {
                    let row = i / cols;
                    let col = i % cols;
                    let px = col as f32 * (pw + gap);
                    let py = y + row as f32 * (ph + gap);
                    let active = self.cfg.dock_preset == *preset;
                    let hov = ui.hit(ID_PRESET_BASE + i as u32, px, py, pw, ph);
                    ui.fill(px, py, pw, ph, 8.0, if active { white(0x36) } else if hov { white(0x24) } else { white(0x16) });
                    if active {
                        ui.outline(px, py, pw, ph, 8.0, 1.0, ACCENT4);
                    }
                    ui.circle(px + 10.0, py + ph / 2.0, 3.6, (dot.0, dot.1, dot.2, 0xFF));
                    ui.text_mid(px + 18.0, py + ph / 2.0, lbl, 11.0, if active { 600 } else { 400 }, white(0xF0), pw - 22.0);
                }
                y += 2.0 * (ph + gap) + 6.0;
                ui.divider(y);
                y += 10.0;

                y = self.draw_slider(
                    ui,
                    ID_SL_BLUR,
                    y,
                    w,
                    if zh { "磨砂模糊强度" } else { "Blur Strength" },
                    &format!("{}", self.cfg.dock_blur_passes),
                    self.cfg.dock_blur_passes as f32 / 6.0,
                );
                y = self.draw_slider(
                    ui,
                    ID_SL_REFRACT,
                    y,
                    w,
                    if zh { "液态边缘折射" } else { "Lens Refraction" },
                    &format!("{:.0}%", self.cfg.dock_refraction * 100.0),
                    (self.cfg.dock_refraction as f32 / 2.0).clamp(0.0, 1.0),
                );
                y = self.draw_slider(
                    ui,
                    ID_SL_SPECULAR,
                    y,
                    w,
                    if zh { "玻璃高光边缘" } else { "Specular Rim" },
                    &format!("{:.0}%", self.cfg.dock_specular * 100.0),
                    (self.cfg.dock_specular as f32 / 2.0).clamp(0.0, 1.0),
                );
                y = self.draw_slider(
                    ui,
                    ID_SL_OPACITY,
                    y,
                    w,
                    if zh { "玻璃底色浓度" } else { "Glass Opacity" },
                    &format!("{:.0}%", self.cfg.dock_glass_opacity * 100.0),
                    (self.cfg.dock_glass_opacity as f32).clamp(0.0, 1.0),
                );
                y = self.draw_slider(
                    ui,
                    ID_SL_RADIUS,
                    y,
                    w,
                    if zh { "圆角弧度" } else { "Corner Radius" },
                    &format!("{} px", self.cfg.dock_radius.round() as i32),
                    ((self.cfg.dock_radius as f32 - 8.0) / 24.0).clamp(0.0, 1.0),
                );
                }
                let sh_val = if self.cfg.dock_icon_shadow { self.cfg.dock_shadow_depth } else { 0.0 };
                let sh_lbl = if sh_val <= 0.01 { if zh { "关闭".to_string() } else { "Off".to_string() } } else { format!("{:.0}%", sh_val * 100.0) };
                y = self.draw_slider(
                    ui,
                    ID_SL_SHADOW,
                    y,
                    w,
                    if zh { "图标阴影强度" } else { "Icon Shadow" },
                    &sh_lbl,
                    (sh_val as f32).clamp(0.0, 1.0),
                );
                let refl_val = if self.cfg.dock_icon_reflection { self.cfg.dock_reflection_opacity } else { 0.0 };
                let refl_lbl = if refl_val <= 0.01 { if zh { "关闭".to_string() } else { "Off".to_string() } } else { format!("{:.0}%", refl_val * 100.0) };
                y = self.draw_slider(
                    ui,
                    ID_SL_REFLECTION,
                    y,
                    w,
                    if zh { "图标倒影亮度" } else { "Icon Reflection" },
                    &refl_lbl,
                    (refl_val as f32).clamp(0.0, 1.0),
                );
            }
            Tab::Lively => {
                y = self.draw_slider(
                    ui,
                    ID_SL_VIBRANCY,
                    y,
                    w,
                    if zh { "玻璃色彩鲜艳度" } else { "Glass Vibrancy" },
                    &format!("{:.0}%", self.cfg.dock_vibrancy * 100.0),
                    ((self.cfg.dock_vibrancy as f32 - 0.5) / 1.5).clamp(0.0, 1.0),
                );
                y = self.draw_slider(
                    ui,
                    ID_SL_BOUNCE,
                    y,
                    w,
                    if zh { "图标弹跳活力" } else { "Bounce Power" },
                    &format!("{:.0}%", self.cfg.dock_bounce_power * 100.0),
                    (self.cfg.dock_bounce_power as f32 / 1.8).clamp(0.0, 1.0),
                );

                y += 4.0;
                ui.divider(y);
                y += 10.0;

                y = self.draw_toggle(
                    ui,
                    ID_TOG_GLOW,
                    y,
                    w,
                    if zh { "悬停图标光晕特效" } else { "Hover Glow Aura" },
                    self.cfg.dock_hover_glow,
                );
                y = self.draw_toggle(
                    ui,
                    ID_TOG_ADAPTIVE,
                    y,
                    w,
                    if zh { "自动跟随系统深浅色玻璃" } else { "Auto-adapt to system theme" },
                    self.cfg.dock_tint == "auto",
                );
                y = self.draw_toggle(
                    ui,
                    ID_TOG_SHADOW,
                    y,
                    w,
                    if zh { "程序坞图标阴影" } else { "Dock Icon Shadow" },
                    self.cfg.dock_icon_shadow,
                );
                if self.cfg.dock_icon_shadow {
                    y = self.draw_slider(
                        ui,
                        ID_SL_SHADOW,
                        y + 2.0,
                        w,
                        if zh { "阴影深度" } else { "Shadow Depth" },
                        &format!("{:.0}%", (self.cfg.dock_shadow_depth * 100.0).clamp(0.0, 100.0)),
                        (self.cfg.dock_shadow_depth as f32).clamp(0.0, 1.0),
                    );
                }
                y = self.draw_toggle(
                    ui,
                    ID_TOG_REFLECTION,
                    y,
                    w,
                    if zh { "程序坞图标玻璃倒影" } else { "Dock Icon Reflection" },
                    self.cfg.dock_icon_reflection,
                );
                if self.cfg.dock_icon_reflection {
                    y = self.draw_slider(
                        ui,
                        ID_SL_REFLECTION,
                        y + 2.0,
                        w,
                        if zh { "倒影通透亮度" } else { "Reflection Brightness" },
                        &format!("{:.0}%", (self.cfg.dock_reflection_opacity * 100.0).clamp(0.0, 100.0)),
                        (self.cfg.dock_reflection_opacity as f32).clamp(0.0, 1.0),
                    );
                }
            }
        }

        y
    }

    fn click(&mut self, id: u32, fx: f32) -> Cmd {
        let fx = fx.clamp(0.0, 1.0) as f64;
        match id {
            ID_TAB_GLASS => self.tab = Tab::Glass,
            ID_TAB_LIVELY => self.tab = Tab::Lively,
            ID_RESET => {
                self.cfg.apply_dock_preset("clear");
                self.cfg.dock_bounce_power = 1.0;
                self.cfg.dock_hover_glow = true;
                self.cfg.dock_glass_plate = true;
                self.cfg.dock_icon_shadow = true;
                self.cfg.dock_shadow_depth = 1.0;
                self.cfg.dock_icon_reflection = true;
                self.cfg.dock_reflection_opacity = 0.62;
                self.emit();
            }
            id if (ID_PRESET_BASE..ID_PRESET_BASE + 5).contains(&id) => {
                let preset = match id - ID_PRESET_BASE {
                    0 => "clear",
                    1 => "frosted",
                    2 => "aurora",
                    3 => "warm",
                    _ => "pastel",
                };
                self.cfg.apply_dock_preset(preset);
                self.emit();
            }
            ID_SL_BLUR => {
                self.cfg.dock_blur_passes = (fx * 6.0).round() as u32;
                self.emit();
            }
            ID_SL_REFRACT => {
                self.cfg.dock_refraction = (fx * 2.0 * 20.0).round() / 20.0;
                self.emit();
            }
            ID_SL_SPECULAR => {
                self.cfg.dock_specular = (fx * 2.0 * 20.0).round() / 20.0;
                self.emit();
            }
            ID_SL_OPACITY => {
                self.cfg.dock_glass_opacity = (fx * 20.0).round() / 20.0;
                self.emit();
            }
            ID_SL_RADIUS => {
                self.cfg.dock_radius = (8.0 + fx * 24.0).round();
                self.emit();
            }
            ID_SL_SHADOW => {
                let v = (fx * 20.0).round() / 20.0;
                self.cfg.dock_shadow_depth = v;
                self.cfg.dock_icon_shadow = v > 0.01;
                self.emit();
            }
            ID_TOG_SHADOW => {
                self.cfg.dock_icon_shadow = !self.cfg.dock_icon_shadow;
                if self.cfg.dock_icon_shadow && self.cfg.dock_shadow_depth < 0.05 {
                    self.cfg.dock_shadow_depth = 1.0;
                }
                self.emit();
            }
            ID_SL_VIBRANCY => {
                self.cfg.dock_vibrancy = ((0.5 + fx * 1.5) * 20.0).round() / 20.0;
                self.emit();
            }
            ID_SL_BOUNCE => {
                self.cfg.dock_bounce_power = (fx * 1.8 * 20.0).round() / 20.0;
                self.emit();
            }
            ID_TOG_GLASS_PLATE => {
                self.cfg.dock_glass_plate = !self.cfg.dock_glass_plate;
                self.emit();
            }
            ID_TOG_GLOW => {
                self.cfg.dock_hover_glow = !self.cfg.dock_hover_glow;
                self.emit();
            }
            ID_TOG_ADAPTIVE => {
                self.cfg.dock_tint = if self.cfg.dock_tint == "auto" {
                    "none".into()
                } else {
                    "auto".into()
                };
                self.emit();
            }
            ID_TOG_REFLECTION => {
                self.cfg.dock_icon_reflection = !self.cfg.dock_icon_reflection;
                if self.cfg.dock_icon_reflection && self.cfg.dock_reflection_opacity < 0.05 {
                    self.cfg.dock_reflection_opacity = 0.62;
                }
                self.emit();
            }
            ID_SL_REFLECTION => {
                let v = (fx * 20.0).round() / 20.0;
                self.cfg.dock_reflection_opacity = v;
                self.cfg.dock_icon_reflection = v > 0.01;
                self.emit();
            }
            _ => {}
        }
        Cmd::None
    }

    fn drag(&mut self, id: u32, fx: f32) {
        if matches!(
            id,
            ID_SL_BLUR
                | ID_SL_REFRACT
                | ID_SL_SPECULAR
                | ID_SL_OPACITY
                | ID_SL_RADIUS
                | ID_SL_SHADOW
                | ID_SL_VIBRANCY
                | ID_SL_BOUNCE
                | ID_SL_REFLECTION
        ) {
            let _ = self.click(id, fx);
        }
    }
}
