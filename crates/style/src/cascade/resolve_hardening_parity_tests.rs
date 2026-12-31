//! DoS 防护、安全污点、CSSOM 规范序列化、对齐、`text-align: match-parent` 与 `attr()` 单记号求值回归测试。

use std::sync::Arc;
use std::time::Instant;

use super::computed::{AlignVal, ComputedStyle, ContainerTypeVal, TextAlignVal, ZIndexVal};
use super::facts::{Environment, Facts, NodeFacts, PseudoStateFlags, ResolveError, ThemeVars};
use super::property::{CustomPropId, MAX_INTERNED_NAME_BYTES, PropertyId, is_custom_interned};
use super::resolve::ResolveTrace;
use super::sheet::{CompiledSheet, StyleLayers};
use super::types::{
    CascadeDirection, ColorSchemePref, FixedPx, FontFamilyId, LengthPercentage,
    MAX_INTERNED_FONT_FAMILY_BYTES,
};
use super::value::{Decl, MAX_INTERNED_VALUE_BYTES};
use super::{CapabilityMatrix, Inherited, Resolve};

fn resolve_css(
    css: &str,
    facts: &Facts,
    inherited: &Inherited,
    parent: Option<&super::ComputedStyle>,
    env: &Environment,
) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, env.capability).expect("stylesheet should parse");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, facts, inherited, parent, env)
        .expect("resolve should succeed")
}

fn resolve_css_result(
    css: &str,
    facts: &Facts,
    inherited: &Inherited,
    parent: Option<&super::ComputedStyle>,
    env: &Environment,
) -> Result<ResolveTrace, ResolveError> {
    let sheet = CompiledSheet::parse_css(css, env.capability).expect("stylesheet should parse");
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    Resolve::resolve_layers_with_trace(&layers, facts, inherited, parent, env)
}

#[test]
fn nested_attr_pending_fallbacks_cycles_and_font_cycle_terminate_and_match_spec() {
    let env = Environment::full_cascade();

    // 1. 内层 `attr()` 缺失/非 type/语法失败/自环触发含 `Pending` 变量的回退时必须立即收敛，绝不自旋。
    let node = NodeFacts::new("div")
        .with_class("box")
        .with_attr("data-num", "attr(data-missing-px px, var(--p))")
        .with_attr("data-miss", "attr(data-missing type(*), var(--p))")
        .with_attr("data-badlen", "attr(data-notlen type(<length>), var(--p))")
        .with_attr("data-notlen", "not-a-length")
        .with_attr("data-self", "attr(data-self type(*), var(--p))")
        .with_attr("data-outer", "attr(data-inner type(*), var(--p))")
        .with_attr("data-inner", "attr(data-inner type(*))")
        .with_attr("data-cyc", "attr(data-missing-px px, var(--cyc))");
    let facts = Facts::standalone(node);
    let inherited = Inherited::root(&env);
    let tr = resolve_css(
        r#"
        .box {
            --p: var(--leaf);
            --leaf: 14px;
            --a: attr(data-num type(*), 99px);
            --b: attr(data-miss type(*), 99px);
            --c: attr(data-badlen type(*), 99px);
            --d: attr(data-self type(*), 99px);
            --e: attr(data-outer type(*), 99px);
            --cyc: attr(data-cyc type(*), 99px);
            margin-top: var(--a);
            margin-right: var(--b);
            margin-bottom: var(--c);
            margin-left: var(--d);
            padding-right: var(--e);
            padding-top: var(--cyc, 24px);
        }
        "#,
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr.computed_value("margin-top"), "14px");
    assert_eq!(tr.computed_value("margin-right"), "14px");
    assert_eq!(tr.computed_value("margin-bottom"), "14px");
    // 环入口位于外层 `attr(data-self, 99px)`：跳过内层回退，冒泡触发外层回退 `99px`。
    assert_eq!(tr.computed_value("margin-left"), "99px");
    // 环入口位于内层 `attr(data-inner, var(--p))`：内层回退等待 `Pending` `--p` 并收敛为 `14px`。
    assert_eq!(tr.computed_value("padding-right"), "14px");
    assert_eq!(tr.computed_value("padding-top"), "24px");

    // 2. 纯主题层 `ThemeVars` 中的同类嵌套 `attr()` 回退等待与跨 `attr()` 环亦正确收敛。
    let mut theme = ThemeVars::new();
    theme.insert("--tp", "var(--tleaf)").unwrap();
    theme.insert("--tleaf", "18px").unwrap();
    theme
        .insert("--ta", "attr(data-num type(*), 99px)")
        .unwrap();
    theme
        .insert("--tcyc", "attr(data-tcyc type(*), 99px)")
        .unwrap();
    let env_theme = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let node_theme = NodeFacts::new("div")
        .with_class("box")
        .with_attr("data-num", "attr(data-missing px, var(--tp))")
        .with_attr("data-tcyc", "attr(data-missing px, var(--tcyc))");
    let tr_theme = resolve_css(
        ".box { margin-top: var(--ta); padding-top: var(--tcyc, 30px); }",
        &Facts::standalone(node_theme),
        &Inherited::root(&env_theme),
        None,
        &env_theme,
    );
    assert_eq!(tr_theme.computed_value("margin-top"), "18px");
    assert_eq!(tr_theme.computed_value("padding-top"), "30px");

    // 3. `font-size` 与 `font` 简写经 `attr(... type(<length>), var(--em))` 语法失败回退成环时正确破环。
    let node_font = NodeFacts::new("div")
        .with_class("box")
        .with_attr("data-bad", "not-a-length");
    let tr_font = resolve_css(
        r#"
        @property --em { syntax: "<length>"; inherits: false; initial-value: 10px; }
        .box {
            --em: 2em;
            font-size: attr(data-bad type(<length>), var(--em));
            padding-top: var(--em);
        }
        "#,
        &Facts::standalone(node_font),
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_font.computed_value("font-size"), "16px");
    assert_eq!(tr_font.computed_value("padding-top"), "10px");

    let node_shorthand = NodeFacts::new("div")
        .with_class("box")
        .with_attr("data-bad", "not-a-length");
    let tr_sh = resolve_css(
        r#"
        @property --em { syntax: "<length>"; inherits: false; initial-value: 12px; }
        .box {
            --em: 2em;
            font: attr(data-bad type(<length>), var(--em))/1.5 sans-serif;
            padding-top: var(--em);
        }
        "#,
        &Facts::standalone(node_shorthand),
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_sh.computed_value("font-size"), "16px");
    assert_eq!(tr_sh.computed_value("padding-top"), "12px");
}

