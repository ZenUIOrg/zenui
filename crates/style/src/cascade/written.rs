//! 级联求值写入属性掩码（[`WrittenProperties`]）与 [`ResolveOutput`]。
//!
//! 紧凑位集按 [`StandardProperty`] 枚举下标记录本次 resolve 实际写入（含从已写祖先继承）
//! 的物理属性集合，供 S01 并存期渲染桥精确区分「作者显式声明 / 祖先继承」与「CSS 初始值」，
//! 并在 S02+ 继续服务显式作者声明判定，零堆分配且严格 `Copy + Eq`。

use std::collections::BTreeMap;
use std::sync::Arc;

use zenui_css::value::{CssColor, CssValue, Unit};

use super::computed::{ComputedStyle, ContainerTypeVal};
use super::property::{PropertyId, StandardProperty};
use super::resolve::PhysicalCandidate;
use super::resolve_format::format_computed_property_default;
use super::sheet::{CascadeKey, CascadeSpecificity};
use super::shorthand::{ExpandedDecl, canonical_physical_prop};
use super::types::{FixedPx, MathF64};
use super::{Importance, Origin};

const BITSET_WORDS: usize = 6;
const _: () = assert!(StandardProperty::ALL.len() <= BITSET_WORDS * 64);

/// 预计算的继承属性位掩码（按 [`StandardProperty::is_inherited`] 在编译期生成）。
const INHERITED_MASK: [u64; BITSET_WORDS] = {
    let mut words = [0u64; BITSET_WORDS];
    let all = StandardProperty::ALL;
    let mut i = 0;
    while i < all.len() {
        let prop = all[i];
        if prop.is_inherited() {
            let idx = prop as usize;
            words[idx / 64] |= 1u64 << (idx % 64);
        }
        i += 1;
    }
    words
};

/// 编译期枚举全部继承标准属性，用于 8 B 紧凑位集 [`CompactInheritedWritten`] 无损互转。
const INHERITED_COUNT: usize = {
    let all = StandardProperty::ALL;
    let mut i = 0;
    let mut count = 0;
    while i < all.len() {
        if all[i].is_inherited() {
            count += 1;
        }
        i += 1;
    }
    count
};
const _: () = assert!(INHERITED_COUNT <= 64);

const INHERITED_PROPS: [StandardProperty; INHERITED_COUNT] = {
    let all = StandardProperty::ALL;
    let mut out = [StandardProperty::Color; INHERITED_COUNT];
    let mut i = 0;
    let mut dst = 0;
    while i < all.len() {
        if all[i].is_inherited() {
            out[dst] = all[i];
            dst += 1;
        }
        i += 1;
    }
    out
};

/// 内联在 [`ComputedStyle`] 上的 8 B 继承属性写入掩码（仅覆盖继承标准属性，零堆分配）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct CompactInheritedWritten(u64);

impl CompactInheritedWritten {
    pub(crate) const fn from_written(written: WrittenProperties) -> Self {
        let masked = written.inherited_only();
        if masked.is_empty() {
            return Self(0);
        }
        let mut bits = 0u64;
        let mut i = 0;
        while i < INHERITED_COUNT {
            if masked.contains(INHERITED_PROPS[i]) {
                bits |= 1u64 << i;
            }
            i += 1;
        }
        Self(bits)
    }

    pub(crate) const fn to_written(self) -> WrittenProperties {
        if self.0 == 0 {
            return WrittenProperties::EMPTY;
        }
        let mut words = [0u64; BITSET_WORDS];
        let mut bits = self.0;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            let idx = INHERITED_PROPS[i] as usize;
            words[idx / 64] |= 1u64 << (idx % 64);
            bits &= bits - 1;
        }
        WrittenProperties(words)
    }
}

/// 一次 resolve 中实际被声明或自已写祖先继承的标准物理属性集合（48 B `Copy` 位集）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WrittenProperties([u64; BITSET_WORDS]);

impl WrittenProperties {
    /// 空集合。
    pub const EMPTY: Self = Self([0; BITSET_WORDS]);

