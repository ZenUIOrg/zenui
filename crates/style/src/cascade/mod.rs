//! 样式引擎的阶段、原点、级联与 resolve 契约。
//!
//! 一次样式计算切成四个阶段，阶段之间只经各自的输入与输出类型通信：
//!
//! | 阶段 | 输入 | 输出 | 读取的外部状态 |
//! | --- | --- | --- | --- |
//! | [`Parse`] | [`ParseInput`] | `Result<CompiledSheet, SheetParseError>` | [`ReadsNothing`] |
//! | [`Compose`] | [`ComposeInput`] | `Result<StyleSet, StyleSetInternError>` | [`ReadsNothing`] |
//! | [`Resolve`] | [`ResolveInput`] | `Result<ComputedStyle, ResolveError>` | [`ReadsThemeAndEnvironment`] |
//! | [`Animate`] | [`AnimateInput`] | [`ComputedStyle`] | [`ReadsClock`] |
//!
//! 级联键的第一项是原点与重要性：[`Origin::precedence`] 给出全部（原点，
//! 重要性）组合从低到高的名次。compose 不合并声明：部件配方与作用域表留在
//! components 原点，调用方 class 留在 utilities 原点，inline 声明留在 inline
//! 原点，胜者由 resolve 按完整 [`CascadeKey`] 全序决出。
//!
//! 本模块遵循 ADR-0073 与 Tier-1 公共面边界：不依赖 `zenui-tailwind`，也不对外
//! 暴露任何 `zenui-css` 内部语法树类型。

pub mod animate;
mod animate_complex;
mod animate_keyframes;
#[cfg(any(feature = "runtime-css", feature = "blob-encode"))]
mod blob_codec;
#[cfg(feature = "runtime-css")]
mod blob_decode;
#[cfg(any(feature = "blob-encode", all(test, feature = "runtime-css")))]
mod blob_encode;
mod calc_eval;
mod calc_eval_ops;
mod calc_size;
pub mod capability;
mod capability_calc;
mod capability_color;
mod capability_conditions;
mod capability_images;
mod capability_motion;
mod capability_paint;
mod capability_props;
mod capability_resolve;
mod capability_s03;
mod capability_s04;
mod capability_s05;
mod capability_s08;
mod capability_s09;
mod capability_selectors;
mod capability_values;
mod capability_values_sizing;
mod caps;
mod clip_path_ir;
mod color_eval;
mod color_spaces;
pub mod computed;
mod computed_ancestors;
mod computed_bg;
mod computed_enums;
mod computed_extras;
mod computed_mask;
mod computed_typed;
mod containment_types;
pub mod corner_shape;
mod decl_validate;
mod decl_validate_fn;
mod deferred_math;
mod deps;
pub mod facts;
mod facts_index;
mod filter_ir;
mod matcher;
mod matcher_attr;
mod matcher_conditions;
mod matcher_media_supports;
#[cfg(feature = "runtime-css")]
mod matcher_style_query;
mod matcher_tree;
mod math_canonical;
pub mod motion_ir;
pub mod property;
mod property_syntax;
mod property_syntax_traits;
mod raw_ast_verify;
mod relation;
pub mod resolve;
mod resolve_apply;
mod resolve_apply_bg;
mod resolve_apply_eval;
mod resolve_apply_fx;
mod resolve_apply_text_fx;
#[cfg(any(
    not(feature = "enforce-render-caps"),
    feature = "render-cap-css-attr",
    feature = "runtime-css"
))]
mod resolve_attr;
#[cfg(all(
    feature = "enforce-render-caps",
    not(feature = "render-cap-css-attr"),
    not(feature = "runtime-css")
))]
#[path = "resolve_attr_stub.rs"]
mod resolve_attr;
mod resolve_current_color;
mod resolve_current_color_compound;
mod resolve_custom;
mod resolve_custom_commit;
mod resolve_custom_defer;
mod resolve_format;
mod resolve_format_fx;
mod resolve_inherit;
mod resolve_layers;
mod resolve_reset;
mod resolve_slot;
mod resolve_theme;
mod resolve_var;
mod scroll_types;
pub mod sheet;
mod sheet_descendant;
mod sheet_intern;
mod sheet_intern_pools;
mod shorthand;
mod shorthand_bg_font;
mod shorthand_expand;
mod shorthand_grid_flex;
mod slab;
mod sort_util;
#[doc(hidden)]
pub mod static_ir;
#[cfg(any(feature = "blob-encode", test))]
mod static_ir_emit;
#[cfg(any(feature = "blob-encode", test))]
mod static_ir_emit_fmt;
mod static_ir_hydrate;
mod static_ir_hydrate_conds;
mod static_ir_hydrate_nodes;
mod text_types;
pub(crate) mod theme_palette;
mod typed_inline;
pub mod types;
pub mod value;
mod value_encode;
mod value_helpers;
mod viewport_deps;
mod written;

pub use animate::AnimateInput;
#[cfg(feature = "runtime-css")]
pub use blob_decode::{decode_compiled_sheet, decode_inline_decls};
#[cfg(any(feature = "blob-encode", all(test, feature = "runtime-css")))]
pub use blob_encode::{encode_compiled_sheet, encode_inline_decls};
pub use capability::{CapabilityError, CapabilityMatrix, CapabilityProfile, CapabilityStatus};
pub use caps::{COMPILED_RENDER_CAPS, CapabilityFlags, ENFORCE_RENDER_CAPS, assert_target_caps};
pub use clip_path_ir::parse_svg_path_data;
pub use computed::{
    AlignVal, AspectRatioVal, BackgroundAttachmentVal, BackgroundBoxVal, BackgroundImageLayer,
    BackgroundLayers, BackgroundRepeatAxis, BackgroundRepeatLayer, BackgroundRepeatVal,
    BackgroundSizeLayer, BlendModeVal, BorderStyleVal, BoxShadowLayer, BoxSizingVal,
    BuiltinAnimationVal, ClearVal, ClipBasicShape, ClipCoord, ClipFillRule, ClipGeometryBox,
    ClipPathSegment, ClipPathVal, ClipRoundRadii, ClipShapeRadius, ComputedLineHeight,
    ComputedStyle, ContainFlags, ContainerTypeVal, ContentVal, CornerShapeVal, CornerShapes,
    CursorVal, CustomPropValue, CustomProps, DisplayVal, Effects, FilterOp, FlexDirectionVal,
    FlexWrapVal, FloatVal, FontSmoothingVal, FontStyleVal, FontVariantCapsVal,
    FontVariantNumericFlags, GradientColorInterpolation, GradientColorSpace, GradientHueDirection,
    GradientStopColor, GradientStopItem, GradientStopPos, GridAutoFlowVal, GridLineNameList,
    GridLineNames, GridLinePlacement, GridRepeatCount, GridTemplateAreaRect, GridTemplateAreasVal,
    GridTrackBreadth, GridTrackEntry, GridTrackSize, GridTracks, HyphensVal, ImageRenderingVal,
    Inherited, IsolationVal, LayoutStyle, LinearGradientDirection, ListStylePositionVal,
    MaskBoxVal, MaskClipVal, MaskCompositeVal, MaskLayers, MaskModeVal, NodeProps, ObjectFitVal,
    ObjectPositionVal, OverflowVal, OverflowWrapVal, OverscrollVal, PaintStyle, PointerEventsVal,
    PositionVal, RadialExtent, RadialShape, RadialSize, RegisteredProps, ResizeVal,
    ScrollBehaviorVal, ScrollSnapAlignAxis, ScrollSnapAlignVal, ScrollSnapAxis, ScrollSnapStopVal,
    ScrollSnapStrictness, ScrollSnapTypeVal, ScrollbarGutterVal, ScrollbarWidthVal, SpacingVal,
    TabSizeVal, TextAlignVal, TextDecorationLineFlags, TextDecorationStyleVal, TextOverflowVal,
    TextShadowLayer, TextStyle, TextTransformVal, TextWrapModeVal, TextWrapStyleVal, Transform2dOp,
    TransformBoxVal, TransitionEasing, TransitionPropertyMask, UserSelectVal, VisibilityVal,
    WebkitBoxOrientVal, WhiteSpaceCollapseVal, WillChangeFlags, WordBreakVal, ZIndexVal,
    filter_ops_has_active,
};
pub use deps::{MatchDepRecorder, RelationDeps};
pub use facts::{
    ContainerTypeFact, ElementTree, ElementTreeError, Environment, Facts, LogicalSiblingPosition,
    NodeFacts, NodeId, PseudoStateFlags, ResolveError, SystemColorPalette, ThemeVars,
};
pub use property::{
    CustomPropId, InternCapacityError, MAX_INTERNED_NAME_BYTES, PropertyId, PropertyInternError,
    StandardProperty,
};
pub use relation::{
    CompoundId, INLINE_RELATION_BITS, MAX_INTERNED_RELATION_COMPOUNDS, RelationBitset,
    RelationCapacityError,
};
pub use resolve::{PropertyTrace, ResolveOutput, ResolveTrace, WrittenProperties};
pub use resolve_current_color::CompiledCurrentColorExpr;
pub use sheet::{
    CascadeKey, CascadeSpecificity, CompiledSheet, KeyframeStopDef, KeyframesDef,
    LoweredKeyframeStop, MAX_INTERNED_CLASS_SHEETS, MAX_INTERNED_COMPILED_SHEETS, PropertySyntax,
    RegisteredProperty, Sheet, SheetInternError, SheetParseError, SheetRef,
    StaticLoweredKeyframeStop, StaticLoweredKeyframes, StaticLoweredProperty, StaticLoweredRule,
    StyleLayers,
};
#[cfg(feature = "runtime-css")]
pub use sheet::{LoweredSheetBuilder, LoweredSheetChecker, SheetBuilder};
#[cfg(any(feature = "blob-encode", test))]
#[doc(hidden)]
pub use static_ir_emit::{
    OwnedStaticInlineDecls, OwnedStaticSheet, build_static_inline, build_static_sheet,
    emit_static_inline_rust, emit_static_sheet_rust,
};
pub use text_types::{
    FontFeatureSettingsId, FontVariationSettingsId, MAX_INTERNED_FONT_SETTINGS,
    MAX_INTERNED_FONT_SETTINGS_ENTRIES, MAX_INTERNED_TEXT_OVERFLOW_BYTES,
    MAX_INTERNED_TEXT_OVERFLOW_STRINGS, OpenTypeFeature, OpenTypeVariation, TextIndentFlags,
    TextOverflowStringId,
};
pub use types::{
    APP_UNITS_PER_PX, BorderRadii, BoxEdges, CascadeDirection, CascadeMediaType,
    CascadePseudoElement, ColorRgba, ColorSchemePref, ContrastPref, DEFAULT_FONT_SANS, FixedDeg,
    FixedFactor, FixedMs, FixedPercent, FixedPx, FontFamilyId, FontFamilyItem, ForcedColorAdjust,
    ForcedColorsPref, GapVal, GenericFontFamily, HoverPref, LengthPercentage,
    LengthPercentageOrAuto, MAX_CSS_PX_VALUE, MAX_INTERNED_FONT_FAMILIES,
    MAX_INTERNED_FONT_FAMILY_BYTES, MAX_INTERNED_MATH_LENGTHS, MathLengthId, PointerPref,
    PseudoElementMask, ReducedMotionPref, SizeValue, TextDecorationThicknessVal,
};
#[doc(hidden)]
pub use value::value_pool_contains_custom_raw;
pub use value::{
    CascadeSystemColor, CascadeWideKeyword, CompactColor, CompactUnit, Decl, DeclInternError,
    DeclParseError, F32Bits, MAX_INTERNED_VALUE_BYTES, NamedColorId, Value, ValuePoolId,
};
pub use viewport_deps::{EvaluatedViewportMedia, ViewportUseFlags};

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use slab::ChunkedSlab;

