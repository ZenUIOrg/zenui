//! Tailwind CSS 4.3.5 统一值词法树（对应上游 `Y(e)` 与 `B(ast)`）。
//!
//! 统一供 `candidate::decode_arbitrary_value` 与 `compile_util::shadows::replace_shadow_colors`
//! 共享，采用扁平索引数组 + 显式栈迭代实现，保证每轮严格推进索引、无递归栈溢出、无 UTF-8 切半风险。

use std::borrow::Cow;

/// 顶层遇到未配对 `)` 时的处理模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnmatchedCloseParen {
    /// 对齐 Tailwind 4.3.5 `Y(e)` 原生语义：栈空遇 `)` 时丢弃当前未提交残词与 `)` 本身。
    DiscardWordAndParen,
    /// 防御性保留顶层 `)` 为字词节点（供外部直接调用 `decode_arbitrary_value` 保持无损）。
    KeepAsWord,
}

/// 扁平索引值词法树节点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FlatValueNode {
    /// 连续非分隔字词（含引号字面量或 `/`）。
    Word(String),
    /// 连续分隔符序列（`,`/`:`/`=`/`>`/`<`/`\n`/` `/`\t`）。
    Separator(String),
    /// 函数调用节点（`name(...)`）。
    Function {
        /// 函数名（可能为空，表示纯括号分组 `(...)`）。
        value: String,
        /// 子节点在 `FlatValueAst::nodes` 中的索引列表。
        children: Vec<usize>,
        /// 是否遇到配对的 `)` 闭合。
        closed: bool,
    },
}

/// 扁平索引值词法树。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FlatValueAst {
    pub(crate) nodes: Vec<FlatValueNode>,
    pub(crate) roots: Vec<usize>,
}

fn is_value_ast_separator(c: char) -> bool {
    matches!(c, ',' | ':' | '=' | '>' | '<' | '\n' | ' ' | '\t')
}

