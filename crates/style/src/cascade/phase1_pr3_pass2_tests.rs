//! Pass 2 继承限定重算、`LegacyCoexistence::container_type`、直接父级容器字体度量与无损行高回归测试。

use std::sync::Arc;

use crate::cascade::{
    BoxEdges, CapabilityMatrix, ColorRgba, CompiledSheet, Compose, ComposeInput, ContainerTypeFact,
    ContainerTypeVal, ElementTree, Environment, Facts, FixedPx, ForcedColorsPref, Inherited,
    InlineDecl, LegacyCoexistence, LengthPercentage, NodeFacts, PseudoStateFlags, Resolve,
    ResolveInput, Sheet, SheetRef, SizeValue, StandardProperty, StyleSet, SystemColorPalette,
    ThemeGeneration, ZIndexVal,
};
use crate::{Color, Property, StyleValue};

fn style_set_from_sheet(sheet: CompiledSheet) -> StyleSet {
    let sheet_ref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern sheet"));
    let mut compose = ComposeInput::new();
    compose.push_scope(sheet_ref);
    Compose::run(compose).expect("compose")
}

#[test]
fn pass2_preserves_non_inherited_current_color_and_isolates_inherited_current_color() {
    let red = ColorRgba([220, 38, 38, 255]);
    let black = ColorRgba([0, 0, 0, 255]);
    let blue = ColorRgba([0, 0, 255, 255]);

    for (env, matrix) in [
        (Environment::new(), CapabilityMatrix::CURRENT),
        (Environment::full_cascade(), CapabilityMatrix::FULL_CASCADE),
    ] {
        let css = if matrix == CapabilityMatrix::FULL_CASCADE {
            ".p { border: 2px solid; outline: 2px solid; text-decoration-line: underline; background-color: currentColor; box-shadow: 0 2px 4px currentColor; fill: currentColor; text-shadow: 1px 1px currentColor; }"
        } else {
            ".p { border: 2px solid; outline: 2px solid; text-decoration-line: underline; background-color: currentColor; box-shadow: 0 2px 4px currentColor; }"
        };
        let parent_sheet = CompiledSheet::parse_css(css, matrix).expect("parent css");
        let parent = Resolve::run_with_coexistence(
            ResolveInput::new(
                style_set_from_sheet(parent_sheet),
                &Facts::standalone(NodeFacts::new("view").with_class("p")),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                color: Some(red.0),
                ..LegacyCoexistence::EMPTY
            },
            &[],
        )
        .expect("parent resolve");

        assert_eq!(parent.style.text.color, red);
        assert_eq!(parent.style.paint.border_color, BoxEdges::all(red));
        assert_eq!(parent.style.paint.outline_color, red);
        assert_eq!(parent.style.text.text_decoration_color, red);
        assert_eq!(parent.style.paint.background_color, red);
        assert_eq!(
            parent.style.paint.box_shadow.as_deref().unwrap()[0].color,
            red
        );

        // Pass 2 完整保留全部非继承 `currentColor` 计算结果与符号模板，同时严格抑制继承属性。
        let desc = parent.descendant_style();
        assert_eq!(desc.paint.border_color, parent.style.paint.border_color);
        assert_eq!(desc.paint.outline_color, parent.style.paint.outline_color);
        assert_eq!(
            desc.text.text_decoration_color,
            parent.style.text.text_decoration_color
        );
        assert_eq!(
            desc.paint.background_color,
            parent.style.paint.background_color
        );
        assert_eq!(desc.paint.box_shadow, parent.style.paint.box_shadow);
        assert_eq!(desc.text.color, black);
        if matrix == CapabilityMatrix::FULL_CASCADE {
            assert_eq!(desc.paint.fill, Some(black));
            assert_eq!(desc.paint.text_shadow.as_deref().unwrap()[0].color, black);
        }

        // 子元素覆盖 `color: blue` 并显式继承非继承 `currentColor` 属性：按 CSS Color 4 保留符号 `currentColor` 并解析至 `blue`。
        let child_css = if matrix == CapabilityMatrix::FULL_CASCADE {
            ".c { color: rgb(0, 0, 255); border-top-color: inherit; outline-color: inherit; background-color: inherit; box-shadow: inherit; }"
        } else {
            ".c { color: rgb(0, 0, 255); border-color: inherit; outline-color: inherit; background-color: inherit; box-shadow: inherit; }"
        };
        let child_sheet = CompiledSheet::parse_css(child_css, matrix).expect("child css");
        let child = Resolve::run_with_coexistence(
            ResolveInput::new(
                style_set_from_sheet(child_sheet),
                &Facts::standalone(NodeFacts::new("view").with_class("c")),
                &Inherited::from_parent(desc),
                &env,
                ThemeGeneration::INITIAL,
            )
            .with_parent_style(desc),
            LegacyCoexistence::EMPTY,
            &[],
        )
        .expect("child resolve");
        assert_eq!(child.style.paint.border_color.top, blue);
        assert_eq!(child.style.paint.outline_color, blue);
        assert_eq!(child.style.paint.background_color, blue);
        assert_eq!(
            child.style.paint.box_shadow.as_deref().unwrap()[0].color,
            blue
        );
        if matrix == CapabilityMatrix::FULL_CASCADE {
            assert_eq!(child.style.paint.fill, Some(blue));
        }

        // `color-mix(in srgb, currentColor 50%, white)` 与孤立旧通道 `style:color` 均与主样式一致且不泄漏 `color`。
        let mix_decls = InlineDecl::parse_css(
            "background-color: color-mix(in srgb, currentColor 50%, white)",
            matrix,
        )
        .expect("mix decl");
        let mut combined = vec![InlineDecl::new(
            Property::TextColor,
            StyleValue::Color(Color::Literal(red.0)),
        )];
        combined.extend(mix_decls);
        let iso = Resolve::run_with_coexistence(
            ResolveInput::new(
                StyleSet::EMPTY,
                &Facts::standalone(NodeFacts::new("view")),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                isolate_typed_inline: true,
                ..LegacyCoexistence::EMPTY
            },
            &combined,
        )
        .expect("isolated color-mix");
        assert_eq!(iso.style.text.color, red);
        assert_eq!(iso.descendant_style().text.color, black);
        assert_eq!(
            iso.descendant_style().paint.background_color,
            iso.style.paint.background_color
        );
    }
}

