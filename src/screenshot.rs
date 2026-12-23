//! Global middle-click screenshot + PixPin-style annotation editor & Pin-to-Screen.
//!
//! - Lightweight `WH_MOUSE_LL` hook on a dedicated thread intercepts middle-click and posts
//!   `WM_HOTKEY` (`HOTKEY_ID = 3`) to the main thread.
//! - Idle RAM overhead: 0 MB (no buffers allocated until capture starts; all full-screen bitmaps
//!   are dropped immediately on finish/cancel followed by `gfx::trim_working_set()`).
//! - Editor features (inspired by PixPin):
//!   - Virtual-screen capture, dim mask, drag-to-select, 8 resize handles, W×H pill, pixel loupe
//!   - Annotation tools: Rectangle, Ellipse, Arrow, Freehand Brush, Mosaic (pixelate),
//!     Numbered Step badges (①②③), and inline Text
//!   - Color swatches, stroke width selector, Undo/Redo (Ctrl+Z / Ctrl+Y)
//!   - Copy to clipboard (CF_DIB, Ctrl+C / Enter / double-click), Save PNG (Ctrl+S),
//!     and Pin to Screen (floating topmost window with drag, wheel-zoom, Ctrl+wheel opacity,
//!     right-click menu, Esc/double-click close).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tiny_skia::{
    Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint,
    Rect, Stroke, Transform,
};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFOHEADER, BI_RGB,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

pub const HOTKEY_ID: usize = 3;
const CF_DIB: u32 = 8;

static ON: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);
static CAPTURING: AtomicBool = AtomicBool::new(false);
static MAIN_THREAD: AtomicU32 = AtomicU32::new(0);
static LAST_MS: AtomicU64 = AtomicU64::new(0);

/// Call on the main thread at startup and whenever the setting changes.
pub fn set(on: bool) {
    ON.store(on, Ordering::Relaxed);
    if !on || INSTALLED.swap(true, Ordering::Relaxed) {
        return;
    }
    MAIN_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    let _ = std::thread::Builder::new().name("shot-hook".into()).spawn(|| unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let Ok(hook) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hinst, 0) else {
            INSTALLED.store(false, Ordering::Relaxed);
            return;
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
    });
}

/// Pause while a fullscreen game/app is in the foreground.
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code < 0 || !ON.load(Ordering::Relaxed) || PAUSED.load(Ordering::Relaxed) {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }
    let msg = wp.0 as u32;
    if msg != WM_MBUTTONDOWN && msg != WM_MBUTTONUP {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }
    let m = &*(lp.0 as *const MSLLHOOKSTRUCT);
    if m.flags & LLMHF_INJECTED != 0 {
        return CallNextHookEx(HHOOK::default(), code, wp, lp);
    }
    if msg == WM_MBUTTONUP {
        let now = now_ms();
        let prev = LAST_MS.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= 350
            && LAST_MS
                .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let _ = PostThreadMessageW(
                MAIN_THREAD.load(Ordering::Relaxed),
                WM_HOTKEY,
                WPARAM(HOTKEY_ID),
                LPARAM(0),
            );
        }
    }
    LRESULT(1)
}

// =========================================================================
// Capture + PixPin-style Editor Overlay
// =========================================================================

struct CaptureGuard;
impl Drop for CaptureGuard {
    fn drop(&mut self) {
        CAPTURING.store(false, Ordering::SeqCst);
        gfx::trim_working_set();
    }
}

