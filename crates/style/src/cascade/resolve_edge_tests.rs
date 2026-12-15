//! 级联与求值边界回归测试：覆盖跨表 `@layer`、`revert-layer !important`、自定义属性循环、
//! 记号安全代换、`@property` 校验、CSS-wide 穷举、配色方案/`light-dark()`/广色域/相对色、
//! 混合长度百分比数学、独立节点匹配、`@supports` 与选择器 DoS 防护。

use std::sync::Arc;
use std::time::Instant;

use super::*;

#[allow(clippy::too_many_arguments)]
fn resolve_full_with_sheets(
    base: &[&CompiledSheet],
    components: &[&CompiledSheet],
    utilities: &[&CompiledSheet],
    inline: &[InlineDecl],
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    env: &Environment,
) -> ResolveTrace {
    let layers = StyleLayers {
        base,
        components,
        utilities,
        inline,
    };
    Resolve::resolve_layers_with_trace(&layers, facts, inherited, parent_style, env)
        .expect("resolve should succeed")
}

fn resolve_single_css(css: &str, inline_css: &str, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
        .expect("sheet parse should succeed");
    let inline = if inline_css.is_empty() {
        Vec::new()
    } else {
        InlineDecl::parse_css(inline_css, CapabilityMatrix::FULL_CASCADE)
            .expect("inline parse should succeed")
    };
    let node = NodeFacts::new("div").with_classes(["box"]);
    let facts = Facts::standalone(node);
    let inherited = Inherited::root(env);
    resolve_full_with_sheets(&[], &[], &[&sheet], &inline, &facts, &inherited, None, env)
}

