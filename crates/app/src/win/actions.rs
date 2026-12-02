//! 開く, コピー, kill などの実際の操作.

use super::storage::{env, expand, log};
use super::util::{wide, WStr};
use super::winlist;
use hikidashi_core::builtin::SysAction;
use hikidashi_core::chatgpt::question_url;
use hikidashi_core::config::{Config, OpenWith};
use hikidashi_core::kill::{explorer_can_start, explorer_folder_pids, explorer_taskbar_returned, ExplorerAction};
use hikidashi_core::manual;
use hikidashi_core::openwith::{self, Target, ToolKind};
use hikidashi_core::router::url_encode;
use std::ffi::OsString;
use std::os::windows::{ffi::OsStringExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}, process::CommandExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{w, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GlobalFree, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_PRIVILEGE_NOT_HELD, HANDLE, HWND, LPARAM, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM, S_FALSE, S_OK};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
use windows::Win32::UI::Shell::{AssocQueryStringW, SHEmptyRecycleBinW, ShellExecuteW, ASSOCF_IS_PROTOCOL, ASSOCF_NOTRUNCATE, ASSOCSTR_EXECUTABLE, SHERB_NOCONFIRMATION, SHERB_NOSOUND};
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, PostMessageW, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL, WM_CLOSE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// ShellExecuteで開く. 失敗したら文を返す.
pub fn shell(verb: &str, file: &str, params: &str, dir: &str, show_hidden: bool) -> Result<(), String> {
    let v = WStr::new(verb);
    let f = WStr::new(file);
    let p = WStr::new(params);
    let d = WStr::new(dir);
    let r = unsafe {
        ShellExecuteW(
            None,
            if verb.is_empty() { PCWSTR::null() } else { v.pcwstr() },
            f.pcwstr(),
            if params.is_empty() { PCWSTR::null() } else { p.pcwstr() },
            if dir.is_empty() { PCWSTR::null() } else { d.pcwstr() },
            if show_hidden { SW_HIDE } else { SW_SHOWNORMAL },
        )
    };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("Could not open {file} (error {})", r.0 as isize))
    }
}

/// マニュアルの節を開く. `ShellExecuteW`はfile URLの`#`以降を落とすことがあるので, URLをブラウザーに直接渡す.
pub fn open_manual(path: &Path, id: Option<&str>) -> Result<(), String> {
    if let Some(url) = id.and_then(|id| manual::section_url(path, id)) {
        if default_browser_exe().is_some_and(|exe| std::process::Command::new(exe).arg(url).spawn().is_ok()) {
            return Ok(());
        }
    }
    shell("open", &path.to_string_lossy(), "", "", false)
}

/// Windowsで`https`の`open`に関連付けられた実行ファイルを調べる.
fn default_browser_exe() -> Option<OsString> {
    let flags = ASSOCF_IS_PROTOCOL | ASSOCF_NOTRUNCATE;
    let mut len = 0;
    let result = unsafe { AssocQueryStringW(flags, ASSOCSTR_EXECUTABLE, w!("https"), w!("open"), None, &mut len) };
    if result != S_FALSE || len <= 1 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    let result = unsafe { AssocQueryStringW(flags, ASSOCSTR_EXECUTABLE, w!("https"), w!("open"), Some(PWSTR(buf.as_mut_ptr())), &mut len) };
    if result != S_OK {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0)?;
    let exe = OsString::from_wide(&buf[..end]);
    Path::new(&exe).is_absolute().then_some(exe)
}

/// 既定のアプリで開く(フォルダーはExplorer. D7). `is_dir`は一覧から分かっていれば渡す
/// (WSLのパスは調べるとアクセスで失敗することがあるため. B2)
pub fn open_path(path: &str, cfg: &Config, is_dir: Option<bool>) -> Result<(), String> {
    if !is_wsl_path(path) {
        return shell("open", path, "", "", false);
    }
    // WSLのフォルダーもExplorerで開く. ターミナルで入るのはAlt+Enter(Q6)
    let _ = (cfg, is_dir);
    open_wsl(path)
}

