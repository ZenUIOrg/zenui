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
        let legacy_inherited = Inherited::from_parent(with_legacy.descendant_style());
        let clean_inherited = Inherited::from_parent(clean.descendant_style());
        if matrix == CapabilityMatrix::CURRENT {
            assert_eq!(
                legacy_inherited, clean_inherited,
                "CURRENT non-container root descendant Inherited must match clean resolve bit-for-bit"
            );
        } else {
            // `FULL_CASCADE` 下任意元素均为直接子元素的隐式样式容器，保留无损主渲染字号/行高度量
            // 供 `@container style(--len: 2em)` / `style(--lh: 1lh)` 使用，其余全部继承字段与干净根逐位一致。
            assert_eq!(
                legacy_inherited.direct_parent_container_metrics,
                Some((
                    FixedPx::from_px_i32(24),
                    crate::cascade::types::MathF64::from_f64(54.0)
                ))
            );
            let mut normalized = legacy_inherited;
            normalized.direct_parent_container_metrics = None;
            assert_eq!(
                normalized, clean_inherited,
                "FULL_CASCADE root descendant inherited fields must match clean resolve bit-for-bit"
            );
        }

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

    // 3. 带容器的 `CURRENT` 非根独立节点：不伪造 `root_line_height_px`，不泄漏 `font_size`，
    //    同时容器查询 `em` 阈值使用容器自身实际渲染字号 `24px`（300px 容器满足 `10em=240px` 但不满足 `15em=360px`）。
    let cq_sheet = CompiledSheet::parse_css(
        ".c { container-type: inline-size; line-height: 2; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("cq sheet");
    let cq_set = style_set_from_sheet(cq_sheet);
    let cq_facts = Facts::standalone(NodeFacts::new("div").with_class("c").with_container(
        crate::cascade::ContainerTypeFact::Normal,
        Vec::new(),
        Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(100))),
    ));
    let cq_root = Inherited::root(&light_env);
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
    assert_eq!(cq_desc_inherited.font_size, cq_root.font_size);
    let cq_child_sheet = CompiledSheet::parse_css(
        "@container (min-width: 10em) { .item { opacity: 0.5; } }
         @container (min-width: 15em) { .item { opacity: 0.25; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("cq child sheet");
    let cq_child = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(cq_child_sheet),
            &Facts::standalone(NodeFacts::new("div").with_class("item")),
            &cq_desc_inherited,
            &light_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("cq child");
    assert_eq!(
        cq_child.style.paint.opacity.to_f32(),
        0.5,
        "@container em threshold must evaluate against container's actual 24px font-size (10em=240<=300, 15em=360>300)"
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
        None,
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

#[test]
fn pass2_preserves_non_inherited_legacy_coexistence_and_elem_em_lh_percent_metrics() {
    use crate::cascade::{ComputedLineHeight, SizeValue, SpacingVal};

    // 1A. `strict_theme_tokens: true` 下，旧边框宽度已击败 `Components` 缺失 token 时，
    //     叠加不相关的旧 `color` 触发 Pass 2 不得复活被击败声明并误报 `MissingThemeToken`。
    let mut strict_env = Environment::new();
    strict_env.strict_theme_tokens = true;
    let missing_sheet = CompiledSheet::parse_css(
        ".card { border-top-width: var(--missing-token); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("missing sheet");
    let strict_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(missing_sheet),
            &Facts::standalone(NodeFacts::new("view").with_class("card")),
            &Inherited::root(&strict_env),
            &strict_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            color: Some([220, 38, 38, 255]),
            border_styles_solid: [Some(true), None, None, None],
            border_widths: [Some(2.0), None, None, None],
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("Pass 2 must not resurrect defeated border-top-width var(--missing-token)");
    assert_eq!(
        strict_out.descendant_style().layout.border_width.top,
        FixedPx::from_px_i32(2)
    );

    // 1B. 旧 `color` + 旧边框/轮廓宽度共同存在时，Pass 2 保留非继承旧投影，不复活被击败的 `Components` 规则。
    let env = Environment::new();
    let root_inherited = Inherited::root(&env);
    let comp_border_sheet = CompiledSheet::parse_css(
        ".card { border-style: solid; border-top-width: 10px; outline-style: solid; outline-width: 8px; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("comp border sheet");
    let parent_border = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(comp_border_sheet),
            &Facts::standalone(NodeFacts::new("view").with_class("card")),
            &root_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            color: Some([255, 0, 0, 255]),
            border_styles_solid: [Some(true); 4],
            border_widths: [Some(2.0); 4],
            outline_width: Some(7.0),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("parent border");
    let child_inherit_sheet = CompiledSheet::parse_css(
        ".c { border-style: solid; border-top-width: inherit; outline-style: solid; outline-width: inherit; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("child inherit sheet");
    let child_border = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(child_inherit_sheet),
            &Facts::standalone(NodeFacts::new("view").with_class("c")),
            &Inherited::from_parent(parent_border.descendant_style()),
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(parent_border.descendant_style()),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("child border");
    assert_eq!(
        child_border.style.layout.border_width.top,
        FixedPx::from_px_i32(2)
    );
    assert_eq!(
        child_border.style.paint.outline_width,
        FixedPx::from_px_i32(7)
    );

    // 2A. 旧字号 `24px` + 非抑制 `em`/`%` 属性：`descendant_style` 抑制 `font_size` 为 `16px`，
    //     但保留本元素按 `24px` 算出的 `width: 48px`、`padding-left: 24px`、`letter-spacing: 24px`、
    //     `line-height: 36px`、`stroke-width: 12px`，供子元素自然继承与显式 `inherit` 使用。
    let em_decls = InlineDecl::parse_css(
        "width: 2em; padding-left: 1em; letter-spacing: 1em; line-height: 150%; stroke-width: 0.5em",
        CapabilityMatrix::CURRENT,
    )
    .expect("em decls");
    let em_parent = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::standalone(NodeFacts::new("view")),
            &root_inherited,
            &env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            font_size_unscaled: Some(24.0),
            ..LegacyCoexistence::EMPTY
        },
        &em_decls,
    )
    .expect("em parent");
    assert_eq!(
        em_parent.descendant_style().text.font_size,
        FixedPx::from_px_i32(16)
    );
    assert_eq!(
        em_parent.descendant_style().layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(48)))
    );
    assert_eq!(
        em_parent.descendant_style().layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(24))
    );
    assert_eq!(
        em_parent.descendant_style().text.letter_spacing,
        SpacingVal::Px(FixedPx::from_px_i32(24))
    );
    assert_eq!(
        em_parent.descendant_style().text.line_height,
        ComputedLineHeight::Px(FixedPx::from_px_i32(36))
    );
    assert_eq!(
        em_parent.descendant_style().paint.stroke_width,
        LengthPercentage::Px(FixedPx::from_px_i32(12))
    );
    let child_inherit_decls = InlineDecl::parse_css(
        "width: inherit; padding-left: inherit",
        CapabilityMatrix::CURRENT,
    )
    .expect("child inherit decls");
    let em_child = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::standalone(NodeFacts::new("view")),
            &Inherited::from_parent(em_parent.descendant_style()),
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(em_parent.descendant_style()),
        LegacyCoexistence::EMPTY,
        &child_inherit_decls,
    )
    .expect("em child");
    assert_eq!(
        em_child.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(48)))
    );
    assert_eq!(
        em_child.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(24))
    );
    assert_eq!(em_child.style.text.font_size, FixedPx::from_px_i32(16));
    assert_eq!(
        em_child.style.text.letter_spacing,
        SpacingVal::Px(FixedPx::from_px_i32(24))
    );
    assert_eq!(
        em_child.style.text.line_height,
        ComputedLineHeight::Px(FixedPx::from_px_i32(36))
    );
    assert_eq!(
        em_child.style.paint.stroke_width,
        LengthPercentage::Px(FixedPx::from_px_i32(12))
    );

    // 2B. 旧行高 `2.0`（`16px` 下 `1lh = 32px`）+ `1lh` 属性：`descendant_style` 抑制 `line_height` 为 `Normal`，
    //     但保留按 `32px` 算出的 `letter-spacing`、`stroke-width` 与 `padding-left`。
    let full_env = Environment::full_cascade();
    let lh_decls = InlineDecl::parse_css(
        "letter-spacing: 1lh; stroke-width: 1lh; padding-left: 1lh",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("lh decls");
    let lh_parent = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::standalone(NodeFacts::new("view")),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            line_height: Some(2.0),
            ..LegacyCoexistence::EMPTY
        },
        &lh_decls,
    )
    .expect("lh parent");
    assert_eq!(
        lh_parent.descendant_style().text.line_height,
        ComputedLineHeight::Normal
    );
    assert_eq!(
        lh_parent.descendant_style().text.letter_spacing,
        SpacingVal::Px(FixedPx::from_px_i32(32))
    );
    assert_eq!(
        lh_parent.descendant_style().paint.stroke_width,
        LengthPercentage::Px(FixedPx::from_px_i32(32))
    );
    assert_eq!(
        lh_parent.descendant_style().layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(32))
    );

    // 2C. `:root` 旧字号 `24px` + 作者 `line-height: 150%`：`root_font_size_px` 保持 `None`，
    //     而 `line-height: 150%` 在 Pass 1 与 Pass 2 均算出 `36px` 并传播 `root_line_height_px == Some(36.0)`。
    let root_facts = Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
    let root_lh_decls =
        InlineDecl::parse_css("line-height: 150%", CapabilityMatrix::FULL_CASCADE).expect("lh");
    let root_lh = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &root_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            font_size_unscaled: Some(24.0),
            ..LegacyCoexistence::EMPTY
        },
        &root_lh_decls,
    )
    .expect("root lh 150%");
    let root_lh_inherited = Inherited::from_parent(root_lh.descendant_style());
    assert_eq!(root_lh_inherited.root_font_size_px, None);
    assert_eq!(
        root_lh_inherited.root_line_height_px.map(|m| m.to_f64()),
        Some(36.0)
    );
}

