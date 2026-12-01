//! 検索語の準備と, 1つの名前との一致. あいまい一致(B2)とMigemo(B3)をまとめる.

use crate::fuzzy::{self, Match, MatchTier};
use crate::learn::BOOST_PREFIX_MIN;
use crate::migemo::{self, Dict, Expansion};

/// 1回の入力について一度だけ作る, 検索語の準備.
pub struct Prepared {
    pub text: String,
    pub chars: Vec<char>,
    spaced: Option<Vec<char>>,
    /// 検索語がASCIIだけなら, そのバイト列(速いふるいに使う)
    pub ascii: Option<Vec<u8>>,
    /// ローマ字として読めるときの広げた語(日本語の名前に使う)
    pub migemo: Option<Expansion>,
    translations: Option<Translations>,
}

impl Prepared {
    pub fn new(text: &str, dict: Option<&Dict>) -> Prepared {
        let chars = fuzzy::prepare_query(text);
        let trimmed = text.trim();
        let spaced = trimmed.chars().any(char::is_whitespace)
            .then(|| trimmed.chars().map(fuzzy::lower_char).collect());
        let ascii = if chars.iter().all(|c| c.is_ascii()) { Some(chars.iter().map(|c| *c as u8).collect()) } else { None };
        let e = migemo::expand(text, dict);
        let translations = dict.and_then(|dict| Translations::new(text, dict));
        Prepared { text: text.to_string(), chars, spaced, ascii, migemo: if e.is_empty() { None } else { Some(e) }, translations }
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub(crate) fn matches_prefix(&self, lower: &str) -> bool {
        let matches = |query: &[char]| lower.chars().take(query.len()).eq(query.iter().copied());
        self.spaced.as_deref().is_some_and(matches) || matches(&self.chars)
    }
}

struct Translations {
    words: Vec<Vec<Translation>>,
    ascii: bool,
}

struct Translation {
    text: String,
    tier: MatchTier,
}

impl Translations {
    fn new(query: &str, dict: &Dict) -> Option<Self> {
        let mut tokens = query.split_whitespace().peekable();
        let first = tokens.next()?;
        let multiple = tokens.peek().is_some();
        let mut has_translation = false;
        let mut words = Vec::new();
        for token in std::iter::once(first).chain(tokens) {
            let lower = fuzzy::lower_str(token);
            let mut choices: Vec<_> = if token.is_ascii() {
                dict.japanese(&lower).map(|word| Translation {
                    text: fuzzy::lower_str(word),
                    tier: if migemo::is_katakana(word) { MatchTier::ExpandedKatakana } else { MatchTier::Expanded },
                }).collect()
            } else {
                dict.english(token).map(|word| Translation { text: word.to_string(), tier: MatchTier::Expanded }).collect()
            };
            if multiple {
                let romaji = migemo::expand(token, Some(dict));
                choices.extend(romaji.words().iter().map(|word| Translation {
                    text: fuzzy::lower_str(word),
                    tier: MatchTier::Expanded,
                }));
            }
            has_translation |= !choices.is_empty();
            if multiple {
                choices.push(Translation { text: lower, tier: MatchTier::Direct });
            }
            words.push(choices);
        }
        let ascii = words.iter().all(|choices| choices.iter().any(|word| word.text.is_ascii()));
        has_translation.then_some(Self { words, ascii })
    }

    fn find(&self, name: &str, lower: &str, ascii: bool, base: i32) -> Option<Match> {
        if ascii && !self.ascii {
            return None;
        }
        let (tier, score, start, end) = self.words[0].iter()
            .filter(|word| !ascii || word.text.is_ascii())
            .flat_map(|word| lower.match_indices(word.text.as_str()).filter_map(move |(offset, matched)| {
                let (tier, end) = self.match_rest(lower, offset + matched.len(), word.tier)?;
                let start = lower[..offset].chars().count();
                let end = start + lower[offset..end].chars().count();
                let score = base + fuzzy::contiguous_start_bonus(name, start);
                Some((tier, score, start, end))
            }))
            .max_by_key(|&(tier, score, start, end)| (tier, score, std::cmp::Reverse(start), end))?;
        Some(Match { tier, score, positions: (start as u32..end as u32).collect() })
    }

    // 各語は連続して照合し, 語と語の間だけ名前の区切りを飛ばせる.
    fn match_rest(&self, lower: &str, offset: usize, tier: MatchTier) -> Option<(MatchTier, usize)> {
        if self.words.len() == 1 {
            return Some((tier, offset));
        }
        let mut matches = vec![(tier, offset)];
        for words in &self.words[1..] {
            let mut next = Vec::new();
            for (tier, end) in matches {
                let rest = &lower[end..];
                // 区切りで始まる検索語にも合うよう, 区切りを飛ばす前の位置も調べる.
                let separators = rest.len() - rest.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '_' | '-' | '.')
                }).len();
                for start in rest[..separators].char_indices().map(|(start, _)| start).chain([separators]) {
                    for word in words {
                        if let Some(tail) = rest[start..].strip_prefix(word.text.as_str()) {
                            next.push((tier.min(word.tier), lower.len() - tail.len()));
                        }
                    }
                }
            }
            if next.is_empty() {
                return None;
            }
            next.sort_unstable();
            next.dedup();
            matches = next;
        }
        matches.into_iter().filter(|&(tier, _)| tier != MatchTier::Direct).max()
    }
}

