//! 開く, コピー, kill などの実際の操作.

use super::{clipboard, dark, winlist};
use super::storage::{env, expand, log};
use super::util::{wide, WStr};
use hikidashi_core::builtin::SysAction;
use hikidashi_core::cdp;
use hikidashi_core::chatgpt::input_matches_question;
use hikidashi_core::cdp::{json, Value};
use hikidashi_core::config::{Config, OpenWith};
use hikidashi_core::kill::{explorer_can_start, explorer_folder_pids, explorer_taskbar_returned, ExplorerAction};
use hikidashi_core::manual;
use hikidashi_core::openwith::{self, Target, ToolKind};
use hikidashi_core::router::url_encode;
use std::ffi::OsString;
use std::os::windows::{ffi::OsStringExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}, process::CommandExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::core::{w, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GlobalFree, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_PRIVILEGE_NOT_HELD, HANDLE, HWND, LPARAM, RECT, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM, S_FALSE, S_OK};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
use windows::Win32::UI::Shell::{AssocQueryStringW, SHEmptyRecycleBinW, ShellExecuteW, ASSOCF_IS_PROTOCOL, ASSOCF_NOTRUNCATE, ASSOCSTR_EXECUTABLE, SHERB_NOCONFIRMATION, SHERB_NOSOUND};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, SetWindowPos, GA_ROOT, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    IsIconic, LockSetForegroundWindow, PostMessageW, SetForegroundWindow, ShowWindow, LSFW_LOCK, LSFW_UNLOCK, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL, WM_CLOSE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
static CHATGPT_FOREGROUND_LOCKED: AtomicBool = AtomicBool::new(false);

/// Hikidashiの窓を前に出す. ChatGPTの起動窓を探している間だけ前景ロックを一時解除する.
pub fn set_foreground(hwnd: HWND) {
    let locked = CHATGPT_FOREGROUND_LOCKED.load(Ordering::SeqCst);
    unsafe {
        if locked { let _ = LockSetForegroundWindow(LSFW_UNLOCK); }
        let _ = SetForegroundWindow(hwnd);
        if locked { let _ = LockSetForegroundWindow(LSFW_LOCK); }
    }
}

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

/// ChatGPTに聞く(K121). `mode = "clipboard"`か, ChromeもEdgeも見つからなければ, 質問をコピーしてChatGPTを開く(K105).
/// それ以外は, ChatGPT専用のプロフィールのブラウザーを起動し(動いていれば新しいウィンドウ), 操作の窓口(CDP)で質問を入れて送る.
/// 送るのは裏のスレッドで行い, すぐ戻る(待っている間にほかの操作をしてよい)
pub fn ask_chatgpt(owner: HWND, q: &str, cfg: &Config) -> Result<(), String> {
    if cfg.chatgpt.mode == "clipboard" {
        return copy_and_open_chatgpt(owner, q, cfg);
    }
    let Some(target) = ChatGptBrowser::from_config(cfg) else {
        log("chatgpt: neither Chrome nor Edge was found, copied the question instead");
        return copy_and_open_chatgpt(owner, q, cfg);
    };
    let text = q.to_owned();
    let auto_send = cfg.chatgpt.auto_send;
    let home = cfg.chatgpt.home.clone();
    // 実行した画面(Hikidashiが出ていた画面)の作業領域. ChatGPTのウィンドウをそこで最大化する
    let area = work_area_of(owner);
    let owner = owner.0 as isize;
    // 起動したブラウザーのウィンドウは出すが, 前には出さない(使っているアプリの邪魔をしない. K121の1)
    CHATGPT_FOREGROUND_LOCKED.store(true, Ordering::SeqCst);
    let _ = unsafe { LockSetForegroundWindow(LSFW_LOCK) };
    std::thread::spawn(move || {
        let owner = HWND(owner as *mut _);
        let started = Instant::now();
        let result = send_to_chatgpt(&target, &home, &text, auto_send, area, started);
        unlock_chatgpt_foreground();
        if let Err(why) = result {
            let n = text.chars().count();
            match clipboard::set_text(owner, &text.replace("\r\n", "\n").replace('\n', "\r\n")) {
                Ok(()) => log(&format!("chatgpt: could not send ({why}), the question ({n} chars) is on the clipboard")),
                Err(e) => log(&format!("chatgpt: could not send ({why}), could not copy the question: {e}")),
            }
            super::system::tray_balloon(owner, "Could not send to ChatGPT", &format!("{why}. The question is on the clipboard."));
        }
    });
    Ok(())
}

