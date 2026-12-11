//! 検索の入力欄で, 日本語入力の変換中の文字を入力欄の中に描く(K123).
//! 標準のテキストボックスは変換中の文字を日本語入力の小窓(白い地)に描くので, その小窓を出さず,
//! 変換中の文字をカーソルの位置に入力欄と同じ色で描き, 下線を引く. 後ろの文字は右へずらして描く.
//! 考え方はwakudoriの編集の窓(`src/EditForm.Text.cs`)と同じ.

use super::paint;
use super::theme::pal;
use super::util::rgb;
use std::cell::RefCell;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreatePen, DeleteObject, GetDC, GetTextExtentPoint32W, GetTextMetricsW, IntersectClipRect, LineTo, MoveToEx, ReleaseDC, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, TextOutW, HFONT, OPAQUE, PS_SOLID, TEXTMETRICW,
};
use windows::Win32::UI::Controls::{EM_GETRECT, EM_GETSEL, EM_POSFROMCHAR, EM_REPLACESEL};
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow, CANDIDATEFORM, CFS_EXCLUDE, GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR,
    ISC_SHOWUICOMPOSITIONWINDOW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW, HideCaret, SendMessageW, SetCaretPos, ShowCaret, WM_GETFONT};

thread_local! {
    /// 変換中の文字(UTF-16)と, その中のカーソルの位置
    static COMP: RefCell<(Vec<u16>, usize)> = const { RefCell::new((Vec::new(), 0)) };
}

/// `WM_IME_SETCONTEXT`: 変換中の文字の小窓を出さない(候補の一覧は出す)
pub fn set_context(lparam: LPARAM) -> LPARAM {
    LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize))
}

pub fn active() -> bool {
    COMP.with(|c| !c.borrow().0.is_empty())
}

fn read_string(ctx: windows::Win32::UI::Input::Ime::HIMC, kind: windows::Win32::UI::Input::Ime::IME_COMPOSITION_STRING) -> Vec<u16> {
    unsafe {
        let bytes = ImmGetCompositionStringW(ctx, kind, None, 0);
        let mut buf = vec![0u16; (bytes.max(0) as usize) / 2];
        if !buf.is_empty() {
            ImmGetCompositionStringW(ctx, kind, Some(buf.as_mut_ptr().cast()), (buf.len() * 2) as u32);
        }
        buf
    }
}

/// 同じ文のログは1回だけ(知らせは打つたびに来るので)
pub fn log_once(line: &str) {
    thread_local! {
        static SEEN: RefCell<std::collections::HashSet<String>> = RefCell::new(std::collections::HashSet::new());
    }
    if SEEN.with(|s| s.borrow_mut().insert(line.to_owned())) {
        super::storage::log(line);
    }
}

/// `WM_IME_COMPOSITION`: 確定した文字があれば入力欄に入れ, 変換中の文字を読み直して描き直す.
/// 既定の処理には渡さない(渡すと日本語入力が小窓を出す)
pub fn composition(hwnd: HWND, flags: u32) {
    let (result, comp, cursor) = unsafe {
        let ctx = ImmGetContext(hwnd);
        if ctx.is_invalid() {
            return;
        }
        let result = if flags & GCS_RESULTSTR.0 != 0 { read_string(ctx, GCS_RESULTSTR) } else { Vec::new() };
        let comp = if flags & GCS_COMPSTR.0 != 0 { read_string(ctx, GCS_COMPSTR) } else { Vec::new() };
        let pos = if flags & GCS_CURSORPOS.0 != 0 { ImmGetCompositionStringW(ctx, GCS_CURSORPOS, None, 0) } else { comp.len() as i32 };
        let _ = ImmReleaseContext(hwnd, ctx);
        let cursor = if pos >= 0 && (pos as usize) <= comp.len() { pos as usize } else { comp.len() };
        (result, comp, cursor)
    };
    log_once(&format!("ime: composition flags {:#x}", flags & 0xFFFF));
    COMP.with(|c| *c.borrow_mut() = (comp, cursor));
    if !result.is_empty() {
        let mut text = result;
        text.push(0);
        unsafe {
            // 選んでいる文字を置き換える(元に戻せる)
            SendMessageW(hwnd, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(text.as_ptr() as isize)));
        }
    }
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, true);
    }
}

/// `WM_IME_ENDCOMPOSITION`: 変換が終わった
pub fn clear(hwnd: HWND) {
    let was = active();
    COMP.with(|c| *c.borrow_mut() = (Vec::new(), 0));
    if was {
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, true);
        }
    }
}

fn text_of(hwnd: HWND) -> Vec<u16> {
    unsafe {
        let n = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        buf.truncate(got);
        buf
    }
}

