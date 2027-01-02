//! 菜单与下拉菜单的选项、回调与受控值来源。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeDetails;
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::{Read, Signal, Typeahead};

/// 一次选择激活携带的项身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSelection {
    key: String,
    label: String,
}

impl MenuSelection {
    pub(crate) fn new(key: String, label: String) -> Self {
        Self { key, label }
    }

    /// 项的稳定键。
    pub fn key(&self) -> &str {
        &self.key
    }

    /// 项的显示标签。
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// 选择回调：每次被接受的激活调用一次。
#[derive(Clone)]
pub struct MenuActivate(Rc<RefCell<dyn FnMut(MenuSelection)>>);

impl MenuActivate {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(MenuSelection) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    pub(crate) fn call(&self, selection: MenuSelection) {
        (self.0.borrow_mut())(selection);
    }
}

impl<F: FnMut(MenuSelection) + 'static> From<F> for MenuActivate {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl std::fmt::Debug for MenuActivate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MenuActivate")
    }
}

type MenuCheckedCallback = dyn FnMut(Vec<String>, ChangeDetails);

/// 勾选变化回调：接收这次变化之后的完整勾选键集合与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。受控模式下组件不写入
/// 父级 signal，由父级决定是否同步。同组多个单选项同时为真时按声明顺序
/// 收敛，后声明的项胜出。
#[derive(Clone)]
pub struct MenuCheckedChange(Rc<RefCell<MenuCheckedCallback>>);

impl MenuCheckedChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl FnMut(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(RefCell::new(handler)))
    }

    pub(crate) fn call(&self, keys: Vec<String>, details: ChangeDetails) {
        (self.0.borrow_mut())(keys, details);
    }
}

impl<F: FnMut(Vec<String>, ChangeDetails) + 'static> From<F> for MenuCheckedChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl std::fmt::Debug for MenuCheckedChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MenuCheckedChange")
    }
}

type MenuOpenCallback = dyn Fn(bool, ChangeDetails);

/// 打开值变化回调：先于提交或记录提案调用，接收 `(open, details)`。
///
/// 回调调用 [`ChangeDetails::cancel`] 在非受控模式下阻止本次提交，在受控模式下
/// 撤回本次提案（不影响父级直接写入外部 signal）；生命周期强制关闭不可取消。
/// 签名使用 `Fn` 以支持在受控回调内安全发起反向重入，需要可变状态时使用
/// `Signal` / `Cell` / `RefCell`。
#[derive(Clone)]
pub struct MenuOpenChange(Rc<MenuOpenCallback>);

impl MenuOpenChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for MenuOpenChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl std::fmt::Debug for MenuOpenChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MenuOpenChange")
    }
}

/// 根菜单被要求关闭时的回调；由包含该面板的 overlay 所有者处理。
#[derive(Clone)]
pub struct MenuDismiss(Rc<dyn Fn()>);

impl MenuDismiss {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn() + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self) {
        (self.0)();
    }
}

impl<F: Fn() + 'static> From<F> for MenuDismiss {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl std::fmt::Debug for MenuDismiss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MenuDismiss")
    }
}

/// 勾选值来源。
///
/// `Initial` 使用各复选/单选项声明的初始值并由组件提交后续变化；
/// `Controlled` 以父级 signal 为权威，组件只提案。
#[derive(Clone, Default)]
pub enum MenuChecked {
    /// 初始值来自项描述，组件提交后续变化。
    #[default]
    Initial,
    /// 父级拥有勾选值；组件在事件边界读取并同步。
    Controlled(Signal<Vec<String>>),
}

impl MenuChecked {
    pub(crate) fn controlled(&self) -> Option<Signal<Vec<String>>> {
        match self {
            Self::Initial => None,
            Self::Controlled(signal) => Some(*signal),
        }
    }
}

impl From<Signal<Vec<String>>> for MenuChecked {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self::Controlled(signal)
    }
}

impl std::fmt::Debug for MenuChecked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Initial => f.write_str("MenuChecked::Initial"),
            Self::Controlled(_) => f.write_str("MenuChecked::Controlled"),
        }
    }
}

/// 根菜单打开值来源。
///
/// `Uncontrolled` 由组件提交；`Controlled` 以父级 signal 为权威，用户请求
/// 与系统关闭都先通知 `on_open_change`，父级同步值后组件在事件边界收敛。
/// 同步回调内同步写入 signal 的父级在同一手势内看到最终状态。
#[derive(Clone)]
pub enum MenuOpen {
    /// 组件拥有打开值。
    Uncontrolled(bool),
    /// 父级拥有打开值。
    Controlled(Signal<bool>),
}

impl MenuOpen {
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

impl From<bool> for MenuOpen {
    fn from(open: bool) -> Self {
        Self::Uncontrolled(open)
    }
}

impl From<Signal<bool>> for MenuOpen {
    fn from(signal: Signal<bool>) -> Self {
        Self::Controlled(signal)
    }
}

impl std::fmt::Debug for MenuOpen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Uncontrolled(open) => {
                f.debug_tuple("MenuOpen::Uncontrolled").field(open).finish()
            }
            Self::Controlled(_) => f.write_str("MenuOpen::Controlled"),
        }
    }
}

