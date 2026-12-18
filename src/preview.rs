use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::w;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetStockObject, InvalidateRect, LineTo, MoveToEx, RoundRect, SelectObject, SetBkMode,
    SetTextColor, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HBRUSH,
    HGDIOBJ, NULL_PEN, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_PREVIEW_POINTER: u32 = WM_APP + 55;
const WM_MOUSELEAVE: u32 = 0x02A3;
const MAX_CARDS: usize = 5;
/// Card width at 100 % scaling.
const CARD_W: i32 = 224;
/// Space between cards and around the grid at 100 % scaling.
const GAP: i32 = 8;
const PAD: i32 = 5;
/// Height of a card's title strip.
const TITLE_H: i32 = 24;
/// The per-card close button.
const CLOSE: i32 = 18;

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
    /// The whole card, border included.
    card: RECT,
    /// Where the thumbnail (or the fallback plate) is drawn.
    image: RECT,
    /// The card's own close button, top-right of the title strip.
    close: RECT,
    /// Generous hit-test target covering the close button and its surrounding title-strip corner.
    close_hit: RECT,
    title: String,
}

struct Preview {
    hwnd: HWND,
    dock: isize,
    key: String,
    cards: Vec<Card>,
    scale: f32,
    /// Card under the cursor, for the hover highlight.
    hover: Option<usize>,
    /// Card whose close button is under the cursor.
    hover_close: Option<usize>,
    /// Card whose close button was pressed on WM_LBUTTONDOWN.
    pressed_close: Option<usize>,
}

/// Show live DWM thumbnails for up to five source windows, one card each.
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
    let pad = (PAD as f32 * scale).round() as i32;
    let gap = (GAP as f32 * scale).round() as i32;
    let title_h = (TITLE_H as f32 * scale).round() as i32;
    let close_px = (CLOSE as f32 * scale).round() as i32;

    // Every listed window gets a card; only dead handles and duplicates are
    // dropped, so an app with several windows previews all of them.
    let mut sources: Vec<(isize, String)> = Vec::new();
    for (handle, title) in windows {
        if sources.len() == MAX_CARDS {
            break;
        }
        if sources.iter().any(|(h, _)| h == handle) {
            continue;
        }
        if !unsafe { IsWindow(HWND(*handle as *mut _)) }.as_bool() {
            continue;
        }
        sources.push((*handle, title.clone()));
    }
    if sources.is_empty() {
        return;
    }
    let count = sources.len() as i32;
    let available = (monitor.right - monitor.left - pad * 2).max(1);
    // total_w = n * card_w + (n - 1) * gap + pad * 2, narrowed until it fits.
    let fit_w = ((available - gap * (count - 1)) / count).max(80);
    let card_w = ((CARD_W as f32 * scale).round() as i32).clamp(80, fit_w);
    let image_h = ((card_w as f32) * 9.0 / 16.0).round() as i32;
    let card_h = title_h + image_h;
    let total_w = count * card_w + (count - 1) * gap + pad * 2;
    let total_h = pad * 2 + card_h;

    let mut x = ((anchor.left + anchor.right) / 2 - total_w / 2).clamp(
        monitor.left + 8,
        (monitor.right - total_w - 8).max(monitor.left + 8),
    );
    let mut y = anchor.top - total_h - 8;
    if y < monitor.top + 8 {
        y = (anchor.bottom + 8).min(monitor.bottom - total_h - 8);
    }
    if y < monitor.top + 8 {
        y = monitor.top + 8;
    }
    x = x.max(monitor.left + 8);

    let mut cards = Vec::with_capacity(count as usize);
    for (i, (source, title)) in sources.into_iter().enumerate() {
        let i = i as i32;
        let left = pad + i * (card_w + gap);
        let card = RECT {
            left,
            top: pad,
            right: left + card_w,
            bottom: pad + card_h,
        };
        let image = RECT {
            left: card.left,
            top: card.top + title_h,
            right: card.right,
            bottom: card.bottom,
        };
        let close_y = card.top + ((title_h - close_px) / 2).max(0);
        let close = RECT {
            left: card.right - close_px - 4,
            top: close_y,
            right: card.right - 4,
            bottom: (close_y + close_px).min(image.top),
        };
        let close_hit = RECT {
            left: (close.left - 6).max(card.left),
            top: card.top,
            right: card.right,
            bottom: image.top,
        };
        // A window can be listed yet not thumbnailable: an elevated window DWM
        // refuses, a minimized one whose source size is 0x0, or a hand-raised
        // thumbnail that fails to update. Keep the card and draw its icon and
        // title instead of dropping it, so hover stays predictable.
        let source = HWND(source as *mut _);
        let mut thumbnail = 0;
        if let Ok(handle) = unsafe { DwmRegisterThumbnail(hwnd, source) } {
            if let Ok(size) = unsafe { DwmQueryThumbnailSourceSize(handle) } {
                if size.cx > 0 && size.cy > 0 {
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
            icon: if thumbnail == 0 { window_icon(source) } else { 0 },
            card,
            image,
            close,
            close_hit,
            title,
        });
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
            scale,
            hover: None,
            hover_close: None,
            pressed_close: None,
        });
    });
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            total_w,
            total_h,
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
        crate::gfx::trim_working_set();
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

