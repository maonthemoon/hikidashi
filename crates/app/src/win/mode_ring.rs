//! 入力欄の印から開くモードボタン(K84). 画素ごとの透明度を持つ窓に描く.

use super::{indexer, paint, parts, storage, theme, util, with_app, App};
use hikidashi_core::modering::{self, LabelSide, LabelWidths, Placement, Point, Pop, Rect, RingItem, RingKind};
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::{
    self as gp, GpBitmap, GpBrush, GpFont, GpFontFamily, GpGraphics, GpStringFormat, RectF, Status,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("HikidashiModeButtons");
const TITLE: PCWSTR = w!("Hikidashi mode buttons");
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E200B;
const POP_MS: f32 = 200.0;
const STAGGER_MS: f32 = 20.0;

struct Button {
    item: RingItem,
    label_widths: LabelWidths,
    check_width: f32,
    center: Point,
}

#[derive(Clone, Copy)]
struct Shape {
    index: usize,
    center: Point,
    radius: f32,
    label: Rect,
    label_bounds: Rect,
    opacity: f32,
}

pub(super) struct Ring {
    pub hwnd: HWND,
    buttons: Vec<Button>,
    fonts: Fonts,
    mark: Rect,
    side: LabelSide,
    scale: f32,
    started: Option<Instant>,
    shapes: Vec<Shape>,
    hovered: Option<usize>,
    pressed: Option<usize>,
}

impl Ring {
    pub fn open(app: &App) -> Option<Self> {
        let scale = app.dpi as f32 / 96.0;
        let mut window = Default::default();
        let mut monitor = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let chip = paint::chip_rect(app);
        let mut corners = [POINT { x: chip.left, y: chip.top }, POINT { x: chip.right, y: chip.bottom }];
        unsafe {
            GetWindowRect(app.hwnd, &mut window).ok()?;
            let hmon = MonitorFromWindow(app.hwnd, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(hmon, &mut monitor).as_bool() {
                return None;
            }
            MapWindowPoints(Some(app.hwnd), None, &mut corners);
        }
        let mark = Rect {
            left: corners[0].x as f32, top: corners[0].y as f32,
            right: corners[1].x as f32, bottom: corners[1].y as f32,
        };
        let fonts = Fonts::new(scale)?;
        // Boxのフォルダーには問い合わせず, 裏の処理が確かめた結果を使う(K114)
        let box_found = app.shared.box_available.lock().unwrap().unwrap_or(false);
        let items = modering::ring_items(&app.config, box_found, app.outlook_installed);
        let measure = Layer::new(1, 1)?;
        let sizes = measure.draw(|g| {
            let check_width = fonts.measure(g, "✓", &fonts.bold) + 3.0 * scale;
            items.iter().map(|item| {
                let check = if item.kind.is_current(app.mode) { check_width } else { 0.0 };
                let widths = LabelWidths {
                    normal: fonts.measure(g, item.name, &fonts.label) + check,
                    bold: fonts.measure(g, item.name, &fonts.bold) + check,
                };
                (widths, check)
            }).collect::<Vec<_>>()
        })?;
        let widths: Vec<_> = sizes.iter().map(|(widths, _)| widths.widest()).collect();
        let rect = |r: windows::Win32::Foundation::RECT| Rect {
            left: r.left as f32, top: r.top as f32, right: r.right as f32, bottom: r.bottom as f32,
        };
        let layout = modering::layout(mark, &widths, scale, rect(monitor.rcWork), rect(window), theme::INPUT_H as f32 * scale);
        let buttons = items.into_iter().zip(sizes).zip(layout.centers).map(|((item, (label_widths, check_width)), center)| {
            Button { item, label_widths, check_width, center }
        }).collect();

        let instance = unsafe { GetModuleHandleW(None) }.ok()?;
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        if !REGISTERED.get_or_init(|| unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default()
            }) != 0
        }) {
            return None;
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                CLASS, TITLE, WS_POPUP, 0, 0, 0, 0, Some(app.hwnd), None, Some(instance.into()), None,
            )
        }.ok()?;
        let mut ring = Self {
            hwnd, buttons, fonts, mark, side: layout.label_side, scale,
            started: app.animations.then(Instant::now), shapes: vec![], hovered: None, pressed: None,
        };
        ring.redraw()?;
        let placement = match layout.placement { Placement::Arc => "arc", Placement::Inside => "inside" };
        let room = window.left - monitor.rcWork.left;
        let need = layout.arc_need.ceil() as i32;
        storage::log(&format!("mode ring: open {placement} current={} room={room} need={need}", super::mode_log_label(app.mode)));
        let coordinates: Vec<_> = ring.buttons.iter().map(|b| format!("{}@{},{}", b.item.name, b.center.x.round() as i32, b.center.y.round() as i32)).collect();
        storage::log(&format!("mode ring: buttons {}", coordinates.join("|")));
        Some(ring)
    }

    pub fn animating(&self) -> bool {
        self.started.is_some()
    }

    pub fn finish_animation(&mut self) {
        self.started = None;
        let _ = self.redraw();
    }

    pub fn redraw(&mut self) -> Option<()> {
        let elapsed = self.started.map(|t| t.elapsed().as_secs_f32() * 1000.0);
        if elapsed.is_some_and(|ms| ms >= POP_MS + STAGGER_MS * (self.buttons.len() - 1) as f32) {
            self.started = None;
        }
        let progress = self.started.zip(elapsed).map(|(_, ms)| ms / POP_MS);
        let origin = Point { x: (self.mark.left + self.mark.right) / 2.0, y: (self.mark.top + self.mark.bottom) / 2.0 };
        self.shapes = self.buttons.iter().enumerate().filter_map(|(index, button)| {
            let pop = progress.map_or(Pop { travel: 1.0, scale: 1.0, opacity: 1.0 }, |p| modering::pop(p, index));
            if pop.opacity == 0.0 {
                return None;
            }
            let center = Point {
                x: origin.x + (button.center.x - origin.x) * pop.travel,
                y: origin.y + (button.center.y - origin.y) * pop.travel,
            };
            let scale = self.scale * pop.scale;
            let hover = self.hovered == Some(index);
            let radius = modering::BUTTON_DIAMETER * scale * if hover { 0.55 } else { 0.5 };
            let width = if hover { button.label_widths.bold } else { button.label_widths.normal };
            let label = modering::label_rect(center, width, scale, self.side);
            let label_bounds = modering::label_rect(center, button.label_widths.widest(), scale, self.side);
            Some(Shape { index, center, radius, label, label_bounds, opacity: pop.opacity })
        }).collect();
        if self.shapes.is_empty() {
            return Some(());
        }

        let bounds = self.shapes.iter().fold(
            Rect { left: f32::INFINITY, top: f32::INFINITY, right: f32::NEG_INFINITY, bottom: f32::NEG_INFINITY },
            |b, shape| {
                // 一番大きい影まで入れる.
                let span = shape.radius + 14.0 * self.scale;
                Rect {
                    left: b.left.min((shape.center.x - span).min(shape.label_bounds.left)),
                    top: b.top.min((shape.center.y - span).min(shape.label_bounds.top)),
                    right: b.right.max((shape.center.x + span).max(shape.label_bounds.right)),
                    bottom: b.bottom.max((shape.center.y + span + 5.0 * self.scale).max(shape.label_bounds.bottom)),
                }
            },
        );
        let origin = POINT { x: bounds.left.floor() as i32, y: bounds.top.floor() as i32 };
        let size = SIZE { cx: bounds.right.ceil() as i32 - origin.x, cy: bounds.bottom.ceil() as i32 - origin.y };
        let layer = Layer::new(size.cx, size.cy)?;
        layer.draw(|g| unsafe {
            gp::GdipTranslateWorldTransform(g, -origin.x as f32, -origin.y as f32, gp::MatrixOrderAppend);
            // マウスを乗せたボタンを最後に描く.
            for shape in self.shapes.iter().filter(|s| self.hovered != Some(s.index)).chain(self.shapes.iter().filter(|s| self.hovered == Some(s.index))) {
                self.draw_button(g, *shape);
            }
        })?;
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        unsafe {
            UpdateLayeredWindow(self.hwnd, None, Some(&origin), Some(&size), Some(layer.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA).ok()?;
            if !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        Some(())
    }

    unsafe fn draw_button(&self, g: *mut GpGraphics, shape: Shape) {
        let button = &self.buttons[shape.index];
        let hover = self.hovered == Some(shape.index);
        let more = button.item.kind == RingKind::More;
        let current = button.check_width > 0.0;
        let p = theme::pal();
        let (bg, edge, icon, name) = if hover {
            (p.accent, p.accent, 0xFFFFFF, p.accent_text)
        } else {
            (if more { p.bg_muted } else { p.bg }, if current { p.accent } else { p.border }, p.text_secondary, p.text)
        };
        let (shadow_offset, blur, shadow, shadow_alpha) = if hover { (5.0, 14.0, 0xB95A39, 0.35) } else { (3.0, 10.0, 0x141413, 0.18) };
        let shade = Point { y: shape.center.y + shadow_offset * self.scale, ..shape.center };
        // 外側から薄い円を重ねて影の端をぼかす.
        for step in (0..6).rev() {
            let radius = shape.radius + blur * self.scale * step as f32 / 6.0;
            ellipse(g, shade, radius, argb(shadow, shadow_alpha * shape.opacity / 6.0));
        }
        ellipse(g, shape.center, shape.radius, argb(edge, shape.opacity));
        let edge_width = if current { 2.0 } else { 1.0 } * self.scale;
        ellipse(g, shape.center, (shape.radius - edge_width).max(0.5), argb(bg, shape.opacity));
        let glyph = paint::line_glyph(&button.item.icon, false);
        if let Some(font) = self.fonts.icons.font(shape.radius * 0.8, gp::FontStyleRegular) {
            self.fonts.text(g, &glyph.to_string(), &font, circle_rect(shape.center, shape.radius), argb(icon, shape.opacity));
        }

        let label = shape.label;
        let width = label.right - label.left;
        let height = label.bottom - label.top;
        let scale = height / modering::LABEL_HEIGHT;
        parts::fill_rounded(g, label.left, label.top, width, height, 5.0 * scale, argb(p.bg, 0.95 * shape.opacity));
        let label_style = if hover { gp::FontStyleBold } else { gp::FontStyleRegular };
        let animated_name = self.started.and_then(|_| self.fonts.body.font(12.0 * scale, label_style));
        let name_font = animated_name.as_ref().unwrap_or(if hover { &self.fonts.bold } else { &self.fonts.label });
        let mut body = label;
        if current {
            let inset = modering::LABEL_PADDING * scale;
            let check = Rect { left: label.left + inset, right: label.left + inset + button.check_width * scale / self.scale, ..label };
            let animated_check = self.started.and_then(|_| self.fonts.body.font(12.0 * scale, gp::FontStyleBold));
            self.fonts.text(g, "✓", animated_check.as_ref().unwrap_or(&self.fonts.bold), check, argb(p.accent_text, shape.opacity));
            body.left += check.right - check.left;
        }
        self.fonts.text(g, button.item.name, name_font, body, argb(name, shape.opacity));
    }

    fn hit(&self, point: Point) -> Option<usize> {
        // 開く途中にボタンが印の上を通っても, 印をもう一度押せるようにする.
        if self.mark.contains(point) {
            return None;
        }
        self.shapes.iter().rev().filter(|s| modering::button_hit(point, s.center, s.radius, s.label))
            .map(|s| s.index).min_by_key(|&index| self.hovered != Some(index))
    }

    fn hover(&mut self, hit: Option<usize>) {
        if self.hovered != hit {
            self.hovered = hit;
            let _ = self.redraw();
        }
    }

    pub fn update_hover(&mut self) {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            self.hover(self.hit(Point { x: pt.x as f32, y: pt.y as f32 }));
        }
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if msg == WM_MOUSEACTIVATE {
            return Some(LRESULT(MA_NOACTIVATE as isize));
        }
        if !matches!(msg, WM_NCHITTEST | WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP) {
            return None;
        }
        with_app(|app| {
            let ring = app.mode_ring.as_mut().filter(|r| r.hwnd == hwnd)?;
            let mut pt = POINT { x: util::loword(lparam.0 as usize) as i16 as i32, y: util::hiword(lparam.0 as usize) as i16 as i32 };
            if msg != WM_NCHITTEST && msg != WM_MOUSELEAVE {
                unsafe { let _ = ClientToScreen(hwnd, &mut pt); }
            }
            let hit = ring.hit(Point { x: pt.x as f32, y: pt.y as f32 });
            match msg {
                WM_NCHITTEST => return Some(LRESULT(if hit.is_some() { HTCLIENT as isize } else { HTTRANSPARENT as isize })),
                WM_MOUSEMOVE => {
                    let mut event = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    unsafe { let _ = TrackMouseEvent(&mut event); }
                    ring.hover(hit);
                }
                WM_MOUSELEAVE => {
                    ring.pressed = None;
                    ring.hover(None);
                }
                WM_LBUTTONDOWN => ring.pressed = hit,
                WM_LBUTTONUP => {
                    if let Some(index) = ring.pressed.take().filter(|&i| Some(i) == hit) {
                        let item = &ring.buttons[index].item;
                        let (kind, name) = (item.kind, item.name);
                        app.pick_mode_ring(kind, name);
                    }
                }
                _ => {}
            }
            Some(LRESULT(0))
        }).flatten()
    }));
    result.ok().flatten().unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

