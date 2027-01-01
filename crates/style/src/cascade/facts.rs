//! resolve 阶段读取的节点事实、元素树、环境与错误类型。
//!
//! 全部数据结构按确定性顺序存储（`BTreeMap` / 有序切片），遍历不依赖哈希随机种子；
//! 所有公开错误枚举标记 `#[non_exhaustive]`，不暴露 `zenui-css` 内部 AST 类型。

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

#[cfg(feature = "runtime-css")]
use zenui_css_ir::parser::ParsedRule;
#[cfg(feature = "runtime-css")]
use zenui_css_ir::selector::{PseudoClass, SelectorList, SelectorProfile, SimpleSelector};
#[cfg(feature = "runtime-css")]
use zenui_css_ir::value::CssValue;
#[cfg(feature = "runtime-css")]
use zenui_css_ir::value::CssWideKeyword;
#[cfg(feature = "runtime-css")]
use zenui_css_parse::parser::parse_stylesheet;

#[cfg(feature = "runtime-css")]
use super::Importance;
use super::capability::{CapabilityError, CapabilityMatrix};
use super::deps::TreeRelationFacts;
use super::facts_index::TreeIndex;
use super::property::{CustomPropId, PropertyId};
#[cfg(feature = "runtime-css")]
use super::resolve_var::{has_real_var_or_attr_token, parse_single_wide_keyword};
#[cfg(feature = "runtime-css")]
use super::sheet::LayerRankTable;
use super::sheet::SheetParseError;
use super::theme_palette::{ThemeVarMask, TypedThemeEntry, theme_var_slot_from_name};
use super::types::{
    CascadeDirection, CascadeMediaType, CascadePseudoElement, ColorRgba, ColorSchemePref,
    ContrastPref, FixedFactor, FixedPx, ForcedColorsPref, HoverPref, PointerPref,
    ReducedMotionPref,
};
use super::value::{CascadeSystemColor, DeclInternError};

/// 节点伪类状态位集（单 `u64` 紧凑表示，支持按位组合与零分配查询）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PseudoStateFlags(u64);

impl PseudoStateFlags {
    /// 空状态集。
    pub const EMPTY: Self = Self(0);
    /// `:hover`
    pub const HOVER: Self = Self(1 << 0);
    /// `:focus`
    pub const FOCUS: Self = Self(1 << 1);
    /// `:focus-visible`
    pub const FOCUS_VISIBLE: Self = Self(1 << 2);
    /// `:focus-within`
    pub const FOCUS_WITHIN: Self = Self(1 << 3);
    /// `:active`
    pub const ACTIVE: Self = Self(1 << 4);
    /// `:disabled`
    pub const DISABLED: Self = Self(1 << 5);
    /// `:enabled`
    pub const ENABLED: Self = Self(1 << 6);
    /// `:checked`
    pub const CHECKED: Self = Self(1 << 7);
    /// `:indeterminate`
    pub const INDETERMINATE: Self = Self(1 << 8);
    /// `:placeholder-shown`
    pub const PLACEHOLDER_SHOWN: Self = Self(1 << 9);
    /// `:autofill`
    pub const AUTOFILL: Self = Self(1 << 10);
    /// `:optional`
    pub const OPTIONAL: Self = Self(1 << 11);
    /// `:required`
    pub const REQUIRED: Self = Self(1 << 12);
    /// `:valid`
    pub const VALID: Self = Self(1 << 13);
    /// `:invalid`
    pub const INVALID: Self = Self(1 << 14);
    /// `:user-valid`
    pub const USER_VALID: Self = Self(1 << 15);
    /// `:user-invalid`
    pub const USER_INVALID: Self = Self(1 << 16);
    /// `:in-range`
    pub const IN_RANGE: Self = Self(1 << 17);
    /// `:out-of-range`
    pub const OUT_OF_RANGE: Self = Self(1 << 18);
    /// `:read-only`
    pub const READ_ONLY: Self = Self(1 << 19);
    /// `:empty`
    pub const EMPTY_STATE: Self = Self(1 << 20);
    /// `:target`
    pub const TARGET: Self = Self(1 << 21);
    /// `:visited`
    pub const VISITED: Self = Self(1 << 22);
    /// `:inert`
    pub const INERT: Self = Self(1 << 23);
    /// `:open`
    pub const OPEN: Self = Self(1 << 24);
    /// `:popover-open`
    pub const POPOVER_OPEN: Self = Self(1 << 25);
    /// `:default`
    pub const DEFAULT_STATE: Self = Self(1 << 26);
    /// `:root`
    pub const ROOT: Self = Self(1 << 27);
    /// `:host`
    pub const HOST: Self = Self(1 << 28);
    /// `:scope`
    pub const SCOPE: Self = Self(1 << 29);
    /// `@starting-style`
    pub const STARTING_STYLE: Self = Self(1 << 30);
    /// `:read-write`
    pub const READ_WRITE: Self = Self(1 << 31);
    /// `:link`
    pub const LINK: Self = Self(1 << 32);
    /// `:defined`
    pub const DEFINED: Self = Self(1 << 33);
    /// `:modal`
    pub const MODAL: Self = Self(1 << 34);
    /// `:fullscreen`
    pub const FULLSCREEN: Self = Self(1 << 35);
    /// 渲染器托管 Presence：`[data-starting-style]` 依赖位。
    pub const PRESENCE_STARTING_STYLE: Self = Self(1 << 36);
    /// 渲染器托管 Presence：`[data-ending-style]` 依赖位。
    pub const PRESENCE_ENDING_STYLE: Self = Self(1 << 37);
    /// 渲染器托管 Presence：`[data-entering]` 依赖位。
    pub const PRESENCE_ENTERING: Self = Self(1 << 38);
    /// 渲染器托管 Presence：`[data-exiting]` 依赖位。
    pub const PRESENCE_EXITING: Self = Self(1 << 39);

    /// 按位合并两个状态集。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 去除指定标志位。
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// 是否包含指定全部标志位。
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 是否不含任何状态标志位。
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 底层位掩码。
    pub const fn bits(self) -> u64 {
        self.0
    }

    pub(crate) const fn from_bits_raw(bits: u64) -> Self {
        Self(bits)
    }

    /// 按 CSS 伪类名（不含前导 `:`）查找对应状态位。
    pub fn from_pseudo_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "hover" => Some(Self::HOVER),
            "focus" => Some(Self::FOCUS),
            "focus-visible" => Some(Self::FOCUS_VISIBLE),
            "focus-within" => Some(Self::FOCUS_WITHIN),
            "active" => Some(Self::ACTIVE),
            "disabled" => Some(Self::DISABLED),
            "enabled" => Some(Self::ENABLED),
            "checked" => Some(Self::CHECKED),
            "indeterminate" => Some(Self::INDETERMINATE),
            "placeholder-shown" => Some(Self::PLACEHOLDER_SHOWN),
            "autofill" => Some(Self::AUTOFILL),
            "optional" => Some(Self::OPTIONAL),
            "required" => Some(Self::REQUIRED),
            "valid" => Some(Self::VALID),
            "invalid" => Some(Self::INVALID),
            "user-valid" => Some(Self::USER_VALID),
            "user-invalid" => Some(Self::USER_INVALID),
            "in-range" => Some(Self::IN_RANGE),
            "out-of-range" => Some(Self::OUT_OF_RANGE),
            "read-only" => Some(Self::READ_ONLY),
            "read-write" => Some(Self::READ_WRITE),
            "empty" => Some(Self::EMPTY_STATE),
            "target" => Some(Self::TARGET),
            "link" => Some(Self::LINK),
            "visited" => Some(Self::VISITED),
            "inert" => Some(Self::INERT),
            "open" => Some(Self::OPEN),
            "popover-open" => Some(Self::POPOVER_OPEN),
            "defined" => Some(Self::DEFINED),
            "modal" => Some(Self::MODAL),
            "fullscreen" => Some(Self::FULLSCREEN),
            "default" => Some(Self::DEFAULT_STATE),
            "root" => Some(Self::ROOT),
            "host" => Some(Self::HOST),
            "scope" => Some(Self::SCOPE),
            _ => None,
        }
    }
}