/// Launches the full-screen PixPin-style capture & annotation overlay on a dedicated thread.
pub fn start_capture() {
    if CAPTURING.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new().name("shot-overlay".into()).spawn(|| {
        let _guard = CaptureGuard;
        run_overlay();
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Rect,
    Ellipse,
    Arrow,
    Brush,
    Mosaic,
    Step,
    Text,
}

#[derive(Clone)]
enum Shape {
    Rect { x0: f32, y0: f32, x1: f32, y1: f32, col: (u8, u8, u8), width: f32 },
    Ellipse { x0: f32, y0: f32, x1: f32, y1: f32, col: (u8, u8, u8), width: f32 },
    Arrow { x0: f32, y0: f32, x1: f32, y1: f32, col: (u8, u8, u8), width: f32 },
    Brush { pts: Vec<(f32, f32)>, col: (u8, u8, u8), width: f32 },
    Mosaic { pts: Vec<(f32, f32)>, size: f32 },
    Step { x: f32, y: f32, num: u32, col: (u8, u8, u8) },
    Text { x: f32, y: f32, text: String, col: (u8, u8, u8), size: f32 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SelRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl SelRect {
    fn from_pts(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        let l = x0.min(x1);
        let t = y0.min(y1);
        Self { x: l, y: t, w: (x0 - x1).abs(), h: (y0 - y1).abs() }
    }
    fn right(&self) -> i32 { self.x + self.w }
    fn bottom(&self) -> i32 { self.y + self.h }
    fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    Selecting(i32, i32),
    Moving(i32, i32, SelRect),
    Resizing(u8, SelRect), // handle 0..8
    Drawing,
}

#[derive(Clone, Copy)]
struct Btn {
    id: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

const PALETTE: [(u8, u8, u8); 6] = [
    (255, 59, 48),  // Red
    (255, 149, 0),  // Orange
    (255, 204, 0),  // Yellow
    (52, 199, 89),  // Green
    (10, 132, 255), // Blue
    (255, 255, 255),// White
];

const ID_T_RECT: u32 = 1;
const ID_T_ELLIPSE: u32 = 2;
const ID_T_ARROW: u32 = 3;
const ID_T_BRUSH: u32 = 4;
const ID_T_MOSAIC: u32 = 5;
const ID_T_STEP: u32 = 6;
const ID_T_TEXT: u32 = 7;
const ID_UNDO: u32 = 10;
const ID_REDO: u32 = 11;
const ID_PIN: u32 = 12;
const ID_SAVE: u32 = 13;
const ID_COPY: u32 = 14;
const ID_CLOSE: u32 = 15;
const ID_COL_BASE: u32 = 20; // 20..26
const ID_W_BASE: u32 = 30;   // 30..33

struct OverlayState {
    hwnd: HWND,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
    shot: Pixmap,
    surface: Option<Surface>,
    mouse: (i32, i32),
    sel: Option<SelRect>,
    drag: DragMode,
    tool: Tool,
    color_idx: usize,
    width_idx: usize,
    shapes: Vec<Shape>,
    redo: Vec<Shape>,
    active_shape: Option<Shape>,
    typing: Option<(f32, f32, String)>,
    next_step: u32,
    btns: Vec<Btn>,
    hover_btn: Option<u32>,
}

thread_local! {
    static OVERLAY: RefCell<Option<OverlayState>> = const { RefCell::new(None) };
}

fn bgra(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(b, g, r, a)
}

fn stroke_width(idx: usize) -> f32 {
    match idx {
        0 => 2.5,
        1 => 4.5,
        _ => 7.5,
    }
}

impl OverlayState {
    fn handles(&self, s: SelRect) -> [(i32, i32); 8] {
        let mx = s.x + s.w / 2;
        let my = s.y + s.h / 2;
        [
            (s.x, s.y),
            (mx, s.y),
            (s.right(), s.y),
            (s.right(), my),
            (s.right(), s.bottom()),
            (mx, s.bottom()),
            (s.x, s.bottom()),
            (s.x, my),
        ]
    }

    fn hit_handle(&self, s: SelRect, px: i32, py: i32) -> Option<u8> {
        for (i, (hx, hy)) in self.handles(s).iter().enumerate() {
            if (px - hx).abs() <= 7 && (py - hy).abs() <= 7 {
                return Some(i as u8);
            }
        }
        None
    }

    fn commit_typing(&mut self) {
        if let Some((x, y, text)) = self.typing.take() {
            if !text.trim().is_empty() {
                self.shapes.push(Shape::Text {
                    x,
                    y,
                    text,
                    col: PALETTE[self.color_idx],
                    size: 16.0 + self.width_idx as f32 * 5.0,
                });
                self.redo.clear();
            }
        }
    }

    fn draw_shape(pm: &mut tiny_skia::PixmapMut, src: &Pixmap, shape: &Shape, ox: f32, oy: f32) {
        match shape {
            Shape::Rect { x0, y0, x1, y1, col, width } => {
                let (l, t) = (x0.min(*x1) - ox, y0.min(*y1) - oy);
                let (w, h) = ((x0 - x1).abs().max(1.0), (y0 - y1).abs().max(1.0));
                if let Some(p) = gfx::rrect(l, t, w, h, 2.0) {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(bgra(col.0, col.1, col.2, 255));
                    let st = Stroke { width: *width, ..Default::default() };
                    pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
                }
            }
            Shape::Ellipse { x0, y0, x1, y1, col, width } => {
                let (l, t) = (x0.min(*x1) - ox, y0.min(*y1) - oy);
                let (w, h) = ((x0 - x1).abs().max(2.0), (y0 - y1).abs().max(2.0));
                if let Some(r) = Rect::from_xywh(l, t, w, h) {
                    if let Some(p) = PathBuilder::from_oval(r) {
                        let mut paint = Paint::default();
                        paint.anti_alias = true;
                        paint.set_color(bgra(col.0, col.1, col.2, 255));
                        let st = Stroke { width: *width, ..Default::default() };
                        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
                    }
                }
            }
            Shape::Arrow { x0, y0, x1, y1, col, width } => {
                let (ax, ay, bx, by) = (x0 - ox, y0 - oy, x1 - ox, y1 - oy);
                let dx = bx - ax;
                let dy = by - ay;
                let len = (dx * dx + dy * dy).sqrt().max(1.0);
                let (ux, uy) = (dx / len, dy / len);
                let head = (width * 3.8).max(12.0).min(len * 0.45);
                let wing = head * 0.52;
                let (sx, sy) = (bx - ux * head, by - uy * head);
                let mut pb = PathBuilder::new();
                pb.move_to(ax, ay);
                pb.line_to(sx, sy);
                if let Some(p) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(bgra(col.0, col.1, col.2, 255));
                    let st = Stroke { width: *width, line_cap: LineCap::Round, ..Default::default() };
                    pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
                }
                let mut hp = PathBuilder::new();
                hp.move_to(bx, by);
                hp.line_to(sx - uy * wing, sy + ux * wing);
                hp.line_to(sx + uy * wing, sy - ux * wing);
                hp.close();
                if let Some(p) = hp.finish() {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(bgra(col.0, col.1, col.2, 255));
                    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            Shape::Brush { pts, col, width } => {
                if pts.len() < 2 {
                    return;
                }
                let mut pb = PathBuilder::new();
                pb.move_to(pts[0].0 - ox, pts[0].1 - oy);
                for &(px, py) in &pts[1..] {
                    pb.line_to(px - ox, py - oy);
                }
                if let Some(p) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(bgra(col.0, col.1, col.2, 255));
                    let st = Stroke { width: *width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
                    pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
                }
            }
            Shape::Mosaic { pts, size } => {
                let block = (*size as i32).clamp(6, 20);
                let rad = (block * 2).max(10);
                let (sw, sh) = (src.width() as i32, src.height() as i32);
                let sd = src.data();
                for &(px, py) in pts {
                    let cx = px as i32;
                    let cy = py as i32;
                    let bx0 = ((cx - rad).max(0) / block) * block;
                    let by0 = ((cy - rad).max(0) / block) * block;
                    let bx1 = (cx + rad).min(sw - 1);
                    let by1 = (cy + rad).min(sh - 1);
                    let mut by = by0;
                    while by <= by1 {
                        let mut bx = bx0;
                        while bx <= bx1 {
                            let sx = (bx + block / 2).clamp(0, sw - 1);
                            let sy = (by + block / 2).clamp(0, sh - 1);
                            let idx = ((sy * sw + sx) * 4) as usize;
                            let mut paint = Paint::default();
                            paint.set_color(Color::from_rgba8(sd[idx], sd[idx + 1], sd[idx + 2], 255));
                            if let Some(r) = Rect::from_xywh(bx as f32 - ox, by as f32 - oy, block as f32, block as f32) {
                                pm.fill_rect(r, &paint, Transform::identity(), None);
                            }
                            bx += block;
                        }
                        by += block;
                    }
                }
            }
            Shape::Step { x, y, num, col } => {
                let cx = x - ox;
                let cy = y - oy;
                let r = 13.0f32;
                if let Some(c) = PathBuilder::from_circle(cx, cy, r) {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(bgra(col.0, col.1, col.2, 255));
                    pm.fill_path(&c, &paint, FillRule::Winding, Transform::identity(), None);
                    let mut rim = Paint::default();
                    rim.anti_alias = true;
                    rim.set_color(Color::from_rgba8(255, 255, 255, 230));
                    pm.stroke_path(&c, &rim, &Stroke { width: 1.8, ..Default::default() }, Transform::identity(), None);
                }
                let s = num.to_string();
                let font = Font { face: gfx::ui_face(), px: 13, weight: 700 };
                if let Some(tp) = gfx::smooth_text(&s, font) {
                    let tx = (cx - tp.width() as f32 / 2.0).round() as i32;
                    let ty = (cy - tp.height() as f32 / 2.0).round() as i32;
                    pm.draw_pixmap(tx, ty, tp.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                }
            }
            Shape::Text { x, y, text, col, size } => {
                let font = Font { face: gfx::ui_face(), px: *size as i32, weight: 600 };
                if let Some(mut tp) = gfx::smooth_text(text, font) {
                    // Tint white smooth_text to `col` (BGRA)
                    for px in tp.data_mut().chunks_exact_mut(4) {
                        let a = px[3] as u16;
                        if a > 0 {
                            px[0] = ((col.2 as u16 * a) / 255) as u8;
                            px[1] = ((col.1 as u16 * a) / 255) as u8;
                            px[2] = ((col.0 as u16 * a) / 255) as u8;
                        }
                    }
                    pm.draw_pixmap((x - ox).round() as i32, (y - oy).round() as i32, tp.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                }
            }
        }
    }

    fn render_cropped(&self) -> Option<Pixmap> {
        let s = self.sel?;
        if s.w < 2 || s.h < 2 {
            return None;
        }
        let mut out = Pixmap::new(s.w as u32, s.h as u32)?;
        out.draw_pixmap(-s.x, -s.y, self.shot.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        let mut pm = out.as_mut();
        for sh in &self.shapes {
            Self::draw_shape(&mut pm, &self.shot, sh, s.x as f32, s.y as f32);
        }
        Some(out)
    }

    fn render(&mut self) {
        self.btns.clear();
        let (vw, vh) = (self.vw, self.vh);
        let Some(mut surf) = self.surface.take() else { return };
        {
        let mut pm = surf.pixmap();
        pm.data_mut().copy_from_slice(self.shot.data());

        // Dim mask outside selection
        let mut dim = Paint::default();
        dim.set_color(Color::from_rgba8(0, 0, 0, 125));
        if let Some(s) = self.sel {
            // Draw shapes clipped to selection first
            for sh in &self.shapes {
                Self::draw_shape(&mut pm, &self.shot, sh, 0.0, 0.0);
            }
            if let Some(ref sh) = self.active_shape {
                Self::draw_shape(&mut pm, &self.shot, sh, 0.0, 0.0);
            }
            if let Some((tx, ty, ref txt)) = self.typing {
                let preview = format!("{txt}|");
                Self::draw_shape(
                    &mut pm,
                    &self.shot,
                    &Shape::Text { x: tx, y: ty, text: preview, col: PALETTE[self.color_idx], size: 16.0 + self.width_idx as f32 * 5.0 },
                    0.0,
                    0.0,
                );
            }
            // 4 dim strips around selection
            let strips = [
                (0, 0, vw, s.y),
                (0, s.bottom(), vw, vh - s.bottom()),
                (0, s.y, s.x, s.h),
                (s.right(), s.y, vw - s.right(), s.h),
            ];
            for (rx, ry, rw, rh) in strips {
                if rw > 0 && rh > 0 {
                    if let Some(r) = Rect::from_xywh(rx as f32, ry as f32, rw as f32, rh as f32) {
                        pm.fill_rect(r, &dim, Transform::identity(), None);
                    }
                }
            }
            // Crisp cyan selection border
            if let Some(p) = gfx::rrect(s.x as f32, s.y as f32, s.w as f32, s.h as f32, 1.0) {
                let mut border = Paint::default();
                border.set_color(bgra(10, 165, 255, 255));
                pm.stroke_path(&p, &border, &Stroke { width: 2.0, ..Default::default() }, Transform::identity(), None);
            }
            // 8 resize handles
            for (hx, hy) in self.handles(s) {
                if let Some(c) = PathBuilder::from_circle(hx as f32, hy as f32, 4.0) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color(Color::from_rgba8(255, 255, 255, 255));
                    pm.fill_path(&c, &p, FillRule::Winding, Transform::identity(), None);
                    let mut st = Paint::default();
                    st.anti_alias = true;
                    st.set_color(bgra(10, 165, 255, 255));
                    pm.stroke_path(&c, &st, &Stroke { width: 1.5, ..Default::default() }, Transform::identity(), None);
                }
            }
            // W x H pill at top-left of selection
            let dim_txt = format!("{} × {}", s.w, s.h);
            let font = Font { face: gfx::ui_face(), px: 12, weight: 600 };
            if let Some(tp) = gfx::smooth_text(&dim_txt, font) {
                let pw = tp.width() as f32 + 14.0;
                let ph = 22.0;
                let px = s.x as f32;
                let py = if s.y >= 28 { s.y as f32 - 26.0 } else { s.y as f32 + 6.0 };
                if let Some(p) = gfx::rrect(px, py, pw, ph, 6.0) {
                    let mut bg = Paint::default();
                    bg.anti_alias = true;
                    bg.set_color(Color::from_rgba8(24, 24, 28, 225));
                    pm.fill_path(&p, &bg, FillRule::Winding, Transform::identity(), None);
                }
                pm.draw_pixmap((px + 7.0) as i32, (py + (ph - tp.height() as f32) / 2.0) as i32, tp.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }

            // Floating PixPin-style Annotation Toolbar (only when not actively drag-selecting)
            if !matches!(self.drag, DragMode::Selecting(_, _)) && s.w >= 10 && s.h >= 10 {
                self.draw_toolbar(&mut pm, s);
            }
        } else {
            if let Some(r) = Rect::from_xywh(0.0, 0.0, vw as f32, vh as f32) {
                pm.fill_rect(r, &dim, Transform::identity(), None);
            }
            // Hint pill at top-center
            let zh = crate::i18n::is_zh();
            let hint = if zh { "拖动框选截图区域 · Esc 取消" } else { "Drag to capture · Esc to cancel" };
            let font = Font { face: gfx::ui_face(), px: 13, weight: 600 };
            if let Some(tp) = gfx::smooth_text(hint, font) {
                let pw = tp.width() as f32 + 24.0;
                let ph = 30.0;
                let px = (vw as f32 - pw) / 2.0;
                let py = 26.0;
                if let Some(p) = gfx::rrect(px, py, pw, ph, 15.0) {
                    let mut bg = Paint::default();
                    bg.anti_alias = true;
                    bg.set_color(Color::from_rgba8(24, 24, 30, 225));
                    pm.fill_path(&p, &bg, FillRule::Winding, Transform::identity(), None);
                }
                pm.draw_pixmap((px + 12.0) as i32, (py + (ph - tp.height() as f32) / 2.0) as i32, tp.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
            // Pixel magnifier loupe around cursor while selecting
            self.draw_loupe(&mut pm);
        }

        }
        surf.present(self.hwnd, self.vx, self.vy);
        self.surface = Some(surf);
    }

    fn draw_loupe(&self, pm: &mut tiny_skia::PixmapMut) {
        let (mx, my) = self.mouse;
        let sz = 104i32;
        let lx = if mx + 22 + sz < self.vw { mx + 22 } else { mx - 22 - sz };
        let ly = if my + 22 + sz < self.vh { my + 22 } else { my - 22 - sz };
        let sample = 13i32; // 13x13 pixels magnified 8x
        let cell = 8i32;
        let (sw, sh) = (self.shot.width() as i32, self.shot.height() as i32);
        let sd = self.shot.data();
        for dy in 0..sample {
            for dx in 0..sample {
                let sx = (mx - sample / 2 + dx).clamp(0, sw - 1);
                let sy = (my - sample / 2 + dy).clamp(0, sh - 1);
                let idx = ((sy * sw + sx) * 4) as usize;
                let mut p = Paint::default();
                p.set_color(Color::from_rgba8(sd[idx], sd[idx + 1], sd[idx + 2], 255));
                if let Some(r) = Rect::from_xywh((lx + dx * cell) as f32, (ly + dy * cell) as f32, cell as f32, cell as f32) {
                    pm.fill_rect(r, &p, Transform::identity(), None);
                }
            }
        }
        // Crosshair center pixel
        let cpos = (sample / 2) * cell;
        if let Some(p) = gfx::rrect((lx + cpos) as f32, (ly + cpos) as f32, cell as f32, cell as f32, 0.0) {
            let mut st = Paint::default();
            st.set_color(bgra(10, 165, 255, 255));
            pm.stroke_path(&p, &st, &Stroke { width: 1.5, ..Default::default() }, Transform::identity(), None);
        }
        if let Some(p) = gfx::rrect(lx as f32, ly as f32, (sample * cell) as f32, (sample * cell) as f32, 6.0) {
            let mut st = Paint::default();
            st.anti_alias = true;
            st.set_color(Color::from_rgba8(255, 255, 255, 220));
            pm.stroke_path(&p, &st, &Stroke { width: 2.0, ..Default::default() }, Transform::identity(), None);
        }
    }

    fn draw_toolbar(&mut self, pm: &mut tiny_skia::PixmapMut, s: SelRect) {
        let zh = crate::i18n::is_zh();
        let show_sub = self.tool != Tool::Select;
        let main_h = 38.0f32;
        let sub_h = if show_sub { 32.0 } else { 0.0 };
        let items: [(u32, &str, bool); 13] = [
            (ID_T_RECT, "□", self.tool == Tool::Rect),
            (ID_T_ELLIPSE, "○", self.tool == Tool::Ellipse),
            (ID_T_ARROW, "↗", self.tool == Tool::Arrow),
            (ID_T_BRUSH, "✎", self.tool == Tool::Brush),
            (ID_T_MOSAIC, "▦", self.tool == Tool::Mosaic),
            (ID_T_STEP, "①", self.tool == Tool::Step),
            (ID_T_TEXT, "T", self.tool == Tool::Text),
            (ID_UNDO, "↶", false),
            (ID_REDO, "↷", false),
            (ID_PIN, if zh { "贴图" } else { "Pin" }, false),
            (ID_SAVE, if zh { "保存" } else { "Save" }, false),
            (ID_COPY, if zh { "复制" } else { "Copy" }, false),
            (ID_CLOSE, "✕", false),
        ];
        let bw = 34.0f32;
        let tw = 8.0 + items.iter().map(|(_, l, _)| if l.chars().count() > 1 { 46.0 } else { bw }).sum::<f32>() + 8.0;
        let total_h = main_h + if show_sub { sub_h + 6.0 } else { 0.0 };
        let tx = (s.right() as f32 - tw).clamp(8.0, (self.vw as f32 - tw - 8.0).max(8.0));
        let ty = if s.bottom() as f32 + total_h + 12.0 <= self.vh as f32 {
            s.bottom() as f32 + 8.0
        } else if s.y as f32 - total_h - 12.0 >= 0.0 {
            s.y as f32 - total_h - 8.0
        } else {
            (s.bottom() as f32 - total_h - 8.0).max(8.0)
        };

        // Main bar background
        if let Some(p) = gfx::rrect(tx, ty, tw, main_h, 10.0) {
            let mut bg = Paint::default();
            bg.anti_alias = true;
            bg.set_color(Color::from_rgba8(32, 28, 26, 238));
            pm.fill_path(&p, &bg, FillRule::Winding, Transform::identity(), None);
            let mut rim = Paint::default();
            rim.anti_alias = true;
            rim.set_color(Color::from_rgba8(255, 255, 255, 48));
            pm.stroke_path(&p, &rim, &Stroke { width: 1.0, ..Default::default() }, Transform::identity(), None);
        }

        let mut x = tx + 8.0;
        for (id, lbl, active) in items {
            let w = if lbl.chars().count() > 1 { 46.0 } else { bw };
            let by = ty + 4.0;
            let bh = main_h - 8.0;
            self.btns.push(Btn { id, x, y: by, w, h: bh });
            let hov = self.hover_btn == Some(id);
            if active || hov || id == ID_COPY {
                if let Some(p) = gfx::rrect(x + 1.0, by, w - 2.0, bh, 7.0) {
                    let mut bp = Paint::default();
                    bp.anti_alias = true;
                    bp.set_color(if active {
                        bgra(10, 132, 255, 230)
                    } else if id == ID_COPY {
                        bgra(48, 200, 95, if hov { 240 } else { 195 })
                    } else {
                        Color::from_rgba8(255, 255, 255, 38)
                    });
                    pm.fill_path(&p, &bp, FillRule::Winding, Transform::identity(), None);
                }
            }
            let fsz = if lbl.chars().count() > 1 { 12 } else { 14 };
            let font = Font { face: gfx::ui_face(), px: fsz, weight: 600 };
            if let Some(tp) = gfx::smooth_text(lbl, font) {
                pm.draw_pixmap(
                    (x + (w - tp.width() as f32) / 2.0).round() as i32,
                    (by + (bh - tp.height() as f32) / 2.0).round() as i32,
                    tp.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
            x += w;
        }

        // Secondary color + stroke width bar
        if show_sub {
            let sy = ty + main_h + 6.0;
            let sw = 248.0f32;
            let sx = tx;
            if let Some(p) = gfx::rrect(sx, sy, sw, sub_h, 9.0) {
                let mut bg = Paint::default();
                bg.anti_alias = true;
                bg.set_color(Color::from_rgba8(32, 28, 26, 232));
                pm.fill_path(&p, &bg, FillRule::Winding, Transform::identity(), None);
                let mut rim = Paint::default();
                rim.anti_alias = true;
                rim.set_color(Color::from_rgba8(255, 255, 255, 42));
                pm.stroke_path(&p, &rim, &Stroke { width: 1.0, ..Default::default() }, Transform::identity(), None);
            }
            // 3 Stroke widths
            for i in 0..3 {
                let bx = sx + 10.0 + i as f32 * 24.0;
                let by = sy + 4.0;
                self.btns.push(Btn { id: ID_W_BASE + i as u32, x: bx, y: by, w: 22.0, h: 24.0 });
                if self.width_idx == i {
                    if let Some(p) = gfx::rrect(bx, by, 22.0, 24.0, 6.0) {
                        let mut bp = Paint::default();
                        bp.anti_alias = true;
                        bp.set_color(Color::from_rgba8(255, 255, 255, 42));
                        pm.fill_path(&p, &bp, FillRule::Winding, Transform::identity(), None);
                    }
                }
                let r = 2.5 + i as f32 * 2.0;
                if let Some(c) = PathBuilder::from_circle(bx + 11.0, by + 12.0, r) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color(Color::from_rgba8(255, 255, 255, 235));
                    pm.fill_path(&c, &p, FillRule::Winding, Transform::identity(), None);
                }
            }
            // 6 Color swatches
            for (i, &(r, g, b)) in PALETTE.iter().enumerate() {
                let cx = sx + 96.0 + i as f32 * 24.0;
                let cy = sy + sub_h / 2.0;
                self.btns.push(Btn { id: ID_COL_BASE + i as u32, x: cx - 10.0, y: sy + 4.0, w: 20.0, h: 24.0 });
                if let Some(c) = PathBuilder::from_circle(cx, cy, if self.color_idx == i { 8.0 } else { 6.5 }) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color(bgra(r, g, b, 255));
                    pm.fill_path(&c, &p, FillRule::Winding, Transform::identity(), None);
                    if self.color_idx == i {
                        let mut rim = Paint::default();
                        rim.anti_alias = true;
                        rim.set_color(Color::from_rgba8(255, 255, 255, 255));
                        pm.stroke_path(&c, &rim, &Stroke { width: 2.0, ..Default::default() }, Transform::identity(), None);
                    }
                }
            }
        }

        // Hover tooltip pill explaining each toolbar icon/color/width in Chinese/English
        if let Some(hid) = self.hover_btn {
            if let Some(btn) = self.btns.iter().find(|b| b.id == hid).copied() {
                let tip: Option<&str> = match hid {
                    ID_T_RECT => Some(if zh { "矩形" } else { "Rectangle" }),
                    ID_T_ELLIPSE => Some(if zh { "椭圆" } else { "Ellipse" }),
                    ID_T_ARROW => Some(if zh { "箭头" } else { "Arrow" }),
                    ID_T_BRUSH => Some(if zh { "画笔" } else { "Brush" }),
                    ID_T_MOSAIC => Some(if zh { "马赛克" } else { "Mosaic" }),
                    ID_T_STEP => Some(if zh { "序号标注" } else { "Step Number" }),
                    ID_T_TEXT => Some(if zh { "文字" } else { "Text" }),
                    ID_UNDO => Some(if zh { "撤销 (Ctrl+Z)" } else { "Undo (Ctrl+Z)" }),
                    ID_REDO => Some(if zh { "重做 (Ctrl+Y)" } else { "Redo (Ctrl+Y)" }),
                    ID_PIN => Some(if zh { "贴图悬浮置顶" } else { "Pin to Screen" }),
                    ID_SAVE => Some(if zh { "保存为 PNG" } else { "Save PNG" }),
                    ID_COPY => Some(if zh { "复制到剪贴板" } else { "Copy to Clipboard" }),
                    ID_CLOSE => Some(if zh { "取消截图 (Esc)" } else { "Cancel (Esc)" }),
                    x if x == ID_W_BASE => Some(if zh { "线宽：细" } else { "Width: Thin" }),
                    x if x == ID_W_BASE + 1 => Some(if zh { "线宽：中" } else { "Width: Medium" }),
                    x if x == ID_W_BASE + 2 => Some(if zh { "线宽：粗" } else { "Width: Thick" }),
                    x if x == ID_COL_BASE => Some(if zh { "颜色：红" } else { "Color: Red" }),
                    x if x == ID_COL_BASE + 1 => Some(if zh { "颜色：橙" } else { "Color: Orange" }),
                    x if x == ID_COL_BASE + 2 => Some(if zh { "颜色：黄" } else { "Color: Yellow" }),
                    x if x == ID_COL_BASE + 3 => Some(if zh { "颜色：绿" } else { "Color: Green" }),
                    x if x == ID_COL_BASE + 4 => Some(if zh { "颜色：蓝" } else { "Color: Blue" }),
                    x if x == ID_COL_BASE + 5 => Some(if zh { "颜色：白" } else { "Color: White" }),
                    _ => None,
                };
                if let Some(label) = tip {
                    let font = Font { face: gfx::ui_face(), px: 12, weight: 500 };
                    if let Some(tp) = gfx::smooth_text(label, font) {
                        let pw = tp.width() as f32 + 16.0;
                        let ph = tp.height() as f32 + 8.0;
                        let is_sub = hid >= ID_W_BASE;
                        let px = (btn.x + (btn.w - pw) / 2.0).clamp(6.0, (self.vw as f32 - pw - 6.0).max(6.0));
                        let py = if is_sub {
                            let below = ty + main_h + 6.0 + sub_h + 6.0;
                            if below + ph <= self.vh as f32 - 4.0 { below } else { btn.y - ph - 6.0 }
                        } else if ty - ph - 6.0 >= 4.0 {
                            ty - ph - 6.0
                        } else {
                            ty + main_h + 6.0
                        };
                        if let Some(p) = gfx::rrect(px, py, pw, ph, 6.0) {
                            let mut bg = Paint::default();
                            bg.anti_alias = true;
                            bg.set_color(Color::from_rgba8(24, 20, 18, 242));
                            pm.fill_path(&p, &bg, FillRule::Winding, Transform::identity(), None);
                            let mut rim = Paint::default();
                            rim.anti_alias = true;
                            rim.set_color(Color::from_rgba8(255, 255, 255, 58));
                            pm.stroke_path(&p, &rim, &Stroke { width: 1.0, ..Default::default() }, Transform::identity(), None);
                        }
                        pm.draw_pixmap(
                            (px + 8.0).round() as i32,
                            (py + 4.0).round() as i32,
                            tp.as_ref(),
                            &PixmapPaint::default(),
                            Transform::identity(),
                            None,
                        );
                    }
                }
            }
        }
    }

    fn hit_btn(&self, px: i32, py: i32) -> Option<u32> {
        let (x, y) = (px as f32, py as f32);
        self.btns.iter().find(|b| x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h).map(|b| b.id)
    }

    fn do_copy_and_close(&mut self) {
        self.commit_typing();
        if let Some(img) = self.render_cropped() {
            copy_pixmap_to_clipboard(&img);
        }
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }

    fn do_save_and_close(&mut self) {
        self.commit_typing();
        let Some(img) = self.render_cropped() else { return };
        unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
        if let Some(path) = prompt_save_png() {
            let _ = gfx::save_png(&path, img.width(), img.height(), img.data());
        }
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }

    fn do_pin_and_close(&mut self) {
        self.commit_typing();
        let Some(s) = self.sel else { return };
        let Some(img) = self.render_cropped() else { return };
        let (px, py) = (self.vx + s.x, self.vy + s.y);
        spawn_pin_window(img, px, py);
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }

    fn handle_btn(&mut self, id: u32) {
        match id {
            ID_T_RECT => { self.commit_typing(); self.tool = if self.tool == Tool::Rect { Tool::Select } else { Tool::Rect }; }
            ID_T_ELLIPSE => { self.commit_typing(); self.tool = if self.tool == Tool::Ellipse { Tool::Select } else { Tool::Ellipse }; }
            ID_T_ARROW => { self.commit_typing(); self.tool = if self.tool == Tool::Arrow { Tool::Select } else { Tool::Arrow }; }
            ID_T_BRUSH => { self.commit_typing(); self.tool = if self.tool == Tool::Brush { Tool::Select } else { Tool::Brush }; }
            ID_T_MOSAIC => { self.commit_typing(); self.tool = if self.tool == Tool::Mosaic { Tool::Select } else { Tool::Mosaic }; }
            ID_T_STEP => { self.commit_typing(); self.tool = if self.tool == Tool::Step { Tool::Select } else { Tool::Step }; }
            ID_T_TEXT => { self.commit_typing(); self.tool = if self.tool == Tool::Text { Tool::Select } else { Tool::Text }; }
            ID_UNDO => {
                self.commit_typing();
                if let Some(s) = self.shapes.pop() {
                    self.redo.push(s);
                }
            }
            ID_REDO => {
                if let Some(s) = self.redo.pop() {
                    self.shapes.push(s);
                }
            }
            ID_PIN => { self.do_pin_and_close(); return; }
            ID_SAVE => { self.do_save_and_close(); return; }
            ID_COPY => { self.do_copy_and_close(); return; }
            ID_CLOSE => { unsafe { let _ = DestroyWindow(self.hwnd); } return; }
            id if (ID_COL_BASE..ID_COL_BASE + 6).contains(&id) => {
                self.color_idx = (id - ID_COL_BASE) as usize;
            }
            id if (ID_W_BASE..ID_W_BASE + 3).contains(&id) => {
                self.width_idx = (id - ID_W_BASE) as usize;
            }
            _ => {}
        }
        self.render();
    }
}

fn run_overlay() {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

        let Some(shot) = gfx::capture_screen(vx, vy, vw as u32, vh as u32) else { return };
        let Some(surface) = Surface::new(vw as u32, vh as u32) else { return };

        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let cls = w!("MacDockShotOverlay");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(overlay_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            cls,
            w!("MacDock Screenshot"),
            WS_POPUP | WS_VISIBLE,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut st = OverlayState {
            hwnd,
            vx,
            vy,
            vw,
            vh,
            shot,
            surface: Some(surface),
            mouse: (pt.x - vx, pt.y - vy),
            sel: None,
            drag: DragMode::None,
            tool: Tool::Select,
            color_idx: 0,
            width_idx: 1,
            shapes: Vec::new(),
            redo: Vec::new(),
            active_shape: None,
            typing: None,
            next_step: 1,
            btns: Vec::new(),
            hover_btn: None,
        };
        st.render();
        OVERLAY.with(|c| *c.borrow_mut() = Some(st));
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        OVERLAY.with(|c| *c.borrow_mut() = None);
    }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            OVERLAY.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                st.mouse = (x, y);
                let mut redraw = st.sel.is_none();
                let hb = st.hit_btn(x, y);
                if hb != st.hover_btn {
                    st.hover_btn = hb;
                    redraw = true;
                }
                match st.drag {
                    DragMode::Selecting(sx, sy) => {
                        st.sel = Some(SelRect::from_pts(sx, sy, x, y));
                        redraw = true;
                    }
                    DragMode::Moving(ox, oy, orig) => {
                        let nx = (orig.x + x - ox).clamp(0, (st.vw - orig.w).max(0));
                        let ny = (orig.y + y - oy).clamp(0, (st.vh - orig.h).max(0));
                        st.sel = Some(SelRect { x: nx, y: ny, w: orig.w, h: orig.h });
                        redraw = true;
                    }
                    DragMode::Resizing(h, orig) => {
                        let (mut l, mut t, mut r, mut btm) = (orig.x, orig.y, orig.right(), orig.bottom());
                        if matches!(h, 0 | 6 | 7) { l = x.clamp(0, r - 4); }
                        if matches!(h, 2 | 3 | 4) { r = x.clamp(l + 4, st.vw); }
                        if matches!(h, 0 | 1 | 2) { t = y.clamp(0, btm - 4); }
                        if matches!(h, 4 | 5 | 6) { btm = y.clamp(t + 4, st.vh); }
                        st.sel = Some(SelRect { x: l, y: t, w: r - l, h: btm - t });
                        redraw = true;
                    }
                    DragMode::Drawing => {
                        if let Some(sh) = st.active_shape.as_mut() {
                            match sh {
                                Shape::Rect { x1, y1, .. }
                                | Shape::Ellipse { x1, y1, .. }
                                | Shape::Arrow { x1, y1, .. } => {
                                    *x1 = x as f32;
                                    *y1 = y as f32;
                                }
                                Shape::Brush { pts, .. } | Shape::Mosaic { pts, .. } => {
                                    pts.push((x as f32, y as f32));
                                }
                                _ => {}
                            }
                            redraw = true;
                        }
                    }
                    DragMode::None => {}
                }
                if redraw {
                    st.render();
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            OVERLAY.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                if let Some(id) = st.hit_btn(x, y) {
                    st.handle_btn(id);
                    return;
                }
                if let Some(s) = st.sel {
                    if let Some(h) = st.hit_handle(s, x, y) {
                        st.drag = DragMode::Resizing(h, s);
                        return;
                    }
                    if s.contains(x, y) {
                        match st.tool {
                            Tool::Select => {
                                st.drag = DragMode::Moving(x, y, s);
                            }
                            Tool::Step => {
                                let num = st.next_step;
                                st.next_step += 1;
                                st.shapes.push(Shape::Step { x: x as f32, y: y as f32, num, col: PALETTE[st.color_idx] });
                                st.redo.clear();
                                st.render();
                            }
                            Tool::Text => {
                                st.commit_typing();
                                st.typing = Some((x as f32, y as f32 - 8.0, String::new()));
                                st.render();
                            }
                            Tool::Rect => {
                                st.active_shape = Some(Shape::Rect { x0: x as f32, y0: y as f32, x1: x as f32, y1: y as f32, col: PALETTE[st.color_idx], width: stroke_width(st.width_idx) });
                                st.drag = DragMode::Drawing;
                            }
                            Tool::Ellipse => {
                                st.active_shape = Some(Shape::Ellipse { x0: x as f32, y0: y as f32, x1: x as f32, y1: y as f32, col: PALETTE[st.color_idx], width: stroke_width(st.width_idx) });
                                st.drag = DragMode::Drawing;
                            }
                            Tool::Arrow => {
                                st.active_shape = Some(Shape::Arrow { x0: x as f32, y0: y as f32, x1: x as f32, y1: y as f32, col: PALETTE[st.color_idx], width: stroke_width(st.width_idx) });
                                st.drag = DragMode::Drawing;
                            }
                            Tool::Brush => {
                                st.active_shape = Some(Shape::Brush { pts: vec![(x as f32, y as f32)], col: PALETTE[st.color_idx], width: stroke_width(st.width_idx) });
                                st.drag = DragMode::Drawing;
                            }
                            Tool::Mosaic => {
                                st.active_shape = Some(Shape::Mosaic { pts: vec![(x as f32, y as f32)], size: 8.0 + st.width_idx as f32 * 4.0 });
                                st.drag = DragMode::Drawing;
                            }
                        }
                        return;
                    }
                }
                // Start a fresh selection
                st.commit_typing();
                st.shapes.clear();
                st.redo.clear();
                st.tool = Tool::Select;
                st.sel = Some(SelRect { x, y, w: 0, h: 0 });
                st.drag = DragMode::Selecting(x, y);
                st.render();
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            OVERLAY.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                match st.drag {
                    DragMode::Selecting(_, _) => {
                        if st.sel.is_some_and(|s| s.w < 4 || s.h < 4) {
                            st.sel = None;
                        }
                    }
                    DragMode::Drawing => {
                        if let Some(sh) = st.active_shape.take() {
                            st.shapes.push(sh);
                            st.redo.clear();
                        }
                    }
                    _ => {}
                }
                st.drag = DragMode::None;
                st.render();
            });
            return LRESULT(0);
        }
        WM_LBUTTONDBLCLK => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            OVERLAY.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                if st.tool == Tool::Select && st.sel.is_some_and(|s| s.contains(x, y)) {
                    st.do_copy_and_close();
                }
            });
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            OVERLAY.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                if st.sel.is_some() {
                    st.commit_typing();
                    st.sel = None;
                    st.shapes.clear();
                    st.redo.clear();
                    st.tool = Tool::Select;
                    st.render();
                } else {
                    let _ = DestroyWindow(hwnd);
                }
            });
            return LRESULT(0);
        }
        WM_CHAR => {
            let ch = char::from_u32(wp.0 as u32);
            OVERLAY.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                if let Some((_, _, ref mut txt)) = st.typing {
                    match ch {
                        Some('\u{8}') => { txt.pop(); st.render(); }
                        Some('\r') => { st.commit_typing(); st.render(); }
                        Some(c) if !c.is_control() => { txt.push(c); st.render(); }
                        _ => {}
                    }
                }
            });
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u32;
            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            OVERLAY.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                if vk == 0x1B {
                    // Escape
                    if st.typing.is_some() {
                        st.typing = None;
                        st.render();
                    } else {
                        let _ = DestroyWindow(hwnd);
                    }
                } else if vk == 0x0D && st.typing.is_none() {
                    // Enter
                    st.do_copy_and_close();
                } else if ctrl && vk == b'Z' as u32 {
                    st.handle_btn(ID_UNDO);
                } else if ctrl && vk == b'Y' as u32 {
                    st.handle_btn(ID_REDO);
                } else if ctrl && vk == b'C' as u32 && st.typing.is_none() {
                    st.do_copy_and_close();
                } else if ctrl && vk == b'S' as u32 && st.typing.is_none() {
                    st.do_save_and_close();
                }
            });
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

// =========================================================================
// Clipboard (CF_DIB) & Save PNG dialog
// =========================================================================

fn copy_pixmap_to_clipboard(pm: &Pixmap) {
    let (w, h) = (pm.width(), pm.height());
    let hdr_sz = std::mem::size_of::<BITMAPINFOHEADER>();
    let px_sz = (w as usize) * (h as usize) * 4;
    let total = hdr_sz + px_sz;
    unsafe {
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, total) else { return };
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            return;
        }
        let bih = BITMAPINFOHEADER {
            biSize: hdr_sz as u32,
            biWidth: w as i32,
            biHeight: h as i32, // positive = bottom-up DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: px_sz as u32,
            ..Default::default()
        };
        std::ptr::copy_nonoverlapping(&bih as *const _ as *const u8, ptr, hdr_sz);
        let dst = ptr.add(hdr_sz);
        let src = pm.data();
        let row = (w as usize) * 4;
        for y in 0..h as usize {
            let srow = (h as usize - 1 - y) * row;
            std::ptr::copy_nonoverlapping(src.as_ptr().add(srow), dst.add(y * row), row);
        }
        let _ = GlobalUnlock(hmem);
        if OpenClipboard(HWND::default()).is_ok() {
            let _ = EmptyClipboard();
            let _ = SetClipboardData(CF_DIB, windows::Win32::Foundation::HANDLE(hmem.0));
            let _ = CloseClipboard();
        }
    }
}

