//! W3C CSS Values 5 `attr()` 污点 `<url>` 安全边界、嵌套 `var()`/`attr()` 替换与 Tarjan SCC 循环、
//! 数值注释/空白边界、CSSOM `<custom-ident>`/`font-family` 转义与 `@media`/`@container` 容器查询长度单位回归测试。

use std::sync::Arc;

use super::{
    CapabilityMatrix, CascadePseudoElement, CompiledSheet, ContainerTypeFact, ElementTree,
    Environment, Facts, FixedPx, Inherited, NodeFacts, Resolve, ResolveTrace, StyleLayers,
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

fn px(v: i32) -> FixedPx {
    FixedPx::from_px_i32(v)
}

#[test]
fn attr_tainted_url_security_and_shorthand_fail_closed() {
    let env = Environment::full_cascade();

    // 1. `attr()` 产出 `<url>` 在消费属性上为 IACVT（绝不退回 `attr()` 自身回退）。
    let tr_star = resolve_full(
        ".box { background-image: attr(data-x type(*), linear-gradient(red, blue)); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "url(https://example.com/a.png)"),
        &env,
    );
    assert_eq!(tr_star.computed_value("background-image"), "none");

    let tr_img = resolve_full(
        ".box { background-image: attr(data-x type(<image>), linear-gradient(red, blue)); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "url(https://example.com/a.png)"),
        &env,
    );
    assert_eq!(tr_img.computed_value("background-image"), "none");

    // 2. `attr()` 整体产出（含其回退分支）均带有 `attr()` 污点；非 URL 回退/值正常通过。
    for node in [
        NodeFacts::new("div").with_class("box"),
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "123"),
    ] {
        let tr_fb_url = resolve_full(
            ".box { background-image: attr(data-x type(<image>), url(\"author.png\")); }",
            node,
            &env,
        );
        assert_eq!(tr_fb_url.computed_value("background-image"), "none");
    }

    let tr_fb_grad = resolve_full(
        ".box { background-image: attr(data-x type(<image>), linear-gradient(red, blue)); }",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert!(
        tr_fb_grad
            .computed_value("background-image")
            .contains("linear-gradient(")
    );

    let tr_grad_val = resolve_full(
        ".box { background-image: attr(data-x type(<image>), none); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "linear-gradient(red, blue)"),
        &env,
    );
    assert!(
        tr_grad_val
            .computed_value("background-image")
            .contains("linear-gradient(")
    );

    // 3. `image-set()` 中带污点的 `<string>` URL 均拦截，非 URL `<image>` 与分离污点分辨率放行。
    for css in [
        ".box { background-image: image-set(attr(data-u) 1x); }",
        ".box { background-image: image-set(attr(data-u raw-string) 1x); }",
        ".box { background-image: image-set(attr(data-missing, \"author.png\") 1x); }",
    ] {
        let tr = resolve_full(
            css,
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-u", "https://example.com/a.png"),
            &env,
        );
        assert_eq!(tr.computed_value("background-image"), "none", "{css}");
    }

    let tr_is_grad = resolve_full(
        ".box { background-image: image-set(attr(data-u type(<image>)) 1x); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-u", "linear-gradient(red, blue)"),
        &env,
    );
    assert_ne!(tr_is_grad.computed_value("background-image"), "none");

    // 4. 粒度对比：标准属性仅污点 `attr()` 自身字节区间；自定义属性整槽携带污点位。
    let tr_direct_is = resolve_full(
        ".box { background-image: image-set(\"author.png\" attr(data-r type(<resolution>))); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-r", "2x"),
        &env,
    );
    assert_ne!(tr_direct_is.computed_value("background-image"), "none");

    let tr_custom_is = resolve_full(
        ".box { --is: image-set(\"author.png\" attr(data-r type(<resolution>))); background-image: var(--is); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-r", "2x"),
        &env,
    );
    assert_eq!(tr_custom_is.computed_value("background-image"), "none");

    let tr_direct_multi = resolve_full(
        ".box { background-image: linear-gradient(attr(data-c type(<color>)), blue), url(\"author.png\"); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-c", "red"),
        &env,
    );
    assert!(
        tr_direct_multi
            .computed_value("background-image")
            .contains("author.png")
    );

    let tr_custom_color = resolve_full(
        ".box { --c: attr(data-c type(<color>)); background-image: linear-gradient(var(--c), blue), url(\"author.png\"); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-c", "red"),
        &env,
    );
    assert!(
        tr_custom_color
            .computed_value("background-image")
            .contains("author.png")
    );

    let tr_custom_whole = resolve_full(
        ".box { --bg: linear-gradient(attr(data-c type(<color>)), blue), url(\"author.png\"); background-image: var(--bg); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-c", "red"),
        &env,
    );
    assert_eq!(tr_custom_whole.computed_value("background-image"), "none");

    // 5. 自定义属性保值 + 传递 + 沿树继承 + `@property` 保留污点；GI 触发的无污点 `var()` 回退放行。
    let tr_cp = resolve_full(
        ".box { --u: attr(data-x type(*)); --b: var(--u); background-image: var(--b, url(\"author.png\")); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "url(https://example.com/a.png)"),
        &env,
    );
    assert_eq!(
        tr_cp.computed_value("--u"),
        "url(https://example.com/a.png)"
    );
    assert_eq!(tr_cp.computed_value("background-image"), "none");

    let tr_gi_clean_fb = resolve_full(
        ".box { --u: attr(data-missing type(<length>)); background-image: var(--u, url(\"author.png\")); }",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert!(
        tr_gi_clean_fb
            .computed_value("background-image")
            .contains("author.png")
    );

    let tr_attr_ref_author_var = resolve_full(
        ".box { --img: url(\"author.png\"); background-image: attr(data-x type(<image>)); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "var(--img)"),
        &env,
    );
    assert_eq!(
        tr_attr_ref_author_var.computed_value("background-image"),
        "none"
    );

    // 继承与 `@property`（`inherits: true` vs `inherits: false` + 显式 `inherit`）。
    let inherit_css = r#"
        @property --reg-img { syntax: "<image>"; inherits: true; initial-value: none; }
        @property --reg-url { syntax: "<url>"; inherits: false; initial-value: url("init.png"); }
        @property --reg-str { syntax: "<string>"; inherits: true; initial-value: ""; }
        .parent {
            --u: attr(data-x type(*));
            --reg-img: attr(data-x type(<image>));
            --reg-url: attr(data-x type(*));
            --reg-str: attr(data-s raw-string);
            background-image: var(--reg-img);
        }
        .child-auto {
            background-image: var(--u);
            list-style-image: var(--reg-img);
            mask-image: image-set(var(--reg-str) 1x);
            clip-path: var(--reg-url);
        }
        .child-explicit {
            --reg-url: inherit;
            background-image: var(--reg-url);
        }
    "#;
    let sheet = CompiledSheet::parse_css(inherit_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(
            None,
            NodeFacts::new("div")
                .with_class("parent")
                .with_attr("data-x", "url(https://example.com/a.png)")
                .with_attr("data-s", "https://example.com/b.png"),
        )
        .unwrap();
    let c_auto_id = tree
        .add_node(Some(p_id), NodeFacts::new("div").with_class("child-auto"))
        .unwrap();
    let c_exp_id = tree
        .add_node(
            Some(p_id),
            NodeFacts::new("div").with_class("child-explicit"),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let p_trace = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(p_trace.computed_value("background-image"), "none");
    assert_eq!(
        p_trace.computed_value("--reg-img"),
        "url(https://example.com/a.png)"
    );
    let child_inherited = Inherited::from_parent(&p_trace.style);
    let c_auto = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), c_auto_id),
        &child_inherited,
        Some(&p_trace.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_auto.computed_value("background-image"), "none");
    assert_eq!(c_auto.computed_value("list-style-image"), "none");
    assert_eq!(c_auto.computed_value("mask-image"), "none");
    assert!(c_auto.computed_value("clip-path").contains("init.png"));

    let c_exp = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, c_exp_id),
        &child_inherited,
        Some(&p_trace.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_exp.computed_value("background-image"), "none");

    // 6. 非 URL `<string>` 正常放行，全族 URL 消费属性与 `data:`/`#frag` 协议均拦截。
    let tr_content_str = resolve_full(
        ".box { --u: attr(data-x raw-string); content: var(--u); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "https://example.com/a.png"),
        &env,
    );
    assert_eq!(
        tr_content_str.computed_value("content"),
        "\"https://example.com/a.png\""
    );

    let tr_content_alt = resolve_full(
        ".box { content: url(\"author.png\") / attr(data-alt); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-alt", "alt text"),
        &env,
    );
    assert!(
        tr_content_alt
            .computed_value("content")
            .contains("author.png")
    );
    assert!(
        tr_content_alt
            .computed_value("content")
            .contains("\"alt text\"")
    );

    let tr_all_url_props = resolve_full(
        ".box { \
            list-style-image: attr(data-u type(*)); \
            list-style: inside attr(data-u type(*)); \
            cursor: attr(data-u type(*)), pointer; \
            clip-path: attr(data-frag type(*)); \
            filter: attr(data-frag type(*)); \
            backdrop-filter: attr(data-frag type(*)); \
            mask-image: attr(data-data type(*)); \
            content: attr(data-u type(*)); \
        }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-u", "url(https://example.com/a.png)")
            .with_attr("data-data", "url(data:image/png;base64,AAAA)")
            .with_attr("data-frag", "url(#clip)"),
        &env,
    );
    assert_eq!(tr_all_url_props.computed_value("list-style-image"), "none");
    // W3C CSS Values 5 fail-closed 契约：简写中含 `attr()` 污染 `<url>` 时整条简写原子 IACVT
    //（`list-style-position` 一并回退至 `outside`，有意严于 Blink 局部保留子长手的行为）。
    assert_eq!(
        tr_all_url_props.computed_value("list-style-position"),
        "outside"
    );
    assert_eq!(tr_all_url_props.computed_value("cursor"), "auto");
    assert_eq!(tr_all_url_props.computed_value("clip-path"), "none");
    assert_eq!(tr_all_url_props.computed_value("filter"), "none");
    assert_eq!(tr_all_url_props.computed_value("backdrop-filter"), "none");
    assert_eq!(tr_all_url_props.computed_value("mask-image"), "none");
    assert_eq!(tr_all_url_props.computed_value("content"), "normal");
}

