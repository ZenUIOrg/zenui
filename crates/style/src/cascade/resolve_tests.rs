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
    // 四档 `Origin`（Base/Components/Utilities/Inline）均属 Author 原点：
    // `revert !important` 撤销全部 Author 层（含 Base），根元素回退至初始黑色，子元素回退至父级继承值。
    let style = Resolve::resolve_layers(&layers, &facts, &inherited, None, &env).unwrap();
    assert_eq!(style.text.color, ColorRgba::BLACK);

    let mut parent_inherited = Inherited::root(&env);
    parent_inherited.color = ColorRgba::new(5, 6, 7, 255);
    let style_child =
        Resolve::resolve_layers(&layers, &facts, &parent_inherited, None, &env).unwrap();
    assert_eq!(style_child.text.color, ColorRgba::new(5, 6, 7, 255));

    // `revert-layer` 只回退当前层：Utilities 回到 Components，双层 `revert-layer` 落回 Base。
    let util_rl =
        CompiledSheet::parse_css(".box { color: revert-layer; }", env.capability).unwrap();
    let util_rl_s = [&util_rl];
    let layers_rl = StyleLayers {
        utilities: &util_rl_s,
        ..layers
    };
    let style_rl = Resolve::resolve_layers(&layers_rl, &facts, &inherited, None, &env).unwrap();
    assert_eq!(style_rl.text.color, ColorRgba::new(10, 20, 30, 255));

    let comp_rl =
        CompiledSheet::parse_css(".box { color: revert-layer; }", env.capability).unwrap();
    let comp_rl_s = [&comp_rl];
    let layers_rl2 = StyleLayers {
        components: &comp_rl_s,
        utilities: &util_rl_s,
        ..layers
    };
    let style_rl2 = Resolve::resolve_layers(&layers_rl2, &facts, &inherited, None, &env).unwrap();
    assert_eq!(style_rl2.text.color, ColorRgba::new(1, 2, 3, 255));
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
    let parent = tree_no_container
        .add_node(None, NodeFacts::new("div"))
        .unwrap();
    let child = tree_no_container
        .add_node(Some(parent), NodeFacts::new("div").with_class("box"))
        .unwrap();
    let facts_no = Facts::in_tree(Arc::new(tree_no_container), child);
    let st_no = Resolve::resolve_layers(&layers, &facts_no, &inherited, None, &env).unwrap();
    assert_eq!(
        st_no.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    // 有 inline-size=300px 容器祖先：`width >= 400px` 为 False，`not False` 为 True -> 命中 20px！
    let mut tree_small = ElementTree::new();
    let p_small = tree_small
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::InlineSize,
                vec![],
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(200))),
            ),
        )
        .unwrap();
    let c_small = tree_small
        .add_node(Some(p_small), NodeFacts::new("div").with_class("box"))
        .unwrap();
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

