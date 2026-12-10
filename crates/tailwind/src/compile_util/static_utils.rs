//! Tailwind CSS 4.3.5 静态工具类表查找与唯一主题相关静态工具 `container`。
//!
//! 全部 889 个纯静态工具直接从钉住的 `data/static-utilities.tsv` O(1) 读取；
//! 仅 `container` 依赖主题 `--breakpoint-*` 列表，按 Tailwind `compareBreakpoints` 升序
//! 生成 `@media (width >= <bp>) { max-width: <bp> }`。

use std::cmp::Ordering;

use crate::order::{AstNode, BreakpointDirection, total_cmp_breakpoints};
use crate::tables::static_utilities;

use super::ThemeLookup;

/// 判断给定静态类名是否已注册（全部 889 纯静态工具 + `container`）。
pub(super) fn has_static_utility(name: &str) -> bool {
    name == "container" || static_utilities::has(name)
}

/// 展开静态工具类为 CSS AST 节点列表。
pub(super) fn compile_static_utility(theme: &ThemeLookup, name: &str) -> Option<Vec<AstNode>> {
    if name == "container" {
        return Some(compile_container_component(theme));
    }
    static_utilities::get(name).map(<[AstNode]>::to_vec)
}

fn compile_container_component(theme: &ThemeLookup) -> Vec<AstNode> {
    let mut widths: Vec<String> = theme.breakpoints().into_values().collect();
    widths.sort_by(|a, z| {
        let ord = total_cmp_breakpoints(a, z, BreakpointDirection::Asc);
        if ord == Ordering::Equal {
            a.cmp(z)
        } else {
            ord
        }
    });
    let mut nodes = Vec::with_capacity(2 + widths.len());
    nodes.push(AstNode::decl("--tw-sort", "--tw-container-component"));
    nodes.push(AstNode::decl("width", "100%"));
    for width in widths {
        nodes.push(AstNode::AtRule {
            name: "@media".to_owned(),
            params: format!("(width >= {width})"),
            nodes: vec![AstNode::decl("max-width", width)],
        });
    }
    nodes
}
