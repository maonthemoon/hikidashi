//! 開く, コピー, kill などの実際の操作.

use super::{clipboard, dark, selection, winlist};
use super::storage::{env, expand, log};
use super::util::{wide, WStr};
use hikidashi_core::builtin::SysAction;
use hikidashi_core::chatgpt::{can_preload, input_matches_question, is_preload_window, normalize_input, question_url};
use hikidashi_core::config::{Config, OpenWith};
use hikidashi_core::kill::{explorer_can_start, explorer_folder_pids, explorer_taskbar_returned, ExplorerAction};
use hikidashi_core::manual;
use hikidashi_core::openwith::{self, Target, ToolKind};
use hikidashi_core::router::url_encode;
use std::collections::HashSet;
use std::ffi::OsString;
use std::os::windows::{ffi::OsStringExt, io::{AsRawHandle, FromRawHandle, OwnedHandle}, process::CommandExt};
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, BOOL, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GlobalFree, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_PRIVILEGE_NOT_HELD, HANDLE, HWND, LPARAM, RECT, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM, S_FALSE, S_OK};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK, CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationValuePattern, TreeScope_Descendants,
    UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_V};
use windows::Win32::UI::Shell::{AssocQueryStringW, SHEmptyRecycleBinW, ShellExecuteW, ASSOCF_IS_PROTOCOL, ASSOCF_NOTRUNCATE, ASSOCSTR_EXECUTABLE, SHERB_NOCONFIRMATION, SHERB_NOSOUND};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetForegroundWindow, MsgWaitForMultipleObjects, ShowWindowAsync, SetWindowPos, CHILDID_SELF, EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW, GA_ROOT, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, OBJID_WINDOW, QS_ALLINPUT,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, LockSetForegroundWindow,
    PeekMessageW, PostMessageW, SetForegroundWindow, ShowWindow, LSFW_LOCK, LSFW_UNLOCK, MSG, PM_REMOVE, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, WM_CLOSE,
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

/// 先読みを使わないときは, 質問を入れたURL, または質問をコピーしてChatGPTを開く(K105)
fn open_chatgpt(hwnd: HWND, q: &str, cfg: &Config) -> Result<(), String> {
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

pub const WM_APP_CHATGPT_PRELOAD: u32 = 0x8000 + 8;
const CHATGPT_WINDOW_WAIT: Duration = Duration::from_secs(10);
const CHATGPT_TITLE_WAIT: Duration = Duration::from_secs(20);
static CHATGPT_CLIPBOARD: Mutex<()> = Mutex::new(());

#[derive(PartialEq, Eq)]
struct ChatGptTarget {
    exe: PathBuf,
    exe_name: String,
    profile: String,
    home: String,
}

impl ChatGptTarget {
    fn from_config(cfg: &Config) -> Option<Self> {
        let browser = chosen_browser(cfg)?;
        let exe = browser.exe(cfg);
        if !can_preload(&cfg.chatgpt.mode, Some(browser.key()), exe.is_some()) {
            return None;
        }
        let exe = exe?;
        let exe_name = exe.file_name()?.to_string_lossy().into_owned();
        Some(Self { exe, exe_name, profile: browser.profile(cfg).into(), home: cfg.chatgpt.home.clone() })
    }

    fn start(&self, owner: HWND) -> Option<Arc<Mutex<bool>>> {
        let mut previous = HashSet::<isize>::new();
        unsafe extern "system" fn remember(hwnd: HWND, data: LPARAM) -> BOOL {
            (&mut *(data.0 as *mut HashSet<isize>)).insert(hwnd.0 as isize);
            true.into()
        }
        unsafe {
            EnumWindows(Some(remember), LPARAM(&mut previous as *mut _ as isize)).ok()?;
            CHATGPT_FOREGROUND_LOCKED.store(true, Ordering::SeqCst);
            let _ = LockSetForegroundWindow(LSFW_LOCK);
        }
        let mut cmd = std::process::Command::new(&self.exe);
        cmd.arg("--new-window");
        if !self.profile.is_empty() {
            cmd.arg(format!("--profile-directory={}", self.profile));
        }
        let started = Instant::now();
        log("chatgpt: preloading in a hidden window");
        let stopped = Arc::new(Mutex::new(false));
        let worker_stopped = Arc::clone(&stopped);
        let owner = owner.0 as isize;
        let exe_name = self.exe_name.to_ascii_lowercase();
        // ウィンドウが出た知らせを取りこぼさないよう, フックを付け終えてからブラウザーを起動する
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || find_and_hide_chatgpt(HWND(owner as *mut _), previous, started, &worker_stopped, &exe_name, ready_tx));
        let _ = ready_rx.recv_timeout(Duration::from_millis(500));
        if cmd.arg(&self.home).creation_flags(CREATE_NO_WINDOW).spawn().is_err() {
            *stopped.lock().unwrap() = true;
            unlock_chatgpt_foreground();
            log("chatgpt: no new browser window to hide");
            return None;
        }
        Some(stopped)
    }
}

