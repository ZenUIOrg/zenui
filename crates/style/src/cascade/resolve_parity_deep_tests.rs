use std::sync::Arc;

use super::computed::{ComputedStyle, Inherited};
use super::facts::{
    ContainerTypeFact, ElementTree, Environment, Facts, NodeFacts, PseudoStateFlags, ThemeVars,
};
use super::resolve::ResolveTrace;
use super::sheet::{CompiledSheet, StyleLayers};
use super::types::{CascadePseudoElement, FixedFactor, FixedPx, LengthPercentage, SizeValue};
use super::{CapabilityMatrix, Origin, Resolve};

fn resolve_doc(
    css: &str,
    facts: &Facts,
    inherited: &Inherited,
    parent: Option<&ComputedStyle>,
    env: &Environment,
) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, facts, inherited, parent, env).unwrap()
}

#[test]
fn conditional_layers_and_properties_follow_document_level_gating_only() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("x"));

    // 未激活的 `@media` / `@supports` 块内 `@layer` 不得建立或提前固定层序。
    let css_media = r#"
        @media (max-width: 1px) { @layer high; }
        @layer low { .x { color: red; } }
        @layer high { .x { color: blue; } }
    "#;
    let tr_media = resolve_doc(css_media, &facts, &Inherited::root(&env), None, &env);
    assert_eq!(tr_media.computed_value("color"), "rgb(0, 0, 255)");

    let css_supports = r#"
        @supports (not-a-prop: foo) { @layer high { .x { color: green; } } }
        @layer low { .x { color: red; } }
        @layer high { .x { color: blue; } }
    "#;
    let tr_sup = resolve_doc(css_supports, &facts, &Inherited::root(&env), None, &env);
    assert_eq!(tr_sup.computed_value("color"), "rgb(0, 0, 255)");

    // 条件激活时，前声明的 `high` 优先级低于后声明的 `low`（`low` 胜出）。
    let narrow_env = Environment {
        viewport_width: FixedPx::from_px_i32(1),
        ..Environment::full_cascade()
    };
    let tr_narrow = resolve_doc(
        css_media,
        &facts,
        &Inherited::root(&narrow_env),
        None,
        &narrow_env,
    );
    assert_eq!(tr_narrow.computed_value("color"), "rgb(255, 0, 0)");

    // 元素级 `@container` 不门控 `@layer` 顺序也不门控 `@property` 登记（对齐 Chrome 158）。
    let css_cq = r#"
        @container (width > 9999px) {
            @layer c_high;
            @property --pc {
                syntax: "<color>";
                inherits: true;
                initial-value: rgb(1, 2, 3);
            }
        }
        @media (max-width: 1px) {
            @property --pm {
                syntax: "<color>";
                inherits: true;
                initial-value: rgb(4, 5, 6);
            }
        }
        @layer c_low { .x { color: red; } }
        @layer c_high { .x { color: blue; } }
        .x {
            background-color: var(--pc, rgb(9, 9, 9));
            border-top-color: var(--pm, rgb(9, 9, 9));
        }
    "#;
    let tr_cq = resolve_doc(css_cq, &facts, &Inherited::root(&env), None, &env);
    assert_eq!(tr_cq.computed_value("color"), "rgb(255, 0, 0)");
    assert_eq!(tr_cq.computed_value("background-color"), "rgb(1, 2, 3)");
    assert_eq!(tr_cq.computed_value("border-top-color"), "rgb(9, 9, 9)");

    // `ThemeVars::parse_theme_css` 按 CSS Cascade 5 `@layer` 优先级归并无条件 `:root` 变量。
    let theme = ThemeVars::parse_theme_css(
        r#"
        @layer low, high;
        :root { --accent: unlayered; }
        @layer high { :root { --accent: high; --only-layered: from-high; } }
        @layer low { :root { --accent: low; --only-layered: from-low; } }
        "#,
    )
    .unwrap();
    let themed_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let tr_theme = resolve_doc(
        ".x { content: var(--accent); }",
        &facts,
        &Inherited::root(&themed_env),
        None,
        &themed_env,
    );
    assert_eq!(tr_theme.computed_value("--accent"), "unlayered");
    assert_eq!(tr_theme.computed_value("--only-layered"), "from-high");

    // 未知媒体类型（如 `speech`）恒不匹配，而 `not speech` 与 `speech, screen` 匹配。
    let tr_speech = resolve_doc(
        r#"
        @media speech { .x { opacity: 0.1; } }
        @media speech, screen { .x { z-index: 4; } }
        @media not speech { .x { order: 7; } }
        "#,
        &facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_speech.computed_value("opacity"), "1");
    assert_eq!(tr_speech.computed_value("z-index"), "4");
    assert_eq!(tr_speech.computed_value("order"), "7");
}

