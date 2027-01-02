//! `SegmentedControl`：分段选项、roving 导航与单选/多选。
//!
//! 分段组把三套既有行为组合成一个控件，不复制它们的规则：
//!
//! - 指针、Enter/Space 与助记符激活由 C02 可按下行为拥有；激活只产生一次
//!   `Activate`，组件据此向选择模型提交或提案。
//! - 方向/Home/End 与 typeahead 由 C03 roving 拥有：组内唯一 tab stop、
//!   禁用跳过、循环与 RTL 都来自行为配置。
//! - 选择值由 C04 选择模型按稳定键保存；单选使用替换，多选使用切换，
//!   controlled 模式只提案。
//!
//! 与 `Tabs` 不同，方向移动只移动焦点，不改变选择；选择只发生在激活时。
//! 分段是 `role=button` 元素，声明 `selected` 状态，根是 `role=group`；
//! 辅助功能因此看到 Selection 容器与每个分段的 SelectionItem。

mod adapter;
mod styles;

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::roving::RovingDirection;
use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read, Signal, Typeahead};

/// 一个分段选项。
///
/// `key` 是选择值的稳定身份：重排或重建后选择仍按原键保留；`label` 同时
/// 是可见文本、可访问名称与 typeahead 匹配文本。空键、空标签、空图标名与
/// 空白助记符在挂载期被拒绝。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentEntry {
    key: String,
    label: String,
    icon: Option<zenui_asset::IconGlyph>,
    disabled: bool,
    access_key: Option<char>,
}

impl SegmentEntry {
    /// 创建一个启用分段。
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            icon: None,
            disabled: false,
            access_key: None,
        }
    }

    /// 在标签前放置一个编译期矢量图标；图标是装饰叶节点，方向性图标按
    /// `RTL_MIRROR` 标记自动镜像。
    #[must_use]
    pub fn icon(mut self, icon: zenui_asset::IconGlyph) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 设置禁用状态；禁用分段不参与 roving、typeahead 与激活。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 声明 Alt 助记符；只接受单个非空白字符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }
}

/// 分段选择值的来源。
///
/// 字面量构造非受控初值，`Signal<Vec<String>>` 构造受控值。值按稳定键
/// 保存；单选模式下初值至多含一个键，多个键在挂载期拒绝。空列表表示没有
/// 选中分段。
#[derive(Clone)]
pub struct SegmentedSelection {
    source: SegmentedSelectionSource,
}

#[derive(Clone)]
enum SegmentedSelectionSource {
    Uncontrolled(Vec<String>),
    Controlled(Signal<Vec<String>>),
}

impl SegmentedSelection {
    /// 没有选中分段的非受控初值。
    pub fn none() -> Self {
        Self {
            source: SegmentedSelectionSource::Uncontrolled(Vec::new()),
        }
    }

    /// 一个非受控单选初值。
    pub fn single(key: impl Into<String>) -> Self {
        Self {
            source: SegmentedSelectionSource::Uncontrolled(vec![key.into()]),
        }
    }

    fn controlled(&self) -> Option<Signal<Vec<String>>> {
        match self.source {
            SegmentedSelectionSource::Controlled(signal) => Some(signal),
            SegmentedSelectionSource::Uncontrolled(_) => None,
        }
    }

    fn initial(&self) -> Vec<String> {
        match &self.source {
            SegmentedSelectionSource::Uncontrolled(keys) => keys.clone(),
            SegmentedSelectionSource::Controlled(signal) => signal.get(),
        }
    }
}

impl From<Vec<String>> for SegmentedSelection {
    fn from(keys: Vec<String>) -> Self {
        Self {
            source: SegmentedSelectionSource::Uncontrolled(keys),
        }
    }
}

impl From<Vec<&str>> for SegmentedSelection {
    fn from(keys: Vec<&str>) -> Self {
        Self {
            source: SegmentedSelectionSource::Uncontrolled(
                keys.into_iter().map(str::to_owned).collect(),
            ),
        }
    }
}

impl<const N: usize> From<[&str; N]> for SegmentedSelection {
    fn from(keys: [&str; N]) -> Self {
        Self {
            source: SegmentedSelectionSource::Uncontrolled(
                keys.into_iter().map(str::to_owned).collect(),
            ),
        }
    }
}

impl From<&str> for SegmentedSelection {
    fn from(key: &str) -> Self {
        Self::single(key)
    }
}

impl From<Signal<Vec<String>>> for SegmentedSelection {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self {
            source: SegmentedSelectionSource::Controlled(signal),
        }
    }
}

type SegmentedCallback = dyn FnMut(Vec<String>, ChangeDetails);

/// 选择变化回调：每次被接受的激活收到变化之后的选择值与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。纯焦点移动不调用回调；
/// 单选重新激活已选分段也不会回调。
#[derive(Clone)]
pub struct SegmentedChange(Rc<RefCell<SegmentedCallback>>);

impl SegmentedChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    pub(crate) fn call(&self, keys: Vec<String>, details: ChangeDetails) {
        (self.0.borrow_mut())(keys, details);
    }
}

impl<F: FnMut(Vec<String>, ChangeDetails) + 'static> From<F> for SegmentedChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for SegmentedChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SegmentedChange")
    }
}

/// 分段组配置。
///
/// 默认单选、LTR、首尾循环与行为层默认 typeahead 超时。选择模式在挂载时
/// 固定，不在过渡中切换。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentedOptions {
    multiple: bool,
    direction: RovingDirection,
    wrap: bool,
    typeahead_timeout: Duration,
}

impl SegmentedOptions {
    /// 单选、LTR、循环与默认 typeahead 超时。
    pub const fn new() -> Self {
        Self {
            multiple: false,
            direction: RovingDirection::Ltr,
            wrap: true,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
        }
    }

    /// 允许同时选中多个分段；激活在添加与移除之间切换。
    #[must_use]
    pub const fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// 替换水平逻辑方向；`Rtl` 交换左右方向键与视觉行序。
    #[must_use]
    pub const fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 替换首尾循环策略。
    #[must_use]
    pub const fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 替换 typeahead 累积的重置间隔。
    #[must_use]
    pub const fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }
}

impl Default for SegmentedOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// 一组互斥或可多选的分段选项。
///
/// 方向键/Home/End 与 typeahead 只移动焦点并跳过禁用分段；Enter/Space、
/// 指针点击、Alt 助记符与辅助技术 SelectionItem 写入激活分段。单选激活
/// 替换选择，多选激活切换该分段。RTL 由
/// [`SegmentedOptions::direction`] 声明。
///
/// 根发布 `role=group`（多选时同时暴露 `multi-selectable`），每个分段是
/// `role=button` 并声明 `selected`，因此辅助功能树得到 Selection 与
/// SelectionItem。
#[component(root = ::zenui_runtime)]
pub fn SegmentedControl(
    segments: Vec<SegmentEntry>,
    selected: impl Into<SegmentedSelection>,
    label: impl Into<Read<String>>,
    on_change: impl Into<SegmentedChange>,
    options: SegmentedOptions,
) -> MountResult<MountPlan> {
    adapter::mount_segmented(
        segments,
        selected.into(),
        label.into(),
        on_change.into(),
        options,
    )
}

#[cfg(test)]
mod tests;
