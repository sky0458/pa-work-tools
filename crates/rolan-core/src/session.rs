//! 面板交互状态（PRD §5.1.3、§5.1.5、§5.4、§5.7.4、§8.1）。
//!
//! 这里是**纯逻辑**：搜索态 / 排序态 / 锁定态 / 多选 / 键盘导航全部不依赖 UI 框架，
//! 因此可以在任何平台完整单测。GPUI 视图层只负责把这些状态画出来。

use std::collections::BTreeSet;

use crate::model::{Item, ItemKind, LinkState};
use crate::reorder::{GridMetrics, apply_move, apply_move_many};
use crate::search::{QueryMode, SearchHit};
use crate::textinput::SearchInput;

/// 面板当前的显示形态（PRD §8.1 界面清单）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelMode {
    /// 正常浏览当前分组
    Browse,
    /// 搜索态
    Search,
    /// 排序模式（长按 Alt 进入）
    Reorder,
    /// 锁定态：不渲染任何项目名称与图标
    Locked,
}

/// 面板可见性。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// 已隐藏（离屏预热后的默认状态）
    Hidden,
    /// 正在显示
    Visible,
    /// 贴边收起，只露出感应条
    Concealed,
}

/// 一次拖拽排序会话（PRD §5.1.3a：跟手 + 让位 + 占位符）。
#[derive(Debug, Clone, PartialEq)]
pub struct ReorderSession {
    /// 被拖动项在数据中的下标（多选时为锚点项）
    pub from: usize,
    /// 参与拖动的全部下标（升序）
    pub selection: Vec<usize>,
    /// 当前插入下标 `0..=count`
    pub to: usize,
    /// 鼠标按下时的位置
    pub start_point: (f32, f32),
    /// 当前鼠标位置
    pub current_point: (f32, f32),
    /// 是否已越过启动阈值（避免误触）
    pub started: bool,
}

impl ReorderSession {
    /// 越过多少像素才算真的开始拖动。
    pub const DRAG_THRESHOLD: f32 = 4.0;

    pub fn new(from: usize, selection: Vec<usize>, point: (f32, f32)) -> Self {
        ReorderSession {
            from,
            selection,
            to: from,
            start_point: point,
            current_point: point,
            started: false,
        }
    }

    /// 更新鼠标位置，返回是否需要重绘。
    pub fn update(&mut self, point: (f32, f32), metrics: &GridMetrics, count: usize) -> bool {
        self.current_point = point;
        if !self.started {
            let dx = point.0 - self.start_point.0;
            let dy = point.1 - self.start_point.1;
            if (dx * dx + dy * dy).sqrt() < Self::DRAG_THRESHOLD {
                return false;
            }
            self.started = true;
        }
        let next = metrics.insertion_index(point, count);
        if next == self.to {
            return false;
        }
        self.to = next;
        true
    }

    /// 拖动中的项相对起点的位移（用于“跟手”绘制）。
    pub fn drag_offset(&self) -> (f32, f32) {
        (
            self.current_point.0 - self.start_point.0,
            self.current_point.1 - self.start_point.1,
        )
    }

    /// 是否是多选拖动。
    pub fn is_multi(&self) -> bool {
        self.selection.len() > 1
    }
}

/// 框选会话（PRD §5.1.3c）。
#[derive(Debug, Clone, PartialEq)]
pub struct MarqueeSession {
    pub start_point: (f32, f32),
    pub current_point: (f32, f32),
    /// 按下时已有的选中集合（Ctrl 加选时保留）
    pub base: BTreeSet<usize>,
}

/// 首次引导的三步（PRD §5.11.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    /// ① 选择呼出方式（热键 / 贴边）并当场试按
    Summon,
    /// ② 勾选导入已安装应用（含 UWP）
    Import,
    /// ③ 完成（提示托盘图标位置 + 数据目录）
    Done,
}