#[test]
fn attr_nested_substitution_cycles_and_numeric_whitespace_match_chrome_158() {
    let env = Environment::full_cascade();

    // 1. `type(<syntax>)` 与 `type(*)` 在匹配语法前先展开嵌套 `var()` 与 `attr()`。
    let tr_var = resolve_full(
        ".box { --l: 42px; width: attr(data-w type(<length>), 99px); height: attr(data-h type(<length>), 99px); min-width: attr(data-f type(<length>), 99px); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-w", "var(--l)")
            .with_attr("data-h", "calc(var(--l) + 5px)")
            .with_attr("data-f", "var(--missing, 15px)"),
        &env,
    );
    assert_eq!(tr_var.computed_value("width"), "42px");
    assert_eq!(tr_var.computed_value("height"), "47px");
    assert_eq!(tr_var.computed_value("min-width"), "15px");

    // 内部缺失 `var(--missing)` 触发 `attr()` 回退（无论 `type(<length>)` 还是 `type(*)`）；
    // 但 `type(*)` 成功替换出类型不匹配值时在消费属性上为 IACVT。
    let tr_missing = resolve_full(
        ".box { --bad: red; width: attr(data-w type(<length>), 99px); height: attr(data-w type(*), 99px); min-width: attr(data-b type(*), 99px); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-w", "var(--missing)")
            .with_attr("data-b", "var(--bad)"),
        &env,
    );
    assert_eq!(tr_missing.computed_value("width"), "99px");
    assert_eq!(tr_missing.computed_value("height"), "99px");
    assert_eq!(tr_missing.computed_value("min-width"), "auto");

    let tr_nested_attr = resolve_full(
        ".box { --s: \"hello\"; width: attr(data-w type(<length>), 99px); height: attr(data-h type(<length>), 99px); content: attr(data-s type(<string>)); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-inner", "33")
            .with_attr("data-inner-len", "33px")
            .with_attr("data-w", "attr(data-inner px)")
            .with_attr("data-h", "attr(data-inner-len type(<length>))")
            .with_attr("data-s", "var(--s)"),
        &env,
    );
    assert_eq!(tr_nested_attr.computed_value("width"), "33px");
    assert_eq!(tr_nested_attr.computed_value("height"), "33px");
    assert_eq!(tr_nested_attr.computed_value("content"), "\"hello\"");

    // `Legacy`/`RawString`/`Unit`/`Number` 不对属性值内部执行 `var()` 展开。
    let tr_non_subst = resolve_full(
        ".box { --l: 42px; --n: 10; content: attr(data-x raw-string); width: attr(data-n px, 50px); opacity: attr(data-n number, 0.2); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "var(--l)")
            .with_attr("data-n", "var(--n)"),
        &env,
    );
    assert_eq!(tr_non_subst.computed_value("content"), "\"var(--l)\"");
    assert_eq!(tr_non_subst.computed_value("width"), "50px");
    assert_eq!(tr_non_subst.computed_value("opacity"), "0.2");

    // 嵌套替换后产生 CSS-wide 关键字或 `!important` 均触发 `attr()` 回退。
    for kw in ["initial", "inherit", "unset", "revert", "revert-layer"] {
        let tr_kw = resolve_full(
            ".box { color: attr(data-c type(*), rgb(0, 255, 0)); }",
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-c", format!("var(--missing, {kw})")),
            &env,
        );
        assert_eq!(tr_kw.computed_value("color"), "rgb(0, 255, 0)", "{kw}");
    }
    let tr_imp = resolve_full(
        ".box { --l: 42px; width: attr(data-w type(<length>), 99px); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-w", "var(--l) !important"),
        &env,
    );
    assert_eq!(tr_imp.computed_value("width"), "99px");

    // 2. 跨 `attr()` 的自定义属性循环进入 Tarjan SCC -> `--a` 为 GI（`width` 走 `77px` 而非 `50px`）。
    for (css, attr_key, attr_val) in [
        (
            ".box { --a: attr(data-x type(*), 50px); width: var(--a, 77px); }",
            "data-x",
            "var(--a)",
        ),
        (
            ".box { --a: attr(data-x type(<length>), 50px); width: var(--a, 77px); }",
            "data-x",
            "var(--a)",
        ),
        (
            ".box { --a: attr(data-x type(*), 50px); --b: var(--a); width: var(--a, 77px); }",
            "data-x",
            "var(--b)",
        ),
        (
            ".box { --a: attr(data-missing type(*), var(--a)); width: var(--a, 77px); }",
            "data-other",
            "10px",
        ),
    ] {
        let tr = resolve_full(
            css,
            NodeFacts::new("div")
                .with_class("box")
                .with_attr(attr_key, attr_val),
            &env,
        );
        assert_eq!(tr.computed_value("width"), "77px", "{css}");
    }

    // 3. 纯 `attr()` 自环/互环跳过环内回退并冒泡至外层回退；DAG 复用正常求和。
    let tr_self_cycle = resolve_full(
        ".box { width: attr(data-a type(*), 50px); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-a", "attr(data-a type(*), 11px)"),
        &env,
    );
    assert_eq!(tr_self_cycle.computed_value("width"), "50px");

    let tr_mutual_cycle = resolve_full(
        ".box { width: attr(data-a type(*), 50px); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-a", "attr(data-b type(*), 11px)")
            .with_attr("data-b", "attr(data-a type(*), 22px)"),
        &env,
    );
    assert_eq!(tr_mutual_cycle.computed_value("width"), "50px");

    let tr_dag = resolve_full(
        ".box { width: attr(data-a type(*), 50px); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-a", "calc(attr(data-b px) + attr(data-b px))")
            .with_attr("data-b", "20"),
        &env,
    );
    assert_eq!(tr_dag.computed_value("width"), "40px");

    // 4. 记号级注释/空白边界：前导空白（含注释后空白）触发回退，紧邻注释与尾随空白接受。
    for good in ["/*c*/10", "/*a*//*b*/10", "10/*c*/", "10 /*c*/", "10 "] {
        let tr = resolve_full(
            ".box { width: attr(data-x px, 50px); }",
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-x", good),
            &env,
        );
        assert_eq!(tr.computed_value("width"), "10px", "{good:?}");
    }
    for bad in ["/*c*/ 10", " 10", " /*c*/10", "/*a*/ /*b*/10", "\t10"] {
        let tr = resolve_full(
            ".box { width: attr(data-x px, 50px); }",
            NodeFacts::new("div")
                .with_class("box")
                .with_attr("data-x", bad),
            &env,
        );
        assert_eq!(tr.computed_value("width"), "50px", "{bad:?}");
    }
    let tr_num_ws = resolve_full(
        ".box { opacity: attr(data-x number, 0.2); z-index: attr(data-y type(<integer>), 2); }",
        NodeFacts::new("div")
            .with_class("box")
            .with_attr("data-x", "/*c*/ 0.5")
            .with_attr("data-y", "/*c*/ 7"),
        &env,
    );
    assert_eq!(tr_num_ws.computed_value("opacity"), "0.2");
    assert_eq!(tr_num_ws.computed_value("z-index"), "7");
}