#[test]
fn deferred_math_clears_percent_hint_and_supports_non_length_and_compound_dims() {
    let env = Environment::full_cascade();
    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let basis = 200.0_f32;

    let eval_width = |expr: &str| -> (f32, String) {
        let css = format!(".box {{ width: {expr}; }}");
        let tr = resolve_single_css(&css, "", &box_facts, &env).unwrap();
        assert!(
            !tr.properties["width"].invalid_at_computed_value_time,
            "`width: {expr}` must not trigger IACVT"
        );
        let px = match tr.style.layout.width {
            SizeValue::Length(lp) => lp.resolve_px(basis),
            other => panic!("expected LengthPercentage for `{expr}`, got `{other:?}`"),
        };
        let css_str = tr.computed_value("width");
        assert!(
            CompiledSheet::parse_css(
                &format!(".reparse {{ width: {css_str}; }}"),
                CapabilityMatrix::FULL_CASCADE,
            )
            .is_ok(),
            "serialized `{expr}` (`{css_str}`) must re-parse as valid CSS"
        );
        (px, css_str)
    };

    // 1. 数学函数产出无量纲 `<number>` 时清空 `percent_hint`，可后续与 `<time>`/`<angle>` 组合。
    for (expr, expected) in [
        ("calc((min((10px + 20%) / 1px, 40) * 1s) / 1s * 1px)", 40.0),
        ("calc((max((10px + 20%) / 1px, 60) * 1s) / 1s * 1px)", 60.0),
        (
            "calc((clamp(10, (10px + 20%) / 1px, 40) * 1s) / 1s * 1px)",
            40.0,
        ),
        ("calc((abs((10px - 20%) / 1px) * 1s) / 1s * 1px)", 30.0),
        ("calc((abs(20% / 1px) * 1s) / 1s * 1px)", 40.0),
        ("calc((hypot((10px + 20%) / 1px, 0) * 1s) / 1s * 1px)", 50.0),
        ("calc((mod((10px + 20%) / 1px, 7) * 1s) / 1s * 1px)", 1.0),
        ("calc((rem((10px + 20%) / 1px, 7) * 1s) / 1s * 1px)", 1.0),
        ("calc((round((10px + 20%) / 1px, 7) * 1s) / 1s * 1px)", 49.0),
        ("calc((round((10px + 20%) / 1px) * 1s) / 1s * 1px)", 50.0),
        (
            "calc(sin(min((10px + 20%) / 1px, 30) * 1deg) * 100px)",
            50.0,
        ),
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(&format!("(width: {expr})"))
                .unwrap(),
            "`(width: {expr})` must be supported"
        );
        let (got, _) = eval_width(expr);
        assert!(
            (got - expected).abs() < 0.05,
            "`{expr}`: expected {expected}px, got {got}px"
        );
    }

    // 2. 反向守卫：纯算术保留 `percent_hint`，不允许后续乘 `<time>` 或进入 `sin(<hinted-angle>)`。
    for bad in [
        "(width: calc((((10px + 20%) / 1px) * 1s) / 1s * 1px))",
        "(width: calc((((10px + 20%) / 1px + 5) * 1s) / 1s * 1px))",
        "(width: calc(sin(((10px + 20%) / 1px) * 1deg) * 100px))",
        "(width: calc(sin(min(((10px + 20%) / 1px) * 1deg, 30deg)) * 100px))",
        "(width: calc(atan2(10px + 20%, 50px) / 1deg * 1px))",
        "(width: calc(atan2(10px, 50%) / 1deg * 1px))",
        "(width: calc(atan2(((10px + 20%) / 1px) * 1deg, 50deg) / 1deg * 1px))",
        "(width: calc(min(10px * 2px, 30px * 1px) / 1px))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "`{bad}` must be rejected"
        );
    }

    // 3. 延迟 `<angle>` / `<time>` / `<frequency>` / `<resolution>` 与延迟复合 `atan2`（含可重解析序列化）。
    for (expr, expected) in [
        ("calc(min(asin(20% / 80px), 45deg) / 1deg * 1px)", 30.0),
        (
            "calc(clamp(0deg, atan2(10px + 20%, 5px + 10%), 45deg) / 1deg * 1px)",
            45.0,
        ),
        (
            "calc(round(atan2(10px + 20%, 5px + 10%), 15deg) / 1deg * 1px)",
            60.0,
        ),
        (
            "calc(mod(atan2(10px + 20%, 5px + 10%), 45deg) / 1deg * 1px)",
            18.435,
        ),
        ("calc(hypot(asin(20% / 80px), 40deg) / 1deg * 1px)", 50.0),
        ("calc(atan2(asin(20% / 80px), 30deg) / 1deg * 1px)", 45.0),
        (
            "calc(min(((10px + 20%) / 1px) * 1deg, 30deg) / 1deg * 1px)",
            30.0,
        ),
        (
            "calc(min((10px + 20%) * 1deg / 1px, 30deg) / 1deg * 1px)",
            30.0,
        ),
        ("calc(min(10s * sign(20% - 10px), 5s) / 1s * 10px)", 50.0),
        ("calc(hypot(3s * sign(20% - 10px), 4s) / 1s * 10px)", 50.0),
        ("calc(min(30hz * sign(20% - 10px), 50hz) / 1hz * 1px)", 30.0),
        (
            "calc(hypot(30dppx * sign(20% - 10px), 40dppx) / 1dppx * 1px)",
            50.0,
        ),
        (
            "calc(atan2((10px + 20%) * 2px, 100px * 1px) / 1deg * 1px)",
            45.0,
        ),
        (
            "calc(atan2(min(10px, 20%) * 2px, 20px * 1px) / 1deg * 1px)",
            45.0,
        ),
        ("calc(atan2(1 / (10px + 20%), 1 / 50px) / 1deg * 1px)", 45.0),
        ("calc(atan2(20% * 2px, 80px * 1px) / 1deg * 1px)", 45.0),
        (
            "calc(atan2((10px + 20%) * 1deg, 50px * 1deg) / 1deg * 1px)",
            45.0,
        ),
        ("calc(atan2(10% * 1deg, 50px * 1deg) / 1deg * 1px)", 21.801),
        (
            "calc(atan2(((10px + 20%) / 1px) * 1deg, ((30px + 10%) / 1px) * 1deg) / 1deg * 1px)",
            45.0,
        ),
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(&format!("(width: {expr})"))
                .unwrap(),
            "`(width: {expr})` must be supported"
        );
        let (got, _) = eval_width(expr);
        assert!(
            (got - expected).abs() < 0.1,
            "`{expr}`: expected {expected}px, got {got}px"
        );
    }

    // 4. `font-size` 与 `line-height` 使用延迟 `<angle>` 组合同样通过验证与求值。
    let tr_typo = resolve_single_css(
        r#"
        .box {
            font-size: calc(sin(min(atan2(10px + 20%, 5px + 10%), 45deg)) * 100px);
            line-height: calc(sin(min(atan2(10px + 20%, 5px + 10%), 45deg)) * 2);
        }
        "#,
        "",
        &box_facts,
        &env,
    )
    .unwrap();
    assert!(!tr_typo.properties["font-size"].invalid_at_computed_value_time);
    assert!(!tr_typo.properties["line-height"].invalid_at_computed_value_time);
    assert!((tr_typo.style.text.font_size.to_f64_px() - 70.7107).abs() < 0.1);
}