#[test]
fn origin_wide_hierarchical_layers_and_anonymous_isolation() {
    let env = Environment::full_cascade();
    // 场景 1：表 0 无层规则必须胜过表 1 具名 `@layer foo`（CSS Cascade 5 同原点无层恒胜有层）。
    let s0 = CompiledSheet::parse_css(
        ".box { color: rgb(10, 20, 30); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let s1 = CompiledSheet::parse_css(
        "@layer foo { .box { color: rgb(40, 50, 60); } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let node = NodeFacts::new("div").with_classes(["box"]);
    let facts = Facts::standalone(node);
    let inherited = Inherited::root(&env);
    let trace =
        resolve_full_with_sheets(&[], &[&s0, &s1], &[], &[], &facts, &inherited, None, &env);
    assert_eq!(trace.style.text.color, ColorRgba::new(10, 20, 30, 255));

    // 场景 2：跨表层次化子层 `a.b < a < unlayered`（子层后序先于父层，表 0 声明 `@layer a`、表 1 写入 `@layer a { @layer b }`）。
    let p0 = CompiledSheet::parse_css(
        "@layer a { .box { color: rgb(11, 11, 11); } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let p1 = CompiledSheet::parse_css(
        "@layer a { @layer b { .box { color: rgb(22, 22, 22); } } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let trace_sub =
        resolve_full_with_sheets(&[], &[&p0, &p1], &[], &[], &facts, &inherited, None, &env);
    assert_eq!(trace_sub.style.text.color, ColorRgba::new(11, 11, 11, 255));

    // 场景 3：不同样式表中的匿名 `@layer` 互不合并，`revert-layer` 仅回退表 1 自己的匿名层并落回表 0 匿名层。
    let a0 = CompiledSheet::parse_css(
        "@layer { .box { color: rgb(7, 7, 7); } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let a1 = CompiledSheet::parse_css(
        "@layer { .box { color: rgb(8, 8, 8); color: revert-layer; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let trace_anon =
        resolve_full_with_sheets(&[], &[&a0, &a1], &[], &[], &facts, &inherited, None, &env);
    assert_eq!(trace_anon.style.text.color, ColorRgba::new(7, 7, 7, 255));
}

#[test]
fn revert_layer_important_unwinds_exact_logical_layers_including_custom_props() {
    let env = Environment::full_cascade();

    // `@layer a { 1 } @layer b { 2; revert-layer !important } unlayered { 3 }` -> `rgb(1, 1, 1)`
    let t1 = resolve_single_css(
        "@layer a { .box { color: rgb(1, 1, 1); } }
         @layer b { .box { color: rgb(2, 2, 2); color: revert-layer !important; } }
         .box { color: rgb(3, 3, 3); }",
        "",
        &env,
    );
    assert_eq!(t1.style.text.color, ColorRgba::new(1, 1, 1, 255));

    // 同上但 unlayered 也有 `!important`，仍被 `b !important revert-layer` 一并回退到 `a` -> `rgb(1, 1, 1)`
    let t2 = resolve_single_css(
        "@layer a { .box { color: rgb(1, 1, 1); } }
         @layer b { .box { color: rgb(2, 2, 2); color: revert-layer !important; } }
         .box { color: rgb(3, 3, 3); color: rgb(30, 30, 30) !important; }",
        "",
        &env,
    );
    assert_eq!(t2.style.text.color, ColorRgba::new(1, 1, 1, 255));

    // 同时存在 inline 普通声明，仍被 `b !important revert-layer` 回退 -> `rgb(1, 1, 1)`
    let t3 = resolve_single_css(
        "@layer a { .box { color: rgb(1, 1, 1); } }
         @layer b { .box { color: rgb(2, 2, 2); color: revert-layer !important; } }",
        "color: rgb(4, 4, 4);",
        &env,
    );
    assert_eq!(t3.style.text.color, ColorRgba::new(1, 1, 1, 255));

    // 最底层 `a` 的 `revert-layer !important` 回退至初始/继承黑 -> `rgb(0, 0, 0)`
    let t4 = resolve_single_css(
        "@layer a { .box { color: rgb(1, 1, 1); color: revert-layer !important; } }
         @layer b { .box { color: rgb(2, 2, 2); color: rgb(20, 20, 20) !important; } }
         .box { color: rgb(3, 3, 3); }",
        "",
        &env,
    );
    assert_eq!(t4.style.text.color, ColorRgba::BLACK);

    // inline `revert-layer !important` 回退 inline 普通与重要，落回最高样式表 `!important` (`b !important`) -> `rgb(20, 20, 20)`
    let t5 = resolve_single_css(
        "@layer b { .box { color: rgb(2, 2, 2); color: rgb(20, 20, 20) !important; } }
         .box { color: rgb(3, 3, 3); color: rgb(30, 30, 30) !important; }",
        "color: rgb(4, 4, 4); color: revert-layer !important;",
        &env,
    );
    assert_eq!(t5.style.text.color, ColorRgba::new(20, 20, 20, 255));

    // 自定义属性 `--c` 同样执行 `revert-layer !important` 回退。
    let t6 = resolve_single_css(
        "@layer a { .box { --c: rgb(9, 8, 7); } }
         @layer b { .box { --c: rgb(2, 2, 2); --c: revert-layer !important; } }
         .box { --c: rgb(3, 3, 3); color: var(--c); }",
        "",
        &env,
    );
    assert_eq!(t6.style.text.color, ColorRgba::new(9, 8, 7, 255));
}

#[test]
fn full_cascade_drops_invalid_literals_pre_cascade_but_iacvt_var_and_keeps_parse_safe() {
    let env = Environment::full_cascade();

    // 静态非法字面量在预级联期丢弃，不遮蔽先前合法的 `display: flex`。
    let t_lit = resolve_single_css(
        ".box { display: flex; display: bogus; all: bogus; }",
        "",
        &env,
    );
    assert_eq!(t_lit.style.layout.display, DisplayVal::Flex);
    assert_eq!(t_lit.computed_value("display"), "flex");
    assert!(!t_lit.properties["display"].invalid_at_computed_value_time);

    // 含 `var()` 的声明进入级联决胜并在求值期触发 IACVT -> `unset` (`inline`)。
    let t_var = resolve_single_css(
        ".box { --bad: bogus; display: flex; display: var(--bad); }",
        "",
        &env,
    );
    assert_eq!(t_var.style.layout.display, DisplayVal::Inline);
    assert_eq!(t_var.computed_value("display"), "inline");
    assert!(t_var.properties["display"].invalid_at_computed_value_time);

    // `Parse::run(ParseInput::StyleText(...))` 禁止通过 `}` 闭合逃逸注入额外规则。
    let injected = Parse::run(
        ParseInput::StyleText("color: red; } .evil { display: none; } .x {"),
        CapabilityMatrix::FULL_CASCADE,
    );
    if let Ok(sheet) = injected {
        assert_eq!(sheet.rule_count(), 1);
    }

    // `SheetBuilder::push_css_rule` 嵌套展开不与后续显式 `rule_order` 碰撞。
    let mut builder = SheetBuilder::for_lowered_rules();
    builder
        .push_css_rule(
            0,
            ".a { color: rgb(1, 0, 0); &.b { color: rgb(0, 0, 255); } }",
            None,
        )
        .unwrap();
    builder
        .push_css_rule(1, ".a.b { color: rgb(0, 128, 0); }", None)
        .unwrap();
    let built = builder.build();
    let node = NodeFacts::new("div").with_classes(["a", "b"]);
    let trace = resolve_full_with_sheets(
        &[],
        &[],
        &[&built],
        &[],
        &Facts::standalone(node),
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(trace.style.text.color, ColorRgba::new(0, 128, 0, 255));
}

#[test]
fn custom_props_css_wide_keywords_and_deterministic_cycles_with_fallbacks() {
    let env = Environment::full_cascade();

    // `--x: initial` 与 `@property` `inherits: false` 下的显式 `inherit` / `unset` / `initial`。
    let sheet = CompiledSheet::parse_css(
        "@property --reg { syntax: '<length>'; inherits: false; initial-value: 12px; }
         .parent { --unreg: 20px; --reg: 30px; }
         .child-init { --unreg: initial; --reg: initial; padding-top: var(--unreg, 5px); padding-right: var(--reg); }
         .child-inherit { --reg: inherit; padding-top: var(--reg); }
         .child-unset { --reg: unset; padding-top: var(--reg); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(None, NodeFacts::new("div").with_classes(["parent"]))
        .unwrap();
    let c_init = tree
        .add_node(
            Some(p_id),
            NodeFacts::new("div").with_classes(["child-init"]),
        )
        .unwrap();
    let c_inherit = tree
        .add_node(
            Some(p_id),
            NodeFacts::new("div").with_classes(["child-inherit"]),
        )
        .unwrap();
    let c_unset = tree
        .add_node(
            Some(p_id),
            NodeFacts::new("div").with_classes(["child-unset"]),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let root_inherited = Inherited::root(&env);
    let p_trace = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), p_id),
        &root_inherited,
        None,
        &env,
    );
    let child_inherited = Inherited::from_parent(&p_trace.style);

    let t_init = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), c_init),
        &child_inherited,
        Some(&p_trace.style),
        &env,
    );
    assert_eq!(t_init.computed_value("padding-top"), "5px");
    assert_eq!(t_init.computed_value("padding-right"), "12px");

    let t_inherit = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), c_inherit),
        &child_inherited,
        Some(&p_trace.style),
        &env,
    );
    assert_eq!(t_inherit.computed_value("padding-top"), "30px");

    let t_unset = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), c_unset),
        &child_inherited,
        Some(&p_trace.style),
        &env,
    );
    assert_eq!(t_unset.computed_value("padding-top"), "12px");

    // 确定性活跃依赖图循环检测：未激活回退不构成环；真环双方全失效（无关驻留次序）；非环消费方正常取回退。
    let cyc1 = resolve_single_css(
        ".box { --cyc-b1: 20px; --cyc-a1: var(--cyc-b1, var(--cyc-a1)); padding-top: var(--cyc-a1); }",
        "",
        &env,
    );
    assert_eq!(cyc1.computed_value("padding-top"), "20px");

    let cyc2 = resolve_single_css(
        ".box { --cyc-a2: var(--cyc-b2, 10px); --cyc-b2: var(--cyc-a2, 20px);
                padding-top: var(--cyc-a2, 7px); padding-right: var(--cyc-b2, 9px); }",
        "",
        &env,
    );
    assert_eq!(cyc2.computed_value("padding-top"), "7px");
    assert_eq!(cyc2.computed_value("padding-right"), "9px");

    // 反向声明顺序给出完全一致结果。
    let cyc2_rev = resolve_single_css(
        ".box { --cyc-b3: var(--cyc-a3, 20px); --cyc-a3: var(--cyc-b3, 10px);
                padding-top: var(--cyc-a3, 7px); padding-right: var(--cyc-b3, 9px); }",
        "",
        &env,
    );
    assert_eq!(cyc2_rev.computed_value("padding-top"), "7px");
    assert_eq!(cyc2_rev.computed_value("padding-right"), "9px");

    // 非环入口 `--entry` 引用环内 `--loop1`/`--loop2`：`--entry` 取回退 `10px`，环内双方均 GI。
    let cyc3 = resolve_single_css(
        ".box { --entry: var(--loop1, 10px); --loop1: var(--loop2, 20px); --loop2: var(--loop1, 30px);
                padding-top: var(--entry); padding-right: var(--loop1, 1px); padding-bottom: var(--loop2, 2px); }",
        "",
        &env,
    );
    assert_eq!(cyc3.computed_value("padding-top"), "10px");
    assert_eq!(cyc3.computed_value("padding-right"), "1px");
    assert_eq!(cyc3.computed_value("padding-bottom"), "2px");

    // 8 字形全连通 SCC（`--f1` <-> `--f2` <-> `--f3`）全员失效。
    let fig8 = resolve_single_css(
        ".box { --f1: var(--f2, 1px); --f2: var(--f1, 2px) var(--f3, 3px); --f3: var(--f2, 4px);
                padding-top: var(--f1, 11px); padding-right: var(--f2, 12px); padding-bottom: var(--f3, 13px); }",
        "",
        &env,
    );
    assert_eq!(fig8.computed_value("padding-top"), "11px");
    assert_eq!(fig8.computed_value("padding-right"), "12px");
    assert_eq!(fig8.computed_value("padding-bottom"), "13px");
}

