//! `FULL_CASCADE` 预代换 `var()`、`attr()` 完整类型/单位与 `<url>` 安全边界、
//! `ParseInput::StyleText` 对称性、`direction: revert` 与 `dir` 表现提示、
//! `counter()`/`symbols()`、系统字体简写、动画/过渡负 `calc()` 夹紧、
//! `font-family` CSSOM 序列化与 [`PropertySyntax`] 深树防栈溢出回归测试。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::property_syntax::{matches_public_syntax_runtime, validate_syntax_value};
use super::{
    CapabilityMatrix, CascadeDirection, ColorRgba, ColorSchemePref, CompiledSheet,
    ContainerTypeFact, ElementTree, Environment, Facts, FixedPx, Inherited, InlineDecl, NodeFacts,
    Parse, ParseInput, PropertySyntax, Resolve, ResolveTrace, StyleLayers, SystemColorPalette,
};

fn resolve_full(css: &str, node: NodeFacts, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(node);
    Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(env), None, env).unwrap()
}

#[test]
fn full_cascade_preserves_pre_substitution_var_raw_tokens_everywhere() {
    let env = Environment::full_cascade();

    // 1. 样式表规则：`calc()` 内部含运算符/右操作数的 `var()` 推迟至代换期求值。
    let tr_rhs = resolve_full(
        ".box { --rhs: + 20px; width: calc(10px var(--rhs)); }",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr_rhs.computed_value("width"), "30px");

    let tr_op = resolve_full(
        ".box { --op: +; width: calc(10px var(--op) 20px); }",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr_op.computed_value("width"), "30px");

    // 2. 内联声明（`InlineDecl::parse_css` 与 `Parse::run(StyleText)`）与 `FULL_CASCADE` 规则一致。
    let inline_decls = InlineDecl::parse_css(
        "--rhs: + 20px; width: calc(10px var(--rhs));",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_inline = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            inline: &inline_decls,
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_inline.computed_value("width"), "30px");

    let style_sheet = Parse::run(
        ParseInput::StyleText("--op: +; width: calc(10px var(--op) 20px);"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_style_text = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&style_sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_style_text.computed_value("width"), "30px");

    // 3. `@supports` 真值表对齐 Chrome 158 与 W3C CSS Variables 1。
    for expected_true in [
        "(width: calc(10px var(--rhs)))",
        "(width: calc(10px var(--op) 20px))",
        "(color: rgb(var(--x) garbage))",
        "(background: , var(--a))",
        "(color: red, var(--a),)",
        "(width: var(--a, {foo}))",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(expected_true)
                .unwrap(),
            "expected `@supports {expected_true}` to be true"
        );
    }
    for expected_false in [
        "(width: var(--a) {foo})",
        "(width: var(foo))",
        "(unknown-prop: var(--x))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(expected_false)
                .unwrap(),
            "expected `@supports {expected_false}` to be false"
        );
    }

    // 4. `CapabilityMatrix::CURRENT` 仍严格拒绝非常规未解析 `var()` 片段。
    assert!(
        CompiledSheet::parse_css(
            ".box { width: calc(10px var(--rhs)); }",
            CapabilityMatrix::CURRENT
        )
        .is_err()
    );
    assert!(
        CompiledSheet::parse_css(".box { width: , var(--a); }", CapabilityMatrix::CURRENT).is_err()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css("width", "calc(10px var(--rhs))")
            .is_ok()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css("color", "var(foo)")
            .is_err()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_inline_style_css("width: calc(10px var(--rhs));")
            .is_ok()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_inline_style_css("color: var(foo); width: calc(10px var(--rhs));")
            .is_err()
    );
}