#[test]
fn theme_vars_parse_css_unwinds_revert_layer_important_and_indirect_var() {
    let resolve_root_var = |theme_css: &str, prop: &str| -> String {
        let theme = ThemeVars::parse_theme_css(theme_css).expect("valid theme css");
        let env = Environment {
            theme_vars: Arc::new(theme),
            ..Environment::full_cascade()
        };
        let mut tree = ElementTree::new();
        let root = tree.add_node(None, NodeFacts::new("html")).unwrap();
        let facts = Facts::in_tree(Arc::new(tree), root);
        let tr = resolve_single_css(
            &format!(":root {{ color: var({prop}, rgb(0, 0, 255)); }}"),
            "",
            &facts,
            &env,
        )
        .unwrap();
        tr.computed_value(prop)
    };

    // 1. 子层 `revert-layer`、同层覆盖后 `revert-layer`、三层链式与无层 `revert-layer`。
    assert_eq!(
        resolve_root_var(
            "@layer theme { @layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x: revert-layer; } } }",
            "--x"
        ),
        "red"
    );
    assert_eq!(
        resolve_root_var(
            "@layer theme { @layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x: blue; --x: revert-layer; } } }",
            "--x"
        ),
        "red"
    );
    assert_eq!(
        resolve_root_var(
            "@layer a, b, c; @layer a { :root { --x: from-a; } } @layer b { :root { --x: revert-layer; } } @layer c { :root { --x: revert-layer; } }",
            "--x"
        ),
        "from-a"
    );
    assert_eq!(
        resolve_root_var(
            "@layer low { :root { --x: red; } } :root { --x: revert-layer; }",
            "--x"
        ),
        "red"
    );

    // 2. 底层 `revert-layer` 与 `revert`/`initial`/`unset`/`inherit` 均清除下层值，不向 `ThemeVars::get()` 泄漏关键字；空值 `--x: ;` 保留合法空串。
    for clearing_css in [
        "@layer theme { @layer low { :root { --x: revert-layer; } } }",
        "@layer low { :root { --x: red; } } :root { --x: revert; }",
        "@layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x: initial; } }",
        "@layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x: unset; } }",
        "@layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x: inherit; } }",
    ] {
        let theme = ThemeVars::parse_theme_css(clearing_css).unwrap();
        let PropertyId::Custom(id) = PropertyId::try_from_css_name("--x").unwrap() else {
            panic!("expected custom prop");
        };
        assert_eq!(
            theme.get(id),
            None,
            "`{clearing_css}` must not leak raw CSS-wide keyword into ThemeVars::get()"
        );
        assert_eq!(resolve_root_var(clearing_css, "--x"), "");
    }
    let ws_theme = ThemeVars::parse_theme_css(
        "@layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x: ; } }",
    )
    .unwrap();
    let PropertyId::Custom(x_id) = PropertyId::try_from_css_name("--x").unwrap() else {
        panic!("expected custom prop");
    };
    // CSS Custom Properties Level 1：`--x: ;` 包含单空白 token（合法非保证无效值），`--x:;` 为空串。
    assert_eq!(ws_theme.get(x_id), Some(" "));
    let empty_theme = ThemeVars::parse_theme_css(
        "@layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x:; } }",
    )
    .unwrap();
    assert_eq!(empty_theme.get(x_id), Some(""));

    // 3. `!important` + `revert-layer` 五组边界矩阵（严格对齐 CSS Cascade 5 与 Chrome 158）。
    assert_eq!(
        resolve_root_var(
            "@layer low, high; @layer low { :root { --x: revert-layer !important; } } @layer high { :root { --x: blue !important; } }",
            "--x"
        ),
        ""
    );
    assert_eq!(
        resolve_root_var(
            "@layer low, high; @layer low { :root { --x: red !important; } } @layer high { :root { --x: revert-layer !important; } }",
            "--x"
        ),
        "red"
    );
    assert_eq!(
        resolve_root_var(
            "@layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x: revert-layer !important; } } :root { --x: green !important; }",
            "--x"
        ),
        "red"
    );
    assert_eq!(
        resolve_root_var(
            "@layer low { :root { --x: red; } } :root { --x: revert-layer !important; }",
            "--x"
        ),
        "red"
    );
    assert_eq!(
        resolve_root_var(
            "@layer low, high; @layer low { :root { --x: red; --x: revert-layer !important; } } @layer high { :root { --x: blue; } }",
            "--x"
        ),
        ""
    );

    // 4. 间接 `var(--missing, revert-layer)` 在 `:root` 与非根虚拟主题继承双路径均回退至下层主题值。
    let indirect_css = "@layer theme { @layer low, high; @layer low { :root { --x: red; } } @layer high { :root { --x: var(--missing, revert-layer); } } }";
    assert_eq!(resolve_root_var(indirect_css, "--x"), "red");

    let indirect_theme = ThemeVars::parse_theme_css(indirect_css).unwrap();
    let env_non_root = Environment {
        theme_vars: Arc::new(indirect_theme),
        ..Environment::full_cascade()
    };
    let standalone = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let tr_non_root = resolve_single_css(
        ".box { color: var(--x, rgb(0, 0, 255)); }",
        "",
        &standalone,
        &env_non_root,
    )
    .unwrap();
    assert_eq!(tr_non_root.computed_value("color"), "rgb(255, 0, 0)");
}

