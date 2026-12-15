//! `zenui-tailwind::order` 的核心递归值类型与稀疏变体位掩码（全部迭代实现，O(1) 调用栈、无无界分配）。

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// 功能变体的取值种类。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum VariantValueKind {
    /// 命名值（例如 `data-open` 中的 `open`、`min-md` 中的 `md`）。
    Named,
    /// 方括号任意值（例如 `data-[state=open]`、`min-[400px]`）。
    Arbitrary,
}

/// 功能变体的值。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VariantValue {
    /// 命名或任意值。
    pub kind: VariantValueKind,
    /// 原始值文本（已去掉外层 `[...]`）。
    pub value: String,
}

/// 变体修饰符（如 `group-hover/sidebar` 中的 `sidebar`）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VariantModifier {
    /// 修饰符是否是任意值 `[...]`。
    pub arbitrary: bool,
    /// 修饰符文本。
    pub value: String,
}

/// 解析后的 Tailwind 变体节点。
#[derive(Clone)]
pub enum Variant {
    /// 静态变体（如 `hover`、`focus`、`md`、`dark`）。
    Static {
        /// 变体根名。
        root: String,
    },
    /// 功能变体（如 `data-open`、`aria-[sort=ascending]`、`min-[400px]`、`@md/card`）。
    Functional {
        /// 变体根名（如 `data`、`aria`、`min`、`max`、`@`、`@min`、`@max`）。
        root: String,
        /// 可选取值。
        value: Option<VariantValue>,
        /// 可选修饰符（如容器名 `/sidebar`）。
        modifier: Option<VariantModifier>,
    },
    /// 复合变体（如 `group-hover/foo`、`peer-checked`、`not-hover`、`has-[h1]`、`in-focus`）。
    Compound {
        /// 复合变体根名（`not`、`group`、`peer`、`in`、`has`）。
        root: String,
        /// 内层变体（经 [`crate::utility::DesignSystem::parse_variant`] 共享缓存句柄，保持对象身份语义）。
        variant: Arc<Variant>,
        /// 可选修饰符。
        modifier: Option<VariantModifier>,
    },
    /// 任意选择器或任意 at-rule 变体（如 `[&_p]`、`[@media(width>=600px)]`）。
    Arbitrary {
        /// 去掉外层方括号后的选择器文本（下划线已还原为空格）。
        selector: String,
        /// 是否是相对任意变体（如 `has-[>img]` 中的内部片段）。
        relative: bool,
    },
}

impl Drop for Variant {
    fn drop(&mut self) {
        let mut cur = match self {
            Self::Compound { variant, .. } => std::mem::replace(
                variant,
                Arc::new(Self::Static {
                    root: String::new(),
                }),
            ),
            _ => return,
        };
        while let Ok(mut inner) = Arc::try_unwrap(cur) {
            cur = match &mut inner {
                Self::Compound { variant, .. } => std::mem::replace(
                    variant,
                    Arc::new(Self::Static {
                        root: String::new(),
                    }),
                ),
                _ => break,
            };
        }
    }
}

impl PartialEq for Variant {
    fn eq(&self, other: &Self) -> bool {
        let mut a = self;
        let mut z = other;
        loop {
            if std::ptr::eq(a, z) {
                return true;
            }
            match (a, z) {
                (Self::Static { root: ra }, Self::Static { root: rz }) => return ra == rz,
                (
                    Self::Functional {
                        root: ra,
                        value: va,
                        modifier: ma,
                    },
                    Self::Functional {
                        root: rz,
                        value: vz,
                        modifier: mz,
                    },
                ) => return ra == rz && va == vz && ma == mz,
                (
                    Self::Arbitrary {
                        selector: sa,
                        relative: ra,
                    },
                    Self::Arbitrary {
                        selector: sz,
                        relative: rz,
                    },
                ) => return sa == sz && ra == rz,
                (
                    Self::Compound {
                        root: ra,
                        variant: va,
                        modifier: ma,
                    },
                    Self::Compound {
                        root: rz,
                        variant: vz,
                        modifier: mz,
                    },
                ) => {
                    if ra != rz || ma != mz {
                        return false;
                    }
                    a = va.as_ref();
                    z = vz.as_ref();
                }
                _ => return false,
            }
        }
    }
}

impl Eq for Variant {}

