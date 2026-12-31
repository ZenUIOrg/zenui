//! CSS Masking Level 1 多图层遮罩的类型化计算样式（定点、`Eq`，帧路径零 CSS 字符串解析）。
//!
//! 本模块在 `resolve_apply` 阶段直接从已解析的 `CssValue` AST 求值产出 [`MaskLayers`]，
//! 复用 [`super::computed_bg`] 的渐变、尺寸与平铺类型，装箱在 `Effects::mask` 下使常态
//! 无遮罩节点的 `ComputedStyle` 零体积增量，供 `zenui-render` 的遮罩离屏渲染图直接消费。

use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::calc_eval::CalcContext;
#[cfg(any(test, feature = "cssom-trace"))]
use super::calc_eval::format_length_percentage;
use super::color_eval::ColorEvalCtx;
use super::computed::{ComputedStyle, Effects};
use super::computed_bg::{
    BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer, BackgroundSizeLayer,
    eval_background_images_typed, eval_background_sizes_typed, eval_gradient_position_axis_typed,
    parse_repeat_layer,
};
use super::computed_typed::ObjectPositionVal;
use super::property::StandardProperty;
use super::resolve_apply_bg::{
    eval_background_image, eval_background_or_mask_size, eval_background_repeat_list,
    eval_mask_position,
};
use super::resolve_current_color::CurrentColorTemplate;
use super::resolve_current_color_compound::{CompiledCompoundKind, CompiledCompoundTemplate};
use super::shorthand_bg_font::normalize_position_strict;
use super::types::{FixedPercent, LengthPercentage, LengthPercentageOrAuto};

/// `mask-mode` 单层取值（CSS Masking Level 1）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MaskModeVal {
    /// `match-source`（CSS 初始值；对 CSS 图像与渐变等效于 `alpha`）。
    #[default]
    MatchSource,
    /// `alpha`（取遮罩源的 alpha 通道作为覆盖率）。
    Alpha,
    /// `luminance`（取遮罩源的相对亮度 × alpha 作为覆盖率）。
    Luminance,
}

impl MaskModeVal {
    /// 返回标准 CSS 关键字文本。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::MatchSource => "match-source",
            Self::Alpha => "alpha",
            Self::Luminance => "luminance",
        }
    }

    /// 从 CSS 关键字解析（ASCII 大小写无关）。
    #[must_use]
    pub fn from_css(kw: &str) -> Option<Self> {
        match kw.to_ascii_lowercase().as_str() {
            "match-source" => Some(Self::MatchSource),
            "alpha" => Some(Self::Alpha),
            "luminance" => Some(Self::Luminance),
            _ => None,
        }
    }
}

/// `mask-composite` 单层 Porter-Duff 组合算子（CSS Masking Level 1）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MaskCompositeVal {
    /// `add`（CSS 初始值：`source-over`，`s + d * (1 - s)`）。
    #[default]
    Add,
    /// `subtract`（`source-out`，`s * (1 - d)`）。
    Subtract,
    /// `intersect`（`source-in`，`s * d`）。
    Intersect,
    /// `exclude`（`xor`，`s * (1 - d) + d * (1 - s)`）。
    Exclude,
}

impl MaskCompositeVal {
    /// 返回标准 CSS 关键字文本。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Subtract => "subtract",
            Self::Intersect => "intersect",
            Self::Exclude => "exclude",
        }
    }

    /// 从 CSS 关键字解析（ASCII 大小写无关）。
    #[must_use]
    pub fn from_css(kw: &str) -> Option<Self> {
        match kw.to_ascii_lowercase().as_str() {
            "add" => Some(Self::Add),
            "subtract" => Some(Self::Subtract),
            "intersect" => Some(Self::Intersect),
            "exclude" => Some(Self::Exclude),
            _ => None,
        }
    }
}

/// `mask-origin` 单层定位参考盒（CSS Masking Level 1 `<coord-box>`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MaskBoxVal {
    /// `border-box`（CSS 初始值）。
    #[default]
    BorderBox,
    /// `padding-box`
    PaddingBox,
    /// `content-box`
    ContentBox,
    /// `fill-box`（在非 SVG CSS 盒上按规范等效于 `border-box`）。
    FillBox,
    /// `stroke-box`（在非 SVG CSS 盒上按规范等效于 `border-box`）。
    StrokeBox,
    /// `view-box`（在非 SVG CSS 盒上按规范等效于 `border-box`）。
    ViewBox,
}

