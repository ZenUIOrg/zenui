//! roving focus 与 typeahead 的确定性模型。
//!
//! 组件与行为层用这里的类型维护“组内只有一个 tab stop”的可导航状态：
//! 方向键/Home/End 产生 [`RovingMove`]，[`RovingFocus`] 跳过禁用成员、
//! 应用循环边界并给出 tab stop 的记忆策略；[`Typeahead`] 累积可打印字符、
//! 超时重置并对重复字符循环。两者都不读时钟、不碰 runtime 状态：调用方把
//! 假时钟或宿主时钟作为参数传入，再用元素引用能力落地焦点。
//!
//! 方向和 RTL 属于调用方：水平组的左右键在 RTL 下由行为层交换
//! [`RovingMove::Next`] 与 [`RovingMove::Previous`]，模型本身只表达逻辑顺序。

use std::time::Duration;

use zenui_view::Key;

/// roving 组的主导航轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RovingOrientation {
    /// 左右方向键移动；Home/End 到首尾。
    Horizontal,
    /// 上下方向键移动；Home/End 到首尾。
    Vertical,
}

impl RovingOrientation {
    /// 把一个键映射为组内移动意图。
    ///
    /// 交叉轴方向键返回 `None`，由调用方决定是否把按键交给其它行为；
    /// Home/End 在两个轴上都是 [`RovingMove::First`]/[`RovingMove::Last`]。
    pub const fn motion(self, key: Key) -> Option<RovingMove> {
        match (self, key) {
            (_, Key::Home) => Some(RovingMove::First),
            (_, Key::End) => Some(RovingMove::Last),
            (RovingOrientation::Horizontal, Key::ArrowLeft) => Some(RovingMove::Previous),
            (RovingOrientation::Horizontal, Key::ArrowRight) => Some(RovingMove::Next),
            (RovingOrientation::Vertical, Key::ArrowUp) => Some(RovingMove::Previous),
            (RovingOrientation::Vertical, Key::ArrowDown) => Some(RovingMove::Next),
            _ => None,
        }
    }
}

/// 一次组内移动意图。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RovingMove {
    /// 下一个启用成员。
    Next,
    /// 上一个启用成员。
    Previous,
    /// 第一个启用成员。
    First,
    /// 最后一个启用成员。
    Last,
}

/// roving 组 tab stop 的记忆策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RovingMemory {
    /// 记住最后活动的成员；它被禁用时退回首选成员。
    Remembered,
    /// 总是使用首选成员；它被禁用时退回第一个启用成员。
    Preferred,
}

/// 一个 roving 组的可导航状态。
///
/// 成员下标按调用方的逻辑顺序排列（通常来自 `For` 的业务顺序）。模型只
/// 保存下标与 tab stop 记忆，不保存元素身份；元素引用到焦点的落地仍由
/// 组件能力完成。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RovingFocus {
    len: usize,
    active: Option<usize>,
    preferred: Option<usize>,
    memory: RovingMemory,
}

impl RovingFocus {
    /// 新建一个组；`preferred` 越界时视为没有首选成员。
    pub const fn new(len: usize, preferred: Option<usize>, memory: RovingMemory) -> Self {
        let preferred = match preferred {
            Some(index) if index < len => Some(index),
            _ => None,
        };
        Self {
            len,
            active: None,
            preferred,
            memory,
        }
    }

    /// 成员数量。
    pub const fn len(self) -> usize {
        self.len
    }

    /// 组是否没有成员。
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// 当前活动成员；尚未选择时为 `None`。
    pub const fn active(self) -> Option<usize> {
        self.active
    }

    /// 首选成员。
    pub const fn preferred(self) -> Option<usize> {
        self.preferred
    }

    /// 替换首选成员；越界下标视为没有首选成员。
    ///
    /// 首选只影响 `Preferred` 记忆策略与 `Remembered` 策略的禁用回退；
    /// 不移动当前活动成员。受控值变化时组件用它同步首选 stop。
    pub fn set_preferred(&mut self, preferred: Option<usize>) {
        self.preferred = preferred.filter(|index| *index < self.len);
    }

    /// tab stop 记忆策略。
    pub const fn memory(self) -> RovingMemory {
        self.memory
    }