    /// 标记指定标准属性为已写入。
    pub fn insert(&mut self, prop: StandardProperty) {
        let idx = prop as usize;
        self.0[idx / 64] |= 1u64 << (idx % 64);
    }

    /// 清除指定标准属性的写入标记。
    pub fn remove(&mut self, prop: StandardProperty) {
        let idx = prop as usize;
        self.0[idx / 64] &= !(1u64 << (idx % 64));
    }

    /// 查询指定标准属性是否已写入。
    #[must_use]
    pub const fn contains(self, prop: StandardProperty) -> bool {
        let idx = prop as usize;
        (self.0[idx / 64] & (1u64 << (idx % 64))) != 0
    }

    /// 合并两个写入集合。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self([
            self.0[0] | other.0[0],
            self.0[1] | other.0[1],
            self.0[2] | other.0[2],
            self.0[3] | other.0[3],
            self.0[4] | other.0[4],
            self.0[5] | other.0[5],
        ])
    }

    /// 计算差集（保留存在于 `self` 且不在 `other` 中的属性）。
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self([
            self.0[0] & !other.0[0],
            self.0[1] & !other.0[1],
            self.0[2] & !other.0[2],
            self.0[3] & !other.0[3],
            self.0[4] & !other.0[4],
            self.0[5] & !other.0[5],
        ])
    }

    /// 是否不包含任何属性。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        (self.0[0] | self.0[1] | self.0[2] | self.0[3] | self.0[4] | self.0[5]) == 0
    }

    /// 仅保留遵循 CSS 继承语义的已写入属性，用于向下传播给子节点。
    #[must_use]
    pub const fn inherited_only(self) -> Self {
        Self([
            self.0[0] & INHERITED_MASK[0],
            self.0[1] & INHERITED_MASK[1],
            self.0[2] & INHERITED_MASK[2],
            self.0[3] & INHERITED_MASK[3],
            self.0[4] & INHERITED_MASK[4],
            self.0[5] & INHERITED_MASK[5],
        ])
    }
}

/// 携带写入属性位掩码的 resolve 输出。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolveOutput {
    /// 最终定点、`Eq` 计算样式（供本节点自身布局、绘制与 `currentColor`/`em`/`lh` 消费）。
    pub style: ComputedStyle,
    /// 本节点已写入（含从已写祖先继承）的标准属性掩码。
    pub written: WrittenProperties,
    /// 仅由本节点自身声明（不含纯祖先继承）写入的标准属性掩码。
    pub written_explicit: WrittenProperties,
    /// 仅由非内置默认表（作者样式表、内联声明或 `revert`/`revert-layer`）胜出写入的标准属性掩码。
    pub written_non_default: WrittenProperties,
    /// 本节点由 `Utilities`、`Inline` 或任意 `!important` 规则胜出写入的标准属性掩码
    /// （不含 `Base`/`Components` 普通规则与纯祖先继承，供 S01 并存桥按原点优先序裁决旧类声明）。
    pub written_utilities_or_above: WrittenProperties,
    /// 本节点由高优先级 `revert`（`>= Utilities(Normal)`）或回滚 `Utilities` 的 `revert-layer`
    /// （`Utilities(Normal | Important)`、`Components(Important)`、`Base(Important)`）回退旧
    /// `utilities` 声明的标准属性掩码（即使级联最终无胜出候选或由更低原点 `Base` 兜底，也覆盖同属性旧类声明）。
    pub reverted_utilities_or_above: WrittenProperties,
    /// 并存期存在非继承旧类或孤立旧通道 `style:*` 胜出继承属性时，由 `Resolve` 单源产出的
    /// 后代传播样式；常规路径为 `None`（零堆分配），直接复用 `style`。
    descendant_style: Option<Box<ComputedStyle>>,
    /// 本次求值期间通过 `inherit`、继承属性的 `unset`/IACVT 或 `color: currentColor` 直接转发父节点值的属性掩码；
    /// 供前置 `Animate` 阶段区分真实作者覆写与继承转发，确保父级动画色/字号实时向下同步。
    pub inherited_forwarded: WrittenProperties,
    /// 本次求值期间是否存在非继承标准属性通过显式 `inherit`（含 `all: inherit` 或 `var()` 展开为
    /// `inherit`）读取了父节点计算样式；供增量级联引擎精准决定是否绕过 `Inherited` 剪枝向该子节点传播。
    pub read_parent_non_inherited: bool,
}