impl Hash for Variant {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut cur = self;
        loop {
            std::mem::discriminant(cur).hash(state);
            match cur {
                Self::Static { root } => {
                    root.hash(state);
                    break;
                }
                Self::Functional {
                    root,
                    value,
                    modifier,
                } => {
                    root.hash(state);
                    value.hash(state);
                    modifier.hash(state);
                    break;
                }
                Self::Arbitrary { selector, relative } => {
                    selector.hash(state);
                    relative.hash(state);
                    break;
                }
                Self::Compound {
                    root,
                    variant,
                    modifier,
                } => {
                    root.hash(state);
                    modifier.hash(state);
                    cur = variant.as_ref();
                }
            }
        }
    }
}

impl fmt::Debug for Variant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut cur = self;
        let mut depth = 0usize;
        loop {
            match cur {
                Self::Compound {
                    root,
                    variant,
                    modifier,
                } => {
                    write!(
                        f,
                        "Compound {{ root: {root:?}, modifier: {modifier:?}, variant: "
                    )?;
                    depth += 1;
                    cur = variant.as_ref();
                }
                Self::Static { root } => {
                    f.debug_struct("Static").field("root", root).finish()?;
                    break;
                }
                Self::Functional {
                    root,
                    value,
                    modifier,
                } => {
                    f.debug_struct("Functional")
                        .field("root", root)
                        .field("value", value)
                        .field("modifier", modifier)
                        .finish()?;
                    break;
                }
                Self::Arbitrary { selector, relative } => {
                    f.debug_struct("Arbitrary")
                        .field("selector", selector)
                        .field("relative", relative)
                        .finish()?;
                    break;
                }
            }
        }
        for _ in 0..depth {
            f.write_str(" }")?;
        }
        Ok(())
    }
}

impl Variant {
    /// 变体根名；任意变体没有根名。
    pub fn root(&self) -> Option<&str> {
        match self {
            Self::Static { root } | Self::Functional { root, .. } | Self::Compound { root, .. } => {
                Some(root.as_str())
            }
            Self::Arbitrary { .. } => None,
        }
    }
}

/// Tailwind 编译产出的最小 AST 节点（供 `property-sort` BFS 计算与规则拼装共用）。
pub enum AstNode {
    /// 单条 CSS 声明；`value == None` 对应 JS 的 `undefined`（`property-sort` 跳过）。
    Declaration {
        /// 属性名。
        property: String,
        /// 属性值；`Some("")` 合法并计入 `count`，`None` 跳过。
        value: Option<String>,
        /// 是否 `!important`。
        important: bool,
    },
    /// 嵌套样式规则（如 `:where(& > :not(:last-child))`）。
    Rule {
        /// 选择器文本。
        selector: String,
        /// 子节点。
        nodes: Vec<AstNode>,
    },
    /// 嵌套 at-rule（如 `@media`、`@supports`、`@container`）。
    AtRule {
        /// 含 `@` 前缀的规则名（如 `"@media"`）。
        name: String,
        /// 规则参数（如 `"(min-width: 48rem)"`）。
        params: String,
        /// 子节点。
        nodes: Vec<AstNode>,
    },
    /// 提升到样式表顶层的 `@property` 等节点（`property-sort` 忽略此种类）。
    AtRoot {
        /// 提升到顶层的子节点。
        nodes: Vec<AstNode>,
    },
}

/// 自定义工具 AST 允许的最大嵌套层数（防止外部构造超深 AST 触发栈溢出）。
pub(crate) const MAX_CUSTOM_UTILITY_AST_DEPTH: usize = 64;

/// 自定义工具 AST 允许的最大节点总数（防止外部构造超大 AST 放大编译内存）。
pub(crate) const MAX_CUSTOM_UTILITY_AST_NODES: usize = 4_096;

impl Drop for AstNode {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Rule { nodes, .. } | Self::AtRule { nodes, .. } | Self::AtRoot { nodes } => {
                stack.append(nodes);
            }
            Self::Declaration { .. } => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Rule { nodes, .. } | Self::AtRule { nodes, .. } | Self::AtRoot { nodes } => {
                    stack.append(nodes);
                }
                Self::Declaration { .. } => {}
            }
        }
    }
}