/// 元素是否建立 `@container` 尺寸查询容器及其包含轴。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContainerTypeFact {
    /// 不建立尺寸容器。
    #[default]
    Normal,
    /// `container-type: inline-size`（仅回答 `width` / `inline-size` 查询）。
    InlineSize,
    /// `container-type: size`（同时回答行内轴与块轴查询）。
    Size,
}

/// 单个元素节点用于选择器与容器查询匹配的事实快照。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeFacts {
    /// 元素标签名（小写，如 `"view"`、`"button"`、`"div"`）。
    pub tag: String,
    /// 可选 `#id`。
    pub id: Option<String>,
    /// 元素挂载的全部 class token。
    pub classes: Vec<String>,
    /// 开放命名空间属性表（按字典序存储，确定性遍历）。
    pub attrs: BTreeMap<String, String>,
    /// 伪类状态位集。
    pub states: PseudoStateFlags,
    /// 元素局部覆盖的书写方向；`None` 时继承环境方向。
    pub direction: Option<CascadeDirection>,
    /// 容器查询包含轴类型。
    pub container_type: ContainerTypeFact,
    /// 具名容器名条目列表（`container-name`）；条目既可为单个名称，也可保存经 CSSOM 转义的空格分隔串。
    pub container_names: Vec<String>,
    /// 容器已测量的 `(width, height)`；`None` 表示尚未测量或非容器。
    pub container_size: Option<(FixedPx, FixedPx)>,
    /// 可选容器计算字号（用于 `@container` 中的 `em`/`ex`/`ch`/`cap`/`ic` 换算）；
    /// `None` 时自动从继承链上的容器计算样式获取，无容器字体信息时回退环境初始根字号。
    pub container_font_size: Option<FixedPx>,
    /// 可选容器计算行高（用于 `@container` 中的 `lh` 换算）；`None` 时取容器字号 × `1.2`。
    pub container_line_height: Option<FixedPx>,
    /// 是否包含非空文本子节点（供 `:empty` 区分 `<div data-probe> </div>` 与 `<div></div>`）。
    pub has_text_content: bool,
}

impl NodeFacts {
    /// 创建指定标签的节点事实。
    pub fn new(tag: impl Into<String>) -> Self {
        Self {
            tag: tag.into().to_ascii_lowercase(),
            ..Self::default()
        }
    }

    /// 设置 `#id`。
    #[must_use]
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// 追加一个 class。
    #[must_use]
    pub fn with_class(mut self, class: impl Into<String>) -> Self {
        self.classes.push(class.into());
        self
    }

    /// 批量追加 class。
    #[must_use]
    pub fn with_classes<I, S>(mut self, classes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.classes.extend(classes.into_iter().map(Into::into));
        self
    }

    /// 设置一个属性键值对（布尔属性传入空串 `""`）。
    #[must_use]
    pub fn with_attr(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attrs
            .insert(name.into().to_ascii_lowercase(), value.into());
        self
    }

    /// 合并伪类状态位。
    #[must_use]
    pub fn with_states(mut self, states: PseudoStateFlags) -> Self {
        self.states = self.states.union(states);
        self
    }

    /// 声明容器查询事实（类型、可选名称列表与已测量尺寸）。
    #[must_use]
    pub fn with_container(
        mut self,
        container_type: ContainerTypeFact,
        names: Vec<String>,
        size: Option<(FixedPx, FixedPx)>,
    ) -> Self {
        self.container_type = container_type;
        self.container_names = names;
        self.container_size = size;
        self
    }

    /// 声明容器的显式计算字号与可选行高（供 `@container` 内 `em`/`lh` 等字体相对单位换算）。
    #[must_use]
    pub fn with_container_font_metrics(
        mut self,
        font_size: FixedPx,
        line_height: Option<FixedPx>,
    ) -> Self {
        self.container_font_size = Some(font_size);
        self.container_line_height = line_height;
        self
    }

    /// 检查节点是否带有指定 class（显式 `attrs["class"]` 按 HTML ASCII 空白分词优先于 `classes`）。
    pub fn has_class(&self, class: &str) -> bool {
        if class.is_empty() {
            return false;
        }
        if let Some(raw) = self.attrs.get("class") {
            raw.split_ascii_whitespace().any(|tok| tok == class)
        } else {
            self.classes.iter().any(|c| c == class)
        }
    }

    /// 读取有效非空 `#id`（显式 `attrs["id"]` 优先于 `self.id`；空字符串视作无 `#id` 匹配）。
    pub(crate) fn effective_id(&self) -> Option<&str> {
        if let Some(raw) = self.attrs.get("id") {
            (!raw.is_empty()).then_some(raw.as_str())
        } else {
            self.id.as_deref().filter(|s| !s.is_empty())
        }
    }

    /// 读取属性（键按 ASCII 小写查找，显式 `attrs` 优先）。
    ///
    /// 若 `attrs` 表未显式给出 `"id"` 或 `"class"`，则按 HTML 属性语义回退投影
    /// `self.id` 与 `self.classes`（单类零拷贝借用，多类按单空格拼接）。
    pub fn attr(&self, name: &str) -> Option<Cow<'_, str>> {
        if let Some(v) = self.attrs.get(name) {
            return Some(Cow::Borrowed(v.as_str()));
        }
        let lower: Cow<'_, str> = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(name.to_ascii_lowercase())
        } else {
            Cow::Borrowed(name)
        };
        if let Cow::Owned(ref lc) = lower
            && let Some(v) = self.attrs.get(lc)
        {
            return Some(Cow::Borrowed(v.as_str()));
        }
        if lower == "id" {
            return self.id.as_deref().map(Cow::Borrowed);
        }
        if lower == "class" && !self.classes.is_empty() {
            return if self.classes.len() == 1 {
                Some(Cow::Borrowed(self.classes[0].as_str()))
            } else {
                Some(Cow::Owned(self.classes.join(" ")))
            };
        }
        None
    }

    /// 零分配读取已归一化小写的非 `id`/`class` 原始属性（供内部伪类与方向/语言索引使用）。
    pub(crate) fn raw_attr(&self, lower_name: &str) -> Option<&str> {
        self.attrs.get(lower_name).map(String::as_str)
    }

    /// 判断节点是否存在任一显式属性或可投影为 HTML 属性的 `id` / `classes`。
    pub(crate) fn has_effective_attrs(&self) -> bool {
        !self.attrs.is_empty() || self.id.is_some() || !self.classes.is_empty()
    }

    /// 构建包含 `id` / `class` 投影的属性快照，供祖先容器样式查询快照使用（显式 `attrs` 优先）。
    pub(crate) fn snapshot_attrs(&self) -> BTreeMap<String, String> {
        let mut map = self.attrs.clone();
        if let Some(ref id) = self.id {
            map.entry("id".to_owned()).or_insert_with(|| id.clone());
        }
        if !self.classes.is_empty() {
            map.entry("class".to_owned())
                .or_insert_with(|| self.classes.join(" "));
        }
        map
    }
}

