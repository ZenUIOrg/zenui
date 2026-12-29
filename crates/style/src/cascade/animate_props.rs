//! S06 单属性差分、拷贝与连续插值分派表（animate 内部子模块）。

use super::*;

fn border_radius_pair(
    style: &ComputedStyle,
    prop: StandardProperty,
) -> (LengthPercentage, LengthPercentage) {
    let x = match prop {
        StandardProperty::BorderTopLeftRadius => style.paint.border_radius.top_left,
        StandardProperty::BorderTopRightRadius => style.paint.border_radius.top_right,
        StandardProperty::BorderBottomRightRadius => style.paint.border_radius.bottom_right,
        StandardProperty::BorderBottomLeftRadius => style.paint.border_radius.bottom_left,
        _ => LengthPercentage::default(),
    };
    let y = match style.paint.border_radius_y.as_deref() {
        Some(ry) => match prop {
            StandardProperty::BorderTopLeftRadius => ry.top_left,
            StandardProperty::BorderTopRightRadius => ry.top_right,
            StandardProperty::BorderBottomRightRadius => ry.bottom_right,
            StandardProperty::BorderBottomLeftRadius => ry.bottom_left,
            _ => x,
        },
        None => x,
    };
    (x, y)
}

fn write_border_radius_pair(
    dst: &mut ComputedStyle,
    prop: StandardProperty,
    x: LengthPercentage,
    y: LengthPercentage,
) {
    match prop {
        StandardProperty::BorderTopLeftRadius => dst.paint.border_radius.top_left = x,
        StandardProperty::BorderTopRightRadius => dst.paint.border_radius.top_right = x,
        StandardProperty::BorderBottomRightRadius => dst.paint.border_radius.bottom_right = x,
        StandardProperty::BorderBottomLeftRadius => dst.paint.border_radius.bottom_left = x,
        _ => return,
    }
    if x != y || dst.paint.border_radius_y.is_some() {
        let base = dst.paint.border_radius;
        let ry = dst
            .paint
            .border_radius_y
            .get_or_insert_with(|| Box::new(base));
        match prop {
            StandardProperty::BorderTopLeftRadius => ry.top_left = y,
            StandardProperty::BorderTopRightRadius => ry.top_right = y,
            StandardProperty::BorderBottomRightRadius => ry.bottom_right = y,
            StandardProperty::BorderBottomLeftRadius => ry.bottom_left = y,
            _ => {}
        }
        if **ry == dst.paint.border_radius {
            dst.paint.border_radius_y = None;
        }
    }
}

fn effective_transform_origin(style: &ComputedStyle) -> (LengthPercentage, LengthPercentage) {
    style
        .effects
        .as_deref()
        .and_then(|e| e.transform_origin)
        .unwrap_or((
            LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
            LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0)),
        ))
}

fn effective_translate(style: &ComputedStyle) -> (LengthPercentage, LengthPercentage) {
    style
        .effects
        .as_deref()
        .and_then(|e| e.translate)
        .unwrap_or((
            LengthPercentage::Px(FixedPx::ZERO),
            LengthPercentage::Px(FixedPx::ZERO),
        ))
}

fn effective_scale(style: &ComputedStyle) -> (FixedFactor, FixedFactor) {
    style
        .effects
        .as_deref()
        .and_then(|e| e.scale)
        .unwrap_or((FixedFactor::ONE, FixedFactor::ONE))
}

fn effective_rotate(style: &ComputedStyle) -> FixedDeg {
    style
        .effects
        .as_deref()
        .and_then(|e| e.rotate)
        .unwrap_or(FixedDeg::ZERO)
}

fn effects_mut(dst: &mut ComputedStyle) -> &mut Effects {
    Arc::make_mut(
        dst.effects
            .get_or_insert_with(|| Arc::new(Effects::default())),
    )
}

fn grid_mut(dst: &mut ComputedStyle) -> &mut GridTracks {
    Arc::make_mut(
        dst.grid
            .get_or_insert_with(|| Arc::new(GridTracks::default())),
    )
}

// ============================================================================
// 属性差分、连续性判定与单属性写入
// ============================================================================

