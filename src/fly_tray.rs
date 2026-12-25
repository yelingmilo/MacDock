//! The ^ extra (port of TrayFlyout.cs): the notification area icons in a grid. Hosting starts when the flyout
//! opens (apps answer TaskbarCreated within a moment and the grid fills live) and stops when it closes.

use std::time::Instant;

use crate::flyout::{white, Cmd, Content, Spot, Ui};
use crate::tray;

const CELL: f32 = 44.0;
const ID_ICON: u32 = 100;

const WM_MOUSEMOVE: u32 = 0x200;
const WM_LBUTTONDOWN: u32 = 0x201;
const WM_LBUTTONUP: u32 = 0x202;
const WM_RBUTTONDOWN: u32 = 0x204;
const WM_RBUTTONUP: u32 = 0x205;
const WM_CONTEXTMENU: u32 = 0x7B;
const NIN_SELECT: u32 = 0x400;
const NIN_POPUPOPEN: u32 = 0x406;
const NIN_POPUPCLOSE: u32 = 0x407;

const POPUP_GRACE_MS: u128 = 4500;

pub struct TrayFly {
    opened: Instant,
    hosted: bool,
    /// (hwnd, uid) per drawn cell, so a click finds its icon even if the list changed since
    shown: Vec<(u32, u32)>,
    hot: Option<u32>,
    /// Recently left icon whose hover popup (e.g. WeChat unread-message card) is given a grace window
    /// so the user can move the pointer onto the popup and click it without NIN_POPUPCLOSE killing it.
    pending_close: Option<((u32, u32), Instant)>,
    /// Last hovered or clicked icon's hwnd, so closing the flyout defers TaskbarCreated while its popup is open.
    last_interacted: Option<u32>,
}

impl TrayFly {
    pub fn new() -> TrayFly {
        TrayFly { opened: Instant::now(), hosted: false, shown: Vec::new(), hot: None, pending_close: None, last_interacted: None }
    }

    fn with_icon_key(&self, h: u32, u: u32, f: impl FnOnce(&tray::Icon)) {
        tray::with_icons(|icons| {
            if let Some(ic) = icons.and_then(|v| v.iter().find(|i| i.hwnd == h && i.uid == u && i.active())) {
                f(ic);
            }
        });
    }

    fn with_icon(&self, id: u32, f: impl FnOnce(&tray::Icon)) {
        let Some(&(h, u)) = self.shown.get(id.wrapping_sub(ID_ICON) as usize) else { return };
        self.with_icon_key(h, u, f);
    }

    fn close_popup_key(&self, h: u32, u: u32) {
        self.with_icon_key(h, u, |ic| {
            if ic.version >= 4 {
                tray::send_mouse(ic, NIN_POPUPCLOSE);
            }
        });
    }
}

impl Content for TrayFly {
    fn width(&self) -> f32 {
        5.0 * CELL + 2.0 * 14.0 + 2.0 * 13.0 + 4.0
    }

    fn opened(&mut self, hwnd: isize) {
        self.hosted = tray::start(hwnd);
    }

    fn closing(&mut self) {
        // Do not send NIN_POPUPCLOSE or immediately broadcast TaskbarCreated on flyout close:
        // apps like WeChat destroy their unread-message card on either signal while the user is moving to click it.
        let keep = self.last_interacted.or_else(|| {
            self.hot.and_then(|id| self.shown.get(id.wrapping_sub(ID_ICON) as usize).map(|&(h, _)| h))
        }).or_else(|| self.pending_close.map(|((h, _), _)| h));
        self.hot = None;
        self.pending_close = None;
        tray::stop_graceful(keep);
    }

    fn period_ms(&self) -> u32 {
        // repaint while "Loading…" can still turn into "Nothing running" and track popup grace smoothly
        250
    }

