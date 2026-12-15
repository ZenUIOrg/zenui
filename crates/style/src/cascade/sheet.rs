//! 样式表、规则、级联键与有界表驻留池。
//!
//! 保持 [`Sheet`] 为 `Copy` 且无 `Drop` 胶水，使 `zenui-macro` 的 `const` 作用域表与
//! 展开期 `declares_hook` 断言零改动通过；同时提供拥有所有权的 [`CompiledSheet`] 与
//! [`SheetBuilder`] 承载统一解析器产出的已排序规则、`@property` 登记与层次化 `@layer`
//! 顺序表，避免测试或临时解析污染全局驻留池。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use zenui_css::at_rule::PropertyRule;
use zenui_css::parser::{
    LayerOrderDecl, ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition, parse_inline_style,
    parse_inline_style_full_cascade, parse_stylesheet,
};
use zenui_css::selector::{SelectorList, SelectorProfile, Specificity, parse_selector_list};
use zenui_css::value::validate_declaration_value_str;

use super::capability::{CapabilityError, CapabilityMatrix, CapabilityProfile};
use super::decl_validate::is_valid_full_cascade_decl;
use super::facts::Environment;
use super::matcher_conditions::document_conditions_active;
use super::property::{CustomPropId, PropertyId, StandardProperty};
use super::property_syntax::{is_valid_full_cascade_property_rule, parse_public_property_syntax};
use super::value::{Decl, DeclInternError};
use super::{Importance, InlineDecl, Origin};

#[path = "sheet_lower.rs"]
mod sheet_lower;

/// 全局 class-token 表驻留池的容量上限。
pub const MAX_INTERNED_CLASS_SHEETS: usize = 65_536;

/// 全局已编译样式表驻留池的容量上限。
pub const MAX_INTERNED_COMPILED_SHEETS: usize = 65_536;

/// CSS 特异性 `(id, class, element)` 的 Tier-1 公开封装（不暴露 `zenui-css` 类型）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CascadeSpecificity {
    /// ID 选择器计数（a）。
    pub id: u16,
    /// 类、属性与伪类选择器计数（b）。
    pub class: u16,
    /// 元素类型与伪元素选择器计数（c）。
    pub element: u16,
}

impl CascadeSpecificity {
    /// 零特异性 `(0, 0, 0)`。
    pub const ZERO: Self = Self::new(0, 0, 0);

    /// 构造特异性三元组。
    pub const fn new(id: u16, class: u16, element: u16) -> Self {
        Self { id, class, element }
    }

    /// 转为数组 `[a, b, c]`。
    pub const fn as_array(self) -> [u16; 3] {
        [self.id, self.class, self.element]
    }

    pub(crate) const fn from_css(spec: Specificity) -> Self {
        Self {
            id: spec.id,
            class: spec.class,
            element: spec.element,
        }
    }
}

/// 级联全序比较键：较大者胜出。
///
/// 排序权重依次为：
/// 1. `origin_importance`：由 [`Origin::precedence`] 决定的 0..=7 顺序（普通层序与
///    `!important` 反转层序）；
/// 2. `layer_rank`：同一原点内层次化 `@layer` 的名次（普通升序、重要反转；无 `@layer`
///    时恒为 0）；
/// 3. `specificity`：本次实际命中分支的 W3C 特异性 `(a, b, c)`（同层内 `!important`
///    不反转特异性）；
/// 4. `sheet_index`：同原点内表的先后顺序（子作用域在前，父作用域在后，父作用域胜平手）；
/// 5. `rule_order`：表内预排序规则序号（Tailwind 工具类为 `RuleSortKey` 全局顺序，
///    CSS 样式表为文档源码顺序）；
/// 6. `decl_index`：单条规则或 inline 列表内的声明顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CascadeKey {
    /// 原点与重要性名次（0..=7）。
    pub origin_importance: u8,
    /// 原点内 `@layer` 名次（重要声明已按反转后名次写入）。
    pub layer_rank: u32,
    /// 命中分支的特异性。
    pub specificity: CascadeSpecificity,
    /// 原点内样式表序号。
    pub sheet_index: u32,
    /// 表内规则序号。
    pub rule_order: u32,
    /// 规则或 inline 列表内声明序号。
    pub decl_index: u32,
}

impl CascadeKey {
    /// 构造一条级联键。
    pub const fn new(
        origin: Origin,
        importance: Importance,
        layer_rank: u32,
        specificity: CascadeSpecificity,
        sheet_index: u32,
        rule_order: u32,
        decl_index: u32,
    ) -> Self {
        Self {
            origin_importance: origin.precedence(importance),
            layer_rank,
            specificity,
            sheet_index,
            rule_order,
            decl_index,
        }
    }
}

/// 样式表解析与构建错误（Tier-1 稳定错误类型）。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SheetParseError {
    /// CSS 语法或选择器解析失败。
    Parse(String),
    /// 声明、选择器或规则被能力矩阵拒绝。
    Capability(CapabilityError),
    /// 声明属性名校验或值驻留失败。
    Intern(DeclInternError),
    /// 传入了当前阶段入口不支持的输入形式。
    UnsupportedInput(&'static str),
}

impl From<CapabilityError> for SheetParseError {
    fn from(err: CapabilityError) -> Self {
        Self::Capability(err)
    }
}

impl From<DeclInternError> for SheetParseError {
    fn from(err: DeclInternError) -> Self {
        Self::Intern(err)
    }
}

impl fmt::Display for SheetParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "{msg}"),
            Self::Capability(err) => write!(f, "{err}"),
            Self::Intern(err) => write!(f, "{err}"),
            Self::UnsupportedInput(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for SheetParseError {}

/// 样式表驻留错误（有界池耗尽时不 panic）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SheetInternError {
    /// 全局表驻留池已达到容量上限。
    Capacity {
        /// 触发的容量上限。
        limit: usize,
    },
}

impl fmt::Display for SheetInternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capacity { limit } => {
                write!(f, "sheet interner reached its capacity limit ({limit})")
            }
        }
    }
}

impl std::error::Error for SheetInternError {}