#[test]
fn parse_style_text_full_cascade_matches_inline_decl_recovery_and_attr() {
    let env = Environment::full_cascade();

    let sheet_attr = Parse::run(
        ParseInput::StyleText("width: calc(attr(data-w px, 10px) + 5px)"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_attr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet_attr],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_attr("data-w", "25")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_attr.computed_value("width"), "30px");

    let sheet_recover = Parse::run(
        ParseInput::StyleText("color: var(foo); padding-top: 1px; --bad: var(); --ok: 12px;"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_recover = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet_recover],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_recover.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(tr_recover.computed_value("padding-top"), "1px");
    assert_eq!(tr_recover.computed_value("--ok"), "12px");
    assert_eq!(tr_recover.computed_value("--bad"), "");
}

#[test]
fn attr_number_units_wide_keywords_case_and_url_security_match_chrome() {
    let env = Environment {
        viewport_width: FixedPx::from_px_i32(1000),
        viewport_height: FixedPx::from_px_i32(800),
        ..Environment::full_cascade()
    };

    // 1. `attr(<name> number, <fallback>)`
    for (attr_val, expected_opacity) in [
        ("0.25", "0.25"),
        ("+0.25", "0.25"),
        (".25", "0.25"),
        ("25e-2", "0.25"),
        ("0.25 ", "0.25"),
        ("-0.25", "0"),
        (" 0.25", "0.7"),
        ("10px", "0.7"),
        ("calc(1 + 1)", "0.7"),
        ("NaN", "0.7"),
        ("infinity", "0.7"),
        ("", "0.7"),
    ] {
        let tr = resolve_full(
            ".box { opacity: attr(data-n number, 0.7); }",
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-n", attr_val),
            &env,
        );
        assert_eq!(
            tr.computed_value("opacity"),
            expected_opacity,
            "attr(data-n number) for `{attr_val}`"
        );
    }
    // 有效 `number` 在需要 `<length>` 的属性上应进入 IACVT，而非误走回退 `20px`。
    let tr_num_iacvt = resolve_full(
        ".box { width: 15px; width: attr(data-n number, 20px); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-n", "0.25"),
        &env,
    );
    assert_eq!(tr_num_iacvt.computed_value("width"), "auto");

    // 2. 12 个新增视口单位 + 6 个容器查询单位
    for (unit, expected_px) in [
        ("svi", "100px"),
        ("svb", "80px"),
        ("svmin", "80px"),
        ("svmax", "100px"),
        ("lvi", "100px"),
        ("lvb", "80px"),
        ("lvmin", "80px"),
        ("lvmax", "100px"),
        ("dvi", "100px"),
        ("dvb", "80px"),
        ("dvmin", "80px"),
        ("dvmax", "100px"),
    ] {
        let tr = resolve_full(
            &format!(".box {{ width: attr(data-w {unit}, 99px); }}"),
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-w", "10"),
            &env,
        );
        assert_eq!(
            tr.computed_value("width"),
            expected_px,
            "attr(data-w {unit})"
        );
    }

    let mut tree = ElementTree::new();
    let container = tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::Size,
                Vec::new(),
                Some((FixedPx::from_px_i32(400), FixedPx::from_px_i32(200))),
            ),
        )
        .unwrap();
    let child = tree
        .add_node(
            Some(container),
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-w", "10"),
        )
        .unwrap();
    let child_facts = Facts::in_tree(Arc::new(tree), child);
    for (unit, expected_px) in [
        ("cqw", "40px"),
        ("cqh", "20px"),
        ("cqi", "40px"),
        ("cqb", "20px"),
        ("cqmin", "20px"),
        ("cqmax", "40px"),
    ] {
        let sheet = CompiledSheet::parse_css(
            &format!(".box {{ width: attr(data-w {unit}, 99px); }}"),
            CapabilityMatrix::FULL_CASCADE,
        )
        .unwrap();
        let tr = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            },
            &child_facts,
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            tr.computed_value("width"),
            expected_px,
            "attr(data-w {unit})"
        );
    }

    // 3. `attr(... type(*))` 拒绝全部 5 个 CSS-wide 关键字（大小写不敏感）。
    let parent_blue = resolve_full(
        ".p { color: rgb(0, 0, 255); }",
        NodeFacts::new("div").with_class("p"),
        &env,
    );
    let parent_inherited = Inherited::from_parent(&parent_blue.style);
    for kw in ["initial", "INHERIT", "unset", "revert", "Revert-Layer"] {
        let sheet_fb = CompiledSheet::parse_css(
            "@layer l1, l2; \
             @layer l1 { .box { color: rgb(0, 128, 0); --v: lower; } } \
             @layer l2 { .box { color: attr(data-c type(*), rgb(255, 0, 0)); --v: attr(data-c type(*), fb); } }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .unwrap();
        let tr_fb = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet_fb],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(
                NodeFacts::new("div")
                    .with_class("box")
                    .with_attr("data-c", kw),
            ),
            &parent_inherited,
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            tr_fb.computed_value("color"),
            "rgb(255, 0, 0)",
            "type(*) fallback color for `{kw}`"
        );
        assert_eq!(
            tr_fb.computed_value("--v"),
            "fb",
            "type(*) fallback custom prop for `{kw}`"
        );

        let sheet_nofb = CompiledSheet::parse_css(
            "@layer l1, l2; \
             @layer l1 { .box { color: rgb(0, 128, 0); } } \
             @layer l2 { .box { color: attr(data-c type(*)); } }",
            CapabilityMatrix::FULL_CASCADE,
        )
        .unwrap();
        let tr_nofb = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet_nofb],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(
                NodeFacts::new("div")
                    .with_class("box")
                    .with_attr("data-c", kw),
            ),
            &parent_inherited,
            None,
            &env,
        )
        .unwrap();
        assert_eq!(
            tr_nofb.computed_value("color"),
            "rgb(0, 0, 255)",
            "type(*) without fallback must be IACVT (inherit parent blue), not unwind @layer for `{kw}`"
        );
    }

    // 4. `type(<LENGTH>)` 大小写敏感拒绝；`type(<url>)` 安全禁令拒绝（而 `@property` 仍接受 `<url>`）。
    for rejected in [
        "(width: attr(data-w type(<LENGTH>), 99px))",
        "(width: attr(data-w type(<Number>), 99px))",
        "(background-image: attr(data-u type(<url>), url(a.png)))",
        "(color: attr(data-u type(<url> | <color>), red))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(rejected)
                .unwrap(),
            "expected `@supports {rejected}` to be false"
        );
    }
    let tr_case = resolve_full(
        ".box { width: 50px; width: attr(data-w type(<LENGTH>), 99px); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-w", "20px"),
        &env,
    );
    assert_eq!(tr_case.computed_value("width"), "50px");
    let tr_prop_url = resolve_full(
        "@property --u { syntax: \"<url>\"; inherits: false; initial-value: url(\"a.png\"); } .box {}",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr_prop_url.computed_value("--u"), "url(\"a.png\")");
}

