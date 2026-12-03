//! 描画(GDI. GPUで描く仕組みは使わない. I1). 一覧, Tabのメニュー, 入力欄の左の印, 下の線の光り(J2b), 状態の行.

use super::icons::glyph;
use super::system::pick_font;
use super::theme::*;
use super::util::{mix, rgb, wide};
use super::{App, StatusText};
use hikidashi_core::builtin::SysAction;
use hikidashi_core::catalog::Kind;
use hikidashi_core::help;
use hikidashi_core::kill;
use hikidashi_core::router::{split_display_name, Action, Icon, Mode, Row, Source, Sym};
use hikidashi_ext::GuidePart;
use std::borrow::Cow;
use std::sync::OnceLock;
use windows::Win32::Foundation::{RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

fn s(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

/// 使うフォント(本文はNoto Sans JPがなければYu Gothic UI. wakudoriと同じ)
pub struct Fonts {
    pub input: HFONT,
    pub name: HFONT,
    pub name_bold: HFONT,
    pub sub: HFONT,
    pub sub_bold: HFONT,
    pub tag: HFONT,
    pub icon: HFONT,
    pub icon_small: HFONT,
}

pub(super) fn body_face() -> &'static str {
    static F: OnceLock<String> = OnceLock::new();
    F.get_or_init(|| pick_font(&["Noto Sans JP", "Yu Gothic UI", "Meiryo UI", "Segoe UI"]))
}

pub(super) fn icon_face() -> &'static str {
    static F: OnceLock<String> = OnceLock::new();
    F.get_or_init(|| pick_font(&["Segoe Fluent Icons", "Segoe MDL2 Assets"]))
}

pub(super) fn font(face: &str, px: i32, weight: i32) -> HFONT {
    let mut lf = LOGFONTW { lfHeight: -px, lfWeight: weight, lfCharSet: DEFAULT_CHARSET, lfQuality: CLEARTYPE_QUALITY, ..Default::default() };
    let w = wide(face);
    let n = w.len().min(lf.lfFaceName.len());
    lf.lfFaceName[..n].copy_from_slice(&w[..n]);
    unsafe { CreateFontIndirectW(&lf) }
}

impl Fonts {
    pub fn new(dpi: u32) -> Fonts {
        let b = body_face();
        Fonts {
            input: font(b, s(INPUT_FONT, dpi), 400),
            name: font(b, s(NAME_FONT, dpi), 400),
            name_bold: font(b, s(NAME_FONT, dpi), 700),
            sub: font(b, s(SUB_FONT, dpi), 400),
            sub_bold: font(b, s(SUB_FONT, dpi), 700),
            tag: font(b, s(TAG_FONT, dpi), 400),
            icon: font(icon_face(), s(18, dpi), 400),
            icon_small: font(icon_face(), s(15, dpi), 400),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for f in [self.input, self.name, self.name_bold, self.sub, self.sub_bold, self.tag, self.icon, self.icon_small] {
                let _ = DeleteObject(f.into());
            }
        }
    }
}

/// 入力欄の地の色の筆. ライトとダークで1本ずつ作って使い回す(K39)
fn brush_bg() -> HBRUSH {
    static LIGHT_B: OnceLock<isize> = OnceLock::new();
    static DARK_B: OnceLock<isize> = OnceLock::new();
    let b = if is_dark() { &DARK_B } else { &LIGHT_B };
    HBRUSH(*b.get_or_init(|| unsafe { CreateSolidBrush(rgb(pal().bg)).0 as isize }) as *mut _)
}

/// 入力欄の色(WM_CTLCOLOREDIT)
pub fn edit_colors(hdc: HDC) -> HBRUSH {
    unsafe {
        SetTextColor(hdc, rgb(pal().text));
        SetBkColor(hdc, rgb(pal().bg));
    }
    brush_bg()
}

fn fill(hdc: HDC, rc: &RECT, color: u32) {
    unsafe {
        let b = CreateSolidBrush(rgb(color));
        FillRect(hdc, rc, b);
        let _ = DeleteObject(b.into());
    }
}

fn round_fill(hdc: HDC, rc: &RECT, r: i32, color: u32) {
    unsafe {
        let b = CreateSolidBrush(rgb(color));
        let p = CreatePen(PS_SOLID, 1, rgb(color));
        let ob = SelectObject(hdc, b.into());
        let op = SelectObject(hdc, p.into());
        let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, r, r);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        let _ = DeleteObject(b.into());
        let _ = DeleteObject(p.into());
    }
}

fn text_width(hdc: HDC, f: HFONT, t: &str) -> i32 {
    if t.is_empty() {
        return 0;
    }
    let w: Vec<u16> = t.encode_utf16().collect();
    let mut sz = SIZE::default();
    unsafe {
        let old = SelectObject(hdc, f.into());
        let _ = GetTextExtentPoint32W(hdc, &w, &mut sz);
        SelectObject(hdc, old);
    }
    sz.cx
}

fn text_height(hdc: HDC, f: HFONT) -> i32 {
    let mut tm = TEXTMETRICW::default();
    unsafe {
        let old = SelectObject(hdc, f.into());
        let _ = GetTextMetricsW(hdc, &mut tm);
        SelectObject(hdc, old);
    }
    tm.tmHeight
}

