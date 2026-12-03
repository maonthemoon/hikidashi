//! 長い質問を書く窓(K22)の書きかけと, 送った文の履歴. `%APPDATA%\Hikidashi\compose.json`に置く.

use crate::{chatgpt::question_url, config::ChatGpt};
use serde::{Deserialize, Serialize};

/// 送った文を覚える数
pub const SENT_MAX: usize = 20;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Drafts {
    /// 書きかけ(閉じても残す. Q5のA)
    pub draft: String,
    /// 送った文(新しい順)
    pub sent: Vec<String>,
}

impl Drafts {
    pub fn from_json(s: &str) -> Drafts {
        serde_json::from_str(s).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// 検索に戻るとき, 書いた文を保存用の改行で残す
    pub fn keep(&mut self, text: &str) {
        self.draft = if text.trim().is_empty() { String::new() } else { text.replace('\r', "\n") };
    }

    pub fn has_draft(&self) -> bool {
        !self.draft.trim().is_empty()
    }

    /// 送った文を履歴の先頭に足す(同じ文は1つにする)
    pub fn push_sent(&mut self, s: &str) {
        let s = s.trim();
        if s.is_empty() {
            return;
        }
        self.sent.retain(|x| x != s);
        self.sent.insert(0, s.to_string());
        self.sent.truncate(SENT_MAX);
    }

    /// 新しく書き始める前に, 今の文を履歴に移す. 書く窓が閉じていれば保存済みの文を使う
    pub fn archive_draft(&mut self, current: Option<&str>) -> bool {
        let saved = std::mem::take(&mut self.draft);
        let draft = current.unwrap_or(&saved);
        self.push_sent(draft);
        !saved.is_empty() || !draft.trim().is_empty()
    }
}

/// ランチャーの入力先. 書く窓を閉じたら検索に戻る
#[derive(Debug, Default, PartialEq, Eq)]
pub enum Editor {
    #[default]
    Search,
    Writing,
}

impl Editor {
    /// 書く窓を開き, カーソルを指定の位置か文末に置く
    pub fn open(&mut self, text: &str, caret: Option<usize>) -> (usize, usize) {
        *self = Self::Writing;
        let at = caret.unwrap_or_else(|| normalize(text).encode_utf16().count());
        (at, at)
    }

    pub fn close(&mut self) {
        *self = Self::Search;
    }
}

/// 改行を`\r`にそろえる(RichEditの段落の区切り)
pub fn normalize(s: &str) -> String {
    s.replace("\r\n", "\r").replace('\n', "\r")
}

/// RichEditの文から, ChatGPTに渡す質問を作る
pub fn question_text(text: &str) -> String {
    text.trim().replace('\r', "\n")
}

/// 書く窓の下の帯に出す文字数と, URLに収まらないときの案内
pub fn status_text(text: &str, chatgpt: &ChatGpt, preloads: bool) -> String {
    let n = text.chars().filter(|&c| c != '\r').count();
    let mut status = format!("{n} chars");
    if chatgpt.mode == "url" && !preloads {
        let q = question_text(text);
        if !q.is_empty() && question_url(&chatgpt.url, &q).is_none() {
            status.push_str(" · Too long for a link. Enter copies it and opens ChatGPT");
        }
    }
    status
}

/// `Ctrl+↑`/`Ctrl+↓`で送った文を呼び出す. 呼び出す前の書きかけは覚えておき, 戻ったら出す
#[derive(Debug, Clone, Default)]
pub struct Browse {
    pos: Option<usize>,
    saved: String,
}

impl Browse {
    pub fn is_browsing(&self) -> bool {
        self.pos.is_some()
    }

    pub fn reset(&mut self) {
        self.pos = None;
        self.saved.clear();
    }

    /// 1つ古いもの. なければNone
    pub fn older(&mut self, sent: &[String], current: &str) -> Option<String> {
        let next = match self.pos {
            None => 0,
            Some(p) => p + 1,
        };
        let s = sent.get(next)?.clone();
        if self.pos.is_none() {
            self.saved = current.to_string();
        }
        self.pos = Some(next);
        Some(s)
    }