fn argb(rgb: u32, opacity: f32) -> u32 {
    rgb | (((opacity * 255.0).round() as u32) << 24)
}

fn circle_rect(center: Point, radius: f32) -> Rect {
    Rect { left: center.x - radius, top: center.y - radius, right: center.x + radius, bottom: center.y + radius }
}

unsafe fn ellipse(g: *mut GpGraphics, center: Point, radius: f32, color: u32) {
    let mut brush = null_mut();
    if gp::GdipCreateSolidFill(color, &mut brush) == Status(0) {
        gp::GdipFillEllipse(g, brush as *mut GpBrush, center.x - radius, center.y - radius, radius * 2.0, radius * 2.0);
        gp::GdipDeleteBrush(brush as *mut GpBrush);
    }
}

struct Font(*mut GpFont);

impl Drop for Font {
    fn drop(&mut self) {
        unsafe { gp::GdipDeleteFont(self.0); }
    }
}

struct Family(*mut GpFontFamily);

impl Family {
    fn new(face: &str) -> Option<Self> {
        let name = util::WStr::new(face);
        let mut family = null_mut();
        (unsafe { gp::GdipCreateFontFamilyFromName(name.pcwstr(), null_mut(), &mut family) } == Status(0)).then(|| Self(family))
    }

    fn font(&self, size: f32, style: gp::FontStyle) -> Option<Font> {
        let mut font = null_mut();
        (unsafe { gp::GdipCreateFont(self.0, size, style.0, gp::UnitPixel, &mut font) } == Status(0)).then(|| Font(font))
    }
}