#[test]
fn font_family_and_custom_ident_cssom_escaping_matches_chrome_158() {
    let env = Environment::full_cascade();

    let tr_ff = resolve_full(
        r#".box { font-family: A\20 B, Foo\2c Bar, \31 23, foo\22 bar, a\3a b, \2d , --foo, "--bar", Foo\2f Bar, "-a", -a, "-123", \2d 1, \2d -a, a\5c b, a\1 b, a\7f b, 中文, Red\20 Hat Display, serif, "serif"; }"#,
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(
        tr_ff.computed_value("font-family"),
        r#""A B", "Foo,Bar", "123", "foo\"bar", "a:b", "-", "--foo", "--bar", "Foo/Bar", -a, -a, "-123", "-1", "--a", "a\\b", "a\1 b", "a\7f b", 中文, "Red Hat Display", serif, "serif""#,
    );

    let tr_idents = resolve_full(
        r#"
        @property --id { syntax: "<custom-ident>"; inherits: false; initial-value: x; }
        .box {
            --id: Foo\20 Bar;
            will-change: Foo\20 Bar, \31 23;
            transition-property: Foo\20 Bar, \2d 1;
            animation-name: Foo\20 Bar, a\3a b, \2d ;
            list-style-type: Foo\20 Bar;
            container-name: Foo\20 Bar;
            grid-column-start: Foo\20 Bar;
            grid-row-start: \31 23;
            grid-template-columns: [Foo\20 Bar] 10px;
            content: counter(Foo\20 Bar, \31 23);
            color-scheme: light Foo\20 Bar;
        }"#,
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr_idents.computed_value("--id"), r"Foo\ Bar");
    assert_eq!(tr_idents.computed_value("will-change"), r"Foo\ Bar, \31 23");
    assert_eq!(
        tr_idents.computed_value("transition-property"),
        r"Foo\ Bar, -\31 "
    );
    assert_eq!(
        tr_idents.computed_value("animation-name"),
        r"Foo\ Bar, a\:b, \-"
    );
    assert_eq!(tr_idents.computed_value("list-style-type"), r"Foo\ Bar");
    assert_eq!(tr_idents.computed_value("container-name"), r"Foo\ Bar");
    assert_eq!(tr_idents.computed_value("grid-column-start"), r"Foo\ Bar");
    assert_eq!(tr_idents.computed_value("grid-row-start"), r"\31 23");
    assert_eq!(
        tr_idents.computed_value("grid-template-columns"),
        r"[Foo\ Bar] 10px"
    );
    assert_eq!(
        tr_idents.computed_value("content"),
        r"counter(Foo\ Bar, \31 23)"
    );
    assert_eq!(tr_idents.computed_value("color-scheme"), r"light Foo\ Bar");

    // 转义后的 `container-name` 仍可在后代 `@container Foo\20 Bar (width >= 10em)` 中命中父容器字体度量。
    let cq_css = r"
        .parent { container-type: inline-size; container-name: Foo\20 Bar; font-size: 20px; }
        @container Foo\20 Bar (width >= 10em) { .child { width: 88px; } }
    ";
    let sheet = CompiledSheet::parse_css(cq_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("parent").with_container(
                ContainerTypeFact::InlineSize,
                vec!["Foo Bar".to_owned()],
                Some((px(210), px(100))),
            ),
        )
        .unwrap();
    let mid_id = tree.add_node(Some(p_id), NodeFacts::new("div")).unwrap();
    let child_id = tree
        .add_node(Some(mid_id), NodeFacts::new("div").with_class("child"))
        .unwrap();
    let tree = Arc::new(tree);
    let p_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), p_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let mid_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), mid_id),
        &Inherited::from_parent(&p_style),
        Some(&p_style),
        &env,
    )
    .unwrap();
    let child_trace = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, child_id),
        &Inherited::from_parent(&mid_style),
        Some(&mid_style),
        &env,
    )
    .unwrap();
    assert_eq!(child_trace.computed_value("width"), "88px");
}