/// The preview's screen rect, in physical pixels, straight from the window.
pub fn window_rect() -> Option<RECT> {
    if !is_open() {
        return None;
    }
    let hwnd = HOST.load(Ordering::Acquire);
    if hwnd == 0 {
        return None;
    }
    let mut rect = RECT::default();
    unsafe { GetWindowRect(HWND(hwnd as *mut _), &mut rect).ok()? };
    Some(rect)
}

pub fn contains_cursor() -> bool {
    let Some(rect) = window_rect() else {
        return false;
    };
    unsafe {
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor).is_ok()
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
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut changed = false;
            STATE.with(|state| {
                if let Some(preview) = state.borrow_mut().as_mut() {
                    let hover = preview.cards.iter().position(|c| inside(c.card, x, y));
                    let hover_close = preview
                        .cards
                        .iter()
                        .position(|c| inside(c.close_hit, x, y));
                    if preview.hover != hover || preview.hover_close != hover_close {
                        preview.hover = hover;
                        preview.hover_close = hover_close;
                        changed = true;
                    }
                }
            });
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            // The dock watches the pointer to decide whether the preview stays up.
            notify_dock();
        }
        WM_MOUSELEAVE => {
            let mut changed = false;
            STATE.with(|state| {
                if let Some(preview) = state.borrow_mut().as_mut() {
                    if preview.hover.is_some() || preview.hover_close.is_some() {
                        preview.hover = None;
                        preview.hover_close = None;
                        changed = true;
                    }
                }
            });
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            notify_dock();
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            STATE.with(|state| {
                if let Some(preview) = state.borrow_mut().as_mut() {
                    preview.pressed_close = preview
                        .cards
                        .iter()
                        .position(|c| inside(c.close_hit, x, y));
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut action = None;
            STATE.with(|state| {
                let mut state = state.borrow_mut();
                let Some(preview) = state.as_mut() else {
                    return;
                };
                let pressed_close = preview.pressed_close.take();
                for (idx, card) in preview.cards.iter().enumerate() {
                    let hit_close = inside(card.close_hit, x, y)
                        || (msg == WM_LBUTTONUP && pressed_close == Some(idx) && inside(card.card, x, y));
                    if hit_close || (msg == WM_MBUTTONUP && inside(card.card, x, y)) {
                        action = Some((card.hwnd, true));
                        return;
                    }
                }
                if let Some(card) = preview.cards.iter().find(|c| inside(c.card, x, y)) {
                    action = Some((card.hwnd, false));
                }
            });
            if let Some((target, close_target)) = action {
                if target != 0 && IsWindow(HWND(target as *mut _)).as_bool() {
                    let target = HWND(target as *mut _);
                    if close_target {
                        crate::shell::close(target);
                    } else {
                        if IsIconic(target).as_bool() {
                            // ShowWindowAsync: a plain ShowWindow waits until the app answers, and a
                            // busy app would take MacDock's UI thread with it
                            let _ = ShowWindowAsync(target, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(target);
                    }
                }
                hide();
                return LRESULT(0);
            }
            // A click anywhere else just dismisses the preview.
            hide();
            return LRESULT(0);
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

fn inside(rect: RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

/// Wake the owning dock so it re-evaluates the keep-alive union.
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

fn fill(hdc: windows::Win32::Graphics::Gdi::HDC, rect: &RECT, color: u32) {
    let brush = unsafe { CreateSolidBrush(COLORREF(color)) };
    if brush.0.is_null() {
        return;
    }
    unsafe {
        let _ = FillRect(hdc, rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

unsafe fn fill_round(hdc: windows::Win32::Graphics::Gdi::HDC, rect: &RECT, radius: i32, color: u32) {
    let brush = CreateSolidBrush(COLORREF(color));
    if brush.0.is_null() {
        return;
    }
    let old_brush = SelectObject(hdc, HGDIOBJ(brush.0));
    let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
    let _ = RoundRect(hdc, rect.left, rect.top, rect.right + 1, rect.bottom + 1, radius, radius);
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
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
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            fill(hdc, &client, 0x001E1E1E);
            let _ = SetBkMode(hdc, TRANSPARENT);
            let card_r = (10.0 * preview.scale).round().max(6.0) as i32;
            for (i, card) in preview.cards.iter().enumerate() {
                let hovered = preview.hover == Some(i);
                // Borderless rounded card highlight on hover (pure GDI, zero extra buffers).
                if hovered {
                    fill_round(hdc, &card.card, card_r, 0x002C2C2C);
                }
                if card.fallback {
                    fill_round(hdc, &card.image, (8.0 * preview.scale).round().max(4.0) as i32, 0x00262626);
                    if card.icon != 0 {
                        let card_w = card.image.right - card.image.left;
                        let card_h = card.image.bottom - card.image.top;
                        let px = ((card_h.min(card_w) as f32 * 0.34).round() as i32).clamp(20, 72);
                        let cx = card.image.left + card_w / 2;
                        let cy = card.image.top + card_h / 2;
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
                }
                // Header strip above the thumbnail: title on the left, rounded close pill on the right.
                let mut title: Vec<u16> = card.title.encode_utf16().collect();
                let mut title_rect = RECT {
                    left: card.card.left + 8,
                    top: card.card.top,
                    right: (card.close.left - 4).max(card.card.left + 8),
                    bottom: card.image.top,
                };
                let _ = SetTextColor(hdc, COLORREF(0x00ECECEC));
                let _ = DrawTextW(
                    hdc,
                    &mut title,
                    &mut title_rect,
                    DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                let close_hot = preview.hover_close == Some(i);
                let close_w = card.close.right - card.close.left;
                fill_round(hdc, &card.close, close_w, if close_hot { 0x003838D4 } else { 0x00343434 });
                let stroke_w = (1.5 * preview.scale).round().max(1.0) as i32;
                let pen = CreatePen(PS_SOLID, stroke_w, COLORREF(0x00FFFFFF));
                if !pen.0.is_null() {
                    let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
                    let cx = (card.close.left + card.close.right) / 2;
                    let cy = (card.close.top + card.close.bottom) / 2;
                    let arm = (close_w as f32 * 0.24).round().max(3.0) as i32;
                    let _ = MoveToEx(hdc, cx - arm, cy - arm, None);
                    let _ = LineTo(hdc, cx + arm + 1, cy + arm + 1);
                    let _ = MoveToEx(hdc, cx + arm, cy - arm, None);
                    let _ = LineTo(hdc, cx - arm - 1, cy + arm + 1);
                    SelectObject(hdc, old_pen);
                    let _ = DeleteObject(HGDIOBJ(pen.0));
                }
            }
        }
    });
    let _ = EndPaint(hwnd, &ps);
}
