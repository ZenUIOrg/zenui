//! 样式表、规则、级联键与有界表驻留池。
//!
//! 保持 [`Sheet`] 为 `Copy` 且无 `Drop` 胶水，使 `zenui-macro` 的 `const` 作用域表与
//! 展开期 `declares_hook` 断言零改动通过；同时提供拥有所有权的 [`CompiledSheet`] 与
//! （在启用 `runtime-css` 特性时）`SheetBuilder` 承载统一解析器产出的已排序规则、`@property`
//! 登记与层次化 `@layer` 顺序表，避免测试或临时解析污染全局驻留池。

use std::borrow::Cow;
#[cfg(feature = "runtime-css")]
use std::collections::HashMap;
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "runtime-css")]
use zenui_css_parse::parser::parse_stylesheet;
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::at_rule::PropertyRule;
use zenui_css_value_parse::parser::{
    LayerOrderDecl, RuleCondition, parse_inline_style, parse_inline_style_full_cascade,
};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::selector::SelectorProfile;
use zenui_css_value_parse::selector::{
    ComplexSelector, CompoundSelector, PseudoClass, SelectorList, SimpleSelector, Specificity,
};
use zenui_css_value_parse::value::validate_declaration_value_str;

use super::capability::{CapabilityError, CapabilityMatrix, CapabilityProfile};
#[cfg(feature = "runtime-css")]
use super::caps::required_caps_for_sheet_parts;
use super::caps::{CapabilityFlags, required_caps_for_decl};
use super::computed::Inherited;
use super::decl_validate::is_valid_full_cascade_decl;
#[cfg(feature = "runtime-css")]
use super::deps::StagedRelationCompounds;
use super::deps::{
    MatchDepRecorder, RelationDeps, RuleRelationPlan, selector_list_static_subject_may_match,
};
use super::facts::{Environment, Facts, NodeFacts};
use super::matcher::{conditions_active_with_deps, match_selector_list_with_plan};
use super::matcher_conditions::{conditions_active_without_container, document_conditions_active};
use super::property::{
    CustomPropId, InternCapacityError, MAX_INTERNED_NAME_BYTES, PropertyId, StandardProperty,
};
#[cfg(feature = "runtime-css")]
use super::property_syntax::is_valid_full_cascade_property_rule;
use super::property_syntax::parse_public_property_syntax;
#[cfg(feature = "runtime-css")]
use super::relation::CompoundId;
use super::relation::RelationCapacityError;
use super::resolve::RawCandidate;
use super::value::{Decl, DeclInternError};
use super::{Importance, Origin};

use super::sheet_descendant::DescendantSelectorFilter;
#[cfg(feature = "runtime-css")]
use super::sheet_descendant::finalize_compiled_rules;
#[cfg(all(test, feature = "runtime-css"))]
pub(crate) use super::sheet_descendant::selector_list_targets_descendants;
pub use super::sheet_intern::{
    Sheet, SheetRef, StaticLoweredKeyframeStop, StaticLoweredKeyframes, StaticLoweredProperty,
    StaticLoweredRule, StyleLayers,
};

#[cfg(feature = "runtime-css")]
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
    /// 关系复合选择器驻留池达到容量上限。
    RelationCapacity {
        /// 触发的驻留上限。
        limit: usize,
    },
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

impl From<RelationCapacityError> for SheetParseError {
    fn from(err: RelationCapacityError) -> Self {
        Self::RelationCapacity { limit: err.limit }
    }
}

impl fmt::Display for SheetParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "{msg}"),
            Self::Capability(err) => write!(f, "{err}"),
            Self::Intern(err) => write!(f, "{err}"),
            Self::RelationCapacity { limit } => {
                write!(
                    f,
                    "relation compound selector interner reached its capacity limit ({limit})"
                )
            }
            Self::UnsupportedInput(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for SheetParseError {}

/// 样式表驻留错误（有界池耗尽或同线程重入时不 panic、不死锁）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SheetInternError {
    /// 全局表驻留池已达到容量上限。
    Capacity {
        /// 触发的容量上限。
        limit: usize,
    },
    /// 同一线程在尚未完成的同键编译回调内重入驻留同一规范化 token 集合。
    ReentrantCompile,
}

impl fmt::Display for SheetInternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capacity { limit } => {
                write!(f, "sheet interner reached its capacity limit ({limit})")
            }
            Self::ReentrantCompile => {
                write!(
                    f,
                    "reentrant sheet compilation for the same canonical key on the same thread"
                )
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
    /// 该条规则是否通过祖先/子代组合符将样式作用于后代元素（供传播与按规则 `@container` 匹配共用）。
    pub(crate) targets_descendants: bool,
    /// 混合后代/非后代分支（含顶层逗号与内嵌 `:is`/`:where`/`:nth-*-child(of ...)`）时的按分支剪枝视图；
    /// 常规单分支与全同规则为 `None`（零堆分配）。
    pub(crate) descendant_filter: Option<Arc<DescendantSelectorFilter>>,
    /// 编译期预分析的关系位集与依赖摘要计划。
    pub(crate) plan: RuleRelationPlan,
}

