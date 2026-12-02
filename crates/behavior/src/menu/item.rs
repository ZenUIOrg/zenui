//! 菜单项：命令目标、显示文本、类型与勾选状态。

/// 单选菜单项的组标识。
///
/// 组只在同一菜单层级内比较：同一层中同组的 `menuitemradio` 顶多有一项
/// 处于勾选状态。不同层或不同组互不影响。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RadioGroup(u32);

impl RadioGroup {
    /// 用组数值构造。
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    /// 组数值。
    pub const fn value(self) -> u32 {
        self.0
    }
}

/// 菜单项的交互类型。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MenuItemKind<T> {
    /// 普通动作项；激活产生 `Activate`。
    Action,
    /// 复选项；激活翻转自身的勾选值。
    Checkbox,
    /// 单选项；激活勾选自身并取消同层同组其它项。
    Radio {
        /// 单选组标识。
        group: RadioGroup,
    },
    /// 子菜单项；激活或横向打开方向键展开子菜单。
    Submenu {
        /// 子菜单 overlay 的目标，用于 `Open`/`Close`。
        target: T,
        /// 子菜单项，顺序即逻辑顺序。
        items: Vec<MenuItem<T>>,
    },
}

/// 菜单项。
///
/// `target` 是行为产生 `Activate`/`Focus` 命令时携带的值；子菜单项另有
/// 一个 overlay 目标。`label` 只参与 typeahead 前缀匹配，不参与渲染。
/// `checked` 对普通动作项与子菜单项没有语义，`SetChecked` 会忽略它们。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem<T> {
    target: T,
    label: String,
    disabled: bool,
    checked: bool,
    kind: MenuItemKind<T>,
}

impl<T> MenuItem<T> {
    /// 创建一个普通动作项。
    pub fn action(target: T, label: impl Into<String>) -> Self {
        Self {
            target,
            label: label.into(),
            disabled: false,
            checked: false,
            kind: MenuItemKind::Action,
        }
    }

    /// 创建一个复选项。
    pub fn checkbox(target: T, label: impl Into<String>, checked: bool) -> Self {
        Self {
            target,
            label: label.into(),
            disabled: false,
            checked,
            kind: MenuItemKind::Checkbox,
        }
    }

    /// 创建一个单选项。
    pub fn radio(target: T, label: impl Into<String>, group: RadioGroup, checked: bool) -> Self {
        Self {
            target,
            label: label.into(),
            disabled: false,
            checked,
            kind: MenuItemKind::Radio { group },
        }
    }

    /// 创建一个子菜单项；`submenu` 是子菜单 overlay 的目标。
    pub fn submenu(
        target: T,
        submenu: T,
        label: impl Into<String>,
        items: impl IntoIterator<Item = MenuItem<T>>,
    ) -> Self {
        Self {
            target,
            label: label.into(),
            disabled: false,
            checked: false,
            kind: MenuItemKind::Submenu {
                target: submenu,
                items: items.into_iter().collect(),
            },
        }
    }

    /// 设置禁用标记。
    #[must_use]
    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置初始勾选值；只对复选项与单选项有意义。
    #[must_use]
    pub fn with_checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// 激活/焦点命令携带的目标。
    pub const fn target(&self) -> &T {
        &self.target
    }

    /// typeahead 匹配用的显示文本。
    pub fn label(&self) -> &str {
        &self.label
    }

    /// 项是否禁用；禁用项不参与导航、typeahead 与激活。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// 复选项或单选项当前是否勾选。
    pub const fn is_checked(&self) -> bool {
        self.checked
    }

    /// 项的交互类型。
    pub const fn kind(&self) -> &MenuItemKind<T> {
        &self.kind
    }

    /// 子菜单 overlay 的目标；非子菜单项为 `None`。
    pub const fn submenu_target(&self) -> Option<&T> {
        match &self.kind {
            MenuItemKind::Submenu { target, .. } => Some(target),
            _ => None,
        }
    }

    /// 子菜单项列表；非子菜单项为 `None`。
    pub fn submenu_items(&self) -> Option<&[MenuItem<T>]> {
        match &self.kind {
            MenuItemKind::Submenu { items, .. } => Some(items),
            _ => None,
        }
    }

    pub(crate) fn set_checked_value(&mut self, checked: bool) {
        self.checked = checked;
    }

    pub(crate) fn submenu_items_mut(&mut self) -> Option<&mut Vec<MenuItem<T>>> {
        match &mut self.kind {
            MenuItemKind::Submenu { items, .. } => Some(items),
            _ => None,
        }
    }
}