struct ChatGptQuestion {
    text: String,
    config: Config,
}

struct ChatGptLoading {
    target: ChatGptTarget,
    question: Option<ChatGptQuestion>,
    /// 終了のとき, ウィンドウを隠してメッセージを送る処理の途中なら待ち合わせる
    stopped: Arc<Mutex<bool>>,
}

/// 隠したブラウザーのウィンドウはUIのスレッドで持ち, 一度でも出したら手放す
#[derive(Default)]
pub struct ChatGptPreload {
    hidden: Option<(ChatGptTarget, HWND)>,
    loading: Option<ChatGptLoading>,
    pub available: bool,
}

impl ChatGptPreload {
    pub fn start(&mut self, owner: HWND, cfg: &Config) {
        let target = ChatGptTarget::from_config(cfg);
        self.available = target.is_some();
        self.discard_old_window(target.as_ref());
        let Some(target) = target else { return };
        if self.hidden.is_some() {
            log("chatgpt: reusing the hidden window");
        } else if self.loading.is_some() {
            log("chatgpt: reusing the hidden window");
        } else {
            self.start_window(owner, target);
        }
    }

    pub fn ask_chatgpt(&mut self, owner: HWND, q: &str, cfg: &Config) -> Result<(), String> {
        let target = ChatGptTarget::from_config(cfg);
        self.discard_old_window(target.as_ref());
        let Some(target) = target else { return open_chatgpt(owner, q, cfg) };

        if let Some((_, hwnd)) = self.hidden.take() {
            show_chatgpt(owner, hwnd, q.to_owned(), cfg.chatgpt.auto_send);
            return Ok(());
        }
        if self.loading.is_none() {
            self.start_window(owner, target);
        } else if self.loading.as_ref().is_some_and(|loading| loading.target != target) {
            // 設定を変える前に開いたプロフィールには質問を貼らない
            return chatgpt_without_preload(owner, q, cfg);
        }
        if let Some(loading) = &mut self.loading {
            if loading.question.is_some() {
                return Err("A ChatGPT question is already opening".into());
            }
            loading.question = Some(ChatGptQuestion { text: q.to_owned(), config: cfg.clone() });
            Ok(())
        } else {
            chatgpt_without_preload(owner, q, cfg)
        }
    }

    fn discard_old_window(&mut self, target: Option<&ChatGptTarget>) {
        if let Some((stored, hwnd)) = &self.hidden {
            if !is_hidden_window(*hwnd) || Some(stored) != target {
                close_hidden_chatgpt(*hwnd);
                self.hidden = None;
            }
        }
    }

    fn start_window(&mut self, owner: HWND, target: ChatGptTarget) {
        if let Some(stopped) = target.start(owner) {
            self.loading = Some(ChatGptLoading { target, question: None, stopped });
        }
    }

    pub fn on_window(&mut self, owner: HWND, hwnd: HWND) {
        let Some(loading) = self.loading.take() else { return };
        match (is_hidden_window(hwnd), loading.question) {
            (true, Some(q)) => show_chatgpt(owner, hwnd, q.text, q.config.chatgpt.auto_send),
            (true, None) => self.hidden = Some((loading.target, hwnd)),
            (false, Some(q)) => {
                if let Err(e) = chatgpt_without_preload(owner, &q.text, &q.config) {
                    log(&format!("error: {e}"));
                }
            }
            (false, None) => {}
        }
    }