impl ResolveOutput {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        style: ComputedStyle,
        written: WrittenProperties,
        written_explicit: WrittenProperties,
        written_non_default: WrittenProperties,
        written_utilities_or_above: WrittenProperties,
        reverted_utilities_or_above: WrittenProperties,
        descendant_style: Option<Box<ComputedStyle>>,
        inherited_forwarded: WrittenProperties,
        read_parent_non_inherited: bool,
    ) -> Self {
        Self {
            style,
            written,
            written_explicit,
            written_non_default,
            written_utilities_or_above,
            reverted_utilities_or_above,
            descendant_style,
            inherited_forwarded,
            read_parent_non_inherited,
        }
    }

    /// 供动画叠加阶段将插值后的 [`ComputedStyle`] 经单源桥接层投影回布局与绘制样式。
    #[must_use]
    pub fn for_animation_overlay(style: ComputedStyle, written: WrittenProperties) -> Self {
        Self {
            style,
            written,
            written_explicit: written,
            written_non_default: written,
            written_utilities_or_above: written,
            reverted_utilities_or_above: WrittenProperties::EMPTY,
            descendant_style: None,
            inherited_forwarded: WrittenProperties::EMPTY,
            read_parent_non_inherited: false,
        }
    }

    /// 返回应缓存并向后代节点传播的计算样式（无并存隔离时直接借用 [`Self::style`]）。
    #[must_use]
    pub fn descendant_style(&self) -> &ComputedStyle {
        self.descendant_style.as_deref().unwrap_or(&self.style)
    }

    /// 消费本次求值输出，取出应向后代传播的计算样式（无并存隔离时零拷贝返回 [`Self::style`]）。
    #[must_use]
    pub fn into_descendant_style(self) -> ComputedStyle {
        self.descendant_style.map_or(self.style, |boxed| *boxed)
    }

    /// 消费本次求值输出，返回 `(主计算样式, 后代传播计算样式)` 双 `Arc`；
    /// 无并存隔离时仅分配单份 `Arc` 并零拷贝共享引用，供增量级联缓存复用。
    #[must_use]
    pub fn into_primary_and_descendant(self) -> (Arc<ComputedStyle>, Arc<ComputedStyle>) {
        match self.descendant_style {
            Some(desc) => (Arc::new(self.style), Arc::new(*desc)),
            None => {
                let shared = Arc::new(self.style);
                (Arc::clone(&shared), shared)
            }
        }
    }
}

pub(super) struct Pass2Context<'a> {
    pub(super) primary: &'a ComputedStyle,
    pub(super) suppressed_props: WrittenProperties,
    /// 主求值的无损渲染 `(font_size, line_height_px)`，供 Pass 2 继承属性 `em`/`lh`/`%` 与容器字体度量使用。
    pub(super) elem_metrics: (FixedPx, MathF64),
    pub(super) container_type_explicit: bool,
    pub(super) container_name_explicit: bool,
}

pub(super) struct CoreResolveResult {
    pub(super) trace: ResolveTrace,
    pub(super) written: WrittenProperties,
    pub(super) written_explicit: WrittenProperties,
    pub(super) written_non_default: WrittenProperties,
    pub(super) written_utilities_or_above: WrittenProperties,
    pub(super) reverted_utilities_or_above: WrittenProperties,
    pub(super) descendant_suppressed: WrittenProperties,
    pub(super) inherited_forwarded: WrittenProperties,
    pub(super) container_type_explicit: bool,
    pub(super) container_name_explicit: bool,
    pub(super) read_parent_non_inherited: bool,
}

/// 单个属性的级联决胜与计算值追踪记录（供诊断、冲突解释与语料核对使用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyTrace {
    /// 规范计算值字符串。
    pub value: String,
    /// 级联胜出规则的来源标签（如 Tailwind 类名或 `None`）。
    pub winner: Option<String>,
    /// 所有命中且写入该属性的规则标签集合（按字典序去重）。
    pub matched: Vec<String>,
    /// 胜出声明是否在计算值阶段触发了 IACVT 回退。
    pub invalid_at_computed_value_time: bool,
}