impl MaskBoxVal {
    /// 返回标准 CSS 关键字文本。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::BorderBox => "border-box",
            Self::PaddingBox => "padding-box",
            Self::ContentBox => "content-box",
            Self::FillBox => "fill-box",
            Self::StrokeBox => "stroke-box",
            Self::ViewBox => "view-box",
        }
    }

    /// 从 CSS 关键字解析（ASCII 大小写无关）。
    #[must_use]
    pub fn from_css(kw: &str) -> Option<Self> {
        match kw.to_ascii_lowercase().as_str() {
            "border-box" => Some(Self::BorderBox),
            "padding-box" => Some(Self::PaddingBox),
            "content-box" => Some(Self::ContentBox),
            "fill-box" => Some(Self::FillBox),
            "stroke-box" => Some(Self::StrokeBox),
            "view-box" => Some(Self::ViewBox),
            _ => None,
        }
    }
}

/// `mask-clip` 单层裁剪盒（CSS Masking Level 1 `<coord-box> | no-clip`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MaskClipVal {
    /// `border-box`（CSS 初始值）。
    #[default]
    BorderBox,
    /// `padding-box`
    PaddingBox,
    /// `content-box`
    ContentBox,
    /// `no-clip`（不裁剪遮罩层，允许溢出绘制到元素外轮廓与阴影区域）。
    NoClip,
    /// `fill-box`（在非 SVG CSS 盒上按规范等效于 `border-box`）。
    FillBox,
    /// `stroke-box`（在非 SVG CSS 盒上按规范等效于 `border-box`）。
    StrokeBox,
    /// `view-box`（在非 SVG CSS 盒上按规范等效于 `border-box`）。
    ViewBox,
}

impl MaskClipVal {
    /// 返回标准 CSS 关键字文本。
    #[must_use]
    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::BorderBox => "border-box",
            Self::PaddingBox => "padding-box",
            Self::ContentBox => "content-box",
            Self::NoClip => "no-clip",
            Self::FillBox => "fill-box",
            Self::StrokeBox => "stroke-box",
            Self::ViewBox => "view-box",
        }
    }

    /// 从 CSS 关键字解析（ASCII 大小写无关）。
    #[must_use]
    pub fn from_css(kw: &str) -> Option<Self> {
        match kw.to_ascii_lowercase().as_str() {
            "border-box" => Some(Self::BorderBox),
            "padding-box" => Some(Self::PaddingBox),
            "content-box" => Some(Self::ContentBox),
            "no-clip" => Some(Self::NoClip),
            "fill-box" => Some(Self::FillBox),
            "stroke-box" => Some(Self::StrokeBox),
            "view-box" => Some(Self::ViewBox),
            _ => None,
        }
    }
}

/// 稀疏多图层 CSS `mask-*` 渲染规格（全默认时折叠为 `None`，零常驻体积增量）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaskLayers {
    /// 规范化后的 `mask-image` 计算文本（单层 `none` 时为 `None`）。
    pub image_text: Option<Arc<str>>,
    /// 多层类型化 `mask-image`（CSS 层序：索引 0 为最顶层；单层 `none` 时折叠为 `None`）。
    pub images: Option<Arc<[BackgroundImageLayer]>>,
    /// 多层类型化 `mask-mode`（全默认 `match-source` 时折叠为 `None`）。
    pub modes: Option<Arc<[MaskModeVal]>>,
    /// 多层类型化 `mask-composite`（全默认 `add` 时折叠为 `None`）。
    pub composites: Option<Arc<[MaskCompositeVal]>>,
    /// 多层类型化 `mask-origin`（全默认 `border-box` 时折叠为 `None`）。
    pub origins: Option<Arc<[MaskBoxVal]>>,
    /// 多层类型化 `mask-clip`（全默认 `border-box` 时折叠为 `None`）。
    pub clips: Option<Arc<[MaskClipVal]>>,
    /// 多层类型化 `mask-repeat`（全默认 `repeat repeat` 时折叠为 `None`）。
    pub repeats: Option<Arc<[BackgroundRepeatLayer]>>,
    /// 多层类型化 `mask-size`（全默认 `auto auto` 时折叠为 `None`）。
    pub sizes: Option<Arc<[BackgroundSizeLayer]>>,
    /// 多层类型化 `mask-position`（全默认 `0% 0%` 时折叠为 `None`）。
    pub positions: Option<Arc<[ObjectPositionVal]>>,
}