/// CSS `@property` 语法描述符的结构化表示（CSS Properties & Values API Level 1）。
pub enum PropertySyntax {
    /// 通用语法 `*`（接受任意合法记号流）。
    Universal,
    /// `<length>`
    Length,
    /// `<percentage>`
    Percentage,
    /// `<length-percentage>`
    LengthPercentage,
    /// `<color>`
    Color,
    /// `<number>`
    Number,
    /// `<integer>`
    Integer,
    /// `<angle>`
    Angle,
    /// `<time>`
    Time,
    /// `<resolution>`
    Resolution,
    /// `<custom-ident>`
    CustomIdent,
    /// `<string>`
    StringVal,
    /// `<url>`
    Url,
    /// `<image>`
    Image,
    /// `<transform-function>`
    TransformFunction,
    /// `<transform-list>`
    TransformList,
    /// 精确关键字（如 `auto`、`solid`）。
    Ident(String),
    /// `|` 联合语法（如 `<length> | auto`）。
    Union(Vec<PropertySyntax>),
    /// `+`（空格分隔重复）或 `#`（逗号分隔重复）列表乘法器。
    Multiplier(Box<PropertySyntax>, char),
}

impl PropertySyntax {
    /// 解析 `@property` 的 `syntax` 描述串（不含外层引号）。
    pub fn parse(raw: &str) -> Option<Self> {
        parse_public_property_syntax(raw)
    }
}

/// 一条解析后的 `@property` 自定义属性登记。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredProperty {
    /// 自定义属性标识（含 `--` 前缀）。
    pub name: CustomPropId,
    /// 声明的语法。
    pub syntax: PropertySyntax,
    /// 是否继承父节点值。
    pub inherits: bool,
    /// 可选初始值原文；`syntax: "*"` 允许缺省（表示 guaranteed-invalid）。
    pub initial_value: Option<String>,
}

/// `@keyframes` 中的单个关键帧停点（多偏移共享同一份声明切片，无损保留小数百分比）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyframeStopDef {
    /// 停点百分比列表，以万分之一百分点（`0..=1_000_000`，即 `0.0001%` 步进）存储，
    /// 可无损保留 `0.5%`（`5_000`）、`33.333%`（`333_330`）、`99.5%`（`995_000`）与 `100%`（`1_000_000`）。
    pub offsets_bp: Vec<u32>,
    /// 该停点上全部偏移共享的声明切片（`Arc<[Decl]>`，零克隆放大）。
    pub decls: Arc<[Decl]>,
}

/// `@keyframes` 定义的 Tier-1 摘要表示（不暴露 `zenui-css` 类型）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyframesDef {
    /// 关键帧动画名。
    pub name: String,
    /// 关键帧停点列表。
    pub stops: Vec<KeyframeStopDef>,
}

/// 已解析的一条样式规则（内部保存完整选择器与条件 AST，对外仅暴露 Tier-1 视图）。
#[derive(Clone, Debug)]
pub(crate) struct CompiledRule {
    pub(crate) selector: SelectorList,
    pub(crate) conditions: Arc<[Arc<RuleCondition>]>,
    pub(crate) decls: Arc<[Decl]>,
    pub(crate) rule_order: u32,
    pub(crate) layer: Option<Arc<str>>,
    pub(crate) label: Option<String>,
    /// 仅 `ParseInput::StyleText` 构造的规则为 `true`，直接命中当前被解析主体节点。
    pub(crate) match_subject_directly: bool,
}

/// 已解析的一条条件化 `@property` 登记。
#[derive(Clone, Debug)]
pub(crate) struct CompiledPropertyRule {
    pub(crate) prop: RegisteredProperty,
    pub(crate) conditions: Arc<[Arc<RuleCondition>]>,
    pub(crate) layer: Option<Arc<str>>,
}

/// 层次化 `@layer` 名次表（按 CSS Cascade 5 嵌套子层先于父层的后序遍历计算）。
#[derive(Clone, Debug, Default)]
pub(crate) struct LayerRankTable {
    /// 每个已知层名对应的普通名次（0..N-1）；无层规则为 `N`。
    normal_ranks: BTreeMap<String, u32>,
    /// 已声明的具名/匿名层总数 `N`。
    layer_count: u32,
}

impl LayerRankTable {
    /// 从 `ParsedSheet::layer_order` 按未转义 `.` 切分构造层次树并做迭代后序遍历分配名次
    /// （零递归调用栈，避免深层点分 `@layer` 栈溢出与二次方前缀拼接开销）。
    pub(crate) fn from_layer_order(order: &[String]) -> Self {
        #[derive(Default)]
        struct TrieNode {
            full_name: Option<String>,
            children: Vec<usize>,
        }
        let mut nodes: Vec<TrieNode> = vec![TrieNode::default()];
        let mut edges: HashMap<(usize, String), usize> = HashMap::new();
        for full in order {
            let mut cur = 0usize;
            for seg in split_unescaped_dots(full) {
                if let Some(&child_idx) = edges.get(&(cur, seg.clone())) {
                    cur = child_idx;
                } else {
                    let child_idx = nodes.len();
                    nodes.push(TrieNode::default());
                    nodes[cur].children.push(child_idx);
                    edges.insert((cur, seg), child_idx);
                    cur = child_idx;
                }
            }
            if cur != 0 && nodes[cur].full_name.is_none() {
                nodes[cur].full_name = Some(full.clone());
            }
        }
        let mut normal_ranks = BTreeMap::new();
        let mut next_rank = 0u32;
        let mut stack: Vec<(usize, bool)> = Vec::with_capacity(nodes.len());
        for &root in nodes[0].children.iter().rev() {
            stack.push((root, false));
        }
        while let Some((idx, visited)) = stack.pop() {
            if visited {
                if let Some(name) = nodes[idx].full_name.take() {
                    normal_ranks.insert(name, next_rank);
                    next_rank = next_rank.saturating_add(1);
                }
            } else {
                stack.push((idx, true));
                for &child in nodes[idx].children.iter().rev() {
                    stack.push((child, false));
                }
            }
        }
        Self {
            normal_ranks,
            layer_count: next_rank,
        }
    }