/// 全局 [`StyleSet`] 驻留表的容量上限，避免动态样式组合导致无界内存增长或 `u32` 溢出 panic。
pub const MAX_INTERNED_STYLE_SETS: usize = 65_536;

/// [`StyleSet`] 驻留失败错误（公开 API 不 panic）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StyleSetInternError {
    /// 样式集驻留表达到容量上限。
    Capacity {
        /// 触发的容量上限。
        limit: usize,
    },
    /// class token 样式表驻留表达到容量上限，拒绝静默丢弃节点 class。
    ClassSheetCapacity {
        /// 触发的容量上限。
        limit: usize,
    },
    /// 编译期二进制载荷解码或 `CapabilityMatrix::CURRENT` 核验失败，拒绝静默丢弃节点 class。
    InvalidCompiledBlob,
}

impl fmt::Display for StyleSetInternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capacity { limit } => {
                write!(f, "style set registry reached its capacity limit ({limit})")
            }
            Self::ClassSheetCapacity { limit } => {
                write!(
                    f,
                    "class token sheet interner reached its capacity limit ({limit})"
                )
            }
            Self::InvalidCompiledBlob => {
                f.write_str("compiled style blob failed decode or capability verification")
            }
        }
    }
}

impl std::error::Error for StyleSetInternError {}

/// 级联原点（全部四档均属于 Author 级联原点内的固定层）。
///
/// 原点之间没有派生的先后；级联里的次序只由 [`Origin::precedence`] 给出，
/// 因为它随重要性变化。`revert-layer` 沿 Author 层序逐层回退（含 `Base`），
/// 而 `revert` 按 CSS Cascade 5 回滚整个 Author 原点（同时撤销 `Inline`、`Utilities`、`Components` 与 `Base`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// 元素种类基底与 preflight 子集。
    Base,
    /// 部件配方与 `css!` 作用域表。
    Components,
    /// 调用方 class。
    Utilities,
    /// 元素上的 inline 声明。
    Inline,
}

/// 声明的重要性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Importance {
    /// 普通声明。
    Normal,
    /// `!important` 声明。
    Important,
}

impl Origin {
    /// 同一重要性内的层序，从低到高。
    ///
    /// normal 是 base < components < utilities < inline；important 反转层序：
    /// utilities < components < base < inline，inline 的 important 仍在最上层。
    pub const fn layer_rank(self, importance: Importance) -> u8 {
        match (self, importance) {
            (Self::Base, Importance::Normal) => 0,
            (Self::Components, Importance::Normal) => 1,
            (Self::Utilities, Importance::Normal) => 2,
            (Self::Inline, Importance::Normal) => 3,
            (Self::Utilities, Importance::Important) => 0,
            (Self::Components, Importance::Important) => 1,
            (Self::Base, Importance::Important) => 2,
            (Self::Inline, Importance::Important) => 3,
        }
    }

    /// （原点，重要性）在级联键里的名次，从低到高；八个组合互不相同。
    ///
    /// 全部 normal 声明低于全部 important 声明；important 声明之间按反转后的
    /// 层序排列，inline 的 important 最高。
    pub const fn precedence(self, importance: Importance) -> u8 {
        match importance {
            Importance::Normal => self.layer_rank(importance),
            Importance::Important => 4 + self.layer_rank(importance),
        }
    }
}

/// 阶段不读取任何外部状态。
pub struct ReadsNothing;

/// 阶段读取主题与环境。
pub struct ReadsThemeAndEnvironment;

/// 阶段只读取时钟。
pub struct ReadsClock;

mod sealed {
    /// 阶段 trait 的封闭标记；阶段集合固定为四个。
    pub trait Sealed {}
}

/// 样式引擎的四个阶段之一。
///
/// trait 把每个阶段的输入、输出与读取的外部状态绑在一起；读取的外部状态是
/// 关联类型 [`Stage::Reads`]，只取三个标记类型之一。阶段集合封闭，下游不能
/// 新增阶段。
pub trait Stage: sealed::Sealed {
    /// 阶段的输入。
    type Input<'a>;
    /// 阶段的输出。
    type Output;
    /// 阶段读取的外部状态：[`ReadsNothing`]、[`ReadsThemeAndEnvironment`] 或
    /// [`ReadsClock`]。
    type Reads;
}

/// parse 阶段：把 CSS 块或内联文本解析成已编译样式表（不读主题与环境）。
pub struct Parse;

/// compose 阶段：把部件配方、调用方 class、作用域表与 inline 声明按原点分层并驻留。
pub struct Compose;

/// resolve 阶段：读主题、事实、继承与环境，产出定点计算样式。
pub struct Resolve;

/// animate 阶段：按时钟在相邻两个计算样式之间插值。
pub struct Animate;

impl sealed::Sealed for Parse {}
impl sealed::Sealed for Compose {}
impl sealed::Sealed for Resolve {}
impl sealed::Sealed for Animate {}

impl Stage for Parse {
    type Input<'a> = ParseInput<'a>;
    type Output = Result<CompiledSheet, SheetParseError>;
    type Reads = ReadsNothing;
}

impl Stage for Compose {
    type Input<'a> = ComposeInput;
    type Output = Result<StyleSet, StyleSetInternError>;
    type Reads = ReadsNothing;
}

