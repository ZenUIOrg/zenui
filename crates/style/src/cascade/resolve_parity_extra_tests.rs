use std::sync::Arc;

use super::capability::CapabilityMatrix;
use super::facts::{ElementTree, Environment, Facts, NodeFacts, ResolveError, ThemeVars};
use super::sheet::{CompiledSheet, StyleLayers};
use super::{Inherited, Resolve, ResolveTrace};

fn resolve_css_default(css: &str, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
        .unwrap_or_else(|e| panic!("failed to parse `{css}`: {e}"));
    let sheets = [&sheet];
    let layers = StyleLayers {
        components: &sheets,
        ..StyleLayers::default()
    };
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(env), None, env).unwrap()
}

#[test]
fn color_mix_zero_alpha_and_grouped_none_conversions_match_chrome() {
    let env = Environment::full_cascade();
    let tr = resolve_css_default(
        ".box {
           background-color: color-mix(in srgb, rgb(255 0 0 / 0), rgb(0 0 255 / 0));
           color: rgb(from color-mix(in srgb, rgb(255 0 0 / 0), rgb(0 0 255 / 0)) r g b / 1);
           border-top-color: color-mix(in oklch, oklch(0.7 0.2 120 / 0%), oklch(0.3 0.1 240 / 0%));
           border-right-color: color-mix(in oklch longer hue, oklch(0.7 0.2 120 / 0%), oklch(0.3 0.1 240 / 0%));
           border-bottom-color: color-mix(in srgb, color(srgb 1 0 0 / 0), color(srgb 0 0 1 / none));
           border-left-color: color-mix(in srgb, color(srgb 1 0 0 / none), color(srgb 0 0 1 / none));
           outline-color: color-mix(in srgb, red 0%, blue 0%);
         }",
        &env,
    );
    assert_eq!(
        tr.computed_value("background-color"),
        "color(srgb 0 0 0 / 0)"
    );
    assert_eq!(tr.computed_value("color"), "color(srgb 0 0 0)");
    assert_eq!(tr.computed_value("border-top-color"), "oklch(0 0 180 / 0)");
    assert_eq!(tr.computed_value("border-right-color"), "oklch(0 0 0 / 0)");
    assert_eq!(
        tr.computed_value("border-bottom-color"),
        "color(srgb 0 0 0 / 0)"
    );
    assert_eq!(
        tr.computed_value("border-left-color"),
        "color(srgb 0.5 0 0.5 / none)"
    );
    assert_eq!(
        tr.computed_value("outline-color"),
        "color(srgb 0.5 0 0.5 / 0)"
    );

    // 矩形 <-> 极坐标感知色空间成对 `none` 以及全三通道 `none` 跨空间保留。
    let tr_none = resolve_css_default(
        ".box {
           color: color-mix(in oklch, oklab(0.5 none none), oklch(0.7 0.2 120));
           background-color: oklab(from oklch(0.5 none none) l a b);
           border-top-color: oklch(from oklab(0.5 none none) l c h);
           border-right-color: lab(from oklch(0.5 none none) l a b);
           border-bottom-color: oklch(from lab(50 none none) l c h);
           border-left-color: oklch(from color(srgb none none none) l c h);
           outline-color: color(from color(srgb none none none) display-p3 r g b);
         }",
        &env,
    );
    assert_eq!(tr_none.computed_value("color"), "oklch(0.6 0.2 120)");
    assert_eq!(
        tr_none.computed_value("background-color"),
        "oklab(0.5 none none)"
    );
    assert_eq!(
        tr_none.computed_value("border-top-color"),
        "oklch(0.5 none none)"
    );
    assert!(
        tr_none
            .computed_value("border-right-color")
            .ends_with(" none none)"),
        "expected grouped none in lab(from oklch(0.5 none none)), got {}",
        tr_none.computed_value("border-right-color")
    );
    assert!(
        tr_none
            .computed_value("border-bottom-color")
            .ends_with(" none none)"),
        "expected grouped none in oklch(from lab(50 none none)), got {}",
        tr_none.computed_value("border-bottom-color")
    );
    assert_eq!(
        tr_none.computed_value("border-left-color"),
        "oklch(none none none)"
    );
    assert_eq!(
        tr_none.computed_value("outline-color"),
        "color(display-p3 none none none)"
    );
}

