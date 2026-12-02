//! Outlookの予定(`cal `, K62). 読むのと開くのは画面の側(アプリ)がCOMで行い,
//! ここは予定の持ち方, 絞り込み, 並べ方, 行の文字(日時と長さの書き方)だけ.
//!
//! 時刻は「現地時間をUTCとみなしたUNIX秒」(以下, 現地の秒)で持つ. OutlookのStartとEndは現地時間で来るので,
//! そのまま秒にすれば夏時間の切り替わりをまたいでもずれない. 今の時刻はUTCのUNIX秒と, 現地時間とUTCの差(秒)で受け取る.

use crate::fuzzy::lower_str;
use crate::router::{Action, Icon, Row, MAX_ROWS};
use serde::{Deserialize, Serialize};

/// 何も打っていないときに出す過去の日数と, Outlookから読む前後の日数
const LIST_PAST_DAYS: i64 = 7;
const READ_DAYS: i64 = 14;
/// 読む件数の上限
pub const MAX_EVENTS: usize = 500;
/// 右端の文字
const TAG: &str = "Outlook";
const DAY: i64 = 86_400;

/// 予定の1件
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub subject: String,
    pub location: String,
    /// 始まりと終わり(現地の秒)
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
    /// Outlookで開くときの鍵. 繰り返しの予定では, どの回も同じ(シリーズの)ID
    pub entry_id: String,
}

/// 前回Outlookから読んだ予定(`calendar.json`)
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    /// 読み終えた時刻(UTCのUNIX秒)
    pub read_at: u64,
    pub events: Vec<Event>,
}

impl Cache {
    pub fn from_json(bytes: &[u8]) -> serde_json::Result<Self> {
        // PowerShellやメモ帳で書いたUTF-8ファイルではBOMが付くことがある
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
    }

    pub fn to_json(&self) -> serde_json::Result<Vec<u8>> {
        serde_json::to_vec(self)
    }
}

/// 今の現地の秒
pub fn local_now(now: u64, tz: i64) -> i64 {
    now as i64 + tz
}

/// 現地の秒の日(1970-01-01からの日数)
fn day_of(t: i64) -> i64 {
    t.div_euclid(DAY)
}

/// UNIX日から(年, 月, 日)
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 現地の秒から(年, 月, 日, 時, 分)
pub fn parts(t: i64) -> (i64, u32, u32, u32, u32) {
    let (y, m, d) = civil(day_of(t));
    let s = t.rem_euclid(DAY);
    (y, m, d, (s / 3600) as u32, ((s % 3600) / 60) as u32)
}

/// OLEの日時(1899-12-30からの日数. 現地時間)を現地の秒にする
pub fn from_ole_date(d: f64) -> i64 {
    ((d - 25_569.0) * DAY as f64).round() as i64
}

fn window(now: u64, tz: i64, past_days: i64) -> (i64, i64) {
    let today = day_of(local_now(now, tz));
    ((today - past_days) * DAY, (today + READ_DAYS + 1) * DAY)
}

/// 読む範囲(現地の秒): 今日の14日前の0時から15日後の0時まで
pub fn read_window(now: u64, tz: i64) -> (i64, i64) {
    window(now, tz, READ_DAYS)
}

/// 範囲は終端を含まない. 長さが0の予定は始まりの時刻で判定する.
pub fn overlaps(e: &Event, from: i64, to: i64) -> bool {
    e.start < to && (e.end > from || e.start >= from)
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// 曜日(英語の3文字). 1970-01-01は木曜日
fn weekday(day: i64) -> &'static str {
    WEEKDAYS[(day + 4).rem_euclid(7) as usize]
}

/// `11/28 (Fri)`
fn date_label(day: i64) -> String {
    let (_, m, d) = civil(day);
    format!("{m}/{d} ({})", weekday(day))
}

/// 日の書き方: `Yesterday`, `Today`, `Tomorrow`, それ以外は過去なら`Mon 11/30`, 未来なら`12/4 (Fri)`
pub fn day_label(start: i64, now: u64, tz: i64) -> String {
    let (d, today) = (day_of(start), day_of(local_now(now, tz)));
    if d == today {
        "Today".into()
    } else if d == today + 1 {
        "Tomorrow".into()
    } else if d == today - 1 {
        "Yesterday".into()
    } else if d < today {
        let (_, m, day) = civil(d);
        format!("{} {m}/{day}", weekday(d))
    } else {
        date_label(d)
    }
}