impl Stage for Resolve {
    type Input<'a> = ResolveInput<'a>;
    type Output = Result<ComputedStyle, ResolveError>;
    type Reads = ReadsThemeAndEnvironment;
}

impl Stage for Animate {
    type Input<'a> = AnimateInput<'a>;
    type Output = ComputedStyle;
    type Reads = ReadsClock;
}

/// parse 阶段的输入：class 字符串、`style` 文本或 `css!` 块。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseInput<'a> {
    /// 一个 class 属性里的 token（由 `zenui-tailwind` 前端下沉，不在 `zenui-style` 内直接展开）。
    ClassTokens(&'a [&'a str]),
    /// `style="…"` 的 CSS 声明文本。
    StyleText(&'a str),
    /// `css!` 块的 CSS 文本。
    ScopeText(&'a str),
}

impl Parse {
    /// 按给定 [`CapabilityMatrix`] 执行 parse 阶段，将 CSS 文本解析为 [`CompiledSheet`]。
    ///
    /// # Errors
    ///
    /// 语法非法、规则被能力矩阵拒绝或传入了应由前端处理的 `ClassTokens` 时返回 [`SheetParseError`]。
    pub fn run(
        input: ParseInput<'_>,
        matrix: CapabilityMatrix,
    ) -> Result<CompiledSheet, SheetParseError> {
        match input {
            #[cfg(feature = "runtime-css")]
            ParseInput::ScopeText(css) => CompiledSheet::parse_css(css, matrix),
            #[cfg(not(feature = "runtime-css"))]
            ParseInput::ScopeText(_) => Err(SheetParseError::UnsupportedInput(
                "parsing CSS stylesheets requires the `runtime-css` feature",
            )),
            ParseInput::StyleText(inline) => {
                #[cfg(not(feature = "runtime-css"))]
                if matrix.profile() != CapabilityProfile::Current {
                    return Err(SheetParseError::UnsupportedInput(
                        "parsing FULL_CASCADE inline style sheets requires the `runtime-css` feature",
                    ));
                }
                sheet::parse_inline_as_scope_sheet(inline, matrix)
            }
            ParseInput::ClassTokens(_) => Err(SheetParseError::UnsupportedInput(
                "class tokens must be lowered by zenui-tailwind before entering zenui-style",
            )),
        }
    }
}

/// inline 原点的一条统一级联声明（天然携带 `!important` 标记）。
#[derive(Clone, Copy, Debug)]
pub struct InlineDecl {
    decl: Decl,
    /// 已在构造入口通过 [`CapabilityMatrix::CURRENT`] 校验（`PartialEq`/`Eq`/`Hash` 忽略此位）。
    checked_current: bool,
    /// 缓存的可选渲染能力位掩码（`u8::MAX` 为未缓存哨兵，仅 `const fn from_decl` 留待按需计算；`PartialEq`/`Eq`/`Hash` 忽略此字段）。
    required_caps: u8,
}

impl PartialEq for InlineDecl {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.decl == other.decl
    }
}

impl Eq for InlineDecl {}

impl std::hash::Hash for InlineDecl {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.decl.hash(state);
    }
}

impl InlineDecl {
    /// 构造一条统一级联 [`Decl`] 形态的 inline 声明。
    pub const fn from_decl(decl: Decl) -> Self {
        Self {
            decl,
            checked_current: false,
            required_caps: u8::MAX,
        }
    }

    fn from_checked_decl(decl: Decl, checked_current: bool) -> Self {
        Self {
            decl,
            checked_current,
            required_caps: caps::required_caps_for_decl(decl).bits() as u8,
        }
    }

    pub(crate) fn from_decoded_decl(decl: Decl, checked_current: bool) -> Self {
        Self::from_checked_decl(decl, checked_current)
    }

    pub(crate) fn from_checked_current_decl(decl: Decl) -> Self {
        Self::from_checked_decl(decl, true)
    }

    #[inline]
    pub(crate) const fn is_checked_current(self) -> bool {
        self.checked_current
    }

    /// 返回本内联声明依赖的可选渲染引擎能力位掩码（非 `const` 构造路径 O(1) 读取缓存）。
    #[inline]
    pub fn required_caps(self) -> CapabilityFlags {
        if self.required_caps != u8::MAX {
            CapabilityFlags(u32::from(self.required_caps))
        } else {
            caps::required_caps_for_decl(self.decl)
        }
    }

    /// 解析 `style="…"` 内联 CSS 文本并按能力矩阵校验，产出带 `!important` 的 [`InlineDecl`] 列表。
    ///
    /// # Errors
    ///
    /// 声明语法错误、属性或值被能力矩阵拒绝或值池满时返回 [`SheetParseError`]。
    pub fn parse_css(input: &str, matrix: CapabilityMatrix) -> Result<Vec<Self>, SheetParseError> {
        let checked = matrix.profile() == CapabilityProfile::Current;
        Ok(sheet::parse_inline_decls(input, matrix)?
            .into_iter()
            .map(|decl| Self::from_checked_decl(decl, checked))
            .collect())
    }

    /// 解析单属性 `style:<prop>` / `style:--<var>` 的值并按能力矩阵校验。
    ///
    /// 拒绝顶层 `;` 与多声明偷渡，确保单个属性通道只能产生该属性自身的声明（含合法速记展开）。
    /// 空/纯空白值返回空列表。
    ///
    /// # Errors
    ///
    /// 属性名非法、值含顶层 `;` 或未闭合分组、属性/值被能力矩阵拒绝或值池满时返回 [`SheetParseError`]。
    pub fn parse_single_property(
        property: &str,
        value: &str,
        matrix: CapabilityMatrix,
    ) -> Result<Vec<Self>, SheetParseError> {
        let checked = matrix.profile() == CapabilityProfile::Current;
        Ok(sheet::parse_single_property_decls(property, value, matrix)?
            .into_iter()
            .map(|decl| Self::from_checked_decl(decl, checked))
            .collect())
    }

    /// 直接由强类型 [`crate::Length`] 构造并校验单属性内联声明（跳过字符串格式化与 CSS 词法解析）。
    ///
    /// # Errors
    ///
    /// 属性名非法、属性值被能力矩阵拒绝或驻留池容量耗尽时返回 [`SheetParseError`]。
    pub fn from_typed_length(
        property: &str,
        value: crate::Length,
        matrix: CapabilityMatrix,
    ) -> Result<Vec<Self>, SheetParseError> {
        typed_inline::from_typed_length_inner(property, value, matrix)
    }

    /// 直接由强类型 [`crate::Color`] 构造并校验单属性内联声明（跳过字符串格式化与 CSS 词法解析）。
    ///
    /// # Errors
    ///
    /// 属性名非法、属性值被能力矩阵拒绝或驻留池容量耗尽时返回 [`SheetParseError`]。
    pub fn from_typed_color(
        property: &str,
        value: crate::Color,
        matrix: CapabilityMatrix,
    ) -> Result<Vec<Self>, SheetParseError> {
        typed_inline::from_typed_color_inner(property, value, matrix)
    }

    /// 直接由强类型 [`crate::Opacity`] 构造并校验单属性内联声明（跳过字符串格式化与 CSS 词法解析）。
    ///
    /// # Errors
    ///
    /// 属性名非法、属性值被能力矩阵拒绝或驻留池容量耗尽时返回 [`SheetParseError`]。
    pub fn from_typed_opacity(
        property: &str,
        value: crate::Opacity,
        matrix: CapabilityMatrix,
    ) -> Result<Vec<Self>, SheetParseError> {
        typed_inline::from_typed_opacity_inner(property, value, matrix)
    }