#[test]
fn direction_revert_unwinds_html_dir_hint_and_records_trace() {
    let env = Environment::full_cascade();

    // `<div dir="rtl">` + `direction: revert` -> 回滚整个 Author 原点（含 `dir` 表现提示）至继承 `ltr`。
    let tr_rev = resolve_full(
        ".box { direction: revert; }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("dir", "rtl"),
        &env,
    );
    assert_eq!(tr_rev.style.props.direction, CascadeDirection::Ltr);
    let trace_rev = tr_rev
        .properties
        .get("direction")
        .expect("direction trace recorded after revert");
    assert_eq!(trace_rev.value, "ltr");
    assert_eq!(trace_rev.winner, None);
    assert!(!trace_rev.invalid_at_computed_value_time);

    // `<div dir="rtl">` + `direction: revert-layer` -> 保留 `dir="rtl"` 表现提示。
    let tr_rl = resolve_full(
        ".box { direction: revert-layer; }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("dir", "rtl"),
        &env,
    );
    assert_eq!(tr_rl.style.props.direction, CascadeDirection::Rtl);
    let trace_rl = tr_rl
        .properties
        .get("direction")
        .expect("direction trace recorded after revert-layer");
    assert_eq!(trace_rl.value, "rtl");
    assert_eq!(trace_rl.winner, None);

    // 父 `rtl` 下的 `<div dir="ltr">`：`revert` -> `rtl`，`revert-layer` -> `ltr`，间接 `var()` 同理。
    let parent_rtl = resolve_full(
        ".p { direction: rtl; }",
        NodeFacts::new("div").with_class("p"),
        &env,
    );
    let parent_inherited = Inherited::from_parent(&parent_rtl.style);
    let child_sheet_rev = CompiledSheet::parse_css(
        ".box { direction: var(--missing, revert); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_child_rev = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&child_sheet_rev],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("dir", "ltr"),
        ),
        &parent_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_child_rev.style.props.direction, CascadeDirection::Rtl);
    assert_eq!(
        tr_child_rev.properties.get("direction").unwrap().winner,
        None
    );

    let child_sheet_rl = CompiledSheet::parse_css(
        ".box { direction: var(--missing, revert-layer); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let tr_child_rl = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&child_sheet_rl],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("dir", "ltr"),
        ),
        &parent_inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_child_rl.style.props.direction, CascadeDirection::Ltr);
    assert_eq!(
        tr_child_rl.properties.get("direction").unwrap().winner,
        None
    );
}

