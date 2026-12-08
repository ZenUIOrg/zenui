//! select 的打开值、回调与组件配置。

use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::{Read, Signal, Typeahead};
use zenui_style::{Length, px};

use crate::control::BoolProp;

/// trigger 的打开值来源。
///
/// [`From<bool>`](Self) 构造非受控初值；[`From<Signal<bool>>`](Self) 构造
/// 受控值。受控模式下用户与系统请求先经 [`SelectOptions::on_open_change`]
/// 通知，父级同步写入 signal 后组件在事件边界收敛。
#[derive(Clone)]
pub enum SelectOpen {
    /// 组件拥有打开值。
    Uncontrolled(bool),
    /// 父级拥有打开值。
    Controlled(Signal<bool>),
}

impl SelectOpen {
    pub(crate) fn controlled(&self) -> Option<Signal<bool>> {
        match self {
            Self::Uncontrolled(_) => None,
            Self::Controlled(signal) => Some(*signal),
        }
    }

    pub(crate) fn initial(&self) -> bool {
        match self {
            Self::Uncontrolled(open) => *open,
            Self::Controlled(signal) => signal.get(),
        }
    }
}

impl From<bool> for SelectOpen {
    fn from(open: bool) -> Self {
        Self::Uncontrolled(open)
    }
}

impl From<Signal<bool>> for SelectOpen {
    fn from(signal: Signal<bool>) -> Self {
        Self::Controlled(signal)
    }
}

impl std::fmt::Debug for SelectOpen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Uncontrolled(open) => f
                .debug_tuple("SelectOpen::Uncontrolled")
                .field(open)
                .finish(),
            Self::Controlled(_) => f.write_str("SelectOpen::Controlled"),
        }
    }
}

/// 打开值变化回调：接收这次请求或提交之后的打开值与变化详情。
///
/// 回调在状态提交或记录提案之前运行：`details.cancel()` 在非受控模式下阻止
/// 提交并保留原状态，在受控模式下撤回本次提案（父级自己写入 signal 仍然生
/// 效）。生命周期强制关闭（锚点失效/隐藏、窗口隐藏/关闭）也会通知 `false`，
/// 强制生命周期关闭不能被取消。签名使用 `Fn` 以支持在受控回调内安全发起反向重入，
/// 需要可变状态时使用 `Signal` / `Cell` / `RefCell`。
#[derive(Clone)]
pub struct SelectOpenChange(Rc<dyn Fn(bool, ChangeDetails)>);

impl SelectOpenChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for SelectOpenChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl std::fmt::Debug for SelectOpenChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SelectOpenChange")
    }
}

/// select 的配置。
///
/// 默认单选、可清空、单选后关闭、LTR、最大高度 280、翻页 10 行；打开值
/// 非受控且初始关闭。
#[derive(Clone, Debug)]
pub struct SelectOptions {
    pub(crate) multiple: bool,
    pub(crate) wrap: bool,
    pub(crate) placeholder: Read<String>,
    pub(crate) list_label: Option<Read<String>>,
    pub(crate) empty_text: Read<String>,
    pub(crate) clearable: bool,
    pub(crate) close_on_select: Option<bool>,
    pub(crate) direction: RovingDirection,
    pub(crate) access_key: Option<char>,
    pub(crate) typeahead_timeout: Duration,
    pub(crate) page_size: usize,
    pub(crate) max_height: Length,
    pub(crate) open: SelectOpen,
    pub(crate) on_open_change: Option<SelectOpenChange>,
    pub(crate) disabled: BoolProp,
    pub(crate) read_only: BoolProp,
}

impl SelectOptions {
    /// 单选、可清空、单选后关闭、LTR、初始关闭、启用且可写。
    pub fn new() -> Self {
        Self {
            multiple: false,
            wrap: false,
            placeholder: Read::Static(String::from("Select an option")),
            list_label: None,
            empty_text: Read::Static(String::from("No options")),
            clearable: true,
            close_on_select: None,
            direction: RovingDirection::Ltr,
            access_key: None,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
            page_size: 10,
            max_height: px(280.0),
            open: SelectOpen::Uncontrolled(false),
            on_open_change: None,
            disabled: BoolProp::from(false),
            read_only: BoolProp::from(false),
        }
    }

    /// 允许多选；多选后选择不关闭弹层，trigger 显示摘要文本。
    #[must_use]
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    /// 设置方向移动越过首尾时是否循环。
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 替换空值时的占位文本。
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<Read<String>>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// 替换弹层列表的辅助技术名称；默认是 trigger 名称加 ` options`。
    #[must_use]
    pub fn list_label(mut self, label: impl Into<Read<String>>) -> Self {
        self.list_label = Some(label.into());
        self
    }

    /// 替换空选项列表的提示文本。
    #[must_use]
    pub fn empty_text(mut self, text: impl Into<Read<String>>) -> Self {
        self.empty_text = text.into();
        self
    }

    /// 是否显示清空按钮；默认显示，只读或禁用时不显示。
    #[must_use]
    pub fn clearable(mut self, clearable: bool) -> Self {
        self.clearable = clearable;
        self
    }

    /// 设置激活一个选项后是否关闭弹层；默认单选关闭、多选保持打开。
    #[must_use]
    pub fn close_on_select(mut self, close: bool) -> Self {
        self.close_on_select = Some(close);
        self
    }

    /// 逻辑方向选项；为与其他下拉组件选项保持构造器对齐而保留。
    /// `Select` 弹层水平对齐统一传递逻辑 [`PlacementAlign::Start`](zenui_style::vocabulary::PlacementAlign::Start)，
    /// 始终由场景放置层按窗口书写方向在 RTL 下镜像到逻辑行首侧，不单独读取此字段。
    #[must_use]
    pub fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 声明 trigger 的 Alt 助记符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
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

    /// 弹层列表的最大高度；超出后列表自身滚动。
    #[must_use]
    pub fn max_height(mut self, height: Length) -> Self {
        self.max_height = height;
        self
    }

    /// 设置打开值来源。
    #[must_use]
    pub fn open(mut self, open: impl Into<SelectOpen>) -> Self {
        self.open = open.into();
        self
    }

    /// 设置打开值变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<SelectOpenChange>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 禁用 trigger 与列表：不接受指针、键盘、助记符与辅助技术打开或选择。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 只读：可以打开并浏览，但拒绝改变选择的手势。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<BoolProp>) -> Self {
        self.read_only = read_only.into();
        self
    }
}

impl Default for SelectOptions {
    fn default() -> Self {
        Self::new()
    }
}
