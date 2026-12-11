//! ?の一覧と, 名前・説明・種類・別名での絞り込み(K69).

use crate::catalog::{Catalog, Kind};
use crate::config::{Config, Prefix};
use crate::router::{self, Action, Icon, Mode, Row, Source, Sym};

const COMMAND_ICON: Icon = Icon::Kind(Kind::Command);

/// 右端をキーワードのタグにする行の種類(K74)
const KEYWORD_TAGS: [&str; 5] = ["keyword", "command", "extension", "script", "alias"];

/// キーワードの行なら, 右端のタグに出すキーワード(`cal`など)と, 後ろに空白を打つか(画面の側で印にする. K74).
/// `{q}`のないエイリアスは空白を打たずに使うので, 印を付けない(K85)
pub fn keyword_chip(row: &Row) -> Option<(&str, bool)> {
    if !KEYWORD_TAGS.contains(&row.tag) {
        return None;
    }
    match &row.action {
        Action::Fill(k) => Some(k.trim_end()).filter(|k| !k.is_empty()).map(|kw| (kw, k.ends_with(' '))),
        Action::Alias { keyword, space, .. } => Some((keyword.as_str(), *space)),
        _ => None,
    }
}

pub struct Entry {
    pub row: Row,
    pub alias: String,
}

impl Entry {
    fn new(name: &str, sub: &str, tag: &'static str, icon: Icon, action: Action, alias: &str) -> Self {
        Self {
            row: Row {
                name: name.to_string(),
                sub: sub.to_string(),
                sub_bold: vec![],
                sub_full_path: None,
                tag,
                positions: vec![],
                action,
                learn_key: None,
                warn: false,
                icon,
                score: 0,
                parts: Default::default(),
            },
            alias: alias.to_string(),
        }
    }

    fn matches(&self, words: &[String]) -> bool {
        if words.is_empty() {
            return true;
        }
        let fields = [
            self.row.name.to_lowercase(),
            self.row.sub.to_lowercase(),
            self.row.tag.to_lowercase(),
            self.alias.to_lowercase(),
        ];
        words.iter().all(|word| fields.iter().any(|field| field.contains(word)))
    }
}

/// ?の一覧なら, ?のあとに打った絞り込みの語を返す.
pub fn filter_words(mode: Mode, text: &str) -> Option<&str> {
    if mode != Mode::All {
        return None;
    }
    match text.trim() {
        "?" => Some(""),
        text => text.strip_prefix("? ").map(str::trim),
    }
}

/// 下の案内に使う, 検索窓のキー.
pub struct SearchKeys<'a> {
    pub help: &'a str,
    pub history: &'a str,
    pub enter: &'a str,
    pub actions: &'a str,
    pub complete: &'a str,
    pub save: &'a str,
}

/// キーと説明を表示順に返す. 割り当てのない項目は出さない.
pub fn shortcut_hints<'a>(
    mode: Mode, text: &str, has_results: bool, selected: Option<&Action>, keys: &SearchKeys<'a>,
) -> Vec<(&'a str, &'static str)> {
    let enter = match selected {
        Some(Action::ChatGpt(_)) => "Ask ChatGPT",
        Some(Action::Copy(_)) => "Copy",
        _ => "Open",
    };
    let hints: &[(_, _)] = match mode {
        Mode::All if text.is_empty() => &[(keys.help, "Help"), (keys.history, "History")],
        Mode::All if filter_words(mode, text).is_some() => &[],
        Mode::All | Mode::App | Mode::File | Mode::Bookmark | Mode::Wsl | Mode::Box if has_results => {
            &[(keys.enter, enter), (keys.actions, "Actions"), (keys.complete, "Complete")]
        }
        Mode::Calc => &[(keys.enter, "Copy"), (keys.save, "Save")],
        Mode::Kill => &[(keys.enter, "End")],
        _ => &[],
    };
    hints.iter().copied().filter(|(key, _)| !key.trim().is_empty()).collect()
}

/// キーワードを入れる行. 2行目は説明, キーワードは右端のタグに出す(K74). キーワードでも絞れるよう別名に入れる
pub fn help_row(keyword: &str, name: &str, desc: &str, tag: &'static str) -> Entry {
    let icon = match tag {
        "extension" => Icon::Symbol(Sym::Extension),
        _ => COMMAND_ICON,
    };
    Entry::new(name, desc, tag, icon, Action::Fill(format!("{keyword} ")), keyword)
}