    pub fn close(&mut self, owner: HWND, delivered: Option<HWND>) {
        if let Some((_, hwnd)) = self.hidden.take() {
            close_hidden_chatgpt(hwnd);
        }
        if let Some(loading) = self.loading.take() {
            *loading.stopped.lock().unwrap() = true;
            // ワーカーが隠した直後に終了した場合も, 届いたハンドルで閉じる
            if let Some(hwnd) = delivered {
                close_hidden_chatgpt(hwnd);
            } else {
                let mut msg = MSG::default();
                if unsafe { PeekMessageW(&mut msg, Some(owner), WM_APP_CHATGPT_PRELOAD, WM_APP_CHATGPT_PRELOAD, PM_REMOVE) }.as_bool() {
                    close_hidden_chatgpt(HWND(msg.wParam.0 as *mut _));
                }
            }
            unlock_chatgpt_foreground();
        }
    }
}

fn chatgpt_without_preload(owner: HWND, q: &str, cfg: &Config) -> Result<(), String> {
    log("chatgpt: no preloaded window, opened with ?q= instead");
    open_chatgpt(owner, q, cfg)
}

fn unlock_chatgpt_foreground() {
    CHATGPT_FOREGROUND_LOCKED.store(false, Ordering::SeqCst);
    let _ = unsafe { LockSetForegroundWindow(LSFW_UNLOCK) };
}

fn is_hidden_window(hwnd: HWND) -> bool {
    unsafe { IsWindow(Some(hwnd)).as_bool() && !IsWindowVisible(hwnd).as_bool() }
}

fn close_hidden_chatgpt(hwnd: HWND) {
    MOVED_OFF_SCREEN.lock().unwrap().retain(|(h, _, _)| *h != hwnd.0 as isize);
    if is_hidden_window(hwnd) && unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok() {
        log("chatgpt: closed the hidden window");
    }
}

/// 先読みで開いたブラウザーのウィンドウか. 前からあったもの, 見えないもの, 小さいもの, 別のexeのものは除く
fn is_new_browser_window(hwnd: HWND, previous: &HashSet<isize>, expected_exe: &str) -> bool {
    unsafe { IsWindowVisible(hwnd).as_bool() && is_new_browser_frame(hwnd, previous, expected_exe) }
}