/// 一次完整 resolve 的追踪输出（[`ComputedStyle`] + 命中规则特异性 + 逐属性决胜记录）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolveTrace {
    /// 最终定点、`Eq` 计算样式。
    pub style: ComputedStyle,
    /// 每个已命中规则标签对应的最高实际命中特异性（用于核对语料 `specificity` 字段）。
    pub matched_specificity: BTreeMap<String, CascadeSpecificity>,
    /// 逐标准属性与自定义属性的追踪记录（键为规范 CSS 属性名）。
    pub properties: BTreeMap<String, PropertyTrace>,
}

impl ResolveTrace {
    /// 读取指定 CSS 长手属性（物理长手、方向逻辑属性或 `--*` 自定义属性）的规范计算值字符串。
    ///
    /// 若该属性本次未由任何规则写入，标准物理/逻辑长手返回其从 [`ComputedStyle`] 派生的
    /// 初始或继承计算值；简写属性与未命中的自定义属性返回空串 `""`。
    pub fn computed_value(&self, property: &str) -> String {
        if let Some(entry) = self.properties.get(property) {
            return entry.value.clone();
        }
        match PropertyId::lookup_existing(property) {
            Some(PropertyId::Standard(std_prop)) => {
                if std_prop.is_rejected_in_full_cascade() {
                    return String::new();
                }
                let target = canonical_physical_prop(std_prop, self.style.props.direction);
                if target != std_prop
                    && let Some(entry) = self.properties.get(target.css_name())
                {
                    return entry.value.clone();
                }
                format_computed_property_default(target, &self.style, None)
            }
            Some(PropertyId::Custom(cid)) => {
                if let Some(ref slots) = self.style.slots
                    && let Some(val) = slots.values.get(&cid)
                {
                    return zenui_css::lexer::trim_css_ascii_ws(val.as_valid().unwrap_or(""))
                        .to_owned();
                }
                if let Some(ref custom) = self.style.custom
                    && let Some(val) = custom.values.get(&cid)
                {
                    return zenui_css::lexer::trim_css_ascii_ws(val.as_valid().unwrap_or(""))
                        .to_owned();
                }
                String::new()
            }
            None => String::new(),
        }
    }
}

/// S01 并存期旧 `StyleList` 跨属性依赖胜出值（零堆分配、零值池锁）。
///
/// 在渲染桥调用 [`super::Resolve::run_with_coexistence`] 时传入，使 `currentColor`、
/// `em`/`lh`、`border-style: none` 归零与跨原点 `revert`/`revert-layer` 在求值期直接消费
/// 同元素真实胜出的旧声明，而不把非继承旧类泄漏到后代或破坏旧黄金基线。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LegacyCoexistence {
    /// 旧 `TextColor` 胜出 sRGB RGBA8（参与 `currentColor` 解析）。
    pub color: Option<[u8; 4]>,
    /// 旧 `FontSize` 胜出未缩放逻辑字号（pt/px，由 resolve 按 `text_scale` 缩放一次，参与 `em`/`lh`）。
    pub font_size_unscaled: Option<f32>,
    /// 旧 `LineHeight` 胜出无单位倍数（参与 `lh`）。
    pub line_height: Option<f32>,
    /// 逐边旧边框样式 `[top, right, bottom, left]`（仅实际声明该边或全边样式/宽度的边为 `Some`：`true` 表示实线，`false` 表示 `none`）。
    pub border_styles_solid: [Option<bool>; 4],
    /// 逐边旧边框宽度 `[top, right, bottom, left]`（仅实际声明该边或全边宽度的边为 `Some`）。
    pub border_widths: [Option<f32>; 4],
    /// 旧 `OutlineWidth` 胜出宽度（仅当旧 `OutlineWidth` 胜出且解析成功时为 `Some`，隐含 `outline-style: solid`）。
    pub outline_width: Option<f32>,
    /// 旧 `OutlineWidth` 是否激活并隐含 `outline-style: solid`（当旧宽度因缺失令牌延后但被级联覆盖时保持可见）。
    pub outline_style_solid: bool,
    /// 旧 `Container` 胜出容器类型（位于 `Origin::Utilities` 底部，与 `Components`/`Utilities` `container-type` 单源决胜）。
    pub container_type: Option<ContainerTypeVal>,
    /// 本元素处于旧 `StyleList` 孤立通道（未挂载新引擎规则表或原始 CSS `style="..."`）时置为 `true`，
    /// 使类型化 `InlineDecl::new(...)` 写入的继承属性仅作用于本元素，不经 `descendant_style` 向后代传播。
    pub isolate_typed_inline: bool,
}