impl Clone for AstNode {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Enter(&'a AstNode),
            BuildRule(String, usize),
            BuildAtRule(String, String, usize),
            BuildAtRoot(usize),
        }
        let mut frames = vec![Frame::Enter(self)];
        let mut values: Vec<AstNode> = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Enter(node) => match node {
                    Self::Declaration {
                        property,
                        value,
                        important,
                    } => values.push(Self::Declaration {
                        property: property.clone(),
                        value: value.clone(),
                        important: *important,
                    }),
                    Self::Rule { selector, nodes } => {
                        frames.push(Frame::BuildRule(selector.clone(), nodes.len()));
                        for child in nodes.iter().rev() {
                            frames.push(Frame::Enter(child));
                        }
                    }
                    Self::AtRule {
                        name,
                        params,
                        nodes,
                    } => {
                        frames.push(Frame::BuildAtRule(
                            name.clone(),
                            params.clone(),
                            nodes.len(),
                        ));
                        for child in nodes.iter().rev() {
                            frames.push(Frame::Enter(child));
                        }
                    }
                    Self::AtRoot { nodes } => {
                        frames.push(Frame::BuildAtRoot(nodes.len()));
                        for child in nodes.iter().rev() {
                            frames.push(Frame::Enter(child));
                        }
                    }
                },
                Frame::BuildRule(selector, count) => {
                    let nodes = values.split_off(values.len() - count);
                    values.push(Self::Rule { selector, nodes });
                }
                Frame::BuildAtRule(name, params, count) => {
                    let nodes = values.split_off(values.len() - count);
                    values.push(Self::AtRule {
                        name,
                        params,
                        nodes,
                    });
                }
                Frame::BuildAtRoot(count) => {
                    let nodes = values.split_off(values.len() - count);
                    values.push(Self::AtRoot { nodes });
                }
            }
        }
        values.pop().expect("AstNode clone produces one root")
    }
}