/// 先読みで開いたブラウザーのウィンドウか(見えているかは問わない. 作られた知らせのときはまだ見えていないことがある)
fn is_new_browser_frame(hwnd: HWND, previous: &HashSet<isize>, expected_exe: &str) -> bool {
    unsafe {
        if previous.contains(&(hwnd.0 as isize)) || GetAncestor(hwnd, GA_ROOT) != hwnd {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err()
            || !is_preload_window(&dark::class_name(hwnd), rect.right - rect.left, rect.bottom - rect.top)
        {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let exe = winlist::process_path(pid);
        Path::new(&exe).file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case(expected_exe))
    }
}

fn new_browser_window(previous: &HashSet<isize>, expected_exe: &str) -> Option<HWND> {
    struct Scan<'a> {
        previous: &'a HashSet<isize>,
        expected_exe: &'a str,
        found: Option<HWND>,
    }
    unsafe extern "system" fn scan(hwnd: HWND, data: LPARAM) -> BOOL {
        let state = &mut *(data.0 as *mut Scan<'_>);
        if is_new_browser_window(hwnd, state.previous, state.expected_exe) {
            state.found = Some(hwnd);
            return false.into();
        }
        true.into()
    }
    let mut state = Scan { previous, expected_exe, found: None };
    let _ = unsafe { EnumWindows(Some(scan), LPARAM(&mut state as *mut _ as isize)) };
    state.found
}

/// 先読みのウィンドウを作られたときに画面の外へ動かす先(K117の続き). 出た知らせで隠すだけでは, 隠すまでの間に黒いウィンドウが見えたため
const OFF_SCREEN: i32 = -32000;

/// 画面の外へ動かした先読みのウィンドウと, 元の位置(左上). 出すときに元へ戻す
static MOVED_OFF_SCREEN: Mutex<Vec<(isize, i32, i32)>> = Mutex::new(Vec::new());

/// 画面の外へ動かした先読みのウィンドウを, 元の位置へ戻す
fn move_back_on_screen(hwnd: HWND) {
    let entry = {
        let mut moved = MOVED_OFF_SCREEN.lock().unwrap();
        let i = moved.iter().position(|(h, _, _)| *h == hwnd.0 as isize);
        i.map(|i| moved.remove(i))
    };
    if let Some((_, x, y)) = entry {
        let _ = unsafe { SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
        log(&format!("chatgpt: moved the preloaded window back to ({x}, {y})"));
    }
}

/// 先読みのウィンドウを待つスレッドだけが使う. フックの知らせ(`on_window_event`)が見つけたウィンドウを置く
struct ShowWatch {
    previous: HashSet<isize>,
    expected_exe: String,
    found: Option<HWND>,
    /// 作られた知らせで画面の外へ動かした
    moved: bool,
}

thread_local! {
    static SHOW_WATCH: std::cell::RefCell<Option<ShowWatch>> = const { std::cell::RefCell::new(None) };
}

/// ウィンドウが作られた知らせと出た知らせ. 先読みのウィンドウが作られたら, すぐ画面の外へ動かす(知らせは遅れて届き,
/// そのときにはもう見えていることがあるので, 隠すより先に動かす. 動かすのは相手のスレッドを待つので, 隠すより確か).
/// 出たら, その場で隠す(2msごとに探すより早く, 画面にほとんど出さないため)
unsafe extern "system" fn on_window_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    SHOW_WATCH.with(|watch| {
        let Ok(mut watch) = watch.try_borrow_mut() else { return };
        let Some(watch) = watch.as_mut() else { return };
        if event == EVENT_OBJECT_CREATE {
            if watch.found.is_none() && !watch.moved && is_new_browser_frame(hwnd, &watch.previous, &watch.expected_exe) {
                let mut rect = RECT::default();
                if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
                    && unsafe { SetWindowPos(hwnd, None, OFF_SCREEN, OFF_SCREEN, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) }.is_ok()
                {
                    MOVED_OFF_SCREEN.lock().unwrap().push((hwnd.0 as isize, rect.left, rect.top));
                    watch.moved = true;
                }
            }
            return;
        }
        if event != EVENT_OBJECT_SHOW {
            return;
        }
        if watch.found.is_none() && is_new_browser_window(hwnd, &watch.previous, &watch.expected_exe) {
            // 相手のスレッドを待たない
            let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
            watch.found = Some(hwnd);
        }
    });
}

/// 先読みのウィンドウを待つ. ウィンドウが出た知らせで見つけ, 知らせを取りこぼしたときのために2msごとに探しもする.
/// 2つ目は, 見つけたのが知らせによるものか
fn wait_for_chatgpt_window(previous: HashSet<isize>, expected_exe: &str, deadline: Instant, stopped: &Mutex<bool>, ready: std::sync::mpsc::Sender<()>) -> (Option<HWND>, bool) {
    SHOW_WATCH.with(|watch| *watch.borrow_mut() = Some(ShowWatch { previous, expected_exe: expected_exe.to_owned(), found: None, moved: false }));
    let hook = unsafe {
        // EVENT_OBJECT_CREATE(0x8000)からEVENT_OBJECT_SHOW(0x8002)まで. 間のDESTROYは使わない
        SetWinEventHook(EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW, None, Some(on_window_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS)
    };
    if hook.is_invalid() {
        log("chatgpt: could not watch for the new window, looking for it instead");
    }
    let _ = ready.send(());
    let found_by_event = || SHOW_WATCH.with(|watch| watch.borrow().as_ref().and_then(|watch| watch.found));
    let result = loop {
        if *stopped.lock().unwrap() {
            break (None, false);
        }
        // 知らせはPeekMessageの中で`on_window_event`に届く
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {}
        if let Some(hwnd) = found_by_event() {
            break (Some(hwnd), true);
        }
        let scanned = SHOW_WATCH.with(|watch| watch.borrow().as_ref().and_then(|watch| new_browser_window(&watch.previous, &watch.expected_exe)));
        if let Some(hwnd) = scanned {
            break (Some(hwnd), false);
        }
        let now = Instant::now();
        if now >= deadline {
            break (None, false);
        }
        let wait = deadline.saturating_duration_since(now).min(Duration::from_millis(2)).as_millis().max(1) as u32;
        let _ = unsafe { MsgWaitForMultipleObjects(None, false, wait, QS_ALLINPUT) };
    };
    if !hook.is_invalid() {
        let _ = unsafe { UnhookWinEvent(hook) };
    }
    SHOW_WATCH.with(|watch| watch.borrow_mut().take());
    result
}

fn poll_until<T>(deadline: Instant, interval_ms: u64, mut read: impl FnMut() -> Option<T>) -> Option<T> {
    while Instant::now() < deadline {
        if let Some(value) = read() {
            return Some(value);
        }
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(interval_ms)));
    }
    None
}

