//! 字段行为集成用例：关系解析、目标失效与表单合成。
//!
//! 纯状态机与表单模型用例留在 `zenui-behavior` crate 内；这里验证字段目标
//! 经显式宏根挂载到 runtime 后解析成已提交 NodeId，以及字段 host 与表单
//! 模型的组合决定提交。behavior 层的顶层测试目标预算由
//! kernel/locale/selection 占满，因此本组用例随 kernel harness 一起编译，
//! 不新增顶层目标。

#![allow(unused_braces)]

mod form;
mod relations;