/// 空の文字は渡さない(空のVecの先頭は無効な場所で, DrawTextWの中で落ちる. K51)
fn draw_text(hdc: HDC, f: HFONT, t: &str, color: u32, rc: &mut RECT, flags: DRAW_TEXT_FORMAT) {
    if t.is_empty() {
        return;
    }
    let mut w: Vec<u16> = t.encode_utf16().collect();
    unsafe {
        let old = SelectObject(hdc, f.into());
        SetTextColor(hdc, rgb(color));
        DrawTextW(hdc, &mut w, rc, flags | DT_NOPREFIX | DT_SINGLELINE);
        SelectObject(hdc, old);
    }
}

/// 一致した文字を太字にして名前を描く(J7). 入りきらなければ中ほどを「…」にする.
fn draw_name(hdc: HDC, app: &App, name: &str, positions: &[u32], x: i32, y: i32, max_w: i32, color: u32, all_bold: bool, accent_match: bool) {
    if max_w <= 0 || name.is_empty() {
        return;
    }
    let len = name.chars().count();
    let mut bold = vec![all_bold; len];
    for &i in positions {
        if let Some(b) = bold.get_mut(i as usize) {
            *b = true;
        }
    }
    let fonts = [app.fonts.name, app.fonts.name_bold];
    let measure = |limit| {
        let (head, tail) = split_display_name(name, limit);
        let ellipsis = tail.map(|_| ('…', false));
        let tail = tail.unwrap_or_default();
        let head = head.chars().zip(bold.iter().copied());
        let tail = tail.chars().zip(bold[len - tail.chars().count()..].iter().copied());
        let mut runs: Vec<(String, bool, i32)> = Vec::new();
        for (c, b) in head.chain(ellipsis).chain(tail) {
            match runs.last_mut() {
                Some((text, same, _)) if *same == b => text.push(c),
                _ => runs.push((c.to_string(), b, 0)),
            }
        }
        let mut total = 0;
        for (text, b, width) in &mut runs {
            *width = text_width(hdc, fonts[usize::from(*b)], text);
            total += *width;
        }
        (runs, total)
    };
    let (mut runs, total) = measure(len);
    if total > max_w {
        let (mut low, mut high) = (0, len - 1);
        runs.clear();
        while low < high {
            let mid = low + (high - low).div_ceil(2);
            let (candidate, width) = measure(mid);
            if width <= max_w {
                low = mid;
                runs = candidate;
            } else {
                high = mid - 1;
            }
        }
    }
    let mut cx = x;
    for (text, b, width) in runs {
        let ink = if b && accent_match { pal().accent_text } else { color };
        draw_run(hdc, &text, fonts[usize::from(b)], cx, y, ink);
        cx += width;
    }
}

/// 異なる太さの文字を続けて描く. 全部が入らないときは「…」の幅を取ってから切る.
fn draw_runs(hdc: HDC, runs: &[(&str, HFONT, u32)], normal: HFONT, x: i32, y: i32, max_w: i32, color: u32, clip_left: bool) {
    let widths: Vec<_> = runs.iter().map(|&(t, font, _)| text_width(hdc, font, t)).collect();
    let total: i32 = widths.iter().sum();
    let ell = "…";
    let ell_w = text_width(hdc, normal, ell);
    let clipped = total > max_w;
    let mut limit = if clipped { max_w - ell_w } else { max_w };
    if limit < 0 {
        return;
    }
    let mut cx = x;
    let mut skip = 0;
    if clipped && clip_left {
        draw_run(hdc, ell, normal, cx, y, color);
        cx += ell_w;
        skip = total - limit;
    }
    for (&(t, font, ink), width) in runs.iter().zip(widths) {
        let mut part = t;
        let mut w = width;
        if skip > 0 {
            if width <= skip {
                skip -= width;
                continue;
            }
            let available = width - skip;
            let starts: Vec<_> = t.char_indices().map(|(i, _)| i).collect();
            let first = starts.partition_point(|&i| text_width(hdc, font, &t[i..]) > available);
            part = &t[starts.get(first).copied().unwrap_or(t.len())..];
            w = text_width(hdc, font, part);
            skip = 0;
        }
        while w > limit {
            let Some((i, _)) = part.char_indices().next_back() else { break };
            part = &part[..i];
            w = text_width(hdc, font, part);
        }
        if !part.is_empty() {
            draw_run(hdc, part, font, cx, y, ink);
        }
        cx += w;
        limit -= w;
        if !clip_left && part.len() < t.len() {
            break;
        }
    }
    if clipped && !clip_left {
        draw_run(hdc, ell, normal, cx, y, color);
    }
}

fn draw_run(hdc: HDC, text: &str, font: HFONT, x: i32, y: i32, color: u32) {
    let w: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        SetTextColor(hdc, rgb(color));
        let old = SelectObject(hdc, font.into());
        let _ = TextOutW(hdc, x, y, &w);
        SelectObject(hdc, old);
    }
}

fn kind_glyph(k: Kind) -> char {
    match k {
        Kind::App => glyph::OPEN,
        Kind::File => glyph::FILE,
        Kind::Folder => glyph::FOLDER,
        Kind::Bookmark => glyph::BOOKMARK,
        Kind::Window => glyph::WINDOW,
        Kind::Process => glyph::KILL,
        Kind::Setting => glyph::SETTING,
        Kind::System => glyph::POWER,
        Kind::Command => glyph::COMMAND,
    }
}

