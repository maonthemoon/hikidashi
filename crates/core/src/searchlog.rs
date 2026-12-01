//! 検索の診断ログに書く行を作る.

use crate::router::{Mode, Row};
use std::fmt::{self, Write};

const TOP_LIMIT: usize = 10;

pub enum Files {
    NotSearched,
    Waiting,
    Arrived(f64),
}

impl fmt::Display for Files {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSearched => f.write_str("not searched"),
            Self::Waiting => f.write_str("waiting"),
            Self::Arrived(ms) => write!(f, "arrived {ms:.1} ms"),
        }
    }
}

pub fn results(input: &str, mode: Mode, files: Files, rows: &[Row]) -> String {
    let mode = if mode == Mode::All { "all" } else { mode.label() };
    let top = rows.first().map_or("", |row| row.name.as_str());
    format!("search: {input:?} mode {mode} rows {} files {files} top {top:?}", rows.len())
}

#[derive(Default)]
pub struct State {
    pub dict_loaded: bool,
    pub user: usize,
    pub boxdrive: usize,
    pub wsl: usize,
    pub commands: usize,
    pub file_aliases: usize,
    pub app_aliases: usize,
    pub learn_queries: usize,
}

pub enum Event<'a> {
    Enter { index: usize, row: &'a Row },
    Left,
}

pub fn event(input: &str, event: Event<'_>, state: State, rows: &[Row]) -> Option<String> {
    let mut log = match event {
        Event::Enter { index, row } => format!("search: enter {input:?} picked #{} {} {:?}", index + 1, row.tag, row.name),
        Event::Left if input.is_empty() => return None,
        Event::Left => format!("search: left {input:?}"),
    };
    let dict = if state.dict_loaded { "loaded" } else { "not loaded" };
    write!(log, "\nsearch state: dict {dict}, index user {} box {} wsl {}, commands {} (file/folder aliases {}), app aliases {}, learn queries {}",
        state.user, state.boxdrive, state.wsl, state.commands, state.file_aliases, state.app_aliases, state.learn_queries).unwrap();
    for row in ranked_rows(rows) {
        write!(log, "\n{row}").unwrap();
    }
    Some(log)
}

/// 操作メニューを開いた時点の上位行を保存する.
pub fn snapshot_top(rows: &[Row]) -> Vec<Row> {
    rows[..rows.len().min(TOP_LIMIT)].to_vec()
}

pub(crate) fn ranked_rows(rows: &[Row]) -> impl Iterator<Item = String> + '_ {
    rows.iter().take(TOP_LIMIT).enumerate().map(|(index, row)| {
        // パスの表記はそのままにし, 改行があっても1件を1行に収める.
        let sub = row.sub.replace(['\r', '\n'], " ");
        format!("#{} {} {:?} {sub}  score {} ({})", index + 1, row.tag, row.name, row.score, row.parts)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Kind;
    use crate::router::{Action, Icon, ScoreParts};

    fn row() -> Row {
        Row {
            name: "My \"notes\"".into(),
            sub: r"C:\work".into(),
            sub_bold: vec![],
            sub_full_path: None,
            tag: "folder",
            positions: vec![],
            action: Action::Path(r"C:\work\notes".into()),
            learn_key: None,
            warn: false,
            icon: Icon::Kind(Kind::Folder),
            score: 10_113,
            parts: ScoreParts { matched: 67, kind: 18, exact: 12, learn: 10_016 },
        }
    }

    #[test]
    fn results_show_search_progress_and_keep_full_input() {
        let rows = [row()];
        assert_eq!(results("", Mode::All, Files::NotSearched, &[]), r#"search: "" mode all rows 0 files not searched top """#);
        assert_eq!(results("  \"note\" ", Mode::All, Files::Waiting, &rows), r#"search: "  \"note\" " mode all rows 1 files waiting top "My \"notes\"""#);
        assert_eq!(results("notes", Mode::Box, Files::Arrived(12.5), &rows), r#"search: "notes" mode box rows 1 files arrived 12.5 ms top "My \"notes\"""#);
    }

    #[test]
    fn enter_shows_the_pick_state_and_top_ten_scores() {
        let rows = vec![row(); 12];
        let state = State { dict_loaded: true, user: 5000, boxdrive: 90_000, wsl: 7, commands: 6, file_aliases: 3, app_aliases: 2, learn_queries: 1 };
        let log = event("note\ns", Event::Enter { index: 11, row: &rows[11] }, state, &rows).unwrap();
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines[0], r#"search: enter "note\ns" picked #12 folder "My \"notes\"""#);
        assert_eq!(lines[1], "search state: dict loaded, index user 5000 box 90000 wsl 7, commands 6 (file/folder aliases 3), app aliases 2, learn queries 1");
        assert_eq!(lines[2], r#"#1 folder "My \"notes\"" C:\work  score 10113 (match 67, kind 18, exact 12, learn 10016)"#);
        assert_eq!(lines.len(), 12);
        assert!(lines[11].starts_with("#10 "));
    }

    #[test]
    fn menu_pick_keeps_its_ranking_after_results_arrive() {
        let mut rows = vec![row(); 12];
        for (index, row) in rows.iter_mut().enumerate() {
            row.name = format!("Folder {index}");
        }
        let picked = rows[0].clone();
        let top = snapshot_top(&rows);
        rows.rotate_left(1);

        let log = event("folder", Event::Enter { index: 0, row: &picked }, State::default(), &top).unwrap();
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(top.len(), 10);
        assert_eq!(lines[0], r#"search: enter "folder" picked #1 folder "Folder 0""#);
        assert!(lines[2].starts_with(r#"#1 folder "Folder 0" "#));
        assert!(lines[11].starts_with(r#"#10 folder "Folder 9" "#));
        assert_eq!(rows[0].name, "Folder 1");
    }

    #[test]
    fn left_skips_empty_input_and_lists_results_for_other_input() {
        let rows = [row()];
        assert_eq!(event("", Event::Left, State::default(), &rows), None);
        let log = event("notes", Event::Left, State::default(), &rows).unwrap();
        let mut lines = log.lines();
        assert_eq!(lines.next(), Some(r#"search: left "notes""#));
        assert_eq!(lines.next(), Some("search state: dict not loaded, index user 0 box 0 wsl 0, commands 0 (file/folder aliases 0), app aliases 0, learn queries 0"));
        assert!(lines.next().unwrap().starts_with("#1 "));
    }
}
