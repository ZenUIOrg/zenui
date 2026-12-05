//! 类型化词汇登记：intrinsic 标签、语义角色、属性键与事件键。
//!
//! 每个词汇域只有一张 `const` 登记表。canonical 名称、仍被接受的旧名称与枚举值
//! 绑在同一条 [`VocabularyEntry`] 记录上，名称查找、枚举反查与迭代都读这张表；
//! 登记之外没有第二份名称列表。
//!
//! 本模块只提供词汇数据；宏、视图计划、呈现快照、场景与 UIA 都通过类型化
//! 枚举使用这份登记。查找区分大小写；未知名称返回 [`UnknownName`]，不会
//! 回退到默认值。
//!
//! ```
//! use zenui_style::vocabulary::{AttrKey, Intrinsic, Role};
//!
//! assert_eq!(Intrinsic::from_name("text-input"), Ok(Intrinsic::TextInput));
//! assert_eq!(AttrKey::from_name("aria:label"), Ok(AttrKey::Label));
//! assert_eq!(Role::from_name("dialog"), Ok(Role::Dialog));
//! assert!(Role::from_name("marquee").is_err());
//! ```

mod attr;
mod data;
mod event;
mod intrinsic;
mod placement;
mod role;

pub use attr::{ATTR_KEYS, AttrKey, access_key_character, access_key_matches};
pub use data::{DATA_KEYS, DataKey};
pub use event::{EVENT_KEYS, EventKey};
pub use intrinsic::{INTRINSICS, Intrinsic, IntrinsicContent, IntrinsicDescriptor};
pub use placement::{
    COLLISION_POLICIES, CollisionPolicy, PLACEMENT_ALIGNS, PLACEMENT_SIDES, PlacementAlign,
    PlacementSide,
};
pub use role::{ROLES, Role};

/// 词汇域的标识；[`UnknownName`] 用它说明哪个域查不到名称。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VocabularyKind {
    /// intrinsic 标签。
    Intrinsic,
    /// 语义角色。
    Role,
    /// 属性键。
    Attribute,
    /// `data-*` 属性键。
    DataAttribute,
    /// 事件键。
    Event,
    /// overlay 放置边。
    PlacementSide,
    /// overlay 交叉轴对齐。
    PlacementAlign,
    /// overlay 碰撞策略。
    CollisionPolicy,
}

/// 在词汇表中找不到名称。
///
/// 错误保留词汇域与调用方给出的原文，消费者可以把两者放进自己的诊断；
/// 查找本身不会回退到默认角色、默认标签或空属性。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownName {
    kind: VocabularyKind,
    name: String,
}

impl UnknownName {
    fn new(kind: VocabularyKind, name: &str) -> Self {
        Self {
            kind,
            name: name.to_owned(),
        }
    }

    /// 查不到名称的词汇域。
    pub const fn kind(&self) -> VocabularyKind {
        self.kind
    }

    /// 调用方给出的名称原文。
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl std::fmt::Display for UnknownName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let noun = match self.kind {
            VocabularyKind::Intrinsic => "intrinsic",
            VocabularyKind::Role => "role",
            VocabularyKind::Attribute => "attribute",
            VocabularyKind::DataAttribute => "data attribute",
            VocabularyKind::Event => "event",
            VocabularyKind::PlacementSide => "placement side",
            VocabularyKind::PlacementAlign => "placement align",
            VocabularyKind::CollisionPolicy => "collision policy",
        };
        write!(formatter, "unknown {noun} `{}`", self.name)
    }
}

impl std::error::Error for UnknownName {}

/// 一条词汇登记：枚举值、canonical 名称与仍被接受的旧名称。
///
/// canonical 名称是消费者应该生成与诊断的名称；旧名称只用于继续接受已有源码，
/// 不参与反查。别名列表不含 canonical 名称本身。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VocabularyEntry<T> {
    value: T,
    name: &'static str,
    aliases: &'static [&'static str],
}

impl<T: Copy> VocabularyEntry<T> {
    /// 登记一个没有旧名称的词汇。
    pub const fn new(value: T, name: &'static str) -> Self {
        Self {
            value,
            name,
            aliases: &[],
        }
    }

    /// 登记一个 canonical 名称和仍被接受的旧名称。
    pub const fn with_aliases(
        value: T,
        name: &'static str,
        aliases: &'static [&'static str],
    ) -> Self {
        Self {
            value,
            name,
            aliases,
        }
    }

    /// 这条登记对应的枚举值。
    pub const fn value(self) -> T {
        self.value
    }

    /// canonical 名称。
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// 仍被接受的旧名称。
    pub const fn aliases(self) -> &'static [&'static str] {
        self.aliases
    }

    /// 名称是否命中 canonical 名称或任一旧名称；区分大小写。
    pub fn matches(self, name: &str) -> bool {
        self.name == name || self.aliases.contains(&name)
    }
}

/// 按名称或旧名称查找登记项的值；未登记时返回带词汇域的 [`UnknownName`]。
fn lookup<T: Copy>(
    entries: &'static [VocabularyEntry<T>],
    kind: VocabularyKind,
    name: &str,
) -> Result<T, UnknownName> {
    entries
        .iter()
        .find(|entry| entry.matches(name))
        .map(|entry| entry.value())
        .ok_or_else(|| UnknownName::new(kind, name))
}

/// 枚举值反查登记项；每个 variant 恰有一条登记，缺登记是 crate 内部错误。
fn descriptor<T: Copy + PartialEq>(
    entries: &'static [VocabularyEntry<T>],
    value: T,
) -> &'static VocabularyEntry<T> {
    entries
        .iter()
        .find(|entry| entry.value() == value)
        .expect("every vocabulary variant has exactly one registry entry")
}

#[cfg(test)]
mod tests;
