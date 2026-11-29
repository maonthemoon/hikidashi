//! 設定画面のモード登録(K88). 一覧は設定画面の部品と同じ色と枠で描く.
use super::i18n::tr;
use super::parts::{self, buffered, draw_text, fill, round, s};
use super::theme::{self, pal, FOCUS};
use super::util::{hiword, loword};
use super::{paint, settings};
use hikidashi_core::modering::{self, SlotChoice, MAX_MODE_BUTTONS};
use std::cell::RefCell;
use std::mem::size_of;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, OpenThemeDataForDpi, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("HikidashiModeSlots");
const MENU_CLASS: PCWSTR = w!("HikidashiModeSlotsMenu");
const ROW_HEIGHT: i32 = 36;
const REMOVE_WIDTH: i32 = 34;
pub const HEIGHT: i32 = ROW_HEIGHT * MAX_MODE_BUTTONS as i32;

struct Slots {
    hwnd: HWND,
    names: Vec<String>,
    prefixes: Vec<HWND>,
    font: HFONT,
    row: usize,
    hover: Option<(i32, i32)>,
    press: Option<Press>,
    menu: Option<Menu>,
    escape_held: bool,
}

#[derive(Clone, Copy)]
struct Press {
    row: usize,
    start: (i32, i32),
    drag_threshold: (u32, u32),
    focus_scroll: i32,
    remove: bool,
    filled: bool,
    drag_y: Option<i32>,
}

impl Press {
    fn is_dragging(&self, screen: POINT) -> bool {
        self.filled && !self.remove
            && (self.drag_y.is_some()
                || modering::slot_drag_started(self.start, (screen.x, screen.y), self.drag_threshold))
    }
}

struct Menu {
    hwnd: HWND,
    bounds: RECT,
    padding: i32,
    row_height: i32,
    choices: Vec<SlotChoice>,
    selected: usize,
}

impl Menu {
    fn hit(&self, point: POINT) -> Option<usize> {
        let x = point.x - self.bounds.left;
        let y = point.y - self.bounds.top - self.padding;
        if x < self.padding || x >= self.bounds.right - self.bounds.left - self.padding || y < 0 {
            return None;
        }
        let i = (y / self.row_height) as usize;
        (i < self.choices.len()).then_some(i)
    }
}

thread_local! {
    static SLOTS: RefCell<Option<Slots>> = const { RefCell::new(None) };
}

fn with_slots<T>(h: HWND, f: impl FnOnce(&mut Slots) -> T) -> Option<T> {
    SLOTS.with(|state| state.try_borrow_mut().ok()?.as_mut().filter(|slots| slots.hwnd == h).map(f))
}

pub fn make(hwnd: HWND, names: Vec<String>, prefixes: Vec<HWND>) {
    if !hwnd.is_invalid() {
        SLOTS.with(|state| {
            *state.borrow_mut() = Some(Slots {
                hwnd, names, prefixes, font: HFONT::default(), row: 0, hover: None, press: None, menu: None, escape_held: false,
            });
        });
    }
}

pub fn names(h: HWND) -> Option<Vec<String>> {
    with_slots(h, |slots| slots.names.clone())
}

pub fn refresh(h: HWND) {
    if !h.is_invalid() {
        unsafe { let _ = InvalidateRect(Some(h), None, false); }
    }
}

pub fn register(hinst: HINSTANCE) {
    unsafe {
        let classes: [(PCWSTR, WNDPROC, WNDCLASS_STYLES); 2] = [
            (CLASS, Some(slots_proc), WNDCLASS_STYLES(0)),
            (MENU_CLASS, Some(menu_proc), CS_DROPSHADOW),
        ];
        for (class, proc_, style) in classes {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style,
                lpfnWndProc: proc_,
                hInstance: hinst,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    }
}

fn dpi(h: HWND) -> u32 {
    unsafe { GetDpiForWindow(h) }.max(96)
}

fn client_rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe { let _ = GetClientRect(h, &mut r); }
    r
}

fn mouse_point(lparam: LPARAM) -> POINT {
    POINT { x: loword(lparam.0 as usize) as i16 as i32, y: hiword(lparam.0 as usize) as i16 as i32 }
}

