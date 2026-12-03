//! ChatGPTを開くURLと, 先読み・貼り付けの判定.

use crate::router::{url_encode, Action};

const URL_Q_MAX: usize = 12_000;

/// 検索の入力が2文字以上で, ChatGPTの行が先頭なら先読みする.
pub fn preload_for_search(input: &str, first: Option<&Action>) -> bool {
    matches!(first, Some(Action::ChatGpt(_))) && input.chars().nth(1).is_some()
}

pub fn can_preload(mode: &str, browser: Option<&str>, exe_found: bool) -> bool {
    mode == "url" && matches!(browser, Some("chrome" | "edge")) && exe_found
}

pub fn is_preload_window(class: &str, width: i32, height: i32) -> bool {
    class == "Chrome_WidgetWin_1" && width > 500 && height > 400
}

/// 貼り付けた文と, 入力欄から読み取った文を同じ形にする
pub fn normalize_input(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text: String = text
        .chars()
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}'))
        .collect();
    text.trim().split('\n').map(str::trim_end).collect::<Vec<_>>().join("\n")
}

pub fn input_matches_question(input: &str, question: &str) -> bool {
    let question = normalize_input(question);
    !question.is_empty() && normalize_input(input) == question
}

/// 質問を入れたURL全体が上限に収まれば返す
pub fn question_url(template: &str, text: &str) -> Option<String> {
    if text.len() > URL_Q_MAX && template.contains("{q}") {
        return None;
    }
    let url = template.replace("{q}", &url_encode(text));
    (url.len() <= URL_Q_MAX).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_preload_requires_two_characters_and_chatgpt_first() {
        let chat = Action::ChatGpt("猫犬".into());
        let file = Action::Path("notes.txt".into());
        assert!(preload_for_search("猫犬", Some(&chat)));
        assert!(!preload_for_search("猫", Some(&chat)));
        assert!(!preload_for_search("", Some(&chat)));
        assert!(!preload_for_search("猫犬", Some(&file)));
        assert!(!preload_for_search("猫犬", None));
    }

    #[test]
    fn pasted_question_comparison_ignores_line_endings_and_invisible_padding() {
        let question = " 猫  \r\n  犬\r\n鳥\t ";
        assert!(input_matches_question("猫\n  犬\n鳥", question));
        assert!(input_matches_question("\u{feff}猫\u{200b} \r  犬\t\n鳥\u{2060}", question));
        assert!(!input_matches_question("猫\n  犬\n魚", question));
        assert!(!input_matches_question("猫\n犬\n鳥", question));
        assert!(!input_matches_question("", " \u{200b} "));
    }

    #[test]
    fn preloaded_window_has_the_browser_class_and_exceeds_both_dimensions() {
        assert!(is_preload_window("Chrome_WidgetWin_1", 501, 401));
        assert!(!is_preload_window("Chrome_WidgetWin_1", 500, 700));
        assert!(!is_preload_window("Chrome_WidgetWin_1", 700, 400));
        assert!(!is_preload_window("Other", 501, 401));
    }

    #[test]
    fn preloading_requires_url_mode_and_an_installed_chromium_browser() {
        assert!(can_preload("url", Some("chrome"), true));
        assert!(can_preload("url", Some("edge"), true));
        assert!(!can_preload("clipboard", Some("chrome"), true));
        assert!(!can_preload("url", Some("firefox"), true));
        assert!(!can_preload("url", None, false));
        assert!(!can_preload("url", Some("edge"), false));
    }

    #[test]
    fn question_url_encodes_the_question_in_the_configured_url() {
        assert_eq!(
            question_url("https://chatgpt.com/g/example?model=x&q={q}", "猫 &\n?").as_deref(),
            Some("https://chatgpt.com/g/example?model=x&q=%E7%8C%AB%20%26%0A%3F")
        );
    }

    #[test]
    fn question_url_checks_the_full_encoded_length() {
        let prefix = "https://chatgpt.com/?model=x&q=";
        let template = format!("{prefix}{{q}}");
        let mut text = "a".repeat(12_000 - prefix.len() - 9);
        text.push('猫');
        let url = question_url(&template, &text).unwrap();
        assert_eq!(url.len(), 12_000);

        text.push('b');
        assert!(question_url(&template, &text).is_none());
    }
}