#[test]
fn binary_attr_dag_dos_terminates_fast_while_small_dag_reuse_succeeds() {
    let env = Environment::full_cascade();
    let mut node = NodeFacts::new("div").with_class("box");
    for i in 0..39 {
        let next = i + 1;
        node = node.with_attr(
            format!("data-d{i}"),
            format!("attr(data-d{next} type(*)) attr(data-d{next} type(*))"),
        );
    }
    node = node.with_attr("data-d39", "");
    let facts = Facts::standalone(node);
    let inherited = Inherited::root(&env);

    // 标准属性上的 40 层空叶二元 `attr()` DAG 命中步数上限立即返回 `EvalDepthExceeded`。
    let t0 = Instant::now();
    let std_res = resolve_css_result(
        ".box { content: attr(data-d0 type(*)); }",
        &facts,
        &inherited,
        None,
        &env,
    );
    assert!(
        matches!(std_res, Err(ResolveError::EvalDepthExceeded { .. })),
        "expected EvalDepthExceeded on standard binary attr DAG, got {std_res:?}"
    );
    assert!(t0.elapsed().as_millis() < 5_000);

    // 自定义属性上的 40 层空叶二元 `attr()` DAG 命中步数上限立即报错。
    let t1 = Instant::now();
    let custom_res = resolve_css_result(
        ".box { --boom: attr(data-d0 type(*)); color: red; }",
        &facts,
        &inherited,
        None,
        &env,
    );
    assert!(
        matches!(custom_res, Err(ResolveError::EvalDepthExceeded { .. })),
        "expected EvalDepthExceeded on custom binary attr DAG, got {custom_res:?}"
    );
    assert!(t1.elapsed().as_millis() < 5_000);

    // 非根 `ThemeVars` 中的 40 层空叶二元 `attr()` DAG 在界内收敛为失效。
    let mut theme = ThemeVars::new();
    theme.insert("--tboom", "attr(data-d0 type(*))").unwrap();
    let env_theme = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let t2 = Instant::now();
    let tr_theme = resolve_css(
        ".box { padding-top: var(--tboom, 15px); }",
        &facts,
        &Inherited::root(&env_theme),
        None,
        &env_theme,
    );
    assert_eq!(tr_theme.computed_value("padding-top"), "15px");
    assert!(t2.elapsed().as_millis() < 5_000);

    // 合法小型 DAG 复用（同一属性被引用两次）继续精确求值。
    let ok_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-b", "12"),
    );
    let tr_ok = resolve_css(
        ".box { width: calc(attr(data-b px) + attr(data-b px)); }",
        &ok_facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr_ok.computed_value("width"), "24px");
}

#[test]
fn read_only_lookups_never_leak_interner_and_byte_limits_are_enforced() {
    let env = Environment::full_cascade();
    let inherited = Inherited::root(&env);

    let probe_a = "--readonly-never-interned-probe-alpha-918273";
    let probe_b = "--readonly-never-interned-probe-beta-918273";
    let probe_c = "--readonly-never-interned-probe-gamma-918273";
    let probe_d = "--readonly-never-interned-probe-delta-918273";
    assert!(!is_custom_interned(probe_a));
    assert!(!is_custom_interned(probe_b));
    assert!(!is_custom_interned(probe_c));
    assert!(!is_custom_interned(probe_d));

    let facts_probe = Facts::standalone(
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-p", format!("var({probe_d}, 12px)")),
    );
    let tr = resolve_css(
        &format!(
            ".box {{ --use: var({probe_c}, 10px); width: var({probe_b}, 22px); height: attr(data-p type(*)); }}"
        ),
        &facts_probe,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr.computed_value("width"), "22px");
    assert_eq!(tr.computed_value("height"), "12px");
    assert_eq!(tr.computed_value(probe_a), "");
    assert_eq!(CustomPropId::lookup_existing(probe_a), None);
    assert_eq!(PropertyId::lookup_existing(probe_a), None);
    assert!(!is_custom_interned(probe_a));
    assert!(!is_custom_interned(probe_b));
    assert!(!is_custom_interned(probe_c));
    assert!(!is_custom_interned(probe_d));

    // 单条名称/字体族/值超出字节上限均显式拒绝，不发生泄漏或 panic。
    let huge_prop_name = format!("--{}", "a".repeat(MAX_INTERNED_NAME_BYTES));
    assert!(PropertyId::try_from_css_name(&huge_prop_name).is_err());

    let huge_font = "a".repeat(MAX_INTERNED_FONT_FAMILY_BYTES + 1);
    assert!(FontFamilyId::try_intern(&huge_font).is_err());

    let huge_val = format!("--ok: {};", "x".repeat(MAX_INTERNED_VALUE_BYTES + 16));
    assert!(Decl::parse_inline(&huge_val).is_err());
}

#[test]
fn element_custom_prop_byte_budget_and_lossless_keyframes_def() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let inherited = Inherited::root(&env);

    // 20 个 60 KB 自定义属性累计 1.2 MiB，超过单元素 1 MiB 上限时返回 EvalDepthExceeded。
    let payload = "a".repeat(60_000);
    let mut big_css = String::from(".box { ");
    for i in 0..20 {
        big_css.push_str(&format!("--chunk-{i}: {payload}; "));
    }
    big_css.push('}');
    let res = resolve_css_result(&big_css, &facts, &inherited, None, &env);
    assert!(
        matches!(res, Err(ResolveError::EvalDepthExceeded { .. })),
        "element exceeding 1 MiB custom-prop budget must return EvalDepthExceeded, got {res:?}"
    );

    // `KeyframesDef` 保留小数百分比万分位并多偏移共享同一 `Arc<[Decl]>`。
    let kf_sheet = CompiledSheet::parse_css(
        "@keyframes fade { from, 0.5%, 33.333%, 99.5%, to { opacity: 0.5; color: red; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("keyframes should parse");
    assert_eq!(kf_sheet.keyframes().len(), 1);
    let kf = &kf_sheet.keyframes()[0];
    assert_eq!(kf.name, "fade");
    assert_eq!(kf.stops.len(), 1);
    assert_eq!(
        kf.stops[0].offsets_bp,
        vec![0, 5_000, 333_330, 995_000, 1_000_000]
    );
    assert_eq!(kf.stops[0].decls.len(), 2);
}