/// `[prefix]`の設定名と, キーワードの行・モードボタンで使う名前とアイコン
pub struct Keyword {
    pub key: &'static str,
    pub mode: Mode,
    pub prefix: fn(&Prefix) -> &str,
    pub name: &'static str,
    desc: &'static str,
    alias: &'static str,
    pub icon: Icon,
}

impl Keyword {
    const fn new(
        key: &'static str, mode: Mode, prefix: fn(&Prefix) -> &str, name: &'static str,
        desc: &'static str, alias: &'static str, icon: Icon,
    ) -> Self {
        Self { key, mode, prefix, name, desc, alias, icon }
    }
}

pub(crate) static KEYWORDS: [Keyword; 12] = [
    Keyword::new("app", Mode::App, |p| &p.app, "Apps", "Search only apps", "アプリ", Icon::Symbol(Sym::Apps)),
    Keyword::new("file", Mode::File, |p| &p.file, "Files and folders", "Search only files and folders", "ファイル フォルダー", Icon::Symbol(Sym::Files)),
    Keyword::new("bookmark", Mode::Bookmark, |p| &p.bookmark, "Bookmarks", "Search Chrome and Edge bookmarks", "ブックマーク", Icon::Symbol(Sym::Bookmark)),
    Keyword::new("kill", Mode::Kill, |p| &p.kill, "End a process", "Choose a running app to end", "プロセス 終了 kill", Icon::Symbol(Sym::Kill)),
    Keyword::new("wsl", Mode::Wsl, |p| &p.wsl, "WSL", "Search files in your WSL home", "wsl", Icon::Symbol(Sym::Wsl)),
    Keyword::new("box", Mode::Box, |p| &p.boxdrive, "Box", "Search files in Box Drive", "box", Icon::Symbol(Sym::Box)),
    Keyword::new("google", Mode::Google, |p| &p.google, "Google", "Search on Google", "検索", Icon::Symbol(Sym::Globe)),
    Keyword::new("chatgpt", Mode::ChatGpt, |p| &p.chatgpt, "ChatGPT", "Write a long question to ChatGPT", "質問 chatgpt", Icon::Symbol(Sym::Chat)),
    Keyword::new("clipboard", Mode::Clipboard, |p| &p.clipboard, "Clipboard history", "Text and files you copied", "クリップボード 履歴", Icon::Symbol(Sym::Clipboard)),
    Keyword::new("calc", Mode::Calc, |p| &p.calc, "Calculator", "Numbers, formulas, RF", "計算 電卓 rf", Icon::Calc),
    Keyword::new("snapshot", Mode::Snapshot, |p| &p.snapshot, "Saved calculations", "Calculation results saved with Ctrl+S", "保存", Icon::Symbol(Sym::Save)),
    Keyword::new("calendar", Mode::Calendar, |p| &p.calendar, "Calendar", "Outlook appointments", "予定 カレンダー outlook", Icon::Calendar),
];

fn keyword_entries(cfg: &Config) -> Vec<Entry> {
    KEYWORDS.iter()
        .filter_map(|mode| {
            let keyword = (mode.prefix)(&cfg.prefix);
            if keyword.is_empty() {
                return None;
            }
            let mut entry = help_row(keyword, mode.name, mode.desc, "keyword");
            entry.alias = format!("{keyword} {}", mode.alias);
            entry.row.icon = mode.icon.clone();
            Some(entry)
        })
        .collect()
}

fn calc_entries(prefix: &str) -> impl Iterator<Item = Entry> + '_ {
    let examples = [
        ("0x1F", "Hex, binary and decimal", "進数 16進 2進"),
        ("10dBm", "dBm to watts and volts", "電力 rf"),
        ("3dB", "dB to power and voltage ratios", "rf"),
        ("x2", "Ratio to dB", "倍 rf"),
        ("vswr 1.5", "VSWR to return loss, |Γ| and mismatch loss", "反射 定在波比 リターンロス rf"),
        ("vswr 10 il 2dB", "VSWR seen through a 2 dB loss", "反射 損失 rf"),
        ("gamma 0.2+j0.4", "Γ to impedance and VSWR", "反射係数 rf"),
        ("50+j50@2G", "Impedance to Γ and equivalent circuits", "インピーダンス rf"),
        ("100||7.958nH@2G", "Parallel parts at a frequency", "並列 インピーダンス rf"),
        ("10nH@2.4G", "Reactance at a frequency", "リアクタンス rf"),
        ("10nH 1pF", "Resonant frequency", "共振 rf"),
        ("(1+2)*3/4", "Arithmetic", "四則演算 電卓"),
        ("mipi 6 w 1C 38", "MIPI RFFE bit sequence (extension)", "rffe rf"),
    ];
    examples.into_iter().map(move |(name, sub, alias)| {
        Entry::new(name, sub, "calc", Icon::Calc, Action::Fill(format!("{prefix} {name}")), &format!("計算 {alias}"))
    })
}