impl Drop for Family {
    fn drop(&mut self) {
        unsafe { gp::GdipDeleteFontFamily(self.0); }
    }
}

struct Fonts {
    format: *mut GpStringFormat,
    body: Family,
    label: Font,
    bold: Font,
    icons: Family,
}

impl Fonts {
    fn new(scale: f32) -> Option<Self> {
        if !parts::gdiplus() {
            return None;
        }
        let (body, label, bold) = [paint::body_face(), "Segoe UI"].into_iter().find_map(|name| {
            let face = Family::new(name)?;
            let label = face.font(12.0 * scale, gp::FontStyleRegular)?;
            let bold = face.font(12.0 * scale, gp::FontStyleBold)?;
            Some((face, label, bold))
        })?;
        let icons = Family::new(paint::icon_face()).or_else(|| Family::new("Segoe MDL2 Assets"))?;
        let mut format = null_mut();
        unsafe {
            if gp::GdipStringFormatGetGenericTypographic(&mut format) != Status(0) {
                return None;
            }
            gp::GdipSetStringFormatFlags(format, gp::StringFormatFlagsNoFitBlackBox.0 | gp::StringFormatFlagsNoClip.0 | gp::StringFormatFlagsNoWrap.0);
            gp::GdipSetStringFormatAlign(format, gp::StringAlignmentCenter);
            gp::GdipSetStringFormatLineAlign(format, gp::StringAlignmentCenter);
        }
        Some(Self { format, body, label, bold, icons })
    }

