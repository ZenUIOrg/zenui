//! 样式表与声明解析产物 AST 结构。

use std::collections::HashSet;
use std::sync::Arc;

use crate::at_rule::{
    ContainerQueryList, KeyframesRule, MediaQueryList, PropertyRule, SupportsCondition,
};
use crate::selector::SelectorList;
use crate::value::CssValue;

/// 样式表嵌套块（`@media`/`@container`/`@supports`/`@layer`/嵌套规则）允许的最大深度。
pub const MAX_BLOCK_DEPTH: usize = 32;

/// 附着在样式规则上的外层条件（`@media`、`@container`、`@supports`、`@starting-style`）。
#[derive(Clone, Debug, PartialEq)]
pub enum RuleCondition {
    /// `@media …`
    Media(MediaQueryList),
    /// `@container …`
    Container(ContainerQueryList),
    /// `@supports …`
    Supports(SupportsCondition),
    /// `@starting-style`
    StartingStyle,
}

/// 一条已解析的 CSS 声明。
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedDeclaration {
    /// 属性名（自定义属性保留原大小写；标准属性保持规范小写）。
    pub property: String,
    /// 去掉 `!important` 后的原始值文本（供诊断、语料与自定义属性回读）。
    pub raw_value: String,
    /// 符号保留的结构化值。
    pub value: CssValue,
    /// 是否携带 `!important`。
    pub important: bool,
}

/// 样式表中的一条顶层或展开后的规则。
#[derive(Clone, Debug, PartialEq)]
pub enum ParsedRule {
    /// 样式规则：选择器 + 声明列表 + 生效所需外层条件（以及 `FullCascade` 的可选 `@layer` 名）。
    Style {
        /// 选择器列表。
        selector: SelectorList,
        /// 声明列表，按源码顺序。
        declarations: Vec<ParsedDeclaration>,
        /// 包围本规则的条件链（由外到内，块内规则与嵌套子块共享单节点 `Arc` 零深拷贝放大）。
        conditions: Arc<[Arc<RuleCondition>]>,
        /// 若规则位于 `@layer` 块中（仅 `FullCascade`），记录限定层名（块内规则共享 `Arc<str>`）；
        /// 匿名 `@layer { … }` 分配互不冲突的合成段 `(anonymous#N)`，与外层父层及无层规则区分。
        layer: Option<Arc<str>>,
    },
    /// `@keyframes` 关键帧定义（保留包围它的条件链与可选 `@layer` 层名，供展开期 `@supports` 静态裁剪与跨层解析）。
    Keyframes {
        /// 关键帧规则体。
        rule: KeyframesRule,
        /// 包围本定义的条件链（由外到内）。
        conditions: Arc<[Arc<RuleCondition>]>,
        /// 若定义位于 `@layer` 块中（仅 `FullCascade`），记录限定层名。
        layer: Option<Arc<str>>,
    },
    /// `@property` 自定义属性登记（保留包围它的条件链与可选 `@layer` 层名）。
    Property {
        /// 自定义属性规则体。
        rule: PropertyRule,
        /// 包围本登记的条件链（由外到内）。
        conditions: Arc<[Arc<RuleCondition>]>,
        /// 若登记位于 `@layer` 块中（仅 `FullCascade`），记录限定层名。
        layer: Option<Arc<str>>,
    },
}

/// `FullCascade` 下单次 `@layer` 声明（语句或块）与其包围的文档级条件链。
///
/// 按 CSS Cascade 5，位于 `@media` / `@supports` 内的 `@layer` 仅在对应文档级条件
/// 激活时建立或参与层序；元素级 `@container` 与 `@starting-style` 不门控层序。
#[derive(Clone, Debug, PartialEq)]
pub struct LayerOrderDecl {
    /// 限定层名（具名段经 CSS 标识符转义，匿名块为 `(anonymous#N)`）。
    pub name: String,
    /// 包围本层声明的文档级条件链（仅保留 `Media` 与 `Supports`，由外到内，共享 `Arc` 切片）。
    pub conditions: Arc<[Arc<RuleCondition>]>,
}

/// 解析完成的一张样式表。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedSheet {
    /// 全部规则，按源码顺序。
    pub rules: Vec<ParsedRule>,
    /// 样式规则选择器声明的 class hook（按首次出现去重）。
    pub hooks: Vec<String>,
    /// `FullCascade` 下 `@layer a, b, c;`、`@layer name { … }` 或匿名 `@layer { … }` 声明的限定层名
    /// （按首次声明顺序；具名段经 CSS 标识符转义，匿名块分配不可碰撞的合成段 `(anonymous#N)`，
    /// 消费方按未转义 `.` 切分即可重建层级优先级）。
    pub layer_order: Vec<String>,
    /// 带文档级条件（`@media` / `@supports`）的 `@layer` 声明顺序；用于求值阶段跳过未激活条件块中的 `@layer`。
    pub layer_decls: Vec<LayerOrderDecl>,
}

impl ParsedSheet {
    /// 按当前保留的样式规则（按首次出现顺序）重新收集 class hook 列表。
    pub fn rebuild_hooks(&mut self) {
        self.hooks.clear();
        let mut seen = HashSet::new();
        for rule in &self.rules {
            if let ParsedRule::Style { selector, .. } = rule {
                selector.collect_class_hooks_into(&mut self.hooks, &mut seen);
            }
        }
    }
}