/// `10:00`(時は0を付けない)
fn hm(t: i64) -> String {
    let (_, _, _, h, m) = parts(t);
    format!("{h}:{m:02}")
}

/// 長さ: 60分までは`30 min`, `60 min`. それより長ければ`1 h 30 min`, `2 h`. 0以下ならNone
pub fn duration_label(secs: i64) -> Option<String> {
    let min = secs / 60;
    if min <= 0 {
        return None;
    }
    if min <= 60 {
        return Some(format!("{min} min"));
    }
    let (h, m) = (min / 60, min % 60);
    Some(if m == 0 { format!("{h} h") } else { format!("{h} h {m} min") })
}

/// 1行目: `10:00 定例`, 終日なら`All day 定例`
pub fn first_line(e: &Event) -> String {
    let when = if e.all_day { "All day".to_string() } else { hm(e.start) };
    let subject = e.subject.trim();
    if subject.is_empty() {
        when
    } else {
        format!("{when} {subject}")
    }
}

/// 2行目: `Today · 会議室A · 60 min`. 場所がなければ省き, 終日なら長さを省く
pub fn second_line(e: &Event, now: u64, tz: i64) -> String {
    let mut v = vec![day_label(e.start, now, tz)];
    let loc = e.location.trim();
    if !loc.is_empty() {
        v.push(loc.to_string());
    }
    if !e.all_day {
        if let Some(d) = duration_label(e.end.saturating_sub(e.start)) {
            v.push(d);
        }
    }
    v.join(" · ")
}

/// コピーする1行: `11/28 (Fri) 10:00-11:00 定例 @ 会議室A`. 終日なら`11/28 (Fri) All day 定例`
pub fn copy_line(e: &Event) -> String {
    let when = if e.all_day { "All day".to_string() } else { format!("{}-{}", hm(e.start), hm(e.end)) };
    let mut s = format!("{} {when}", date_label(day_of(e.start)));
    let subject = e.subject.trim();
    if !subject.is_empty() {
        s.push(' ');
        s.push_str(subject);
    }
    let loc = e.location.trim();
    if !loc.is_empty() {
        s.push_str(" @ ");
        s.push_str(loc);
    }
    s
}

/// 始まる順(同じなら件名の順)に並べる
fn sort(v: &mut [&Event]) {
    v.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.subject.cmp(&b.subject)));
}