/// 機能ごとの線のアイコン(K74. Segoe Fluent Icons / Segoe MDL2 Assets の文字)
fn sym_glyph(s: Sym) -> char {
    match s {
        Sym::Apps => '\u{E71D}',
        Sym::Files => glyph::FOLDER,
        Sym::Bookmark => glyph::BOOKMARK,
        Sym::Kill => glyph::KILL,
        Sym::Wsl => glyph::COMMAND,
        Sym::Box => '\u{E7B8}',
        Sym::Globe => glyph::GLOBE,
        Sym::Chat => glyph::CHAT,
        Sym::Clipboard => '\u{E77F}',
        Sym::Save => '\u{E74E}',
        Sym::Calendar => glyph::CALENDAR,
        Sym::Lock => '\u{E72E}',
        Sym::Sleep => '\u{E708}',
        Sym::Trash => '\u{E74D}',
        Sym::Restart => '\u{E777}',
        Sym::Power => glyph::POWER,
        Sym::SignOut => '\u{E748}',
        Sym::Settings => glyph::SETTING,
        Sym::Display => '\u{E7F4}',
        Sym::Reload => '\u{E72C}',
        Sym::Search => '\u{E721}',
        Sym::Help => '\u{E897}',
        Sym::Keyboard => '\u{E765}',
        Sym::Command => glyph::COMMAND,
        Sym::Extension => glyph::CODE,
    }
}

fn draw_glyph(hdc: HDC, app: &App, g: char, x: i32, y: i32, size: i32, color: u32, small: bool) {
    let mut rc = RECT { left: x, top: y, right: x + size, bottom: y + size };
    draw_text(hdc, if small { app.fonts.icon_small } else { app.fonts.icon }, &g.to_string(), color, &mut rc, DT_CENTER | DT_VCENTER);
}

/// 入力欄の左の印(K3)の幅
fn chip_width(app: &App) -> i32 {
    unsafe {
        let hdc = GetDC(Some(app.hwnd));
        let (name, prefix) = chip_label(app);
        let font = app.fonts.tag;
        let mut w = text_width(hdc, font, name) + 2 * s(8, app.dpi);
        if !prefix.is_empty() {
            w += text_width(hdc, font, " ") + text_width(hdc, font, prefix);
        }
        ReleaseDC(Some(app.hwnd), hdc);
        w
    }
}

fn chip_label(app: &App) -> (&'static str, &str) {
    if app.capture {
        return ("hotkey", "");
    }
    app.mode.chip_label(&app.config.prefix)
}

pub(super) fn chip_rect(app: &App) -> RECT {
    let left = s(PAD_X, app.dpi);
    let height = s(26, app.dpi);
    let top = (s(INPUT_H, app.dpi) - height) / 2;
    RECT { left, top, right: left + chip_width(app), bottom: top + height }
}

fn draw_mode_chip(hdc: HDC, app: &App) {
    let d = app.dpi;
    let p = pal();
    let mut rc = chip_rect(app);
    let radius = s(6, d);
    let hover = app.chip_hover && !app.capture;
    let open = app.mode_ring.is_some();
    let neutral = app.mode == Mode::All && !app.capture;
    if hover || open {
        let offset = s(if open { 4 } else { 3 }, d);
        let outer = RECT { left: rc.left - offset, top: rc.top - offset, right: rc.right + offset, bottom: rc.bottom + offset };
        super::parts::round_outline(hdc, &outer, radius + offset, s(2, d), p.accent, false);
    }
    let color = if open {
        super::parts::round(hdc, &rc, radius, Some((p.accent, s(2, d))), p.bg);
        p.accent_text
    } else if neutral {
        if hover {
            round_fill(hdc, &rc, radius, p.bg_subtle);
        }
        let border = if is_dark() { p.border } else { 0xC4C1B6 };
        super::parts::round_outline(hdc, &rc, radius, s(1, d).max(1), border, false);
        if hover { p.text } else { p.text_tertiary }
    } else {
        round_fill(hdc, &rc, radius, p.bg_muted);
        p.text
    };
    let (name, prefix) = chip_label(app);
    let font = app.fonts.tag;
    if prefix.is_empty() {
        draw_text(hdc, font, name, color, &mut rc, DT_CENTER | DT_VCENTER);
    } else {
        let padding = s(8, d);
        rc.left += padding;
        rc.right -= padding;
        let mut name_rect = rc;
        draw_text(hdc, font, name, color, &mut name_rect, DT_VCENTER);
        rc.left += text_width(hdc, font, name) + text_width(hdc, font, " ");
        let prefix_color = if open { mix(p.accent_text, p.bg, 0.55) } else { p.text_tertiary };
        draw_text(hdc, font, prefix, prefix_color, &mut rc, DT_VCENTER | DT_END_ELLIPSIS);
    }
}

/// 入力欄の下の線の場所. 書く窓(K22)では下の案内の上
fn line_rect(app: &App, width: i32, height: i32) -> RECT {
    let y = if app.composing() { height - s(STATUS_H, app.dpi) - s(2, app.dpi) } else { s(INPUT_H, app.dpi) - s(2, app.dpi) };
    RECT { left: 0, top: y, right: width, bottom: y + s(2, app.dpi) }
}

pub fn invalidate_line(app: &App) {
    unsafe {
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(app.hwnd, &mut rc);
        let lr = line_rect(app, rc.right, rc.bottom);
        let _ = InvalidateRect(Some(app.hwnd), Some(&lr), false);
    }
}