    /// 更新成员数量；活动成员越界时清空。
    ///
    /// 重排后成员顺序改变时，调用方应重新定位并 `remember` 同一业务项，
    /// 而不是让旧下标指到另一个成员。
    pub fn set_len(&mut self, len: usize) {
        self.len = len;
        if self.active.is_some_and(|index| index >= len) {
            self.active = None;
        }
        if self.preferred.is_some_and(|index| index >= len) {
            self.preferred = None;
        }
    }

    /// 清除活动成员，保留首选与记忆策略。
    pub fn clear(&mut self) {
        self.active = None;
    }

    /// 记住一个活动成员；越界下标被拒绝并返回 `false`。
    pub fn remember(&mut self, index: usize) -> bool {
        if index >= self.len {
            return false;
        }
        self.active = Some(index);
        true
    }

    /// 计算组当前的 tab stop，并把它记为活动成员。
    ///
    /// - [`RovingMemory::Remembered`]：最后记住的成员；被禁用时退回首选。
    /// - [`RovingMemory::Preferred`]：首选成员；被禁用时退回第一个启用成员。
    ///
    /// 所有候选都禁用时返回 `None`，组没有 tab stop。
    pub fn tab_stop(&mut self, disabled: impl Fn(usize) -> bool) -> Option<usize> {
        let usable = |index: usize| index < self.len && !disabled(index);
        let (candidate, fallback) = match self.memory {
            RovingMemory::Remembered => (self.active, self.preferred),
            RovingMemory::Preferred => (self.preferred, None),
        };
        let index = candidate
            .filter(|index| usable(*index))
            .or_else(|| fallback.filter(|index| usable(*index)))
            .or_else(|| (0..self.len).find(|index| usable(*index)));
        self.active = index;
        index
    }

    /// 应用一次移动意图并返回新的活动成员。
    ///
    /// 禁用成员被跳过；`wrap` 为真时越过首尾后循环到另一端，为假时在
    /// 边界返回 `None` 且不改变活动成员。没有当前成员时 `Next` 从第一个
    /// 启用成员开始，`Previous` 从最后一个开始。没有可用成员时返回 `None`。
    pub fn step(
        &mut self,
        motion: RovingMove,
        wrap: bool,
        disabled: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        if self.len == 0 {
            return None;
        }
        let index = match motion {
            RovingMove::First => (0..self.len).find(|index| !disabled(*index)),
            RovingMove::Last => (0..self.len).rev().find(|index| !disabled(*index)),
            RovingMove::Next => {
                let start = self.active.map_or(0, |index| index + 1);
                self.scan(start, true, wrap, &disabled)
            }
            RovingMove::Previous => match self.active {
                // 在第一个成员上向前移动：不循环时没有候选，循环时从末尾开始。
                Some(0) if !wrap => None,
                Some(0) => self.scan(self.len - 1, false, true, &disabled),
                Some(index) => self.scan(index - 1, false, wrap, &disabled),
                None => self.scan(self.len - 1, false, wrap, &disabled),
            },
        }?;
        self.active = Some(index);
        Some(index)
    }

    /// 从 `start` 沿一个方向寻找启用成员；`wrap` 控制是否循环。
    fn scan(
        &self,
        start: usize,
        forward: bool,
        wrap: bool,
        disabled: &impl Fn(usize) -> bool,
    ) -> Option<usize> {
        if forward {
            let first = start.min(self.len);
            for index in first..self.len {
                if !disabled(index) {
                    return Some(index);
                }
            }
            if wrap {
                for index in 0..first {
                    if !disabled(index) {
                        return Some(index);
                    }
                }
            }
        } else {
            let first = start.min(self.len - 1);
            for index in (0..=first).rev() {
                if !disabled(index) {
                    return Some(index);
                }
            }
            if wrap {
                for index in ((first + 1)..self.len).rev() {
                    if !disabled(index) {
                        return Some(index);
                    }
                }
            }
        }
        None
    }
}

/// typeahead 的一个候选成员。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypeaheadItem<'a> {
    label: &'a str,
    enabled: bool,
}

