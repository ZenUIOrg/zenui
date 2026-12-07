//! 数据网格的配置、编辑策略与变化回调。
//!
//! 基础行为（多选、禁用、只读、加载、行高、正文高度、翻页、typeahead 与
//! 空/加载文本）与基础表格一致；高级配置只增加显式方向、排序/列宽/列
//! 顺序来源、水平列窗口、排序比较器与编辑策略。变更回调在非受控提交与
//! 受控提案生效之前运行，支持经 [`ChangeDetails::cancel`] 阻止提交或撤回提案。

use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{Read, Typeahead};
use zenui_style::{Direction, Length};

use crate::control::BoolProp;

use super::entry::{
    DataGridCellEdit, DataGridColumnOrder, DataGridColumnWidths, DataGridCompare,
    DataGridEditHandler, DataGridOrderChange, DataGridSort, DataGridSortChange,
    DataGridWidthChange, DataGridWidths,
};

/// 单元格编辑策略。
///
/// `Store` 在提交时先通知回调（调用方可通过 [`ChangeDetails::cancel`] 阻止写回），
/// 未被取消时再把文本写回行的单元格字段；`Proposal` 只通知回调，由应用写回业务数据
/// （受控单元格值）。策略在挂载时固定。
#[derive(Clone, Default)]
pub enum DataGridEditMode {
    /// 不启用单元格编辑。
    #[default]
    None,
    /// 提交写回行 Store 的单元格字段。
    Store(DataGridEditHandler),
    /// 提交只通知应用，组件不写 Store。
    Proposal(DataGridEditHandler),
}

impl DataGridEditMode {
    /// 不启用编辑。
    pub const fn none() -> Self {
        Self::None
    }

    /// 启用编辑并写回行 Store。
    pub fn store(handler: impl Into<DataGridEditHandler>) -> Self {
        Self::Store(handler.into())
    }

    /// 启用编辑，只向应用提案。
    pub fn proposal(handler: impl Into<DataGridEditHandler>) -> Self {
        Self::Proposal(handler.into())
    }

    /// 是否启用编辑。
    pub const fn is_enabled(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub(crate) const fn writes_store(&self) -> bool {
        matches!(self, Self::Store(_))
    }

    pub(crate) fn handler(&self) -> Option<&DataGridEditHandler> {
        match self {
            Self::None => None,
            Self::Store(handler) | Self::Proposal(handler) => Some(handler),
        }
    }

    pub(crate) fn notify(&self, edit: DataGridCellEdit, details: ChangeDetails) {
        if let Some(handler) = self.handler() {
            handler.call(edit, details);
        }
    }
}

impl std::fmt::Debug for DataGridEditMode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::None => "DataGridEditMode::None",
            Self::Store(_) => "DataGridEditMode::Store",
            Self::Proposal(_) => "DataGridEditMode::Proposal",
        })
    }
}

/// 数据网格的配置。
///
/// 默认单选、可写、非禁用、非加载，行高 `2.25em`，正文最大高度 `20em`，
/// 翻页 10 行，空状态显示 `No rows`，方向为 LTR，不排序、不编辑、不启用
/// 水平列窗口，列宽取自列定义。
#[derive(Clone, Debug)]
pub struct DataGridOptions {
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
    pub(crate) direction: Direction,
    pub(crate) sort: DataGridSort,
    pub(crate) widths: DataGridWidths,
    pub(crate) order: DataGridColumnOrder,
    pub(crate) column_window: Option<usize>,
    pub(crate) compare: Option<DataGridCompare>,
    pub(crate) edit: DataGridEditMode,
    pub(crate) on_sort_change: Option<DataGridSortChange>,
    pub(crate) on_width_change: Option<DataGridWidthChange>,
    pub(crate) on_order_change: Option<DataGridOrderChange>,
    pub(crate) resize_step: Length,
}

