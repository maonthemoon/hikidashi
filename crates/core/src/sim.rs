//! 作り物の一覧と学習で, 本体の検索結果を再現する.

use crate::builtin;
use crate::catalog::{Catalog, Item, Kind};
use crate::files::{FileQuery, FileTable};
use crate::learn::Learn;
use crate::migemo::Dict;
use crate::router::{self, Action, Ctx, Env, FileScope, PathKind, Row, Sources, MAX_ROWS};
use crate::search::Prepared;
use crate::{config::Config, help};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

const DICTIONARY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/SKK-JISYO.L");
const SHOW_ROWS: usize = 10;
const SECONDS_PER_DAY: i128 = 86_400;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cases {
    world: PathBuf,
    #[serde(rename = "case")]
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    spec: String,
    input: String,
    #[serde(default = "with_dictionary")]
    dict: bool,
    learn: Option<String>,
    #[serde(default)]
    now_offset_days: i64,
    known_ng: Option<String>,
    expect: Vec<Expectation>,
}

fn with_dictionary() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldData {
    #[serde(default)]
    config: String,
    #[serde(default)]
    apps: Vec<ItemData>,
    #[serde(default)]
    bookmarks: Vec<ItemData>,
    #[serde(default)]
    files: FileLists,
    #[serde(default)]
    learn: String,
    now: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemData {
    name: String,
    target: String,
    #[serde(default)]
    keys: Vec<String>,
}

impl ItemData {
    fn into_item(self, kind: Kind) -> Item {
        let mut item = Item::new(kind, self.name, self.target.clone(), self.target);
        item.keys = self.keys;
        item
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileLists {
    user: Option<PathBuf>,
    #[serde(rename = "box")]
    boxdrive: Option<PathBuf>,
    wsl: Option<PathBuf>,
}

struct World {
    config: Config,
    prefixes: Vec<(String, router::Mode)>,
    apps: Catalog,
    bookmarks: Catalog,
    settings: Catalog,
    system: Catalog,
    commands: Catalog,
    empty: Catalog,
    user: Option<FileTable>,
    boxdrive: Option<FileTable>,
    wsl: Option<FileTable>,
    learn: Learn,
    now: u64,
}

impl World {
    fn load(path: &Path) -> Result<Self, String> {
        let data: WorldData = read_toml(path)?;
        let config = Config::parse(&data.config).map_err(|e| format!("{}: {}", path.display(), e.0))?;
        let mut apps: Vec<_> = data.apps.into_iter().map(|item| item.into_item(Kind::App)).collect();
        router::apply_aliases(&mut apps, &config.alias);
        let load = |list: Option<PathBuf>| list.map(|list| load_file_table(&relative_to(path, &list))).transpose();
        Ok(Self {
            prefixes: config.prefixes(),
            commands: Catalog::new(router::command_items(&config)),
            config,
            apps: Catalog::new(apps),
            bookmarks: Catalog::new(data.bookmarks.into_iter().map(|item| item.into_item(Kind::Bookmark)).collect()),
            settings: Catalog::new(builtin::settings_items()),
            system: Catalog::new(builtin::system_items()),
            empty: Catalog::new(vec![]),
            user: load(data.files.user)?,
            boxdrive: load(data.files.boxdrive)?,
            wsl: load(data.files.wsl)?,
            learn: Learn::from_text(&data.learn),
            now: data.now,
        })
    }

    fn search<'a>(&'a self, case: &Case, dict: Option<&Dict>) -> Result<(Vec<Row>, Vec<&'a FileTable>), String> {
        let now = u64::try_from(i128::from(self.now) + i128::from(case.now_offset_days) * SECONDS_PER_DAY)
            .map_err(|_| format!("case {:?}: now_offset_days puts the time outside the UNIX seconds range", case.id))?;
        let (mode, text) = router::parse(&case.input, &self.prefixes);
        if help::filter_words(mode, text).is_some() {
            return Err(format!("case {:?}: the help list is outside the simulator's scope", case.id));
        }
        let dict = dict.filter(|_| case.dict);
        let prep = Prepared::new(text.trim(), dict);
        let tables: Vec<_> = match router::file_scope(mode, &case.input, text) {
            Some(FileScope::User) => self.user.as_ref(),
            Some(FileScope::Box) => self.boxdrive.as_ref(),
            Some(FileScope::Wsl) => self.wsl.as_ref(),
            None => None,
        }
        .into_iter()
        .collect();
        let mut hits = Vec::new();
        if !tables.is_empty() {
            let query = FileQuery::parse(text.trim()).prepare(dict, now.min(u64::from(u32::MAX)) as u32);
            let cancel = AtomicBool::new(false);
            for (i, table) in tables.iter().enumerate() {
                hits.extend(table.search_query(&query, MAX_ROWS, &cancel, false).into_iter().map(|hit| (i, hit)));
            }
        }
        let learn = case.learn.as_deref().map(Learn::from_text);
        let env = SimEnv([self.user.as_ref(), self.boxdrive.as_ref(), self.wsl.as_ref()]);
        let ctx = Ctx {
            config: &self.config,
            sources: Sources {
                apps: &self.apps,
                bookmarks: &self.bookmarks,
                processes: &self.empty,
                settings: &self.settings,
                system: &self.system,
                commands: &self.commands,
                folders: &self.empty,
            },
            tables: &tables,
            learn: learn.as_ref().unwrap_or(&self.learn),
            now,
            env: &env,
        };
        Ok((router::build_for_mode(mode, text, &ctx, &prep, &hits), tables))
    }
}

/// パスの有無と中身は作り物の索引から調べる.
struct SimEnv<'a>([Option<&'a FileTable>; 3]);