/// `\\wsl.localhost\…`を`\\wsl$\…`の形にする
fn wsl_dollar(path: &str) -> String {
    let l = path.to_ascii_lowercase();
    if l.starts_with("\\\\wsl.localhost\\") {
        format!("\\\\wsl$\\{}", &path["\\\\wsl.localhost\\".len()..])
    } else {
        path.to_string()
    }
}

/// WSLのファイルを開く. 会社PCでShellExecuteが`error 5`(アクセス拒否)になったので,
/// `\\wsl$\`の形でもう一度, それでもだめならExplorerに渡す(B2)
fn open_wsl(path: &str) -> Result<(), String> {
    let first = match shell("open", path, "", "", false) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    super::storage::log(&format!("open retry: {first}"));
    let alt = wsl_dollar(path);
    if alt != path && shell("open", &alt, "", "", false).is_ok() {
        return Ok(());
    }
    std::process::Command::new("explorer.exe").arg(path).spawn().map(|_| ()).map_err(|e| format!("{first}; explorer: {e}"))
}

/// アプリを起動する. ストアのアプリ(`shell:AppsFolder\…`)はExplorerに渡す
/// (会社PCでShellExecuteの`open`が`error 31`になったため)
pub fn launch_app(target: &str) -> Result<(), String> {
    if target.to_ascii_lowercase().starts_with("shell:") {
        return std::process::Command::new("explorer.exe").arg(target).spawn().map(|_| ()).map_err(|e| format!("Could not open {target}: {e}"));
    }
    shell("open", target, "", "", false)
}

pub fn is_wsl_path(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    l.starts_with("\\\\wsl.localhost\\") || l.starts_with("\\\\wsl$\\")
}

/// 管理者として実行(C2)
pub fn run_as_admin(path: &str, args: &str) -> Result<(), String> {
    shell("runas", path, args, "", false)
}

/// 入っているフォルダーを開き, そのファイルを選んだ状態にする(D7)
pub fn reveal(path: &str) -> Result<(), String> {
    shell("open", "explorer.exe", &format!("/select,\"{path}\""), "", false)
}

pub fn copy_text(hwnd: HWND, text: &str) -> Result<(), String> {
    let data = wide(text);
    unsafe {
        OpenClipboard(Some(hwnd)).map_err(|e| e.message())?;
        let _ = EmptyClipboard();
        let bytes = data.len() * 2;
        let h = match GlobalAlloc(GMEM_MOVEABLE, bytes) {
            Ok(h) => h,
            Err(e) => {
                let _ = CloseClipboard();
                return Err(e.message());
            }
        };
        let p = GlobalLock(h) as *mut u16;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            let _ = GlobalUnlock(h);
        }
        if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0))).is_err() {
            let _ = GlobalFree(Some(h));
        }
        let _ = CloseClipboard();
    }
    Ok(())
}

fn first_existing(cands: &[PathBuf]) -> Option<PathBuf> {
    cands.iter().find(|p| p.is_file()).cloned()
}

/// ページを開くブラウザー(ChromeとEdgeは窓かタブか, プロフィールを選べる)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browser {
    Chrome,
    Edge,
}

impl Browser {
    /// ブックマークの`args`に入れる名前
    pub fn key(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome",
            Browser::Edge => "edge",
        }
    }

    pub fn from_key(k: &str) -> Option<Browser> {
        match k {
            "chrome" => Some(Browser::Chrome),
            "edge" => Some(Browser::Edge),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Browser::Chrome => "Chrome",
            Browser::Edge => "Edge",
        }
    }

    /// User Dataのフォルダー(ブックマークとプロフィールの一覧がある)
    pub fn user_data(self, cfg: &Config) -> PathBuf {
        match self {
            Browser::Chrome if !cfg.browser.chrome_user_data.is_empty() => PathBuf::from(expand(&cfg.browser.chrome_user_data)),
            Browser::Chrome => PathBuf::from(env("LOCALAPPDATA")).join(r"Google\Chrome\User Data"),
            Browser::Edge => PathBuf::from(env("LOCALAPPDATA")).join(r"Microsoft\Edge\User Data"),
        }
    }

    pub fn profile(self, cfg: &Config) -> &str {
        match self {
            Browser::Chrome => &cfg.browser.chrome_profile,
            Browser::Edge => &cfg.browser.edge_profile,
        }
    }

    /// exeの場所. 見つからなければNone
    pub fn exe(self, cfg: &Config) -> Option<PathBuf> {
        let (set, rel) = match self {
            Browser::Chrome => (&cfg.browser.chrome_exe, r"Google\Chrome\Application\chrome.exe"),
            Browser::Edge => (&cfg.browser.edge_exe, r"Microsoft\Edge\Application\msedge.exe"),
        };
        if !set.is_empty() {
            let p = PathBuf::from(expand(set));
            return p.is_file().then_some(p);
        }
        first_existing(&[
            PathBuf::from(env("ProgramFiles(x86)")).join(rel),
            PathBuf::from(env("ProgramFiles")).join(rel),
            PathBuf::from(env("LOCALAPPDATA")).join(rel),
        ])
    }
}