    /// 1つ新しいもの. 一番新しいものの先は書きかけに戻る
    pub fn newer(&mut self, sent: &[String]) -> Option<String> {
        match self.pos {
            None => None,
            Some(0) => {
                self.pos = None;
                Some(std::mem::take(&mut self.saved))
            }
            Some(p) => {
                self.pos = Some(p - 1);
                sent.get(p - 1).cloned()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_to_search_with_draft_kept() {
        for (text, saved) in [("前の文\r続き", "前の文\n続き"), ("前の文", "前の文")] {
            let mut editor = Editor::default();
            let mut drafts = Drafts::default();
            editor.open(text, None);
            drafts.keep(text);
            editor.close();

            assert_eq!(editor, Editor::Search);
            assert!(drafts.has_draft());
            assert_eq!(drafts.draft, saved);
            assert!(drafts.sent.is_empty());
        }
    }

    #[test]
    fn opens_draft_with_caret_at_end_and_no_selection() {
        let mut editor = Editor::default();
        for (text, end) in [("前の文", 3), ("前の文\r\n😀", 6), ("", 0)] {
            assert_eq!(editor.open(text, None), (end, end));
            assert_eq!(editor, Editor::Writing);
        }
        assert_eq!(editor.open("前の文", Some(1)), (1, 1));
    }

    #[test]
    fn whitespace_is_not_a_draft() {
        let mut drafts = Drafts::default();
        drafts.keep(" \r");
        assert!(!drafts.has_draft());
        assert!(drafts.draft.is_empty());
    }

    #[test]
    fn status_text_warns_only_when_the_question_url_is_too_long() {
        let mut chatgpt = ChatGpt::default();
        assert_eq!(status_text("猫\r犬", &chatgpt, false), "2 chars");

        chatgpt.url = format!("https://chatgpt.com/{}?q={{q}}", "a".repeat(12_000 - "https://chatgpt.com/?q=".len() - 21));
        assert_eq!(status_text("猫\r犬\r", &chatgpt, false), "2 chars");
        assert_eq!(
            status_text("猫\r犬a", &chatgpt, false),
            "3 chars · Too long for a link. Enter copies it and opens ChatGPT"
        );
        assert_eq!(status_text("猫\r犬a", &chatgpt, true), "3 chars");

        chatgpt.mode = "clipboard".into();
        assert_eq!(status_text("猫\r犬a", &chatgpt, false), "3 chars");
    }

    #[test]
    fn archiving_before_new_query_uses_live_draft() {
        let mut drafts = Drafts { draft: "保存した文".into(), ..Default::default() };
        assert!(drafts.archive_draft(Some("書きかけの文\n続き")));
        assert!(drafts.draft.is_empty());
        assert_eq!(Browse::default().older(&drafts.sent, "").as_deref(), Some("書きかけの文\n続き"));
        assert_eq!(drafts.sent.len(), 1);

        drafts.draft = "消した文".into();
        assert!(drafts.archive_draft(Some("")));
        assert!(drafts.draft.is_empty());
        assert_eq!(drafts.sent.len(), 1);

        drafts.draft = "閉じた窓の文".into();
        assert!(drafts.archive_draft(None));
        assert_eq!(drafts.sent[0], "閉じた窓の文");
    }

    #[test]
    fn json_roundtrip_and_push() {
        let mut d = Drafts::default();
        d.draft = "# 書きかけ\n- a".into();
        d.push_sent("一つ目");
        d.push_sent("二つ目");
        d.push_sent("一つ目");
        assert_eq!(d.sent, vec!["一つ目", "二つ目"]);
        let back = Drafts::from_json(&d.to_json());
        assert_eq!(back, d);
        assert_eq!(Drafts::from_json("壊れた"), Drafts::default());
        for i in 0..30 {
            d.push_sent(&i.to_string());
        }
        assert_eq!(d.sent.len(), SENT_MAX);
        assert_eq!(d.sent[0], "29");
    }

    #[test]
    fn browse() {
        let sent = vec!["新".to_string(), "古".to_string()];
        let mut b = Browse::default();
        assert_eq!(b.newer(&sent), None);
        assert_eq!(b.older(&sent, "書きかけ").as_deref(), Some("新"));
        assert_eq!(b.older(&sent, "新").as_deref(), Some("古"));
        assert_eq!(b.older(&sent, "古"), None);
        assert_eq!(b.newer(&sent).as_deref(), Some("新"));
        assert_eq!(b.newer(&sent).as_deref(), Some("書きかけ"));
        assert!(!b.is_browsing());
    }
}