fn selection(hwnd: HWND) -> (usize, usize) {
    let (mut s, mut e) = (0u32, 0u32);
    unsafe {
        SendMessageW(hwnd, EM_GETSEL, Some(WPARAM(&mut s as *mut _ as usize)), Some(LPARAM(&mut e as *mut _ as isize)));
    }
    (s as usize, e as usize)
}

/// 入力欄が描いたあと: カーソルの位置から右を, 変換中の文字(下線付き)と, その後ろの文字で描き直す
pub fn paint(hwnd: HWND) {
    let (comp, cursor) = COMP.with(|c| c.borrow().clone());
    if comp.is_empty() {
        return;
    }
    let text = text_of(hwnd);
    let (start, end) = selection(hwnd);
    let (start, end) = (start.min(text.len()), end.min(text.len()).max(start.min(text.len())));
    unsafe {
        let hdc = GetDC(Some(hwnd));
        let font = HFONT(SendMessageW(hwnd, WM_GETFONT, None, None).0 as *mut _);
        let old = SelectObject(hdc, font.into());
        let mut tm = TEXTMETRICW::default();
        let _ = GetTextMetricsW(hdc, &mut tm);
        let extent = |s: &[u16]| -> i32 {
            if s.is_empty() {
                return 0;
            }
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(hdc, s, &mut size);
            size.cx
        };
        let mut rc = RECT::default();
        SendMessageW(hwnd, EM_GETRECT, None, Some(LPARAM(&mut rc as *mut _ as isize)));
        // 変換中の文字を差し込む位置(選んでいる文字があれば, その頭. 選んだ文字は変換で置き換わる)
        let (x0, y) = if start < text.len() {
            let p = SendMessageW(hwnd, EM_POSFROMCHAR, Some(WPARAM(start)), None).0 as u32;
            ((p & 0xFFFF) as u16 as i16 as i32, (p >> 16) as u16 as i16 as i32)
        } else if !text.is_empty() {
            let p = SendMessageW(hwnd, EM_POSFROMCHAR, Some(WPARAM(text.len() - 1)), None).0 as u32;
            ((p & 0xFFFF) as u16 as i16 as i32 + extent(&text[text.len() - 1..]), (p >> 16) as u16 as i16 as i32)
        } else {
            (rc.left, rc.top)
        };
        let _ = HideCaret(Some(hwnd));
        let _ = IntersectClipRect(hdc, rc.left, rc.top, rc.right, rc.bottom);
        let bg = paint::brush_bg();
        let cover = RECT { left: x0, top: rc.top, right: rc.right, bottom: rc.bottom };
        windows::Win32::Graphics::Gdi::FillRect(hdc, &cover, bg);
        SetBkMode(hdc, OPAQUE);
        SetBkColor(hdc, rgb(pal().bg));
        SetTextColor(hdc, rgb(pal().text));
        let mut line: Vec<u16> = comp.clone();
        line.extend_from_slice(&text[end..]);
        let _ = TextOutW(hdc, x0, y, &line);
        // 変換中の文字の下線(字の色で1px)
        let w = extent(&comp);
        let uy = y + tm.tmAscent + 2;
        let pen = CreatePen(PS_SOLID, 1, rgb(pal().text));
        let old_pen = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, x0, uy, None);
        let _ = LineTo(hdc, x0 + w, uy);
        SelectObject(hdc, old_pen);
        let _ = DeleteObject(pen.into());
        // カーソルの位置は, 字の幅を測れる間(DCを返す前)に決める
        let cx = x0 + extent(&comp[..cursor.min(comp.len())]);
        SelectObject(hdc, old);
        ReleaseDC(Some(hwnd), hdc);
        // カーソルを変換中の文字の中の位置へ動かし, 候補の一覧をその下に出す
        let moved = SetCaretPos(cx, y).is_ok();
        log_once(&format!("ime: drawn at x {x0}, caret {cursor}/{} at x {cx} (moved {moved})", comp.len()));
        let _ = ShowCaret(Some(hwnd));
        let ctx = ImmGetContext(hwnd);
        if !ctx.is_invalid() {
            let bottom = y + tm.tmHeight;
            let form = CANDIDATEFORM {
                dwIndex: 0,
                dwStyle: CFS_EXCLUDE,
                ptCurrentPos: POINT { x: cx, y: bottom },
                rcArea: RECT { left: cx, top: y, right: cx + 1, bottom },
            };
            let _ = ImmSetCandidateWindow(ctx, &form);
            let _ = ImmReleaseContext(hwnd, ctx);
        }
    }
}