#[test]
fn attr_taint_survives_deferred_theme_rereduction_and_matches_empty_fallback_matrix() {
    // 1. 非根延迟 `ThemeVars` `@property` 经 `color-scheme` / `font-size` / `line-height` 脏集重算后保留 `attr()` 污点。
    let mut theme = ThemeVars::new();
    theme
        .insert(
            "--t-col",
            "light-dark(attr(data-col type(<color>), red), attr(data-col type(<color>), blue))",
        )
        .unwrap();
    theme
        .insert("--t-em", "calc(attr(data-n number, 1) * 1em)")
        .unwrap();
    theme
        .insert("--t-lh", "calc(attr(data-n number, 1) * 1lh)")
        .unwrap();
    let env_theme = Environment {
        color_scheme: ColorSchemePref::Dark,
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let node_theme = NodeFacts::new("div")
        .with_class("box")
        .with_attr("data-col", "green")
        .with_attr("data-n", "2");
    let tr_theme = resolve_css(
        r#"
        @property --t-col { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --t-em { syntax: "<length>"; inherits: true; initial-value: 0px; }
        @property --t-lh { syntax: "<length>"; inherits: true; initial-value: 0px; }
        .box {
            color-scheme: light;
            font-size: 20px;
            line-height: 30px;
            --bg-col: linear-gradient(var(--t-col), blue), url("https://example.com/a.png");
            --bg-em: linear-gradient(red var(--t-em), blue), url("https://example.com/b.png");
            --bg-lh: linear-gradient(red var(--t-lh), blue), url("https://example.com/c.png");
            background-image: var(--bg-col);
            mask-image: var(--bg-em);
            list-style-image: var(--bg-lh);
        }
        "#,
        &Facts::standalone(node_theme),
        &Inherited::root(&env_theme),
        None,
        &env_theme,
    );
    assert_eq!(tr_theme.computed_value("background-image"), "none");
    assert_eq!(tr_theme.computed_value("mask-image"), "none");
    assert_eq!(tr_theme.computed_value("list-style-image"), "none");

    // 2. Chrome 158 空回退不染污 vs 存在空属性/非空空白回退染污完整矩阵。
    let env = Environment::full_cascade();
    let inherited = Inherited::root(&env);

    for (label, attr_decl) in [
        ("missing type(*) empty fb", "attr(data-m type(*), )"),
        ("missing type(*) ws-only fb", "attr(data-m type(*),   )"),
        ("missing type(*) comment fb", "attr(data-m type(*), /*c*/)"),
        (
            "missing type(*) var(--empty) fb",
            "attr(data-m type(*), var(--empty))",
        ),
        (
            "missing type(*) var(--empty)/**/ fb",
            "attr(data-m type(*), var(--empty)/**/)",
        ),
        ("missing raw-string empty fb", "attr(data-m raw-string, )"),
        ("missing px empty fb", "attr(data-m px, )"),
        ("missing legacy empty fb", "attr(data-m, )"),
    ] {
        let nf = NodeFacts::new("div").with_class("box");
        let css = format!(
            r#".box {{
                --empty: ;
                --e: {attr_decl};
                --e2: var(--e);
                --bg: var(--e2) url("https://example.com/ok.png");
                background-image: var(--bg);
            }}"#
        );
        let tr = resolve_css(&css, &Facts::standalone(nf), &inherited, None, &env);
        assert_eq!(
            tr.computed_value("background-image"),
            "url(\"https://example.com/ok.png\")",
            "case `{label}` must NOT taint"
        );
    }

    for (label, prop_css, attr_kv) in [
        (
            "missing type(*) trailing ws token after var(--empty)",
            "--e: attr(data-m type(*), var(--empty) ); --bg: var(--e) url(\"https://example.com/x.png\"); background-image: var(--bg);",
            None,
        ),
        (
            "missing type(*) middle ws token between two var(--empty)",
            "--e: attr(data-m type(*), var(--empty) var(--empty)); --bg: var(--e) url(\"https://example.com/x.png\"); background-image: var(--bg);",
            None,
        ),
        (
            "missing type(*) non-empty fb",
            "--e: attr(data-m type(*), red); --bg: linear-gradient(var(--e), blue), url(\"https://example.com/x.png\"); background-image: var(--bg);",
            None,
        ),
        (
            "present empty attr data-x=\"\"",
            "--e: attr(data-x type(*)); --bg: var(--e) url(\"https://example.com/x.png\"); background-image: var(--bg);",
            Some(("data-x", "")),
        ),
        (
            "present ws attr data-x=\"   \"",
            "--e: attr(data-x type(*)); --bg: var(--e) url(\"https://example.com/x.png\"); background-image: var(--bg);",
            Some(("data-x", "   ")),
        ),
        (
            "present attr data-x=\"var(--empty)\"",
            "--e: attr(data-x type(*)); --bg: var(--e) url(\"https://example.com/x.png\"); background-image: var(--bg);",
            Some(("data-x", "var(--empty)")),
        ),
        (
            "present empty raw-string",
            "--e: attr(data-x raw-string); --c: var(--e) url(\"https://example.com/x.png\"); content: var(--c);",
            Some(("data-x", "")),
        ),
        (
            "missing legacy attr(data-m) no fb",
            "--e: attr(data-m); --c: var(--e) url(\"https://example.com/x.png\"); content: var(--c);",
            None,
        ),
    ] {
        let mut nf = NodeFacts::new("div").with_class("box");
        if let Some((k, v)) = attr_kv {
            nf = nf.with_attr(k, v);
        }
        let css = format!(".box {{ --empty: ; {prop_css} }}");
        let tr = resolve_css(&css, &Facts::standalone(nf), &inherited, None, &env);
        if prop_css.contains("background-image") {
            assert_eq!(
                tr.computed_value("background-image"),
                "none",
                "case `{label}` MUST taint background-image"
            );
        } else {
            assert_eq!(
                tr.computed_value("content"),
                "normal",
                "case `{label}` MUST taint content"
            );
        }
    }
}