#[test]
fn container_query_units_in_media_and_container_queries_match_chrome_158() {
    let mut env = Environment::full_cascade();
    env.viewport_width = px(1000);
    env.viewport_height = px(800);

    // 1. `@media` 中的 `cqw`..`cqmax` 按小视口宽高（1000x800）求值。
    let tr_media = resolve_full(
        "
        @media (min-width: 50cqw) { .box { width: 11px; } }
        @media (min-width: 101cqw) { .box { width: 99px; } }
        @media (min-height: 50cqh) { .box { height: 22px; } }
        @media (height >= 100cqmin) { .box { min-height: 33px; } }
        @media (width >= 100cqmax) { .box { min-width: 44px; } }
        @media (aspect-ratio >= calc(100cqw / 100cqh)) { .box { z-index: 5; } }
        ",
        NodeFacts::new("div").with_class("box"),
        &env,
    );
    assert_eq!(tr_media.computed_value("width"), "11px");
    assert_eq!(tr_media.computed_value("height"), "22px");
    assert_eq!(tr_media.computed_value("min-height"), "33px");
    assert_eq!(tr_media.computed_value("min-width"), "44px");
    assert_eq!(tr_media.computed_value("z-index"), "5");

    // 2. 单层容器无外层容器时回退视口（1000x800）。
    let single_css = "
        @container (width >= 39cqw) { .child { width: 11px; } }
        @container (width >= 41cqw) { .child { width: 99px; } }
    ";
    let sheet = CompiledSheet::parse_css(single_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let c_id = tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::Size,
                Vec::new(),
                Some((px(400), px(200))),
            ),
        )
        .unwrap();
    let ch_id = tree
        .add_node(Some(c_id), NodeFacts::new("div").with_class("child"))
        .unwrap();
    let tree = Arc::new(tree);
    let tr_single = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, ch_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_single.computed_value("width"), "11px");

    // 3. 嵌套容器（gp 600x400 -> outer 800x600 -> inner 400x200）含命名容器、比例表达式与伪元素。
    let nested_css = "
        @container (width >= 50cqw) { .child { width: 10px; } }
        @container (width >= 51cqw) { .child { width: 99px; } }
        @container (height >= 33cqh) { .child { height: 20px; } }
        @container (height >= 34cqh) { .child { height: 99px; } }
        @container (aspect-ratio >= calc(100cqw / 100cqh)) { .child { z-index: 3; } }
        @container (aspect-ratio >= calc(200cqw / 100cqh)) { .child { z-index: 9; } }
        @container outer (width >= 133cqw) { .child { min-width: 30px; } }
        @container outer (width >= 134cqw) { .child { min-width: 99px; } }
        @container (width >= 50cqw) { .inner::before { width: 40px; } }
        @container (width >= 51cqw) { .inner::before { width: 99px; } }
    ";
    let sheet = CompiledSheet::parse_css(nested_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let gp_id = tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::Size,
                Vec::new(),
                Some((px(600), px(400))),
            ),
        )
        .unwrap();
    let outer_id = tree
        .add_node(
            Some(gp_id),
            NodeFacts::new("div").with_container(
                ContainerTypeFact::Size,
                vec!["outer".to_owned()],
                Some((px(800), px(600))),
            ),
        )
        .unwrap();
    let inner_id = tree
        .add_node(
            Some(outer_id),
            NodeFacts::new("div").with_class("inner").with_container(
                ContainerTypeFact::Size,
                Vec::new(),
                Some((px(400), px(200))),
            ),
        )
        .unwrap();
    let child_id = tree
        .add_node(Some(inner_id), NodeFacts::new("div").with_class("child"))
        .unwrap();
    let tree = Arc::new(tree);
    let tr_nested = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), child_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_nested.computed_value("width"), "10px");
    assert_eq!(tr_nested.computed_value("height"), "20px");
    assert_eq!(tr_nested.computed_value("z-index"), "3");
    assert_eq!(tr_nested.computed_value("min-width"), "30px");

    let tr_pseudo = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, inner_id).with_pseudo_element(Some(CascadePseudoElement::Before)),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_pseudo.computed_value("width"), "40px");

    // 4. 独立按轴查找外层容器：gp(size 600x400) -> mid(inline-size 800x600) -> leaf(size 350x250)。
    let axis_css = "
        @container (width >= 43cqw) { .leaf-child { width: 11px; } }
        @container (width >= 44cqw) { .leaf-child { width: 99px; } }
        @container (height >= 50cqh) { .leaf-child { height: 22px; } }
        @container (height >= 63cqh) { .leaf-child { height: 99px; } }
        @container (height >= 50cqmin) { .leaf-child { min-height: 33px; } }
        @container (width >= 43cqmax) { .leaf-child { min-width: 44px; } }
        @container (width >= 44cqmax) { .leaf-child { min-width: 99px; } }
    ";
    let sheet = CompiledSheet::parse_css(axis_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let gp_id = tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::Size,
                Vec::new(),
                Some((px(600), px(400))),
            ),
        )
        .unwrap();
    let mid_id = tree
        .add_node(
            Some(gp_id),
            NodeFacts::new("div").with_container(
                ContainerTypeFact::InlineSize,
                Vec::new(),
                Some((px(800), px(600))),
            ),
        )
        .unwrap();
    let leaf_id = tree
        .add_node(
            Some(mid_id),
            NodeFacts::new("div").with_container(
                ContainerTypeFact::Size,
                Vec::new(),
                Some((px(350), px(250))),
            ),
        )
        .unwrap();
    let lc_id = tree
        .add_node(
            Some(leaf_id),
            NodeFacts::new("div").with_class("leaf-child"),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let tr_axis = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, lc_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(tr_axis.computed_value("width"), "11px");
    assert_eq!(tr_axis.computed_value("height"), "22px");
    assert_eq!(tr_axis.computed_value("min-height"), "33px");
    assert_eq!(tr_axis.computed_value("min-width"), "44px");
}