    /// 计算某条声明在其原点内的普通层名次（子层 < 父层 < 无层，`0..=layer_count`）。
    pub(crate) fn normal_rank_for(&self, layer: Option<&str>) -> u32 {
        match layer {
            Some(name) => self
                .normal_ranks
                .get(name)
                .copied()
                .unwrap_or(self.layer_count),
            None => self.layer_count,
        }
    }

    /// 计算某条声明在其原点内的层名次（普通：子层 < 父层 < 无层；重要：无层 < 反转层序）。
    pub(crate) fn rank_for(&self, layer: Option<&str>, importance: Importance) -> u32 {
        let normal = self.normal_rank_for(layer);
        match importance {
            Importance::Normal => normal,
            Importance::Important => self.layer_count.saturating_sub(normal),
        }
    }

    /// 该原点内的总逻辑层数（`layer_count` 个具名/匿名层 + 1 个无层桶）。
    pub(crate) fn total_buckets(&self) -> u32 {
        self.layer_count.saturating_add(1)
    }
}

/// 跨多张样式表的全原点统一 `@layer` 名次表（保证同原点内无层恒胜有层、跨表同名层合并、
/// 跨表匿名层互不冲突，并提供全局单调 `logical_layer` 以精确驱动 `revert-layer`）。
#[derive(Clone, Debug)]
pub(crate) struct OriginLayerTable {
    tables: [LayerRankTable; 3],
    offsets: [u32; 3],
    inline_logical_layer: u32,
}

impl OriginLayerTable {
    pub(crate) fn build(layers: &StyleLayers<'_>, env: &Environment) -> Self {
        let origin_slices = [layers.base, layers.components, layers.utilities];
        let mut tables = [
            LayerRankTable::default(),
            LayerRankTable::default(),
            LayerRankTable::default(),
        ];
        for (origin_idx, sheets) in origin_slices.iter().enumerate() {
            let mut merged_order = Vec::new();
            let mut seen_layers: HashSet<String> = HashSet::new();
            for (sheet_idx, sheet) in sheets.iter().enumerate() {
                for decl in &sheet.data.layer_order {
                    if !document_conditions_active(&decl.conditions, env) {
                        continue;
                    }
                    let qualified = qualify_layer_for_sheet(origin_idx, sheet_idx, &decl.name);
                    if seen_layers.insert(qualified.clone()) {
                        merged_order.push(qualified);
                    }
                }
            }
            tables[origin_idx] = LayerRankTable::from_layer_order(&merged_order);
        }
        let base_off = 0u32;
        let comp_off = base_off.saturating_add(tables[0].total_buckets());
        let util_off = comp_off.saturating_add(tables[1].total_buckets());
        let inline_logical_layer = util_off.saturating_add(tables[2].total_buckets());
        Self {
            tables,
            offsets: [base_off, comp_off, util_off],
            inline_logical_layer,
        }
    }

    fn origin_index(origin: Origin) -> Option<usize> {
        match origin {
            Origin::Base => Some(0),
            Origin::Components => Some(1),
            Origin::Utilities => Some(2),
            Origin::Inline => None,
        }
    }

    /// 返回 `(cascade_layer_rank, global_logical_layer)`。
    pub(crate) fn resolve_rank(
        &self,
        origin: Origin,
        sheet_index: usize,
        layer: Option<&str>,
        importance: Importance,
    ) -> (u32, u32) {
        let Some(oi) = Self::origin_index(origin) else {
            return (0, self.inline_logical_layer);
        };
        let qualified = layer.map(|raw| qualify_layer_for_sheet(oi, sheet_index, raw));
        let normal = self.tables[oi].normal_rank_for(qualified.as_deref());
        let cascade_rank = self.tables[oi].rank_for(qualified.as_deref(), importance);
        let logical = self.offsets[oi].saturating_add(normal);
        (cascade_rank, logical)
    }

    pub(crate) const fn inline_logical_layer(&self) -> u32 {
        self.inline_logical_layer
    }
}