#[test]
fn counter_symbols_and_list_style_match_chrome() {
    let env = Environment::full_cascade();

    for rejected in [
        r#"(content: counter(c, "str"))"#,
        r#"(content: counters(c, ".", "str"))"#,
        r#"(content: counter(c, symbols(bad "*")))"#,
        r#"(content: counter(c, symbols(cyclic)))"#,
        r#"(content: counter(c, symbols(numeric "0")))"#,
        r#"(content: counter(initial))"#,
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(rejected)
                .unwrap(),
            "expected `@supports {rejected}` to be false"
        );
    }

    for accepted in [
        r#"(content: counter(none))"#,
        r#"(content: counter(c, symbols(cyclic "*")))"#,
        r#"(content: counters(c, ".", symbols(cyclic "*")))"#,
        r#"(content: counter(c, symbols("*")))"#,
        r#"(content: counter(c, symbols(numeric "0" "1")))"#,
        r#"(list-style-type: "str")"#,
        r#"(list-style-type: symbols(cyclic "*"))"#,
        r#"(list-style: symbols(cyclic "*"))"#,
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(accepted)
                .unwrap(),
            "expected `@supports {accepted}` to be true"
        );
    }

    let tr = resolve_full(
        r#".box { content: "old"; content: counter(c, "str"); }"#,
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr.computed_value("content"), "\"old\"");
}

#[test]
fn system_font_shorthands_and_font_family_cssom_serialization() {
    let env = Environment {
        registered_fonts: Some(Arc::from(["Inter".to_owned()])),
        ..Environment::full_cascade()
    };

    for (kw, expected_size) in [
        ("caption", "16px"),
        ("icon", "16px"),
        ("message-box", "16px"),
        ("menu", "12px"),
        ("small-caption", "12px"),
        ("status-bar", "12px"),
        ("MENU", "12px"),
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(&format!("(font: {kw})"))
                .unwrap(),
            "expected `@supports (font: {kw})` to be true"
        );
        let tr = resolve_full(
            &format!(
                ".box {{ font-style: italic; font-weight: 700; line-height: 2; font: {kw}; }}"
            ),
            NodeFacts::new("div").with_class("box"),
            &env,
        );
        assert_eq!(tr.computed_value("font-size"), expected_size);
        assert_eq!(tr.computed_value("font-style"), "normal");
        assert_eq!(tr.computed_value("font-weight"), "400");
        assert_eq!(tr.computed_value("line-height"), "normal");
        assert_eq!(tr.computed_value("font-family"), "system-ui");
    }

    // 后续 `font-size` 仅覆盖字号；非法组合形式必须被拒绝；`font: 16px menu` 把 `menu` 视为字体族名。
    let tr_override = resolve_full(
        ".box { font: menu; font-size: 20px; }",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr_override.computed_value("font-size"), "20px");
    assert_eq!(tr_override.computed_value("font-family"), "system-ui");

    for bad in [
        "(font: menu 16px)",
        "(font: bold menu)",
        "(font: menu / 2)",
        "(font: italic menu)",
        "(font: menu, sans-serif)",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "expected `@supports {bad}` to be false"
        );
    }
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(font: 16px menu)")
            .unwrap()
    );
    // S08：`CapabilityMatrix::CURRENT` 已支持 `font` 系统字体简写并拒绝非法系统字体组合。
    assert!(CompiledSheet::parse_css(".box { font: menu; }", CapabilityMatrix::CURRENT).is_ok());
    assert!(
        CompiledSheet::parse_css(".box { font: bold menu; }", CapabilityMatrix::CURRENT).is_err()
    );

    // Chrome 158 `font-family` CSSOM 引号规范化矩阵。
    let env_unrestricted = Environment::full_cascade();
    let tr_ff = resolve_full(
        r#".box { font-family: "Inter", "system-ui", "initial", "default", "123", "a+b", "Foo_Bar", Foo  Bar, SANS-SERIF; }"#,
        NodeFacts::new("div").with_class("box"),
        &env_unrestricted,
    );
    assert_eq!(
        tr_ff.computed_value("font-family"),
        r#"Inter, "system-ui", "initial", "default", "123", "a+b", Foo_Bar, "Foo Bar", sans-serif"#
    );
}