const _: () = assert!(std::mem::size_of::<CompiledRule>() <= 160);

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
        let mut edges: std::collections::HashMap<(usize, String), usize> =
            std::collections::HashMap::new();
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
    #[cfg(feature = "runtime-css")]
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
    const EMPTY: Self = Self {
        tables: [
            LayerRankTable {
                normal_ranks: BTreeMap::new(),
                layer_count: 0,
            },
            LayerRankTable {
                normal_ranks: BTreeMap::new(),
                layer_count: 0,
            },
            LayerRankTable {
                normal_ranks: BTreeMap::new(),
                layer_count: 0,
            },
        ],
        offsets: [0, 1, 2],
        inline_logical_layer: 3,
    };

    pub(crate) fn build(layers: &StyleLayers<'_>, env: &Environment) -> Self {
        let has_any_layers = layers
            .base
            .iter()
            .chain(layers.components)
            .chain(layers.utilities)
            .any(|sheet| !sheet.data.layer_order.is_empty());
        if !has_any_layers {
            return Self::EMPTY;
        }
        let origin_slices = [layers.base, layers.components, layers.utilities];
        let mut tables = [
            LayerRankTable::default(),
            LayerRankTable::default(),
            LayerRankTable::default(),
        ];
        for (origin_idx, sheets) in origin_slices.iter().enumerate() {
            if sheets.iter().all(|s| s.data.layer_order.is_empty()) {
                continue;
            }
            let mut merged_order = Vec::new();
            let mut seen_layers: HashSet<String> = HashSet::new();
            for (sheet_idx, sheet) in sheets.iter().enumerate() {
                for decl in &sheet.data.layer_order {
                    if !document_conditions_active(&decl.conditions, env) {
                        continue;
                    }
                    let qualified =
                        qualify_layer_for_sheet(origin_idx, sheet_idx, &decl.name).into_owned();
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
        let table = &self.tables[oi];
        if table.layer_count == 0 {
            return (0, self.offsets[oi]);
        }
        let qualified = layer.map(|raw| qualify_layer_for_sheet(oi, sheet_index, raw));
        let normal = table.normal_rank_for(qualified.as_deref());
        let cascade_rank = match importance {
            Importance::Normal => normal,
            Importance::Important => table.layer_count.saturating_sub(normal),
        };
        let logical = self.offsets[oi].saturating_add(normal);
        (cascade_rank, logical)
    }

    pub(crate) const fn inline_logical_layer(&self) -> u32 {
        self.inline_logical_layer
    }

    pub(crate) fn collect_origin_properties(
        &self,
        origin: Origin,
        sheets: &[&CompiledSheet],
        env: &Environment,
        prop_defs: &mut BTreeMap<CustomPropId, ((u32, usize, usize), RegisteredProperty)>,
    ) {
        for (sheet_idx, sheet) in sheets.iter().enumerate() {
            for (prop_idx, prop_rule) in sheet.data.properties.iter().enumerate() {
                if document_conditions_active(&prop_rule.conditions, env) {
                    let (_, logical_layer) = self.resolve_rank(
                        origin,
                        sheet_idx,
                        prop_rule.layer.as_deref(),
                        Importance::Normal,
                    );
                    let rank = (logical_layer, sheet_idx, prop_idx);
                    let replace = prop_defs
                        .get(&prop_rule.prop.name)
                        .is_none_or(|(prev, _)| rank >= *prev);
                    if replace {
                        prop_defs.insert(prop_rule.prop.name, (rank, prop_rule.prop.clone()));
                    }
                }
            }
        }
    }

    pub(crate) fn collect_origin_keyframes<'a>(
        &self,
        origin: Origin,
        sheets: &[&'a CompiledSheet],
        env: &Environment,
        keyframes: &mut BTreeMap<String, ((u32, usize, usize), &'a KeyframesDef)>,
    ) {
        for (sheet_idx, sheet) in sheets.iter().enumerate() {
            for (kf_idx, kf_def) in sheet.data.keyframes.iter().enumerate() {
                let conds = sheet
                    .data
                    .keyframe_conditions
                    .get(kf_idx)
                    .map_or(&[][..], |c| c.as_ref());
                if !document_conditions_active(conds, env) {
                    continue;
                }
                let layer = sheet
                    .data
                    .keyframe_layers
                    .get(kf_idx)
                    .and_then(|l| l.as_deref());
                let (_, logical_layer) =
                    self.resolve_rank(origin, sheet_idx, layer, Importance::Normal);
                let rank = (logical_layer, sheet_idx, kf_idx);
                let replace = keyframes
                    .get(&kf_def.name)
                    .is_none_or(|(prev, _)| rank >= *prev);
                if replace {
                    keyframes.insert(kf_def.name.clone(), (rank, kf_def));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn collect_origin_sheets(
        &self,
        origin: Origin,
        sheets: &[&CompiledSheet],
        default_sheet_count: usize,
        ancestor_sheet_count: usize,
        facts: &Facts,
        inherited: &Inherited,
        prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
        env: &Environment,
        raw_custom: &mut BTreeMap<CustomPropId, Vec<RawCandidate>>,
        raw_standard: &mut Vec<RawCandidate>,
        matched_specificity: &mut BTreeMap<String, CascadeSpecificity>,
        record_trace: bool,
        mut dep_recorder: Option<&mut MatchDepRecorder>,
    ) {
        for (sheet_idx, sheet) in sheets.iter().enumerate() {
            let descendant_only = sheet_idx >= default_sheet_count
                && sheet_idx < default_sheet_count + ancestor_sheet_count;
            for rule in &sheet.data.rules {
                if descendant_only && !rule.targets_descendants {
                    continue;
                }
                if !conditions_active_with_deps(
                    &rule.conditions,
                    facts,
                    inherited,
                    prop_defs,
                    env,
                    dep_recorder.as_deref_mut(),
                ) {
                    continue;
                }
                let (sel, spec_overrides) =
                    if descendant_only && let Some(filter) = rule.descendant_filter.as_deref() {
                        (
                            &filter.selector,
                            Some(filter.original_specificities.as_ref()),
                        )
                    } else {
                        (&rule.selector, None)
                    };
                let Some(spec) = (if rule.match_subject_directly {
                    facts
                        .pseudo_element
                        .is_none()
                        .then_some(CascadeSpecificity::new(0, 1, 0))
                } else {
                    match_selector_list_with_plan(
                        sel,
                        &rule.plan,
                        facts,
                        env,
                        spec_overrides,
                        dep_recorder.as_deref_mut(),
                    )
                }) else {
                    continue;
                };
                if record_trace && let Some(ref lbl) = rule.label {
                    matched_specificity
                        .entry(lbl.clone())
                        .and_modify(|prev| {
                            if spec > *prev {
                                *prev = spec;
                            }
                        })
                        .or_insert(spec);
                }
                let (normal_rank, important_rank, logical_layer) = match Self::origin_index(origin)
                {
                    Some(oi) if self.tables[oi].layer_count == 0 => (0, 0, self.offsets[oi]),
                    Some(oi) => {
                        let table = &self.tables[oi];
                        let qualified = rule
                            .layer
                            .as_deref()
                            .map(|raw| qualify_layer_for_sheet(oi, sheet_idx, raw));
                        let normal = table.normal_rank_for(qualified.as_deref());
                        (
                            normal,
                            table.layer_count.saturating_sub(normal),
                            self.offsets[oi].saturating_add(normal),
                        )
                    }
                    None => (0, 0, self.inline_logical_layer),
                };
                for (decl_idx, &decl) in rule.decls.iter().enumerate() {
                    let (importance, layer_rank) = if decl.important {
                        (Importance::Important, important_rank)
                    } else {
                        (Importance::Normal, normal_rank)
                    };
                    let key = CascadeKey::new(
                        origin,
                        importance,
                        layer_rank,
                        spec,
                        sheet_idx as u32,
                        rule.rule_order,
                        decl_idx as u32,
                    );
                    let cand = RawCandidate {
                        key,
                        logical_layer,
                        decl,
                        label: if record_trace {
                            rule.label.clone()
                        } else {
                            None
                        },
                        from_default_sheet: sheet_idx < default_sheet_count,
                    };
                    match decl.property {
                        PropertyId::Custom(id) => raw_custom.entry(id).or_default().push(cand),
                        PropertyId::Standard(_) => raw_standard.push(cand),
                    }
                }
            }
        }
    }
}

#[cfg(feature = "runtime-css")]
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
fn qualify_layer_for_sheet(origin_idx: usize, sheet_idx: usize, raw: &str) -> Cow<'_, str> {
    if !raw.contains("(anonymous#") {
        return Cow::Borrowed(raw);
    }
    Cow::Owned(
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
            .join("."),
    )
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

static NEXT_SHEET_IDENTITY_ID: AtomicU64 = AtomicU64::new(1);

/// 单调递增的无 ABA 样式表身份号；`Debug` 输出不依赖进程全局分配顺序，保持调试快照确定性。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct SheetIdentityId(pub(crate) u64);

impl std::fmt::Debug for SheetIdentityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SheetIdentityId")
    }
}

#[inline]
pub(crate) fn next_sheet_identity_id() -> SheetIdentityId {
    SheetIdentityId(NEXT_SHEET_IDENTITY_ID.fetch_add(1, Ordering::Relaxed))
}

#[derive(Debug)]
pub(crate) struct CompiledSheetData {
    /// 单调递增的无 ABA 样式表身份号（避免跨 drop 地址复用碰撞）。
    pub(crate) identity_id: SheetIdentityId,
    pub(crate) rules: Vec<CompiledRule>,
    pub(crate) properties: Vec<CompiledPropertyRule>,
    pub(crate) keyframes: Vec<KeyframesDef>,
    pub(crate) keyframe_conditions: Vec<Arc<[Arc<RuleCondition>]>>,
    pub(crate) keyframe_layers: Vec<Option<Arc<str>>>,
    pub(crate) hooks: Vec<String>,
    pub(crate) layer_order: Vec<LayerOrderDecl>,
    pub(crate) checked_current: bool,
    /// 本表全部规则与关键帧依赖的可选渲染引擎能力位掩码（`ZCS1` v3 头部单源字段）。
    pub(crate) required_caps: CapabilityFlags,
    /// 前端附加的最低优先级主题默认值（如 Tailwind `@theme default` 调色板与间距变量）；
    /// 优先级低于作者规则、祖先继承与 `Environment.theme_vars`。
    pub(crate) theme_defaults: Arc<[(CustomPropId, Arc<str>)]>,
    /// 本表全部规则合并后的关系与状态依赖摘要。
    pub(crate) deps: RelationDeps,
    /// 是否包含针对后代/子元素的组合符规则（如 `space-x-*`、`space-y-*`、`*:*`、`**:*`），
    /// 需沿渲染树向后代元素的 `Origin::Utilities` 传播以使子元素匹配父级工具类。
    pub(crate) targets_descendants: bool,
    /// 是否存在同时满足「作用于后代元素」且「携带 `@container` 条件」的单条规则。
    ///
    /// 按单规则合取，避免同一样式表中互不相关的后代规则（如 `space-y-4`）与自身条件规则
    /// （如 `@md:flex-row`）在表级布尔合并时产生误报。
    pub(crate) descendant_has_container_queries: bool,
    /// 本表全部规则涉及的伪元素 4 位掩码（O(1) 跳过无伪元素规则的节点）。
    pub(crate) pseudo_element_mask: super::types::PseudoElementMask,
    /// 本表后代目标规则涉及的伪元素 4 位掩码（供父级向子元素传播如 `selection:*` / `*:before:*`）。
    pub(crate) descendant_pseudo_element_mask: super::types::PseudoElementMask,
    /// 本表全部规则与文档级规则的 `@media` 视口/DPR 依赖摘要。
    pub(crate) self_viewport_media: super::viewport_deps::ViewportMediaDeps,
    /// 本表后代目标规则与文档级规则的 `@media` 视口/DPR 依赖摘要。
    pub(crate) descendant_viewport_media: super::viewport_deps::ViewportMediaDeps,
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
                identity_id: next_sheet_identity_id(),
                rules: Vec::new(),
                properties: Vec::new(),
                keyframes: Vec::new(),
                keyframe_conditions: Vec::new(),
                keyframe_layers: Vec::new(),
                hooks: Vec::new(),
                layer_order: Vec::new(),
                checked_current: true,
                required_caps: CapabilityFlags::NONE,
                theme_defaults: Arc::from([]),
                deps: RelationDeps::default(),
                targets_descendants: false,
                descendant_has_container_queries: false,
                pseudo_element_mask: super::types::PseudoElementMask::NONE,
                descendant_pseudo_element_mask: super::types::PseudoElementMask::NONE,
                self_viewport_media: super::viewport_deps::ViewportMediaDeps::default(),
                descendant_viewport_media: super::viewport_deps::ViewportMediaDeps::default(),
            }),
        }
    }

    /// 本样式表共享存储的单调无 ABA 稳定身份键（用于渲染树按唯一表去重索引 `@media` 断点）。
    #[must_use]
    pub fn identity_key(&self) -> u64 {
        self.data.identity_id.0
    }

    /// 是否包含任何视口或 DPR 相关的 `@media` 规则（含文档级 `@layer`/`@property`/`@keyframes`）。
    #[must_use]
    pub fn has_viewport_media_queries(&self) -> bool {
        !self.data.self_viewport_media.is_empty()
    }

    /// 是否包含作用于后代或文档级规则的视口/DPR `@media` 条件。
    #[must_use]
    pub fn has_descendant_viewport_media_queries(&self) -> bool {
        !self.data.descendant_viewport_media.is_empty()
    }

    /// 按给定初始根字号求值本表自身的排序去重 `@media` 视口/DPR 断点摘要。
    #[must_use]
    pub fn evaluate_viewport_media_deps(
        &self,
        initial_root_font_size: super::types::FixedPx,
    ) -> super::viewport_deps::EvaluatedViewportMedia {
        self.data
            .self_viewport_media
            .evaluate(initial_root_font_size)
    }

    /// 按给定初始根字号求值本表后代传播规则与文档级规则的 `@media` 视口/DPR 断点摘要。
    #[must_use]
    pub fn evaluate_descendant_viewport_media_deps(
        &self,
        initial_root_font_size: super::types::FixedPx,
    ) -> super::viewport_deps::EvaluatedViewportMedia {
        self.data
            .descendant_viewport_media
            .evaluate(initial_root_font_size)
    }

    /// 本表全部规则涉及的伪元素 4 位掩码。
    #[must_use]
    pub fn pseudo_element_mask(&self) -> super::types::PseudoElementMask {
        self.data.pseudo_element_mask
    }

    /// 本表作用于后代元素的规则涉及的伪元素 4 位掩码。
    #[must_use]
    pub fn descendant_pseudo_element_mask(&self) -> super::types::PseudoElementMask {
        self.data.descendant_pseudo_element_mask
    }

    /// 是否包含作用于后代/子元素的组合符规则（如 `space-x-*`、`space-y-*`、`*:*`、`**:*`）。
    pub fn targets_descendants(&self) -> bool {
        self.data.targets_descendants
    }

    /// 是否存在同时作用于后代元素且受 `@container` 条件约束的规则。
    pub fn has_descendant_container_queries(&self) -> bool {
        self.data.descendant_has_container_queries
    }

    /// 以真实选择器匹配器与非容器外层条件（`@media`/`@supports`/`@starting-style`）判定本表是否存在
    /// 命中当前节点的 `@container` 规则（供元素自身表与祖先传播表共用单源判定）。
    fn matches_container_query_inner(
        &self,
        facts: &Facts,
        env: &Environment,
        descendant_only: bool,
    ) -> bool {
        if descendant_only {
            if !self.data.descendant_has_container_queries {
                return false;
            }
        } else if !self.data.deps.has_container_queries {
            return false;
        }
        self.data.rules.iter().any(|rule| {
            if descendant_only && !rule.targets_descendants {
                return false;
            }
            if !rule.plan.deps.has_container_queries {
                return false;
            }
            if !conditions_active_without_container(&rule.conditions, facts, env) {
                return false;
            }
            if rule.match_subject_directly {
                facts.pseudo_element.is_none()
            } else {
                let sel = if descendant_only && let Some(filter) = rule.descendant_filter.as_deref()
                {
                    &filter.selector
                } else {
                    &rule.selector
                };
                match_selector_list_with_plan(sel, &rule.plan, facts, env, None, None).is_some()
            }
        })
    }

    /// 以真实选择器匹配器与非容器外层条件（`@media`/`@supports`/`@starting-style`）判定本表是否存在
    /// 命中当前节点的 `@container` 规则（用于元素自身样式表精确门控）。
    pub fn matches_container_query(&self, facts: &Facts, env: &Environment) -> bool {
        self.matches_container_query_inner(facts, env, false)
    }

    /// 以真实选择器匹配器与非容器外层条件（`@media`/`@supports`/`@starting-style`）判定本表是否存在
    /// 命中当前节点的后代 `@container` 规则。
    ///
    /// 无后代 `@container` 规则时 O(1) 返回 `false`；复用与求值相同的 `RuleRelationPlan`、
    /// 条件门控与匹配路径，杜绝表级粗粒度误报和影子匹配器漂移。
    pub fn matches_descendant_container_query(&self, facts: &Facts, env: &Environment) -> bool {
        self.matches_container_query_inner(facts, env, true)
    }

    /// 样式表全部规则合并后的关系与状态依赖摘要。
    pub fn relation_deps(&self) -> &RelationDeps {
        &self.data.deps
    }

    /// 样式表是否包含兄弟关系选择器（`+`、`~`、`peer-*`、`:has(+)`、`:has(~)`）。
    pub fn has_sibling_relation_selectors(&self) -> bool {
        self.data.deps.has_sibling_relation_selectors
    }

    /// 针对具体节点静态事实（tag、`#id`、`.class`、`[attr]`）过滤后的有效依赖摘要。
    ///
    /// 对共享组件 `css!` 作用域表的无关兄弟节点剪除静态主体必不命中的规则订阅，
    /// 避免整组件兄弟因不相关规则的关系变化被错误唤醒。
    pub fn effective_deps_for_node(&self, node: &NodeFacts) -> RelationDeps {
        self.effective_deps_for_node_with_index(node, None, false)
    }

    pub(crate) fn effective_deps_for_node_with_index(
        &self,
        node: &NodeFacts,
        class_index: Option<&super::facts_index::ClassIndex>,
        descendant_only: bool,
    ) -> RelationDeps {
        let mut out = RelationDeps::default();
        for rule in &self.data.rules {
            if descendant_only && !rule.targets_descendants {
                continue;
            }
            if descendant_only && let Some(filter) = rule.descendant_filter.as_deref() {
                rule.plan.collect_effective_deps_for_node(
                    &filter.selector,
                    &rule.conditions,
                    node,
                    class_index,
                    &mut out,
                );
            } else if rule.match_subject_directly {
                out.union_with(&rule.plan.deps);
            } else if rule.plan.has_filterable_subbranches {
                rule.plan.collect_effective_deps_for_node(
                    &rule.selector,
                    &rule.conditions,
                    node,
                    class_index,
                    &mut out,
                );
            } else if selector_list_static_subject_may_match(&rule.selector, node, class_index) {
                out.union_with(&rule.plan.deps);
            }
        }
        out
    }

    /// 样式表内是否存在 `@container` 条件规则。
    pub fn has_container_queries(&self) -> bool {
        self.data.deps.has_container_queries
    }

    /// 附加最低优先级主题默认值表（两阶段原子驻留属性名，任一非法或超限时零写入）。
    ///
    /// # Errors
    ///
    /// 属性名非法（非 `--*`）或属性驻留表容量耗尽时返回 [`SheetParseError`]。
    pub fn with_theme_defaults(self, pairs: &[(&str, &str)]) -> Result<Self, SheetParseError> {
        if pairs.is_empty() {
            return Ok(self);
        }
        for &(name, val) in pairs {
            if !PropertyId::is_valid_custom_name(name) {
                return Err(SheetParseError::Intern(DeclInternError::UnknownProperty(
                    name.to_owned(),
                )));
            }
            if name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(SheetParseError::Intern(DeclInternError::PropertyCapacity(
                    InternCapacityError,
                )));
            }
            if val.len() > super::value::MAX_INTERNED_VALUE_BYTES {
                return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
            }
        }
        let names: Vec<&str> = pairs.iter().map(|&(n, _)| n).collect();
        let ids = CustomPropId::try_intern_batch(&names)
            .map_err(|e| SheetParseError::Intern(DeclInternError::PropertyCapacity(e)))?;
        let mut merged: Vec<(CustomPropId, Arc<str>)> =
            Vec::with_capacity(self.data.theme_defaults.len() + ids.len());
        for (id, v) in self.data.theme_defaults.iter() {
            merged.push((*id, Arc::clone(v)));
        }
        for (id, &(_, val)) in ids.into_iter().zip(pairs) {
            merged.push((id, Arc::from(val)));
        }
        let defaults = super::sort_util::sort_and_dedup_theme_defaults(merged);
        let mut data = match Arc::try_unwrap(self.data) {
            Ok(inner) => inner,
            Err(shared) => CompiledSheetData {
                identity_id: next_sheet_identity_id(),
                rules: shared.rules.clone(),
                properties: shared.properties.clone(),
                keyframes: shared.keyframes.clone(),
                keyframe_conditions: shared.keyframe_conditions.clone(),
                keyframe_layers: shared.keyframe_layers.clone(),
                hooks: shared.hooks.clone(),
                layer_order: shared.layer_order.clone(),
                checked_current: shared.checked_current,
                required_caps: shared.required_caps,
                theme_defaults: Arc::clone(&shared.theme_defaults),
                deps: shared.deps.clone(),
                targets_descendants: shared.targets_descendants,
                descendant_has_container_queries: shared.descendant_has_container_queries,
                pseudo_element_mask: shared.pseudo_element_mask,
                descendant_pseudo_element_mask: shared.descendant_pseudo_element_mask,
                self_viewport_media: shared.self_viewport_media.clone(),
                descendant_viewport_media: shared.descendant_viewport_media.clone(),
            },
        };
        data.identity_id = next_sheet_identity_id();
        data.theme_defaults = defaults;
        Ok(Self {
            data: Arc::new(data),
        })
    }

    /// 枚举本表声明中引用的全部 `var(--...)` 自定义属性名（去重排序，供前端收集最小主题默认值表）。
    pub fn referenced_var_names(&self) -> Vec<String> {
        let mut names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for rule in &self.data.rules {
            for decl in rule.decls.iter() {
                if let Some(raw) = decl.value.raw_var_text() {
                    collect_var_names_from_text(&raw, &mut names);
                }
            }
        }
        names.into_iter().collect()
    }

    /// 表内附加的最低优先级主题默认值切片。
    pub fn theme_defaults(&self) -> &[(CustomPropId, Arc<str>)] {
        &self.data.theme_defaults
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
    #[cfg(feature = "runtime-css")]
    pub fn parse_css(css: &str, matrix: CapabilityMatrix) -> Result<Self, SheetParseError> {
        let mut builder = SheetBuilder::new(matrix);
        builder.push_stylesheet(css)?;
        Ok(builder.build())
    }

    /// 返回本样式表依赖的可选渲染引擎能力位掩码。
    #[must_use]
    pub fn required_caps(&self) -> CapabilityFlags {
        self.data.required_caps
    }

    /// 克隆本样式表并剥离全部已在 `CURRENT` 编译期静态验证成立的 `RuleCondition::Supports` 条件节点。
    ///
    /// 严格仅接受 `checked_current == true` 样式表（在宏展开期或 `build.rs` 写入 `ZCS1` 载荷之前调用），
    /// 使纯静态运行期二进制（未启用 `runtime-css`）无需携带 `@supports` 复解析器即可安全水合。
    ///
    /// # Errors
    ///
    /// 若本表为 `FULL_CASCADE`（`checked_current == false`），返回 [`SheetParseError::UnsupportedInput`]，
    /// 防止未剪枝的假 `@supports` 或 Tier-C 条件被误激活。
    pub fn without_supports_conditions(&self) -> Result<Self, SheetParseError> {
        let s = &self.data;
        if !s.checked_current {
            return Err(SheetParseError::UnsupportedInput(
                "`without_supports_conditions` requires a `CapabilityMatrix::CURRENT` compiled sheet",
            ));
        }
        let strip_slice = |conds: &Arc<[Arc<RuleCondition>]>| -> Arc<[Arc<RuleCondition>]> {
            if !conds
                .iter()
                .any(|c| matches!(c.as_ref(), RuleCondition::Supports(_)))
            {
                return Arc::clone(conds);
            }
            conds
                .iter()
                .filter(|c| !matches!(c.as_ref(), RuleCondition::Supports(_)))
                .cloned()
                .collect::<Vec<_>>()
                .into()
        };
        let rules: Vec<CompiledRule> = s
            .rules
            .iter()
            .map(|r| {
                let mut cloned = r.clone();
                cloned.conditions = strip_slice(&r.conditions);
                cloned
            })
            .collect();
        let properties: Vec<CompiledPropertyRule> = s
            .properties
            .iter()
            .map(|p| CompiledPropertyRule {
                prop: p.prop.clone(),
                conditions: strip_slice(&p.conditions),
                layer: p.layer.clone(),
            })
            .collect();
        let keyframe_conditions: Vec<Arc<[Arc<RuleCondition>]>> =
            s.keyframe_conditions.iter().map(strip_slice).collect();
        Ok(Self {
            data: Arc::new(CompiledSheetData {
                identity_id: next_sheet_identity_id(),
                rules,
                properties,
                keyframes: s.keyframes.clone(),
                keyframe_conditions,
                keyframe_layers: s.keyframe_layers.clone(),
                hooks: s.hooks.clone(),
                layer_order: s.layer_order.clone(),
                checked_current: s.checked_current,
                required_caps: s.required_caps,
                theme_defaults: Arc::clone(&s.theme_defaults),
                deps: s.deps.clone(),
                targets_descendants: s.targets_descendants,
                descendant_has_container_queries: s.descendant_has_container_queries,
                pseudo_element_mask: s.pseudo_element_mask,
                descendant_pseudo_element_mask: s.descendant_pseudo_element_mask,
                self_viewport_media: s.self_viewport_media.clone(),
                descendant_viewport_media: s.descendant_viewport_media.clone(),
            }),
        })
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

/// 按能力矩阵解析单条 `property: value` CSS 属性声明（供 `style:<prop>` 与 `style:--<var>` 共用）。
///
/// 在拼接交由内联解析器之前，先以 CSS 词法器校验属性名无语法注入，并拒绝值文本在
/// 顶层（括号/方括号/花括号深度为 0）包含 `;`，随后再断言原始解析结果恰好产生一条同名声明，
/// 从源头杜绝分号偷渡第二条 CSS 声明。空/纯空白值返回空列表（表示不发射/移除该声明）。
pub(crate) fn parse_single_property_decls(
    property: &str,
    value: &str,
    matrix: CapabilityMatrix,
) -> Result<Vec<Decl>, SheetParseError> {
    let trimmed_prop = property.trim();
    if trimmed_prop.is_empty() || trimmed_prop != property {
        return Err(SheetParseError::Parse(format!(
            "invalid CSS property name `{property}`"
        )));
    }
    let prop_tokens = zenui_css_value_parse::lexer::tokenize(trimmed_prop)
        .map_err(|e| SheetParseError::Parse(e.to_string()))?;
    if prop_tokens.len() != 1
        || !matches!(
            prop_tokens[0].token,
            zenui_css_value_parse::lexer::CssToken::Ident(_)
        )
    {
        return Err(SheetParseError::Parse(format!(
            "invalid CSS property name `{property}`"
        )));
    }

    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let value_tokens = zenui_css_value_parse::lexer::tokenize(trimmed)
        .map_err(|e| SheetParseError::Parse(e.to_string()))?;
    let mut delims: Vec<u8> = Vec::new();
    let mut has_significant = false;
    for spanned in &value_tokens {
        match &spanned.token {
            zenui_css_value_parse::lexer::CssToken::Whitespace => {}
            zenui_css_value_parse::lexer::CssToken::Function(_)
            | zenui_css_value_parse::lexer::CssToken::LeftParen => {
                has_significant = true;
                delims.push(b')');
            }
            zenui_css_value_parse::lexer::CssToken::LeftBracket => {
                has_significant = true;
                delims.push(b']');
            }
            zenui_css_value_parse::lexer::CssToken::LeftBrace => {
                has_significant = true;
                delims.push(b'}');
            }
            zenui_css_value_parse::lexer::CssToken::RightParen => {
                has_significant = true;
                if delims.pop() != Some(b')') {
                    return Err(SheetParseError::Parse(
                        "unbalanced closing delimiter in single-property CSS value".to_owned(),
                    ));
                }
            }
            zenui_css_value_parse::lexer::CssToken::RightBracket => {
                has_significant = true;
                if delims.pop() != Some(b']') {
                    return Err(SheetParseError::Parse(
                        "unbalanced closing delimiter in single-property CSS value".to_owned(),
                    ));
                }
            }
            zenui_css_value_parse::lexer::CssToken::RightBrace => {
                has_significant = true;
                if delims.pop() != Some(b'}') {
                    return Err(SheetParseError::Parse(
                        "unbalanced closing delimiter in single-property CSS value".to_owned(),
                    ));
                }
            }
            zenui_css_value_parse::lexer::CssToken::Semicolon if delims.is_empty() => {
                return Err(SheetParseError::Parse(
                    "single-property CSS value must not contain top-level `;`".to_owned(),
                ));
            }
            _ => {
                has_significant = true;
            }
        }
    }
    if !delims.is_empty() {
        return Err(SheetParseError::Parse(
            "unclosed delimiter in single-property CSS value".to_owned(),
        ));
    }
    if !has_significant {
        return Err(SheetParseError::Parse(
            "single-property CSS value contains no value tokens".to_owned(),
        ));
    }

    let css = format!("{trimmed_prop}: {trimmed}");
    let is_full = matrix.profile() == CapabilityProfile::FullCascade;
    let parsed = if is_full {
        parse_inline_style_full_cascade(&css)
    } else {
        parse_inline_style(&css)
    }
    .map_err(|e| SheetParseError::Parse(e.to_string()))?;
    if parsed.len() != 1 || !parsed[0].property.eq_ignore_ascii_case(trimmed_prop) {
        return Err(SheetParseError::Parse(format!(
            "single-property CSS value for `{trimmed_prop}` must produce exactly one declaration"
        )));
    }
    let decl = &parsed[0];
    let mut prepared = Vec::with_capacity(1);
    if is_full {
        if PropertyId::is_valid_custom_name(&decl.property) {
            if validate_declaration_value_str(&decl.raw_value, false, true).is_err() {
                return Ok(Vec::new());
            }
        } else if let Some(std_prop) =
            StandardProperty::from_css_name(&decl.property.to_ascii_lowercase())
            && !is_valid_full_cascade_decl(std_prop, &decl.value, Some(&decl.raw_value))
        {
            return Ok(Vec::new());
        }
        match Decl::prepare_from_parsed(decl) {
            Ok(p) => prepared.push(p),
            Err(DeclInternError::UnknownProperty(_)) => return Ok(Vec::new()),
            Err(e) => return Err(SheetParseError::Intern(e)),
        }
    } else {
        matrix.check_inline_declaration(decl)?;
        prepared.push(Decl::prepare_from_parsed(decl)?);
    }
    let (decls, _) = Decl::commit_prepared_batch(prepared, &[])?;
    Ok(decls)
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
    let mut prepared = Vec::with_capacity(parsed.len());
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
            match Decl::prepare_from_parsed(decl) {
                Ok(p) => prepared.push(p),
                Err(DeclInternError::UnknownProperty(_)) => {}
                Err(e) => return Err(SheetParseError::Intern(e)),
            }
        } else {
            matrix.check_inline_declaration(decl)?;
            prepared.push(Decl::prepare_from_parsed(decl)?);
        }
    }
    let (decls, _) = Decl::commit_prepared_batch(prepared, &[])?;
    Ok(decls)
}

/// 直接将内联 `style` 声明列表解析为单条 `:scope` 规则的 [`CompiledSheet`]，
/// 杜绝字符串拼接导致的 `}` 规则逃逸注入。
pub(crate) fn parse_inline_as_scope_sheet(
    inline: &str,
    matrix: CapabilityMatrix,
) -> Result<CompiledSheet, SheetParseError> {
    #[cfg(not(feature = "runtime-css"))]
    if matrix.profile() == CapabilityProfile::FullCascade {
        return Err(SheetParseError::UnsupportedInput(
            "FullCascade inline style parsing requires the `runtime-css` feature",
        ));
    }
    let decls = parse_inline_decls(inline, matrix)?;
    let mut required_caps = CapabilityFlags::NONE;
    for &decl in &decls {
        required_caps = required_caps.union(required_caps_for_decl(decl));
    }
    let mut rules = Vec::new();
    if !decls.is_empty() {
        let selector = SelectorList {
            selectors: vec![ComplexSelector {
                head: CompoundSelector {
                    element: None,
                    simples: vec![SimpleSelector::PseudoClass(PseudoClass::Scope)],
                    pseudo_element: None,
                },
                tail: Vec::new(),
            }],
        };
        rules.push(CompiledRule {
            selector,
            conditions: Arc::from([]),
            decls: Arc::from(decls),
            rule_order: 0,
            layer: None,
            label: None,
            match_subject_directly: true,
            targets_descendants: false,
            descendant_filter: None,
            plan: RuleRelationPlan::default(),
        });
    }
    Ok(CompiledSheet {
        data: Arc::new(CompiledSheetData {
            identity_id: next_sheet_identity_id(),
            rules,
            properties: Vec::new(),
            keyframes: Vec::new(),
            keyframe_conditions: Vec::new(),
            keyframe_layers: Vec::new(),
            hooks: Vec::new(),
            layer_order: Vec::new(),
            checked_current: matrix.profile() == CapabilityProfile::Current,
            required_caps,
            theme_defaults: Arc::from([]),
            deps: RelationDeps::default(),
            targets_descendants: false,
            descendant_has_container_queries: false,
            pseudo_element_mask: super::types::PseudoElementMask::NONE,
            descendant_pseudo_element_mask: super::types::PseudoElementMask::NONE,
            self_viewport_media: super::viewport_deps::ViewportMediaDeps::default(),
            descendant_viewport_media: super::viewport_deps::ViewportMediaDeps::default(),
        }),
    })
}

#[cfg(feature = "runtime-css")]
#[derive(Debug, Default)]
struct BuilderLayerSeen {
    unconditional: bool,
    cond_slice_ptrs: HashSet<usize>,
}

/// 面向 Tier-1 公共面与前端（如 `zenui-tailwind`）的样式表构造器，不暴露任何 `zenui-css` 类型。
#[cfg(feature = "runtime-css")]
#[derive(Debug)]
pub struct SheetBuilder {
    matrix: CapabilityMatrix,
    selector_profile: SelectorProfile,
    allow_lowered_selectors: bool,
    ignore_unknown_standard_props: bool,
    pending_rules: Vec<(u32, u32, CompiledRule)>,
    staged_relations: StagedRelationCompounds,
    committed_relation_ids: Vec<CompoundId>,
    properties: Vec<CompiledPropertyRule>,
    latest_unlayered_prop_slot: HashMap<CustomPropId, usize>,
    keyframes: Vec<KeyframesDef>,
    keyframe_conditions: Vec<Arc<[Arc<RuleCondition>]>>,
    keyframe_layers: Vec<Option<Arc<str>>>,
    hooks: Vec<String>,
    hooks_seen: HashSet<String>,
    layer_order: Vec<LayerOrderDecl>,
    layer_order_seen: HashMap<String, BuilderLayerSeen>,
    next_auto_order: u32,
    next_insertion_seq: u32,
    anon_batch_seq: u32,
}

#[cfg(feature = "runtime-css")]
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
            staged_relations: StagedRelationCompounds::default(),
            committed_relation_ids: Vec::new(),
            properties: Vec::new(),
            latest_unlayered_prop_slot: HashMap::new(),
            keyframes: Vec::new(),
            keyframe_conditions: Vec::new(),
            keyframe_layers: Vec::new(),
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

    /// 完成构建并按 `(rule_order, insertion_seq)` 稳定分配无碰撞稠密排序位产出 [`CompiledSheet`]。
    pub fn build(mut self) -> CompiledSheet {
        self.pending_rules.sort_by_key(|(ord, seq, _)| (*ord, *seq));
        let mut rules: Vec<CompiledRule> = self
            .pending_rules
            .into_iter()
            .map(|(_, _, rule)| rule)
            .collect();
        let meta = finalize_compiled_rules(&mut rules);
        let (self_viewport_media, descendant_viewport_media) =
            super::viewport_deps::extract_sheet_viewport_media_deps(
                &rules,
                &self.properties,
                &self.keyframe_conditions,
                &self.layer_order,
            );
        let required_caps =
            required_caps_for_sheet_parts(&rules, &self.properties, &self.keyframes);
        CompiledSheet {
            data: Arc::new(CompiledSheetData {
                identity_id: next_sheet_identity_id(),
                rules,
                properties: self.properties,
                keyframes: self.keyframes,
                keyframe_conditions: self.keyframe_conditions,
                keyframe_layers: self.keyframe_layers,
                hooks: self.hooks,
                layer_order: self.layer_order,
                checked_current: self.matrix.profile() == CapabilityProfile::Current,
                required_caps,
                theme_defaults: Arc::from([]),
                deps: meta.deps,
                targets_descendants: meta.targets_descendants,
                descendant_has_container_queries: meta.descendant_has_container_queries,
                pseudo_element_mask: meta.pseudo_element_mask,
                descendant_pseudo_element_mask: meta.descendant_pseudo_element_mask,
                self_viewport_media,
                descendant_viewport_media,
            }),
        }
    }
}