#[test]
fn named_container_matches_cssom_escaped_and_decoded_names_without_false_positives() {
    let env = Environment::full_cascade();
    let css = r#"
        .c { container-type: inline-size; container-name: foo\.bar Foo\ Bar; }
        @container foo\.bar (min-width: 50px) { .x { color: rgb(255, 0, 0); } }
        @container Foo\ Bar (min-width: 50px) { .x { background-color: rgb(0, 128, 0); } }
        @container foo\\\.bar (min-width: 50px) { .x { padding-top: 99px; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    // 从 `.c` 的 CSSOM 序列化输出拆分并填入 `NodeFacts::container_names`，验证带转义名精确命中且无误命中。
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("c")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let computed_names = c_tr.computed_value("container-name");
    assert_eq!(computed_names, r"foo\.bar Foo\ Bar");

    let mut tree = ElementTree::new();
    let c_id = tree
        .add_node(
            None,
            NodeFacts::new("div").with_class("c").with_container(
                ContainerTypeFact::InlineSize,
                vec![computed_names],
                Some((px(100), px(0))),
            ),
        )
        .unwrap();
    let x_id = tree
        .add_node(Some(c_id), NodeFacts::new("div").with_class("x"))
        .unwrap();
    let tree = Arc::new(tree);
    let tr_x = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, x_id),
        &Inherited::from_parent(&c_tr.style),
        Some(&c_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(tr_x.computed_value("color"), "rgb(255, 0, 0)");
    assert_eq!(tr_x.computed_value("background-color"), "rgb(0, 128, 0)");
    assert_eq!(tr_x.computed_value("padding-top"), "0px");
}

#[test]
fn container_query_root_relative_font_units_and_aspect_ratio_use_root_computed_metrics() {
    let env = Environment {
        viewport_width: px(758),
        viewport_height: px(600),
        ..Environment::full_cascade()
    };
    let css = r#"
        :root { font-size: 40px; line-height: 80px; }
        .c { container-type: size; font-size: 20px; line-height: 30px; }
        @container (min-width: 10rem) { .x { color: rgb(255, 0, 0); } }
        @container (min-width: 5rem) { .x { background-color: rgb(0, 128, 0); } }
        @container (min-width: 2.5rlh) { .x { padding-top: 11px; } }
        @container (min-width: 3rlh) { .x { padding-bottom: 99px; } }
        @container (aspect-ratio >= calc(200px / 2.5rem)) { .x { margin-top: 7px; } }
        @container (aspect-ratio >= calc(200px / 2rem)) { .x { margin-bottom: 99px; } }
        @media (min-width: 30rem) { .x { padding-left: 13px; } }
    "#;
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet],
        ..StyleLayers::EMPTY
    };

    let mut tree = ElementTree::new();
    let root_id = tree
        .add_node(
            None,
            NodeFacts::new("html").with_states(super::PseudoStateFlags::ROOT),
        )
        .unwrap();
    let c_id = tree
        .add_node(
            Some(root_id),
            NodeFacts::new("div").with_class("c").with_container(
                ContainerTypeFact::Size,
                Vec::new(),
                Some((px(200), px(100))),
            ),
        )
        .unwrap();
    let x_id = tree
        .add_node(Some(c_id), NodeFacts::new("div").with_class("x"))
        .unwrap();
    let tree = Arc::new(tree);

    let root_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), root_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let c_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), c_id),
        &Inherited::from_parent(&root_tr.style),
        Some(&root_tr.style),
        &env,
    )
    .unwrap();
    let x_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(tree, x_id),
        &Inherited::from_parent(&c_tr.style),
        Some(&c_tr.style),
        &env,
    )
    .unwrap();

    // `@container` 中 `1rem == 40px`、`1rlh == 80px`：`10rem = 400px > 200px` 不命中，`5rem = 200px` 命中；
    // `2.5rlh = 200px` 命中，`3rlh = 240px` 不命中；`200px / 2.5rem = 2` 命中、`200px / 2rem = 2.5` 不命中；
    // 而 `@media (min-width: 30rem)` 按初始根字号 `16px` 折算为 `480px <= 758px` 命中。
    assert_eq!(x_tr.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(x_tr.computed_value("background-color"), "rgb(0, 128, 0)");
    assert_eq!(x_tr.computed_value("padding-top"), "11px");
    assert_eq!(x_tr.computed_value("padding-bottom"), "0px");
    assert_eq!(x_tr.computed_value("margin-top"), "7px");
    assert_eq!(x_tr.computed_value("margin-bottom"), "0px");
    assert_eq!(x_tr.computed_value("padding-left"), "13px");
}

