//! CSS 属性标识（标准属性固定枚举 + 自定义属性驻留句柄）。
//!
//! 级联与求值热路径以紧凑的 [`PropertyId`] 索引属性，不反复比较字符串：
//! 标准 CSS 属性编译为固定枚举 [`StandardProperty`]，自定义属性（`--*`）通过有界全局
//! 驻留表映射为 `u32` 句柄；未收录的未知属性名在转换期直接报错，绝不写入驻留表。

use std::collections::HashMap;
use std::fmt;
use std::sync::{OnceLock, PoisonError, RwLock, RwLockWriteGuard};

use super::slab::ChunkedSlab;

/// 自定义属性驻留表的容量上限，避免动态输入导致无界内存增长。
pub const MAX_INTERNED_PROPERTIES: usize = 65_536;

/// 单个自定义属性名的最大字节数，避免超长名称永久占用全局驻留表内存。
pub const MAX_INTERNED_NAME_BYTES: usize = 1_024;

/// 驻留表达到条目数或单条字节长度上限时返回的错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InternCapacityError;

impl fmt::Display for InternCapacityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "interner reached its capacity or entry byte-length limit ({MAX_INTERNED_PROPERTIES} entries / {MAX_INTERNED_NAME_BYTES} bytes)"
        )
    }
}

impl std::error::Error for InternCapacityError {}

/// 将 CSS 属性名解析为 [`PropertyId`] 时的错误。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PropertyInternError {
    /// 自定义属性驻留表达到容量上限。
    Capacity(InternCapacityError),
    /// 未收录的标准 CSS 属性名（不会写入自定义属性驻留表）。
    UnknownProperty(String),
}

impl From<InternCapacityError> for PropertyInternError {
    fn from(err: InternCapacityError) -> Self {
        Self::Capacity(err)
    }
}

impl fmt::Display for PropertyInternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capacity(e) => write!(f, "{e}"),
            Self::UnknownProperty(name) => write!(f, "unknown CSS property `{name}`"),
        }
    }
}

impl std::error::Error for PropertyInternError {}

/// 驻留后的自定义属性句柄（紧凑 `Copy + Eq + Hash`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CustomPropId(u32);

impl CustomPropId {
    /// 按 `--*` 自定义属性语法校验并驻留为 [`CustomPropId`]（供宿主固定名称的临时自定义属性复用）。
    ///
    /// # Errors
    ///
    /// 属性名不符合 `--*` 自定义属性文法时返回 [`PropertyInternError::UnknownProperty`]，
    /// 驻留表达到容量上限时返回 [`PropertyInternError::Capacity`]。
    pub fn intern(name: &str) -> Result<Self, PropertyInternError> {
        if !PropertyId::is_valid_custom_name(name) {
            return Err(PropertyInternError::UnknownProperty(name.to_owned()));
        }
        Self::try_intern(name).map_err(PropertyInternError::Capacity)
    }

    /// 尝试驻留一个自定义属性名（仅 crate 内经 `PropertyId` 校验 `--` 前缀后调用）。
    pub(crate) fn try_intern(name: &str) -> Result<Self, InternCapacityError> {
        if name.len() > MAX_INTERNED_NAME_BYTES {
            return Err(InternCapacityError);
        }
        {
            let table = prop_interner_read();
            if let Some(&id) = table.by_name.get(name) {
                return Ok(Self(id));
            }
            if table.len >= MAX_INTERNED_PROPERTIES {
                return Err(InternCapacityError);
            }
        }
        let mut table = prop_interner_write();
        if let Some(&id) = table.by_name.get(name) {
            return Ok(Self(id));
        }
        if table.len >= MAX_INTERNED_PROPERTIES {
            return Err(InternCapacityError);
        }
        Ok(intern_prop_infallible(&mut table, name))
    }

    /// 检查当前驻留表是否可接纳 `name`（不写入驻留表），供两阶段事务性转换使用。
    #[cfg(feature = "runtime-css")]
    pub(crate) fn check_capacity_for(name: &str) -> Result<(), InternCapacityError> {
        if name.len() > MAX_INTERNED_NAME_BYTES {
            return Err(InternCapacityError);
        }
        let table = prop_interner_read();
        if table.by_name.contains_key(name) || table.len < MAX_INTERNED_PROPERTIES {
            Ok(())
        } else {
            Err(InternCapacityError)
        }
    }

    /// 仅在整批名称长度与剩余容量均满足上限时一次性原子驻留，失败时不写入任何条目。
    pub(crate) fn try_intern_batch(names: &[&str]) -> Result<Vec<Self>, InternCapacityError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let mut guard = PropInternerBatchGuard::lock();
        guard.check_batch(names.iter().copied())?;
        Ok(names
            .iter()
            .map(|name| guard.intern_infallible(name))
            .collect())
    }

    /// 只读查询已驻留的自定义属性句柄；未曾驻留或超出单条字节上限时返回 `None`，绝不向全局表写入。
    #[must_use]
    pub fn lookup_existing(name: &str) -> Option<Self> {
        if name.len() > MAX_INTERNED_NAME_BYTES || !PropertyId::is_valid_custom_name(name) {
            return None;
        }
        let table = prop_interner_read();
        table.by_name.get(name).copied().map(Self)
    }

    /// 驻留后的原始名称（自定义属性保留原大小写；读路径完全无锁）。
    #[inline]
    pub fn as_str(self) -> &'static str {
        PROP_NAMES
            .get(self.0 as usize)
            .copied()
            .expect("CustomPropId is always minted by the interner")
    }

    /// 内部数字编号，供数组索引或调试使用。
    pub const fn raw(self) -> u32 {
        self.0
    }
}

impl fmt::Debug for CustomPropId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CustomPropId({:?})", self.as_str())
    }
}

struct PropInterner {
    by_name: HashMap<&'static str, u32>,
    len: usize,
}