#[test]
fn animation_and_transition_negative_calc_clamping_matches_chrome() {
    let env = Environment::full_cascade();

    // CSS Values 4 范围夹紧：负 `calc()` 时间在解析期合法、计算值期夹紧到 0s，而非整条简写丢弃；
    // 只有字面量双负时间（如 `-1s -2s`）或字面量负 `*-duration` 才在解析期丢弃。
    for (decl, exp_name, exp_dur, exp_delay) in [
        ("animation: foo calc(-1s);", "foo", "0s", "0s"),
        ("animation: foo -1s;", "foo", "0s", "-1s"),
        ("animation: foo calc(-1s) 2s;", "foo", "0s", "2s"),
        ("animation: foo 2s calc(-1s);", "foo", "2s", "-1s"),
        ("animation: foo calc(-1s) calc(-2s);", "foo", "0s", "-2s"),
        ("animation: foo -1s 2s;", "foo", "2s", "-1s"),
        ("animation: foo 2s -1s;", "foo", "2s", "-1s"),
        ("animation: foo -1s -2s;", "init", "5s", "1s"),
        ("animation: foo -1s calc(-2s);", "foo", "0s", "-1s"),
        ("animation: foo calc(-1s) -2s;", "foo", "0s", "-2s"),
        ("animation: foo calc(NaN * 1s);", "foo", "0s", "0s"),
    ] {
        let css = format!(".box {{ animation: init 5s 1s; {decl} }}");
        let tr = resolve_full(&css, NodeFacts::new("div").with_class("box"), &env);
        assert_eq!(
            (
                tr.computed_value("animation-name"),
                tr.computed_value("animation-duration"),
                tr.computed_value("animation-delay"),
            ),
            (
                exp_name.to_owned(),
                exp_dur.to_owned(),
                exp_delay.to_owned()
            ),
            "animation case `{decl}`"
        );
    }

    let tr_tr = resolve_full(
        ".box { transition: opacity 5s 1s; transition: transform calc(-1s); }",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr_tr.computed_value("transition-property"), "transform");
    assert_eq!(tr_tr.computed_value("transition-duration"), "0s");
    assert_eq!(tr_tr.computed_value("transition-delay"), "0s");

    let tr_tr_bad = resolve_full(
        ".box { transition: opacity 5s 1s; transition: transform -1s -2s; }",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr_tr_bad.computed_value("transition-property"), "opacity");
    assert_eq!(tr_tr_bad.computed_value("transition-duration"), "5s");
    assert_eq!(tr_tr_bad.computed_value("transition-delay"), "1s");
}