#[test]
fn var_token_pasting_important_injection_attr_property_and_strict_tokens() {
    let env = Environment::full_cascade();

    // 记号边界隔离：`var(--n)px` 绝不拼接为 `10px`，触发 IACVT (`0px`)。
    let paste = resolve_single_css(
        ".box { --n: 10; --x: var(--n)px; padding-top: 8px; padding-top: var(--x); }",
        "",
        &env,
    );
    assert_eq!(paste.computed_value("padding-top"), "0px");
    assert!(paste.properties["padding-top"].invalid_at_computed_value_time);

    // CSS Syntax 3 禁止声明值顶层 `!`：`CURRENT` 与单声明校验拒绝，`FULL_CASCADE` 丢弃坏声明并保留同规则其他声明；
    // 当外部主题或继承自定义属性注入 `!` / `!important` 时，`var()` 代换在长手、简写与 `direction` 上均触发 IACVT。
    assert!(CompiledSheet::parse_css(".box { --bang: !; }", CapabilityMatrix::CURRENT).is_err());
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css("--bang", "!")
            .is_err()
    );
    let bang_sheet =
        CompiledSheet::parse_css(".box { --bang: !; }", CapabilityMatrix::FULL_CASCADE).unwrap();
    assert_eq!(bang_sheet.rule_count(), 0);
    let imp_sheet = CompiledSheet::parse_css(
        ".box { padding-top: 9px; padding-top: 20px var(--bang)var(--imp);
                margin: 5px; margin: 12px var(--bang)var(--imp);
                direction: rtl var(--bang)var(--imp); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut imp_tv = ThemeVars::new();
    imp_tv.insert("--bang", "!").unwrap();
    imp_tv.insert("--imp", "important").unwrap();
    let imp_env = Environment {
        theme_vars: Arc::new(imp_tv),
        ..Environment::full_cascade()
    };
    let imp_inj = resolve_full_with_sheets(
        &[],
        &[],
        &[&imp_sheet],
        &[],
        &Facts::standalone(NodeFacts::new("div").with_classes(["box"])),
        &Inherited::root(&imp_env),
        None,
        &imp_env,
    );
    assert_eq!(imp_inj.computed_value("padding-top"), "0px");
    assert!(imp_inj.properties["padding-top"].invalid_at_computed_value_time);
    assert_eq!(imp_inj.computed_value("margin-top"), "0px");
    assert!(imp_inj.properties["margin-top"].invalid_at_computed_value_time);
    assert_eq!(imp_inj.style.props.direction, CascadeDirection::Ltr);
    assert!(imp_inj.properties["direction"].invalid_at_computed_value_time);

    // `attr()` 转义多行/引号并支持回退。
    let attr_sheet = CompiledSheet::parse_css(
        r#".box { content: attr(data-msg) " / " attr(data-missing, "fallback"); }"#,
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let attr_node = NodeFacts::new("div")
        .with_classes(["box"])
        .with_attr("data-msg", "a\nb\"c");
    let t_attr = resolve_full_with_sheets(
        &[],
        &[],
        &[&attr_sheet],
        &[],
        &Facts::standalone(attr_node),
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(
        t_attr.style.props.content.as_deref(),
        Some(r#""a\a b\"c / fallback""#)
    );

    // `@property` 非法注册（`<length> | *`、缺 `initial-value`、`1em` 计算依赖初始值）被忽略；
    // 合法 `<string>` / `<length> | <color>` 运行时校验生效且 `em` 延迟绝对化。
    let prop_trace = resolve_single_css(
        "@property --bad-union { syntax: '<length> | *'; inherits: false; initial-value: 1px; }
         @property --bad-em { syntax: '<length>'; inherits: false; initial-value: 1em; }
         @property --good-str { syntax: '<string>'; inherits: false; initial-value: 'ok'; }
         @property --good-union { syntax: '<length> | <color>'; inherits: false; initial-value: 4px; }
         .box {
           font-size: 20px;
           --bad-em: 10px;
           --good-str: 123;
           --good-union: 2em;
           padding-top: var(--good-union);
         }",
        "",
        &env,
    );
    // `@property` `<string>` 计算值按 CSSOM 规范统一序列化为双引号字面量。
    assert_eq!(prop_trace.computed_value("--good-str"), "\"ok\"");
    assert_eq!(prop_trace.computed_value("--good-union"), "40px");
    assert_eq!(prop_trace.computed_value("padding-top"), "40px");

    // `strict_theme_tokens` 在自定义属性与 `direction` 上均严格报错，含 fallback 时放行。
    let strict_env = Environment {
        strict_theme_tokens: true,
        ..Environment::full_cascade()
    };
    let s_custom = CompiledSheet::parse_css(
        ".box { --x: var(--missing-tok); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let s_dir = CompiledSheet::parse_css(
        ".box { direction: var(--missing-dir); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let s_fb = CompiledSheet::parse_css(
        ".box { --x: var(--missing-ok, 14px); padding-top: var(--x); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let box_facts = Facts::standalone(NodeFacts::new("div").with_classes(["box"]));
    let strict_inherited = Inherited::root(&strict_env);
    let err_custom = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&s_custom],
            ..StyleLayers::EMPTY
        },
        &box_facts,
        &strict_inherited,
        None,
        &strict_env,
    );
    assert!(
        matches!(err_custom, Err(ResolveError::MissingThemeToken { ref name }) if name == "--missing-tok")
    );
    let err_dir = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&s_dir],
            ..StyleLayers::EMPTY
        },
        &box_facts,
        &strict_inherited,
        None,
        &strict_env,
    );
    assert!(
        matches!(err_dir, Err(ResolveError::MissingThemeToken { ref name }) if name == "--missing-dir")
    );
    let ok_fb = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&s_fb],
            ..StyleLayers::EMPTY
        },
        &box_facts,
        &strict_inherited,
        None,
        &strict_env,
    )
    .unwrap();
    assert_eq!(ok_fb.computed_value("padding-top"), "14px");
}