impl PartialEq for AstNode {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (
                    Self::Declaration {
                        property: pa,
                        value: va,
                        important: ia,
                    },
                    Self::Declaration {
                        property: pb,
                        value: vb,
                        important: ib,
                    },
                ) => {
                    if pa != pb || va != vb || ia != ib {
                        return false;
                    }
                }
                (
                    Self::Rule {
                        selector: sa,
                        nodes: na,
                    },
                    Self::Rule {
                        selector: sb,
                        nodes: nb,
                    },
                ) => {
                    if sa != sb || na.len() != nb.len() {
                        return false;
                    }
                    for (ca, cb) in na.iter().zip(nb.iter()) {
                        stack.push((ca, cb));
                    }
                }
                (
                    Self::AtRule {
                        name: na,
                        params: pa,
                        nodes: ca,
                    },
                    Self::AtRule {
                        name: nb,
                        params: pb,
                        nodes: cb,
                    },
                ) => {
                    if na != nb || pa != pb || ca.len() != cb.len() {
                        return false;
                    }
                    for (xa, xb) in ca.iter().zip(cb.iter()) {
                        stack.push((xa, xb));
                    }
                }
                (Self::AtRoot { nodes: na }, Self::AtRoot { nodes: nb }) => {
                    if na.len() != nb.len() {
                        return false;
                    }
                    for (ca, cb) in na.iter().zip(nb.iter()) {
                        stack.push((ca, cb));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

impl Eq for AstNode {}

impl fmt::Debug for AstNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Item<'a> {
            Node(&'a AstNode),
            Lit(&'static str),
        }
        let mut stack = vec![Item::Node(self)];
        while let Some(item) = stack.pop() {
            match item {
                Item::Lit(s) => f.write_str(s)?,
                Item::Node(node) => match node {
                    Self::Declaration {
                        property,
                        value,
                        important,
                    } => f
                        .debug_struct("Declaration")
                        .field("property", property)
                        .field("value", value)
                        .field("important", important)
                        .finish()?,
                    Self::Rule { selector, nodes } => {
                        write!(f, "Rule {{ selector: {selector:?}, nodes: [")?;
                        stack.push(Item::Lit("] }"));
                        for (i, child) in nodes.iter().enumerate().rev() {
                            stack.push(Item::Node(child));
                            if i > 0 {
                                stack.push(Item::Lit(", "));
                            }
                        }
                    }
                    Self::AtRule {
                        name,
                        params,
                        nodes,
                    } => {
                        write!(f, "AtRule {{ name: {name:?}, params: {params:?}, nodes: [")?;
                        stack.push(Item::Lit("] }"));
                        for (i, child) in nodes.iter().enumerate().rev() {
                            stack.push(Item::Node(child));
                            if i > 0 {
                                stack.push(Item::Lit(", "));
                            }
                        }
                    }
                    Self::AtRoot { nodes } => {
                        f.write_str("AtRoot { nodes: [")?;
                        stack.push(Item::Lit("] }"));
                        for (i, child) in nodes.iter().enumerate().rev() {
                            stack.push(Item::Node(child));
                            if i > 0 {
                                stack.push(Item::Lit(", "));
                            }
                        }
                    }
                },
            }
        }
        Ok(())
    }
}

impl AstNode {
    /// 迭代校验 AST 列表的嵌套深度与总节点数是否在安全预算内（O(1) 调用栈且辅助栈不超过 `max_nodes`）。
    pub(crate) fn within_bounds(nodes: &[Self], max_depth: usize, max_nodes: usize) -> bool {
        if nodes.len() > max_nodes || (!nodes.is_empty() && max_depth == 0) {
            return false;
        }
        let mut stack: Vec<(&Self, usize)> = Vec::with_capacity(nodes.len().min(64));
        for node in nodes {
            stack.push((node, 1));
        }
        let mut visited = 0usize;
        while let Some((node, depth)) = stack.pop() {
            visited += 1;
            match node {
                Self::Declaration { .. } => {}
                Self::Rule { nodes, .. } | Self::AtRule { nodes, .. } | Self::AtRoot { nodes } => {
                    if nodes.is_empty() {
                        continue;
                    }
                    if depth >= max_depth {
                        return false;
                    }
                    let remaining = max_nodes
                        .saturating_sub(visited)
                        .saturating_sub(stack.len());
                    if nodes.len() > remaining {
                        return false;
                    }
                    for child in nodes {
                        stack.push((child, depth + 1));
                    }
                }
            }
        }
        true
    }

    /// 构造普通声明节点。
    pub fn decl(property: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Declaration {
            property: property.into(),
            value: Some(value.into()),
            important: false,
        }
    }

    /// 构造值为 `None`（JS `undefined`）的声明节点。
    pub fn empty_decl(property: impl Into<String>) -> Self {
        Self::Declaration {
            property: property.into(),
            value: None,
            important: false,
        }
    }

    /// 构造嵌套规则节点。
    pub fn rule(selector: impl Into<String>, nodes: Vec<AstNode>) -> Self {
        Self::Rule {
            selector: selector.into(),
            nodes,
        }
    }

    /// 构造嵌套 at-rule 节点。
    pub fn at_rule(
        name: impl Into<String>,
        params: impl Into<String>,
        nodes: Vec<AstNode>,
    ) -> Self {
        Self::AtRule {
            name: name.into(),
            params: params.into(),
            nodes,
        }
    }

    /// 构造 `at-root` 节点。
    pub fn at_root(nodes: Vec<AstNode>) -> Self {
        Self::AtRoot { nodes }
    }
}

/// 任意位宽的稀疏变体位掩码（精确等价于 Tailwind `compile.ts` 中的 `BigInt` `1n << BigInt(rank)`）。
///
/// 按字下标严格升序仅存非零 64 位字，确保 `set_bit(usize::MAX)` 仅占 O(1) 内存、永不溢出或 panic。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariantMask {
    /// 稀疏小端非零字列表：`(word_index, bits)`，`word_index` 严格升序且 `bits != 0`。
    words: Vec<(usize, u64)>,
}

impl VariantMask {
    /// 全零掩码（无变体）。
    pub const fn empty() -> Self {
        Self { words: Vec::new() }
    }

    /// 置位第 `bit` 位（任意 `0..=usize::MAX` 均安全无分配爆炸）。
    pub fn set_bit(&mut self, bit: usize) {
        let word = bit / 64;
        let mask = 1u64 << (bit % 64);
        match self.words.binary_search_by_key(&word, |&(w, _)| w) {
            Ok(idx) => self.words[idx].1 |= mask,
            Err(idx) => self.words.insert(idx, (word, mask)),
        }
    }

    /// 掩码是否为全零。
    pub fn is_zero(&self) -> bool {
        self.words.is_empty()
    }
}

impl Ord for VariantMask {
    fn cmp(&self, other: &Self) -> Ordering {
        let mut a = self.words.iter().rev();
        let mut b = other.words.iter().rev();
        loop {
            match (a.next(), b.next()) {
                (Some(&(wa, va)), Some(&(wb, vb))) => match wa.cmp(&wb).then_with(|| va.cmp(&vb)) {
                    Ordering::Equal => continue,
                    ord => return ord,
                },
                (Some(_), None) => return Ordering::Greater,
                (None, Some(_)) => return Ordering::Less,
                (None, None) => return Ordering::Equal,
            }
        }
    }
}

impl PartialOrd for VariantMask {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