/// 判断两个 [`ComputedStyle`] 在指定属性上的计算值是否不同。
#[must_use]
pub fn property_differs(a: &ComputedStyle, b: &ComputedStyle, prop: AnimatableProp) -> bool {
    use StandardProperty as P;
    let p = match prop {
        AnimatableProp::Standard(p) => p,
        AnimatableProp::Custom(id) => {
            let va = a.slots.as_deref().and_then(|s| s.values.get(&id));
            let vb = b.slots.as_deref().and_then(|s| s.values.get(&id));
            return va != vb;
        }
    };
    match p {
        P::Opacity => a.paint.opacity != b.paint.opacity,
        P::BackgroundColor => a.paint.background_color != b.paint.background_color,
        P::Color => a.text.color != b.text.color,
        P::BorderTopColor => a.paint.border_color.top != b.paint.border_color.top,
        P::BorderRightColor => a.paint.border_color.right != b.paint.border_color.right,
        P::BorderBottomColor => a.paint.border_color.bottom != b.paint.border_color.bottom,
        P::BorderLeftColor => a.paint.border_color.left != b.paint.border_color.left,
        P::OutlineColor => a.paint.outline_color != b.paint.outline_color,
        P::TextDecorationColor => a.text.text_decoration_color != b.text.text_decoration_color,
        P::AccentColor => a.paint.accent_color != b.paint.accent_color,
        P::CaretColor => a.paint.caret_color != b.paint.caret_color,
        P::ScrollbarColor => a.props.scrollbar_color != b.props.scrollbar_color,
        P::ScrollMarginTop => a.props.scroll_margin.top != b.props.scroll_margin.top,
        P::ScrollMarginRight => a.props.scroll_margin.right != b.props.scroll_margin.right,
        P::ScrollMarginBottom => a.props.scroll_margin.bottom != b.props.scroll_margin.bottom,
        P::ScrollMarginLeft => a.props.scroll_margin.left != b.props.scroll_margin.left,
        P::ScrollPaddingTop => a.props.scroll_padding.top != b.props.scroll_padding.top,
        P::ScrollPaddingRight => a.props.scroll_padding.right != b.props.scroll_padding.right,
        P::ScrollPaddingBottom => a.props.scroll_padding.bottom != b.props.scroll_padding.bottom,
        P::ScrollPaddingLeft => a.props.scroll_padding.left != b.props.scroll_padding.left,
        P::Fill => a.paint.fill != b.paint.fill,
        P::Stroke => a.paint.stroke != b.paint.stroke,
        P::StrokeWidth => a.paint.stroke_width != b.paint.stroke_width,
        P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => border_radius_pair(a, p) != border_radius_pair(b, p),
        P::CornerTopLeftShape
        | P::CornerTopRightShape
        | P::CornerBottomRightShape
        | P::CornerBottomLeftShape => super::super::corner_shape::corner_shape_differs(a, b, p),
        P::OutlineWidth => a.paint.outline_width != b.paint.outline_width,
        P::OutlineOffset => a.paint.outline_offset != b.paint.outline_offset,
        P::BoxShadow => a.paint.box_shadow != b.paint.box_shadow,
        P::TextShadow => a.paint.text_shadow != b.paint.text_shadow,
        P::Transform => {
            a.effects
                .as_deref()
                .and_then(|e| e.transform_ops.as_deref())
                != b.effects
                    .as_deref()
                    .and_then(|e| e.transform_ops.as_deref())
        }
        P::TransformOrigin => effective_transform_origin(a) != effective_transform_origin(b),
        P::Translate => effective_translate(a) != effective_translate(b),
        P::Scale => effective_scale(a) != effective_scale(b),
        P::Rotate => effective_rotate(a) != effective_rotate(b),
        P::Filter => {
            a.effects.as_deref().and_then(|e| e.filter_ops.as_deref())
                != b.effects.as_deref().and_then(|e| e.filter_ops.as_deref())
        }
        P::BackdropFilter => {
            a.effects
                .as_deref()
                .and_then(|e| e.backdrop_filter_ops.as_deref())
                != b.effects
                    .as_deref()
                    .and_then(|e| e.backdrop_filter_ops.as_deref())
        }
        P::MaskImage => {
            a.mask_layers().and_then(|m| m.images.as_deref())
                != b.mask_layers().and_then(|m| m.images.as_deref())
        }
        P::MaskMode => {
            a.mask_layers().and_then(|m| m.modes.as_deref())
                != b.mask_layers().and_then(|m| m.modes.as_deref())
        }
        P::MaskComposite => {
            a.mask_layers().and_then(|m| m.composites.as_deref())
                != b.mask_layers().and_then(|m| m.composites.as_deref())
        }
        P::MaskOrigin => {
            a.mask_layers().and_then(|m| m.origins.as_deref())
                != b.mask_layers().and_then(|m| m.origins.as_deref())
        }
        P::MaskClip => {
            a.mask_layers().and_then(|m| m.clips.as_deref())
                != b.mask_layers().and_then(|m| m.clips.as_deref())
        }
        P::MaskRepeat => {
            a.mask_layers().and_then(|m| m.repeats.as_deref())
                != b.mask_layers().and_then(|m| m.repeats.as_deref())
        }
        P::MaskSize => {
            a.mask_layers().and_then(|m| m.sizes.as_deref())
                != b.mask_layers().and_then(|m| m.sizes.as_deref())
        }
        P::MaskPosition => {
            a.mask_layers().and_then(|m| m.positions.as_deref())
                != b.mask_layers().and_then(|m| m.positions.as_deref())
        }
        P::ClipPath => {
            a.effects
                .as_deref()
                .and_then(|e| e.clip_path_val.as_deref())
                != b.effects
                    .as_deref()
                    .and_then(|e| e.clip_path_val.as_deref())
        }
        P::BackgroundPositionX => a.paint.background_position_x != b.paint.background_position_x,
        P::BackgroundPositionY => a.paint.background_position_y != b.paint.background_position_y,
        P::ObjectPosition => a.paint.object_position_val != b.paint.object_position_val,
        P::ZIndex => a.layout.z_index != b.layout.z_index,
        P::FontSize => a.text.font_size != b.text.font_size,
        P::FontWeight => a.text.font_weight != b.text.font_weight,
        P::FontStretch => a.text.font_stretch != b.text.font_stretch,
        P::LineHeight => a.text.line_height != b.text.line_height,
        P::LetterSpacing => a.text.letter_spacing != b.text.letter_spacing,
        P::WordSpacing => a.text.word_spacing != b.text.word_spacing,
        P::TextIndent => {
            a.text.text_indent != b.text.text_indent
                || a.text.text_indent_flags != b.text.text_indent_flags
        }
        P::TextUnderlineOffset => a.text.text_underline_offset != b.text.text_underline_offset,
        P::TextDecorationThickness => {
            a.text.text_decoration_thickness != b.text.text_decoration_thickness
        }
        P::TabSize => a.text.tab_size != b.text.tab_size,
        P::Width => a.layout.width != b.layout.width,
        P::Height => a.layout.height != b.layout.height,
        P::MinWidth => a.layout.min_width != b.layout.min_width,
        P::MaxWidth => a.layout.max_width != b.layout.max_width,
        P::MinHeight => a.layout.min_height != b.layout.min_height,
        P::MaxHeight => a.layout.max_height != b.layout.max_height,
        P::FlexBasis => a.layout.flex_basis != b.layout.flex_basis,
        P::FlexGrow => a.layout.flex_grow != b.layout.flex_grow,
        P::FlexShrink => a.layout.flex_shrink != b.layout.flex_shrink,
        P::MarginTop => a.layout.margin.top != b.layout.margin.top,
        P::MarginRight => a.layout.margin.right != b.layout.margin.right,
        P::MarginBottom => a.layout.margin.bottom != b.layout.margin.bottom,
        P::MarginLeft => a.layout.margin.left != b.layout.margin.left,
        P::PaddingTop => a.layout.padding.top != b.layout.padding.top,
        P::PaddingRight => a.layout.padding.right != b.layout.padding.right,
        P::PaddingBottom => a.layout.padding.bottom != b.layout.padding.bottom,
        P::PaddingLeft => a.layout.padding.left != b.layout.padding.left,
        P::Top => a.layout.insets.top != b.layout.insets.top,
        P::Right => a.layout.insets.right != b.layout.insets.right,
        P::Bottom => a.layout.insets.bottom != b.layout.insets.bottom,
        P::Left => a.layout.insets.left != b.layout.insets.left,
        P::BorderTopWidth => a.layout.border_width.top != b.layout.border_width.top,
        P::BorderRightWidth => a.layout.border_width.right != b.layout.border_width.right,
        P::BorderBottomWidth => a.layout.border_width.bottom != b.layout.border_width.bottom,
        P::BorderLeftWidth => a.layout.border_width.left != b.layout.border_width.left,
        P::RowGap => a.layout.row_gap != b.layout.row_gap,
        P::ColumnGap => a.layout.column_gap != b.layout.column_gap,
        P::AspectRatio => a.layout.aspect_ratio != b.layout.aspect_ratio,
        P::Order => a.layout.order != b.layout.order,
        P::GridTemplateColumns => {
            a.grid
                .as_deref()
                .and_then(|g| g.template_columns_typed.as_deref())
                != b.grid
                    .as_deref()
                    .and_then(|g| g.template_columns_typed.as_deref())
        }
        P::GridTemplateRows => {
            a.grid
                .as_deref()
                .and_then(|g| g.template_rows_typed.as_deref())
                != b.grid
                    .as_deref()
                    .and_then(|g| g.template_rows_typed.as_deref())
        }
        P::Visibility => a.layout.visibility != b.layout.visibility,
        P::Display => a.layout.display != b.layout.display,
        P::Position => a.layout.position != b.layout.position,
        P::BoxSizing => a.layout.box_sizing != b.layout.box_sizing,
        P::Isolation => a.layout.isolation != b.layout.isolation,
        P::OverflowX => a.layout.overflow_x != b.layout.overflow_x,
        P::OverflowY => a.layout.overflow_y != b.layout.overflow_y,
        P::OverscrollBehaviorX => a.layout.overscroll_x != b.layout.overscroll_x,
        P::OverscrollBehaviorY => a.layout.overscroll_y != b.layout.overscroll_y,
        P::ScrollbarGutter => a.props.scrollbar_gutter != b.props.scrollbar_gutter,
        P::ScrollSnapType => a.props.scroll_snap_type != b.props.scroll_snap_type,
        P::ScrollSnapAlign => a.props.scroll_snap_align != b.props.scroll_snap_align,
        P::ScrollSnapStop => a.props.scroll_snap_stop != b.props.scroll_snap_stop,
        P::ScrollBehavior => a.props.scroll_behavior != b.props.scroll_behavior,
        P::FlexDirection => a.layout.flex_direction != b.layout.flex_direction,
        P::FlexWrap => a.layout.flex_wrap != b.layout.flex_wrap,
        P::AlignContent => a.layout.align_content != b.layout.align_content,
        P::AlignItems => a.layout.align_items != b.layout.align_items,
        P::AlignSelf => a.layout.align_self != b.layout.align_self,
        P::JustifyContent => a.layout.justify_content != b.layout.justify_content,
        P::JustifyItems => a.layout.justify_items != b.layout.justify_items,
        P::JustifySelf => a.layout.justify_self != b.layout.justify_self,
        P::GridAutoFlow => a.layout.grid_auto_flow != b.layout.grid_auto_flow,
        P::BorderTopStyle => a.paint.border_style.top != b.paint.border_style.top,
        P::BorderRightStyle => a.paint.border_style.right != b.paint.border_style.right,
        P::BorderBottomStyle => a.paint.border_style.bottom != b.paint.border_style.bottom,
        P::BorderLeftStyle => a.paint.border_style.left != b.paint.border_style.left,
        P::OutlineStyle => a.paint.outline_style != b.paint.outline_style,
        P::MixBlendMode => {
            a.effects
                .as_deref()
                .map(|e| e.mix_blend_mode)
                .unwrap_or_default()
                != b.effects
                    .as_deref()
                    .map(|e| e.mix_blend_mode)
                    .unwrap_or_default()
        }
        P::BackgroundBlendMode => a.paint.background_blend_mode != b.paint.background_blend_mode,
        P::BackgroundRepeat => a.paint.background_repeat != b.paint.background_repeat,
        P::BackgroundOrigin => a.paint.background_origin != b.paint.background_origin,
        P::BackgroundClip => a.paint.background_clip != b.paint.background_clip,
        P::BackgroundAttachment => a.paint.background_attachment != b.paint.background_attachment,
        P::ObjectFit => a.paint.object_fit != b.paint.object_fit,
        P::TransformBox => {
            a.effects
                .as_deref()
                .map(|e| e.transform_box)
                .unwrap_or_default()
                != b.effects
                    .as_deref()
                    .map(|e| e.transform_box)
                    .unwrap_or_default()
        }
        P::PointerEvents => a.props.pointer_events != b.props.pointer_events,
        P::Cursor => a.props.cursor != b.props.cursor,
        P::UserSelect => a.props.user_select != b.props.user_select,
        P::FontStyle => a.text.font_style != b.text.font_style,
        P::FontVariantCaps => a.text.font_variant_caps != b.text.font_variant_caps,
        P::FontFeatureSettings => a.text.font_features != b.text.font_features,
        P::FontVariationSettings => a.text.font_variations != b.text.font_variations,
        P::TextAlign => a.text.text_align != b.text.text_align,
        P::TextTransform => a.text.text_transform != b.text.text_transform,
        P::TextOverflow => a.text.text_overflow != b.text.text_overflow,
        P::TextDecorationLine => a.text.text_decoration_line != b.text.text_decoration_line,
        P::TextDecorationStyle => a.text.text_decoration_style != b.text.text_decoration_style,
        P::TextWrapMode => a.text.text_wrap_mode != b.text.text_wrap_mode,
        P::TextWrapStyle => a.text.text_wrap_style != b.text.text_wrap_style,
        P::WhiteSpaceCollapse => a.text.white_space_collapse != b.text.white_space_collapse,
        P::WordBreak => a.text.word_break != b.text.word_break,
        P::OverflowWrap => a.text.overflow_wrap != b.text.overflow_wrap,
        P::Hyphens => a.text.hyphens != b.text.hyphens,
        P::WebkitFontSmoothing => a.text.font_smoothing != b.text.font_smoothing,
        _ => false,
    }
}