#[test]
fn theme_var_fallback_scc_figure_eight_and_strict_tokens() {
    let mut theme = ThemeVars::new();
    theme.insert("--a", "var(--b, 1px)").unwrap();
    theme.insert("--b", "var(--c, 2px)").unwrap();
    theme.insert("--c", "var(--b, 4px) var(--a, 3px)").unwrap();
    theme.insert("--entry", "var(--b, 18px)").unwrap();
    theme.insert("--ok", "12px").unwrap();
    theme.insert("--dead", "var(--ok, var(--dead))").unwrap();
    theme.insert("--miss", "var(--ghost)").unwrap();
    let theme = Arc::new(theme);

    let env = Environment {
        theme_vars: Arc::clone(&theme),
        strict_theme_tokens: false,
        ..Environment::full_cascade()
    };
    let tr_scc = resolve_css_default(
        ".box {
           --a: unset;
           --entry: unset;
           --dead: unset;
           width: var(--a);
           height: var(--entry);
           min-width: var(--dead);
         }",
        &env,
    );
    assert_eq!(tr_scc.computed_value("width"), "auto");
    assert_eq!(tr_scc.computed_value("height"), "18px");
    assert_eq!(tr_scc.computed_value("min-width"), "12px");

    let strict_env = Environment {
        theme_vars: theme,
        strict_theme_tokens: true,
        ..Environment::full_cascade()
    };
    let sheet = CompiledSheet::parse_css(
        ".box { --miss: unset; width: var(--miss); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let sheets = [&sheet];
    let layers = StyleLayers {
        components: &sheets,
        ..StyleLayers::default()
    };
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let err = Resolve::resolve_layers_with_trace(
        &layers,
        &facts,
        &Inherited::root(&strict_env),
        None,
        &strict_env,
    )
    .expect_err("strict theme token missing cause must propagate");
    assert_eq!(
        err,
        ResolveError::MissingThemeToken {
            name: "--ghost".to_owned()
        }
    );
}