#[test]
fn universal_property_iacvt_becomes_guaranteed_invalid_while_typed_falls_back() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --u-inherit { syntax: "*"; inherits: true; initial-value: green; }
        @property --u-non { syntax: "*"; inherits: false; initial-value: green; }
        @property --u-cyc { syntax: "*"; inherits: true; initial-value: green; }
        @property --typed { syntax: "<color>"; inherits: true; initial-value: green; }
        .parent {
            --u-inherit: red;
            --u-non: red;
            --u-cyc: red;
            --typed: red;
        }
        .child {
            --u-inherit: var(--missing);
            --u-non: var(--missing);
            --u-cyc: var(--u-cyc);
            --typed: var(--missing);
            color: var(--u-inherit, blue);
            background-color: var(--u-non, blue);
            border-top-color: var(--u-cyc, blue);
            border-bottom-color: var(--typed, blue);
        }
        .explicit {
            --u-inherit: unset;
            --u-non: initial;
            --u-empty: ;
            color: var(--u-inherit, blue);
            background-color: var(--u-non, blue);
            border-top-color: var(--u-empty, blue);
        }
    "#;
    let p_facts = Facts::standalone(NodeFacts::new("div").with_class("parent"));
    let p_tr = resolve_doc(css, &p_facts, &Inherited::root(&env), None, &env);
    let from_p = Inherited::from_parent(&p_tr.style);

    let c_facts = Facts::standalone(NodeFacts::new("div").with_class("child"));
    let c_tr = resolve_doc(css, &c_facts, &from_p, Some(&p_tr.style), &env);
    assert_eq!(c_tr.computed_value("--u-inherit"), "");
    assert_eq!(c_tr.computed_value("--u-non"), "");
    assert_eq!(c_tr.computed_value("--u-cyc"), "");
    assert_eq!(c_tr.computed_value("color"), "rgb(0, 0, 255)");
    assert_eq!(c_tr.computed_value("background-color"), "rgb(0, 0, 255)");
    assert_eq!(c_tr.computed_value("border-top-color"), "rgb(0, 0, 255)");
    // 类型化 `@property <color>` 在 IACVT 时仍回退 `unset`（继承父级 `red`）。
    assert_eq!(c_tr.computed_value("border-bottom-color"), "rgb(255, 0, 0)");

    // 显式 `unset` / `initial` 与空声明 `;` 仍严格区分。
    let e_facts = Facts::standalone(NodeFacts::new("div").with_class("explicit"));
    let e_tr = resolve_doc(css, &e_facts, &from_p, Some(&p_tr.style), &env);
    assert_eq!(e_tr.computed_value("color"), "rgb(255, 0, 0)");
    assert_eq!(e_tr.computed_value("background-color"), "rgb(0, 128, 0)");
    assert_eq!(e_tr.computed_value("border-top-color"), "rgb(255, 0, 0)");

    // 主题层中的通用语法 IACVT 同样成为 guaranteed-invalid。
    let mut theme = ThemeVars::new();
    theme.insert("--u-theme", "var(--missing)").unwrap();
    let t_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let t_tr = resolve_doc(
        r#"
        @property --u-theme { syntax: "*"; inherits: true; initial-value: green; }
        .box { color: var(--u-theme, blue); }
        "#,
        &Facts::standalone(NodeFacts::new("div").with_class("box")),
        &Inherited::root(&t_env),
        None,
        &t_env,
    );
    assert_eq!(t_tr.computed_value("--u-theme"), "");
    assert_eq!(t_tr.computed_value("color"), "rgb(0, 0, 255)");
}