/// 質問をコピーしてChatGPTを開く(送るのは使う人. K105)
fn copy_and_open_chatgpt(hwnd: HWND, q: &str, cfg: &Config) -> Result<(), String> {
    let n = q.chars().count();
    clipboard::set_text(hwnd, &q.replace("\r\n", "\n").replace('\n', "\r\n"))?;
    open_url(&cfg.chatgpt.home, cfg)?;
    log(&format!("chatgpt: copied and opened ChatGPT ({n} chars)"));
    Ok(())
}

/// ChatGPT専用のブラウザー. 既定(設定)のブラウザーがChromeならChrome, EdgeならEdge, それ以外はEdge(K121)
struct ChatGptBrowser {
    browser: Browser,
    exe: PathBuf,
    /// 専用のプロフィール(`%LOCALAPPDATA%\Hikidashi\ChatGPT\Chrome`など). ログインはここに残る
    dir: PathBuf,
}

impl ChatGptBrowser {
    fn from_config(cfg: &Config) -> Option<Self> {
        let first = chosen_browser(cfg).unwrap_or(Browser::Edge);
        let (browser, exe) = [first, Browser::Edge, Browser::Chrome].into_iter().find_map(|b| b.exe(cfg).map(|e| (b, e)))?;
        let dir = PathBuf::from(env("LOCALAPPDATA")).join("Hikidashi").join("ChatGPT").join(browser.label());
        Some(Self { browser, exe, dir })
    }

    fn port_file(&self) -> PathBuf {
        self.dir.join("hikidashi-port.txt")
    }

    /// 前に起動した専用のブラウザーが動いていれば, その窓口の番号
    fn running_port(&self) -> Option<u16> {
        let port: u16 = std::fs::read_to_string(self.port_file()).ok()?.trim().parse().ok()?;
        cdp::http_json(port, "/json/version", Duration::from_millis(500)).ok().map(|_| port)
    }
}

const CHATGPT_START_WAIT: Duration = Duration::from_secs(20);
const CHATGPT_INPUT_WAIT: Duration = Duration::from_secs(30);

/// 空いている番号(すぐ閉じてブラウザーに渡す)
fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

fn poll_until<T>(deadline: Instant, interval_ms: u64, mut read: impl FnMut() -> Option<T>) -> Option<T> {
    loop {
        if let Some(value) = read() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(interval_ms)));
    }
}

/// ChatGPTのタブの窓口(`ws://…/devtools/page/…`)を用意する. 動いていなければ起動し, 動いていれば新しいウィンドウを開く(K121の2)
fn open_chatgpt_page(target: &ChatGptBrowser, home: &str, started: Instant) -> Result<(u16, String), String> {
    let s = Duration::from_secs(5);
    if let Some(port) = target.running_port() {
        let version = cdp::http_json(port, "/json/version", s)?;
        let ws = version.get("webSocketDebuggerUrl").and_then(Value::as_str).ok_or("no browser endpoint")?;
        let mut browser = cdp::Session::connect(port, ws, s)?;
        let r = browser.call("Target.createTarget", json!({ "url": home, "newWindow": true, "background": true }), s)?;
        browser.close();
        let id = r.get("targetId").and_then(Value::as_str).ok_or("no target id")?;
        log(&format!("chatgpt: opened a new window in the ChatGPT browser ({}, port {port})", target.browser.label()));
        return Ok((port, format!("ws://127.0.0.1:{port}/devtools/page/{id}")));
    }
    std::fs::create_dir_all(&target.dir).map_err(|e| e.to_string())?;
    let port = free_port()?;
    std::fs::write(target.port_file(), port.to_string()).map_err(|e| e.to_string())?;
    std::process::Command::new(&target.exe)
        .arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--user-data-dir={}", target.dir.display()))
        .args(["--no-first-run", "--no-default-browser-check", "--hide-crash-restore-bubble"])
        .arg(home)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", target.browser.label()))?;
    log(&format!("chatgpt: started the ChatGPT browser ({}, port {port})", target.browser.label()));
    let host = home.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or("chatgpt.com").to_owned();
    let page = poll_until(started + CHATGPT_START_WAIT, 100, || {
        let list = cdp::http_json(port, "/json", Duration::from_millis(800)).ok()?;
        list.as_array()?.iter().find_map(|t| {
            let page = t.get("type").and_then(Value::as_str) == Some("page");
            let url = t.get("url").and_then(Value::as_str).unwrap_or("");
            (page && url.contains(&host)).then(|| t.get("webSocketDebuggerUrl").and_then(Value::as_str).map(str::to_owned)).flatten()
        })
    })
    .ok_or("the ChatGPT browser did not open the page")?;
    Ok((port, page))
}