/// 名前`name`(小文字にしたもの`lower`, 名前がASCIIだけか`ascii`)と検索語の一致.
pub fn match_name(p: &Prepared, name: &str, lower: &str, ascii: bool) -> Option<Match> {
    if p.chars.is_empty() {
        return None;
    }
    let direct = match (&p.ascii, ascii) {
        (Some(q), true) if !fuzzy::is_subsequence_ascii(q, lower.as_bytes()) => None,
        (None, true) => None,
        _ => fuzzy::score_with_spaces(&p.chars, p.spaced.as_deref(), name, lower),
    };
    if ascii && p.translations.as_ref().is_none_or(|t| !t.ascii) {
        return direct;
    }
    // 短い入力で長い辞書の語に一致しても, 同じ位置に連続して入力が合う点数より下げる.
    let max_base = fuzzy::contiguous_base(p.chars.len()) - 16;
    let romaji = p.migemo.as_ref().filter(|_| !ascii).and_then(|e| e.find(name)).map(|pos| {
        let base = (110 + 8 * pos.len() as i32).min(max_base);
        let score = base + fuzzy::contiguous_start_bonus(name, pos[0] as usize);
        Match { tier: MatchTier::Expanded, score, positions: pos }
    });
    let translated = p.translations.as_ref().and_then(|t| t.find(name, lower, ascii, max_base));
    let expanded = romaji.into_iter().chain(translated).max_by_key(|m| (m.tier, m.score));
    match (direct, expanded) {
        (Some(d), Some(e)) => {
            // 順位には一致の段を使い, 同じ名前のどの文字を表示するかは高い方の点数で決める.
            let tier = d.tier.max(e.tier);
            Some(Match { tier, ..if d.score >= e.score { d } else { e } })
        }
        (d, e) => d.or(e),
    }
}

/// 同じ入力やその先頭で選んだ項目は, 一致の段を越えて学習の点が効く.
pub(crate) fn match_rank(tier: MatchTier, score: i32, learn: i32) -> MatchRank {
    let learned = tier != MatchTier::Filter && learn >= BOOST_PREFIX_MIN;
    (learned, if learned { MatchTier::Filter } else { tier }, score)
}

pub(crate) type MatchRank = (bool, MatchTier, i32);

/// 上位k件だけを残す入れ物. 点数の高い順に取り出せる.
pub struct TopK<T, S = i32> {
    k: usize,
    items: Vec<(S, T)>,
    min: Option<S>,
}

impl<T> TopK<T> {
    /// これより低い点数は入らない(ふるいの前に比べて, 無駄な計算を省く)
    pub fn threshold(&self) -> i32 {
        self.min.unwrap_or(i32::MIN)
    }
}

impl<T, S: Copy + Ord> TopK<T, S> {
    pub fn new(k: usize) -> Self {
        TopK { k, items: Vec::with_capacity(k + 1), min: None }
    }

    pub fn push(&mut self, score: S, item: T) {
        if self.k == 0 || self.min.is_some_and(|min| score <= min) {
            return;
        }
        self.items.push((score, item));
        if self.items.len() > self.k {
            // 一番低いものを捨てる
            let (i, _) = self.items.iter().enumerate().min_by_key(|(_, (s, _))| *s).unwrap();
            self.items.swap_remove(i);
        }
        if self.items.len() >= self.k {
            self.min = self.items.iter().map(|(s, _)| *s).min();
        }
    }

    pub fn merge(&mut self, other: Self) {
        for (s, t) in other.items {
            self.push(s, t);
        }
    }

