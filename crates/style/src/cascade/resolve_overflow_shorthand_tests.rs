//! `f64` 溢出合法 CSS 数值字面量饱和与全套标准简写（`flex-flow`/`grid-area`/`grid-template`/`grid`/`animation-range`/`mask`）回归测试。

use std::sync::Arc;

use super::{
    CapabilityMatrix, CompiledSheet, ContainerTypeFact, Decl, ElementTree, Environment, Facts,
    FixedPx, Inherited, InlineDecl, NodeFacts, Resolve, StyleLayers, ZIndexVal,
};

fn resolve_full_standalone(css: &str, node: NodeFacts, env: &Environment) -> super::ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(node),
        &Inherited::root(env),
        None,
        env,
    )
    .unwrap()
}

#[test]
fn f64_overflowing_css_numeric_literals_never_abort_and_match_chrome_158() {
    let env = Environment::full_cascade();
    let big_int = "9".repeat(310);
    let neg_big_int = format!("-{big_int}");

    // 1. 样式表、内联样式与 `@supports` 在 `1e400`/`-1e400`/310 位整数上保持一致且永不中止整表。
    for query in [
        "(--big: 1e400)",
        "(width: var(--missing, 1e400px))",
        "(width: 1e400px)",
        "(width: calc(1e400 * 1px))",
        "(width: min(1e400px, 10px))",
        "(color: rgb(1e400 0 0))",
        "(opacity: 1e400)",
        &format!("(z-index: {big_int})"),
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(query),
            Ok(true),
            "@supports `{query}`"
        );
    }
    for rejected in [
        "(width: -1e400px)",
        "(z-index: 1e400)",
        "(font-weight: 1e400)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(rejected),
            Ok(false),
            "@supports rejected `{rejected}`"
        );
    }

    let inline_full = InlineDecl::parse_css(
        "--big: 1e400; color: rgb(0, 128, 0)",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("inline full cascade must preserve 1e400");
    assert_eq!(inline_full.len(), 2);
    let inline_decl =
        Decl::parse_inline("--big: 1e400; color: rgb(0, 128, 0)").expect("Decl::parse_inline");
    assert_eq!(inline_decl.len(), 2);

    let css = format!(
        "#e {{\n\
           --big: 1e400;\n\
           --neg: -1e400;\n\
           --big-px: 1e400px;\n\
           width: var(--missing, 1e400px);\n\
           min-width: 1e400in;\n\
           max-width: 1e400cm;\n\
           height: 1e308em;\n\
           margin-left: -1e400px;\n\
           padding-top: min(1e400px, 10px);\n\
           padding-right: min(1e400in, 10px);\n\
           padding-bottom: max(-1e400px, 10px);\n\
           padding-left: calc(1e400 * 1px);\n\
           margin-top: calc(1e400px - 1e400px);\n\
           margin-bottom: calc(1e400px / 1e400);\n\
           opacity: 1e400;\n\
           z-index: {big_int};\n\
           order: {big_int};\n\
           column-count: {big_int};\n\
           grid-column-start: {big_int};\n\
           font-weight: calc(1e400);\n\
           flex-grow: 1e400;\n\
           animation-iteration-count: 1e400;\n\
           tab-size: 1e400in;\n\
           transition-duration: 1e400ms, 1e400s;\n\
           aspect-ratio: 1e400 / 1;\n\
           rotate: 1e400turn;\n\
           color: rgb(1e400 0 0);\n\
           background-color: rgb(-1e400 0 0);\n\
           border-top-color: hsl(1e400deg 50% 50%);\n\
         }}"
    );
    let tr = resolve_full_standalone(&css, NodeFacts::new("div").with_id("e"), &env);
    assert_eq!(tr.computed_value("--big"), "1e400");
    assert_eq!(tr.computed_value("--neg"), "-1e400");
    assert_eq!(tr.computed_value("width"), "3.35544e+07px");
    assert_eq!(tr.computed_value("min-width"), "3.35544e+07px");
    assert_eq!(tr.computed_value("max-width"), "3.35544e+07px");
    assert_eq!(tr.computed_value("height"), "3.35544e+07px");
    assert_eq!(tr.computed_value("margin-left"), "-3.35544e+07px");
    assert_eq!(tr.computed_value("padding-top"), "10px");
    assert_eq!(tr.computed_value("padding-right"), "10px");
    assert_eq!(tr.computed_value("padding-bottom"), "10px");
    assert_eq!(tr.computed_value("padding-left"), "3.35544e+07px");
    assert_eq!(tr.computed_value("margin-top"), "0px");
    assert_eq!(tr.computed_value("margin-bottom"), "1px");
    assert_eq!(tr.computed_value("opacity"), "1");
    assert_eq!(tr.style.layout.z_index, ZIndexVal::Integer(i32::MAX));
    assert_eq!(tr.style.layout.order, i32::MAX);
    assert_eq!(tr.computed_value("column-count"), "65535");
    assert_eq!(tr.computed_value("grid-column-start"), "1e+07");
    assert_eq!(tr.computed_value("font-weight"), "1000");
    assert_eq!(tr.computed_value("flex-grow"), "3.40282e+38");
    assert_eq!(
        tr.computed_value("animation-iteration-count"),
        "3.40282e+38"
    );
    assert_eq!(tr.computed_value("tab-size"), "3.35544e+07px");
    assert!(!tr.computed_value("transition-duration").contains("NaN"));
    assert_ne!(tr.computed_value("transition-duration"), "0s");
    assert_eq!(tr.computed_value("aspect-ratio"), "3.40282e+38 / 1");
    assert_eq!(tr.computed_value("rotate"), "2.86708e+15deg");
    assert_eq!(tr.computed_value("color"), "rgb(255, 0, 0)");
    assert_eq!(tr.computed_value("background-color"), "rgb(0, 0, 0)");
    assert!(!tr.computed_value("border-top-color").contains("NaN"));

    // 负整数与非法字面量边界（`width: -1e400px`、`z-index: 1e400`、`font-weight: 1e400` 丢弃而不破坏同块声明）。
    let neg_tr = resolve_full_standalone(
        &format!(
            "#e {{\n\
               width: -1e400px;\n\
               font-weight: 1e400;\n\
               z-index: {neg_big_int};\n\
               opacity: calc(1e400 - 1e400);\n\
               aspect-ratio: 1 / 1e400;\n\
               color: rgb(0, 128, 0);\n\
             }}"
        ),
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(neg_tr.computed_value("width"), "auto");
    assert_eq!(neg_tr.computed_value("font-weight"), "400");
    assert_eq!(neg_tr.style.layout.z_index, ZIndexVal::Integer(i32::MIN));
    assert_eq!(neg_tr.computed_value("opacity"), "0");
    assert_eq!(neg_tr.computed_value("aspect-ratio"), "1 / 3.40282e+38");
    assert_eq!(neg_tr.computed_value("color"), "rgb(0, 128, 0)");

    // 2. `@property` 与 `attr()` 对 `1e400`/310 位整数与 Chrome 158 保持一致。
    let prop_tr = resolve_full_standalone(
        &format!(
            "@property --pl {{ syntax: \"<length>\"; inherits: false; initial-value: 1e400px; }}\n\
             @property --pi {{ syntax: \"<integer>\"; inherits: false; initial-value: {big_int}; }}\n\
             @property --pbad {{ syntax: \"<integer>\"; inherits: false; initial-value: 1e400; }}\n\
             @property --pt {{ syntax: \"<time>\"; inherits: false; initial-value: 1e400s; }}\n\
             @property --pa {{ syntax: \"<angle>\"; inherits: false; initial-value: 1e400turn; }}\n\
             #e {{\n\
               width: var(--pl);\n\
               z-index: var(--pi);\n\
               --bad-check: var(--pbad, missing);\n\
               min-width: attr(data-n px, 10px);\n\
               max-width: attr(data-n cm, 10px);\n\
               margin-left: attr(data-neg px, 10px);\n\
               padding-top: min(attr(data-n px, 10px), 20px);\n\
               opacity: attr(data-n number, 0.5);\n\
               order: attr(data-int type(<integer>), 5);\n\
             }}"
        ),
        NodeFacts::new("div")
            .with_id("e")
            .with_attr("data-n", "1e400")
            .with_attr("data-neg", "-1e400")
            .with_attr("data-int", &big_int),
        &env,
    );
    assert_eq!(prop_tr.computed_value("width"), "3.35544e+07px");
    assert_eq!(prop_tr.style.layout.z_index, ZIndexVal::Integer(i32::MAX));
    assert_eq!(prop_tr.computed_value("--bad-check"), "missing");
    assert_eq!(prop_tr.computed_value("--pa"), "2.86708e+15deg");
    assert_ne!(prop_tr.computed_value("--pt"), "");
    assert_eq!(prop_tr.computed_value("min-width"), "3.35544e+07px");
    assert_eq!(prop_tr.computed_value("max-width"), "3.35544e+07px");
    assert_eq!(prop_tr.computed_value("margin-left"), "-3.35544e+07px");
    assert_eq!(prop_tr.computed_value("padding-top"), "20px");
    assert_eq!(prop_tr.computed_value("opacity"), "1");
    assert_eq!(prop_tr.style.layout.order, i32::MAX);

    // 3. `@media`（含 `(aspect-ratio > 1e400 / 1e400)` 交叉乘溢出回退）与 `@container` 均精确求值。
    let mq_env = Environment {
        viewport_width: FixedPx::from_px_i32(800),
        viewport_height: FixedPx::from_px_i32(600),
        ..Environment::full_cascade()
    };
    let mq_sheet = CompiledSheet::parse_css(
        "@media (min-width: 1e400px) { .c { order: 1; } }\n\
         @media (max-width: 1e400px) { .c { padding-top: 1px; } }\n\
         @media (width < 1e400px) { .c { padding-right: 2px; } }\n\
         @media (width > -1e400px) { .c { padding-bottom: 3px; } }\n\
         @media (aspect-ratio > 1e400 / 1) { .c { order: 2; } }\n\
         @media (aspect-ratio < 1e400 / 1) { .c { padding-left: 4px; } }\n\
         @media (aspect-ratio > 1 / 1e400) { .c { margin-top: 5px; } }\n\
         @media (aspect-ratio > 1e400 / 1e400) { .c { margin-bottom: 6px; } }\n\
         @container (width < 1e400px) { .c { margin-left: 7px; } }\n\
         @container (width > 1e400px) { .c { margin-right: 8px; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut tree = ElementTree::new();
    let p = tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((FixedPx::from_px_i32(400), FixedPx::from_px_i32(300))),
            ),
        )
        .unwrap();
    let c = tree
        .add_node(Some(p), NodeFacts::new("div").with_class("c"))
        .unwrap();
    let mq_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&mq_sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::new(tree), c),
        &Inherited::root(&mq_env),
        None,
        &mq_env,
    )
    .unwrap();
    assert_eq!(mq_tr.style.layout.order, 0);
    assert_eq!(mq_tr.computed_value("padding-top"), "1px");
    assert_eq!(mq_tr.computed_value("padding-right"), "2px");
    assert_eq!(mq_tr.computed_value("padding-bottom"), "3px");
    assert_eq!(mq_tr.computed_value("padding-left"), "4px");
    assert_eq!(mq_tr.computed_value("margin-top"), "5px");
    assert_eq!(mq_tr.computed_value("margin-bottom"), "6px");
    assert_eq!(mq_tr.computed_value("margin-left"), "7px");
    assert_eq!(mq_tr.computed_value("margin-right"), "0px");
}