impl LegacyCoexistence {
    /// 空并存输入（无需要注入的旧跨属性胜出声明，也不隔离类型化 inline）。
    pub const EMPTY: Self = Self {
        color: None,
        font_size_unscaled: None,
        line_height: None,
        border_styles_solid: [None; 4],
        border_widths: [None; 4],
        outline_width: None,
        outline_style_solid: false,
        container_type: None,
        isolate_typed_inline: false,
    };

    /// 是否未携带任何旧并存跨属性声明或隔离标志。
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.has_projected_values() && !self.isolate_typed_inline
    }

    const fn has_projected_values(&self) -> bool {
        self.color.is_some()
            || self.font_size_unscaled.is_some()
            || self.line_height.is_some()
            || self.border_styles_solid[0].is_some()
            || self.border_styles_solid[1].is_some()
            || self.border_styles_solid[2].is_some()
            || self.border_styles_solid[3].is_some()
            || self.border_widths[0].is_some()
            || self.border_widths[1].is_some()
            || self.border_widths[2].is_some()
            || self.border_widths[3].is_some()
            || self.outline_width.is_some()
            || self.outline_style_solid
            || self.container_type.is_some()
    }
}

pub(crate) struct WrittenTracker {
    pub(crate) written: WrittenProperties,
    pub(crate) explicit: WrittenProperties,
    pub(crate) non_default: WrittenProperties,
    pub(crate) utilities_or_above: WrittenProperties,
    pub(crate) reverted_utilities_or_above: WrittenProperties,
    pub(crate) descendant_suppressed: WrittenProperties,
    pub(crate) copied_from_parent: WrittenProperties,
    pub(crate) read_parent_non_inherited: bool,
}

pub(crate) struct SlotEvalOutcome {
    pub(crate) won: bool,
    pub(crate) non_default: bool,
    pub(crate) util_or_above: bool,
    pub(crate) reverted_legacy: bool,
    pub(crate) suppress_descendant: bool,
    pub(crate) read_parent_non_inherited: bool,
    pub(crate) copied_from_parent: bool,
}

impl SlotEvalOutcome {
    pub(crate) const fn new(
        won: bool,
        non_default: bool,
        util_or_above: bool,
        reverted_legacy: bool,
        suppress_descendant: bool,
        read_parent_non_inherited: bool,
    ) -> Self {
        Self {
            won,
            non_default,
            util_or_above,
            reverted_legacy,
            suppress_descendant,
            read_parent_non_inherited,
            copied_from_parent: false,
        }
    }

    pub(crate) const fn with_copied_from_parent(mut self, copied: bool) -> Self {
        self.copied_from_parent = copied;
        self
    }
}

impl WrittenTracker {
    pub(crate) fn new(written_inherited: WrittenProperties) -> Self {
        Self {
            written: written_inherited,
            explicit: WrittenProperties::EMPTY,
            non_default: WrittenProperties::EMPTY,
            utilities_or_above: WrittenProperties::EMPTY,
            reverted_utilities_or_above: WrittenProperties::EMPTY,
            descendant_suppressed: WrittenProperties::EMPTY,
            copied_from_parent: WrittenProperties::EMPTY,
            read_parent_non_inherited: false,
        }
    }

