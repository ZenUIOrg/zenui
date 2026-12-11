use std::sync::Arc;

use super::*;

fn resolve_single_css(
    css: &str,
    inline: &str,
    facts: &Facts,
    env: &Environment,
) -> Result<ResolveTrace, ResolveError> {
    let sheet = CompiledSheet::parse_css(css, env.capability).expect("valid css");
    let inline_decls = if inline.is_empty() {
        Vec::new()
    } else {
        InlineDecl::parse_css(inline, env.capability).expect("valid inline")
    };
    let sheets = [&sheet];
    let layers = StyleLayers {
        base: &[],
        components: &sheets,
        utilities: &[],
        inline: &inline_decls,
    };
    let inherited = Inherited::root(env);
    Resolve::resolve_layers_with_trace(&layers, facts, &inherited, None, env)
}

#[test]
fn class_token_sheets_intern_by_canonical_content_order_independently() {
    let first = Sheet::interned_class_tokens(&["flex", "gap-3"]);
    let second = Sheet::interned_class_tokens(&["flex", "gap-3"]);
    let other = Sheet::interned_class_tokens(&["flex"]);
    assert!(std::ptr::eq(first, second));
    assert!(!std::ptr::eq(first, other));
    assert_eq!(first.tokens(), Some(&["flex", "gap-3"][..]));
    assert_eq!(SheetRef::new(first), SheetRef::new(second));
    assert_ne!(SheetRef::new(first), SheetRef::new(other));
    let reordered = Sheet::interned_class_tokens(&["gap-3", "flex"]);
    assert!(std::ptr::eq(first, reordered));
    let duplicated = Sheet::try_interned_class_tokens(&["gap-3", "flex", "flex"]).unwrap();
    assert!(std::ptr::eq(first, duplicated));
}

#[test]
fn s00_contracts_borrowed_styleset_canonical_tokens_and_inline_important() {
    // 1. 顺序无关的 class token 规范化与去重
    let a = Sheet::try_interned_class_tokens(&["flex", "p-4", "gap-2"]).unwrap();
    let b = Sheet::try_interned_class_tokens(&["gap-2", "flex", "p-4", "flex"]).unwrap();
    assert!(std::ptr::eq(a, b));
    assert_eq!(a.tokens(), Some(&["flex", "gap-2", "p-4"][..]));

    // 2. InlineDecl 支持 !important 与统一 Decl，且访问器绝不 panic
    let decls = InlineDecl::parse_css(
        "padding-top: 8px !important; padding-top: 20px;",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    assert_eq!(decls.len(), 2);
    assert!(decls[0].important());
    assert!(!decls[1].important());
    assert!(decls[0].property().is_none());
    assert!(decls[0].value().is_none());
    assert!(decls[0].as_decl().is_some());

    // 3. StyleSet 借用访问（with_parts）且纯 inline 元素不再是 EMPTY
    let set = Compose::run(ComposeInput::new().with_inline_decls(decls)).unwrap();
    assert!(!set.is_empty());
    let inline_len = set.with_parts(|parts| parts.inline().len());
    assert_eq!(inline_len, 2);

    // 4. 经由 StyleSet + Resolve::run 端到端求值，inline !important 胜过后写普通 inline
    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view"));
    let inherited = Inherited::root(&env);
    let input = ResolveInput::new(set, &facts, &inherited, &env, ThemeGeneration::INITIAL);
    let style = Resolve::run(input).unwrap();
    assert_eq!(
        style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(8))
    );
}

#[test]
fn origins_important_reversal_and_parent_child_scope_tiebreak() {
    let env = Environment::full_cascade();
    let base =
        CompiledSheet::parse_css(".b { padding-top: 8px !important; }", env.capability).unwrap();
    let child_scope = CompiledSheet::parse_css(
        ".card { padding-top: 12px; background-color: rgb(200, 0, 0); }",
        env.capability,
    )
    .unwrap();
    let parent_scope =
        CompiledSheet::parse_css(".card { padding-top: 20px; }", env.capability).unwrap();
    let util =
        CompiledSheet::parse_css(".u { padding-top: 16px !important; }", env.capability).unwrap();

    let facts = Facts::standalone(NodeFacts::new("div").with_classes(["b", "card", "u"]));
    let inherited = Inherited::root(&env);

    // normal：父作用域胜子作用域
    let comp_sheets = [&child_scope, &parent_scope];
    let layers_normal = StyleLayers {
        base: &[],
        components: &comp_sheets,
        utilities: &[],
        inline: &[],
    };
    let s_normal = Resolve::resolve_layers(&layers_normal, &facts, &inherited, None, &env).unwrap();
    assert_eq!(
        s_normal.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(20))
    );
    assert_eq!(
        s_normal.paint.background_color,
        ColorRgba::new(200, 0, 0, 255)
    );

    // !important 反转：base !important (8px) 胜 utilities !important (16px)
    let base_sheets = [&base];
    let util_sheets = [&util];
    let layers_imp = StyleLayers {
        base: &base_sheets,
        components: &comp_sheets,
        utilities: &util_sheets,
        inline: &[],
    };
    let s_imp = Resolve::resolve_layers(&layers_imp, &facts, &inherited, None, &env).unwrap();
    assert_eq!(
        s_imp.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(8))
    );

    // inline !important 胜一切
    let inline = InlineDecl::parse_css("padding-top: 10px !important;", env.capability).unwrap();
    let layers_inline_imp = StyleLayers {
        inline: &inline,
        ..layers_imp
    };
    let s_inline =
        Resolve::resolve_layers(&layers_inline_imp, &facts, &inherited, None, &env).unwrap();
    assert_eq!(
        s_inline.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(10))
    );
}

