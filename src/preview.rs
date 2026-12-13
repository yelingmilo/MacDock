use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::w;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect,
    SetBkMode, SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    HBRUSH, HGDIOBJ, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_PREVIEW_POINTER: u32 = WM_APP + 55;
const WM_MOUSELEAVE: u32 = 0x02A3;
const MAX_CARDS: usize = 5;
const HEADER: i32 = 44;
const CARD_W: i32 = 224;
const IMAGE_H: i32 = 126;
const GAP: i32 = 12;
const MARGIN: i32 = 14;
const CLOSE_SIZE: i32 = 28;

static HOST: AtomicIsize = AtomicIsize::new(0);
thread_local! {
    static STATE: RefCell<Option<Preview>> = const { RefCell::new(None) };
}

struct Card {
    hwnd: isize,
    /// DWM thumbnail handle, or 0 for a fallback card.
    thumbnail: isize,
    /// The source cannot be thumbnailed (elevated, minimized with no client, or a
    /// window DWM refuses); the card is drawn from its icon and title instead.
    fallback: bool,
    /// The source's icon, borrowed from `WM_GETICON`/the class (never destroyed).
    icon: isize,
    bounds: RECT,
    title: String,
}

struct Preview {
    hwnd: HWND,
    dock: isize,
    key: String,
    cards: Vec<Card>,
    rect: RECT,
    close: RECT,
    header: i32,
    margin: i32,
    scale: f32,
}

/// Show live DWM thumbnails for up to five source windows.
pub fn show(
    key: &str,
    windows: &[(isize, String)],
    anchor: RECT,
    monitor: RECT,
    scale: f32,
    dock: isize,
) {
    if windows.is_empty() {
        return;
    }
    let hwnd = ensure_window();
    if hwnd.0.is_null() {
        return;
    }
    hide();
    let scale = scale.max(0.75);
    let margin = (MARGIN as f32 * scale).round() as i32;
    let gap = (GAP as f32 * scale).round() as i32;
    let header = (HEADER as f32 * scale).round() as i32;
    let card_w = (CARD_W as f32 * scale).round() as i32;
    let image_h = (IMAGE_H as f32 * scale).round() as i32;
    let close_size = (CLOSE_SIZE as f32 * scale).round() as i32;
    let available_w = (monitor.right - monitor.left - margin * 2).max(1);
    let max_fit = ((available_w + gap) / (100 + gap)).max(1) as usize;
    let count = windows.len().min(MAX_CARDS).min(max_fit);
    let card_w =
        card_w.min(((available_w - margin * 2 - gap * (count as i32 - 1)) / count as i32).max(80));
    let width = margin * 2 + count as i32 * card_w + (count as i32 - 1) * gap;
    let height = header + image_h + margin;
    let mut x = ((anchor.left + anchor.right) / 2 - width / 2).clamp(
        monitor.left + 8,
        (monitor.right - width - 8).max(monitor.left + 8),
    );
    let mut y = anchor.top - height - (8.0 * scale).round() as i32;
    if y < monitor.top + 8 {
        y = (anchor.bottom + (8.0 * scale).round() as i32).min(monitor.bottom - height - 8);
    }
    x = x.max(monitor.left + 8);
    let rect = RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    };
    let close = RECT {
        left: width - margin - close_size,
        top: (header - close_size) / 2,
        right: width - margin,
        bottom: (header + close_size) / 2,
    };
    let mut cards = Vec::new();
    for (i, (source, title)) in windows.iter().take(count).enumerate() {
        let source = HWND(*source as *mut _);
        if !unsafe { IsWindow(source) }.as_bool() {
            continue;
        }
        let left = margin + i as i32 * (card_w + gap);
        let bounds = RECT {
            left,
            top: header,
            right: left + card_w,
            bottom: header + image_h,
        };
        // A window can be listed yet not thumbnailable: an elevated window DWM
        // refuses, a minimized one whose source size is 0x0, or a hand-raised
        // thumbnail that fails to update. Keep the card and draw the icon and
        // title instead of dropping it, so hover stays predictable.
        let mut thumbnail = 0;
        if let Ok(handle) = unsafe { DwmRegisterThumbnail(hwnd, source) } {
            if let Ok(size) = unsafe { DwmQueryThumbnailSourceSize(handle) } {
                if size.cx > 0 && size.cy > 0 {
                    let inset = (8.0 * scale).round() as i32;
                    let inner_w = (card_w - inset * 2).max(1);
                    let inner_h = (image_h - inset * 2).max(1);
                    let factor =
                        (inner_w as f64 / size.cx as f64).min(inner_h as f64 / size.cy as f64);
                    let draw_w = (size.cx as f64 * factor).round() as i32;
                    let draw_h = (size.cy as f64 * factor).round() as i32;
                    let image = RECT {
                        left: left + (card_w - draw_w) / 2,
                        top: header + (image_h - draw_h) / 2,
                        right: left + (card_w + draw_w) / 2,
                        bottom: header + (image_h + draw_h) / 2,
                    };
                    let props = DWM_THUMBNAIL_PROPERTIES {
                        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                        rcDestination: image,
                        opacity: 255,
                        fVisible: BOOL(1),
                        fSourceClientAreaOnly: BOOL(0),
                        ..Default::default()
                    };
                    if unsafe { DwmUpdateThumbnailProperties(handle, &props) }.is_ok() {
                        thumbnail = handle;
                    }
                }
            }
            if thumbnail == 0 {
                unsafe {
                    let _ = DwmUnregisterThumbnail(handle);
                }
            }
        }
        cards.push(Card {
            hwnd: source.0 as isize,
            thumbnail,
            fallback: thumbnail == 0,
            icon: if thumbnail == 0 {
                window_icon(source)
            } else {
                0
            },
            bounds,
            title: title.clone(),
        });
    }
    if cards.is_empty() {
        return;
    }

    let corner = DWMWCP_ROUND;
    let backdrop = DWMSBT_TRANSIENTWINDOW;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            std::mem::size_of_val(&backdrop) as u32,
        );
    }
    STATE.with(|state| {
        *state.borrow_mut() = Some(Preview {
            hwnd,
            dock,
            key: key.to_owned(),
            cards,
            rect,
            close,
            header,
            margin,
            scale,
        });
    });
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = InvalidateRect(hwnd, None, true);
    }
}