fn prompt_save_png() -> Option<String> {
    let mut buf = vec![0u16; 512];
    let default_name: Vec<u16> = "MacDock_Screenshot.png\0".encode_utf16().collect();
    buf[..default_name.len()].copy_from_slice(&default_name);
    let filter: Vec<u16> = "PNG Image (*.png)\0*.png\0\0".encode_utf16().collect();
    let def_ext: Vec<u16> = "png\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrDefExt: PCWSTR(def_ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    let ok = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if !ok {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

// =========================================================================
// Pin-to-Screen Floating Window (贴图悬浮置顶)
// =========================================================================

struct PinState {
    hwnd: HWND,
    img: Pixmap,
    x: i32,
    y: i32,
    scale: f32,
    alpha: u8,
    dragging: Option<(i32, i32, i32, i32)>,
}

thread_local! {
    static PIN: RefCell<Option<PinState>> = const { RefCell::new(None) };
}

impl PinState {
    fn render(&self) {
        let w = ((self.img.width() as f32 * self.scale).round() as u32).clamp(24, 3840);
        let h = ((self.img.height() as f32 * self.scale).round() as u32).clamp(24, 2160);
        let Some(mut surf) = Surface::new(w + 4, h + 4) else { return };
        {
            let mut pm = surf.pixmap();
            pm.fill(Color::TRANSPARENT);
            let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
            let tf = Transform::from_scale(w as f32 / self.img.width() as f32, h as f32 / self.img.height() as f32)
                .post_translate(2.0, 2.0);
            pm.draw_pixmap(0, 0, self.img.as_ref(), &paint, tf, None);
            if let Some(p) = gfx::rrect(1.0, 1.0, (w + 2) as f32, (h + 2) as f32, 3.0) {
                let mut rim = Paint::default();
                rim.anti_alias = true;
                rim.set_color(bgra(10, 165, 255, 220));
                pm.stroke_path(&p, &rim, &Stroke { width: 1.5, ..Default::default() }, Transform::identity(), None);
            }
        }
        surf.present_alpha(self.hwnd, self.x, self.y, self.alpha);
    }
}

fn spawn_pin_window(img: Pixmap, x: i32, y: i32) {
    let _ = std::thread::Builder::new().name("shot-pin".into()).spawn(move || unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let cls = w!("MacDockShotPin");
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(pin_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_SIZEALL).unwrap_or_default(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            cls,
            w!("MacDock Pin"),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            img.width() as i32 + 4,
            img.height() as i32 + 4,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };
        let st = PinState { hwnd, img, x, y, scale: 1.0, alpha: 255, dragging: None };
        st.render();
        PIN.with(|c| *c.borrow_mut() = Some(st));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        PIN.with(|c| *c.borrow_mut() = None);
        gfx::trim_working_set();
    });
}