const _: () = assert!(256 * 256 == MAX_INTERNED_PROPERTIES);
static PROP_NAMES: ChunkedSlab<&'static str, 256, 256> = ChunkedSlab::new();

fn intern_prop_infallible(table: &mut PropInterner, name: &str) -> CustomPropId {
    if let Some(&id) = table.by_name.get(name) {
        return CustomPropId(id);
    }
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    let id = table.len as u32;
    PROP_NAMES.set(id as usize, leaked);
    table.len += 1;
    table.by_name.insert(leaked, id);
    CustomPropId(id)
}

/// 全局自定义属性驻留表的批处理锁守卫：先校验整批新增数与字节上限，再不可失败地写入。
///
/// 与值池联合提交时，调用方必须始终按 `PROP_INTERNER -> VALUE_POOL` 的固定顺序加锁。
pub(crate) struct PropInternerBatchGuard(RwLockWriteGuard<'static, PropInterner>);

impl PropInternerBatchGuard {
    pub(crate) fn lock() -> Self {
        Self(prop_interner_write())
    }

    pub(crate) fn check_batch<'a>(
        &self,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), InternCapacityError> {
        let mut new_names = std::collections::HashSet::new();
        for name in names {
            if name.len() > MAX_INTERNED_NAME_BYTES {
                return Err(InternCapacityError);
            }
            if !self.0.by_name.contains_key(name) {
                new_names.insert(name);
            }
        }
        if self
            .0
            .len
            .checked_add(new_names.len())
            .is_none_or(|total| total > MAX_INTERNED_PROPERTIES)
        {
            return Err(InternCapacityError);
        }
        Ok(())
    }

    pub(crate) fn intern_infallible(&mut self, name: &str) -> CustomPropId {
        intern_prop_infallible(&mut self.0, name)
    }
}

static PROP_INTERNER: OnceLock<RwLock<PropInterner>> = OnceLock::new();

fn prop_interner_lock() -> &'static RwLock<PropInterner> {
    PROP_INTERNER.get_or_init(|| {
        RwLock::new(PropInterner {
            by_name: HashMap::new(),
            len: 0,
        })
    })
}

fn prop_interner_read() -> std::sync::RwLockReadGuard<'static, PropInterner> {
    prop_interner_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

fn prop_interner_write() -> RwLockWriteGuard<'static, PropInterner> {
    prop_interner_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner)
}

#[cfg(all(test, feature = "runtime-css"))]
pub(crate) fn is_custom_interned(name: &str) -> bool {
    prop_interner_read().by_name.contains_key(name)
}

/// 声明标准属性枚举及其元数据的内部宏，避免在多处平行维护 250+ 条属性清单。
macro_rules! define_standard_properties {
    (
        $(
            $variant:ident => ($css:literal, inherited: $inherited:expr, shorthand: $sh:expr, logical: $log:expr)
        ),* $(,)?
    ) => {
        /// 标准 CSS 属性的固定枚举（覆盖 Tailwind 4.3.5 与 ZenUI 全部长手、简写与逻辑属性）。
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum StandardProperty {
            $(
                #[doc = concat!("CSS `", $css, "` 属性。")]
                $variant,
            )*
        }

        impl StandardProperty {
            /// 全部标准属性列表。
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            /// 按 ASCII 小写 CSS 属性名查找标准属性。
            pub fn from_css_name(name: &str) -> Option<Self> {
                match name {
                    $($css => Some(Self::$variant),)*
                    _ => None,
                }
            }

            /// 规范 CSS 属性名。
            pub const fn css_name(self) -> &'static str {
                match self {
                    $(Self::$variant => $css,)*
                }
            }

            /// 该属性是否遵循 CSS 继承语义。
            pub const fn is_inherited(self) -> bool {
                match self {
                    $(Self::$variant => $inherited,)*
                }
            }

            /// 该属性是否是简写属性（resolve 前需展开为对应长手）。
            pub const fn is_shorthand(self) -> bool {
                match self {
                    $(Self::$variant => $sh,)*
                }
            }

            /// 该属性是否是方向相关的逻辑属性（解析阶段按 `Direction` 映射到物理边）。
            pub const fn is_logical(self) -> bool {
                match self {
                    $(Self::$variant => $log,)*
                }
            }
        }
    };
}

