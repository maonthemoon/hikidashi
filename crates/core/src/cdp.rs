//! ブラウザーの操作の窓口(Chrome DevTools Protocol)の小さなクライアント(K121).
//! 同じPCの中(127.0.0.1)だけで話すので, WebSocketは暗号なし・拡張なしの最小の形で自分で書く(クレートを足さない).

pub use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

/// `http://127.0.0.1:{port}{path}`を取ってJSONにする(`/json/version`, `/json`).
/// ブラウザーは`Connection: close`でもつながりを閉じないことがあるので, `Content-Length`の分だけ読む
pub fn http_json(port: u16, path: &str, timeout: Duration) -> Result<Value, String> {
    let mut s = connect(port, timeout)?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let mut status = String::new();
    r.read_line(&mut status).map_err(|e| e.to_string())?;
    if !status.starts_with("HTTP/1.1 200") {
        return Err(status.trim().to_owned());
    }
    let mut length = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 || line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                length = v.trim().parse::<usize>().ok();
            }
        }
    }
    let mut body = Vec::new();
    match length {
        Some(n) => {
            body.resize(n, 0);
            r.read_exact(&mut body).map_err(|e| e.to_string())?;
        }
        None => {
            r.read_to_end(&mut body).map_err(|e| e.to_string())?;
        }
    }
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

fn connect(port: u16, timeout: Duration) -> Result<TcpStream, String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let s = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let _ = s.set_nodelay(true);
    Ok(s)
}

/// `ws://127.0.0.1:{port}/devtools/...`の`/devtools/...`の部分
pub fn ws_path(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("ws://")?;
    rest.find('/').map(|i| &rest[i..])
}

/// WebSocketの1つのつながり. 送るフレームはマスクを掛ける(クライアントの決まり)
pub struct WebSocket {
    stream: BufReader<TcpStream>,
    seed: u64,
}

impl WebSocket {
    pub fn connect(port: u16, path: &str, timeout: Duration) -> Result<Self, String> {
        let mut s = connect(port, timeout)?;
        let seed = seed();
        let key = base64(&seed.to_le_bytes().iter().chain(seed.rotate_left(17).to_le_bytes().iter()).copied().collect::<Vec<_>>());
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut stream = BufReader::new(s);
        let mut status = String::new();
        stream.read_line(&mut status).map_err(|e| e.to_string())?;
        if !status.starts_with("HTTP/1.1 101") {
            return Err(format!("websocket: {}", status.trim()));
        }
        loop {
            let mut line = String::new();
            stream.read_line(&mut line).map_err(|e| e.to_string())?;
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }
        Ok(Self { stream, seed })
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let frame = encode_frame(0x1, text.as_bytes(), (self.seed >> 16) as u32);
        self.stream.get_mut().write_all(&frame).map_err(|e| e.to_string())
    }

    /// 次の文字のメッセージ. pingには答え, 閉じられたらエラー
    pub fn read_text(&mut self) -> Result<String, String> {
        let mut message = Vec::new();
        loop {
            let (fin, opcode, payload) = read_frame(&mut self.stream)?;
            match opcode {
                0x9 => {
                    let pong = encode_frame(0xA, &payload, self.seed as u32);
                    self.stream.get_mut().write_all(&pong).map_err(|e| e.to_string())?;
                }
                0xA => {}
                0x8 => return Err("websocket closed".into()),
                _ => {
                    message.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(message).map_err(|e| e.to_string());
                    }
                }
            }
        }
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        let _ = self.stream.get_ref().set_read_timeout(Some(timeout));
    }

    pub fn close(mut self) {
        let frame = encode_frame(0x8, &[], self.seed as u32);
        let _ = self.stream.get_mut().write_all(&frame);
        let _ = self.stream.get_ref().shutdown(Shutdown::Both);
    }
}

fn seed() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    t ^ (std::process::id() as u64).rotate_left(32) ^ 0x9E37_79B9_7F4A_7C15
}

/// 1つのフレーム(fin付き). `mask`が0でなければマスクを掛ける
pub fn encode_frame(opcode: u8, payload: &[u8], mask: u32) -> Vec<u8> {
    let mut f = vec![0x80 | opcode];
    let masked = if mask != 0 { 0x80 } else { 0 };
    let n = payload.len();
    if n < 126 {
        f.push(masked | n as u8);
    } else if n <= 0xFFFF {
        f.push(masked | 126);
        f.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        f.push(masked | 127);
        f.extend_from_slice(&(n as u64).to_be_bytes());
    }
    if mask != 0 {
        let key = mask.to_be_bytes();
        f.extend_from_slice(&key);
        f.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
    } else {
        f.extend_from_slice(payload);
    }
    f
}

