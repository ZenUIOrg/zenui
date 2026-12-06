//! 钉住的 Tailwind CSS 4.3.5 参考数据：级联顺序表、主题表、preflight 与语料。
//!
//! 本 crate 是 Tailwind 前端的数据层，属于词汇层，不依赖任何 workspace crate。
//! 它只提供数据与读取入口，不解析候选，也不参与级联；顺序表、主题表与
//! preflight 由 `data/extract_tables.py` 从钉住的源码提取，语料由
//! `corpus/generate.mjs` 用 Tailwind CLI 与无头 Chrome 生成。升级 Tailwind 时
//! 重新生成两者并跑语料。
//!
//! 数据的出处是表头里的 commit、源文件与 sha256；仓库内的测试只断言表的内部
//! 不变量，重新提取与比对由脚本完成（参考克隆在仓库之外）。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod tables;

#[cfg(test)]
pub(crate) mod digest;

#[cfg(test)]
mod corpus;