    /// 供 `view!` 宏静态 `style="…"` 字面量使用的零 panic 懒缓存解析入口：首次成功时驻留于
    /// 调用点静态 [`OnceLock`]，后续挂载零锁借用，错误不污染缓存。
    ///
    /// 调用方须保证同一 `cache` 始终绑定固定不变的 `(input, matrix)` 组合（`view!` 宏为每处字面量
    /// 独立生成静态 `OnceLock`）。
    ///
    /// # Errors
    ///
    /// 声明语法错误、属性或值被能力矩阵拒绝或全局池满时返回 [`SheetParseError`]。
    pub fn parse_css_cached(
        cache: &'static OnceLock<Box<[Self]>>,
        input: &str,
        matrix: CapabilityMatrix,
    ) -> Result<&'static [Self], SheetParseError> {
        if let Some(decls) = cache.get() {
            return Ok(decls);
        }
        let parsed = Self::parse_css(input, matrix)?.into_boxed_slice();
        Ok(cache.get_or_init(|| parsed))
    }

    /// 供 `view!` 宏静态 `style="…"` 字面量使用的 `CURRENT` 二进制载荷懒水合入口：
    /// 首次成功时强制核验 `checked_current == true` 与 Phase 1 `CapabilityMatrix::CURRENT` 门禁，
    /// 随后原子水合 `ZCI1` 载荷并驻留于调用点静态 [`OnceLock`]，后续挂载零锁借用，错误不污染缓存。
    ///
    /// # Errors
    ///
    /// 载荷格式/ABI 校验失败、缺失 `checked_current` 标志、未通过 `CURRENT` 门禁或全局驻留池满时返回 [`SheetParseError`]。
    #[cfg(feature = "runtime-css")]
    pub fn from_compiled_blob_cached(
        cache: &'static OnceLock<Box<[Self]>>,
        blob: &'static [u8],
    ) -> Result<&'static [Self], SheetParseError> {
        if let Some(decls) = cache.get() {
            return Ok(decls);
        }
        let decoded = blob_decode::decode_inline_decls_checked(blob, true)?.into_boxed_slice();
        Ok(cache.get_or_init(|| decoded))
    }

    /// 供 `view!` 宏静态 `style="…"` 字面量使用的类型化静态 IR（[`static_ir::StaticInlineDecls`]）
    /// 零解析懒水合入口：首次成功时原子水合并驻留于调用点静态 [`OnceLock`]，后续零锁借用，错误不污染缓存。
    ///
    /// # Errors
    ///
    /// 静态 IR 结构校验、能力核验或全局驻留池满时返回 [`SheetParseError`]。
    #[doc(hidden)]
    pub fn from_static_decls_cached(
        cache: &'static OnceLock<Box<[Self]>>,
        inline: &'static static_ir::StaticInlineDecls,
    ) -> Result<&'static [Self], SheetParseError> {
        if let Some(decls) = cache.get() {
            return Ok(decls);
        }
        let decoded = static_ir_hydrate::hydrate_static_inline_decls(inline)?.into_boxed_slice();
        Ok(cache.get_or_init(|| decoded))
    }

    /// 是否携带 `!important`。
    pub const fn important(self) -> bool {
        self.decl.important
    }

    /// 返回修改 `!important` 标志后的副本。
    #[must_use]
    pub const fn with_important(mut self, important: bool) -> Self {
        self.decl.important = important;
        self
    }

    /// 返回底层统一级联 [`Decl`]。
    pub const fn decl(self) -> Decl {
        self.decl
    }

    /// 返回底层统一级联 [`Decl`]（便捷访问器）。
    pub const fn as_decl(self) -> Option<Decl> {
        Some(self.decl)
    }
}

/// compose 阶段的输入：基底表、部件配方、调用方 class、作用域表与 inline 声明。
///
/// 各来源分别落入对应原点，compose 只分层与去重，不合并声明。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposeInput {
    // 绝大多数节点不携带自定义 `base` 表，用 `Option<Box<Vec<_>>>` 保持内联尺寸紧凑且空态零分配。
    #[allow(clippy::box_collection)]
    base: Option<Box<Vec<SheetRef>>>,
    recipe: Vec<SheetRef>,
    scope: Vec<SheetRef>,
    caller: Vec<SheetRef>,
    inline: Vec<InlineDecl>,
}

impl ComposeInput {
    /// 没有任何输入；等价于 [`StyleSet::EMPTY`] 的内容。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一张 `base` 原点样式表（例如元素种类基底或 preflight 子集）。
    #[must_use]
    pub fn with_base(mut self, sheet: &'static Sheet) -> Self {
        self.base
            .get_or_insert_with(|| Box::new(Vec::new()))
            .push(SheetRef::new(sheet));
        self
    }

    /// 追加一张部件配方；它落在 components 原点。
    #[must_use]
    pub fn with_recipe(mut self, sheet: &'static Sheet) -> Self {
        self.recipe.push(SheetRef::new(sheet));
        self
    }

    /// 追加一张作用域表；它落在 components 原点、配方之后。
    #[must_use]
    pub fn with_scope(mut self, sheet: &'static Sheet) -> Self {
        self.scope.push(SheetRef::new(sheet));
        self
    }

    /// 追加一张调用方 class 表；它落在 utilities 原点。
    #[must_use]
    pub fn with_caller(mut self, sheet: &'static Sheet) -> Self {
        self.caller.push(SheetRef::new(sheet));
        self
    }

    /// 追加一条 inline 声明。
    #[must_use]
    pub fn with_inline(mut self, declaration: InlineDecl) -> Self {
        self.inline.push(declaration);
        self
    }

    /// 批量追加 inline 声明。
    #[must_use]
    pub fn with_inline_decls(mut self, declarations: impl IntoIterator<Item = InlineDecl>) -> Self {
        self.inline.extend(declarations);
        self
    }

    /// 追加一张 `base` 原点样式表。
    pub fn push_base(&mut self, sheet: SheetRef) {
        self.base
            .get_or_insert_with(|| Box::new(Vec::new()))
            .push(sheet);
    }

    /// 追加一张部件配方；`PartContext` 合并时把部件配方放进 components 原点。
    pub fn push_recipe(&mut self, sheet: SheetRef) {
        self.recipe.push(sheet);
    }

    /// 在已有部件配方之前按顺序前置一批配方（保留 `base`/`scope`/`caller`/`inline`）。
    pub fn prepend_recipes(&mut self, sheets: impl IntoIterator<Item = SheetRef>) {
        self.recipe.splice(0..0, sheets);
    }

    /// 追加一张作用域表；作用域传播用它给已建好的元素补上外层作用域。
    pub fn push_scope(&mut self, sheet: SheetRef) {
        self.scope.push(sheet);
    }

    /// 追加一张调用方 class 表。
    pub fn push_caller(&mut self, sheet: SheetRef) {
        self.caller.push(sheet);
    }

    /// 在已有调用方 class 表之前按顺序前置一批表（保留其余层）。
    pub fn prepend_callers(&mut self, sheets: impl IntoIterator<Item = SheetRef>) {
        self.caller.splice(0..0, sheets);
    }

    /// 在指定位置插入一张调用方 class 表（越界时钳位至末尾），用于保持组件根动态 class
    /// 位于父级调用方静态 class 之前的级联层序。
    pub fn insert_caller(&mut self, index: usize, sheet: SheetRef) {
        let pos = index.min(self.caller.len());
        self.caller.insert(pos, sheet);
    }

    /// 当前已记录的调用方 class 表数量。
    pub fn callers_len(&self) -> usize {
        self.caller.len()
    }

    /// 追加一条静态 inline 声明。
    pub fn push_inline(&mut self, declaration: InlineDecl) {
        self.inline.push(declaration);
    }

    /// 在已有静态 inline 声明之前按顺序前置一批声明（保留其余层）。
    pub fn prepend_inline(&mut self, declarations: impl IntoIterator<Item = InlineDecl>) {
        self.inline.splice(0..0, declarations);
    }

    /// 取出并清空静态 inline 声明列表，用于动态前置内联样式需要与元素静态内联声明保持顺序的场景。
    pub fn take_inline(&mut self) -> Vec<InlineDecl> {
        std::mem::take(&mut self.inline)
    }

    /// base 原点样式表，按追加顺序。
    pub fn bases(&self) -> &[SheetRef] {
        self.base.as_deref().map_or(&[], Vec::as_slice)
    }

    /// 部件配方，按追加顺序。
    pub fn recipes(&self) -> &[SheetRef] {
        &self.recipe
    }

    /// 作用域表，按追加顺序。
    pub fn scopes(&self) -> &[SheetRef] {
        &self.scope
    }

    /// 调用方 class 表，按追加顺序。
    pub fn callers(&self) -> &[SheetRef] {
        &self.caller
    }

    /// inline 声明，按追加顺序。
    pub fn inline(&self) -> &[InlineDecl] {
        &self.inline
    }

    /// 按原点分层：base 进 base，配方与作用域表进 components，调用方 class 进 utilities，
    /// inline 声明进 inline。
    pub fn into_parts(self) -> StyleSetParts {
        let Self {
            base,
            recipe,
            scope,
            caller,
            inline,
        } = self;
        StyleSetParts {
            base: base.map_or_else(Vec::new, |b| *b),
            components: recipe.into_iter().chain(scope).collect(),
            utilities: caller,
            inline,
        }
    }
}

