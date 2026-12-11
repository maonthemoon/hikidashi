//! ChatGPTの入力欄に入った文の判定.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_question_comparison_ignores_line_endings_and_invisible_padding() {
        let question = " 猫  \r\n  犬\r\n鳥\t ";
        assert!(input_matches_question("猫\n  犬\n鳥", question));
        assert!(input_matches_question("\u{feff}猫\u{200b} \r  犬\t\n鳥\u{2060}", question));
        assert!(!input_matches_question("猫\n  犬\n魚", question));
        assert!(!input_matches_question("猫\n犬\n鳥", question));
        assert!(!input_matches_question("", " \u{200b} "));
    }
}