#[test]
fn media_and_container_queries_censor_nan_and_compare_aspect_ratio_edges() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("x"));

    // 1. `@media` 顶层 `NaN` 审查归零，`±infinity` 与负值保持无钳制比较。
    let tr_media = resolve_single_css(
        r#"
        @media not (width > calc(NaN * 1px)) { .x { color: rgb(255, 0, 0); } }
        @media (width > calc(0px / 0)) { .x { background-color: rgb(1, 2, 3); } }
        @media (min-width: calc(NaN * 1px)) { .x { outline-color: rgb(4, 5, 6); } }
        @media (width < calc(infinity * 1px)) { .x { z-index: 10; } }
        @media (width > calc(-infinity * 1px)) { .x { order: 7; } }
        "#,
        "",
        &facts,
        &env,
    )
    .unwrap();
    assert_eq!(tr_media.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(tr_media.computed_value("background-color"), "rgb(1, 2, 3)");
    assert_eq!(tr_media.computed_value("outline-color"), "rgb(4, 5, 6)");
    assert_eq!(tr_media.computed_value("z-index"), "10");
    assert_eq!(tr_media.computed_value("order"), "7");

    // 2. `@container` 尺寸与 `aspect-ratio` 跨 4 种几何（200x100 / 0x0 / 200x0 / 0x100）完整对齐 Chrome 158。
    let eval_container = |w: i32, h: i32, cond: &str| -> bool {
        let mut tree = ElementTree::new();
        let mut p = NodeFacts::new("div");
        p.container_type = ContainerTypeFact::Size;
        p.container_size = Some((FixedPx::from_px_i32(w), FixedPx::from_px_i32(h)));
        let pid = tree.add_node(None, p).unwrap();
        let cid = tree
            .add_node(Some(pid), NodeFacts::new("div").with_class("x"))
            .unwrap();
        let tr = resolve_single_css(
            &format!("@container {cond} {{ .x {{ z-index: 42; }} }}"),
            "",
            &Facts::in_tree(Arc::new(tree), cid),
            &env,
        )
        .unwrap();
        tr.computed_value("z-index") == "42"
    };

    // 0x0 容器的 `NaN -> 0` 与 `-infinity` / `-10px` 精确边界。
    assert!(eval_container(0, 0, "(width = calc(NaN * 1px))"));
    assert!(!eval_container(0, 0, "not (width = calc(NaN * 1px))"));
    assert!(eval_container(0, 0, "(max-width: calc(NaN * 1px))"));
    assert!(eval_container(0, 0, "(width > calc(-infinity * 1px))"));
    assert!(eval_container(0, 0, "(width > calc(-10px))"));
    assert!(!eval_container(200, 100, "not (width > calc(NaN * 1px))"));

    // `aspect-ratio` 4 几何真值矩阵。
    let ar_matrix: &[(&str, [bool; 4])] = &[
        ("(aspect-ratio > calc(NaN) / 1)", [true, false, true, false]),
        (
            "not (aspect-ratio > calc(NaN) / 1)",
            [false, true, false, true],
        ),
        ("(aspect-ratio = calc(NaN) / 1)", [false, true, false, true]),
        (
            "(aspect-ratio > 1 / calc(NaN))",
            [false, false, false, false],
        ),
        ("(aspect-ratio < 1 / calc(NaN))", [true, false, false, true]),
        ("(aspect-ratio > calc(NaN))", [true, false, true, false]),
        (
            "(aspect-ratio < calc(infinity) / 1)",
            [true, false, false, true],
        ),
        (
            "(aspect-ratio > 1 / calc(infinity))",
            [true, false, true, false],
        ),
        (
            "(aspect-ratio > calc(0) / calc(0))",
            [false, false, false, false],
        ),
        (
            "not (aspect-ratio > calc(0) / calc(0))",
            [true, true, true, true],
        ),
        (
            "(aspect-ratio = calc(0) / calc(0))",
            [false, true, true, false],
        ),
        ("(aspect-ratio = 0/0)", [false, true, true, false]),
        ("(aspect-ratio < 0/0)", [true, false, false, true]),
        ("(aspect-ratio <= 0/0)", [true, true, true, true]),
        ("(aspect-ratio > 0/0)", [false, false, false, false]),
        ("(aspect-ratio >= 0/0)", [false, true, true, false]),
        ("(min-aspect-ratio: 0/0)", [false, true, true, false]),
        ("(max-aspect-ratio: 0/0)", [true, true, true, true]),
        ("(aspect-ratio = 1/0)", [false, true, true, false]),
        ("(aspect-ratio < 1/0)", [true, false, false, true]),
        ("(aspect-ratio)", [true, true, true, true]),
        ("(orientation)", [true, true, true, true]),
        (
            "(aspect-ratio = 1 / calc(infinity))",
            [false, false, false, false],
        ),
        (
            "(aspect-ratio = calc(infinity) / 1)",
            [false, false, false, false],
        ),
        (
            "not (aspect-ratio > calc(infinity) / calc(infinity))",
            [true, true, true, true],
        ),
        // 负值 / `-infinity` 为 Kleene `Unknown`，正反皆假。
        (
            "(aspect-ratio > calc(-1) / 1)",
            [false, false, false, false],
        ),
        (
            "not (aspect-ratio > calc(-1) / 1)",
            [false, false, false, false],
        ),
        (
            "(aspect-ratio > calc(-infinity) / 1)",
            [false, false, false, false],
        ),
        (
            "not (aspect-ratio > calc(-infinity) / 1)",
            [false, false, false, false],
        ),
    ];
    let media_box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let eval_media_ar = |w: i32, h: i32, cond: &str| -> bool {
        let env_ar = Environment {
            viewport_width: FixedPx::from_px_i32(w),
            viewport_height: FixedPx::from_px_i32(h),
            ..Environment::full_cascade()
        };
        let tr = resolve_single_css(
            &format!("@media {cond} {{ .box {{ z-index: 5; }} }}"),
            "",
            &media_box_facts,
            &env_ar,
        )
        .unwrap();
        tr.style.layout.z_index == ZIndexVal::Integer(5)
    };
    let geoms = [(200, 100), (0, 0), (200, 0), (0, 100)];
    for &(cond, expected) in ar_matrix {
        for (idx, &(w, h)) in geoms.iter().enumerate() {
            assert_eq!(
                eval_container(w, h, cond),
                expected[idx],
                "container {w}x{h} `{cond}`"
            );
            assert_eq!(
                eval_media_ar(w, h, cond),
                expected[idx],
                "media {w}x{h} `{cond}`"
            );
        }
    }
}

