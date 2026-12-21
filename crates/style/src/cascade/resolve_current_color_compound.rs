//! 复合 `currentColor` 属性（阴影、滤镜、渐变图层、滚动条色、`url()` 绘色回退与 `content`）的
//! 零解析预编译模板。
//!
//! 本模块在声明求值阶段将所有几何量、静态无损色（含负通道 `hsl`/`hwb`、`none` 与系统色）与
//! `currentColor` 颜色表达式树预编译为强类型 IR，子元素/伪元素继承与重求值全程零
//! `parse_inline_style` 重解析（仅在 CSSOM 字符串回读时惰性构造模板串）。

use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use zenui_css::value::CssValue;

use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::color_spaces::ExactColor;
use super::computed::{BoxShadowLayer, ComputedStyle, ContentVal, FilterOp, TextShadowLayer};
use super::computed_bg::{
    BackgroundImageLayer, GradientColorInterpolation, GradientColorSpace, GradientHueDirection,
    GradientStopColor, GradientStopItem,
};
use super::property::StandardProperty;
use super::resolve_apply_eval::{set_eff_opt, set_eff_str};
use super::resolve_current_color::{
    CompiledCurrentColorExpr, CurrentColorTemplate, compile_current_color_template,
};
use super::types::FixedPx;

/// 惰性 CSS 模板串缓存：仅在只读 CSSOM 查询 [`ComputedStyle::current_color_expr`] 时按需构造，
/// 不参与结构体语义相等与哈希（由 [`CompiledCompoundKind`] 唯一决定）。
#[derive(Debug, Default)]
struct LazyTemplateText(OnceLock<Box<str>>);

impl Clone for LazyTemplateText {
    fn clone(&self) -> Self {
        let next = OnceLock::new();
        if let Some(s) = self.0.get() {
            let _ = next.set(s.clone());
        }
        Self(next)
    }
}

impl PartialEq for LazyTemplateText {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for LazyTemplateText {}

impl Hash for LazyTemplateText {
    fn hash<H: Hasher>(&self, _state: &mut H) {}
}

/// 复合属性中的单色槽：静态无损色或预编译的 `currentColor` 颜色表达式树。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CompiledColorSlot {
    Static(ExactColor),
    Dynamic(CompiledCurrentColorExpr),
}

impl CompiledColorSlot {
    /// 构造直接引用 `currentColor` 的颜色槽（用于省略阴影色等隐式 `currentColor` 槽）。
    pub(crate) fn direct_current_color() -> Self {
        Self::Dynamic(CompiledCurrentColorExpr::direct_current_color())
    }

    /// 按当前声明值与已求值颜色构造颜色槽，并返回该槽是否动态依赖 `currentColor`。
    pub(crate) fn compile(
        val: &CssValue,
        resolved: EvaluatedColor,
        color_ctx: &ColorEvalCtx,
    ) -> (Self, bool) {
        if let Some(CurrentColorTemplate::CompiledColor(expr)) =
            compile_current_color_template(val, color_ctx)
        {
            (Self::Dynamic(expr), true)
        } else {
            (Self::Static(resolved.to_exact()), false)
        }
    }

    pub(crate) fn eval(&self, current_color: EvaluatedColor) -> Option<EvaluatedColor> {
        match self {
            Self::Static(exact) => Some(exact.to_evaluated()),
            Self::Dynamic(expr) => expr.eval_exact(current_color),
        }
    }