/// 絞り込み. 何も打っていなければ, 7日前から14日後までにかかる予定.
/// 語を打ったら, 件名と場所に語が全部含まれるもの(大文字小文字と全角半角の英数字は区別しない)を, 読んだ範囲から全部(終わったものも含む).
/// どちらも始まる順に最大`MAX_ROWS`件.
pub fn filter<'a>(events: &'a [Event], query: &str, now: u64, tz: i64) -> Vec<&'a Event> {
    let words: Vec<String> = query.split_whitespace().map(lower_str).collect();
    let (from, to) = if words.is_empty() {
        window(now, tz, LIST_PAST_DAYS)
    } else {
        read_window(now, tz)
    };
    let mut v: Vec<&Event> = events
        .iter()
        .filter(|e| overlaps(e, from, to))
        .filter(|e| {
            if words.is_empty() {
                return true;
            }
            let hay = lower_str(&format!("{}\n{}", e.subject, e.location));
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect();
    sort(&mut v);
    v.truncate(MAX_ROWS);
    v
}

fn row(name: String, sub: String, tag: &'static str, action: Action) -> Row {
    Row { name, sub, sub_bold: vec![], sub_full_path: None, tag, positions: vec![], action, learn_key: None, warn: false, icon: Icon::Calendar, score: 0, parts: Default::default() }
}

/// 何もしない行(`Enter`を押しても何も起きない)
fn note_row(name: &str, sub: &str, warn: bool) -> Row {
    let mut r = row(name.into(), sub.into(), "", Action::Copy(String::new()));
    r.warn = warn;
    r
}

/// `cal `のあとの語で絞った行. 何も打っていないのに1件もなければ, そう書いた1行
pub fn rows(events: &[Event], query: &str, now: u64, tz: i64) -> Vec<Row> {
    let v = filter(events, query, now, tz);
    if v.is_empty() && query.trim().is_empty() {
        return vec![note_row("No appointments in the past 7 days or the next 14 days", "", false)];
    }
    let now_local = local_now(now, tz);
    v.into_iter()
        .map(|e| {
            row(first_line(e), second_line(e, now, tz), TAG, Action::Appointment {
                entry_id: e.entry_id.clone(),
                start: e.start,
                ended: e.end < now_local,
                copy: copy_line(e),
            })
        })
        .collect()
}

/// 検索語のない一覧を開くときの(先頭に見せる行, 選ぶ行)
pub fn initial_position(rows: &[Row], now: u64, tz: i64, visible_rows: usize) -> (usize, usize) {
    let today = day_of(local_now(now, tz)) * DAY;
    let selected = rows.iter().position(|r| matches!(r.action, Action::Appointment { ended: false, .. }))
        .unwrap_or_else(|| rows.len().saturating_sub(1));
    let top = rows.iter().position(|r| matches!(r.action, Action::Appointment { start, .. } if start >= today))
        .unwrap_or(selected);
    let top = if selected < top {
        selected
    } else if selected >= top.saturating_add(visible_rows) {
        selected + 1 - visible_rows.max(1)
    } else {
        top
    };
    (top, selected)
}

/// 初めて読んでいる間の1行
pub fn reading_row() -> Row {
    note_row("Reading Outlook…", "", false)
}

/// 読めなかったときの1行. `reason`は理由の短い文
pub fn error_row(reason: &str) -> Row {
    note_row("Outlook is not available", reason, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;
    /// 2026-11-27(金)の0時(現地の秒)
    const D: i64 = 20_784 * DAY;
    const JST: i64 = 9 * H;
    /// 2026-12-02(水)の0時(現地の秒)と13:20(UTCのUNIX秒)
    const WED: i64 = D + 5 * DAY;
    const WED_NOW: u64 = (WED + 13 * H + 20 * 60 - JST) as u64;

    /// 現地の2026-11-27 10:30のときの, UTCのUNIX秒
    fn now() -> u64 {
        (D + 10 * H + 30 * 60 - JST) as u64
    }

    fn ev(subject: &str, location: &str, start: i64, mins: i64) -> Event {
        Event { subject: subject.into(), location: location.into(), start, end: start + mins * 60, all_day: false, entry_id: format!("id-{subject}") }
    }

    fn all_day(subject: &str, day: i64) -> Event {
        Event { subject: subject.into(), location: String::new(), start: day, end: day + DAY, all_day: true, entry_id: format!("id-{subject}") }
    }

    #[test]
    fn dates() {
        assert_eq!(civil(20_784), (2026, 11, 27));
        assert_eq!(weekday(20_784), "Fri");
        assert_eq!(parts(D + 9 * H + 5 * 60), (2026, 11, 27, 9, 5));
        // 2026-11-27 0:00 = OLEの46353
        assert_eq!(from_ole_date(46_353.0), D);
        assert_eq!(from_ole_date(46_353.0 + 10.5 / 24.0), D + 10 * H + 30 * 60);
        assert_eq!(read_window(WED_NOW, JST), (WED - 14 * DAY, WED + 15 * DAY));
    }

    #[test]
    fn day_labels() {
        assert_eq!(day_label(D + 23 * H, now(), JST), "Today");
        assert_eq!(day_label(D + DAY, now(), JST), "Tomorrow");
        assert_eq!(day_label(D + 2 * DAY + H, now(), JST), "11/29 (Sun)");
        assert_eq!(day_label(WED - DAY, WED_NOW, JST), "Yesterday");
        assert_eq!(day_label(WED - 2 * DAY, WED_NOW, JST), "Mon 11/30");
        // UTCでは同じ時刻でも, 現地の日で決める(UTCの11/27 20:00は現地の11/28 5:00)
        let utc_evening = (D + 20 * H) as u64;
        assert_eq!(day_label(D + DAY + 6 * H, utc_evening, JST), "Today");
        assert_eq!(day_label(D + DAY + 6 * H, utc_evening, 0), "Tomorrow");
    }

    #[test]
    fn durations() {
        assert_eq!(duration_label(0), None);
        assert_eq!(duration_label(30 * 60).as_deref(), Some("30 min"));
        assert_eq!(duration_label(60 * 60).as_deref(), Some("60 min"));
        assert_eq!(duration_label(90 * 60).as_deref(), Some("1 h 30 min"));
        assert_eq!(duration_label(120 * 60).as_deref(), Some("2 h"));
    }

    #[test]
    fn lines() {
        let e = ev("定例", "会議室A", D + 10 * H, 60);
        assert_eq!(first_line(&e), "10:00 定例");
        assert_eq!(second_line(&e, now(), JST), "Today · 会議室A · 60 min");
        assert_eq!(copy_line(&e), "11/27 (Fri) 10:00-11:00 定例 @ 会議室A");
        let e = ev("朝会", "", D + DAY + 9 * H, 15);
        assert_eq!(first_line(&e), "9:00 朝会");
        assert_eq!(second_line(&e, now(), JST), "Tomorrow · 15 min");
        assert_eq!(copy_line(&e), "11/28 (Sat) 9:00-9:15 朝会");
        let e = all_day("休み", D + 3 * DAY);
        assert_eq!(first_line(&e), "All day 休み");
        assert_eq!(second_line(&e, now(), JST), "11/30 (Mon)");
        assert_eq!(copy_line(&e), "11/30 (Mon) All day 休み");
    }

    #[test]
    fn list_includes_ended_and_overlapping_appointments() {
        let events = vec![
            ev("last minute", "", WED + 15 * DAY - 60, 30),
            ev("too late", "", WED + 15 * DAY, 30),
            ev("8 days ago", "", WED - 8 * DAY, 30),
            ev("in 10 days", "", WED + 10 * DAY, 30),
            ev("too early", "", WED - 7 * DAY - 120, 1),
            ev("ends at the boundary", "", WED - 7 * DAY - 60, 1),
            ev("starts earlier", "", WED - 7 * DAY - 60, 2),
            ev("instant at the boundary", "", WED - 7 * DAY, 0),
            ev("ended", "", WED + 9 * H, 60),
            ev("now", "", WED + 13 * H, 60),
        ];
        let names: Vec<&str> = filter(&events, "", WED_NOW, JST).iter().map(|e| e.subject.as_str()).collect();
        assert_eq!(names, ["starts earlier", "instant at the boundary", "ended", "now", "in 10 days", "last minute"]);
        let r = rows(&events, "  ", WED_NOW, JST);
        assert_eq!(r.len(), 6);
        assert!(matches!(r[2].action, Action::Appointment { ended: true, .. }));
        assert_eq!(r[3].name, "13:00 now");
        assert_eq!(r[3].tag, "Outlook");
        assert_eq!(r[3].icon, Icon::Calendar);
        assert_eq!(r[3].action, Action::Appointment {
            entry_id: "id-now".into(), start: WED + 13 * H, ended: false, copy: "12/2 (Wed) 13:00-14:00 now".into(),
        });
    }

    #[test]
    fn list_caps_at_max_rows() {
        let events: Vec<Event> = (0..MAX_ROWS + 1).map(|i| ev(&format!("e{i:03}"), "", WED + DAY + i as i64 * 600, 10)).collect();
        assert_eq!(rows(&events[..40], "", WED_NOW, JST).len(), 40);
        let v = filter(&events, "", WED_NOW, JST);
        assert_eq!(v.len(), MAX_ROWS);
        assert_eq!(v[0].subject, "e000");
    }

    #[test]
    fn search_subject_and_location() {
        let events = vec![
            ev("定例 Design", "会議室A", D + 2 * DAY, 60),
            ev("past design review", "Room B", D - 10 * DAY, 30),
            ev("lunch", "会議室A", D + 12 * H, 60),
        ];
        let names = |q: &str| -> Vec<String> { filter(&events, q, now(), JST).iter().map(|e| e.subject.clone()).collect() };
        // 終わったものも出し, 始まる順
        assert_eq!(names("design"), ["past design review", "定例 Design"]);
        // 全角の英字も, 大文字小文字も区別しない
        assert_eq!(names("ＤＥＳＩＧＮ　定例"), ["定例 Design"]);
        assert_eq!(names("会議室a"), ["lunch", "定例 Design"]);
        assert_eq!(names("room design"), ["past design review"]);
        assert!(names("zzz").is_empty());
        // 合うものがなければ空(何もしない行は出さない)
        assert!(rows(&events, "zzz", now(), JST).is_empty());
    }

    #[test]
    fn search_includes_the_full_read_window() {
        let events = [
            ev("match before", "", WED - 14 * DAY - 120, 1),
            ev("match past", "", WED - 14 * DAY, 0),
            ev("match future", "", WED + 15 * DAY - 60, 30),
            ev("match after", "", WED + 15 * DAY, 30),
        ];
        let names: Vec<&str> = filter(&events, "match", WED_NOW, JST).iter().map(|e| e.subject.as_str()).collect();
        assert_eq!(names, ["match past", "match future"]);
    }

    #[test]
    fn initial_position_prefers_today_and_selects_the_ongoing_event() {
        let events = [
            ev("yesterday", "", WED - DAY + 9 * H, 60),
            ev("ended", "", WED + 9 * H, 60),
            ev("ongoing", "", WED + 13 * H, 60),
            ev("next", "", WED + 15 * H, 60),
        ];
        let position = |events: &[Event]| initial_position(&rows(events, "", WED_NOW, JST), WED_NOW, JST, crate::router::VISIBLE_ROWS);
        assert_eq!(position(&events[..]), (1, 2));
        assert_eq!(position(&events[..2]), (1, 1));
        assert_eq!(position(&events[..1]), (0, 0));
        assert_eq!(position(&[]), (0, 0));

        let tomorrow = ev("tomorrow", "", WED + DAY + 9 * H, 60);
        assert_eq!(position(&[events[0].clone(), tomorrow.clone()]), (1, 1));
        let overnight = ev("overnight", "", WED - H, 15 * 60);
        assert_eq!(position(&[overnight, tomorrow]), (0, 0));

        let ending_now = ev("ending now", "", WED + 13 * H, 20);
        assert_eq!(position(&[ending_now, events[3].clone()]), (0, 0));
    }

    #[test]
    fn initial_position_keeps_selected_appointment_visible() {
        let overnight = ev("overnight", "", WED - H, 15 * 60);
        let today: Vec<Event> = (0..10).map(|i| ev(&format!("ended {i}"), "", WED + i * 60, 1)).collect();
        let selected = ev("next", "", WED + DAY, 60);
        let mut events = vec![overnight.clone()];
        events.extend(today.iter().cloned());
        events.push(selected.clone());
        let listed = rows(&events, "", WED_NOW, JST);
        // 昨日から続く予定が選ばれる場合は, その行を先頭にする.
        assert_eq!(initial_position(&listed, WED_NOW, JST, 8), (0, 0));

        let rows = rows(&[today, vec![selected]].concat(), "", WED_NOW, JST);
        let (top, selected) = initial_position(&rows, WED_NOW, JST, 8);
        assert_eq!(selected, 10);
        assert_eq!(top, 3);
        assert!(selected >= top && selected < top + 8);
    }

    #[test]
    fn cache_reads_and_writes_calendar_json() {
        let json = br#"{"read_at":1796185200,"events":[{"subject":"Meeting","location":"Room A","start":1796217600,"end":1796221200,"all_day":false,"entry_id":"id-1"}]}"#;
        let cache = Cache::from_json(json).unwrap();
        assert_eq!(cache, Cache {
            read_at: 1_796_185_200,
            events: vec![Event {
                subject: "Meeting".into(), location: "Room A".into(), start: 1_796_217_600, end: 1_796_221_200,
                all_day: false, entry_id: "id-1".into(),
            }],
        });
        let value = |bytes: &[u8]| serde_json::from_slice::<serde_json::Value>(bytes).unwrap();
        assert_eq!(value(&cache.to_json().unwrap()), value(json));
        assert_eq!(Cache::from_json(&[b"\xef\xbb\xbf".as_slice(), json].concat()).unwrap(), cache);
        assert!(Cache::from_json(br#"{"read_at":1796185200,"events":[{}]}"#).is_err());
        assert!(Cache::from_json(br#"{"read_at":1796185200,"events":["#).is_err());
    }

    #[test]
    fn empty_and_status_rows() {
        let r = rows(&[], "", now(), JST);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "No appointments in the past 7 days or the next 14 days");
        assert_eq!(r[0].action, Action::Copy(String::new()));
        assert_eq!(reading_row().name, "Reading Outlook…");
        let e = error_row("Outlook is not installed");
        assert_eq!((e.name.as_str(), e.sub.as_str(), e.warn), ("Outlook is not available", "Outlook is not installed", true));
    }
}