#[test]
fn recursive_attr_fallback_var_interleaving_and_direct_content_lists() {
    let env = Environment::full_cascade();

    // 1. 嵌套 `attr()` 在父级计算值阶段即完成递归展开，后代继承已求值结果而不按自身属性重求值。
    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_class("parent")
                .with_attr("data-other", "from-parent"),
        )
        .unwrap();
    let child = tree
        .add_node(
            Some(parent),
            NodeFacts::new("span")
                .with_class("child")
                .with_attr("data-other", "from-child"),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let sheet = CompiledSheet::parse_css(
        r#"
        .parent { --x: attr(data-missing, attr(data-other)); }
        .child  { content: var(--x); }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), parent),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(p_tr.computed_value("--x"), "\"from-parent\"");
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.style.props.content.as_deref(), Some("\"from-parent\""));

    // 2. 三层嵌套、注入防护（含 `attr()`/`var()` 字面属性值绝不二次展开）、`raw-string` 与转义 `\61 ttr(`。
    let rich_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-present", "ok")
            .with_attr("data-other", "inner")
            .with_attr("data-c", "hit3")
            .with_attr("data-inj-attr", "attr(data-other)")
            .with_attr("data-inj-var", "var(--y)"),
    );
    let tr = resolve_single_css(
        r#"
        .box {
            --y: "from-y";
            --nest-hit: attr(data-a, attr(data-b, attr(data-c, "fb3")));
            --nest-fb: attr(data-a, attr(data-b, attr(data-d, "fb3")));
            --inj-a: attr(data-inj-attr, "fb");
            --inj-v: attr(data-inj-var, "fb");
            --unused-miss: attr(data-present, var(--missing));
            --unused-cyc: attr(data-present, var(--unused-cyc));
            --unused-nest: attr(data-missing, attr(data-other, var(--missing)));
            --var-fb-attr: var(--missing, attr(data-m2, attr(data-other)));
            --raw-str: attr(data-present raw-string);
            --esc: \61 ttr(data-other);
            --a: attr(data-missing);
            --b: attr(data-missing, );
            content: var(--a) "|" var(--b) "|" "hi";
        }
        "#,
        "",
        &rich_facts,
        &env,
    )
    .unwrap();
    assert_eq!(tr.computed_value("--nest-hit"), "\"hit3\"");
    assert_eq!(tr.computed_value("--nest-fb"), "\"fb3\"");
    assert_eq!(tr.computed_value("--inj-a"), "\"attr(data-other)\"");
    assert_eq!(tr.computed_value("--inj-v"), "\"var(--y)\"");
    assert_eq!(tr.computed_value("--unused-miss"), "\"ok\"");
    assert_eq!(tr.computed_value("--unused-cyc"), "\"ok\"");
    assert_eq!(tr.computed_value("--unused-nest"), "\"inner\"");
    assert_eq!(tr.computed_value("--var-fb-attr"), "\"inner\"");
    assert_eq!(tr.computed_value("--raw-str"), "\"ok\"");
    assert_eq!(tr.computed_value("--esc"), "\"inner\"");
    assert_eq!(tr.computed_value("--a"), "\"\"");
    assert_eq!(tr.computed_value("--b"), "");
    assert_eq!(tr.style.props.content.as_deref(), Some("\"||hi\""));

    // 3. 直连 `content` 嵌套 `attr()`、混合列表回退、未使用 `var()` 与空回退 IACVT。
    for (decl, expected) in [
        (
            "content: attr(data-missing, attr(data-other));",
            Some("\"inner\""),
        ),
        (
            "content: attr(data-a, attr(data-b, \"fb3\"));",
            Some("\"fb3\""),
        ),
        (
            "content: attr(data-missing, \"pre-\" attr(data-other));",
            Some("\"pre-inner\""),
        ),
        ("content: attr(data-missing, \"a\" \"b\");", Some("\"ab\"")),
        (
            "content: attr(data-present, var(--missing));",
            Some("\"ok\""),
        ),
        ("content: attr(data-present raw-string);", Some("\"ok\"")),
        ("content: attr(data-present, );", Some("\"ok\"")),
        ("content: \"a\" attr(data-missing, ) \"b\";", Some("\"ab\"")),
        ("content: \"prev\"; content: attr(data-missing, );", None),
    ] {
        let tr_c =
            resolve_single_css(&format!(".box {{ {decl} }}"), "", &rich_facts, &env).unwrap();
        assert_eq!(
            tr_c.style.props.content.as_deref(),
            expected,
            "direct `{decl}` mismatch"
        );
    }

    // 4. 超过 64 层深嵌套 `attr()` 在解析层与运行时展开层均安全拦截，不发生栈溢出。
    let mut deep = "\"leaf\"".to_owned();
    for i in 0..70 {
        deep = format!("attr(data-m{i}, {deep})");
    }
    assert!(
        CompiledSheet::parse_css(
            &format!(".box {{ --d: {deep}; }}"),
            CapabilityMatrix::FULL_CASCADE,
        )
        .is_err(),
        "70-level nested attr() in CSS must hit parser depth bound"
    );
    let mut deep_theme = ThemeVars::new();
    deep_theme.insert("--d", deep).unwrap();
    let deep_env = Environment {
        theme_vars: Arc::new(deep_theme),
        ..Environment::full_cascade()
    };
    let tr_deep = resolve_single_css(
        ".box { content: var(--d, \"fallback\"); }",
        "",
        &rich_facts,
        &deep_env,
    )
    .unwrap();
    assert_eq!(tr_deep.computed_value("--d"), "");
    assert_eq!(tr_deep.style.props.content.as_deref(), Some("\"fallback\""));
}