#[test]
fn pseudo_elements_query_originating_container_and_fall_through_on_mismatch() {
    let env = Environment::full_cascade();
    let css = r#"
        @container (width >= 300px) {
            .box { color: red; }
            .box::before { content: "x"; color: red; }
            .box::after { content: "x"; color: red; }
            .box::placeholder { color: red; }
            .box::selection { color: red; }
        }
        @container outer (height >= 200px) {
            .box::before { background-color: rgb(10, 20, 30); }
        }
        @container (height >= 200px) {
            .box::before { border-top-color: rgb(40, 50, 60); }
        }
    "#;
    let mut tree = ElementTree::new();
    let mut outer_node = NodeFacts::new("div").with_class("outer");
    outer_node.container_type = ContainerTypeFact::Size;
    outer_node.container_names = vec!["outer".to_owned()];
    outer_node.container_size = Some((FixedPx::from_px_i32(600), FixedPx::from_px_i32(250)));
    let outer_id = tree.add_node(None, outer_node);

    let mut box_node = NodeFacts::new("div").with_class("box");
    box_node.container_type = ContainerTypeFact::InlineSize;
    box_node.container_names = vec!["card".to_owned()];
    box_node.container_size = Some((FixedPx::from_px_i32(400), FixedPx::ZERO));
    let box_id = tree.add_node(Some(outer_id), box_node.clone());
    let tree = Arc::new(tree);

    // 非伪元素 `.box` 查询的是外层 `outer`（600px），验证独立无祖先时 `.box` 不自匹配自身。
    let solo_el = Facts::standalone(box_node.clone());
    let tr_solo_el = resolve_doc(css, &solo_el, &Inherited::root(&env), None, &env);
    assert_eq!(tr_solo_el.computed_value("color"), "rgb(0, 0, 0)");

    // 独立伪元素 `.box::before` 命中宿主自身容器（400px >= 300px）。
    for pe in [
        CascadePseudoElement::Before,
        CascadePseudoElement::After,
        CascadePseudoElement::Placeholder,
        CascadePseudoElement::Selection,
    ] {
        let solo_pe = Facts::standalone(box_node.clone()).with_pseudo_element(Some(pe));
        let tr = resolve_doc(css, &solo_pe, &Inherited::root(&env), None, &env);
        assert_eq!(tr.computed_value("color"), "rgb(255, 0, 0)");
    }

    // 树内 `.box::before` 对宿主不支持的命名容器（`outer`）与块轴（`height >= 200px`）自动回退祖先容器。
    let tree_pe =
        Facts::in_tree(tree, box_id).with_pseudo_element(Some(CascadePseudoElement::Before));
    let tr_tree_pe = resolve_doc(css, &tree_pe, &Inherited::root(&env), None, &env);
    assert_eq!(tr_tree_pe.computed_value("color"), "rgb(255, 0, 0)");
    assert_eq!(
        tr_tree_pe.computed_value("background-color"),
        "rgb(10, 20, 30)"
    );
    assert_eq!(
        tr_tree_pe.computed_value("border-top-color"),
        "rgb(40, 50, 60)"
    );
}