fn qualify_builder_anon_layer(full: &str, batch_id: u32) -> String {
    if !full.contains("(anonymous#") {
        return full.to_owned();
    }
    split_unescaped_dots(full)
        .into_iter()
        .map(|seg| {
            if let Some(rest) = seg.strip_prefix("(anonymous#") {
                format!("(anonymous#b{batch_id}#{rest}")
            } else {
                seg
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// 将匿名 `@layer` 段 `(anonymous#N)` 限定到所属 `(origin, sheet)`，确保不同样式表中的
/// 匿名层绝不会发生名称碰撞，而具名层段保持原名以便跨表按 CSS Cascade 5 合并。
fn qualify_layer_for_sheet(origin_idx: usize, sheet_idx: usize, raw: &str) -> String {
    if !raw.contains("(anonymous#") {
        return raw.to_owned();
    }
    split_unescaped_dots(raw)
        .into_iter()
        .map(|seg| {
            if let Some(rest) = seg.strip_prefix("(anonymous#") {
                format!("(anon#o{origin_idx}#s{sheet_idx}#{rest}")
            } else {
                seg
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn split_unescaped_dots(name: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = name.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            current.push(ch);
            if let Some(escaped) = chars.next() {
                current.push(escaped);
            }
        } else if ch == '.' {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() || parts.is_empty() {
        parts.push(current);
    }
    parts
}

#[derive(Debug)]
pub(crate) struct CompiledSheetData {
    pub(crate) rules: Vec<CompiledRule>,
    pub(crate) properties: Vec<CompiledPropertyRule>,
    pub(crate) keyframes: Vec<KeyframesDef>,
    pub(crate) keyframe_conditions: Vec<Arc<[Arc<RuleCondition>]>>,
    pub(crate) hooks: Vec<String>,
    pub(crate) layer_order: Vec<LayerOrderDecl>,
    pub(crate) checked_current: bool,
}

/// 拥有所有权的已编译样式表（`Clone` 为 `Arc` 计数增加，支持零全局驻留的直接求值）。
#[derive(Clone, Debug)]
pub struct CompiledSheet {
    pub(crate) data: Arc<CompiledSheetData>,
}

impl CompiledSheet {
    /// 空的已编译样式表。
    pub fn empty() -> Self {
        Self {
            data: Arc::new(CompiledSheetData {
                rules: Vec::new(),
                properties: Vec::new(),
                keyframes: Vec::new(),
                keyframe_conditions: Vec::new(),
                hooks: Vec::new(),
                layer_order: Vec::new(),
                checked_current: true,
            }),
        }
    }

    /// 解析完整 CSS 样式表文本并按能力矩阵校验。
    ///
    /// 在 [`CapabilityMatrix::CURRENT`] 下使用受限选择器并静态裁剪不成立的 `@supports` 分支；
    /// 在 [`CapabilityMatrix::FULL_CASCADE`] 下启用完整选择器与 `@layer`，并按 CSS 语法恢复
    /// 忽略未收录的浏览器供应商前缀属性（供语料与 `base.css` 原样解析）。
    ///
    /// # Errors
    ///
    /// 语法非法、规则被能力矩阵拒绝或声明驻留失败时返回 [`SheetParseError`]。
    pub fn parse_css(css: &str, matrix: CapabilityMatrix) -> Result<Self, SheetParseError> {
        let mut builder = SheetBuilder::new(matrix);
        builder.push_stylesheet(css)?;
        Ok(builder.build())
    }

    /// 将本表驻留到有界全局表池并返回一个可放进 [`super::ComposeInput`] 的 `&'static Sheet`。
    ///
    /// # Errors
    ///
    /// 全局已编译表池达到 [`MAX_INTERNED_COMPILED_SHEETS`] 上限时返回 [`SheetInternError`]。
    pub fn try_intern(&self) -> Result<&'static Sheet, SheetInternError> {
        Sheet::try_intern_compiled(self.clone())
    }

    /// 表内样式规则条数。
    pub fn rule_count(&self) -> usize {
        self.data.rules.len()
    }

    /// 表内 `@property` 登记条数。
    pub fn property_count(&self) -> usize {
        self.data.properties.len()
    }

    /// 表内 `@keyframes` 定义列表。
    pub fn keyframes(&self) -> &[KeyframesDef] {
        &self.data.keyframes
    }

    /// 表内选择器声明的 class hook（按首次出现去重）。
    pub fn hooks(&self) -> &[String] {
        &self.data.hooks
    }

    /// 表是否声明了指定 class hook。
    pub fn declares_hook(&self, name: &str) -> bool {
        self.data.hooks.iter().any(|h| h == name)
    }
}

/// 按能力矩阵解析并过滤内联 CSS 声明串，供 [`InlineDecl::parse_css`] 与
/// `Parse::run(ParseInput::StyleText(..))` 共用，保证两条内联入口语义完全一致。
pub(crate) fn parse_inline_decls(
    inline: &str,
    matrix: CapabilityMatrix,
) -> Result<Vec<Decl>, SheetParseError> {
    let is_full = matrix.profile() == CapabilityProfile::FullCascade;
    let parsed = if is_full {
        parse_inline_style_full_cascade(inline)
    } else {
        parse_inline_style(inline)
    }
    .map_err(|e| SheetParseError::Parse(e.to_string()))?;
    let mut decls = Vec::with_capacity(parsed.len());
    for decl in &parsed {
        if is_full {
            if PropertyId::is_valid_custom_name(&decl.property) {
                if validate_declaration_value_str(&decl.raw_value, false, true).is_err() {
                    continue;
                }
            } else if let Some(std_prop) =
                StandardProperty::from_css_name(&decl.property.to_ascii_lowercase())
                && !is_valid_full_cascade_decl(std_prop, &decl.value, Some(&decl.raw_value))
            {
                continue;
            }
            match Decl::try_from_parsed(decl) {
                Ok(d) => decls.push(d),
                Err(DeclInternError::UnknownProperty(_)) => {}
                Err(e) => return Err(SheetParseError::Intern(e)),
            }
        } else {
            matrix.check_declaration(decl)?;
            decls.push(Decl::try_from_parsed(decl)?);
        }
    }
    Ok(decls)
}

/// 直接将内联 `style` 声明列表解析为单条 `:scope` 规则的 [`CompiledSheet`]，
/// 杜绝字符串拼接导致的 `}` 规则逃逸注入。
pub(crate) fn parse_inline_as_scope_sheet(
    inline: &str,
    matrix: CapabilityMatrix,
) -> Result<CompiledSheet, SheetParseError> {
    let decls = parse_inline_decls(inline, matrix)?;
    let mut rules = Vec::new();
    if !decls.is_empty() {
        let selector = parse_selector_list(":scope", SelectorProfile::Restricted)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?;
        rules.push(CompiledRule {
            selector,
            conditions: Arc::from([]),
            decls: Arc::from(decls),
            rule_order: 0,
            layer: None,
            label: None,
            match_subject_directly: true,
        });
    }
    Ok(CompiledSheet {
        data: Arc::new(CompiledSheetData {
            rules,
            properties: Vec::new(),
            keyframes: Vec::new(),
            keyframe_conditions: Vec::new(),
            hooks: Vec::new(),
            layer_order: Vec::new(),
            checked_current: matrix.profile() == CapabilityProfile::Current,
        }),
    })
}

#[derive(Debug, Default)]
struct BuilderLayerSeen {
    unconditional: bool,
    cond_slice_ptrs: HashSet<usize>,
}

/// 面向 Tier-1 公共面与前端（如 `zenui-tailwind`）的样式表构造器，不暴露任何 `zenui-css` 类型。
#[derive(Debug)]
pub struct SheetBuilder {
    matrix: CapabilityMatrix,
    selector_profile: SelectorProfile,
    allow_lowered_selectors: bool,
    ignore_unknown_standard_props: bool,
    pending_rules: Vec<(u32, u32, CompiledRule)>,
    properties: Vec<CompiledPropertyRule>,
    latest_unlayered_prop_slot: HashMap<CustomPropId, usize>,
    keyframes: Vec<KeyframesDef>,
    keyframe_conditions: Vec<Arc<[Arc<RuleCondition>]>>,
    hooks: Vec<String>,
    hooks_seen: HashSet<String>,
    layer_order: Vec<LayerOrderDecl>,
    layer_order_seen: HashMap<String, BuilderLayerSeen>,
    next_auto_order: u32,
    next_insertion_seq: u32,
    anon_batch_seq: u32,
}

impl SheetBuilder {
    /// 按给定能力矩阵新建样式表构造器。
    pub fn new(matrix: CapabilityMatrix) -> Self {
        let is_full = matrix.profile() == CapabilityProfile::FullCascade;
        Self {
            matrix,
            selector_profile: if is_full {
                SelectorProfile::FullCascade
            } else {
                SelectorProfile::Restricted
            },
            allow_lowered_selectors: false,
            ignore_unknown_standard_props: is_full,
            pending_rules: Vec::new(),
            properties: Vec::new(),
            latest_unlayered_prop_slot: HashMap::new(),
            keyframes: Vec::new(),
            keyframe_conditions: Vec::new(),
            hooks: Vec::new(),
            hooks_seen: HashSet::new(),
            layer_order: Vec::new(),
            layer_order_seen: HashMap::new(),
            next_auto_order: 0,
            next_insertion_seq: 0,
            anon_batch_seq: 0,
        }
    }

    /// 供已自行完成前端能力校验的编译器（如 Tailwind 下沉层）构造样式表：
    /// 使用完整选择器解析编译器生成的 `:is(:where(.group):hover ...)` 包裹结构，同时
    /// 不丢失精确的显式 `rule_order` 与标签。
    pub fn for_lowered_rules() -> Self {
        Self::for_lowered_rules_with_matrix(CapabilityMatrix::FULL_CASCADE)
    }

    /// 按指定 [`CapabilityMatrix`] 构造前端下沉样式表构造器。
    ///
    /// 在 [`CapabilityProfile::Current`] 下仍严格执行 `@media` / `@supports` / `@container` /
    /// `@property` / 声明与元素/伪类门禁并标记 `checked_current = true`，同时允许解析前端下沉生成的
    /// `:is(:where(.group):hover ...)` 结构包裹选择器。
    pub fn for_lowered_rules_with_matrix(matrix: CapabilityMatrix) -> Self {
        let mut builder = Self::new(matrix);
        builder.allow_lowered_selectors = true;
        builder
    }

    /// 解析一段 CSS 样式表文本并追加全部规则与 `@property`/`@keyframes`。
    ///
    /// # Errors
    ///
    /// CSS 语法错误、能力矩阵拒绝或声明驻留失败时返回 [`SheetParseError`]。
    pub fn push_stylesheet(&mut self, css: &str) -> Result<&mut Self, SheetParseError> {
        let mut parsed = parse_stylesheet(css, self.selector_profile)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?;
        if self.matrix.profile() == CapabilityProfile::Current {
            self.matrix.check_and_prune_sheet(&mut parsed)?;
        }
        self.ingest_parsed_sheet(parsed, None, None)?;
        Ok(self)
    }

    /// 解析单条带显式排序号 `rule_order` 与可选诊断标签（如源类名）的 CSS 规则文本。
    ///
    /// 若该文本包含嵌套规则或嵌套 at-rule，展开出的多条子规则按文档先后依次获得单调递增的
    /// 排序位，保留精确的层内交错顺序。
    ///
    /// # Errors
    ///
    /// CSS 语法错误、能力矩阵拒绝或声明驻留失败时返回 [`SheetParseError`]。
    pub fn push_css_rule(
        &mut self,
        rule_order: u32,
        css: &str,
        label: Option<&str>,
    ) -> Result<&mut Self, SheetParseError> {
        let mut parsed = parse_stylesheet(css, self.selector_profile)
            .map_err(|e| SheetParseError::Parse(e.to_string()))?;
        if self.matrix.profile() == CapabilityProfile::Current {
            self.matrix.check_and_prune_sheet(&mut parsed)?;
        }
        self.ingest_parsed_sheet(parsed, Some(rule_order), label)?;
        Ok(self)
    }

    /// 直接追加一条 `@property` CSS 文本。
    ///
    /// # Errors
    ///
    /// 语法或能力校验失败时返回 [`SheetParseError`]。
    pub fn push_property_css(&mut self, css: &str) -> Result<&mut Self, SheetParseError> {
        self.push_stylesheet(css)
    }

    fn ingest_parsed_sheet(
        &mut self,
        parsed: ParsedSheet,
        explicit_order: Option<u32>,
        label: Option<&str>,
    ) -> Result<(), SheetParseError> {
        let max_rules = zenui_css::at_rule::MAX_PARSED_RULES_PER_SHEET;
        let batch_id = self.anon_batch_seq;
        self.anon_batch_seq = self.anon_batch_seq.saturating_add(1);
        for decl in parsed.layer_decls {
            let qualified = qualify_builder_anon_layer(&decl.name, batch_id);
            let seen = self.layer_order_seen.entry(qualified.clone()).or_default();
            if seen.unconditional {
                continue;
            }
            if decl.conditions.is_empty() {
                seen.unconditional = true;
            } else {
                let ptr = Arc::as_ptr(&decl.conditions) as *const () as usize;
                if !seen.cond_slice_ptrs.insert(ptr) {
                    continue;
                }
            }
            if self.layer_order.len() >= max_rules {
                return Err(SheetParseError::Parse(format!(
                    "stylesheet exceeds maximum `@layer` declaration count ({max_rules})"
                )));
            }
            self.layer_order.push(LayerOrderDecl {
                name: qualified,
                conditions: decl.conditions,
            });
        }
        for hook in parsed.hooks {
            if self.hooks_seen.insert(hook.clone()) {
                self.hooks.push(hook);
            }
        }
        let mut qual_layer_cache: HashMap<String, Arc<str>> = HashMap::new();
        let mut qualify_shared_layer = |layer: Arc<str>| -> Arc<str> {
            if !layer.contains("(anonymous#") {
                return layer;
            }
            if let Some(cached) = qual_layer_cache.get(layer.as_ref()) {
                return Arc::clone(cached);
            }
            let qualified: Arc<str> = Arc::from(qualify_builder_anon_layer(&layer, batch_id));
            qual_layer_cache.insert(layer.to_string(), Arc::clone(&qualified));
            qualified
        };
        for rule in parsed.rules {
            match rule {
                ParsedRule::Style {
                    selector,
                    declarations,
                    conditions,
                    layer,
                } => {
                    let decls = self.convert_declarations(&declarations)?;
                    if decls.is_empty() {
                        continue;
                    }
                    let primary_order = match explicit_order {
                        Some(base) => {
                            self.next_auto_order = self.next_auto_order.max(base.saturating_add(1));
                            base
                        }
                        None => {
                            let assigned = self.next_auto_order;
                            self.next_auto_order = self.next_auto_order.saturating_add(1);
                            assigned
                        }
                    };
                    let seq = self.next_insertion_seq;
                    self.next_insertion_seq = self.next_insertion_seq.saturating_add(1);
                    if self.pending_rules.len() >= max_rules {
                        return Err(SheetParseError::Parse(format!(
                            "stylesheet exceeds maximum rule count ({max_rules})"
                        )));
                    }
                    self.pending_rules.push((
                        primary_order,
                        seq,
                        CompiledRule {
                            selector,
                            conditions,
                            decls: Arc::from(decls),
                            rule_order: primary_order,
                            layer: layer.map(&mut qualify_shared_layer),
                            label: label.map(str::to_owned),
                            match_subject_directly: false,
                        },
                    ));
                }
                ParsedRule::Property {
                    rule,
                    conditions,
                    layer,
                } => {
                    if let Some(prop) =
                        convert_property_rule(&rule, self.ignore_unknown_standard_props)?
                    {
                        self.latest_unlayered_prop_slot.remove(&prop.name);
                        if self.properties.len() >= max_rules {
                            return Err(SheetParseError::Parse(format!(
                                "stylesheet exceeds maximum `@property` count ({max_rules})"
                            )));
                        }
                        self.properties.push(CompiledPropertyRule {
                            prop,
                            conditions,
                            layer: layer.map(&mut qualify_shared_layer),
                        });
                    }
                }
                ParsedRule::Keyframes { rule, conditions } => {
                    let mut stops = Vec::with_capacity(rule.stops.len());
                    let mut total_kf_decls = 0usize;
                    for stop in &rule.stops {
                        let parsed_decls: Vec<ParsedDeclaration> = stop
                            .declarations
                            .iter()
                            .map(|(property, raw_value, value)| ParsedDeclaration {
                                property: property.clone(),
                                raw_value: raw_value.clone(),
                                value: value.clone(),
                                important: false,
                            })
                            .collect();
                        let decls = self.convert_declarations(&parsed_decls)?;
                        total_kf_decls = total_kf_decls.saturating_add(decls.len());
                        if total_kf_decls > zenui_css::at_rule::MAX_KEYFRAME_DECLS_PER_RULE {
                            return Err(SheetParseError::Parse(format!(
                                "`@keyframes` exceeds maximum total declaration count ({})",
                                zenui_css::at_rule::MAX_KEYFRAME_DECLS_PER_RULE
                            )));
                        }
                        let offsets_bp: Vec<u32> = stop
                            .offsets
                            .iter()
                            .map(|&offset| {
                                (offset * 10_000.0).round().clamp(0.0, 1_000_000.0) as u32
                            })
                            .collect();
                        stops.push(KeyframeStopDef {
                            offsets_bp,
                            decls: Arc::from(decls),
                        });
                    }
                    if self.keyframes.len() >= max_rules {
                        return Err(SheetParseError::Parse(format!(
                            "stylesheet exceeds maximum `@keyframes` count ({max_rules})"
                        )));
                    }
                    self.keyframes.push(KeyframesDef {
                        name: rule.name,
                        stops,
                    });
                    self.keyframe_conditions.push(conditions);
                }
            }
        }
        Ok(())
    }

    fn convert_declarations(
        &self,
        parsed: &[ParsedDeclaration],
    ) -> Result<Vec<Decl>, SheetParseError> {
        let mut out = Vec::with_capacity(parsed.len());
        for decl in parsed {
            if self.ignore_unknown_standard_props {
                if PropertyId::is_valid_custom_name(&decl.property) {
                    if zenui_css::value::validate_declaration_value_str(
                        &decl.raw_value,
                        false,
                        true,
                    )
                    .is_err()
                    {
                        continue;
                    }
                } else {
                    let lower = decl.property.to_ascii_lowercase();
                    if let Some(std_prop) = StandardProperty::from_css_name(&lower)
                        && !is_valid_full_cascade_decl(std_prop, &decl.value, Some(&decl.raw_value))
                    {
                        // FullCascade 模式下按 CSS Cascade 5 级联前过滤非法静态字面量声明，
                        // 避免其遮蔽低优先级合法声明或误走 IACVT。
                        continue;
                    }
                }
            }
            match Decl::try_from_parsed(decl) {
                Ok(d) => out.push(d),
                Err(DeclInternError::UnknownProperty(_)) if self.ignore_unknown_standard_props => {
                    // FullCascade 模式下按 CSS Syntax 3 丢弃未收录的供应商前缀属性（如 `-webkit-tap-highlight-color`）。
                }
                Err(e) => return Err(SheetParseError::Intern(e)),
            }
        }
        Ok(out)
    }

    /// 完成构建并按 `(rule_order, insertion_seq)` 稳定分配无碰撞稠密排序位产出 [`CompiledSheet`]。
    pub fn build(mut self) -> CompiledSheet {
        self.pending_rules.sort_by_key(|(ord, seq, _)| (*ord, *seq));
        let rules: Vec<CompiledRule> = self
            .pending_rules
            .into_iter()
            .enumerate()
            .map(|(dense_idx, (_, _, mut rule))| {
                rule.rule_order = dense_idx as u32;
                rule
            })
            .collect();
        CompiledSheet {
            data: Arc::new(CompiledSheetData {
                rules,
                properties: self.properties,
                keyframes: self.keyframes,
                keyframe_conditions: self.keyframe_conditions,
                hooks: self.hooks,
                layer_order: self.layer_order,
                checked_current: self.matrix.profile() == CapabilityProfile::Current,
            }),
        }
    }
}

fn convert_property_rule(
    rule: &PropertyRule,
    validate_full_cascade: bool,
) -> Result<Option<RegisteredProperty>, SheetParseError> {
    if rule
        .initial_value
        .as_deref()
        .is_some_and(|v| v.len() > super::value::MAX_INTERNED_VALUE_BYTES)
    {
        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
    }
    if validate_full_cascade && !is_valid_full_cascade_property_rule(rule) {
        return Ok(None);
    }
    if !PropertyId::is_valid_custom_name(&rule.name) {
        return Ok(None);
    }
    let Some(ref raw_syntax) = rule.syntax else {
        return Ok(None);
    };
    let Some(inherits) = rule.inherits else {
        return Ok(None);
    };
    let Some(syntax) = PropertySyntax::parse(raw_syntax) else {
        return Ok(None);
    };
    if syntax != PropertySyntax::Universal && rule.initial_value.is_none() {
        return Ok(None);
    }
    let PropertyId::Custom(name) = PropertyId::try_from_css_name(&rule.name)
        .map_err(|e| SheetParseError::Intern(DeclInternError::from(e)))?
    else {
        return Ok(None);
    };
    Ok(Some(RegisteredProperty {
        name,
        syntax,
        inherits,
        initial_value: rule.initial_value.clone(),
    }))
}

/// 已编译样式表全局驻留池的紧凑 `Copy` 句柄。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CompiledSheetId(u32);

/// 一张样式表：保持 `Copy` 与零 `Drop` 胶水，支持 `const` 作用域表与已编译样式表句柄。
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    source: SheetSource,
    hooks: &'static [&'static str],
}

#[derive(Clone, Copy, Debug)]
enum SheetSource {
    /// `css!` 作用域表（S00 常量占位）。
    Scope,
    /// 一个 class 属性里的规范化 token 列表。
    ClassTokens(&'static [&'static str]),
    /// 已解析并驻留在有界编译表池中的完整规则表。
    Compiled(CompiledSheetId),
    /// class token 驻留池满载时的零分配哨兵：由 [`super::Compose::run`] 与
    /// [`super::StyleSet::try_intern`] 拒绝为 [`super::StyleSetInternError::ClassSheetCapacity`]，
    /// 避免静默丢弃或 panic。
    ClassPoolOverflow,
}

impl Sheet {
    /// 不声明任何 hook 的作用域表。
    pub const EMPTY: Self = Self::scope(&[]);

    /// class token 驻留池达到 [`MAX_INTERNED_CLASS_SHEETS`] 上限时的静态错误哨兵。
    const CLASS_POOL_OVERFLOW: Self = Self {
        source: SheetSource::ClassPoolOverflow,
        hooks: &[],
    };

    /// `css!` 作用域表；`hooks` 是它的选择器声明的 class hook。
    pub const fn scope(hooks: &'static [&'static str]) -> Self {
        Self {
            source: SheetSource::Scope,
            hooks,
        }
    }

    /// 一个 class 属性的 token 表。
    ///
    /// 只给 crate 内部用：公开的入口是 [`Sheet::try_interned_class_tokens`] 与
    /// [`Sheet::interned_class_tokens`]。
    pub(crate) const fn class_tokens(tokens: &'static [&'static str]) -> Self {
        Self {
            source: SheetSource::ClassTokens(tokens),
            hooks: &[],
        }
    }

    /// 规范化（排序去重）并按内容驻留 class token 表：顺序无关且受容量上限保护。
    ///
    /// `["flex", "p-4"]`、`["p-4", "flex"]` 与 `["flex", "p-4", "flex"]` 得到同一张
    /// `&'static Sheet`（指针相等）。
    ///
    /// # Errors
    ///
    /// 当表池达到 [`MAX_INTERNED_CLASS_SHEETS`] 上限时返回 [`SheetInternError::Capacity`]。
    pub fn try_interned_class_tokens(
        tokens: &'static [&'static str],
    ) -> Result<&'static Sheet, SheetInternError> {
        let mut sheets = class_sheet_interner();
        Self::try_interned_class_tokens_in(&mut sheets, tokens, MAX_INTERNED_CLASS_SHEETS)
    }

    pub(crate) fn try_interned_class_tokens_in(
        sheets: &mut HashMap<Vec<&'static str>, &'static Sheet>,
        tokens: &'static [&'static str],
        limit: usize,
    ) -> Result<&'static Sheet, SheetInternError> {
        let mut canonical: Vec<&'static str> = tokens.to_vec();
        canonical.sort_unstable();
        canonical.dedup();

        if let Some(&sheet) = sheets.get(&canonical) {
            return Ok(sheet);
        }
        if sheets.len() >= limit {
            return Err(SheetInternError::Capacity { limit });
        }
        let leaked_tokens: &'static [&'static str] =
            Box::leak(canonical.clone().into_boxed_slice());
        let sheet: &'static Sheet = Box::leak(Box::new(Self::class_tokens(leaked_tokens)));
        sheets.insert(canonical, sheet);
        Ok(sheet)
    }

    /// 供现有 `view!` 宏桥接使用的顺序无关 class token 驻留入口（公开调用应优先使用
    /// [`Self::try_interned_class_tokens`]）。
    ///
    /// 若触及 [`MAX_INTERNED_CLASS_SHEETS`] 容量上限，返回零分配的容量溢出哨兵而不 panic
    /// 也不静默回退为空表；该哨兵在进入 [`super::Compose::run`] 或 [`super::StyleSet::try_intern`]
    /// 时会被显式拒绝为 [`super::StyleSetInternError::ClassSheetCapacity`]。
    pub fn interned_class_tokens(tokens: &'static [&'static str]) -> &'static Sheet {
        Self::try_interned_class_tokens(tokens).unwrap_or(&Self::CLASS_POOL_OVERFLOW)
    }

    #[cfg(test)]
    pub(crate) fn interned_class_tokens_in_for_test(
        sheets: &mut HashMap<Vec<&'static str>, &'static Sheet>,
        tokens: &'static [&'static str],
        limit: usize,
    ) -> &'static Sheet {
        Self::try_interned_class_tokens_in(sheets, tokens, limit)
            .unwrap_or(&Self::CLASS_POOL_OVERFLOW)
    }

    /// 将一张已编译样式表驻留到有界池中，供 [`super::ComposeInput`] 以 [`SheetRef`] 持有。
    ///
    /// 每次调用均在静态有界池中分配一个新槽位而不按内容去重；调用方应对同一份
    /// [`CompiledSheet`] 只驻留一次并复用返回的 `&'static Sheet`。
    ///
    /// # Errors
    ///
    /// 池容量达到 [`MAX_INTERNED_COMPILED_SHEETS`] 时返回 [`SheetInternError::Capacity`]。
    pub fn try_intern_compiled(sheet: CompiledSheet) -> Result<&'static Sheet, SheetInternError> {
        let mut pool = compiled_sheet_pool();
        if pool.sheets.len() >= MAX_INTERNED_COMPILED_SHEETS {
            return Err(SheetInternError::Capacity {
                limit: MAX_INTERNED_COMPILED_SHEETS,
            });
        }
        let id = CompiledSheetId(pool.sheets.len() as u32);
        let static_sheet: &'static Sheet = Box::leak(Box::new(Self {
            source: SheetSource::Compiled(id),
            hooks: &[],
        }));
        pool.sheets.push(sheet);
        Ok(static_sheet)
    }

    /// 若本表承载已编译规则表，按 `Arc` 克隆引用计数返回（不复制规则数组）。
    pub fn compiled(&self) -> Option<CompiledSheet> {
        match self.source {
            SheetSource::Compiled(id) => compiled_sheet_pool().sheets.get(id.0 as usize).cloned(),
            SheetSource::Scope | SheetSource::ClassTokens(_) | SheetSource::ClassPoolOverflow => {
                None
            }
        }
    }

    /// 表是否声明了这个 class hook（可在 `const` 上下文调用）。
    pub const fn declares_hook(&self, name: &str) -> bool {
        let mut index = 0;
        while index < self.hooks.len() {
            if same_text(self.hooks[index], name) {
                return true;
            }
            index += 1;
        }
        false
    }

    /// 运行时检查表（含已编译样式表）是否声明了指定 class hook。
    pub fn declares_hook_runtime(&self, name: &str) -> bool {
        if self.declares_hook(name) {
            return true;
        }
        self.compiled()
            .is_some_and(|compiled| compiled.declares_hook(name))
    }

    /// 表声明的静态 class hook。
    pub const fn hooks(&self) -> &'static [&'static str] {
        self.hooks
    }

    /// 是否是 `css!` 作用域表。
    pub const fn is_scope(&self) -> bool {
        matches!(self.source, SheetSource::Scope)
    }

    /// 是否承载已编译 CSS 规则。
    pub const fn is_compiled(&self) -> bool {
        matches!(self.source, SheetSource::Compiled(_))
    }

    /// 是否因 class token 驻留池达到容量上限而处于溢出哨兵状态。
    ///
    /// 返回 `true` 的表不会静默生效，在 [`super::Compose::run`] 与
    /// [`super::StyleSet::try_intern`] 中均会被显式拒绝。
    pub const fn is_capacity_exceeded(&self) -> bool {
        matches!(self.source, SheetSource::ClassPoolOverflow)
    }

    /// class 属性表的规范化 token 列表；作用域表、已编译规则表与溢出哨兵返回 `None`。
    pub const fn tokens(&self) -> Option<&'static [&'static str]> {
        match self.source {
            SheetSource::ClassTokens(tokens) => Some(tokens),
            SheetSource::Scope | SheetSource::Compiled(_) | SheetSource::ClassPoolOverflow => None,
        }
    }
}

