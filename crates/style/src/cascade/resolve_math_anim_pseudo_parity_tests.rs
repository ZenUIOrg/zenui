use std::sync::Arc;

use super::{
    CapabilityMatrix, CapabilityStatus, CompiledSheet, ElementTree, Environment, Facts, Inherited,
    LengthPercentage, NodeFacts, PseudoStateFlags, Resolve, ResolveTrace, SheetParseError,
    SizeValue, StyleLayers,
};

fn resolve_full_standalone(css: &str, node: NodeFacts, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse css");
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
    .expect("resolve")
}

#[test]
fn mod_rem_and_round_use_exact_fmod_without_cancellation_or_spurious_overflow() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --n { syntax: "<number>"; inherits: false; initial-value: -999; }
        @property --a { syntax: "<angle>"; inherits: false; initial-value: 0deg; }

        #m1 { --n: calc(mod(1e20, 0.3)); z-index: calc(mod(1e20, 0.3)); }
        #m2 { --n: calc(mod(-1e20, 0.3)); z-index: calc(mod(-1e20, 0.3)); }
        #m3 { --n: calc(mod(1e18, 3)); z-index: calc(mod(1e18, 3)); }
        #m4 { --n: calc(mod(-1e18, 3)); z-index: calc(mod(-1e18, 3)); }
        #m5 { --n: calc(mod(1e17, 7)); z-index: calc(mod(1e17, 7)); }
        #m6 { --n: calc(mod(pow(10, 308), 0.5) + 10); z-index: calc(mod(pow(10, 308), 0.5) + 10); }
        #m7 { --n: calc(mod(-1 * pow(10, 308), 0.5) + 10); z-index: calc(mod(-1 * pow(10, 308), 0.5) + 10); }
        #m8 { --n: calc(mod(1e308, 1e-300)); }
        #m9 { --n: calc(mod(-1e308, 1e-300)); }
        #m10 { --n: calc(mod(-1e-20, 1)); }

        #z1 { --a: atan2(mod(-0, 3), -1); }
        #z2 { --a: atan2(mod(0, -3), -1); }
        #z3 { --a: atan2(mod(-6, 3), -1); }
        #z4 { --a: atan2(mod(6, -3), -1); }
        #z5 { --a: atan2(rem(-0, 3), -1); }
        #z6 { --a: atan2(rem(-6, 3), -1); }
        #z7 { --a: atan2(round(up, -0.5, 1), -1); }
        #z8 { --a: atan2(round(nearest, -0.5, 1), -1); }
        #z9 { --a: atan2(round(to-zero, -0.5, 1), -1); }

        #r1 { --n: calc(round(up, 1e18, 1001) - 1e18); }
        #r2 { --n: calc(round(down, -1e18, 1001) + 1e18); }
        #r3 { --n: calc(round(up, pow(10, 20), 0.3) - pow(10, 20)); }
        #r4 { --n: calc(round(down, pow(10, 20), 0.3) - pow(10, 20)); }
        #r5 { --n: calc(round(nearest, pow(10, 20), 0.3) - pow(10, 20)); }
        #r6 { --n: calc(round(nearest, 1.5 * pow(10, 308), pow(10, 308))); }
        #r7 { --n: calc(round(nearest, -1.5 * pow(10, 308), pow(10, 308))); }
        #r8 { --n: calc(round(nearest, -1.6 * pow(10, 308), pow(10, 308))); }
        #r9 { --n: calc(round(nearest, 0.25, 0.1)); }
        #r10 { --n: calc(round(down, 0.3, 0.1)); }

        #def-mod { width: mod(100%, 30px); }
        #def-mod-big { width: mod(100%, 0.3px); }
        #def-round { width: round(up, 100%, 30px); }
    "#;
    let check = |id: &str, prop: &str| {
        resolve_full_standalone(css, NodeFacts::new("div").with_id(id), &env).computed_value(prop)
    };

    assert_eq!(check("m1", "--n"), "0.0434154");
    assert_eq!(check("m1", "z-index"), "0");
    assert_eq!(check("m2", "--n"), "0.256585");
    assert_eq!(check("m2", "z-index"), "0");
    assert_eq!(check("m3", "--n"), "1");
    assert_eq!(check("m3", "z-index"), "1");
    assert_eq!(check("m4", "--n"), "2");
    assert_eq!(check("m4", "z-index"), "2");
    assert_eq!(check("m5", "--n"), "5");
    assert_eq!(check("m5", "z-index"), "5");
    assert_eq!(check("m6", "--n"), "10");
    assert_eq!(check("m6", "z-index"), "10");
    assert_eq!(check("m7", "--n"), "10");
    assert_eq!(check("m7", "z-index"), "10");
    assert_eq!(check("m8", "--n"), "9.83572e-301");
    assert_eq!(check("m9", "--n"), "1.64284e-302");
    assert_eq!(check("m10", "--n"), "1");

    // 符号零：`atan2(+0, -1) == 180deg`，`atan2(-0, -1) == -180deg`。
    assert_eq!(check("z1", "--a"), "180deg");
    assert_eq!(check("z2", "--a"), "-180deg");
    assert_eq!(check("z3", "--a"), "180deg");
    assert_eq!(check("z4", "--a"), "-180deg");
    assert_eq!(check("z5", "--a"), "-180deg");
    assert_eq!(check("z6", "--a"), "-180deg");
    assert_eq!(check("z7", "--a"), "-180deg");
    assert_eq!(check("z8", "--a"), "-180deg");
    assert_eq!(check("z9", "--a"), "-180deg");

    assert_eq!(check("r1", "--n"), "1024");
    assert_eq!(check("r2", "--n"), "-1024");
    assert_eq!(check("r3", "--n"), "0");
    assert_eq!(check("r4", "--n"), "0");
    assert_eq!(check("r5", "--n"), "0");
    assert_eq!(check("r6", "--n"), "1.79769e+308");
    assert_eq!(check("r7", "--n"), "-1e+308");
    assert_eq!(check("r8", "--n"), "-1.79769e+308");
    assert_eq!(check("r9", "--n"), "0.2");
    assert_eq!(check("r10", "--n"), "0.2");

    // 延迟混合单位路径同样走精确 `css_mod_rem` 与 `css_round`。
    let def_mod = resolve_full_standalone(css, NodeFacts::new("div").with_id("def-mod"), &env);
    let SizeValue::Length(LengthPercentage::Math(mod_id)) = def_mod.style.layout.width else {
        panic!("expected deferred math length for mod(100%, 30px)");
    };
    assert!((mod_id.resolve_px(200.0) - 20.0).abs() < 1e-4);

    let def_mod_big =
        resolve_full_standalone(css, NodeFacts::new("div").with_id("def-mod-big"), &env);
    let SizeValue::Length(LengthPercentage::Math(big_id)) = def_mod_big.style.layout.width else {
        panic!("expected deferred math length for mod(100%, 0.3px)");
    };
    let big_px = big_id.clone_node().unwrap().evaluate_px(1e20);
    assert!(
        (0.0..0.3).contains(&big_px) && (big_px - 0.0434154).abs() < 1e-4,
        "deferred mod(1e20, 0.3) must avoid cancellation, got {big_px}"
    );

    let def_round = resolve_full_standalone(css, NodeFacts::new("div").with_id("def-round"), &env);
    let SizeValue::Length(LengthPercentage::Math(round_id)) = def_round.style.layout.width else {
        panic!("expected deferred math length for round(up, 100%, 30px)");
    };
    assert!((round_id.resolve_px(200.0) - 210.0).abs() < 1e-4);
}

