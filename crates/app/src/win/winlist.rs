//! 開いている窓とプロセスの一覧. 窓の切り替え(H4), 起動中のアプリを前に出す(C3), kill(G1)で共通に使う.

use super::util::{from_wide, WStr};
use hikidashi_core::catalog::{Item, Kind};
use hikidashi_core::kill::{self, ExplorerFolder, Proc, WinInfo, EXPLORER_EXE};
use std::collections::HashMap;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, MAX_PATH};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoExW, GetFileVersionInfoSizeExW, VerQueryValueW, FILE_VER_GET_LOCALISED};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsWindowVisible,
    GWL_EXSTYLE, GW_OWNER, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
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
    if is_cloaked(hwnd) {
        return true.into();
    }
    let Some(title) = window_title(hwnd) else { return true.into() };
    let pid = window_pid(hwnd).unwrap_or_default();
    st.out.push(Win { hwnd: hwnd.0 as isize, title, pid, exe: String::new() });
    true.into()
}

// 別の仮想デスクトップの窓や, 隠れたストアアプリの窓を調べる.
fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let result = unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4)
    };
    result.is_ok() && cloaked != 0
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

pub fn window_title(hwnd: HWND) -> Option<String> {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize + 1];
        GetWindowTextW(hwnd, &mut buf);
        Some(from_wide(&buf))
    }
}

pub fn window_pid(hwnd: HWND) -> Option<u32> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

pub fn explorer_taskbar() -> Option<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() }
}

pub fn explorer_path() -> Option<String> {
    let mut buf = [0; MAX_PATH as usize];
    let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    Some(std::path::Path::new(&from_wide(&buf[..len])).join(EXPLORER_EXE).to_string_lossy().into_owned())
}

struct ExplorerEnum<'a> {
    pids: &'a [u32],
    folders: Vec<(HWND, u32)>,
}

unsafe extern "system" fn enum_explorer_folder(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if IsWindowVisible(hwnd).as_bool() && !is_cloaked(hwnd) {
        let mut class = [0; 32];
        if GetClassNameW(hwnd, &mut class) > 0 && matches!(from_wide(&class).as_str(), "CabinetWClass" | "ExploreWClass") {
            let st = &mut *(lparam.0 as *mut ExplorerEnum<'_>);
            if let Some(pid) = window_pid(hwnd).filter(|pid| st.pids.contains(pid)) {
                st.folders.push((hwnd, pid));
            }
        }
    }
    true.into()
}

pub fn explorer_folder_windows(pids: &[u32]) -> Vec<(HWND, u32)> {
    let mut st = ExplorerEnum { pids, folders: Vec::new() };
    if !pids.is_empty() {
        unsafe { let _ = EnumWindows(Some(enum_explorer_folder), LPARAM(&mut st as *mut _ as isize)); }
    }
    st.folders
}

fn process_entries() -> windows::core::Result<Vec<(u32, String)>> {
    let mut entries = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut pe = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let first = Process32FirstW(snap, &mut pe);
        if first.is_ok() {
            loop {
                entries.push((pe.th32ProcessID, from_wide(&pe.szExeFile)));
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        first?;
    }
    Ok(entries)
}

fn process_session(pid: u32) -> windows::core::Result<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut session)? };
    Ok(session)
}

fn explorer_pids(entries: &[(u32, String)]) -> windows::core::Result<Vec<u32>> {
    let own_session = process_session(std::process::id())?;
    Ok(kill::explorer_pids_in_session(entries, own_session, |pid| process_session(pid).ok()))
}

pub fn explorer_processes() -> Result<Vec<u32>, String> {
    let entries = process_entries().map_err(|e| format!("Could not list Explorer processes: {}", e.message()))?;
    explorer_pids(&entries).map_err(|e| format!("Could not identify the current Windows session: {}", e.message()))
}

/// ToolhelpのプロセスとAlt+Tabの窓からkillの一覧を作る.
pub fn process_items(wins: &[Win], descriptions: &mut HashMap<String, Option<String>>) -> Vec<Item> {
    let paths: HashMap<_, _> = wins.iter().map(|w| (w.pid, &w.exe)).collect();
    let entries = process_entries().unwrap_or_default();
    let folders: Vec<_> = explorer_folder_windows(&explorer_pids(&entries).unwrap_or_default()).into_iter().map(|(hwnd, pid)| ExplorerFolder {
        pid,
        title: window_title(hwnd).unwrap_or_default(),
        hung: unsafe { IsHungAppWindow(hwnd).as_bool() },
    }).collect();
    let taskbar = explorer_taskbar();
    let taskbar_pid = taskbar.and_then(window_pid);
    let taskbar_hung = taskbar.is_some_and(|hwnd| unsafe { IsHungAppWindow(hwnd).as_bool() });
    let procs = entries.into_iter().map(|(pid, exe)| {
        let path = paths.get(&pid).map_or_else(|| process_path(pid), |p| (*p).clone());
        Proc { pid, exe, path }
    }).collect();
    let wins = wins.iter().map(|w| WinInfo { pid: w.pid, title: w.title.clone() }).collect();
    let mut describe = |path: &str| cached_description(descriptions, path, file_description);
    let mut items = kill::items(procs, wins, std::process::id(), &mut describe);
    kill::add_explorer(&mut items, &folders, taskbar_pid, taskbar_hung, explorer_path().unwrap_or_default(), describe);
    items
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
    fn explorer_folder_enumeration_excludes_cloaked_windows() {
        use windows::Win32::Foundation::{LRESULT, WPARAM};
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, UnregisterClassW,
            WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        };

        unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        unsafe {
            let instance = GetModuleHandleW(None).unwrap().into();
            let class = w!("CabinetWClass");
            let atom = RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            });
            assert_ne!(atom, 0);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(), class, w!("Test folder"), WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0, 0, 200, 100, None, None, Some(instance), None,
            ).unwrap();
            let pid = std::process::id();
            let before = explorer_folder_windows(&[pid]);
            let cloak = 1u32;
            let result = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&cloak as *const u32).cast(), 4);
            let visible = IsWindowVisible(hwnd).as_bool();
            let after = explorer_folder_windows(&[pid]);
            DestroyWindow(hwnd).unwrap();
            UnregisterClassW(class, Some(instance)).unwrap();

            result.unwrap();
            assert!(visible);
            assert!(before.contains(&(hwnd, pid)));
            assert!(!after.contains(&(hwnd, pid)));
        }
    }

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
