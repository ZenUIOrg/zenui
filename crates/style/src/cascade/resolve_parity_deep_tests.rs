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
    let outer_id = tree.add_node(None, outer_node).unwrap();

    let mut box_node = NodeFacts::new("div").with_class("box");
    box_node.container_type = ContainerTypeFact::InlineSize;
    box_node.container_names = vec!["card".to_owned()];
    box_node.container_size = Some((FixedPx::from_px_i32(400), FixedPx::ZERO));
    let box_id = tree.add_node(Some(outer_id), box_node.clone()).unwrap();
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
    let root_id = tree.add_node(None, NodeFacts::new("html")).unwrap();
    let child_id = tree
        .add_node(Some(root_id), NodeFacts::new("div").with_class("child"))
        .unwrap();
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

// 遵循 W3C CSS Properties & Values 1 与 CSS Variables 1 规范：已注册 `<length>` 自定义属性上的 `em`/`lh`
// 按元素自身最终字号/行高求值，与长手写法（`font-size: 30px; line-height: var(--em)` -> `60px`）一致；
// 当 `font` 简写中的字号/行高槽位形成循环依赖时，整个 `font` 简写原子化失效回退至继承值，不复现 Blink
// `ApplyHighPriority` 因 `font-family`/`font-kerning` 先于 `font-size` 求值而产生的属性顺序敏感行为。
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
    assert_eq!(cyc_lh_tr.computed_value("font-size"), "20px");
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

#[test]
fn root_pseudo_elements_inherit_root_custom_props_and_keep_root_rem_rlh() {
    let env = Environment::full_cascade();
    let css = r#"
        :root { --rc: rgb(255, 0, 0); font-size: 20px; line-height: 30px; }
        :root::before, :root::after, :root::selection {
            content: "x";
            font-size: 40px;
            line-height: 60px;
            color: var(--rc);
            width: 1rem;
            height: 1rlh;
        }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let root = tree.add_node(None, NodeFacts::new("html")).unwrap();
    let tree = Arc::new(tree);
    let root_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), root),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let from_root = Inherited::from_parent(&root_style);

    for pseudo in [
        CascadePseudoElement::Before,
        CascadePseudoElement::After,
        CascadePseudoElement::Selection,
    ] {
        let tr = Resolve::resolve_layers_with_trace(
            &layers,
            &Facts::in_tree(Arc::clone(&tree), root).with_pseudo_element(Some(pseudo)),
            &from_root,
            Some(&root_style),
            &env,
        )
        .unwrap();
        assert_eq!(tr.computed_value("color"), "rgb(255, 0, 0)");
        assert_eq!(tr.computed_value("font-size"), "40px");
        assert_eq!(tr.computed_value("line-height"), "60px");
        assert_eq!(tr.computed_value("width"), "20px");
        assert_eq!(tr.computed_value("height"), "30px");
    }

    // 独立 `:root` 伪元素节点同样不误判为根元素自身。
    let standalone_before =
        Facts::standalone(NodeFacts::new("html").with_states(super::facts::PseudoStateFlags::ROOT))
            .with_pseudo_element(Some(CascadePseudoElement::Before));
    let tr_sa = Resolve::resolve_layers_with_trace(
        &layers,
        &standalone_before,
        &from_root,
        Some(&root_style),
        &env,
    )
    .unwrap();
    assert_eq!(tr_sa.computed_value("color"), "rgb(255, 0, 0)");
    assert_eq!(tr_sa.computed_value("width"), "20px");
    assert_eq!(tr_sa.computed_value("height"), "30px");
}