#[test]
fn clamp_none_bounds_evaluate_serialize_and_gate_supports_matching_chrome_158() {
    let env = Environment::full_cascade();
    let css = r#"
        @property --l { syntax: "<length>"; inherits: false; initial-value: 0px; }
        #c1 { --l: clamp(none, 10px, 20px); width: clamp(none, 10px, 20px); }
        #c2 { width: clamp(NONE, 30px, 20px); }
        #c3 { width: clamp(10px, 20px, none); }
        #c4 { width: clamp(10px, 5px, none); }
        #c5 { width: clamp(none, 10px, none); }
        #c6 { width: clamp(none, clamp(5px, 10px, none), 20px); }
        #c7 { width: clamp(none, 50%, 20px); }
        #c8 { width: clamp(10px, 50%, none); }
        #c9 { width: clamp(none, 50%, none); }
        #c10 { width: clamp(none, calc(10px + 50%), none); }
        #c11 { width: clamp(none, -10px, 20px); margin-left: clamp(none, -10px, 20px); }
        #c12 { width: clamp(none, -10px, none); }
        #c13 { width: calc(clamp(none, 10px * 10px, none) / 1px); }
        #c14 { color: rgb(from red clamp(none, r, 100) g b); }
        #c15 { color: rgb(from red clamp(none, r, none) g b); }
        #c16 { color: color-mix(in oklab, red calc(clamp(none, 20, 100) * 1%), blue); }
        #c17 { --rest: 10px, 20px; width: clamp(none, var(--rest)); }
        #c18 { --head: 10px, 20px; width: clamp(var(--head), none); }
        #c19 { --v: none; width: clamp(var(--v), 10px, 20px); }

        #bad-mid { width: clamp(10px, none, 20px); }
        #bad-add { width: clamp(none + 1px, 10px, 20px); }
        #bad-paren { width: clamp((none), 10px, 20px); }
        #bad-calc { width: clamp(calc(none), 10px, 20px); }
        #bad-min { width: min(none, 10px); }
        #bad-max { width: max(none, 10px); }
        #bad-unit { width: clamp(none, 10px, 20s); }
        #bad-zero { width: clamp(none, 0, none); }

        #sup-ok { background-color: blue; }
        @supports (width: clamp(none, 10px, 20px)) { #sup-ok { background-color: red; } }
        #sup-both { background-color: blue; }
        @supports (width: clamp(none, 10px, none)) { #sup-both { background-color: red; } }
        #sup-bad { background-color: blue; }
        @supports (width: clamp(10px, none, 20px)) { #sup-bad { background-color: red; } }
        #sup-dim-ok { background-color: blue; }
        @supports (width: calc(clamp(none, 10px * 10px, none) / 1px)) { #sup-dim-ok { background-color: red; } }
        #sup-dim-bad { background-color: blue; }
        @supports (width: calc(clamp(none, 10px * 10px, 200px * 1px) / 1px)) { #sup-dim-bad { background-color: red; } }
    "#;
    let check = |id: &str, prop: &str| {
        resolve_full_standalone(css, NodeFacts::new("div").with_id(id), &env).computed_value(prop)
    };

    assert_eq!(check("c1", "--l"), "10px");
    assert_eq!(check("c1", "width"), "10px");
    assert_eq!(check("c2", "width"), "20px");
    assert_eq!(check("c3", "width"), "20px");
    assert_eq!(check("c4", "width"), "10px");
    assert_eq!(check("c5", "width"), "10px");
    assert_eq!(check("c6", "width"), "10px");
    assert_eq!(check("c7", "width"), "min(50%, 20px)");
    assert_eq!(check("c8", "width"), "max(10px, 50%)");
    assert_eq!(check("c9", "width"), "50%");
    assert_eq!(check("c10", "width"), "calc(50% + 10px)");
    assert_eq!(check("c11", "width"), "0px");
    assert_eq!(check("c11", "margin-left"), "-10px");
    assert_eq!(check("c12", "width"), "0px");
    assert_eq!(check("c13", "width"), "100px");
    assert_eq!(check("c14", "color"), "color(srgb 0.392157 0 0)");
    assert_eq!(check("c15", "color"), "color(srgb 1 0 0)");
    assert_ne!(check("c16", "color"), "rgb(0, 0, 0)");
    assert_eq!(check("c17", "width"), "10px");
    assert_eq!(check("c18", "width"), "20px");
    assert_eq!(check("c19", "width"), "10px");

    for bad_id in [
        "bad-mid",
        "bad-add",
        "bad-paren",
        "bad-calc",
        "bad-min",
        "bad-max",
        "bad-unit",
        "bad-zero",
    ] {
        assert_eq!(check(bad_id, "width"), "auto", "must reject `{bad_id}`");
    }

    assert_eq!(check("sup-ok", "background-color"), "rgb(255, 0, 0)");
    assert_eq!(check("sup-both", "background-color"), "rgb(255, 0, 0)");
    assert_eq!(check("sup-bad", "background-color"), "rgb(0, 0, 255)");
    assert_eq!(check("sup-dim-ok", "background-color"), "rgb(255, 0, 0)");
    assert_eq!(check("sup-dim-bad", "background-color"), "rgb(0, 0, 255)");

    // `CapabilityMatrix::CURRENT` 同样接受 `clamp(none, 10px, 20px)`。
    let cur_sheet = CompiledSheet::parse_css(
        ".ok { width: clamp(none, 10px, 20px); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("CURRENT accepts clamp with none bound");
    let cur_env = Environment::default();
    let cur_layers = StyleLayers {
        utilities: &[&cur_sheet],
        ..StyleLayers::EMPTY
    };
    let cur_tr = Resolve::resolve_layers_with_trace(
        &cur_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("ok")),
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .unwrap();
    assert_eq!(cur_tr.computed_value("width"), "10px");
}

#[test]
fn animation_name_string_validation_and_ident_serialization_match_chrome_158() {
    let env = Environment::full_cascade();
    let css = r#"
        #empty { animation-name: ""; }
        #empty-list { animation-name: "foo", ""; }
        #sh-empty-1 { animation: ""; }
        #sh-empty-2 { animation: "" 1s; }
        #sh-empty-3 { animation: 1s "" ease; }
        #sh-empty-4 { animation: 1s "foo", ""; }

        #s-foo { animation-name: "foo"; }
        #i-foo { animation-name: foo; }
        #s-sp { animation-name: " "; }
        #s-fbar { animation-name: "foo bar"; }
        #s-1foo { animation-name: "1foo"; }
        #s-m1foo { animation-name: "-1foo"; }
        #s-dash2 { animation-name: "--foo"; }
        #s-dash { animation-name: "-"; }
        #s-dd { animation-name: "--"; }
        #s-auto { animation-name: "auto"; }
        #s-ease { animation-name: "ease"; }
        #s-run { animation-name: "running"; }
        #s-bs { animation-name: "foo\\bar"; }
        #s-nl { animation-name: "foo\a bar"; }

        #r-none { animation-name: "none"; }
        #r-None { animation-name: "None"; }
        #r-init { animation-name: "initial"; }
        #r-inherit { animation-name: "inherit"; }
        #r-unset { animation-name: "unset"; }
        #r-rev { animation-name: "revert"; }
        #r-revl { animation-name: "revert-layer"; }
        #r-def { animation-name: "default"; }
        #r-DEF { animation-name: "DEFAULT"; }
        #r-mix { animation-name: "foo", "none", bar; }

        #sh-foo { animation: 1s "foo"; }
        #sh-ease { animation: 1s "ease"; }
        #sh-none { animation: 1s "none"; }

        #sup-empty { background-color: blue; }
        @supports (animation-name: "") { #sup-empty { background-color: red; } }
        #sup-sh-empty { background-color: blue; }
        @supports (animation: 1s "" ease) { #sup-sh-empty { background-color: red; } }
        #sup-foo { background-color: blue; }
        @supports (animation-name: "foo") { #sup-foo { background-color: red; } }
    "#;
    let check = |id: &str, prop: &str| {
        resolve_full_standalone(css, NodeFacts::new("div").with_id(id), &env).computed_value(prop)
    };

    for bad_id in [
        "empty",
        "empty-list",
        "sh-empty-1",
        "sh-empty-2",
        "sh-empty-3",
        "sh-empty-4",
    ] {
        assert_eq!(
            check(bad_id, "animation-name"),
            "none",
            "empty string in `{bad_id}` must be rejected"
        );
        assert_eq!(
            check(bad_id, "animation-duration"),
            "0s",
            "rejected shorthand `{bad_id}` must stay atomic"
        );
    }

    assert_eq!(check("s-foo", "animation-name"), "foo");
    assert_eq!(
        resolve_full_standalone(css, NodeFacts::new("div").with_id("s-foo"), &env).style,
        resolve_full_standalone(css, NodeFacts::new("div").with_id("i-foo"), &env).style,
        "ComputedStyle::Eq must equate `animation-name: \"foo\"` and `animation-name: foo`"
    );
    assert_eq!(check("s-sp", "animation-name"), r"\ ");
    assert_eq!(check("s-fbar", "animation-name"), r"foo\ bar");
    assert_eq!(check("s-1foo", "animation-name"), r"\31 foo");
    assert_eq!(check("s-m1foo", "animation-name"), r"-\31 foo");
    assert_eq!(check("s-dash2", "animation-name"), "--foo");
    assert_eq!(check("s-dash", "animation-name"), r"\-");
    assert_eq!(check("s-dd", "animation-name"), "--");
    assert_eq!(check("s-auto", "animation-name"), "auto");
    assert_eq!(check("s-ease", "animation-name"), "ease");
    assert_eq!(check("s-run", "animation-name"), "running");
    assert_eq!(check("s-bs", "animation-name"), r"foo\\bar");
    assert_eq!(check("s-nl", "animation-name"), r"foo\a bar");

    assert_eq!(check("r-none", "animation-name"), "\"none\"");
    assert_eq!(check("r-None", "animation-name"), "\"None\"");
    assert_eq!(check("r-init", "animation-name"), "\"initial\"");
    assert_eq!(check("r-inherit", "animation-name"), "\"inherit\"");
    assert_eq!(check("r-unset", "animation-name"), "\"unset\"");
    assert_eq!(check("r-rev", "animation-name"), "\"revert\"");
    assert_eq!(check("r-revl", "animation-name"), "\"revert-layer\"");
    assert_eq!(check("r-def", "animation-name"), "\"default\"");
    assert_eq!(check("r-DEF", "animation-name"), "\"DEFAULT\"");
    assert_eq!(check("r-mix", "animation-name"), "foo, \"none\", bar");

    assert_eq!(check("sh-foo", "animation-name"), "foo");
    assert_eq!(check("sh-foo", "animation-duration"), "1s");
    assert_eq!(check("sh-ease", "animation-name"), "ease");
    assert_eq!(check("sh-none", "animation-name"), "\"none\"");

    assert_eq!(check("sup-empty", "background-color"), "rgb(0, 0, 255)");
    assert_eq!(check("sup-sh-empty", "background-color"), "rgb(0, 0, 255)");
    assert_eq!(check("sup-foo", "background-color"), "rgb(255, 0, 0)");

    // `CapabilityMatrix::CURRENT` 也不接受空串关键帧名（`animation: 1s ""` 被视为非法而非 Deferred）。
    let cur_err = CompiledSheet::parse_css(".x { animation: 1s \"\"; }", CapabilityMatrix::CURRENT)
        .expect_err("CURRENT must reject empty animation name");
    assert!(
        !format!("{cur_err}").contains("Deferred"),
        "empty animation name must be rejected rather than deferred: {cur_err}"
    );
}

#[test]
fn standard_link_editability_and_defined_pseudo_classes_match_chrome_158() {
    let env = Environment::full_cascade();

    // 1. `:any-link` / `:link` / `:visited`
    let link_css = r#"
        :any-link { border-top-width: 1px; border-top-style: solid; }
        :link { border-right-width: 2px; border-right-style: solid; }
        :visited { border-bottom-width: 3px; border-bottom-style: solid; }
    "#;
    let check_link = |node: NodeFacts| {
        let tr = resolve_full_standalone(link_css, node, &env);
        (
            tr.computed_value("border-top-width") == "1px",
            tr.computed_value("border-right-width") == "2px",
            tr.computed_value("border-bottom-width") == "3px",
        )
    };
    assert_eq!(
        check_link(NodeFacts::new("a").with_attr("href", "https://example.com")),
        (true, true, false)
    );
    assert_eq!(
        check_link(NodeFacts::new("a").with_attr("href", "")),
        (true, true, false)
    );
    assert_eq!(
        check_link(NodeFacts::new("A").with_attr("href", "x")),
        (true, true, false)
    );
    assert_eq!(
        check_link(NodeFacts::new("area").with_attr("href", "x")),
        (true, true, false)
    );
    assert_eq!(check_link(NodeFacts::new("a")), (false, false, false));
    assert_eq!(check_link(NodeFacts::new("area")), (false, false, false));
    assert_eq!(
        check_link(NodeFacts::new("link").with_attr("href", "x")),
        (false, false, false)
    );
    assert_eq!(
        check_link(NodeFacts::new("div").with_attr("href", "x")),
        (false, false, false)
    );
    assert_eq!(
        check_link(
            NodeFacts::new("a")
                .with_attr("href", "https://example.com")
                .with_states(PseudoStateFlags::VISITED)
        ),
        (true, false, true)
    );
    assert_eq!(
        check_link(NodeFacts::new("div").with_states(PseudoStateFlags::LINK)),
        (true, true, false)
    );

    // 2. `:read-write` 与 `:read-only`（在 FULL_CASCADE 中严格互补）
    let rw_css = r#"
        :read-write { background-color: rgb(0, 128, 0); }
        :read-only { color: rgb(128, 0, 0); }
    "#;
    let check_rw = |node: NodeFacts| {
        let tr = resolve_full_standalone(rw_css, node, &env);
        let rw = tr.computed_value("background-color") == "rgb(0, 128, 0)";
        let ro = tr.computed_value("color") == "rgb(128, 0, 0)";
        assert_eq!(rw, !ro, ":read-write and :read-only must be complements");
        rw
    };

    assert!(check_rw(NodeFacts::new("input").with_attr("value", "x")));
    for editable_ty in [
        "text",
        "email",
        "password",
        "search",
        "tel",
        "url",
        "number",
        "date",
        "unknown-type",
    ] {
        assert!(
            check_rw(NodeFacts::new("input").with_attr("type", editable_ty)),
            "input[type={editable_ty}] must be :read-write"
        );
    }
    for non_editable_ty in [
        "checkbox", "radio", "button", "submit", "reset", "image", "hidden", "file", "range",
        "color",
    ] {
        assert!(
            !check_rw(
                NodeFacts::new("input")
                    .with_attr("type", non_editable_ty)
                    .with_attr("contenteditable", "true")
            ),
            "input[type={non_editable_ty}] must stay :read-only even with contenteditable"
        );
    }
    assert!(!check_rw(
        NodeFacts::new("input")
            .with_attr("readonly", "")
            .with_attr("contenteditable", "true")
    ));
    assert!(!check_rw(NodeFacts::new("input").with_attr("disabled", "")));
    assert!(check_rw(NodeFacts::new("textarea")));
    assert!(!check_rw(
        NodeFacts::new("textarea")
            .with_attr("readonly", "")
            .with_attr("contenteditable", "true")
    ));
    assert!(!check_rw(
        NodeFacts::new("textarea").with_attr("disabled", "")
    ));
    assert!(!check_rw(NodeFacts::new("select")));
    assert!(!check_rw(NodeFacts::new("button")));
    assert!(!check_rw(NodeFacts::new("div")));
    assert!(check_rw(
        NodeFacts::new("div").with_attr("contenteditable", "")
    ));
    assert!(check_rw(
        NodeFacts::new("div").with_attr("contenteditable", "TRUE")
    ));
    assert!(check_rw(
        NodeFacts::new("div").with_attr("contenteditable", "plaintext-only")
    ));
    assert!(!check_rw(
        NodeFacts::new("div").with_attr("contenteditable", "false")
    ));
    assert!(!check_rw(
        NodeFacts::new("div").with_attr("contenteditable", "invalid")
    ));

    // 3. 真实 DOM 树上的 `contenteditable` 继承与 `<fieldset disabled>` + 首个直接 `<legend>` 例外
    let mut tree = ElementTree::new();
    let root = tree.add_node(None, NodeFacts::new("div")).unwrap();

    // contenteditable 继承链
    let ce_parent = tree
        .add_node(
            Some(root),
            NodeFacts::new("div").with_attr("contenteditable", "true"),
        )
        .unwrap();
    let ce_child = tree
        .add_node(Some(ce_parent), NodeFacts::new("span"))
        .unwrap();
    let ce_invalid_child = tree
        .add_node(
            Some(ce_parent),
            NodeFacts::new("span").with_attr("contenteditable", "invalid"),
        )
        .unwrap();
    let ce_false_child = tree
        .add_node(
            Some(ce_parent),
            NodeFacts::new("span").with_attr("contenteditable", "false"),
        )
        .unwrap();
    let ce_grandchild_under_false = tree
        .add_node(Some(ce_false_child), NodeFacts::new("em"))
        .unwrap();

    // `<fieldset disabled>` 家族
    let fs_outer = tree
        .add_node(
            Some(root),
            NodeFacts::new("fieldset").with_attr("disabled", ""),
        )
        .unwrap();
    let leg1 = tree
        .add_node(Some(fs_outer), NodeFacts::new("legend"))
        .unwrap();
    let in_leg1 = tree.add_node(Some(leg1), NodeFacts::new("input")).unwrap();
    let fs_nested_in_leg1 = tree
        .add_node(
            Some(leg1),
            NodeFacts::new("fieldset").with_attr("disabled", ""),
        )
        .unwrap();
    let inner_leg = tree
        .add_node(Some(fs_nested_in_leg1), NodeFacts::new("legend"))
        .unwrap();
    let in_inner_leg = tree
        .add_node(Some(inner_leg), NodeFacts::new("input"))
        .unwrap();
    let in_inner_disabled = tree
        .add_node(Some(fs_nested_in_leg1), NodeFacts::new("input"))
        .unwrap();

    let leg2 = tree
        .add_node(Some(fs_outer), NodeFacts::new("legend"))
        .unwrap();
    let in_leg2 = tree.add_node(Some(leg2), NodeFacts::new("input")).unwrap();
    let wrap_div = tree
        .add_node(Some(fs_outer), NodeFacts::new("div"))
        .unwrap();
    let nested_leg = tree
        .add_node(Some(wrap_div), NodeFacts::new("legend"))
        .unwrap();
    let in_nested_leg = tree
        .add_node(Some(nested_leg), NodeFacts::new("input"))
        .unwrap();
    let in_fs_direct_ce = tree
        .add_node(
            Some(fs_outer),
            NodeFacts::new("input").with_attr("contenteditable", "true"),
        )
        .unwrap();
    let div_ce_in_fs = tree
        .add_node(
            Some(fs_outer),
            NodeFacts::new("div").with_attr("contenteditable", "true"),
        )
        .unwrap();
    let fs_enabled_under_disabled = tree
        .add_node(Some(fs_outer), NodeFacts::new("fieldset"))
        .unwrap();
    let leg_under_disabled_fs = tree
        .add_node(Some(fs_enabled_under_disabled), NodeFacts::new("legend"))
        .unwrap();
    let in_leg_under_disabled_fs = tree
        .add_node(Some(leg_under_disabled_fs), NodeFacts::new("input"))
        .unwrap();

    let tree = Arc::new(tree);
    let rw_sheet = CompiledSheet::parse_css(rw_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let rw_layers = StyleLayers {
        utilities: &[&rw_sheet],
        ..StyleLayers::EMPTY
    };
    let check_tree_rw = |id| {
        let tr = Resolve::resolve_layers_with_trace(
            &rw_layers,
            &Facts::in_tree(Arc::clone(&tree), id),
            &Inherited::root(&env),
            None,
            &env,
        )
        .unwrap();
        let rw = tr.computed_value("background-color") == "rgb(0, 128, 0)";
        let ro = tr.computed_value("color") == "rgb(128, 0, 0)";
        assert_eq!(rw, !ro);
        rw
    };

    assert!(check_tree_rw(ce_child));
    assert!(check_tree_rw(ce_invalid_child));
    assert!(!check_tree_rw(ce_false_child));
    assert!(!check_tree_rw(ce_grandchild_under_false));

    assert!(check_tree_rw(in_leg1));
    assert!(check_tree_rw(in_inner_leg));
    assert!(!check_tree_rw(in_inner_disabled));
    assert!(!check_tree_rw(in_leg2));
    assert!(!check_tree_rw(in_nested_leg));
    assert!(!check_tree_rw(in_fs_direct_ce));
    assert!(check_tree_rw(div_ce_in_fs));
    assert!(!check_tree_rw(in_leg_under_disabled_fs));

    // 4. `:defined` / `:modal` / `:fullscreen` 与 `PseudoStateFlags::from_pseudo_name`
    let extra_css = r#"
        :defined { border-top-width: 1px; border-top-style: solid; }
        :not(:defined) { border-right-width: 2px; border-right-style: solid; }
        :modal { border-bottom-width: 3px; border-bottom-style: solid; }
        :fullscreen { border-left-width: 4px; border-left-style: solid; }
    "#;
    let check_defined = |node: NodeFacts| {
        let tr = resolve_full_standalone(extra_css, node, &env);
        (
            tr.computed_value("border-top-width") == "1px",
            tr.computed_value("border-right-width") == "2px",
        )
    };
    assert_eq!(check_defined(NodeFacts::new("div")), (true, false));
    assert_eq!(check_defined(NodeFacts::new("font-face")), (true, false));
    assert_eq!(
        check_defined(NodeFacts::new("annotation-xml")),
        (true, false)
    );
    assert_eq!(check_defined(NodeFacts::new("my-elem")), (false, true));
    assert_eq!(check_defined(NodeFacts::new("a-")), (false, true));
    assert_eq!(
        check_defined(NodeFacts::new("my-elem").with_states(PseudoStateFlags::DEFINED)),
        (true, false)
    );

    let modal_tr = resolve_full_standalone(
        extra_css,
        NodeFacts::new("dialog").with_states(PseudoStateFlags::MODAL),
        &env,
    );
    assert_eq!(modal_tr.computed_value("border-bottom-width"), "3px");
    assert_eq!(modal_tr.computed_value("border-left-width"), "0px");

    let fs_tr = resolve_full_standalone(
        extra_css,
        NodeFacts::new("div").with_states(PseudoStateFlags::FULLSCREEN),
        &env,
    );
    assert_eq!(fs_tr.computed_value("border-left-width"), "4px");
    assert_eq!(fs_tr.computed_value("border-bottom-width"), "0px");

    assert_eq!(
        PseudoStateFlags::from_pseudo_name("read-write"),
        Some(PseudoStateFlags::READ_WRITE)
    );
    assert_eq!(
        PseudoStateFlags::from_pseudo_name("link"),
        Some(PseudoStateFlags::LINK)
    );
    assert_eq!(
        PseudoStateFlags::from_pseudo_name("defined"),
        Some(PseudoStateFlags::DEFINED)
    );
    assert_eq!(
        PseudoStateFlags::from_pseudo_name("modal"),
        Some(PseudoStateFlags::MODAL)
    );
    assert_eq!(
        PseudoStateFlags::from_pseudo_name("fullscreen"),
        Some(PseudoStateFlags::FULLSCREEN)
    );

    // 5. `CapabilityMatrix::CURRENT` 分类准确性与原生控件 `:read-only` 隔离
    let err_any_link =
        CompiledSheet::parse_css(".x:any-link { color: red; }", CapabilityMatrix::CURRENT)
            .expect_err("CURRENT rejects :any-link");
    assert!(
        matches!(
            err_any_link,
            SheetParseError::Capability(ref cap)
                if cap.target == ":any-link"
                    && matches!(cap.status, CapabilityStatus::Unsupported { reason, .. } if reason.contains("navigation"))
        ),
        "unexpected :any-link error: {err_any_link:?}"
    );
    let err_link = CompiledSheet::parse_css(".x:link { color: red; }", CapabilityMatrix::CURRENT)
        .expect_err("CURRENT rejects :link");
    assert!(
        matches!(
            err_link,
            SheetParseError::Capability(ref cap)
                if cap.target == ":link"
                    && matches!(cap.status, CapabilityStatus::Unsupported { reason, .. } if reason.contains("navigation"))
        ),
        "unexpected :link error: {err_link:?}"
    );

    // `CURRENT` 下 `:read-only` / `:read-write` 仅读取显式状态位，不把原生 `<view>` 视为 `:read-only`。
    let cur_rw_sheet = CompiledSheet::parse_css(
        ".x:read-only { color: red; } .x:read-write { background-color: green; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("CURRENT accepts :read-only and :read-write");
    let cur_env = Environment::default();
    let cur_layers = StyleLayers {
        utilities: &[&cur_rw_sheet],
        ..StyleLayers::EMPTY
    };
    let plain_view = Resolve::resolve_layers_with_trace(
        &cur_layers,
        &Facts::standalone(NodeFacts::new("view").with_class("x")),
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .unwrap();
    assert_eq!(plain_view.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(
        plain_view.computed_value("background-color"),
        "rgba(0, 0, 0, 0)"
    );
    let rw_view = Resolve::resolve_layers_with_trace(
        &cur_layers,
        &Facts::standalone(
            NodeFacts::new("view")
                .with_class("x")
                .with_states(PseudoStateFlags::READ_WRITE),
        ),
        &Inherited::root(&cur_env),
        None,
        &cur_env,
    )
    .unwrap();
    assert_eq!(rw_view.computed_value("background-color"), "rgb(0, 128, 0)");
}
