//! `ComputedStyle::restore_inherited_fields` 穷举恢复契约与循环 `font` 简写回滚归属回归测试。

use std::sync::Arc;

use crate::cascade::{
    CapabilityMatrix, ColorRgba, CompiledSheet, ComputedStyle, ElementTree, Environment, Facts,
    ForcedColorsPref, Inherited, LegacyCoexistence, NodeFacts, Resolve, StandardProperty,
    StyleLayers, WrittenProperties,
};

#[test]
fn restore_inherited_fields_is_exhaustive_respects_color_scheme_order_root_metrics_and_forced_colors()
 {
    let full_env = Environment::full_cascade();
    let parent_sheet = CompiledSheet::parse_css(
        ".p {
            color: rgb(10, 20, 30);
            direction: rtl;
            font-family: monospace;
            font-size: 20px;
            font-weight: 450.5;
            font-style: italic;
            font-stretch: expanded;
            font-variant-caps: small-caps;
            font-variant-numeric: tabular-nums;
            font-feature-settings: \"liga\" 0;
            font-variation-settings: \"wght\" 550;
            line-height: 1.75;
            letter-spacing: 2px;
            word-spacing: 4px;
            text-align: right;
            text-indent: 12px;
            text-transform: uppercase;
            text-shadow: 1px 2px 3px rgb(1, 2, 3);
            text-wrap-mode: nowrap;
            text-wrap-style: balance;
            white-space-collapse: preserve;
            word-break: break-all;
            overflow-wrap: anywhere;
            hyphens: manual;
            tab-size: 4;
            -webkit-font-smoothing: antialiased;
            text-underline-offset: 3px;
            visibility: hidden;
            cursor: pointer;
            pointer-events: none;
            forced-color-adjust: none;
            color-scheme: dark;
            accent-color: rgb(11, 22, 33);
            caret-color: rgb(44, 55, 66);
            fill: currentColor;
            stroke: LinkText;
            stroke-width: 2px;
            image-rendering: pixelated;
            scrollbar-color: rgb(7, 8, 9) rgb(10, 11, 12);
            list-style-type: square;
            list-style-position: inside;
            list-style-image: url(\"https://example.invalid/a.png\");
            user-select: none;
            caption-side: bottom;
            border-collapse: collapse;
            border-spacing: 6px;
            interpolate-size: allow-keywords;
        }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parent sheet");
    let child_sheet = CompiledSheet::parse_css(
        ".c {
            color: rgb(200, 100, 50);
            direction: ltr;
            font-family: serif;
            font-size: 32px;
            font-weight: 725.25;
            font-style: normal;
            font-stretch: condensed;
            font-variant-caps: normal;
            font-variant-numeric: normal;
            font-feature-settings: \"smcp\" 1;
            font-variation-settings: \"wght\" 800;
            line-height: 2.5;
            letter-spacing: 5px;
            word-spacing: 9px;
            text-align: center;
            text-indent: 24px;
            text-transform: lowercase;
            text-shadow: none;
            text-wrap-mode: wrap;
            text-wrap-style: pretty;
            white-space-collapse: collapse;
            word-break: normal;
            overflow-wrap: normal;
            hyphens: none;
            tab-size: 8;
            -webkit-font-smoothing: auto;
            text-underline-offset: 8px;
            visibility: visible;
            cursor: crosshair;
            pointer-events: auto;
            forced-color-adjust: auto;
            color-scheme: light;
            accent-color: rgb(99, 88, 77);
            caret-color: rgb(66, 77, 88);
            fill: rgb(12, 34, 56);
            stroke: rgb(65, 43, 21);
            stroke-width: 6px;
            image-rendering: auto;
            scrollbar-color: auto;
            list-style-type: disc;
            list-style-position: outside;
            list-style-image: none;
            user-select: text;
            caption-side: top;
            border-collapse: separate;
            border-spacing: 0px;
            interpolate-size: numeric-only;
        }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("child sheet");

    let p_facts = Facts::standalone(NodeFacts::new("div").with_class("p"));
    let c_facts = Facts::standalone(NodeFacts::new("div").with_class("c"));
    let root_inherited = Inherited::root(&full_env);
    let p_out = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[],
            components: &[&parent_sheet],
            utilities: &[],
            inline: &[],
        },
        &p_facts,
        &root_inherited,
        None,
        &full_env,
    )
    .expect("parent resolve");
    let parent_inherited = Inherited::from_parent(&p_out.style);

    let mut c_out = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[],
            components: &[&child_sheet],
            utilities: &[],
            inline: &[],
        },
        &c_facts,
        &parent_inherited,
        Some(&p_out.style),
        &full_env,
    )
    .expect("child resolve");
    assert_ne!(
        c_out.style.paint.stroke_width,
        parent_inherited.stroke_width
    );
    assert_ne!(c_out.style.paint.fill, parent_inherited.fill);
    assert_ne!(
        c_out.style.props.font_feature_settings,
        parent_inherited.font_feature_settings
    );

    // 穷举遍历全部继承属性（含简写与全部物理继承长手），验证无遗漏且不触发 debug_assert。
    let mut all_inherited = WrittenProperties::EMPTY;
    for &prop in StandardProperty::ALL {
        if prop.is_inherited() {
            all_inherited.insert(prop);
        }
    }
    c_out
        .style
        .restore_inherited_fields(&parent_inherited, &full_env, all_inherited);
    let restored_inherited = Inherited::from_parent(&c_out.style);
    assert_eq!(restored_inherited.color, parent_inherited.color);
    assert_eq!(restored_inherited.color_css, parent_inherited.color_css);
    assert_eq!(
        restored_inherited.color_system,
        parent_inherited.color_system
    );
    assert_eq!(restored_inherited.color_exact, parent_inherited.color_exact);
    assert_eq!(restored_inherited.direction, parent_inherited.direction);
    assert_eq!(restored_inherited.font_family, parent_inherited.font_family);
    assert_eq!(restored_inherited.font_size, parent_inherited.font_size);
    assert_eq!(restored_inherited.font_weight, parent_inherited.font_weight);
    assert_eq!(
        restored_inherited.font_weight_exact,
        parent_inherited.font_weight_exact
    );
    assert_eq!(restored_inherited.font_style, parent_inherited.font_style);
    assert_eq!(
        restored_inherited.font_stretch,
        parent_inherited.font_stretch
    );
    assert_eq!(
        restored_inherited.font_variant_caps,
        parent_inherited.font_variant_caps
    );
    assert_eq!(
        restored_inherited.font_variant_numeric,
        parent_inherited.font_variant_numeric
    );
    assert_eq!(
        restored_inherited.font_feature_settings,
        parent_inherited.font_feature_settings
    );
    assert_eq!(
        restored_inherited.font_variation_settings,
        parent_inherited.font_variation_settings
    );
    assert_eq!(restored_inherited.line_height, parent_inherited.line_height);
    assert_eq!(
        restored_inherited.line_height_exact,
        parent_inherited.line_height_exact
    );
    assert_eq!(
        restored_inherited.letter_spacing,
        parent_inherited.letter_spacing
    );
    assert_eq!(
        restored_inherited.word_spacing,
        parent_inherited.word_spacing
    );
    assert_eq!(restored_inherited.text_align, parent_inherited.text_align);
    assert_eq!(restored_inherited.text_indent, parent_inherited.text_indent);
    assert_eq!(
        restored_inherited.text_transform,
        parent_inherited.text_transform
    );
    assert_eq!(restored_inherited.text_shadow, parent_inherited.text_shadow);
    assert_eq!(
        restored_inherited.text_wrap_mode,
        parent_inherited.text_wrap_mode
    );
    assert_eq!(
        restored_inherited.text_wrap_style,
        parent_inherited.text_wrap_style
    );
    assert_eq!(
        restored_inherited.white_space_collapse,
        parent_inherited.white_space_collapse
    );
    assert_eq!(restored_inherited.word_break, parent_inherited.word_break);
    assert_eq!(
        restored_inherited.overflow_wrap,
        parent_inherited.overflow_wrap
    );
    assert_eq!(restored_inherited.hyphens, parent_inherited.hyphens);
    assert_eq!(restored_inherited.tab_size, parent_inherited.tab_size);
    assert_eq!(
        restored_inherited.font_smoothing,
        parent_inherited.font_smoothing
    );
    assert_eq!(
        restored_inherited.text_underline_offset,
        parent_inherited.text_underline_offset
    );
    assert_eq!(restored_inherited.visibility, parent_inherited.visibility);
    assert_eq!(restored_inherited.cursor, parent_inherited.cursor);
    assert_eq!(
        restored_inherited.pointer_events,
        parent_inherited.pointer_events
    );
    assert_eq!(
        restored_inherited.forced_color_adjust,
        parent_inherited.forced_color_adjust
    );
    assert_eq!(
        restored_inherited.color_scheme,
        parent_inherited.color_scheme
    );
    assert_eq!(
        restored_inherited.accent_color,
        parent_inherited.accent_color
    );
    assert_eq!(restored_inherited.caret_color, parent_inherited.caret_color);
    assert_eq!(restored_inherited.fill, parent_inherited.fill);
    assert_eq!(restored_inherited.stroke, parent_inherited.stroke);
    assert_eq!(
        restored_inherited.stroke_width,
        parent_inherited.stroke_width
    );
    assert_eq!(
        restored_inherited.image_rendering,
        parent_inherited.image_rendering
    );
    assert_eq!(
        restored_inherited.scrollbar_color,
        parent_inherited.scrollbar_color
    );
    assert_eq!(
        restored_inherited.list_style_type,
        parent_inherited.list_style_type
    );
    assert_eq!(
        restored_inherited.list_style_position,
        parent_inherited.list_style_position
    );
    assert_eq!(restored_inherited.user_select, parent_inherited.user_select);
    assert_eq!(
        restored_inherited.inherited_text_overrides,
        parent_inherited.inherited_text_overrides
    );
    assert_eq!(
        restored_inherited.inherited_system_colors,
        parent_inherited.inherited_system_colors
    );
    assert_eq!(
        restored_inherited.inherited_current_color_exprs,
        parent_inherited.inherited_current_color_exprs
    );

    // 单独传入 `Fill` 与根节点 `{Color, ColorScheme}`：先恢复 `ColorScheme` 再重算 `CanvasText`。
    let env = Environment::new();
    let light_root = Inherited::root(&env);
    let mut style = ComputedStyle::initial();
    style.paint.fill = Some(ColorRgba::WHITE);
    style.props.color_scheme = Some(Arc::from("dark"));
    style.text.color = ColorRgba([255, 0, 0, 255]);
    let mut mask = WrittenProperties::EMPTY;
    mask.insert(StandardProperty::Fill);
    mask.insert(StandardProperty::Color);
    mask.insert(StandardProperty::ColorScheme);
    style.restore_inherited_fields(&light_root, &env, mask);
    assert_eq!(style.paint.fill, light_root.fill);
    assert_eq!(style.props.color_scheme, None);
    assert_eq!(
        style.text.color,
        ColorRgba([0, 0, 0, 255]),
        "root Color must recompute CanvasText after ColorScheme is restored to light"
    );

    // 传入继承简写 `Font` 时展开还原其长手及根 `root_font_size_px` / `root_line_height_px`。
    let mut root_tree = ElementTree::new();
    let root_id = root_tree
        .add_node(None, NodeFacts::new("view"))
        .expect("root");
    let root_facts = Facts::in_tree(Arc::new(root_tree), root_id);
    let root_fs_sheet = CompiledSheet::parse_css(
        "view { font-size: 24px; line-height: 2; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("root fs sheet");
    let mut root_out = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[],
            components: &[&root_fs_sheet],
            utilities: &[],
            inline: &[],
        },
        &root_facts,
        &light_root,
        None,
        &env,
    )
    .expect("root resolve");
    assert!(
        Inherited::from_parent(&root_out.style)
            .root_font_size_px
            .is_some()
    );
    let mut font_shorthand_mask = WrittenProperties::EMPTY;
    font_shorthand_mask.insert(StandardProperty::Font);
    root_out
        .style
        .restore_inherited_fields(&light_root, &env, font_shorthand_mask);
    let after_root_restore = Inherited::from_parent(&root_out.style);
    assert_eq!(after_root_restore.font_size, light_root.font_size);
    assert_eq!(after_root_restore.line_height, light_root.line_height);
    assert_eq!(after_root_restore.root_font_size_px, None);
    assert_eq!(after_root_restore.root_line_height_px, None);

    // `forced-colors: active` 下恢复 `Color` 同步清理/恢复 `unforced_color`，不向 `forced-color-adjust: none` 后代泄漏。
    let mut fc_env = Environment::full_cascade();
    fc_env.forced_colors = ForcedColorsPref::Active;
    let fc_parent_sheet = CompiledSheet::parse_css(
        ".fp { color: rgb(10, 20, 30); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("fc parent");
    let fc_mid_sheet = CompiledSheet::parse_css(
        ".fm { color: rgb(220, 30, 40); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("fc mid");
    let fc_root = Inherited::root(&fc_env);
    let fp_out = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[],
            components: &[&fc_parent_sheet],
            utilities: &[],
            inline: &[],
        },
        &Facts::standalone(NodeFacts::new("div").with_class("fp")),
        &fc_root,
        None,
        &fc_env,
    )
    .expect("fp resolve");
    let fp_inherited = Inherited::from_parent(&fp_out.style);
    let mut fm_out = Resolve::resolve_layers_with_written(
        &StyleLayers {
            base: &[],
            components: &[&fc_mid_sheet],
            utilities: &[],
            inline: &[],
        },
        &Facts::standalone(NodeFacts::new("div").with_class("fm")),
        &fp_inherited,
        Some(&fp_out.style),
        &fc_env,
    )
    .expect("fm resolve");
    let mut color_only = WrittenProperties::EMPTY;
    color_only.insert(StandardProperty::Color);
    fm_out
        .style
        .restore_inherited_fields(&fp_inherited, &fc_env, color_only);
    let fm_inherited = Inherited::from_parent(&fm_out.style);
    assert_eq!(
        fm_inherited.unforced_color.as_ref().map(|u| u.0),
        Some(ColorRgba([10, 20, 30, 255])),
        "restoring Color under forced-colors must restore parent's unforced_color rather than leaking mid's color"
    );

    // 循环 `font` 简写里 `line-height` 穿过 utilities `revert-layer` 时，不得污染 `FontSize` 的回滚掩码。
    let base_sh = CompiledSheet::parse_css(
        "@property --lh { syntax: '<length>'; inherits: false; initial-value: 16px; }
         .cyc { --lh: 2lh; font: 20px/var(--lh) sans-serif; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("base sh");
    let util_lh_rev = CompiledSheet::parse_css(
        ".cyc { line-height: revert-layer; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("util lh rev");
    let cyc_out = super::resolve::resolve_layers_with_coexistence_inner(
        &StyleLayers {
            base: &[&base_sh],
            components: &[],
            utilities: &[&util_lh_rev],
            inline: &[],
        },
        LegacyCoexistence::EMPTY,
        &Facts::standalone(NodeFacts::new("div").with_class("cyc")),
        &root_inherited,
        None,
        &full_env,
    )
    .expect("cyc resolve");
    assert!(
        cyc_out
            .reverted_utilities_or_above
            .contains(StandardProperty::LineHeight)
    );
    assert!(
        !cyc_out
            .reverted_utilities_or_above
            .contains(StandardProperty::FontSize),
        "line-height utilities revert-layer must not leak into FontSize reverted_utilities_or_above"
    );
}