fn icon_of(row: &Row) -> (Option<String>, char) {
    let path = match &row.icon {
        Icon::Path(p) => Some(p.clone()),
        Icon::Kind(Kind::Folder) => Some(super::icons::FOLDER_KEY.to_string()),
        _ => None,
    };
    (path, line_glyph(&row.icon, row.tag == "folder"))
}

pub(super) fn line_glyph(icon: &Icon, is_folder: bool) -> char {
    match icon {
        Icon::Path(_) if is_folder => glyph::FOLDER,
        Icon::Path(_) => glyph::FILE,
        Icon::Kind(k) => kind_glyph(*k),
        Icon::Calc => glyph::CALC,
        Icon::ChatGpt => glyph::CHAT,
        Icon::Google => glyph::GLOBE,
        Icon::Web => glyph::LINK,
        Icon::Favicon(_) => glyph::BOOKMARK,
        Icon::Clip => glyph::COPY,
        Icon::Calendar => glyph::CALENDAR,
        Icon::Symbol(s) => sym_glyph(*s),
    }
}

/// キーワードのタグ(K74): 角の丸い地に`cal`と, 空白を打つ印(`␣`の形を線で描く. `space`のときだけ. K85). 右端を`right`にそろえ, 左端を返す
fn draw_keyword_chip(hdc: HDC, app: &App, kw: &str, space: bool, right: i32, y: i32, rh: i32, selected: bool) -> i32 {
    let d = app.dpi;
    let tw = text_width(hdc, app.fonts.tag, kw);
    let (gap, mark, padx) = if space { (s(5, d), s(9, d), s(7, d)) } else { (0, 0, s(7, d)) };
    let cw = padx + tw + gap + mark + padx;
    let ch = s(22, d);
    let top = y + (rh - ch) / 2;
    let crc = RECT { left: right - cw, top, right, bottom: top + ch };
    let bg = if selected { pal().bg } else { mix(pal().bg, pal().accent, 0.10) };
    round_fill(hdc, &crc, s(6, d), bg);
    let mut trc = RECT { left: crc.left + padx, top: crc.top, right: crc.left + padx + tw, bottom: crc.bottom };
    draw_text(hdc, app.fonts.tag, kw, pal().accent_text, &mut trc, DT_VCENTER | DT_LEFT);
    if !space {
        return crc.left;
    }
    // 空白の印: 下の横線と, 両端の短い縦線
    let (mx, my, t) = (crc.left + padx + tw + gap, crc.top + ch / 2 + s(3, d), s(1, d).max(1));
    let h = s(3, d);
    let c = mix(pal().accent_text, bg, 0.35);
    fill(hdc, &RECT { left: mx, top: my, right: mx + mark, bottom: my + t }, c);
    fill(hdc, &RECT { left: mx, top: my - h, right: mx + t, bottom: my + t }, c);
    fill(hdc, &RECT { left: mx + mark - t, top: my - h, right: mx + mark, bottom: my + t }, c);
    crc.left
}