#[test]
fn exhaustive_initial_inherit_all_typed_props_formatting_and_forced_colors() {
    let env = Environment {
        text_scale: FixedFactor::from_f64(1.25),
        ..Environment::full_cascade()
    };
    let sheet = CompiledSheet::parse_css(
        ".parent {
           color: oklch(0.6 0.2 150);
           width: 120px;
           display: inline-block;
           font-style: italic;
           font-stretch: condensed;
           color-scheme: light dark;
           scrollbar-color: rgb(1, 2, 3) rgb(4, 5, 6);
           scrollbar-width: thin;
           font-feature-settings: 'liga' 0;
           font-variation-settings: 'wght' 650;
           cursor: col-resize;
           justify-content: left;
           outline-color: rgb(12, 34, 56);
           object-fit: cover;
           box-shadow: 1px 2px 3px 4px rgb(10, 20, 30);
           direction: rtl;
         }
         .child-init {
           color: initial;
           font-size: initial;
           border-top-color: currentColor;
           font-style: initial;
         }
         .child-inherit {
           width: inherit;
           display: inherit;
           box-shadow: inherit;
           outline-color: inherit;
         }
         .child-all-init {
           all: initial;
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(None, NodeFacts::new("div").with_classes(["parent"]))
        .unwrap();
    let c1 = tree
        .add_node(
            Some(p_id),
            NodeFacts::new("div").with_classes(["child-init"]),
        )
        .unwrap();
    let c2 = tree
        .add_node(
            Some(p_id),
            NodeFacts::new("div").with_classes(["child-inherit"]),
        )
        .unwrap();
    let c3 = tree
        .add_node(
            Some(p_id),
            NodeFacts::new("div").with_classes(["child-all-init"]),
        )
        .unwrap();
    let tree = Arc::new(tree);
    let root_inherited = Inherited::root(&env);

    let p_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), p_id),
        &root_inherited,
        None,
        &env,
    );
    assert_eq!(p_tr.style.layout.display, DisplayVal::InlineBlock);
    assert_eq!(p_tr.computed_value("display"), "inline-block");
    assert_eq!(p_tr.computed_value("direction"), "rtl");
    assert_eq!(
        p_tr.style.text.font_stretch,
        FixedPercent::from_f64_percent(75.0)
    );
    assert_eq!(p_tr.style.props.color_scheme.as_deref(), Some("light dark"));
    assert_eq!(
        p_tr.style.props.scrollbar_color,
        Some((ColorRgba::new(1, 2, 3, 255), ColorRgba::new(4, 5, 6, 255)))
    );
    assert_eq!(p_tr.style.props.scrollbar_width, ScrollbarWidthVal::Thin);
    assert_eq!(
        p_tr.style.props.font_feature_settings.as_deref(),
        Some("\"liga\" 0")
    );
    assert_eq!(
        p_tr.style.props.font_variation_settings.as_deref(),
        Some("\"wght\" 650")
    );
    assert_eq!(p_tr.style.props.cursor, CursorVal::ColResize);
    assert_eq!(p_tr.style.layout.justify_content, AlignVal::Left);
    assert_eq!(
        p_tr.style.paint.outline_color,
        ColorRgba::new(12, 34, 56, 255)
    );
    assert_eq!(p_tr.computed_value("outline-color"), "rgb(12, 34, 56)");
    assert_eq!(p_tr.style.paint.object_fit, ObjectFitVal::Cover);

    let inherited_from_p = Inherited::from_parent(&p_tr.style);
    let c1_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), c1),
        &inherited_from_p,
        Some(&p_tr.style),
        &env,
    );
    // `color: initial` 重置为黑且同步到 `currentColor`（不再残留父级 `oklch`）！
    assert_eq!(c1_tr.style.text.color, ColorRgba::BLACK);
    assert_eq!(c1_tr.style.paint.border_color.top, ColorRgba::BLACK);
    assert_eq!(c1_tr.computed_value("border-top-color"), "rgb(0, 0, 0)");
    assert_eq!(c1_tr.style.text.font_size, env.scaled_root_font_size());
    assert_eq!(c1_tr.style.text.font_style, FontStyleVal::Normal);

    let c2_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), c2),
        &inherited_from_p,
        Some(&p_tr.style),
        &env,
    );
    assert_eq!(
        c2_tr.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(120)))
    );
    assert_eq!(c2_tr.style.layout.display, DisplayVal::InlineBlock);
    assert_eq!(c2_tr.computed_value("display"), "inline-block");
    assert_eq!(
        c2_tr.computed_value("box-shadow"),
        "rgb(10, 20, 30) 1px 2px 3px 4px"
    );
    assert_eq!(
        c2_tr.style.paint.outline_color,
        ColorRgba::new(12, 34, 56, 255)
    );
    assert_eq!(c2_tr.computed_value("outline-color"), "rgb(12, 34, 56)");

    let c3_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), c3),
        &inherited_from_p,
        Some(&p_tr.style),
        &env,
    );
    // `all: initial` 重置全部标准属性但排除 `direction`。
    assert_eq!(c3_tr.style.props.direction, CascadeDirection::Rtl);
    assert_eq!(c3_tr.style.text.font_style, FontStyleVal::Normal);
    assert_eq!(c3_tr.style.props.cursor, CursorVal::Auto);

    // `forced-colors: active` 下：`auto` 强制配对系统背景，`preserve-parent-color` 仅使继承 `color`
    // 取父级 used 颜色，其余显式作者色（`color`/`background-color`）按规范与 `none` 同样保留。
    let fc_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::full_cascade()
    };
    let fc_sheet = CompiledSheet::parse_css(
        ".btn { color: ButtonText; background-color: yellow; }
         .inner { forced-color-adjust: preserve-parent-color; background-color: yellow; border-top-color: initial; }
         .inner-explicit { forced-color-adjust: preserve-parent-color; color: red; background-color: yellow; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut fc_tree = ElementTree::new();
    let b_id = fc_tree
        .add_node(None, NodeFacts::new("div").with_classes(["btn"]))
        .unwrap();
    let i_id = fc_tree
        .add_node(Some(b_id), NodeFacts::new("div").with_classes(["inner"]))
        .unwrap();
    let ie_id = fc_tree
        .add_node(
            Some(b_id),
            NodeFacts::new("div").with_classes(["inner-explicit"]),
        )
        .unwrap();
    let fc_tree = Arc::new(fc_tree);
    let b_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&fc_sheet],
        &[],
        &Facts::in_tree(Arc::clone(&fc_tree), b_id),
        &Inherited::root(&fc_env),
        None,
        &fc_env,
    );
    assert_eq!(b_tr.style.text.color, fc_env.system_colors.button_text);
    assert_eq!(
        b_tr.style.paint.background_color,
        fc_env.system_colors.button_face
    );
    let i_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&fc_sheet],
        &[],
        &Facts::in_tree(Arc::clone(&fc_tree), i_id),
        &Inherited::from_parent(&b_tr.style),
        Some(&b_tr.style),
        &fc_env,
    );
    assert_eq!(i_tr.style.text.color, fc_env.system_colors.button_text);
    assert_eq!(
        i_tr.style.paint.background_color,
        ColorRgba::new(255, 255, 0, 255)
    );
    assert_eq!(
        i_tr.style.paint.border_color.top,
        fc_env.system_colors.button_text
    );
    let ie_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&fc_sheet],
        &[],
        &Facts::in_tree(Arc::clone(&fc_tree), ie_id),
        &Inherited::from_parent(&b_tr.style),
        Some(&b_tr.style),
        &fc_env,
    );
    assert_eq!(ie_tr.style.text.color, ColorRgba::new(255, 0, 0, 255));
    assert_eq!(
        ie_tr.style.paint.background_color,
        ColorRgba::new(255, 255, 0, 255)
    );
}