impl DataGridOptions {
    /// 默认配置。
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
            direction: Direction::Ltr,
            sort: DataGridSort::none(),
            widths: DataGridWidths::default(),
            order: DataGridColumnOrder::default(),
            column_window: None,
            compare: None,
            edit: DataGridEditMode::None,
            on_sort_change: None,
            on_width_change: None,
            on_order_change: None,
            resize_step: Length::px(16.0),
        }
    }

    /// 允许多选；多选下点击、Space 与 Ctrl+A 使用多选语义。
    #[must_use]
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// 禁用整张表。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 只读：可移动焦点、排序与调整列宽，但拒绝改变选择与编辑。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<BoolProp>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 加载状态：为真时正文只显示加载文本。
    #[must_use]
    pub fn loading(mut self, loading: impl Into<BoolProp>) -> Self {
        self.loading = loading.into();
        self
    }

    /// 设置统一行高。
    #[must_use]
    pub fn row_height(mut self, row_height: Length) -> Self {
        self.row_height = row_height;
        self
    }

    /// 设置正文滚动视口的最大高度。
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

    /// 设置界面方向；水平键盘移动与列宽拖动方向随之镜像。
    ///
    /// 组件层没有窗口环境查询，调用方必须让该值与窗口方向一致。
    #[must_use]
    pub fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// 设置排序值来源。
    #[must_use]
    pub fn sort(mut self, sort: impl Into<DataGridSort>) -> Self {
        self.sort = sort.into();
        self
    }

    /// 设置列宽来源；非受控初值覆盖列定义宽度。
    #[must_use]
    pub fn widths(mut self, widths: impl Into<DataGridWidths>) -> Self {
        self.widths = widths.into();
        self
    }

    /// 设置列顺序来源。
    #[must_use]
    pub fn order(mut self, order: impl Into<DataGridColumnOrder>) -> Self {
        self.order = order.into();
        self
    }

    /// 启用水平列窗口：只挂载 `count` 个未固定列，再加末尾一列缓冲。
    ///
    /// 关闭时全部列同时挂载。列窗口是数据网格唯一的水平虚拟化入口；固定列
    /// 不受它影响。`0` 在挂载期拒绝。
    #[must_use]
    pub fn column_window(mut self, count: usize) -> Self {
        self.column_window = Some(count);
        self
    }

    /// 设置排序比较器；未设置的列按单元格文本的小写字典序比较。
    #[must_use]
    pub fn compare(mut self, compare: impl Into<DataGridCompare>) -> Self {
        self.compare = Some(compare.into());
        self
    }

    /// 设置单元格编辑策略。
    #[must_use]
    pub fn edit(mut self, edit: DataGridEditMode) -> Self {
        self.edit = edit;
        self
    }

    /// 排序手势回调：收到完整排序键序列。
    #[must_use]
    pub fn on_sort_change(mut self, handler: impl Into<DataGridSortChange>) -> Self {
        self.on_sort_change = Some(handler.into());
        self
    }

    /// 列宽调整回调：收到列键与夹取后的新宽度。
    #[must_use]
    pub fn on_width_change(mut self, handler: impl Into<DataGridWidthChange>) -> Self {
        self.on_width_change = Some(handler.into());
        self
    }

    /// 列顺序提交回调：收到完整视觉顺序。
    #[must_use]
    pub fn on_order_change(mut self, handler: impl Into<DataGridOrderChange>) -> Self {
        self.on_order_change = Some(handler.into());
        self
    }

    /// 键盘逐键调整列宽的步长；默认 `16px`。
    #[must_use]
    pub fn resize_step(mut self, step: Length) -> Self {
        self.resize_step = step;
        self
    }

    /// 当前配置里的初始列宽映射（用于构造内部的宽度 signal）。
    pub(crate) fn initial_widths(&self) -> DataGridColumnWidths {
        self.widths.initial()
    }
}

impl Default for DataGridOptions {
    fn default() -> Self {
        Self::new()
    }
}