fn screen_point(h: HWND, point: POINT) -> POINT {
    let mut point = point;
    unsafe { let _ = ClientToScreen(h, &mut point); }
    point
}

fn release(h: HWND) {
    unsafe {
        if GetCapture() == h {
            let _ = ReleaseCapture();
        }
    }
}

/// キャプチャを離すとWM_CAPTURECHANGEDが届くので, 先に操作の状態を消す.
fn cancel(h: HWND, release_capture: bool) {
    let menu = with_slots(h, |slots| {
        slots.press = None;
        slots.hover = None;
        slots.menu.take()
    }).flatten();
    if let Some(menu) = menu {
        unsafe { let _ = DestroyWindow(menu.hwnd); }
    }
    if release_capture {
        release(h);
    }
    refresh(h);
}

fn change(h: HWND, edit: impl FnOnce(&mut Slots) -> bool) {
    let changed = with_slots(h, edit) == Some(true);
    refresh(h);
    if changed {
        unsafe {
            if let Ok(parent) = GetParent(h) {
                let id = GetDlgCtrlID(h) as usize;
                SendMessageW(parent, WM_COMMAND, Some(WPARAM(id | (CBN_SELCHANGE as usize) << 16)), Some(LPARAM(h.0 as isize)));
            }
        }
    }
}

fn remove(h: HWND, row: usize) {
    change(h, |slots| {
        let changed = modering::remove_mode(&mut slots.names, row);
        if changed {
            slots.row = slots.row.min(slots.names.len().saturating_sub(1));
        }
        changed
    });
}

fn move_row(h: HWND, row: usize, to: usize) {
    change(h, |slots| {
        let changed = modering::move_mode(&mut slots.names, row, to);
        if changed {
            slots.row = to - usize::from(to > row);
        }
        changed
    });
}

fn open_menu(h: HWND, row: usize) {
    let Some(choices) = with_slots(h, |slots| modering::slot_choices(&slots.names, row)) else { return };
    let Some(selected) = modering::slot_initial_choice(&choices) else { return };
    unsafe {
        let dpi = dpi(h);
        let height = client_rect(h).bottom;
        let origin = screen_point(h, POINT::default());
        let top = POINT { y: origin.y + modering::slot_boundary(height, row), ..origin };
        let bottom = origin.y + modering::slot_boundary(height, row + 1);
        let monitor = MonitorFromPoint(top, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }
        let work = info.rcWork;
        let padding = s(3, dpi);
        let row_height = s(22, dpi).min((work.bottom - work.top - 2 * padding) / choices.len() as i32).max(1);
        let width = s(220, dpi).min(work.right - work.left);
        let height = row_height * choices.len() as i32 + 2 * padding;
        let x = top.x.clamp(work.left, work.right - width);
        let y = if bottom + height <= work.bottom { bottom } else { (top.y - height).max(work.top) };
        let root = GetAncestor(h, GA_ROOT);
        let inst = HINSTANCE(GetWindowLongPtrW(h, GWLP_HINSTANCE) as *mut _);
        let Ok(menu) = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, MENU_CLASS, PCWSTR::null(), WS_POPUP,
            x, y, width, height, Some(root), None, Some(inst), None,
        ) else { return };
        let bounds = RECT { left: x, top: y, right: x + width, bottom: y + height };
        let ready = with_slots(h, |slots| {
            slots.menu = Some(Menu { hwnd: menu, bounds, padding, row_height, choices: choices.into(), selected });
        });
        if ready.is_none() {
            let _ = DestroyWindow(menu);
            return;
        }
        let _ = ShowWindow(menu, SW_SHOWNOACTIVATE);
        SetCapture(h);
        refresh(h);
    }
}

fn choose(h: HWND, choice: usize) {
    let target = with_slots(h, |slots| {
        let menu = slots.menu.as_ref()?;
        (menu.choices.get(choice) != Some(&SlotChoice::Used)).then_some(slots.row)
    }).flatten();
    let Some(row) = target else { return };
    let Some(keyword) = modering::mode_keywords().get(choice) else { return };
    cancel(h, true);
    change(h, |slots| {
        if row < slots.names.len() {
            modering::replace_mode(&mut slots.names, row, keyword.key)
        } else if modering::add_mode(&mut slots.names, keyword.key) {
            slots.row = slots.names.len() - 1;
            true
        } else {
            false
        }
    });
}