#[test]
fn color_mix_clamped_calc_property_ident_string_symbols_and_content_alt_match_chrome() {
    let env = Environment::full_cascade();
    let inherited = Inherited::root(&env);
    let facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "X")
            .with_attr("data-y", "Y"),
    );

    // 1. `color-mix()` 保留 `currentColor` 时夹紧并规范化百分比，且后代 `background-color: inherit` 无损重求值。
    let parent_css = r#"
        @property --m1 { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --m2 { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --m3 { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --m4 { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --m5 { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --m6 { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --m7 { syntax: "<color>"; inherits: true; initial-value: black; }
        @property --m8 { syntax: "<color>"; inherits: true; initial-value: black; }
        .box {
            color: green;
            --m1: color-mix(in srgb, currentColor calc(20% + 10%), red);
            --m2: color-mix(in srgb, currentColor 50%, red 50%);
            --m3: color-mix(in srgb, currentColor calc(120%), red);
            --m4: color-mix(in srgb, currentColor calc(-10%), red);
            --m5: color-mix(in srgb, currentColor calc(1 / 0 * 1%), red);
            --m6: color-mix(in srgb, currentColor calc(0 / 0 * 1%), red);
            --m7: color-mix(in srgb, currentColor calc(0%), red calc(0%));
            --m8: color-mix(in srgb, currentColor calc(120%), red calc(120%));
            background-color: color-mix(in srgb, currentColor calc(120%), red);
        }
    "#;
    let parent = resolve_css(parent_css, &facts, &inherited, None, &env);
    assert_eq!(
        parent.computed_value("--m1"),
        "color-mix(in srgb, currentcolor 30%, rgb(255, 0, 0) 70%)"
    );
    assert_eq!(
        parent.computed_value("--m2"),
        "color-mix(in srgb, currentcolor, rgb(255, 0, 0))"
    );
    assert_eq!(
        parent.computed_value("--m3"),
        "color-mix(in srgb, currentcolor 100%, rgb(255, 0, 0) 0%)"
    );
    assert_eq!(
        parent.computed_value("--m4"),
        "color-mix(in srgb, currentcolor 0%, rgb(255, 0, 0) 100%)"
    );
    assert_eq!(
        parent.computed_value("--m5"),
        "color-mix(in srgb, currentcolor 100%, rgb(255, 0, 0) 0%)"
    );
    assert_eq!(
        parent.computed_value("--m6"),
        "color-mix(in srgb, currentcolor 0%, rgb(255, 0, 0) 100%)"
    );
    assert_eq!(
        parent.computed_value("--m7"),
        "color-mix(in srgb, currentcolor 0%, rgb(255, 0, 0) 0%)"
    );
    assert_eq!(
        parent.computed_value("--m8"),
        "color-mix(in srgb, currentcolor, rgb(255, 0, 0))"
    );
    let child_inherited = Inherited::from_parent(&parent.style);
    let child = resolve_css(
        ".box { color: blue; background-color: inherit; }",
        &facts,
        &child_inherited,
        Some(&parent.style),
        &env,
    );
    assert_eq!(
        child.computed_value("background-color"),
        "color(srgb 0 0 1)"
    );

    // 2. `@property` 转义标识符乘数与 `<string>` 规范双引号。
    let tr_prop = resolve_css(
        r#"
        @property --ids-sp { syntax: "foo\:bar+"; inherits: false; initial-value: foo\:bar; }
        @property --ids-cm { syntax: "foo\:bar#"; inherits: false; initial-value: foo\:bar; }
        @property --str { syntax: "<string>"; inherits: false; initial-value: 'init'; }
        .box {
            --ids-sp: foo\:bar foo\:bar;
            --ids-cm: foo\:bar, foo\:bar;
            --str: 'hello';
        }
        "#,
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr_prop.computed_value("--ids-sp"), r"foo\:bar foo\:bar");
    assert_eq!(tr_prop.computed_value("--ids-cm"), r"foo\:bar, foo\:bar");
    assert_eq!(tr_prop.computed_value("--str"), "\"hello\"");

    // 3. `symbols()` 严格校验与规范化（拒绝 `<image>` 与单元素 `alphabetic`/`numeric`，省略默认 `symbolic`）。
    let tr_sym1 = resolve_css(
        r#".box { list-style-type: symbols(symbolic "*" "x"); content: counter(c, symbols(symbolic "*" "x")); }"#,
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(
        tr_sym1.computed_value("list-style-type"),
        r#"symbols("*" "x")"#
    );
    assert_eq!(
        tr_sym1.computed_value("content"),
        r#"counter(c, symbols("*" "x"))"#
    );

    let tr_sym2 = resolve_css(
        r#".box { list-style-type: SYMBOLS(CYCLIC '*' "x"); content: counters(c, '.', SYMBOLS(NUMERIC "0" "1")); }"#,
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(
        tr_sym2.computed_value("list-style-type"),
        r#"symbols(cyclic "*" "x")"#
    );
    assert_eq!(
        tr_sym2.computed_value("content"),
        r#"counters(c, ".", symbols(numeric "0" "1"))"#
    );

    for bad_sym in [
        r#"symbols(alphabetic "a")"#,
        r#"symbols(numeric "0")"#,
        r#"symbols(cyclic url("a.png"))"#,
        r#"symbols(cyclic linear-gradient(red, blue))"#,
        r#"symbols(additive "a" "b")"#,
    ] {
        let tr_bad = resolve_css(
            &format!(".box {{ list-style-type: {bad_sym}; }}"),
            &facts,
            &inherited,
            None,
            &env,
        );
        assert_eq!(
            tr_bad.computed_value("list-style-type"),
            "disc",
            "`{bad_sym}` must be rejected as invalid"
        );
    }

    // 4. `content` 主侧字符串合并、alt-text 侧保留分项不合并。
    let tr_c1 = resolve_css(
        r#".box { content: "a" "b" / "c" "d"; }"#,
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr_c1.computed_value("content"), r#""ab" / "c" "d""#);
    let tr_c2 = resolve_css(
        r#".box { content: "a" attr(data-x) / "c" attr(data-y); }"#,
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr_c2.computed_value("content"), r#""aX" / "c" "Y""#);
    let tr_c3 = resolve_css(
        r#".box { content: "a" "b" / "c" attr(data-missing); }"#,
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr_c3.computed_value("content"), r#""ab" / "c" """#);
}

#[test]
fn text_align_match_parent_transition_delay_alignment_legacy_and_attr_single_token() {
    let env = Environment::full_cascade();

    // 1. `text-align: match-parent` 按 W3C CSS Text 3 在根元素算作 `start`，非根按父方向解析为物理左右且绝不泄漏 `"match-parent"`。
    let root_facts = Facts::standalone(
        NodeFacts::new("html")
            .with_class("root")
            .with_states(PseudoStateFlags::ROOT),
    );
    let tr_root_mp = resolve_css(
        ".root { direction: rtl; text-align: match-parent; }",
        &root_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_root_mp.style.text.text_align, TextAlignVal::Start);
    assert_eq!(tr_root_mp.computed_value("text-align"), "start");

    let box_facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let p_ltr = resolve_css(
        ".box { direction: ltr; text-align: start; transition-duration: 2s; transition-delay: 0.5s; }",
        &box_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    let c_from_ltr = resolve_css(
        ".box { direction: rtl; text-align: match-parent; transition-delay: inherit; }",
        &box_facts,
        &Inherited::from_parent(&p_ltr.style),
        Some(&p_ltr.style),
        &env,
    );
    assert_eq!(c_from_ltr.style.text.text_align, TextAlignVal::Left);
    assert_eq!(c_from_ltr.computed_value("text-align"), "left");
    assert_eq!(c_from_ltr.computed_value("transition-delay"), "0.5s");
    assert_eq!(c_from_ltr.computed_value("transition-duration"), "0s");

    let gc_from_ltr = resolve_css(
        ".box {}",
        &box_facts,
        &Inherited::from_parent(&c_from_ltr.style),
        Some(&c_from_ltr.style),
        &env,
    );
    assert_eq!(gc_from_ltr.computed_value("text-align"), "left");

    let p_rtl = resolve_css(
        ".box { direction: rtl; text-align: start; }",
        &box_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    let c_from_rtl = resolve_css(
        ".box { text-align: match-parent; }",
        &box_facts,
        &Inherited::from_parent(&p_rtl.style),
        Some(&p_rtl.style),
        &env,
    );
    assert_eq!(c_from_rtl.computed_value("text-align"), "right");

    let env_rtl = Environment {
        direction: CascadeDirection::Rtl,
        ..Environment::full_cascade()
    };
    let p_rtl_end = resolve_css(
        ".box { text-align: end; }",
        &box_facts,
        &Inherited::root(&env_rtl),
        None,
        &env_rtl,
    );
    let c_rtl_end = resolve_css(
        ".box { text-align: match-parent; }",
        &box_facts,
        &Inherited::from_parent(&p_rtl_end.style),
        Some(&p_rtl_end.style),
        &env_rtl,
    );
    assert_eq!(c_rtl_end.computed_value("text-align"), "left");

    // 2. 对齐属性：`flow-start`/`flow-end` 输入与规范序列化、`first baseline` -> `baseline`、`align-content: last baseline` 拒绝。
    let tr_align = resolve_css(
        r#"
        .box {
            align-content: flex-start;
            justify-content: safe flex-end;
            align-items: flow-start;
            justify-items: unsafe flow-end;
            align-self: first baseline;
            justify-self: last baseline;
        }
        "#,
        &box_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_align.computed_value("align-content"), "flow-start");
    assert_eq!(tr_align.style.layout.align_content, AlignVal::FlexStart);
    assert_eq!(tr_align.computed_value("justify-content"), "safe flow-end");
    assert_eq!(tr_align.computed_value("align-items"), "flow-start");
    assert_eq!(tr_align.computed_value("justify-items"), "unsafe flow-end");
    assert_eq!(tr_align.computed_value("align-self"), "baseline");
    assert_eq!(tr_align.computed_value("justify-self"), "last baseline");

    let tr_bad_ac = resolve_css(
        ".box { align-content: last baseline; }",
        &box_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_bad_ac.computed_value("align-content"), "normal");

    // 3. `justify-items: legacy` 完整继承树（绝不序列化裸 `"legacy"`）。
    let tr_ji_root = resolve_css(
        ".root { justify-items: legacy; }",
        &root_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(tr_ji_root.computed_value("justify-items"), "normal");

    let tr_ji_parent = resolve_css(
        ".box { justify-items: center legacy; }",
        &box_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(
        tr_ji_parent.computed_value("justify-items"),
        "legacy center"
    );
    assert_eq!(tr_ji_parent.style.layout.justify_items, AlignVal::Center);

    for child_css in [
        ".box {}",
        ".box { justify-items: legacy; }",
        ".box { justify-items: initial; }",
        ".box { justify-items: unset; }",
        ".box { justify-items: inherit; }",
    ] {
        let tr_c = resolve_css(
            child_css,
            &box_facts,
            &Inherited::from_parent(&tr_ji_parent.style),
            Some(&tr_ji_parent.style),
            &env,
        );
        assert_eq!(
            tr_c.computed_value("justify-items"),
            "legacy center",
            "child `{child_css}` must inherit `legacy center`"
        );
    }

    let tr_ji_reset = resolve_css(
        ".box { justify-items: normal; }",
        &box_facts,
        &Inherited::from_parent(&tr_ji_parent.style),
        Some(&tr_ji_parent.style),
        &env,
    );
    assert_eq!(tr_ji_reset.computed_value("justify-items"), "normal");
    let tr_ji_gc_reset = resolve_css(
        ".box {}",
        &box_facts,
        &Inherited::from_parent(&tr_ji_reset.style),
        Some(&tr_ji_reset.style),
        &env,
    );
    assert_eq!(tr_ji_gc_reset.computed_value("justify-items"), "normal");

    let tr_ji_gp = resolve_css(
        ".box { justify-items: legacy right; }",
        &box_facts,
        &Inherited::root(&env),
        None,
        &env,
    );
    let tr_ji_mid = resolve_css(
        ".box {}",
        &box_facts,
        &Inherited::from_parent(&tr_ji_gp.style),
        Some(&tr_ji_gp.style),
        &env,
    );
    let tr_ji_leaf = resolve_css(
        ".box {}",
        &box_facts,
        &Inherited::from_parent(&tr_ji_mid.style),
        Some(&tr_ji_mid.style),
        &env,
    );
    assert_eq!(tr_ji_mid.computed_value("justify-items"), "legacy right");
    assert_eq!(tr_ji_leaf.computed_value("justify-items"), "legacy right");

    // 4. `attr(<name> px|number)` 单记号消费并忽略后续任意文本，前导空白/带单位触发回退。
    for (attr_val, expected_px) in [
        ("10 20", 10),
        ("10 foo", 10),
        ("10;", 10),
        ("10/*", 10),
        ("10\"unclosed", 10),
        ("/*c*/10", 10),
        (" 10", 50),
        ("/*c*/ 10", 50),
        ("10px", 50),
        ("10%", 50),
    ] {
        let nf = NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-w", attr_val);
        let tr = resolve_css(
            ".box { width: attr(data-w px, 50px); }",
            &Facts::standalone(nf),
            &Inherited::root(&env),
            None,
            &env,
        );
        assert_eq!(
            tr.computed_value("width"),
            format!("{expected_px}px"),
            "attr(data-w px, 50px) with data-w={attr_val:?}"
        );
        assert_eq!(
            tr.style.layout.width,
            super::types::SizeValue::Length(super::types::LengthPercentage::Px(
                FixedPx::from_px_i32(expected_px)
            ))
        );
    }
}

#[test]
fn multi_layer_transition_rejects_none_atomically_and_preserves_single_layer_and_siblings() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let inherited = Inherited::root(&env);

    // 1. 多层 `transition` 简写任一层出现 `none` 均整体无效：`@supports` 为 false、
    // 直接展开返回 `None`、级联中完整保留先前的合法 `transition`。
    for invalid in [
        "none, opacity 1s",
        "opacity 1s, none",
        "all 1s, none 2s",
        "none, none",
        "none, 1s",
        "1s, none",
    ] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(&format!("(transition: {invalid})")),
            Ok(false),
            "@supports must reject multi-layer transition `{invalid}`"
        );
        let parsed = zenui_css_value_parse::value::parse_value(invalid).expect("value parses");
        assert!(
            super::shorthand::expand_concrete_shorthand(
                super::property::StandardProperty::Transition,
                &parsed,
                CascadeDirection::Ltr,
            )
            .is_none(),
            "expand_concrete_shorthand must atomically reject `{invalid}`"
        );
        let tr = resolve_css(
            &format!(".box {{ transition: opacity 2s; transition: {invalid}; }}"),
            &facts,
            &inherited,
            None,
            &env,
        );
        assert_eq!(tr.computed_value("transition-property"), "opacity");
        assert_eq!(tr.computed_value("transition-duration"), "2s");
    }

    // 2. 单层 `transition` 含 `none` 继续合法。
    for (decl, expected_dur) in [("none", "0s"), ("none 1s", "1s"), ("1s none", "1s")] {
        assert_eq!(
            CapabilityMatrix::FULL_CASCADE.evaluate_supports_css(&format!("(transition: {decl})")),
            Ok(true),
            "@supports must accept single-layer transition `{decl}`"
        );
        let tr = resolve_css(
            &format!(".box {{ transition: {decl}; }}"),
            &facts,
            &inherited,
            None,
            &env,
        );
        assert_eq!(tr.computed_value("transition-property"), "none");
        assert_eq!(tr.computed_value("transition-duration"), expected_dur);
    }

    // 3. `var()` 代换出多层 `none` 触发全部 5 条长手原子 IACVT，不残留部分展开。
    let tr_iacvt = resolve_css(
        ".box { transition: opacity 2s 1s linear allow-discrete; --bad: none, opacity 1s; transition: var(--bad); }",
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr_iacvt.computed_value("transition-property"), "all");
    assert_eq!(tr_iacvt.computed_value("transition-duration"), "0s");
    assert_eq!(tr_iacvt.computed_value("transition-delay"), "0s");
    assert_eq!(
        tr_iacvt.computed_value("transition-timing-function"),
        "ease"
    );
    assert_eq!(tr_iacvt.computed_value("transition-behavior"), "normal");

    // 4. 合法同族简写：多层 `animation: none, spin 1s` 与 `list-style: inside outside`。
    let tr_sib = resolve_css(
        ".box { animation: none, spin 1s; list-style: inside outside; }",
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(tr_sib.computed_value("animation-name"), "none, spin");
    assert_eq!(tr_sib.computed_value("animation-duration"), "0s, 1s");
    assert_eq!(tr_sib.computed_value("list-style-position"), "inside");
    assert_eq!(tr_sib.computed_value("list-style-type"), "outside");
}

#[test]
fn clip_path_rect_auto_serializes_zero_percent_and_xywh_clamps_non_negative_calc_dimensions() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let inherited = Inherited::root(&env);

    let cases = [
        ("rect(auto auto auto auto)", "inset(0%)"),
        (
            "rect(auto 2px auto 4px)",
            "inset(0% calc(100% - 2px) 0% 4px)",
        ),
        (
            "rect(10px auto 30px auto)",
            "inset(10px 0% calc(100% - 30px))",
        ),
        ("rect(auto 10% auto 20%)", "inset(0% 90% 0% 20%)"),
        (
            "rect(10px calc(NaN * 1px) 30px 40px)",
            "inset(10px 100% calc(100% - 30px) 40px)",
        ),
        (
            "xywh(10px 20px calc(-10px) 40px)",
            "inset(20px calc(100% - 10px) calc(100% - 60px) 10px)",
        ),
        (
            "xywh(10px 20px calc(-10%) calc(-5px))",
            "inset(20px calc(100% - 10px) calc(100% - 20px) 10px)",
        ),
        (
            "xywh(10px 20px calc(NaN * 1px) 40px)",
            "inset(20px calc(100% - 10px) calc(100% - 60px) 10px)",
        ),
        (
            "xywh(10px 20px calc(-infinity * 1px) 40px)",
            "inset(20px calc(100% - 10px) calc(100% - 60px) 10px)",
        ),
        (
            "xywh(10px 20px calc(infinity * 1px) 40px)",
            "inset(20px calc(100% - 3.35544e+07px) calc(100% - 60px) 10px)",
        ),
        (
            "xywh(10px 20px calc(10px - 20%) 40px)",
            "inset(20px calc(120% - 20px) calc(100% - 60px) 10px)",
        ),
        (
            "xywh(10px 20px calc(-10px - 20%) 40px)",
            "inset(20px 120% calc(100% - 60px) 10px)",
        ),
    ];
    for (input, expected) in cases {
        let tr = resolve_css(
            &format!(".box {{ clip-path: {input}; }}"),
            &facts,
            &inherited,
            None,
            &env,
        );
        assert_eq!(
            tr.computed_value("clip-path"),
            expected,
            "clip-path parity mismatch for `{input}`"
        );
    }
}

#[test]
fn angle_clamping_matches_blink_across_property_gradients_and_generic_values() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    let inherited = Inherited::root(&env);

    let css = r#"
        @property --ang-pos { syntax: "<angle>"; inherits: false; initial-value: 0deg; }
        @property --ang-neg { syntax: "<angle>"; inherits: false; initial-value: 0deg; }
        @property --ang-huge { syntax: "<angle>"; inherits: false; initial-value: 0deg; }
        @property --ang-nan { syntax: "<angle>"; inherits: false; initial-value: 0deg; }
        @property --tf { syntax: "<transform-function>"; inherits: false; initial-value: rotate(0deg); }
        @property --tl { syntax: "<transform-list>"; inherits: false; initial-value: rotate(0deg); }
        .box {
            --ang-pos: calc(infinity * 1deg);
            --ang-neg: calc(-infinity * 1deg);
            --ang-huge: 1e20deg;
            --ang-nan: calc(NaN * 1deg);
            --tf: rotate(calc(infinity * 1deg));
            --tl: rotate(calc(-infinity * 1deg)) skewX(1e20deg);
            background-image: linear-gradient(calc(infinity * 1deg), red, blue);
            mask-image: conic-gradient(from calc(infinity * 1deg), red calc(-infinity * 1deg), blue 1e20deg);
            transform: rotate(calc(infinity * 1deg));
        }
    "#;
    let tr = resolve_css(css, &facts, &inherited, None, &env);
    assert_eq!(tr.computed_value("--ang-pos"), "2.86708e+15deg");
    assert_eq!(tr.computed_value("--ang-neg"), "-2.86708e+15deg");
    assert_eq!(tr.computed_value("--ang-huge"), "2.86708e+15deg");
    assert_eq!(tr.computed_value("--ang-nan"), "0deg");
    assert_eq!(tr.computed_value("--tf"), "rotate(2.86708e+15deg)");
    assert_eq!(
        tr.computed_value("--tl"),
        "rotate(-2.86708e+15deg) skewX(2.86708e+15deg)"
    );
    assert_eq!(
        tr.computed_value("background-image"),
        "linear-gradient(2.86708e+15deg, rgb(255, 0, 0), rgb(0, 0, 255))"
    );
    assert_eq!(
        tr.computed_value("mask-image"),
        "conic-gradient(from 2.86708e+15deg, rgb(255, 0, 0) -2.86708e+15deg, rgb(0, 0, 255) 2.86708e+15deg)"
    );
    assert_eq!(tr.computed_value("transform"), "rotate(2.86708e+15deg)");

    // `conic-gradient(from calc(NaN * 1deg), ...)` 夹紧至 `0deg` 后应省略默认 `from 0deg`。
    let tr_conic_nan = resolve_css(
        ".box { background-image: conic-gradient(from calc(NaN * 1deg), red, blue); }",
        &facts,
        &inherited,
        None,
        &env,
    );
    assert_eq!(
        tr_conic_nan.computed_value("background-image"),
        "conic-gradient(rgb(255, 0, 0), rgb(0, 0, 255))"
    );
}

#[test]
fn deep_ancestor_container_chain_builds_compares_bounds_lookup_and_drops_without_stack_overflow() {
    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        r"
        .named-far { container-type: inline-size; container-name: far; --tok: far; }
        .named-near { container-type: inline-size; container-name: near; --tok: near; }
        @container far style(--tok: far) { .leaf { order: 11; } }
        @container near style(--tok: near) { .leaf { z-index: 22; } }
        ",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 构造 10,000 层嵌套容器链（含远端 `far` 与近端 `near`），验证线性构造、比较、调试格式化与迭代释放不栈溢出。
    let mut cur_inherited = Inherited::root(&env);
    let far_facts = Facts::standalone(NodeFacts::new("div").with_class("named-far"));
    let far_style =
        Resolve::resolve_layers(&layers, &far_facts, &cur_inherited, None, &env).unwrap();
    cur_inherited = Inherited::from_parent(&far_style);

    let mut leaf_style = far_style;
    for depth in 0..5_000usize {
        if depth == 4_950 {
            let near_facts = Facts::standalone(NodeFacts::new("div").with_class("named-near"));
            leaf_style =
                Resolve::resolve_layers(&layers, &near_facts, &cur_inherited, None, &env).unwrap();
        } else {
            leaf_style = ComputedStyle::initial();
            leaf_style.props.container_type = ContainerTypeVal::InlineSize;
            leaf_style.props.container_name = Some(Arc::from("mid"));
            let lp = leaf_style.prop_state_mut();
            if let Some(r) = cur_inherited.rare() {
                lp.ancestor_container_fonts = r.container_fonts.clone();
                lp.ancestor_style_containers = r.ancestor_style_containers.clone();
            }
        }
        cur_inherited = Inherited::from_parent(&leaf_style);
    }

    // 同父共享前缀 `PartialEq` 走 `Arc::ptr_eq` O(1) 短路，且深度为 5,000+ 时无栈溢出。
    let sibling_a = Inherited::from_parent(&leaf_style);
    let sibling_b = Inherited::from_parent(&leaf_style);
    assert_eq!(sibling_a, sibling_b);

    // 距离 50 跳的 `near` 命中，超过 `MAX_NAMED_CONTAINER_HOPS`（4,096）的 `far` 被安全截断。
    let leaf_facts = Facts::standalone(NodeFacts::new("div").with_class("leaf"));
    let leaf = Resolve::resolve_layers(&layers, &leaf_facts, &cur_inherited, None, &env).unwrap();
    assert_eq!(leaf.layout.z_index, ZIndexVal::Integer(22));
    assert_eq!(leaf.layout.order, 0);

    // 继续扩展至 10,000 层后显式 drop，确保迭代 `Drop` 与 `Debug` 均无栈溢出。
    for _ in 0..5_000usize {
        let mut step = ComputedStyle::initial();
        step.props.container_type = ContainerTypeVal::InlineSize;
        let sp = step.prop_state_mut();
        if let Some(r) = cur_inherited.rare() {
            sp.ancestor_container_fonts = r.container_fonts.clone();
            sp.ancestor_style_containers = r.ancestor_style_containers.clone();
        }
        cur_inherited = Inherited::from_parent(&step);
    }
    let dbg = format!("{:?}", cur_inherited.rare().unwrap().container_fonts);
    assert!(dbg.starts_with('['));
    drop(cur_inherited);
}

#[test]
fn full_cascade_media_layer_gating_and_lowered_comma_media_lists() {
    let env = Environment::full_cascade();
    let facts = Facts::standalone(NodeFacts::new("div").with_id("t"));
    let inherited = Inherited::root(&env);

    // 1. 样式表路径：全非法或 `,` 空前奏不注册内部 `@layer`，空前奏与含合法分支的逗号列表正常注册。
    let css = r"
        @media (invalid $$$) { @layer bad-media; }
        @media , { @layer comma-only; }
        @media (min-width: 1px), (invalid $$$) { @layer good-media; }
        @media { @layer empty-media; }
        @layer later;
        @layer bad-media { #t { order: 10; } }
        @layer comma-only { #t { z-index: 10; } }
        @layer good-media { #t { padding-top: 10px; } }
        @layer empty-media { #t { padding-bottom: 10px; } }
        @layer later { #t { order: 20; z-index: 20; padding-top: 20px; padding-bottom: 20px; } }
    ";
    let tr = resolve_css(css, &facts, &inherited, None, &env);
    // `bad-media` 与 `comma-only` 未在 `@media` 内激活，因而在 `later` 之后才首次声明 -> 覆盖 `later`（10 胜出）。
    assert_eq!(tr.computed_value("order"), "10");
    assert_eq!(tr.computed_value("z-index"), "10");
    // `good-media` 与 `empty-media` 在 `later` 之前激活 -> `later` 胜出（20px 胜出）。
    assert_eq!(tr.computed_value("padding-top"), "20px");
    assert_eq!(tr.computed_value("padding-bottom"), "20px");

    // 2. 结构化下沉路径 `push_lowered_rule`：支持空 `@media` 与混合合法/非法逗号列表，拒绝未闭合注释或括号。
    let mut builder = super::SheetBuilder::for_lowered_rules();
    assert_eq!(
        builder
            .push_lowered_rule(
                0,
                "#t",
                &[("@media".to_owned(), String::new())],
                &[("order".to_owned(), "7".to_owned(), false)],
                None,
            )
            .unwrap(),
        vec![0]
    );
    assert_eq!(
        builder
            .push_lowered_rule(
                1,
                "#t",
                &[(
                    "@media".to_owned(),
                    "(min-width: 1px), (invalid $$$)".to_owned(),
                )],
                &[("z-index".to_owned(), "9".to_owned(), false)],
                None,
            )
            .unwrap(),
        vec![0]
    );
    for dead_media in [
        "/*unterminated",
        "(min-width: 1px), /*unterminated",
        "(min-width: 1px), (invalid [",
        "(min-width: 1px), \"unterminated",
        ",",
    ] {
        assert!(
            builder
                .push_lowered_rule(
                    2,
                    "#t",
                    &[
                        ("@media".to_owned(), dead_media.to_owned()),
                        ("@layer".to_owned(), "should-not-register".to_owned()),
                    ],
                    &[("padding-left".to_owned(), "5px".to_owned(), false)],
                    None,
                )
                .unwrap()
                .is_empty(),
            "dead lowered `@media {dead_media}` must not emit rules"
        );
    }
    let lowered_sheet = builder.build();
    let lowered_layers = StyleLayers {
        utilities: &[&lowered_sheet],
        ..StyleLayers::EMPTY
    };
    let res = Resolve::resolve_layers(&lowered_layers, &facts, &inherited, None, &env).unwrap();
    assert_eq!(res.layout.order, 7);
    assert_eq!(res.layout.z_index, ZIndexVal::Integer(9));
    assert_eq!(res.layout.padding.left, LengthPercentage::Px(FixedPx::ZERO));
}

#[test]
fn css_nul_preprocessing_normalizes_style_query_attr_type_star_and_theme_vars() {
    let mut env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        concat!(
            ".p { --x: a\0b; }\n",
            "@container style(--x: a\0b) { .c { order: 31; } }\n",
            "@container style(--x: a\u{FFFD}b) { .c { z-index: 32; } }\n",
            ".a { --from-attr: attr(data-v type(*)); --from-theme: var(--t); }\n",
        ),
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut theme = ThemeVars::new();
    theme.insert("--t", "x\0y").unwrap();
    env.theme_vars = Arc::new(theme);
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let parent_facts = Facts::standalone(NodeFacts::new("div").with_class("p"));
    let parent =
        Resolve::resolve_layers(&layers, &parent_facts, &Inherited::root(&env), None, &env)
            .unwrap();
    let child_inherited = Inherited::from_parent(&parent);
    let child_facts = Facts::standalone(NodeFacts::new("div").with_class("c"));
    let child =
        Resolve::resolve_layers(&layers, &child_facts, &child_inherited, None, &env).unwrap();
    assert_eq!(child.layout.order, 31);
    assert_eq!(child.layout.z_index, ZIndexVal::Integer(32));

    let attr_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("a")
            .with_attr("data-v", "p\0q"),
    );
    let attr_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &attr_facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(attr_tr.computed_value("--from-attr"), "p\u{FFFD}q");
    assert_eq!(attr_tr.computed_value("--from-theme"), "x\u{FFFD}y");

    // 校验 `\0 -> \u{FFFD}` 3× UTF-8 膨胀不会绕过 `MAX_VAR_EXPANDED_BYTES` 预算。
    let huge_nul = "\0".repeat(30_000);
    let dos_facts = Facts::standalone(
        NodeFacts::new("div")
            .with_class("a")
            .with_attr("data-v", huge_nul),
    );
    let err = Resolve::resolve_layers(&layers, &dos_facts, &Inherited::root(&env), None, &env)
        .expect_err(
            "30,000 NULs expand to 90,000 UTF-8 bytes and must trip MAX_VAR_EXPANDED_BYTES",
        );
    assert!(matches!(err, ResolveError::EvalDepthExceeded { .. }));
}

#[test]
fn current_untraced_large_percent_preserves_percent_exact_and_matches_traced() {
    use super::types::{LengthPercentage, SizeValue};

    let sheet = CompiledSheet::parse_css(
        ".big { width: 300000%; } @keyframes grow { to { width: 300000%; } }",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("div").with_class("big"));
    let untraced =
        Resolve::resolve_layers(&layers, &facts, &Inherited::root(&env), None, &env).unwrap();
    let traced =
        Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(&env), None, &env)
            .unwrap()
            .style;
    assert_eq!(untraced.layout.width, traced.layout.width);
    assert!(matches!(
        untraced.layout.width,
        SizeValue::Length(LengthPercentage::Math(_))
    ));
    let timeline = super::animate_keyframes::CompiledKeyframeTimeline::compile(
        &sheet.keyframes()[0],
        &untraced,
        &env,
    );
    let to_stop = timeline.stops.last().expect("grow keyframe has `to` stop");
    assert_eq!(to_stop.style.layout.width, traced.layout.width);
}

#[test]
fn direct_var_pure_literal_theme_var_still_enforces_max_var_expanded_bytes() {
    let mut tv = ThemeVars::new();
    tv.insert("--big", format!("{}red", " ".repeat(70_000)))
        .unwrap();
    let env = Environment {
        theme_vars: Arc::new(tv),
        ..Environment::new()
    };
    let sheet =
        CompiledSheet::parse_css(".a { color: var(--big); }", CapabilityMatrix::CURRENT).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(NodeFacts::new("div").with_class("a"));
    let err = Resolve::resolve_layers(&layers, &facts, &Inherited::root(&env), None, &env)
        .expect_err("70 KiB direct_var theme substitution must trip MAX_VAR_EXPANDED_BYTES");
    assert!(matches!(err, ResolveError::EvalDepthExceeded { .. }));
}