/// Windowsの既定のブラウザー(httpsを開くアプリ). ChromeとEdge以外はNone
pub fn default_browser() -> Option<Browser> {
    let id = super::system::reg_string(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice", "ProgId")?;
    let l = id.to_ascii_lowercase();
    if l.starts_with("chrome") {
        Some(Browser::Chrome)
    } else if l.starts_with("msedge") {
        Some(Browser::Edge)
    } else {
        None
    }
}

/// 設定で選んだブラウザー. `default`なら既定のブラウザー(ChromeかEdgeでなければNone)
pub fn chosen_browser(cfg: &Config) -> Option<Browser> {
    match cfg.browser.browser.as_str() {
        "chrome" => Some(Browser::Chrome),
        "edge" => Some(Browser::Edge),
        _ => default_browser(),
    }
}

/// URLを設定のブラウザーで開く(E1, E4). 新しい窓か新しいタブかは設定で選ぶ
pub fn open_url(url: &str, cfg: &Config) -> Result<(), String> {
    open_url_with(url, cfg, chosen_browser(cfg))
}

/// URLをそのブラウザーで開く(ブックマークは読んだブラウザーで開く). Noneや見つからなければ既定のブラウザー
pub fn open_url_with(url: &str, cfg: &Config, browser: Option<Browser>) -> Result<(), String> {
    if let Some(b) = browser {
        if let Some(exe) = b.exe(cfg) {
            let mut c = std::process::Command::new(exe);
            if cfg.browser.open_in != "tab" {
                c.arg("--new-window");
            }
            let profile = b.profile(cfg);
            if !profile.is_empty() {
                c.arg(format!("--profile-directory={profile}"));
            }
            if c.arg(url).creation_flags(CREATE_NO_WINDOW).spawn().is_ok() {
                return Ok(());
            }
        }
    }
    shell("open", url, "", "", false)
}

/// 質問を入れたURL, または質問をコピーしてChatGPTを開く(K105)
pub fn ask_chatgpt(hwnd: HWND, q: &str, cfg: &Config) -> Result<(), String> {
    let n = q.chars().count();
    let clipboard_mode = cfg.chatgpt.mode == "clipboard";
    if !clipboard_mode {
        if let Some(url) = question_url(&cfg.chatgpt.url, q) {
            open_url(&url, cfg)?;
            log(&format!("chatgpt: opened with ?q= ({n} chars)"));
            return Ok(());
        }
    }

    super::clipboard::set_text(hwnd, &q.replace('\n', "\r\n"))?;
    open_url(&cfg.chatgpt.home, cfg)?;
    if clipboard_mode {
        log(&format!("chatgpt: copied and opened ChatGPT ({n} chars)"));
    } else {
        log(&format!("chatgpt: too long for ?q= ({n} chars), copied and opened ChatGPT"));
    }
    Ok(())
}

/// クリップボードの文字(なければ, 文字でなければNone)
pub fn clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
            return None;
        }
        OpenClipboard(Some(hwnd)).ok()?;
        let mut out = None;
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let hg = windows::Win32::Foundation::HGLOBAL(h.0);
            let p = GlobalLock(hg) as *const u16;
            if !p.is_null() {
                let mut n = 0usize;
                while *p.add(n) != 0 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                let _ = GlobalUnlock(hg);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

pub fn google(q: &str, cfg: &Config) -> Result<(), String> {
    open_url(&cfg.google.url.replace("{q}", &url_encode(q)), cfg)
}

/// 自作コマンドの実行(H2). cmd.exeに渡す(窓は出さない)
pub fn run_command(cmd: &str) -> Result<(), String> {
    // ファイルやフォルダーを開くだけなら, 検索の結果と同じように直接開く(速い)
    if let Some(p) = hikidashi_core::pathlike::command_target(cmd) {
        let p = expand(&p);
        if is_wsl_path(&p) {
            return open_wsl(&p);
        }
        // ネットワークのパスは, ないときに調べると待たされるので, そのまま開く
        if p.starts_with("\\\\") || std::path::Path::new(&p).exists() {
            return shell("open", &p, "", "", false);
        }
    }
    std::process::Command::new("cmd.exe")
        .raw_arg(format!("/c {cmd}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not run {cmd}: {e}"))
}

/// 「〜で開く」のexe(Q5). `exe`が空なら名前から探す. 入っていなければNone(メニューに出さない)
pub fn find_exe(ow: &OpenWith) -> Option<PathBuf> {
    let exe = ow.exe.trim();
    if !exe.is_empty() {
        let p = PathBuf::from(expand(exe));
        if p.is_absolute() || exe.contains('\\') {
            return p.exists().then_some(p);
        }
        return on_path(exe);
    }
    let local = PathBuf::from(env("LOCALAPPDATA"));
    let pf = PathBuf::from(env("ProgramFiles"));
    match ToolKind::of(ow) {
        ToolKind::VsCode => first_existing(&[local.join(r"Programs\Microsoft VS Code\Code.exe"), pf.join(r"Microsoft VS Code\Code.exe")]),
        ToolKind::WezTerm => first_existing(&[pf.join(r"WezTerm\wezterm-gui.exe"), local.join(r"Programs\WezTerm\wezterm-gui.exe")]),
        // ストア版は`WindowsApps`の下に呼び出し用の`wt.exe`がある
        ToolKind::WindowsTerminal => first_existing(&[local.join(r"Microsoft\WindowsApps\wt.exe")]).or_else(|| on_path("wt.exe")),
        ToolKind::Other => None,
    }
}

/// `PATH`のフォルダーからexeを探す
fn on_path(name: &str) -> Option<PathBuf> {
    let name = if name.to_ascii_lowercase().ends_with(".exe") { name.to_string() } else { format!("{name}.exe") };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&name)).find(|p| p.exists())
}