fn key_down(h: HWND, key: u16, alt: bool, repeat: bool) -> bool {
    if key == VK_ESCAPE.0 {
        let consume = with_slots(h, |slots| {
            slots.escape_held |= slots.menu.is_some() || slots.press.is_some();
            slots.escape_held
        }) == Some(true);
        if consume { cancel(h, true); }
        return consume;
    }

    let direction = if key == VK_UP.0 { -1 } else if key == VK_DOWN.0 { 1 } else { 0 };
    let activation = key == VK_RETURN.0 || key == VK_SPACE.0;
    if let Some((menu, selected)) = with_slots(h, |slots| {
        let menu = slots.menu.as_mut()?;
        if direction != 0 {
            menu.selected = modering::slot_next_choice(&menu.choices, menu.selected, direction);
        }
        Some((menu.hwnd, menu.selected))
    }).flatten() {
        if direction != 0 {
            refresh(menu);
        } else if activation && !repeat && !alt {
            choose(h, selected);
        }
        return direction != 0 || activation || key == VK_DELETE.0;
    }

    let Some((row, pressing)) = with_slots(h, |slots| (slots.row, slots.press.is_some())) else { return false };
    if pressing {
        return direction != 0 || activation || key == VK_DELETE.0;
    }
    if direction != 0 {
        if alt {
            if let Some(to) = row.checked_add_signed(if direction < 0 { -1 } else { 2 }) {
                move_row(h, row, to);
            }
        } else {
            with_slots(h, |slots| {
                slots.row = (row as i32 + direction).clamp(0, MAX_MODE_BUTTONS as i32 - 1) as usize;
            });
            refresh(h);
        }
    } else if activation && !alt {
        if !repeat { open_menu(h, row); }
    } else if key == VK_DELETE.0 && !alt {
        remove(h, row);
    } else {
        return false;
    }
    true
}

fn mouse_down(h: HWND, point: POINT) {
    let screen = screen_point(h, point);
    if let Some(in_menu) = with_slots(h, |slots| slots.menu.as_ref().map(|menu| menu.hit(screen).is_some())).flatten() {
        if !in_menu { cancel(h, true); }
        return;
    }
    let rect = client_rect(h);
    let scale = dpi(h);
    let Some(row) = modering::slot_at(point.x, point.y, rect.right, rect.bottom) else { return };
    unsafe { let _ = SetFocus(Some(h)); }
    let mut now = screen;
    unsafe { let _ = ScreenToClient(h, &mut now); }
    let drag_threshold = unsafe {
        (GetSystemMetrics(SM_CXDRAG).max(1) as u32, GetSystemMetrics(SM_CYDRAG).max(1) as u32)
    };
    let ready = with_slots(h, |slots| {
        slots.row = row;
        slots.hover = Some((now.x, now.y));
        let remove = modering::slot_remove_hit(point.x, point.y, rect.right, rect.bottom, s(REMOVE_WIDTH, scale), slots.names.len());
        slots.press = Some(Press {
            row, start: (screen.x, screen.y), drag_threshold, focus_scroll: now.y - point.y,
            remove, filled: row < slots.names.len(), drag_y: None,
        });
    });
    if ready.is_some() {
        unsafe { SetCapture(h); }
        refresh(h);
    }
}

fn mouse_move(h: HWND, point: POINT) {
    let screen = screen_point(h, point);
    let rect = client_rect(h);
    let update = with_slots(h, |slots| {
        if let Some(menu) = &mut slots.menu {
            if let Some(i) = menu.hit(screen).filter(|&i| menu.choices[i] != SlotChoice::Used && i != menu.selected) {
                menu.selected = i;
                return Some((menu.hwnd, false));
            }
            return None;
        }
        if let Some(press) = &mut slots.press {
            if press.is_dragging(screen) {
                press.drag_y = Some(point.y);
            }
        }
        let hover = modering::slot_at(point.x, point.y, rect.right, rect.bottom).map(|_| (point.x, point.y));
        let track = slots.hover.is_none() && hover.is_some();
        slots.hover = hover;
        Some((h, track))
    }).flatten();
    if let Some((window, track)) = update {
        if track {
            let mut event = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            unsafe { let _ = TrackMouseEvent(&mut event); }
        }
        refresh(window);
    }
}

