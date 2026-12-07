//! listbox 的选项、选择值来源与变化回调。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{Read, Signal, Typeahead};

use crate::control::BoolProp;

/// listbox 的选择值来源。
///
/// [`From<Vec<String>>`](Self)、[`From<[&str; N]>`](Self) 等字面量构造非受控
/// 初值；[`From<Signal<Vec<String>>>`](Self) 构造受控值。值按稳定项键保存，
/// 空列表表示没有选择。单选模式下初值至多包含一个键；多个键在挂载期拒绝。
#[derive(Clone)]
pub struct ListSelection {
    source: ListSelectionSource,
}

#[derive(Clone)]
enum ListSelectionSource {
    Uncontrolled(Vec<String>),
    Controlled(Signal<Vec<String>>),
}

impl ListSelection {
    /// 单选值：一个键或没有选择。
    pub fn single(key: impl Into<String>) -> Self {
        Self {
            source: ListSelectionSource::Uncontrolled(vec![key.into()]),
        }
    }

    pub(crate) fn controlled(&self) -> Option<Signal<Vec<String>>> {
        match self.source {
            ListSelectionSource::Controlled(signal) => Some(signal),
            ListSelectionSource::Uncontrolled(_) => None,
        }
    }

    pub(crate) fn initial(&self) -> Vec<String> {
        match &self.source {
            ListSelectionSource::Uncontrolled(keys) => keys.clone(),
            ListSelectionSource::Controlled(signal) => signal.get(),
        }
    }
}

impl From<Vec<String>> for ListSelection {
    fn from(keys: Vec<String>) -> Self {
        Self {
            source: ListSelectionSource::Uncontrolled(keys),
        }
    }
}

impl From<Vec<&str>> for ListSelection {
    fn from(keys: Vec<&str>) -> Self {
        Self {
            source: ListSelectionSource::Uncontrolled(
                keys.into_iter().map(str::to_owned).collect(),
            ),
        }
    }
}

impl<const N: usize> From<[&str; N]> for ListSelection {
    fn from(keys: [&str; N]) -> Self {
        Self {
            source: ListSelectionSource::Uncontrolled(
                keys.into_iter().map(str::to_owned).collect(),
            ),
        }
    }
}

impl From<Signal<Vec<String>>> for ListSelection {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self {
            source: ListSelectionSource::Controlled(signal),
        }
    }
}

type SelectionCallback = dyn FnMut(Vec<String>, ChangeDetails);

/// 选择变化回调：每次被接受的用户手势收到这次变化之后的选择值与详情。
///
/// 回调在状态提交之前运行：`details.cancel()` 在非受控模式下阻止提交并保留
/// 原值，在受控模式下撤回本次提案（父级自己写入 signal 仍然生效）。纯 active
/// 移动不调用回调。
#[derive(Clone)]
pub struct ListSelectionChange(Rc<RefCell<SelectionCallback>>);

impl ListSelectionChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    pub(crate) fn call(&self, keys: Vec<String>, details: ChangeDetails) {
        (self.0.borrow_mut())(keys, details);
    }
}

impl<F: FnMut(Vec<String>, ChangeDetails) + 'static> From<F> for ListSelectionChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl std::fmt::Debug for ListSelectionChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ListSelectionChange")
    }
}

/// listbox 的配置。
///
/// 默认单选、不循环、10 行翻页、无最大高度；空列表显示 `No options`。
#[derive(Clone, Debug)]
pub struct ListboxOptions {
    pub(crate) multiple: bool,
    pub(crate) wrap: bool,
    pub(crate) typeahead_timeout: Duration,
    pub(crate) page_size: usize,
    pub(crate) empty_text: Read<String>,
    pub(crate) disabled: BoolProp,
    pub(crate) read_only: BoolProp,
    pub(crate) max_height: Option<zenui_style::Length>,
}

impl ListboxOptions {
    /// 单选、不循环、默认 typeahead 超时、翻页 10 行、无最大高度。
    pub fn new() -> Self {
        Self {
            multiple: false,
            wrap: false,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
            page_size: 10,
            empty_text: Read::Static(String::from("No options")),
            disabled: BoolProp::from(false),
            read_only: BoolProp::from(false),
            max_height: None,
        }
    }

    /// 允许多选；多选下指针点击、Space 与 Ctrl+A 使用多选语义。
    #[must_use]
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// 设置方向移动越过首尾时是否循环；默认在边界停住。
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 替换 typeahead 累积的重置间隔。
    #[must_use]
    pub fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }

    /// 设置 PageUp/PageDown 的移动行数；`0` 按 1 行处理。
    #[must_use]
    pub fn page_size(mut self, page_size: usize) -> Self {
        self.page_size = page_size;
        self
    }

    /// 替换空列表的提示文本。
    #[must_use]
    pub fn empty_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.empty_text = text.into();
        self
    }

    /// 禁用整张列表：指针、键盘与辅助技术都不改变选择或 active。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 只读：仍可移动 active 与浏览，但拒绝改变选择的手势。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<BoolProp>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 为列表自身设置最大高度；超出后在同一元素内滚动。
    #[must_use]
    pub fn max_height(mut self, height: zenui_style::Length) -> Self {
        self.max_height = Some(height);
        self
    }
}

impl Default for ListboxOptions {
    fn default() -> Self {
        Self::new()
    }
}