#[test]
fn property_syntax_deep_trees_do_not_overflow_stack() {
    let mut mult = PropertySyntax::Length;
    for _ in 0..100_000 {
        mult = PropertySyntax::Multiplier(Box::new(mult), '+');
    }
    let mult_clone = mult.clone();
    assert_eq!(mult, mult_clone);
    let mut h1 = DefaultHasher::new();
    let mut h2 = DefaultHasher::new();
    mult.hash(&mut h1);
    mult_clone.hash(&mut h2);
    assert_eq!(h1.finish(), h2.finish());
    let dbg_str = format!("{mult:?}");
    assert!(dbg_str.starts_with("Multiplier("));
    assert!(!matches_public_syntax_runtime(
        &mult,
        &zenui_css_value_parse::value::CssValue::Number(1.0),
        "1",
        true,
    ));
    drop(mult_clone);
    drop(mult);

    let mut union = PropertySyntax::Length;
    for _ in 0..100_000 {
        union = PropertySyntax::Union(vec![union]);
    }
    let union_clone = union.clone();
    assert_eq!(union, union_clone);
    let calc = CalcContext {
        root_font_size_px: 16.0,
        elem_font_size_px: 16.0,
        root_line_height_px: 19.2,
        elem_line_height_px: 19.2,
        viewport_width_px: 1024.0,
        viewport_height_px: 768.0,
        container_width_px: Some(1024.0),
        container_height_px: Some(768.0),
        cq_w_is_viewport_fallback: false,
        cq_h_is_viewport_fallback: false,
        track_viewport_use: false,
        text_scale: 1.0,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let color_ctx = ColorEvalCtx {
        current_color: EvaluatedColor::from_rgba8(ColorRgba::BLACK),
        system_colors: SystemColorPalette::default(),
        used_color_scheme: ColorSchemePref::Light,
        calc,
    };
    assert_eq!(
        validate_syntax_value(&union, "12px", &calc, &color_ctx, true).as_deref(),
        Some("12px")
    );
    drop(union_clone);
    drop(union);
}

#[test]
fn push_lowered_rule_enforces_current_capability_matrix_for_layer_at_rules_and_selectors() {
    let color_red = vec![("color".to_owned(), "red".to_owned(), false)];

    // 1. `CapabilityMatrix::CURRENT` 下 `@layer`（含匿名层与不成立 `@supports` 内的 `@layer`）必须返回 `Err`。
    for at_rules in [
        vec![("@layer".to_owned(), "foo".to_owned())],
        vec![("@layer".to_owned(), String::new())],
        vec![
            (
                "@supports".to_owned(),
                "(backdrop-filter: blur(8px))".to_owned(),
            ),
            ("@layer".to_owned(), "foo".to_owned()),
        ],
        vec![("@scope".to_owned(), "(.card)".to_owned())],
        vec![("@media".to_owned(), "(aspect-ratio > 1)".to_owned())],
        vec![("@starting-style".to_owned(), "extra".to_owned())],
    ] {
        let mut cur = super::SheetBuilder::new(CapabilityMatrix::CURRENT);
        assert!(
            cur.push_lowered_rule(0, ".a", &at_rules, &color_red, None)
                .is_err(),
            "CURRENT capability matrix must reject at-rules {at_rules:?}"
        );
    }

    // 2. 受限选择器（HTML 标签名、`:lang(en)`）在 `CURRENT` 下必须报错而非静默丢弃。
    for sel in ["div", ":lang(en)"] {
        let mut cur = super::SheetBuilder::new(CapabilityMatrix::CURRENT);
        assert!(
            cur.push_lowered_rule(0, sel, &[], &color_red, None)
                .is_err(),
            "CURRENT capability matrix must reject restricted selector `{sel}`"
        );
    }

    // 3. `FULL_CASCADE` 正常接受 `@layer` 并静默剪枝未知 `@scope`。
    let mut full = super::SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    let kept = full
        .push_lowered_rule(
            0,
            ".a",
            &[("@layer".to_owned(), "foo".to_owned())],
            &color_red,
            None,
        )
        .expect("FULL_CASCADE accepts @layer");
    assert_eq!(kept, vec![0]);
    let pruned = full
        .push_lowered_rule(
            1,
            ".b",
            &[("@scope".to_owned(), "(.card)".to_owned())],
            &color_red,
            None,
        )
        .expect("FULL_CASCADE prunes unsupported @scope");
    assert!(pruned.is_empty());
}

#[test]
fn isolated_lowered_rule_and_property_recover_unterminated_delimiters_while_keeping_depth_caps() {
    let mut builder = super::SheetBuilder::for_lowered_rules();

    // 1. 隔离规则中的未闭合注释/字符串/括号仅丢弃该条畸形声明，同条规则的合法声明继续存活。
    let kept = builder
        .push_lowered_rule(
            0,
            ".ok",
            &[],
            &[
                ("color".to_owned(), "/*unterminated".to_owned(), false),
                ("content".to_owned(), "\"unterminated".to_owned(), false),
                ("background".to_owned(), "url(abc".to_owned(), false),
                ("width".to_owned(), "calc(10px".to_owned(), false),
                ("padding-top".to_owned(), "12px".to_owned(), false),
            ],
            None,
        )
        .expect("unterminated delimiters in isolated decls must not abort batch");
    assert_eq!(kept, vec![4]);

    // 2. 选择器与 at-rule 参数中的未闭合分隔符仅丢弃该规则。
    assert!(
        builder
            .push_lowered_rule(
                1,
                ".a[data-x=\"unterminated",
                &[],
                &[("color".to_owned(), "red".to_owned(), false)],
                None,
            )
            .expect("unterminated selector recovers")
            .is_empty()
    );
    assert!(
        builder
            .push_lowered_rule(
                2,
                ".a",
                &[("@media".to_owned(), "(min-width: /*".to_owned())],
                &[("color".to_owned(), "red".to_owned(), false)],
                None,
            )
            .expect("unterminated @media recovers")
            .is_empty()
    );

    // 3. `@property` 描述符中的未闭合分隔符仅丢弃坏描述符，合法注册不受波及。
    builder
        .push_lowered_property(
            "--good",
            &[
                ("syntax".to_owned(), "\"<color>\"".to_owned()),
                ("inherits".to_owned(), "false".to_owned()),
                ("initial-value".to_owned(), "red".to_owned()),
                ("initial-value".to_owned(), "/*unterminated".to_owned()),
            ],
        )
        .expect("unterminated @property descriptor recovers");
    let sheet = builder.build();
    assert_eq!(sheet.rule_count(), 1);
    assert_eq!(sheet.property_count(), 1);

    // 4. 真实资源/嵌套深度硬上限（> MAX_VALUE_DEPTH）仍返回 `Err`。
    let mut deep_builder = super::SheetBuilder::for_lowered_rules();
    let deep_val = format!("{}1px{}", "(".repeat(70), ")".repeat(70));
    let err = deep_builder
        .push_lowered_rule(
            0,
            ".ok",
            &[],
            &[("width".to_owned(), deep_val, false)],
            None,
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("exceeds maximum"),
        "expected hard nesting depth error, got {err}"
    );
}

#[test]
fn property_transform_list_and_function_canonicalize_zero_units_case_and_scale_percentages() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --tr { syntax: "<transform-list>"; inherits: false; initial-value: translate(0px); }
        @property --tf { syntax: "<transform-function>"; inherits: false; initial-value: translate(0px); }
        @property --t0 { syntax: "<transform-list>"; inherits: false; initial-value: translateX(0); }
        @property --tr-calc { syntax: "<transform-list>"; inherits: false; initial-value: scale(1); }
        .a {
            --tr: TRANSLATE(0, 10px) ROTATE(0) rotate3d(1, 0, 0, 0) skew(0, 0) PERSPECTIVE(0) PERSPECTIVE(NONE) SCALE(50%) scale3d(50%, 100%, 200%) MATRIX(1, 0, 0, 1, 0, 0);
            --tf: SCALE(50%, 125%);
            --tr-calc: scale(calc(50% + 25%));
            transform: SCALE(50%) scaleX(200%) scale(calc(50% + 25%));
        }
    "#;
    let tr = resolve_full(css, NodeFacts::new("div").with_class("a"), &env);
    assert_eq!(
        tr.computed_value("--tr"),
        "translate(0px, 10px) rotate(0deg) rotate3d(1, 0, 0, 0deg) skew(0deg, 0deg) perspective(0px) perspective(none) scale(0.5) scale3d(0.5, 1, 2) matrix(1, 0, 0, 1, 0, 0)"
    );
    assert_eq!(tr.computed_value("--tf"), "scale(0.5, 1.25)");
    assert_eq!(tr.computed_value("--t0"), "translateX(0px)");
    assert_eq!(tr.computed_value("--tr-calc"), "scale(75%)");
    assert_eq!(
        tr.computed_value("transform"),
        "scale(0.5) scaleX(2) scale(75%)"
    );
}