fn find_and_hide_chatgpt(owner: HWND, previous: HashSet<isize>, started: Instant, stopped: &Mutex<bool>, expected_exe: &str, ready: std::sync::mpsc::Sender<()>) {
    let (found, by_event) = wait_for_chatgpt_window(previous, expected_exe, started + CHATGPT_WINDOW_WAIT, stopped, ready);
    let hwnd = {
        let stopped = stopped.lock().unwrap();
        if *stopped {
            return;
        }
        let hwnd = found.unwrap_or_default();
        if found.is_some() {
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            let how = if by_event { "as it appeared" } else { "found by scanning" };
            let off = if MOVED_OFF_SCREEN.lock().unwrap().iter().any(|(h, _, _)| *h == hwnd.0 as isize) { ", moved off the screen as it was created" } else { "" };
            log(&format!("chatgpt: hid the preloaded window after {} ms ({how}{off})", started.elapsed().as_millis()));
        } else {
            log("chatgpt: no new browser window to hide");
        }
        unlock_chatgpt_foreground();
        if unsafe { PostMessageW(Some(owner), WM_APP_CHATGPT_PRELOAD, WPARAM(hwnd.0 as usize), LPARAM(0)) }.is_err() {
            close_hidden_chatgpt(hwnd);
            return;
        }
        hwnd
    };
    if found.is_some() && wait_for_chatgpt_title(hwnd, Instant::now() + CHATGPT_TITLE_WAIT) {
        log(&format!("chatgpt: the hidden window is ready after {} ms", started.elapsed().as_millis()));
    }
}

fn chatgpt_ready(hwnd: HWND) -> bool {
    winlist::window_title(hwnd).is_some_and(|title| title.contains("ChatGPT"))
}

fn wait_for_chatgpt_title(hwnd: HWND, deadline: Instant) -> bool {
    poll_until(deadline, 50, || {
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            Some(false)
        } else {
            chatgpt_ready(hwnd).then_some(true)
        }
    }) == Some(true)
}

fn show_chatgpt(owner: HWND, hwnd: HWND, text: String, auto_send: bool) {
    unlock_chatgpt_foreground();
    let state = if chatgpt_ready(hwnd) { "ready" } else { "loading" };
    let shown = Instant::now();
    move_back_on_screen(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        set_foreground(hwnd);
    }
    log(&format!("chatgpt: showing the preloaded window ({state})"));
    let (owner, hwnd) = (owner.0 as isize, hwnd.0 as isize);
    std::thread::spawn(move || {
        let (owner, hwnd) = (HWND(owner as *mut _), HWND(hwnd as *mut _));
        if let Err(why) = paste_into_chatgpt(owner, hwnd, shown, &text, auto_send) {
            let _clipboard = CHATGPT_CLIPBOARD.lock().unwrap();
            if let Err(e) = clipboard::set_text(owner, &clipboard_question(&text)) {
                log(&format!("chatgpt: could not paste ({why}), could not copy the question: {e}"));
            } else {
                log(&format!("chatgpt: could not paste ({why}), the question is on the clipboard"));
            }
        }
    });
}

fn clipboard_question(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n")
}

fn chatgpt_input(uia: &IUIAutomation, hwnd: HWND) -> Option<IUIAutomationElement> {
    const IDS: [&str; 3] = ["prompt-textarea", "mobile-composer-prompt", "pending-home-input"];
    unsafe {
        let root = uia.ElementFromHandle(hwnd).ok()?;
        let document = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0)).ok()?;
        let page = root.FindFirst(TreeScope_Descendants, &document).ok()?;
        let edit = uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_EditControlTypeId.0)).ok()?;
        let edits = page.FindAll(TreeScope_Descendants, &edit).ok()?;
        for i in 0..edits.Length().ok()? {
            let Ok(input) = edits.GetElement(i) else { continue };
            if input.CurrentAutomationId().is_ok_and(|id| IDS.contains(&id.to_string().as_str())) {
                return Some(input);
            }
        }
        edits.GetElement(0).ok()
    }
}