/// 「〜で開く」で開く(Q5). `folder_only`ならファイルでもそのフォルダー(ターミナルで入るとき. Q6)
pub fn open_with(ow: &OpenWith, path: &str, is_dir: bool, folder_only: bool) -> Result<(), String> {
    let exe = find_exe(ow).ok_or_else(|| format!("{} was not found", ow.name))?;
    let t = Target::new(path, is_dir);
    let args = openwith::command_line(ow, &t, folder_only);
    super::storage::log(&format!("open with {}: {} {}", ow.name, exe.display(), args));
    let mut c = std::process::Command::new(&exe);
    c.raw_arg(&args);
    // VS Codeの`code.cmd`などは黒い窓を出さない
    if exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat")) {
        c.creation_flags(CREATE_NO_WINDOW);
    }
    // フォルダーで起こす(ターミナルの初めの場所. WSLのパスはWindowsの側では使えないので付けない)
    if t.wsl.is_none() && Path::new(&t.dir).is_dir() {
        c.current_dir(&t.dir);
    }
    c.spawn().map(|_| ()).map_err(|e| format!("Could not open {}: {e}", ow.name))
}

/// 入っている「〜で開く」の一覧(メニューの順)
pub fn installed_open_with(cfg: &Config) -> Vec<OpenWith> {
    cfg.open_with.iter().filter(|o| find_exe(o).is_some()).cloned().collect()
}

/// `Alt+Enter`のターミナル(Q6)
pub fn terminal(cfg: &Config) -> Option<OpenWith> {
    openwith::terminal(cfg, |o| find_exe(o).is_some()).cloned()
}

/// 窓を前に出す(H4, C3)
pub fn switch_to(hwnd: isize) {
    let h = HWND(hwnd as *mut _);
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
}