/// [`ElementTree`] 中的节点标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(usize);

impl NodeId {
    /// 节点在 arena 中的下标。
    pub const fn index(self) -> usize {
        self.0
    }

    pub(crate) const fn from_index(idx: usize) -> Self {
        Self(idx)
    }
}

/// 逻辑兄弟序号覆盖（供窗口化 `For` 为已挂载行提供逻辑索引与总数）。
///
/// 挂接于 [`ElementTree::set_logical_sibling_position`] 后，`:first-child`、`:last-child`、
/// `:only-child`、`:nth-child()` 与 `:nth-last-child()` 读取逻辑序号；`:*-of-type` 严格
/// 读取 `of_type_from_start` / `of_type_from_end`，在跨未挂载或跳过行断档侧保持 `None`
/// 而不外推标签也不泄漏物理挂载窗口下标。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LogicalSiblingPosition {
    /// 1-based 逻辑子元素位置。
    pub index_1based: usize,
    /// 逻辑兄弟总数（含未挂载行，不含合成定位 spacer）。
    pub total: usize,
    /// 仅当本节点之前不存在任何未挂载或跳过行断档时为 `Some(1-based 同标签顺位)`；否则 `None`。
    pub of_type_from_start: Option<usize>,
    /// 仅当本节点之后不存在任何未挂载或跳过行断档时为 `Some(1-based 同标签倒序位)`；否则 `None`。
    pub of_type_from_end: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeNode {
    pub(crate) facts: NodeFacts,
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
    pub(crate) child_index: usize,
    pub(crate) prev_sibling: Option<NodeId>,
    pub(crate) next_sibling: Option<NodeId>,
    pub(crate) logical_position: Option<LogicalSiblingPosition>,
    pub(crate) sibling_segment: u32,
    pub(crate) synthetic_spacer: bool,
    pub(crate) alive: bool,
}

static NEXT_TREE_INSTANCE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn next_tree_instance_id() -> u64 {
    NEXT_TREE_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// 轻量 arena 元素树，支持全部 CSS 结构组合符、`:nth-*`、`:has()` 与最近容器查询。
pub struct ElementTree {
    pub(crate) nodes: Vec<TreeNode>,
    pub(super) free_slots: Vec<usize>,
    pub(super) index: OnceLock<TreeIndex>,
    pub(super) relation_facts: Option<TreeRelationFacts>,
    pub(super) instance_id: u64,
    pub(super) detached_subtree: bool,
}

impl Default for ElementTree {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            free_slots: Vec::new(),
            index: OnceLock::new(),
            relation_facts: None,
            instance_id: next_tree_instance_id(),
            detached_subtree: false,
        }
    }
}

impl Clone for ElementTree {
    fn clone(&self) -> Self {
        Self {
            nodes: self.nodes.clone(),
            free_slots: self.free_slots.clone(),
            index: OnceLock::new(),
            relation_facts: None,
            instance_id: next_tree_instance_id(),
            detached_subtree: self.detached_subtree,
        }
    }
}

impl fmt::Debug for ElementTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ElementTree")
            .field("nodes", &self.nodes)
            .field("detached_subtree", &self.detached_subtree)
            .finish()
    }
}

impl PartialEq for ElementTree {
    fn eq(&self, other: &Self) -> bool {
        self.nodes == other.nodes && self.detached_subtree == other.detached_subtree
    }
}

impl Eq for ElementTree {}

/// [`ElementTree`] 构建错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ElementTreeError {
    /// 指定的父节点 [`NodeId`] 不属于当前元素树（越界）。
    ParentOutOfBounds {
        /// 越界的父节点句柄。
        parent: NodeId,
        /// 当前元素树的节点总数。
        len: usize,
    },
}

impl std::fmt::Display for ElementTreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ParentOutOfBounds { parent, len } => {
                write!(
                    f,
                    "parent {parent:?} out of bounds for ElementTree of len {len}"
                )
            }
        }
    }
}

impl std::error::Error for ElementTreeError {}

impl ElementTree {
    /// 创建空元素树。
    pub fn new() -> Self {
        Self::default()
    }

    /// 本元素树是否为脱离原父节点的独立子树。
    #[must_use]
    pub const fn is_detached_subtree(&self) -> bool {
        self.detached_subtree
    }

    /// 按 [`NodeId`] 读取节点事实。
    pub fn node(&self, id: NodeId) -> Option<&NodeFacts> {
        self.nodes.get(id.0).filter(|n| n.alive).map(|n| &n.facts)
    }

    /// 按 [`NodeId`] 可变修改节点事实（例如附加强制伪类或更新容器尺寸）。
    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut NodeFacts> {
        let _ = self.index.take();
        self.relation_facts = None;
        self.instance_id = next_tree_instance_id();
        self.nodes
            .get_mut(id.0)
            .filter(|n| n.alive)
            .map(|n| &mut n.facts)
    }

    /// 判断指定节点是否为窗口化 `For` 合成占位 spacer。
    pub fn is_synthetic_spacer(&self, id: NodeId) -> bool {
        self.nodes
            .get(id.0)
            .is_some_and(|n| n.alive && n.synthetic_spacer)
    }

    pub(crate) fn relation_facts(&self) -> Option<&TreeRelationFacts> {
        self.relation_facts.as_ref()
    }

    /// 返回当前不可变树快照的单调唯一实例标识（每次新建、克隆或可变修改均递增，彻底避免地址 ABA 碰撞）。
    pub(crate) const fn instance_id(&self) -> u64 {
        self.instance_id
    }

    /// 读取节点的父节点。
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes
            .get(id.0)
            .filter(|n| n.alive)
            .and_then(|n| n.parent)
    }

    /// 读取节点的直接子节点列表。
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.nodes
            .get(id.0)
            .filter(|n| n.alive)
            .map_or(&[], |n| n.children.as_slice())
    }

    /// 树内槽位总数（含已回收空槽，与 `NodeId::index()` 上界一致）。
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// 已回收的空槽数量。
    pub fn dead_slot_count(&self) -> usize {
        self.free_slots.len()
    }

    /// 树是否为空。
    pub fn is_empty(&self) -> bool {
        self.nodes.len() == self.free_slots.len()
    }

    pub(crate) fn tree_node(&self, id: NodeId) -> Option<&TreeNode> {
        self.nodes.get(id.0).filter(|n| n.alive)
    }

    pub(crate) fn tree_index(&self) -> &TreeIndex {
        self.index.get_or_init(|| TreeIndex::build(&self.nodes))
    }
}

/// resolve 阶段读取的关系与状态事实。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub(crate) inner: FactsInner,
    pub(crate) pseudo_element: Option<CascadePseudoElement>,
    /// 为 `true` 时忽略主体节点 `NodeFacts` 中上一轮派生回写的 `container_type`/`container_names`
    /// （由本次 `Resolve` 单源产出，保留实测 `container_size` 与祖先树事实，避免保留刷新预清空树引发反复重建 `TreeIndex`）。
    pub(crate) ignore_subject_container_facts: bool,
}

pub(crate) enum FactsInner {
    Standalone {
        node: NodeFacts,
        class_index: OnceLock<Option<super::facts_index::ClassIndex>>,
    },
    InTree {
        tree: Arc<ElementTree>,
        node: NodeId,
    },
}

impl Clone for FactsInner {
    fn clone(&self) -> Self {
        match self {
            Self::Standalone { node, .. } => Self::Standalone {
                node: node.clone(),
                class_index: OnceLock::new(),
            },
            Self::InTree { tree, node } => Self::InTree {
                tree: Arc::clone(tree),
                node: *node,
            },
        }
    }
}