/// 1つのフレームを読む. (fin, opcode, 中身)
pub fn read_frame(r: &mut impl Read) -> Result<(bool, u8, Vec<u8>), String> {
    let mut h = [0u8; 2];
    r.read_exact(&mut h).map_err(|e| e.to_string())?;
    let fin = h[0] & 0x80 != 0;
    let opcode = h[0] & 0x0F;
    let masked = h[1] & 0x80 != 0;
    let mut n = (h[1] & 0x7F) as u64;
    if n == 126 {
        let mut b = [0u8; 2];
        r.read_exact(&mut b).map_err(|e| e.to_string())?;
        n = u16::from_be_bytes(b) as u64;
    } else if n == 127 {
        let mut b = [0u8; 8];
        r.read_exact(&mut b).map_err(|e| e.to_string())?;
        n = u64::from_be_bytes(b);
    }
    if n > 64 * 1024 * 1024 {
        return Err("websocket frame too large".into());
    }
    let mut key = [0u8; 4];
    if masked {
        r.read_exact(&mut key).map_err(|e| e.to_string())?;
    }
    let mut payload = vec![0u8; n as usize];
    r.read_exact(&mut payload).map_err(|e| e.to_string())?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= key[i % 4];
        }
    }
    Ok((fin, opcode, payload))
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let v = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(v >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// 操作の窓口の1つのつながり(ブラウザー全体か, 1つのタブ)
pub struct Session {
    ws: WebSocket,
    id: u64,
}

impl Session {
    pub fn connect(port: u16, ws_url: &str, timeout: Duration) -> Result<Self, String> {
        let path = ws_path(ws_url).ok_or("bad websocket url")?;
        Ok(Self { ws: WebSocket::connect(port, path, timeout)?, id: 0 })
    }

    /// 命令を送り, 同じ番号の返事を待つ(途中の知らせは読み捨てる)
    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        self.id += 1;
        let id = self.id;
        self.ws.send_text(&json!({ "id": id, "method": method, "params": params }).to_string())?;
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("{method}: no answer"));
            }
            self.ws.set_timeout(left.max(Duration::from_millis(1)));
            let text = self.ws.read_text()?;
            let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(e) = v.get("error") {
                    return Err(format!("{method}: {}", e.get("message").and_then(Value::as_str).unwrap_or("error")));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    /// ページの中でJavaScriptの式を評価し, 値を返す
    pub fn eval(&mut self, expr: &str) -> Result<Value, String> {
        let r = self.call("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }), Duration::from_secs(10))?;
        if r.get("exceptionDetails").is_some() {
            return Err("script error".into());
        }
        Ok(r.get("result").and_then(|r| r.get("value")).cloned().unwrap_or(Value::Null))
    }

    pub fn close(self) {
        self.ws.close();
    }
}

/// ChatGPTの入力欄(今は`textarea#mobile-composer-prompt`. 前は`#prompt-textarea`. 形が変わっても探せるよう, 書ける欄を順に探す)
pub const CHATGPT_INPUT: &str = "(document.querySelector('#prompt-textarea') || document.querySelector('textarea[name=prompt]') || document.querySelector('main [contenteditable=true]') || document.querySelector('textarea'))";

/// 入力欄があるか
pub fn chatgpt_input_ready() -> String {
    format!("!!{CHATGPT_INPUT}")
}

/// 入力欄を選んで中身を全部選ぶ(続けて入れる文で置き換える)
pub fn chatgpt_focus_input() -> String {
    format!("(() => {{ const e = {CHATGPT_INPUT}; if (!e) return false; e.focus(); if (e.select) e.select(); else document.execCommand('selectAll'); return true; }})()")
}

/// 入力欄の文
pub fn chatgpt_input_text() -> String {
    format!("(() => {{ const e = {CHATGPT_INPUT}; return e ? (e.value !== undefined ? e.value : e.innerText) : null; }})()")
}

/// 送れたか(会話の行ができたか, 会話のURLになったか)
pub const CHATGPT_SENT: &str = "location.pathname.startsWith('/c/') || document.querySelectorAll('[data-message-author-role]').length > 0";

/// ChatGPTが入力欄の文を書きかけとして保存したもの(`localStorage`の`…/composerDraft/…`)を消し, 消した数を返す.
/// 送ったあとに残ると, 次に開いたChatGPTの入力欄に前の文が戻るため(K125. ログインなしでは`oai/apps/lightweight-web/composerDraft/v1`)
pub const CHATGPT_CLEAR_DRAFT: &str = "(() => { const ks = Object.keys(localStorage).filter(k => k.includes('composerDraft')); ks.forEach(k => localStorage.removeItem(k)); return ks.length; })()";

/// 送るボタンを押す. 押せたらtrue
pub const CHATGPT_CLICK_SEND: &str = "(() => { const b = document.querySelector('[data-testid=send-button], #composer-submit-button, button[aria-label*=Send], button[aria-label*=送信]'); if (!b || b.disabled) return false; b.click(); return true; })()";

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn base64_matches_the_rfc_examples() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(b"the sample nonce"), "dGhlIHNhbXBsZSBub25jZQ==");
    }

    #[test]
    fn frames_round_trip_with_and_without_mask_and_long_lengths() {
        for n in [0usize, 5, 125, 126, 300, 65_535, 65_536, 70_000] {
            let payload: Vec<u8> = (0..n).map(|i| (i * 7) as u8).collect();
            for mask in [0u32, 0x1234_5678] {
                let f = encode_frame(0x1, &payload, mask);
                let (fin, op, got) = read_frame(&mut &f[..]).unwrap();
                assert!(fin);
                assert_eq!(op, 1);
                assert_eq!(got, payload, "n={n} mask={mask}");
            }
        }
    }

    #[test]
    fn ws_path_takes_the_part_after_the_host() {
        assert_eq!(ws_path("ws://127.0.0.1:9222/devtools/page/ABC"), Some("/devtools/page/ABC"));
        assert_eq!(ws_path("http://x/y"), None);
    }

    /// 小さなWebSocketのサーバー(1つのつながりだけ). 受けた命令に, 知らせを1つはさんでから返事をする
    fn fake_devtools() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut w = s;
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
            }
            w.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n").unwrap();
            // 長い知らせを分けて送る(続きのフレーム)
            let long = "x".repeat(70_000);
            let event = format!("{{\"method\":\"Page.event\",\"params\":{{\"pad\":\"{long}\"}}}}");
            let (a, b) = event.as_bytes().split_at(100);
            let mut first = encode_frame(0x1, a, 0);
            first[0] &= 0x7F;
            w.write_all(&first).unwrap();
            w.write_all(&encode_frame(0x9, b"hi", 0)).unwrap();
            w.write_all(&encode_frame(0x0, b, 0)).unwrap();
            while let Ok((_, op, payload)) = read_frame(&mut r) {
                if op == 0x8 {
                    break;
                }
                if op != 0x1 {
                    continue;
                }
                let v: Value = serde_json::from_slice(&payload).unwrap();
                let id = v["id"].as_u64().unwrap();
                let expr = v["params"]["expression"].as_str().unwrap_or("").to_owned();
                let answer = json!({ "id": id, "result": { "result": { "type": "string", "value": format!("got {expr}") } } });
                w.write_all(&encode_frame(0x1, answer.to_string().as_bytes(), 0)).unwrap();
            }
        });
        port
    }

    #[test]
    fn http_json_reads_the_body_by_content_length_without_waiting_for_close() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut w = s;
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
            }
            let body = "[{\"type\":\"page\",\"url\":\"https://chatgpt.com/\"}]";
            write!(w, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            // つながりは閉じずに待つ
            std::thread::sleep(Duration::from_secs(5));
        });
        let t = Instant::now();
        let v = http_json(port, "/json", Duration::from_secs(3)).unwrap();
        assert_eq!(v[0]["url"], "https://chatgpt.com/");
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn session_reads_answers_past_events_pings_and_continuation_frames() {
        let port = fake_devtools();
        let mut s = Session::connect(port, &format!("ws://127.0.0.1:{port}/devtools/page/X"), Duration::from_secs(5)).unwrap();
        assert_eq!(s.eval("1+1").unwrap(), json!("got 1+1"));
        assert_eq!(s.eval("日本語").unwrap(), json!("got 日本語"));
        s.close();
    }

    #[test]
    fn the_draft_cleaner_removes_every_composer_draft_key() {
        assert!(CHATGPT_CLEAR_DRAFT.contains("includes('composerDraft')"));
        assert!(CHATGPT_CLEAR_DRAFT.contains("localStorage.removeItem"));
    }

    #[test]
    fn chatgpt_scripts_use_the_same_input_lookup() {
        assert!(chatgpt_input_ready().contains("mobile-composer-prompt") || chatgpt_input_ready().contains("textarea[name=prompt]"));
        assert!(chatgpt_focus_input().contains(CHATGPT_INPUT));
        assert!(chatgpt_input_text().contains(CHATGPT_INPUT));
    }
}
