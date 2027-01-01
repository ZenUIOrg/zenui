//! 级联求值写入属性掩码（[`WrittenProperties`]）与 [`ResolveOutput`]。
//!
//! 紧凑位集按 [`StandardProperty`] 枚举下标记录本次 resolve 实际写入（含从已写祖先继承）
//! 的物理属性集合，供 S01 并存期渲染桥精确区分「作者显式声明 / 祖先继承」与「CSS 初始值」，
//! 并在 S02+ 继续服务显式作者声明判定，零堆分配且严格 `Copy + Eq`。

use std::collections::BTreeMap;

use super::computed::ComputedStyle;
#[cfg(any(test, feature = "cssom-trace"))]
use super::property::PropertyId;
use super::property::StandardProperty;
#[cfg(any(test, feature = "cssom-trace"))]
use super::resolve_format::format_computed_property_default;
use super::sheet::CascadeSpecificity;
#[cfg(any(test, feature = "cssom-trace"))]
use super::shorthand::canonical_physical_prop;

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
    /// 最终定点、`Eq` 计算样式（供本节点自身布局、绘制与后代继承共享）。
    pub style: ComputedStyle,
    /// 本节点已写入（含从已写祖先继承）的标准属性掩码。
    pub written: WrittenProperties,
    /// 仅由本节点自身声明（不含纯祖先继承）写入的标准属性掩码。
    pub written_explicit: WrittenProperties,
    /// 仅由非内置默认表（作者样式表、内联声明或 `revert`/`revert-layer`）胜出写入的标准属性掩码。
    pub written_non_default: WrittenProperties,
    /// 本次求值期间通过 `inherit`、继承属性的 `unset`/IACVT 或 `color: currentColor` 直接转发父节点值的属性掩码；
    /// 供前置 `Animate` 阶段区分真实作者覆写与继承转发，确保父级动画色/字号实时向下同步。
    pub inherited_forwarded: WrittenProperties,
    /// 本次求值期间是否存在非继承标准属性通过显式 `inherit`（含 `all: inherit` 或 `var()` 展开为
    /// `inherit`）读取了父节点计算样式；供增量级联引擎精准决定是否绕过 `Inherited` 剪枝向该子节点传播。
    pub read_parent_non_inherited: bool,
    /// 本次求值期间实际读取的视口/DPR 轴掩码（供增量视口重排零漏判精确标脏）。
    pub viewport_used: super::viewport_deps::ViewportUseFlags,
}

impl ResolveOutput {
    pub(super) fn new(
        style: ComputedStyle,
        written: WrittenProperties,
        written_explicit: WrittenProperties,
        written_non_default: WrittenProperties,
        inherited_forwarded: WrittenProperties,
        read_parent_non_inherited: bool,
        viewport_used: super::viewport_deps::ViewportUseFlags,
    ) -> Self {
        Self {
            style,
            written,
            written_explicit,
            written_non_default,
            inherited_forwarded,
            read_parent_non_inherited,
            viewport_used,
        }
    }

    /// 供动画叠加阶段构造单源覆盖输出。
    #[must_use]
    pub fn for_animation_overlay(style: ComputedStyle, written: WrittenProperties) -> Self {
        Self {
            style,
            written,
            written_explicit: written,
            written_non_default: written,
            inherited_forwarded: WrittenProperties::EMPTY,
            read_parent_non_inherited: false,
            viewport_used: super::viewport_deps::ViewportUseFlags::NONE,
        }
    }
}

pub(super) struct CoreResolveResult {
    pub(super) trace: ResolveTrace,
    pub(super) written: WrittenProperties,
    pub(super) written_explicit: WrittenProperties,
    pub(super) written_non_default: WrittenProperties,
    pub(super) inherited_forwarded: WrittenProperties,
    pub(super) read_parent_non_inherited: bool,
    pub(super) viewport_used: super::viewport_deps::ViewportUseFlags,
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

#[cfg(any(test, feature = "cssom-trace"))]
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
                    let raw = val.as_valid().unwrap_or("");
                    #[cfg(feature = "runtime-css")]
                    return zenui_css_value_parse::lexer::trim_css_ascii_ws(raw).to_owned();
                    #[cfg(not(feature = "runtime-css"))]
                    return raw.trim_ascii().to_owned();
                }
                if let Some(ref custom) = self.style.custom
                    && let Some(val) = custom.values.get(&cid)
                {
                    let raw = val.as_valid().unwrap_or("");
                    #[cfg(feature = "runtime-css")]
                    return zenui_css_value_parse::lexer::trim_css_ascii_ws(raw).to_owned();
                    #[cfg(not(feature = "runtime-css"))]
                    return raw.trim_ascii().to_owned();
                }
                String::new()
            }
            None => String::new(),
        }
    }
}

pub(crate) struct WrittenTracker {
    pub(crate) written: WrittenProperties,
    pub(crate) explicit: WrittenProperties,
    pub(crate) non_default: WrittenProperties,
    pub(crate) copied_from_parent: WrittenProperties,
    pub(crate) read_parent_non_inherited: bool,
}

pub(crate) struct SlotEvalOutcome {
    pub(crate) won: bool,
    pub(crate) non_default: bool,
    pub(crate) read_parent_non_inherited: bool,
    pub(crate) copied_from_parent: bool,
}

impl SlotEvalOutcome {
    pub(crate) const fn new(won: bool, non_default: bool, read_parent_non_inherited: bool) -> Self {
        Self {
            won,
            non_default,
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
            if outcome.copied_from_parent {
                self.copied_from_parent.insert(prop);
            }
        }
        if outcome.read_parent_non_inherited {
            self.read_parent_non_inherited = true;
        }
    }
}
