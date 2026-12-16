//! S01 并存期 `Resolve::run_with_coexistence` 单源后代传播样式（`descendant_style`）等价性与
//! 循环 `font` 简写回滚归属回归测试。

use std::sync::Arc;

use crate::cascade::{
    CapabilityMatrix, ColorRgba, ColorSchemePref, CompiledSheet, Compose, ComposeInput,
    ElementTree, Environment, Facts, FixedPx, ForcedColorsPref, Inherited, InlineDecl,
    LegacyCoexistence, LengthPercentage, NodeFacts, PseudoStateFlags, Resolve, ResolveInput, Sheet,
    SheetRef, StandardProperty, StyleLayers, StyleSet, SystemColorPalette, ThemeGeneration,
    WrittenProperties,
};
use crate::{Color, Property, StyleValue};

fn style_set_from_sheet(sheet: CompiledSheet) -> StyleSet {
    let sheet_ref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern sheet"));
    let mut compose = ComposeInput::new();
    compose.push_scope(sheet_ref);
    Compose::run(compose).expect("compose")
}

#[test]
fn root_descendant_style_matches_clean_resolve_in_current_and_full_cascade() {
    for (env, matrix) in [
        (Environment::new(), CapabilityMatrix::CURRENT),
        (Environment::full_cascade(), CapabilityMatrix::FULL_CASCADE),
    ] {
        let root_inherited = Inherited::root(&env);
        let root_facts = Facts::standalone(
            NodeFacts::new("view")
                .with_class("r")
                .with_states(PseudoStateFlags::ROOT),
        );

        let clean = Resolve::run_with_coexistence(
            ResolveInput::new(
                StyleSet::EMPTY,
                &root_facts,
                &root_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence::EMPTY,
            &[],
        )
        .expect("clean root");
        assert!(std::ptr::eq(clean.descendant_style(), &clean.style));

        // 1. 根节点并存旧类覆盖 Color/FontSize/LineHeight：本节点消费旧值，后代严格等价于干净根节点（含 FULL_CASCADE color_exact）。
        let with_legacy = Resolve::run_with_coexistence(
            ResolveInput::new(
                StyleSet::EMPTY,
                &root_facts,
                &root_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                color: Some([220, 38, 38, 255]),
                font_size_unscaled: Some(24.0),
                line_height: Some(2.25),
                ..LegacyCoexistence::EMPTY
            },
            &[],
        )
        .expect("legacy root");
        assert_eq!(with_legacy.style.text.color, ColorRgba([220, 38, 38, 255]));
        assert_eq!(with_legacy.style.text.font_size, FixedPx::from_px_i32(24));
        assert!(!std::ptr::eq(
            with_legacy.descendant_style(),
            &with_legacy.style
        ));
        assert_eq!(
            Inherited::from_parent(with_legacy.descendant_style()),
            Inherited::from_parent(clean.descendant_style()),
            "root descendant Inherited must match clean resolve bit-for-bit"
        );

        // 2. 孤立旧通道根节点即使声明与默认值同值的 `FontSize(16)`，也不得折叠掉 Pass 2，
        //    确保 `written_inherited` 与 `root_font_size_px` 均与干净根节点一致。
        let same_val_iso = Resolve::run_with_coexistence(
            ResolveInput::new(
                StyleSet::EMPTY,
                &root_facts,
                &root_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                isolate_typed_inline: true,
                ..LegacyCoexistence::EMPTY
            },
            &[InlineDecl::new(Property::FontSize, StyleValue::Points(16))],
        )
        .expect("same-value isolated root");
        assert!(
            same_val_iso
                .written_explicit
                .contains(StandardProperty::FontSize)
        );
        let iso_desc_inherited = Inherited::from_parent(same_val_iso.descendant_style());
        assert_eq!(
            iso_desc_inherited.written_inherited(),
            WrittenProperties::EMPTY
        );
        assert_eq!(iso_desc_inherited.root_font_size_px, None);
        assert_eq!(iso_desc_inherited.root_line_height_px, None);
        assert_eq!(
            iso_desc_inherited,
            Inherited::from_parent(clean.descendant_style())
        );

        // 3. 暗色配色根节点 + 非继承旧类 `color`：后代继承深色 `CanvasText` 而非旧色
        //    （`CURRENT` 通过环境 `color_scheme = Dark`，`FULL_CASCADE` 通过规则 `color-scheme: dark`）。
        let (dark_env, dark_set) = if matrix == CapabilityMatrix::CURRENT {
            let mut dark_env = env.clone();
            dark_env.color_scheme = ColorSchemePref::Dark;
            dark_env.system_colors = SystemColorPalette::dark();
            (dark_env, StyleSet::EMPTY)
        } else {
            let dark_scheme_sheet = CompiledSheet::parse_css(".r { color-scheme: dark; }", matrix)
                .expect("dark scheme");
            (env.clone(), style_set_from_sheet(dark_scheme_sheet))
        };
        let dark_root_inherited = Inherited::root(&dark_env);
        let clean_dark = Resolve::run_with_coexistence(
            ResolveInput::new(
                dark_set,
                &root_facts,
                &dark_root_inherited,
                &dark_env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence::EMPTY,
            &[],
        )
        .expect("clean dark root");
        let legacy_dark = Resolve::run_with_coexistence(
            ResolveInput::new(
                dark_set,
                &root_facts,
                &dark_root_inherited,
                &dark_env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                color: Some([255, 0, 0, 255]),
                ..LegacyCoexistence::EMPTY
            },
            &[],
        )
        .expect("legacy dark root");
        assert_eq!(legacy_dark.style.text.color, ColorRgba([255, 0, 0, 255]));
        assert_eq!(
            Inherited::from_parent(legacy_dark.descendant_style()),
            Inherited::from_parent(clean_dark.descendant_style())
        );
        assert_eq!(legacy_dark.descendant_style().text.color, ColorRgba::WHITE);
    }
}

#[test]
fn non_root_standalone_preserves_inherited_color_and_never_fabricates_root_metrics() {
    // 1. 暗色环境非根独立节点（`facts.is_root() == false`, `from_parent == false`）：
    //    `descendant_style` 保持 `inherited.color`（不误用根节点暗色 `CanvasText`）。
    let mut dark_env = Environment::new();
    dark_env.color_scheme = ColorSchemePref::Dark;
    dark_env.system_colors = SystemColorPalette::dark();
    let root_inherited = Inherited::root(&dark_env);
    let non_root_facts = Facts::standalone(NodeFacts::new("view"));

    let plain_dark = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &non_root_facts,
            &root_inherited,
            &dark_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("plain dark non-root");
    let legacy_dark = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &non_root_facts,
            &root_inherited,
            &dark_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            color: Some([255, 0, 0, 255]),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("legacy dark non-root");
    assert_eq!(
        legacy_dark.descendant_style().text.color,
        plain_dark.style.text.color
    );
    assert_eq!(
        Inherited::from_parent(legacy_dark.descendant_style()),
        Inherited::from_parent(plain_dark.descendant_style())
    );

    // 2. 自定义 `Inherited::root` 颜色的非根独立节点：保留自定义继承色。
    let light_env = Environment::new();
    let mut custom_inherited = Inherited::root(&light_env);
    custom_inherited.color = ColorRgba([10, 20, 30, 255]);
    let custom_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &non_root_facts,
            &custom_inherited,
            &light_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            color: Some([255, 0, 0, 255]),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("custom inherited");
    assert_eq!(
        custom_out.descendant_style().text.color,
        ColorRgba([10, 20, 30, 255])
    );

    // 3. 带容器的 `CURRENT` 与 `FULL_CASCADE` 非根独立节点：不伪造 `root_line_height_px`。
    let cq_sheet = CompiledSheet::parse_css(
        ".c { container-type: inline-size; line-height: 2; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("cq sheet");
    let cq_set = style_set_from_sheet(cq_sheet);
    let cq_facts = Facts::standalone(NodeFacts::new("div").with_class("c"));
    let cq_root = Inherited::root(&light_env);
    let cq_plain = Resolve::run_with_coexistence(
        ResolveInput::new(
            cq_set,
            &cq_facts,
            &cq_root,
            &light_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("cq plain");
    let cq_legacy = Resolve::run_with_coexistence(
        ResolveInput::new(
            cq_set,
            &cq_facts,
            &cq_root,
            &light_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            font_size_unscaled: Some(24.0),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("cq legacy");
    let cq_desc_inherited = Inherited::from_parent(cq_legacy.descendant_style());
    assert_eq!(cq_desc_inherited.root_line_height_px, None);
    assert_eq!(
        cq_desc_inherited,
        Inherited::from_parent(cq_plain.descendant_style())
    );
}

#[test]
fn current_color_paint_props_and_forced_colors_descendant_parity() {
    let full_env = Environment::full_cascade();
    let root_inherited = Inherited::root(&full_env);

    // 1. 父级带 `currentColor` 的全部继承着色属性：子节点由旧类压制 `Components` `color` 时，
    //    本节点消费旧色，后代传播样式按父级色重算并保留活的 `current_color_exprs`。
    let parent_sheet = CompiledSheet::parse_css(
        ".p {
            color: rgb(255, 0, 0);
            fill: currentColor;
            stroke: currentColor;
            caret-color: currentColor;
            accent-color: currentColor;
            text-shadow: 1px 2px currentColor;
            scrollbar-color: currentColor transparent;
            stroke-width: 2px;
        }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parent paint sheet");
    let child_defeated_sheet = CompiledSheet::parse_css(
        ".c { color: rgb(128, 0, 128); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("child defeated sheet");
    let p_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(parent_sheet),
            &Facts::standalone(NodeFacts::new("div").with_class("p")),
            &root_inherited,
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("parent resolve");
    let parent_inherited = Inherited::from_parent(p_out.descendant_style());

    let child_facts = Facts::standalone(NodeFacts::new("div").with_class("c"));
    let clean_child = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &child_facts,
            &parent_inherited,
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(p_out.descendant_style()),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("clean child");
    let legacy_child = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(child_defeated_sheet),
            &child_facts,
            &parent_inherited,
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(p_out.descendant_style()),
        LegacyCoexistence {
            color: Some([0, 128, 0, 255]),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("legacy child");
    assert_eq!(legacy_child.style.text.color, ColorRgba([0, 128, 0, 255]));
    assert_eq!(
        legacy_child.style.paint.fill,
        Some(ColorRgba([0, 128, 0, 255]))
    );
    assert_eq!(
        Inherited::from_parent(legacy_child.descendant_style()),
        Inherited::from_parent(clean_child.descendant_style())
    );
    assert_eq!(
        legacy_child.descendant_style().paint.fill,
        Some(ColorRgba([255, 0, 0, 255]))
    );

    // 2. 子节点带有真实级联 `color: blue` 且孤立类型化 `IconStroke(6)`：
    //    `descendant_style` 必须保持 `color: blue` 与 `fill: currentColor == blue`，同时将 `stroke_width` 还原为父级 `2px`。
    let blue_sheet = CompiledSheet::parse_css(
        ".b { color: rgb(0, 0, 255); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("blue sheet");
    let blue_set = style_set_from_sheet(blue_sheet);
    let blue_facts = Facts::standalone(NodeFacts::new("div").with_class("b"));
    let blue_clean = Resolve::run_with_coexistence(
        ResolveInput::new(
            blue_set,
            &blue_facts,
            &parent_inherited,
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(p_out.descendant_style()),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("blue clean");
    let blue_iso = Resolve::run_with_coexistence(
        ResolveInput::new(
            blue_set,
            &blue_facts,
            &parent_inherited,
            &full_env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(p_out.descendant_style()),
        LegacyCoexistence {
            isolate_typed_inline: true,
            ..LegacyCoexistence::EMPTY
        },
        &[InlineDecl::new(Property::IconStroke, StyleValue::Points(6))],
    )
    .expect("blue isolated stroke");
    assert_eq!(
        blue_iso.style.paint.stroke_width,
        LengthPercentage::Px(FixedPx::from_px_i32(6))
    );
    assert_eq!(
        blue_iso.descendant_style().paint.fill,
        Some(ColorRgba([0, 0, 255, 255]))
    );
    assert_eq!(
        blue_iso.descendant_style().paint.stroke_width,
        LengthPercentage::Px(FixedPx::from_px_i32(2))
    );
    assert_eq!(
        Inherited::from_parent(blue_iso.descendant_style()),
        Inherited::from_parent(blue_clean.descendant_style())
    );

    // 3. `FULL_CASCADE` + `forced-colors: active` + 混合 `forced-color-adjust`：
    //    `descendant_style` 与干净求值逐字段等价，且 `forced-color-adjust: none` 孙节点拿到祖父未强制色。
    let mut fc_env = Environment::full_cascade();
    fc_env.forced_colors = ForcedColorsPref::Active;
    let fc_root = Inherited::root(&fc_env);
    let gp_sheet = CompiledSheet::parse_css(
        ".gp { color: rgb(10, 20, 30); forced-color-adjust: none; fill: rgb(11, 22, 33); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("gp fc");
    let mid_sheet = CompiledSheet::parse_css(
        ".mid { forced-color-adjust: auto; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("mid fc");
    let gc_sheet = CompiledSheet::parse_css(
        ".gc { forced-color-adjust: none; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("gc fc");

    let gp_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(gp_sheet),
            &Facts::standalone(NodeFacts::new("div").with_class("gp")),
            &fc_root,
            &fc_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("gp fc resolve");
    let gp_inherited = Inherited::from_parent(gp_out.descendant_style());
    let mid_set = style_set_from_sheet(mid_sheet);
    let mid_facts = Facts::standalone(NodeFacts::new("div").with_class("mid"));
    let mid_clean = Resolve::run_with_coexistence(
        ResolveInput::new(
            mid_set,
            &mid_facts,
            &gp_inherited,
            &fc_env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(gp_out.descendant_style()),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("mid clean fc");
    let mid_legacy = Resolve::run_with_coexistence(
        ResolveInput::new(
            mid_set,
            &mid_facts,
            &gp_inherited,
            &fc_env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(gp_out.descendant_style()),
        LegacyCoexistence {
            color: Some([220, 30, 40, 255]),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("mid legacy fc");
    assert_eq!(
        Inherited::from_parent(mid_legacy.descendant_style()),
        Inherited::from_parent(mid_clean.descendant_style())
    );
    let gc_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(gc_sheet),
            &Facts::standalone(NodeFacts::new("div").with_class("gc")),
            &Inherited::from_parent(mid_legacy.descendant_style()),
            &fc_env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(mid_legacy.descendant_style()),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("gc fc resolve");
    assert_eq!(
        gc_out.style.text.color,
        ColorRgba([10, 20, 30, 255]),
        "forced-color-adjust: none grandchild must receive grandparent unforced color, not mid's legacy color"
    );
}

#[test]
fn defeated_shorthand_cycle_all_initial_fast_path_ptr_eq_and_cyclic_font_revert_attribution() {
    let full_env = Environment::full_cascade();
    let root_inherited = Inherited::root(&full_env);

    // 1. 旧类 `FontSize` 击败 `Components` `font: var(--fs)/1.5 serif`（`--fs: 2em`）与 `all: initial`：
    //    两趟均成功且 `FontFamily`/`LineHeight` 保持生效，仅 `FontSize` 被后代隔离。
    let comp_sheet = CompiledSheet::parse_css(
        "@property --fs { syntax: '<length>'; inherits: false; initial-value: 16px; }
         .f { all: initial; --fs: 2em; font: var(--fs)/1.5 serif; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("comp font sheet");
    let mut parent_inherited = Inherited::root(&full_env);
    parent_inherited.font_size = FixedPx::from_px_i32(18);
    let f_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(comp_sheet),
            &Facts::standalone(NodeFacts::new("div").with_class("f")),
            &parent_inherited,
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            font_size_unscaled: Some(26.0),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("defeated font shorthand resolve");
    assert_eq!(f_out.style.text.font_size, FixedPx::from_px_i32(26));
    assert_eq!(
        f_out.descendant_style().text.font_size,
        FixedPx::from_px_i32(18)
    );
    assert_eq!(
        f_out.descendant_style().text.font_family,
        f_out.style.text.font_family
    );
    assert_eq!(
        f_out.descendant_style().text.line_height,
        f_out.style.text.line_height
    );

    // 2. 非继承旧类/孤立内联（如边框宽度、不透明度）走零额外开销快路径，直接借用 `out.style`。
    let cur_env = Environment::new();
    let mut tree = ElementTree::new();
    let root_id = tree.add_node(None, NodeFacts::new("view")).expect("root");
    let root_facts = Facts::in_tree(Arc::new(tree), root_id);
    let fast_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &root_facts,
            &Inherited::root(&cur_env),
            &cur_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            border_styles_solid: [Some(true); 4],
            border_widths: [Some(2.0); 4],
            isolate_typed_inline: true,
            ..LegacyCoexistence::EMPTY
        },
        &[InlineDecl::new(
            Property::Background,
            StyleValue::Color(Color::Literal([1, 2, 3, 255])),
        )],
    )
    .expect("fast path resolve");
    assert!(
        std::ptr::eq(fast_out.descendant_style(), &fast_out.style),
        "non-inherited legacy/isolated properties must not trigger Pass 2 allocation"
    );

    // 3. 循环 `font` 简写里 `line-height` 穿过 utilities `revert-layer` 时，不得污染 `FontSize` 的回滚掩码。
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
