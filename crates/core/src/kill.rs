//! killの一覧をexeごとに作る.

use crate::catalog::{Item, Kind};
use std::borrow::Cow;
use std::collections::HashMap;

pub struct Proc {
    pub pid: u32,
    pub exe: String,
    pub path: String,
}

pub struct WinInfo {
    pub pid: u32,
    pub title: String,
}

pub const EXPLORER_EXE: &str = "explorer.exe";

/// 同じセッションに属することを確認できたExplorerだけを選ぶ.
pub fn explorer_pids_in_session(
    entries: &[(u32, String)],
    own_session: u32,
    mut session_of: impl FnMut(u32) -> Option<u32>,
) -> Vec<u32> {
    entries.iter()
        .filter(|(pid, exe)| exe.eq_ignore_ascii_case(EXPLORER_EXE) && session_of(*pid) == Some(own_session))
        .map(|(pid, _)| *pid)
        .collect()
}

/// 終了を要求したプロセスのタスクバーが残っていても, 復帰とみなさない.
pub fn explorer_taskbar_returned(taskbar_pid: Option<u32>, original_taskbar_pid: Option<u32>, restart_pids: &[u32]) -> bool {
    taskbar_pid.is_some_and(|pid| Some(pid) != original_taskbar_pid && !restart_pids.contains(&pid))
}

/// 復帰の待機後, タスクバーの窓がなく元のプロセスも残っていないときだけ起動する.
pub fn explorer_can_start(taskbar_present: bool, original_taskbar_exited: bool) -> bool {
    !taskbar_present && original_taskbar_exited
}

pub struct ExplorerFolder {
    pub pid: u32,
    pub title: String,
    pub hung: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerAction {
    Close,
    Kill,
    Restart,
}

impl ExplorerAction {
    pub fn from_target(target: &str) -> Option<Self> {
        match target {
            "explorer:close" => Some(Self::Close),
            "explorer:kill" => Some(Self::Kill),
            "explorer:restart" => Some(Self::Restart),
            _ => None,
        }
    }

    fn target(self) -> &'static str {
        match self {
            Self::Close => "explorer:close",
            Self::Kill => "explorer:kill",
            Self::Restart => "explorer:restart",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Close => "close",
            Self::Kill => "kill",
            Self::Restart => "restart",
        }
    }

    fn subtitle(self, count: usize) -> String {
        match self {
            Self::Close => {
                let unit = if count == 1 { "window" } else { "windows" };
                format!("Closes {count} folder {unit} · desktop and taskbar stay")
            }
            Self::Kill => "Not responding · ends folder windows only · desktop and taskbar stay".into(),
            Self::Restart => "Not responding · restarts Explorer · desktop and taskbar disappear for a few seconds".into(),
        }
    }
}

pub fn explorer_action(folders: &[ExplorerFolder], taskbar_pid: Option<u32>, taskbar_hung: bool) -> Option<ExplorerAction> {
    if taskbar_hung {
        return Some(ExplorerAction::Restart);
    }
    if folders.is_empty() {
        return None;
    }
    let mut hung = folders.iter().filter(|f| f.hung).peekable();
    Some(if hung.peek().is_none() {
        ExplorerAction::Close
    } else if taskbar_pid.is_none() || hung.any(|f| Some(f.pid) == taskbar_pid) {
        ExplorerAction::Restart
    } else {
        ExplorerAction::Kill
    })
}