const fn same_text(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

static CLASS_SHEETS: OnceLock<Mutex<HashMap<Vec<&'static str>, &'static Sheet>>> = OnceLock::new();

fn class_sheet_interner()
-> std::sync::MutexGuard<'static, HashMap<Vec<&'static str>, &'static Sheet>> {
    CLASS_SHEETS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

struct CompiledSheetPool {
    sheets: Vec<CompiledSheet>,
}

static COMPILED_SHEETS: OnceLock<Mutex<CompiledSheetPool>> = OnceLock::new();

fn compiled_sheet_pool() -> std::sync::MutexGuard<'static, CompiledSheetPool> {
    COMPILED_SHEETS
        .get_or_init(|| Mutex::new(CompiledSheetPool { sheets: Vec::new() }))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// 指向一个 `static` sheet 的句柄（`Copy + Eq + Hash`，按地址比较）。
#[derive(Clone, Copy)]
pub struct SheetRef(&'static Sheet);

impl SheetRef {
    /// 引用一张 `static` sheet。
    pub const fn new(sheet: &'static Sheet) -> Self {
        Self(sheet)
    }

    /// 被引用的 sheet。
    pub const fn sheet(self) -> &'static Sheet {
        self.0
    }
}

impl PartialEq for SheetRef {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl Eq for SheetRef {}

impl Hash for SheetRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.0 as *const Sheet).hash(state);
    }
}

impl fmt::Debug for SheetRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("SheetRef")
            .field(&(self.0 as *const Sheet))
            .finish()
    }
}

/// 零全局驻留的借用样式分层视图，供 [`super::Resolve::resolve_layers`] 直接消费。
#[derive(Clone, Copy, Debug, Default)]
pub struct StyleLayers<'a> {
    /// `base` 原点样式表列表。
    pub base: &'a [&'a CompiledSheet],
    /// `components` 原点样式表列表（部件配方在前，子作用域次之，父作用域在后）。
    pub components: &'a [&'a CompiledSheet],
    /// `utilities` 原点样式表列表。
    pub utilities: &'a [&'a CompiledSheet],
    /// `inline` 原点声明列表。
    pub inline: &'a [InlineDecl],
}

impl<'a> StyleLayers<'a> {
    /// 空分层输入。
    pub const EMPTY: Self = Self {
        base: &[],
        components: &[],
        utilities: &[],
        inline: &[],
    };
}