#[test]
fn deferred_math_percent_hint_round_trip_and_pure_deferred_atan2() {
    let env = Environment::full_cascade();
    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));

    // 1. `0px + 50%` 保留 `+ 0px` 维持 `percent_hint = Length`，跨 `@property` -> `var()` 重解析不触发 IACVT。
    let tr_prop = resolve_single_css(
        r#"
        @property --w {
            syntax: "<length-percentage>";
            inherits: false;
            initial-value: 0px;
        }
        .box {
            --w: calc(sin(atan2(10px + 20%, 0px + 50%)) * 100px);
            width: var(--w);
        }
        "#,
        "",
        &box_facts,
        &env,
    )
    .unwrap();
    assert!(!tr_prop.properties["width"].invalid_at_computed_value_time);
    let SizeValue::Length(lp_w) = tr_prop.style.layout.width else {
        panic!("expected deferred length width");
    };
    assert!((lp_w.resolve_px(200.0) - 44.721).abs() < 0.2);

    // 2. 纯 `%` / 纯 `px` 延迟节点保留 `percent_hint = None`，禁止与带 `percent_hint = Length` 节点混入 `atan2`。
    for (expr, expected_200) in [
        ("calc(atan2(10px + 20%, 0px + 50%) / 1deg * 1px)", 26.565),
        (
            "calc(atan2(10px + 20%, min(0px + 50%, 60%)) / 1deg * 1px)",
            26.565,
        ),
        ("calc(atan2(50%, 50% * sign(10% - 5px)) / 1deg * 1px)", 45.0),
        (
            "calc(atan2(10px, 10px * sign(10% - 5px)) / 1deg * 1px)",
            45.0,
        ),
        ("calc(50% * sign(10% - 5px))", 100.0),
    ] {
        let tr = resolve_single_css(&format!(".box {{ width: {expr}; }}"), "", &box_facts, &env)
            .unwrap();
        assert!(
            !tr.properties["width"].invalid_at_computed_value_time,
            "`{expr}` must stay valid"
        );
        let SizeValue::Length(lp) = tr.style.layout.width else {
            panic!("expected length for `{expr}`");
        };
        assert!(
            (lp.resolve_px(200.0) - expected_200).abs() < 0.2,
            "`{expr}` expected {expected_200}px, got {}px",
            lp.resolve_px(200.0)
        );
    }

    for bad in [
        "(width: calc(atan2(10px + 20%, 50%) / 1deg * 1px))",
        "(width: calc(atan2(10px + 20%, min(50%, 60%)) / 1deg * 1px))",
        "(width: calc(atan2(10px + 20%, 50% * sign(10% - 5px)) / 1deg * 1px))",
        "(width: calc(atan2(10px + 20%, 10px * sign(10% - 5px)) / 1deg * 1px))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "`{bad}` must be rejected"
        );
    }
}