pub fn paint(app: &mut App) {
    let _d = super::diag::doing("paint");
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(app.hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(app.hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        // ちらつかないよう, 裏で描いてから写す
        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem, bmp.into());
        SetBkMode(mem, TRANSPARENT);
        fill(mem, &rc, pal().bg);
        let d = app.dpi;

        if app.composing() {
            paint_compose(mem, app, w, h);
            let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
            SelectObject(mem, old_bmp);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            let _ = EndPaint(app.hwnd, &ps);
            return;
        }

        draw_mode_chip(mem, app);

        // 入力欄の下の線. 打つたびに一瞬クレイ色に光る(J2b)
        let lr = line_rect(app, w, h);
        let base = RECT { left: 0, top: lr.bottom - s(1, d).max(1), right: w, bottom: lr.bottom };
        fill(mem, &lr, pal().bg);
        fill(mem, &base, pal().border_faint);
        if let Some(g) = app.glow {
            let e = g.elapsed().as_secs_f32() * 1000.0;
            let k = if e < 80.0 { e / 80.0 } else { 1.0 - (e - 80.0) / 600.0 };
            if k > 0.0 {
                fill(mem, &lr, mix(pal().border_faint, pal().accent, k));
            }
        }

        let mut y = s(INPUT_H, d);
        let pad = s(LIST_PAD, d);
        if let Some(menu) = &app.menu {
            let mut trc = RECT { left: s(PAD_X, d), top: y + s(6, d), right: w - s(PAD_X, d), bottom: y + s(MENU_TITLE_H, d) };
            draw_text(mem, app.fonts.sub, &menu.title, pal().text_tertiary, &mut trc, DT_VCENTER | DT_END_ELLIPSIS);
            y += s(MENU_TITLE_H, d) + pad;
            for (i, it) in menu.items.iter().enumerate() {
                let rr = RECT { left: pad, top: y, right: w - pad, bottom: y + s(ROW_H, d) };
                if i == menu.sel {
                    draw_selected_row(mem, &rr, d);
                }
                let isz = s(ICON, d);
                draw_glyph(mem, app, it.glyph, pad + s(12, d), y + (s(ROW_H, d) - isz) / 2, isz, pal().text_secondary, true);
                let mut label = RECT { left: row_text_left(pad, d), right: rr.right - s(12, d), ..rr };
                draw_text(mem, app.fonts.name, &it.label, pal().text, &mut label, DT_VCENTER | DT_END_ELLIPSIS);
                y += s(ROW_H, d);
            }
            y += pad;
            let mut frc = RECT { left: s(PAD_X, d), top: y, right: w - s(PAD_X, d), bottom: y + s(STATUS_H, d) };
            fill(mem, &RECT { left: 0, top: y, right: w, bottom: y + 1 }, pal().border_faint);
            draw_text(mem, app.fonts.sub, "Enter Run    ← Back", pal().text_tertiary, &mut frc, DT_VCENTER);
        } else if !app.rows.is_empty() {
            y += pad;
            let vis = app.visible_rows();
            let top = app.top;
            let rows: Vec<Row> = app.rows[top..top + vis].to_vec();
            let list_top = y;
            for (i, row) in rows.iter().enumerate() {
                draw_row(mem, app, row, top + i, top + i == app.sel && !app.nothing_selected(), pad, y, w);
                y += s(ROW_H, d);
            }
            // 画面の外に行があるときは, 右端に細いスクロールの印を描く(C2)
            let max_top = app.max_top();
            if max_top > 0 && vis > 0 {
                let track = (vis as i32) * s(ROW_H, d);
                let thumb = (track * vis as i32 / app.rows.len() as i32).max(s(16, d));
                let ty = list_top + (track - thumb) * top as i32 / max_top as i32;
                let bw = s(3, d).max(2);
                let x = w - s(4, d) - bw / 2;
                round_fill(mem, &RECT { left: x, top: ty, right: x + bw, bottom: ty + thumb }, bw, pal().border);
            }
            y += pad;
        }

        // 状態の行(索引を作っている, 設定の書き間違い, エラーなど)
        if app.menu.is_none() {
            if let Some(status) = app.status_text() {
                let top = h - s(STATUS_H, d);
                fill(mem, &RECT { left: 0, top, right: w, bottom: h }, pal().bg_subtle);
                let mut src = RECT { left: s(PAD_X, d), top, right: w - s(PAD_X, d), bottom: h };
                match status {
                    StatusText::Message(text, error) => {
                        draw_text(mem, app.fonts.sub, &text, if error { pal().danger } else { pal().text_tertiary }, &mut src, DT_VCENTER | DT_END_ELLIPSIS);
                    }
                    StatusText::Shortcuts(hints) => draw_shortcuts(mem, app.fonts.sub, src, &hints),
                }
            }
        }
        let _ = y;

        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        let _ = EndPaint(app.hwnd, &ps);
    }
}

fn draw_shortcuts(hdc: HDC, font: HFONT, mut rc: RECT, hints: &[(&str, &str)]) {
    let p = pal();
    for (i, (key, description)) in hints.iter().enumerate() {
        let separator = if i + 1 < hints.len() { " · " } else { "" };
        let text = format!(" {description}{separator}");
        for (part, color) in [(*key, p.text_secondary), (&text, p.text_tertiary)] {
            if rc.left >= rc.right {
                return;
            }
            let mut segment = rc;
            draw_text(hdc, font, part, color, &mut segment, DT_VCENTER | DT_END_ELLIPSIS);
            rc.left += text_width(hdc, font, part);
        }
    }
}

/// 下の線(J2b)を描く. 打つたびに一瞬クレイ色に光る
fn draw_line(hdc: HDC, app: &App, w: i32, h: i32) {
    let d = app.dpi;
    let lr = line_rect(app, w, h);
    let base = RECT { left: 0, top: lr.bottom - s(1, d).max(1), right: w, bottom: lr.bottom };
    fill(hdc, &lr, pal().bg);
    fill(hdc, &base, pal().border_faint);
    if let Some(g) = app.glow {
        let e = g.elapsed().as_secs_f32() * 1000.0;
        let k = if e < 80.0 { e / 80.0 } else { 1.0 - (e - 80.0) / 600.0 };
        if k > 0.0 {
            fill(hdc, &lr, mix(pal().border_faint, pal().accent, k));
        }
    }
}

