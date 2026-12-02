//! ChatGPTを質問入りで開くURL(K105).

use crate::router::url_encode;

const URL_Q_MAX: usize = 12_000;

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
