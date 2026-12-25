//! Notification Center flyout for the top menu bar: displays recent Windows Action Center toasts
//! (WeChat, QQ, system notifications, etc.) with per-item dismiss and a batch "Clear All" button.

use std::time::{Duration, Instant};

use crate::badges::{self, ToastItem};
use crate::flyout::{white, Cmd, Content, Ui, ACCENT4};

const W: f32 = 336.0;
const ID_CLEAR_ALL: u32 = 1;
const ID_OPEN_SYS: u32 = 2;
const ID_REFRESH: u32 = 3;
const ID_DISMISS_BASE: u32 = 100;
const ID_ITEM_BASE: u32 = 300;
const MAX_ITEMS: usize = 10;

pub struct NotifFly {
    items: Vec<ToastItem>,
    last_refresh: Instant,
    scroll: usize,
}

impl NotifFly {
    pub fn new() -> NotifFly {
        NotifFly {
            items: badges::notifications(MAX_ITEMS * 2),
            last_refresh: Instant::now(),
            scroll: 0,
        }
    }

    fn reload(&mut self) {
        self.items = badges::notifications(MAX_ITEMS * 2);
        self.last_refresh = Instant::now();
        if self.scroll >= self.items.len() {
            self.scroll = 0;
        }
    }
}

impl Content for NotifFly {
    fn width(&self) -> f32 {
        W + 2.0 * 14.0 + 2.0 * 13.0
    }

    fn period_ms(&self) -> u32 {
        2500
    }

    fn tick(&mut self) {
        if self.last_refresh.elapsed() >= Duration::from_millis(2400) {
            self.reload();
        }
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let w = ui.w;
        let zh = crate::i18n::is_zh();
        let mut y = 2.0;

        // Header: title + count + Clear All button
        let title = if zh {
            if self.items.is_empty() { "通知中心".to_string() } else { format!("通知中心 ({})", self.items.len()) }
        } else if self.items.is_empty() {
            "Notifications".to_string()
        } else {
            format!("Notifications ({})", self.items.len())
        };
        ui.text_mid(4.0, y + 13.0, &title, 14.0, 600, white(0xF5), w - 110.0);

        // Refresh small icon button
        let rx = w - 98.0;
        if ui.hit(ID_REFRESH, rx, y + 1.0, 24.0, 24.0) {
            ui.fill(rx, y + 1.0, 24.0, 24.0, 7.0, white(0x22));
        }
        ui.glyph(rx + 12.0, y + 13.0, '\u{E72C}', 11.0, white(0xCC));

        // Batch "Clear All" pill button
        let clear_lbl = if zh { "全部清空" } else { "Clear All" };
        let cw = (ui.text_w(clear_lbl, 11.5, 600) + 16.0).max(66.0);
        let cx = w - cw;
        let has_items = !self.items.is_empty();
        let hov_clear = ui.hit(ID_CLEAR_ALL, cx, y + 1.0, cw, 24.0);
        let clear_bg = if !has_items {
            white(0x10)
        } else if hov_clear {
            (255, 92, 92, 0xCC)
        } else {
            (255, 82, 82, 0x55)
        };
        ui.fill(cx, y + 1.0, cw, 24.0, 12.0, clear_bg);
        let clw = ui.text_w(clear_lbl, 11.5, 600);
        ui.text_mid(
            cx + (cw - clw) / 2.0,
            y + 13.0,
            clear_lbl,
            11.5,
            600,
            if has_items { white(0xFF) } else { white(0x60) },
            0.0,
        );

        y += 32.0;
        ui.divider(y);
        y += 8.0;

        if self.items.is_empty() {
            let empty_msg = if zh { "暂无新通知" } else { "No new notifications" };
            let sub_msg = if zh { "微信、系统和其他应用的消息会显示在这里" } else { "System, WeChat, and app alerts appear here" };
            ui.glyph(w / 2.0, y + 26.0, '\u{EA8F}', 22.0, white(0x55));
            let ew = ui.text_w(empty_msg, 13.0, 600);
            ui.text_mid((w - ew) / 2.0, y + 54.0, empty_msg, 13.0, 600, white(0xAA), 0.0);
            let sw = ui.text_w(sub_msg, 11.0, 400);
            ui.text_mid(((w - sw) / 2.0).max(4.0), y + 72.0, sub_msg, 11.0, 400, white(0x70), w - 8.0);
            y += 92.0;
        } else {
            let visible = self.items.len().min(MAX_ITEMS);
            for (idx, item) in self.items.iter().take(visible).enumerate() {
                let has_body = !item.body.is_empty();
                let card_h = if has_body { 62.0 } else { 46.0 };
                let card_hov = ui.hit(ID_ITEM_BASE + idx as u32, 0.0, y, w - 26.0, card_h);
                ui.fill(0.0, y, w, card_h, 10.0, if card_hov { white(0x26) } else { white(0x16) });

                // Accent pill dot for app badge
                let dot_col = if item.app_id.to_lowercase().contains("wechat") || item.app_id.to_lowercase().contains("weixin") {
                    (7, 193, 96, 0xFF) // WeChat green
                } else {
                    ACCENT4
                };
                ui.circle(12.0, y + 14.0, 3.8, dot_col);

                // App name + relative time
                ui.text_mid(21.0, y + 14.0, &item.app_name, 11.0, 600, white(0xB8), w - 115.0);
                let time_s = badges::format_relative_time(item.arrival_ft);
                let tw = ui.text_w(&time_s, 10.5, 400);
                ui.text_mid(w - 28.0 - tw, y + 14.0, &time_s, 10.5, 400, white(0x7A), 0.0);

                // Dismiss single item button (×)
                let dx = w - 24.0;
                if ui.hit(ID_DISMISS_BASE + idx as u32, dx, y + 4.0, 20.0, 20.0) {
                    ui.fill(dx, y + 4.0, 20.0, 20.0, 10.0, white(0x30));
                }
                ui.glyph(dx + 10.0, y + 14.0, '\u{E711}', 8.5, white(0xB0));

                // Title & body
                ui.text_mid(12.0, y + 32.0, &item.title, 12.5, 600, white(0xF5), w - 24.0);
                if has_body {
                    ui.text_mid(12.0, y + 49.0, &item.body, 11.5, 400, white(0xB8), w - 24.0);
                }

                y += card_h + 6.0;
            }
            if self.items.len() > MAX_ITEMS {
                let more = if zh {
                    format!("还有 {} 条通知…", self.items.len() - MAX_ITEMS)
                } else {
                    format!("{} more notifications…", self.items.len() - MAX_ITEMS)
                };
                let mw = ui.text_w(&more, 11.0, 400);
                ui.text_mid((w - mw) / 2.0, y + 8.0, &more, 11.0, 400, white(0x88), 0.0);
                y += 20.0;
            }
        }

        ui.divider(y + 2.0);
        y += 8.0;
        ui.row(ID_OPEN_SYS, 0.0, y, w, 28.0);
        let sys_lbl = if zh { "打开 Windows 通知中心…" } else { "Open Windows Action Center…" };
        ui.text_mid(8.0, y + 14.0, sys_lbl, 12.5, 400, white(0xE0), w - 16.0);
        y + 30.0
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            ID_CLEAR_ALL => {
                if !self.items.is_empty() {
                    badges::clear_all_notifications();
                    self.items.clear();
                }
                Cmd::None
            }
            ID_REFRESH => {
                self.reload();
                Cmd::None
            }
            ID_OPEN_SYS => Cmd::Launch("ms-actioncenter:".into()),
            id if id >= ID_DISMISS_BASE && id < ID_ITEM_BASE => {
                let idx = (id - ID_DISMISS_BASE) as usize;
                if let Some(item) = self.items.get(idx) {
                    badges::dismiss_one(item.id);
                    self.items.remove(idx);
                }
                Cmd::None
            }
            id if id >= ID_ITEM_BASE => {
                let idx = (id - ID_ITEM_BASE) as usize;
                if let Some(item) = self.items.get(idx) {
                    if focus_notification_app(&item.app_id, &item.app_name) {
                        return Cmd::Close;
                    }
                }
                Cmd::Launch("ms-actioncenter:".into())
            }
            _ => Cmd::None,
        }
    }
}