/// 長い質問を書く窓(K22). 中身はRichEditが描くので, 下の線と案内だけ
fn paint_compose(hdc: HDC, app: &App, w: i32, h: i32) {
    let d = app.dpi;
    draw_line(hdc, app, w, h);
    let top = h - s(STATUS_H, d);
    fill(hdc, &RECT { left: 0, top, right: w, bottom: h }, pal().bg_subtle);
    let text = app.compose.as_ref().map(|c| c.text()).unwrap_or_default();
    let count = hikidashi_core::compose::status_text(&text, &app.config.chatgpt, app.chatgpt_preload.available);
    let cw = text_width(hdc, app.fonts.sub, &count);
    let pad = s(PAD_X, d);
    let mut crc = RECT { left: (w - pad - cw).max(pad), top, right: w - pad, bottom: h };
    draw_text(hdc, app.fonts.sub, &count, pal().text_tertiary, &mut crc, DT_VCENTER | DT_RIGHT | DT_END_ELLIPSIS);
    let (t, err) = app.status_message().unwrap_or_else(|| ("Ctrl+↑  Earlier questions".into(), false));
    let mut src = RECT { left: pad, top, right: crc.left - s(12, d), bottom: h };
    if src.left < src.right {
        draw_text(hdc, app.fonts.sub, &t, if err { pal().danger } else { pal().text_tertiary }, &mut src, DT_VCENTER | DT_END_ELLIPSIS);
    }
    // 上の帯(K24のQ2): 左にChatGPTの印(接頭辞の印と同じ形), 右にキーの案内
    let bh = s(COMPOSE_BAND, d);
    fill(hdc, &RECT { left: 0, top: 0, right: w, bottom: bh }, pal().bg_subtle);
    fill(hdc, &RECT { left: 0, top: bh - s(1, d).max(1), right: w, bottom: bh }, pal().border_faint);
    let label = "ChatGPT";
    let cw = text_width(hdc, app.fonts.tag, label) + s(16, d);
    let ch = s(24, d);
    let ct = (bh - ch) / 2;
    let crc = RECT { left: s(PAD_X, d), top: ct, right: s(PAD_X, d) + cw, bottom: ct + ch };
    round_fill(hdc, &crc, s(6, d), pal().bg_muted);
    let mut trc = crc;
    draw_text(hdc, app.fonts.tag, label, pal().text, &mut trc, DT_CENTER | DT_VCENTER);
    let keys = "Enter  Open ChatGPT     Shift+Enter  New line     Esc  Close";
    let mut krc = RECT { left: crc.right + s(12, d), top: 0, right: w - s(PAD_X, d), bottom: bh };
    draw_text(hdc, app.fonts.sub, keys, pal().text_tertiary, &mut krc, DT_VCENTER | DT_RIGHT | DT_END_ELLIPSIS);
}

/// 帯(K52): 区切りごとの小さな箱. 上に名前, 下にビット
fn draw_band(hdc: HDC, app: &App, band: &[hikidashi_ext::Seg], pad: i32, y: i32, w: i32) {
    let d = app.dpi;
    let p = pal();
    let (top, bottom) = (y + s(5, d), y + s(ROW_H, d) - s(5, d));
    let mut x = pad + s(12, d);
    let right = w - pad - s(8, d);
    for (i, g) in band.iter().enumerate() {
        if i > 0 {
            x += s(if g.gap { 8 } else { 2 }, d);
        }
        let bw = text_width(hdc, app.fonts.sub, &g.label).max(text_width(hdc, app.fonts.tag, &g.bits)) + s(12, d);
        if x + bw > right {
            break;
        }
        let rc = RECT { left: x, top, right: x + bw, bottom };
        let edge = matches!(g.kind.as_str(), "ssc" | "b");
        let c = match g.kind.as_str() {
            "sa" => mix(p.bg, p.accent, 0.30),
            "cmd" => mix(p.bg, p.blue, 0.22),
            "bc" => mix(p.bg, p.teal, 0.25),
            "addr" => mix(p.bg, p.gold, 0.32),
            "data" => p.ok_bg,
            "mask" => mix(p.bg, p.purple, 0.24),
            "p" => mix(p.bg, p.text, 0.32),
            "ssc" | "b" => p.border,
            _ => mix(p.bg, p.text, 0.10),
        };
        round_fill(hdc, &rc, s(6, d), if g.bad { p.danger } else { c });
        // SSCとB, 誤りのあるフレームは枠だけ
        if edge || g.bad {
            let t = s(if g.bad { 2 } else { 1 }, d).max(1);
            let inner = RECT { left: rc.left + t, top: rc.top + t, right: rc.right - t, bottom: rc.bottom - t };
            round_fill(hdc, &inner, s(5, d), if edge { p.bg } else { c });
        }
        let mid = if g.bits.is_empty() { bottom } else { (top + bottom) / 2 };
        let mut lrc = RECT { left: rc.left, top: rc.top, right: rc.right, bottom: mid };
        draw_text(hdc, app.fonts.sub, &g.label, p.text_secondary, &mut lrc, DT_CENTER | DT_VCENTER);
        let mut brc = RECT { left: rc.left, top: mid, right: rc.right, bottom: rc.bottom };
        draw_text(hdc, app.fonts.tag, &g.bits, p.text, &mut brc, DT_CENTER | DT_VCENTER);
        x += bw;
    }
}

fn draw_selected_row(hdc: HDC, r: &RECT, dpi: u32) {
    round_fill(hdc, r, s(8, dpi), pal().bg_muted);
    super::parts::selection_mark(hdc, r, dpi);
}

fn draw_guide(hdc: HDC, app: &App, guide: &[GuidePart], mut rc: RECT) {
    let p = pal();
    let d = app.dpi;
    let space = text_width(hdc, app.fonts.name, " ");
    for part in guide {
        let now = part.state == "now";
        let font = if now && !app.fonts.name_bold.is_invalid() { app.fonts.name_bold } else { app.fonts.name };
        let pad = if now { s(5, d) } else { 0 };
        if rc.left + 2 * pad >= rc.right {
            break;
        }
        let right = (rc.left + text_width(hdc, font, &part.text) + 2 * pad).min(rc.right);
        let color = match part.state.as_str() {
            "now" => p.accent_text,
            "done" => p.text_tertiary,
            _ => p.text_secondary,
        };
        if now {
            // RoundRectには半径の2倍を渡す.
            round_fill(hdc, &RECT { right, ..rc }, s(8, d), mix(p.bg, p.accent, 0.22));
        }
        let mut text = RECT { left: rc.left + pad, right: right - pad, ..rc };
        draw_text(hdc, font, &part.text, color, &mut text, DT_VCENTER | DT_END_ELLIPSIS);
        rc.left = right + space;
    }
}