/// 一覧で選んだ動作を, 実行時の窓とプロセスに対して行う.
pub fn act_on_explorer(action: ExplorerAction) -> Result<(), String> {
    let pids = winlist::explorer_processes()?;
    let folders = winlist::explorer_folder_windows(&pids);
    match action {
        ExplorerAction::Close => {
            let mut count = 0;
            let mut failure = None;
            for (hwnd, _) in folders {
                match unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) } {
                    Ok(()) => count += 1,
                    Err(e) => { failure.get_or_insert_with(|| format!("Could not close Explorer folder window: {}", e.message())); }
                }
            }
            log(&format!("kill: explorer close {count} folder windows"));
            failure.map_or(Ok(()), Err)
        }
        ExplorerAction::Kill => {
            let taskbar_pid = winlist::explorer_taskbar().and_then(winlist::window_pid)
                .ok_or("Could not identify the Explorer taskbar process")?;
            let pids = explorer_folder_pids(folders.into_iter().map(|(_, pid)| pid), taskbar_pid);
            log(&format!("kill: explorer end folder processes {}", pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")));
            kill(&pids)
        }
        ExplorerAction::Restart => restart_explorer(&pids),
    }
}

fn restart_explorer(pids: &[u32]) -> Result<(), String> {
    let path = winlist::explorer_path().ok_or("Could not locate explorer.exe")?;
    let original_taskbar_pid = winlist::explorer_taskbar().and_then(winlist::window_pid);
    let pids = pids.to_vec();
    let handles: Vec<_> = pids.iter().filter_map(|&pid| unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok()?;
        Some((pid, OwnedHandle::from_raw_handle(handle.0)))
    }).collect();
    log("kill: explorer restart");
    let result = kill(&pids);
    std::thread::Builder::new().spawn(move || {
        // TerminateProcessは終了を待たないため, 復帰を調べる前に別スレッドで待つ.
        for (_, handle) in &handles {
            unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 2000) };
        }
        let mut taskbar_present = false;
        for _ in 0..16 {
            std::thread::sleep(Duration::from_millis(250));
            let taskbar = winlist::explorer_taskbar();
            taskbar_present = taskbar.is_some();
            if explorer_taskbar_returned(taskbar.and_then(winlist::window_pid), original_taskbar_pid, &pids) {
                log("kill: explorer came back by itself");
                return;
            }
        }
        // taskkillに回した場合も, 起動の前に元のタスクバーのプロセスが終了したか確認する.
        let original_taskbar_exited = original_taskbar_pid.is_none_or(|pid| {
            match handles.iter().find(|(target, _)| *target == pid) {
                Some((_, handle)) => unsafe {
                    WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) == WAIT_OBJECT_0
                },
                None => process_has_exited(pid),
            }
        });
        if !explorer_can_start(taskbar_present, original_taskbar_exited) {
            log("kill: explorer did not end");
            return;
        }
        match std::process::Command::new(path).spawn() {
            Ok(_) => log("kill: explorer started"),
            Err(e) => log(&format!("kill: explorer could not start: {e}")),
        }
    }).map_err(|e| format!("Could not wait for Explorer to restart: {e}"))?;
    result
}

/// プロセスを終了する(G2). 権限が足りなければUACを出してtaskkillで終了する(G3)
pub fn kill(pids: &[u32]) -> Result<(), String> {
    let mut denied = Vec::new();
    let mut failure = None;
    for &pid in pids {
        match terminate_pid(pid) {
            Ok(true) => {}
            Ok(false) => denied.push(pid),
            Err(e) if e.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) || e.code() == HRESULT::from_win32(ERROR_PRIVILEGE_NOT_HELD.0) => denied.push(pid),
            Err(e) => {
                failure.get_or_insert_with(|| format!("Could not end process {pid}: {}", e.message()));
            }
        }
    }
    if !denied.is_empty() {
        let args: Vec<String> = denied.iter().map(|p| format!("/PID {p}")).collect();
        shell("runas", "taskkill.exe", &format!("/F {}", args.join(" ")), "", true)?;
    }
    failure.map_or(Ok(()), Err)
}

