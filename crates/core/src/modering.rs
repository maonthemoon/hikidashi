//! モードボタンの並び, 配置, 開く動きと, 設定の登録順(K84, K88).

use crate::config::Config;
use crate::help::{Keyword, KEYWORDS};
use crate::router::{Icon, Mode, Sym};

pub const MAX_MODE_BUTTONS: usize = 5;
pub const BUTTON_DIAMETER: f32 = 40.0;
pub const LABEL_HEIGHT: f32 = 18.0;
pub const LABEL_PADDING: f32 = 5.0;
pub const LABEL_GAP: f32 = 6.0;
const BUTTON_SPACING: f32 = 48.0;
const ARC_RADIUS: f32 = 300.0;
const ARC_OFFSET: f32 = 100.0;
const INSIDE_GAP: f32 = 8.0;

fn keyword(name: &str) -> Option<&'static Keyword> {
    KEYWORDS.iter().find(|entry| entry.key == name)
}

pub fn mode_keywords() -> &'static [Keyword] {
    &KEYWORDS
}

pub(crate) fn validate_buttons(names: &[String]) -> Result<(), String> {
    if names.len() > MAX_MODE_BUTTONS {
        return Err(format!("config.toml: mode_buttons can have up to {MAX_MODE_BUTTONS} modes"));
    }
    for (i, name) in names.iter().enumerate() {
        if keyword(name).is_none() {
            let keys = KEYWORDS[..KEYWORDS.len() - 1].iter().map(|entry| entry.key).collect::<Vec<_>>().join(", ");
            let last = KEYWORDS[KEYWORDS.len() - 1].key;
            return Err(format!("config.toml: mode_buttons has an unknown mode {name:?}. Use {keys} or {last}"));
        }
        if names[..i].contains(name) {
            return Err(format!("config.toml: mode_buttons has {name:?} twice"));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingKind {
    All,
    Mode(Mode),
    More,
}

impl RingKind {
    pub fn mode(self) -> Mode {
        match self {
            Self::All | Self::More => Mode::All,
            Self::Mode(mode) => mode,
        }
    }

    pub fn is_current(self, mode: Mode) -> bool {
        self != Self::More && self.mode() == mode
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RingKeyAction {
    Continue,
    Close,
    CloseEscape,
    ConsumeEscapeRepeat,
}

/// Escで閉じたあと, 同じ押下のリピートでランチャーまで隠れないようにする.
pub fn key_action(open: bool, escape: bool, repeating_dismissed_escape: bool) -> RingKeyAction {
    match (open, escape, repeating_dismissed_escape) {
        (_, true, true) => RingKeyAction::ConsumeEscapeRepeat,
        (true, true, false) => RingKeyAction::CloseEscape,
        (true, false, _) => RingKeyAction::Close,
        (false, _, _) => RingKeyAction::Continue,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RingItem {
    pub kind: RingKind,
    pub name: &'static str,
    pub icon: Icon,
}

/// キーワードを使える登録だけを, 登録順のままAllとMoreの間に挟む.
pub fn ring_items(cfg: &Config, box_found: bool, outlook_found: bool) -> Vec<RingItem> {
    let mut items = vec![RingItem { kind: RingKind::All, name: "All", icon: Icon::Symbol(Sym::Search) }];
    for entry in cfg.ui.mode_buttons.iter().filter_map(|name| keyword(name)) {
        if (entry.mode == Mode::Box && !box_found)
            || (entry.mode == Mode::Calendar && !outlook_found)
            || (entry.prefix)(&cfg.prefix).is_empty()
        {
            continue;
        }
        items.push(RingItem { kind: RingKind::Mode(entry.mode), name: entry.name, icon: entry.icon.clone() });
    }
    items.push(RingItem { kind: RingKind::More, name: "More", icon: Icon::Symbol(Sym::Help) });
    items
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn contains(self, point: Point) -> bool {
        point.x >= self.left && point.x < self.right && point.y >= self.top && point.y < self.bottom
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Arc,
    Inside,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelSide {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub placement: Placement,
    /// 上から順に並べたボタンの中心(画面の座標).
    pub centers: Vec<Point>,
    /// すべてのボタンで名前の札を置く側.
    pub label_side: LabelSide,
    /// 円弧と名前の札が収まるために, ランチャーの左に必要な幅(px).
    pub arc_need: f32,
}

pub struct LabelWidths {
    pub normal: f32,
    pub bold: f32,
}

impl LabelWidths {
    pub fn widest(&self) -> f32 {
        self.normal.max(self.bold)
    }
}

/// 名前の札の範囲. hoverでボタンが大きくなっても札の位置は保つ.
pub fn label_rect(center: Point, name_width: f32, scale: f32, side: LabelSide) -> Rect {
    let width = name_width + 2.0 * LABEL_PADDING * scale;
    let gap = (BUTTON_DIAMETER / 2.0 + LABEL_GAP) * scale;
    let left = match side {
        LabelSide::Left => center.x - gap - width,
        LabelSide::Right => center.x + gap,
    };
    let half_height = LABEL_HEIGHT * scale / 2.0;
    Rect { left, top: center.y - half_height, right: left + width, bottom: center.y + half_height }
}

pub fn button_hit(point: Point, center: Point, radius: f32, label: Rect) -> bool {
    let (dx, dy) = (point.x - center.x, point.y - center.y);
    dx * dx + dy * dy <= radius * radius || label.contains(point)
}

/// 名前の幅をボタン1個につき1つ渡す. 幅と入力欄の高さは拡大後のpx.
pub fn layout(mark: Rect, name_widths: &[f32], scale: f32, work_area: Rect, window: Rect, input_height: f32) -> Layout {
    let mid = (name_widths.len() as f32 - 1.0) / 2.0;
    let mark_x = (mark.left + mark.right) / 2.0;
    let mark_y = (mark.top + mark.bottom) / 2.0;
    let radius = ARC_RADIUS * scale;
    let spacing = BUTTON_SPACING * scale;
    let half_button = BUTTON_DIAMETER * scale / 2.0;
    let mut centers: Vec<Point> = (0..name_widths.len())
        .map(|i| {
            let offset = (spacing / radius) * (mid - i as f32);
            // 角度πからの差で計算すると, 真ん中のボタンは印と同じ高さになる.
            Point {
                x: mark_x - ARC_OFFSET * scale + radius * (1.0 - offset.cos()),
                y: mark_y - radius * offset.sin(),
            }
        })
        .collect();

    let arc_left = centers.iter().zip(name_widths)
        .map(|(&center, &width)| label_rect(center, width, scale, LabelSide::Left).left)
        .fold(f32::INFINITY, f32::min);
    let arc_need = (window.left - arc_left).max(0.0);
    if arc_left < work_area.left {
        let input_bottom = window.top + input_height;
        let first_top = input_bottom + INSIDE_GAP * scale;
        let last_bottom = first_top + (name_widths.len() - 1) as f32 * spacing + 2.0 * half_button;
        let first_top = (first_top + (work_area.bottom - last_bottom).min(0.0)).max(input_bottom);
        for (i, center) in centers.iter_mut().enumerate() {
            *center = Point { x: mark.left + half_button, y: first_top + half_button + i as f32 * spacing };
        }
        return Layout { placement: Placement::Inside, centers, label_side: LabelSide::Right, arc_need };
    }

    // 名前の札は中心の高さに置く. ボタンより低いので, 上下の端はボタンで決まる.
    if let (Some(first), Some(last)) = (centers.first(), centers.last()) {
        let top_shift = work_area.top - (first.y - half_button);
        let bottom_shift = work_area.bottom - (last.y + half_button);
        let shift = top_shift.max(bottom_shift.min(0.0));
        for center in &mut centers {
            center.y += shift;
        }
    }
    Layout { placement: Placement::Arc, centers, label_side: LabelSide::Left, arc_need }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pop {
    /// 印の中心からボタンの中心まで進む割合. 行き過ぎる間は1より大きい.
    pub travel: f32,
    pub scale: f32,
    pub opacity: f32,
}

/// 開き始めからの秒数を0.2秒で割った値を渡す. 各ボタンは20msずつ遅れて始まる.
pub fn pop(progress: f32, i: usize) -> Pop {
    let progress = (progress - i as f32 * (20.0 / 200.0)).clamp(0.0, 1.0);
    let travel = if progress <= 0.0 || progress >= 1.0 {
        progress
    } else {
        // cubic-bezier(.2,.8,.3,1.15)のxがprogressになるtを探し, 同じtでyを求める.
        let curve = |t: f32, a, b| {
            let u = 1.0 - t;
            3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
        };
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..16 {
            let t = (low + high) / 2.0;
            if curve(t, 0.2, 0.3) < progress {
                low = t;
            } else {
                high = t;
            }
        }
        curve((low + high) / 2.0, 0.8, 1.15)
    };
    Pop { travel, scale: 0.25 + 0.75 * travel, opacity: travel.clamp(0.0, 1.0) }
}

/// 空いた枠があり, まだ登録していないモードなら末尾に足す.
pub fn add_mode(names: &mut Vec<String>, name: &str) -> bool {
    if names.len() >= MAX_MODE_BUTTONS || keyword(name).is_none() || names.iter().any(|other| other == name) {
        return false;
    }
    names.push(name.to_string());
    true
}

/// 指定した枠を, ほかの枠にないモードに変える.
pub fn replace_mode(names: &mut [String], index: usize, name: &str) -> bool {
    if index >= names.len() || keyword(name).is_none() || names.iter().any(|other| other == name) {
        return false;
    }
    names[index] = name.to_string();
    true
}

pub fn remove_mode(names: &mut Vec<String>, index: usize) -> bool {
    if index >= names.len() {
        return false;
    }
    names.remove(index);
    true
}

/// 移動前のto番目の直前に入れる. toが枠の数と同じなら末尾に移す.
pub fn move_mode(names: &mut [String], from: usize, to: usize) -> bool {
    if from >= names.len() || to > names.len() {
        return false;
    }
    if to < from {
        names[to..=from].rotate_right(1);
    } else if to > from + 1 {
        names[from..to].rotate_left(1);
    } else {
        return false;
    }
    true
}

/// 一覧の高さを5行に分け, 各行の上端と一覧の下端を求める.
pub fn slot_boundary(height: i32, row: usize) -> i32 {
    (i64::from(height) * row as i64 / MAX_MODE_BUTTONS as i64) as i32
}

/// 一覧の左上からの座標(px).
pub fn slot_at(x: i32, y: i32, width: i32, height: i32) -> Option<usize> {
    if x < 0 || x >= width || y < 0 || y >= height {
        return None;
    }
    (0..MAX_MODE_BUTTONS).find(|&row| y < slot_boundary(height, row + 1))
}

pub fn slot_remove_hit(x: i32, y: i32, width: i32, height: i32, remove_width: i32, count: usize) -> bool {
    x >= width - remove_width && slot_at(x, y, width, height).is_some_and(|row| row < count)
}

pub fn slot_drag_started(start: (i32, i32), point: (i32, i32), threshold: (u32, u32)) -> bool {
    start.0.abs_diff(point.0) >= threshold.0 || start.1.abs_diff(point.1) >= threshold.1
}

/// 各枠の中心を境に, その枠の前か後ろに入れる. 空の枠はどれも末尾を指す.
pub fn slot_drop_index(y: i32, height: i32, count: usize) -> usize {
    (0..count).find(|&row| {
        let top = slot_boundary(height, row);
        let bottom = slot_boundary(height, row + 1);
        y < bottom - (bottom - top) / 2
    }).unwrap_or(count)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotChoice {
    Available,
    Current,
    Used,
}

pub fn slot_choices(names: &[String], slot: usize) -> [SlotChoice; KEYWORDS.len()] {
    std::array::from_fn(|i| {
        match names.iter().position(|name| name == KEYWORDS[i].key) {
            Some(at) if at == slot => SlotChoice::Current,
            Some(_) => SlotChoice::Used,
            None => SlotChoice::Available,
        }
    })
}

pub fn slot_initial_choice(choices: &[SlotChoice]) -> Option<usize> {
    choices.iter().position(|choice| *choice == SlotChoice::Current)
        .or_else(|| choices.iter().position(|choice| *choice == SlotChoice::Available))
}

/// 既にほかの枠で使っている項目を飛ばし, 端まで来たら反対の端から探す.
pub fn slot_next_choice(choices: &[SlotChoice], selected: usize, direction: i32) -> usize {
    (1..choices.len())
        .map(|step| (selected as i32 + step as i32 * direction).rem_euclid(choices.len() as i32) as usize)
        .find(|&i| choices[i] != SlotChoice::Used)
        .unwrap_or(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;

    fn kinds(cfg: &Config, box_found: bool) -> Vec<RingKind> {
        ring_items(cfg, box_found, true).into_iter().map(|item| item.kind).collect()
    }

    #[test]
    fn ring_items_follow_the_registration_order() {
        let cfg = Config::parse("[ui]\nmode_buttons = ['calc', 'file', 'box', 'kill']\n").unwrap();
        assert_eq!(kinds(&cfg, true), [
            RingKind::All, RingKind::Mode(Mode::Calc), RingKind::Mode(Mode::File),
            RingKind::Mode(Mode::Box), RingKind::Mode(Mode::Kill), RingKind::More,
        ]);
    }

    #[test]
    fn ring_items_skip_disabled_keywords_and_missing_box() {
        let mut cfg = Config::parse("[prefix]\nfile = ''\n[ui]\nmode_buttons = ['box', 'file', 'calc']\n").unwrap();
        assert_eq!(kinds(&cfg, true), [RingKind::All, RingKind::Mode(Mode::Box), RingKind::Mode(Mode::Calc), RingKind::More]);
        assert_eq!(kinds(&cfg, false), [RingKind::All, RingKind::Mode(Mode::Calc), RingKind::More]);
        cfg.ui.mode_buttons.clear();
        assert_eq!(kinds(&cfg, true), [RingKind::All, RingKind::More]);
    }

    #[test]
    fn default_ring_hides_calendar_without_outlook() {
        let cfg = Config::default();
        let names: Vec<_> = ring_items(&cfg, false, false).into_iter().map(|item| item.name).collect();
        assert_eq!(names, ["All", "Files and folders", "Calculator", "ChatGPT", "More"]);
        assert!(ring_items(&cfg, false, true).iter().any(|item| item.name == "Calendar"));
        assert!(cfg.ui.mode_buttons.iter().any(|name| name == "calendar"));
    }

    #[test]
    fn more_returns_to_all_without_marking_more_current() {
        assert_eq!(RingKind::More.mode(), Mode::All);
        assert!(RingKind::All.is_current(Mode::All));
        assert!(!RingKind::More.is_current(Mode::All));
        assert!(!RingKind::All.is_current(Mode::Calc));
        assert!(RingKind::Mode(Mode::Calc).is_current(Mode::Calc));
    }

    #[test]
    fn escape_closes_only_the_ring_until_pressed_again() {
        assert_eq!(key_action(true, true, false), RingKeyAction::CloseEscape);
        assert_eq!(key_action(false, true, true), RingKeyAction::ConsumeEscapeRepeat);
        assert_eq!(key_action(false, true, false), RingKeyAction::Continue);
        assert_eq!(key_action(true, false, false), RingKeyAction::Close);
        assert_eq!(key_action(false, false, false), RingKeyAction::Continue);
    }

    #[test]
    fn ring_names_and_icons_match_the_help_rows() {
        let mut cfg = Config::default();
        let none = Catalog::new(vec![]);
        let help = crate::help::rows(&cfg, &crate::help::HelpSources { system: &none, apps: &none, commands: &none }, vec![], "");
        for keyword in &KEYWORDS {
            cfg.ui.mode_buttons = vec![keyword.key.to_string()];
            let items = ring_items(&cfg, true, true);
            assert_eq!(items[0].icon, Icon::Symbol(Sym::Search));
            assert_eq!(items[2].icon, Icon::Symbol(Sym::Help));
            let prefix = format!("{} ", (keyword.prefix)(&cfg.prefix));
            let row = help.iter().find(|row| row.tag == "keyword" && row.action == crate::router::Action::Fill(prefix.clone())).unwrap();
            assert_eq!(items[1].name, row.name);
            assert_eq!(items[1].icon, row.icon);
        }
    }

    const WORK_AREA: Rect = Rect { left: 0.0, top: 0.0, right: 1366.0, bottom: 768.0 };
    const WINDOW: Rect = Rect { left: 480.0, top: 334.0, right: 1100.0, bottom: 725.0 };
    const MARK: Rect = Rect { left: 486.0, top: 344.0, right: 514.0, bottom: 376.0 };

    fn near(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
    }

    #[test]
    fn arc_coordinates_scale_with_dpi() {
        for scale in [1.0, 1.5] {
            let layout = layout(MARK, &[60.0 * scale; 7], scale, WORK_AREA, WINDOW, 52.0 * scale);
            assert_eq!(layout.placement, Placement::Arc);
            assert_eq!(layout.label_side, LabelSide::Left);
            assert_eq!(layout.centers[3], Point { x: 500.0 - 100.0 * scale, y: 360.0 });
            for (i, point) in layout.centers.iter().enumerate() {
                let angle = std::f32::consts::PI + 0.16 * (3.0 - i as f32);
                near(point.x, 500.0 + (200.0 + 300.0 * angle.cos()) * scale);
                near(point.y, 360.0 + 300.0 * angle.sin() * scale);
            }
            assert_eq!((layout.centers[3].y - layout.centers[2].y).round(), 48.0 * scale);
        }
    }

    #[test]
    fn arc_shifts_as_a_whole_at_the_top_and_bottom() {
        let widths = [60.0; 7];
        let normal = layout(MARK, &widths, 1.0, WORK_AREA, WINDOW, 52.0);
        for (work_area, index, edge) in [
            (Rect { top: 300.0, ..WORK_AREA }, 0, 320.0),
            (Rect { bottom: 450.0, ..WORK_AREA }, 6, 430.0),
        ] {
            let shifted = layout(MARK, &widths, 1.0, work_area, WINDOW, 52.0);
            assert_eq!(shifted.placement, Placement::Arc);
            near(shifted.centers[index].y, edge);
            let shift = edge - normal.centers[index].y;
            for (a, b) in normal.centers.iter().zip(&shifted.centers) {
                near(b.x, a.x);
                near(b.y, a.y + shift);
            }
        }
    }

    #[test]
    fn a_label_past_the_left_edge_places_the_buttons_inside() {
        let mark = Rect { left: 286.0, right: 314.0, ..MARK };
        let window = Rect { left: 280.0, ..WINDOW };
        let labels = [135.0; 3];
        let arc = layout(mark, &labels, 1.0, WORK_AREA, window, 52.0);
        assert_eq!(arc.placement, Placement::Arc);
        assert_eq!(arc.arc_need, 251.0);
        let inside = layout(mark, &labels, 1.5, WORK_AREA, window, 78.0);
        assert_eq!(inside.placement, Placement::Inside);
        assert_eq!(inside.arc_need, 319.0);
        assert_eq!(inside.label_side, LabelSide::Right);
        assert_eq!(inside.centers, [
            Point { x: 316.0, y: 454.0 }, Point { x: 316.0, y: 526.0 }, Point { x: 316.0, y: 598.0 },
        ]);
    }

    #[test]
    fn a_hover_label_past_the_left_edge_places_the_buttons_inside() {
        let mark = Rect { left: 186.0, right: 214.0, ..MARK };
        let window = Rect { left: 180.0, ..WINDOW };
        let names = LabelWidths { normal: 64.0, bold: 65.0 };
        let arc = layout(mark, &[0.0, names.normal, 0.0], 1.0, WORK_AREA, window, 52.0);
        assert_eq!(arc.placement, Placement::Arc);
        assert_eq!(label_rect(arc.centers[1], names.normal, 1.0, arc.label_side).left, 0.0);
        assert_eq!(label_rect(arc.centers[1], names.widest(), 1.0, arc.label_side).left, -1.0);
        let inside = layout(mark, &[0.0, names.widest(), 0.0], 1.0, WORK_AREA, window, 52.0);
        assert_eq!(inside.placement, Placement::Inside);
        assert_eq!(inside.arc_need, 181.0);
        let normal_is_wider = LabelWidths { normal: 65.0, bold: 64.0 };
        assert_eq!(normal_is_wider.widest(), names.widest());
    }

    #[test]
    fn button_hits_the_circle_and_its_label_but_passes_through_the_gap() {
        let center = Point { x: 100.0, y: 100.0 };
        for (side, label_left, gap_x) in [(LabelSide::Left, 14.0, 77.0), (LabelSide::Right, 126.0, 123.0)] {
            let label = label_rect(center, 50.0, 1.0, side);
            assert_eq!(label, Rect { left: label_left, top: 91.0, right: label_left + 60.0, bottom: 109.0 });
            assert!(button_hit(center, center, 20.0, label));
            assert!(button_hit(Point { x: label_left + 10.0, y: 100.0 }, center, 20.0, label));
            assert!(!button_hit(Point { x: gap_x, y: 100.0 }, center, 20.0, label));
            assert!(!button_hit(Point { x: 119.0, y: 119.0 }, center, 20.0, label));
            assert!(button_hit(Point { x: 121.0, y: 100.0 }, center, 22.0, label));
        }
    }

    #[test]
    fn inside_shifts_up_only_as_far_as_the_input_bottom() {
        let mark = Rect { left: 6.0, right: 34.0, ..MARK };
        let window = Rect { left: 0.0, ..WINDOW };
        for (bottom, first_center) in [(525.0, 409.0), (506.0, 406.0)] {
            let work_area = Rect { bottom, ..WORK_AREA };
            let inside = layout(mark, &[0.0; 3], 1.0, work_area, window, 52.0);
            assert_eq!(inside.placement, Placement::Inside);
            assert_eq!(inside.centers[0], Point { x: 26.0, y: first_center });
        }
    }

    #[test]
    fn pop_staggers_and_overshoots_before_settling() {
        let start = Pop { travel: 0.0, scale: 0.25, opacity: 0.0 };
        assert_eq!(pop(0.0, 0), start);
        assert_eq!(pop(0.1, 1), start);
        let first = pop(0.2, 0);
        let second = pop(0.2, 1);
        assert!(first.travel > second.travel && second.travel > 0.0);
        assert!(first.scale > second.scale && second.scale > 0.25);
        assert!(first.opacity > second.opacity && second.opacity > 0.0);
        assert!(pop(0.8, 0).travel > 1.0);
        assert_eq!(pop(0.8, 0).opacity, 1.0);
        assert_eq!(pop(1.2, 1), Pop { travel: 1.0, scale: 1.0, opacity: 1.0 });
    }

    #[test]
    fn add_appends_only_a_known_mode_when_there_is_space() {
        let mut names = ["file", "box", "calc", "chatgpt"].map(String::from).to_vec();
        assert!(!add_mode(&mut names, "file"));
        assert!(!add_mode(&mut names, "foo"));
        assert!(add_mode(&mut names, "calendar"));
        assert!(!add_mode(&mut names, "wsl"));
        assert_eq!(names, ["file", "box", "calc", "chatgpt", "calendar"]);
    }

    #[test]
    fn replace_keeps_the_slot_and_rejects_duplicates() {
        let mut names = ["file", "box", "calc"].map(String::from);
        assert!(!replace_mode(&mut names, 1, "file"));
        assert!(!replace_mode(&mut names, 1, "foo"));
        assert!(!replace_mode(&mut names, 3, "kill"));
        assert!(replace_mode(&mut names, 1, "kill"));
        assert_eq!(names, ["file", "kill", "calc"]);
    }

    #[test]
    fn remove_closes_the_gap() {
        let mut names = ["file", "box", "calc"].map(String::from).to_vec();
        assert!(!remove_mode(&mut names, 3));
        assert!(remove_mode(&mut names, 1));
        assert_eq!(names, ["file", "calc"]);
    }

    #[test]
    fn move_inserts_before_the_original_target() {
        let mut names = ["file", "box", "calc", "kill"].map(String::from);
        assert!(move_mode(&mut names, 0, 3));
        assert_eq!(names, ["box", "calc", "file", "kill"]);
        assert!(move_mode(&mut names, 2, 0));
        assert_eq!(names, ["file", "box", "calc", "kill"]);
        assert!(!move_mode(&mut names, 0, 0));
        assert!(!move_mode(&mut names, 0, 1));
        assert!(!move_mode(&mut names, 0, 5));
        assert!(move_mode(&mut names, 0, 4));
        assert_eq!(names, ["box", "calc", "kill", "file"]);
    }

    #[test]
    fn slot_hit_testing_covers_all_rows_and_the_remove_area() {
        for row_height in [36, 54] {
            let height = row_height * 5;
            assert_eq!(slot_at(0, 0, 200, height), Some(0));
            assert_eq!(slot_at(199, row_height * 2, 200, height), Some(2));
            assert_eq!(slot_at(0, height - 1, 200, height), Some(4));
            assert_eq!(slot_at(0, height, 200, height), None);
            assert_eq!(slot_at(-1, 0, 200, height), None);
            assert_eq!(slot_at(0, -1, 200, height), None);
            assert_eq!(slot_at(200, 0, 200, height), None);
            assert!(slot_remove_hit(168, row_height, 200, height, 32, 2));
            assert!(!slot_remove_hit(167, row_height, 200, height, 32, 2));
            assert!(!slot_remove_hit(199, row_height * 2, 200, height, 32, 2));
        }
    }

    #[test]
    fn slot_hit_testing_covers_rows_when_dpi_rounds_the_total_height() {
        let height = 198; // 106dpiでの一覧の高さ.
        let bounds = [0, 39, 79, 118, 158, height];
        for (row, edges) in bounds.windows(2).enumerate() {
            assert_eq!(slot_boundary(height, row), edges[0]);
            assert_eq!(slot_at(0, edges[0], 200, height), Some(row));
            assert_eq!(slot_at(0, edges[1] - 1, 200, height), Some(row));
        }
        assert_eq!(slot_boundary(height, MAX_MODE_BUTTONS), height);
        assert!(slot_remove_hit(199, 197, 200, height, 32, 5));
        assert_eq!(slot_at(0, height, 200, height), None);
        assert_eq!(slot_drop_index(177, height, 5), 4);
        assert_eq!(slot_drop_index(178, height, 5), 5);
    }

    #[test]
    fn slot_drag_uses_the_threshold_of_each_axis() {
        let start = (10, 20);
        assert!(!slot_drag_started(start, (8, 22), (4, 4)));
        assert!(slot_drag_started(start, (14, 20), (4, 4)));
        assert!(slot_drag_started(start, (10, 16), (4, 4)));
        assert!(!slot_drag_started(start, (15, 23), (6, 4)));
        assert!(slot_drag_started(start, (16, 23), (6, 4)));
        assert!(slot_drag_started(start, (15, 24), (6, 4)));
    }

    #[test]
    fn slot_drop_inserts_at_row_midpoints() {
        assert_eq!(slot_drop_index(-10, 180, 5), 0);
        assert_eq!(slot_drop_index(17, 180, 5), 0);
        assert_eq!(slot_drop_index(18, 180, 5), 1);
        assert_eq!(slot_drop_index(53, 180, 5), 1);
        assert_eq!(slot_drop_index(54, 180, 5), 2);
        assert_eq!(slot_drop_index(162, 180, 5), 5);
        assert_eq!(slot_drop_index(162, 180, 2), 2);
        assert_eq!(slot_drop_index(20, 205, 5), 0);
        assert_eq!(slot_drop_index(21, 205, 5), 1);
    }

    #[test]
    fn slot_menu_starts_on_current_or_first_available_and_skips_other_slots() {
        let names = ["file", "box", "calc", "chatgpt", "calendar"].map(String::from);
        let choices = slot_choices(&names, 2);
        let calc = slot_initial_choice(&choices).unwrap();
        assert_eq!(KEYWORDS[calc].key, "calc");
        assert_eq!(choices[calc], SlotChoice::Current);
        assert_eq!(choices[5], SlotChoice::Used);
        assert_eq!(KEYWORDS[slot_next_choice(&choices, calc, -1)].key, "clipboard");
        assert_eq!(KEYWORDS[slot_next_choice(&choices, calc, 1)].key, "snapshot");

        let choices = slot_choices(&names[..4], 4);
        let first = slot_initial_choice(&choices).unwrap();
        assert_eq!(KEYWORDS[first].key, "app");
        assert_eq!(KEYWORDS[slot_next_choice(&choices, first, 1)].key, "bookmark");
        assert_eq!(KEYWORDS[slot_next_choice(&choices, first, -1)].key, "calendar");
    }

    #[test]
    fn slot_edits_round_trip_to_config_and_preserve_launcher_order() {
        let mut cfg = Config::default();
        let names = &mut cfg.ui.mode_buttons;
        let choices = slot_choices(names, 2);
        let clipboard = slot_next_choice(&choices, slot_initial_choice(&choices).unwrap(), -1);
        assert!(replace_mode(names, 2, KEYWORDS[clipboard].key));
        assert_eq!(names, &["file", "box", "clipboard", "chatgpt", "calendar"]);

        let to = slot_drop_index(10, 180, names.len());
        assert!(move_mode(names, 4, to));
        assert_eq!(names, &["calendar", "file", "box", "clipboard", "chatgpt"]);
        assert!(remove_mode(names, slot_at(190, 54, 200, 180).unwrap()));
        assert_eq!(names, &["calendar", "box", "clipboard", "chatgpt"]);

        let choices = slot_choices(names, 4);
        let apps = slot_initial_choice(&choices).unwrap();
        assert!(add_mode(names, KEYWORDS[apps].key));
        let saved = crate::config::to_toml(&cfg);
        assert!(saved.contains("mode_buttons = ['calendar', 'box', 'clipboard', 'chatgpt', 'app']"));
        let read = Config::parse(&saved).unwrap();
        let names: Vec<_> = ring_items(&read, false, true).iter().map(|item| item.name).collect();
        assert_eq!(names, ["All", "Calendar", "Clipboard history", "ChatGPT", "Apps", "More"]);
    }
}
