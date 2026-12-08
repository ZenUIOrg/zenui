//! roving focus 与 typeahead 行为的集成 harness。
//!
//! 用例只经 `zenui_behavior::roving` 与 `zenui_behavior::kernel` 的公开 API
//! 驱动状态机；目标使用可比较的静态标签代替 `ElementRef`，不挂载 runtime、
//! 不读取 renderer 或宿主类型。typeahead 的时钟经事件载荷注入，另有经
//! `BehaviorHost` + `FakeClock` 的注入时钟用例。

#![allow(unused_braces)]

mod collection_scope;
mod composition;
mod focus;
mod memory;
mod movement;
mod support;
mod typeahead;