/// 専用のブラウザーのChatGPTのタブに質問を入れて送る. 送れたことを会話の行で確かめる
fn send_to_chatgpt(target: &ChatGptBrowser, home: &str, text: &str, auto_send: bool, area: Option<RECT>, started: Instant) -> Result<(), String> {
    let before = top_windows();
    let (port, page) = open_chatgpt_page(target, home, started)?;
    let mut tab = cdp::Session::connect(port, &page, Duration::from_secs(5))?;
    // 実行した画面で最大化する(前には出さない. 前に出さない止めをかけている間に行う)
    if let Some(area) = area {
        maximize_on(&mut tab, target, &before, area);
    }
    // ほかのアプリが前に出られるように戻す(ログインの待ちなどで長く止めない)
    unlock_chatgpt_foreground();
    let result = (|| {
        let ready = poll_until(Instant::now() + CHATGPT_INPUT_WAIT, 100, || tab.eval(&cdp::chatgpt_input_ready()).ok().filter(|v| v == &json!(true)));
        if ready.is_none() {
            return Err("the input box did not appear (log in to ChatGPT in that window)".to_owned());
        }
        log(&format!("chatgpt: the input box is ready after {} ms", started.elapsed().as_millis()));
        if tab.eval(&cdp::chatgpt_focus_input())? != json!(true) {
            return Err("could not focus the input box".into());
        }
        tab.call("Input.insertText", json!({ "text": text.replace("\r\n", "\n") }), Duration::from_secs(10))?;
        let n = text.chars().count();
        let typed = poll_until(Instant::now() + Duration::from_secs(2), 50, || {
            let v = tab.eval(&cdp::chatgpt_input_text()).ok()?;
            v.as_str().filter(|actual| input_matches_question(actual, text)).map(|_| ())
        });
        if typed.is_none() {
            return Err(format!("the input box does not have the question ({n} chars)"));
        }
        log(&format!("chatgpt: the input box has the question ({n} chars)"));
        if !auto_send {
            log("chatgpt: put the question only (auto_send is off)");
            return Ok(());
        }
        let sent = |tab: &mut cdp::Session, wait: Duration| poll_until(Instant::now() + wait, 100, || tab.eval(cdp::CHATGPT_SENT).ok().filter(|v| v == &json!(true))).is_some();
        let key = |kind: &str| json!({ "type": kind, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "nativeVirtualKeyCode": 13, "text": if kind == "keyDown" { "\r" } else { "" } });
        tab.call("Input.dispatchKeyEvent", key("keyDown"), Duration::from_secs(5))?;
        tab.call("Input.dispatchKeyEvent", key("keyUp"), Duration::from_secs(5))?;
        if sent(&mut tab, Duration::from_secs(5)) {
            log(&format!("chatgpt: sent by Enter after {} ms", started.elapsed().as_millis()));
            clear_draft(&mut tab);
            return Ok(());
        }
        if tab.eval(cdp::CHATGPT_CLICK_SEND)? == json!(true) && sent(&mut tab, Duration::from_secs(10)) {
            log(&format!("chatgpt: sent by the send button after {} ms", started.elapsed().as_millis()));
            clear_draft(&mut tab);
            return Ok(());
        }
        Err("could not send (the question is left in the input box)".into())
    })();
    tab.close();
    result
}

/// そのウィンドウがある画面の作業領域(タスクバーを除く)
fn work_area_of(hwnd: HWND) -> Option<RECT> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() }.then_some(mi.rcWork)
}