fn find_path(table: &FileTable, path: &str) -> Option<u32> {
    let path = path.trim_end_matches('\\');
    let (name, _) = crate::pathlike::split_name(path);
    let same = |a: &str, b: &str| {
        a.eq_ignore_ascii_case(b) || (!a.is_ascii() && !b.is_ascii() && a.to_lowercase() == b.to_lowercase())
    };
    (0..table.len() as u32).find(|&id| {
        // 名前が合った候補だけ, 親をたどってパスを組み立てる.
        let (candidate, _) = crate::pathlike::split_name(table.name(id));
        same(candidate, name) && same(table.path(id).trim_end_matches('\\'), path)
    })
}

impl Env for SimEnv<'_> {
    fn expand(&self, path: &str) -> String {
        path.to_string()
    }

    fn path_kind(&self, path: &str) -> PathKind {
        self.0.iter().flatten().find_map(|table| {
            find_path(table, path).map(|id| if table.is_dir(id) { PathKind::Dir } else { PathKind::File })
        }).unwrap_or(PathKind::Missing)
    }

    fn list_dir(&self, dir: &str) -> Vec<(String, bool)> {
        let mut children = Vec::new();
        let mut seen = HashSet::new();
        for table in self.0.iter().flatten() {
            let Some(parent) = find_path(table, dir).filter(|&id| table.is_dir(id)) else { continue };
            for id in (parent + 1)..table.len() as u32 {
                if table.parent(id) == Some(parent) && seen.insert(table.name(id).to_lowercase()) {
                    children.push((table.name(id).to_string(), table.is_dir(id)));
                }
            }
        }
        children
    }

    fn wsl_unc(&self, _path: &str) -> Option<String> {
        None
    }
}

fn relative_to(path: &Path, relative: &Path) -> PathBuf {
    path.parent().unwrap_or_else(|| Path::new("")).join(relative)
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let data = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&data).map_err(|e| format!("{}: {e}", path.display()))
}

fn load_dict(path: &Path) -> Result<Dict, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => {
            // 同梱の辞書はEUC-JP. Raspberry PiではiconvでUTF-8にしてから本体と同じ読み取りに渡す.
            let result = Command::new("iconv")
                .args(["-f", "EUC-JP", "-t", "UTF-8"])
                .arg(path)
                .output()
                .map_err(|e| format!("{}: could not run iconv for EUC-JP: {e}", path.display()))?;
            if !result.status.success() {
                return Err(format!("{}: EUC-JP: {}", path.display(), String::from_utf8_lossy(&result.stderr).trim()));
            }
            String::from_utf8(result.stdout).map_err(|e| format!("{}: {e}", path.display()))?
        }
    };
    let dict = Dict::parse(&text);
    if dict.is_empty() {
        return Err(format!("{}: no dictionary entries", path.display()));
    }
    Ok(dict)
}

/// ルートの名前と, そこから先の相対パス. 区切りは実行するOSによらずWindowsと同じ.
fn split_root(path: &str) -> Option<(&str, &str)> {
    if let Some(tail) = path.strip_prefix(r"\\") {
        let mut parts = tail.splitn(3, '\\');
        let server = parts.next()?;
        let share = parts.next()?;
        if server.is_empty() || share.is_empty() {
            return None;
        }
        Some((&path[..2 + server.len() + 1 + share.len()], parts.next().unwrap_or_default()))
    } else if let [drive, b':', ..] = path.as_bytes() {
        if drive.is_ascii_alphabetic() {
            let tail = &path[2..];
            return Some((&path[..2], if tail.is_empty() { "" } else { tail.strip_prefix('\\')? }));
        }
        None
    } else if path.starts_with('\\') {
        None
    } else {
        Some(("", path))
    }
}