    pub(crate) fn record(&mut self, prop: StandardProperty, outcome: SlotEvalOutcome) {
        if outcome.won {
            self.written.insert(prop);
            self.explicit.insert(prop);
            if outcome.non_default {
                self.non_default.insert(prop);
            }
            if outcome.util_or_above {
                self.utilities_or_above.insert(prop);
            }
            if outcome.copied_from_parent {
                self.copied_from_parent.insert(prop);
            }
        }
        if outcome.reverted_legacy {
            self.reverted_utilities_or_above.insert(prop);
        }
        if outcome.suppress_descendant && prop.is_inherited() {
            self.descendant_suppressed.insert(prop);
        }
        if outcome.read_parent_non_inherited {
            self.read_parent_non_inherited = true;
        }
    }
}

/// 将旧 `StyleList` 跨属性依赖胜出值直接注入 `physical_slots`（零值池锁，位于 `Origin::Utilities` 底部）。
pub(crate) fn inject_legacy_coexistence(
    legacy: LegacyCoexistence,
    utilities_logical_layer: u32,
    physical_slots: &mut BTreeMap<StandardProperty, Vec<PhysicalCandidate>>,
) {
    if !legacy.has_projected_values() {
        return;
    }
    let key = CascadeKey::new(
        Origin::Utilities,
        Importance::Normal,
        0,
        CascadeSpecificity::ZERO,
        0,
        0,
        0,
    );
    let mut push = |target: StandardProperty, value: CssValue| {
        physical_slots
            .entry(target)
            .or_default()
            .push(PhysicalCandidate {
                key,
                logical_layer: utilities_logical_layer,
                expanded: ExpandedDecl::Direct {
                    target,
                    value,
                    raw_var_text: None,
                },
                label: None,
                from_legacy_utility: true,
                from_isolated_legacy_inline: false,
                from_default_sheet: false,
            });
    };
    if let Some(rgba) = legacy.color {
        push(
            StandardProperty::Color,
            CssValue::Color(CssColor::Hex(rgba)),
        );
    }
    if let Some(fs) = legacy.font_size_unscaled
        && fs.is_finite()
        && fs >= 0.0
    {
        push(
            StandardProperty::FontSize,
            CssValue::Dimension {
                value: f64::from(fs),
                unit: Unit::Px,
            },
        );
    }
    if let Some(lh) = legacy.line_height
        && lh.is_finite()
        && lh >= 0.0
    {
        push(
            StandardProperty::LineHeight,
            CssValue::Number(f64::from(lh)),
        );
    }
    let style_props = [
        StandardProperty::BorderTopStyle,
        StandardProperty::BorderRightStyle,
        StandardProperty::BorderBottomStyle,
        StandardProperty::BorderLeftStyle,
    ];
    for (prop, solid_opt) in style_props.into_iter().zip(legacy.border_styles_solid) {
        if let Some(solid) = solid_opt {
            let ident = if solid { "solid" } else { "none" };
            push(prop, CssValue::Ident(ident.to_owned()));
        }
    }
    let width_props = [
        StandardProperty::BorderTopWidth,
        StandardProperty::BorderRightWidth,
        StandardProperty::BorderBottomWidth,
        StandardProperty::BorderLeftWidth,
    ];
    for (prop, w_opt) in width_props.into_iter().zip(legacy.border_widths) {
        if let Some(w) = w_opt {
            let px = if w.is_finite() { w.max(0.0) } else { 0.0 };
            push(
                prop,
                CssValue::Dimension {
                    value: f64::from(px),
                    unit: Unit::Px,
                },
            );
        }
    }
    if legacy.outline_style_solid || legacy.outline_width.is_some_and(f32::is_finite) {
        push(
            StandardProperty::OutlineStyle,
            CssValue::Ident("solid".to_owned()),
        );
    }
    if let Some(ow) = legacy.outline_width
        && ow.is_finite()
    {
        push(
            StandardProperty::OutlineWidth,
            CssValue::Dimension {
                value: f64::from(ow.max(0.0)),
                unit: Unit::Px,
            },
        );
    }
    if let Some(ctype) = legacy.container_type {
        push(
            StandardProperty::ContainerType,
            CssValue::Ident(ctype.as_css_str().to_owned()),
        );
    }
}