fn syntax_entries() -> impl Iterator<Item = Entry> {
    let kinds = [
        ("excel", "Excel and CSV files"),
        ("word", "Word files"),
        ("ppt", "PowerPoint files"),
        ("pdf", "PDF files"),
        ("image", "Images"),
        ("video", "Videos"),
        ("audio", "Audio files"),
        ("zip", "Archives"),
        ("text", "Text files"),
        ("code", "Source code"),
        ("folder", "Folders only"),
        ("word,pdf", "Word or PDF files"),
    ];
    let examples = [
        ("*.pdf", "Names that match a pattern (* is any text)", "*.pdf ", "ワイルドカード"),
        ("ext:pdf", "Files with this extension", "ext:pdf ", "拡張子"),
        ("in:資料", "Files whose folder path contains the word", "in:", "フォルダー 場所"),
        ("modified:7d", "Changed within 7 days (h, d, w)", "modified:7d ", "更新 日付"),
        ("report & 2026", "Both words (AND)", "report & 2026", "かつ and"),
        ("*.pdf | *.xlsx", "Either one (OR)", "*.pdf | *.xlsx", "または or"),
        ("report & !draft", "Leave out a word (NOT)", "report & !draft", "除く not"),
        ("(*.pdf | *.docx) & in:2026", "Group conditions with parentheses", "(*.pdf | *.docx) & in:2026", "括弧"),
        ("%APPDATA%", "Folders such as %APPDATA% and %TEMP%", "%APPDATA%\\", "環境変数 フォルダー"),
        (":stats", "File counts, memory and search times", ":stats", "統計 計測"),
    ];
    let kind_entries = kinds.into_iter().map(|(kind, sub)| {
        let name = format!("kind:{kind}");
        Entry::new(&name, sub, "syntax", Icon::Symbol(Sym::Search), Action::Fill(format!("{name} ")), "検索 書き方 種類")
    });
    kind_entries.chain(examples.into_iter().map(|(name, sub, fill, alias)| {
        Entry::new(name, sub, "syntax", Icon::Symbol(Sym::Search), Action::Fill(fill.to_string()), &format!("検索 書き方 {alias}"))
    }))
}

fn key_entries(cfg: &Config) -> impl Iterator<Item = Entry> + '_ {
    let keys: [(&str, &str, &str, &str); 13] = [
        (&cfg.hotkeys.selection, "Search the text selected in any app", "selection", "選択 選んだ文字"),
        (&cfg.keys.write, "Write a long question to ChatGPT", "longq", "長い質問 改行 chatgpt"),
        (&cfg.keys.chatgpt, "Ask ChatGPT even if something matches", "keys", "質問 chatgpt"),
        (&cfg.keys.google, "Search the words on Google", "web", "検索 google"),
        (&cfg.keys.admin, "Run as administrator", "keys", "管理者"),
        (&cfg.keys.terminal, "Open the folder in a terminal", "keys", "ターミナル"),
        ("Tab", "Complete the selected row", "keys", "補完"),
        ("→", "Actions for the selected row", "tab", "メニュー 操作 右"),
        ("Ctrl+S", "Save the calculation result (see snap)", "snap", "保存"),
        ("↑", "With an empty box, bring back what you typed", "keys", "履歴 前 上"),
        ("Backspace", "After \\ in a path, go up to the parent folder", "paste", "親 フォルダー 戻る"),
        ("Alt+S", "Open the Hikidashi settings", "keys", "設定 settings"),
        ("Alt+M", "Open this manual", "keys", "マニュアル manual"),
    ];
    keys.into_iter().filter_map(|(name, sub, id, alias)| {
        let name = name.trim();
        (!name.is_empty()).then(|| Entry::new(name, sub, "key", Icon::Symbol(Sym::Keyboard), Action::Manual(id.to_string()), alias))
    })
}

/// `?`の一覧の材料. `apps`と`commands`は`? alias`(K91)で, エイリアスの行から開くものを引くのに使う
pub struct HelpSources<'a> {
    pub system: &'a Catalog,
    pub apps: &'a Catalog,
    pub commands: &'a Catalog,
}