fn draw_row(hdc: HDC, app: &mut App, row: &Row, index: usize, selected: bool, pad: i32, y: i32, w: i32) {
    let d = app.dpi;
    let rh = s(ROW_H, d);
    let rr = RECT { left: pad, top: y, right: w - pad, bottom: y + rh };
    if selected {
        draw_selected_row(hdc, &rr, d);
    }
    let guide = app.ext.guides.get(index).filter(|g| app.ext.view && !g.is_empty());
    if app.ext.view && guide.is_none() {
        if let Some(b) = app.ext.bands.get(index).filter(|b| !b.is_empty()) {
            draw_band(hdc, app, b, pad, y, w);
            return;
        }
    }
    let bad = app.ext.view && app.ext.bads.get(index).copied().unwrap_or(false);
    // アイコン(K2)
    let isz = s(ICON, d);
    let ix = pad + s(12, d);
    let iy = y + (rh - isz) / 2;
    let (path, g) = icon_of(row);
    let drawn = match (&path, &row.icon) {
        (Some(p), _) => app.icons.draw(hdc, p, ix, iy),
        // ブックマークはサイトのアイコン(favicon. 2026-11-24)
        (None, Icon::Favicon(url)) => {
            let png = app.favicons.lock().unwrap().get(url).cloned();
            app.icons.draw_png(hdc, url, png.as_deref(), ix, iy)
        }
        _ => false,
    };
    if !drawn {
        draw_glyph(hdc, app, g, ix, iy, isz, pal().text_secondary, false);
    }
    // 右端の種類(K9). killはクレイ色
    let confirmation = row_confirm(app, row, selected);
    let confirm = confirmation.is_some();
    // `?`の一覧のキーワードの行は, 種類の代わりにキーワードのタグ(K74)
    let tx = if let Some((kw, space)) = help::keyword_chip(row) {
        draw_keyword_chip(hdc, app, kw, space, w - pad - s(12, d), y, rh, selected)
    } else {
        let counted = match row.action {
            Action::Item { source: Source::Processes, index } => app.item_ref(Source::Processes, index).and_then(kill::counted_tag),
            _ => None,
        };
        let tag = counted.as_deref().unwrap_or(row.tag);
        let tx = row_tag_left(hdc, app, tag, pad, w);
        let mut trc = RECT { left: tx, top: y, right: w - pad - s(12, d), bottom: y + rh };
        draw_text(hdc, app.fonts.tag, tag, if row.warn || confirm { pal().accent_text } else { pal().text_tertiary }, &mut trc, DT_VCENTER | DT_RIGHT);
        tx
    };

    let nx = row_text_left(pad, d);
    let max_w = tx - s(12, d) - nx;
    let name_h = text_height(hdc, app.fonts.name);
    let ended = matches!(row.action, Action::Appointment { ended: true, .. });
    let p = pal();
    let (name, sub, color) = if let Some((name, sub)) = &confirmation {
        (*name, sub.as_ref(), p.accent_text)
    } else {
        let color = if ended { p.text_tertiary } else if bad { p.danger } else { p.text };
        (row.name.as_str(), row.sub.as_str(), color)
    };
    let positions = if confirm { &[][..] } else { &row.positions };
    let accent_match = is_dark() && !confirm && !ended;
    let (top, sub_rect) = if sub.is_empty() {
        (y + (rh - name_h) / 2, None)
    } else {
        let (top, rect) = row_text_rect(hdc, app, y, nx, nx + max_w, name_h);
        (top, Some(rect))
    };
    if let Some(guide) = guide {
        draw_guide(hdc, app, guide, RECT { left: nx, top, right: nx + max_w, bottom: top + name_h });
    } else {
        draw_name(hdc, app, name, positions, nx, top, max_w, color, confirm, accent_match);
    }
    if let Some(mut src) = sub_rect {
        let sub_color = if ended {
            mix(p.text_tertiary, if selected { p.bg_muted } else { p.bg }, 0.5)
        } else {
            p.text_tertiary
        };
        if !confirm && (row.sub_full_path.is_some() || !row.sub_bold.is_empty()) {
            let runs = sub_runs(app, row);
            draw_runs(hdc, &runs, app.fonts.sub, src.left, src.top, max_w, sub_color, row.sub_full_path.is_some());
        } else {
            let flags = if !confirm && uses_path_ellipsis(row) { DT_PATH_ELLIPSIS } else { DT_END_ELLIPSIS };
            draw_text(hdc, app.fonts.sub, sub, sub_color, &mut src, flags);
        }
    }
}

fn row_confirm<'a>(app: &App, row: &'a Row, selected: bool) -> Option<(&'a str, Cow<'static, str>)> {
    if !selected {
        return None;
    }
    let target = app.confirm.as_deref()?;
    let Action::Item { source, index } = row.action else { return None };
    let item = app.item_ref(source, index)?;
    if item.target != target {
        return None;
    }
    match source {
        Source::System => Some((SysAction::from_id(target)?.confirm_text(), "Esc to cancel".into())),
        Source::Processes => Some((&row.name, kill::confirmation(item)?)),
        _ => None,
    }
}

fn row_tag_left(hdc: HDC, app: &App, tag: &str, pad: i32, w: i32) -> i32 {
    w - pad - s(12, app.dpi) - text_width(hdc, app.fonts.tag, tag)
}

