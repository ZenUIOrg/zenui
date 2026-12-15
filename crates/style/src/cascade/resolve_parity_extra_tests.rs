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
    let root = tree.add_node(None, NodeFacts::new("html")).unwrap();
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

#[test]
fn math_exact_trig_poles_log_pow_and_percent_simplification() {
    let env = Environment::full_cascade();
    let tr = resolve_css_default(
        ".box {
           opacity: calc(cos(90deg) + sin(180deg));
           flex-grow: calc(log(1000, 10));
           flex-shrink: calc(pow(NaN, 0));
           tab-size: calc(pow(1, infinity));
           column-gap: calc(tan(90deg) * 1px);
           row-gap: calc(tan(270deg) * 1px);
           margin-top: calc(tan(-90deg) * 1px);
           margin-right: calc(tan(0.75turn) * 1px);
           margin-bottom: calc(tan(300grad) * 1px);
           letter-spacing: calc(pow(-1, infinity) * 1px);
           text-indent: calc(pow(-1, infinity) * 1px);
           word-spacing: calc(hypot(infinity, NaN) * 1px);
           width: calc(-50% + 0px);
           margin-left: calc(0% + 10px);
           max-width: calc(infinity * 1%);
         }",
        &env,
    );
    assert_eq!(tr.computed_value("opacity"), "0");
    assert_eq!(tr.computed_value("flex-grow"), "3");
    assert_eq!(tr.computed_value("flex-shrink"), "0");
    assert_eq!(tr.computed_value("tab-size"), "0");
    assert_eq!(tr.computed_value("column-gap"), "3.35544e+07px");
    assert_eq!(tr.computed_value("row-gap"), "0px");
    assert_eq!(tr.computed_value("margin-top"), "-3.35544e+07px");
    assert_eq!(tr.computed_value("margin-right"), "-3.35544e+07px");
    assert_eq!(tr.computed_value("margin-bottom"), "-3.35544e+07px");
    assert_eq!(tr.computed_value("letter-spacing"), "normal");
    assert_eq!(tr.computed_value("text-indent"), "0px");
    assert_eq!(tr.computed_value("word-spacing"), "0px");
    assert_eq!(tr.computed_value("width"), "0%");
    assert_eq!(tr.computed_value("margin-left"), "calc(0% + 10px)");
    assert_eq!(tr.computed_value("max-width"), "3.40282e+38%");

    // 继承超大百分比 `calc(infinity * 1%)` 经 `PercentExact` 保持无损往返。
    let child_sheet = CompiledSheet::parse_css(
        ".child { max-width: inherit; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let sheets = [&child_sheet];
    let layers = StyleLayers {
        components: &sheets,
        ..StyleLayers::default()
    };
    let child_parent = Inherited::from_parent(&tr.style);
    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("child")),
        &child_parent,
        Some(&tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(child_tr.computed_value("max-width"), "3.40282e+38%");
}

