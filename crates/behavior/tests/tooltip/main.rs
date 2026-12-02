//! tooltip / hover card 行为集成 harness。
//!
//! 全部用例 headless：行为只消费事件与注入时钟，产出类型化命令与计时器
//! 命令；overlay 呈现、箭头绘制与 UIA 树不在本层。按主题拆分文件，全部
//! 留在 behavior 层的顶层目标预算内。

mod dismiss;
mod focus;
mod hover;
mod intent;
mod lifecycle;
mod motion;
mod support;