/// 今ある一番上のウィンドウ(あとで新しく出たブラウザーのウィンドウを見分ける)
fn top_windows() -> std::collections::HashSet<isize> {
    let mut set = std::collections::HashSet::<isize>::new();
    unsafe extern "system" fn add(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe { (&mut *(data.0 as *mut std::collections::HashSet<isize>)).insert(hwnd.0 as isize) };
        true.into()
    }
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&mut set as *mut _ as isize)) };
    set
}

/// 新しく出た, 専用のブラウザー(同じexe)の本体のウィンドウ
fn new_browser_window(before: &std::collections::HashSet<isize>, exe_name: &str) -> Option<HWND> {
    struct Scan<'a> {
        before: &'a std::collections::HashSet<isize>,
        exe: &'a str,
        found: Option<HWND>,
    }
    unsafe extern "system" fn scan(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        let st = unsafe { &mut *(data.0 as *mut Scan<'_>) };
        let ok = unsafe {
            let mut rc = RECT::default();
            !st.before.contains(&(hwnd.0 as isize))
                && IsWindowVisible(hwnd).as_bool()
                && GetAncestor(hwnd, GA_ROOT) == hwnd
                && dark::class_name(hwnd) == "Chrome_WidgetWin_1"
                && GetWindowRect(hwnd, &mut rc).is_ok()
                && rc.right - rc.left > 400
                && rc.bottom - rc.top > 300
                && {
                    let mut pid = 0;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    Path::new(&winlist::process_path(pid)).file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(st.exe))
                }
        };
        if ok {
            st.found = Some(hwnd);
            return false.into();
        }
        true.into()
    }
    let mut st = Scan { before, exe: exe_name, found: None };
    let _ = unsafe { EnumWindows(Some(scan), LPARAM(&mut st as *mut _ as isize)) };
    st.found
}

/// ChatGPTのウィンドウを, 実行した画面へ動かして最大化する. うまくいかなくても送るのは続ける
fn maximize_on(tab: &mut cdp::Session, target: &ChatGptBrowser, before: &std::collections::HashSet<isize>, area: RECT) {
    let s = Duration::from_secs(5);
    let Ok(win) = tab.call("Browser.getWindowForTarget", json!({}), s) else {
        log("chatgpt: could not find the window to maximize");
        return;
    };
    let Some(id) = win.get("windowId").and_then(Value::as_i64) else { return };
    let state = win.get("bounds").and_then(|b| b.get("windowState")).and_then(Value::as_str).unwrap_or("normal").to_owned();
    if state != "normal" {
        let _ = tab.call("Browser.setWindowBounds", json!({ "windowId": id, "bounds": { "windowState": "normal" } }), s);
    }
    let exe = target.exe.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
    match poll_until(Instant::now() + Duration::from_secs(3), 50, || new_browser_window(before, &exe)) {
        Some(hwnd) => unsafe {
            let _ = SetWindowPos(hwnd, None, area.left + 40, area.top + 40, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        },
        None => log("chatgpt: could not find the new window, maximizing where it is"),
    }
    match tab.call("Browser.setWindowBounds", json!({ "windowId": id, "bounds": { "windowState": "maximized" } }), s) {
        Ok(_) => log(&format!("chatgpt: maximized the window on the display at ({}, {})", area.left, area.top)),
        Err(e) => log(&format!("chatgpt: could not maximize the window: {e}")),
    }
}

/// 送ったあと, ChatGPTが保存した書きかけを消す. 会話の画面へ移る途中でもう一度保存されることがあるので, 1秒あけてもう一度消す(K125)
fn clear_draft(tab: &mut cdp::Session) {
    let mut n = 0;
    for i in 0..2 {
        if i > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        n += tab.eval(cdp::CHATGPT_CLEAR_DRAFT).ok().and_then(|v| v.as_u64()).unwrap_or(0);
    }
    log(&format!("chatgpt: cleared the saved draft ({n} keys)"));
}

fn unlock_chatgpt_foreground() {
    CHATGPT_FOREGROUND_LOCKED.store(false, Ordering::SeqCst);
    let _ = unsafe { LockSetForegroundWindow(LSFW_UNLOCK) };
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
        set_foreground(h);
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
