//! 省略されたパスを, マウスの近くの標準ツールチップに出す.

use super::{scale, storage, util};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub(super) struct Tip {
    hwnd: HWND,
    sub: RECT,
    // ツールチップを閉じるまで, TOOLINFOに渡した文字を保つ.
    _text: Vec<u16>,
}

impl Tip {
    pub(super) fn show(owner: HWND, sub: RECT, cursor: POINT, dpi: u32, path: &str) -> Option<Self> {
        unsafe {
            let controls = INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES,
            };
            if !InitCommonControlsEx(&controls).as_bool() {
                return None;
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                TOOLTIPS_CLASSW, PCWSTR::null(),
                WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX | TTS_NOANIMATE | TTS_NOFADE),
                0, 0, 0, 0, Some(owner), None, None, None,
            ).ok()?;
            let mut monitor = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let have_work_area = GetMonitorInfoW(MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool();
            let work = monitor.rcWork;
            let mut tip = Self {
                hwnd,
                sub,
                _text: if have_work_area {
                    wrap_path(hwnd, path, (work.right - work.left - scale(24, dpi)).max(1))
                } else {
                    util::wide(path)
                },
            };
            let info = TTTOOLINFOW {
                cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_TRACK | TTF_ABSOLUTE,
                hwnd: owner,
                uId: 1,
                rect: sub,
                lpszText: PWSTR(tip._text.as_mut_ptr()),
                ..Default::default()
            };
            let info = LPARAM(&info as *const TTTOOLINFOW as isize);
            if SendMessageW(hwnd, TTM_ADDTOOLW, None, Some(info)).0 == 0 {
                return None;
            }

            let mut x = cursor.x + scale(10, dpi);
            let mut y = cursor.y + scale(18, dpi);
            if have_work_area {
                let size = SendMessageW(hwnd, TTM_GETBUBBLESIZE, None, Some(info)).0 as u32;
                let w = (size & 0xffff) as i32;
                let h = (size >> 16) as i32;
                x = x.min(work.right - w).max(work.left);
                if y + h > work.bottom {
                    y = (cursor.y - h - scale(8, dpi)).max(work.top);
                }
            }
            let pos = u32::from(x as u16) | (u32::from(y as u16) << 16);
            SendMessageW(hwnd, TTM_TRACKPOSITION, None, Some(LPARAM(pos as isize)));
            SendMessageW(hwnd, TTM_TRACKACTIVATE, Some(WPARAM(1)), Some(info));
            if !IsWindowVisible(hwnd).as_bool() {
                return None;
            }
            storage::log(&format!("path tip: {path}"));
            Some(tip)
        }
    }

    pub(super) fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.sub.left && x < self.sub.right && y >= self.sub.top && y < self.sub.bottom
    }
}

impl Drop for Tip {
    fn drop(&mut self) {
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }
}

/// 空白のないパスも画面幅で折り返せるよう, フォントの幅で改行を入れる.
fn wrap_path(hwnd: HWND, path: &str, max_width: i32) -> Vec<u16> {
    let text = util::wide(path);
    unsafe {
        let hdc = GetDC(Some(hwnd));
        if hdc.is_invalid() {
            return text;
        }
        let font = SendMessageW(hwnd, WM_GETFONT, None, None);
        let old = if font.0 != 0 { Some(SelectObject(hdc, HGDIOBJ(font.0 as *mut _))) } else { None };
        let mut rest = &text[..text.len() - 1];
        let mut wrapped = Vec::new();
        while !rest.is_empty() {
            let mut fit = 0;
            let mut size = SIZE::default();
            if !GetTextExtentExPointW(hdc, PCWSTR(rest.as_ptr()), rest.len() as i32, max_width, Some(&mut fit), None, &mut size).as_bool()
                || fit as usize >= rest.len()
            {
                break;
            }
            let mut end = fit.max(1) as usize;
            // UTF-16のサロゲートペアの間には改行を入れない.
            if rest.get(end).is_some_and(|unit| (0xdc00..=0xdfff).contains(unit)) {
                end = if end == 1 { 2 } else { end - 1 };
            }
            if end == rest.len() {
                break;
            }
            wrapped.extend_from_slice(&rest[..end]);
            wrapped.extend([b'\r' as u16, b'\n' as u16]);
            rest = &rest[end..];
        }
        if let Some(old) = old {
            SelectObject(hdc, old);
        }
        ReleaseDC(Some(hwnd), hdc);
        if wrapped.is_empty() {
            return text;
        }
        wrapped.extend_from_slice(rest);
        wrapped.push(0);
        let _ = SendMessageW(hwnd, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(max_width as isize)));
        wrapped
    }
}