/// `alias`より後ろの語. `alias`, `aliases`, `エイリアス`, `eiriasu`で始まらなければNone(K91. `? alias`とふつうの`alias`)
pub fn alias_words(words: &str) -> Option<&str> {
    let words = words.trim();
    let mut it = words.splitn(2, char::is_whitespace);
    let first = it.next()?;
    ["alias", "aliases", "エイリアス", "eiriasu"].iter().any(|w| first.eq_ignore_ascii_case(w)).then(|| it.next().unwrap_or("").trim())
}

/// 自分で登録したエイリアスの行を`words`で絞ったもの(K91). なければ空
pub fn alias_rows(cfg: &Config, src: &HelpSources, words: &str) -> Vec<Row> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    alias_entries(cfg, src).into_iter().filter(|entry| entry.matches(&words)).map(|entry| entry.row).collect()
}

/// 自作コマンドの行のアイコン(種類ごと)
fn command_icon(c: &crate::config::Command) -> Icon {
    match c.target().map(|(k, _)| k).unwrap_or(crate::config::CommandKind::Run) {
        crate::config::CommandKind::Url => Icon::Symbol(Sym::Globe),
        crate::config::CommandKind::Run => COMMAND_ICON,
        crate::config::CommandKind::File => Icon::Kind(Kind::File),
        // `Icon::Kind(Kind::Folder)`はWindowsの色付きのフォルダーになるので, 線のアイコンにそろえる(確認18のH2)
        crate::config::CommandKind::Folder => Icon::Symbol(Sym::Files),
    }
}

/// 自分で登録したエイリアスの行(K91). 設定画面の`Aliases`と同じ順(アプリの別名, そのあとWebページ, コマンド, ファイル, フォルダー).
/// `Enter`は, 続きが必須(`{q}`)なら入力欄を`keyword `にし, そうでなければキーワードを打って`Enter`したのと同じものを開く(K92)
fn alias_entries(cfg: &Config, src: &HelpSources) -> Vec<Entry> {
    let mut out = Vec::new();
    for (word, target) in &cfg.alias {
        let found = src.apps.items.iter().position(|it| it.name.eq_ignore_ascii_case(target));
        let (then, icon, learn, sub) = match found {
            Some(i) => {
                let r = router::catalog_row(Source::Apps, i, &src.apps.items[i]);
                (r.action, r.icon, r.learn_key, "App alias".to_string())
            }
            None => (Action::Fill(word.clone()), Icon::Kind(Kind::App), None, "App alias · the app was not found".to_string()),
        };
        let mut e = Entry::new(&format!("{word} → {target}"), &sub, "alias", icon, Action::Alias { keyword: word.clone(), query: false, space: false, then: Box::new(then) }, word);
        e.row.learn_key = learn;
        out.push(e);
    }
    for (i, c) in cfg.command.iter().enumerate() {
        let what = c.target().map(|(_, w)| w).unwrap_or("");
        // `{q}`は続きを待ち, `{q?}`は名前だけでも開く(K92)
        let query = c.requires_query();
        let (then, learn) = match src.commands.items.get(i).filter(|_| !query) {
            Some(it) => {
                let r = router::catalog_row(Source::Commands, i, it);
                (r.action, r.learn_key)
            }
            None => (Action::Fill(format!("{} ", c.name)), None),
        };
        let mut e = Entry::new(&c.name, what, "alias", command_icon(c), Action::Alias { keyword: c.name.clone(), query, space: c.takes_query(), then: Box::new(then) }, &c.name);
        e.row.learn_key = learn;
        out.push(e);
    }
    out
}

/// 行が1つもないときの案内の1行
fn notice_row(name: &str, sub: &str) -> Row {
    Entry::new(name, sub, "", Icon::Symbol(Sym::Search), Action::Copy(String::new()), "").row
}