#[test]
fn revert_important_rolls_back_all_author_origins_and_revert_layer_chains() {
    let env = Environment::full_cascade();
    let base = CompiledSheet::parse_css(".box { color: rgb(1, 2, 3); }", env.capability).unwrap();
    let comp =
        CompiledSheet::parse_css(".box { color: rgb(10, 20, 30); }", env.capability).unwrap();
    let util = CompiledSheet::parse_css(
        ".box { color: rgb(255, 0, 0); color: revert !important; }",
        env.capability,
    )
    .unwrap();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let inherited = Inherited::root(&env);
    let base_s = [&base];
    let comp_s = [&comp];
    let util_s = [&util];
    let layers = StyleLayers {
        base: &base_s,
        components: &comp_s,
        utilities: &util_s,
        inline: &[],
    };
    // Author 的 `revert !important` 必须撤销全部 Author 原点（包括普通 Utilities 与 Components），落回 Base。
    let style = Resolve::resolve_layers(&layers, &facts, &inherited, None, &env).unwrap();
    assert_eq!(style.text.color, ColorRgba::new(1, 2, 3, 255));

    // `revert-layer` 只回退当前层（Utilities 回到 Components）
    let util_rl =
        CompiledSheet::parse_css(".box { color: revert-layer; }", env.capability).unwrap();
    let util_rl_s = [&util_rl];
    let layers_rl = StyleLayers {
        utilities: &util_rl_s,
        ..layers
    };
    let style_rl = Resolve::resolve_layers(&layers_rl, &facts, &inherited, None, &env).unwrap();
    assert_eq!(style_rl.text.color, ColorRgba::new(10, 20, 30, 255));
}

#[test]
fn hierarchical_layer_order_places_sublayers_before_parent_layer() {
    let env = Environment::full_cascade();
    let css = r#"
        @layer a, b;
        @layer b.sub { .box { padding-top: 30px; } }
        @layer a.sub { .box { padding-top: 10px; } }
        @layer a { .box { padding-top: 20px; } }
    "#;
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    // CSS Cascade 5: a.sub < a < b.sub < b，因此 b.sub (30px) 胜 a (20px) 与 a.sub (10px)。
    let tr = resolve_single_css(css, "", &facts, &env).unwrap();
    assert_eq!(
        tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(30))
    );
}

#[test]
fn direction_via_var_drives_logical_shorthand_mapping() {
    let env = Environment::full_cascade();
    let css = ".box { --dir: rtl; direction: var(--dir); padding-inline: 20px 4px; }";
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let tr = resolve_single_css(css, "", &facts, &env).unwrap();
    assert_eq!(tr.style.props.direction, CascadeDirection::Rtl);
    assert_eq!(
        tr.style.layout.padding.right,
        LengthPercentage::Px(FixedPx::from_px_i32(20))
    );
    assert_eq!(
        tr.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(4))
    );
}

#[test]
fn custom_property_cycles_valid_empty_vs_guaranteed_invalid_and_iacvt() {
    let env = Environment::full_cascade();
    let css = r#"
        .box {
            --a: var(--b);
            --b: var(--a);
            --empty: ;
            padding-top: var(--a, 12px);
            padding-right: 99px;
            padding-right: var(--missing);
            padding-bottom: var(--empty, 40px);
        }
    "#;
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let tr = resolve_single_css(css, "", &facts, &env).unwrap();
    // 循环变量变成 guaranteed-invalid，触发回退 12px
    assert_eq!(
        tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(12))
    );
    // 未定义变量触发 IACVT：回退初始值 0px，绝不落回 99px
    assert_eq!(
        tr.style.layout.padding.right,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert!(tr.properties["padding-right"].invalid_at_computed_value_time);
    // `--empty: ;` 是合法空值，不会触发回退 40px；代换空串给 padding-bottom 导致语法非法触发 IACVT -> 0px
    assert_eq!(
        tr.style.layout.padding.bottom,
        LengthPercentage::Px(FixedPx::ZERO)
    );
}