#[test]
fn preserved_current_color_relative_colors_canonicalize_aliases_xyz_and_case() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --c1 { syntax: "<color>"; inherits: false; initial-value: black; }
        @property --c2 { syntax: "<color>"; inherits: false; initial-value: black; }
        @property --c3 { syntax: "<color>"; inherits: false; initial-value: black; }
        @property --c4 { syntax: "<color>"; inherits: false; initial-value: black; }
        @property --c5 { syntax: "<color>"; inherits: false; initial-value: black; }
        .a {
            --c1: rgba(from currentColor r g b / 0.5);
            --c2: hsla(from currentColor h s l / 50%);
            --c3: RGB(FROM CURRENTCOLOR R G B / ALPHA);
            --c4: COLOR(FROM CURRENTCOLOR XYZ X Y Z / NONE);
            --c5: OKLCH(FROM CURRENTCOLOR calc(L * 1) C H);
        }
    "#;
    let tr = resolve_full(css, NodeFacts::new("div").with_class("a"), &env);
    assert_eq!(
        tr.computed_value("--c1"),
        "rgb(from currentcolor r g b / 0.5)"
    );
    assert_eq!(
        tr.computed_value("--c2"),
        "hsl(from currentcolor h s l / 50%)"
    );
    assert_eq!(
        tr.computed_value("--c3"),
        "rgb(from currentcolor r g b / alpha)"
    );
    assert_eq!(
        tr.computed_value("--c4"),
        "color(from currentcolor xyz-d65 x y z / none)"
    );
    assert_eq!(
        tr.computed_value("--c5"),
        "oklch(from currentcolor calc(l * 1) c h)"
    );
}