fn load_file_table(path: &Path) -> Result<FileTable, String> {
    let data = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut entries = Vec::new();
    let mut dir_times = HashMap::new();
    for (i, line) in data.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
        let error = |message| format!("{}:{}: {message}", path.display(), i + 1);
        let (entry, time) = line.split_once('\t').unwrap_or((line, ""));
        let mtime = if time.trim().is_empty() {
            0
        } else {
            time.trim().parse::<u64>().map_err(|_| error("invalid modification time"))?.min(u64::from(u32::MAX)) as u32
        };
        let is_dir = entry.ends_with('\\');
        let entry = entry.strip_suffix('\\').unwrap_or(entry);
        let (root, rest) = split_root(entry).ok_or_else(|| error("invalid path"))?;
        if entry.is_empty() || entry.contains('/') || (rest.is_empty() && !is_dir) || (!rest.is_empty() && rest.split('\\').any(str::is_empty)) {
            return Err(error("invalid path"));
        }
        if is_dir {
            dir_times.insert(entry, mtime);
        }
        entries.push((entry, root, rest, is_dir, mtime));
    }

    let mut table = FileTable::new('\\');
    let mut dirs = HashMap::new();
    for (path, root, rest, is_dir, mtime) in entries {
        let mut parent = *dirs.entry(root).or_insert_with(|| {
            let name = match root {
                "" => ".".into(),
                drive if drive.ends_with(':') => format!("{drive}\\"),
                _ => root.to_string(),
            };
            table.push(None, &name, true, dir_times.get(root).copied().unwrap_or(0))
        });
        if rest.is_empty() {
            continue;
        }
        // 行にない親も作る. 親の行があとにあっても更新日時を使える.
        let mut end = path.len() - rest.len();
        let mut parts = rest.split('\\').peekable();
        while let Some(name) = parts.next() {
            end += name.len();
            if parts.peek().is_some() || is_dir {
                let dir = &path[..end];
                parent = *dirs.entry(dir).or_insert_with(|| table.push(Some(parent), name, true, dir_times.get(dir).copied().unwrap_or(0)));
            } else {
                table.push(Some(parent), name, false, mtime);
            }
            end += 1;
        }
    }
    table.shrink();
    Ok(table)
}

#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Expectation {
    Rank { rank: usize, name: String, path: Option<String> },
    Within { within: usize, name: String, path: Option<String> },
    Absent { absent: String, path: Option<String> },
    Order { order: [String; 2], path: Option<String> },
    CountMax { count_max: usize },
    Unique { unique: String, path: Option<String> },
    Tag { tag: String, name: String, path: Option<String> },
}

fn matches(row: &Row, name: &str, path: Option<&str>, tables: &[&FileTable]) -> bool {
    row.name == name && path.is_none_or(|path| {
        row.sub == path || match &row.action {
            Action::File { table, id } => tables[*table].path(*id) == path,
            Action::Path(full) => full == path,
            _ => false,
        }
    })
}

impl Expectation {
    fn failure(&self, rows: &[Row], tables: &[&FileTable]) -> Option<String> {
        let first = |name: &str, path: Option<&str>| rows.iter().position(|row| matches(row, name, path, tables)).map(|i| i + 1);
        let label = |name: &str, path: Option<&str>| match path {
            Some(path) => format!("{name:?} at {path:?}"),
            None => format!("{name:?}"),
        };
        match self {
            Self::Rank { rank, name, path } => {
                let found = rank.checked_sub(1).and_then(|i| rows.get(i)).is_some_and(|row| matches(row, name, path.as_deref(), tables));
                (!found).then(|| format!("{} at rank {rank}", label(name, path.as_deref())))
            }
            Self::Within { within, name, path } => {
                let found = first(name, path.as_deref()).is_some_and(|rank| rank <= *within);
                (!found).then(|| format!("{} within top {within}", label(name, path.as_deref())))
            }
            Self::Absent { absent, path } => {
                first(absent, path.as_deref()).map(|rank| format!("{} absent (found at rank {rank})", label(absent, path.as_deref())))
            }
            Self::Order { order: [before, after], path } => {
                let path = path.as_deref();
                let a = first(before, path);
                let b = first(after, path);
                (!matches!((a, b), (Some(a), Some(b)) if a < b)).then(|| format!("{} before {}", label(before, path), label(after, path)))
            }
            Self::CountMax { count_max } => (rows.len() > *count_max).then(|| format!("at most {count_max} rows (found {})", rows.len())),
            Self::Unique { unique, path } => {
                let count = rows.iter().filter(|row| matches(row, unique, path.as_deref(), tables)).count();
                (count != 1).then(|| format!("exactly one row for {} (found {count})", label(unique, path.as_deref())))
            }
            Self::Tag { tag, name, path } => {
                let found = rows.iter().any(|row| row.tag == tag && matches(row, name, path.as_deref(), tables));
                (!found).then(|| format!("{} with tag {tag:?}", label(name, path.as_deref())))
            }
        }
    }
}