#[test]
fn flex_flow_grid_area_grid_template_grid_animation_range_and_mask_shorthands_match_chrome_158() {
    let env = Environment::full_cascade();

    // 1. `flex-flow`（含 `@supports`、省略复位、非法拒绝、CURRENT 能力矩阵与 var() 展开）
    for q in [
        "(flex-flow: column)",
        "(flex-flow: wrap)",
        "(flex-flow: column wrap)",
        "(flex-flow: wrap column)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(q),
            Ok(true),
            "{q}"
        );
    }
    for bad in [
        "(flex-flow: row row)",
        "(flex-flow: wrap nowrap)",
        "(flex-flow: column wrap extra)",
        "(flex-flow: 10px)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "{bad}"
        );
    }
    assert!(
        CapabilityMatrix::CURRENT
            .check_inline_style_css("flex-flow: column wrap")
            .is_ok()
    );
    let ff_tr = resolve_full_standalone(
        "#e { flex-direction: row-reverse; flex-wrap: wrap-reverse; flex-flow: column; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(ff_tr.computed_value("flex-direction"), "column");
    assert_eq!(ff_tr.computed_value("flex-wrap"), "nowrap");
    let ff_var = resolve_full_standalone(
        "#e { --ff: wrap column-reverse; flex-flow: var(--ff); }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(ff_var.computed_value("flex-direction"), "column-reverse");
    assert_eq!(ff_var.computed_value("flex-wrap"), "wrap");

    // 2. `grid-area`（1/2/3/4 分量省略规则、非法拒绝、CURRENT 支持整数/auto/span）
    for (val, want) in [
        ("foo", ("foo", "foo", "foo", "foo")),
        ("2", ("2", "auto", "auto", "auto")),
        ("2 foo", ("2 foo", "auto", "auto", "auto")),
        ("foo / 2", ("foo", "2", "foo", "auto")),
        ("1 / bar", ("1", "bar", "auto", "bar")),
        ("foo / 2 / 3", ("foo", "2", "3", "auto")),
        ("1 / bar / 3", ("1", "bar", "3", "bar")),
        ("1 / 2 / 3 / 4", ("1", "2", "3", "4")),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ grid-area: {val}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(
            (
                tr.computed_value("grid-row-start"),
                tr.computed_value("grid-column-start"),
                tr.computed_value("grid-row-end"),
                tr.computed_value("grid-column-end"),
            ),
            (
                want.0.to_owned(),
                want.1.to_owned(),
                want.2.to_owned(),
                want.3.to_owned(),
            ),
            "grid-area `{val}`"
        );
    }
    for bad in [
        "(grid-area: 1 / 2 / 3 / 4 / 5)",
        "(grid-area: 0)",
        "(grid-area: 1.0)",
        "(grid-area: span 0)",
        "(grid-area: auto /)",
        "(grid-area: / auto)",
        "(grid-area: 1 / inherit)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "{bad}"
        );
    }
    assert!(
        CapabilityMatrix::CURRENT
            .check_inline_style_css("grid-area: 1 / 2 / span 2 / 4")
            .is_ok()
    );

    // 3. `grid-template-areas` 与 `grid-template`
    let gta_tr = resolve_full_standalone(
        "#e { grid-template-areas: \"a.b\" \"a ... b\"; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(
        gta_tr.computed_value("grid-template-areas"),
        "\"a . b\" \"a . b\""
    );
    for bad in [
        "(grid-template-areas: \"a b\" \"c\")",
        "(grid-template-areas: \"a b\" \"b a\")",
        "(grid-template-areas: \"a a\" \"a .\")",
        "(grid-template-areas: \"\")",
        "(grid-template-areas: \"   \")",
        "(grid-template-areas: \"a!b\")",
        "(grid-template-areas: \"a,b\")",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "{bad}"
        );
    }

    let gt_basic = resolve_full_standalone(
        "#e { grid-template: 100px / 200px; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(gt_basic.computed_value("grid-template-rows"), "100px");
    assert_eq!(gt_basic.computed_value("grid-template-columns"), "200px");
    assert_eq!(gt_basic.computed_value("grid-template-areas"), "none");

    let gt_ascii = resolve_full_standalone(
        "#e { grid-template: [r1] \"a b\" 100px [r2] [r3] \"c d\" [r4] / [c1] 1fr [c2] 2fr [c3]; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(
        gt_ascii.computed_value("grid-template-rows"),
        "[r1] 100px [r2 r3] auto [r4]"
    );
    assert_eq!(
        gt_ascii.computed_value("grid-template-columns"),
        "[c1] 1fr [c2] 2fr [c3]"
    );
    assert_eq!(
        gt_ascii.computed_value("grid-template-areas"),
        "\"a b\" \"c d\""
    );

    let gt_empty_brackets = resolve_full_standalone(
        "#e { grid-template: [] \"a b\" [] [] \"c d\" []; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(
        gt_empty_brackets.computed_value("grid-template-rows"),
        "auto auto"
    );
    assert_eq!(
        gt_empty_brackets.computed_value("grid-template-columns"),
        "none"
    );
    assert_eq!(
        gt_empty_brackets.computed_value("grid-template-areas"),
        "\"a b\" \"c d\""
    );
    for bad in [
        "(grid-template: [r1] [r2] \"a b\")",
        "(grid-template: \"a b\" [r1] [r2])",
        "(grid-template: [r1] \"a b\" [r2] [r3] [r4] \"c d\")",
        "(grid-template: \"a b\" 100px 200px)",
        "(grid-template: \"a b\" repeat(1, 10px))",
        "(grid-template: \"a b\" / repeat(2, 1fr))",
        "(grid-template: \"a b\" / subgrid)",
        "(grid-template: \"a b\" 100px / none)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "{bad}"
        );
    }

    // 4. `grid` 简写（始终重置全部 6 个长手，覆盖 `<grid-template>` 与双向 `auto-flow` 形态）
    let g_tpl = resolve_full_standalone(
        "#e { grid-auto-rows: 50px; grid-auto-columns: 60px; grid-auto-flow: column dense; grid: 100px / 200px; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(g_tpl.computed_value("grid-template-rows"), "100px");
    assert_eq!(g_tpl.computed_value("grid-template-columns"), "200px");
    assert_eq!(g_tpl.computed_value("grid-template-areas"), "none");
    assert_eq!(g_tpl.computed_value("grid-auto-rows"), "auto");
    assert_eq!(g_tpl.computed_value("grid-auto-columns"), "auto");
    assert_eq!(g_tpl.computed_value("grid-auto-flow"), "row");

    let g_af_col = resolve_full_standalone(
        "#e { grid: 100px / auto-flow dense 50px 60px; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(g_af_col.computed_value("grid-template-rows"), "100px");
    assert_eq!(g_af_col.computed_value("grid-template-columns"), "none");
    assert_eq!(g_af_col.computed_value("grid-auto-columns"), "50px 60px");
    assert_eq!(g_af_col.computed_value("grid-auto-flow"), "column dense");

    let g_af_row = resolve_full_standalone(
        "#e { grid: dense auto-flow 40px / subgrid; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(g_af_row.computed_value("grid-template-rows"), "none");
    assert_eq!(g_af_row.computed_value("grid-template-columns"), "subgrid");
    assert_eq!(g_af_row.computed_value("grid-auto-rows"), "40px");
    assert_eq!(g_af_row.computed_value("grid-auto-flow"), "row dense");

    for bad in [
        "(grid: auto-flow / auto-flow)",
        "(grid: auto-flow 50px dense / 100px)",
        "(grid: 100px / auto-flow 50px dense)",
        "(grid: 100px / auto-flow repeat(2, 10px))",
        "(grid: 100px / auto-flow 50px [a])",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "{bad}"
        );
    }

    // 5. `animation-range`
    for (val, want_start, want_end) in [
        ("normal", "normal", "normal"),
        ("entry", "entry", "entry"),
        ("entry 10%", "entry 10%", "entry"),
        ("entry 0% exit 100%", "entry", "exit"),
        ("entry 10% 90%", "entry 10%", "90%"),
        ("10%", "10%", "normal"),
        ("10% 90%", "10%", "90%"),
        ("entry, exit 50%", "entry, exit 50%", "entry, exit"),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ animation-range: {val}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(
            tr.computed_value("animation-range-start"),
            want_start,
            "start `{val}`"
        );
        assert_eq!(
            tr.computed_value("animation-range-end"),
            want_end,
            "end `{val}`"
        );
    }
    for bad in [
        "(animation-range: entry 10% 20% 30%)",
        "(animation-range: normal normal normal)",
        "(animation-range: bogus)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "{bad}"
        );
    }

    // 6. `mask`（重置 8 个图层长手且绝不覆盖 `mask-type`，含 `<geometry-box>` / `no-clip` 双向规则）
    let m_full = resolve_full_standalone(
        "#e { mask-type: alpha; mask: url(\"a.png\") 10px 20px / 50% 50% no-repeat content-box padding-box subtract alpha; }",
        NodeFacts::new("div").with_id("e"),
        &env,
    );
    assert_eq!(m_full.computed_value("mask-type"), "alpha");
    assert_eq!(m_full.computed_value("mask-image"), "url(\"a.png\")");
    assert_eq!(m_full.computed_value("mask-position"), "10px 20px");
    assert_eq!(m_full.computed_value("mask-size"), "50% 50%");
    assert_eq!(m_full.computed_value("mask-repeat"), "no-repeat");
    assert_eq!(m_full.computed_value("mask-origin"), "content-box");
    assert_eq!(m_full.computed_value("mask-clip"), "padding-box");
    assert_eq!(m_full.computed_value("mask-composite"), "subtract");
    assert_eq!(m_full.computed_value("mask-mode"), "alpha");

    for (val, want_origin, want_clip) in [
        ("padding-box", "padding-box", "padding-box"),
        ("no-clip", "border-box", "no-clip"),
        ("padding-box no-clip", "padding-box", "no-clip"),
        ("no-clip padding-box", "padding-box", "no-clip"),
        ("fill-box view-box", "fill-box", "view-box"),
    ] {
        let tr = resolve_full_standalone(
            &format!("#e {{ mask: {val}; }}"),
            NodeFacts::new("div").with_id("e"),
            &env,
        );
        assert_eq!(
            tr.computed_value("mask-origin"),
            want_origin,
            "origin `{val}`"
        );
        assert_eq!(tr.computed_value("mask-clip"), want_clip, "clip `{val}`");
    }
    for bad in [
        "(mask: url(\"a.png\") / cover)",
        "(mask: repeat-x repeat-y)",
        "(mask: no-clip no-clip)",
        "(mask: border-box padding-box no-clip)",
        "(mask: exclude add)",
        "(mask: alpha luminance)",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(bad),
            Ok(false),
            "{bad}"
        );
    }
}