fn row_text_left(pad: i32, dpi: u32) -> i32 {
    pad + 2 * s(12, dpi) + s(ICON, dpi)
}

fn row_text_rect(hdc: HDC, app: &App, y: i32, left: i32, right: i32, name_h: i32) -> (i32, RECT) {
    let gap = s(1, app.dpi);
    let sub_h = text_height(hdc, app.fonts.sub);
    let name_top = y + (s(ROW_H, app.dpi) - name_h - sub_h - gap) / 2;
    let top = name_top + name_h + gap;
    (name_top, RECT { left, top, right, bottom: top + sub_h })
}

fn uses_path_ellipsis(row: &Row) -> bool {
    row.sub_bold.is_empty() && row.tag != Kind::Process.tag() && row.sub.contains('\\')
}

fn is_path_row(row: &Row) -> bool {
    matches!(row.action, Action::File { .. } | Action::Path(_) | Action::BoxUrl { local: Some(_), .. })
}

fn is_plain_path_subtitle(sub: &str) -> bool {
    !sub.contains(" · ")
        && (sub.starts_with(r"\\")
            || sub.as_bytes().get(1) == Some(&b':')
                && sub.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && sub.as_bytes().get(2) == Some(&b'\\'))
}

fn has_ellipsizable_path_subtitle(row: &Row) -> bool {
    row.sub_full_path.is_some()
        || uses_path_ellipsis(row) && is_plain_path_subtitle(&row.sub)
}

pub(super) fn has_path_subtitle(app: &App, index: usize) -> bool {
    app.rows.get(index).is_some_and(|row| is_path_row(row) && has_ellipsizable_path_subtitle(row))
}

fn sub_runs<'a>(app: &App, row: &'a Row) -> Vec<(&'a str, HFONT, u32)> {
    let sub = &row.sub;
    let bytes: Vec<_> = sub.char_indices().map(|(i, _)| i).chain(std::iter::once(sub.len())).collect();
    let color = pal().text_tertiary;
    let mut runs = Vec::new();
    let mut end = 0;
    for &(from, to) in &row.sub_bold {
        let start = bytes[from as usize];
        runs.push((&sub[end..start], app.fonts.sub, color));
        end = bytes[to as usize];
        runs.push((&sub[start..end], app.fonts.sub_bold, color));
    }
    runs.push((&sub[end..], app.fonts.sub, color));
    runs
}

/// 描画と同じ幅で収まるかを調べ, 省略された2行目の上にいるときだけパスを返す.
pub(super) fn path_tip_at(app: &App, index: usize, x: i32, y: i32) -> Option<(&str, RECT)> {
    let row = app.rows.get(index)?;
    if row.sub.is_empty() || row_confirm(app, row, index == app.sel && !app.nothing_selected()).is_some()
        || help::keyword_chip(row).is_some()
        || (app.ext.view && app.ext.bands.get(index).is_some_and(|b| !b.is_empty()))
        || !is_path_row(row)
        || !has_ellipsizable_path_subtitle(row)
    {
        return None;
    }
    let d = app.dpi;
    let pad = s(LIST_PAD, d);
    let top = app.top.min(app.rows.len().saturating_sub(app.visible_rows()));
    let row_y = s(INPUT_H, d) + pad + index.checked_sub(top)? as i32 * s(ROW_H, d);
    unsafe {
        let mut rc = RECT::default();
        GetClientRect(app.hwnd, &mut rc).ok()?;
        let hdc = GetDC(Some(app.hwnd));
        if hdc.is_invalid() {
            return None;
        }
        let left = row_text_left(pad, d);
        let right = row_tag_left(hdc, app, row.tag, pad, rc.right) - s(12, d);
        let (_, sub) = row_text_rect(hdc, app, row_y, left, right, text_height(hdc, app.fonts.name));
        let on_sub = x >= sub.left && x < sub.right && y >= sub.top && y < sub.bottom;
        let show = on_sub && match &row.sub_full_path {
            Some(path) => path != &row.sub || sub_runs(app, row).iter().map(|&(t, f, _)| text_width(hdc, f, t)).sum::<i32>() > right - left,
            None => {
                let mut text: Vec<_> = row.sub.encode_utf16().collect();
                let old = SelectObject(hdc, app.fonts.sub.into());
                let mut measured = sub;
                DrawTextW(hdc, &mut text, &mut measured, DT_CALCRECT | DT_NOPREFIX | DT_SINGLELINE);
                SelectObject(hdc, old);
                measured.right > right
            }
        };
        ReleaseDC(Some(app.hwnd), hdc);
        show.then(|| (row.sub_full_path.as_deref().unwrap_or(&row.sub), sub))
    }
}

#[cfg(test)]
mod path_subtitle_tests {
    use super::is_plain_path_subtitle;

    #[test]
    fn plain_path_subtitle_requires_a_path_at_the_start() {
        assert!(is_plain_path_subtitle(r"C:\work\file.txt"));
        assert!(is_plain_path_subtitle(r"\\nas01\share\file.txt"));
        assert!(!is_plain_path_subtitle("Not found · C:\\work"));
        assert!(!is_plain_path_subtitle("File · 2026-12-02 · C:\\work"));
        assert!(!is_plain_path_subtitle("Open in browser · C:\\work"));
        assert!(!is_plain_path_subtitle("relative\\path"));
    }
}