#[test]
fn line_height_exact_infinity_percentage_inheritance_and_six_sig_fig_formatting() {
    let env = Environment::full_cascade();

    // 1. 大无单位 `line-height` 保真至 `1lh` 与子元素继承，不被定点 `FixedFactor` 截断。
    let sheet = CompiledSheet::parse_css(
        ".parent { font-size: 16px; line-height: 3000; width: 1lh; }
         .child { font-size: 20px; width: 1lh; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let sheets = [&sheet];
    let layers = StyleLayers {
        components: &sheets,
        ..StyleLayers::default()
    };
    let parent_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("parent")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(parent_tr.computed_value("line-height"), "48000px");
    assert_eq!(parent_tr.computed_value("width"), "48000px");
    let child_inherited = Inherited::from_parent(&parent_tr.style);
    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("child")),
        &child_inherited,
        Some(&parent_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(child_tr.computed_value("line-height"), "60000px");
    assert_eq!(child_tr.computed_value("width"), "60000px");

    // 2. 无单位 / 百分比 / 像素 `calc(infinity)` 行高夹紧与 `1lh` 契约。
    for (css, expected_lh, expected_w) in [
        (
            ".box { font-size: 16px; line-height: calc(infinity); width: 1lh; }",
            "3.40282e+38px",
            "3.35544e+07px",
        ),
        (
            ".box { font-size: 16px; line-height: calc(infinity * 1%); width: 1lh; }",
            "3.43597e+08px",
            "3.35544e+07px",
        ),
        (
            ".box { font-size: 10px; line-height: calc(infinity * 1%); width: 1lh; }",
            "2.14748e+08px",
            "3.35544e+07px",
        ),
        (
            ".box { font-size: 20px; line-height: calc(infinity * 1%); width: 1lh; }",
            "4.29497e+08px",
            "3.35544e+07px",
        ),
        (
            ".box { font-size: 16px; line-height: calc(infinity * 1px); width: 1lh; }",
            "3.35544e+07px",
            "3.35544e+07px",
        ),
        (
            ".box { font-size: 16px; line-height: calc(-5); width: 1lh; }",
            "0px",
            "0px",
        ),
    ] {
        let tr = resolve_css_default(css, &env);
        assert_eq!(tr.computed_value("line-height"), expected_lh, "{css}");
        assert_eq!(tr.computed_value("width"), expected_w, "{css}");
    }

    // 3. `format_css_number` 六位有效数字（`%.6g`）精度与科学计数法阈值。
    let tr_num = resolve_css_default(
        "@property --n-small { syntax: \"<number>\"; inherits: false; initial-value: 0; }
         @property --n-edge { syntax: \"<number>\"; inherits: false; initial-value: 0; }
         @property --n-dec { syntax: \"<number>\"; inherits: false; initial-value: 0; }
         @property --n-big { syntax: \"<number>\"; inherits: false; initial-value: 0; }
         @property --n-carry { syntax: \"<number>\"; inherits: false; initial-value: 0; }
         @property --n-tiny { syntax: \"<number>\"; inherits: false; initial-value: 0; }
         @property --lp-zero { syntax: \"<length-percentage>\"; inherits: false; initial-value: 0px; }
         @property --lp-keep { syntax: \"<length-percentage>\"; inherits: false; initial-value: 0px; }
         .box {
           flex-grow: calc(1 / 3);
           opacity: calc(1 / 3);
           letter-spacing: calc(1px / 3);
           --n-small: 0.0000123456;
           --n-edge: 0.000123456;
           --n-dec: 0.123456789;
           --n-big: 1234567.89;
           --n-carry: 999999.6;
           --n-tiny: 1e-12;
           --lp-zero: calc(50% + 0px);
           --lp-keep: calc(0% + 10px);
         }",
        &env,
    );
    assert_eq!(tr_num.computed_value("flex-grow"), "0.333333");
    assert_eq!(tr_num.computed_value("opacity"), "0.333333");
    assert_eq!(tr_num.computed_value("letter-spacing"), "0.333333px");
    assert_eq!(tr_num.computed_value("--n-small"), "1.23456e-05");
    assert_eq!(tr_num.computed_value("--n-edge"), "0.000123456");
    assert_eq!(tr_num.computed_value("--n-dec"), "0.123457");
    assert_eq!(tr_num.computed_value("--n-big"), "1.23457e+06");
    assert_eq!(tr_num.computed_value("--n-carry"), "1e+06");
    assert_eq!(tr_num.computed_value("--n-tiny"), "1e-12");
    assert_eq!(tr_num.computed_value("--lp-zero"), "50%");
    assert_eq!(tr_num.computed_value("--lp-keep"), "calc(0% + 10px)");
}

#[test]
fn image_set_calc_percent_gating_rotate_filter_overflow_color_scheme_and_logical_computed_value() {
    let env = Environment::full_cascade();

    // 1. `image-set()` 在 `background-image` / `list-style-image` / `mask-image` 的计算值规范折叠。
    let tr_img = resolve_css_default(
        ".box {
           background-image: image-set(url(\"a.png\") calc(96dpi / 2)), image-set(url(\"b.png\") calc(-1dppx)), image-set(url(\"c.png\") calc(infinity * 1dppx)), image-set(\"d.png\" type(\"image/png\") 96dpi), image-set(linear-gradient(red, blue) 2x), image-set(url(\"e.png\"));
           list-style-image: image-set(url(\"li.png\") calc(96dpi * 2));
           mask-image: image-set(url(\"m.png\") 96dpi);
           color-scheme: only light dark;
         }",
        &env,
    );
    assert_eq!(
        tr_img.computed_value("background-image"),
        "image-set(url(\"a.png\") 0.5dppx), image-set(url(\"b.png\") 0dppx), image-set(url(\"c.png\") 1.79769e+308dppx), image-set(url(\"d.png\") 1dppx type(\"image/png\")), image-set(linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255)) 2dppx), image-set(url(\"e.png\") 1dppx)"
    );
    assert_eq!(
        tr_img.computed_value("list-style-image"),
        "image-set(url(\"li.png\") 2dppx)"
    );
    assert_eq!(
        tr_img.computed_value("mask-image"),
        "image-set(url(\"m.png\") 1dppx)"
    );
    assert_eq!(tr_img.computed_value("color-scheme"), "light dark only");

    // 2. 非百分比属性与 `@property` 拒绝含 `%` 的 `calc()`，而 `<length-percentage>`/`<number>`/`<integer>` 仍放行。
    for bad in [
        "(border-top-width: calc(1px * (10% / 5%)))",
        "(rotate: calc(45deg * (10% / 5%)))",
        "(transition-duration: calc(1s * (10% / 5%)))",
        "(z-index: calc(10% / 5%))",
        "(background-image: image-set(url(\"a.png\") calc(1dppx * (10% / 5%))))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "expected `{bad}` to be rejected"
        );
    }
    for ok in [
        "(width: calc(1px * (10% / 5%)))",
        "(flex-grow: calc(10% / 5%))",
        "(order: calc(10% / 5%))",
        "(grid-column-start: calc(10% / 5%))",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(ok)
                .unwrap(),
            "expected `{ok}` to be accepted"
        );
    }
    let tr_pct_prop = resolve_css_default(
        "@property --l-bad { syntax: \"<length>\"; inherits: false; initial-value: calc(1px * (10% / 5%)); }
         @property --a-bad { syntax: \"<angle>\"; inherits: false; initial-value: calc(45deg * (10% / 5%)); }
         @property --t-bad { syntax: \"<time>\"; inherits: false; initial-value: calc(1s * (10% / 5%)); }
         @property --r-bad { syntax: \"<resolution>\"; inherits: false; initial-value: calc(1dppx * (10% / 5%)); }
         @property --l-ok { syntax: \"<length>\"; inherits: false; initial-value: 1px; }
         @property --lp-ok { syntax: \"<length-percentage>\"; inherits: false; initial-value: calc(1px * (10% / 5%)); }
         .box { --l-ok: calc(1px * (10% / 5%)); }",
        &env,
    );
    assert_eq!(tr_pct_prop.computed_value("--l-bad"), "");
    assert_eq!(tr_pct_prop.computed_value("--a-bad"), "");
    assert_eq!(tr_pct_prop.computed_value("--t-bad"), "");
    assert_eq!(tr_pct_prop.computed_value("--r-bad"), "");
    assert_eq!(tr_pct_prop.computed_value("--l-ok"), "1px");
    assert_eq!(tr_pct_prop.computed_value("--lp-ok"), "2px");

    // 3. `rotate` 交换律顺序与轴对齐三维向量规范化（含负轴角度翻号）。
    for (input, expected) in [
        ("45deg x", "x 45deg"),
        ("45deg y", "y 45deg"),
        ("45deg z", "45deg"),
        ("45deg 1 0 0", "x 45deg"),
        ("-2 0 0 45deg", "x -45deg"),
        ("0 -1 0 30deg", "y -30deg"),
        ("0 0 -1 45deg", "-45deg"),
        ("0 0 -1 0deg", "0deg"),
        ("0 0 0 45deg", "0 0 0 45deg"),
        ("45deg 1 2 3", "1 2 3 45deg"),
    ] {
        let tr = resolve_css_default(&format!(".box {{ rotate: {input}; }}"), &env);
        assert_eq!(tr.computed_value("rotate"), expected, "rotate: {input}");
    }

    // 4. `filter` / `backdrop-filter` 在 `{grayscale, invert, opacity, sepia}` 夹紧至 `[0, 1]`。
    let tr_flt = resolve_css_default(
        ".box {
           filter: grayscale(2) invert(200%) opacity(calc(infinity)) sepia(1.5);
           backdrop-filter: brightness(calc(infinity)) contrast(200%) saturate(3) grayscale(calc(-1));
         }",
        &env,
    );
    assert_eq!(
        tr_flt.computed_value("filter"),
        "grayscale(1) invert(1) opacity(1) sepia(1)"
    );
    assert_eq!(
        tr_flt.computed_value("backdrop-filter"),
        "brightness(1.79769e+308) contrast(2) saturate(3) grayscale(0)"
    );

    // 5. `overflow` `visible -> auto` 配对规范化，且 `clip` 绝不转为 `hidden`。
    for (css, ex, ey) in [
        (".box { overflow: visible auto; }", "auto", "auto"),
        (".box { overflow: visible hidden; }", "auto", "hidden"),
        (".box { overflow: scroll visible; }", "scroll", "auto"),
        (".box { overflow-y: auto; }", "auto", "auto"),
        (".box { overflow: visible clip; }", "visible", "clip"),
        (".box { overflow: clip hidden; }", "clip", "hidden"),
        (".box { overflow: clip auto; }", "clip", "auto"),
    ] {
        let tr = resolve_css_default(css, &env);
        assert_eq!(tr.computed_value("overflow-x"), ex, "{css}");
        assert_eq!(tr.computed_value("overflow-y"), ey, "{css}");
    }

    // 6. 逻辑长手在 `computed_value` 中按 `direction` 重定向到物理槽位。
    let tr_log = resolve_css_default(
        ".box { direction: rtl; inline-size: 120px; block-size: 40px; margin-inline-start: 10px; overflow-inline: hidden; }",
        &env,
    );
    assert_eq!(tr_log.computed_value("inline-size"), "120px");
    assert_eq!(tr_log.computed_value("block-size"), "40px");
    assert_eq!(tr_log.computed_value("margin-inline-start"), "10px");
    assert_eq!(tr_log.computed_value("margin-right"), "10px");
    assert_eq!(tr_log.computed_value("overflow-inline"), "hidden");
    assert_eq!(tr_log.computed_value("overflow-block"), "auto");
}

#[test]
fn root_child_position_pseudos_and_html_case_insensitive_attributes_match_chrome() {
    let env = Environment::full_cascade();

    // 1. 树根节点（无父元素）命中 `:first-child`/`:last-child`/`:only-child`/`:nth-child(1)` 及 `*-of-type`。
    let mut tree = ElementTree::new();
    let root = tree.add_node(None, NodeFacts::new("html"));
    let tree = Arc::new(tree);
    let sheet = CompiledSheet::parse_css(
        "html:first-child { z-index: 1; }
         html:last-child { order: 2; }
         html:only-child { flex-grow: 3; }
         html:nth-child(1) { flex-shrink: 4; }
         html:first-of-type { opacity: 0.5; }
         html:only-of-type { tab-size: 6; }
         html:nth-of-type(1) { margin-top: 5px; }
         html:nth-child(1 of html) { padding-top: 7px; }
         html:nth-child(2) { z-index: 99; }
         html:nth-child(1 of .missing) { order: 99; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let sheets = [&sheet];
    let layers = StyleLayers {
        components: &sheets,
        ..StyleLayers::default()
    };
    let tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, root),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr.computed_value("z-index"), "1");
    assert_eq!(tr.computed_value("order"), "2");
    assert_eq!(tr.computed_value("flex-grow"), "3");
    assert_eq!(tr.computed_value("flex-shrink"), "4");
    assert_eq!(tr.computed_value("opacity"), "0.5");
    assert_eq!(tr.computed_value("tab-size"), "6");
    assert_eq!(tr.computed_value("margin-top"), "5px");
    assert_eq!(tr.computed_value("padding-top"), "7px");

    // 2. HTML 默认大小写不敏感属性表（`type` 等）与显式 `s` / 非表属性（`data-*`）区分大小写。
    let attr_sheet = CompiledSheet::parse_css(
        "input[type=\"TEXT\"] { z-index: 10; }
         input[type=\"TEXT\" s] { z-index: 20; }
         input[data-mode=\"dark\"] { order: 30; }
         input[data-mode=\"dark\" i] { order: 40; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let attr_sheets = [&attr_sheet];
    let attr_layers = StyleLayers {
        components: &attr_sheets,
        ..StyleLayers::default()
    };
    let input = Facts::standalone(
        NodeFacts::new("input")
            .with_attr("type", "text")
            .with_attr("data-mode", "Dark"),
    );
    let tr_attr = Resolve::resolve_layers_with_trace(
        &attr_layers,
        &input,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_attr.computed_value("z-index"), "10");
    assert_eq!(tr_attr.computed_value("order"), "40");
}