// falseなら終了を確認できず, taskkillでの再試行が必要.
fn terminate_pid(pid: u32) -> windows::core::Result<bool> {
    unsafe {
        let h = match OpenProcess(PROCESS_TERMINATE, false, pid) {
            Ok(h) => h,
            Err(e) if e.code() == HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) => return Ok(true),
            Err(e) => return Err(e),
        };
        // 終了済みでもTerminateProcessは失敗する. そのときだけ別の権限で確認する.
        let ended = TerminateProcess(h, 1).is_ok() || process_has_exited(pid);
        let _ = CloseHandle(h);
        Ok(ended)
    }
}

fn process_has_exited(pid: u32) -> bool {
    check_exit(pid, PROCESS_SYNCHRONIZE, |h| match unsafe { WaitForSingleObject(h, 0) } {
        WAIT_OBJECT_0 => Some(true),
        WAIT_TIMEOUT => Some(false),
        _ => None,
    })
    .or_else(|| {
        check_exit(pid, PROCESS_QUERY_LIMITED_INFORMATION, |h| {
            let mut code = 0;
            unsafe { GetExitCodeProcess(h, &mut code) }.ok()?;
            Some(code != STILL_ACTIVE.0 as u32)
        })
    })
    .unwrap_or(false)
}

fn check_exit(pid: u32, access: PROCESS_ACCESS_RIGHTS, check: impl FnOnce(HANDLE) -> Option<bool>) -> Option<bool> {
    unsafe {
        match OpenProcess(access, false, pid) {
            Ok(h) => {
                let result = check(h);
                let _ = CloseHandle(h);
                result
            }
            Err(e) if e.code() == HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) => Some(true),
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod kill_tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::Threading::CREATE_SUSPENDED;

    #[test]
    fn invalid_process_id_is_already_done() {
        // PID 0を開くとERROR_INVALID_PARAMETERになる.
        assert!(terminate_pid(0).unwrap());
        assert!(process_has_exited(0));
    }

    #[test]
    fn exited_process_with_open_handle_is_already_done() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "exit 0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        assert!(child.wait().unwrap().success());
        assert!(terminate_pid(child.id()).unwrap());
    }

    #[test]
    fn terminates_running_process_with_terminate_access() {
        let mut child = std::process::Command::new("cmd.exe")
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED.0)
            .spawn()
            .unwrap();
        let ended = terminate_pid(child.id());
        let wait = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 5000) };
        if wait != WAIT_OBJECT_0 {
            let _ = child.kill();
        }
        assert!(ended.unwrap());
        assert_eq!(wait, WAIT_OBJECT_0);
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }
}

pub fn system(a: SysAction, hwnd: HWND) -> Result<(), String> {
    unsafe {
        match a {
            SysAction::Lock => LockWorkStation().map_err(|e| e.message()),
            SysAction::Sleep => {
                if SetSuspendState(false, false, false) {
                    Ok(())
                } else {
                    Err("Could not sleep".into())
                }
            }
            SysAction::EmptyRecycleBin => {
                let _ = SHEmptyRecycleBinW(Some(hwnd), PCWSTR::null(), SHERB_NOCONFIRMATION | SHERB_NOSOUND);
                Ok(())
            }
            SysAction::Restart => shell("open", "shutdown.exe", "/r /t 0", "", true),
            SysAction::ShutDown => shell("open", "shutdown.exe", "/s /t 0", "", true),
            SysAction::SignOut => shell("open", "shutdown.exe", "/l", "", true),
            // 画面の側(App::open_settings, App::restart, App::open_manual)で行う
            SysAction::HikidashiSettings | SysAction::RestartHikidashi | SysAction::HikidashiManual => Ok(()),
            SysAction::DisplayOff => {
                // すぐ送ると, Enterを離したキーで画面がまた点く. 少し待ってから自分の窓に送る(DefWindowProcが消す)
                let h = hwnd.0 as isize;
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(700));
                    use windows::Win32::UI::WindowsAndMessaging::{SC_MONITORPOWER, WM_SYSCOMMAND};
                    let _ = PostMessageW(Some(HWND(h as *mut _)), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2));
                });
                Ok(())
            }
        }
    }
}

/// 設定のページを開く(H5-2). `ms-settings:`はURI, ほかはコマンド
pub fn open_setting(target: &str, args: &str) -> Result<(), String> {
    shell("open", target, args, "", false)
}