fn mouse_up(h: HWND, point: POINT) {
    let screen = screen_point(h, point);
    if let Some(hit) = with_slots(h, |slots| slots.menu.as_ref().map(|menu| menu.hit(screen))).flatten() {
        if let Some(choice) = hit { choose(h, choice); }
        return;
    }
    let Some(press) = with_slots(h, |slots| slots.press.take()).flatten() else { return };
    release(h);
    mouse_move(h, point);
    let rect = client_rect(h);
    let scale = dpi(h);
    let count = with_slots(h, |slots| slots.names.len()).unwrap_or_default();
    if press.is_dragging(screen) {
        move_row(h, press.row, modering::slot_drop_index(point.y, rect.bottom, count));
    } else if modering::slot_at(point.x, point.y - press.focus_scroll, rect.right, rect.bottom) == Some(press.row) {
        if !press.remove {
            open_menu(h, press.row);
        } else if modering::slot_remove_hit(point.x, point.y - press.focus_scroll, rect.right, rect.bottom, s(REMOVE_WIDTH, scale), count) {
            remove(h, press.row);
        }
    }
}

fn paint_slots(h: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(h, &mut ps);
        let rect = client_rect(h);
        let scale = dpi(h);
        let focus = GetFocus() == h;
        buffered(hdc, &rect, |hdc| {
            let p = pal();
            let one = s(1, scale).max(1);
            let border = if focus { (FOCUS, s(2, scale).max(2)) } else { (p.border, one) };
            fill(hdc, &rect, p.bg);
            round(hdc, &rect, s(8, scale), Some(border), p.field);
            with_slots(h, |slots| {
                let icons = paint::font(paint::icon_face(), s(16, scale), 400);
                let width = rect.right;
                let height = rect.bottom;
                let hover = slots.hover.and_then(|(x, y)| modering::slot_at(x, y, width, height));
                let drag = slots.press.and_then(|press| press.drag_y.map(|y| (press.row, y)));
                let row_rect = |top: i32, bottom: i32| RECT { left: border.1, right: width - border.1, top: top.max(border.1), bottom: bottom.min(height - border.1) };
                for i in 0..MAX_MODE_BUTTONS {
                    let r = row_rect(modering::slot_boundary(height, i), modering::slot_boundary(height, i + 1));
                    if i != 0 {
                        fill(hdc, &RECT { bottom: r.top + one, ..r }, p.border_faint);
                    }
                    let selected = focus && slots.row == i;
                    let hot = hover == Some(i) && drag.is_none() && slots.menu.is_none();
                    if selected || hot {
                        let rr = RECT { left: r.left + one, right: r.right - one, top: r.top + one, bottom: r.bottom - one };
                        round(hdc, &rr, s(6, scale), selected.then_some((FOCUS, s(1, scale).max(1))), p.bg_subtle);
                    }
                    let remove_color = hot.then(|| {
                        let (x, y) = slots.hover.unwrap_or_default();
                        if modering::slot_remove_hit(x, y, width, height, s(REMOVE_WIDTH, scale), slots.names.len()) { p.accent_text } else { p.text_tertiary }
                    });
                    draw_row(hdc, r, slots, i, icons, scale, drag.is_some_and(|(row, _)| row == i), remove_color);
                }
                if let Some((row, y)) = drag {
                    let row_height = s(ROW_HEIGHT, scale);
                    let top = (y - row_height / 2).clamp(0, (MAX_MODE_BUTTONS as i32 - 1) * row_height);
                    let r = row_rect(top, top + row_height);
                    round(hdc, &r, s(6, scale), Some((p.accent, one)), p.bg_subtle);
                    draw_row(hdc, r, slots, row, icons, scale, true, None);
                    let line_h = s(2, scale).max(2);
                    let drop_index = modering::slot_drop_index(y, height, slots.names.len());
                    let line_y = (modering::slot_boundary(height, drop_index) - line_h / 2)
                        .clamp(border.1, rect.bottom - border.1 - line_h);
                    fill(hdc, &RECT { left: s(8, scale), right: width - s(8, scale), top: line_y, bottom: line_y + line_h }, p.accent);
                }
                let _ = DeleteObject(icons.into());
            });
        });
        let _ = EndPaint(h, &ps);
    }
}

