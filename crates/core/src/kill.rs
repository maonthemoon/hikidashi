//! killの一覧をexeごとに作る.

use crate::catalog::{Item, Kind};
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

// Windowsの中心のプロセスは出さない(終了するとWindowsが止まる).
const SYSTEM: &[&str] = &[
    "system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "svchost.exe", "fontdrvhost.exe", "dwm.exe",
    "memory compression", "secure system", "lsaiso.exe", "sihost.exe", "ctfmon.exe", "explorer.exe", "conhost.exe", "msmpeng.exe", "audiodg.exe",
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
            let description = if g.path.is_empty() { None } else { describe(&g.path) };
            let name = description.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| g.exe.clone());
            let mut item = Item::new(Kind::Process, name, sub, g.pids.join(","));
            item.args = g.path;
            item.data = count as u64;
            item.keys.push(g.exe);
            item.keys.extend(g.titles);
            item
        })
        .collect();
    out.sort_by_cached_key(|it| (it.keys.len() == 1, it.name.to_lowercase(), it.keys[0].to_lowercase()));
    out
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