unsafe extern "system" fn pin_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            PIN.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.dragging = Some((pt.x, pt.y, st.x, st.y));
                }
            });
            let _ = SetCapture(hwnd);
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            PIN.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if let Some((sx, sy, ox, oy)) = st.dragging {
                        st.x = ox + (pt.x - sx);
                        st.y = oy + (pt.y - sy);
                        st.render();
                    }
                }
            });
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            PIN.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.dragging = None;
                }
            });
            let _ = ReleaseCapture();
            return LRESULT(0);
        }
        WM_LBUTTONDBLCLK => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            PIN.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if ctrl {
                        let a = st.alpha as i32 + if delta > 0 { 20 } else { -20 };
                        st.alpha = a.clamp(60, 255) as u8;
                    } else {
                        let factor = if delta > 0 { 1.1 } else { 0.9 };
                        st.scale = (st.scale * factor).clamp(0.3, 3.0);
                    }
                    st.render();
                }
            });
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let zh = crate::i18n::is_zh();
            if let Ok(menu) = CreatePopupMenu() {
                let _ = AppendMenuW(menu, MF_STRING, 1, if zh { w!("复制图片") } else { w!("Copy Image") });
                let _ = AppendMenuW(menu, MF_STRING, 2, if zh { w!("保存为 PNG…") } else { w!("Save PNG…") });
                let _ = AppendMenuW(menu, MF_STRING, 3, if zh { w!("重置缩放 (100%)") } else { w!("Reset Zoom") });
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                let _ = AppendMenuW(menu, MF_STRING, 4, if zh { w!("关闭贴图 (Esc)") } else { w!("Close Pin (Esc)") });
                let _ = SetForegroundWindow(hwnd);
                let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None).0 as usize;
                let _ = DestroyMenu(menu);
                match cmd {
                    1 => PIN.with(|c| { if let Some(st) = c.borrow().as_ref() { copy_pixmap_to_clipboard(&st.img); } }),
                    2 => {
                        let copy = PIN.with(|c| c.borrow().as_ref().map(|st| st.img.clone()));
                        if let Some(img) = copy {
                            if let Some(path) = prompt_save_png() {
                                let _ = gfx::save_png(&path, img.width(), img.height(), img.data());
                            }
                        }
                    }
                    3 => PIN.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            st.scale = 1.0;
                            st.alpha = 255;
                            st.render();
                        }
                    }),
                    4 => { let _ = DestroyWindow(hwnd); }
                    _ => {}
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if wp.0 as u32 == 0x1B {
                let _ = DestroyWindow(hwnd);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}