impl Compose {
    /// 按原点分层并在有界驻留表中驻留为 [`StyleSet`]（容量耗尽时返回错误，不 panic）。
    ///
    /// # Errors
    ///
    /// 全局 [`StyleSet`] 驻留表达到 [`MAX_INTERNED_STYLE_SETS`] 上限时返回 [`StyleSetInternError`]。
    pub fn run(input: ComposeInput) -> Result<StyleSet, StyleSetInternError> {
        StyleSet::try_intern(input.into_parts())
    }
}

/// [`StyleSet`] 的内容：按原点分层的有序 sheet 列表加 inline 声明。
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct StyleSetParts {
    base: Vec<SheetRef>,
    components: Vec<SheetRef>,
    utilities: Vec<SheetRef>,
    inline: Vec<InlineDecl>,
}

impl StyleSetParts {
    /// 没有任何 sheet 与声明。
    pub fn new() -> Self {
        Self::default()
    }

    /// base 原点的 sheet。
    pub fn base(&self) -> &[SheetRef] {
        &self.base
    }

    /// components 原点的 sheet：部件配方在前，作用域表在后。
    pub fn components(&self) -> &[SheetRef] {
        &self.components
    }

    /// utilities 原点的 sheet。
    pub fn utilities(&self) -> &[SheetRef] {
        &self.utilities
    }

    /// inline 原点的声明。
    pub fn inline(&self) -> &[InlineDecl] {
        &self.inline
    }

    /// 是否没有任何 sheet 与声明。
    pub fn is_empty(&self) -> bool {
        self.base.is_empty()
            && self.components.is_empty()
            && self.utilities.is_empty()
            && self.inline.is_empty()
    }

    /// 每个原点内按末次出现去重（保持级联「后者胜」覆盖顺序，如 `[A, B, A]` 归约为 `[B, A]`，
    /// 并遵循 [`SheetRef`] 的规范空表身份等价性）；inline 声明不去重。
    fn normalized(self) -> Self {
        fn dedup_keep_last(sheets: Vec<SheetRef>) -> Vec<SheetRef> {
            let mut seen: std::collections::HashSet<usize> =
                std::collections::HashSet::with_capacity(sheets.len());
            let mut out: Vec<SheetRef> = Vec::with_capacity(sheets.len());
            for sheet in sheets.into_iter().rev() {
                if seen.insert(sheet.canonical_ptr() as usize) {
                    out.push(sheet);
                }
            }
            out.reverse();
            out
        }
        Self {
            base: dedup_keep_last(self.base),
            components: dedup_keep_last(self.components),
            utilities: dedup_keep_last(self.utilities),
            inline: self.inline,
        }
    }
}

/// 规范化驻留的样式集句柄：呈现快照只携带它，不携带解析后的样式。
///
/// 内容相同的 [`StyleSetParts`] 得到同一个句柄，`Eq` 按句柄比较。
/// resolve 阶段通过 [`StyleSet::with_parts`] 或 [`StyleSet::parts_arc`] 按借用访问内容，
/// 不逐节点克隆 `Vec`。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct StyleSet(u32);

impl StyleSet {
    /// 没有任何 sheet 与声明的样式集。
    pub const EMPTY: Self = Self(0);

    /// 规范化并在有界表内驻留内容，返回句柄；容量耗尽或输入携带无效载荷哨兵时返回错误而不 panic。
    ///
    /// # Errors
    ///
    /// - 输入包含无效编译载荷哨兵表时返回 [`StyleSetInternError::InvalidCompiledBlob`]；
    /// - 输入包含因 class token 池满载而标记的溢出哨兵表时返回 [`StyleSetInternError::ClassSheetCapacity`]；
    /// - 全局表达到 [`MAX_INTERNED_STYLE_SETS`] 上限时返回 [`StyleSetInternError::Capacity`]。
    pub fn try_intern(parts: StyleSetParts) -> Result<Self, StyleSetInternError> {
        for sheet in parts
            .base
            .iter()
            .chain(parts.components.iter())
            .chain(parts.utilities.iter())
        {
            if sheet.sheet().is_invalid_compiled_blob() {
                return Err(StyleSetInternError::InvalidCompiledBlob);
            }
            if sheet.sheet().is_capacity_exceeded() {
                return Err(StyleSetInternError::ClassSheetCapacity {
                    limit: MAX_INTERNED_CLASS_SHEETS,
                });
            }
        }
        let parts = parts.normalized();
        {
            let registry = registry_read();
            if let Some(&id) = registry.ids.get(&parts) {
                return Ok(Self(id));
            }
            if registry.len >= MAX_INTERNED_STYLE_SETS {
                return Err(StyleSetInternError::Capacity {
                    limit: MAX_INTERNED_STYLE_SETS,
                });
            }
        }
        let mut registry = registry_write();
        if let Some(&id) = registry.ids.get(&parts) {
            return Ok(Self(id));
        }
        if registry.len >= MAX_INTERNED_STYLE_SETS {
            return Err(StyleSetInternError::Capacity {
                limit: MAX_INTERNED_STYLE_SETS,
            });
        }
        let arc = Arc::new(parts);
        let id = registry.len as u32;
        STYLE_SET_SLAB.set(
            id as usize,
            StyleSetSlot {
                parts: Arc::clone(&arc),
                cached_required_caps: AtomicU32::new(u32::MAX),
            },
        );
        registry.len += 1;
        registry.ids.insert(arc, id);
        Ok(Self(id))
    }