#[test]
fn unified_attr_var_interleaving_typed_missing_malformed_and_wide_unwinding() {
    let env = Environment::full_cascade();
    let rich_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-present", "ok"),
    );

    // 1. 显式类型缺失（`raw-string` 无回退）、未知单位（`string`/`foo`）与畸形 `attr()` 语义对齐 Chrome 158。
    let tr_typed = resolve_single_css(
        r#"
        @property --p-str { syntax: "<string>"; inherits: false; initial-value: "INIT_STR"; }
        .box {
            --rs-miss: attr(data-m raw-string);
            --rs-empty-fb: attr(data-m raw-string, );
            --str-present: attr(data-present string);
            --str-fb: attr(data-present string, "fb-str");
            --foo-fb: attr(data-present foo, "fb-foo");
            --mal-empty: attr();
            --mal-num: attr(123, "fb");
            --mal-mut: attr(123, attr(data-present));
            --mal-untaken: attr(data-present, attr());
            --p-str: attr(data-m raw-string);
            --c-rs: var(--rs-miss, "VAR_FB");
            --c-empty: var(--rs-empty-fb, "VAR_FB");
            --c-str: var(--str-present, "VAR_FB");
            --c-mal: var(--mal-empty, "VAR_FB");
        }
        "#,
        "",
        &rich_facts,
        &env,
    )
    .unwrap();
    assert_eq!(tr_typed.computed_value("--rs-miss"), "");
    assert_eq!(tr_typed.computed_value("--c-rs"), "\"VAR_FB\"");
    assert_eq!(tr_typed.computed_value("--c-empty"), "");
    assert_eq!(tr_typed.computed_value("--str-present"), "");
    assert_eq!(tr_typed.computed_value("--c-str"), "\"VAR_FB\"");
    assert_eq!(tr_typed.computed_value("--str-fb"), "\"fb-str\"");
    assert_eq!(tr_typed.computed_value("--foo-fb"), "\"fb-foo\"");
    assert_eq!(tr_typed.computed_value("--mal-empty"), "");
    assert_eq!(tr_typed.computed_value("--mal-num"), "");
    assert_eq!(tr_typed.computed_value("--mal-mut"), "");
    assert_eq!(tr_typed.computed_value("--mal-untaken"), "");
    assert_eq!(tr_typed.computed_value("--c-mal"), "\"VAR_FB\"");
    assert_eq!(tr_typed.computed_value("--p-str"), "\"INIT_STR\"");

    for (decl, expected) in [
        ("content: \"p\" attr(data-m raw-string);", None),
        (
            "content: \"a\" attr(data-m raw-string, ) \"b\";",
            Some("\"ab\""),
        ),
        ("content: attr(data-present string);", None),
        (
            "content: attr(data-present string, \"fb\");",
            Some("\"fb\""),
        ),
        ("content: attr(data-present foo, \"fb\");", Some("\"fb\"")),
        (
            "content: var(--missing, attr(data-present, var(--also-missing)));",
            Some("\"ok\""),
        ),
    ] {
        let tr = resolve_single_css(&format!(".box {{ {decl} }}"), "", &rich_facts, &env).unwrap();
        assert_eq!(tr.style.props.content.as_deref(), expected, "`{decl}`");
    }

    // 2. `strict_theme_tokens` 下未激活的 `var()` 嵌套在命中 `attr()` 回退内不得报错；
    //    标准属性、简写、`direction` 及 `font-size` 环检测统一处理 `var()`/`attr()` 交织。
    let strict_env = Environment {
        strict_theme_tokens: true,
        ..Environment::full_cascade()
    };
    let tr_strict = resolve_single_css(
        ".box { content: var(--missing, attr(data-present, var(--also-missing))); }",
        "",
        &rich_facts,
        &strict_env,
    )
    .unwrap();
    assert_eq!(tr_strict.style.props.content.as_deref(), Some("\"ok\""));

    let tr_interleave = resolve_single_css(
        r#"
        @property --em { syntax: "<length>"; inherits: false; initial-value: 0px; }
        .box {
            --m: 20px;
            --em: 2em;
            width: var(--missing, attr(data-m, 42px));
            padding: attr(data-m, 10px) var(--m);
            margin: var(--missing, attr(data-m, 8px));
            direction: var(--missing, attr(data-m, rtl));
            margin-inline-start: 15px;
            font-size: attr(data-present, var(--em));
            min-width: var(--em);
        }
        "#,
        "",
        &rich_facts,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_interleave.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(42)))
    );
    assert_eq!(
        tr_interleave.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(10))
    );
    assert_eq!(
        tr_interleave.style.layout.padding.right,
        LengthPercentage::Px(FixedPx::from_px_i32(20))
    );
    assert_eq!(
        tr_interleave.style.layout.margin.right,
        LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(15)))
    );
    assert_eq!(tr_interleave.computed_value("direction"), "rtl");
    assert_eq!(
        tr_interleave.style.layout.min_width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(32)))
    );

    // 3. `attr()` 展开为 CSS 宽关键字（含 `revert-layer`）在自定义属性、`@property`、`ThemeVars` 与直连 `content` 统一生效。
    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(None, NodeFacts::new("div").with_class("parent"))
        .unwrap();
    let child = tree
        .add_node(Some(parent), NodeFacts::new("div").with_class("child"))
        .unwrap();
    let tree = Arc::new(tree);
    let theme = ThemeVars::parse_theme_css(
        r#"
        @layer a, b;
        @layer a { :root { --tr: 14px; } }
        @layer b { :root { --tr: attr(data-m, revert-layer); } }
        "#,
    )
    .unwrap();
    let theme_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let sheet = CompiledSheet::parse_css(
        r#"
        @property --len { syntax: "<length>"; inherits: true; initial-value: 5px; }
        @layer lo, hi;
        @layer lo {
            .parent { --len: 20px; --u: 20px; --v: 10px; content: "from-lo"; }
            .child  { --v: 10px; content: "from-lo"; }
        }
        @layer hi {
            .child {
                --v: attr(data-m, revert-layer);
                --len: attr(data-m, initial);
                --u: attr(data-m, initial);
                --from-parent: attr(data-m, inherit);
                content: attr(data-m, revert-layer);
                width: var(--tr);
            }
        }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let p_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), parent),
        &Inherited::root(&theme_env),
        None,
        &theme_env,
    )
    .unwrap();
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &theme_env,
    )
    .unwrap();
    assert_eq!(c_tr.computed_value("--v"), "10px");
    assert_eq!(c_tr.computed_value("--len"), "5px");
    assert_eq!(c_tr.computed_value("--u"), "");
    assert_eq!(c_tr.style.props.content.as_deref(), Some("\"from-lo\""));
    assert_eq!(
        c_tr.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(14)))
    );
}