/// フォルダーの窓を持つプロセスから, タスクバーを除いたPIDの一覧を作る.
pub fn explorer_folder_pids(pids: impl IntoIterator<Item = u32>, taskbar_pid: u32) -> Vec<u32> {
    let mut pids: Vec<_> = pids.into_iter().filter(|&pid| pid != taskbar_pid).collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

/// `items`が返した一覧に, 並び順に沿ってエクスプローラーの行を挿し込む.
pub fn add_explorer(
    items: &mut Vec<Item>,
    folders: &[ExplorerFolder],
    taskbar_pid: Option<u32>,
    taskbar_hung: bool,
    path: String,
    describe: impl FnOnce(&str) -> Option<String>,
) {
    let Some(action) = explorer_action(folders, taskbar_pid, taskbar_hung) else { return };
    let name = display_name(EXPLORER_EXE, &path, describe);
    let mut item = Item::new(Kind::Process, name, action.subtitle(folders.len()), action.target());
    item.args = path;
    item.keys.push(EXPLORER_EXE.into());
    item.keys.extend(folders.iter().map(|f| f.title.clone()));
    let key = sort_key(&item);
    let index = items.partition_point(|it| sort_key(it) < key);
    items.insert(index, item);
}

// Windowsの中心のプロセスは出さない(終了するとWindowsが止まる).
const SYSTEM: &[&str] = &[
    "system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "svchost.exe", "fontdrvhost.exe", "dwm.exe",
    "memory compression", "secure system", "lsaiso.exe", "sihost.exe", "ctfmon.exe", EXPLORER_EXE, "conhost.exe", "msmpeng.exe", "audiodg.exe",
];

#[derive(Default)]
struct Group {
    exe: String,
    path: String,
    pids: Vec<String>,
    titles: Vec<String>,
}

/// targetにPIDの列, argsにexeのパス, dataにプロセスの数を入れる.
pub fn items(procs: Vec<Proc>, wins: Vec<WinInfo>, own: u32, mut describe: impl FnMut(&str) -> Option<String>) -> Vec<Item> {
    let mut groups: Vec<Group> = Vec::new();
    let mut by_exe = HashMap::new();
    let mut by_pid = HashMap::new();
    for p in procs {
        let exe = p.exe.to_lowercase();
        if p.pid <= 4 || p.pid == own || SYSTEM.contains(&exe.as_str()) {
            continue;
        }
        let index = *by_exe.entry(exe).or_insert_with(|| {
            let index = groups.len();
            groups.push(Group { exe: p.exe, ..Default::default() });
            index
        });
        let g = &mut groups[index];
        if g.path.is_empty() {
            g.path = p.path;
        }
        g.pids.push(p.pid.to_string());
        by_pid.insert(p.pid, index);
    }
    for w in wins {
        if let Some(&index) = by_pid.get(&w.pid) {
            groups[index].titles.push(w.title);
        }
    }

    let mut out: Vec<_> = groups
        .into_iter()
        .map(|g| {
            let count = g.pids.len();
            let (sub, _) = sub_line(&g.exe, count, &g.titles, None);
            let name = display_name(&g.exe, &g.path, &mut describe);
            let mut item = Item::new(Kind::Process, name, sub, g.pids.join(","));
            item.args = g.path;
            item.data = count as u64;
            item.keys.push(g.exe);
            item.keys.extend(g.titles);
            item
        })
        .collect();
    out.sort_by_cached_key(sort_key);
    out
}

/// 一覧に出したプロセスを終わらせる前に表示する2行目.
pub fn confirmation(item: &Item) -> Option<Cow<'static, str>> {
    if item.kind != Kind::Process || ExplorerAction::from_target(&item.target).is_some() {
        return None;
    }
    if item.data > 1 {
        return Some(format!("Press Enter again to end {} processes", item.data).into());
    }
    // keysの先頭はexe名で, そのあとに窓のタイトルが続く.
    (item.keys.len() == 1).then(|| "Press Enter again to end it".into())
}

/// 複数のプロセスを終わらせる行の右端に, 数も出す.
pub fn counted_tag(item: &Item) -> Option<String> {
    (item.kind == Kind::Process && item.data > 1).then(|| format!("kill {}", item.data))
}

fn display_name(exe: &str, path: &str, describe: impl FnOnce(&str) -> Option<String>) -> String {
    let description = if path.is_empty() { None } else { describe(path) };
    description.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| exe.to_string())
}

fn sort_key(it: &Item) -> (bool, String, String) {
    (it.keys.len() == 1, it.name.to_lowercase(), it.keys[0].to_lowercase())
}