#[test]
fn shorthand_strictness_negative_lengths_integer_rounding_and_registered_fonts() {
    let env = Environment::full_cascade();
    let tr = resolve_single_css(
        ".box {
           flex: 2 3 10px; flex: bogus; flex: -1;
           background: rgb(10, 20, 30); background: red bogus;
           border: 2px solid rgb(1, 2, 3); border: 1px 2px solid;
           border-radius: 6px; border-radius: 4px / bogus;
           padding-top: 8px; padding-top: -10px;
           padding-right: calc(-10px);
           z-index: 5; z-index: 1.5;
           order: calc(1.5);
           padding-left: 1px;
         }",
        "",
        &env,
    );
    assert_eq!(tr.style.layout.flex_grow, FixedFactor::from_f64(2.0));
    assert_eq!(tr.style.layout.flex_shrink, FixedFactor::from_f64(3.0));
    assert_eq!(
        tr.style.paint.background_color,
        ColorRgba::new(10, 20, 30, 255)
    );
    assert_eq!(tr.style.layout.border_width.top, FixedPx::from_px_i32(2));
    assert_eq!(
        tr.style.paint.border_radius.top_left,
        LengthPercentage::Px(FixedPx::from_px_i32(6))
    );
    assert_eq!(tr.computed_value("padding-top"), "8px");
    assert_eq!(tr.computed_value("padding-right"), "0px");
    assert_eq!(tr.style.layout.z_index, ZIndexVal::Integer(5));
    assert_eq!(tr.style.layout.order, 2);

    // CSS Values 4 中点向 `+∞` 舍入：`calc(-1.5)` -> `-1`（而非 Rust `.round()` 的 `-2`）。
    let neg_half = resolve_single_css(".box { z-index: calc(-1.5); }", "", &env);
    assert_eq!(neg_half.style.layout.z_index, ZIndexVal::Integer(-1));

    // `registered_fonts` 校验整个逗号回退链中的全部非通用字体族。
    let font_env = Environment {
        registered_fonts: Some(Arc::from(["Inter".to_owned()])),
        ..Environment::full_cascade()
    };
    let ok_font = resolve_single_css(".box { font-family: 'Inter', sans-serif; }", "", &font_env);
    assert_eq!(ok_font.computed_value("font-family"), "Inter, sans-serif");

    let bad_sheet = CompiledSheet::parse_css(
        ".box { font-family: 'Inter', 'MissingFont', sans-serif; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let bad_res = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&bad_sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("div").with_classes(["box"])),
        &Inherited::root(&font_env),
        None,
        &font_env,
    );
    assert!(
        matches!(bad_res, Err(ResolveError::UnknownFontFamily { ref family }) if family == "MissingFont")
    );
}

