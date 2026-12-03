//! 导航与折叠组件（Tabs、Accordion、Collapsible、SegmentedControl、
//! Toolbar、Pagination、Breadcrumb）的公共入口测试。
//!
//! 用例只经 `zenui::ui` 挂载组件，用 runtime 的公开输入入口驱动指针、键盘、
//! Alt 助记符与辅助技术 change；呈现快照提供角色、名称、状态与关系投影。
//! Windows UIA provider 的角色/模式映射由既有宿主测试覆盖。

mod accordion;
mod breadcrumb;
mod collapsible;
mod pagination;
mod segmented;
mod support;
mod tabs;
mod toolbar;