define_standard_properties! {
    // 全局重置与方向
    All => ("all", inherited: false, shorthand: true, logical: false),
    Direction => ("direction", inherited: true, shorthand: false, logical: false),

    // 容器与交互
    Container => ("container", inherited: false, shorthand: true, logical: false),
    ContainerType => ("container-type", inherited: false, shorthand: false, logical: false),
    ContainerName => ("container-name", inherited: false, shorthand: false, logical: false),
    PointerEvents => ("pointer-events", inherited: true, shorthand: false, logical: false),
    Visibility => ("visibility", inherited: true, shorthand: false, logical: false),
    Position => ("position", inherited: false, shorthand: false, logical: false),

    // Inset
    Inset => ("inset", inherited: false, shorthand: true, logical: false),
    InsetInline => ("inset-inline", inherited: false, shorthand: true, logical: true),
    InsetBlock => ("inset-block", inherited: false, shorthand: true, logical: true),
    InsetInlineStart => ("inset-inline-start", inherited: false, shorthand: false, logical: true),
    InsetInlineEnd => ("inset-inline-end", inherited: false, shorthand: false, logical: true),
    InsetBlockStart => ("inset-block-start", inherited: false, shorthand: false, logical: true),
    InsetBlockEnd => ("inset-block-end", inherited: false, shorthand: false, logical: true),
    Top => ("top", inherited: false, shorthand: false, logical: false),
    Right => ("right", inherited: false, shorthand: false, logical: false),
    Bottom => ("bottom", inherited: false, shorthand: false, logical: false),
    Left => ("left", inherited: false, shorthand: false, logical: false),

    // 层叠与排序
    Isolation => ("isolation", inherited: false, shorthand: false, logical: false),
    ZIndex => ("z-index", inherited: false, shorthand: false, logical: false),
    Order => ("order", inherited: false, shorthand: false, logical: false),

    // Grid 定位
    GridArea => ("grid-area", inherited: false, shorthand: true, logical: false),
    GridColumn => ("grid-column", inherited: false, shorthand: true, logical: false),
    GridColumnStart => ("grid-column-start", inherited: false, shorthand: false, logical: false),
    GridColumnEnd => ("grid-column-end", inherited: false, shorthand: false, logical: false),
    GridRow => ("grid-row", inherited: false, shorthand: true, logical: false),
    GridRowStart => ("grid-row-start", inherited: false, shorthand: false, logical: false),
    GridRowEnd => ("grid-row-end", inherited: false, shorthand: false, logical: false),

    // Float / Clear
    Float => ("float", inherited: false, shorthand: false, logical: false),
    Clear => ("clear", inherited: false, shorthand: false, logical: false),

    // Margin
    Margin => ("margin", inherited: false, shorthand: true, logical: false),
    MarginInline => ("margin-inline", inherited: false, shorthand: true, logical: true),
    MarginBlock => ("margin-block", inherited: false, shorthand: true, logical: true),
    MarginInlineStart => ("margin-inline-start", inherited: false, shorthand: false, logical: true),
    MarginInlineEnd => ("margin-inline-end", inherited: false, shorthand: false, logical: true),
    MarginBlockStart => ("margin-block-start", inherited: false, shorthand: false, logical: true),
    MarginBlockEnd => ("margin-block-end", inherited: false, shorthand: false, logical: true),
    MarginTop => ("margin-top", inherited: false, shorthand: false, logical: false),
    MarginRight => ("margin-right", inherited: false, shorthand: false, logical: false),
    MarginBottom => ("margin-bottom", inherited: false, shorthand: false, logical: false),
    MarginLeft => ("margin-left", inherited: false, shorthand: false, logical: false),

    // 盒模型与尺寸
    BoxSizing => ("box-sizing", inherited: false, shorthand: false, logical: false),
    Display => ("display", inherited: false, shorthand: false, logical: false),
    FieldSizing => ("field-sizing", inherited: false, shorthand: false, logical: false),
    AspectRatio => ("aspect-ratio", inherited: false, shorthand: false, logical: false),
    Height => ("height", inherited: false, shorthand: false, logical: false),
    MaxHeight => ("max-height", inherited: false, shorthand: false, logical: false),
    MinHeight => ("min-height", inherited: false, shorthand: false, logical: false),
    Width => ("width", inherited: false, shorthand: false, logical: false),
    MaxWidth => ("max-width", inherited: false, shorthand: false, logical: false),
    MinWidth => ("min-width", inherited: false, shorthand: false, logical: false),
    InlineSize => ("inline-size", inherited: false, shorthand: false, logical: true),
    BlockSize => ("block-size", inherited: false, shorthand: false, logical: true),
    MinInlineSize => ("min-inline-size", inherited: false, shorthand: false, logical: true),
    MaxInlineSize => ("max-inline-size", inherited: false, shorthand: false, logical: true),
    MinBlockSize => ("min-block-size", inherited: false, shorthand: false, logical: true),
    MaxBlockSize => ("max-block-size", inherited: false, shorthand: false, logical: true),

    // Flex 子项
    Flex => ("flex", inherited: false, shorthand: true, logical: false),
    FlexShrink => ("flex-shrink", inherited: false, shorthand: false, logical: false),
    FlexGrow => ("flex-grow", inherited: false, shorthand: false, logical: false),
    FlexBasis => ("flex-basis", inherited: false, shorthand: false, logical: false),

    // 表格
    TableLayout => ("table-layout", inherited: false, shorthand: false, logical: false),
    CaptionSide => ("caption-side", inherited: true, shorthand: false, logical: false),
    BorderCollapse => ("border-collapse", inherited: true, shorthand: false, logical: false),
    BorderSpacing => ("border-spacing", inherited: true, shorthand: false, logical: false),
    InterpolateSize => ("interpolate-size", inherited: true, shorthand: false, logical: false),

    // 变换与动画
    TransformOrigin => ("transform-origin", inherited: false, shorthand: false, logical: false),
    Perspective => ("perspective", inherited: false, shorthand: false, logical: false),
    PerspectiveOrigin => ("perspective-origin", inherited: false, shorthand: false, logical: false),
    TransformStyle => ("transform-style", inherited: false, shorthand: false, logical: false),
    TransformBox => ("transform-box", inherited: false, shorthand: false, logical: false),
    BackfaceVisibility => ("backface-visibility", inherited: false, shorthand: false, logical: false),
    Translate => ("translate", inherited: false, shorthand: false, logical: false),
    Scale => ("scale", inherited: false, shorthand: false, logical: false),
    Rotate => ("rotate", inherited: false, shorthand: false, logical: false),
    Transform => ("transform", inherited: false, shorthand: false, logical: false),
    Zoom => ("zoom", inherited: false, shorthand: false, logical: false),
    Animation => ("animation", inherited: false, shorthand: true, logical: false),
    AnimationName => ("animation-name", inherited: false, shorthand: false, logical: false),
    AnimationDuration => ("animation-duration", inherited: false, shorthand: false, logical: false),
    AnimationTimingFunction => ("animation-timing-function", inherited: false, shorthand: false, logical: false),
    AnimationDelay => ("animation-delay", inherited: false, shorthand: false, logical: false),
    AnimationIterationCount => ("animation-iteration-count", inherited: false, shorthand: false, logical: false),
    AnimationDirection => ("animation-direction", inherited: false, shorthand: false, logical: false),
    AnimationFillMode => ("animation-fill-mode", inherited: false, shorthand: false, logical: false),
    AnimationPlayState => ("animation-play-state", inherited: false, shorthand: false, logical: false),
    AnimationTimeline => ("animation-timeline", inherited: false, shorthand: false, logical: false),
    AnimationRange => ("animation-range", inherited: false, shorthand: true, logical: false),
    AnimationRangeStart => ("animation-range-start", inherited: false, shorthand: false, logical: false),
    AnimationRangeEnd => ("animation-range-end", inherited: false, shorthand: false, logical: false),

    // 光标、触控与滚动
    Cursor => ("cursor", inherited: true, shorthand: false, logical: false),
    TouchAction => ("touch-action", inherited: false, shorthand: false, logical: false),
    Resize => ("resize", inherited: false, shorthand: false, logical: false),
    ScrollSnapType => ("scroll-snap-type", inherited: false, shorthand: false, logical: false),
    ScrollSnapAlign => ("scroll-snap-align", inherited: false, shorthand: false, logical: false),
    ScrollSnapStop => ("scroll-snap-stop", inherited: false, shorthand: false, logical: false),
    ScrollMargin => ("scroll-margin", inherited: false, shorthand: true, logical: false),
    ScrollMarginInline => ("scroll-margin-inline", inherited: false, shorthand: true, logical: true),
    ScrollMarginBlock => ("scroll-margin-block", inherited: false, shorthand: true, logical: true),
    ScrollMarginInlineStart => ("scroll-margin-inline-start", inherited: false, shorthand: false, logical: true),
    ScrollMarginInlineEnd => ("scroll-margin-inline-end", inherited: false, shorthand: false, logical: true),
    ScrollMarginBlockStart => ("scroll-margin-block-start", inherited: false, shorthand: false, logical: true),
    ScrollMarginBlockEnd => ("scroll-margin-block-end", inherited: false, shorthand: false, logical: true),
    ScrollMarginTop => ("scroll-margin-top", inherited: false, shorthand: false, logical: false),
    ScrollMarginRight => ("scroll-margin-right", inherited: false, shorthand: false, logical: false),
    ScrollMarginBottom => ("scroll-margin-bottom", inherited: false, shorthand: false, logical: false),
    ScrollMarginLeft => ("scroll-margin-left", inherited: false, shorthand: false, logical: false),
    ScrollPadding => ("scroll-padding", inherited: false, shorthand: true, logical: false),
    ScrollPaddingInline => ("scroll-padding-inline", inherited: false, shorthand: true, logical: true),
    ScrollPaddingBlock => ("scroll-padding-block", inherited: false, shorthand: true, logical: true),
    ScrollPaddingInlineStart => ("scroll-padding-inline-start", inherited: false, shorthand: false, logical: true),
    ScrollPaddingInlineEnd => ("scroll-padding-inline-end", inherited: false, shorthand: false, logical: true),
    ScrollPaddingBlockStart => ("scroll-padding-block-start", inherited: false, shorthand: false, logical: true),
    ScrollPaddingBlockEnd => ("scroll-padding-block-end", inherited: false, shorthand: false, logical: true),
    ScrollPaddingTop => ("scroll-padding-top", inherited: false, shorthand: false, logical: false),
    ScrollPaddingRight => ("scroll-padding-right", inherited: false, shorthand: false, logical: false),
    ScrollPaddingBottom => ("scroll-padding-bottom", inherited: false, shorthand: false, logical: false),
    ScrollPaddingLeft => ("scroll-padding-left", inherited: false, shorthand: false, logical: false),
    ScrollbarWidth => ("scrollbar-width", inherited: false, shorthand: false, logical: false),
    ScrollbarColor => ("scrollbar-color", inherited: true, shorthand: false, logical: false),
    ScrollbarGutter => ("scrollbar-gutter", inherited: false, shorthand: false, logical: false),

    // 列表、外观与分栏
    ListStyle => ("list-style", inherited: true, shorthand: true, logical: false),
    ListStylePosition => ("list-style-position", inherited: true, shorthand: false, logical: false),
    ListStyleType => ("list-style-type", inherited: true, shorthand: false, logical: false),
    ListStyleImage => ("list-style-image", inherited: true, shorthand: false, logical: false),
    Appearance => ("appearance", inherited: false, shorthand: false, logical: false),
    Columns => ("columns", inherited: false, shorthand: true, logical: false),
    ColumnCount => ("column-count", inherited: false, shorthand: false, logical: false),
    ColumnWidth => ("column-width", inherited: false, shorthand: false, logical: false),
    ColumnHeight => ("column-height", inherited: false, shorthand: false, logical: false),
    ColumnWrap => ("column-wrap", inherited: false, shorthand: false, logical: false),
    BreakBefore => ("break-before", inherited: false, shorthand: false, logical: false),
    BreakInside => ("break-inside", inherited: false, shorthand: false, logical: false),
    BreakAfter => ("break-after", inherited: false, shorthand: false, logical: false),

    // Grid / Flex 容器与对齐
    Grid => ("grid", inherited: false, shorthand: true, logical: false),
    GridTemplate => ("grid-template", inherited: false, shorthand: true, logical: false),
    GridTemplateAreas => ("grid-template-areas", inherited: false, shorthand: false, logical: false),
    GridAutoColumns => ("grid-auto-columns", inherited: false, shorthand: false, logical: false),
    GridAutoFlow => ("grid-auto-flow", inherited: false, shorthand: false, logical: false),
    GridAutoRows => ("grid-auto-rows", inherited: false, shorthand: false, logical: false),
    GridTemplateColumns => ("grid-template-columns", inherited: false, shorthand: false, logical: false),
    GridTemplateRows => ("grid-template-rows", inherited: false, shorthand: false, logical: false),
    FlexFlow => ("flex-flow", inherited: false, shorthand: true, logical: false),
    FlexDirection => ("flex-direction", inherited: false, shorthand: false, logical: false),
    FlexWrap => ("flex-wrap", inherited: false, shorthand: false, logical: false),
    PlaceContent => ("place-content", inherited: false, shorthand: true, logical: false),
    PlaceItems => ("place-items", inherited: false, shorthand: true, logical: false),
    AlignContent => ("align-content", inherited: false, shorthand: false, logical: false),
    AlignItems => ("align-items", inherited: false, shorthand: false, logical: false),
    JustifyContent => ("justify-content", inherited: false, shorthand: false, logical: false),
    JustifyItems => ("justify-items", inherited: false, shorthand: false, logical: false),
    Gap => ("gap", inherited: false, shorthand: true, logical: false),
    ColumnGap => ("column-gap", inherited: false, shorthand: false, logical: false),
    RowGap => ("row-gap", inherited: false, shorthand: false, logical: false),
    PlaceSelf => ("place-self", inherited: false, shorthand: true, logical: false),
    AlignSelf => ("align-self", inherited: false, shorthand: false, logical: false),
    JustifySelf => ("justify-self", inherited: false, shorthand: false, logical: false),

    // 溢出与滚动行为
    Overflow => ("overflow", inherited: false, shorthand: true, logical: false),
    OverflowInline => ("overflow-inline", inherited: false, shorthand: false, logical: true),
    OverflowBlock => ("overflow-block", inherited: false, shorthand: false, logical: true),
    OverflowX => ("overflow-x", inherited: false, shorthand: false, logical: false),
    OverflowY => ("overflow-y", inherited: false, shorthand: false, logical: false),
    OverscrollBehavior => ("overscroll-behavior", inherited: false, shorthand: true, logical: false),
    OverscrollBehaviorInline => ("overscroll-behavior-inline", inherited: false, shorthand: false, logical: true),
    OverscrollBehaviorBlock => ("overscroll-behavior-block", inherited: false, shorthand: false, logical: true),
    OverscrollBehaviorX => ("overscroll-behavior-x", inherited: false, shorthand: false, logical: false),
    OverscrollBehaviorY => ("overscroll-behavior-y", inherited: false, shorthand: false, logical: false),
    ScrollBehavior => ("scroll-behavior", inherited: false, shorthand: false, logical: false),

    // 圆角与边框
    BorderRadius => ("border-radius", inherited: false, shorthand: true, logical: false),
    BorderStartStartRadius => ("border-start-start-radius", inherited: false, shorthand: false, logical: true),
    BorderStartEndRadius => ("border-start-end-radius", inherited: false, shorthand: false, logical: true),
    BorderEndEndRadius => ("border-end-end-radius", inherited: false, shorthand: false, logical: true),
    BorderEndStartRadius => ("border-end-start-radius", inherited: false, shorthand: false, logical: true),
    BorderTopLeftRadius => ("border-top-left-radius", inherited: false, shorthand: false, logical: false),
    BorderTopRightRadius => ("border-top-right-radius", inherited: false, shorthand: false, logical: false),
    BorderBottomRightRadius => ("border-bottom-right-radius", inherited: false, shorthand: false, logical: false),
    BorderBottomLeftRadius => ("border-bottom-left-radius", inherited: false, shorthand: false, logical: false),
    CornerShape => ("corner-shape", inherited: false, shorthand: true, logical: false),
    CornerStartStartShape => ("corner-start-start-shape", inherited: false, shorthand: false, logical: true),
    CornerStartEndShape => ("corner-start-end-shape", inherited: false, shorthand: false, logical: true),
    CornerEndEndShape => ("corner-end-end-shape", inherited: false, shorthand: false, logical: true),
    CornerEndStartShape => ("corner-end-start-shape", inherited: false, shorthand: false, logical: true),
    CornerTopLeftShape => ("corner-top-left-shape", inherited: false, shorthand: false, logical: false),
    CornerTopRightShape => ("corner-top-right-shape", inherited: false, shorthand: false, logical: false),
    CornerBottomRightShape => ("corner-bottom-right-shape", inherited: false, shorthand: false, logical: false),
    CornerBottomLeftShape => ("corner-bottom-left-shape", inherited: false, shorthand: false, logical: false),
    Border => ("border", inherited: false, shorthand: true, logical: false),
    BorderInline => ("border-inline", inherited: false, shorthand: true, logical: true),
    BorderBlock => ("border-block", inherited: false, shorthand: true, logical: true),
    BorderInlineStart => ("border-inline-start", inherited: false, shorthand: true, logical: true),
    BorderInlineEnd => ("border-inline-end", inherited: false, shorthand: true, logical: true),
    BorderBlockStart => ("border-block-start", inherited: false, shorthand: true, logical: true),
    BorderBlockEnd => ("border-block-end", inherited: false, shorthand: true, logical: true),
    BorderTop => ("border-top", inherited: false, shorthand: true, logical: false),
    BorderRight => ("border-right", inherited: false, shorthand: true, logical: false),
    BorderBottom => ("border-bottom", inherited: false, shorthand: true, logical: false),
    BorderLeft => ("border-left", inherited: false, shorthand: true, logical: false),
    BorderWidth => ("border-width", inherited: false, shorthand: true, logical: false),
    BorderInlineWidth => ("border-inline-width", inherited: false, shorthand: true, logical: true),
    BorderBlockWidth => ("border-block-width", inherited: false, shorthand: true, logical: true),
    BorderInlineStartWidth => ("border-inline-start-width", inherited: false, shorthand: false, logical: true),
    BorderInlineEndWidth => ("border-inline-end-width", inherited: false, shorthand: false, logical: true),
    BorderBlockStartWidth => ("border-block-start-width", inherited: false, shorthand: false, logical: true),
    BorderBlockEndWidth => ("border-block-end-width", inherited: false, shorthand: false, logical: true),
    BorderTopWidth => ("border-top-width", inherited: false, shorthand: false, logical: false),
    BorderRightWidth => ("border-right-width", inherited: false, shorthand: false, logical: false),
    BorderBottomWidth => ("border-bottom-width", inherited: false, shorthand: false, logical: false),
    BorderLeftWidth => ("border-left-width", inherited: false, shorthand: false, logical: false),
    BorderStyle => ("border-style", inherited: false, shorthand: true, logical: false),
    BorderInlineStyle => ("border-inline-style", inherited: false, shorthand: true, logical: true),
    BorderBlockStyle => ("border-block-style", inherited: false, shorthand: true, logical: true),
    BorderInlineStartStyle => ("border-inline-start-style", inherited: false, shorthand: false, logical: true),
    BorderInlineEndStyle => ("border-inline-end-style", inherited: false, shorthand: false, logical: true),
    BorderBlockStartStyle => ("border-block-start-style", inherited: false, shorthand: false, logical: true),
    BorderBlockEndStyle => ("border-block-end-style", inherited: false, shorthand: false, logical: true),
    BorderTopStyle => ("border-top-style", inherited: false, shorthand: false, logical: false),
    BorderRightStyle => ("border-right-style", inherited: false, shorthand: false, logical: false),
    BorderBottomStyle => ("border-bottom-style", inherited: false, shorthand: false, logical: false),
    BorderLeftStyle => ("border-left-style", inherited: false, shorthand: false, logical: false),
    BorderColor => ("border-color", inherited: false, shorthand: true, logical: false),
    BorderInlineColor => ("border-inline-color", inherited: false, shorthand: true, logical: true),
    BorderBlockColor => ("border-block-color", inherited: false, shorthand: true, logical: true),
    BorderInlineStartColor => ("border-inline-start-color", inherited: false, shorthand: false, logical: true),
    BorderInlineEndColor => ("border-inline-end-color", inherited: false, shorthand: false, logical: true),
    BorderBlockStartColor => ("border-block-start-color", inherited: false, shorthand: false, logical: true),
    BorderBlockEndColor => ("border-block-end-color", inherited: false, shorthand: false, logical: true),
    BorderTopColor => ("border-top-color", inherited: false, shorthand: false, logical: false),
    BorderRightColor => ("border-right-color", inherited: false, shorthand: false, logical: false),
    BorderBottomColor => ("border-bottom-color", inherited: false, shorthand: false, logical: false),
    BorderLeftColor => ("border-left-color", inherited: false, shorthand: false, logical: false),

    // 背景与遮罩
    Background => ("background", inherited: false, shorthand: true, logical: false),
    BackgroundColor => ("background-color", inherited: false, shorthand: false, logical: false),
    BackgroundImage => ("background-image", inherited: false, shorthand: false, logical: false),
    BoxDecorationBreak => ("box-decoration-break", inherited: false, shorthand: false, logical: false),
    WebkitBoxDecorationBreak => ("-webkit-box-decoration-break", inherited: false, shorthand: false, logical: false),
    BackgroundSize => ("background-size", inherited: false, shorthand: false, logical: false),
    BackgroundAttachment => ("background-attachment", inherited: false, shorthand: false, logical: false),
    BackgroundClip => ("background-clip", inherited: false, shorthand: false, logical: false),
    BackgroundPosition => ("background-position", inherited: false, shorthand: true, logical: false),
    BackgroundPositionX => ("background-position-x", inherited: false, shorthand: false, logical: false),
    BackgroundPositionY => ("background-position-y", inherited: false, shorthand: false, logical: false),
    BackgroundRepeat => ("background-repeat", inherited: false, shorthand: false, logical: false),
    BackgroundOrigin => ("background-origin", inherited: false, shorthand: false, logical: false),
    Mask => ("mask", inherited: false, shorthand: true, logical: false),
    MaskImage => ("mask-image", inherited: false, shorthand: false, logical: false),
    MaskComposite => ("mask-composite", inherited: false, shorthand: false, logical: false),
    MaskMode => ("mask-mode", inherited: false, shorthand: false, logical: false),
    MaskType => ("mask-type", inherited: false, shorthand: false, logical: false),
    MaskSize => ("mask-size", inherited: false, shorthand: false, logical: false),
    MaskClip => ("mask-clip", inherited: false, shorthand: false, logical: false),
    MaskPosition => ("mask-position", inherited: false, shorthand: false, logical: false),
    MaskRepeat => ("mask-repeat", inherited: false, shorthand: false, logical: false),
    MaskOrigin => ("mask-origin", inherited: false, shorthand: false, logical: false),
    ClipPath => ("clip-path", inherited: false, shorthand: false, logical: false),

    // 图形与替换元素
    Fill => ("fill", inherited: true, shorthand: false, logical: false),
    Stroke => ("stroke", inherited: true, shorthand: false, logical: false),
    StrokeWidth => ("stroke-width", inherited: true, shorthand: false, logical: false),
    ObjectFit => ("object-fit", inherited: false, shorthand: false, logical: false),
    ObjectPosition => ("object-position", inherited: false, shorthand: false, logical: false),
    ImageRendering => ("image-rendering", inherited: true, shorthand: false, logical: false),

    // Padding
    Padding => ("padding", inherited: false, shorthand: true, logical: false),
    PaddingInline => ("padding-inline", inherited: false, shorthand: true, logical: true),
    PaddingBlock => ("padding-block", inherited: false, shorthand: true, logical: true),
    PaddingInlineStart => ("padding-inline-start", inherited: false, shorthand: false, logical: true),
    PaddingInlineEnd => ("padding-inline-end", inherited: false, shorthand: false, logical: true),
    PaddingBlockStart => ("padding-block-start", inherited: false, shorthand: false, logical: true),
    PaddingBlockEnd => ("padding-block-end", inherited: false, shorthand: false, logical: true),
    PaddingTop => ("padding-top", inherited: false, shorthand: false, logical: false),
    PaddingRight => ("padding-right", inherited: false, shorthand: false, logical: false),
    PaddingBottom => ("padding-bottom", inherited: false, shorthand: false, logical: false),
    PaddingLeft => ("padding-left", inherited: false, shorthand: false, logical: false),

    // 排版与文字
    TextAlign => ("text-align", inherited: true, shorthand: false, logical: false),
    TextIndent => ("text-indent", inherited: true, shorthand: false, logical: false),
    VerticalAlign => ("vertical-align", inherited: false, shorthand: false, logical: false),
    Font => ("font", inherited: true, shorthand: true, logical: false),
    FontFamily => ("font-family", inherited: true, shorthand: false, logical: false),
    FontFeatureSettings => ("font-feature-settings", inherited: true, shorthand: false, logical: false),
    FontVariationSettings => ("font-variation-settings", inherited: true, shorthand: false, logical: false),
    FontSize => ("font-size", inherited: true, shorthand: false, logical: false),
    LineHeight => ("line-height", inherited: true, shorthand: false, logical: false),
    FontWeight => ("font-weight", inherited: true, shorthand: false, logical: false),
    LetterSpacing => ("letter-spacing", inherited: true, shorthand: false, logical: false),
    WordSpacing => ("word-spacing", inherited: true, shorthand: false, logical: false),
    TextWrap => ("text-wrap", inherited: true, shorthand: true, logical: false),
    TextWrapMode => ("text-wrap-mode", inherited: true, shorthand: false, logical: false),
    TextWrapStyle => ("text-wrap-style", inherited: true, shorthand: false, logical: false),
    OverflowWrap => ("overflow-wrap", inherited: true, shorthand: false, logical: false),
    WordBreak => ("word-break", inherited: true, shorthand: false, logical: false),
    TextOverflow => ("text-overflow", inherited: false, shorthand: false, logical: false),
    Hyphens => ("hyphens", inherited: true, shorthand: false, logical: false),
    WebkitHyphens => ("-webkit-hyphens", inherited: true, shorthand: false, logical: false),
    WhiteSpace => ("white-space", inherited: true, shorthand: true, logical: false),
    WhiteSpaceCollapse => ("white-space-collapse", inherited: true, shorthand: false, logical: false),
    TabSize => ("tab-size", inherited: true, shorthand: false, logical: false),
    Color => ("color", inherited: true, shorthand: false, logical: false),
    TextTransform => ("text-transform", inherited: true, shorthand: false, logical: false),
    TextShadow => ("text-shadow", inherited: true, shorthand: false, logical: false),
    FontStyle => ("font-style", inherited: true, shorthand: false, logical: false),
    FontStretch => ("font-stretch", inherited: true, shorthand: false, logical: false),
    FontVariantCaps => ("font-variant-caps", inherited: true, shorthand: false, logical: false),
    FontVariantNumeric => ("font-variant-numeric", inherited: true, shorthand: false, logical: false),
    TextDecoration => ("text-decoration", inherited: false, shorthand: true, logical: false),
    TextDecorationLine => ("text-decoration-line", inherited: false, shorthand: false, logical: false),
    TextDecorationColor => ("text-decoration-color", inherited: false, shorthand: false, logical: false),
    TextDecorationStyle => ("text-decoration-style", inherited: false, shorthand: false, logical: false),
    TextDecorationThickness => ("text-decoration-thickness", inherited: false, shorthand: false, logical: false),
    TextUnderlineOffset => ("text-underline-offset", inherited: true, shorthand: false, logical: false),
    WebkitFontSmoothing => ("-webkit-font-smoothing", inherited: true, shorthand: false, logical: false),
    MozOsxFontSmoothing => ("-moz-osx-font-smoothing", inherited: true, shorthand: false, logical: false),
    WebkitLineClamp => ("-webkit-line-clamp", inherited: false, shorthand: false, logical: false),
    WebkitBoxOrient => ("-webkit-box-orient", inherited: false, shorthand: false, logical: false),
    UserSelect => ("user-select", inherited: true, shorthand: false, logical: false),
    WebkitUserSelect => ("-webkit-user-select", inherited: true, shorthand: false, logical: false),
    CaretColor => ("caret-color", inherited: true, shorthand: false, logical: false),
    AccentColor => ("accent-color", inherited: true, shorthand: false, logical: false),
    ColorScheme => ("color-scheme", inherited: true, shorthand: false, logical: false),

    // 不透明度、混合、阴影、轮廓与滤镜
    Opacity => ("opacity", inherited: false, shorthand: false, logical: false),
    BackgroundBlendMode => ("background-blend-mode", inherited: false, shorthand: false, logical: false),
    MixBlendMode => ("mix-blend-mode", inherited: false, shorthand: false, logical: false),
    BoxShadow => ("box-shadow", inherited: false, shorthand: false, logical: false),
    Outline => ("outline", inherited: false, shorthand: true, logical: false),
    OutlineWidth => ("outline-width", inherited: false, shorthand: false, logical: false),
    OutlineStyle => ("outline-style", inherited: false, shorthand: false, logical: false),
    OutlineOffset => ("outline-offset", inherited: false, shorthand: false, logical: false),
    OutlineColor => ("outline-color", inherited: false, shorthand: false, logical: false),
    Filter => ("filter", inherited: false, shorthand: false, logical: false),
    BackdropFilter => ("backdrop-filter", inherited: false, shorthand: false, logical: false),
    WebkitBackdropFilter => ("-webkit-backdrop-filter", inherited: false, shorthand: false, logical: false),

    // 过渡、合成提示、内容与高对比度
    Transition => ("transition", inherited: false, shorthand: true, logical: false),
    TransitionProperty => ("transition-property", inherited: false, shorthand: false, logical: false),
    TransitionBehavior => ("transition-behavior", inherited: false, shorthand: false, logical: false),
    TransitionDelay => ("transition-delay", inherited: false, shorthand: false, logical: false),
    TransitionDuration => ("transition-duration", inherited: false, shorthand: false, logical: false),
    TransitionTimingFunction => ("transition-timing-function", inherited: false, shorthand: false, logical: false),
    WillChange => ("will-change", inherited: false, shorthand: false, logical: false),
    Contain => ("contain", inherited: false, shorthand: false, logical: false),
    Content => ("content", inherited: false, shorthand: false, logical: false),
    ForcedColorAdjust => ("forced-color-adjust", inherited: true, shorthand: false, logical: false),
}