impl OnboardingStep {
    /// 全部步骤，按顺序。
    pub const ALL: &'static [OnboardingStep] = &[
        OnboardingStep::Summon,
        OnboardingStep::Import,
        OnboardingStep::Done,
    ];

    /// 第几步（从 1 开始）。
    pub fn number(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0) + 1
    }

    pub fn title(self) -> &'static str {
        match self {
            OnboardingStep::Summon => "选择呼出方式",
            OnboardingStep::Import => "导入已安装应用",
            OnboardingStep::Done => "完成",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            OnboardingStep::Summon => {
                "默认显示／隐藏热键是 Alt+Space；改过的组合以实际注册为准。\
                 若被系统或其他应用占用，可以选 Ctrl+Alt+Space 等新组合。"
            }
            OnboardingStep::Import => {
                "扫描开始菜单与商店应用（AppsFolder）建立索引。索引后直接搜索即可添加，\
                 不会静默把上百个应用塞进面板。"
            }
            OnboardingStep::Done => {
                "托盘图标在 Win11 上默认收进溢出区，建议把它拖到常显区。\
                 数据全部放在数据目录里，换机时整个拷走即可。"
            }
        }
    }

    /// 下一步；已是最后一步则返回 None。
    pub fn next(self) -> Option<OnboardingStep> {
        let index = Self::ALL.iter().position(|s| *s == self)?;
        Self::ALL.get(index + 1).copied()
    }

    /// 上一步；已是第一步则返回 None。
    pub fn previous(self) -> Option<OnboardingStep> {
        let index = Self::ALL.iter().position(|s| *s == self)?;
        index.checked_sub(1).and_then(|i| Self::ALL.get(i).copied())
    }
}

/// 右键菜单里的一条命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    Open,
    RunAsAdmin,
    RevealInExplorer,
    Rename,
    ChangeIcon,
    SetHotkey,
    MoveToGroup,
    CopyPath,
    Relocate,
    Delete,
}

impl MenuCommand {
    /// 针对某个项目应该显示哪些菜单项。
    pub fn menu_for(item: &Item) -> Vec<MenuCommand> {
        let mut out = vec![MenuCommand::Open];
        if matches!(item.kind, ItemKind::App | ItemKind::Script | ItemKind::File) {
            out.push(MenuCommand::RunAsAdmin);
        }
        if item.kind.is_filesystem() {
            out.push(MenuCommand::RevealInExplorer);
        }
        out.push(MenuCommand::Rename);
        out.push(MenuCommand::ChangeIcon);
        out.push(MenuCommand::SetHotkey);
        out.push(MenuCommand::MoveToGroup);
        out.push(MenuCommand::CopyPath);
        if item.link_state == LinkState::Broken {
            out.push(MenuCommand::Relocate);
        }
        out.push(MenuCommand::Delete);
        out
    }

    pub fn label(self) -> &'static str {
        use crate::l10n::s;
        match self {
            MenuCommand::Open => s::open(),
            MenuCommand::RunAsAdmin => s::run_as_admin(),
            MenuCommand::RevealInExplorer => s::reveal_in_explorer(),
            MenuCommand::Rename => s::rename(),
            MenuCommand::ChangeIcon => s::change_icon(),
            MenuCommand::SetHotkey => s::set_hotkey(),
            MenuCommand::MoveToGroup => s::move_to_group(),
            MenuCommand::CopyPath => s::copy_path(),
            MenuCommand::Relocate => s::relocate(),
            MenuCommand::Delete => s::delete(),
        }
    }

    pub fn is_destructive(self) -> bool {
        self == MenuCommand::Delete
    }
}

/// 全屏场景是否应该压制呼出（PRD §5.3.5）。
///
/// - `Overlay`（默认）：浮层覆盖，永不压制；
/// - `DoNotDisturb`：前台窗口占满整屏时不呼出。
///
/// 探测不到全屏状态时 `foreground_is_fullscreen` 传 false，即"允许呼出" ——
/// 宁可多弹一次也不要让面板彻底失灵。
pub fn should_suppress_summon(
    strategy: crate::model::FullscreenStrategy,
    foreground_is_fullscreen: bool,
) -> bool {
    strategy == crate::model::FullscreenStrategy::DoNotDisturb && foreground_is_fullscreen
}

/// 面板会话状态。
#[derive(Debug, Clone)]
pub struct PanelSession {
    pub visibility: Visibility,
    mode: PanelMode,
    /// 搜索输入框（含 `>` 前缀）。用 [`SearchInput`] 以支持中文输入法组字
    input: SearchInput,
    /// 搜索结果
    hits: Vec<SearchHit>,
    /// 搜索态 / 浏览态下的键盘游标
    cursor: usize,
    /// 组内多选（数据下标）
    selection: BTreeSet<usize>,
    /// 多选锚点，用于 Shift 范围选
    anchor: Option<usize>,
    /// 悬停项
    hovered: Option<usize>,
    pub reorder: Option<ReorderSession>,
    pub marquee: Option<MarqueeSession>,
    /// 隐藏前记录的前台窗口（PRD §5.3.1b 焦点归还）
    pub previous_foreground: Option<u64>,
    /// 本次显示期间是否启动过项目（决定是否归还焦点）
    pub launched_during_session: bool,
    /// 是否处于锁定态（PRD §5.7.4）
    locked: bool,
}