#[test]
fn push_lowered_rule_desugars_top_level_nesting_and_records_layers() {
    let env = Environment::full_cascade();
    let mut builder = super::SheetBuilder::for_lowered_rules();
    // 1. 顶层 `&` 必须脱糖为 `:where(:scope)`（匹配 `:scope` 且特异度 0,0,0），`:not(&)` 不得误匹配根/作用域。
    let k1 = builder
        .push_lowered_rule(
            0,
            "&",
            &[],
            &[("color".to_owned(), "rgb(1, 2, 3)".to_owned(), false)],
            None,
        )
        .unwrap();
    let k2 = builder
        .push_lowered_rule(
            1,
            ":not(&)",
            &[],
            &[("padding-top".to_owned(), "99px".to_owned(), false)],
            None,
        )
        .unwrap();
    // 2. 即使选择器在 `FullCascade` 下非法，外层 `@layer` 声明顺序仍先记录。
    let k_bad = builder
        .push_lowered_rule(
            2,
            ".bad)",
            &[("@layer".to_owned(), "early".to_owned())],
            &[("margin-top".to_owned(), "1px".to_owned(), false)],
            None,
        )
        .unwrap();
    let k_late = builder
        .push_lowered_rule(
            3,
            ".x",
            &[("@layer".to_owned(), "late".to_owned())],
            &[("margin-top".to_owned(), "20px".to_owned(), false)],
            None,
        )
        .unwrap();
    let k_early = builder
        .push_lowered_rule(
            4,
            ".x",
            &[("@layer".to_owned(), "early".to_owned())],
            &[("margin-top".to_owned(), "10px".to_owned(), false)],
            None,
        )
        .unwrap();
    assert_eq!(k1, vec![0]);
    assert_eq!(k2, vec![0]);
    assert!(k_bad.is_empty());
    assert_eq!(k_late, vec![0]);
    assert_eq!(k_early, vec![0]);

    let sheet = builder.build();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let root_facts = Facts::standalone(
        NodeFacts::new("html")
            .with_class("x")
            .with_states(super::PseudoStateFlags::ROOT),
    );
    let tr = Resolve::resolve_layers_with_trace(
        &layers,
        &root_facts,
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr.computed_value("color"), "rgb(1, 2, 3)");
    assert_eq!(tr.computed_value("padding-top"), "0px");
    // `early` 在坏选择器规则上已先登记，故 `late` 层级高于 `early`，`20px` 胜出。
    assert_eq!(tr.computed_value("margin-top"), "20px");
}