#[test]
fn multilevel_nesting_under_pseudo_element_resolves_grandchildren_end_to_end() {
    let env = Environment::full_cascade();
    let css = r#"
        .dead::before {
            .inner {
                #t1:not(&) { color: red; }
                #t2:is(&, .y) { color: red; }
                .deep { #t3:not(&) { z-index: 7; } }
            }
            > .b { #t5:not(&) { order: 3; } }
            & { #t6:not(&) { tab-size: 4; } }
            :is(&) { #t9:not(&) { opacity: 0.5; } }
            #t8:not(:has(&)) { color: red; }
            #t7:has(&) { color: red; }
        }
    "#;
    let check = |node: NodeFacts, prop: &str, expected: &str| {
        let tr = resolve_doc(
            css,
            &Facts::standalone(node),
            &Inherited::root(&env),
            None,
            &env,
        );
        assert_eq!(tr.computed_value(prop), expected);
    };
    check(
        NodeFacts::new("div").with_id("t1"),
        "color",
        "rgb(255, 0, 0)",
    );
    check(
        NodeFacts::new("div").with_id("t2").with_class("y"),
        "color",
        "rgb(255, 0, 0)",
    );
    check(NodeFacts::new("div").with_id("t3"), "z-index", "7");
    check(NodeFacts::new("div").with_id("t5"), "order", "3");
    check(NodeFacts::new("div").with_id("t6"), "tab-size", "4");
    check(NodeFacts::new("div").with_id("t9"), "opacity", "0.5");
    check(
        NodeFacts::new("div").with_id("t8"),
        "color",
        "rgb(255, 0, 0)",
    );
    check(NodeFacts::new("div").with_id("t7"), "color", "rgb(0, 0, 0)");
}

#[test]
fn compound_calc_dimensions_and_relative_color_nested_calc_match_chrome() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("a"));
    let css = r#"
        @property --len-c { syntax: "<length>"; inherits: false; initial-value: 0px; }
        @property --num-c { syntax: "<number>"; inherits: false; initial-value: 0; }
        .a {
            width: calc(10px * 10px / 5px);
            height: calc(10px * (1 / 2px) * 4px);
            min-width: calc((10px + 50%) * 2px / 4px);
            max-width: calc(50% * 50% / 25%);
            margin-top: calc(10px * (2px + 3px) / 5px);
            margin-right: calc(10px * 1px / 0px);
            margin-bottom: calc(10px * 2px);
            opacity: calc(50% * 2px / 4px);
            z-index: calc(10px / 0px);
            --len-c: calc(10px * 10px / 5px);
            --num-c: calc((10px * 2deg) / (5deg * 4px));
            padding-left: var(--len-c);
            rotate: atan2(10px * 1px, 5px * 2px);
            color: rgb(from red calc(r + calc(10px) / 5px) g b);
            background-color: hsl(from red calc(h + calc(10px) / 5px) s l);
            border-top-color: oklch(from red calc(l + calc(1px) / 10px) c h);
        }
        @supports (z-index: calc((10px * 2deg) / (5deg * 4px))) {
            .a { order: 9; }
        }
        @supports (color: rgb(from red calc(r + calc(10px) / 5px) g b)) {
            .a { tab-size: 3; }
        }
        @supports (width: calc(10px * 10px)) {
            .a { line-height: 99px; }
        }
    "#;
    let tr = resolve_doc(css, &facts, &Inherited::root(&env), None, &env);
    assert_eq!(tr.computed_value("width"), "20px");
    assert_eq!(tr.computed_value("height"), "20px");
    assert_eq!(tr.computed_value("min-width"), "calc(25% + 5px)");
    assert_eq!(tr.computed_value("max-width"), "100%");
    assert_eq!(tr.computed_value("margin-top"), "10px");
    assert_eq!(tr.computed_value("margin-right"), "3.35544e+07px");
    // 最终仍为复合量纲 `10px * 2px` 的声明必须被拒绝（保持初始 `0px`）。
    assert_eq!(tr.computed_value("margin-bottom"), "0px");
    assert_eq!(tr.computed_value("opacity"), "0.25");
    assert_eq!(tr.computed_value("z-index"), "2147483647");
    assert_eq!(tr.computed_value("--len-c"), "20px");
    assert_eq!(tr.computed_value("--num-c"), "1");
    assert_eq!(tr.computed_value("padding-left"), "20px");
    assert_eq!(tr.computed_value("rotate"), "45deg");
    assert_eq!(tr.computed_value("order"), "9");
    assert_eq!(tr.computed_value("tab-size"), "3");
    assert_eq!(tr.computed_value("line-height"), "normal");
    assert_eq!(tr.computed_value("color"), "color(srgb 1.00784 0 0)");
    assert_eq!(
        tr.computed_value("background-color"),
        "color(srgb 1 0.0333333 0)"
    );
    assert_eq!(
        tr.computed_value("border-top-color"),
        "oklch(0.727955 0.257683 29.2339)"
    );
}

#[test]
fn root_computed_font_size_drives_rem_root_units_and_cycle_breaking() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --r { syntax: "<length>"; inherits: true; initial-value: 9px; }
        :root {
            font-size: 20px;
            width: 2rem;
            height: 2rex;
            min-width: 2rcap;
            max-width: 2ric;
            line-height: 2rem;
            --r: 2rem;
            margin-top: var(--r);
        }
        .child {
            width: 2rem;
            height: 2rch;
        }
    "#;
    let mut tree = ElementTree::new();
    let root_id = tree.add_node(None, NodeFacts::new("html"));
    let child_id = tree.add_node(Some(root_id), NodeFacts::new("div").with_class("child"));
    let tree = Arc::new(tree);

    let root_tr = resolve_doc(
        css,
        &Facts::in_tree(Arc::clone(&tree), root_id),
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(root_tr.computed_value("font-size"), "20px");
    assert_eq!(root_tr.computed_value("width"), "40px");
    assert_eq!(root_tr.computed_value("height"), "20px");
    assert_eq!(root_tr.computed_value("min-width"), "28px");
    assert_eq!(root_tr.computed_value("max-width"), "40px");
    assert_eq!(root_tr.computed_value("line-height"), "40px");
    assert_eq!(root_tr.computed_value("--r"), "40px");
    assert_eq!(root_tr.computed_value("margin-top"), "40px");

    let child_tr = resolve_doc(
        css,
        &Facts::in_tree(tree, child_id),
        &Inherited::from_parent(&root_tr.style),
        Some(&root_tr.style),
        &env,
    );
    assert_eq!(child_tr.computed_value("width"), "40px");
    assert_eq!(child_tr.computed_value("height"), "20px");

    // `:root { font-size: 2rem; width: 2rem; }`：自身 `font-size` 取初始字号（32px），其余属性取自身（64px）。
    let root_facts = Facts::standalone(NodeFacts::new("html").with_states(PseudoStateFlags::ROOT));
    let tr_self_rem = resolve_doc(
        ":root { font-size: 2rem; width: 2rem; }",
        &root_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_self_rem.computed_value("font-size"), "32px");
    assert_eq!(tr_self_rem.computed_value("width"), "64px");

    // `:root` 上的 `rem` <-> `font-size` 循环必须被检测并打破。
    let tr_cyc = resolve_doc(
        r#"
        @property --r { syntax: "<length>"; inherits: true; initial-value: 9px; }
        :root { --r: 2rem; font-size: var(--r); width: var(--r); }
        "#,
        &root_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_cyc.computed_value("font-size"), "16px");
    assert_eq!(tr_cyc.computed_value("--r"), "9px");
    assert_eq!(tr_cyc.computed_value("width"), "9px");

    // `text_scale = 2.0` 下 `:root { font-size: 20px; width: 2rem; }` 无二次缩放（40px / 80px）。
    let scaled_env = Environment {
        text_scale: FixedFactor::from_f64(2.0),
        ..Environment::full_cascade()
    };
    let tr_scaled = resolve_doc(
        ":root { font-size: 20px; width: 2rem; }",
        &root_facts,
        &Inherited::root(&scaled_env),
        None,
        &scaled_env,
    );
    assert_eq!(tr_scaled.computed_value("font-size"), "40px");
    assert_eq!(tr_scaled.computed_value("width"), "80px");
}

#[test]
fn font_shorthand_var_cycle_detection_and_deferred_theme_isolation() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --em { syntax: "<length>"; inherits: false; initial-value: 10px; }
        @property --lh { syntax: "<length>"; inherits: false; initial-value: 12px; }
        .parent { font-size: 20px; line-height: 25px; }
        .ok { --em: 2em; --f: 30px/var(--em) sans-serif; font: var(--f); }
        .cyc-fs { --em: 2em; --f: var(--em)/2 sans-serif; font: var(--f); }
        .cyc-lh { --lh: 2lh; --f: 30px/var(--lh) sans-serif; font: var(--f); }
        .no-slash { --sz: 24px; --f: var(--sz) serif; font: var(--f); }
    "#;
    let p_tr = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("parent")),
        &Inherited::root(&env),
        None,
        &env,
    );
    let from_p = Inherited::from_parent(&p_tr.style);

    let ok_tr = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("ok")),
        &from_p,
        Some(&p_tr.style),
        &env,
    );
    assert_eq!(ok_tr.computed_value("font-size"), "30px");
    assert_eq!(ok_tr.computed_value("--em"), "60px");
    assert_eq!(ok_tr.computed_value("line-height"), "60px");
    assert_eq!(ok_tr.computed_value("font-family"), "sans-serif");

    let cyc_fs_tr = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("cyc-fs")),
        &from_p,
        Some(&p_tr.style),
        &env,
    );
    assert_eq!(cyc_fs_tr.computed_value("font-size"), "20px");
    assert_eq!(cyc_fs_tr.computed_value("--em"), "10px");
    assert_eq!(cyc_fs_tr.computed_value("--f"), "");
    assert_eq!(cyc_fs_tr.computed_value("line-height"), "25px");

    let cyc_lh_tr = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("cyc-lh")),
        &from_p,
        Some(&p_tr.style),
        &env,
    );
    assert_eq!(cyc_lh_tr.computed_value("font-size"), "30px");
    assert_eq!(cyc_lh_tr.computed_value("--lh"), "12px");
    assert_eq!(cyc_lh_tr.computed_value("line-height"), "25px");

    let no_slash_tr = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("no-slash")),
        &from_p,
        Some(&p_tr.style),
        &env,
    );
    assert_eq!(no_slash_tr.computed_value("font-size"), "24px");
    assert_eq!(no_slash_tr.computed_value("line-height"), "normal");
    assert_eq!(no_slash_tr.computed_value("font-family"), "serif");

    // 独立非根节点局部覆盖主题变量时，延迟主题别名仍按元素最终 `color-scheme`/`font-size` 求值并隔离局部覆盖。
    let mut theme = ThemeVars::new();
    theme
        .insert("--color-base", "light-dark(rgb(1, 2, 3), rgb(4, 5, 6))")
        .unwrap();
    theme.insert("--color-alias", "var(--color-base)").unwrap();
    theme.insert("--color-hop", "var(--color-alias)").unwrap();
    theme.insert("--len-em", "2em").unwrap();
    theme
        .insert("--len-sum", "calc(var(--len-em) + 1em)")
        .unwrap();
    let t_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let t_css = r#"
        @property --color-base { syntax: "<color>"; inherits: true; initial-value: rgb(0, 0, 0); }
        @property --len-em { syntax: "<length>"; inherits: true; initial-value: 0px; }
        @property --len-sum { syntax: "<length>"; inherits: true; initial-value: 0px; }
        .box {
            color-scheme: dark;
            font-size: 20px;
            --color-base: rgb(9, 9, 9);
            --len-em: 5px;
            color: var(--color-alias);
            background-color: var(--color-hop);
            width: var(--len-sum);
        }
        .local-defer {
            font-size: 20px;
            --len-em: 3em;
            width: var(--len-sum);
            height: var(--len-em);
        }
        .cyc {
            --len-em: 5px;
            font-size: var(--len-sum);
        }
    "#;
    let box_tr = resolve_doc(
        t_css,
        &Facts::standalone(NodeFacts::new("div").with_class("box")),
        &Inherited::root(&t_env),
        None,
        &t_env,
    );
    assert_eq!(box_tr.computed_value("color"), "rgb(4, 5, 6)");
    assert_eq!(box_tr.computed_value("background-color"), "rgb(4, 5, 6)");
    assert_eq!(box_tr.computed_value("width"), "60px");

    let local_defer_tr = resolve_doc(
        t_css,
        &Facts::standalone(NodeFacts::new("div").with_class("local-defer")),
        &Inherited::root(&t_env),
        None,
        &t_env,
    );
    assert_eq!(local_defer_tr.computed_value("height"), "60px");
    assert_eq!(local_defer_tr.computed_value("width"), "60px");

    let cyc_tr = resolve_doc(
        t_css,
        &Facts::standalone(NodeFacts::new("div").with_class("cyc")),
        &Inherited::root(&t_env),
        None,
        &t_env,
    );
    assert_eq!(cyc_tr.computed_value("font-size"), "16px");
    assert_eq!(cyc_tr.computed_value("--len-sum"), "0px");
}

