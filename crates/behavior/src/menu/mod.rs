//! 菜单导航行为：根开合、层级移动、子菜单、typeahead 与可勾选项。
//!
//! [`MenuBehavior`] 面向窗口内 `role="menu"` 菜单与 dropdown menu：每个
//! 菜单层级是一个垂直 roving 组，子菜单项挂载一层新的导航状态。行为组合
//! [`RovingBehavior`](crate::roving::RovingBehavior) 完成上下移动、Home/End、
//! 循环、禁用跳过与 typeahead，自身只拥有菜单结构特有的部分：
//!
//! - 根菜单的打开/关闭与焦点还原；`focus_return` 控制关闭时是否发出
//!   还焦点的命令（根还给 trigger，子菜单还给父项）。它默认开启；与
//!   popup 的 `FocusRestore::Trigger` 组合时关闭它，让 popup 成为唯一
//!   的焦点还原所有者。
//! - 左右方向键打开/关闭子菜单；RTL 下左右交换，上下与 Home/End 不变。
//! - Enter/Space 或指针激活：动作项发 `Activate`，复选项翻转，单选项按
//!   同层同组互斥；`close_on_activate` 控制激活后是否关闭整棵菜单。
//! - Escape 先关最深层子菜单，根层再关根菜单；关闭顺序与关闭命令都从
//!   最深子菜单到根。
//! - 受控模式下根打开值与勾选值由父级拥有，交互只产生意图；等待同步
//!   期间忽略导航。子菜单开合仍是内部导航，不属于受控值。
//!
//! 行为不渲染、不定时、不读取平台输入或元素几何；适配器把已提交输入
//! 翻译成 [`MenuEvent`]，并把命令落到 overlay 的 `open`、焦点与面板呈现。

mod behavior;
mod config;
mod event;
mod item;
mod state;

pub use behavior::MenuBehavior;
pub use config::{MenuConfig, MenuOwnership};
pub use event::MenuEvent;
pub use item::{MenuItem, MenuItemKind, RadioGroup};
pub use state::MenuState;