const DEFAULT_MASK_MODE_SLICE: &[MaskModeVal] = &[MaskModeVal::MatchSource];
const DEFAULT_MASK_COMPOSITE_SLICE: &[MaskCompositeVal] = &[MaskCompositeVal::Add];
const DEFAULT_MASK_ORIGIN_SLICE: &[MaskBoxVal] = &[MaskBoxVal::BorderBox];
const DEFAULT_MASK_CLIP_SLICE: &[MaskClipVal] = &[MaskClipVal::BorderBox];
const DEFAULT_MASK_REPEAT_SLICE: &[BackgroundRepeatLayer] =
    &[BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat)];
const DEFAULT_MASK_SIZE_SLICE: &[BackgroundSizeLayer] = &[BackgroundSizeLayer::Explicit(
    LengthPercentageOrAuto::Auto,
    LengthPercentageOrAuto::Auto,
)];
const DEFAULT_MASK_POSITION_SLICE: &[ObjectPositionVal] = &[MaskLayers::DEFAULT_POSITION];

impl MaskLayers {
    /// CSS Masking 1 `mask-position` 初始值 `0% 0%`。
    pub const DEFAULT_POSITION: ObjectPositionVal = ObjectPositionVal {
        x: LengthPercentage::Percent(FixedPercent::ZERO),
        y: LengthPercentage::Percent(FixedPercent::ZERO),
    };

    /// CSS Masking 1 `mask-repeat` 初始值 `repeat repeat`。
    pub const DEFAULT_REPEAT: BackgroundRepeatLayer =
        BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat);

    /// 是否全部字段均为默认 `None`。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.image_text.is_none()
            && self.images.is_none()
            && self.modes.is_none()
            && self.composites.is_none()
            && self.origins.is_none()
            && self.clips.is_none()
            && self.repeats.is_none()
            && self.sizes.is_none()
            && self.positions.is_none()
    }

    /// 是否存在至少一层非 `none` 的活动遮罩图像。
    ///
    /// 按 CSS Masking 1：若全部 `mask-image` 层均为 `none`，不执行遮罩合成也不触发
    /// 遮罩层叠上下文与 Backdrop Root；只要存在至少一层有效遮罩图像，其余 `none` 层
    /// 作为全透明黑图像参与 `mask-composite`。
    #[must_use]
    pub fn has_active_mask(&self) -> bool {
        self.images.as_deref().is_some_and(|imgs| {
            imgs.iter()
                .any(|l| !matches!(l, BackgroundImageLayer::None))
        })
    }

    /// 类型化 `mask-image` 图层切片（单层 `none` 时返回 `None`）。
    #[must_use]
    pub fn images_typed(&self) -> Option<&[BackgroundImageLayer]> {
        self.images.as_deref()
    }

    /// 类型化 `mask-mode` 切片（未声明时返回单元素默认 `[MatchSource]`）。
    #[must_use]
    pub fn modes_typed(&self) -> &[MaskModeVal] {
        self.modes.as_deref().unwrap_or(DEFAULT_MASK_MODE_SLICE)
    }

    /// 类型化 `mask-composite` 切片（未声明时返回单元素默认 `[Add]`）。
    #[must_use]
    pub fn composites_typed(&self) -> &[MaskCompositeVal] {
        self.composites
            .as_deref()
            .unwrap_or(DEFAULT_MASK_COMPOSITE_SLICE)
    }

    /// 类型化 `mask-origin` 切片（未声明时返回单元素默认 `[BorderBox]`）。
    #[must_use]
    pub fn origins_typed(&self) -> &[MaskBoxVal] {
        self.origins.as_deref().unwrap_or(DEFAULT_MASK_ORIGIN_SLICE)
    }

    /// 类型化 `mask-clip` 切片（未声明时返回单元素默认 `[BorderBox]`）。
    #[must_use]
    pub fn clips_typed(&self) -> &[MaskClipVal] {
        self.clips.as_deref().unwrap_or(DEFAULT_MASK_CLIP_SLICE)
    }

    /// 类型化 `mask-repeat` 切片（未声明时返回单元素默认 `[repeat repeat]`）。
    #[must_use]
    pub fn repeats_typed(&self) -> &[BackgroundRepeatLayer] {
        self.repeats.as_deref().unwrap_or(DEFAULT_MASK_REPEAT_SLICE)
    }

    /// 类型化 `mask-size` 切片（未声明时返回单元素默认 `[auto auto]`）。
    #[must_use]
    pub fn sizes_typed(&self) -> &[BackgroundSizeLayer] {
        self.sizes.as_deref().unwrap_or(DEFAULT_MASK_SIZE_SLICE)
    }

    /// 类型化 `mask-position` 切片（未声明时返回单元素默认 `[0% 0%]`）。
    #[must_use]
    pub fn positions_typed(&self) -> &[ObjectPositionVal] {
        self.positions
            .as_deref()
            .unwrap_or(DEFAULT_MASK_POSITION_SLICE)
    }
}