/// ?の一覧を表示順に作り, 全部の語がいずれかの欄に含まれる行を残す. `? alias`なら自分で登録したエイリアスだけ(K91)
pub fn rows(cfg: &Config, src: &HelpSources, plugins: Vec<Entry>, words: &str) -> Vec<Row> {
    if let Some(rest) = alias_words(words) {
        if cfg.alias.is_empty() && cfg.command.is_empty() {
            return vec![notice_row("No aliases yet", "Add them in Settings > Aliases")];
        }
        let rows = alias_rows(cfg, src, rest);
        return if rows.is_empty() { vec![notice_row("No matching alias", "Clear the words after ? alias to see all")] } else { rows };
    }
    let system = src.system;
    let mut entries = keyword_entries(cfg);
    entries.extend(key_entries(cfg));
    for c in &cfg.command {
        let what = c.target().map_or("", |(_, target)| target);
        let mut entry = help_row(&c.name, &c.name, what, "command");
        if !c.takes_query() {
            // `{q}`がなければ名前だけで使うので, 空白を足さずに入れる(K85)
            entry.row.action = Action::Fill(c.name.clone());
        }
        entry.row.icon = command_icon(c);
        entries.push(entry);
    }
    entries.extend(plugins);
    entries.extend(system.items.iter().enumerate().map(|(index, item)| Entry {
        row: router::catalog_row(Source::System, index, item),
        alias: item.keys.join(" "),
    }));
    if !cfg.prefix.calc.is_empty() {
        entries.extend(calc_entries(&cfg.prefix.calc));
    }
    entries.extend(syntax_entries());

    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let rows: Vec<Row> = entries.into_iter().filter(|entry| entry.matches(&words)).map(|entry| entry.row).collect();
    if rows.is_empty() {
        vec![notice_row("No matching help", "Clear the words after ? to see everything")]
    } else {
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin::{self, SysAction};
    use crate::calc;
    use crate::files::FileQuery;
    use crate::learn::Learn;
    use crate::router::{Ctx, Env, PathKind, Sources};
    use crate::search::Prepared;

    struct TestEnv;

    impl Env for TestEnv {
        fn expand(&self, path: &str) -> String {
            path.to_string()
        }

        fn path_kind(&self, _: &str) -> PathKind {
            PathKind::Missing
        }

        fn wsl_unc(&self, _: &str) -> Option<String> {
            None
        }
    }

    fn build(cfg: &Config, input: &str) -> Vec<Row> {
        let empty = Catalog::new(vec![]);
        let system = Catalog::new(builtin::system_items());
        let ctx = Ctx {
            config: cfg,
            sources: Sources {
                apps: &empty,
                bookmarks: &empty,
                processes: &empty,
                settings: &empty,
                system: &system,
                commands: &empty,
                folders: &empty,
            },
            tables: &[],
            learn: &Learn::default(),
            now: 0,
            env: &TestEnv,
        };
        let (_, text) = router::parse(input, &cfg.prefixes());
        router::build(input, &ctx, &Prepared::new(text.trim(), None), &[]).1
    }

    fn names(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|row| row.name.as_str()).collect()
    }

    #[test]
    fn search_shortcuts_follow_mode_input_and_results() {
        let keys = SearchKeys { help: "?", history: "↑", enter: "Enter", actions: "→", complete: "Tab", save: "Ctrl+S" };
        let open = Action::Path(r"C:\note.txt".into());
        let hint = |mode, text, rows: bool| shortcut_hints(mode, text, rows, rows.then_some(&open), &keys);
        use Mode::*;
        assert_eq!(hint(All, "", false), [("?", "Help"), ("↑", "History")]);
        assert_eq!(hint(All, "", true), [("?", "Help"), ("↑", "History")]);
        for mode in [All, App, File, Bookmark, Wsl, Box] {
            assert_eq!(hint(mode, "kaigi", true), [("Enter", "Open"), ("→", "Actions"), ("Tab", "Complete")]);
            assert!(hint(mode, "kaigi", false).is_empty());
        }
        assert_eq!(hint(Calc, "1+2", true), [("Enter", "Copy"), ("Ctrl+S", "Save")]);
        assert_eq!(hint(Kill, "", true), [("Enter", "End")]);
        for mode in [Calendar, Clipboard, Google, ChatGpt, Snapshot] {
            assert!(hint(mode, "", true).is_empty());
        }
        assert!(hint(All, "?", true).is_empty());
        assert!(hint(All, "? keys", true).is_empty());
    }

    #[test]
    fn search_shortcuts_describe_the_selected_action() {
        let keys = SearchKeys { help: "?", history: "↑", enter: "Enter", actions: "→", complete: "Tab", save: "Ctrl+S" };
        for (action, description) in [
            (Action::ChatGpt("zzqqxx".into()), "Ask ChatGPT"),
            (Action::Copy("Files: 42".into()), "Copy"),
            (Action::Path(r"C:\note.txt".into()), "Open"),
        ] {
            assert_eq!(shortcut_hints(Mode::All, "query", true, Some(&action), &keys),
                [("Enter", description), ("→", "Actions"), ("Tab", "Complete")]);
        }
    }

    #[test]
    fn search_shortcuts_omit_unassigned_keys() {
        let keys = SearchKeys { help: "", history: "↑", enter: "", actions: " ", complete: "Tab", save: "" };
        assert_eq!(shortcut_hints(Mode::All, "", false, None, &keys), [("↑", "History")]);
        assert_eq!(shortcut_hints(Mode::File, "note", true, None, &keys), [("Tab", "Complete")]);
        assert!(shortcut_hints(Mode::Calc, "2", true, None, &keys).is_empty());
        assert!(shortcut_hints(Mode::Kill, "", true, None, &keys).is_empty());
    }

    #[test]
    fn alias_list_k91() {
        let cfg = Config::parse("[alias]\nppt = \"PowerPoint\"\nxx = \"Missing\"\n[[command]]\nname = \"tracker\"\ntitle = \"Open an issue\"\nurl = \"https://tracker.example.com/{q}\"\n[[command]]\nname = \"mitsumori\"\nfile = 'C:\\m.xlsx'\n").unwrap();
        let apps = Catalog::new(vec![crate::catalog::Item::new(Kind::App, "PowerPoint", "", r"C:\pp.exe")]);
        let cmds = Catalog::new(router::command_items(&cfg));
        let sys = Catalog::new(vec![]);
        let src = HelpSources { system: &sys, apps: &apps, commands: &cmds };
        let all = rows(&cfg, &src, vec![], "alias");
        assert_eq!(names(&all), ["ppt → PowerPoint", "xx → Missing", "tracker", "mitsumori"]);
        assert_eq!(all[0].sub, "App alias");
        assert_eq!(all[2].sub, "https://tracker.example.com/{q}");
        assert_eq!(all[3].sub, r"C:\m.xlsx");
        assert!(all.iter().all(|r| r.tag == "alias"));
        assert_eq!(rows(&cfg, &src, vec![], "alias tracker.example.com"), all[2..3]);
        let help = rows(&cfg, &src, vec![], "tracker.example.com");
        assert_eq!(names(&help), ["tracker"]);
        assert_eq!(help[0].sub, all[2].sub);
        assert_eq!(help[0].tag, "command");
        // アプリの別名: Enterでそのアプリ. 見つからなければ語を入れるだけ
        let Action::Alias { query: false, then, .. } = &all[0].action else { panic!("{:?}", all[0].action) };
        assert_eq!(**then, Action::Item { source: Source::Apps, index: 0 });
        let Action::Alias { then, .. } = &all[1].action else { panic!() };
        assert_eq!(**then, Action::Fill("xx".into()));
        // 文字を取るものは続きを待つ. 取らないものはすぐ開く. 右端はキーワード
        assert!(matches!(&all[2].action, Action::Alias { keyword, query: true, .. } if keyword == "tracker"));
        let Action::Alias { query: false, then, .. } = &all[3].action else { panic!() };
        assert_eq!(**then, Action::Path(r"C:\m.xlsx".into()));
        assert_eq!(keyword_chip(&all[2]), Some(("tracker", true)));
        assert_eq!(keyword_chip(&all[3]), Some(("mitsumori", false)));
        // `{q?}`(K92): 右端は`␣`付きだが, Enterは名前だけでもすぐ開く
        let opt = Config::parse("[[command]]\nname = \"repos\"\nurl = \"https://example.com/?q={q?}\"\n").unwrap();
        let opt_cmds = Catalog::new(router::command_items(&opt));
        let opt_src = HelpSources { system: &sys, apps: &apps, commands: &opt_cmds };
        let r = &rows(&opt, &opt_src, vec![], "alias")[0];
        assert_eq!(keyword_chip(r), Some(("repos", true)));
        let Action::Alias { query: false, space: true, then, .. } = &r.action else { panic!("{:?}", r.action) };
        assert_eq!(**then, Action::Item { source: Source::Commands, index: 0 });
        // 続けた語で絞る. エイリアスやaliasesでも同じ
        assert_eq!(names(&rows(&cfg, &src, vec![], "エイリアス mitsu")), ["mitsumori"]);
        assert_eq!(names(&rows(&cfg, &src, vec![], "Aliases ppt")), ["ppt → PowerPoint"]);
        assert_eq!(names(&rows(&cfg, &src, vec![], "alias zzz")), ["No matching alias"]);
        assert_eq!(names(&rows(&Config::default(), &src, vec![], "alias")), ["No aliases yet"]);
        // `aliasx`は今までどおり?の一覧の絞り込み
        assert_eq!(alias_words("aliasx"), None);
    }

    #[test]
    fn all_rows_in_display_order() {
        let rows = build(&Config::default(), "?");
        assert_eq!(rows.len(), 70);
        for (range, tag) in [
            (0..12, "keyword"),
            (12..25, "key"),
            (25..35, "system"),
            (35..48, "calc"),
            (48..70, "syntax"),
        ] {
            assert!(rows[range].iter().all(|row| row.tag == tag));
        }

        let items = builtin::system_items();
        let mut confirm = Vec::new();
        for (index, (row, item)) in rows[25..35].iter().zip(&items).enumerate() {
            assert_eq!(row.name, item.name);
            assert_eq!(row.sub, item.sub);
            assert_eq!(row.action, Action::Item { source: Source::System, index });
            if SysAction::from_id(&item.target).unwrap().needs_confirm() {
                confirm.push(row.name.as_str());
            }
        }
        assert_eq!(confirm, ["Empty Recycle Bin", "Restart", "Shut down", "Sign out"]);
    }

    #[test]
    fn filters_by_all_words_across_fields() {
        let cfg = Config::default();
        let rf = build(&cfg, "? rf");
        assert_eq!(names(&rf), [
            "Calculator",
            "10dBm",
            "3dB",
            "x2",
            "vswr 1.5",
            "vswr 10 il 2dB",
            "gamma 0.2+j0.4",
            "50+j50@2G",
            "100||7.958nH@2G",
            "10nH@2.4G",
            "10nH 1pF",
            "mipi 6 w 1C 38",
        ]);
        let calc = build(&cfg, " ?  計算 ");
        assert_eq!(calc.len(), 14);
        assert_eq!(calc[0].name, "Calculator");
        assert!(calc[1..].iter().all(|row| row.tag == "calc"));
        let kind = build(&cfg, "? kind");
        assert_eq!(kind.len(), 12);
        assert!(kind.iter().all(|row| row.name.starts_with("kind:")));
        assert_eq!(names(&build(&cfg, "? ロック")), ["Lock"]);
        assert_eq!(build(&cfg, "? system"), build(&cfg, "?")[25..35]);
        assert_eq!(names(&build(&cfg, "? SYSTEM ロック\tSCREEN LOC")), ["Lock"]);

        let missing = build(&cfg, "? zzz");
        assert_eq!(names(&missing), ["No matching help"]);
        assert_eq!(missing[0].sub, "Clear the words after ? to see everything");
        assert_eq!(missing[0].action, Action::Copy(String::new()));
    }

    #[test]
    fn help_requires_a_standalone_question_mark_in_all_mode() {
        let cfg = Config::default();
        assert_eq!(filter_words(Mode::All, " \t?  \t"), Some(""));
        assert_eq!(filter_words(Mode::All, " ?  rf \t"), Some("rf"));
        assert_eq!(filter_words(Mode::All, "?\trf"), None);
        assert_eq!(filter_words(Mode::App, "? rf"), None);
        assert_eq!(build(&cfg, "?rf")[0].action, Action::ChatGpt("?rf".into()));
        assert!(build(&cfg, "a ? rf").is_empty());
    }

    #[test]
    fn commands_without_query_have_no_space() {
        // `{q}`のないエイリアスは名前だけで使うので, 空白を足さず, タグに空白の印を付けない(K85)
        let cfg = Config::parse(concat!(
            "[[command]]\nname = 'jira'\nurl = 'https://example.com/{q}'\n",
            "[[command]]\nname = 'grep'\nrun = 'tool.exe \"{q}\"'\n",
            "[[command]]\nname = 'mail'\nurl = 'https://mail.example.com/'\n",
            "[[command]]\nname = 'est'\nfile = 'C:\\\\work\\\\est.xlsx'\n",
            "[[command]]\nname = 'dl'\nfolder = '%USERPROFILE%\\\\Downloads'\n",
        )).unwrap();
        let none = Catalog::new(vec![]);
        let all = rows(&cfg, &HelpSources { system: &none, apps: &none, commands: &none }, vec![], "");
        let chip = |name: &str| {
            let row = all.iter().find(|r| r.name == name).unwrap();
            (row.action.clone(), keyword_chip(row).map(|(k, s)| (k.to_string(), s)))
        };
        assert_eq!(chip("jira"), (Action::Fill("jira ".into()), Some(("jira".into(), true))));
        assert_eq!(chip("grep"), (Action::Fill("grep ".into()), Some(("grep".into(), true))));
        assert_eq!(chip("mail"), (Action::Fill("mail".into()), Some(("mail".into(), false))));
        assert_eq!(chip("est"), (Action::Fill("est".into()), Some(("est".into(), false))));
        assert_eq!(chip("dl"), (Action::Fill("dl".into()), Some(("dl".into(), false))));
    }

    #[test]
    fn plugins_follow_commands_and_participate_in_filtering() {
        let cfg = Config::parse("[[command]]\nname = 'jira'\nurl = 'https://example.com/{q}'\n").unwrap();
        let system = Catalog::new(builtin::system_items());
        let plugins = || vec![
            help_row("mipi", "MIPI", "MIPI command", "extension"),
            help_row("wiki", "Wiki", "Local notes", "script"),
        ];
        let none = Catalog::new(vec![]);
        let src = HelpSources { system: &system, apps: &none, commands: &none };
        let all = rows(&cfg, &src, plugins(), "");
        assert_eq!(names(&all[25..29]), ["jira", "MIPI", "Wiki", "Lock"]);
        let filtered = rows(&cfg, &src, plugins(), "script NOTES");
        assert_eq!(names(&filtered), ["Wiki"]);
        assert_eq!(filtered[0].action, Action::Fill("wiki ".into()));
    }

    #[test]
    fn calc_examples_fill_valid_expressions() {
        let mut cfg = Config::default();
        cfg.prefix.calc = "math".into();
        let calc = build(&cfg, "? calc 計算");
        assert_eq!(calc.len(), 14);
        for row in &calc[1..] {
            assert_eq!(row.icon, Icon::Calc);
            let Action::Fill(fill) = &row.action else { panic!("{}: {:?}", row.name, row.action) };
            let (mode, expression) = router::parse(fill, &cfg.prefixes());
            assert_eq!((mode, expression), (Mode::Calc, row.name.as_str()));
            if !expression.starts_with("mipi ") {
                assert!(calc::evaluate(expression).is_some(), "{expression}");
            }
        }
        cfg.prefix.calc.clear();
        assert_eq!(names(&build(&cfg, "? 計算")), ["No matching help"]);
    }

    #[test]
    fn syntax_examples_fill_structured_queries() {
        let syntax = build(&Config::default(), "? syntax");
        assert_eq!(syntax.len(), 22);
        for row in syntax {
            let Action::Fill(fill) = row.action else { panic!("{}: {:?}", row.name, row.action) };
            if row.name.starts_with("kind:") {
                assert!(FileQuery::parse(&format!("{fill}x")).is_structured(), "{fill}x");
            }
            match row.name.as_str() {
                "in:資料" => assert_eq!(fill, "in:"),
                "%APPDATA%" => assert_eq!(fill, "%APPDATA%\\"),
                ":stats" => assert_eq!(fill, ":stats"),
                _ => assert!(FileQuery::parse(fill.trim()).is_structured(), "{fill}"),
            }
        }
    }

    #[test]
    fn key_rows_link_to_manual_and_follow_config() {
        let manual = include_str!("../../../docs/manual.html");
        let cfg = Config::default();
        let all = build(&cfg, "?");
        for row in all.iter().filter(|row| row.tag == "key") {
            let Action::Manual(id) = &row.action else { panic!("{}: {:?}", row.name, row.action) };
            assert!(manual.contains(&format!("id=\"{id}\"")), "{id}");
        }

        for (search, key, default, manual_id) in [
            ("chatgpt matches", "chatgpt", "Ctrl+Enter", "keys"),
            ("search google", "google", "Ctrl+Alt+Enter", "web"),
            ("long question", "write", "Shift+Enter", "longq"),
            ("administrator", "admin", "Ctrl+Shift+Enter", "keys"),
            ("terminal", "terminal", "Alt+Enter", "keys"),
        ] {
            let key_rows = |cfg| build(cfg, &format!("? {search}")).into_iter().filter(|row| row.tag == "key").collect::<Vec<_>>();
            assert_eq!(names(&key_rows(&cfg)), [default]);
            let assigned = Config::parse(&format!("[keys]\n{key} = 'Alt+Shift+Enter'")).unwrap();
            let changed = key_rows(&assigned);
            assert_eq!(names(&changed), ["Alt+Shift+Enter"]);
            assert_eq!(changed[0].action, Action::Manual(manual_id.into()));
            let disabled = Config::parse(&format!("[keys]\n{key} = ''")).unwrap();
            assert!(key_rows(&disabled).is_empty());
        }
    }

    #[test]
    fn key_rows_ignore_surrounding_whitespace() {
        let cfg = Config::parse(r#"
[hotkeys]
selection = "  \t "
[keys]
chatgpt = " \t "
google = " \tCtrl+Alt+Enter\t "
"#).unwrap();
        let rows = build(&cfg, "?");
        let keys: Vec<&str> = rows.iter().filter(|row| row.tag == "key").map(|row| row.name.as_str()).collect();
        assert_eq!(keys, ["Shift+Enter", "Ctrl+Alt+Enter", "Ctrl+Shift+Enter", "Alt+Enter", "Tab", "→", "Ctrl+S", "↑", "Backspace", "Alt+S", "Alt+M"]);
    }
}