/// 一致したタイトルを先頭に出す. 太字の範囲は文字単位で, 終端を含まない.
pub fn sub_line(exe: &str, count: usize, titles: &[String], hit: Option<&str>) -> (String, Option<(u32, u32)>) {
    let mut sub = exe.to_string();
    if count > 1 {
        sub.push_str(&format!(" ×{count}"));
    }
    sub.push_str(" · ");
    if titles.is_empty() {
        sub.push_str("No window");
        return (sub, None);
    }

    let matched = hit.filter(|&key| key != exe).and_then(|key| titles.iter().position(|title| title == key));
    let first = matched.unwrap_or(0);
    let start = sub.chars().count() as u32;
    sub.push_str(&titles[first]);
    let bold = matched.map(|_| (start, sub.chars().count() as u32));
    if titles.len() > 1 {
        let second = if first == 0 { 1 } else { 0 };
        sub.push_str(", ");
        sub.push_str(&titles[second]);
    }
    if titles.len() > 2 {
        sub.push_str(&format!(" +{}", titles.len() - 2));
    }
    (sub, bold)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, exe: &str, path: &str) -> Proc {
        Proc { pid, exe: exe.into(), path: path.into() }
    }

    fn win(pid: u32, title: &str) -> WinInfo {
        WinInfo { pid, title: title.into() }
    }

    fn folder(pid: u32, title: &str, hung: bool) -> ExplorerFolder {
        ExplorerFolder { pid, title: title.into(), hung }
    }

    #[test]
    fn explorer_targets_only_processes_in_its_own_session() {
        let entries = [
            (10, "explorer.exe".into()),
            (11, "explorer.exe".into()),
            (12, "explorer.exe".into()),
            (13, "other.exe".into()),
            (14, "EXPLORER.EXE".into()),
        ];
        let sessions = HashMap::from([(10, 1), (11, 2), (13, 1), (14, 1)]);
        assert_eq!(explorer_pids_in_session(&entries, 1, |pid| sessions.get(&pid).copied()), [10, 14]);
    }

    #[test]
    fn explorer_recovery_requires_a_taskbar_owned_by_a_new_process() {
        let restart_pids = [11];
        for taskbar_pid in [None, Some(10), Some(11)] {
            assert!(!explorer_taskbar_returned(taskbar_pid, Some(10), &restart_pids));
        }
        assert!(explorer_taskbar_returned(Some(12), Some(10), &restart_pids));
    }

    #[test]
    fn explorer_recovery_starts_only_when_the_original_taskbar_is_gone() {
        assert!(explorer_can_start(false, true));
        assert!(!explorer_can_start(false, false));
        assert!(!explorer_can_start(true, false));
        assert!(!explorer_can_start(true, true));
    }

    #[test]
    fn explorer_closes_responding_folder_windows() {
        let folders = [folder(10, "Documents", false), folder(11, "Pictures", false)];
        assert_eq!(explorer_action(&folders, Some(10), false), Some(ExplorerAction::Close));
        assert_eq!(explorer_action(&folders, None, false), Some(ExplorerAction::Close));
    }

    #[test]
    fn explorer_kills_folder_processes_excluding_taskbar() {
        let folders = [folder(10, "Documents", false), folder(11, "Pictures", true), folder(11, "Downloads", true), folder(12, "Music", false)];
        assert_eq!(explorer_action(&folders, Some(10), false), Some(ExplorerAction::Kill));
        assert_eq!(explorer_folder_pids(folders.iter().map(|f| f.pid), 10), [11, 12]);
    }

    #[test]
    fn explorer_restarts_when_a_hung_folder_shares_the_taskbar_process() {
        let folders = [folder(11, "Pictures", true), folder(10, "Documents", true)];
        assert_eq!(explorer_action(&folders, Some(10), false), Some(ExplorerAction::Restart));
    }

    #[test]
    fn explorer_restarts_with_a_hung_folder_and_unknown_taskbar_pid() {
        assert_eq!(explorer_action(&[folder(11, "Pictures", true)], None, false), Some(ExplorerAction::Restart));
    }

    #[test]
    fn explorer_restarts_when_taskbar_is_hung_even_without_folders() {
        assert_eq!(explorer_action(&[], Some(10), true), Some(ExplorerAction::Restart));
        assert_eq!(explorer_action(&[folder(11, "Pictures", false)], Some(10), true), Some(ExplorerAction::Restart));
    }

    #[test]
    fn explorer_omits_the_row_without_folders_or_a_hung_taskbar() {
        let mut rows = Vec::new();
        for taskbar_pid in [Some(10), None] {
            add_explorer(&mut rows, &[], taskbar_pid, false, r"C:\Windows\explorer.exe".into(), |_| unreachable!());
        }
        assert!(rows.is_empty());
    }

    #[test]
    fn explorer_close_subtitle_counts_one_or_two_folder_windows() {
        let folders = [folder(10, "Documents", false), folder(10, "Pictures", false)];
        for (count, subtitle) in [
            (1, "Closes 1 folder window · desktop and taskbar stay"),
            (2, "Closes 2 folder windows · desktop and taskbar stay"),
        ] {
            let mut rows = Vec::new();
            add_explorer(&mut rows, &folders[..count], Some(10), false, r"C:\Windows\explorer.exe".into(), |_| Some("エクスプローラー".into()));
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].sub, subtitle);
        }
    }

    #[test]
    fn explorer_sorts_with_windowed_apps_only_when_it_has_folder_windows() {
        for (folders, expected) in [
            (vec![folder(10, "", false)], ["Explorer", "Zulu", "Alpha"]),
            (vec![], ["Zulu", "Alpha", "Explorer"]),
        ] {
            let mut rows = items(vec![proc(5, "z.exe", "Zulu"), proc(6, "a.exe", "Alpha")], vec![win(5, "Window")], 42, |path| Some(path.into()));
            add_explorer(&mut rows, &folders, Some(10), true, r"C:\Windows\explorer.exe".into(), |_| Some("Explorer".into()));
            assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn groups_processes_with_and_without_windows_by_exe() {
        let rows = items(
            vec![proc(5, "EXCEL.EXE", ""), proc(6, "excel.exe", r"C:\Office\EXCEL.EXE")],
            vec![win(5, "見積.xlsx - Excel")],
            42,
            |path| {
                assert_eq!(path, r"C:\Office\EXCEL.EXE");
                Some("Microsoft Excel".into())
            },
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Microsoft Excel");
        assert_eq!(rows[0].sub, "EXCEL.EXE ×2 · 見積.xlsx - Excel");
        assert_eq!(rows[0].keys, ["EXCEL.EXE", "見積.xlsx - Excel"]);
        assert_eq!(rows[0].target, "5,6");
        assert_eq!(rows[0].data, 2);
        assert_eq!(rows[0].args, r"C:\Office\EXCEL.EXE");
    }

    #[test]
    fn confirms_multiple_processes_and_windowless_processes() {
        let mut rows = items(
            vec![proc(5, "multi.exe", ""), proc(6, "multi.exe", ""), proc(7, "background.exe", ""), proc(8, "single.exe", "")],
            vec![win(5, "First window"), win(6, "Second window"), win(8, "No window")],
            42,
            |_| None,
        );
        add_explorer(&mut rows, &[folder(10, "Documents", false), folder(11, "Pictures", false)], Some(10), false, String::new(), |_| None);

        for (exe, prompt, tag) in [
            ("multi.exe", Some("Press Enter again to end 2 processes"), Some("kill 2")),
            ("background.exe", Some("Press Enter again to end it"), None),
            ("single.exe", None, None),
            ("explorer.exe", None, None),
        ] {
            let item = rows.iter().find(|item| item.keys[0] == exe).unwrap();
            assert_eq!(confirmation(item).as_deref(), prompt, "{exe}");
            assert_eq!(counted_tag(item).as_deref(), tag, "{exe}");
        }
    }

    #[test]
    fn sorts_by_window_presence_then_display_name() {
        let rows = items(
            vec![proc(5, "a.exe", "Zulu"), proc(6, "z.exe", "alpha"), proc(7, "b.exe", "Bravo"), proc(8, "y.exe", "delta")],
            vec![win(5, "Zulu window"), win(6, "alpha window")],
            42,
            |path| Some(path.into()),
        );
        assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["alpha", "Zulu", "Bravo", "delta"]);
    }

    #[test]
    fn subtitle_counts_processes_and_extra_windows() {
        let titles = ["見積.xlsx - Excel".into(), "請求.xlsx - Excel".into(), "明細.xlsx - Excel".into()];
        assert_eq!(sub_line("EXCEL.EXE", 2, &titles, None), ("EXCEL.EXE ×2 · 見積.xlsx - Excel, 請求.xlsx - Excel +1".into(), None));
        assert_eq!(sub_line("Notepad.exe", 1, &["メモ.txt - メモ帳".into()], None), ("Notepad.exe · メモ.txt - メモ帳".into(), None));
        assert_eq!(sub_line("python.exe", 2, &[], None), ("python.exe ×2 · No window".into(), None));
    }

    #[test]
    fn falls_back_to_exe_when_description_or_path_is_missing() {
        let rows = items(
            vec![proc(5, "EXCEL.EXE", r"C:\EXCEL.EXE"), proc(6, "Notepad.exe", r"C:\Notepad.exe"), proc(7, "python.exe", "")],
            vec![],
            42,
            |path| match path {
                r"C:\EXCEL.EXE" => None,
                r"C:\Notepad.exe" => Some("  ".into()),
                _ => panic!("unexpected path: {path}"),
            },
        );
        assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["EXCEL.EXE", "Notepad.exe", "python.exe"]);
    }

    #[test]
    fn excludes_system_processes_and_own_pid_even_with_windows() {
        let rows = items(
            vec![proc(4, "other.exe", ""), proc(5, "LSASS.EXE", ""), proc(6, "Explorer.EXE", ""), proc(7, "Hikidashi.exe", ""), proc(8, "editor.exe", "")],
            vec![win(4, "System"), win(5, "LSASS"), win(6, "Explorer"), win(7, "Hikidashi"), win(9, "Exited app")],
            7,
            |_| None,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].sub, "editor.exe · No window");
    }

    #[test]
    fn moves_matching_title_to_front_and_marks_its_character_range() {
        let titles = ["見積.xlsx - Excel".into(), "請求.xlsx - Excel".into(), "📄明細.xlsx - Excel".into()];
        let (sub, range) = sub_line("EXCEL.EXE", 2, &titles, Some(&titles[2]));
        assert_eq!(sub, "EXCEL.EXE ×2 · 📄明細.xlsx - Excel, 見積.xlsx - Excel +1");
        let (start, end) = range.unwrap();
        assert_eq!(start, 15);
        assert_eq!(sub.chars().skip(start as usize).take((end - start) as usize).collect::<String>(), titles[2]);
    }
}