impl ComputedStyle {
    /// 返回完整稀疏遮罩配置（常态未声明遮罩时为 `None`）。
    #[must_use]
    pub fn mask_layers(&self) -> Option<&Arc<MaskLayers>> {
        self.effects.as_deref().and_then(|e| e.mask.as_ref())
    }

    /// 是否声明了至少一层有效遮罩图像。
    #[must_use]
    pub fn has_active_mask(&self) -> bool {
        self.mask_layers().is_some_and(|m| m.has_active_mask())
    }

    /// 类型化 `backdrop-filter` 操作列表（`backdrop-filter: none` 或未声明时返回 `None`）。
    #[must_use]
    pub fn backdrop_filter_ops(&self) -> Option<&[super::computed::FilterOp]> {
        self.effects
            .as_deref()
            .and_then(|e| e.backdrop_filter_ops.as_deref())
    }

    pub(crate) fn set_mask_layer<T>(
        &mut self,
        val: Option<T>,
        setter: impl FnOnce(&mut MaskLayers, Option<T>),
    ) {
        if val.is_none()
            && self
                .effects
                .as_deref()
                .and_then(|e| e.mask.as_ref())
                .is_none()
        {
            return;
        }
        let eff = Arc::make_mut(
            self.effects
                .get_or_insert_with(|| Arc::new(Effects::default())),
        );
        let layers = Arc::make_mut(
            eff.mask
                .get_or_insert_with(|| Arc::new(MaskLayers::default())),
        );
        setter(layers, val);
        if layers.is_empty() {
            eff.mask = None;
        }
    }
}

fn comma_layers(value: &CssValue) -> &[CssValue] {
    match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    }
}

fn eval_keyword_list<T: Copy + PartialEq>(
    value: &CssValue,
    default_val: T,
    parse: impl Fn(&str) -> Option<T>,
    to_css: impl Fn(T) -> &'static str,
) -> Option<(Option<Arc<[T]>>, String)> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return None;
    }
    let mut vals = Vec::with_capacity(layers.len());
    let mut texts = Vec::with_capacity(layers.len());
    for layer in layers {
        let CssValue::Ident(kw) = layer else {
            return None;
        };
        let v = parse(kw)?;
        vals.push(v);
        texts.push(to_css(v));
    }
    let typed = if vals.len() == 1 && vals[0] == default_val {
        None
    } else {
        Some(Arc::from(vals))
    };
    Some((typed, texts.join(", ")))
}

fn eval_mask_repeats_typed(value: &CssValue) -> Option<Arc<[BackgroundRepeatLayer]>> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        out.push(parse_repeat_layer(layer)?);
    }
    if out.len() == 1 && out[0] == MaskLayers::DEFAULT_REPEAT {
        return None;
    }
    Some(Arc::from(out))
}