impl<'a> TypeaheadItem<'a> {
    /// 用已提交的显示文本与可用状态构造候选。
    pub const fn new(label: &'a str, enabled: bool) -> Self {
        Self { label, enabled }
    }

    /// 候选文本。
    pub const fn label(self) -> &'a str {
        self.label
    }

    /// 候选是否参与匹配。
    pub const fn enabled(self) -> bool {
        self.enabled
    }
}

/// 累积可打印字符的 typeahead 状态。
///
/// 超时与时钟由调用方注入：`now` 是任意单调时间基准（测试用假时钟，
/// 宿主用真实时钟）。查询大小写不敏感，只匹配启用成员的开头。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typeahead {
    timeout: Duration,
    buffer: String,
    last: Option<Duration>,
}

impl Typeahead {
    /// 默认重置间隔：500ms。
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(500);

    /// 用指定超时新建；超时为零时每次输入都重置累积。
    pub const fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            buffer: String::new(),
            last: None,
        }
    }

    /// 用默认 500ms 超时新建。
    pub const fn with_default_timeout() -> Self {
        Self::new(Self::DEFAULT_TIMEOUT)
    }

    /// 重置间隔。
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    /// 当前累积的查询串。
    pub fn buffer(&self) -> &str {
        &self.buffer
    }

    /// 清空累积与上次输入时间。
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.last = None;
    }

    /// 距离上次输入是否已达到重置间隔。
    pub fn is_expired(&self, now: Duration) -> bool {
        self.last
            .is_some_and(|last| now.saturating_sub(last) >= self.timeout)
    }

    /// 输入一段可打印文本并返回匹配的成员下标。
    ///
    /// 超过重置间隔时先清空累积。重复字符（如 `aaa`）按循环语义处理：
    /// 从当前成员之后继续找第一个匹配的启用成员，到末尾回绕。非重复
    /// 查询从第一个成员开始找；没有匹配或没有启用候选时返回 `None`，
    /// 累积保留以便继续细化。
    pub fn select(
        &mut self,
        text: &str,
        now: Duration,
        items: &[TypeaheadItem<'_>],
        current: Option<usize>,
    ) -> Option<usize> {
        if text.is_empty() {
            return None;
        }
        if self.is_expired(now) {
            self.buffer.clear();
        }
        self.buffer.push_str(text);
        self.last = Some(now);
        let query = self.buffer.to_lowercase();
        let first = query.chars().next();
        let repeated = first.is_some_and(|first| query.chars().all(|next| next == first));
        // 重复字符循环只看单个字符：`aaa` 不是在找以 "aaa" 开头的项，
        // 而是按 "a" 依次轮换匹配项。
        let match_query = match first {
            Some(first) if repeated => first.to_string(),
            _ => query.clone(),
        };
        let matches = |item: &TypeaheadItem<'_>| {
            item.enabled && item.label.to_lowercase().starts_with(&match_query)
        };
        if repeated && query.chars().count() > 1 {
            let length = items.len();
            if length == 0 {
                return None;
            }
            let start = current.map_or(0, |index| index.saturating_add(1)) % length;
            for offset in 0..length {
                let index = (start + offset) % length;
                if matches(&items[index]) {
                    return Some(index);
                }
            }
            return None;
        }
        items.iter().position(matches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(disabled: &[bool]) -> impl Fn(usize) -> bool + '_ {
        move |index| disabled[index]
    }

    #[test]
    fn orientation_maps_only_its_axis_and_home_end() {
        let horizontal = RovingOrientation::Horizontal;
        let vertical = RovingOrientation::Vertical;
        assert_eq!(
            horizontal.motion(Key::ArrowLeft),
            Some(RovingMove::Previous)
        );
        assert_eq!(horizontal.motion(Key::ArrowRight), Some(RovingMove::Next));
        assert_eq!(horizontal.motion(Key::ArrowUp), None);
        assert_eq!(horizontal.motion(Key::ArrowDown), None);
        assert_eq!(vertical.motion(Key::ArrowUp), Some(RovingMove::Previous));
        assert_eq!(vertical.motion(Key::ArrowDown), Some(RovingMove::Next));
        assert_eq!(vertical.motion(Key::ArrowLeft), None);
        assert_eq!(horizontal.motion(Key::Home), Some(RovingMove::First));
        assert_eq!(vertical.motion(Key::End), Some(RovingMove::Last));
        assert_eq!(horizontal.motion(Key::Other), None);
    }

    #[test]
    fn next_and_previous_skip_disabled_and_respect_wrap() {
        let mut group = RovingFocus::new(4, Some(0), RovingMemory::Remembered);
        let disabled = [false, true, false, false];
        let skip = blocked(&disabled);
        assert!(group.remember(0));
        assert_eq!(group.step(RovingMove::Next, false, &skip), Some(2));
        assert_eq!(group.step(RovingMove::Next, false, &skip), Some(3));
        assert_eq!(
            group.step(RovingMove::Next, false, &skip),
            None,
            "the boundary reports no move without wrap"
        );
        assert_eq!(group.active(), Some(3), "a blocked move keeps the stop");
        assert_eq!(group.step(RovingMove::Next, true, &skip), Some(0));
        assert_eq!(group.step(RovingMove::Previous, true, &skip), Some(3));
        assert_eq!(group.step(RovingMove::Previous, false, &skip), Some(2));
        assert_eq!(group.step(RovingMove::Previous, false, &skip), Some(0));
        assert_eq!(group.step(RovingMove::Previous, false, &skip), None);
    }

    #[test]
    fn home_and_end_pick_the_first_and_last_enabled_members() {
        let mut group = RovingFocus::new(4, None, RovingMemory::Preferred);
        let disabled = [true, false, false, true];
        let skip = blocked(&disabled);
        assert_eq!(group.step(RovingMove::First, false, &skip), Some(1));
        assert_eq!(group.step(RovingMove::Last, false, &skip), Some(2));
    }

    #[test]
    fn an_unset_group_starts_at_the_matching_end() {
        let mut group = RovingFocus::new(3, None, RovingMemory::Preferred);
        let none = |_| false;
        assert_eq!(group.step(RovingMove::Next, false, none), Some(0));
        group.clear();
        assert_eq!(group.step(RovingMove::Previous, false, none), Some(2));
        assert_eq!(group.step(RovingMove::Previous, false, none), Some(1));
    }

    #[test]
    fn an_all_disabled_group_has_no_stop_or_move() {
        let mut group = RovingFocus::new(3, Some(1), RovingMemory::Remembered);
        let all = |_| true;
        assert_eq!(group.tab_stop(all), None);
        assert_eq!(group.active(), None);
        assert_eq!(group.step(RovingMove::Next, true, all), None);
        assert_eq!(group.step(RovingMove::First, true, all), None);
    }

    #[test]
    fn empty_groups_do_not_move() {
        let mut group = RovingFocus::new(0, Some(2), RovingMemory::Remembered);
        assert!(group.is_empty());
        assert_eq!(group.preferred(), None);
        assert_eq!(group.tab_stop(|_| false), None);
        assert_eq!(group.step(RovingMove::Next, true, |_| false), None);
        assert!(!group.remember(0));
    }

    #[test]
    fn remembered_and_preferred_tab_stops_differ() {
        let disabled = [false, false, false];
        let skip = blocked(&disabled);
        let mut remembered = RovingFocus::new(3, Some(0), RovingMemory::Remembered);
        assert!(remembered.remember(2));
        assert_eq!(remembered.tab_stop(&skip), Some(2));
        let mut preferred = RovingFocus::new(3, Some(0), RovingMemory::Preferred);
        assert!(preferred.remember(2));
        assert_eq!(
            preferred.tab_stop(&skip),
            Some(0),
            "the preferred strategy ignores the remembered stop"
        );
    }

    #[test]
    fn a_disabled_remembered_stop_falls_back_to_the_preferred_member() {
        let disabled = [false, true, false];
        let skip = blocked(&disabled);
        let mut group = RovingFocus::new(3, Some(2), RovingMemory::Remembered);
        assert!(group.remember(1));
        assert_eq!(group.tab_stop(&skip), Some(2));
        let disabled = [true, true, false];
        assert_eq!(group.tab_stop(blocked(&disabled)), Some(2));
    }

    #[test]
    fn shrinking_a_group_clears_out_of_range_state() {
        let mut group = RovingFocus::new(4, Some(3), RovingMemory::Remembered);
        assert!(group.remember(3));
        group.set_len(2);
        assert_eq!(group.active(), None);
        assert_eq!(group.preferred(), None);
        group.set_len(5);
        assert!(group.remember(4));
        assert_eq!(group.active(), Some(4));
    }

    #[test]
    fn setting_preferred_replaces_it_without_moving_the_stop() {
        let mut group = RovingFocus::new(3, Some(0), RovingMemory::Preferred);
        assert!(group.remember(2));
        group.set_preferred(Some(1));
        assert_eq!(group.preferred(), Some(1));
        assert_eq!(group.active(), Some(2), "the setter leaves active alone");
        assert_eq!(group.tab_stop(|_| false), Some(1));
    }

    #[test]
    fn setting_an_out_of_range_preferred_clears_it() {
        let mut group = RovingFocus::new(3, Some(0), RovingMemory::Preferred);
        group.set_preferred(Some(3));
        assert_eq!(group.preferred(), None);
        group.set_preferred(Some(2));
        group.set_preferred(None);
        assert_eq!(group.preferred(), None);
    }

    fn items<'a>(labels: &'a [&'a str], enabled: &'a [bool]) -> Vec<TypeaheadItem<'a>> {
        labels
            .iter()
            .zip(enabled)
            .map(|(label, enabled)| TypeaheadItem::new(label, *enabled))
            .collect()
    }

    #[test]
    fn typeahead_accumulates_until_the_timeout() {
        let labels = ["Alpha", "Beta", "Bravo", "Charlie"];
        let enabled = [true, true, true, true];
        let candidates = items(&labels, &enabled);
        let mut typeahead = Typeahead::new(Duration::from_millis(500));
        assert_eq!(
            typeahead.select("b", Duration::ZERO, &candidates, None),
            Some(1)
        );
        assert_eq!(
            typeahead.select("r", Duration::from_millis(200), &candidates, None),
            Some(2),
            "buildup matches Bravo"
        );
        assert_eq!(typeahead.buffer(), "br");
        assert_eq!(
            typeahead.select("x", Duration::from_millis(900), &candidates, None),
            None,
            "an expired query restarts from the new character"
        );
        assert_eq!(typeahead.buffer(), "x");
    }

    #[test]
    fn repeated_characters_cycle_matching_items() {
        let labels = ["Alpha", "Amber", "Beta"];
        let enabled = [true, true, true];
        let candidates = items(&labels, &enabled);
        let mut typeahead = Typeahead::with_default_timeout();
        assert_eq!(
            typeahead.select("a", Duration::ZERO, &candidates, None),
            Some(0)
        );
        assert_eq!(
            typeahead.select("a", Duration::from_millis(100), &candidates, Some(0)),
            Some(1),
            "the second `a` cycles to the next match"
        );
        assert_eq!(
            typeahead.select("a", Duration::from_millis(200), &candidates, Some(1)),
            Some(0),
            "cycling wraps"
        );
    }

    #[test]
    fn typeahead_skips_disabled_and_ignores_case() {
        let labels = ["alpha", "Amber", "Beta"];
        let enabled = [false, true, true];
        let candidates = items(&labels, &enabled);
        let mut typeahead = Typeahead::with_default_timeout();
        assert_eq!(
            typeahead.select("A", Duration::ZERO, &candidates, None),
            Some(1),
            "the disabled first match is skipped"
        );
        assert_eq!(
            typeahead.select("b", Duration::from_millis(50), &candidates, None),
            None,
            "the accumulated `ab` query has no match"
        );
    }

    #[test]
    fn reset_clears_the_buffer_without_a_clock() {
        let labels = ["Alpha"];
        let enabled = [true];
        let candidates = items(&labels, &enabled);
        let mut typeahead = Typeahead::with_default_timeout();
        assert_eq!(
            typeahead.select("a", Duration::ZERO, &candidates, None),
            Some(0)
        );
        typeahead.reset();
        assert_eq!(typeahead.buffer(), "");
        assert!(!typeahead.is_expired(Duration::from_secs(10)));
    }
}