    #[inline]
    fn slot_ref(self) -> &'static StyleSetSlot {
        if self.0 == 0 {
            return empty_style_set_slot();
        }
        STYLE_SET_SLAB
            .get(self.0 as usize)
            .unwrap_or_else(|| empty_style_set_slot())
    }

    /// 无锁只读借用句柄指向的 [`StyleSetParts`]（零锁、零 `Arc` 计数抖动、零 `Vec` 克隆）。
    #[inline]
    pub fn parts_ref(self) -> &'static StyleSetParts {
        self.slot_ref().parts.as_ref()
    }

    #[inline]
    fn parts_arc_ref(self) -> &'static Arc<StyleSetParts> {
        &self.slot_ref().parts
    }

    /// 计算并返回本样式集（含全部 `base`/`components`/`utilities` 表与静态 `inline` 声明）
    /// 依赖的可选渲染引擎能力位掩码；首次全表水合成功后按 [`StyleSet`] 原子缓存，后续 O(1) 读取。
    ///
    /// # Errors
    ///
    /// 任意延迟编译样式表水合失败时返回 [`SheetParseError`]。
    #[inline]
    pub fn try_required_caps(self) -> Result<CapabilityFlags, SheetParseError> {
        if self.is_empty() {
            return Ok(CapabilityFlags::NONE);
        }
        let slot = self.slot_ref();
        let cached = slot.cached_required_caps.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Ok(CapabilityFlags(cached));
        }
        let mut caps = CapabilityFlags::NONE;
        for sheet in slot
            .parts
            .base()
            .iter()
            .chain(slot.parts.components())
            .chain(slot.parts.utilities())
        {
            if let Some(compiled) = sheet.sheet().try_compiled_ref()? {
                caps = caps.union(compiled.required_caps());
            }
        }
        for &decl in slot.parts.inline() {
            caps = caps.union(decl.required_caps());
        }
        slot.cached_required_caps
            .store(caps.bits(), Ordering::Release);
        Ok(caps)
    }

    /// 借用访问句柄指向的 [`StyleSetParts`]（无锁、零 `Vec` 克隆、零引用计数抖动）。
    #[inline]
    pub fn with_parts<R>(self, f: impl FnOnce(&StyleSetParts) -> R) -> R {
        f(self.parts_ref())
    }

    /// 返回共享所有权的 `Arc<StyleSetParts>`（读路径无锁，只增引用计数，不克隆底层表）。
    #[inline]
    pub fn parts_arc(self) -> Arc<StyleSetParts> {
        Arc::clone(self.parts_arc_ref())
    }

    /// 克隆一份 [`StyleSetParts`] 副本（仅调试与兼容断言使用；热路径应使用 [`Self::with_parts`]）。
    pub fn parts(self) -> StyleSetParts {
        self.parts_ref().clone()
    }

    /// 是否等于 [`StyleSet::EMPTY`]。
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 按原点顺序遍历本样式集引用的全部已编译样式表，第二参数标记该表是否位于可向后代传播的作用域层
    /// （`components` / `utilities` 为 `true`，`base` 为 `false`）。
    ///
    /// # Errors
    ///
    /// 任意 `scope_css` 懒编译失败时返回 [`SheetParseError`]。
    pub fn try_for_each_compiled_sheet(
        self,
        mut visit: impl FnMut(&CompiledSheet, bool),
    ) -> Result<(), SheetParseError> {
        if self.is_empty() {
            return Ok(());
        }
        self.with_parts(|parts| {
            for sheet in parts.base() {
                if let Some(compiled) = sheet.sheet().try_compiled_ref()? {
                    visit(compiled, false);
                }
            }
            for sheet in parts.components().iter().chain(parts.utilities()) {
                if let Some(compiled) = sheet.sheet().try_compiled_ref()? {
                    visit(compiled, true);
                }
            }
            Ok(())
        })
    }

    /// 检查样式集是否包含至少一张含 `@container` 条件规则的已编译样式表，并显式暴露
    /// `scope_css` 懒编译失败。
    ///
    /// # Errors
    ///
    /// 任意 `scope_css` 样式表懒编译失败时返回 [`SheetParseError`]。
    pub fn try_has_container_queries(self) -> Result<bool, SheetParseError> {
        if self.is_empty() {
            return Ok(false);
        }
        self.with_parts(|parts| {
            for sheet in parts
                .base()
                .iter()
                .chain(parts.components())
                .chain(parts.utilities())
            {
                if let Some(compiled) = sheet.sheet().try_compiled_ref()?
                    && compiled.has_container_queries()
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// 是否包含至少一张含 `@container` 条件规则的已编译样式表（若懒编译失败则保守返回 `true`，
    /// 由随后 `Resolve` 返回显式 [`ResolveError::SheetCompile`]）。
    pub fn has_container_queries(self) -> bool {
        self.try_has_container_queries().unwrap_or(true)
    }

    /// 以真实选择器匹配器与非容器外层条件（`@media`/`@supports`/`@starting-style`）判定样式集自身
    /// 是否存在命中当前节点的 `@container` 规则，并显式暴露 `scope_css` 懒编译失败。
    ///
    /// # Errors
    ///
    /// 按层顺序扫描并在首个命中 `@container` 规则的样式表处短路返回 `Ok(true)`；
    /// 若在短路前遇到 `scope_css` 懒编译失败则返回 [`SheetParseError`]。
    pub fn try_matches_container_query(
        self,
        facts: &Facts,
        env: &Environment,
    ) -> Result<bool, SheetParseError> {
        if self.is_empty() {
            return Ok(false);
        }
        self.with_parts(|parts| {
            for sheet in parts
                .base()
                .iter()
                .chain(parts.components())
                .chain(parts.utilities())
            {
                if let Some(compiled) = sheet.sheet().try_compiled_ref()?
                    && compiled.matches_container_query(facts, env)
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// 样式集自身是否存在命中当前节点的 `@container` 规则（懒编译失败时保守返回 `true`，
    /// 与 [`Self::has_container_queries`] 一致）。
    pub fn matches_container_query(self, facts: &Facts, env: &Environment) -> bool {
        self.try_matches_container_query(facts, env).unwrap_or(true)
    }

    /// 检查样式集是否声明了兄弟关系选择器（`+`/`~`/`peer-*`/`:has(+)`/`:has(~)`），
    /// 并显式暴露 `scope_css` 懒编译失败。
    ///
    /// # Errors
    ///
    /// 任意 `scope_css` 样式表懒编译失败时返回 [`SheetParseError`]。
    pub fn try_has_sibling_relation_selectors(self) -> Result<bool, SheetParseError> {
        if self.is_empty() {
            return Ok(false);
        }
        self.with_parts(|parts| {
            for sheet in parts
                .base()
                .iter()
                .chain(parts.components())
                .chain(parts.utilities())
            {
                if let Some(compiled) = sheet.sheet().try_compiled_ref()?
                    && compiled.has_sibling_relation_selectors()
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    /// 检查样式集是否声明了兄弟关系选择器（懒编译失败时返回 `false`，由后续 `Resolve` 显式报错）。
    pub fn has_sibling_relation_selectors(self) -> bool {
        self.try_has_sibling_relation_selectors().unwrap_or(false)
    }

    /// 按节点静态事实计算样式集对该节点的有效 [`RelationDeps`]（共享 `css!` 作用域表按主体静态过滤剪枝）。
    ///
    /// # Errors
    ///
    /// 任意 `scope_css` 样式表懒编译失败时返回 [`SheetParseError`]。
    pub fn try_effective_deps_for_node(
        self,
        node: &NodeFacts,
    ) -> Result<RelationDeps, SheetParseError> {
        if self.is_empty() {
            return Ok(RelationDeps::default());
        }
        self.with_parts(|parts| {
            let mut deps = RelationDeps::default();
            for sheet in parts
                .base()
                .iter()
                .chain(parts.components())
                .chain(parts.utilities())
            {
                if let Some(compiled) = sheet.sheet().try_compiled_ref()? {
                    deps.union_with(&compiled.effective_deps_for_node(node));
                }
            }
            Ok(deps)
        })
    }

    /// 按树内节点及其惰性排序 class 索引计算样式集的有效 [`RelationDeps`]。
    ///
    /// # Errors
    ///
    /// 任意 `scope_css` 样式表懒编译失败时返回 [`SheetParseError`]。
    pub fn try_effective_deps_for_tree_node(
        self,
        tree: &ElementTree,
        node_id: NodeId,
    ) -> Result<RelationDeps, SheetParseError> {
        if self.is_empty() {
            return Ok(RelationDeps::default());
        }
        let Some(node) = tree.node(node_id) else {
            return Ok(RelationDeps::default());
        };
        let class_idx = tree.tree_index().class_index(node_id);
        self.with_parts(|parts| {
            let mut deps = RelationDeps::default();
            for sheet in parts
                .base()
                .iter()
                .chain(parts.components())
                .chain(parts.utilities())
            {
                if let Some(compiled) = sheet.sheet().try_compiled_ref()? {
                    deps.union_with(
                        &compiled.effective_deps_for_node_with_index(node, class_idx, false),
                    );
                }
            }
            Ok(deps)
        })
    }

    /// 按树内节点及其惰性排序 class 索引计算样式集（含祖先传播的后代组件/工具类表）的有效 [`RelationDeps`]。
    ///
    /// # Errors
    ///
    /// 任意 `scope_css` 样式表懒编译失败时返回 [`SheetParseError`]。
    pub fn try_effective_deps_for_tree_node_with_ancestors(
        self,
        ancestor_components: &[SheetRef],
        ancestor_utilities: &[SheetRef],
        tree: &ElementTree,
        node_id: NodeId,
    ) -> Result<RelationDeps, SheetParseError> {
        let mut deps = self.try_effective_deps_for_tree_node(tree, node_id)?;
        if ancestor_components.is_empty() && ancestor_utilities.is_empty() {
            return Ok(deps);
        }
        let Some(node) = tree.node(node_id) else {
            return Ok(deps);
        };
        let class_idx = tree.tree_index().class_index(node_id);
        for sheet in ancestor_components.iter().chain(ancestor_utilities.iter()) {
            if let Some(compiled) = sheet.sheet().try_compiled_ref()? {
                deps.union_with(
                    &compiled.effective_deps_for_node_with_index(node, class_idx, true),
                );
            }
        }
        Ok(deps)
    }

    /// 收集本样式集 `components` 原点中包含后代/子元素规则（如 `[&_icon]:*`、`*:*`、`**:*`）的表引用；
    /// 常规节点返回空 `Vec`（零堆分配）。
    pub fn descendant_component_sheets(self) -> Vec<SheetRef> {
        if self.is_empty() {
            return Vec::new();
        }
        self.with_parts(|parts| {
            let mut out = Vec::new();
            for &sheet in parts.components() {
                if sheet
                    .sheet()
                    .try_compiled_ref()
                    .ok()
                    .flatten()
                    .is_some_and(CompiledSheet::targets_descendants)
                {
                    out.push(sheet);
                }
            }
            out
        })
    }

    /// 收集本样式集 `utilities` 原点中包含后代/子元素规则（如 `space-x-*`、`*:*`、`**:*`）的表引用；
    /// 常规节点返回空 `Vec`（零堆分配）。
    pub fn descendant_utility_sheets(self) -> Vec<SheetRef> {
        if self.is_empty() {
            return Vec::new();
        }
        self.with_parts(|parts| {
            let mut out = Vec::new();
            for &sheet in parts.utilities() {
                if sheet
                    .sheet()
                    .try_compiled_ref()
                    .ok()
                    .flatten()
                    .is_some_and(CompiledSheet::targets_descendants)
                {
                    out.push(sheet);
                }
            }
            out
        })
    }

    /// 是否包含至少一张已编译规则表（`base` / `components` / `utilities`，不含静态 inline 声明）。
    pub fn has_compiled_sheets(self) -> bool {
        if self.is_empty() {
            return false;
        }
        self.with_parts(|parts| {
            parts
                .base()
                .iter()
                .chain(parts.components())
                .chain(parts.utilities())
                .any(|s| s.sheet().is_compiled())
        })
    }

    /// 是否包含至少一条原始 CSS 静态 inline 声明（`style="..."`，区别于旧类型化 `style:*`）。
    pub fn has_raw_inline_decls(self) -> bool {
        if self.is_empty() {
            return false;
        }
        self.with_parts(|parts| parts.inline().iter().any(|decl| decl.as_decl().is_some()))
    }

    /// 是否包含至少一张已编译规则表（含 `scope_css` / 编译 class 表）或静态 inline 声明。
    pub fn has_compiled_cascade(self) -> bool {
        if self.is_empty() {
            return false;
        }
        self.with_parts(|parts| {
            !parts.inline().is_empty()
                || parts
                    .base()
                    .iter()
                    .chain(parts.components())
                    .chain(parts.utilities())
                    .any(|s| s.sheet().is_compiled())
        })
    }
}

impl fmt::Debug for StyleSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "StyleSet({})", self.0)
    }
}

struct Registry {
    ids: HashMap<Arc<StyleSetParts>, u32>,
    len: usize,
}

struct StyleSetSlot {
    parts: Arc<StyleSetParts>,
    cached_required_caps: AtomicU32,
}

const _: () = assert!(256 * 256 == MAX_INTERNED_STYLE_SETS);
static EMPTY_STYLE_SET_SLOT: OnceLock<StyleSetSlot> = OnceLock::new();
static STYLE_SET_SLAB: ChunkedSlab<StyleSetSlot, 256, 256> = ChunkedSlab::new();
static REGISTRY: OnceLock<RwLock<Registry>> = OnceLock::new();

fn empty_style_set_slot() -> &'static StyleSetSlot {
    EMPTY_STYLE_SET_SLOT.get_or_init(|| StyleSetSlot {
        parts: Arc::new(StyleSetParts::new()),
        cached_required_caps: AtomicU32::new(0),
    })
}

fn registry_lock() -> &'static RwLock<Registry> {
    REGISTRY.get_or_init(|| {
        let empty = Arc::clone(&empty_style_set_slot().parts);
        RwLock::new(Registry {
            ids: HashMap::from([(empty, 0)]),
            len: 1,
        })
    })
}

fn registry_read() -> std::sync::RwLockReadGuard<'static, Registry> {
    registry_lock()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
}

fn registry_write() -> std::sync::RwLockWriteGuard<'static, Registry> {
    registry_lock()
        .write()
        .unwrap_or_else(PoisonError::into_inner)
}

/// 主题代数；变化时引擎全量重解析并重排 sheet。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThemeGeneration(u64);

impl ThemeGeneration {
    /// 初始代数。
    pub const INITIAL: Self = Self(0);

    /// 指定代数。
    pub const fn new(generation: u64) -> Self {
        Self(generation)
    }

    /// 代数值。
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// 确定性时钟：animate 阶段唯一的时间输入。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Clock(u64);

impl Clock {
    /// 以毫秒计的时钟读数。
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// 时钟读数，毫秒。
    pub const fn millis(self) -> u64 {
        self.0
    }
}

/// resolve 阶段的输入：样式集、事实、继承、可选父计算样式、环境与主题代数。
#[derive(Debug)]
pub struct ResolveInput<'a> {
    style_set: StyleSet,
    facts: &'a Facts,
    inherited: &'a Inherited,
    parent_style: Option<&'a ComputedStyle>,
    default_base: Option<&'a CompiledSheet>,
    default_components: Option<&'a CompiledSheet>,
    ancestor_components: &'a [SheetRef],
    ancestor_utilities: &'a [SheetRef],
    ephemeral_custom_props: &'a [(CustomPropId, &'a str)],
    environment: &'a Environment,
    theme: ThemeGeneration,
}

impl<'a> ResolveInput<'a> {
    /// 一次 resolve 的全部核心输入。
    pub const fn new(
        style_set: StyleSet,
        facts: &'a Facts,
        inherited: &'a Inherited,
        environment: &'a Environment,
        theme: ThemeGeneration,
    ) -> Self {
        Self {
            style_set,
            facts,
            inherited,
            parent_style: None,
            default_base: None,
            default_components: None,
            ancestor_components: &[],
            ancestor_utilities: &[],
            ephemeral_custom_props: &[],
            environment,
            theme,
        }
    }

    /// 附带父节点的完整 [`ComputedStyle`]，用于支持非继承属性上的显式 `inherit`（例如
    /// `border-color: inherit`、`text-decoration: inherit`）而不扩大 [`Inherited`] 比较面。
    #[must_use]
    pub const fn with_parent_style(mut self, parent: &'a ComputedStyle) -> Self {
        self.parent_style = Some(parent);
        self
    }

    /// 附带框架内置默认样式表：分别前置到 `Origin::Base`（preflight）与 `Origin::Components`（控件固有基底）
    /// 之前，可被任意作者规则按标准级联覆盖，并在 [`ResolveOutput::written_non_default`] 中与作者声明区分。
    #[must_use]
    pub const fn with_default_sheets(
        mut self,
        base: Option<&'a CompiledSheet>,
        components: Option<&'a CompiledSheet>,
    ) -> Self {
        self.default_base = base;
        self.default_components = components;
        self
    }

    /// 附带从祖先传播而来的后代/子元素组件表（如父级 `recipe!` 或 `PartContext::sheet` 中的 `[&_icon]:*`、`*:*`），
    /// 前置到本元素 `Origin::Components`（默认基底之后、本元素组件表之前），使子元素自身组件规则与工具类在同权重时胜出。
    #[must_use]
    pub const fn with_ancestor_components(mut self, components: &'a [SheetRef]) -> Self {
        self.ancestor_components = components;
        self
    }

    /// 附带从祖先传播而来的后代/子元素工具类表（如父级 `space-x-*`、`*:*`、`**:*`），
    /// 前置到本元素 `Origin::Utilities` 之前，使子元素自身工具类在同权重平手时胜出。
    #[must_use]
    pub const fn with_ancestor_utilities(mut self, utilities: &'a [SheetRef]) -> Self {
        self.ancestor_utilities = utilities;
        self
    }

    /// 附带逐帧临时自定义属性（如浮层放置回填的 `--anchor-width`、`--arrow-offset` 等）。
    ///
    /// 这些值直接按借用送入本次求值的自定义属性表并经 [`Inherited`] 向下继承，不进入
    /// 进程级 `VALUE_POOL` 驻留表，彻底避免高频动画/拖拽导致的全局池泄漏。
    #[must_use]
    pub const fn with_ephemeral_custom_props(
        mut self,
        props: &'a [(CustomPropId, &'a str)],
    ) -> Self {
        self.ephemeral_custom_props = props;
        self
    }

    /// 元素的样式集。
    pub const fn style_set(&self) -> StyleSet {
        self.style_set
    }

    /// 关系与状态事实。
    pub const fn facts(&self) -> &'a Facts {
        self.facts
    }

    /// 继承输入。
    pub const fn inherited(&self) -> &'a Inherited {
        self.inherited
    }

    /// 可选父节点完整计算样式。
    pub const fn parent_style(&self) -> Option<&'a ComputedStyle> {
        self.parent_style
    }

    /// 环境。
    pub const fn environment(&self) -> &'a Environment {
        self.environment
    }

    /// 主题代数。
    pub const fn theme(&self) -> ThemeGeneration {
        self.theme
    }
}

