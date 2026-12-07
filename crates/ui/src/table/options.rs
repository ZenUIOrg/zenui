//! 表格的选择值来源、变化回调与配置。
//!
//! 选择值按行的稳定业务键保存；受控值以父级 signal 为权威，非受控值由
//! 组件提交。行高与正文最大高度用逻辑长度表达，`em` 会随辅助功能文本
//! 缩放；窗口化行带使用同一个行高。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{Read, Signal, Typeahead};
use zenui_style::Length;

use super::entry::TableRowKey;
use crate::control::BoolProp;

/// 表格的选择值来源。
///
/// 字面量或数组构造非受控初值；[`Signal<Vec<TableRowKey>>`](Signal) 构造
/// 受控值。值按稳定行键保存，空值表示没有选择。单选模式下初值至多包含
/// 一个键，多个键在挂载期拒绝。
#[derive(Clone)]
pub struct TableSelection {
    source: TableSelectionSource,
}

#[derive(Clone)]
enum TableSelectionSource {
    Uncontrolled(Vec<TableRowKey>),
    Controlled(Signal<Vec<TableRowKey>>),
}

impl TableSelection {
    /// 没有选择的非受控初值。
    pub const fn none() -> Self {
        Self {
            source: TableSelectionSource::Uncontrolled(Vec::new()),
        }
    }

    /// 单选值：一个键。
    pub fn single(key: impl Into<TableRowKey>) -> Self {
        Self {
            source: TableSelectionSource::Uncontrolled(vec![key.into()]),
        }
    }

    pub(crate) fn controlled(&self) -> Option<Signal<Vec<TableRowKey>>> {
        match self.source {
            TableSelectionSource::Controlled(signal) => Some(signal),
            TableSelectionSource::Uncontrolled(_) => None,
        }
    }

    pub(crate) fn initial(&self) -> Vec<TableRowKey> {
        match &self.source {
            TableSelectionSource::Uncontrolled(keys) => keys.clone(),
            TableSelectionSource::Controlled(signal) => signal.get(),
        }
    }
}

impl Default for TableSelection {
    fn default() -> Self {
        Self::none()
    }
}

impl From<Vec<TableRowKey>> for TableSelection {
    fn from(keys: Vec<TableRowKey>) -> Self {
        Self {
            source: TableSelectionSource::Uncontrolled(keys),
        }
    }
}

impl From<TableRowKey> for TableSelection {
    fn from(key: TableRowKey) -> Self {
        Self::single(key)
    }
}

impl<const N: usize> From<[TableRowKey; N]> for TableSelection {
    fn from(keys: [TableRowKey; N]) -> Self {
        Self {
            source: TableSelectionSource::Uncontrolled(keys.into_iter().collect()),
        }
    }
}

impl From<Vec<u64>> for TableSelection {
    fn from(keys: Vec<u64>) -> Self {
        Self {
            source: TableSelectionSource::Uncontrolled(
                keys.into_iter().map(TableRowKey::from).collect(),
            ),
        }
    }
}

impl<const N: usize> From<[u64; N]> for TableSelection {
    fn from(keys: [u64; N]) -> Self {
        Self {
            source: TableSelectionSource::Uncontrolled(
                keys.into_iter().map(TableRowKey::from).collect(),
            ),
        }
    }
}

impl From<Signal<Vec<TableRowKey>>> for TableSelection {
    fn from(signal: Signal<Vec<TableRowKey>>) -> Self {
        Self {
            source: TableSelectionSource::Controlled(signal),
        }
    }
}

type TableSelectionCallback = dyn FnMut(Vec<TableRowKey>, ChangeDetails);

/// 选择变化回调：每次被接受的用户手势收到变化之后的选择值与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。受控模式下组件不写入
/// 父级 signal，由父级决定是否同步。纯 active 移动不调用回调。
#[derive(Clone)]
pub struct TableSelectionChange(Rc<RefCell<TableSelectionCallback>>);