#[test]
fn current_color_inherits_symbolically_across_all_color_bearing_properties() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --reg-col { syntax: "<color>"; inherits: true; initial-value: currentColor; }
        .gp {
            color: rgb(255, 0, 0);
            font-size: 20px;
            color-scheme: light;
            --reg-col: currentColor;
            text-shadow: 1em 2em;
            caret-color: currentColor;
            accent-color: currentColor;
            fill: currentColor;
            stroke: currentColor;
            scrollbar-color: currentColor rgb(255, 255, 255);
            list-style-image: linear-gradient(currentColor, rgb(255, 255, 255));
            border-top: 2px solid;
            background-color: color-mix(in srgb, light-dark(rgb(255, 255, 255), rgb(0, 0, 0)) 50%, currentColor);
            outline-color: rgb(from currentColor r g b / 0.5);
            text-decoration-color: currentColor;
            box-shadow: 1px 2px;
            filter: drop-shadow(1em 2em);
            backdrop-filter: drop-shadow(1px 2px currentColor);
            background-image: linear-gradient(currentColor, rgb(255, 255, 255));
            mask-image: radial-gradient(currentColor, rgb(0, 0, 0));
        }
        .p {
            color: rgb(0, 128, 0);
            font-size: 10px;
            color-scheme: dark;
            border-top-style: solid;
            border-top-color: inherit;
            border-bottom-color: inherit;
            background-color: inherit;
            outline-color: inherit;
            text-decoration-color: inherit;
            box-shadow: inherit;
            filter: inherit;
            backdrop-filter: inherit;
            background-image: inherit;
            mask-image: inherit;
        }
        .c {
            color: rgb(0, 0, 255);
            border-top-style: solid;
            border-top-color: inherit;
            border-bottom-color: inherit;
            background-color: inherit;
            outline-color: inherit;
            text-decoration-color: inherit;
            box-shadow: inherit;
            filter: inherit;
            backdrop-filter: inherit;
            background-image: inherit;
            mask-image: inherit;
            border-left-color: var(--reg-col);
        }
    "#;
    let gp = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("gp")),
        &Inherited::root(&env),
        None,
        &env,
    );
    let p = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("p")),
        &Inherited::from_parent(&gp.style),
        Some(&gp.style),
        &env,
    );
    let c = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("c")),
        &Inherited::from_parent(&p.style),
        Some(&p.style),
        &env,
    );

    // 长度（1em 2em -> 20px 40px）与 light-dark()（light -> white）在祖父处锁定，
    // 而 currentColor 在父级与子级分别按各自 color（绿 / 蓝）重新求值。
    assert_eq!(
        p.computed_value("text-shadow"),
        "rgb(0, 128, 0) 20px 40px 0px"
    );
    assert_eq!(
        c.computed_value("text-shadow"),
        "rgb(0, 0, 255) 20px 40px 0px"
    );
    assert_eq!(c.computed_value("caret-color"), "rgb(0, 0, 255)");
    assert_eq!(c.computed_value("accent-color"), "rgb(0, 0, 255)");
    assert_eq!(c.computed_value("fill"), "rgb(0, 0, 255)");
    assert_eq!(c.computed_value("stroke"), "rgb(0, 0, 255)");
    assert_eq!(
        c.computed_value("scrollbar-color"),
        "rgb(0, 0, 255) rgb(255, 255, 255)"
    );
    assert_eq!(
        c.computed_value("list-style-image"),
        "linear-gradient(rgb(0, 0, 255), rgb(255, 255, 255))"
    );
    assert_eq!(c.computed_value("border-top-color"), "rgb(0, 0, 255)");
    // 未声明的初始值 `border-bottom-color: currentColor` 经显式 `inherit` 链仍保持 `currentColor`。
    assert_eq!(c.computed_value("border-bottom-color"), "rgb(0, 0, 255)");
    assert_eq!(c.computed_value("text-decoration-color"), "rgb(0, 0, 255)");
    assert_eq!(
        c.computed_value("background-color"),
        "color(srgb 0.5 0.5 1)"
    );
    assert_eq!(c.computed_value("outline-color"), "color(srgb 0 0 1 / 0.5)");
    assert_eq!(
        c.computed_value("box-shadow"),
        "rgb(0, 0, 255) 1px 2px 0px 0px"
    );
    assert_eq!(
        c.computed_value("filter"),
        "drop-shadow(rgb(0, 0, 255) 20px 40px 0px)"
    );
    assert_eq!(
        c.computed_value("backdrop-filter"),
        "drop-shadow(rgb(0, 0, 255) 1px 2px 0px)"
    );
    assert_eq!(
        c.computed_value("background-image"),
        "linear-gradient(rgb(0, 0, 255), rgb(255, 255, 255))"
    );
    assert_eq!(
        c.computed_value("mask-image"),
        "radial-gradient(rgb(0, 0, 255), rgb(0, 0, 0))"
    );
    assert_eq!(c.computed_value("--reg-col"), "currentcolor");
    assert_eq!(c.computed_value("border-left-color"), "rgb(0, 0, 255)");

    // `forced-colors: active` 下继承的 `fill: currentColor` 仍随前景色强制至 `CanvasText`。
    let fc_env = Environment {
        forced_colors: super::types::ForcedColorsPref::Active,
        ..Environment::full_cascade()
    };
    let fc_parent = resolve_doc(
        ".a { color: rgb(255, 0, 0); fill: currentColor; } .b { color: rgb(0, 0, 255); }",
        &Facts::standalone(NodeFacts::new("div").with_class("a")),
        &Inherited::root(&fc_env),
        None,
        &fc_env,
    );
    let fc_child = resolve_doc(
        ".a { color: rgb(255, 0, 0); fill: currentColor; } .b { color: rgb(0, 0, 255); }",
        &Facts::standalone(NodeFacts::new("div").with_class("b")),
        &Inherited::from_parent(&fc_parent.style),
        Some(&fc_parent.style),
        &fc_env,
    );
    assert_eq!(
        fc_child.style.paint.fill,
        Some(fc_env.system_colors.canvas_text)
    );
}

