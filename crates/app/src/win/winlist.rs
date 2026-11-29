//! 開いている窓とプロセスの一覧. 窓の切り替え(H4), 起動中のアプリを前に出す(C3), kill(G1)で共通に使う.

use super::util::{from_wide, WStr};
use hikidashi_core::catalog::{Item, Kind};
use hikidashi_core::kill::{self, Proc, WinInfo};
use std::collections::HashMap;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoExW, GetFileVersionInfoSizeExW, VerQueryValueW, FILE_VER_GET_LOCALISED};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

/// 開いている窓
#[derive(Debug, Clone)]
pub struct Win {
    pub hwnd: isize,
    pub title: String,
    pub pid: u32,
    pub exe: String,
}

/// プロセスのexeのフルパス
pub fn process_path(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok {
            from_wide(&buf[..len as usize])
        } else {
            String::new()
        }
    }
}

struct EnumState {
    out: Vec<Win>,
    own: isize,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let st = &mut *(lparam.0 as *mut EnumState);
    if hwnd.0 as isize == st.own || !IsWindowVisible(hwnd).as_bool() {
        return true.into();
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
    if ex & WS_EX_TOOLWINDOW.0 != 0 || (!owner.is_invalid() && ex & WS_EX_APPWINDOW.0 == 0) {
        return true.into();
    }
    // 別の仮想デスクトップの窓や, 隠れたストアアプリの窓を除く
    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4).is_ok() && cloaked != 0 {
        return true.into();
    }
    let len = GetWindowTextLengthW(hwnd);
    if len == 0 {
        return true.into();
    }
    let mut buf = vec![0u16; len as usize + 1];
    GetWindowTextW(hwnd, &mut buf);
    let title = from_wide(&buf);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    st.out.push(Win { hwnd: hwnd.0 as isize, title, pid, exe: String::new() });
    true.into()
}

/// 開いている窓の一覧(Alt+Tabに出るもの). `own`は自分の窓(除く)
pub fn windows(own: isize) -> Vec<Win> {
    let mut st = EnumState { out: Vec::new(), own };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut st as *mut _ as isize));
    }
    let mut paths: HashMap<u32, String> = HashMap::new();
    for w in st.out.iter_mut() {
        w.exe = paths.entry(w.pid).or_insert_with(|| process_path(w.pid)).clone();
    }
    st.out
}

fn exe_name(path: &str) -> String {
    path.rsplit('\\').next().unwrap_or(path).to_string()
}

/// 窓の切り替え(H4)の一覧. dataに窓のハンドル, argsにexeのパス(アイコン用)
pub fn window_items(wins: &[Win]) -> Vec<Item> {
    wins.iter()
        .map(|w| {
            let mut it = Item::new(Kind::Window, w.title.clone(), exe_name(&w.exe), w.hwnd.to_string());
            it.data = w.hwnd as u64;
            it.args = w.exe.clone();
            it
        })
        .collect()
}

/// ToolhelpのプロセスとAlt+Tabの窓からkillの一覧を作る.
pub fn process_items(wins: &[Win], descriptions: &mut HashMap<String, Option<String>>) -> Vec<Item> {
    let paths: HashMap<_, _> = wins.iter().map(|w| (w.pid, &w.exe)).collect();
    let mut procs = Vec::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut pe = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut pe).is_ok() {
                loop {
                    let pid = pe.th32ProcessID;
                    let exe = from_wide(&pe.szExeFile);
                    let path = paths.get(&pid).map_or_else(|| process_path(pid), |p| (*p).clone());
                    procs.push(Proc { pid, exe, path });
                    if Process32NextW(snap, &mut pe).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
    }
    let wins = wins.iter().map(|w| WinInfo { pid: w.pid, title: w.title.clone() }).collect();
    kill::items(procs, wins, std::process::id(), |path| cached_description(descriptions, path, file_description))
}

fn cached_description(
    descriptions: &mut HashMap<String, Option<String>>,
    path: &str,
    read: impl FnOnce(&str) -> Option<String>,
) -> Option<String> {
    descriptions
        .entry(path.to_string())
        .or_insert_with(|| {
            // 共有の応答待ちで一覧の操作が止まらないよう, UNCパスは読み取らない.
            if path.starts_with(r"\\") {
                None
            } else {
                read(path)
            }
        })
        .clone()
}

/// バージョン情報の言語とコードページからFileDescriptionを読む.
fn file_description(path: &str) -> Option<String> {
    let path = WStr::new(path);
    let mut handle = 0;
    let size = unsafe { GetFileVersionInfoSizeExW(FILE_VER_GET_LOCALISED, path.pcwstr(), &mut handle) };
    if size == 0 {
        return None;
    }
    let mut info = vec![0u32; (size as usize).div_ceil(4)];
    unsafe { GetFileVersionInfoExW(FILE_VER_GET_LOCALISED, path.pcwstr(), None, size, info.as_mut_ptr().cast()) }.ok()?;

    let translation = version_words(&info, w!(r"\VarFileInfo\Translation"), true);
    let preferred = match translation {
        [lang, codepage, ..] => Some((*lang, *codepage)),
        _ => None,
    };
    preferred.into_iter().chain([(0x0409, 0x04B0), (0x0409, 0x04E4)]).find_map(|(lang, codepage)| {
        let key = WStr::new(&format!(r"\StringFileInfo\{lang:04X}{codepage:04X}\FileDescription"));
        let description = from_wide(version_words(&info, key.pcwstr(), false));
        (!description.trim().is_empty()).then_some(description)
    })
}

// Translationの長さはバイト数, FileDescriptionの長さはUTF-16の文字単位.
fn version_words(info: &[u32], key: PCWSTR, length_in_bytes: bool) -> &[u16] {
    let mut value = std::ptr::null_mut();
    let mut len = 0;
    if !unsafe { VerQueryValueW(info.as_ptr().cast(), key, &mut value, &mut len) }.as_bool() {
        return &[];
    }
    let len = len as usize;
    let words = if length_in_bytes { len / 2 } else { len };
    let start = info.as_ptr() as usize;
    let addr = value as usize;
    let end = start + std::mem::size_of_val(info);
    if addr < start || addr > end || addr % 2 != 0 || words > (end - addr) / 2 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(value.cast(), words) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unc_description_is_cached_without_reading() {
        let mut descriptions = HashMap::new();
        for path in [r"\\server\share\app.exe", r"\\?\UNC\server\share\app.exe"] {
            assert_eq!(cached_description(&mut descriptions, path, |_| panic!("unexpected read")), None);
            assert_eq!(descriptions.get(path), Some(&None));
        }
    }

    #[test]
    fn local_description_is_read_once() {
        let mut descriptions = HashMap::new();
        let path = r"C:\Apps\app.exe";
        let description = Some("Example app".to_string());
        assert_eq!(cached_description(&mut descriptions, path, |_| description.clone()), description);
        assert_eq!(cached_description(&mut descriptions, path, |_| panic!("unexpected read")), description);
    }
}