    fn tick(&mut self) {
        if let Some(((h, u), left_at)) = self.pending_close {
            if tray::cursor_on_same_process(h) {
                // Pointer is currently inside the app's own hover popup (e.g. WeChat): keep it alive
                self.pending_close = Some(((h, u), Instant::now()));
            } else if left_at.elapsed().as_millis() >= POPUP_GRACE_MS {
                self.pending_close = None;
                self.close_popup_key(h, u);
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let w = ui.w;
        let mut shown = Vec::new();
        let h = tray::with_icons(|icons| {
            let now = Instant::now();
            let visible: Vec<&tray::Icon> = icons.map(|v| v.iter().filter(|i| i.visible(now)).collect()).unwrap_or_default();
            let n = visible.len();
            // header: the hovered icon's tooltip, else the title; count on the right
            let hot_tip = self.hot.and_then(|id| visible.get(id.wrapping_sub(ID_ICON) as usize)).map(|i| match i.tip.lines().next().map(str::trim).filter(|t| !t.is_empty()) { Some(t) => t.to_string(), None => i.name.clone() }).filter(|t| !t.is_empty());
            if n > 0 {
                let cw = ui.text_w(&n.to_string(), 11.5, 400);
                ui.text_mid(w - 2.0 - cw, 9.0, &n.to_string(), 11.5, 400, white(0x80), cw + 2.0);
            }
            let title = hot_tip.unwrap_or_else(|| crate::i18n::t("Background apps").into());
            ui.text_mid(2.0, 9.0, &title, 13.0, 600, white(0xF2), w - 34.0);
            let mut y = 22.0;
            if n == 0 {
                let msg = if !self.hosted {
                    crate::i18n::t("The notification area could not be hosted.")
                } else if self.opened.elapsed().as_secs_f32() < 1.4 {
                    crate::i18n::t("Loading…")
                } else {
                    crate::i18n::t("Nothing running in the background.")
                };
                y += 6.0;
                let lh = ui.text_wrap(4.0, y, msg, 12.0, 400, white(0x80), w - 8.0);
                return y + lh + 2.0;
            }
            let ch = CELL - 6.0;
            for (i, ic) in visible.iter().enumerate() {
                let (cx, cy) = ((i % 5) as f32 * CELL, y + (i / 5) as f32 * ch);
                let id = ID_ICON + i as u32;
                if ui.hit(id, cx, cy, CELL, ch) {
                    ui.fill(cx, cy, CELL, ch, 9.0, white(0x24));
                }
                if let Some(img) = &ic.image {
                    ui.image(img, cx + (CELL - 20.0) / 2.0, cy + (ch - 20.0) / 2.0, 20.0, 20.0);
                }
                shown.push((ic.hwnd, ic.uid));
            }
            y += n.div_ceil(5) as f32 * ch;
            y
        });
        self.shown = shown;
        h
    }

    fn placed(&mut self, spots: &[Spot], origin: (i32, i32), dpi: f32) {
        let shown = &self.shown;
        tray::with_icons(|icons| {
            let Some(icons) = icons else { return };
            for s in spots.iter().filter(|s| s.id >= ID_ICON) {
                let Some(&(h, u)) = shown.get((s.id - ID_ICON) as usize) else { continue };
                if let Some(ic) = icons.iter_mut().find(|i| i.hwnd == h && i.uid == u) {
                    let (l, t) = (origin.0 + (s.x * dpi) as i32, origin.1 + (s.y * dpi) as i32);
                    ic.place = windows::Win32::Foundation::RECT { left: l, top: t, right: l + (s.w * dpi) as i32, bottom: t + (s.h * dpi) as i32 };
                }
            }
        });
    }

    fn hover(&mut self, id: Option<u32>) {
        let id = id.filter(|&i| i >= ID_ICON);
        if id == self.hot {
            return;
        }
        let prev = self.hot.take();
        self.hot = id;
        match id {
            Some(new) => {
                let new_key = self.shown.get(new.wrapping_sub(ID_ICON) as usize).copied();
                if let Some((nh, _)) = new_key {
                    self.last_interacted = Some(nh);
                }
                // If the cursor only brushed past another icon while traveling from an icon (e.g. WeChat)
                // toward its unread-message popup, keep the previous icon in the grace window instead of
                // immediately firing NIN_POPUPCLOSE.
                if let Some(old) = prev {
                    if let Some(&(oh, ou)) = self.shown.get(old.wrapping_sub(ID_ICON) as usize) {
                        if new_key != Some((oh, ou)) && self.pending_close.is_none() {
                            self.pending_close = Some(((oh, ou), Instant::now()));
                        }
                    }
                }
                if let Some(((ph, pu), _)) = self.pending_close {
                    if new_key == Some((ph, pu)) {
                        self.pending_close = None;
                    }
                }
                self.with_icon(new, |ic| {
                    tray::send_mouse(ic, WM_MOUSEMOVE);
                    if ic.version >= 4 {
                        tray::send_mouse(ic, NIN_POPUPOPEN);
                    }
                });
            }
            None => {
                // Leaving the icon: defer NIN_POPUPCLOSE so the user can move the cursor onto an
                // app-owned hover popup (such as WeChat's new-message/ignore card) without it vanishing.
                if let Some(old) = prev {
                    if let Some(&(oh, ou)) = self.shown.get(old.wrapping_sub(ID_ICON) as usize) {
                        self.last_interacted = Some(oh);
                        self.pending_close = Some(((oh, ou), Instant::now()));
                    }
                }
            }
        }
    }

    fn press(&mut self, id: u32, _fx: f32) {
        self.with_icon(id, |ic| tray::send_mouse(ic, WM_LBUTTONDOWN));
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        if id < ID_ICON {
            return Cmd::None;
        }
        // Clear hover/pending close so we do not immediately dismiss a popup the app opens on click
        // (e.g. WeChat's unread-message card). If the app activates its main window, WM_ACTIVATE
        // closes this flyout automatically.
        self.hot = None;
        if let Some(&(h, _)) = self.shown.get(id.wrapping_sub(ID_ICON) as usize) {
            self.last_interacted = Some(h);
        }
        // Close any unrelated deferred popup only when clicking a different icon.
        if let Some(((ph, pu), _)) = self.pending_close.take() {
            if self.last_interacted != Some(ph) {
                self.close_popup_key(ph, pu);
            }
        }
        self.with_icon(id, |ic| {
            tray::send_mouse(ic, WM_LBUTTONUP);
            if ic.version >= 3 {
                tray::send_mouse(ic, NIN_SELECT);
            }
        });
        Cmd::None
    }

    fn right_click(&mut self, id: u32) -> Cmd {
        // the app's menu takes the foreground, which closes us anyway
        self.with_icon(id, |ic| {
            tray::send_mouse(ic, WM_RBUTTONDOWN);
            tray::send_mouse(ic, WM_RBUTTONUP);
            if ic.version >= 3 {
                tray::send_mouse(ic, WM_CONTEXTMENU);
            }
        });
        Cmd::None
    }
}