fn chatgpt_input_text(input: &IUIAutomationElement) -> Option<String> {
    unsafe {
        if let Ok(value) = input.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            if let Ok(text) = value.CurrentValue() {
                return Some(text.to_string());
            }
        }
        if let Ok(text) = input.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
            if let Ok(text) = text.DocumentRange().and_then(|range| range.GetText(-1)) {
                return Some(text.to_string());
            }
        }
        input.CurrentName().ok().map(|name| name.to_string())
    }
}

fn press_chatgpt_keys(keys: &[VIRTUAL_KEY]) -> bool {
    let inputs: Vec<_> = keys
        .iter()
        .map(|&vk| (vk, false))
        .chain(keys.iter().rev().map(|&vk| (vk, true)))
        .map(|(vk, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            } },
        })
        .collect();
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

fn paste_into_chatgpt(owner: HWND, hwnd: HWND, shown: Instant, text: &str, auto_send: bool) -> Result<(), String> {
    if !wait_for_chatgpt_title(hwnd, shown + CHATGPT_TITLE_WAIT) {
        return Err("no ChatGPT title".into());
    }
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(|_| "could not initialize UI Automation")?;
    }
    let result = (|| {
        let uia: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| "could not create UI Automation")?;
        let input = poll_until(Instant::now() + Duration::from_secs(10), 100, || chatgpt_input(&uia, hwnd))
            .ok_or("no input box")?;
        let paste_guard = CHATGPT_CLIPBOARD.lock().unwrap();
        poll_until(Instant::now() + Duration::from_secs(1), 10, || (!selection::modifiers_held()).then_some(()))
            .ok_or("modifier key still held")?;
        if unsafe { GetForegroundWindow() } != hwnd {
            return Err("ChatGPT is not in front".into());
        }
        unsafe { input.SetFocus() }.map_err(|_| "could not focus the input box")?;
        let before = chatgpt_input_text(&input);
        let clipboard_text = clipboard_question(text);
        let (previous, written) = clipboard::set_text_for_paste(owner, &clipboard_text)?;
        if unsafe { GetForegroundWindow() } != hwnd {
            return Err("ChatGPT is not in front".into());
        }
        if !press_chatgpt_keys(&[VK_CONTROL, VK_V]) {
            return Err("could not send Ctrl+V".into());
        }
        let n = text.chars().count();
        log(&format!("chatgpt: pasted {n} chars after {} ms", shown.elapsed().as_millis()));
        let read = || chatgpt_input_text(&input).or_else(|| chatgpt_input(&uia, hwnd).and_then(|input| chatgpt_input_text(&input)));
        // Ctrl+Vを送ったあと, ブラウザーがクリップボードを読んで欄が変わるまで待つ
        let _ = poll_until(Instant::now() + Duration::from_secs(1), 50, || {
            read().filter(|actual| Some(actual) != before.as_ref())
        });
        let mut read_chars = 0;
        let matched = poll_until(Instant::now() + Duration::from_secs(2), 100, || {
            let actual = read()?;
            read_chars = actual.chars().count();
            input_matches_question(&actual, text).then_some(())
        });
        if matched.is_none() {
            let _ = clipboard::set_text(owner, &clipboard_text);
            drop(paste_guard);
            log(&format!("chatgpt: the input box does not match ({read_chars} chars), not sending"));
            return Ok(());
        }
        clipboard::restore_text_after_paste(owner, previous.as_deref(), &clipboard_text, written);
        drop(paste_guard);
        log(&format!("chatgpt: the input box has the question ({n} chars)"));
        if !auto_send {
            log("chatgpt: paste only (auto_send is off)");
            return Ok(());
        }
        if unsafe { GetForegroundWindow() } != hwnd {
            log("chatgpt: not sending, ChatGPT is not in front");
            return Ok(());
        }
        if selection::modifiers_held() {
            log("chatgpt: not sending, modifier key still held");
            return Ok(());
        }
        if press_chatgpt_keys(&[windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN]) {
            log("chatgpt: sent Enter");
            let empty = poll_until(Instant::now() + Duration::from_secs(3), 100, || {
                read().filter(|s| normalize_input(s).is_empty())
            });
            if empty.is_some() {
                log("chatgpt: sent (the input box is empty)");
                return Ok(());
            }
        }
        log("chatgpt: could not confirm sending");
        Ok(())
    })();
    unsafe { CoUninitialize() };
    result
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