/// 判断标准属性是否可能携带符号化 `currentColor` 绑定。
const fn is_current_color_bearing(p: StandardProperty) -> bool {
    use StandardProperty as P;
    matches!(
        p,
        P::BackgroundColor
            | P::BorderTopColor
            | P::BorderRightColor
            | P::BorderBottomColor
            | P::BorderLeftColor
            | P::OutlineColor
            | P::TextDecorationColor
            | P::AccentColor
            | P::CaretColor
            | P::ScrollbarColor
            | P::Fill
            | P::Stroke
            | P::BoxShadow
            | P::TextShadow
            | P::Filter
            | P::BackdropFilter
            | P::MaskImage
    )
}

/// 将 `src` 在指定属性上的符号化 `currentColor` 标记同步到 `dst`。
fn sync_current_color_marker(src: &ComputedStyle, p: StandardProperty, dst: &mut ComputedStyle) {
    if !is_current_color_bearing(p) {
        return;
    }
    if let Some(tmpl) = src.current_color_template_owned(p) {
        dst.set_current_color_expr(p, tmpl);
    } else {
        dst.clear_current_color_expr(p);
    }
}

/// 将 `src` 在指定属性上的计算值原样复制到 `dst`（零额外重级联）。
pub fn copy_property_value(src: &ComputedStyle, prop: AnimatableProp, dst: &mut ComputedStyle) {
    use StandardProperty as P;
    let p = match prop {
        AnimatableProp::Standard(p) => p,
        AnimatableProp::Custom(id) => {
            if let Some(val) = src.slots.as_deref().and_then(|s| s.values.get(&id)) {
                Arc::make_mut(
                    dst.slots
                        .get_or_insert_with(|| Arc::new(RegisteredProps::default())),
                )
                .values
                .insert(id, val.clone());
            } else if let Some(ref mut slots) = dst.slots {
                Arc::make_mut(slots).values.remove(&id);
            }
            return;
        }
    };
    match p {
        P::Opacity => dst.paint.opacity = src.paint.opacity,
        P::BackgroundColor => dst.paint.background_color = src.paint.background_color,
        P::Color => dst.text.color = src.text.color,
        P::BorderTopColor => dst.paint.border_color.top = src.paint.border_color.top,
        P::BorderRightColor => dst.paint.border_color.right = src.paint.border_color.right,
        P::BorderBottomColor => dst.paint.border_color.bottom = src.paint.border_color.bottom,
        P::BorderLeftColor => dst.paint.border_color.left = src.paint.border_color.left,
        P::OutlineColor => dst.paint.outline_color = src.paint.outline_color,
        P::TextDecorationColor => dst.text.text_decoration_color = src.text.text_decoration_color,
        P::AccentColor => dst.paint.accent_color = src.paint.accent_color,
        P::CaretColor => dst.paint.caret_color = src.paint.caret_color,
        P::ScrollbarColor => dst.props.scrollbar_color = src.props.scrollbar_color,
        P::ScrollMarginTop => dst.props.scroll_margin.top = src.props.scroll_margin.top,
        P::ScrollMarginRight => dst.props.scroll_margin.right = src.props.scroll_margin.right,
        P::ScrollMarginBottom => dst.props.scroll_margin.bottom = src.props.scroll_margin.bottom,
        P::ScrollMarginLeft => dst.props.scroll_margin.left = src.props.scroll_margin.left,
        P::ScrollPaddingTop => dst.props.scroll_padding.top = src.props.scroll_padding.top,
        P::ScrollPaddingRight => dst.props.scroll_padding.right = src.props.scroll_padding.right,
        P::ScrollPaddingBottom => dst.props.scroll_padding.bottom = src.props.scroll_padding.bottom,
        P::ScrollPaddingLeft => dst.props.scroll_padding.left = src.props.scroll_padding.left,
        P::Fill => dst.paint.fill = src.paint.fill,
        P::Stroke => dst.paint.stroke = src.paint.stroke,
        P::StrokeWidth => dst.paint.stroke_width = src.paint.stroke_width,
        P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => {
            let (x, y) = border_radius_pair(src, p);
            write_border_radius_pair(dst, p, x, y);
        }
        P::CornerTopLeftShape
        | P::CornerTopRightShape
        | P::CornerBottomRightShape
        | P::CornerBottomLeftShape => {
            super::super::corner_shape::copy_corner_shape_prop(src, dst, p)
        }
        P::OutlineWidth => dst.paint.outline_width = src.paint.outline_width,
        P::OutlineOffset => dst.paint.outline_offset = src.paint.outline_offset,
        P::BoxShadow => dst.paint.box_shadow = src.paint.box_shadow.clone(),
        P::TextShadow => dst.paint.text_shadow = src.paint.text_shadow.clone(),
        P::Transform => {
            let ops = src.effects.as_deref().and_then(|e| e.transform_ops.clone());
            if ops.is_some() || dst.effects.is_some() {
                effects_mut(dst).transform_ops = ops;
            }
        }
        P::TransformOrigin => {
            let origin = src.effects.as_deref().and_then(|e| e.transform_origin);
            if origin.is_some() || dst.effects.is_some() {
                effects_mut(dst).transform_origin = origin;
            }
        }
        P::Translate => {
            let tr = src.effects.as_deref().and_then(|e| e.translate);
            if tr.is_some() || dst.effects.is_some() {
                effects_mut(dst).translate = tr;
            }
        }
        P::Scale => {
            let sc = src.effects.as_deref().and_then(|e| e.scale);
            if sc.is_some() || dst.effects.is_some() {
                effects_mut(dst).scale = sc;
            }
        }
        P::Rotate => {
            let rot = src.effects.as_deref().and_then(|e| e.rotate);
            if rot.is_some() || dst.effects.is_some() {
                effects_mut(dst).rotate = rot;
            }
        }
        P::Filter => {
            let ops = src.effects.as_deref().and_then(|e| e.filter_ops.clone());
            if ops.is_some() || dst.effects.is_some() {
                effects_mut(dst).filter_ops = ops;
            }
        }
        P::BackdropFilter => {
            let ops = src
                .effects
                .as_deref()
                .and_then(|e| e.backdrop_filter_ops.clone());
            if ops.is_some() || dst.effects.is_some() {
                effects_mut(dst).backdrop_filter_ops = ops;
            }
        }
        P::MaskImage
        | P::MaskMode
        | P::MaskComposite
        | P::MaskOrigin
        | P::MaskClip
        | P::MaskRepeat
        | P::MaskSize
        | P::MaskPosition => {
            crate::cascade::computed_mask::inherit_mask_layer_prop(p, dst, src);
        }
        P::ClipPath => {
            let cp = src.effects.as_deref().and_then(|e| e.clip_path_val.clone());
            if cp.is_some() || dst.effects.is_some() {
                effects_mut(dst).clip_path_val = cp;
            }
        }
        P::BackgroundPositionX => dst.paint.background_position_x = src.paint.background_position_x,
        P::BackgroundPositionY => dst.paint.background_position_y = src.paint.background_position_y,
        P::ObjectPosition => dst.paint.object_position_val = src.paint.object_position_val,
        P::ZIndex => dst.layout.z_index = src.layout.z_index,
        P::FontSize => dst.text.font_size = src.text.font_size,
        P::FontWeight => dst.text.font_weight = src.text.font_weight,
        P::FontStretch => dst.text.font_stretch = src.text.font_stretch,
        P::LineHeight => dst.text.line_height = src.text.line_height,
        P::LetterSpacing => dst.text.letter_spacing = src.text.letter_spacing,
        P::WordSpacing => dst.text.word_spacing = src.text.word_spacing,
        P::TextIndent => {
            dst.text.text_indent = src.text.text_indent;
            dst.text.text_indent_flags = src.text.text_indent_flags;
        }
        P::TextUnderlineOffset => dst.text.text_underline_offset = src.text.text_underline_offset,
        P::TextDecorationThickness => {
            dst.text.text_decoration_thickness = src.text.text_decoration_thickness
        }
        P::TabSize => dst.text.tab_size = src.text.tab_size,
        P::Width => dst.layout.width = src.layout.width,
        P::Height => dst.layout.height = src.layout.height,
        P::MinWidth => dst.layout.min_width = src.layout.min_width,
        P::MaxWidth => dst.layout.max_width = src.layout.max_width,
        P::MinHeight => dst.layout.min_height = src.layout.min_height,
        P::MaxHeight => dst.layout.max_height = src.layout.max_height,
        P::FlexBasis => dst.layout.flex_basis = src.layout.flex_basis,
        P::FlexGrow => dst.layout.flex_grow = src.layout.flex_grow,
        P::FlexShrink => dst.layout.flex_shrink = src.layout.flex_shrink,
        P::MarginTop => dst.layout.margin.top = src.layout.margin.top,
        P::MarginRight => dst.layout.margin.right = src.layout.margin.right,
        P::MarginBottom => dst.layout.margin.bottom = src.layout.margin.bottom,
        P::MarginLeft => dst.layout.margin.left = src.layout.margin.left,
        P::PaddingTop => dst.layout.padding.top = src.layout.padding.top,
        P::PaddingRight => dst.layout.padding.right = src.layout.padding.right,
        P::PaddingBottom => dst.layout.padding.bottom = src.layout.padding.bottom,
        P::PaddingLeft => dst.layout.padding.left = src.layout.padding.left,
        P::Top => dst.layout.insets.top = src.layout.insets.top,
        P::Right => dst.layout.insets.right = src.layout.insets.right,
        P::Bottom => dst.layout.insets.bottom = src.layout.insets.bottom,
        P::Left => dst.layout.insets.left = src.layout.insets.left,
        P::BorderTopWidth => dst.layout.border_width.top = src.layout.border_width.top,
        P::BorderRightWidth => dst.layout.border_width.right = src.layout.border_width.right,
        P::BorderBottomWidth => dst.layout.border_width.bottom = src.layout.border_width.bottom,
        P::BorderLeftWidth => dst.layout.border_width.left = src.layout.border_width.left,
        P::RowGap => dst.layout.row_gap = src.layout.row_gap,
        P::ColumnGap => dst.layout.column_gap = src.layout.column_gap,
        P::AspectRatio => dst.layout.aspect_ratio = src.layout.aspect_ratio,
        P::Order => dst.layout.order = src.layout.order,
        P::GridTemplateColumns => {
            let cols = src
                .grid
                .as_deref()
                .and_then(|g| g.template_columns_typed.clone());
            if cols.is_some() || dst.grid.is_some() {
                grid_mut(dst).template_columns_typed = cols;
            }
        }
        P::GridTemplateRows => {
            let rows = src
                .grid
                .as_deref()
                .and_then(|g| g.template_rows_typed.clone());
            if rows.is_some() || dst.grid.is_some() {
                grid_mut(dst).template_rows_typed = rows;
            }
        }
        P::Visibility => dst.layout.visibility = src.layout.visibility,
        P::Display => dst.layout.display = src.layout.display,
        P::Position => dst.layout.position = src.layout.position,
        P::BoxSizing => dst.layout.box_sizing = src.layout.box_sizing,
        P::Isolation => dst.layout.isolation = src.layout.isolation,
        P::OverflowX => dst.layout.overflow_x = src.layout.overflow_x,
        P::OverflowY => dst.layout.overflow_y = src.layout.overflow_y,
        P::OverscrollBehaviorX => dst.layout.overscroll_x = src.layout.overscroll_x,
        P::OverscrollBehaviorY => dst.layout.overscroll_y = src.layout.overscroll_y,
        P::ScrollbarGutter => dst.props.scrollbar_gutter = src.props.scrollbar_gutter,
        P::ScrollSnapType => dst.props.scroll_snap_type = src.props.scroll_snap_type,
        P::ScrollSnapAlign => dst.props.scroll_snap_align = src.props.scroll_snap_align,
        P::ScrollSnapStop => dst.props.scroll_snap_stop = src.props.scroll_snap_stop,
        P::ScrollBehavior => dst.props.scroll_behavior = src.props.scroll_behavior,
        P::FlexDirection => dst.layout.flex_direction = src.layout.flex_direction,
        P::FlexWrap => dst.layout.flex_wrap = src.layout.flex_wrap,
        P::AlignContent => dst.layout.align_content = src.layout.align_content,
        P::AlignItems => dst.layout.align_items = src.layout.align_items,
        P::AlignSelf => dst.layout.align_self = src.layout.align_self,
        P::JustifyContent => dst.layout.justify_content = src.layout.justify_content,
        P::JustifyItems => dst.layout.justify_items = src.layout.justify_items,
        P::JustifySelf => dst.layout.justify_self = src.layout.justify_self,
        P::GridAutoFlow => dst.layout.grid_auto_flow = src.layout.grid_auto_flow,
        P::BorderTopStyle => dst.paint.border_style.top = src.paint.border_style.top,
        P::BorderRightStyle => dst.paint.border_style.right = src.paint.border_style.right,
        P::BorderBottomStyle => dst.paint.border_style.bottom = src.paint.border_style.bottom,
        P::BorderLeftStyle => dst.paint.border_style.left = src.paint.border_style.left,
        P::OutlineStyle => dst.paint.outline_style = src.paint.outline_style,
        P::MixBlendMode => {
            let mb = src
                .effects
                .as_deref()
                .map(|e| e.mix_blend_mode)
                .unwrap_or_default();
            if mb != Default::default() || dst.effects.is_some() {
                effects_mut(dst).mix_blend_mode = mb;
            }
        }
        P::BackgroundBlendMode => dst.paint.background_blend_mode = src.paint.background_blend_mode,
        P::BackgroundRepeat => dst.paint.background_repeat = src.paint.background_repeat,
        P::BackgroundOrigin => dst.paint.background_origin = src.paint.background_origin,
        P::BackgroundClip => dst.paint.background_clip = src.paint.background_clip,
        P::BackgroundAttachment => {
            dst.paint.background_attachment = src.paint.background_attachment
        }
        P::ObjectFit => dst.paint.object_fit = src.paint.object_fit,
        P::TransformBox => {
            let tb = src
                .effects
                .as_deref()
                .map(|e| e.transform_box)
                .unwrap_or_default();
            if tb != Default::default() || dst.effects.is_some() {
                effects_mut(dst).transform_box = tb;
            }
        }
        P::PointerEvents => dst.props.pointer_events = src.props.pointer_events,
        P::Cursor => dst.props.cursor = src.props.cursor,
        P::UserSelect => dst.props.user_select = src.props.user_select,
        P::FontStyle => dst.text.font_style = src.text.font_style,
        P::FontVariantCaps => dst.text.font_variant_caps = src.text.font_variant_caps,
        P::FontFeatureSettings => dst.text.font_features = src.text.font_features,
        P::FontVariationSettings => dst.text.font_variations = src.text.font_variations,
        P::TextAlign => dst.text.text_align = src.text.text_align,
        P::TextTransform => dst.text.text_transform = src.text.text_transform,
        P::TextOverflow => dst.text.text_overflow = src.text.text_overflow,
        P::TextDecorationLine => dst.text.text_decoration_line = src.text.text_decoration_line,
        P::TextDecorationStyle => dst.text.text_decoration_style = src.text.text_decoration_style,
        P::TextWrapMode => dst.text.text_wrap_mode = src.text.text_wrap_mode,
        P::TextWrapStyle => dst.text.text_wrap_style = src.text.text_wrap_style,
        P::WhiteSpaceCollapse => dst.text.white_space_collapse = src.text.white_space_collapse,
        P::WordBreak => dst.text.word_break = src.text.word_break,
        P::OverflowWrap => dst.text.overflow_wrap = src.text.overflow_wrap,
        P::Hyphens => dst.text.hyphens = src.text.hyphens,
        P::WebkitFontSmoothing => dst.text.font_smoothing = src.text.font_smoothing,
        _ => {}
    }
    sync_current_color_marker(src, p, dst);
}