pub fn hide() {
    let preview = STATE.with(|state| state.borrow_mut().take());
    if let Some(preview) = preview {
        unsafe {
            for card in preview.cards {
                if card.thumbnail != 0 {
                    let _ = DwmUnregisterThumbnail(card.thumbnail);
                }
            }
            let _ = ShowWindow(preview.hwnd, SW_HIDE);
            let _ = PostMessageW(
                HWND(preview.dock as *mut _),
                WM_PREVIEW_POINTER,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

pub fn hide_for(dock: isize) {
    let belongs = STATE.with(|state| state.borrow().as_ref().is_some_and(|p| p.dock == dock));
    if belongs {
        hide();
    }
}

pub fn is_open() -> bool {
    STATE.with(|state| state.borrow().is_some())
}

pub fn open_for(key: &str) -> bool {
    STATE.with(|state| state.borrow().as_ref().is_some_and(|p| p.key == key))
}

pub fn owner_key() -> Option<String> {
    STATE.with(|state| state.borrow().as_ref().map(|p| p.key.clone()))
}

pub fn rect() -> Option<RECT> {
    STATE.with(|state| state.borrow().as_ref().map(|p| p.rect))
}

pub fn contains_cursor() -> bool {
    let hwnd = HOST.load(Ordering::Acquire);
    if hwnd == 0 || !is_open() {
        return false;
    }
    unsafe {
        let mut cursor = POINT::default();
        let mut rect = RECT::default();
        GetCursorPos(&mut cursor).is_ok()
            && GetWindowRect(HWND(hwnd as *mut _), &mut rect).is_ok()
            && cursor.x >= rect.left
            && cursor.x < rect.right
            && cursor.y >= rect.top
            && cursor.y < rect.bottom
    }
}

fn ensure_window() -> HWND {
    let existing = HOST.load(Ordering::Acquire);
    if existing != 0 {
        return HWND(existing as *mut _);
    }
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("MacDockLivePreview");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class,
            w!("MacDock Preview"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            HWND::default(),
            HMENU::default(),
            instance,
            None,
        ) else {
            return HWND::default();
        };
        HOST.store(hwnd.0 as isize, Ordering::Release);
        hwnd
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut track);
            notify_dock();
        }
        WM_MOUSELEAVE => notify_dock(),
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut action = None;
            STATE.with(|state| {
                let state = state.borrow();
                let Some(preview) = state.as_ref() else {
                    return;
                };
                if msg == WM_LBUTTONUP && inside(preview.close, x, y) {
                    action = Some((0isize, true));
                } else if let Some(card) = preview.cards.iter().find(|c| inside(c.bounds, x, y)) {
                    // A fallback card carries its own × in the top-right corner;
                    // a left click there closes the source window.
                    let spot = ((16.0 * preview.scale).round() as i32).max(12);
                    let card_close = card.fallback
                        && x >= card.bounds.right - spot - 8
                        && y <= card.bounds.top + spot + 8;
                    action = Some((card.hwnd, msg == WM_MBUTTONUP || card_close));
                }
            });
            if let Some((target, close_target)) = action {
                if target != 0 && IsWindow(HWND(target as *mut _)).as_bool() {
                    if close_target {
                        let _ =
                            PostMessageW(HWND(target as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
                    } else {
                        let target = HWND(target as *mut _);
                        if IsIconic(target).as_bool() {
                            let _ = ShowWindow(target, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(target);
                    }
                }
                hide();
                return LRESULT(0);
            }
        }
        WM_PAINT => {
            paint(hwnd);
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

fn notify_dock() {
    STATE.with(|state| {
        if let Some(preview) = state.borrow().as_ref() {
            unsafe {
                let _ = PostMessageW(
                    HWND(preview.dock as *mut _),
                    WM_PREVIEW_POINTER,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    });
}

fn inside(rect: RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

/// The icon a window shows in the taskbar: asked of the window first, then its
/// class, then the generic application icon. These handles are borrowed from
/// the source process or shared, so they are never destroyed here.
fn window_icon(hwnd: HWND) -> isize {
    unsafe {
        let mut icon = 0usize;
        for which in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            icon = 0;
            let sent = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(which as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                120,
                Some(&mut icon),
            );
            if sent.0 == 0 {
                // Hung or elevated: asking again only adds another timeout;
                // the class icon below costs nothing.
                break;
            }
            if icon != 0 {
                return icon as isize;
            }
        }
        let big = GetClassLongPtrW(hwnd, GCLP_HICON);
        if big != 0 {
            return big as isize;
        }
        let small = GetClassLongPtrW(hwnd, GCLP_HICONSM);
        if small != 0 {
            return small as isize;
        }
        LoadIconW(None, IDI_APPLICATION).map_or(0, |i| i.0 as isize)
    }
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    STATE.with(|state| {
        let state = state.borrow();
        let Some(preview) = state.as_ref() else {
            return;
        };
        unsafe {
            let _ = SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x00F2F2F2));
            let mut title: Vec<u16> = preview.cards.first().map_or_else(
                || "Window Preview".encode_utf16().collect(),
                |c| c.title.encode_utf16().collect(),
            );
            let mut title_rect = RECT {
                left: preview.margin,
                top: 0,
                right: preview.close.left - 4,
                bottom: preview.header,
            };
            let _ = DrawTextW(
                hdc,
                &mut title,
                &mut title_rect,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let mut close: Vec<u16> = "×".encode_utf16().collect();
            let mut close_rect = preview.close;
            let _ = DrawTextW(
                hdc,
                &mut close,
                &mut close_rect,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            // Cards whose source cannot be thumbnailed are drawn here: a 16:9
            // plate with the app icon, its title, and a close × in the corner.
            for card in preview.cards.iter().filter(|c| c.fallback) {
                let card_w = card.bounds.right - card.bounds.left;
                let card_h = card.bounds.bottom - card.bounds.top;
                let plate = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00262626));
                if !plate.0.is_null() {
                    let _ = FillRect(hdc, &card.bounds, plate);
                    let _ = DeleteObject(HGDIOBJ(plate.0));
                }
                if card.icon != 0 {
                    let px = ((card_h.min(card_w) as f32 * 0.38).round() as i32).clamp(20, 64);
                    let cx = card.bounds.left + card_w / 2;
                    let cy = card.bounds.top + card_h / 2 - (card_h as f32 * 0.10) as i32;
                    let _ = DrawIconEx(
                        hdc,
                        cx - px / 2,
                        cy - px / 2,
                        HICON(card.icon as *mut _),
                        px,
                        px,
                        0,
                        HBRUSH::default(),
                        DI_NORMAL,
                    );
                }
                let mut title: Vec<u16> = card.title.encode_utf16().collect();
                let mut title_rect = RECT {
                    left: card.bounds.left + 8,
                    top: card.bounds.bottom - (card_h / 3).max(18),
                    right: card.bounds.right - 8,
                    bottom: card.bounds.bottom - 5,
                };
                let _ = DrawTextW(
                    hdc,
                    &mut title,
                    &mut title_rect,
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                let spot = ((16.0 * preview.scale).round() as i32).max(12);
                let mut mark: Vec<u16> = "×".encode_utf16().collect();
                let mut mark_rect = RECT {
                    left: card.bounds.right - spot - 8,
                    top: card.bounds.top + 8,
                    right: card.bounds.right - 8,
                    bottom: card.bounds.top + 8 + spot,
                };
                let _ = DrawTextW(
                    hdc,
                    &mut mark,
                    &mut mark_rect,
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                );
            }
        }
    });
    let _ = EndPaint(hwnd, &ps);
}