#[test]
fn ratio_shorthands_fractional_font_weight_and_outline_auto_match_chrome() {
    let env_cur = Environment::default();
    let env_full = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("x"));

    // 1. `CssValue::Ratio` 简写解包：`grid-column` / `grid-row` 在 `CURRENT` 与 `FULL_CASCADE` 下均正确展开，
    // 椭圆 `border-radius: 0 / 0` 与 `background: 0 / 0` 在 `FULL_CASCADE` 下正确展开。
    for (matrix, env) in [
        (CapabilityMatrix::CURRENT, &env_cur),
        (CapabilityMatrix::FULL_CASCADE, &env_full),
    ] {
        let sheet = CompiledSheet::parse_css(
            ".x { grid-column: 2 / 4; grid-row: 1 / 3; aspect-ratio: 16 / 9; }",
            matrix,
        )
        .unwrap();
        let layers = StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        };
        let tr =
            Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(env), None, env)
                .unwrap();
        assert_eq!(tr.computed_value("grid-column-start"), "2");
        assert_eq!(tr.computed_value("grid-column-end"), "4");
        assert_eq!(tr.computed_value("grid-row-start"), "1");
        assert_eq!(tr.computed_value("grid-row-end"), "3");
        assert_eq!(tr.computed_value("aspect-ratio"), "16 / 9");
    }

    let tr_grid_bad = resolve_doc(
        ".x { grid-column: 2.0 / 4; grid-row: 0 / 4; border-radius: 0 / 0; background: 0 / 0; }",
        &facts,
        &Inherited::root(&env_full),
        None,
        &env_full,
    );
    assert_eq!(tr_grid_bad.computed_value("grid-column-start"), "auto");
    assert_eq!(tr_grid_bad.computed_value("grid-row-start"), "auto");
    assert_eq!(tr_grid_bad.computed_value("border-top-left-radius"), "0px");
    assert_eq!(tr_grid_bad.computed_value("background-position-x"), "0px");
    assert_eq!(tr_grid_bad.computed_value("background-size"), "0px auto");

    // 2. 小数 `font-weight` 精度保留与 CSS Fonts 4 `bolder`/`lighter` 分界阈值。
    let tr_fw = resolve_doc(
        ".a { font-weight: 402.5; } .b { font-weight: calc(400 + 2.5); } .c { font-weight: 400.0; } .d { font-weight: calc(0.5); } .e { font-weight: calc(1500); } .bad { font-weight: 0.5; }",
        &Facts::standalone(NodeFacts::new("div").with_class("a")),
        &Inherited::root(&env_full),
        None,
        &env_full,
    );
    assert_eq!(tr_fw.computed_value("font-weight"), "402.5");
    for (cls, expected) in [
        ("b", "402.5"),
        ("c", "400"),
        ("d", "1"),
        ("e", "1000"),
        ("bad", "400"),
    ] {
        let tr = resolve_doc(
            ".b { font-weight: calc(400 + 2.5); } .c { font-weight: 400.0; } .d { font-weight: calc(0.5); } .e { font-weight: calc(1500); } .bad { font-weight: 0.5; }",
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &Inherited::root(&env_full),
            None,
            &env_full,
        );
        assert_eq!(tr.computed_value("font-weight"), expected);
    }

    for (parent_w, kw, expected) in [
        ("99.5", "lighter", "99.5"),
        ("99.5", "bolder", "400"),
        ("349.5", "bolder", "400"),
        ("350", "bolder", "700"),
        ("549.5", "bolder", "700"),
        ("549.5", "lighter", "100"),
        ("550", "bolder", "900"),
        ("550", "lighter", "400"),
        ("749.5", "lighter", "400"),
        ("750", "lighter", "700"),
        ("950.5", "bolder", "950.5"),
    ] {
        let p_css = format!(".p {{ font-weight: {parent_w}; }} .c {{ font-weight: {kw}; }}");
        let p = resolve_doc(
            &p_css,
            &Facts::standalone(NodeFacts::new("div").with_class("p")),
            &Inherited::root(&env_full),
            None,
            &env_full,
        );
        let c = resolve_doc(
            &p_css,
            &Facts::standalone(NodeFacts::new("div").with_class("c")),
            &Inherited::from_parent(&p.style),
            Some(&p.style),
            &env_full,
        );
        assert_eq!(
            c.computed_value("font-weight"),
            expected,
            "parent {parent_w} + {kw}"
        );
    }

    // 3. `outline` / `outline-color: auto` 对齐 Chrome 158。
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline-color: auto)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline: 1px solid auto)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline: auto solid)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline: auto auto)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline: auto)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(outline: 2px auto red)")
            .unwrap()
    );

    let tr_out_bad = resolve_doc(
        ".x { outline: 1px solid auto; }",
        &facts,
        &Inherited::root(&env_full),
        None,
        &env_full,
    );
    assert_eq!(tr_out_bad.computed_value("outline-style"), "none");
    assert_eq!(tr_out_bad.computed_value("outline-color"), "rgb(0, 0, 0)");

    let tr_out_drop = resolve_doc(
        ".x { outline-style: auto; outline-color: red; outline-color: auto; }",
        &facts,
        &Inherited::root(&env_full),
        None,
        &env_full,
    );
    assert_eq!(tr_out_drop.computed_value("outline-style"), "auto");
    assert_eq!(
        tr_out_drop.computed_value("outline-color"),
        "rgb(255, 0, 0)"
    );

    let tr_out_ok = resolve_doc(
        ".x { outline: 2px auto red; }",
        &facts,
        &Inherited::root(&env_full),
        None,
        &env_full,
    );
    assert_eq!(tr_out_ok.computed_value("outline-style"), "auto");
    assert_eq!(tr_out_ok.computed_value("outline-width"), "2px");
    assert_eq!(tr_out_ok.computed_value("outline-color"), "rgb(255, 0, 0)");
    let _ = (
        Origin::Utilities,
        SizeValue::Auto,
        LengthPercentage::Px(FixedPx::ZERO),
    );
}