/// 面向前端下沉层的纯干跑预算与门禁校验器。
///
/// 与 [`LoweredSheetBuilder`] / [`SheetBuilder::push_lowered_rule`] 复用同一套选择器去糖、
/// 外层 `@` 规则、`@layer` 层序去重、`@property` 校验与声明预算逻辑，但绝不写入或锁定全局
/// `PROP_INTERNER` / `VALUE_POOL`，也不保留规则体或层表。
#[cfg(feature = "runtime-css")]
#[derive(Debug)]
pub struct LoweredSheetChecker {
    inner: sheet_lower::LoweredDryRun,
}

#[cfg(feature = "runtime-css")]
impl LoweredSheetChecker {
    /// 按给定 [`CapabilityMatrix`] 新建前端下沉干跑校验器。
    pub fn new(matrix: CapabilityMatrix) -> Self {
        Self {
            inner: sheet_lower::LoweredDryRun::new(matrix),
        }
    }

    /// 校验单条结构化下沉规则（含外层 at-rule、`@layer`、选择器去糖、能力门禁与确定性声明预算）。
    ///
    /// # Errors
    ///
    /// 达到容量/深度/节点上限、能力矩阵拒绝或声明超限时返回 [`SheetParseError`]。
    pub fn check_lowered_rule(
        &mut self,
        selector: &str,
        at_rules: &[(String, String)],
        decls: &[(String, String, bool)],
    ) -> Result<(), SheetParseError> {
        self.inner.check_lowered_rule(selector, at_rules, decls)
    }