    fn measure(&self, g: *mut GpGraphics, text: &str, font: &Font) -> f32 {
        let wide = util::WStr::new(text);
        let mut bounds = RectF::default();
        unsafe {
            gp::GdipMeasureString(g, wide.pcwstr(), -1, font.0, &RectF::default(), self.format, &mut bounds, null_mut(), null_mut());
        }
        bounds.Width.ceil()
    }

    unsafe fn text(&self, g: *mut GpGraphics, text: &str, font: &Font, rc: Rect, color: u32) {
        let wide = util::WStr::new(text);
        let rect = RectF { X: rc.left, Y: rc.top, Width: rc.right - rc.left, Height: rc.bottom - rc.top };
        let mut brush = null_mut();
        if gp::GdipCreateSolidFill(color, &mut brush) == Status(0) {
            gp::GdipDrawString(g, wide.pcwstr(), -1, font.0, &rect, self.format, brush as *mut GpBrush);
            gp::GdipDeleteBrush(brush as *mut GpBrush);
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe { gp::GdipDeleteStringFormat(self.format); }
    }
}

struct Layer {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    image: *mut GpBitmap,
}

impl Layer {
    fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut pixels = null_mut();
            let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let mut layer = Self { dc, bmp, old: HGDIOBJ::default(), image: null_mut() };
            if dc.is_invalid() {
                return None;
            }
            layer.old = SelectObject(dc, bmp.into());
            if layer.old.is_invalid() {
                return None;
            }
            // GDI+とUpdateLayeredWindowで, アルファを乗算済みの同じDIBを使う.
            if gp::GdipCreateBitmapFromScan0(width, height, width * 4, PIXEL_FORMAT_32BPP_PARGB, Some(pixels.cast()), &mut layer.image) != Status(0) {
                return None;
            }
            Some(layer)
        }
    }

    fn draw<T>(&self, f: impl FnOnce(*mut GpGraphics) -> T) -> Option<T> {
        let mut graphics = null_mut();
        unsafe {
            if gp::GdipGetImageGraphicsContext(self.image.cast(), &mut graphics) != Status(0) {
                return None;
            }
            gp::GdipSetPageUnit(graphics, gp::UnitPixel);
            gp::GdipSetSmoothingMode(graphics, gp::SmoothingModeAntiAlias);
            gp::GdipSetTextRenderingHint(graphics, gp::TextRenderingHintAntiAliasGridFit);
            gp::GdipGraphicsClear(graphics, 0);
            let result = f(graphics);
            gp::GdipDeleteGraphics(graphics);
            Some(result)
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            if !self.image.is_null() {
                gp::GdipDisposeImage(self.image.cast());
            }
            if !self.old.is_invalid() {
                SelectObject(self.dc, self.old);
            }
            let _ = DeleteObject(self.bmp.into());
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
        }
    }
}