#[test]
fn css_color_4_5_hsl_hwb_none_light_dark_relative_and_wide_gamut() {
    let dark_env = Environment {
        color_scheme: ColorSchemePref::Dark,
        ..Environment::full_cascade()
    };
    let light_env = Environment {
        color_scheme: ColorSchemePref::Light,
        ..Environment::full_cascade()
    };

    // D1: `hsl()` & `hwb()` 数值与百分比均归一到 `[0..1]`。
    let d1 = resolve_single_css(
        ".box {
           color: hsl(120 100 50);
           background-color: hwb(120 20 20);
           border-top-color: hsl(120 100% 50%);
           border-bottom-color: hwb(120 20% 20%);
         }",
        "",
        &light_env,
    );
    assert_eq!(d1.style.text.color, ColorRgba::new(0, 255, 0, 255));
    assert_eq!(
        d1.style.paint.border_color.top,
        ColorRgba::new(0, 255, 0, 255)
    );
    assert_eq!(
        d1.style.paint.background_color,
        ColorRgba::new(51, 204, 51, 255)
    );
    assert_eq!(
        d1.style.paint.border_color.bottom,
        ColorRgba::new(51, 204, 51, 255)
    );

    // D2: `none` 缺失分量保留与 `color-mix()` 同类/alpha 结转。
    let d2 = resolve_single_css(
        ".box {
           color: rgb(none 0 0);
           background-color: rgb(255 0 0 / none);
           border-top-color: oklch(0.5 0.1 none);
           border-right-color: color-mix(in oklab, oklab(none 0.1 0.2), oklab(0.8 0.3 0.4));
           border-bottom-color: color-mix(in srgb, rgb(255 0 0 / none), rgb(0 0 255 / 0.5));
           border-left-color: color-mix(in srgb, rgb(255 0 0 / none), rgb(0 0 255 / none));
         }",
        "",
        &light_env,
    );
    assert_eq!(d2.computed_value("color"), "color(srgb none 0 0)");
    assert_eq!(
        d2.computed_value("background-color"),
        "color(srgb 1 0 0 / none)"
    );
    assert_eq!(d2.computed_value("border-top-color"), "oklch(0.5 0.1 none)");
    assert_eq!(
        d2.computed_value("border-right-color"),
        "oklab(0.8 0.2 0.3)"
    );
    assert_eq!(
        d2.computed_value("border-bottom-color"),
        "color(srgb 0.5 0 0.5 / 0.5)"
    );
    assert_eq!(
        d2.computed_value("border-left-color"),
        "color(srgb 0.5 0 0.5 / none)"
    );

    // D3: `light-dark()` 随 `color-scheme` 与 `env.color_scheme` 切换；非法分支拒绝整个声明。
    let ld_dark = resolve_single_css(
        ".box { color-scheme: light dark; color: light-dark(rgb(10, 20, 30), rgb(40, 50, 60)); }",
        "",
        &dark_env,
    );
    assert_eq!(ld_dark.style.text.color, ColorRgba::new(40, 50, 60, 255));
    let ld_light = resolve_single_css(
        ".box { color-scheme: light dark; color: light-dark(rgb(10, 20, 30), rgb(40, 50, 60)); }",
        "",
        &light_env,
    );
    assert_eq!(ld_light.style.text.color, ColorRgba::new(10, 20, 30, 255));
    let ld_norm = resolve_single_css(
        ".box { color-scheme: normal; color: light-dark(rgb(10, 20, 30), rgb(40, 50, 60)); }",
        "",
        &dark_env,
    );
    assert_eq!(ld_norm.style.text.color, ColorRgba::new(10, 20, 30, 255));
    let ld_bad = resolve_single_css(
        ".box { color: rgb(1, 2, 3); color: light-dark(rgb(10, 20, 30), bogus); }",
        "",
        &light_env,
    );
    assert_eq!(ld_bad.style.text.color, ColorRgba::new(1, 2, 3, 255));

    // D3: 全部相对色语法（`hsl`/`hwb`/`rgb`/`oklch`/`color(from ...)`）含通道算式与广色域精确矩阵。
    let rel = resolve_single_css(
        ".box {
           color: hsl(from rgb(255, 0, 0) calc(h + 120) s l);
           background-color: hwb(from rgb(255, 0, 0) calc(h + 240) w b);
           outline-color: rgb(from red calc(r * 0.5) g b / calc(alpha / 2));
           text-decoration-color: oklch(from red calc(l + 0.1) min(c, 0.2) calc(h + 30));
           border-top-color: color(from color(display-p3 1 0 0) display-p3 calc(r * 0.5) 0.5 b);
           border-right-color: color(a98-rgb 1 0 0);
           border-bottom-color: color-mix(in srgb, color(a98-rgb 1 0 0), rgb(0, 0, 0));
           border-left-color: color-mix(in srgb, color(rec2020 1 0 0), rgb(0, 0, 0));
         }",
        "",
        &light_env,
    );
    assert_eq!(rel.style.text.color, ColorRgba::new(0, 255, 0, 255));
    assert_eq!(
        rel.style.paint.background_color,
        ColorRgba::new(0, 0, 255, 255)
    );
    assert_eq!(
        rel.computed_value("outline-color"),
        "color(srgb 0.5 0 0 / 0.5)"
    );
    assert!(
        rel.computed_value("text-decoration-color")
            .starts_with("oklch(0.727"),
        "unexpected oklch relative math: {}",
        rel.computed_value("text-decoration-color")
    );
    assert_eq!(
        rel.computed_value("border-top-color"),
        "color(display-p3 0.5 0.5 0)"
    );
    assert_eq!(
        rel.computed_value("border-right-color"),
        "color(a98-rgb 1 0 0)"
    );
    // 与 Chrome 158 广色域 `color-mix(in srgb, ...)` 实测值比对（不再走恒等矩阵 0.5）。
    assert_ne!(
        rel.computed_value("border-bottom-color"),
        "color(srgb 0.5 0 0)"
    );
    assert_ne!(
        rel.computed_value("border-left-color"),
        "color(srgb 0.5 0 0)"
    );
    // 非相对色上下文中的 `calc(h + 10px)` 与相对色量纲冲突 `calc(h + 120deg)` 在 `CURRENT` / 单声明校验下拒绝，
    // 在 `FULL_CASCADE` 样式表中按 CSS Syntax 3 单声明丢弃而不影响同规则其余声明。
    assert!(
        CompiledSheet::parse_css(".box { width: calc(h + 10px); }", CapabilityMatrix::CURRENT)
            .is_err()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css("width", "calc(h + 10px)")
            .is_err()
    );
    assert_eq!(
        CompiledSheet::parse_css(
            ".box { width: calc(h + 10px); }",
            CapabilityMatrix::FULL_CASCADE
        )
        .unwrap()
        .rule_count(),
        0
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .check_declaration_css("color", "hsl(from red calc(h + 120deg) s l)")
            .is_err()
    );
    assert_eq!(
        CompiledSheet::parse_css(
            ".box { color: hsl(from red calc(h + 120deg) s l); }",
            CapabilityMatrix::FULL_CASCADE
        )
        .unwrap()
        .rule_count(),
        0
    );
}