/// 尝试连续插值单个属性并写入 `dst`；返回 `true` 表示支持连续插值且已写入，
/// 返回 `false` 表示该属性或该对端点值不可连续插值（须走离散策略）。
pub(super) fn try_interpolate_continuous(
    from: &ComputedStyle,
    to: &ComputedStyle,
    prop: AnimatableProp,
    t: f64,
    dst: &mut ComputedStyle,
) -> bool {
    use StandardProperty as P;
    let p = match prop {
        AnimatableProp::Standard(p) => p,
        AnimatableProp::Custom(id) => {
            let Some(va) = from.slots.as_deref().and_then(|s| s.values.get(&id)) else {
                return false;
            };
            let Some(vb) = to.slots.as_deref().and_then(|s| s.values.get(&id)) else {
                return false;
            };
            let Some(val) = interpolate_custom_prop_value_cont(va, vb, t) else {
                return false;
            };
            Arc::make_mut(
                dst.slots
                    .get_or_insert_with(|| Arc::new(RegisteredProps::default())),
            )
            .values
            .insert(id, val);
            return true;
        }
    };
    let ok = match p {
        P::Opacity => {
            let v = interpolate_fixed_factor(from.paint.opacity, to.paint.opacity, t);
            dst.paint.opacity = FixedFactor::from_f64(v.to_f64().clamp(0.0, 1.0));
            true
        }
        P::BackgroundColor => {
            dst.paint.background_color =
                interpolate_color_oklab(from.paint.background_color, to.paint.background_color, t);
            true
        }
        P::Color => {
            dst.text.color = interpolate_color_oklab(from.text.color, to.text.color, t);
            if dst.cssom.is_some() {
                dst.set_color_exact(None);
                dst.set_color_css(None);
            }
            true
        }
        P::BorderTopColor => {
            dst.paint.border_color.top =
                interpolate_color_oklab(from.paint.border_color.top, to.paint.border_color.top, t);
            true
        }
        P::BorderRightColor => {
            dst.paint.border_color.right = interpolate_color_oklab(
                from.paint.border_color.right,
                to.paint.border_color.right,
                t,
            );
            true
        }
        P::BorderBottomColor => {
            dst.paint.border_color.bottom = interpolate_color_oklab(
                from.paint.border_color.bottom,
                to.paint.border_color.bottom,
                t,
            );
            true
        }
        P::BorderLeftColor => {
            dst.paint.border_color.left = interpolate_color_oklab(
                from.paint.border_color.left,
                to.paint.border_color.left,
                t,
            );
            true
        }
        P::OutlineColor => {
            dst.paint.outline_color =
                interpolate_color_oklab(from.paint.outline_color, to.paint.outline_color, t);
            true
        }
        P::TextDecorationColor => {
            dst.text.text_decoration_color = interpolate_color_oklab(
                from.text.text_decoration_color,
                to.text.text_decoration_color,
                t,
            );
            true
        }
        P::AccentColor => {
            let Some(v) =
                interpolate_color_opt_cont(from.paint.accent_color, to.paint.accent_color, t)
            else {
                return false;
            };
            dst.paint.accent_color = v;
            true
        }
        P::CaretColor => {
            let Some(v) =
                interpolate_color_opt_cont(from.paint.caret_color, to.paint.caret_color, t)
            else {
                return false;
            };
            dst.paint.caret_color = v;
            true
        }
        P::ScrollbarColor => match (from.props.scrollbar_color, to.props.scrollbar_color) {
            (Some((fa, fb)), Some((ta, tb))) => {
                dst.props.scrollbar_color = Some((
                    interpolate_color_oklab(fa, ta, t),
                    interpolate_color_oklab(fb, tb, t),
                ));
                true
            }
            (None, None) => {
                dst.props.scrollbar_color = None;
                true
            }
            _ => false,
        },
        P::ScrollMarginTop | P::ScrollMarginRight | P::ScrollMarginBottom | P::ScrollMarginLeft => {
            let (a, b, out) = match p {
                P::ScrollMarginTop => (
                    from.props.scroll_margin.top,
                    to.props.scroll_margin.top,
                    &mut dst.props.scroll_margin.top,
                ),
                P::ScrollMarginRight => (
                    from.props.scroll_margin.right,
                    to.props.scroll_margin.right,
                    &mut dst.props.scroll_margin.right,
                ),
                P::ScrollMarginBottom => (
                    from.props.scroll_margin.bottom,
                    to.props.scroll_margin.bottom,
                    &mut dst.props.scroll_margin.bottom,
                ),
                _ => (
                    from.props.scroll_margin.left,
                    to.props.scroll_margin.left,
                    &mut dst.props.scroll_margin.left,
                ),
            };
            *out = interpolate_fixed_px(a, b, t, false);
            true
        }
        P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft => {
            let (a, b, out) = match p {
                P::ScrollPaddingTop => (
                    from.props.scroll_padding.top,
                    to.props.scroll_padding.top,
                    &mut dst.props.scroll_padding.top,
                ),
                P::ScrollPaddingRight => (
                    from.props.scroll_padding.right,
                    to.props.scroll_padding.right,
                    &mut dst.props.scroll_padding.right,
                ),
                P::ScrollPaddingBottom => (
                    from.props.scroll_padding.bottom,
                    to.props.scroll_padding.bottom,
                    &mut dst.props.scroll_padding.bottom,
                ),
                _ => (
                    from.props.scroll_padding.left,
                    to.props.scroll_padding.left,
                    &mut dst.props.scroll_padding.left,
                ),
            };
            let Some(v) = interpolate_lp_or_auto(a, b, t, true) else {
                return false;
            };
            *out = v;
            true
        }
        P::Fill => {
            let Some(v) = interpolate_color_opt_cont(from.paint.fill, to.paint.fill, t) else {
                return false;
            };
            dst.paint.fill = v;
            true
        }
        P::Stroke => {
            let Some(v) = interpolate_color_opt_cont(from.paint.stroke, to.paint.stroke, t) else {
                return false;
            };
            dst.paint.stroke = v;
            true
        }
        P::StrokeWidth => {
            let Some(v) = interpolate_length_percentage(
                from.paint.stroke_width,
                to.paint.stroke_width,
                t,
                true,
            ) else {
                return false;
            };
            dst.paint.stroke_width = v;
            true
        }
        P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => {
            let (ax, ay) = border_radius_pair(from, p);
            let (bx, by) = border_radius_pair(to, p);
            let (Some(x), Some(y)) = (
                interpolate_length_percentage(ax, bx, t, true),
                interpolate_length_percentage(ay, by, t, true),
            ) else {
                return false;
            };
            write_border_radius_pair(dst, p, x, y);
            true
        }
        P::CornerTopLeftShape
        | P::CornerTopRightShape
        | P::CornerBottomRightShape
        | P::CornerBottomLeftShape => {
            super::super::corner_shape::interpolate_corner_shape_prop(from, to, t, dst, p)
        }
        P::OutlineWidth => {
            dst.paint.outline_width =
                interpolate_fixed_px(from.paint.outline_width, to.paint.outline_width, t, true);
            true
        }
        P::OutlineOffset => {
            dst.paint.outline_offset =
                interpolate_fixed_px(from.paint.outline_offset, to.paint.outline_offset, t, false);
            true
        }
        P::BoxShadow => {
            let Some(v) = interpolate_box_shadows_cont(
                from.paint.box_shadow.as_deref(),
                to.paint.box_shadow.as_deref(),
                t,
            ) else {
                return false;
            };
            dst.paint.box_shadow = v;
            true
        }
        P::TextShadow => {
            dst.paint.text_shadow = interpolate_text_shadows(
                from.paint.text_shadow.as_deref(),
                to.paint.text_shadow.as_deref(),
                t,
            );
            true
        }
        P::Transform => {
            let Some(v) = interpolate_transform_ops_cont(
                from.effects
                    .as_deref()
                    .and_then(|e| e.transform_ops.as_deref()),
                to.effects
                    .as_deref()
                    .and_then(|e| e.transform_ops.as_deref()),
                t,
            ) else {
                return false;
            };
            if v.is_some() || dst.effects.is_some() {
                effects_mut(dst).transform_ops = v;
            }
            true
        }
        P::TransformOrigin => {
            let (ax, ay) = effective_transform_origin(from);
            let (bx, by) = effective_transform_origin(to);
            let (Some(x), Some(y)) = (
                interpolate_length_percentage(ax, bx, t, false),
                interpolate_length_percentage(ay, by, t, false),
            ) else {
                return false;
            };
            effects_mut(dst).transform_origin = Some((x, y));
            true
        }
        P::Translate => {
            let (ax, ay) = effective_translate(from);
            let (bx, by) = effective_translate(to);
            let (Some(x), Some(y)) = (
                interpolate_length_percentage(ax, bx, t, false),
                interpolate_length_percentage(ay, by, t, false),
            ) else {
                return false;
            };
            effects_mut(dst).translate = Some((x, y));
            true
        }
        P::Scale => {
            let (ax, ay) = effective_scale(from);
            let (bx, by) = effective_scale(to);
            effects_mut(dst).scale = Some((
                interpolate_fixed_factor(ax, bx, t),
                interpolate_fixed_factor(ay, by, t),
            ));
            true
        }
        P::Rotate => {
            let a = effective_rotate(from);
            let b = effective_rotate(to);
            effects_mut(dst).rotate = Some(interpolate_fixed_deg(a, b, t));
            true
        }
        P::Filter => {
            let Some(v) = interpolate_filter_ops_cont(
                from.effects
                    .as_deref()
                    .and_then(|e| e.filter_ops.as_deref()),
                to.effects.as_deref().and_then(|e| e.filter_ops.as_deref()),
                t,
            ) else {
                return false;
            };
            if v.is_some() || dst.effects.is_some() {
                effects_mut(dst).filter_ops = v;
            }
            true
        }
        P::BackdropFilter => {
            let Some(v) = interpolate_filter_ops_cont(
                from.effects
                    .as_deref()
                    .and_then(|e| e.backdrop_filter_ops.as_deref()),
                to.effects
                    .as_deref()
                    .and_then(|e| e.backdrop_filter_ops.as_deref()),
                t,
            ) else {
                return false;
            };
            if v.is_some() || dst.effects.is_some() {
                effects_mut(dst).backdrop_filter_ops = v;
            }
            true
        }
        P::MaskPosition => {
            let Some(v) = interpolate_mask_positions_cont(
                from.mask_layers().and_then(|m| m.positions.as_deref()),
                to.mask_layers().and_then(|m| m.positions.as_deref()),
                t,
            ) else {
                return false;
            };
            dst.set_mask_layer(v, |m, x| m.positions = x);
            true
        }
        P::MaskSize => {
            let Some(v) = interpolate_mask_sizes_cont(
                from.mask_layers().and_then(|m| m.sizes.as_deref()),
                to.mask_layers().and_then(|m| m.sizes.as_deref()),
                t,
            ) else {
                return false;
            };
            dst.set_mask_layer(v, |m, x| m.sizes = x);
            true
        }
        P::ClipPath => {
            let Some(v) = interpolate_clip_path_cont(
                from.effects
                    .as_deref()
                    .and_then(|e| e.clip_path_val.as_deref()),
                to.effects
                    .as_deref()
                    .and_then(|e| e.clip_path_val.as_deref()),
                t,
            ) else {
                return false;
            };
            if v.is_some() || dst.effects.is_some() {
                effects_mut(dst).clip_path_val = v;
            }
            true
        }
        P::BackgroundPositionX => {
            let Some(v) = interpolate_length_percentage(
                from.paint.background_position_x,
                to.paint.background_position_x,
                t,
                false,
            ) else {
                return false;
            };
            dst.paint.background_position_x = v;
            true
        }
        P::BackgroundPositionY => {
            let Some(v) = interpolate_length_percentage(
                from.paint.background_position_y,
                to.paint.background_position_y,
                t,
                false,
            ) else {
                return false;
            };
            dst.paint.background_position_y = v;
            true
        }
        P::ObjectPosition => {
            let (Some(x), Some(y)) = (
                interpolate_length_percentage(
                    from.paint.object_position_val.x,
                    to.paint.object_position_val.x,
                    t,
                    false,
                ),
                interpolate_length_percentage(
                    from.paint.object_position_val.y,
                    to.paint.object_position_val.y,
                    t,
                    false,
                ),
            ) else {
                return false;
            };
            dst.paint.object_position_val = ObjectPositionVal { x, y };
            true
        }
        P::ZIndex => {
            let Some(v) = interpolate_z_index(from.layout.z_index, to.layout.z_index, t) else {
                return false;
            };
            dst.layout.z_index = v;
            true
        }
        P::FontSize => {
            dst.text.font_size =
                interpolate_fixed_px(from.text.font_size, to.text.font_size, t, true);
            true
        }
        P::FontWeight => {
            let w = f64::from(from.text.font_weight)
                + (f64::from(to.text.font_weight) - f64::from(from.text.font_weight)) * t;
            dst.text.font_weight = w.round().clamp(1.0, 1000.0) as u16;
            true
        }
        P::FontStretch => {
            dst.text.font_stretch =
                interpolate_fixed_percent(from.text.font_stretch, to.text.font_stretch, t, true);
            true
        }
        P::LineHeight => {
            let Some(v) = interpolate_line_height(from.text.line_height, to.text.line_height, t)
            else {
                return false;
            };
            dst.text.line_height = v;
            true
        }
        P::LetterSpacing => {
            let Some(v) = interpolate_spacing(from.text.letter_spacing, to.text.letter_spacing, t)
            else {
                return false;
            };
            dst.text.letter_spacing = v;
            true
        }
        P::WordSpacing => {
            let Some(v) = interpolate_spacing(from.text.word_spacing, to.text.word_spacing, t)
            else {
                return false;
            };
            dst.text.word_spacing = v;
            true
        }
        P::TextIndent => {
            if from.text.text_indent_flags != to.text.text_indent_flags {
                return false;
            }
            let Some(v) =
                interpolate_length_percentage(from.text.text_indent, to.text.text_indent, t, false)
            else {
                return false;
            };
            dst.text.text_indent = v;
            dst.text.text_indent_flags = from.text.text_indent_flags;
            true
        }
        P::TextUnderlineOffset => {
            let Some(v) = interpolate_lp_or_auto(
                from.text.text_underline_offset,
                to.text.text_underline_offset,
                t,
                false,
            ) else {
                return false;
            };
            dst.text.text_underline_offset = v;
            true
        }
        P::TextDecorationThickness => {
            let Some(v) = interpolate_text_decoration_thickness(
                from.text.text_decoration_thickness,
                to.text.text_decoration_thickness,
                t,
            ) else {
                return false;
            };
            dst.text.text_decoration_thickness = v;
            true
        }
        P::TabSize => {
            let Some(v) = interpolate_tab_size(from.text.tab_size, to.text.tab_size, t) else {
                return false;
            };
            dst.text.tab_size = v;
            true
        }
        P::Width => {
            let Some(v) = interpolate_size_value(from.layout.width, to.layout.width, t) else {
                return false;
            };
            dst.layout.width = v;
            true
        }
        P::Height => {
            let Some(v) = interpolate_size_value(from.layout.height, to.layout.height, t) else {
                return false;
            };
            dst.layout.height = v;
            true
        }
        P::MinWidth => {
            let Some(v) = interpolate_size_value(from.layout.min_width, to.layout.min_width, t)
            else {
                return false;
            };
            dst.layout.min_width = v;
            true
        }
        P::MaxWidth => {
            let Some(v) = interpolate_size_value(from.layout.max_width, to.layout.max_width, t)
            else {
                return false;
            };
            dst.layout.max_width = v;
            true
        }
        P::MinHeight => {
            let Some(v) = interpolate_size_value(from.layout.min_height, to.layout.min_height, t)
            else {
                return false;
            };
            dst.layout.min_height = v;
            true
        }
        P::MaxHeight => {
            let Some(v) = interpolate_size_value(from.layout.max_height, to.layout.max_height, t)
            else {
                return false;
            };
            dst.layout.max_height = v;
            true
        }
        P::FlexBasis => {
            let Some(v) = interpolate_size_value(from.layout.flex_basis, to.layout.flex_basis, t)
            else {
                return false;
            };
            dst.layout.flex_basis = v;
            true
        }
        P::FlexGrow => {
            let v = interpolate_fixed_factor(from.layout.flex_grow, to.layout.flex_grow, t);
            dst.layout.flex_grow = FixedFactor::from_f64(v.to_f64().max(0.0));
            true
        }
        P::FlexShrink => {
            let v = interpolate_fixed_factor(from.layout.flex_shrink, to.layout.flex_shrink, t);
            dst.layout.flex_shrink = FixedFactor::from_f64(v.to_f64().max(0.0));
            true
        }
        P::MarginTop => {
            let Some(v) =
                interpolate_lp_or_auto(from.layout.margin.top, to.layout.margin.top, t, false)
            else {
                return false;
            };
            dst.layout.margin.top = v;
            true
        }
        P::MarginRight => {
            let Some(v) =
                interpolate_lp_or_auto(from.layout.margin.right, to.layout.margin.right, t, false)
            else {
                return false;
            };
            dst.layout.margin.right = v;
            true
        }
        P::MarginBottom => {
            let Some(v) = interpolate_lp_or_auto(
                from.layout.margin.bottom,
                to.layout.margin.bottom,
                t,
                false,
            ) else {
                return false;
            };
            dst.layout.margin.bottom = v;
            true
        }
        P::MarginLeft => {
            let Some(v) =
                interpolate_lp_or_auto(from.layout.margin.left, to.layout.margin.left, t, false)
            else {
                return false;
            };
            dst.layout.margin.left = v;
            true
        }
        P::PaddingTop => {
            let Some(v) = interpolate_length_percentage(
                from.layout.padding.top,
                to.layout.padding.top,
                t,
                true,
            ) else {
                return false;
            };
            dst.layout.padding.top = v;
            true
        }
        P::PaddingRight => {
            let Some(v) = interpolate_length_percentage(
                from.layout.padding.right,
                to.layout.padding.right,
                t,
                true,
            ) else {
                return false;
            };
            dst.layout.padding.right = v;
            true
        }
        P::PaddingBottom => {
            let Some(v) = interpolate_length_percentage(
                from.layout.padding.bottom,
                to.layout.padding.bottom,
                t,
                true,
            ) else {
                return false;
            };
            dst.layout.padding.bottom = v;
            true
        }
        P::PaddingLeft => {
            let Some(v) = interpolate_length_percentage(
                from.layout.padding.left,
                to.layout.padding.left,
                t,
                true,
            ) else {
                return false;
            };
            dst.layout.padding.left = v;
            true
        }
        P::Top => {
            let Some(v) =
                interpolate_lp_or_auto(from.layout.insets.top, to.layout.insets.top, t, false)
            else {
                return false;
            };
            dst.layout.insets.top = v;
            true
        }
        P::Right => {
            let Some(v) =
                interpolate_lp_or_auto(from.layout.insets.right, to.layout.insets.right, t, false)
            else {
                return false;
            };
            dst.layout.insets.right = v;
            true
        }
        P::Bottom => {
            let Some(v) = interpolate_lp_or_auto(
                from.layout.insets.bottom,
                to.layout.insets.bottom,
                t,
                false,
            ) else {
                return false;
            };
            dst.layout.insets.bottom = v;
            true
        }
        P::Left => {
            let Some(v) =
                interpolate_lp_or_auto(from.layout.insets.left, to.layout.insets.left, t, false)
            else {
                return false;
            };
            dst.layout.insets.left = v;
            true
        }
        P::BorderTopWidth => {
            dst.layout.border_width.top = interpolate_fixed_px(
                from.layout.border_width.top,
                to.layout.border_width.top,
                t,
                true,
            );
            true
        }
        P::BorderRightWidth => {
            dst.layout.border_width.right = interpolate_fixed_px(
                from.layout.border_width.right,
                to.layout.border_width.right,
                t,
                true,
            );
            true
        }
        P::BorderBottomWidth => {
            dst.layout.border_width.bottom = interpolate_fixed_px(
                from.layout.border_width.bottom,
                to.layout.border_width.bottom,
                t,
                true,
            );
            true
        }
        P::BorderLeftWidth => {
            dst.layout.border_width.left = interpolate_fixed_px(
                from.layout.border_width.left,
                to.layout.border_width.left,
                t,
                true,
            );
            true
        }
        P::RowGap => {
            let Some(v) = interpolate_gap(from.layout.row_gap, to.layout.row_gap, t) else {
                return false;
            };
            dst.layout.row_gap = v;
            true
        }
        P::ColumnGap => {
            let Some(v) = interpolate_gap(from.layout.column_gap, to.layout.column_gap, t) else {
                return false;
            };
            dst.layout.column_gap = v;
            true
        }
        P::AspectRatio => {
            let Some(v) =
                interpolate_aspect_ratio(from.layout.aspect_ratio, to.layout.aspect_ratio, t)
            else {
                return false;
            };
            dst.layout.aspect_ratio = v;
            true
        }
        P::Order => {
            let v = f64::from(from.layout.order)
                + (f64::from(to.layout.order) - f64::from(from.layout.order)) * t;
            dst.layout.order = v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
            true
        }
        P::GridTemplateColumns | P::GridTemplateRows => {
            let is_col = p == P::GridTemplateColumns;
            let (gf, gt) = (from.grid.as_deref(), to.grid.as_deref());
            let (a, b) = if is_col {
                (
                    gf.and_then(|g| g.template_columns_typed.as_deref()),
                    gt.and_then(|g| g.template_columns_typed.as_deref()),
                )
            } else {
                (
                    gf.and_then(|g| g.template_rows_typed.as_deref()),
                    gt.and_then(|g| g.template_rows_typed.as_deref()),
                )
            };
            let Some(v) = interpolate_grid_tracks_cont(a, b, t) else {
                return false;
            };
            if v.is_some() || dst.grid.is_some() {
                if is_col {
                    grid_mut(dst).template_columns_typed = v;
                } else {
                    grid_mut(dst).template_rows_typed = v;
                }
            }
            true
        }
        P::Visibility => {
            let (a, b) = (from.layout.visibility, to.layout.visibility);
            if a == VisibilityVal::Visible || b == VisibilityVal::Visible {
                dst.layout.visibility =
                    if a == VisibilityVal::Visible && b != VisibilityVal::Visible {
                        if t < 1.0 { a } else { b }
                    } else if a != VisibilityVal::Visible && b == VisibilityVal::Visible {
                        if t > 0.0 { b } else { a }
                    } else {
                        b
                    };
                true
            } else {
                false
            }
        }
        _ => false,
    };
    if ok && is_current_color_bearing(p) {
        dst.clear_current_color_expr(p);
    }
    ok
}