    pub fn into_sorted(mut self) -> Vec<(S, T)> {
        self.items.sort_by(|a, b| b.0.cmp(&a.0));
        self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fuzzy::lower_str;

    fn m(q: &str, name: &str) -> Option<Match> {
        let p = Prepared::new(q, None);
        match_name(&p, name, &lower_str(name), name.is_ascii())
    }

    #[test]
    fn ascii_and_japanese() {
        assert!(m("pwpt", "PowerPoint").is_some());
        assert!(m("pwpt", "メモ").is_none());
        assert!(m("pawa-", "パワーポイント").is_some());
        assert!(m("会議", "定例会議.xlsx").is_some());
        // 英字の名前にはMigemoを使わない
        assert!(m("pawa-", "power").is_none());
    }

    #[test]
    fn direct_match_scores_above_expansion_at_the_same_position() {
        let dict = Dict::parse("かいぎ /会議資料作成手順/");
        let p = Prepared::new("kai", Some(&dict));
        for (direct_prefix, expanded_prefix) in [("", ""), ("議事録_", "議事録_"), ("議事録", "foo"), ("abc", "議事録")] {
            let matched = |prefix, suffix| {
                let name = format!("{prefix}{suffix}");
                match_name(&p, &name, &lower_str(&name), name.is_ascii()).unwrap()
            };
            let direct = matched(direct_prefix, "kai.docx");
            let expanded = matched(expanded_prefix, "会議資料作成手順.docx");
            assert_eq!(direct.tier, MatchTier::Direct);
            assert_eq!(expanded.tier, MatchTier::Expanded);
            assert!(direct.score > expanded.score, "{direct_prefix}: {direct:?} {expanded:?}");
        }
    }

    #[test]
    fn direct_and_expanded_matches_use_the_higher_score() {
        let dict = Dict::parse("かいぎ /会議/");
        let p = Prepared::new("kai", Some(&dict));
        for (name, positions) in [("kai_会議.docx", vec![0, 1, 2]), ("会議xxkai.docx", vec![0, 1])] {
            let matched = match_name(&p, name, &lower_str(name), false).unwrap();
            assert_eq!(matched.tier, MatchTier::Direct);
            assert_eq!(matched.positions, positions, "{name}");
        }
    }

    #[test]
    fn english_translations_use_whole_query_words() {
        let dict = Dict::parse(concat!(
            "FloorPlan /フロアプラン;注釈/blueprint/ＦＬＯＯＲ/(concat \"概要\")/\n",
            "test /テスト/試験/\nTEST /検査/\nmeeting /ミーティング/会議/\n",
        ));
        let matched = |query, name: &str| {
            let p = Prepared::new(query, Some(&dict));
            match_name(&p, name, &lower_str(name), name.is_ascii())
        };
        for (query, name, tier, end) in [
            ("  FLOORPLAN  ", "フロアプラン.pdf", MatchTier::ExpandedKatakana, 6),
            ("フロアプラン", "FLOORPLAN_v2.pdf", MatchTier::Expanded, 9),
            ("test", "検査.xlsx", MatchTier::Expanded, 2),
            ("test meeting", "テスト 会議.docx", MatchTier::Expanded, 6),
            ("test 資料", "テスト資料.pdf", MatchTier::ExpandedKatakana, 5),
            ("テスト PLAN", "Test plan.xlsx", MatchTier::Expanded, 9),
        ] {
            let m = matched(query, name).unwrap_or_else(|| panic!("{query} {name}"));
            assert_eq!(m.tier, tier, "{query} {name}");
            assert_eq!(m.positions, (0..end).collect::<Vec<_>>(), "{query} {name}");
        }
        for (query, name) in [
            ("floo", "フロアプラン.pdf"),
            ("floor plan", "フロアプラン.pdf"),
            ("フロア", "floorplan_v2.pdf"),
            ("test meeting", "テスト.docx"),
            ("test 資料", "資料 テスト.pdf"),
            ("floorplan", "blueprint.pdf"),
            ("floorplan", "ＦＬＯＯＲ.pdf"),
            ("floorplan", "(concat \"概要\").pdf"),
        ] {
            assert!(matched(query, name).is_none(), "{query} {name}");
        }
    }

    #[test]
    fn expanded_search_words_allow_name_separators() {
        let dict = Dict::parse("test /テスト/\nかいぎ /会議/\nめも /覚書/");
        for (query, name) in [
            ("テスト plan", "test_plan.xlsx"),
            ("テスト _plan", "test-_plan.xlsx"),
            ("kaigi memo", "会議_memo.docx"),
            ("kaigi memo", "会議-覚書.docx"),
            ("test memo", "テスト.覚書.docx"),
            ("テスト plan", "test　plan.xlsx"),
        ] {
            let p = Prepared::new(query, Some(&dict));
            let m = match_name(&p, name, &lower_str(name), name.is_ascii()).unwrap_or_else(|| panic!("{query} {name}"));
            assert_eq!(m.tier, MatchTier::Expanded, "{query} {name}");
        }
        for (query, name) in [
            ("テスト plan", "te_st_plan.xlsx"),
            ("テスト plan", "plan_test.xlsx"),
            ("テスト plan", "test_weekly_plan.xlsx"),
            ("kaigi memo", "会_議_memo.docx"),
        ] {
            let p = Prepared::new(query, Some(&dict));
            assert!(match_name(&p, name, &lower_str(name), name.is_ascii()).is_none(), "{query} {name}");
        }
    }

    #[test]
    fn topk_keeps_best() {
        let mut t = TopK::new(3);
        for (s, n) in [(5, "a"), (9, "b"), (1, "c"), (7, "d"), (3, "e")] {
            t.push(s, n);
        }
        let v: Vec<&str> = t.into_sorted().into_iter().map(|(_, n)| n).collect();
        assert_eq!(v, vec!["b", "d", "a"]);
    }
}