    /// 同 [`Self::check_lowered_rule`]，并返回通过解析与能力门禁的存活声明下标列表。
    pub fn check_lowered_rule_surviving(
        &mut self,
        selector: &str,
        at_rules: &[(String, String)],
        decls: &[(String, String, bool)],
    ) -> Result<Vec<usize>, SheetParseError> {
        self.inner
            .check_lowered_rule_surviving(selector, at_rules, decls)
    }

    /// 校验单条前端提升的 `@property` 自定义属性注册。
    pub fn check_lowered_property(
        &mut self,
        name: &str,
        descriptors: &[(String, String)],
    ) -> Result<&mut Self, SheetParseError> {
        self.inner.check_lowered_property(name, descriptors)?;
        Ok(self)
    }

    /// 校验单条前端提升的 `@keyframes` 关键帧定义（同源于 `LoweredSheetBuilder::push_lowered_keyframes`）。
    pub fn check_lowered_keyframes(
        &mut self,
        name: &str,
        stops: &[LoweredKeyframeStop<'_>],
    ) -> Result<&mut Self, SheetParseError> {
        self.inner.check_lowered_keyframes(name, stops)?;
        Ok(self)
    }
}

/// 供 `LoweredSheetBuilder::push_lowered_keyframes`（需 `runtime-css` 特性）传入的单条关键帧停点切片描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoweredKeyframeStop<'a> {
    /// 停点偏移列表（万分之一百分点，`0..=1_000_000`）。
    pub offsets_bp: &'a [u32],
    /// 该停点的 `(property, value)` 声明切片。
    pub decls: &'a [(String, String)],
}