#[test]
fn mixed_length_percentage_math_and_font_line_height_calc() {
    let env = Environment::full_cascade();
    let sheet = CompiledSheet::parse_css(
        ".parent { font-size: 20px; }
         .child {
           font-size: calc(50% + 10px);
           line-height: calc(50% + 10px);
           width: min(100%, 600px);
           max-width: clamp(10px, 50%, 100px);
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut tree = ElementTree::new();
    let p_id = tree
        .add_node(None, NodeFacts::new("div").with_classes(["parent"]))
        .unwrap();
    let c_id = tree
        .add_node(Some(p_id), NodeFacts::new("div").with_classes(["child"]))
        .unwrap();
    let tree = Arc::new(tree);
    let p_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), p_id),
        &Inherited::root(&env),
        None,
        &env,
    );
    let c_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&sheet],
        &[],
        &Facts::in_tree(Arc::clone(&tree), c_id),
        &Inherited::from_parent(&p_tr.style),
        Some(&p_tr.style),
        &env,
    );
    assert_eq!(c_tr.style.text.font_size, FixedPx::from_px_i32(20));
    assert_eq!(c_tr.computed_value("line-height"), "20px");
    assert_eq!(c_tr.computed_value("width"), "min(100%, 600px)");
    assert_eq!(c_tr.computed_value("max-width"), "clamp(10px, 50%, 100px)");
    assert!(!c_tr.properties["width"].invalid_at_computed_value_time);
    assert!(!c_tr.properties["max-width"].invalid_at_computed_value_time);

    let SizeValue::Length(w_lp) = c_tr.style.layout.width else {
        panic!("expected length width");
    };
    assert_eq!(w_lp.resolve_px(400.0), 400.0);
    assert_eq!(w_lp.resolve_px(800.0), 600.0);

    let SizeValue::Length(mw_lp) = c_tr.style.layout.max_width else {
        panic!("expected length max-width");
    };
    assert_eq!(mw_lp.resolve_px(10.0), 10.0);
    assert_eq!(mw_lp.resolve_px(100.0), 50.0);
    assert_eq!(mw_lp.resolve_px(400.0), 100.0);
}