impl fmt::Debug for FactsInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standalone { node, .. } => f.debug_tuple("Standalone").field(node).finish(),
            Self::InTree { tree, node } => f
                .debug_struct("InTree")
                .field("tree", tree)
                .field("node", node)
                .finish(),
        }
    }
}

impl PartialEq for FactsInner {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Standalone { node: a, .. }, Self::Standalone { node: b, .. }) => a == b,
            (Self::InTree { tree: ta, node: na }, Self::InTree { tree: tb, node: nb }) => {
                ta == tb && na == nb
            }
            _ => false,
        }
    }
}

impl Eq for FactsInner {}

pub(crate) fn standalone_has_class(
    node: &NodeFacts,
    class_index: &OnceLock<Option<super::facts_index::ClassIndex>>,
    target: &str,
) -> bool {
    let idx = class_index
        .get_or_init(|| super::facts_index::build_class_index_for_node(node))
        .as_ref();
    super::facts_index::has_class_for_node(node, idx, target)
}

impl Default for Facts {
    fn default() -> Self {
        Self::standalone(NodeFacts::new("view"))
    }
}

impl Facts {
    /// 构造孤立单节点事实（无父子/兄弟关系）。
    pub fn standalone(node: NodeFacts) -> Self {
        Self {
            inner: FactsInner::Standalone {
                node,
                class_index: OnceLock::new(),
            },
            pseudo_element: None,
            ignore_subject_container_facts: false,
        }
    }

    /// 构造带完整树关系的节点事实。
    pub fn in_tree(tree: Arc<ElementTree>, node: NodeId) -> Self {
        Self {
            inner: FactsInner::InTree { tree, node },
            pseudo_element: None,
            ignore_subject_container_facts: false,
        }
    }

    /// 指定本次 resolve 针对的伪元素目标（`::before` / `::after` / `::placeholder` / `::selection`）。
    #[must_use]
    pub const fn with_pseudo_element(mut self, pseudo: Option<CascadePseudoElement>) -> Self {
        self.pseudo_element = pseudo;
        self
    }

    /// 指示 resolve 忽略主体节点 `NodeFacts` 中上一轮派生回写的 `container_type` / `container_names`，
    /// 仅以本次级联结果为准（保留实测 `container_size` 与祖先容器事实）。
    #[must_use]
    pub const fn with_ignore_subject_container_facts(mut self, ignore: bool) -> Self {
        self.ignore_subject_container_facts = ignore;
        self
    }

    /// 当前目标伪元素。
    pub const fn pseudo_element(&self) -> Option<CascadePseudoElement> {
        self.pseudo_element
    }

    /// 读取当前主体节点的 [`NodeFacts`]。
    pub fn subject(&self) -> Option<&NodeFacts> {
        match &self.inner {
            FactsInner::Standalone { node, .. } => Some(node),
            FactsInner::InTree { tree, node } => tree.node(*node),
        }
    }

    /// 判定当前主体节点是否为文档根元素（`:root`，用于 `rem`/`rlh` 与根自定义属性继承判定）。
    ///
    /// 伪元素（如 `:root::before`）不是文档根元素本身：其自定义属性自 `:root` 继承，
    /// 且 `rem`/`rlh` 仍引用 `:root` 的计算字号/行高而非伪元素自身。
    pub(crate) fn is_root(&self) -> bool {
        if self.pseudo_element.is_some() {
            return false;
        }
        match &self.inner {
            FactsInner::Standalone { node, .. } => node.states.contains(PseudoStateFlags::ROOT),
            FactsInner::InTree { tree, node } => tree.tree_node(*node).is_some_and(|tn| {
                (!tree.is_detached_subtree() && tn.parent.is_none())
                    || tn.facts.states.contains(PseudoStateFlags::ROOT)
            }),
        }
    }
}

/// CSS Color 4 系统色调色板（供 `forced-colors: active` 与系统色关键字求值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SystemColorPalette {
    /// `Canvas`
    pub canvas: ColorRgba,
    /// `CanvasText`
    pub canvas_text: ColorRgba,
    /// `LinkText`
    pub link_text: ColorRgba,
    /// `VisitedText`
    pub visited_text: ColorRgba,
    /// `ActiveText`
    pub active_text: ColorRgba,
    /// `ButtonFace`
    pub button_face: ColorRgba,
    /// `ButtonText`
    pub button_text: ColorRgba,
    /// `ButtonBorder`
    pub button_border: ColorRgba,
    /// `Field`
    pub field: ColorRgba,
    /// `FieldText`
    pub field_text: ColorRgba,
    /// `Highlight`
    pub highlight: ColorRgba,
    /// `HighlightText`
    pub highlight_text: ColorRgba,
    /// `SelectedItem`
    pub selected_item: ColorRgba,
    /// `SelectedItemText`
    pub selected_item_text: ColorRgba,
    /// `Mark`
    pub mark: ColorRgba,
    /// `MarkText`
    pub mark_text: ColorRgba,
    /// `GrayText`
    pub gray_text: ColorRgba,
    /// `AccentColor`
    pub accent_color: ColorRgba,
    /// `AccentColorText`
    pub accent_color_text: ColorRgba,
}

impl Default for SystemColorPalette {
    fn default() -> Self {
        Self::light()
    }
}

impl SystemColorPalette {
    /// 浅色默认系统色板（对齐 Chrome 158 `color-scheme: light` 系统色基线）。
    pub const fn light() -> Self {
        Self {
            canvas: ColorRgba::WHITE,
            canvas_text: ColorRgba::BLACK,
            link_text: ColorRgba::new(0, 102, 204, 255),
            visited_text: ColorRgba::new(0, 102, 204, 255),
            active_text: ColorRgba::new(0, 102, 204, 255),
            button_face: ColorRgba::new(240, 240, 240, 255),
            button_text: ColorRgba::BLACK,
            button_border: ColorRgba::BLACK,
            field: ColorRgba::WHITE,
            field_text: ColorRgba::BLACK,
            highlight: ColorRgba::new(0, 120, 212, 255),
            highlight_text: ColorRgba::WHITE,
            selected_item: ColorRgba::new(25, 103, 210, 255),
            selected_item_text: ColorRgba::WHITE,
            mark: ColorRgba::new(255, 255, 0, 255),
            mark_text: ColorRgba::BLACK,
            gray_text: ColorRgba::new(109, 109, 109, 255),
            accent_color: ColorRgba::new(0, 117, 255, 255),
            accent_color_text: ColorRgba::WHITE,
        }
    }

    /// 深色默认系统色板（对齐 Chrome 158 `color-scheme: dark` 系统色基线）。
    pub const fn dark() -> Self {
        Self {
            canvas: ColorRgba::new(18, 18, 18, 255),
            canvas_text: ColorRgba::WHITE,
            link_text: ColorRgba::new(158, 158, 255, 255),
            visited_text: ColorRgba::new(208, 173, 240, 255),
            active_text: ColorRgba::new(255, 0, 0, 255),
            button_face: ColorRgba::new(107, 107, 107, 255),
            button_text: ColorRgba::WHITE,
            button_border: ColorRgba::WHITE,
            field: ColorRgba::new(59, 59, 59, 255),
            field_text: ColorRgba::WHITE,
            highlight: ColorRgba::new(25, 103, 210, 255),
            highlight_text: ColorRgba::WHITE,
            selected_item: ColorRgba::new(153, 200, 255, 255),
            selected_item_text: ColorRgba::new(59, 59, 59, 255),
            mark: ColorRgba::new(255, 255, 0, 255),
            mark_text: ColorRgba::BLACK,
            gray_text: ColorRgba::new(128, 128, 128, 255),
            accent_color: ColorRgba::new(0, 117, 255, 255),
            accent_color_text: ColorRgba::WHITE,
        }
    }