impl Resolve {
    /// 按 [`StyleSet`] 借用内容执行 resolve 阶段（零 `StyleSetParts` 与 `CompiledSheet` 克隆）。
    ///
    /// 仅参与级联的已编译 [`Sheet`]（含 `scope_css` 与编译 class 表）会被求值；
    /// 仅携带 token 占位而无编译规则的过渡态 [`Sheet`] 会被跳过。
    ///
    /// # Errors
    ///
    /// 严格主题模式下缺失主题 token、未登记字体族或求值超限时返回 [`ResolveError`]。
    pub fn run(input: ResolveInput<'_>) -> Result<ComputedStyle, ResolveError> {
        Ok(Self::run_with_written(input)?.style)
    }

    /// 按 [`StyleSet`] 借用内容执行 resolve 并附加写入属性掩码（可附带节点动态 inline 声明）。
    ///
    /// # Errors
    ///
    /// 同 [`Self::run`]。
    pub fn run_with_written(input: ResolveInput<'_>) -> Result<ResolveOutput, ResolveError> {
        Self::run_with_extra_inline(input, &[])
    }

    /// 按 [`StyleSet`] 借用内容并叠加节点动态 `inline` 声明（落于 `StyleSet` 静态 inline 之后）
    /// 执行 resolve，返回计算样式与写入属性掩码。
    ///
    /// # Errors
    ///
    /// 同 [`Self::run`]。
    pub fn run_with_extra_inline(
        input: ResolveInput<'_>,
        extra_inline: &[InlineDecl],
    ) -> Result<ResolveOutput, ResolveError> {
        Self::run_with_extra_inline_and_deps(input, extra_inline, None)
    }