fn draw_row(hdc: HDC, r: RECT, slots: &Slots, i: usize, icons: HFONT, dpi: u32, faint: bool, remove_color: Option<u32>) {
    let p = pal();
    let mode = slots.names.get(i).and_then(|name| modering::mode_keywords().iter().enumerate().find(|(_, entry)| entry.key == name));
    let number = RECT { left: r.left + s(10, dpi), right: r.left + s(28, dpi), ..r };
    let icon = RECT { left: r.left + s(36, dpi), right: r.left + s(58, dpi), ..r };
    let name = RECT { left: r.left + s(66, dpi), right: r.right - s(REMOVE_WIDTH, dpi), ..r };
    draw_text(hdc, &(i + 1).to_string(), slots.font, p.text_tertiary, number, DT_VCENTER | DT_LEFT);
    let Some((key, mode)) = mode else {
        draw_text(hdc, &tr("Add a mode"), slots.font, p.text_tertiary, name, DT_VCENTER | DT_LEFT);
        return;
    };
    let glyph = paint::line_glyph(&mode.icon, false);
    draw_text(hdc, &glyph.to_string(), icons, p.text_tertiary, icon, DT_VCENTER | DT_CENTER);
    let text = tr(mode.name);
    let color = if faint { p.text_tertiary } else { p.text };
    draw_text(hdc, &text, slots.font, color, name, DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
    if slots.prefixes.get(key).is_some_and(|&h| settings::text(h).trim().is_empty()) {
        let note = RECT { left: name.left + parts::text_width(hdc, &text, slots.font) + s(12, dpi), ..name };
        if note.left < note.right {
            draw_text(hdc, &tr("No keyword"), slots.font, p.text_tertiary, note, DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
        }
    }
    if let Some(color) = remove_color {
        draw_text(hdc, "×", slots.font, color, RECT { left: name.right, ..r }, DT_VCENTER | DT_CENTER);
    }
}

fn paint_menu(h: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(h, &mut ps);
        let rect = client_rect(h);
        let dpi = dpi(h);
        buffered(hdc, &rect, |hdc| {
            SLOTS.with(|state| {
                let state = state.borrow();
                let Some(slots) = state.as_ref() else { return };
                let Some(menu) = slots.menu.as_ref().filter(|menu| menu.hwnd == h) else { return };
                let p = pal();
                let dark = theme::is_dark();
                let theme = if dark { HTHEME::default() } else { OpenThemeDataForDpi(Some(h), w!("Menu"), dpi) };
                let themed = !theme.is_invalid();
                let sys_color = |index| GetSysColor(index).swap_bytes() >> 8;
                let (bg, edge, hot) = if dark {
                    (p.field, p.border, p.selected)
                } else {
                    (sys_color(COLOR_MENU), sys_color(COLOR_MENUTEXT), sys_color(COLOR_MENUHILIGHT))
                };
                round(hdc, &rect, s(6, dpi), Some((edge, s(1, dpi).max(1))), bg);
                if themed {
                    let _ = DrawThemeBackground(theme, hdc, MENU_POPUPBACKGROUND.0, 0, &rect, None);
                    let _ = DrawThemeBackground(theme, hdc, MENU_POPUPBORDERS.0, 0, &rect, None);
                }
                let mut metrics = NONCLIENTMETRICSW { cbSize: size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
                let font = if SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS.0, metrics.cbSize, Some(&mut metrics as *mut _ as *mut _), 0, dpi).is_ok() {
                    CreateFontIndirectW(&metrics.lfMenuFont)
                } else {
                    HFONT::default()
                };
                let owned = !font.is_invalid();
                let font = if owned { font } else { slots.font };
                for (i, (choice, mode)) in menu.choices.iter().zip(modering::mode_keywords()).enumerate() {
                    let top = menu.padding + i as i32 * menu.row_height;
                    let r = RECT { left: menu.padding, top, right: rect.right - menu.padding, bottom: top + menu.row_height };
                    let selected = i == menu.selected;
                    let enabled = *choice != SlotChoice::Used;
                    let state = if !enabled { MPI_DISABLED } else if selected { MPI_HOT } else { MPI_NORMAL };
                    if themed {
                        let _ = DrawThemeBackground(theme, hdc, MENU_POPUPITEM.0, state.0, &r, None);
                    } else if selected {
                        fill(hdc, &r, hot);
                    }
                    let fallback = if dark {
                        if enabled { p.text } else { p.text_tertiary }
                    } else {
                        sys_color(if !enabled { COLOR_GRAYTEXT } else if selected && !themed { COLOR_HIGHLIGHTTEXT } else { COLOR_MENUTEXT })
                    };
                    let color = if themed {
                        GetThemeColor(theme, MENU_POPUPITEM.0, state.0, TMT_TEXTCOLOR).map_or(fallback, |c| c.0.swap_bytes() >> 8)
                    } else {
                        fallback
                    };
                    let label = RECT { left: r.left + s(26, dpi), right: r.right - s(8, dpi), ..r };
                    if *choice != SlotChoice::Available {
                        draw_text(hdc, "✓", font, color, RECT { right: label.left, ..r }, DT_VCENTER | DT_CENTER);
                    }
                    draw_text(hdc, &tr(mode.name), font, color, label, DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                }
                if owned { let _ = DeleteObject(font.into()); }
                if themed { let _ = CloseThemeData(theme); }
            });
        });
        let _ = EndPaint(h, &ps);
    }
}

extern "system" fn menu_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    std::panic::catch_unwind(|| match msg {
        WM_PAINT => { paint_menu(h); LRESULT(0) }
        WM_ERASEBKGND => LRESULT(1),
        _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }).unwrap_or_default()
}

extern "system" fn slots_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    std::panic::catch_unwind(|| slots_inner(h, msg, wparam, lparam))
        .unwrap_or_else(|_| unsafe { DefWindowProcW(h, msg, wparam, lparam) })
}