#[test]
fn values_4_compound_percent_length_calc_matches_chrome_and_serializes_valid_css() {
    let env = Environment::full_cascade();
    let cases: &[(&str, f64)] = &[
        ("calc(50% * 50% / 100px)", 100.0),
        ("calc(10px * 10px / 50%)", 1.0),
        ("calc((10px + 50%) * 50% / 10px)", 1100.0),
        ("calc(((10px + 50%) * 100% + 10px * 10px) / 100px)", 221.0),
        ("calc((((50% + 10px) * 2s) / (50% * 2s)) * 100px)", 110.0),
        ("calc((((50% + 10px) * 20s) / (50% * 20s)) * 100px)", 110.0),
        ("calc(10px * 10px / (10px + 50%))", 100.0 / 110.0),
        ("calc(min(10px, 50%) * 50% / 10px)", 100.0),
        ("calc(abs(10px - 50%) * 50% / 10px)", 900.0),
        ("calc((50% * 50%) / (10px + 50%))", 10_000.0 / 110.0),
        ("calc(50% * 10px / 25%)", 20.0),
        ("calc(10px / 50% * 25%)", 5.0),
        ("calc((10px + 20px) * (50% / 10px))", 300.0),
    ];
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    for &(expr, expected_at_200) in cases {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(&format!("(width: {expr})")),
            Ok(true),
            "@supports (width: {expr}) must be true"
        );
        let css = format!(
            "@property --lp {{ syntax: \"<length-percentage>\"; inherits: false; initial-value: 0px; }}\n\
             .box {{ width: {expr}; --lp: {expr}; }}"
        );
        let tr = resolve_doc(&css, &facts, &Inherited::root(&env), None, &env);
        let actual_px = match tr.style.layout.width {
            SizeValue::Length(lp) => lp.resolve_px(200.0),
            other => panic!("expected LengthPercentage width for `{expr}`, got `{other:?}`"),
        };
        assert!(
            (f64::from(actual_px) - expected_at_200).abs() < 1e-3,
            "`{expr}` at basis=200px: expected {expected_at_200}, got {actual_px}"
        );
        let serialized = tr.computed_value("width");
        assert!(
            CompiledSheet::parse_css(
                &format!(".reparse {{ width: {serialized}; }}"),
                CapabilityMatrix::FULL_CASCADE
            )
            .is_ok(),
            "serialized `{serialized}` for `{expr}` must be valid re-parsable CSS"
        );
        let lp_val = tr.computed_value("--lp");
        assert_ne!(
            lp_val, "0px",
            "@property <length-percentage> must accept `{expr}`"
        );
    }

    // 非法 `<time-percentage>` 仍须被拒绝。
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(transition-duration: calc(10s * ((10px + 50%) / 10px)))"),
        Ok(false)
    );
}