    /// 按系统色枚举查表返回 RGBA8。
    pub const fn get(self, color: CascadeSystemColor) -> ColorRgba {
        match color {
            CascadeSystemColor::Canvas => self.canvas,
            CascadeSystemColor::CanvasText => self.canvas_text,
            CascadeSystemColor::LinkText => self.link_text,
            CascadeSystemColor::VisitedText => self.visited_text,
            CascadeSystemColor::ActiveText => self.active_text,
            CascadeSystemColor::ButtonFace => self.button_face,
            CascadeSystemColor::ButtonText => self.button_text,
            CascadeSystemColor::ButtonBorder => self.button_border,
            CascadeSystemColor::Field => self.field,
            CascadeSystemColor::FieldText => self.field_text,
            CascadeSystemColor::Highlight => self.highlight,
            CascadeSystemColor::HighlightText => self.highlight_text,
            CascadeSystemColor::SelectedItem => self.selected_item,
            CascadeSystemColor::SelectedItemText => self.selected_item_text,
            CascadeSystemColor::Mark => self.mark,
            CascadeSystemColor::MarkText => self.mark_text,
            CascadeSystemColor::GrayText => self.gray_text,
            CascadeSystemColor::AccentColor => self.accent_color,
            CascadeSystemColor::AccentColorText => self.accent_color_text,
        }
    }

    /// 返回与前景色系统色配对的背景系统色（按 CSS Color Adjust Level 1 强制配色规则）。
    pub const fn paired_background(self, fg: CascadeSystemColor) -> ColorRgba {
        match fg {
            CascadeSystemColor::ButtonText => self.button_face,
            CascadeSystemColor::HighlightText => self.highlight,
            CascadeSystemColor::SelectedItemText => self.selected_item,
            CascadeSystemColor::FieldText => self.field,
            CascadeSystemColor::MarkText => self.mark,
            CascadeSystemColor::AccentColorText => self.accent_color,
            _ => self.canvas,
        }
    }
}

/// 根主题自定义属性表（有序 `BTreeMap`，确定性遍历）。
static NEXT_THEME_CACHE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
struct CompiledThemeCache {
    theme_id: u64,
    is_pure_literal: bool,
    derived_dep_mask: ThemeVarMask,
    root_custom_props: Option<Arc<super::computed::CustomProps>>,
    #[cfg(feature = "runtime-css")]
    parsed_values: HashMap<CustomPropId, OnceLock<Option<CssValue>>>,
}

/// 语义等价于位于作者级联最低层的 `@layer theme { :root, :host { --a: …; } }`：
/// - 在文档根节点（`:root`）上作为最低优先级主题声明生效，作者声明（含 `unset`/`inherit`/`revert`）覆盖之，`revert-layer` 可回退至主题层；
/// - 在经 [`super::Inherited::from_parent`] 传入的真实后代节点上不重复注入，完全沿父级计算结果继承；
/// - 在以 [`super::Inherited::root`] 独立解析的非根节点上代表自虚拟 `:root` 继承的可继承主题输出（`inherits: false` 仅作用于 `:root` 及同层别名，不穿透至后代）。
#[derive(Debug, Default)]
pub struct ThemeVars {
    vars: BTreeMap<CustomPropId, String>,
    /// 内建 `Theme` 投影写入的类型化条目与预归约值（避免运行期对 `"rgb(...)"`/`"calc(...)"` 重复词法化与复解析）。
    typed_entries: HashMap<CustomPropId, TypedThemeEntry>,
    revert_fallbacks: BTreeMap<CustomPropId, Vec<String>>,
    /// 不完整自定义主题缺失的必选语义令牌名（`--color-*`）；完整主题为空，热路径零开销。
    missing_required: BTreeSet<String>,
    /// 懒计算的纯主题快表缓存（预验证纯字面量、共享 `:root` `Arc<CustomProps>` 与按需 `CssValue` 解析槽）。
    compiled: OnceLock<CompiledThemeCache>,
}

impl Clone for ThemeVars {
    fn clone(&self) -> Self {
        Self {
            vars: self.vars.clone(),
            typed_entries: self.typed_entries.clone(),
            revert_fallbacks: self.revert_fallbacks.clone(),
            missing_required: self.missing_required.clone(),
            compiled: OnceLock::new(),
        }
    }
}

impl PartialEq for ThemeVars {
    fn eq(&self, other: &Self) -> bool {
        self.vars == other.vars
            && self.revert_fallbacks == other.revert_fallbacks
            && self.missing_required == other.missing_required
    }
}

impl Eq for ThemeVars {}

#[cfg(feature = "runtime-css")]
struct ThemeDeclCand {
    important: bool,
    cascade_rank: u32,
    logical_layer: u32,
    rule_idx: usize,
    decl_idx: usize,
    raw_value: String,
}

#[cfg(feature = "runtime-css")]
fn unwind_theme_winner(
    active: &mut Vec<ThemeDeclCand>,
    max_ll: &mut Option<u32>,
) -> Option<ThemeDeclCand> {
    while let Some(win) = active.pop() {
        if max_ll.is_some_and(|lim| win.logical_layer >= lim) {
            continue;
        }
        match parse_single_wide_keyword(&win.raw_value) {
            Some(CssWideKeyword::RevertLayer) => {
                *max_ll = Some(win.logical_layer);
            }
            Some(
                CssWideKeyword::Revert
                | CssWideKeyword::Initial
                | CssWideKeyword::Unset
                | CssWideKeyword::Inherit,
            ) => {
                active.clear();
                return None;
            }
            None => return Some(win),
        }
    }
    None
}

#[cfg(feature = "runtime-css")]
fn selector_targets_theme_root(selector: &SelectorList) -> bool {
    selector.selectors.iter().any(|complex| {
        complex.tail.is_empty()
            && complex.head.element.is_none()
            && complex.head.pseudo_element.is_none()
            && complex.head.simples.len() == 1
            && matches!(
                complex.head.simples[0],
                SimpleSelector::PseudoClass(PseudoClass::Root | PseudoClass::Host)
            )
    })
}

impl ThemeVars {
    /// 空主题变量表。
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一条主题自定义属性（名称须以 `--` 开头）。
    ///
    /// # Errors
    ///
    /// 名称不合法或属性驻留表满时返回 [`DeclInternError`]。
    pub fn insert(&mut self, name: &str, value: impl Into<String>) -> Result<(), DeclInternError> {
        let PropertyId::Custom(id) = PropertyId::try_from_css_name(name)? else {
            return Err(DeclInternError::UnknownProperty(name.to_owned()));
        };
        #[cfg(feature = "runtime-css")]
        let val = zenui_css_value_parse::parser::recover_declaration_value_eof(&value.into());
        #[cfg(not(feature = "runtime-css"))]
        let val = value.into();
        self.vars.insert(id, val);
        self.typed_entries.remove(&id);
        if let Some(slot) = theme_var_slot_from_name(name) {
            for entry in self.typed_entries.values_mut() {
                if entry.deps.contains(slot) {
                    entry.reduced = None;
                }
            }
        }
        self.revert_fallbacks.remove(&id);
        self.missing_required.remove(name);
        let _ = self.compiled.take();
        Ok(())
    }