/// 面向前端下沉层的整批事务性样式表构造器。
///
/// 在整批 [`Self::push_lowered_rule`] / [`Self::push_lowered_property`] 期间仅在本地暂存并执行
/// 与 [`LoweredSheetChecker`] 完全同源的校验与去重；直到 [`Self::finish`] 才一次性按固定锁序
/// 原子提交全局驻留池，确保多候选批处理任一步失败时零污染全局驻留池。
#[cfg(feature = "runtime-css")]
#[derive(Debug)]
pub struct LoweredSheetBuilder {
    inner: sheet_lower::LoweredStaged,
}

#[cfg(feature = "runtime-css")]
impl LoweredSheetBuilder {
    /// 按给定 [`CapabilityMatrix`] 新建整批事务性下沉样式表构造器。
    pub fn new(matrix: CapabilityMatrix) -> Self {
        Self {
            inner: sheet_lower::LoweredStaged::new(matrix),
        }
    }

    /// 暂存并校验单条结构化下沉规则，返回实际通过校验并将写入样式表的声明索引列表。
    ///
    /// # Errors
    ///
    /// 达到容量/深度/节点上限、能力矩阵拒绝或声明超限时返回 [`SheetParseError`]，且不改动 `self`。
    pub fn push_lowered_rule(
        &mut self,
        rule_order: u32,
        selector: &str,
        at_rules: &[(String, String)],
        decls: &[(String, String, bool)],
        label: Option<&str>,
    ) -> Result<Vec<usize>, SheetParseError> {
        self.inner
            .push_lowered_rule(rule_order, selector, at_rules, decls, label)
    }