    pub(crate) fn format_template_css(&self) -> String {
        match self {
            Self::Static(exact) => exact.to_evaluated().to_css_string(),
            Self::Dynamic(expr) => expr.as_str().to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CompiledBoxShadowLayer {
    pub(crate) color: CompiledColorSlot,
    pub(crate) inset: bool,
    pub(crate) offset_x: FixedPx,
    pub(crate) offset_y: FixedPx,
    pub(crate) blur_radius: FixedPx,
    pub(crate) spread_radius: FixedPx,
    pub(crate) geom_css: Box<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CompiledTextShadowLayer {
    pub(crate) color: CompiledColorSlot,
    pub(crate) offset_x: FixedPx,
    pub(crate) offset_y: FixedPx,
    pub(crate) blur_radius: FixedPx,
    pub(crate) geom_css: Box<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CompiledFilterItem {
    Static {
        css: Box<str>,
        op: Option<FilterOp>,
    },
    DropShadow {
        color: CompiledColorSlot,
        offset_x: FixedPx,
        offset_y: FixedPx,
        blur_radius: FixedPx,
        geom_css: Box<str>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CompiledGradientStop {
    Color {
        color: CompiledColorSlot,
        pos_suffix: Box<str>,
    },
    Hint(Box<str>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CompiledGradientLayer {
    pub(crate) fn_name: &'static str,
    pub(crate) geom_prelude: Box<str>,
    pub(crate) explicit_interp_css: Option<(Box<str>, Option<Box<str>>)>,
    pub(crate) stops: Box<[CompiledGradientStop]>,
}

impl CompiledGradientLayer {
    fn format_interp_clause(space: &str, hue_method: Option<&str>) -> String {
        if let Some(m) = hue_method {
            format!("in {space} {m} hue")
        } else {
            format!("in {space}")
        }
    }

    fn eval(&self, current_color: EvaluatedColor) -> Option<(String, Vec<EvaluatedColor>, bool)> {
        let mut stop_parts = Vec::with_capacity(self.stops.len());
        let mut eval_colors = Vec::with_capacity(self.stops.len());
        let mut all_legacy = true;
        for stop in &self.stops {
            match stop {
                CompiledGradientStop::Color { color, pos_suffix } => {
                    let c = color.eval(current_color)?;
                    if !c.is_legacy_srgb_serialization() {
                        all_legacy = false;
                    }
                    stop_parts.push(format!("{}{}", c.to_css_string(), pos_suffix));
                    eval_colors.push(c);
                }
                CompiledGradientStop::Hint(txt) => stop_parts.push(txt.as_ref().to_owned()),
            }
        }
        let mut prelude = String::new();
        if !self.geom_prelude.is_empty() {
            prelude.push_str(&self.geom_prelude);
        }
        if let Some((ref space, ref hue_method)) = self.explicit_interp_css {
            let default_space = if all_legacy { "srgb" } else { "oklab" };
            if space.as_ref() != default_space || hue_method.is_some() {
                if !prelude.is_empty() {
                    prelude.push(' ');
                }
                prelude.push_str(&Self::format_interp_clause(space, hue_method.as_deref()));
            }
        }
        let mut parts = Vec::with_capacity(stop_parts.len() + usize::from(!prelude.is_empty()));
        if !prelude.is_empty() {
            parts.push(prelude);
        }
        parts.extend(stop_parts);
        Some((
            format!("{}({})", self.fn_name, parts.join(", ")),
            eval_colors,
            all_legacy,
        ))
    }

    fn format_template_css(&self) -> String {
        let mut prelude = String::new();
        if !self.geom_prelude.is_empty() {
            prelude.push_str(&self.geom_prelude);
        }
        if let Some((ref space, ref hue_method)) = self.explicit_interp_css {
            if !prelude.is_empty() {
                prelude.push(' ');
            }
            prelude.push_str(&Self::format_interp_clause(space, hue_method.as_deref()));
        }
        let mut parts = Vec::with_capacity(self.stops.len() + usize::from(!prelude.is_empty()));
        if !prelude.is_empty() {
            parts.push(prelude);
        }
        for stop in &self.stops {
            match stop {
                CompiledGradientStop::Color { color, pos_suffix } => {
                    parts.push(format!("{}{}", color.format_template_css(), pos_suffix));
                }
                CompiledGradientStop::Hint(txt) => parts.push(txt.as_ref().to_owned()),
            }
        }
        format!("{}({})", self.fn_name, parts.join(", "))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CompiledImageSetOption {
    pub(crate) src: CompiledImageLayer,
    pub(crate) suffix_css: Box<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CompiledImageLayer {
    NoneKeyword,
    Static(Box<str>),
    Gradient(Box<CompiledGradientLayer>),
    ImageSet(Box<[CompiledImageSetOption]>),
}

type EvaluatedGradientStops = (Vec<EvaluatedColor>, bool);

impl CompiledImageLayer {
    fn eval(
        &self,
        current_color: EvaluatedColor,
    ) -> Option<(String, Option<EvaluatedGradientStops>)> {
        match self {
            Self::NoneKeyword => Some(("none".to_owned(), None)),
            Self::Static(s) => Some((s.as_ref().to_owned(), None)),
            Self::Gradient(g) => {
                let (txt, colors, all_legacy) = g.eval(current_color)?;
                Some((txt, Some((colors, all_legacy))))
            }
            Self::ImageSet(opts) => {
                let mut rendered = Vec::with_capacity(opts.len());
                for opt in opts {
                    let (src_txt, _) = opt.src.eval(current_color)?;
                    rendered.push(format!("{src_txt} {}", opt.suffix_css));
                }
                Some((format!("image-set({})", rendered.join(", ")), None))
            }
        }
    }

    fn format_template_css(&self) -> String {
        match self {
            Self::NoneKeyword => "none".to_owned(),
            Self::Static(s) => s.as_ref().to_owned(),
            Self::Gradient(g) => g.format_template_css(),
            Self::ImageSet(opts) => {
                let rendered: Vec<String> = opts
                    .iter()
                    .map(|opt| format!("{} {}", opt.src.format_template_css(), opt.suffix_css))
                    .collect();
                format!("image-set({})", rendered.join(", "))
            }
        }
    }
}

/// 绑定在 `BackgroundImage` 模板上的类型化渐变图层骨架（保留已求值的几何与过渡提示，
/// 重求值时仅替换色标颜色与自动插值色彩空间）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CompiledTypedBgLayer {
    pub(crate) base: BackgroundImageLayer,
    pub(crate) explicit_interp: Option<GradientColorInterpolation>,
}

impl CompiledTypedBgLayer {
    fn rebuild(
        &self,
        evaluated: Option<&(Vec<EvaluatedColor>, bool)>,
    ) -> Option<BackgroundImageLayer> {
        let Some((colors, all_legacy)) = evaluated else {
            return Some(self.base.clone());
        };
        let interp = self.explicit_interp.unwrap_or(GradientColorInterpolation {
            color_space: if *all_legacy {
                GradientColorSpace::Srgb
            } else {
                GradientColorSpace::Oklab
            },
            hue_direction: GradientHueDirection::Shorter,
        });
        let rebuild_stops = |stops: &[GradientStopItem]| -> Option<Arc<[GradientStopItem]>> {
            let mut out = Vec::with_capacity(stops.len());
            let mut color_iter = colors.iter().copied();
            for item in stops {
                match *item {
                    GradientStopItem::ColorStop { position, .. } => {
                        let c = color_iter.next()?;
                        out.push(GradientStopItem::ColorStop {
                            color: GradientStopColor::from_evaluated(c),
                            position,
                        });
                    }
                    GradientStopItem::Hint(h) => out.push(GradientStopItem::Hint(h)),
                }
            }
            if color_iter.next().is_some() {
                return None;
            }
            Some(Arc::from(out))
        };
        Some(match &self.base {
            BackgroundImageLayer::None => BackgroundImageLayer::None,
            BackgroundImageLayer::LinearGradient {
                repeating,
                direction,
                stops,
                ..
            } => BackgroundImageLayer::LinearGradient {
                repeating: *repeating,
                direction: *direction,
                interpolation: interp,
                stops: rebuild_stops(stops)?,
            },
            BackgroundImageLayer::RadialGradient {
                repeating,
                shape,
                size,
                center,
                stops,
                ..
            } => BackgroundImageLayer::RadialGradient {
                repeating: *repeating,
                shape: *shape,
                size: *size,
                center: *center,
                interpolation: interp,
                stops: rebuild_stops(stops)?,
            },
            BackgroundImageLayer::ConicGradient {
                repeating,
                from_angle,
                center,
                stops,
                ..
            } => BackgroundImageLayer::ConicGradient {
                repeating: *repeating,
                from_angle: *from_angle,
                center: *center,
                interpolation: interp,
                stops: rebuild_stops(stops)?,
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CompiledContentItem {
    Static(Box<str>),
    Image(CompiledImageLayer),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CompiledCompoundKind {
    BoxShadow(Box<[CompiledBoxShadowLayer]>),
    TextShadow(Box<[CompiledTextShadowLayer]>),
    ScrollbarColor {
        thumb: CompiledColorSlot,
        track: CompiledColorSlot,
    },
    UrlPaintFallback {
        url_text: Box<str>,
        fallback: CompiledColorSlot,
    },
    FilterList(Box<[CompiledFilterItem]>),
    BackgroundImage {
        layers: Box<[CompiledImageLayer]>,
        typed_layers: Option<Box<[CompiledTypedBgLayer]>>,
    },
    MaskImage {
        layers: Box<[CompiledImageLayer]>,
        typed_layers: Option<Box<[CompiledTypedBgLayer]>>,
    },
    SingleImage(Box<CompiledImageLayer>),
    Content {
        items: Box<[CompiledContentItem]>,
        alt_suffix: Option<Box<str>>,
    },
}

/// 预编译的复合属性 `currentColor` 模板。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CompiledCompoundTemplate {
    kind: CompiledCompoundKind,
    template_css: LazyTemplateText,
}

impl CompiledCompoundTemplate {
    pub(crate) fn new(kind: CompiledCompoundKind) -> Arc<Self> {
        Arc::new(Self {
            kind,
            template_css: LazyTemplateText::default(),
        })
    }

    pub(crate) fn from_scrollbar_color(
        thumb_val: &CssValue,
        track_val: &CssValue,
        thumb_eval: EvaluatedColor,
        track_eval: EvaluatedColor,
        color_ctx: &ColorEvalCtx,
    ) -> Option<CurrentColorTemplate> {
        let (thumb, d1) = CompiledColorSlot::compile(thumb_val, thumb_eval, color_ctx);
        let (track, d2) = CompiledColorSlot::compile(track_val, track_eval, color_ctx);
        (d1 || d2).then(|| {
            CurrentColorTemplate::Compound(Self::new(CompiledCompoundKind::ScrollbarColor {
                thumb,
                track,
            }))
        })
    }

    pub(crate) fn from_single_image(
        layer: Option<CompiledImageLayer>,
    ) -> Option<CurrentColorTemplate> {
        layer.map(|l| {
            CurrentColorTemplate::Compound(Self::new(CompiledCompoundKind::SingleImage(Box::new(
                l,
            ))))
        })
    }

    /// 惰性返回规范化后的 CSS 模板串（仅在 CSSOM 查询时构造）。
    pub(crate) fn as_str(&self) -> &str {
        self.template_css
            .0
            .get_or_init(|| self.kind.format_template_css().into_boxed_str())
    }

    #[cfg(test)]
    pub(crate) fn is_template_text_materialized(&self) -> bool {
        self.template_css.0.get().is_some()
    }

    /// 使用当前元素的全精度 `currentColor` 直接求值并写入 `style`，
    /// 返回 `Some(optional_css_text)`（`is_current` 且无需字符串时跳过 CSSOM 串构造）。
    pub(crate) fn apply(
        &self,
        prop: StandardProperty,
        current_color: EvaluatedColor,
        style: &mut ComputedStyle,
        is_current: bool,
    ) -> Option<Option<String>> {
        use StandardProperty as P;
        match &self.kind {
            CompiledCompoundKind::BoxShadow(src_layers) => {
                let mut layers = Vec::with_capacity(src_layers.len());
                let mut texts = (!is_current).then(|| Vec::with_capacity(src_layers.len()));
                for item in src_layers {
                    let c = item.color.eval(current_color)?;
                    layers.push(BoxShadowLayer {
                        inset: item.inset,
                        offset_x: item.offset_x,
                        offset_y: item.offset_y,
                        blur_radius: item.blur_radius,
                        spread_radius: item.spread_radius,
                        color: c.to_rgba8(),
                    });
                    if let Some(ref mut txts) = texts {
                        txts.push(format!("{} {}", c.to_css_string(), item.geom_css));
                    }
                }
                style.paint.box_shadow = Some(Arc::from(layers));
                Some(texts.map(|t| t.join(", ")))
            }
            CompiledCompoundKind::TextShadow(src_layers) => {
                let mut layers = Vec::with_capacity(src_layers.len());
                let mut texts = (!is_current).then(|| Vec::with_capacity(src_layers.len()));
                for item in src_layers {
                    let c = item.color.eval(current_color)?;
                    layers.push(TextShadowLayer {
                        offset_x: item.offset_x,
                        offset_y: item.offset_y,
                        blur_radius: item.blur_radius,
                        color: c.to_rgba8(),
                    });
                    if let Some(ref mut txts) = texts {
                        txts.push(format!("{} {}", c.to_css_string(), item.geom_css));
                    }
                }
                style.paint.text_shadow = Some(Arc::from(layers));
                Some(texts.map(|t| t.join(", ")))
            }
            CompiledCompoundKind::ScrollbarColor { thumb, track } => {
                let t = thumb.eval(current_color)?;
                let k = track.eval(current_color)?;
                style.props.scrollbar_color = Some((t.to_rgba8(), k.to_rgba8()));
                Some((!is_current).then(|| format!("{} {}", t.to_css_string(), k.to_css_string())))
            }
            CompiledCompoundKind::UrlPaintFallback { url_text, fallback } => {
                let fb = fallback.eval(current_color)?;
                if prop == P::Fill {
                    style.paint.fill = None;
                } else {
                    style.paint.stroke = None;
                }
                Some((!is_current).then(|| format!("{url_text} {}", fb.to_css_string())))
            }
            CompiledCompoundKind::FilterList(items) => {
                let mut parts = Vec::with_capacity(items.len());
                let mut ops = Vec::with_capacity(items.len());
                let mut all_typed = true;
                for item in items {
                    match item {
                        CompiledFilterItem::Static { css, op } => {
                            parts.push(css.as_ref().to_owned());
                            if let Some(op) = *op {
                                ops.push(op);
                            } else {
                                all_typed = false;
                            }
                        }
                        CompiledFilterItem::DropShadow {
                            color,
                            offset_x,
                            offset_y,
                            blur_radius,
                            geom_css,
                        } => {
                            let c = color.eval(current_color)?;
                            parts.push(format!("drop-shadow({} {geom_css})", c.to_css_string()));
                            ops.push(FilterOp::DropShadow {
                                offset_x: *offset_x,
                                offset_y: *offset_y,
                                blur_radius: *blur_radius,
                                color: c.to_rgba8(),
                            });
                        }
                    }
                }
                let txt = if parts.is_empty() {
                    "none".to_owned()
                } else {
                    parts.join(" ")
                };
                let typed =
                    (matches!(prop, P::Filter | P::BackdropFilter) && all_typed && !ops.is_empty())
                        .then(|| Arc::from(ops));
                set_eff_str(style, &txt, "none", |e, x| {
                    if prop == P::Filter {
                        e.filter = x;
                    } else {
                        e.backdrop_filter = x;
                    }
                });
                if prop == P::Filter {
                    set_eff_opt(style, typed, |e, x| e.filter_ops = x);
                } else if prop == P::BackdropFilter {
                    set_eff_opt(style, typed, |e, x| e.backdrop_filter_ops = x);
                }
                Some((!is_current).then_some(txt))
            }
            CompiledCompoundKind::BackgroundImage {
                layers,
                typed_layers,
            } => {
                let mut rendered = Vec::with_capacity(layers.len());
                let mut evals = Vec::with_capacity(layers.len());
                for layer in layers {
                    let (txt, ev) = layer.eval(current_color)?;
                    rendered.push(txt);
                    evals.push(ev);
                }
                let is_single_none = rendered.len() == 1 && rendered[0] == "none";
                let txt = if is_single_none {
                    "none".to_owned()
                } else {
                    rendered.join(", ")
                };
                style.paint.background_image = (!is_single_none).then(|| Arc::from(txt.as_str()));
                let typed = if let Some(tpls) = typed_layers {
                    let mut out = Vec::with_capacity(tpls.len());
                    for (tpl, ev) in tpls.iter().zip(evals.iter()) {
                        out.push(tpl.rebuild(ev.as_ref())?);
                    }
                    Some(Arc::from(out))
                } else {
                    None
                };
                style.paint.set_bg_layer(typed, |b, v| b.images = v);
                Some((!is_current).then_some(txt))
            }
            CompiledCompoundKind::MaskImage {
                layers,
                typed_layers,
            } => {
                let mut rendered = Vec::with_capacity(layers.len());
                let mut evals = Vec::with_capacity(layers.len());
                for layer in layers {
                    let (txt, ev) = layer.eval(current_color)?;
                    rendered.push(txt);
                    evals.push(ev);
                }
                let is_single_none = rendered.len() == 1 && rendered[0] == "none";
                let txt = if is_single_none {
                    "none".to_owned()
                } else {
                    rendered.join(", ")
                };
                let img_text = (!is_single_none).then(|| Arc::from(txt.as_str()));
                let typed = if let Some(tpls) = typed_layers {
                    let mut out = Vec::with_capacity(tpls.len());
                    for (tpl, ev) in tpls.iter().zip(evals.iter()) {
                        out.push(tpl.rebuild(ev.as_ref())?);
                    }
                    Some(Arc::from(out))
                } else {
                    None
                };
                style.set_mask_layer(img_text, |m, v| m.image_text = v);
                style.set_mask_layer(typed, |m, v| m.images = v);
                Some((!is_current).then_some(txt))
            }
            CompiledCompoundKind::SingleImage(layer) => {
                let (txt, _) = layer.eval(current_color)?;
                Some((!is_current).then_some(txt))
            }
            CompiledCompoundKind::Content { items, alt_suffix } => {
                let mut parts = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        CompiledContentItem::Static(s) => parts.push(s.as_ref().to_owned()),
                        CompiledContentItem::Image(img) => {
                            let (txt, _) = img.eval(current_color)?;
                            parts.push(txt);
                        }
                    }
                }
                let main_txt = parts.join(" ");
                let txt = if let Some(alt) = alt_suffix {
                    format!("{main_txt} / {alt}")
                } else {
                    main_txt
                };
                style.props.content = (txt != "normal").then(|| Arc::from(txt.as_str()));
                style.props.content_val = ContentVal::Normal;
                Some((!is_current).then_some(txt))
            }
        }
    }
}

impl CompiledCompoundKind {
    fn format_template_css(&self) -> String {
        match self {
            Self::BoxShadow(layers) => layers
                .iter()
                .map(|l| format!("{} {}", l.color.format_template_css(), l.geom_css))
                .collect::<Vec<_>>()
                .join(", "),
            Self::TextShadow(layers) => layers
                .iter()
                .map(|l| format!("{} {}", l.color.format_template_css(), l.geom_css))
                .collect::<Vec<_>>()
                .join(", "),
            Self::ScrollbarColor { thumb, track } => {
                format!(
                    "{} {}",
                    thumb.format_template_css(),
                    track.format_template_css()
                )
            }
            Self::UrlPaintFallback { url_text, fallback } => {
                format!("{url_text} {}", fallback.format_template_css())
            }
            Self::FilterList(items) => items
                .iter()
                .map(|item| match item {
                    CompiledFilterItem::Static { css, .. } => css.as_ref().to_owned(),
                    CompiledFilterItem::DropShadow {
                        color, geom_css, ..
                    } => {
                        format!("drop-shadow({} {geom_css})", color.format_template_css())
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
            Self::BackgroundImage { layers, .. } | Self::MaskImage { layers, .. } => layers
                .iter()
                .map(CompiledImageLayer::format_template_css)
                .collect::<Vec<_>>()
                .join(", "),
            Self::SingleImage(layer) => layer.format_template_css(),
            Self::Content { items, alt_suffix } => {
                let main = items
                    .iter()
                    .map(|item| match item {
                        CompiledContentItem::Static(s) => s.as_ref().to_owned(),
                        CompiledContentItem::Image(img) => img.format_template_css(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if let Some(alt) = alt_suffix {
                    format!("{main} / {alt}")
                } else {
                    main
                }
            }
        }
    }
}

/// 强制配色下保留 `filter` / `backdrop-filter` / `mask-image`，但同步按最终前景色重算其中
/// 依赖 `currentColor` 的 `drop-shadow` / 渐变类型化 IR 与文本。
pub(crate) fn reapply_forced_colors_filter(
    style: &mut ComputedStyle,
    final_fg_eval: EvaluatedColor,
    record_trace: bool,
    traces: &mut std::collections::BTreeMap<String, super::resolve::PropertyTrace>,
) {
    for prop in [
        StandardProperty::Filter,
        StandardProperty::BackdropFilter,
        StandardProperty::MaskImage,
    ] {
        if let Some(super::resolve_current_color::CurrentColorTemplate::Compound(tmpl)) = style
            .cssom()
            .and_then(|c| c.current_color_exprs.as_ref())
            .and_then(|m| m.get(&prop))
            .cloned()
            && let Some(txt_opt) = tmpl.apply(prop, final_fg_eval, style, !record_trace)
        {
            style.clear_text_override(prop);
            if record_trace
                && let Some(txt) = txt_opt
                && let Some(tr) = traces.get_mut(prop.css_name())
            {
                tr.value = txt;
            }
        }
    }
}

/// 保留当前样式中所有非继承属性的辅助表条目，并与父级继承的同名条目合并。
pub(crate) fn retain_non_inherited_and_merge<V: Clone>(
    slot: &mut Option<Arc<std::collections::BTreeMap<StandardProperty, V>>>,
    from_inherited: Option<&Arc<std::collections::BTreeMap<StandardProperty, V>>>,
) {
    let mut kept: std::collections::BTreeMap<StandardProperty, V> = slot
        .as_ref()
        .map(|map| {
            map.iter()
                .filter(|(p, _)| !p.is_inherited())
                .map(|(&p, v)| (p, v.clone()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(inherited_map) = from_inherited {
        for (&p, v) in inherited_map.as_ref() {
            kept.insert(p, v.clone());
        }
    }
    *slot = (!kept.is_empty()).then(|| Arc::new(kept));
}