#[test]
fn font_size_text_scale_does_not_double_scale_rem_or_em() {
    let mut env = Environment::full_cascade();
    env.text_scale = FixedFactor::from_f64(1.5);
    let root_inherited = Inherited::root(&env);
    assert_eq!(root_inherited.font_size, FixedPx::from_px_i32(24));

    let sheet = CompiledSheet::parse_css(
        ".rem { font-size: 1rem; } .em { font-size: 1em; } .px { font-size: 16px; }",
        env.capability,
    )
    .unwrap();
    let s = [&sheet];
    let layers = StyleLayers {
        components: &s,
        ..StyleLayers::EMPTY
    };

    for cls in ["rem", "em", "px"] {
        let facts = Facts::standalone(NodeFacts::new("div").with_class(cls));
        let style = Resolve::resolve_layers(&layers, &facts, &root_inherited, None, &env).unwrap();
        assert_eq!(
            style.text.font_size,
            FixedPx::from_px_i32(24),
            "class `{cls}` must scale exactly once to 24px"
        );
    }
}

#[test]
fn container_query_uses_kleene_three_valued_logic_for_not() {
    let env = Environment::full_cascade();
    let css = "@container not (width >= 400px) { .box { padding-top: 20px; } }";
    let sheet = CompiledSheet::parse_css(css, env.capability).unwrap();
    let s = [&sheet];
    let layers = StyleLayers {
        components: &s,
        ..StyleLayers::EMPTY
    };
    let inherited = Inherited::root(&env);

    // 无查询容器祖先：`not (width >= 400px)` 必须为 Unknown -> false，不可误命中！
    let mut tree_no_container = ElementTree::new();
    let parent = tree_no_container.add_node(None, NodeFacts::new("div"));
    let child = tree_no_container.add_node(Some(parent), NodeFacts::new("div").with_class("box"));
    let facts_no = Facts::in_tree(Arc::new(tree_no_container), child);
    let st_no = Resolve::resolve_layers(&layers, &facts_no, &inherited, None, &env).unwrap();
    assert_eq!(
        st_no.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    // 有 inline-size=300px 容器祖先：`width >= 400px` 为 False，`not False` 为 True -> 命中 20px！
    let mut tree_small = ElementTree::new();
    let p_small = tree_small.add_node(
        None,
        NodeFacts::new("div").with_container(
            ContainerTypeFact::InlineSize,
            vec![],
            Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
        ),
    );
    let c_small = tree_small.add_node(Some(p_small), NodeFacts::new("div").with_class("box"));
    let facts_small = Facts::in_tree(Arc::new(tree_small), c_small);
    let st_small = Resolve::resolve_layers(&layers, &facts_small, &inherited, None, &env).unwrap();
    assert_eq!(
        st_small.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(20))
    );
}

#[test]
fn color_mix_oklab_currentcolor_and_forced_colors_overrides() {
    let mut env = Environment::full_cascade();
    let css = r#"
        .chip {
            --brand: oklch(0.62 0.18 250);
            color: var(--brand);
            border-style: solid;
            border-width: 2px;
            border-color: currentColor;
            background-color: color-mix(in oklab, var(--brand) 50%, transparent);
        }
    "#;
    let facts = Facts::standalone(NodeFacts::new("div").with_class("chip"));
    let tr = resolve_single_css(css, "", &facts, &env).unwrap();
    assert_eq!(tr.properties["color"].value, "oklch(0.62 0.18 250)");
    assert_eq!(
        tr.properties["border-top-color"].value,
        "oklch(0.62 0.18 250)"
    );
    assert!(
        tr.properties["background-color"]
            .value
            .starts_with("oklab(0.62 -0.06156"),
        "got {}",
        tr.properties["background-color"].value
    );
    assert_eq!(tr.style.paint.background_color.alpha(), 128);

    // forced-colors: active 强制覆盖非系统色，但保留 alpha
    env.forced_colors = ForcedColorsPref::Active;
    let tr_fc = resolve_single_css(css, "", &facts, &env).unwrap();
    assert_eq!(tr_fc.style.text.color, ColorRgba::BLACK);
    assert_eq!(tr_fc.style.paint.border_color.top, ColorRgba::BLACK);
    assert_eq!(
        tr_fc.style.paint.background_color,
        ColorRgba::new(255, 255, 255, 128)
    );

    // forced-color-adjust: none 保留作者色
    let tr_none = resolve_single_css(css, "forced-color-adjust: none;", &facts, &env).unwrap();
    assert_eq!(tr_none.style.text.color, tr.style.text.color);
}

#[test]
fn strict_theme_tokens_and_registered_fonts_report_resolve_errors() {
    let mut env = Environment::new();
    env.strict_theme_tokens = true;
    env.registered_fonts = Some(Arc::from([String::from("Inter")]));
    let facts = Facts::standalone(NodeFacts::new("view").with_class("box"));

    let missing_err = resolve_single_css(
        ".box { padding-top: var(--unknown-space); }",
        "",
        &facts,
        &env,
    )
    .unwrap_err();
    assert!(matches!(
        missing_err,
        ResolveError::MissingThemeToken { ref name } if name == "--unknown-space"
    ));

    let env_full = Environment {
        registered_fonts: Some(Arc::from([String::from("Inter")])),
        ..Environment::full_cascade()
    };
    let font_err = resolve_single_css(
        ".box { font-family: \"MissingFont\"; }",
        "",
        &facts,
        &env_full,
    )
    .unwrap_err();
    assert!(matches!(
        font_err,
        ResolveError::UnknownFontFamily { ref family } if family == "MissingFont"
    ));
}