    /// 供内建 [`crate::theme::Theme`] 投影直接写入已校验且类型化的主题变量（零 EOF 词法恢复与零运行期复解析）。
    pub(crate) fn insert_typed(
        &mut self,
        name: &str,
        raw: impl Into<String>,
        entry: TypedThemeEntry,
    ) -> Result<(), DeclInternError> {
        let PropertyId::Custom(id) = PropertyId::try_from_css_name(name)? else {
            return Err(DeclInternError::UnknownProperty(name.to_owned()));
        };
        self.vars.insert(id, raw.into());
        if let Some(slot) = theme_var_slot_from_name(name) {
            for (&other_id, other_entry) in &mut self.typed_entries {
                if other_id != id && other_entry.deps.contains(slot) {
                    other_entry.reduced = None;
                }
            }
        }
        self.typed_entries.insert(id, entry);
        self.revert_fallbacks.remove(&id);
        self.missing_required.remove(name);
        let _ = self.compiled.take();
        Ok(())
    }

    #[allow(dead_code)]
    pub(crate) fn typed_entry(&self, id: CustomPropId) -> Option<&TypedThemeEntry> {
        self.typed_entries.get(&id)
    }

    /// 标记一条由不完整主题显式缺失的语义自定义属性名（若表内已存在有效值则忽略）。
    pub(crate) fn mark_missing(&mut self, name: &str) {
        if CustomPropId::lookup_existing(name).is_some_and(|id| self.vars.contains_key(&id)) {
            return;
        }
        self.missing_required.insert(name.to_owned());
        let _ = self.compiled.take();
    }

    pub(crate) fn has_missing_required(&self) -> bool {
        !self.missing_required.is_empty()
    }

    pub(crate) fn is_missing_required(&self, name: &str) -> bool {
        self.missing_required.contains(name)
    }

    /// 解析无条件 `@layer theme { :root, :host { --a: ...; } }` 规则中的全部自定义属性；
    /// 带有 `@media`/`@supports`/`@container` 条件或非 `:root`/`:host` 选择器的规则不混入静态主题表。
    ///
    /// 按 CSS Cascade 5 在子层间正确展开 `revert-layer`（含 `!important` 反转级联与非反转逻辑层回退），
    /// 对 `revert`/`initial`/`unset`/`inherit` 显式清除下层胜出值，并为含 `var()` 的胜出项保留
    /// 下层 `revert-layer` 回退链以支持间接 `var(--missing, revert-layer)`。
    ///
    /// 注意：`ThemeVars` 是扁平化的最低层默认令牌表，其中的 `!important` 仅在主题 CSS 内部决定
    /// 令牌胜出顺序，不会反向压过 `StyleLayers` 中任意作者层声明；若需跨样式表的 `!important`
    /// 级联对抗，请改用 `StyleLayers::base` 传入 [`super::CompiledSheet`]。
    ///
    /// # Errors
    ///
    /// CSS 语法错误或驻留表容量耗尽时返回可读错误消息。
    #[cfg(feature = "runtime-css")]
    pub fn parse_theme_css(css: &str) -> Result<Self, String> {
        let parsed =
            parse_stylesheet(css, SelectorProfile::FullCascade).map_err(|e| e.to_string())?;
        let unconditional_layers: Vec<String> = parsed
            .layer_decls
            .iter()
            .filter(|d| d.conditions.is_empty())
            .map(|d| d.name.clone())
            .collect();
        let layer_table = LayerRankTable::from_layer_order(&unconditional_layers);
        let mut by_prop: BTreeMap<String, Vec<ThemeDeclCand>> = BTreeMap::new();
        for (rule_idx, rule) in parsed.rules.into_iter().enumerate() {
            if let ParsedRule::Style {
                selector,
                declarations,
                conditions,
                layer,
            } = rule
                && conditions.is_empty()
                && selector_targets_theme_root(&selector)
            {
                for (decl_idx, decl) in declarations.into_iter().enumerate() {
                    if PropertyId::is_valid_custom_name(&decl.property)
                        && zenui_css_value_parse::value::validate_declaration_value_str(
                            &decl.raw_value,
                            false,
                            true,
                        )
                        .is_ok()
                    {
                        let imp = if decl.important {
                            Importance::Important
                        } else {
                            Importance::Normal
                        };
                        let cascade_rank = layer_table.rank_for(layer.as_deref(), imp);
                        let logical_layer =
                            layer_table.rank_for(layer.as_deref(), Importance::Normal);
                        by_prop
                            .entry(decl.property)
                            .or_default()
                            .push(ThemeDeclCand {
                                important: decl.important,
                                cascade_rank,
                                logical_layer,
                                rule_idx,
                                decl_idx,
                                raw_value: decl.raw_value,
                            });
                    }
                }
            }
        }
        let mut staged: Vec<(String, String, Vec<String>)> = Vec::with_capacity(by_prop.len());
        for (property, mut cands) in by_prop {
            cands.sort_by_key(|c| (c.important, c.cascade_rank, c.rule_idx, c.decl_idx));
            let mut max_ll: Option<u32> = None;
            let Some(mut cur) = unwind_theme_winner(&mut cands, &mut max_ll) else {
                continue;
            };
            if !PropertyId::is_valid_custom_name(&property) {
                continue;
            }
            let top_raw = cur.raw_value.clone();
            let mut chain = Vec::new();
            if has_real_var_or_attr_token(&cur.raw_value) {
                while has_real_var_or_attr_token(&cur.raw_value) {
                    max_ll = Some(cur.logical_layer);
                    let Some(next_win) = unwind_theme_winner(&mut cands, &mut max_ll) else {
                        break;
                    };
                    chain.push(next_win.raw_value.clone());
                    cur = next_win;
                }
            }
            staged.push((property, top_raw, chain));
        }
        let names: Vec<&str> = staged.iter().map(|(prop, _, _)| prop.as_str()).collect();
        let ids = CustomPropId::try_intern_batch(&names).map_err(|e| e.to_string())?;
        let mut out = Self::new();
        for (id, (_, top_raw, chain)) in ids.into_iter().zip(staged) {
            out.vars.insert(id, top_raw);
            if !chain.is_empty() {
                out.revert_fallbacks.insert(id, chain);
            }
        }
        Ok(out)
    }

    /// 按自定义属性句柄读取原始主题值。
    pub fn get(&self, id: CustomPropId) -> Option<&str> {
        self.vars.get(&id).map(String::as_str)
    }

    /// 读取纯主题快表中的预归约值（对派生变量返回如 `"10px"` / `"calc(10px * 0.6)"`），未命中类型化表或缓存失效时回退原文。
    #[cfg(feature = "runtime-css")]
    #[inline]
    pub(crate) fn reduced_get(&self, id: CustomPropId) -> Option<&str> {
        if let Some(entry) = self.typed_entries.get(&id)
            && let Some((reduced_raw, _)) = entry.reduced_pair()
        {
            return Some(reduced_raw);
        }
        self.vars.get(&id).map(String::as_str)
    }

    /// 迭代全部类型化主题条目（供纯静态模式在 `:root` 覆写依赖变量时动态重算派生变量）。
    #[cfg(any(not(feature = "runtime-css"), test))]
    pub(crate) fn iter_typed_entries(
        &self,
    ) -> impl Iterator<Item = (CustomPropId, &super::theme_palette::TypedThemeEntry)> {
        self.typed_entries.iter().map(|(&id, entry)| (id, entry))
    }