#[test]
fn virtual_root_sheet_defaults_and_non_inheriting_property_parity() {
    let root_facts = Facts::standalone(
        NodeFacts::new("view")
            .with_class("box")
            .with_states(PseudoStateFlags::ROOT),
    );
    let non_root_facts = Facts::standalone(NodeFacts::new("view").with_class("box"));
    let chain_env = Environment::new();

    // 1. `:root` 上依赖作者声明的链式 `sheet_theme_defaults` 必须提交至 `root.custom`，
    //    使子节点精确继承 `:root` 计算值而非重算孤立表默认。
    let root_chain_sheet = CompiledSheet::parse_css(
        ":root { --a: rgb(9, 9, 9); background-color: var(--b); } \
         .box { background-color: var(--b); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("root chain sheet")
    .with_theme_defaults(&[("--a", "rgb(1, 2, 3)"), ("--b", "var(--a)")])
    .expect("root chain defaults");
    let root_chain_layers = StyleLayers {
        utilities: &[&root_chain_sheet],
        ..StyleLayers::EMPTY
    };
    let rc_root = Resolve::resolve_layers(
        &root_chain_layers,
        &root_facts,
        &Inherited::root(&chain_env),
        None,
        &chain_env,
    )
    .expect("root chain");
    let rc_child = Resolve::resolve_layers(
        &root_chain_layers,
        &non_root_facts,
        &Inherited::from_parent(&rc_root),
        Some(&rc_root),
        &chain_env,
    )
    .expect("child chain");
    assert_eq!(rc_root.paint.background_color, ColorRgba::new(9, 9, 9, 255));
    assert_eq!(
        rc_child.paint.background_color,
        ColorRgba::new(9, 9, 9, 255),
        "child must inherit :root-evaluated chained sheet_theme_defaults"
    );

    // 2. `inherits: false` 的显式 `inherit` 在 `CURRENT` 与 `FULL_CASCADE` 下对孙节点严格一致：
    //    仅独立非根可回退虚拟根表默认；真实后代优先读父级 `slots`（含未传 `parent_style` 的 `parent_slots`），
    //    父级未携带该属性时回退注册 `initial-value` / GI，绝不泄漏表默认。
    for profile_env in [Environment::new(), Environment::full_cascade()] {
        let mut tree = ElementTree::new();
        let root_n = tree
            .add_node(
                None,
                NodeFacts::new("view").with_states(PseudoStateFlags::ROOT),
            )
            .expect("root");
        let mid_n = tree
            .add_node(Some(root_n), NodeFacts::new("view"))
            .expect("mid");
        let grand_n = tree
            .add_node(Some(mid_n), NodeFacts::new("view").with_class("box"))
            .expect("grand");
        let tree = Arc::new(tree);

        let no_inherit_sheet = CompiledSheet::parse_css(
            "@property --ni { syntax: \"<color>\"; inherits: false; initial-value: rgb(0, 0, 0); } \
             .box { --ni: inherit; background-color: var(--ni); }",
            profile_env.capability,
        )
        .expect("no-inherit sheet")
        .with_theme_defaults(&[("--ni", "rgb(1, 2, 3)")])
        .expect("no-inherit default");
        let no_inherit_layers = StyleLayers {
            utilities: &[&no_inherit_sheet],
            ..StyleLayers::EMPTY
        };
        // 父级未挂载该表时，孙节点显式 `inherit` 必须落回 `initial-value` (`rgb(0,0,0)`)。
        let r_empty = Resolve::resolve_layers(
            &StyleLayers::EMPTY,
            &Facts::in_tree(Arc::clone(&tree), root_n),
            &Inherited::root(&profile_env),
            None,
            &profile_env,
        )
        .expect("r_empty");
        let m_empty = Resolve::resolve_layers(
            &StyleLayers::EMPTY,
            &Facts::in_tree(Arc::clone(&tree), mid_n),
            &Inherited::from_parent(&r_empty),
            Some(&r_empty),
            &profile_env,
        )
        .expect("m_empty");
        let g_from_empty = Resolve::resolve_layers(
            &no_inherit_layers,
            &Facts::in_tree(Arc::clone(&tree), grand_n),
            &Inherited::from_parent(&m_empty),
            Some(&m_empty),
            &profile_env,
        )
        .expect("g_from_empty");
        assert_eq!(
            g_from_empty.paint.background_color,
            ColorRgba::new(0, 0, 0, 255),
            "grandchild inherits:false explicit inherit must not leak sheet default under {:?}",
            profile_env.capability.profile()
        );

        // `:root` 挂载该表时，直接子节点即使未传 `parent_style` 也经 `parent_slots` 继承 `:root` 的 `rgb(1,2,3)`，
        // 而孙节点同样经 `parent_slots` 继承中间节点的 `rgb(0,0,0)`。
        let r_with = Resolve::resolve_layers(
            &no_inherit_layers,
            &Facts::in_tree(Arc::clone(&tree), root_n),
            &Inherited::root(&profile_env),
            None,
            &profile_env,
        )
        .expect("r_with");
        let mid_with = Resolve::resolve_layers(
            &no_inherit_layers,
            &Facts::in_tree(Arc::clone(&tree), mid_n),
            &Inherited::from_parent(&r_with),
            None,
            &profile_env,
        )
        .expect("mid_with");
        let g_no_parent_ptr = Resolve::resolve_layers(
            &no_inherit_layers,
            &Facts::in_tree(Arc::clone(&tree), grand_n),
            &Inherited::from_parent(&mid_with),
            None,
            &profile_env,
        )
        .expect("g_no_parent_ptr");
        assert_eq!(
            g_no_parent_ptr.paint.background_color,
            ColorRgba::new(0, 0, 0, 255),
            "grandchild without parent_style must inherit mid's initial slot via parent_slots"
        );
        let direct_box_child = Resolve::resolve_layers(
            &no_inherit_layers,
            &non_root_facts,
            &Inherited::from_parent(&r_with),
            None,
            &profile_env,
        )
        .expect("direct box child without parent_style");
        assert_eq!(
            direct_box_child.paint.background_color,
            ColorRgba::new(1, 2, 3, 255),
            "direct child without parent_style must inherit :root slot via parent_slots"
        );
    }

    // 3. 类型化 `@property` 作者值 IACVT 回退到虚拟根 `sheet_theme_defaults` 时，
    //    `update_font_size_unscaled` 必须忽略已失效的作者源串，不得在 `text_scale != 1.0` 下双重缩放 `rem`。
    let mut scaled_env = Environment::new();
    scaled_env.text_scale = super::FixedFactor::from_f64(2.0);
    let scaled_sheet = CompiledSheet::parse_css(
        "@property --sz { syntax: \"<length>\"; inherits: true; initial-value: 0px; } \
         .box { --sz: not-a-length; font-size: var(--sz); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("scaled sheet")
    .with_theme_defaults(&[("--sz", "calc(10px + 1rem)")])
    .expect("scaled default");
    let scaled_layers = StyleLayers {
        utilities: &[&scaled_sheet],
        ..StyleLayers::EMPTY
    };
    let scaled_st = Resolve::resolve_layers(
        &scaled_layers,
        &non_root_facts,
        &Inherited::root(&scaled_env),
        None,
        &scaled_env,
    )
    .expect("scaled IACVT fallback");
    assert_eq!(
        scaled_st.text.font_size,
        FixedPx::from_px_i32(52),
        "typed @property IACVT fallback to sheet default must not double-scale rem (10*2 + 32 = 52px)"
    );

    // 4. `inherits: false` 显式 `inherit` 在未传 `parent_style` (`None`) 时，必须经 `parent_slot_meta`
    //    与传 `Some(&parent)` 逐项等价地保留：
    //    (a) `text_scale != 1.0` 预去缩放字号（不双重缩放 `rem`）；
    //    (b) `missing_theme_causes` 缺失主题令牌严格报错；
    //    (c) `FULL_CASCADE` 下 `attr()` 污点 `<url>` 防护；
    //    且无伴随元信息时 `parent_slot_meta` 保持 `None`（零分配）。
    {
        use crate::cascade::ResolveError;
        use crate::theme::Theme;

        // 4a. `text_scale = 2.0` (`CURRENT` & `FULL_CASCADE`)
        for mut profile_env in [Environment::new(), Environment::full_cascade()] {
            profile_env.text_scale = super::FixedFactor::from_f64(2.0);
            let sheet = CompiledSheet::parse_css(
                "@property --ni { syntax: \"<length>\"; inherits: false; initial-value: 0px; } \
                 .p { --ni: calc(10px + 1rem); } \
                 .c { --ni: inherit; font-size: var(--ni); }",
                profile_env.capability,
            )
            .expect("ni length sheet");
            let layers = StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            };
            let parent = Resolve::resolve_layers(
                &layers,
                &Facts::standalone(NodeFacts::new("view").with_class("p")),
                &Inherited::root(&profile_env),
                None,
                &profile_env,
            )
            .expect("parent");
            let child_inherited = Inherited::from_parent(&parent);
            assert!(child_inherited.parent_slot_meta.is_some());
            assert!(child_inherited.font_size_custom_unscaled.is_none());
            let child_facts = Facts::standalone(NodeFacts::new("view").with_class("c"));
            let c_some = Resolve::resolve_layers(
                &layers,
                &child_facts,
                &child_inherited,
                Some(&parent),
                &profile_env,
            )
            .expect("c_some");
            let c_none = Resolve::resolve_layers(
                &layers,
                &child_facts,
                &child_inherited,
                None,
                &profile_env,
            )
            .expect("c_none");
            assert_eq!(c_some.text.font_size, FixedPx::from_px_i32(52));
            assert_eq!(
                c_none.text.font_size,
                FixedPx::from_px_i32(52),
                "parent_style = None must preserve parent_slot_meta font_size_custom_unscaled under {:?}",
                profile_env.capability.profile()
            );
        }

        // 4b. `missing_theme_causes` 严格报错 (`CURRENT` & `FULL_CASCADE`)
        for mut profile_env in [Environment::new(), Environment::full_cascade()] {
            profile_env.theme_vars = Arc::new(Theme::empty().to_cascade_theme_vars());
            let sheet = CompiledSheet::parse_css(
                "@property --color-primary { syntax: \"*\"; inherits: false; } \
                 .c { --color-primary: inherit; background-color: var(--color-primary); }",
                profile_env.capability,
            )
            .expect("ni missing sheet");
            let layers = StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            };
            let root = Resolve::resolve_layers(
                &layers,
                &Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT)),
                &Inherited::root(&profile_env),
                None,
                &profile_env,
            )
            .expect("root");
            let child_inherited = Inherited::from_parent(&root);
            assert!(child_inherited.parent_slot_meta.is_some());
            assert!(child_inherited.missing_theme_causes.is_none());
            let child_facts = Facts::standalone(NodeFacts::new("view").with_class("c"));
            for (tag, parent_ptr) in [("some", Some(&root)), ("none", None)] {
                let err = Resolve::resolve_layers(
                    &layers,
                    &child_facts,
                    &child_inherited,
                    parent_ptr,
                    &profile_env,
                )
                .expect_err("explicit inherit must propagate missing_theme_causes");
                assert!(
                    matches!(err, ResolveError::MissingThemeToken { ref name } if name == "--color-primary"),
                    "{tag} {:?}: expected --color-primary, got {err:?}",
                    profile_env.capability.profile()
                );
            }
        }

        // 4c. `FULL_CASCADE` `attr()` 污点 `<url>` 防护
        {
            let full_env = Environment::full_cascade();
            let sheet = CompiledSheet::parse_css(
                "@property --u { syntax: \"*\"; inherits: false; } \
                 .p { --u: attr(data-u type(*)); } \
                 .c { --u: inherit; background-image: var(--u); }",
                CapabilityMatrix::FULL_CASCADE,
            )
            .expect("attr taint sheet");
            let layers = StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            };
            let parent = Resolve::resolve_layers(
                &layers,
                &Facts::standalone(
                    NodeFacts::new("div")
                        .with_class("p")
                        .with_attr("data-u", "url(https://evil.example/a.png)"),
                ),
                &Inherited::root(&full_env),
                None,
                &full_env,
            )
            .expect("parent");
            let child_inherited = Inherited::from_parent(&parent);
            assert!(child_inherited.parent_slot_meta.is_some());
            assert!(child_inherited.attr_tainted_custom.is_none());
            let child_facts = Facts::standalone(NodeFacts::new("div").with_class("c"));
            let t_some = Resolve::resolve_layers_with_trace(
                &layers,
                &child_facts,
                &child_inherited,
                Some(&parent),
                &full_env,
            )
            .expect("t_some");
            let t_none = Resolve::resolve_layers_with_trace(
                &layers,
                &child_facts,
                &child_inherited,
                None,
                &full_env,
            )
            .expect("t_none");
            assert_eq!(t_some.computed_value("background-image"), "none");
            assert_eq!(
                t_none.computed_value("background-image"),
                "none",
                "parent_style = None must preserve parent_slot_meta attr taint for <url> guard"
            );
        }

        // 4d. 普通节点与无侧表元信息的 `@property` 节点保持 `parent_slot_meta == None`（零分配）。
        let plain_env = Environment::new();
        let plain_sheet = CompiledSheet::parse_css(
            "@property --c { syntax: \"<color>\"; inherits: false; initial-value: rgb(1, 2, 3); }",
            CapabilityMatrix::CURRENT,
        )
        .expect("plain prop");
        let plain_root = Resolve::resolve_layers(
            &StyleLayers {
                utilities: &[&plain_sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT)),
            &Inherited::root(&plain_env),
            None,
            &plain_env,
        )
        .expect("plain root");
        assert!(
            Inherited::from_parent(&plain_root)
                .parent_slot_meta
                .is_none(),
            "parent without slot metadata must not allocate ParentSlotMeta"
        );
    }
}