fn eval_mask_positions_typed(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<Arc<[ObjectPositionVal]>> {
    let layers = comma_layers(value);
    if layers.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        let items: &[CssValue] = match layer {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        let (x_val, y_val) = normalize_position_strict(items)?;
        let x = eval_gradient_position_axis_typed(&x_val, ctx, true)?;
        let y = eval_gradient_position_axis_typed(&y_val, ctx, false)?;
        out.push(ObjectPositionVal { x, y });
    }
    if out.len() == 1 && out[0] == MaskLayers::DEFAULT_POSITION {
        return None;
    }
    Some(Arc::from(out))
}

/// 将 8 个可多层遮罩长手属性统一求值并写入稀疏 [`MaskLayers`]。
pub(crate) fn apply_mask_layer_prop(
    prop: StandardProperty,
    value: &CssValue,
    style: &mut ComputedStyle,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    allow_url: bool,
    current_color_template: &mut Option<CurrentColorTemplate>,
) -> Option<String> {
    use StandardProperty as P;
    match prop {
        P::MaskImage => {
            let (img_text, txt, tmpl_layers) = eval_background_image(value, calc_ctx, color_ctx)?;
            let typed_pair = eval_background_images_typed(value, calc_ctx, color_ctx);
            let (typed, typed_tpl) = match typed_pair {
                Some((layers, tpl)) => (Some(layers), Some(tpl)),
                None => (None, None),
            };
            if !allow_url && img_text.is_some() && typed.is_none() {
                return None;
            }
            *current_color_template = tmpl_layers.map(|layers| {
                CurrentColorTemplate::Compound(CompiledCompoundTemplate::new(
                    CompiledCompoundKind::MaskImage {
                        layers,
                        typed_layers: typed_tpl,
                    },
                ))
            });
            style.set_mask_layer(img_text, |m, v| m.image_text = v);
            style.set_mask_layer(typed, |m, v| m.images = v);
            Some(txt)
        }
        P::MaskMode => {
            let (typed, txt) = eval_keyword_list(
                value,
                MaskModeVal::MatchSource,
                MaskModeVal::from_css,
                MaskModeVal::as_css_str,
            )?;
            style.set_mask_layer(typed, |m, v| m.modes = v);
            Some(txt)
        }
        P::MaskComposite => {
            let (typed, txt) = eval_keyword_list(
                value,
                MaskCompositeVal::Add,
                MaskCompositeVal::from_css,
                MaskCompositeVal::as_css_str,
            )?;
            style.set_mask_layer(typed, |m, v| m.composites = v);
            Some(txt)
        }
        P::MaskOrigin => {
            let (typed, txt) = eval_keyword_list(
                value,
                MaskBoxVal::BorderBox,
                MaskBoxVal::from_css,
                MaskBoxVal::as_css_str,
            )?;
            style.set_mask_layer(typed, |m, v| m.origins = v);
            Some(txt)
        }
        P::MaskClip => {
            let (typed, txt) = eval_keyword_list(
                value,
                MaskClipVal::BorderBox,
                MaskClipVal::from_css,
                MaskClipVal::as_css_str,
            )?;
            style.set_mask_layer(typed, |m, v| m.clips = v);
            Some(txt)
        }
        P::MaskRepeat => {
            let (_, txt) = eval_background_repeat_list(value)?;
            let typed = eval_mask_repeats_typed(value);
            style.set_mask_layer(typed, |m, v| m.repeats = v);
            Some(txt)
        }
        P::MaskSize => {
            let txt = eval_background_or_mask_size(value, calc_ctx)?;
            let typed = eval_background_sizes_typed(value, calc_ctx);
            style.set_mask_layer(typed, |m, v| m.sizes = v);
            Some(txt)
        }
        P::MaskPosition => {
            let txt = eval_mask_position(value, calc_ctx)?;
            let typed = eval_mask_positions_typed(value, calc_ctx);
            style.set_mask_layer(typed, |m, v| m.positions = v);
            Some(txt)
        }
        _ => None,
    }
}

/// 将 8 个可多层遮罩长手属性重置为 CSS 初始值（同步折叠空 [`MaskLayers`]）。
pub(crate) fn reset_mask_layer_prop(prop: StandardProperty, style: &mut ComputedStyle) {
    use StandardProperty as P;
    match prop {
        P::MaskImage => {
            style.set_mask_layer(None, |m, v| m.image_text = v);
            style.set_mask_layer(None, |m, v| m.images = v);
        }
        P::MaskMode => style.set_mask_layer(None, |m, v| m.modes = v),
        P::MaskComposite => style.set_mask_layer(None, |m, v| m.composites = v),
        P::MaskOrigin => style.set_mask_layer(None, |m, v| m.origins = v),
        P::MaskClip => style.set_mask_layer(None, |m, v| m.clips = v),
        P::MaskRepeat => style.set_mask_layer(None, |m, v| m.repeats = v),
        P::MaskSize => style.set_mask_layer(None, |m, v| m.sizes = v),
        P::MaskPosition => style.set_mask_layer(None, |m, v| m.positions = v),
        _ => {}
    }
}

/// 从父级样式复制 8 个可多层遮罩长手属性（显式 `inherit`）。
pub(crate) fn inherit_mask_layer_prop(
    prop: StandardProperty,
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
) {
    use StandardProperty as P;
    let pm = parent.mask_layers().map(Arc::as_ref);
    match prop {
        P::MaskImage => {
            let txt = pm.and_then(|m| m.image_text.clone());
            let imgs = pm.and_then(|m| m.images.clone());
            style.set_mask_layer(txt, |m, v| m.image_text = v);
            style.set_mask_layer(imgs, |m, v| m.images = v);
        }
        P::MaskMode => {
            let val = pm.and_then(|m| m.modes.clone());
            style.set_mask_layer(val, |m, v| m.modes = v);
        }
        P::MaskComposite => {
            let val = pm.and_then(|m| m.composites.clone());
            style.set_mask_layer(val, |m, v| m.composites = v);
        }
        P::MaskOrigin => {
            let val = pm.and_then(|m| m.origins.clone());
            style.set_mask_layer(val, |m, v| m.origins = v);
        }
        P::MaskClip => {
            let val = pm.and_then(|m| m.clips.clone());
            style.set_mask_layer(val, |m, v| m.clips = v);
        }
        P::MaskRepeat => {
            let val = pm.and_then(|m| m.repeats.clone());
            style.set_mask_layer(val, |m, v| m.repeats = v);
        }
        P::MaskSize => {
            let val = pm.and_then(|m| m.sizes.clone());
            style.set_mask_layer(val, |m, v| m.sizes = v);
        }
        P::MaskPosition => {
            let val = pm.and_then(|m| m.positions.clone());
            style.set_mask_layer(val, |m, v| m.positions = v);
        }
        _ => {}
    }
}

/// 按最终遮罩图层数 `layer_count` 截断并规范化类型化 [`MaskLayers`] 稀疏块（与 `normalize_typed_bg_layers` 同构）。
pub(crate) fn normalize_typed_mask_layers(style: &mut ComputedStyle, layer_count: usize) {
    let n = layer_count.max(1);
    if style
        .effects
        .as_deref()
        .and_then(|e| e.mask.as_ref())
        .is_none()
    {
        return;
    }
    let eff = Arc::make_mut(
        style
            .effects
            .get_or_insert_with(|| Arc::new(Effects::default())),
    );
    let Some(mask_arc) = eff.mask.as_mut() else {
        return;
    };
    let mask = Arc::make_mut(mask_arc);

    fn normalize_slice<T: Copy + PartialEq>(slot: &mut Option<Arc<[T]>>, n: usize, default_val: T) {
        let Some(slice) = slot.as_deref() else {
            return;
        };
        let k = slice.len().min(n);
        if k == 0 {
            *slot = None;
            return;
        }
        let kept = &slice[..k];
        let all_same = kept.iter().all(|v| *v == kept[0]);
        if all_same {
            if kept[0] == default_val {
                *slot = None;
            } else if slice.len() > 1 {
                *slot = Some(Arc::from([kept[0]]));
            }
        } else if k < slice.len() {
            *slot = Some(Arc::from(kept));
        }
    }

    normalize_slice(&mut mask.modes, n, MaskModeVal::MatchSource);
    normalize_slice(&mut mask.composites, n, MaskCompositeVal::Add);
    normalize_slice(&mut mask.origins, n, MaskBoxVal::BorderBox);
    normalize_slice(&mut mask.clips, n, MaskClipVal::BorderBox);
    normalize_slice(&mut mask.repeats, n, MaskLayers::DEFAULT_REPEAT);
    normalize_slice(&mut mask.sizes, n, BackgroundSizeLayer::default());
    normalize_slice(&mut mask.positions, n, MaskLayers::DEFAULT_POSITION);

    if mask.is_empty() {
        eff.mask = None;
    }
}

#[cfg(any(test, feature = "cssom-trace"))]
fn format_repeat_axis(axis: BackgroundRepeatAxis) -> &'static str {
    match axis {
        BackgroundRepeatAxis::Repeat => "repeat",
        BackgroundRepeatAxis::NoRepeat => "no-repeat",
        BackgroundRepeatAxis::Round => "round",
        BackgroundRepeatAxis::Space => "space",
    }
}