/// `ng`は既知の失敗を除いた件数.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub ok: usize,
    pub ng: usize,
    pub known_ng: usize,
}

/// 一覧を読み, 選んだ項目の検索結果と確認結果を出力する.
pub fn run(path: &Path, only: Option<&str>, show: Option<&str>, mut out: impl Write) -> Result<Report, String> {
    let Cases { world, cases } = read_toml(path)?;
    let mut ids = HashSet::new();
    for case in &cases {
        if !ids.insert(case.id.as_str()) {
            return Err(format!("{}: duplicate case id {:?}", path.display(), case.id));
        }
    }
    for id in [only, show].into_iter().flatten() {
        if !ids.contains(id) {
            return Err(format!("{}: unknown case id {id:?}", path.display()));
        }
    }
    let world = World::load(&relative_to(path, &world))?;
    let cases: Vec<_> = cases.iter().filter(|case| only.is_none_or(|id| case.id == id)).collect();
    let dict = cases.iter().any(|case| case.dict).then(|| load_dict(Path::new(DICTIONARY))).transpose()?;
    let mut report = Report::default();
    let output_error = |e| format!("could not write results: {e}");
    for case in cases {
        let (rows, tables) = world.search(case, dict.as_ref())?;
        let failures: Vec<_> = case.expect.iter().filter_map(|expect| expect.failure(&rows, &tables)).collect();
        if failures.is_empty() {
            report.ok += 1;
            writeln!(out, "OK {}", case.id).map_err(output_error)?;
        } else {
            writeln!(out, "NG {}: {}", case.id, failures.join("; ")).map_err(output_error)?;
            if let Some(reason) = &case.known_ng {
                report.known_ng += 1;
                writeln!(out, "  known NG: {reason}").map_err(output_error)?;
            } else {
                report.ng += 1;
            }
        }
        if !failures.is_empty() || show == Some(case.id.as_str()) {
            writeln!(out, "  spec: {}", case.spec).map_err(output_error)?;
            for (i, row) in rows.iter().take(SHOW_ROWS).enumerate() {
                writeln!(out, "  #{} {} {:?} {}  score {} ({})", i + 1, row.tag, row.name, row.sub, row.score, row.parts).map_err(output_error)?;
            }
        }
    }
    writeln!(out, "OK {} / NG {} / known NG {}", report.ok, report.ng, report.known_ng).map_err(output_error)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, sub: &str, tag: &'static str, action: Action) -> Row {
        Row {
            name: name.into(),
            sub: sub.into(),
            tag,
            action,
            sub_bold: None,
            positions: vec![],
            learn_key: None,
            warn: false,
            icon: router::Icon::Kind(Kind::File),
            score: 0,
            parts: Default::default(),
        }
    }

    #[test]
    fn checks_each_expectation_against_rows() {
        let mut table = FileTable::new('\\');
        let root = table.push(None, r"D:\work", true, 0);
        let id = table.push(Some(root), "A", true, 0);
        let tables = [&table];
        let rows = [
            row("A", r"D:\work", "folder", Action::File { table: 0, id }),
            row("B", r"D:\work", "app", Action::Fill("B".into())),
            row("A", r"D:\other", "file", Action::Path(r"D:\other\A".into())),
        ];
        for (passes, fails) in [
            (r#"{rank = 1, name = "A", path = 'D:\work\A'}"#, r#"{rank = 1, name = "A", path = 'D:\other'}"#),
            (r#"{within = 2, name = "B"}"#, r#"{within = 1, name = "B"}"#),
            (r#"{absent = "a"}"#, r#"{absent = "A", path = 'D:\other\A'}"#),
            (r#"{order = ["A", "B"], path = 'D:\work'}"#, r#"{order = ["B", "A"]}"#),
            (r#"{count_max = 3}"#, r#"{count_max = 2}"#),
            (r#"{unique = "A", path = 'D:\other'}"#, r#"{unique = "A"}"#),
            (r#"{tag = "folder", name = "A"}"#, r#"{tag = "folder", name = "A", path = 'D:\other'}"#),
            (r#"{absent = "B", path = 'D:\other'}"#, r#"{order = ["A", "C"]}"#),
            (r#"{rank = 3, name = "A"}"#, r#"{rank = 0, name = "A"}"#),
            (r#"{unique = "B"}"#, r#"{unique = "C"}"#),
        ] {
            let check = |value: &str| {
                #[derive(Deserialize)]
                struct Check {
                    expect: Expectation,
                }
                let c: Check = toml::from_str(&format!("expect = {value}")).unwrap();
                c.expect.failure(&rows, &tables)
            };
            assert_eq!(check(passes), None, "{passes}");
            assert!(check(fails).is_some(), "{fails}");
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("search-sim-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn pasted_paths_use_all_fixture_indexes() {
        let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/search_sim/sample/world.toml"));
        let world = World::load(path).unwrap();
        let env = SimEnv([world.user.as_ref(), world.boxdrive.as_ref(), world.wsl.as_ref()]);

        assert_eq!(env.path_kind(r"d:\WORK\pac_tools\"), PathKind::Dir);
        assert_eq!(env.path_kind(r"D:\Box\guide.pdf"), PathKind::File);
        assert_eq!(env.path_kind(r"\\wsl.localhost\Linux\home\sample"), PathKind::Dir);
        assert_eq!(env.path_kind(r"D:\work\missing"), PathKind::Missing);
        assert!(env.list_dir(r"D:\Box\guide.pdf").is_empty());
        assert!(env.list_dir(r"D:\missing").is_empty());

        let mut children = env.list_dir(r"d:\BOX\");
        children.sort();
        assert_eq!(children, vec![("archive".into(), true), ("guide.pdf".into(), false)]);
        let mut root_children = env.list_dir(r"D:\");
        root_children.sort();
        assert_eq!(root_children, vec![("Box".into(), true), ("work".into(), true)]);
    }

    #[test]
    fn reads_explicit_drive_and_unc_root_modification_times() {
        let dir = TempDir::new("root-times");
        let path = dir.0.join("files.txt");
        fs::write(&path, "D:\\doc.txt\n\\\\server\\share\\doc.txt\nD:\\\t100000\n\\\\server\\share\\\t200000\nE:\\\n").unwrap();

        let table = load_file_table(&path).unwrap();
        for (root, expected) in [(r"D:\", 100_000), (r"\\server\share", 200_000), (r"E:\", 0)] {
            let id = find_path(&table, root).unwrap();
            assert_eq!(table.parent(id), None);
            assert_eq!(table.modified_time(id), expected, "{root}");
        }
    }

    #[test]
    fn reads_large_file_lists_and_infers_parent_folders() {
        let dir = TempDir::new("large-lists");
        for (label, count) in [("box", 90_000), ("user", 5_000)] {
            let path = dir.0.join(label);
            let mut file = std::io::BufWriter::new(fs::File::create(&path).unwrap());
            for i in 1..=count {
                writeln!(file, "D:\\{label}\\work\\report-{i:05}.pdf").unwrap();
            }
            writeln!(file, "D:\\{label}\\work\\\t100000").unwrap();
            file.flush().unwrap();
            drop(file);

            let table = load_file_table(&path).unwrap();
            assert_eq!(table.len(), count + 3);
            assert_eq!(table.path(0), r"D:\");
            assert_eq!(table.path((count + 2) as u32), format!(r"D:\{label}\work\report-{count:05}.pdf"));
            let result = table.search_query(
                &FileQuery::parse("kind:folder modified:1d").prepare(None, 100_000),
                MAX_ROWS,
                &AtomicBool::new(false),
                false,
            );
            assert_eq!(result.len(), 1);
            assert_eq!(table.path(result[0].id), format!(r"D:\{label}\work"));
        }
    }

    #[test]
    fn bundled_dictionary_changes_kaigi_results() {
        let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/search_sim/sample/world.toml"));
        let world = World::load(path).unwrap();
        let dict = load_dict(Path::new(DICTIONARY)).unwrap();
        let mut case = Case {
            id: "kaigi".into(),
            spec: "B3".into(),
            input: "kaigi".into(),
            dict: true,
            learn: None,
            now_offset_days: 0,
            known_ng: None,
            expect: vec![],
        };
        let (rows, _) = world.search(&case, Some(&dict)).unwrap();
        assert_eq!(rows[0].name, "定例会議.xlsx");
        case.dict = false;
        let (rows, _) = world.search(&case, Some(&dict)).unwrap();
        assert!(rows.iter().all(|row| row.name != "定例会議.xlsx"));
    }
}