    fn compiled_cache(&self) -> &CompiledThemeCache {
        self.compiled.get_or_init(|| {
            let mut is_pure = self.revert_fallbacks.is_empty() && self.missing_required.is_empty();
            let mut total_bytes = 0usize;
            let mut derived_dep_mask = ThemeVarMask::EMPTY;
            if is_pure {
                for (&id, raw) in &self.vars {
                    if let Some(typed) = self.typed_entries.get(&id) {
                        derived_dep_mask = derived_dep_mask.union(typed.deps);
                        let Some((reduced_raw, _)) = typed.reduced_pair() else {
                            is_pure = false;
                            break;
                        };
                        total_bytes = total_bytes.saturating_add(reduced_raw.len());
                        if total_bytes > super::resolve::MAX_ELEMENT_CUSTOM_PROP_BYTES
                            || reduced_raw.len() > super::resolve::MAX_VAR_EXPANDED_BYTES
                            || reduced_raw.contains('\0')
                        {
                            is_pure = false;
                            break;
                        }
                    } else {
                        total_bytes = total_bytes.saturating_add(raw.len());
                        #[cfg(feature = "runtime-css")]
                        let invalid_raw = has_real_var_or_attr_token(raw)
                            || parse_single_wide_keyword(raw).is_some()
                            || zenui_css_value_parse::value::validate_declaration_value_str(
                                raw, false, true,
                            )
                            .is_err();
                        #[cfg(not(feature = "runtime-css"))]
                        let invalid_raw = {
                            let lower = raw.trim_ascii().to_ascii_lowercase();
                            lower.contains("var(")
                                || lower.contains("attr(")
                                || matches!(
                                    lower.as_str(),
                                    "initial" | "inherit" | "unset" | "revert" | "revert-layer"
                                )
                                || !super::static_value_parse::is_safe_static_value_syntax(raw)
                        };
                        if total_bytes > super::resolve::MAX_ELEMENT_CUSTOM_PROP_BYTES
                            || raw.len() > super::resolve::MAX_VAR_EXPANDED_BYTES
                            || raw.contains('\0')
                            || invalid_raw
                        {
                            is_pure = false;
                            break;
                        }
                    }
                }
            }
            let mut theme_id = 0u64;
            let mut root_custom_props = None;
            #[cfg(feature = "runtime-css")]
            let mut parsed_values = HashMap::new();
            if is_pure {
                let mut map = BTreeMap::new();
                #[cfg(feature = "runtime-css")]
                {
                    parsed_values.reserve(self.vars.len());
                }
                for (&id, raw) in &self.vars {
                    if let Some(typed) = self.typed_entries.get(&id)
                        && let Some((reduced_raw, reduced_val)) = typed.reduced_pair()
                    {
                        map.insert(
                            id,
                            super::computed::CustomPropValue::Valid(reduced_raw.to_owned()),
                        );
                        #[cfg(feature = "runtime-css")]
                        {
                            let slot = OnceLock::new();
                            let _ = slot.set(Some(reduced_val.clone()));
                            parsed_values.insert(id, slot);
                        }
                        #[cfg(not(feature = "runtime-css"))]
                        let _ = reduced_val;
                    } else {
                        map.insert(id, super::computed::CustomPropValue::Valid(raw.clone()));
                        #[cfg(feature = "runtime-css")]
                        parsed_values.insert(id, OnceLock::new());
                    }
                }
                root_custom_props = (!map.is_empty())
                    .then(|| Arc::new(super::computed::CustomProps { values: map }));
                theme_id = NEXT_THEME_CACHE_ID.fetch_add(1, Ordering::Relaxed);
            }
            CompiledThemeCache {
                theme_id,
                is_pure_literal: is_pure,
                derived_dep_mask,
                root_custom_props,
                #[cfg(feature = "runtime-css")]
                parsed_values,
            }
        })
    }

    /// 主题表内全部条目是否均为已校验（或预归约）、无剩余 `var()`/`attr()` 且在元素字节预算内的快路径主题。
    #[inline]
    pub(crate) fn is_pure_literal(&self) -> bool {
        self.compiled_cache().is_pure_literal
    }

    /// 返回纯主题快表缓存的唯一单调实例标识（非纯快表返回 `None`）。
    #[inline]
    pub(crate) fn theme_cache_id(&self) -> Option<u64> {
        let cache = self.compiled_cache();
        (cache.is_pure_literal && cache.theme_id != 0).then_some(cache.theme_id)
    }

    /// 返回预归约派生变量（如 `--radius-*`、`--ring-width-focus`）所依赖的上游主题变量槽位掩码。
    #[inline]
    pub(crate) fn derived_dep_mask(&self) -> ThemeVarMask {
        self.compiled_cache().derived_dep_mask
    }

    /// 当主题表为纯字面量/预归约快表时，返回预构建的 `:root` 共享 `Arc<CustomProps>`（空表返回 `None`）。
    #[inline]
    pub(crate) fn root_custom_props(&self) -> Option<&Arc<super::computed::CustomProps>> {
        self.compiled_cache().root_custom_props.as_ref()
    }

