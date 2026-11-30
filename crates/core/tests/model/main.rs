//! core 模型 harness：生命周期、查询、事务、行集、焦点结算与回归用例。
//!
//! 子模块保留原顶层集成目标的用例与断言；私有测试仍在拥有行为的模块内。

mod focus_settlement;
mod generic_rows;
mod lifecycle;
mod queries;
mod regressions;
mod rowset;
mod transactions;
