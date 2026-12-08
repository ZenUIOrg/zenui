//! overlay 放置值词表：放置边、交叉轴对齐与碰撞策略。
//!
//! 这三个枚举是 `overlay` intrinsic 的 `side`、`align` 与 `collision` 数据
//! 属性的取值词表。名称只在宏展开与场景解析时校验；未知名称返回
//! [`UnknownName`]，不回退到默认边或默认对齐。

use crate::Direction;

use super::{UnknownName, VocabularyEntry, VocabularyKind};

/// overlay 相对锚点放置的边。
///
/// 物理边（`Top`/`Bottom`/`Left`/`Right`）直接对应屏幕方向；逻辑边
/// （`Start`/`End`/`InlineStart`/`InlineEnd`）按环境书写方向（[`Direction`]）
/// 解析为物理 `Left` 或 `Right`：LTR 下 `Start`/`InlineStart` 为 `Left`、
/// `End`/`InlineEnd` 为 `Right`，RTL 下互换。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlacementSide {
    /// 锚点上缘之上。
    Top,
    /// 锚点下缘之下。
    Bottom,
    /// 锚点左缘之左。
    Left,
    /// 锚点右缘之右。
    Right,
    /// 逻辑起点侧：LTR 下解析为 `Left`，RTL 下解析为 `Right`。
    Start,
    /// 逻辑末端侧：LTR 下解析为 `Right`，RTL 下解析为 `Left`。
    End,
    /// CSS 逻辑行内起点侧：与 `Start` 语义相同。
    InlineStart,
    /// CSS 逻辑行内末端侧：与 `End` 语义相同。
    InlineEnd,
}

impl PlacementSide {
    /// 按 canonical 名称查找放置边。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownName`]，其
    /// [`kind`](UnknownName::kind) 是 [`VocabularyKind::PlacementSide`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownName> {
        super::lookup(PLACEMENT_SIDES, VocabularyKind::PlacementSide, name)
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        super::descriptor(PLACEMENT_SIDES, self).name()
    }

    /// 是否是依赖书写方向的逻辑放置边。
    pub const fn is_logical(self) -> bool {
        matches!(
            self,
            Self::Start | Self::End | Self::InlineStart | Self::InlineEnd
        )
    }

    /// 把逻辑放置边按书写方向解析为物理边（`Top`/`Bottom`/`Left`/`Right`）。
    pub const fn resolve(self, direction: Direction) -> Self {
        match (self, direction) {
            (Self::Start | Self::InlineStart, Direction::Ltr) => Self::Left,
            (Self::Start | Self::InlineStart, Direction::Rtl) => Self::Right,
            (Self::End | Self::InlineEnd, Direction::Ltr) => Self::Right,
            (Self::End | Self::InlineEnd, Direction::Rtl) => Self::Left,
            (physical, _) => physical,
        }
    }

    /// 对侧：翻转时使用。
    pub const fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Start => Self::End,
            Self::End => Self::Start,
            Self::InlineStart => Self::InlineEnd,
            Self::InlineEnd => Self::InlineStart,
        }
    }

    /// 这条边沿竖直方向放置；主轴是 y。
    pub const fn is_vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// overlay 在交叉轴上的对齐方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlacementAlign {
    /// 锚点交叉轴起点。
    Start,
    /// 锚点交叉轴中心。
    Center,
    /// 锚点交叉轴末端。
    End,
}

impl PlacementAlign {
    /// 按 canonical 名称查找对齐方式。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownName`]，其
    /// [`kind`](UnknownName::kind) 是 [`VocabularyKind::PlacementAlign`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownName> {
        super::lookup(PLACEMENT_ALIGNS, VocabularyKind::PlacementAlign, name)
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        super::descriptor(PLACEMENT_ALIGNS, self).name()
    }
}

/// 空间不足时的碰撞策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CollisionPolicy {
    /// 默认：必要时翻转到对侧，再沿交叉轴 shift 并夹到 viewport 安全边距。
    #[default]
    Flip,
    /// 保持请求的边，只做夹取与最大尺寸限制。
    Clamp,
    /// 不翻转、不夹取；请求位置原样使用。
    Ignore,
}

impl CollisionPolicy {
    /// 按 canonical 名称查找碰撞策略。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownName`]，其
    /// [`kind`](UnknownName::kind) 是 [`VocabularyKind::CollisionPolicy`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownName> {
        super::lookup(COLLISION_POLICIES, VocabularyKind::CollisionPolicy, name)
    }

    /// canonical 名称。
    pub fn name(self) -> &'static str {
        super::descriptor(COLLISION_POLICIES, self).name()
    }
}

/// 当前放置边登记表；顺序即迭代顺序。
pub const PLACEMENT_SIDES: &[VocabularyEntry<PlacementSide>] = &[
    VocabularyEntry::new(PlacementSide::Top, "top"),
    VocabularyEntry::new(PlacementSide::Bottom, "bottom"),
    VocabularyEntry::new(PlacementSide::Left, "left"),
    VocabularyEntry::new(PlacementSide::Right, "right"),
    VocabularyEntry::new(PlacementSide::Start, "start"),
    VocabularyEntry::new(PlacementSide::End, "end"),
    VocabularyEntry::new(PlacementSide::InlineStart, "inline-start"),
    VocabularyEntry::new(PlacementSide::InlineEnd, "inline-end"),
];

/// 当前对齐方式登记表；顺序即迭代顺序。
pub const PLACEMENT_ALIGNS: &[VocabularyEntry<PlacementAlign>] = &[
    VocabularyEntry::new(PlacementAlign::Start, "start"),
    VocabularyEntry::new(PlacementAlign::Center, "center"),
    VocabularyEntry::new(PlacementAlign::End, "end"),
];

/// 当前碰撞策略登记表；顺序即迭代顺序。
pub const COLLISION_POLICIES: &[VocabularyEntry<CollisionPolicy>] = &[
    VocabularyEntry::new(CollisionPolicy::Flip, "flip"),
    VocabularyEntry::new(CollisionPolicy::Clamp, "clamp"),
    VocabularyEntry::new(CollisionPolicy::Ignore, "none"),
];