#[test]
fn tree_child_inherits_parent_direction_without_parent_style() {
    let env = Environment::full_cascade();
    let mut tree = ElementTree::new();
    let mut root_facts = NodeFacts::new("html");
    root_facts.direction = Some(super::CascadeDirection::Ltr);
    let root = tree.add_node(None, root_facts).unwrap();
    let parent = tree.add_node(Some(root), NodeFacts::new("div")).unwrap();
    let child = tree.add_node(Some(parent), NodeFacts::new("div")).unwrap();
    let mut child_ltr_facts = NodeFacts::new("div");
    child_ltr_facts.direction = Some(super::CascadeDirection::Ltr);
    let child_with_dir = tree.add_node(Some(parent), child_ltr_facts).unwrap();
    let tree = Arc::new(tree);

    let mut parent_style = super::ComputedStyle::initial();
    parent_style.props.direction = super::CascadeDirection::Rtl;
    let inherited = Inherited::from_parent(&parent_style);

    // 省略可选 `parent_style` 时，仍遵循 `Inherited::from_parent` 的父级 `rtl`，不被祖先 `dir="ltr"` 覆盖。
    let got = Resolve::resolve_layers(
        &StyleLayers::EMPTY,
        &Facts::in_tree(Arc::clone(&tree), child),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(got.props.direction, super::CascadeDirection::Rtl);

    // 子节点自身显式 `dir="ltr"` 表现提示仍优先于父级继承的 `rtl`。
    let got_own = Resolve::resolve_layers(
        &StyleLayers::EMPTY,
        &Facts::in_tree(tree, child_with_dir),
        &inherited,
        None,
        &env,
    )
    .unwrap();
    assert_eq!(got_own.props.direction, super::CascadeDirection::Ltr);
}