impl TableSelectionChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(Vec<TableRowKey>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    pub(crate) fn call(&self, keys: Vec<TableRowKey>, details: ChangeDetails) {
        (self.0.borrow_mut())(keys, details);
    }
}

impl<F: FnMut(Vec<TableRowKey>, ChangeDetails) + 'static> From<F> for TableSelectionChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl std::fmt::Debug for TableSelectionChange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TableSelectionChange")
    }
}

/// 行激活回调：Enter 或双击已启用的行时收到行键。
///
/// 回调不改变选择；它只通知业务层“打开/执行这一行”。禁用行不产生回调。
#[derive(Clone)]
pub struct TableActivate(Rc<dyn Fn(TableRowKey)>);

impl TableActivate {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(TableRowKey) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 什么都不做的回调；不需要行激活时使用。
    pub fn none() -> Self {
        Self::new(|_key| {})
    }

    pub(crate) fn call(&self, key: TableRowKey) {
        (self.0)(key);
    }
}

impl<F: Fn(TableRowKey) + 'static> From<F> for TableActivate {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl std::fmt::Debug for TableActivate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TableActivate")
    }
}

/// 表格的配置。
///
/// 默认单选、可写、非禁用、非加载，行高 `2.25em`，正文最大高度 `20em`，
/// 翻页 10 行，空状态显示 `No rows`。
#[derive(Clone, Debug)]
pub struct TableOptions {
    pub(crate) multiple: bool,
    pub(crate) disabled: BoolProp,
    pub(crate) read_only: BoolProp,
    pub(crate) loading: BoolProp,
    pub(crate) row_height: Length,
    pub(crate) body_max_height: Length,
    pub(crate) page_size: usize,
    pub(crate) typeahead_timeout: Duration,
    pub(crate) empty_text: Read<String>,
    pub(crate) loading_text: Read<String>,
}

impl TableOptions {
    /// 默认配置：单选、可写、非加载，`2.25em` 行高与 `20em` 正文高度。
    pub fn new() -> Self {
        Self {
            multiple: false,
            disabled: BoolProp::from(false),
            read_only: BoolProp::from(false),
            loading: BoolProp::from(false),
            row_height: Length::em(2.25),
            body_max_height: Length::em(20.0),
            page_size: 10,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
            empty_text: Read::Static(String::from("No rows")),
            loading_text: Read::Static(String::from("Loading…")),
        }
    }

    /// 允许多选；多选下点击、Space 与 Ctrl+A 使用多选语义。
    #[must_use]
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// 禁用整张表：指针、键盘与辅助技术都不改变选择或 active。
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

    /// 加载状态：为真时正文只显示加载文本；行仍保留在模型与选择状态里。
    #[must_use]
    pub fn loading(mut self, loading: impl Into<BoolProp>) -> Self {
        self.loading = loading.into();
        self
    }

    /// 设置统一行高；窗口化行带与行元素使用同一个长度。
    #[must_use]
    pub fn row_height(mut self, row_height: Length) -> Self {
        self.row_height = row_height;
        self
    }

    /// 设置正文滚动视口的最大高度；超出后正文在表头下方滚动。
    #[must_use]
    pub fn body_max_height(mut self, body_max_height: Length) -> Self {
        self.body_max_height = body_max_height;
        self
    }

    /// 设置 PageUp/PageDown 移动的行数；`0` 按 1 行处理。
    #[must_use]
    pub fn page_size(mut self, page_size: usize) -> Self {
        self.page_size = page_size;
        self
    }

    /// 替换 typeahead 累积的重置间隔。
    #[must_use]
    pub fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }

    /// 替换空表的提示文本。
    #[must_use]
    pub fn empty_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.empty_text = text.into();
        self
    }

    /// 替换加载状态的提示文本。
    #[must_use]
    pub fn loading_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.loading_text = text.into();
        self
    }
}

impl Default for TableOptions {
    fn default() -> Self {
        Self::new()
    }
}