impl StandardProperty {
    /// 判定两个标准属性在任意书写方向（LTR/RTL）展开为规范物理长手后是否可能重叠。
    ///
    /// 该判定严格对称，直接复用级联引擎的简写与逻辑映射单源表（含 `all`、`white-space`/`text-wrap`、
    /// `font`/`line-height` 与遗留前缀别名），供内联声明重排与静态折叠保序使用。
    #[must_use]
    pub fn may_overlap(self, other: Self) -> bool {
        super::shorthand::standard_properties_may_overlap(self, other)
    }

    /// 判断该属性是否属于在标准 `FULL_CASCADE` 浏览器语义下整条拒绝的遗留供应商前缀属性。
    ///
    /// 这三个遗留供应商前缀属性保留在枚举中以便 `CapabilityMatrix::CURRENT` 返回定向 `Unsupported`
    /// 诊断（提示对应标准属性）；在 `FULL_CASCADE` 标准解析、`@supports`、`transition-property`
    /// 与级联决胜中均等同于未知属性。
    pub(crate) const fn is_rejected_in_full_cascade(self) -> bool {
        matches!(
            self,
            Self::WebkitHyphens | Self::WebkitBackdropFilter | Self::MozOsxFontSmoothing
        )
    }
}

/// 统一属性标识：标准属性固定枚举 + 自定义属性驻留句柄。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PropertyId {
    /// 已知标准 CSS 属性。
    Standard(StandardProperty),
    /// 自定义属性（`--*`，保留原始大小写）。
    Custom(CustomPropId),
}

