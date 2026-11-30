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
}

impl Prepared {
    pub fn new(text: &str, dict: Option<&Dict>) -> Prepared {
        let chars = fuzzy::prepare_query(text);
        let trimmed = text.trim();
        let spaced = trimmed.chars().any(char::is_whitespace)
            .then(|| trimmed.chars().map(fuzzy::lower_char).collect());
        let ascii = if chars.iter().all(|c| c.is_ascii()) { Some(chars.iter().map(|c| *c as u8).collect()) } else { None };
        let e = migemo::expand(text, dict);
        Prepared { text: text.to_string(), chars, spaced, ascii, migemo: if e.is_empty() { None } else { Some(e) } }
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub(crate) fn matches_prefix(&self, lower: &str) -> bool {
        let matches = |query: &[char]| lower.chars().take(query.len()).eq(query.iter().copied());
        self.spaced.as_deref().is_some_and(matches) || matches(&self.chars)
    }
}

/// 名前`name`(小文字にしたもの`lower`, 名前がASCIIだけか`ascii`)と検索語の一致.
pub fn match_name(p: &Prepared, name: &str, lower: &str, ascii: bool) -> Option<Match> {
    if p.chars.is_empty() {
        return None;
    }
    if let (Some(q), true) = (&p.ascii, ascii) {
        if !fuzzy::is_subsequence_ascii(q, lower.as_bytes()) {
            return None;
        }
        return fuzzy::score_with_spaces(&p.chars, p.spaced.as_deref(), name, lower);
    }
    let direct = if p.ascii.is_some() || !ascii {
        fuzzy::score_with_spaces(&p.chars, p.spaced.as_deref(), name, lower)
    } else {
        None
    };
    if !ascii {
        if let Some(e) = &p.migemo {
            if let Some(pos) = e.find(name) {
                // 短い入力で長い辞書の語に一致しても, 同じ位置に連続して入力が合う点数より下げる.
                let base = (110 + 8 * pos.len() as i32).min(fuzzy::contiguous_base(p.chars.len()) - 16);
                let score = base + fuzzy::contiguous_start_bonus(name, pos[0] as usize);
                let tier = direct.as_ref().map_or(MatchTier::Expanded, |d| d.tier.max(MatchTier::Expanded));
                // 順位には一致の段を使い, 同じ名前のどの文字を表示するかは高い方の点数で決める.
                let mut best = match direct {
                    Some(d) if d.score >= score => d,
                    _ => Match { score, positions: pos, tier },
                };
                best.tier = tier;
                return Some(best);
            }
        }
    }
    direct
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
    fn topk_keeps_best() {
        let mut t = TopK::new(3);
        for (s, n) in [(5, "a"), (9, "b"), (1, "c"), (7, "d"), (3, "e")] {
            t.push(s, n);
        }
        let v: Vec<&str> = t.into_sorted().into_iter().map(|(_, n)| n).collect();
        assert_eq!(v, vec!["b", "d", "a"]);
    }
}
