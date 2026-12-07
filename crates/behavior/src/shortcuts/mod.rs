//! 分层快捷键注册表：按键与修饰键解析、命名 scope、层序排序、阻塞暂停、
//! 输入焦点门、重复按键门与 Escape 让位。
//!
//! 对齐 UI SDK 的 `foundation/shortcuts/{create-shortcuts,shortcut-order,shortcuts}.ts`；
//! 遵守 ZenUI 行为内核约定，注册表按实例持有（没有进程级全局单例），并通过
//! [`PopupStack`](crate::popup::PopupStack) 与 [`LayerOrder`](crate::popup::LayerOrder)
//! 与弹层栈协作。

mod chord;
mod registry;

pub use chord::{ShortcutChord, ShortcutParseError, ShortcutPlatform, ShortcutSpec};
pub use registry::{
    AllowInInput, ShortcutDiagnostic, ShortcutId, ShortcutInfo, ShortcutInput, ShortcutLayer,
    ShortcutOptions, ShortcutRegistry,
};