impl PropertyId {
    /// 判断已反转义的 CSS 属性名是否为合法的自定义属性名。
    ///
    /// CSS Syntax 中自定义属性名经转义解码后可包含任意字符（如 `--bad\ name` 解码为 `"--bad name"`），
    /// 因此此处按解码后前缀校验：必须以 `--` 开头且至少包含一个后续字符，拒绝保留的裸 `--`。
    #[must_use]
    pub fn is_valid_custom_name(name: &str) -> bool {
        name.starts_with("--") && name.len() > 2
    }

    /// 把 CSS 属性名转换为 [`PropertyId`]。
    ///
    /// 自定义属性（`--*`）保留原大小写并驻留；标准属性按 ASCII 小写匹配固定枚举；
    /// 未收录的未知属性名直接返回 [`PropertyInternError::UnknownProperty`]，不触碰全局驻留表。
    ///
    /// # Errors
    ///
    /// 当属性名既非 `--*` 又不在标准属性集合中，或自定义属性驻留表达到上限时返回
    /// [`PropertyInternError`]。
    pub fn try_from_css_name(name: &str) -> Result<Self, PropertyInternError> {
        if Self::is_valid_custom_name(name) {
            return Ok(Self::Custom(CustomPropId::try_intern(name)?));
        }
        let lower = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            std::borrow::Cow::Owned(name.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        StandardProperty::from_css_name(lower.as_ref())
            .map(Self::Standard)
            .ok_or_else(|| PropertyInternError::UnknownProperty(name.to_owned()))
    }

    /// 只读查询 CSS 属性标识；对于自定义属性（`--*`）仅返回已驻留句柄，绝不向全局驻留表写入。
    #[must_use]
    pub fn lookup_existing(name: &str) -> Option<Self> {
        if Self::is_valid_custom_name(name) {
            return CustomPropId::lookup_existing(name).map(Self::Custom);
        }
        let lower = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            std::borrow::Cow::Owned(name.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        StandardProperty::from_css_name(lower.as_ref()).map(Self::Standard)
    }

    /// 对应的 CSS 属性名。
    pub fn css_name(self) -> &'static str {
        match self {
            Self::Standard(p) => p.css_name(),
            Self::Custom(id) => id.as_str(),
        }
    }

    /// 是否是自定义属性（`--*`）。
    pub const fn is_custom(self) -> bool {
        matches!(self, Self::Custom(_))
    }

    /// 是否默认遵循 CSS 继承（自定义属性默认继承，除非被 `@property` 覆盖）。
    pub const fn is_inherited(self) -> bool {
        match self {
            Self::Standard(p) => p.is_inherited(),
            Self::Custom(_) => true,
        }
    }

    /// 是否是简写属性。
    pub const fn is_shorthand(self) -> bool {
        match self {
            Self::Standard(p) => p.is_shorthand(),
            Self::Custom(_) => false,
        }
    }

    /// 是否是方向相关的逻辑属性。
    pub const fn is_logical(self) -> bool {
        match self {
            Self::Standard(p) => p.is_logical(),
            Self::Custom(_) => false,
        }
    }

    /// 判定两个属性在任意书写方向（LTR/RTL）下参与级联决胜时是否可能作用于同一目标槽位。
    ///
    /// 自定义属性（`--*`）仅与完全同名的自定义属性竞争，永不与标准属性（含 `all`）冲突；
    /// 标准属性委托 [`StandardProperty::may_overlap`] 做对称判定。
    #[must_use]
    pub fn may_overlap(self, other: Self) -> bool {
        match (self, other) {
            (Self::Standard(a), Self::Standard(b)) => a.may_overlap(b),
            (Self::Custom(a), Self::Custom(b)) => a == b,
            (Self::Standard(_), Self::Custom(_)) | (Self::Custom(_), Self::Standard(_)) => false,
        }
    }
}

impl From<StandardProperty> for PropertyId {
    fn from(prop: StandardProperty) -> Self {
        Self::Standard(prop)
    }
}