    /// 暂存并校验单条前端提升的 `@property` 自定义属性注册（失败时回滚不改动 `self`）。
    pub fn push_lowered_property(
        &mut self,
        name: &str,
        descriptors: &[(String, String)],
    ) -> Result<&mut Self, SheetParseError> {
        self.inner.push_lowered_property(name, descriptors)?;
        Ok(self)
    }

    /// 暂存并校验单条前端提升的 `@keyframes` 关键帧定义（失败时回滚不改动 `self`）。
    pub fn push_lowered_keyframes(
        &mut self,
        name: &str,
        stops: &[LoweredKeyframeStop<'_>],
    ) -> Result<&mut Self, SheetParseError> {
        self.inner.push_lowered_keyframes(name, stops)?;
        Ok(self)
    }

    /// 原子提交整批已暂存的声明、`@property` 与 `@keyframes` 并产出 [`CompiledSheet`]。
    pub fn finish(self) -> Result<CompiledSheet, SheetParseError> {
        self.inner.finish()
    }
}

#[cfg(feature = "runtime-css")]
#[derive(Debug)]
pub(super) struct PreparedPropertyRule {
    pub(super) name: String,
    pub(super) syntax: PropertySyntax,
    pub(super) inherits: bool,
    pub(super) initial_value: Option<String>,
}

#[cfg(feature = "runtime-css")]
fn prepare_property_rule(
    rule: &PropertyRule,
    validate_full_cascade: bool,
    check_global_capacity: bool,
) -> Result<Option<PreparedPropertyRule>, SheetParseError> {
    if rule.name.len() > MAX_INTERNED_NAME_BYTES {
        return Err(SheetParseError::Intern(DeclInternError::PropertyCapacity(
            InternCapacityError,
        )));
    }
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
    if check_global_capacity {
        CustomPropId::check_capacity_for(&rule.name)
            .map_err(|e| SheetParseError::Intern(DeclInternError::PropertyCapacity(e)))?;
    }
    Ok(Some(PreparedPropertyRule {
        name: rule.name.clone(),
        syntax,
        inherits,
        initial_value: rule.initial_value.clone(),
    }))
}

/// 经统一 CSS 词法器从声明文本提取全部顶层与嵌套 `var(--name ...)` 的解码后自定义属性名。
pub(crate) fn collect_var_names_from_text(raw: &str, out: &mut std::collections::BTreeSet<String>) {
    let Ok(tokens) = zenui_css_value_parse::lexer::tokenize(raw) else {
        return;
    };
    let mut i = 0;
    while i < tokens.len() {
        if let zenui_css_value_parse::lexer::CssToken::Function(ref fname) = tokens[i].token
            && fname.eq_ignore_ascii_case("var")
        {
            let mut j = i + 1;
            while j < tokens.len()
                && matches!(
                    tokens[j].token,
                    zenui_css_value_parse::lexer::CssToken::Whitespace
                )
            {
                j += 1;
            }
            if j < tokens.len()
                && let zenui_css_value_parse::lexer::CssToken::Ident(ref name) = tokens[j].token
                && PropertyId::is_valid_custom_name(name)
            {
                out.insert(name.clone());
            }
        }
        i += 1;
    }
}