    /// 对纯字面量或预归约主题变量返回其精确归约文本与预解析 `&CssValue`，零词法化、零分配直接借用。
    #[cfg(feature = "runtime-css")]
    #[inline]
    pub(crate) fn cached_parsed_value(
        &self,
        id: CustomPropId,
    ) -> Option<(&str, Option<&CssValue>)> {
        let cache = self.compiled_cache();
        if !cache.is_pure_literal {
            return None;
        }
        let raw = cache
            .root_custom_props
            .as_ref()
            .and_then(|cp| cp.values.get(&id))
            .and_then(|v| v.as_valid())?;
        let slot = cache.parsed_values.get(&id)?;
        let parsed =
            slot.get_or_init(|| super::resolve_var::reparse_substituted_value("color", raw));
        Some((raw, parsed.as_ref()))
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn revert_layer_fallback(&self, id: CustomPropId, depth: usize) -> Option<&str> {
        self.revert_fallbacks
            .get(&id)
            .and_then(|chain| chain.get(depth))
            .map(String::as_str)
    }

    /// 迭代全部已登记主题变量（按句柄顺序确定性遍历）。
    pub fn iter(&self) -> impl Iterator<Item = (CustomPropId, &str)> {
        self.vars.iter().map(|(&id, v)| (id, v.as_str()))
    }

    /// 变量条数。
    pub fn len(&self) -> usize {
        self.vars.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }
}

/// resolve 阶段读取的全局环境（视口、根字号、文本缩放、方向、媒体偏好、系统色与主题表）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    /// 视口宽度（默认 `1024px`）。
    pub viewport_width: FixedPx,
    /// 视口高度（默认 `768px`）。
    pub viewport_height: FixedPx,
    /// 设备像素比（`dppx`，用于 `@media (resolution)` 与 `-webkit-device-pixel-ratio`，默认 `1.0`）。
    pub device_pixel_ratio: FixedFactor,
    /// 媒体与容器查询使用的初始根字号（不受系统文本缩放影响，默认 `16px`）。
    pub initial_root_font_size: FixedPx,
    /// 内容 `rem` 使用的根字号基准（默认 `16px`，未乘 `text_scale`）。
    pub root_font_size: FixedPx,
    /// 系统文本缩放倍数（默认 `1.0`；仅缩放绝对字号与派生 `em`，不重复缩放已放大的 `rem`/`em`）。
    pub text_scale: FixedFactor,
    /// 文档根书写方向。
    pub direction: CascadeDirection,
    /// 当前媒体类型。
    pub media_type: CascadeMediaType,
    /// 配色方案偏好。
    pub color_scheme: ColorSchemePref,
    /// 减少动效偏好。
    pub reduced_motion: ReducedMotionPref,
    /// 对比度偏好。
    pub contrast: ContrastPref,
    /// 强制配色模式。
    pub forced_colors: ForcedColorsPref,
    /// 主指针精度。
    pub pointer: PointerPref,
    /// 任意指针精度。
    pub any_pointer: PointerPref,
    /// 主悬停能力。
    pub hover: HoverPref,
    /// 任意悬停能力。
    pub any_hover: HoverPref,
    /// 系统色调色板（用于系统色关键字与 `forced-colors: active`）。
    pub system_colors: SystemColorPalette,
    /// 可选宿主主题默认根前景色（如深色、高对比度或自定义主题的 `ColorToken::Foreground`）：
    /// 在元素未声明 CSS `color-scheme` 且未开启 `forced-colors` 时作为根默认 `color` 与 `color: initial`
    /// 基线，不篡改 `system_colors`，从而保持逐元素 `color-scheme: light | dark` 系统色板切换独立。
    pub default_root_color: Option<ColorRgba>,
    /// 根主题自定义属性表。
    pub theme_vars: Arc<ThemeVars>,
    /// `@supports` 求值使用的能力矩阵档位。
    pub capability: CapabilityMatrix,
    /// 是否将未注册、未声明且无回退的 `var(--name)` 视为显式 [`ResolveError::MissingThemeToken`]。
    ///
    /// 默认 `false`（遵循 CSS IACVT 回退到 `unset`）；应用严格主题校验时置 `true`。
    pub strict_theme_tokens: bool,
    /// 可选的已登记字体族白名单（`TextAssets`）；为 `Some` 时未登记的字体族返回
    /// [`ResolveError::UnknownFontFamily`]，不做系统回退。
    pub registered_fonts: Option<Arc<[String]>>,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            viewport_width: FixedPx::from_px_i32(1024),
            viewport_height: FixedPx::from_px_i32(768),
            device_pixel_ratio: FixedFactor::ONE,
            initial_root_font_size: FixedPx::from_px_i32(16),
            root_font_size: FixedPx::from_px_i32(16),
            text_scale: FixedFactor::ONE,
            direction: CascadeDirection::Ltr,
            media_type: CascadeMediaType::Screen,
            color_scheme: ColorSchemePref::Light,
            reduced_motion: ReducedMotionPref::NoPreference,
            contrast: ContrastPref::NoPreference,
            forced_colors: ForcedColorsPref::None,
            pointer: PointerPref::Fine,
            any_pointer: PointerPref::Fine,
            hover: HoverPref::Hover,
            any_hover: HoverPref::Hover,
            system_colors: SystemColorPalette::light(),
            default_root_color: None,
            theme_vars: Arc::new(ThemeVars::new()),
            capability: CapabilityMatrix::CURRENT,
            strict_theme_tokens: false,
            registered_fonts: None,
        }
    }
}

impl Environment {
    /// 构造默认环境（1024×768、16px 根字号、浅色、LTR、精细悬停指针）。
    pub fn new() -> Self {
        Self::default()
    }

    /// 供完整 CSS 级联与参考语料核对使用的默认环境。
    pub fn full_cascade() -> Self {
        Self {
            capability: CapabilityMatrix::FULL_CASCADE,
            ..Self::default()
        }
    }

    /// 经过系统 `text_scale` 调整后的内容根字号（`rem` 在声明值中的实际像素值）。
    pub fn scaled_root_font_size(&self) -> FixedPx {
        FixedPx::from_f64_px(self.root_font_size.to_f64_px() * self.text_scale.to_f64())
    }

    /// 判断未定义自定义属性 `name` 在无回退消费时是否应触发 [`ResolveError::MissingThemeToken`]。
    pub(crate) fn is_strict_missing_var(&self, name: &str) -> bool {
        self.strict_theme_tokens || self.theme_vars.is_missing_required(name)
    }

    /// 返回当前元素无 `color` 声明或 `color: initial` 时的初始文本色：
    /// 未显式声明 `color-scheme` 且未开启 `forced-colors` 时优先采用宿主主题默认前景色。
    pub(crate) fn initial_text_color(
        &self,
        declared_color_scheme: Option<&str>,
        effective_palette: SystemColorPalette,
    ) -> ColorRgba {
        if declared_color_scheme.is_none() && self.forced_colors != ForcedColorsPref::Active {
            self.default_root_color
                .unwrap_or(effective_palette.canvas_text)
        } else {
            effective_palette.canvas_text
        }
    }
}

/// 紧凑可复制的缺失变量严格性判定器：同时支持全局 `strict_theme_tokens` 与不完整主题的单令牌缺失登记。
#[derive(Clone, Copy)]
pub(crate) struct StrictMissing<'a> {
    all: bool,
    theme_vars: Option<&'a ThemeVars>,
}

impl<'a> StrictMissing<'a> {
    #[cfg(feature = "runtime-css")]
    pub(crate) const DISABLED: Self = Self {
        all: false,
        theme_vars: None,
    };

    pub(crate) fn from_env(env: &'a Environment) -> Self {
        Self {
            all: env.strict_theme_tokens,
            theme_vars: env
                .theme_vars
                .has_missing_required()
                .then_some(env.theme_vars.as_ref()),
        }
    }

    #[cfg(feature = "runtime-css")]
    pub(crate) fn when(self, active: bool) -> Self {
        if active { self } else { Self::DISABLED }
    }

    pub(crate) fn is_strict(self, name: &str) -> bool {
        self.all
            || self
                .theme_vars
                .is_some_and(|tv| tv.is_missing_required(name))
    }
}

/// resolve 阶段的显式错误通道（Tier-1 稳定类型，运行期不 panic）。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ResolveError {
    /// 严格主题模式下引用了未注册、未声明且无回退的自定义属性。
    MissingThemeToken {
        /// 缺失的自定义属性名（含 `--`）。
        name: String,
    },
    /// 声明了未在 `registered_fonts`（`TextAssets`）中登记的字体族。
    UnknownFontFamily {
        /// 未登记的字体族名称。
        family: String,
    },
    /// `var()` 嵌套展开或值求值超过安全深度上限。
    EvalDepthExceeded {
        /// 触发超限的属性名。
        property: String,
    },
    /// 字体族或属性驻留表容量耗尽。
    InternCapacity(String),
    /// 未经当前能力矩阵审核的样式表、内联声明或上下文相关 CSS-wide 回落结果超出了 `env.capability` 准入边界。
    Capability(CapabilityError),
    /// 延迟编译的作用域样式表（`Sheet::scope_css`）在解析或能力校验阶段失败。
    SheetCompile(SheetParseError),
}

impl From<CapabilityError> for ResolveError {
    fn from(err: CapabilityError) -> Self {
        Self::Capability(err)
    }
}

impl From<SheetParseError> for ResolveError {
    fn from(err: SheetParseError) -> Self {
        Self::SheetCompile(err)
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingThemeToken { name } => {
                write!(f, "missing theme token `{name}` during style resolution")
            }
            Self::UnknownFontFamily { family } => {
                write!(
                    f,
                    "unregistered font family `{family}` (no system fallback)"
                )
            }
            Self::EvalDepthExceeded { property } => {
                write!(f, "value evaluation depth limit exceeded on `{property}`")
            }
            Self::InternCapacity(msg) => write!(f, "{msg}"),
            Self::Capability(err) => write!(f, "{err}"),
            Self::SheetCompile(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ResolveError {}