#[test]
fn pass2_forced_colors_preserves_non_inherited_and_isolates_inherited_system_color() {
    let mut env = Environment::full_cascade();
    env.forced_colors = ForcedColorsPref::Active;
    env.system_colors = SystemColorPalette::light();
    let link_text = env.system_colors.link_text;
    let canvas_text = env.system_colors.canvas_text;
    let canvas = env.system_colors.canvas;

    let gp_sheet =
        CompiledSheet::parse_css(".gp { color: LinkText; }", CapabilityMatrix::FULL_CASCADE)
            .expect("gp");
    let gp = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(gp_sheet),
            &Facts::standalone(NodeFacts::new("view").with_class("gp")),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("gp resolve");
    assert_eq!(gp.style.text.color, link_text);

    let p_sheet = CompiledSheet::parse_css(
        ".p { forced-color-adjust: auto; background-color: rgb(0, 0, 255); border: 1px solid rgb(0, 128, 0); fill: rgb(255, 255, 0); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("p");
    let p_inherited = Inherited::from_parent(gp.descendant_style());
    let p = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(p_sheet),
            &Facts::standalone(NodeFacts::new("view").with_class("p")),
            &p_inherited,
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(gp.descendant_style()),
        LegacyCoexistence {
            color: Some([220, 38, 38, 255]),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("p resolve");

    // Pass 1：作者旧 sRGB `color` 触发强制系统色 `CanvasText`；非继承背景与边框配对 `Canvas` / `CanvasText`。
    assert_eq!(p.style.text.color, canvas_text);
    assert_eq!(p.style.paint.background_color, canvas);
    assert_eq!(p.style.paint.border_color, BoxEdges::all(canvas_text));

    // Pass 2：保留 Pass 1 非继承背景与边框，同时继承属性回退至祖父级系统色 `LinkText`，绝不把旧红色塞进 `unforced_color`。
    let desc = p.descendant_style();
    assert_eq!(desc.paint.background_color, p.style.paint.background_color);
    assert_eq!(desc.paint.border_color, p.style.paint.border_color);
    assert_eq!(desc.text.color, link_text);
    assert_eq!(desc.paint.fill, Some(link_text));

    let gc_sheet = CompiledSheet::parse_css(
        ".gc { forced-color-adjust: none; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("gc");
    let gc = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(gc_sheet),
            &Facts::standalone(NodeFacts::new("view").with_class("gc")),
            &Inherited::from_parent(desc),
            &env,
            ThemeGeneration::INITIAL,
        )
        .with_parent_style(desc),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("gc resolve");
    assert_eq!(gc.style.text.color, link_text);
}

#[test]
fn legacy_container_type_coexistence_precedence_revert_and_strict_tokens() {
    let mut env = Environment::new();
    env.strict_theme_tokens = true;

    // 1. 旧 `container`（Utilities 级 `InlineSize`）胜出 `Components` 的 `size`、`inherit`（继承根 `normal`）及 `var(--missing)`（不触发 strict_theme_tokens 报错）。
    for css in [
        ".c { container-type: size; }",
        ".c { container-type: inherit; }",
        ".c { container-type: var(--missing-container-token); }",
    ] {
        let comp = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("comp");
        let comp_ref = SheetRef::new(Sheet::try_intern_compiled(comp).expect("intern"));
        let mut compose = ComposeInput::new();
        compose.push_scope(comp_ref);
        let ss = Compose::run(compose).expect("compose");

        let out = Resolve::run_with_coexistence(
            ResolveInput::new(
                ss,
                &Facts::standalone(NodeFacts::new("view").with_class("c").with_container(
                    ContainerTypeFact::Normal,
                    Vec::new(),
                    Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
                )),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                color: Some([220, 38, 38, 255]),
                container_type: Some(ContainerTypeVal::InlineSize),
                ..LegacyCoexistence::EMPTY
            },
            &[],
        )
        .expect("legacy container must beat components");
        assert_eq!(out.style.props.container_type, ContainerTypeVal::InlineSize);
        assert_eq!(
            out.descendant_style().props.container_type,
            ContainerTypeVal::InlineSize
        );
        assert!(
            !out.written_utilities_or_above
                .contains(StandardProperty::ContainerType)
        );
        let child_sheet = CompiledSheet::parse_css(
            "@container (min-width: 200px) { .item { opacity: 0.5; } }
             @container (min-height: 100px) { .item { z-index: 9; } }",
            CapabilityMatrix::CURRENT,
        )
        .expect("child cq");
        let child = Resolve::run_with_coexistence(
            ResolveInput::new(
                style_set_from_sheet(child_sheet),
                &Facts::standalone(NodeFacts::new("view").with_class("item")),
                &Inherited::from_parent(out.descendant_style()),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence::EMPTY,
            &[],
        )
        .expect("child cq resolve");
        assert_eq!(child.style.paint.opacity.to_f32(), 0.5);
        assert_eq!(child.style.layout.z_index, ZIndexVal::Auto);
    }

    // 2. Utilities / Inline / !important / revert / revert-layer 优先级矩阵。
    let comp_size =
        CompiledSheet::parse_css(".c { container-type: size; }", CapabilityMatrix::CURRENT)
            .expect("comp size");
    let comp_imp = CompiledSheet::parse_css(
        ".c { container-type: size !important; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("comp imp");
    let util_size =
        CompiledSheet::parse_css(".c { container-type: size; }", CapabilityMatrix::CURRENT)
            .expect("util size");
    let util_rev_layer = CompiledSheet::parse_css(
        ".c { container-type: revert-layer; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("util rev-layer");

    let run = |comp: Option<&CompiledSheet>, util: Option<&CompiledSheet>, inline: &str| {
        let mut compose = ComposeInput::new();
        if let Some(s) = comp {
            compose.push_scope(SheetRef::new(
                Sheet::try_intern_compiled(s.clone()).expect("intern"),
            ));
        }
        if let Some(s) = util {
            compose.push_caller(SheetRef::new(
                Sheet::try_intern_compiled(s.clone()).expect("intern"),
            ));
        }
        let ss = Compose::run(compose).expect("compose");
        let decls = if inline.is_empty() {
            Vec::new()
        } else {
            InlineDecl::parse_css(inline, CapabilityMatrix::CURRENT).expect("inline")
        };
        Resolve::run_with_coexistence(
            ResolveInput::new(
                ss,
                &Facts::standalone(NodeFacts::new("view").with_class("c")),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                container_type: Some(ContainerTypeVal::InlineSize),
                ..LegacyCoexistence::EMPTY
            },
            &decls,
        )
        .expect("resolve")
    };

    assert_eq!(
        run(Some(&comp_size), Some(&util_size), "")
            .style
            .props
            .container_type,
        ContainerTypeVal::Size
    );
    assert_eq!(
        run(Some(&comp_size), None, "container-type: revert-layer")
            .style
            .props
            .container_type,
        ContainerTypeVal::InlineSize
    );
    let rev_to_comp = run(Some(&comp_size), Some(&util_rev_layer), "");
    assert_eq!(
        rev_to_comp.style.props.container_type,
        ContainerTypeVal::Size
    );
    assert!(
        rev_to_comp
            .reverted_utilities_or_above
            .contains(StandardProperty::ContainerType)
    );
    assert_eq!(
        run(Some(&comp_imp), None, "").style.props.container_type,
        ContainerTypeVal::Size
    );

    // 3. `FULL_CASCADE` 下 `Components` `container-type: normal` 不覆盖旧 `InlineSize`，
    //    `Utilities` `container-type: normal` 与 `revert` 可覆盖/回退旧 `InlineSize`。
    let full_env = Environment::full_cascade();
    let full_comp_normal = CompiledSheet::parse_css(
        ".c { container-type: normal; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("full comp normal");
    let full_comp_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            style_set_from_sheet(full_comp_normal.clone()),
            &Facts::standalone(NodeFacts::new("view").with_class("c")),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            container_type: Some(ContainerTypeVal::InlineSize),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("full comp normal");
    assert_eq!(
        full_comp_out.style.props.container_type,
        ContainerTypeVal::InlineSize
    );
    let mut util_compose = ComposeInput::new();
    util_compose.push_caller(SheetRef::new(
        Sheet::try_intern_compiled(full_comp_normal).expect("intern"),
    ));
    let full_util_out = Resolve::run_with_coexistence(
        ResolveInput::new(
            Compose::run(util_compose).expect("compose"),
            &Facts::standalone(NodeFacts::new("view").with_class("c")),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            container_type: Some(ContainerTypeVal::InlineSize),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("full util normal");
    assert_eq!(
        full_util_out.style.props.container_type,
        ContainerTypeVal::Normal
    );
    let full_util_rev = CompiledSheet::parse_css(
        ".c { container-type: revert; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("full util rev");
    let mut rev_compose = ComposeInput::new();
    rev_compose.push_scope(SheetRef::new(
        Sheet::try_intern_compiled(comp_size).expect("intern"),
    ));
    rev_compose.push_caller(SheetRef::new(
        Sheet::try_intern_compiled(full_util_rev).expect("intern"),
    ));
    let rev_all = Resolve::run_with_coexistence(
        ResolveInput::new(
            Compose::run(rev_compose).expect("compose"),
            &Facts::standalone(NodeFacts::new("view").with_class("c")),
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            container_type: Some(ContainerTypeVal::InlineSize),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("full util rev");
    assert_eq!(rev_all.style.props.container_type, ContainerTypeVal::Normal);
    assert!(
        rev_all
            .reverted_utilities_or_above
            .contains(StandardProperty::ContainerType)
    );
}

#[test]
fn direct_parent_container_font_metrics_and_style_query_lossless_precision() {
    // 1. `CURRENT` 与 `FULL_CASCADE` 树内两遍测量回写（`container_font_size == None`）：
    //    直接子节点与孙节点均按容器实际 24px（而非被抑制的 16px）求值 `@container (min-width: 10em/15em)`。
    for (env, matrix) in [
        (Environment::new(), CapabilityMatrix::CURRENT),
        (Environment::full_cascade(), CapabilityMatrix::FULL_CASCADE),
    ] {
        let mut tree = ElementTree::new();
        let p_id = tree
            .add_node(
                None,
                NodeFacts::new("view").with_class("host").with_container(
                    ContainerTypeFact::InlineSize,
                    Vec::new(),
                    None,
                ),
            )
            .expect("add parent");
        let c_id = tree
            .add_node(Some(p_id), NodeFacts::new("view").with_class("item"))
            .expect("add child");
        let g_id = tree
            .add_node(Some(c_id), NodeFacts::new("view").with_class("item"))
            .expect("add grandchild");
        let mut tree = Arc::new(tree);

        let p_out = Resolve::run_with_coexistence(
            ResolveInput::new(
                StyleSet::EMPTY,
                &Facts::in_tree(Arc::clone(&tree), p_id),
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                font_size_unscaled: Some(24.0),
                ..LegacyCoexistence::EMPTY
            },
            &[],
        )
        .expect("parent");
        let p_inherited = Inherited::from_parent(p_out.descendant_style());
        assert_eq!(p_inherited.font_size, FixedPx::from_px_i32(16));

        // 模拟两遍布局回写测量尺寸（递增 `tree.instance_id()`，保持 `container_font_size == None`）。
        Arc::make_mut(&mut tree)
            .node_mut(p_id)
            .unwrap()
            .container_size = Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(100)));

        let cq_sheet = CompiledSheet::parse_css(
            "@container (min-width: 10em) { .item { opacity: 0.5; } }
             @container (min-width: 15em) { .item { opacity: 0.25; } }",
            matrix,
        )
        .expect("cq");
        let cq_ss = style_set_from_sheet(cq_sheet);
        let child = Resolve::run_with_coexistence(
            ResolveInput::new(
                cq_ss,
                &Facts::in_tree(Arc::clone(&tree), c_id),
                &p_inherited,
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence::EMPTY,
            &[],
        )
        .expect("direct child");
        assert_eq!(
            child.style.paint.opacity.to_f32(),
            0.5,
            "direct child must evaluate em against 24px (10em=240<=300, 15em=360>300)"
        );
        let grandchild = Resolve::run_with_coexistence(
            ResolveInput::new(
                cq_ss,
                &Facts::in_tree(Arc::clone(&tree), g_id),
                &Inherited::from_parent(child.descendant_style()),
                &env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence::EMPTY,
            &[],
        )
        .expect("grandchild");
        assert_eq!(grandchild.style.paint.opacity.to_f32(), 0.5);
    }

    // 2. `FULL_CASCADE` 直接父级组合 `(min-width: 10em) and style(--len: 2em)` 与非容器未具名 `@container style(...)`。
    let full_env = Environment::full_cascade();
    let style_cq_sheet = CompiledSheet::parse_css(
        "@property --len { syntax: '<length>'; inherits: true; initial-value: 0px; }
         @property --lhlen { syntax: '<length>'; inherits: true; initial-value: 0px; }
         .card { container-type: inline-size; container-name: card; --len: 2em; --lhlen: 1lh; }
         .plain { --len: 2em; --lhlen: 1lh; }
         @container card (min-width: 10em) and style(--len: 2em) and style(--lhlen: 1lh) { .child { opacity: 0.5; } }
         @container style(--len: 2em) and style(--lhlen: 1lh) { .child { z-index: 7; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("style cq");
    let style_ss = style_set_from_sheet(style_cq_sheet);
    for (cls, expect_opacity, expect_z) in [
        ("card", 0.5_f32, ZIndexVal::Integer(7)),
        ("plain", 1.0_f32, ZIndexVal::Integer(7)),
    ] {
        let p = Resolve::run_with_coexistence(
            ResolveInput::new(
                style_ss,
                &Facts::standalone(NodeFacts::new("view").with_class(cls).with_container(
                    ContainerTypeFact::Normal,
                    Vec::new(),
                    Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(100))),
                )),
                &Inherited::root(&full_env),
                &full_env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence {
                font_size_unscaled: Some(24.0),
                line_height: Some(2.5),
                ..LegacyCoexistence::EMPTY
            },
            &[],
        )
        .expect("parent");
        let c = Resolve::run_with_coexistence(
            ResolveInput::new(
                style_ss,
                &Facts::standalone(NodeFacts::new("view").with_class("child")),
                &Inherited::from_parent(p.descendant_style()),
                &full_env,
                ThemeGeneration::INITIAL,
            ),
            LegacyCoexistence::EMPTY,
            &[],
        )
        .expect("child");
        assert_eq!(c.style.paint.opacity.to_f32(), expect_opacity);
        assert_eq!(c.style.layout.z_index, expect_z);
    }

    // 3. 无关旧 `color` 触发 Pass 2 时无 `FixedPx` 量化漂移：`16px * 1.23 = 19.68px`，`10lh == 196.8px` 精确命中且 `Inherited` 逐位相等。
    let lh_cq_sheet = CompiledSheet::parse_css(
        ".box { container-type: inline-size; font-size: 16px; line-height: 1.23; }
         @container (min-width: 10lh) { .item { opacity: 0.5; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("lh cq");
    let lh_ss = style_set_from_sheet(lh_cq_sheet);
    let box_facts = Facts::standalone(NodeFacts::new("view").with_class("box").with_container(
        ContainerTypeFact::Normal,
        Vec::new(),
        Some((FixedPx::from_f64_px(196.8), FixedPx::from_px_i32(100))),
    ));
    let clean_box = Resolve::run_with_coexistence(
        ResolveInput::new(
            lh_ss,
            &box_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("clean box");
    let colored_box = Resolve::run_with_coexistence(
        ResolveInput::new(
            lh_ss,
            &box_facts,
            &Inherited::root(&full_env),
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            color: Some([255, 0, 0, 255]),
            ..LegacyCoexistence::EMPTY
        },
        &[],
    )
    .expect("colored box");
    assert_eq!(
        Inherited::from_parent(colored_box.descendant_style()),
        Inherited::from_parent(clean_box.descendant_style()),
        "unrelated legacy color must not quantize or drift container Inherited metrics"
    );
    let item = Resolve::run_with_coexistence(
        ResolveInput::new(
            lh_ss,
            &Facts::standalone(NodeFacts::new("view").with_class("item")),
            &Inherited::from_parent(colored_box.descendant_style()),
            &full_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("item");
    assert_eq!(item.style.paint.opacity.to_f32(), 0.5);
}

#[test]
fn root_isolated_typed_inline_font_size_and_unstyled_root_zero_prop_alloc() {
    let env = Environment::full_cascade();
    let root_facts = Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
    let mut decls = vec![InlineDecl::new(Property::FontSize, StyleValue::Points(24))];
    decls.extend(
        InlineDecl::parse_css("width: 1rem; height: 1em", CapabilityMatrix::FULL_CASCADE)
            .expect("rem/em"),
    );
    let isolated_root = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &root_facts,
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence {
            isolate_typed_inline: true,
            ..LegacyCoexistence::EMPTY
        },
        &decls,
    )
    .expect("isolated root");
    assert_eq!(
        isolated_root.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(16)))
    );
    assert_eq!(
        isolated_root.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(24)))
    );
    assert_eq!(
        isolated_root.descendant_style().layout.width,
        isolated_root.style.layout.width
    );
    assert_eq!(
        isolated_root.descendant_style().layout.height,
        isolated_root.style.layout.height
    );
    let iso_inherited = Inherited::from_parent(isolated_root.descendant_style());
    assert_eq!(iso_inherited.root_font_size_px, None);
    assert_eq!(iso_inherited.root_line_height_px, None);

    // 模拟渲染桥未声明字号根节点覆盖 `inherited.font_size = 14px`：`CURRENT` 下不分配 `PropagationState` 且 `1rem`/`1rlh` 保持默认根基准。
    let cur_env = Environment::new();
    let mut root_inherited = Inherited::root(&cur_env);
    root_inherited.font_size = FixedPx::from_px_i32(14);
    let unstyled_root = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &root_facts,
            &root_inherited,
            &cur_env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &[],
    )
    .expect("unstyled root");
    assert!(
        unstyled_root.style.prop_state().is_none(),
        "unstyled CURRENT root must not box PropagationState when inherited.font_size differs"
    );
    let child_rem = Resolve::run_with_coexistence(
        ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::standalone(NodeFacts::new("view")),
            &Inherited::from_parent(unstyled_root.descendant_style()),
            &env,
            ThemeGeneration::INITIAL,
        ),
        LegacyCoexistence::EMPTY,
        &InlineDecl::parse_css("width: 1rem; height: 1rlh", CapabilityMatrix::FULL_CASCADE)
            .expect("rem/rlh"),
    )
    .expect("child rem/rlh");
    assert_eq!(
        child_rem.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(16)))
    );
    assert_eq!(
        child_rem.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(19.2)))
    );
}

#[test]
fn zenui_color_tokens_round_trip_with_css_var_helpers() {
    use crate::theme::{ZENUI_COLOR_TOKENS, color_token_css_var, color_token_from_css_var};
    use crate::token::{ColorToken, TokenId};

    assert_eq!(ZENUI_COLOR_TOKENS.len(), ColorToken::tokens().count());
    for &(token, var_name) in ZENUI_COLOR_TOKENS {
        assert_eq!(color_token_css_var(token), var_name);
        assert_eq!(color_token_from_css_var(var_name), Some(token));
    }
    for descriptor in ColorToken::tokens() {
        let TokenId::Color(ct) = descriptor.id() else {
            panic!("expected color token");
        };
        let var_name = color_token_css_var(ct);
        assert_eq!(color_token_from_css_var(var_name), Some(ct));
    }
    assert_eq!(color_token_from_css_var("--color-red-500"), None);
    assert_eq!(color_token_from_css_var("--not-a-color"), None);
}

#[test]
fn missing_theme_causes_propagate_across_inheritance_revert_layer_and_typed_inline() {
    use std::sync::Arc;

    use crate::theme::Theme;
    use crate::token::{ColorToken, ShadowValue, TokenId, TokenValue};
    use crate::{Color, Property, StyleValue};

    use super::StyleLayers;
    use super::facts::{ElementTree, PseudoStateFlags, ResolveError, ThemeVars};

    // 1. `strict_theme_tokens: true` 下，ThemeVars 别名缺失根因沿 root -> child (fast_inherited_only)
    //    -> grandchild 与含本地自定义属性的子节点完整传播；`inherits: false` 的 `@property` 不隐式泄漏，
    //    仅显式 `inherit` 时传播根因。
    {
        let mut tv = ThemeVars::new();
        tv.insert("--alias", "var(--ghost)").expect("alias");
        tv.insert("--local-prop", "var(--ghost-local)")
            .expect("local");
        let mut env = Environment::full_cascade();
        env.theme_vars = Arc::new(tv);
        env.strict_theme_tokens = true;

        let mut tree = ElementTree::new();
        let root = tree
            .add_node(
                None,
                NodeFacts::new("div").with_states(PseudoStateFlags::ROOT),
            )
            .expect("root");
        let child = tree
            .add_node(Some(root), NodeFacts::new("div").with_class("c"))
            .expect("child");
        let grandchild = tree
            .add_node(Some(child), NodeFacts::new("div").with_class("g"))
            .expect("grandchild");
        let tree = Arc::new(tree);

        let reg_sheet = CompiledSheet::parse_css(
            "@property --local-prop { syntax: \"*\"; inherits: false; }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("reg");
        let root_style = Resolve::resolve_layers(
            &StyleLayers {
                base: &[&reg_sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::in_tree(Arc::clone(&tree), root),
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect("root resolves without consuming broken aliases");

        // 1a. 中间节点不消费，但须透传根因给孙节点（同时覆盖无 `@property` 的 `fast_inherited_only`
        //     与携带 `@property` 的 `reuse_inherited_custom` 两条路径）。
        let pass_through_fast = Resolve::resolve_layers(
            &StyleLayers::EMPTY,
            &Facts::in_tree(Arc::clone(&tree), child),
            &Inherited::from_parent(&root_style),
            Some(&root_style),
            &env,
        )
        .expect("fast pass-through child");
        let pass_through_reg = Resolve::resolve_layers(
            &StyleLayers {
                base: &[&reg_sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::in_tree(Arc::clone(&tree), child),
            &Inherited::from_parent(&root_style),
            Some(&root_style),
            &env,
        )
        .expect("registered pass-through child");

        let consume_alias = CompiledSheet::parse_css(
            ".g { width: var(--alias); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("consume");
        for (tag, mid) in [
            ("fast_inherited_only", &pass_through_fast),
            ("reuse_inherited_custom", &pass_through_reg),
        ] {
            let err_gc = Resolve::resolve_layers(
                &StyleLayers {
                    utilities: &[&consume_alias],
                    ..StyleLayers::EMPTY
                },
                &Facts::in_tree(Arc::clone(&tree), grandchild),
                &Inherited::from_parent(mid),
                Some(mid),
                &env,
            )
            .expect_err("grandchild must inherit missing cause of --alias");
            assert!(
                matches!(err_gc, ResolveError::MissingThemeToken { ref name } if name == "--ghost"),
                "{tag}: expected --ghost, got {err_gc:?}"
            );
        }

        // 1b. 子节点含本地自定义属性（fast_inherited_only = false）仍须报错。
        let child_with_local = CompiledSheet::parse_css(
            ".c { --other: 1px; width: var(--alias); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("child local");
        let err_nonfast = Resolve::resolve_layers(
            &StyleLayers {
                utilities: &[&child_with_local],
                ..StyleLayers::EMPTY
            },
            &Facts::in_tree(Arc::clone(&tree), child),
            &Inherited::from_parent(&root_style),
            Some(&root_style),
            &env,
        )
        .expect_err("non-fast child must inherit missing cause");
        assert!(
            matches!(err_nonfast, ResolveError::MissingThemeToken { ref name } if name == "--ghost"),
            "expected --ghost, got {err_nonfast:?}"
        );

        // 1c. `inherits: false` 的 `--local-prop` 不隐式泄漏；显式 `--local-prop: inherit` 才传播。
        let implicit_local = CompiledSheet::parse_css(
            ".c { width: var(--local-prop); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("implicit local");
        let implicit_ok = Resolve::resolve_layers(
            &StyleLayers {
                base: &[&reg_sheet],
                utilities: &[&implicit_local],
                ..StyleLayers::EMPTY
            },
            &Facts::in_tree(Arc::clone(&tree), child),
            &Inherited::from_parent(&root_style),
            Some(&root_style),
            &env,
        )
        .expect("inherits:false property must not implicitly leak parent missing cause");
        assert_eq!(implicit_ok.layout.width, SizeValue::Auto);

        let explicit_local = CompiledSheet::parse_css(
            ".c { --local-prop: inherit; width: var(--local-prop); }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .expect("explicit local");
        let err_explicit = Resolve::resolve_layers(
            &StyleLayers {
                base: &[&reg_sheet],
                utilities: &[&explicit_local],
                ..StyleLayers::EMPTY
            },
            &Facts::in_tree(Arc::clone(&tree), child),
            &Inherited::from_parent(&root_style),
            Some(&root_style),
            &env,
        )
        .expect_err("explicit inherit of inherits:false property must propagate missing cause");
        assert!(
            matches!(err_explicit, ResolveError::MissingThemeToken { ref name } if name == "--ghost-local"),
            "expected --ghost-local, got {err_explicit:?}"
        );
    }

    // 2. 不完整自定义主题下：类型化 inline `Color::Token` / `Color::TokenAlpha` / `StyleValue::Shadow`
    //    不得被烘焙的 `light-dark(...)` 回退掩盖；`revert-layer` 与非根 `unset`/`inherit`/`revert`
    //    也不得把 `missing_required` 静默转为 IACVT，但显式 `initial` 仍按作者失效保留 IACVT。
    {
        let mut theme = Theme::empty();
        for descriptor in ColorToken::tokens() {
            if !matches!(
                descriptor.id(),
                TokenId::Color(ColorToken::Success | ColorToken::Shadow)
            ) {
                theme
                    .set(descriptor.id(), TokenValue::Color([1, 2, 3, 255]))
                    .expect("set color");
            }
        }
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
        let facts = Facts::standalone(NodeFacts::new("view"));

        for (inline, expected_var) in [
            (
                InlineDecl::new(
                    Property::Background,
                    StyleValue::Color(Color::Token(ColorToken::Success)),
                ),
                "--color-success",
            ),
            (
                InlineDecl::new(
                    Property::Background,
                    StyleValue::Color(Color::TokenAlpha(ColorToken::Success, 50)),
                ),
                "--color-success",
            ),
            (
                InlineDecl::new(
                    Property::Shadow,
                    StyleValue::Shadow(ShadowValue::new(0, 2, 4, 0, ColorToken::Shadow)),
                ),
                "--color-shadow",
            ),
        ] {
            let err = Resolve::run_with_extra_inline(
                ResolveInput::new(
                    StyleSet::EMPTY,
                    &facts,
                    &Inherited::root(&env),
                    &env,
                    ThemeGeneration::INITIAL,
                ),
                &[inline],
            )
            .expect_err("typed inline missing token must fail");
            assert!(
                matches!(err, ResolveError::MissingThemeToken { ref name } if name == expected_var),
                "expected {expected_var}, got {err:?}"
            );
        }

        // `:root` 上的 `--color-success: revert-layer` 保留缺失根因（自身与子节点均报错），
        // 而显式 `--color-success: initial` 按作者失效转为 IACVT。
        let root_facts =
            Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
        let root_rev = Resolve::run_with_extra_inline(
            ResolveInput::new(
                StyleSet::EMPTY,
                &root_facts,
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            &InlineDecl::parse_css("--color-success: revert-layer", CapabilityMatrix::CURRENT)
                .expect("rev-layer"),
        )
        .expect("root rev-layer without consumer");
        let child_consume_err = Resolve::run_with_extra_inline(
            ResolveInput::new(
                StyleSet::EMPTY,
                &facts,
                &Inherited::from_parent(&root_rev.style),
                &env,
                ThemeGeneration::INITIAL,
            ),
            &InlineDecl::parse_css(
                "background-color: var(--color-success)",
                CapabilityMatrix::CURRENT,
            )
            .expect("consume"),
        )
        .expect_err("child under root revert-layer must still report missing --color-success");
        assert!(
            matches!(
                child_consume_err,
                ResolveError::MissingThemeToken { ref name } if name == "--color-success"
            ),
            "expected --color-success, got {child_consume_err:?}"
        );

        let root_init = Resolve::run_with_extra_inline(
            ResolveInput::new(
                StyleSet::EMPTY,
                &root_facts,
                &Inherited::root(&env),
                &env,
                ThemeGeneration::INITIAL,
            ),
            &InlineDecl::parse_css("--color-success: initial", CapabilityMatrix::CURRENT)
                .expect("init"),
        )
        .expect("root initial");
        let child_after_init = Resolve::run_with_extra_inline(
            ResolveInput::new(
                StyleSet::EMPTY,
                &facts,
                &Inherited::from_parent(&root_init.style),
                &env,
                ThemeGeneration::INITIAL,
            ),
            &InlineDecl::parse_css(
                "background-color: var(--color-success)",
                CapabilityMatrix::CURRENT,
            )
            .expect("consume"),
        )
        .expect("explicit author initial on parent keeps IACVT");
        assert_eq!(
            child_after_init.style.paint.background_color,
            ColorRgba::TRANSPARENT
        );

        // 非根子节点上 `--color-success: unset` / `inherit` / `revert` / `revert-layer` 均不得吞错。
        let clean_root = Resolve::run(ResolveInput::new(
            StyleSet::EMPTY,
            &root_facts,
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("clean root");
        for kw in ["unset", "inherit", "revert", "revert-layer"] {
            let decls = InlineDecl::parse_css(
                &format!("--color-success: {kw}; background-color: var(--color-success)"),
                CapabilityMatrix::CURRENT,
            )
            .expect("kw");
            let err = Resolve::run_with_extra_inline(
                ResolveInput::new(
                    StyleSet::EMPTY,
                    &facts,
                    &Inherited::from_parent(&clean_root),
                    &env,
                    ThemeGeneration::INITIAL,
                )
                .with_parent_style(&clean_root),
                &decls,
            )
            .expect_err("non-root keyword fallback must not silence missing token");
            assert!(
                matches!(err, ResolveError::MissingThemeToken { ref name } if name == "--color-success"),
                "kw={kw}: expected --color-success, got {err:?}"
            );
        }
    }

    // 3. `CompiledSheet::with_theme_defaults` 在 `:root`、独立非根与真实子节点上的严格一致性：
    //    - 若 `env.theme_vars` 未定义 `--color-success`（即使标为 `missing_required`），显式
    //      `with_theme_defaults` 须覆盖临时根因，使三者一致求得表默认值（含 `@property` 与 `var(..., fb)`）；
    //    - 若 `env.theme_vars` 已显式定义损坏主题别名（如 `--shadow-sm: ... var(--color-shadow)`），
    //      则 `env.theme_vars` 优先遮蔽 `sheet_theme_defaults`，三者一致返回 `MissingThemeToken`。
    {
        use crate::token::ShadowToken;

        let mut theme = Theme::empty();
        theme
            .set(
                TokenId::Shadow(ShadowToken::Small),
                TokenValue::Shadow(ShadowValue::new(0, 1, 2, 0, ColorToken::Shadow)),
            )
            .expect("shadow.sm");
        let mut env = Environment::new();
        env.theme_vars = Arc::new(theme.to_cascade_theme_vars());

        let root_facts = Facts::standalone(
            NodeFacts::new("view")
                .with_class("box")
                .with_states(PseudoStateFlags::ROOT),
        );
        let non_root_facts = Facts::standalone(NodeFacts::new("view").with_class("box"));
        let clean_root = Resolve::run(ResolveInput::new(
            StyleSet::EMPTY,
            &Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT)),
            &Inherited::root(&env),
            &env,
            ThemeGeneration::INITIAL,
        ))
        .expect("clean root");

        for css in [
            ".box { background-color: var(--color-success); }",
            ".box { background-color: var(--color-success, rgb(9, 9, 9)); }",
            "@property --color-success { syntax: \"*\"; inherits: true; } \
             .box { background-color: var(--color-success, rgb(9, 9, 9)); }",
            "@property --color-success { syntax: \"*\"; inherits: true; initial-value: rgb(0, 0, 0); } \
             .box { background-color: var(--color-success); }",
            "@property --color-success { syntax: \"<color>\"; inherits: true; initial-value: rgb(0, 0, 0); } \
             .box { background-color: var(--color-success); }",
        ] {
            let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)
                .expect("sheet")
                .with_theme_defaults(&[("--color-success", "rgb(1, 2, 3)")])
                .expect("theme defaults");
            let layers = StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            };
            let root_style =
                Resolve::resolve_layers(&layers, &root_facts, &Inherited::root(&env), None, &env)
                    .expect("root sheet default");
            let standalone_style = Resolve::resolve_layers(
                &layers,
                &non_root_facts,
                &Inherited::root(&env),
                None,
                &env,
            )
            .expect("standalone non-root sheet default");
            let child_style = Resolve::resolve_layers(
                &layers,
                &non_root_facts,
                &Inherited::from_parent(&clean_root),
                Some(&clean_root),
                &env,
            )
            .expect("real child sheet default");
            let expected = ColorRgba::new(1, 2, 3, 255);
            assert_eq!(root_style.paint.background_color, expected, "css={css}");
            assert_eq!(
                standalone_style.paint.background_color, expected,
                "css={css}"
            );
            assert_eq!(child_style.paint.background_color, expected, "css={css}");
            for (tag, st) in [
                ("root", &root_style),
                ("standalone", &standalone_style),
                ("child", &child_style),
            ] {
                assert!(
                    st.cssom()
                        .and_then(|c| c.missing_theme_causes.as_ref())
                        .is_none_or(|m| m.keys().all(|id| id.as_str() != "--color-success")),
                    "{tag} css={css}: valid sheet default must never commit contradictory missing_theme_causes"
                );
            }
        }

        // 3b. 非根 CSS-wide 关键字（直写与 `var()` 代换后的 `inherit` / `unset` / `revert` / `revert-layer`）
        //     必须与无声明路径一致继承 `sheet_theme_defaults`；`initial` 保持失效；`:root` 仅 `revert-layer` 落入主题层。
        for (kw, expect_root, expect_non_root) in [
            (
                "inherit",
                ColorRgba::new(9, 9, 9, 255),
                ColorRgba::new(1, 2, 3, 255),
            ),
            (
                "unset",
                ColorRgba::new(9, 9, 9, 255),
                ColorRgba::new(1, 2, 3, 255),
            ),
            (
                "revert",
                ColorRgba::new(9, 9, 9, 255),
                ColorRgba::new(1, 2, 3, 255),
            ),
            (
                "revert-layer",
                ColorRgba::new(1, 2, 3, 255),
                ColorRgba::new(1, 2, 3, 255),
            ),
            (
                "initial",
                ColorRgba::new(9, 9, 9, 255),
                ColorRgba::new(9, 9, 9, 255),
            ),
        ] {
            for css in [
                format!(
                    ".box {{ --color-success: {kw}; background-color: var(--color-success, rgb(9, 9, 9)); }}"
                ),
                format!(
                    ".box {{ --color-success: var(--absent, {kw}); background-color: var(--color-success, rgb(9, 9, 9)); }}"
                ),
            ] {
                let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT)
                    .expect("kw sheet")
                    .with_theme_defaults(&[("--color-success", "rgb(1, 2, 3)")])
                    .expect("kw theme defaults");
                let layers = StyleLayers {
                    utilities: &[&sheet],
                    ..StyleLayers::EMPTY
                };
                let root_style = Resolve::resolve_layers(
                    &layers,
                    &root_facts,
                    &Inherited::root(&env),
                    None,
                    &env,
                )
                .expect("root kw");
                let standalone_style = Resolve::resolve_layers(
                    &layers,
                    &non_root_facts,
                    &Inherited::root(&env),
                    None,
                    &env,
                )
                .expect("standalone kw");
                let child_style = Resolve::resolve_layers(
                    &layers,
                    &non_root_facts,
                    &Inherited::from_parent(&clean_root),
                    Some(&clean_root),
                    &env,
                )
                .expect("child kw");
                assert_eq!(root_style.paint.background_color, expect_root, "root {css}");
                assert_eq!(
                    standalone_style.paint.background_color, expect_non_root,
                    "standalone {css}"
                );
                assert_eq!(
                    child_style.paint.background_color, expect_non_root,
                    "child {css}"
                );
                // 同样验证无 fallback 的直读 `var(--color-success)` 在非根 `inherit`/`unset`/`revert`/`revert-layer`
                // 不会因残留 `missing_theme_causes` 误报 `MissingThemeToken`。
                if expect_non_root == ColorRgba::new(1, 2, 3, 255) {
                    let strict_css = format!(
                        ".box {{ --color-success: {kw}; background-color: var(--color-success); }}"
                    );
                    let strict_sheet =
                        CompiledSheet::parse_css(&strict_css, CapabilityMatrix::CURRENT)
                            .expect("strict kw sheet")
                            .with_theme_defaults(&[("--color-success", "rgb(1, 2, 3)")])
                            .expect("strict kw defaults");
                    let strict_layers = StyleLayers {
                        utilities: &[&strict_sheet],
                        ..StyleLayers::EMPTY
                    };
                    let s_standalone = Resolve::resolve_layers(
                        &strict_layers,
                        &non_root_facts,
                        &Inherited::root(&env),
                        None,
                        &env,
                    )
                    .expect("standalone strict kw must resolve sheet default");
                    let s_child = Resolve::resolve_layers(
                        &strict_layers,
                        &non_root_facts,
                        &Inherited::from_parent(&clean_root),
                        Some(&clean_root),
                        &env,
                    )
                    .expect("child strict kw must resolve sheet default");
                    assert_eq!(
                        s_standalone.paint.background_color,
                        ColorRgba::new(1, 2, 3, 255)
                    );
                    assert_eq!(s_child.paint.background_color, ColorRgba::new(1, 2, 3, 255));
                }
            }
        }

        // 3c. `env.theme_vars` 中的无效类型值仍须无条件遮蔽 `sheet_theme_defaults`（即使父级是初始空样式），
        //     退回 `@property` 的 `initial-value` 而非复活 `sheet_theme_defaults`；
        //     链式 `sheet_theme_defaults`（`--b: var(--a)`）在非根局部覆写 `--a` 时保持隔离虚拟根值。
        {
            let mut bad_tv = ThemeVars::new();
            bad_tv
                .insert("--color-brand", "not-a-color")
                .expect("bad brand");
            let mut bad_env = Environment::new();
            bad_env.theme_vars = Arc::new(bad_tv);
            let typed_sheet = CompiledSheet::parse_css(
                "@property --color-brand { syntax: \"<color>\"; inherits: true; initial-value: rgb(0, 0, 0); } \
                 .box { background-color: var(--color-brand); }",
                CapabilityMatrix::CURRENT,
            )
            .expect("typed brand")
            .with_theme_defaults(&[("--color-brand", "rgb(1, 2, 3)")])
            .expect("brand default");
            let typed_layers = StyleLayers {
                utilities: &[&typed_sheet],
                ..StyleLayers::EMPTY
            };
            let initial_parent = super::ComputedStyle::initial();
            for (label, facts_ref, inherited_in, parent) in [
                ("root", &root_facts, Inherited::root(&bad_env), None),
                (
                    "standalone",
                    &non_root_facts,
                    Inherited::root(&bad_env),
                    None,
                ),
                (
                    "child_initial_parent",
                    &non_root_facts,
                    Inherited::from_parent(&initial_parent),
                    Some(&initial_parent),
                ),
            ] {
                let st = Resolve::resolve_layers(
                    &typed_layers,
                    facts_ref,
                    &inherited_in,
                    parent,
                    &bad_env,
                )
                .expect("bad env theme var must fall back to initial-value");
                assert_eq!(
                    st.paint.background_color,
                    ColorRgba::new(0, 0, 0, 255),
                    "{label}: env.theme_vars must shadow sheet_theme_defaults"
                );
            }

            let chain_sheet = CompiledSheet::parse_css(
                ".box { --a: rgb(9, 9, 9); background-color: var(--b); }",
                CapabilityMatrix::CURRENT,
            )
            .expect("chain sheet")
            .with_theme_defaults(&[("--a", "rgb(1, 2, 3)"), ("--b", "var(--a)")])
            .expect("chain defaults");
            let chain_layers = StyleLayers {
                utilities: &[&chain_sheet],
                ..StyleLayers::EMPTY
            };
            let chain_env = Environment::new();
            let chain_standalone = Resolve::resolve_layers(
                &chain_layers,
                &non_root_facts,
                &Inherited::root(&chain_env),
                None,
                &chain_env,
            )
            .expect("chained sheet default standalone");
            assert_eq!(
                chain_standalone.paint.background_color,
                ColorRgba::new(1, 2, 3, 255),
                "chained sheet_theme_defaults must stay isolated from non-root local --a override"
            );
        }

        // `env.theme_vars` 中的 `--shadow-sm` 损坏别名必须始终遮蔽 `sheet_theme_defaults`。
        let shadow_sheet = CompiledSheet::parse_css(
            ".box { box-shadow: var(--shadow-sm); }",
            CapabilityMatrix::CURRENT,
        )
        .expect("shadow sheet")
        .with_theme_defaults(&[("--shadow-sm", "0px 1px 3px 0px rgb(5, 6, 7)")])
        .expect("shadow sheet default");
        let shadow_layers = StyleLayers {
            utilities: &[&shadow_sheet],
            ..StyleLayers::EMPTY
        };
        for (label, facts_ref, inherited_in, parent) in [
            ("root", &root_facts, Inherited::root(&env), None),
            ("standalone", &non_root_facts, Inherited::root(&env), None),
            (
                "child",
                &non_root_facts,
                Inherited::from_parent(&clean_root),
                Some(&clean_root),
            ),
        ] {
            let err =
                Resolve::resolve_layers(&shadow_layers, facts_ref, &inherited_in, parent, &env)
                    .expect_err("theme_vars alias must shadow sheet_theme_defaults");
            assert!(
                matches!(err, ResolveError::MissingThemeToken { ref name } if name == "--color-shadow"),
                "{label}: expected --color-shadow, got {err:?}"
            );
        }

        // 4. 非严格模式（`strict_theme_tokens: false`）下未标 `missing_required` 的断裂主题别名在根、
        //    非根与跨严格→非严格 `fast_inherited_only` 子节点均不得装箱 `CssomExtras`。
        let mut non_strict_tv = ThemeVars::new();
        non_strict_tv
            .insert("--dangling", "var(--not-required)")
            .expect("dangling");
        let mut non_strict_env = Environment::new();
        non_strict_env.theme_vars = Arc::new(non_strict_tv);
        let non_strict_root = Resolve::resolve_layers(
            &StyleLayers::EMPTY,
            &Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT)),
            &Inherited::root(&non_strict_env),
            None,
            &non_strict_env,
        )
        .expect("non-strict root");
        let non_strict_standalone = Resolve::resolve_layers(
            &StyleLayers::EMPTY,
            &non_root_facts,
            &Inherited::root(&non_strict_env),
            None,
            &non_strict_env,
        )
        .expect("non-strict standalone");
        let non_strict_child = Resolve::resolve_layers(
            &StyleLayers::EMPTY,
            &non_root_facts,
            &Inherited::from_parent(&non_strict_root),
            Some(&non_strict_root),
            &non_strict_env,
        )
        .expect("non-strict child");
        assert!(
            non_strict_root.cssom().is_none()
                && non_strict_standalone.cssom().is_none()
                && non_strict_child.cssom().is_none(),
            "non-strict missing theme alias must not allocate CssomExtras on root/standalone/child"
        );
        // 严格父节点传给非严格子节点（`fast_inherited_only`）时，非严格环境不保留父级严格根因。
        let strict_parent_to_non_strict_child = Resolve::resolve_layers(
            &StyleLayers::EMPTY,
            &non_root_facts,
            &Inherited::from_parent(&clean_root),
            Some(&clean_root),
            &Environment::new(),
        )
        .expect("strict parent to non-strict child");
        assert!(
            strict_parent_to_non_strict_child.cssom().is_none(),
            "fast_inherited_only must filter inherited missing_theme_causes against child env"
        );
    }
}