fn slots_inner(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let key = wparam.0 as u16;
    match msg {
        WM_PAINT => paint_slots(h),
        WM_ERASEBKGND => return LRESULT(1),
        WM_SETFONT => {
            with_slots(h, |slots| slots.font = HFONT(wparam.0 as *mut _));
            refresh(h);
        }
        WM_GETDLGCODE => {
            let escape = key == VK_ESCAPE.0
                && with_slots(h, |slots| slots.escape_held || slots.menu.is_some() || slots.press.is_some()) == Some(true);
            let wants_key = escape || key == VK_RETURN.0 || key == VK_SPACE.0 || key == VK_DELETE.0;
            return LRESULT((DLGC_WANTARROWS | if wants_key { DLGC_WANTMESSAGE } else { 0 }) as isize);
        }
        WM_SETFOCUS => {
            settings::mode_slots_focused(h);
            refresh(h);
        }
        WM_KILLFOCUS => {
            with_slots(h, |slots| slots.escape_held = false);
            cancel(h, true);
        }
        WM_CANCELMODE | WM_MOVE | WM_RBUTTONDOWN => cancel(h, true),
        WM_CAPTURECHANGED => cancel(h, false),
        WM_MOUSEMOVE => mouse_move(h, mouse_point(lparam)),
        WM_MOUSELEAVE => {
            with_slots(h, |slots| slots.hover = None);
            refresh(h);
        }
        WM_LBUTTONDOWN => mouse_down(h, mouse_point(lparam)),
        WM_LBUTTONUP => mouse_up(h, mouse_point(lparam)),
        WM_KEYDOWN | WM_SYSKEYDOWN if key_down(h, key, msg == WM_SYSKEYDOWN, lparam.0 & (1 << 30) != 0) => {}
        WM_KEYUP if key == VK_ESCAPE.0 => { with_slots(h, |slots| slots.escape_held = false); }
        WM_CHAR => {}
        WM_NCDESTROY => {
            cancel(h, true);
            SLOTS.with(|state| {
                let mut state = state.borrow_mut();
                if state.as_ref().is_some_and(|slots| slots.hwnd == h) { *state = None; }
            });
            return unsafe { DefWindowProcW(h, msg, wparam, lparam) };
        }
        _ => return unsafe { DefWindowProcW(h, msg, wparam, lparam) },
    }
    LRESULT(0)
}