    /// 在 [`Self::run_with_extra_inline`] 基础上附加 [`MatchDepRecorder`]，供保留场景引擎收集
    /// 多组合符链、`:nth-*`、复杂 `:has(...)` 与 `@container` 的精确反向依赖边。
    ///
    /// # Errors
    ///
    /// 同 [`Self::run`]。
    pub fn run_with_extra_inline_and_deps(
        input: ResolveInput<'_>,
        extra_inline: &[InlineDecl],
        dep_recorder: Option<&mut MatchDepRecorder>,
    ) -> Result<ResolveOutput, ResolveError> {
        input.style_set.with_parts(|parts| {
            let default_base_count = usize::from(input.default_base.is_some());
            let mut base_refs = StackSheetRefs::Empty;
            if let Some(sheet) = input.default_base {
                base_refs.push(sheet);
            }
            for s in parts.base() {
                if let Some(compiled) = s
                    .sheet()
                    .try_compiled_ref()
                    .map_err(ResolveError::SheetCompile)?
                {
                    base_refs.push(compiled);
                }
            }
            let default_comp_count = usize::from(input.default_components.is_some());
            let mut comp_refs = StackSheetRefs::Empty;
            if let Some(sheet) = input.default_components {
                comp_refs.push(sheet);
            }
            for s in input.ancestor_components {
                if let Some(compiled) = s
                    .sheet()
                    .try_compiled_ref()
                    .map_err(ResolveError::SheetCompile)?
                {
                    comp_refs.push(compiled);
                }
            }
            let ancestor_comp_count = comp_refs.len() - default_comp_count;
            for s in parts.components() {
                if let Some(compiled) = s
                    .sheet()
                    .try_compiled_ref()
                    .map_err(ResolveError::SheetCompile)?
                {
                    comp_refs.push(compiled);
                }
            }
            let mut util_refs = StackSheetRefs::Empty;
            for s in input.ancestor_utilities {
                if let Some(compiled) = s
                    .sheet()
                    .try_compiled_ref()
                    .map_err(ResolveError::SheetCompile)?
                {
                    util_refs.push(compiled);
                }
            }
            let ancestor_utility_count = util_refs.len();
            for s in parts.utilities() {
                if let Some(compiled) = s
                    .sheet()
                    .try_compiled_ref()
                    .map_err(ResolveError::SheetCompile)?
                {
                    util_refs.push(compiled);
                }
            }
            let combined_inline: std::borrow::Cow<'_, [InlineDecl]> = if extra_inline.is_empty() {
                std::borrow::Cow::Borrowed(parts.inline())
            } else if parts.inline().is_empty() {
                std::borrow::Cow::Borrowed(extra_inline)
            } else {
                let mut merged = Vec::with_capacity(parts.inline().len() + extra_inline.len());
                merged.extend_from_slice(parts.inline());
                merged.extend_from_slice(extra_inline);
                std::borrow::Cow::Owned(merged)
            };
            let layers = StyleLayers {
                base: base_refs.as_slice(),
                components: comp_refs.as_slice(),
                utilities: util_refs.as_slice(),
                inline: &combined_inline,
            };
            resolve::resolve_layers_with_defaults_inner(
                &layers,
                (default_base_count, default_comp_count),
                (ancestor_comp_count, ancestor_utility_count),
                input.ephemeral_custom_props,
                input.facts,
                input.inherited,
                input.parent_style,
                input.environment,
                dep_recorder,
            )
        })
    }
}

/// 零堆分配栈上样式表引用缓冲（绝大多数元素每层样式表 ≤ 8 份，超过时平滑溢出至 `Vec`）。
enum StackSheetRefs<'a> {
    Empty,
    Inline {
        buf: [&'a CompiledSheet; 8],
        len: usize,
    },
    Heap(Vec<&'a CompiledSheet>),
}

impl<'a> StackSheetRefs<'a> {
    #[inline]
    fn push(&mut self, sheet: &'a CompiledSheet) {
        match self {
            Self::Empty => {
                *self = Self::Inline {
                    buf: [sheet; 8],
                    len: 1,
                };
            }
            Self::Inline { buf, len } => {
                if *len < buf.len() {
                    buf[*len] = sheet;
                    *len += 1;
                } else {
                    let mut v = Vec::with_capacity(16);
                    v.extend_from_slice(&buf[..*len]);
                    v.push(sheet);
                    *self = Self::Heap(v);
                }
            }
            Self::Heap(v) => v.push(sheet),
        }
    }

    #[inline]
    fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Inline { len, .. } => *len,
            Self::Heap(v) => v.len(),
        }
    }

    #[inline]
    fn as_slice(&self) -> &[&'a CompiledSheet] {
        match self {
            Self::Empty => &[],
            Self::Inline { buf, len } => &buf[..*len],
            Self::Heap(v) => v.as_slice(),
        }
    }
}

impl Resolve {
    /// 直接对借用 [`StyleLayers`] 执行 resolve，无需把临时样式表写入全局驻留池。
    ///
    /// # Errors
    ///
    /// 同 [`Self::run`]。
    pub fn resolve_layers(
        layers: &StyleLayers<'_>,
        facts: &Facts,
        inherited: &Inherited,
        parent_style: Option<&ComputedStyle>,
        environment: &Environment,
    ) -> Result<ComputedStyle, ResolveError> {
        resolve::resolve_layers_inner(layers, facts, inherited, parent_style, environment)
    }

    /// 直接对借用 [`StyleLayers`] 执行 resolve 并产出写入属性掩码。
    ///
    /// # Errors
    ///
    /// 同 [`Self::run`]。
    pub fn resolve_layers_with_written(
        layers: &StyleLayers<'_>,
        facts: &Facts,
        inherited: &Inherited,
        parent_style: Option<&ComputedStyle>,
        environment: &Environment,
    ) -> Result<ResolveOutput, ResolveError> {
        resolve::resolve_layers_with_written_inner(
            layers,
            facts,
            inherited,
            parent_style,
            environment,
        )
    }

    /// 直接对借用 [`StyleLayers`] 执行 resolve 并产出逐属性决胜与特异性追踪记录（供诊断与语料核对）。
    ///
    /// # Errors
    ///
    /// 同 [`Self::run`]。
    #[cfg(any(test, feature = "cssom-trace"))]
    pub fn resolve_layers_with_trace(
        layers: &StyleLayers<'_>,
        facts: &Facts,
        inherited: &Inherited,
        parent_style: Option<&ComputedStyle>,
        environment: &Environment,
    ) -> Result<ResolveTrace, ResolveError> {
        resolve::resolve_layers_with_trace_inner(
            layers,
            facts,
            inherited,
            parent_style,
            environment,
            true,
        )
    }
}

#[cfg(all(test, feature = "runtime-css"))]
mod capability_lowered_selector_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod capability_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod containment_capability_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod phase1_pr3_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod phase1_pr4_oracle_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod phase1_pr4_tests;
#[cfg(test)]
mod phase2_gate_tests;
#[cfg(test)]
mod phase3b_parity_tests;
#[cfg(test)]
mod phase3b_tests;
#[cfg(test)]
mod phase4a_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_attr_color_vendor_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_attr_cssom_cq_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_calc_size_media_fonts_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_dos_parity_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_edge_extra_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_edge_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_escape_hwb_columns_lang_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_hardening_parity_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_ident_attr_revert_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_invariants_extra_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_layer_cq_attr_cap_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_math_anim_pseudo_parity_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_math_canon_and_trig_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_overflow_shorthand_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_parity_deep_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_parity_extra_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_props_media_syscolor_ns_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_pseudo_paint_text_size_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_query_comment_parity_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_root_cause_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_syntax_recovery_font_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_values_and_invariants_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_var_attr_syntax_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod resolve_vendor_scheme_canon_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod s02_vocabulary_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod s03_paint_ir_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod s04_capability_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod s05_capability_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod s09_capability_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod scroll_capability_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod sheet_descendant_tests;
#[cfg(all(test, feature = "runtime-css"))]
mod tests;
