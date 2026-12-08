//! popup 行为集成 harness。
//!
//! 纯模型用例不挂载界面：行为只消费事件、产出类型化命令与变化，适配器负责
//! 把命令落到 overlay `open` 与元素引用。按主题拆分文件，全部留在 behavior
//! 层的顶层目标预算内。

mod controlled;
mod dismiss;
mod facts;
mod layers;
mod lifecycle;
mod nesting;
mod shortcuts;
mod stale;
mod support;