#[test]
fn custom_ident_color_collisions_and_motion_shorthand_negative_times() {
    let env = Environment::full_cascade();

    // 1. 与系统色/命名色冲突的 `<custom-ident>`（`field`/`canvas`/`mark`/`red`/`currentcolor`/`transparent`）。
    let mut tree = ElementTree::new();
    let parent = tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("host").with_container(
                ContainerTypeFact::InlineSize,
                vec!["field".to_owned()],
                Some((FixedPx::from_px_i32(300), FixedPx::from_px_i32(100))),
            ),
        )
        .unwrap();
    let child = tree
        .add_node(
            Some(parent),
            NodeFacts::new("div")
                .with_class("target")
                .with_attr("field", "from-field"),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let sheet = CompiledSheet::parse_css(
        r#"
        .host { container: field / inline-size; }
        @container field (width >= 200px) { .target { z-index: 9; } }
        .target {
            container-name: canvas mark red currentcolor transparent;
            animation: 1s red;
            transition: field 1s;
            grid-column: field;
            grid-row-start: span 1 field;
            grid-template-columns: [field] 1fr [red];
            list-style: field;
            will-change: mark;
            color-scheme: red;
            content: attr(field) " " counter(field);
            font-family: Red Hat Display;
        }
        "#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let host_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), parent),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(host_tr.style.props.container_name.as_deref(), Some("field"));

    let tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child),
        &Inherited::from_parent(&host_tr.style),
        Some(&host_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(tr.style.layout.z_index, ZIndexVal::Integer(9));
    assert_eq!(
        tr.style.props.container_name.as_deref(),
        Some("canvas mark red currentcolor transparent")
    );
    assert_eq!(tr.computed_value("animation-name"), "red");
    assert_eq!(tr.computed_value("transition-property"), "field");
    assert_eq!(tr.computed_value("grid-column-start"), "field");
    assert_eq!(tr.computed_value("grid-column-end"), "field");
    assert_eq!(tr.computed_value("grid-row-start"), "span field");
    assert_eq!(
        tr.computed_value("grid-template-columns"),
        "[field] 1fr [red]"
    );
    assert_eq!(tr.computed_value("list-style-type"), "field");
    assert_eq!(tr.computed_value("will-change"), "mark");
    assert_eq!(tr.computed_value("color-scheme"), "red");
    assert_eq!(
        tr.computed_value("content"),
        "\"from-field\" \" \" counter(field)"
    );
    assert_eq!(tr.computed_value("font-family"), "\"Red Hat Display\"");

    // 2. `transition` / `animation` 简写首参负 `<time>` 与 `auto` 时长对齐 Chrome 158。
    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    for (decl, exp_dur, exp_delay) in [
        ("transition: -1s opacity;", "0s", "-1s"),
        ("transition: -1s 2s opacity;", "2s", "-1s"),
        ("transition: -1s opacity 2s;", "2s", "-1s"),
        ("transition: 2s -1s opacity;", "2s", "-1s"),
        ("transition: -1s calc(-2s) opacity;", "0s", "-1s"),
        ("transition: calc(-1s) -2s opacity;", "0s", "-2s"),
        ("transition: -0s 1s opacity;", "0s", "1s"),
    ] {
        let tr_m = resolve_single_css(&format!(".box {{ {decl} }}"), "", &box_facts, &env).unwrap();
        assert_eq!(
            tr_m.computed_value("transition-duration"),
            exp_dur,
            "`{decl}`"
        );
        assert_eq!(
            tr_m.computed_value("transition-delay"),
            exp_delay,
            "`{decl}`"
        );
    }
    for (decl, exp_dur, exp_delay) in [
        ("animation: -1s fade;", "0s", "-1s"),
        ("animation: -1s 2s fade;", "2s", "-1s"),
        ("animation: -1s auto fade;", "0s", "-1s"),
        ("animation: auto -1s fade;", "0s", "-1s"),
    ] {
        let tr_a = resolve_single_css(&format!(".box {{ {decl} }}"), "", &box_facts, &env).unwrap();
        assert_eq!(tr_a.computed_value("animation-name"), "fade", "`{decl}`");
        assert_eq!(
            tr_a.computed_value("animation-duration"),
            exp_dur,
            "`{decl}`"
        );
        assert_eq!(
            tr_a.computed_value("animation-delay"),
            exp_delay,
            "`{decl}`"
        );
    }
    for bad in [
        "(transition: -1s -2s opacity)",
        "(animation: -1s -2s fade)",
        "(animation: 2s auto fade)",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "`{bad}` must be rejected"
        );
    }
}
