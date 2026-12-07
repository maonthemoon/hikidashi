//! 画面が止まったときの見張り(K29). 入力の途中で固まることがある, という会社PCでの指摘から.
//! 裏のスレッドが0.2秒ごとに窓へ合図を送り(PostMessage), 画面のスレッドが返事をするまでの時間を測る.
//! 0.3秒以上返事がなければ, そのとき画面のスレッドが何をしていたか(`doing`で書いたもの)を覚えておき,
//! 返事が来たら`hikidashi.log`に`ui: no response for 1234 ms (doing: icon C:\…)`と書く.
//! 打った文字はログに書かない(長さだけ).
//! 画面が5秒以上止まったら, 戻るのを待たずにその時点でも書く. 裏のスレッドがファイルの場所に問い合わせている間も
//! `bg`で見張り, 決めた時間を超えたらすぐに書く(オフラインで起動したとき, Hikidashiを止めるまでエクスプローラーが固まった.
//! 止めると戻るので, 戻ってから書くのでは残らない).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_PING: u32 = 0x8000 + 30;

static DOING: Mutex<String> = Mutex::new(String::new());
static PONG: AtomicU64 = AtomicU64::new(0);

/// 裏のスレッドが今問い合わせていること(スレッド名, 内容, 始めた時刻, 書くまでの時間, 書いたか)
struct BgItem {
    id: u64,
    thread: String,
    what: String,
    start: Instant,
    limit: Duration,
    logged: bool,
}

static BG: Mutex<Vec<BgItem>> = Mutex::new(Vec::new());
static BG_ID: AtomicU64 = AtomicU64::new(0);

/// 裏のスレッドがこれから行うこと(フォルダーの確認など, 相手が返事をしないと止まるもの).
/// `limit`を過ぎても終わらなければ`stuck: …`をログに書き, 終わったら`… done after N ms`を書く
pub fn bg(what: impl Into<String>, limit: Duration) -> Bg {
    let id = BG_ID.fetch_add(1, Ordering::Relaxed);
    let thread = std::thread::current().name().unwrap_or("?").to_string();
    BG.lock().unwrap().push(BgItem { id, thread, what: what.into(), start: Instant::now(), limit, logged: false });
    Bg { id }
}

pub struct Bg {
    id: u64,
}

impl Drop for Bg {
    fn drop(&mut self) {
        let mut v = BG.lock().unwrap();
        if let Some(i) = v.iter().position(|b| b.id == self.id) {
            let b = v.remove(i);
            if b.logged {
                super::storage::log(&format!("{}: {} done after {} ms", b.thread, b.what, b.start.elapsed().as_millis()));
            }
        }
    }
}

/// 時間を超えた裏の問い合わせを書く(1つにつき1回)
fn log_stuck_bg() {
    let mut v = BG.lock().unwrap();
    for b in v.iter_mut().filter(|b| !b.logged && b.start.elapsed() >= b.limit) {
        b.logged = true;
        super::storage::log(&format!("stuck: {}: {} for {} s so far", b.thread, b.what, b.start.elapsed().as_secs()));
    }
}

/// 画面のスレッドがこれから行うこと. 返したものを捨てると元に戻る(入れ子にできる)
pub fn doing(what: impl Into<String>) -> Doing {
    let mut d = DOING.lock().unwrap();
    let prev = std::mem::replace(&mut *d, what.into());
    Doing { prev }
}

pub struct Doing {
    prev: String,
}

impl Drop for Doing {
    fn drop(&mut self) {
        *DOING.lock().unwrap() = std::mem::take(&mut self.prev);
    }
}

/// 合図への返事(画面のスレッドで, 窓が`WM_APP_PING`を受けたとき)
pub fn pong(seq: u64) {
    PONG.store(seq, Ordering::Relaxed);
}

/// 見張りを始める
pub fn start(hwnd: HWND) {
    let h = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("ui-watch".into())
        .spawn(move || {
            let mut seq = 0u64;
            let mut sent = Instant::now();
            let mut seen: Option<String> = None;
            // 止まっている間に, 5秒の時点で書いたか
            let mut stuck_logged = false;
            loop {
                std::thread::sleep(Duration::from_millis(100));
                log_stuck_bg();
                let answered = PONG.load(Ordering::Relaxed) >= seq;
                if answered {
                    stuck_logged = false;
                    if let Some(what) = seen.take() {
                        let ms = sent.elapsed().as_millis();
                        super::storage::log(&format!("ui: no response for {ms} ms (doing: {})", if what.is_empty() { "unknown" } else { &what }));
                    }
                    if sent.elapsed() < Duration::from_millis(200) {
                        continue;
                    }
                    seq += 1;
                    sent = Instant::now();
                    unsafe {
                        if PostMessageW(Some(HWND(h as *mut _)), WM_APP_PING, WPARAM(seq as usize), LPARAM(0)).is_err() {
                            return;
                        }
                    }
                } else if seen.is_none() && sent.elapsed() >= Duration::from_millis(300) {
                    // 止まっている間に, 何をしていたかを覚える
                    seen = Some(DOING.lock().unwrap().clone());
                } else if !stuck_logged && sent.elapsed() >= Duration::from_secs(5) {
                    stuck_logged = true;
                    let what = seen.clone().unwrap_or_default();
                    super::storage::log(&format!("stuck: ui: no response for 5 s so far (doing: {})", if what.is_empty() { "unknown" } else { &what }));
                }
            }
        })
        .ok();
}

/// 落ちたとき(メモリの誤りなど. Rustのパニックではないもの)に, 理由と場所をログに書く(K50)
pub fn log_crashes() {
    use windows::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter;
    unsafe {
        SetUnhandledExceptionFilter(Some(on_crash));
    }
}

unsafe extern "system" fn on_crash(info: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use windows::core::PCWSTR;
    use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT};
    if let Some(rec) = info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) {
        let addr = rec.ExceptionAddress as usize;
        let mut h = windows::Win32::Foundation::HMODULE::default();
        let mut name = String::new();
        if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, PCWSTR(addr as *const u16), &mut h).is_ok() {
            let mut buf = [0u16; 260];
            let n = GetModuleFileNameW(Some(h), &mut buf) as usize;
            // フォルダーは書かない(ユーザー名が入るため)
            name = String::from_utf16_lossy(&buf[..n]).rsplit('\\').next().unwrap_or("").to_string();
        }
        let doing = DOING.try_lock().map(|d| d.clone()).unwrap_or_default();
        super::storage::log(&format!(
            "crash: code 0x{:08X} at {}+0x{:X} (thread: {}, doing: {doing})",
            rec.ExceptionCode.0 as u32,
            name,
            addr.wrapping_sub(h.0 as usize),
            std::thread::current().name().unwrap_or("?")
        ));
    }
    // あとはWindowsに任せる(いつもどおり終わる)
    0
}