impl Default for PanelSession {
    fn default() -> Self {
        PanelSession {
            visibility: Visibility::Hidden,
            mode: PanelMode::Browse,
            input: SearchInput::default(),
            hits: Vec::new(),
            cursor: 0,
            selection: BTreeSet::new(),
            anchor: None,
            hovered: None,
            reorder: None,
            marquee: None,
            previous_foreground: None,
            launched_during_session: false,
            locked: false,
        }
    }
}

impl PanelSession {
    pub fn mode(&self) -> PanelMode {
        if self.locked {
            return PanelMode::Locked;
        }
        self.mode
    }

    pub fn is_visible(&self) -> bool {
        self.visibility == Visibility::Visible
    }

    pub fn query(&self) -> &str {
        self.input.text()
    }

    /// 搜索输入框模型（UI 的输入法处理器需要它）。
    pub fn input(&self) -> &SearchInput {
        &self.input
    }

    /// 可变引用，供 `EntityInputHandler` 直接转发平台事件。
    pub fn input_mut(&mut self) -> &mut SearchInput {
        &mut self.input
    }

    pub fn query_mode(&self) -> QueryMode {
        QueryMode::parse(self.input.text())
    }

    pub fn hits(&self) -> &[SearchHit] {
        &self.hits
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn hovered(&self) -> Option<usize> {
        self.hovered
    }

    pub fn selection(&self) -> Vec<usize> {
        self.selection.iter().copied().collect()
    }

    pub fn is_selected(&self, index: usize) -> bool {
        self.selection.contains(&index)
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    // ---------------- 显示 / 隐藏 ----------------

    /// 呼出面板。`lock_when_hidden` 为设置里的“隐藏时锁定”。
    pub fn show(&mut self, foreground: Option<u64>, lock_when_hidden: bool) {
        if self.visibility != Visibility::Visible {
            self.previous_foreground = foreground;
        }
        self.visibility = Visibility::Visible;
        self.launched_during_session = false;
        self.locked = lock_when_hidden;
    }

    /// Explicitly reactivating an already visible panel starts a fresh
    /// focus lease without resetting search, selection, pin or the unlock state.
    pub fn refocus_from(&mut self, foreground: u64) {
        if self.is_visible() {
            self.previous_foreground = Some(foreground);
            self.launched_during_session = false;
        }
    }

    /// 隐藏面板。返回需要归还焦点的窗口（PRD §5.3.1b）。
    ///
    /// 启动了项目就不归还（让新进程拿焦点）。
    pub fn hide(&mut self) -> Option<u64> {
        self.visibility = Visibility::Hidden;
        self.reset_transient();
        let restore = if self.launched_during_session {
            None
        } else {
            self.previous_foreground
        };
        self.previous_foreground = None;
        restore
    }

    /// 记录“本次显示期间启动过项目”。
    pub fn note_launch(&mut self) {
        self.launched_during_session = true;
    }

    /// 解锁（验证通过后调用）。
    pub fn unlock(&mut self) {
        self.locked = false;
    }

    /// 清掉搜索 / 排序 / 框选等临时状态。
    pub fn reset_transient(&mut self) {
        self.input.clear();
        self.hits.clear();
        self.cursor = 0;
        self.selection.clear();
        self.anchor = None;
        self.hovered = None;
        self.reorder = None;
        self.marquee = None;
        self.mode = PanelMode::Browse;
    }

    // ---------------- 搜索 ----------------

    /// 设置搜索输入内容，并给出新的结果集。
    pub fn set_query(&mut self, query: impl Into<String>, hits: Vec<SearchHit>) {
        let query = query.into();
        if query != self.input.text() {
            self.input = SearchInput::new(query);
        }
        self.hits = hits;
        self.cursor = 0;
        self.mode = if matches!(self.query_mode(), QueryMode::Empty) {
            PanelMode::Browse
        } else {
            PanelMode::Search
        };
    }

    /// 在搜索框追加字符（面板前台时直接键入进入搜索态，PRD §5.4.1）。
    pub fn push_char(&mut self, c: char) {
        self.input.insert_char(c);
    }

    /// 退格（按字符删除，不会切坏多字节字符）。
    pub fn backspace(&mut self) -> bool {
        self.input.backspace()
    }

    /// 清空搜索并回到浏览态。
    pub fn clear_query(&mut self) {
        self.input.clear();
        self.hits.clear();
        self.cursor = 0;
        self.mode = PanelMode::Browse;
    }

    /// ↑↓ 移动游标。`count` 为当前列表长度。
    pub fn move_cursor(&mut self, delta: isize, count: usize) -> bool {
        if count == 0 {
            self.cursor = 0;
            return false;
        }
        let next = (self.cursor as isize + delta).rem_euclid(count as isize) as usize;
        if next == self.cursor {
            return false;
        }
        self.cursor = next;
        true
    }

    /// Ctrl+1–9 直达（PRD §5.4.2）。返回目标下标。
    pub fn direct_index(digit: u32) -> Option<usize> {
        (1..=9).contains(&digit).then(|| digit as usize - 1)
    }

    /// 搜索态下 Enter 打开的目标。
    pub fn active_hit(&self) -> Option<&SearchHit> {
        self.hits.get(self.cursor)
    }

    // ---------------- 悬停 / 多选 ----------------

    pub fn set_hovered(&mut self, index: Option<usize>) -> bool {
        if self.hovered == index {
            return false;
        }
        self.hovered = index;
        true
    }

    /// 单击选中（清空其它选择）。
    pub fn select_only(&mut self, index: usize) {
        self.selection.clear();
        self.selection.insert(index);
        self.anchor = Some(index);
    }

    /// Ctrl 点选：切换单项。
    pub fn toggle_select(&mut self, index: usize) {
        if !self.selection.remove(&index) {
            self.selection.insert(index);
        }
        self.anchor = Some(index);
    }

    /// Shift 范围选。
    pub fn select_range_to(&mut self, index: usize) {
        let anchor = self.anchor.unwrap_or(index);
        let (lo, hi) = if anchor <= index {
            (anchor, index)
        } else {
            (index, anchor)
        };
        for i in lo..=hi {
            self.selection.insert(i);
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
        self.anchor = None;
    }

    /// 全选。
    pub fn select_all(&mut self, count: usize) {
        self.selection = (0..count).collect();
        self.anchor = Some(0);
    }

    // ---------------- 排序模式 ----------------

    /// 长按 Alt 进入 / 松开退出排序模式（PRD §5.1.3b）。
    pub fn set_reorder_mode(&mut self, active: bool) -> bool {
        // A key-up can be delivered after the view switched to search.
        // Ending a gesture must not reset an unrelated mode or its query.
        if !active && self.mode != PanelMode::Reorder {
            return self.reorder.take().is_some();
        }
        let target = if active {
            PanelMode::Reorder
        } else {
            PanelMode::Browse
        };
        if self.mode == target {
            return false;
        }
        // 搜索态下不进入排序模式
        if active && self.mode == PanelMode::Search {
            return false;
        }
        self.mode = target;
        if !active {
            self.reorder = None;
        }
        true
    }

    pub fn is_reordering(&self) -> bool {
        self.reorder.as_ref().is_some_and(|r| r.started)
    }

    /// 开始一次拖拽。多选时整组一起拖。
    pub fn begin_reorder(&mut self, index: usize, point: (f32, f32)) {
        let selection = if self.selection.contains(&index) && self.selection.len() > 1 {
            self.selection.iter().copied().collect()
        } else {
            vec![index]
        };
        self.reorder = Some(ReorderSession::new(index, selection, point));
    }

    /// 拖动中。
    pub fn update_reorder(&mut self, point: (f32, f32), metrics: &GridMetrics, count: usize) -> bool {
        match self.reorder.as_mut() {
            Some(session) => session.update(point, metrics, count),
            None => false,
        }
    }

    /// 结束拖动并把结果应用到数据上。返回是否真的改动了顺序。
    pub fn commit_reorder<T>(&mut self, items: &mut Vec<T>) -> bool {
        let Some(session) = self.reorder.take() else {
            return false;
        };
        if !session.started {
            return false;
        }
        if session.is_multi() {
            apply_move_many(items, &session.selection, session.to)
        } else {
            apply_move(items, session.from, session.to)
        }
    }

    /// 取消拖动。
    pub fn cancel_reorder(&mut self) {
        self.reorder = None;
    }

    // ---------------- 框选 ----------------

    pub fn begin_marquee(&mut self, point: (f32, f32), additive: bool) {
        let base = if additive {
            self.selection.clone()
        } else {
            BTreeSet::new()
        };
        self.marquee = Some(MarqueeSession {
            start_point: point,
            current_point: point,
            base,
        });
        if !additive {
            self.selection.clear();
        }
    }

    /// 更新框选并重算选中集合。
    pub fn update_marquee(&mut self, point: (f32, f32), metrics: &GridMetrics, count: usize) -> bool {
        let Some(session) = self.marquee.as_mut() else {
            return false;
        };
        session.current_point = point;
        let covered =
            crate::reorder::marquee_selection(metrics, session.start_point, point, count);
        let mut next: BTreeSet<usize> = session.base.clone();
        next.extend(covered);
        if next == self.selection {
            return false;
        }
        self.selection = next;
        true
    }

    pub fn end_marquee(&mut self) {
        self.marquee = None;
    }

    /// 框选矩形（用于绘制）。
    pub fn marquee_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let m = self.marquee.as_ref()?;
        let (x0, x1) = min_max(m.start_point.0, m.current_point.0);
        let (y0, y1) = min_max(m.start_point.1, m.current_point.1);
        Some((x0, y0, x1 - x0, y1 - y0))
    }
}

fn min_max(a: f32, b: f32) -> (f32, f32) {
    if a <= b { (a, b) } else { (b, a) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Id, LaunchOptions};
    use crate::search::{HitSource, MatchKind};

    fn metrics() -> GridMetrics {
        GridMetrics {
            cell_width: 80.0,
            cell_height: 88.0,
            gap_x: 8.0,
            gap_y: 8.0,
            padding_x: 12.0,
            padding_y: 12.0,
            columns: 4,
        }
    }

    fn item(kind: ItemKind) -> crate::model::Item {
        crate::model::Item::new("测试", kind, r"C:\test.exe")
    }

    fn hit(name: &str) -> SearchHit {
        SearchHit {
            item_id: Id::new(),
            group_id: None,
            name: name.into(),
            subtitle: String::new(),
            kind: ItemKind::App,
            source: HitSource::Panel,
            match_kind: MatchKind::NamePrefix,
            score: 100,
        }
    }

    #[test]
    fn refocusing_a_visible_panel_updates_the_return_target_without_discarding_input() {
        let mut s = PanelSession::default();
        s.show(Some(1), true);
        s.unlock();
        s.set_query("ready", vec![]);
        s.note_launch();
        s.refocus_from(2);
        assert_eq!(s.query(), "ready");
        assert!(!s.is_locked());
        assert_eq!(s.hide(), Some(2));
        s.refocus_from(3);
        assert_eq!(s.hide(), None, "a hidden panel cannot own a new foreground lease");
    }

    #[test]
    fn onboarding_has_exactly_three_ordered_steps() {
        // PRD §5.11.1：首次引导 3 步
        assert_eq!(OnboardingStep::ALL.len(), 3);
        assert_eq!(OnboardingStep::Summon.number(), 1);
        assert_eq!(OnboardingStep::Import.number(), 2);
        assert_eq!(OnboardingStep::Done.number(), 3);
    }


    #[test]
    fn onboarding_navigation_is_bounded() {
        assert_eq!(OnboardingStep::Summon.previous(), None);
        assert_eq!(
            OnboardingStep::Summon.next(),
            Some(OnboardingStep::Import)
        );
        assert_eq!(
            OnboardingStep::Import.previous(),
            Some(OnboardingStep::Summon)
        );
        assert_eq!(OnboardingStep::Import.next(), Some(OnboardingStep::Done));
        assert_eq!(OnboardingStep::Done.next(), None);
    }


    #[test]
    fn every_onboarding_step_has_title_and_hint() {
        for step in OnboardingStep::ALL {
            assert!(!step.title().is_empty(), "{step:?}");
            assert!(!step.hint().is_empty(), "{step:?}");
        }
        // 第 1 步必须提到默认呼出键，第 3 步必须提到托盘与数据目录
        assert!(OnboardingStep::Summon.hint().contains("Alt+Space"));
        assert!(OnboardingStep::Done.hint().contains("托盘"));
        assert!(OnboardingStep::Done.hint().contains("数据目录"));
    }


    #[test]
    fn onboarding_import_step_promises_no_silent_bulk_import() {
        // PRD §5.2.2c：列表勾选后导入，不静默全量导入
        assert!(OnboardingStep::Import.hint().contains("不会静默"));
    }


    #[test]
    fn context_menu_for_exe_includes_admin_and_reveal() {
        let menu = MenuCommand::menu_for(&item(ItemKind::App));
        assert!(menu.contains(&MenuCommand::Open));
        assert!(menu.contains(&MenuCommand::RunAsAdmin));
        assert!(menu.contains(&MenuCommand::RevealInExplorer));
        assert!(menu.contains(&MenuCommand::Delete));
        assert!(!menu.contains(&MenuCommand::Relocate), "未断链不显示重新定位");
    }


    #[test]
    fn context_menu_for_url_has_no_admin_or_reveal() {
        let url = Item::new("站点", ItemKind::Url, "https://example.com");
        let menu = MenuCommand::menu_for(&url);
        assert!(!menu.contains(&MenuCommand::RunAsAdmin));
        assert!(!menu.contains(&MenuCommand::RevealInExplorer));
        assert!(menu.contains(&MenuCommand::CopyPath));
    }


    #[test]
    fn broken_item_offers_relocate() {
        let mut broken = item(ItemKind::File);
        broken.link_state = LinkState::Broken;
        assert!(MenuCommand::menu_for(&broken).contains(&MenuCommand::Relocate));
    }


    #[test]
    fn only_delete_is_destructive() {
        for command in MenuCommand::menu_for(&item(ItemKind::App)) {
            assert_eq!(command.is_destructive(), command == MenuCommand::Delete);
        }
    }


    #[test]
    fn every_menu_command_has_a_label() {
        let all = [
            MenuCommand::Open,
            MenuCommand::RunAsAdmin,
            MenuCommand::RevealInExplorer,
            MenuCommand::Rename,
            MenuCommand::ChangeIcon,
            MenuCommand::SetHotkey,
            MenuCommand::MoveToGroup,
            MenuCommand::CopyPath,
            MenuCommand::Relocate,
            MenuCommand::Delete,
        ];
        for command in all {
            assert!(!command.label().is_empty(), "{command:?}");
        }
    }


    #[test]
    fn default_launch_options_are_untouched_by_menu_construction() {
        let plain = item(ItemKind::App);
        assert_eq!(plain.launch, LaunchOptions::default());
        let _ = MenuCommand::menu_for(&plain);
        assert_eq!(plain.launch, LaunchOptions::default());
    }


    #[test]
    fn fullscreen_strategy_gates_summoning() {
        use crate::model::FullscreenStrategy;
        // 默认策略：全屏时也照样浮层覆盖
        assert!(!should_suppress_summon(FullscreenStrategy::Overlay, true));
        assert!(!should_suppress_summon(FullscreenStrategy::Overlay, false));
        // 不打扰：只有前台真是全屏才压制
        assert!(should_suppress_summon(FullscreenStrategy::DoNotDisturb, true));
        assert!(!should_suppress_summon(
            FullscreenStrategy::DoNotDisturb,
            false
        ));
    }

    #[test]
    fn default_fullscreen_strategy_never_suppresses() {
        // 防止把默认值改成 DoNotDisturb 而没人注意
        let settings = crate::model::Settings::default();
        assert!(!should_suppress_summon(
            settings.summon.fullscreen_strategy,
            true
        ));
    }

    #[test]
    fn starts_hidden_in_browse_mode() {
        let s = PanelSession::default();
        assert_eq!(s.visibility, Visibility::Hidden);
        assert_eq!(s.mode(), PanelMode::Browse);
        assert!(!s.is_visible());
    }

    #[test]
    fn show_records_foreground_and_hide_returns_it() {
        // PRD §5.3.1b：ESC 关闭后焦点回到原窗口
        let mut s = PanelSession::default();
        s.show(Some(0xABCD), false);
        assert!(s.is_visible());
        assert_eq!(s.hide(), Some(0xABCD));
        assert_eq!(s.visibility, Visibility::Hidden);
    }

    #[test]
    fn launching_an_item_suppresses_focus_restore() {
        // 启动了项目则不归还焦点（让新进程拿焦点）
        let mut s = PanelSession::default();
        s.show(Some(0x1234), false);
        s.note_launch();
        assert_eq!(s.hide(), None);
    }

    #[test]
    fn repeated_show_does_not_overwrite_recorded_foreground() {
        let mut s = PanelSession::default();
        s.show(Some(1), false);
        s.show(Some(2), false);
        assert_eq!(s.hide(), Some(1));
    }

    #[test]
    fn lock_when_hidden_puts_panel_in_locked_mode() {
        // PRD §5.7.4：锁定态不渲染任何项目名称与图标
        let mut s = PanelSession::default();
        s.show(None, true);
        assert!(s.is_locked());
        assert_eq!(s.mode(), PanelMode::Locked);
        s.unlock();
        assert_eq!(s.mode(), PanelMode::Browse);
    }

    #[test]
    fn typing_enters_search_mode_and_clearing_leaves_it() {
        let mut s = PanelSession::default();
        s.show(None, false);
        s.push_char('w');
        s.push_char('x');
        s.set_query("wx", vec![hit("微信")]);
        assert_eq!(s.mode(), PanelMode::Search);
        assert_eq!(s.query(), "wx");
        assert_eq!(s.hits().len(), 1);

        assert!(s.backspace());
        s.set_query("w", vec![hit("微信")]);
        assert_eq!(s.mode(), PanelMode::Search);

        s.clear_query();
        assert_eq!(s.mode(), PanelMode::Browse);
        assert!(s.hits().is_empty());
    }

    #[test]
    fn ime_composition_keeps_search_mode_and_query_in_sync() {
        // 中文输入法组字期间，query() 必须实时反映屏幕上的文本
        let mut s = PanelSession::default();
        s.show(None, false);
        s.input_mut().replace_and_mark(None, "wx", Some(2..2));
        assert_eq!(s.query(), "wx");
        assert!(s.input().is_composing());
        s.set_query(s.query().to_string(), vec![hit("微信")]);
        assert_eq!(s.mode(), PanelMode::Search);

        s.input_mut().replace(None, "微信");
        assert_eq!(s.query(), "微信");
        assert!(!s.input().is_composing());
    }

    #[test]
    fn backspace_on_chinese_query_removes_whole_character() {
        let mut s = PanelSession::default();
        s.set_query("微信", vec![]);
        assert!(s.backspace());
        assert_eq!(s.query(), "微");
    }

    #[test]
    fn command_mode_is_detected_from_query() {
        let mut s = PanelSession::default();
        s.set_query(">ipconfig /all", vec![]);
        assert_eq!(
            s.query_mode(),
            QueryMode::Command("ipconfig /all".to_string())
        );
        assert_eq!(s.mode(), PanelMode::Search);
    }

    #[test]
    fn cursor_wraps_and_active_hit_follows() {
        let mut s = PanelSession::default();
        s.set_query("t", vec![hit("A"), hit("B"), hit("C")]);
        assert_eq!(s.active_hit().unwrap().name, "A");
        assert!(s.move_cursor(1, 3));
        assert_eq!(s.active_hit().unwrap().name, "B");
        assert!(s.move_cursor(-1, 3));
        assert_eq!(s.cursor(), 0);
        assert!(s.move_cursor(-1, 3));
        assert_eq!(s.cursor(), 2, "应回绕到最后一项");
        assert!(!s.move_cursor(1, 0), "空列表不移动");
    }

    #[test]
    fn direct_index_covers_one_to_nine() {
        assert_eq!(PanelSession::direct_index(1), Some(0));
        assert_eq!(PanelSession::direct_index(9), Some(8));
        assert_eq!(PanelSession::direct_index(0), None);
        assert_eq!(PanelSession::direct_index(10), None);
    }

    #[test]
    fn selection_supports_click_ctrl_and_shift() {
        let mut s = PanelSession::default();
        s.select_only(3);
        assert_eq!(s.selection(), vec![3]);
        s.toggle_select(5);
        assert_eq!(s.selection(), vec![3, 5]);
        s.toggle_select(5);
        assert_eq!(s.selection(), vec![3]);
        s.select_only(2);
        s.select_range_to(5);
        assert_eq!(s.selection(), vec![2, 3, 4, 5]);
        s.clear_selection();
        assert!(s.selection().is_empty());
        s.select_all(3);
        assert_eq!(s.selection(), vec![0, 1, 2]);
    }

    #[test]
    fn shift_range_works_backwards() {
        let mut s = PanelSession::default();
        s.select_only(5);
        s.select_range_to(2);
        assert_eq!(s.selection(), vec![2, 3, 4, 5]);
    }

    #[test]
    fn hover_change_reports_repaint_need() {
        let mut s = PanelSession::default();
        assert!(s.set_hovered(Some(1)));
        assert!(!s.set_hovered(Some(1)));
        assert!(s.set_hovered(None));
    }

    #[test]
    fn reorder_mode_toggles_but_not_from_search() {
        let mut s = PanelSession::default();
        assert!(s.set_reorder_mode(true));
        assert_eq!(s.mode(), PanelMode::Reorder);
        assert!(s.set_reorder_mode(false));
        assert_eq!(s.mode(), PanelMode::Browse);

        s.set_query("x", vec![hit("A")]);
        assert!(!s.set_reorder_mode(true), "搜索态不应进入排序模式");
        assert!(!s.set_reorder_mode(false), "延迟 Alt 抬起不得结束搜索");
        assert_eq!(s.mode(), PanelMode::Search);
    }

    #[test]
    fn drag_below_threshold_does_not_start() {
        let mut s = PanelSession::default();
        let m = metrics();
        s.begin_reorder(0, (20.0, 20.0));
        assert!(!s.update_reorder((21.0, 21.0), &m, 8));
        assert!(!s.is_reordering());
        let mut items = vec!['a', 'b', 'c'];
        assert!(!s.commit_reorder(&mut items), "未越过阈值不应改动数据");
        assert_eq!(items, vec!['a', 'b', 'c']);
    }

    #[test]
    fn single_drag_commits_new_order() {
        let mut s = PanelSession::default();
        let m = metrics();
        let mut items = vec!['a', 'b', 'c', 'd'];
        s.begin_reorder(0, (20.0, 20.0));
        // 拖到第 3 格（下标 2）右半边 → 插入下标 3
        s.update_reorder((240.0, 20.0), &m, items.len());
        assert!(s.is_reordering());
        assert!(s.commit_reorder(&mut items));
        assert_eq!(items, vec!['b', 'c', 'a', 'd']);
        assert!(s.reorder.is_none());
    }

    #[test]
    fn multi_drag_moves_whole_selection() {
        let mut s = PanelSession::default();
        let m = metrics();
        let mut items = vec!['a', 'b', 'c', 'd', 'e'];
        s.select_only(0);
        s.toggle_select(1);
        s.begin_reorder(0, (20.0, 20.0));
        assert!(s.reorder.as_ref().unwrap().is_multi());
        // 拖到第二行第 2 格左半 → 插入下标 5（列表末尾）
        s.update_reorder((110.0, 130.0), &m, items.len());
        assert!(s.commit_reorder(&mut items));
        assert_eq!(items, vec!['c', 'd', 'e', 'a', 'b']);
    }

    #[test]
    fn cancel_reorder_leaves_data_untouched() {
        let mut s = PanelSession::default();
        let m = metrics();
        let mut items = vec![1, 2, 3];
        s.begin_reorder(0, (20.0, 20.0));
        s.update_reorder((200.0, 20.0), &m, items.len());
        s.cancel_reorder();
        assert!(!s.commit_reorder(&mut items));
        assert_eq!(items, vec![1, 2, 3]);
    }

    #[test]
    fn drag_offset_tracks_pointer() {
        let mut s = PanelSession::default();
        let m = metrics();
        s.begin_reorder(0, (20.0, 20.0));
        s.update_reorder((50.0, 70.0), &m, 8);
        let (dx, dy) = s.reorder.as_ref().unwrap().drag_offset();
        assert_eq!((dx, dy), (30.0, 50.0));
    }

    #[test]
    fn marquee_selects_and_reports_rect() {
        let mut s = PanelSession::default();
        let m = metrics();
        s.begin_marquee((10.0, 10.0), false);
        assert!(s.update_marquee((150.0, 60.0), &m, 8));
        assert_eq!(s.selection(), vec![0, 1]);
        let (x, y, w, h) = s.marquee_rect().unwrap();
        assert_eq!((x, y), (10.0, 10.0));
        assert_eq!((w, h), (140.0, 50.0));
        s.end_marquee();
        assert!(s.marquee_rect().is_none());
    }

    #[test]
    fn additive_marquee_keeps_previous_selection() {
        let mut s = PanelSession::default();
        let m = metrics();
        s.select_only(7);
        s.begin_marquee((10.0, 10.0), true);
        s.update_marquee((150.0, 60.0), &m, 8);
        assert_eq!(s.selection(), vec![0, 1, 7]);
    }

    #[test]
    fn non_additive_marquee_replaces_selection() {
        let mut s = PanelSession::default();
        let m = metrics();
        s.select_only(7);
        s.begin_marquee((10.0, 10.0), false);
        assert!(s.selection().is_empty());
        s.update_marquee((150.0, 60.0), &m, 8);
        assert_eq!(s.selection(), vec![0, 1]);
    }

    #[test]
    fn hide_resets_all_transient_state() {
        let mut s = PanelSession::default();
        let m = metrics();
        s.show(Some(1), false);
        s.set_query("wx", vec![hit("微信")]);
        s.select_only(2);
        s.set_hovered(Some(2));
        s.begin_reorder(2, (20.0, 20.0));
        s.update_reorder((200.0, 20.0), &m, 8);
        s.begin_marquee((0.0, 0.0), false);
        s.hide();
        assert!(s.query().is_empty());
        assert!(s.hits().is_empty());
        assert!(s.selection().is_empty());
        assert!(s.hovered().is_none());
        assert!(s.reorder.is_none());
        assert!(s.marquee.is_none());
        assert_eq!(s.mode(), PanelMode::Browse);
    }

    #[test]
    fn locked_mode_overrides_search_mode() {
        let mut s = PanelSession::default();
        s.show(None, true);
        s.set_query("wx", vec![hit("微信")]);
        assert_eq!(s.mode(), PanelMode::Locked, "锁定优先于一切");
    }

}