#[test]
fn pseudo_element_nesting_specificity_and_nested_layer_cascade_match_chrome() {
    let env = Environment::full_cascade();
    let css = r#"
        .a::before {
            #id1 { .t1:not(&) { color: rgb(255, 0, 0); } }
            &:is(.mid) { .t2:not(&) { color: rgb(255, 0, 0); } }
            .x, .y { .t3:not(&) { color: rgb(255, 0, 0); } }
            > .child { .t4:not(&) { color: rgb(255, 0, 0); } }
        }
        div.t1, div.t2, div.t3, div.t4 { color: rgb(0, 0, 255); }
    "#;
    for cls in ["t1", "t2", "t3", "t4"] {
        let tr = resolve_doc(
            css,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &Inherited::root(&env),
            None,
            &env,
        );
        assert_eq!(
            tr.computed_value("color"),
            "rgb(255, 0, 0)",
            "nested `:not(&)` under pseudo-element for `.{cls}` must retain intermediate specificity"
        );
    }

    // 嵌套 `@layer` 块（具名、匿名、混排无层、嵌套子层）与被忽略的嵌套声明式 `@layer`。
    let layer_css = r#"
        @layer a, b;
        .nl1 {
            @layer b { color: rgb(4, 5, 6); }
            @layer a { color: rgb(1, 2, 3); }
        }
        .nl2 {
            @layer a { color: rgb(1, 2, 3); }
            color: rgb(9, 9, 9);
        }
        .nl3 {
            @layer { color: rgb(7, 8, 9); }
        }
        @layer outer {
            .nl4 {
                @layer inner2 { color: rgb(20, 20, 20); }
                @layer inner1 { color: rgb(10, 10, 10); }
            }
        }
    "#;
    for (cls, expected) in [
        ("nl1", "rgb(4, 5, 6)"),
        ("nl2", "rgb(9, 9, 9)"),
        ("nl3", "rgb(7, 8, 9)"),
        ("nl4", "rgb(10, 10, 10)"),
    ] {
        let tr = resolve_doc(
            layer_css,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &Inherited::root(&env),
            None,
            &env,
        );
        assert_eq!(
            tr.computed_value("color"),
            expected,
            "nested @layer `.{cls}`"
        );
    }
}

#[test]
fn font_shorthand_cyclic_property_is_fully_atomic_across_all_longhands() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --em { syntax: "<length>"; inherits: false; initial-value: 10px; }
        @property --lh { syntax: "<length>"; inherits: false; initial-value: 12px; }
        .parent { font-size: 20px; line-height: 25px; font-weight: 400; font-family: serif; }
        .c1 { --em: 2em; font: bold var(--em)/2 sans-serif; }
        .c2 { --lh: 2lh; font: bold 30px/var(--lh) sans-serif; }
        .c3 { --em: 2em; --lh: 2lh; font: bold var(--em)/var(--lh) sans-serif; }
        .c4 { font-weight: 900; --em: 2em; font: bold var(--em)/2 sans-serif; }
        .c5 { --w: var(--w2); --w2: bold; --em: 2em; font: var(--w) var(--em)/2 sans-serif; }
        .c6 { --lh: 2lh; font: bold 30px/var(--lh) sans-serif; font-size: 40px; }
        .c7 { --em: 2em; font: bold var(--em) sans-serif; }
    "#;
    let p = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("parent")),
        &Inherited::root(&env),
        None,
        &env,
    );
    let from_p = Inherited::from_parent(&p.style);
    for cls in ["c1", "c2", "c3", "c4", "c5", "c7"] {
        let tr = resolve_doc(
            css,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            &from_p,
            Some(&p.style),
            &env,
        );
        assert_eq!(tr.computed_value("font-size"), "20px", "{cls} font-size");
        assert_eq!(
            tr.computed_value("line-height"),
            "25px",
            "{cls} line-height"
        );
        assert_eq!(tr.computed_value("font-weight"), "400", "{cls} font-weight");
        assert_eq!(
            tr.computed_value("font-family"),
            "serif",
            "{cls} font-family"
        );
    }
    let c3 = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("c3")),
        &from_p,
        Some(&p.style),
        &env,
    );
    assert_eq!(c3.computed_value("--em"), "10px");
    assert_eq!(c3.computed_value("--lh"), "12px");

    // 兄弟非循环变量 `--w` 绝不被误判为成环包装变量。
    let c5 = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("c5")),
        &from_p,
        Some(&p.style),
        &env,
    );
    assert_eq!(c5.computed_value("--w").trim(), "bold");

    // 后续独立 `font-size: 40px` 胜过简写，但简写赢得的 `line-height`/`font-weight`/`font-family` 仍原子失效。
    let c6 = resolve_doc(
        css,
        &Facts::standalone(NodeFacts::new("div").with_class("c6")),
        &from_p,
        Some(&p.style),
        &env,
    );
    assert_eq!(c6.computed_value("font-size"), "40px");
    assert_eq!(c6.computed_value("line-height"), "25px");
    assert_eq!(c6.computed_value("font-weight"), "400");
    assert_eq!(c6.computed_value("font-family"), "serif");
}