#[cfg(any(test, feature = "cssom-trace"))]
fn format_size_layer(size: BackgroundSizeLayer) -> String {
    let fmt_dim = |d: LengthPercentageOrAuto| match d {
        LengthPercentageOrAuto::Auto => "auto".to_owned(),
        LengthPercentageOrAuto::Value(lp) => format_length_percentage(lp),
    };
    match size {
        BackgroundSizeLayer::Cover => "cover".to_owned(),
        BackgroundSizeLayer::Contain => "contain".to_owned(),
        BackgroundSizeLayer::Explicit(
            LengthPercentageOrAuto::Auto,
            LengthPercentageOrAuto::Auto,
        ) => "auto".to_owned(),
        BackgroundSizeLayer::Explicit(w, h) => format!("{} {}", fmt_dim(w), fmt_dim(h)),
    }
}

/// 从强类型 [`MaskLayers`] 派生 8 个遮罩长手的规范 CSS 计算值字符串。
#[cfg(any(test, feature = "cssom-trace"))]
pub(crate) fn format_mask_layer_prop_typed(
    prop: StandardProperty,
    style: &ComputedStyle,
) -> String {
    use StandardProperty as P;
    let mask = style.mask_layers().map(Arc::as_ref);
    match prop {
        P::MaskImage => mask
            .and_then(|m| m.image_text.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::MaskMode => mask.and_then(|m| m.modes.as_deref()).map_or_else(
            || "match-source".to_owned(),
            |s| {
                s.iter()
                    .map(|v| v.as_css_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        P::MaskComposite => mask.and_then(|m| m.composites.as_deref()).map_or_else(
            || "add".to_owned(),
            |s| {
                s.iter()
                    .map(|v| v.as_css_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        P::MaskOrigin => mask.and_then(|m| m.origins.as_deref()).map_or_else(
            || "border-box".to_owned(),
            |s| {
                s.iter()
                    .map(|v| v.as_css_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        P::MaskClip => mask.and_then(|m| m.clips.as_deref()).map_or_else(
            || "border-box".to_owned(),
            |s| {
                s.iter()
                    .map(|v| v.as_css_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        P::MaskRepeat => mask.and_then(|m| m.repeats.as_deref()).map_or_else(
            || "repeat".to_owned(),
            |s| {
                s.iter()
                    .map(|r| match r.to_scalar() {
                        Some(sc) => sc.as_css_str().to_owned(),
                        None => {
                            format!("{} {}", format_repeat_axis(r.x), format_repeat_axis(r.y))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        P::MaskSize => mask.and_then(|m| m.sizes.as_deref()).map_or_else(
            || "auto".to_owned(),
            |s| {
                s.iter()
                    .copied()
                    .map(format_size_layer)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        P::MaskPosition => mask.and_then(|m| m.positions.as_deref()).map_or_else(
            || "0% 0%".to_owned(),
            |s| {
                s.iter()
                    .map(|p| {
                        format!(
                            "{} {}",
                            format_length_percentage(p.x),
                            format_length_percentage(p.y)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        _ => String::new(),
    }
}