impl FlatValueAst {
    /// 按 Tailwind 4.3.5 值词法器 `Y(e)` 解析输入串为扁平索引 AST。
    pub(crate) fn parse(raw: &str, unmatched_close: UnmatchedCloseParen) -> Self {
        let normalized = if raw.contains("\r\n") {
            Cow::Owned(raw.replace("\r\n", "\n"))
        } else {
            Cow::Borrowed(raw)
        };
        let chars: Vec<char> = normalized.chars().collect();
        let mut nodes: Vec<FlatValueNode> = Vec::new();
        let mut roots: Vec<usize> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        let mut word = String::new();
        let mut i = 0;

        let push_node = |nodes: &mut Vec<FlatValueNode>,
                         roots: &mut Vec<usize>,
                         stack: &[usize],
                         node: FlatValueNode|
         -> usize {
            let id = nodes.len();
            nodes.push(node);
            if let Some(&parent) = stack.last() {
                if let FlatValueNode::Function { children, .. } = &mut nodes[parent] {
                    children.push(id);
                }
            } else {
                roots.push(id);
            }
            id
        };

        while i < chars.len() {
            let ch = chars[i];
            match ch {
                '\\' => {
                    word.push('\\');
                    if let Some(&next) = chars.get(i + 1) {
                        word.push(next);
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                '/' => {
                    if !word.is_empty() {
                        push_node(
                            &mut nodes,
                            &mut roots,
                            &stack,
                            FlatValueNode::Word(std::mem::take(&mut word)),
                        );
                    }
                    push_node(
                        &mut nodes,
                        &mut roots,
                        &stack,
                        FlatValueNode::Word("/".to_owned()),
                    );
                    i += 1;
                }
                c if is_value_ast_separator(c) => {
                    if !word.is_empty() {
                        push_node(
                            &mut nodes,
                            &mut roots,
                            &stack,
                            FlatValueNode::Word(std::mem::take(&mut word)),
                        );
                    }
                    let start = i;
                    i += 1;
                    while i < chars.len() && is_value_ast_separator(chars[i]) {
                        i += 1;
                    }
                    let sep: String = chars[start..i].iter().collect();
                    push_node(
                        &mut nodes,
                        &mut roots,
                        &stack,
                        FlatValueNode::Separator(sep),
                    );
                }
                '\'' | '"' => {
                    let q = ch;
                    let start = i;
                    let mut end = i;
                    let mut j = i + 1;
                    while j < chars.len() {
                        if chars[j] == '\\' {
                            j += 2;
                            continue;
                        }
                        if chars[j] == q {
                            end = j;
                            break;
                        }
                        j += 1;
                    }
                    for &c in &chars[start..=end] {
                        word.push(c);
                    }
                    i = end + 1;
                }
                '(' => {
                    let fn_name = std::mem::take(&mut word);
                    let id = push_node(
                        &mut nodes,
                        &mut roots,
                        &stack,
                        FlatValueNode::Function {
                            value: fn_name,
                            children: Vec::new(),
                            closed: matches!(
                                unmatched_close,
                                UnmatchedCloseParen::DiscardWordAndParen
                            ),
                        },
                    );
                    stack.push(id);
                    i += 1;
                }
                ')' => {
                    if let Some(id) = stack.pop() {
                        if !word.is_empty() {
                            let w_id = nodes.len();
                            nodes.push(FlatValueNode::Word(std::mem::take(&mut word)));
                            if let FlatValueNode::Function { children, .. } = &mut nodes[id] {
                                children.push(w_id);
                            }
                        }
                        if let FlatValueNode::Function { closed, .. } = &mut nodes[id] {
                            *closed = true;
                        }
                    } else {
                        match unmatched_close {
                            UnmatchedCloseParen::DiscardWordAndParen => {
                                word.clear();
                            }
                            UnmatchedCloseParen::KeepAsWord => {
                                if !word.is_empty() {
                                    push_node(
                                        &mut nodes,
                                        &mut roots,
                                        &stack,
                                        FlatValueNode::Word(std::mem::take(&mut word)),
                                    );
                                }
                                push_node(
                                    &mut nodes,
                                    &mut roots,
                                    &stack,
                                    FlatValueNode::Word(")".to_owned()),
                                );
                            }
                        }
                    }
                    i += 1;
                }
                _ => {
                    word.push(ch);
                    i += 1;
                }
            }
        }
        if !word.is_empty() {
            // Tailwind 4.3.5 `Y()` 在 EOF 直接把未提交残词推入顶层 roots，而非挂进未闭合函数子节点；
            // `KeepAsWord` 仅供 `decode_arbitrary_value` 保持无损往返，继续沿当前栈挂接。
            let target_stack: &[usize] = match unmatched_close {
                UnmatchedCloseParen::DiscardWordAndParen => &[],
                UnmatchedCloseParen::KeepAsWord => &stack,
            };
            push_node(
                &mut nodes,
                &mut roots,
                target_stack,
                FlatValueNode::Word(word),
            );
        }
        Self { nodes, roots }
    }

    /// 迭代序列化单个节点（含其完整子树）到字符串。
    pub(crate) fn serialize_node(&self, node_id: usize) -> String {
        let mut out = String::new();
        self.serialize_ids(&[node_id], &mut out);
        out
    }

    /// 迭代序列化整棵 AST（对应 Tailwind 4.3.5 `B(ast)`）。
    pub(crate) fn serialize_into(&self, out: &mut String) {
        self.serialize_ids(&self.roots, out);
    }

    /// 迭代序列化整棵 AST，并将指定顶层根索引 `target_root_pos` 替换为 `replacement`。
    pub(crate) fn serialize_with_root_replacement(
        &self,
        target_root_pos: usize,
        replacement: &str,
    ) -> String {
        let mut out = String::new();
        for (pos, &root_id) in self.roots.iter().enumerate() {
            if pos == target_root_pos {
                out.push_str(replacement);
            } else {
                self.serialize_ids(&[root_id], &mut out);
            }
        }
        out
    }

    pub(crate) fn serialize_ids(&self, start_ids: &[usize], out: &mut String) {
        enum Step {
            Node(usize),
            CloseParen,
        }
        let mut work: Vec<Step> = start_ids.iter().rev().map(|&id| Step::Node(id)).collect();
        while let Some(step) = work.pop() {
            match step {
                Step::CloseParen => out.push(')'),
                Step::Node(id) => match &self.nodes[id] {
                    FlatValueNode::Word(w) | FlatValueNode::Separator(w) => out.push_str(w),
                    FlatValueNode::Function {
                        value,
                        children,
                        closed,
                    } => {
                        out.push_str(value);
                        out.push('(');
                        if *closed {
                            work.push(Step::CloseParen);
                        }
                        for &cid in children.iter().rev() {
                            work.push(Step::Node(cid));
                        }
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmatched_close_paren_terminates_and_matches_tailwind_value_parser() {
        let ast1 = FlatValueAst::parse("0 2px ) red", UnmatchedCloseParen::DiscardWordAndParen);
        let mut out1 = String::new();
        ast1.serialize_into(&mut out1);
        assert_eq!(out1, "0 2px  red");

        let ast2 = FlatValueAst::parse("0 2px foo) red", UnmatchedCloseParen::DiscardWordAndParen);
        let mut out2 = String::new();
        ast2.serialize_into(&mut out2);
        assert_eq!(out2, "0 2px  red");

        let ast3 = FlatValueAst::parse("))))", UnmatchedCloseParen::DiscardWordAndParen);
        assert!(ast3.roots.is_empty());

        let ast4 = FlatValueAst::parse("a)b", UnmatchedCloseParen::KeepAsWord);
        let mut out4 = String::new();
        ast4.serialize_into(&mut out4);
        assert_eq!(out4, "a)b");

        // Tailwind `Y()`/`B()` 在未闭合 `(` 遇 EOF 时始终闭合函数并把残词推入顶层 roots。
        let ast5 = FlatValueAst::parse("var(--a", UnmatchedCloseParen::DiscardWordAndParen);
        let mut out5 = String::new();
        ast5.serialize_into(&mut out5);
        assert_eq!(out5, "var()--a");

        let ast6 = FlatValueAst::parse("--spacing(4 ", UnmatchedCloseParen::DiscardWordAndParen);
        let mut out6 = String::new();
        ast6.serialize_into(&mut out6);
        assert_eq!(out6, "--spacing(4 )");

        let ast7 = FlatValueAst::parse("var(--a", UnmatchedCloseParen::KeepAsWord);
        let mut out7 = String::new();
        ast7.serialize_into(&mut out7);
        assert_eq!(out7, "var(--a");
    }
}
