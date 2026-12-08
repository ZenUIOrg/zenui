//! 命令面板：模态搜索、分组结果、键盘优先导航与完整 UIA 语义。
//!
//! [`CommandPalette`] 把运行时的 `text-input` 编辑器、C04 选择模型、C03
//! roving 与 C05 弹层栈组合成一个窗口级模态搜索面。命令目录在挂载时固定；
//! 键入文本是唯一过滤条件（没有 typeahead），可见命令由标签、分组名与
//! 关键词匹配，外部过滤按结果携带的查询文本丢弃迟到结果。提交只改变
//! 已执行命令的选择值，Enter、指针与辅助技术选择共享同一条执行出口。
//!
//! 框架发布 `dialog` + `modal` 语义，B07 因此接管 Tab 循环、背景 inert 与
//! 关闭后的焦点恢复；打开/关闭阶段、dismiss 原因与受控提案来自
//! [`CommandPaletteController`]。快捷键只展示与描述，不注册全局按键。
//!
//! ```rust,ignore
//! let controller = CommandPaletteController::new(
//!     CommandPaletteOptions::default()
//!         .recents(vec!["open-file"])
//!         .on_select(move |key: String, _details| run(key)),
//! )?;
//! view! {
//!     <CommandPalette
//!         label="Command palette"
//!         commands={vec![
//!             CommandEntry::new("open-file", "Open file")
//!                 .group("File")
//!                 .shortcut("Ctrl+O"),
//!             CommandEntry::new("close-file", "Close file")
//!                 .group("File")
//!                 .keywords(["dismiss"]),
//!             CommandEntry::new("clear-history", "Clear history")
//!                 .group("History")
//!                 .disabled(true),
//!         ]}
//!         controller={controller}
//!     />
//! }
//! ```

mod controller;
mod options;
mod render;

#[cfg(test)]
mod tests;

pub use controller::CommandPaletteController;
pub use options::{
    CommandEntry, CommandExternal, CommandFilter, CommandMatches, CommandMatchesSource,
    CommandPaletteOpen, CommandPaletteOpenChange, CommandPaletteOptions, CommandPaletteQuery,
    CommandPaletteQueryChange, CommandPaletteSelectHandler, CommandRecents,
};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

/// 一个模态命令面板。
///
/// `label` 是框架与查询输入的共同可访问名称，空白标签在挂载期拒绝。
/// `commands` 是挂载期固定的命令目录：稳定键与标签必需，键在整张目录里
/// 唯一（包括隐藏命令）；分组、快捷键与关键词只影响显示与过滤。禁用命令
/// 仍显示并参与查询，但所有激活路径都跳过它；隐藏命令不进入场景与辅助
/// 功能树。
///
/// `controller` 持有打开值、查询来源、回调与列表配置。打开时焦点落在查询
/// 输入；Tab 在模态作用域内循环，关闭后焦点回到打开前的焦点身份。Enter
/// 执行活动命令并关闭，一次按键最多执行一次；Escape 与背板按下按选项关闭。
#[component(root = ::zenui_runtime)]
pub fn CommandPalette(
    label: impl Into<String>,
    commands: Vec<CommandEntry>,
    controller: CommandPaletteController,
) -> MountResult<MountPlan> {
    let label = label.into();
    let placeholder = controller.options().placeholder.clone();
    let inner = controller::mount(commands, label.clone(), controller)?;
    Ok(MountPlan::new(vec![render::root(
        &inner,
        &label,
        &placeholder,
    )]))
}