#[test]
fn container_boolean_features_container_em_lh_animation_auto_and_media_bools() {
    // 1. `@container` 内 `em`/`lh` 使用查询容器字号/行高（含直接子节点、隔代孙节点与具名外层容器），
    //    同时 `rem` 保持遵循 ADR-0075 初始根字号语义。
    let env_cur = Environment {
        capability: CapabilityMatrix::CURRENT,
        ..Environment::default()
    };
    let cq_cur_css = r#"
        .c { container-type: inline-size; font-size: 20px; line-height: 32px; }
        .mid { font-size: 10px; line-height: 12px; }
        @container (min-width: 10em) { .x { color: rgb(1, 2, 3); } }
        @container (min-width: 9em) { .x { background-color: rgb(4, 5, 6); } }
        @container (min-width: 11rem) { .x { z-index: 9; } }
    "#;
    let sheet = CompiledSheet::parse_css(cq_cur_css, CapabilityMatrix::CURRENT).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let c = tree
        .add_node(None, NodeFacts::new("div").with_class("c"))
        .unwrap();
    let mid = tree
        .add_node(Some(c), NodeFacts::new("div").with_class("mid"))
        .unwrap();
    let x_direct = tree
        .add_node(Some(c), NodeFacts::new("div").with_class("x"))
        .unwrap();
    let x_grand = tree
        .add_node(Some(mid), NodeFacts::new("div").with_class("x"))
        .unwrap();

    let parent_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::new(tree.clone()), c),
        &Inherited::root(&env_cur),
        None,
        &env_cur,
    )
    .unwrap();
    tree.node_mut(c).unwrap().container_type = super::facts::ContainerTypeFact::InlineSize;
    tree.node_mut(c).unwrap().container_size = Some((FixedPx::from_px_i32(180), FixedPx::ZERO));
    let tree_arc = Arc::new(tree);

    let direct_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), x_direct),
        &Inherited::from_parent(&parent_style),
        Some(&parent_style),
        &env_cur,
    )
    .unwrap();
    // 10em = 200px > 180px (false), 9em = 180px (true), 11rem = 176px (true)。
    assert_eq!(direct_tr.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(direct_tr.computed_value("background-color"), "rgb(4, 5, 6)");
    assert_eq!(direct_tr.computed_value("z-index"), "9");

    let mid_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), mid),
        &Inherited::from_parent(&parent_style),
        Some(&parent_style),
        &env_cur,
    )
    .unwrap();
    let grand_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree_arc), x_grand),
        &Inherited::from_parent(&mid_style),
        Some(&mid_style),
        &env_cur,
    )
    .unwrap();
    assert_eq!(grand_tr.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(grand_tr.computed_value("background-color"), "rgb(4, 5, 6)");
    assert_eq!(grand_tr.computed_value("z-index"), "9");

    // `FULL_CASCADE` 下的 `lh` 容器单位同样取查询容器的行高（32px）而非中间节点（12px）或根默认。
    let env_fc_cq = Environment::full_cascade();
    let cq_lh_css = r#"
        .c { container-type: inline-size; font-size: 20px; line-height: 32px; }
        .mid { font-size: 10px; line-height: 12px; }
        @container (min-width: 6lh) { .x { outline-color: rgb(7, 8, 9); } }
        @container (min-width: 5lh) { .x { text-decoration-color: rgb(10, 11, 12); } }
    "#;
    let lh_sheet = CompiledSheet::parse_css(cq_lh_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let lh_layers = StyleLayers {
        utilities: &[&lh_sheet],
        ..StyleLayers::EMPTY
    };
    let lh_parent = Resolve::resolve_layers(
        &lh_layers,
        &Facts::in_tree(Arc::clone(&tree_arc), c),
        &Inherited::root(&env_fc_cq),
        None,
        &env_fc_cq,
    )
    .unwrap();
    let lh_mid = Resolve::resolve_layers(
        &lh_layers,
        &Facts::in_tree(Arc::clone(&tree_arc), mid),
        &Inherited::from_parent(&lh_parent),
        Some(&lh_parent),
        &env_fc_cq,
    )
    .unwrap();
    let lh_grand = Resolve::resolve_layers_with_trace(
        &lh_layers,
        &Facts::in_tree(tree_arc, x_grand),
        &Inherited::from_parent(&lh_mid),
        Some(&lh_mid),
        &env_fc_cq,
    )
    .unwrap();
    assert_eq!(lh_grand.computed_value("outline-color"), "rgb(0, 0, 0)");
    assert_eq!(
        lh_grand.computed_value("text-decoration-color"),
        "rgb(10, 11, 12)"
    );

    // 2. 布尔 `@container` 尺寸特性（`FullCascade` 支持，`CURRENT` 拒绝）。
    let env_full = Environment::full_cascade();
    let bool_cq = r#"
        @container (width) { .t { z-index: 1; } }
        @container not (width) { .t { z-index: 2; } }
        @container (height) { .t { order: 1; } }
        @container not (height) { .t { order: 2; } }
        @container (aspect-ratio) { .t { opacity: 0.5; } }
        @container (orientation) { .t { flex-grow: 3; } }
    "#;
    assert!(
        CompiledSheet::parse_css(
            "@container (width) { .a { color: red; } }",
            CapabilityMatrix::CURRENT
        )
        .is_err()
    );
    let bool_sheet = CompiledSheet::parse_css(bool_cq, CapabilityMatrix::FULL_CASCADE).unwrap();
    let bool_layers = StyleLayers {
        utilities: &[&bool_sheet],
        ..StyleLayers::EMPTY
    };
    let eval_box = |ct: super::facts::ContainerTypeFact, w: i32, h: i32| {
        let mut t = ElementTree::new();
        let p = t
            .add_node(
                None,
                NodeFacts::new("div").with_container(
                    ct,
                    vec![],
                    Some((FixedPx::from_px_i32(w), FixedPx::from_px_i32(h))),
                ),
            )
            .unwrap();
        let ch = t
            .add_node(Some(p), NodeFacts::new("div").with_class("t"))
            .unwrap();
        Resolve::resolve_layers_with_trace(
            &bool_layers,
            &Facts::in_tree(Arc::new(t), ch),
            &Inherited::root(&env_full),
            None,
            &env_full,
        )
        .unwrap()
    };
    // `inline-size` 容器：`(width)` = true，`(height)` 与 `not (height)` 均为 Unknown -> false。
    let r_inline = eval_box(super::facts::ContainerTypeFact::InlineSize, 200, 100);
    assert_eq!(r_inline.computed_value("z-index"), "1");
    assert_eq!(r_inline.computed_value("order"), "0");
    assert_eq!(r_inline.computed_value("opacity"), "1");
    assert_eq!(r_inline.computed_value("flex-grow"), "0");
    // `size` 容器 `0x100`：`not (width)` = true，`(height)` = true，`(aspect-ratio)` / `(orientation)` = true。
    let r_size_zero_w = eval_box(super::facts::ContainerTypeFact::Size, 0, 100);
    assert_eq!(r_size_zero_w.computed_value("z-index"), "2");
    assert_eq!(r_size_zero_w.computed_value("order"), "1");
    assert_eq!(r_size_zero_w.computed_value("opacity"), "0.5");
    assert_eq!(r_size_zero_w.computed_value("flex-grow"), "3");

    // 3. `animation-duration: auto`、`animation: auto <name>` 与布尔 `@media (color)`/`(monochrome)`/`(grid)`。
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(animation-duration: auto)"),
        Ok(true)
    );
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(animation: auto slidein)"),
        Ok(true)
    );
    assert_eq!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(animation: 2s auto slidein)"),
        Ok(false)
    );
    let anim_media_css = r#"
        .a { animation: auto 1s slidein; }
        .b { animation-duration: auto, 2s; }
        @media (color) { .a { z-index: 3; } }
        @media not (monochrome) { .a { order: 4; } }
        @media (grid) { .a { opacity: 0.25; } }
    "#;
    let tr_a = resolve_doc(
        anim_media_css,
        &Facts::standalone(NodeFacts::new("div").with_class("a")),
        &Inherited::root(&env_full),
        None,
        &env_full,
    );
    assert_eq!(tr_a.computed_value("animation-duration"), "0s");
    assert_eq!(tr_a.computed_value("animation-delay"), "1s");
    assert_eq!(tr_a.computed_value("animation-name"), "slidein");
    assert_eq!(tr_a.computed_value("z-index"), "3");
    assert_eq!(tr_a.computed_value("order"), "4");
    assert_eq!(tr_a.computed_value("opacity"), "1");
    let tr_b = resolve_doc(
        anim_media_css,
        &Facts::standalone(NodeFacts::new("div").with_class("b")),
        &Inherited::root(&env_full),
        None,
        &env_full,
    );
    assert_eq!(tr_b.computed_value("animation-duration"), "0s, 2s");
}