/// 菜单面板选项：名称、方向、导航策略与勾选值来源。
#[derive(Clone, Debug)]
pub struct MenuOptions {
    pub(crate) label: Option<Read<String>>,
    pub(crate) direction: RovingDirection,
    pub(crate) wrap: bool,
    pub(crate) typeahead_timeout: Duration,
    pub(crate) checked: MenuChecked,
    pub(crate) on_checked: Option<MenuCheckedChange>,
    pub(crate) on_dismiss: Option<MenuDismiss>,
}

impl MenuOptions {
    /// 默认：无名称、LTR、循环、默认 typeahead 超时、初始勾选值、无回调。
    pub fn new() -> Self {
        Self {
            label: None,
            direction: RovingDirection::Ltr,
            wrap: true,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
            checked: MenuChecked::Initial,
            on_checked: None,
            on_dismiss: None,
        }
    }

    /// 设置菜单的辅助技术名称。
    #[must_use]
    pub fn label(mut self, label: impl Into<Read<String>>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// 设置逻辑方向；`Rtl` 交换左右方向键与子菜单放置边。
    #[must_use]
    pub fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 设置当前层越过首尾时是否循环。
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

    /// 设置勾选值来源。
    #[must_use]
    pub fn checked(mut self, checked: impl Into<MenuChecked>) -> Self {
        self.checked = checked.into();
        self
    }

    /// 设置勾选变化回调。
    #[must_use]
    pub fn on_checked(mut self, handler: impl Into<MenuCheckedChange>) -> Self {
        self.on_checked = Some(handler.into());
        self
    }

    /// 设置根关闭请求回调；独立 `Menu` 用它在包含的 overlay 中关闭自己。
    #[must_use]
    pub fn on_dismiss(mut self, handler: impl Into<MenuDismiss>) -> Self {
        self.on_dismiss = Some(handler.into());
        self
    }
}

impl Default for MenuOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// 下拉菜单选项：菜单面板选项加上打开值与 trigger 配置。
#[derive(Clone, Debug)]
pub struct DropdownMenuOptions {
    pub(crate) menu: MenuOptions,
    pub(crate) open: MenuOpen,
    pub(crate) on_open_change: Option<MenuOpenChange>,
    pub(crate) close_on_activate: bool,
    pub(crate) trigger_icon: Option<zenui_asset::IconGlyph>,
    pub(crate) trigger_access_key: Option<char>,
    pub(crate) trigger_disabled: bool,
}

impl DropdownMenuOptions {
    /// 默认：关闭、非受控、激活后关闭、与菜单面板默认值。
    pub fn new() -> Self {
        Self {
            menu: MenuOptions::new(),
            open: MenuOpen::Uncontrolled(false),
            on_open_change: None,
            close_on_activate: true,
            trigger_icon: None,
            trigger_access_key: None,
            trigger_disabled: false,
        }
    }

    /// 整体替换菜单面板选项。
    #[must_use]
    pub fn menu(mut self, menu: MenuOptions) -> Self {
        self.menu = menu;
        self
    }

    /// 设置打开值来源。
    #[must_use]
    pub fn open(mut self, open: impl Into<MenuOpen>) -> Self {
        self.open = open.into();
        self
    }

    /// 设置打开值变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<MenuOpenChange>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 设置激活动作/复选/单选项后是否关闭整棵菜单。
    #[must_use]
    pub fn close_on_activate(mut self, close: bool) -> Self {
        self.close_on_activate = close;
        self
    }

    /// 在 trigger 标签前放置装饰图标。
    #[must_use]
    pub fn trigger_icon(mut self, icon: zenui_asset::IconGlyph) -> Self {
        self.trigger_icon = Some(icon);
        self
    }

    /// 声明 trigger 的 Alt 助记符。
    #[must_use]
    pub fn trigger_access_key(mut self, key: char) -> Self {
        self.trigger_access_key = Some(key);
        self
    }

    /// 禁用 trigger；禁用时不接受指针、键盘、助记符与辅助技术打开。
    #[must_use]
    pub fn trigger_disabled(mut self, disabled: bool) -> Self {
        self.trigger_disabled = disabled;
        self
    }

    /// 设置菜单的辅助技术名称。
    #[must_use]
    pub fn label(mut self, label: impl Into<Read<String>>) -> Self {
        self.menu = self.menu.label(label);
        self
    }

    /// 设置逻辑方向。
    #[must_use]
    pub fn direction(mut self, direction: RovingDirection) -> Self {
        self.menu = self.menu.direction(direction);
        self
    }

    /// 设置当前层循环策略。
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.menu = self.menu.wrap(wrap);
        self
    }

    /// 设置 typeahead 重置间隔。
    #[must_use]
    pub fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.menu = self.menu.typeahead_timeout(timeout);
        self
    }

    /// 设置勾选值来源。
    #[must_use]
    pub fn checked(mut self, checked: impl Into<MenuChecked>) -> Self {
        self.menu = self.menu.checked(checked);
        self
    }

    /// 设置勾选变化回调。
    #[must_use]
    pub fn on_checked(mut self, handler: impl Into<MenuCheckedChange>) -> Self {
        self.menu = self.menu.on_checked(handler);
        self
    }
}

impl Default for DropdownMenuOptions {
    fn default() -> Self {
        Self::new()
    }
}