/// Try to restore and focus a running top-level window matching the notification's app (e.g. WeChat, QQ).
fn focus_notification_app(app_id: &str, app_name: &str) -> bool {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    let id_low = app_id.to_ascii_lowercase();
    let name_low = app_name.to_ascii_lowercase();
    let mut keys: Vec<String> = Vec::new();
    if id_low.contains("wechat") || id_low.contains("weixin") || name_low.contains("微信") || name_low.contains("wechat") {
        keys.push("wechat".into());
        keys.push("weixin".into());
    } else if id_low.contains("qq") || name_low == "qq" {
        keys.push("qq.exe".into());
    } else if !name_low.is_empty() {
        keys.push(name_low);
    }
    if keys.is_empty() {
        return false;
    }

    struct Ctx {
        keys: Vec<String>,
        shell: crate::shell::Shell,
        found: Option<(HWND, u32)>,
    }
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        if !IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() {
            return true.into();
        }
        let pid = crate::shell::window_pid(h);
        if pid == 0 {
            return true.into();
        }
        let Some(exe) = ctx.shell.process_info(pid).0 else {
            return true.into();
        };
        let exe_low = exe.rsplit(['\\', '/']).next().unwrap_or(&exe).to_ascii_lowercase();
        if ctx.keys.iter().any(|k| exe_low.contains(k.as_str())) {
            let mut r = windows::Win32::Foundation::RECT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(h, &mut r);
            if IsIconic(h).as_bool() || (r.right - r.left >= 300 && r.bottom - r.top >= 200) {
                ctx.found = Some((h, pid));
                return false.into();
            }
        }
        true.into()
    }

    let mut ctx = Ctx { keys, shell: crate::shell::Shell::default(), found: None };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
        if let Some((h, pid)) = ctx.found {
            let _ = AllowSetForegroundWindow(pid);
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            } else {
                let _ = ShowWindow(h, SW_SHOW);
            }
            let _ = SetForegroundWindow(h);
            return true;
        }
    }
    false
}