#[test]
fn theme_var_dag_scale_property_semantics_and_ancestor_shadowing() {
    // 1. 3,000 节点主题链在 `--entry: unset` 与直接引用下按线性复杂度求值为 `"1px"`。
    let mut big_theme = ThemeVars::new();
    big_theme.insert("--v0", "1px").unwrap();
    for i in 1..3_000 {
        let name = format!("--v{i}");
        let val = format!("var(--v{})", i - 1);
        big_theme.insert(&name, &val).unwrap();
    }
    big_theme.insert("--entry", "var(--v2999)").unwrap();
    let big_env = Environment {
        theme_vars: Arc::new(big_theme),
        ..Environment::full_cascade()
    };
    let tr_unset = resolve_css_default(".box { --entry: unset; width: var(--entry); }", &big_env);
    assert_eq!(tr_unset.computed_value("width"), "1px");
    let tr_direct = resolve_css_default(".box { width: var(--entry); }", &big_env);
    assert_eq!(tr_direct.computed_value("width"), "1px");

    // 2. `@property` `inherits: false`、非法类型与环回退 `initial-value`：直接路径与 `unset` 路径严格一致。
    let mut prop_theme = ThemeVars::new();
    prop_theme.insert("--non-inherited", "20px").unwrap();
    prop_theme
        .insert("--via-non-inherited", "var(--non-inherited)")
        .unwrap();
    prop_theme.insert("--bad-color", "not-a-color").unwrap();
    prop_theme.insert("--cyc-a", "var(--cyc-b)").unwrap();
    prop_theme.insert("--cyc-b", "var(--cyc-a)").unwrap();
    let prop_env = Environment {
        theme_vars: Arc::new(prop_theme),
        ..Environment::full_cascade()
    };
    let prop_css = "
        @property --non-inherited { syntax: \"<length>\"; inherits: false; initial-value: 5px; }
        @property --bad-color { syntax: \"<color>\"; inherits: true; initial-value: rgb(0, 128, 0); }
        @property --cyc-a { syntax: \"<length>\"; inherits: true; initial-value: 9px; }
        @property --cyc-b { syntax: \"<length>\"; inherits: true; initial-value: 11px; }
        .direct {
            width: var(--via-non-inherited);
            min-width: var(--non-inherited);
            color: var(--bad-color);
            height: var(--cyc-a);
        }
        .unset {
            --via-non-inherited: unset;
            --non-inherited: unset;
            --bad-color: unset;
            --cyc-a: unset;
            width: var(--via-non-inherited);
            min-width: var(--non-inherited);
            color: var(--bad-color);
            height: var(--cyc-a);
        }
    ";
    let prop_sheet = CompiledSheet::parse_css(prop_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let prop_sheets = [&prop_sheet];
    let prop_layers = StyleLayers {
        components: &prop_sheets,
        ..StyleLayers::default()
    };
    let d_tr = Resolve::resolve_layers_with_trace(
        &prop_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("direct")),
        &Inherited::root(&prop_env),
        None,
        &prop_env,
    )
    .unwrap();
    let u_tr = Resolve::resolve_layers_with_trace(
        &prop_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("unset")),
        &Inherited::root(&prop_env),
        None,
        &prop_env,
    )
    .unwrap();
    assert_eq!(d_tr.computed_value("width"), "20px");
    assert_eq!(u_tr.computed_value("width"), "20px");
    assert_eq!(d_tr.computed_value("min-width"), "5px");
    assert_eq!(u_tr.computed_value("min-width"), "5px");
    assert_eq!(d_tr.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(u_tr.computed_value("color"), "rgb(0, 128, 0)");
    assert_eq!(d_tr.computed_value("height"), "9px");
    assert_eq!(u_tr.computed_value("height"), "9px");

    // 3. 祖先覆盖 `--b: 2px` 不篡改主题层 `--a: var(--b)`；同元素覆盖 `--b: 8px` 在直接与 `unset` 路径一致。
    let mut shadow_theme = ThemeVars::new();
    shadow_theme.insert("--b", "1px").unwrap();
    shadow_theme.insert("--a", "var(--b)").unwrap();
    shadow_theme
        .insert("--sum", "calc(var(--b) + 4px)")
        .unwrap();
    let shadow_env = Environment {
        theme_vars: Arc::new(shadow_theme),
        ..Environment::full_cascade()
    };
    let shadow_sheet = CompiledSheet::parse_css(
        ".parent { --b: 2px; }
         .child { width: var(--a); }
         .same-direct { --b: 8px; width: var(--sum); }
         .same-unset { --b: 8px; --sum: unset; width: var(--sum); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let shadow_sheets = [&shadow_sheet];
    let shadow_layers = StyleLayers {
        components: &shadow_sheets,
        ..StyleLayers::default()
    };
    let parent_tr = Resolve::resolve_layers_with_trace(
        &shadow_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("parent")),
        &Inherited::root(&shadow_env),
        None,
        &shadow_env,
    )
    .unwrap();
    let child_tr = Resolve::resolve_layers_with_trace(
        &shadow_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("child")),
        &Inherited::from_parent(&parent_tr.style),
        None,
        &shadow_env,
    )
    .unwrap();
    assert_eq!(child_tr.computed_value("width"), "1px");

    let same_direct = Resolve::resolve_layers_with_trace(
        &shadow_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("same-direct")),
        &Inherited::root(&shadow_env),
        None,
        &shadow_env,
    )
    .unwrap();
    let same_unset = Resolve::resolve_layers_with_trace(
        &shadow_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("same-unset")),
        &Inherited::root(&shadow_env),
        None,
        &shadow_env,
    )
    .unwrap();
    assert_eq!(same_direct.computed_value("width"), "5px");
    assert_eq!(same_unset.computed_value("width"), "5px");
}

#[test]
fn transform_line_height_unbacked_inherit_and_cursor_validation() {
    use super::computed::ComputedStyle;
    use super::types::FixedDeg;

    let env = Environment::full_cascade();

    // 1. `rotate` / `scale` / `translate`：NaN 轴归一、负 Z 轴翻号、小分量保真与 3D `inherit`。
    let tf_sheet = CompiledSheet::parse_css(
        ".rot-nan { rotate: calc(NaN) 0 1 45deg; }
         .rot-negz { rotate: 0 0 -1 45deg; }
         .rot-x { rotate: x 45deg; }
         .scale-tiny { scale: 0.0000001 0.0000002; }
         .tf-3d { scale: 2 3 4; translate: 10px 20px 30px; rotate: x 30deg; }
         .child { rotate: inherit; scale: inherit; translate: inherit; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tf_sheets = [&tf_sheet];
    let tf_layers = StyleLayers {
        components: &tf_sheets,
        ..StyleLayers::default()
    };
    let resolve_cls = |cls: &str, parent: &Inherited, parent_style: Option<&ComputedStyle>| {
        Resolve::resolve_layers_with_trace(
            &tf_layers,
            &Facts::standalone(NodeFacts::new("div").with_class(cls)),
            parent,
            parent_style,
            &env,
        )
        .unwrap()
    };
    let root_inherited = Inherited::root(&env);
    assert_eq!(
        resolve_cls("rot-nan", &root_inherited, None).computed_value("rotate"),
        "45deg"
    );
    let negz = resolve_cls("rot-negz", &root_inherited, None);
    assert_eq!(negz.computed_value("rotate"), "-45deg");
    assert_eq!(
        negz.style.effects.as_ref().and_then(|e| e.rotate),
        Some(FixedDeg::from_f64_deg(-45.0))
    );
    let negz_child = resolve_cls(
        "child",
        &Inherited::from_parent(&negz.style),
        Some(&negz.style),
    );
    assert_eq!(negz_child.computed_value("rotate"), "-45deg");

    let rotx = resolve_cls("rot-x", &root_inherited, None);
    assert_eq!(rotx.computed_value("rotate"), "x 45deg");
    let rotx_child = resolve_cls(
        "child",
        &Inherited::from_parent(&rotx.style),
        Some(&rotx.style),
    );
    assert_eq!(rotx_child.computed_value("rotate"), "x 45deg");

    assert_eq!(
        resolve_cls("scale-tiny", &root_inherited, None).computed_value("scale"),
        "1e-07 2e-07"
    );
    let tf3d = resolve_cls("tf-3d", &root_inherited, None);
    let tf3d_child = resolve_cls(
        "child",
        &Inherited::from_parent(&tf3d.style),
        Some(&tf3d.style),
    );
    assert_eq!(tf3d_child.computed_value("scale"), "2 3 4");
    assert_eq!(tf3d_child.computed_value("translate"), "10px 20px 30px");
    assert_eq!(tf3d_child.computed_value("rotate"), "x 30deg");

    // 2. `line-height` 精确根行高 `rlh`、超大无单位倍数继承、与 `font-size: 0px` 百分比 `calc`。
    let lh_sheet = CompiledSheet::parse_css(
        ".root-inf { line-height: calc(infinity * 1%); }
         .rlh-child { width: 0.01rlh; }
         .big-num { font-size: 20000px; line-height: 1999; }
         .small-child { font-size: 10px; }
         .zero-fs-pct { font-size: 0px; line-height: calc(10% / 10%); }
         .zero-fs-px { font-size: 0px; line-height: calc(10% / 10% * 20px); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let lh_sheets = [&lh_sheet];
    let lh_layers = StyleLayers {
        components: &lh_sheets,
        ..StyleLayers::default()
    };
    let root_inf = Resolve::resolve_layers_with_trace(
        &lh_layers,
        &Facts::standalone(
            NodeFacts::new("html")
                .with_class("root-inf")
                .with_states(super::facts::PseudoStateFlags::ROOT),
        ),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    let rlh_child = Resolve::resolve_layers_with_trace(
        &lh_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("rlh-child")),
        &Inherited::from_parent(&root_inf.style),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(rlh_child.computed_value("width"), "3.43597e+06px");

    let big_num = Resolve::resolve_layers_with_trace(
        &lh_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("big-num")),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    let small_child = Resolve::resolve_layers_with_trace(
        &lh_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("small-child")),
        &Inherited::from_parent(&big_num.style),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(small_child.computed_value("line-height"), "19990px");

    let zero_fs_pct = Resolve::resolve_layers_with_trace(
        &lh_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("zero-fs-pct")),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(zero_fs_pct.computed_value("line-height"), "0px");
    let zero_fs_px = Resolve::resolve_layers_with_trace(
        &lh_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("zero-fs-px")),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(zero_fs_px.computed_value("line-height"), "20px");

    // 3. 无结构体专用字段的属性隐式/显式继承与宽色域/斜体/多段过渡保真，以及 `cursor` 校验与继承。
    let unbacked_sheet = CompiledSheet::parse_css(
        ".parent {
            list-style-image: url(\"dot.png\");
            caption-side: bottom;
            border-collapse: collapse;
            border-spacing: 4px 8px;
            mask-image: url(\"mask.svg\");
            column-count: 3;
            font-style: oblique 20deg;
            transition-duration: 1s, 2s;
            background-color: oklch(0.7 0.2 120);
            cursor: image-set(\"a.png\" 2x) calc(2 + 2.5) calc(4 + 4.5), pointer;
        }
        .child {
            mask-image: inherit;
            column-count: inherit;
            font-style: inherit;
            transition-duration: inherit;
            background-color: inherit;
        }
        .bad-cursor-1 { cursor: image-set(bogus), pointer; }
        .bad-cursor-2 { cursor: image-set(linear-gradient(red, blue) 1x), pointer; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let ub_sheets = [&unbacked_sheet];
    let ub_layers = StyleLayers {
        components: &ub_sheets,
        ..StyleLayers::default()
    };
    let ub_parent = Resolve::resolve_layers_with_trace(
        &ub_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("parent")),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    let ub_child = Resolve::resolve_layers_with_trace(
        &ub_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("child")),
        &Inherited::from_parent(&ub_parent.style),
        Some(&ub_parent.style),
        &env,
    )
    .unwrap();
    assert_eq!(
        ub_child.computed_value("list-style-image"),
        "url(\"dot.png\")"
    );
    assert_eq!(ub_child.computed_value("caption-side"), "bottom");
    assert_eq!(ub_child.computed_value("border-collapse"), "collapse");
    assert_eq!(ub_child.computed_value("border-spacing"), "4px 8px");
    assert_eq!(ub_child.computed_value("mask-image"), "url(\"mask.svg\")");
    assert_eq!(ub_child.computed_value("column-count"), "3");
    assert_eq!(ub_child.computed_value("font-style"), "oblique 20deg");
    assert_eq!(ub_child.computed_value("transition-duration"), "1s, 2s");
    assert_eq!(
        ub_child.computed_value("background-color"),
        "oklch(0.7 0.2 120)"
    );
    assert_eq!(
        ub_child.computed_value("cursor"),
        "image-set(url(\"a.png\") 2dppx) 4 8, pointer"
    );
    for bad_cls in ["bad-cursor-1", "bad-cursor-2"] {
        let tr = Resolve::resolve_layers_with_trace(
            &ub_layers,
            &Facts::standalone(NodeFacts::new("div").with_class(bad_cls)),
            &root_inherited,
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            tr.computed_value("cursor"),
            "auto",
            "invalid cursor on `.{bad_cls}` must be rejected"
        );
    }
}

#[test]
fn color_precision_gamut_gradients_negative_clamps_lang_host_and_color_scheme() {
    use super::types::ColorRgba;

    let env = Environment::full_cascade();

    // 1. 颜色子通道精度、无损 `ExactColor` 继承与线性 sRGB 钳制色域映射。
    let col_sheet = CompiledSheet::parse_css(
        ".parent { color: color(srgb 1e-8 0 0); }
         .child { color: rgb(from currentColor calc(r * 1000000000) g b); }
         .oklab { color: oklab(0.5 0.00000123456 0); }
         .gamut { color: oklch(0.7 0.4 150); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let col_sheets = [&col_sheet];
    let col_layers = StyleLayers {
        components: &col_sheets,
        ..StyleLayers::default()
    };
    let root_inherited = Inherited::root(&env);
    let col_parent = Resolve::resolve_layers_with_trace(
        &col_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("parent")),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        col_parent.computed_value("color"),
        "color(srgb 1.00000e-8 0 0)"
    );
    let col_child = Resolve::resolve_layers_with_trace(
        &col_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("child")),
        &Inherited::from_parent(&col_parent.style),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(col_child.computed_value("color"), "color(srgb 10 0 0)");
    assert_eq!(col_child.style.text.color, ColorRgba::new(255, 0, 0, 255));

    let oklab_tr = Resolve::resolve_layers_with_trace(
        &col_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("oklab")),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        oklab_tr.computed_value("color"),
        "oklab(0.5 0.00000123456 0)"
    );
    let gamut_tr = Resolve::resolve_layers_with_trace(
        &col_layers,
        &Facts::standalone(NodeFacts::new("div").with_class("gamut")),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(gamut_tr.style.text.color, ColorRgba::new(0, 214, 0, 255));

    // 2. 渐变插值空间省略与规范序、负值钳制、`color-scheme` 大小写保留。
    let fx_tr = resolve_css_default(
        ".box {
           background-image:
             linear-gradient(in oklab, red, blue),
             linear-gradient(in srgb, red, blue),
             linear-gradient(in oklab, oklch(0.7 0.2 120), oklch(0.3 0.1 240)),
             linear-gradient(in oklab to right, red, blue),
             conic-gradient(in oklch shorter hue from 45deg at left, red, blue);
           background-size: calc(-10px) calc(-20%);
           mask-size: calc(-5px) auto;
           column-width: calc(-10px);
           border-spacing: calc(-10px) 5px;
           zoom: calc(-1);
           grid-template-columns: calc(-10px) calc(-50% + 0px) calc(0% + 10px) minmax(calc(-10px), calc(-5px));
           color-scheme: only Light MyCustomScheme;
         }",
        &env,
    );
    assert_eq!(
        fx_tr.computed_value("background-image"),
        "linear-gradient(in oklab, rgb(255, 0, 0), rgb(0, 0, 255)), \
         linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255)), \
         linear-gradient(oklch(0.7 0.2 120), oklch(0.3 0.1 240)), \
         linear-gradient(to right in oklab, rgb(255, 0, 0), rgb(0, 0, 255)), \
         conic-gradient(from 45deg at 0% 50% in oklch, rgb(255, 0, 0), rgb(0, 0, 255))"
    );
    assert_eq!(
        fx_tr.computed_value("background-size"),
        "0px 0%, 0px 0%, 0px 0%, 0px 0%, 0px 0%"
    );
    assert_eq!(fx_tr.computed_value("mask-size"), "0px auto");
    assert_eq!(fx_tr.computed_value("column-width"), "0px");
    assert_eq!(fx_tr.computed_value("border-spacing"), "0px 5px");
    assert_eq!(fx_tr.computed_value("zoom"), "1");
    assert_eq!(
        fx_tr.computed_value("grid-template-columns"),
        "0px 0% calc(0% + 10px) minmax(0px, 0px)"
    );
    assert_eq!(
        fx_tr.computed_value("color-scheme"),
        "light MyCustomScheme only"
    );

    // 3. `:lang(...)` RFC 4647 扩展过滤、祖先继承与 `lang=""` 重置、singleton 阻断，以及 `:host()` / `:host-context()`。
    let mut tree = ElementTree::new();
    let root = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_class("dark")
                .with_attr("lang", "zh-Hans-CN"),
        )
        .unwrap();
    let inherited_child = tree
        .add_node(
            Some(root),
            NodeFacts::new("span")
                .with_class("active")
                .with_states(super::facts::PseudoStateFlags::HOST),
        )
        .unwrap();
    let non_host_child = tree
        .add_node(Some(root), NodeFacts::new("span").with_class("active"))
        .unwrap();
    let reset_child = tree
        .add_node(Some(root), NodeFacts::new("span").with_attr("lang", ""))
        .unwrap();
    let singleton_child = tree
        .add_node(
            Some(root),
            NodeFacts::new("span").with_attr("lang", "en-x-custom-US"),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let match_sheet = CompiledSheet::parse_css(
        "span:lang(\"*-CN\") { z-index: 1; }
         span:lang(zh) { order: 2; }
         span:lang(\"en-*-US\") { flex-grow: 3; }
         :host(.active) { flex-shrink: 4; }
         :host-context(.dark) { tab-size: 5; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let match_sheets = [&match_sheet];
    let match_layers = StyleLayers {
        components: &match_sheets,
        ..StyleLayers::default()
    };

    let tr_inherited = Resolve::resolve_layers_with_trace(
        &match_layers,
        &Facts::in_tree(Arc::clone(&tree), inherited_child),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_inherited.computed_value("z-index"), "1");
    assert_eq!(tr_inherited.computed_value("order"), "2");
    assert_eq!(tr_inherited.computed_value("flex-shrink"), "4");
    assert_eq!(tr_inherited.computed_value("tab-size"), "5");

    let tr_non_host = Resolve::resolve_layers_with_trace(
        &match_layers,
        &Facts::in_tree(Arc::clone(&tree), non_host_child),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_non_host.computed_value("flex-shrink"), "1");
    assert_eq!(tr_non_host.computed_value("tab-size"), "8");

    let tr_reset = Resolve::resolve_layers_with_trace(
        &match_layers,
        &Facts::in_tree(Arc::clone(&tree), reset_child),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_reset.computed_value("z-index"), "auto");
    assert_eq!(tr_reset.computed_value("order"), "0");

    let tr_singleton = Resolve::resolve_layers_with_trace(
        &match_layers,
        &Facts::in_tree(tree, singleton_child),
        &root_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_singleton.computed_value("flex-grow"),
        "0",
        "singleton subtag `x` must stop wildcard matching in `:lang(\"en-*-US\")`"
    );
}

#[test]
fn cursor_non_finite_gradients_values4_color4_mask_pos_dash_match_and_bool_media() {
    let env = Environment::full_cascade();

    // 1. 非有限 `cursor` 热点、`radial-gradient` 负半径钳制与前缀规范序、`in xyz` -> `in xyz-d65`、
    //    `zoom: calc(infinity)`、`border-spacing` 初始值、混合 `px + infinity/NaN * 1%`、
    //    Color 4 alpha 省略阈值、`mask-position` 规范化与 `@property` 精度对齐 Chrome 158。
    let tr = resolve_css_default(
        "@property --pct { syntax: \"<percentage>\"; inherits: true; initial-value: 0%; }
         @property --big-int { syntax: \"<integer>\"; inherits: true; initial-value: 0; }
         @property --fine-time { syntax: \"<time>\"; inherits: true; initial-value: 0s; }
         @property --fine-ang { syntax: \"<angle>\"; inherits: true; initial-value: 0deg; }
         @property --mix-xyz { syntax: \"<color>\"; inherits: true; initial-value: black; }
         .box {
           cursor: url(\"a.png\") calc(infinity) calc(-infinity), pointer;
           background-image:
             radial-gradient(calc(-10px), red, blue),
             radial-gradient(calc(-50%) calc(-20px), red, blue),
             radial-gradient(ellipse farthest-corner at center, red, blue),
             radial-gradient(circle 50px, red, blue),
             radial-gradient(ellipse closest-side, red, blue),
             linear-gradient(to top left, red, blue),
             linear-gradient(in xyz, red, blue);
           zoom: calc(infinity);
           border-spacing: initial;
           --pct: calc(infinity * 1%);
           --big-int: 3000000000;
           --fine-time: 1.5ms;
           --fine-ang: 0.123456deg;
           --mix-xyz: color-mix(in xyz, red, currentColor);
           max-width: calc(10px + infinity * 1%);
           min-width: calc(10px + (0 / 0) * 1%);
           color: color(srgb 1 0 0 / 0.99995);
           background-color: oklch(0.6 0.2 140 / 0.99995);
           mask-image: none, none, none;
           mask-position: center, top left, right bottom;
         }
         @supports (cursor: url(\"a.png\") calc(infinity) 0, pointer) {
           .box { z-index: 9; }
         }",
        &env,
    );
    assert_eq!(
        tr.computed_value("cursor"),
        "url(\"a.png\") 2147483647 -2147483648, pointer"
    );
    assert_eq!(tr.computed_value("z-index"), "9");
    assert_eq!(
        tr.computed_value("background-image"),
        "radial-gradient(0px, rgb(255, 0, 0), rgb(0, 0, 255)), \
         radial-gradient(0% 0px, rgb(255, 0, 0), rgb(0, 0, 255)), \
         radial-gradient(rgb(255, 0, 0), rgb(0, 0, 255)), \
         radial-gradient(50px, rgb(255, 0, 0), rgb(0, 0, 255)), \
         radial-gradient(closest-side, rgb(255, 0, 0), rgb(0, 0, 255)), \
         linear-gradient(to left top, rgb(255, 0, 0), rgb(0, 0, 255)), \
         linear-gradient(in xyz-d65, rgb(255, 0, 0), rgb(0, 0, 255))"
    );
    assert_eq!(tr.computed_value("zoom"), "infinity");
    assert_eq!(tr.computed_value("border-spacing"), "0px");
    assert_eq!(tr.computed_value("--pct"), "3.40282e+38%");
    assert_eq!(tr.computed_value("--big-int"), "2147483647");
    assert_eq!(tr.computed_value("--fine-time"), "0.0015s");
    assert_eq!(tr.computed_value("--fine-ang"), "0.123456deg");
    assert_eq!(
        tr.computed_value("--mix-xyz"),
        "color-mix(in xyz-d65, rgb(255, 0, 0), currentcolor)"
    );
    assert_eq!(tr.computed_value("max-width"), "calc(3.40282e+38% + 10px)");
    assert_eq!(tr.computed_value("min-width"), "0%");
    assert_eq!(tr.computed_value("color"), "color(srgb 1 0 0 / 0.99995)");
    assert_eq!(
        tr.computed_value("background-color"),
        "oklch(0.6 0.2 140 / 0.99995)"
    );
    assert_eq!(
        tr.computed_value("mask-position"),
        "50% 50%, 0% 0%, 100% 100%"
    );

    let tr_nan_cursor = resolve_css_default(
        ".box { cursor: url(\"a.png\") calc(nan) 0, pointer; zoom: calc(-infinity); }",
        &env,
    );
    assert_eq!(
        tr_nan_cursor.computed_value("cursor"),
        "url(\"a.png\") 0 0, pointer"
    );
    assert_eq!(tr_nan_cursor.computed_value("zoom"), "1");

    // 2. `[attr|=val]` 连字符属性匹配与 `FULL_CASCADE` 布尔媒体特性。
    let match_sheet = CompiledSheet::parse_css(
        "[lang|=\"en\"] { z-index: 3; }
         @media (hover) and (not (forced-colors)) and (prefers-color-scheme) and (width) {
           div { order: 7; }
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let m_layers = StyleLayers {
        components: &[&match_sheet],
        ..StyleLayers::default()
    };
    let root_inherited = Inherited::root(&env);
    for (lang_val, expected_z) in [("en", "3"), ("en-US", "3"), ("english", "auto")] {
        let tr_m = Resolve::resolve_layers_with_trace(
            &m_layers,
            &Facts::standalone(NodeFacts::new("div").with_attr("lang", lang_val)),
            &root_inherited,
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            tr_m.computed_value("z-index"),
            expected_z,
            "lang={lang_val}"
        );
        assert_eq!(tr_m.computed_value("order"), "7");
    }

    // 3. `ThemeVars::parse_theme_css` 仅提取无条件 `:root`/`:host` 规则，忽略条件块与普通类选择器。
    let parsed_theme = ThemeVars::parse_theme_css(
        "@layer theme { :root, :host { --bg: white; } }
         .dark { --bg: black; --only-dark: 1px; }
         @media (prefers-color-scheme: dark) { :root { --bg: gray; } }",
    )
    .unwrap();
    let bg_id = match super::property::PropertyId::try_from_css_name("--bg").unwrap() {
        super::property::PropertyId::Custom(id) => id,
        _ => unreachable!(),
    };
    assert_eq!(parsed_theme.get(bg_id), Some("white"));
    assert_eq!(parsed_theme.len(), 1);
}