#[test]
fn standalone_root_dir_full_cascade_supports_and_selector_dos_bounds() {
    let env = Environment::full_cascade();

    // E1: `Facts::standalone` 支持 `:root` 与 `attr("dir")` 的 `:dir(rtl)`。
    let e1_sheet = CompiledSheet::parse_css(
        ":root { padding-top: 12px; }
         :dir(rtl) { padding-right: 16px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let mut node = NodeFacts::new("html").with_attr("dir", "rtl");
    node.states = PseudoStateFlags::ROOT;
    let e1_tr = resolve_full_with_sheets(
        &[],
        &[],
        &[&e1_sheet],
        &[],
        &Facts::standalone(node),
        &Inherited::root(&env),
        None,
        &env,
    );
    assert_eq!(e1_tr.computed_value("padding-top"), "12px");
    assert_eq!(e1_tr.computed_value("padding-right"), "16px");

    // E2: `FULL_CASCADE @supports` 接受空自定义属性、拒绝非法字面量、放行 `var()`。
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(--x: )")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(--x:)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(width: bogus)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(padding: -10px)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(width: var(--x))")
            .unwrap()
    );

    // E3: 20,000 层深树上的 `:has(...)` 与病态后代组合器在有限预算与记忆化下快速无栈溢出完成。
    let mut deep_tree = ElementTree::new();
    let root_id = deep_tree.add_node(None, NodeFacts::new("div")).unwrap();
    let mut cur = root_id;
    for _ in 0..20_000 {
        cur = deep_tree
            .add_node(Some(cur), NodeFacts::new("div"))
            .unwrap();
    }
    let deep_tree = Arc::new(deep_tree);
    let dos_sheet = CompiledSheet::parse_css(
        "div:has(span) { color: red; }
         span div div div div div div div div { padding-top: 4px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let start = Instant::now();
    let tr_root = resolve_full_with_sheets(
        &[],
        &[],
        &[&dos_sheet],
        &[],
        &Facts::in_tree(Arc::clone(&deep_tree), root_id),
        &Inherited::root(&env),
        None,
        &env,
    );
    let tr_leaf = resolve_full_with_sheets(
        &[],
        &[],
        &[&dos_sheet],
        &[],
        &Facts::in_tree(Arc::clone(&deep_tree), cur),
        &Inherited::root(&env),
        None,
        &env,
    );
    // 确定性 fail-closed 语义断言：树中无 `<span>`，预算内未误匹配；同时保底时间界限防止退化。
    assert_eq!(tr_root.computed_value("color"), "rgb(0, 0, 0)");
    assert_eq!(tr_leaf.computed_value("padding-top"), "0px");
    assert!(
        start.elapsed().as_secs() < 5,
        "pathological deep tree selector matching exceeded budget"
    );
}
