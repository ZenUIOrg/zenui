//! Phase 3B 回归与安全不变量测试：
//! - 类型化 145 变量主题调色板与 `:root` 覆写动态重算；
//! - `ZCT1` 静态级联 IR（[`StaticSheet`] / [`StaticInlineDecls`]）抗恶意构造与零全局池污染；
//! - 纯静态模式（`not(feature = "runtime-css")`）下 `parse_single_property` / `from_typed_*` /
//!   `StaticCustomResolver` 端到端求值；
//! - `runtime-css` 下的 `StaticCustomResolver` vs `CustomResolver` 差异等价与环检测测试。

use std::sync::Arc;

use super::static_ir::{
    NONE_U32, StaticCalc, StaticCond, StaticDecl, StaticDeclVal, StaticInlineDecls,
    StaticMediaNode, StaticMediaType, StaticPoolEntry, StaticPropId, StaticRule, StaticSelNode,
    StaticSheet, StaticVal,
};
use super::static_ir_hydrate::{hydrate_static_inline_decls, hydrate_static_sheet};
use super::static_value_parse::{
    is_safe_static_value_syntax, parse_static_css_value, parse_static_font_family_items,
};
use super::{
    CapabilityFlags, CapabilityMatrix, CompactUnit, CustomPropId, Environment, Facts, Inherited,
    InlineDecl, NodeFacts, PseudoStateFlags, Resolve, StandardProperty, StyleLayers,
};
use crate::theme::{StylePreset, Theme};
use crate::token::{ColorToken, RadiusValue, SpacingUnit};
use crate::{Color, Length, Opacity};

fn sentinel_prop(tag: &str) -> String {
    format!("--p3b-sentinel-{tag}")
}

#[test]
fn static_sheet_rejects_forged_required_caps_with_zero_pool_pollution() {
    let custom_name = sentinel_prop("forged-caps-zero-pollute");
    let custom_static: &'static str = Box::leak(custom_name.clone().into_boxed_str());
    let u32s: &[u32] = &[
        0, // simple class "box"
        2, // complex idx
    ];
    let sel_nodes: &[StaticSelNode] = &[
        StaticSelNode::Class(0),
        StaticSelNode::Compound {
            element: None,
            simples_start: 0,
            simples_len: 1,
            pseudo_element: None,
        },
        StaticSelNode::Complex {
            head: 1,
            tail_start: 0,
            tail_len: 0,
        },
        StaticSelNode::List(1, 1),
    ];
    let val_nodes: &[StaticVal] = &[StaticVal::Ident(2)];
    let pool_entries: &[StaticPoolEntry] = &[StaticPoolEntry::Css {
        val: 0,
        raw: NONE_U32,
    }];
    // `display: grid` 需要 `CapabilityFlags::CSS_GRID`，故意伪造 `required_caps: 0`
    let grid_strings: &'static [&'static str] =
        Box::leak(vec!["box", custom_static, "grid"].into_boxed_slice());
    let decls: &[StaticDecl] = &[
        StaticDecl {
            prop: StaticPropId::Custom(0),
            val: StaticDeclVal::Empty,
            important: false,
        },
        StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Display),
            val: StaticDeclVal::Ident(0),
            important: false,
        },
    ];
    let rules: &[StaticRule] = &[StaticRule {
        sel_list: 3,
        cond_start: 0,
        cond_len: 0,
        decl_start: 0,
        decl_len: 2,
        label: NONE_U32,
        match_subject_directly: false,
    }];
    let forged = StaticSheet {
        required_caps: 0,
        strings: grid_strings,
        f64s: &[],
        u32s,
        calc_nodes: &[],
        val_nodes,
        pool_entries,
        custom_props: &[1],
        decls,
        sel_nodes,
        media_nodes: &[],
        container_nodes: &[],
        syntax_nodes: &[],
        conditions: &[],
        rules,
        properties: &[],
        keyframes: &[],
        kf_stops: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(
        hydrate_static_sheet(&forged, super::capability::SelectorCheckMode::Strict).is_err(),
        "forged required_caps=0 for display:grid must be rejected"
    );
    assert!(
        CustomPropId::lookup_existing(&custom_name).is_none(),
        "rejected forged StaticSheet must not pollute global PROP_INTERNER"
    );

    // 正例对照：补上正确 `CSS_GRID` 位后成功水合并驻留哨兵属性
    let valid = StaticSheet {
        required_caps: CapabilityFlags::CSS_GRID.bits(),
        ..forged
    };
    let compiled = hydrate_static_sheet(&valid, super::capability::SelectorCheckMode::Strict)
        .expect("valid StaticSheet with matching CSS_GRID caps must hydrate");
    assert_eq!(compiled.required_caps(), CapabilityFlags::CSS_GRID);
    assert!(
        CustomPropId::lookup_existing(&custom_name).is_some(),
        "positive control: valid hydration must intern sentinel custom property"
    );
}

#[test]
fn static_sheet_rejects_unknown_cap_bits_and_cyclic_and_dag_bomb_nodes() {
    // 1. 未知能力保留位
    let unknown_bits = StaticSheet {
        required_caps: 1 << 30,
        ..StaticSheet::EMPTY
    };
    assert!(
        hydrate_static_sheet(&unknown_bits, super::capability::SelectorCheckMode::Strict).is_err()
    );

    // 2. 自环 val_nodes
    let cyclic_val = StaticSheet {
        val_nodes: &[StaticVal::Paren(0)],
        pool_entries: &[StaticPoolEntry::Css {
            val: 0,
            raw: NONE_U32,
        }],
        ..StaticSheet::EMPTY
    };
    assert!(
        hydrate_static_sheet(&cyclic_val, super::capability::SelectorCheckMode::Strict).is_err()
    );

    // 3. 自环 calc_nodes
    let cyclic_calc = StaticSheet {
        calc_nodes: &[StaticCalc::Neg(0)],
        val_nodes: &[StaticVal::Calc(0)],
        pool_entries: &[StaticPoolEntry::Css {
            val: 0,
            raw: NONE_U32,
        }],
        ..StaticSheet::EMPTY
    };
    assert!(
        hydrate_static_sheet(&cyclic_calc, super::capability::SelectorCheckMode::Strict).is_err()
    );

    // 4. 指数级 DAG 树节点炸弹（2^20 = 1,048,576 叶子 > MAX_HYDRATED_TREE_NODES = 65_536）
    let mut dag_vals: Vec<StaticVal> = Vec::with_capacity(21);
    let mut dag_u32s: Vec<u32> = Vec::with_capacity(40);
    dag_vals.push(StaticVal::Num(0));
    for level in 0u32..20 {
        let start = dag_u32s.len() as u32;
        dag_u32s.push(level);
        dag_u32s.push(level);
        dag_vals.push(StaticVal::SpaceList(start, 2));
    }
    let dag_bomb = StaticSheet {
        f64s: &[1.0],
        u32s: Box::leak(dag_u32s.into_boxed_slice()),
        val_nodes: Box::leak(dag_vals.into_boxed_slice()),
        pool_entries: &[StaticPoolEntry::Css {
            val: 20,
            raw: NONE_U32,
        }],
        ..StaticSheet::EMPTY
    };
    assert!(
        hydrate_static_sheet(&dag_bomb, super::capability::SelectorCheckMode::Strict).is_err(),
        "DAG exponential blowup must trip MAX_HYDRATED_TREE_NODES budget"
    );

    // 5. 深度炸弹（70 层嵌套 Paren > MAX_HYDRATED_DEPTH = 64）
    let mut deep_vals: Vec<StaticVal> = Vec::with_capacity(71);
    deep_vals.push(StaticVal::Num(0));
    for i in 0u32..70 {
        deep_vals.push(StaticVal::Paren(i));
    }
    let depth_bomb = StaticSheet {
        f64s: &[1.0],
        val_nodes: Box::leak(deep_vals.into_boxed_slice()),
        pool_entries: &[StaticPoolEntry::Css {
            val: 70,
            raw: NONE_U32,
        }],
        ..StaticSheet::EMPTY
    };
    assert!(
        hydrate_static_sheet(&depth_bomb, super::capability::SelectorCheckMode::Strict).is_err(),
        "nesting depth > 64 must be rejected"
    );
}

#[test]
fn static_ir_enforces_adr0086_current_target_and_value_gates() {
    // 1. 不支持的 Tier-C 标准属性 `perspective`
    const BAD_STD_DECLS: &[StaticDecl] = &[StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Perspective),
        val: StaticDeclVal::Dim(100.0_f32.to_bits(), CompactUnit::Px),
        important: false,
    }];
    let bad_std_prop = StaticInlineDecls {
        required_caps: 0,
        strings: &[],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[],
        decls: BAD_STD_DECLS,
    };
    assert!(hydrate_static_inline_decls(&bad_std_prop).is_err());

    // 2. 内联声明上的 `content`（仅限 ::before / ::after 规则）
    let inline_content = StaticInlineDecls {
        required_caps: 0,
        strings: &["hello"],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[StaticVal::Str(0)],
        pool_entries: &[StaticPoolEntry::Css {
            val: 0,
            raw: NONE_U32,
        }],
        custom_props: &[],
        decls: &[StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Content),
            val: StaticDeclVal::Complex(0),
            important: false,
        }],
    };
    assert!(
        hydrate_static_inline_decls(&inline_content).is_err(),
        "StaticInlineDecls must reject `content` via RuleTargetContext::INLINE"
    );

    // 3. 标准属性上的 RawTokens / 非有限浮点
    let raw_on_std = StaticInlineDecls {
        required_caps: 0,
        strings: &["10px"],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[StaticVal::RawTokens(0)],
        pool_entries: &[StaticPoolEntry::Css {
            val: 0,
            raw: NONE_U32,
        }],
        custom_props: &[],
        decls: &[StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Width),
            val: StaticDeclVal::Complex(0),
            important: false,
        }],
    };
    assert!(hydrate_static_inline_decls(&raw_on_std).is_err());

    const NAN_NUM_DECLS: &[StaticDecl] = &[StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Opacity),
        val: StaticDeclVal::Num(f32::NAN.to_bits()),
        important: false,
    }];
    let nan_num = StaticInlineDecls {
        required_caps: 0,
        strings: &[],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[],
        decls: NAN_NUM_DECLS,
    };
    assert!(hydrate_static_inline_decls(&nan_num).is_err());

    // 4. 条件规则内声明 `container-type`（违反 ADR-0075 不变量 8）
    let conditional_cq = StaticSheet {
        required_caps: 0,
        strings: &["box", "inline-size"],
        f64s: &[],
        u32s: &[0, 2, 0],
        calc_nodes: &[],
        val_nodes: &[StaticVal::Ident(1)],
        pool_entries: &[StaticPoolEntry::Css {
            val: 0,
            raw: NONE_U32,
        }],
        custom_props: &[],
        decls: &[StaticDecl {
            prop: StaticPropId::Std(StandardProperty::ContainerType),
            val: StaticDeclVal::Ident(0),
            important: false,
        }],
        sel_nodes: &[
            StaticSelNode::Class(0),
            StaticSelNode::Compound {
                element: None,
                simples_start: 0,
                simples_len: 1,
                pseudo_element: None,
            },
            StaticSelNode::Complex {
                head: 1,
                tail_start: 0,
                tail_len: 0,
            },
            StaticSelNode::List(1, 1),
        ],
        media_nodes: &[
            StaticMediaNode::Query {
                negated: false,
                media_type: Some(StaticMediaType::Screen),
                condition: NONE_U32,
            },
            StaticMediaNode::List(2, 1),
        ],
        container_nodes: &[],
        syntax_nodes: &[],
        conditions: &[StaticCond::Media(1)],
        rules: &[StaticRule {
            sel_list: 3,
            cond_start: 0,
            cond_len: 1,
            decl_start: 0,
            decl_len: 1,
            label: NONE_U32,
            match_subject_directly: false,
        }],
        properties: &[],
        keyframes: &[],
        kf_stops: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(
        hydrate_static_sheet(
            &conditional_cq,
            super::capability::SelectorCheckMode::Strict
        )
        .is_err(),
        "conditional container-type inside @media must be rejected"
    );

    // 5. 嵌套在 SpaceList 内的 RawTokens 不得偷渡进标准属性
    const NESTED_RAW_STD: StaticInlineDecls = StaticInlineDecls {
        required_caps: 0,
        strings: &["1px", "solid"],
        f64s: &[],
        u32s: &[0, 1],
        calc_nodes: &[],
        val_nodes: &[
            StaticVal::RawTokens(0),
            StaticVal::Ident(1),
            StaticVal::SpaceList(0, 2),
        ],
        pool_entries: &[StaticPoolEntry::Css {
            val: 2,
            raw: NONE_U32,
        }],
        custom_props: &[],
        decls: &[StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Border),
            val: StaticDeclVal::Complex(0),
            important: false,
        }],
    };
    assert!(
        hydrate_static_inline_decls(&NESTED_RAW_STD).is_err(),
        "nested RawTokens inside SpaceList must be rejected on standard property"
    );

    // 6. StaticDeclVal::Ident 标签指向 Var 池项（企图绕过 Value::has_var_or_attr）必须拒绝
    const MISMATCHED_TAG: StaticInlineDecls = StaticInlineDecls {
        required_caps: 0,
        strings: &["--x"],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[StaticVal::Var(0, NONE_U32, NONE_U32)],
        pool_entries: &[StaticPoolEntry::Css {
            val: 0,
            raw: NONE_U32,
        }],
        custom_props: &[],
        decls: &[StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Display),
            val: StaticDeclVal::Ident(0),
            important: false,
        }],
    };
    assert!(
        hydrate_static_inline_decls(&MISMATCHED_TAG).is_err(),
        "forged StaticDeclVal::Ident referencing CssValue::Var must be rejected"
    );

    // 7. CURRENT 排除的值（如 `display: contents` / `border-top-style: ridge`）在 StaticInlineDecls 与
    // `InlineDecl::parse_single_property(..., CURRENT)` 上均走单源 CURRENT 门禁严格拒绝
    const FORGED_CONTENTS: StaticInlineDecls = StaticInlineDecls {
        required_caps: 0,
        strings: &["contents"],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[StaticVal::Ident(0)],
        pool_entries: &[StaticPoolEntry::Css {
            val: 0,
            raw: NONE_U32,
        }],
        custom_props: &[],
        decls: &[StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Display),
            val: StaticDeclVal::Ident(0),
            important: false,
        }],
    };
    assert!(
        hydrate_static_inline_decls(&FORGED_CONTENTS).is_err(),
        "CURRENT-rejected `display: contents` must be rejected by StaticInlineDecls"
    );
    assert!(
        InlineDecl::parse_single_property("display", "contents", CapabilityMatrix::CURRENT)
            .is_err(),
        "CURRENT-rejected `display: contents` must be rejected by parse_single_property"
    );
    assert!(
        InlineDecl::parse_single_property("position", "sticky", CapabilityMatrix::CURRENT).is_err(),
        "CURRENT-rejected `position: sticky` must be rejected by parse_single_property"
    );
    assert!(
        InlineDecl::parse_single_property("position", "sticky", CapabilityMatrix::FULL_CASCADE)
            .is_ok(),
        "positive control: `position: sticky` is accepted under FULL_CASCADE"
    );

    // 8. 伪造 `match_subject_directly: true` 到非 `:scope` 规则必须拒绝
    let forged_msd = StaticSheet {
        required_caps: 0,
        strings: &["box", "flex"],
        f64s: &[],
        u32s: &[0, 2],
        calc_nodes: &[],
        val_nodes: &[StaticVal::Ident(1)],
        pool_entries: &[StaticPoolEntry::Css {
            val: 0,
            raw: NONE_U32,
        }],
        custom_props: &[],
        decls: &[StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Display),
            val: StaticDeclVal::Ident(0),
            important: false,
        }],
        sel_nodes: &[
            StaticSelNode::Class(0),
            StaticSelNode::Compound {
                element: None,
                simples_start: 0,
                simples_len: 1,
                pseudo_element: None,
            },
            StaticSelNode::Complex {
                head: 1,
                tail_start: 0,
                tail_len: 0,
            },
            StaticSelNode::List(1, 1),
        ],
        media_nodes: &[],
        container_nodes: &[],
        syntax_nodes: &[],
        conditions: &[],
        rules: &[StaticRule {
            sel_list: 3,
            cond_start: 0,
            cond_len: 0,
            decl_start: 0,
            decl_len: 1,
            label: NONE_U32,
            match_subject_directly: true,
        }],
        properties: &[],
        keyframes: &[],
        kf_stops: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(
        hydrate_static_sheet(&forged_msd, super::capability::SelectorCheckMode::Strict).is_err(),
        "forged match_subject_directly on `.box` must be rejected"
    );
}

#[test]
fn static_single_property_and_typed_inline_and_theme_resolve() {
    // 1. `InlineDecl::parse_single_property` 合法用例与防偷渡拒绝
    let ratio = InlineDecl::parse_single_property("--ratio", "0.75", CapabilityMatrix::CURRENT)
        .expect("custom number var");
    assert_eq!(ratio.len(), 1);
    let align =
        InlineDecl::parse_single_property("text-align", "center", CapabilityMatrix::CURRENT)
            .expect("text-align");
    assert_eq!(align.len(), 1);
    assert!(
        InlineDecl::parse_single_property("--gap", "12px; color: red", CapabilityMatrix::CURRENT)
            .is_err(),
        "semicolon smuggling must fail closed"
    );
    let imp =
        InlineDecl::parse_single_property("width", "10px !important", CapabilityMatrix::CURRENT)
            .expect("trailing `!important` matches runtime-css single-property parsing");
    assert_eq!(imp.len(), 1);
    assert!(imp[0].decl().important);
    assert!(
        InlineDecl::parse_single_property("width", "10px !bogus", CapabilityMatrix::CURRENT)
            .is_err(),
        "malformed `!important` must fail closed"
    );
    assert!(
        InlineDecl::parse_single_property("width", "rgb(1, 2", CapabilityMatrix::CURRENT).is_err(),
        "unbalanced parens must fail closed"
    );
    assert!(
        InlineDecl::parse_single_property("content", "\"x\"", CapabilityMatrix::CURRENT).is_err(),
        "inline content must be rejected under CURRENT"
    );

    // 2. 强类型内联构造（含 Token / TokenAlpha / 非精确 f32 Opacity）
    let mut inline = Vec::new();
    inline.extend(
        InlineDecl::from_typed_length("width", Length::px(120.0), CapabilityMatrix::CURRENT)
            .expect("typed width"),
    );
    inline.extend(
        InlineDecl::from_typed_color(
            "background-color",
            Color::Token(ColorToken::Primary),
            CapabilityMatrix::CURRENT,
        )
        .expect("typed token color"),
    );
    inline.extend(
        InlineDecl::from_typed_color(
            "border-top-color",
            Color::TokenAlpha(ColorToken::Border, 50),
            CapabilityMatrix::CURRENT,
        )
        .expect("typed token alpha"),
    );
    inline.extend(
        InlineDecl::from_typed_opacity("opacity", Opacity::percent(10), CapabilityMatrix::CURRENT)
            .expect("typed opacity 10%"),
    );

    // 3. 在 5 套 StylePreset 上通过 `Resolve::resolve_layers` 验证主题变量端到端求值
    for preset in [
        StylePreset::Nova,
        StylePreset::Vega,
        StylePreset::Maia,
        StylePreset::Lyra,
        StylePreset::Mira,
    ] {
        let theme = Theme::light()
            .with_style_preset(preset)
            .with_spacing_unit(SpacingUnit::px_q64(4 * 64))
            .with_radius(RadiusValue::Points(8));
        let env = Environment {
            theme_vars: Arc::new(theme.to_cascade_theme_vars()),
            ..Default::default()
        };
        let layers = StyleLayers {
            base: &[],
            components: &[],
            utilities: &[],
            inline: &inline,
        };
        let facts = Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
        let style = Resolve::resolve_layers(&layers, &facts, &Inherited::root(&env), None, &env)
            .expect("resolve with typed inline + theme preset");
        assert_eq!(
            style.paint.background_color.0,
            theme.color(ColorToken::Primary).expect("primary color")
        );
        assert!((style.paint.opacity.to_f64() - 0.1).abs() < 1e-3);
    }

    // 4. `static_value_parse` 辅助单元测试
    assert!(is_safe_static_value_syntax("rgb(10, 20, 30)"));
    assert!(!is_safe_static_value_syntax("10px; color: red"));
    assert!(parse_static_css_value("12px").is_some());
    assert!(parse_static_css_value("var(--color-primary, #112233)").is_some());
    assert!(parse_static_css_value("calc(1px + 2px)").is_some());
    assert!(parse_static_css_value("calc(1px + )").is_none());
    let fams = parse_static_font_family_items("\"Segoe UI\", Inter, sans-serif");
    assert_eq!(fams.len(), 3);
    assert_eq!(fams[0], ("Segoe UI".to_owned(), true));
}

#[cfg(feature = "runtime-css")]
mod parity_with_runtime_css {
    use std::collections::BTreeMap;

    use super::*;
    use crate::cascade::resolve_var_static::StaticCustomResolver;
    use crate::cascade::shorthand_expand::expand_shorthand_after_var_ast;
    use crate::cascade::static_ir_emit::{
        build_static_inline, build_static_sheet, emit_static_inline_rust, emit_static_sheet_rust,
    };
    use crate::cascade::{
        CascadeDirection, CompiledSheet, ComputedStyle, CustomPropValue, ResolveError,
    };

    #[test]
    fn static_ir_sheet_and_inline_roundtrip_and_rust_codegen() {
        let css = r#"
            @property --tw-translate-x {
                syntax: "*";
                inherits: false;
                initial-value: 0px;
            }
            @keyframes spin {
                0% { transform: rotate(0deg); }
                100% { transform: rotate(360deg); }
            }
            .btn {
                display: flex;
                padding: calc(var(--spacing) * 2) calc(var(--spacing) * 4);
                border-radius: var(--radius-control);
                background-color: color-mix(in oklab, var(--color-primary) 90%, transparent);
                outline: var(--ring-width-focus) solid var(--color-ring);
                box-shadow: 0 1px 2px var(--color-border);
                animation: spin 1s linear infinite;
            }
            .btn:hover {
                opacity: 0.9;
            }
            @media (prefers-color-scheme: dark) {
                .btn { color: var(--color-foreground); }
            }
        "#;
        let orig = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)
            .expect("parse CURRENT css")
            .with_theme_defaults(&[("--custom-fallback", "12px")])
            .expect("theme defaults");
        let owned = build_static_sheet(&orig).expect("build StaticSheet");
        let emitted_code = emit_static_sheet_rust(&orig).expect("emit sheet rust");
        assert!(emitted_code.contains("StaticSheet"));
        assert!(emitted_code.contains("required_caps"));
        assert_eq!(emitted_code, owned.to_rust_expr());

        let hydrated = owned.hydrate(true).expect("hydrate OwnedStaticSheet");
        assert_eq!(hydrated.required_caps(), orig.required_caps());
        assert_eq!(hydrated.rule_count(), orig.rule_count());
        assert_eq!(hydrated.property_count(), orig.property_count());
        assert_eq!(hydrated.keyframes().len(), orig.keyframes().len());

        // 对比原始 CompiledSheet 与静态水合 CompiledSheet 在全 5 套 StylePreset 下的逐位 ComputedStyle 等价
        for preset in [
            StylePreset::Nova,
            StylePreset::Vega,
            StylePreset::Maia,
            StylePreset::Lyra,
            StylePreset::Mira,
        ] {
            for base_theme in [Theme::light(), Theme::dark()] {
                let theme = base_theme.with_style_preset(preset);
                let env = Environment {
                    theme_vars: Arc::new(theme.to_cascade_theme_vars()),
                    ..Default::default()
                };
                let facts = Facts::standalone(
                    NodeFacts::new("view")
                        .with_class("btn")
                        .with_states(PseudoStateFlags::ROOT),
                );
                let inherited = Inherited::root(&env);
                let s_orig = Resolve::resolve_layers(
                    &StyleLayers {
                        base: &[],
                        components: &[&orig],
                        utilities: &[],
                        inline: &[],
                    },
                    &facts,
                    &inherited,
                    None,
                    &env,
                )
                .expect("resolve orig");
                let s_hyd = Resolve::resolve_layers(
                    &StyleLayers {
                        base: &[],
                        components: &[&hydrated],
                        utilities: &[],
                        inline: &[],
                    },
                    &facts,
                    &inherited,
                    None,
                    &env,
                )
                .expect("resolve hydrated");
                assert_eq!(
                    s_orig, s_hyd,
                    "StaticSheet roundtrip diverged for {preset:?}"
                );
            }
        }

        // InlineDecl 往返 + Rust 代码生成（包含 `font: menu` 系统字体关键字不被误判为废弃系统色）
        let inline_orig = InlineDecl::parse_css(
            "padding: 8px; color: var(--color-primary); font: menu",
            CapabilityMatrix::CURRENT,
        )
        .expect("inline parse");
        let owned_inline = build_static_inline(&inline_orig).expect("build StaticInlineDecls");
        let emitted_inline = emit_static_inline_rust(&inline_orig).expect("emit inline rust");
        assert!(emitted_inline.contains("StaticInlineDecls"));
        assert_eq!(emitted_inline, owned_inline.to_rust_expr());
        let hydrated_inline = owned_inline.hydrate().expect("hydrate inline");
        assert_eq!(hydrated_inline, inline_orig);

        // 伪造的 `color: Menu` 废弃系统色必须在颜色属性上被 StaticInlineDecls 拒绝
        const FORGED_DEP_SYS: StaticInlineDecls = StaticInlineDecls {
            required_caps: 0,
            strings: &["Menu"],
            f64s: &[],
            u32s: &[],
            calc_nodes: &[],
            val_nodes: &[StaticVal::ColorSystem(
                super::super::value::CascadeSystemColor::Canvas,
                0,
            )],
            pool_entries: &[StaticPoolEntry::Css {
                val: 0,
                raw: NONE_U32,
            }],
            custom_props: &[],
            decls: &[StaticDecl {
                prop: StaticPropId::Std(StandardProperty::Color),
                val: StaticDeclVal::Complex(0),
                important: false,
            }],
        };
        assert!(
            hydrate_static_inline_decls(&FORGED_DEP_SYS).is_err(),
            "forged deprecated system color `Menu` on `color` must be rejected"
        );
    }

    #[test]
    fn static_custom_resolver_parity_for_root_override_cycles_and_strict_tokens() {
        let theme = Theme::light().with_style_preset(StylePreset::Maia);
        let env = Environment {
            theme_vars: Arc::new(theme.to_cascade_theme_vars()),
            ..Default::default()
        };
        let facts_root =
            Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
        let inherited_root = Inherited::root(&env);

        // 1. `:root` 覆写 `--radius: 0px` 触发派生变量 `--radius-lg` / `--radius-sm` 动态重算
        let radius_id = CustomPropId::try_intern("--radius").expect("intern --radius");
        let radius_lg_id = CustomPropId::try_intern("--radius-lg").expect("intern --radius-lg");
        let radius_sm_id = CustomPropId::try_intern("--radius-sm").expect("intern --radius-sm");
        let override_decl =
            InlineDecl::parse_single_property("--radius", "0px", CapabilityMatrix::CURRENT)
                .expect("parse --radius")[0]
                .decl();
        let mut raw_custom = BTreeMap::new();
        raw_custom.insert(
            radius_id,
            vec![super::super::resolve::RawCandidate {
                key: super::super::CascadeKey::new(
                    super::super::Origin::Utilities,
                    super::super::Importance::Normal,
                    0,
                    super::super::CascadeSpecificity::ZERO,
                    0,
                    0,
                    0,
                ),
                logical_layer: 1,
                decl: override_decl,
                label: None,
                from_default_sheet: false,
            }],
        );
        let empty_props = BTreeMap::new();
        let empty_asts = BTreeMap::new();
        let empty_defaults = BTreeMap::new();
        let empty_defaults_ast = BTreeMap::new();
        let empty_ephemeral = BTreeMap::new();

        let mut static_res = StaticCustomResolver::new(
            &empty_props,
            &empty_asts,
            &raw_custom,
            &empty_defaults,
            &empty_defaults_ast,
            &empty_ephemeral,
            &facts_root,
            &inherited_root,
            None,
            &env,
        );
        static_res.resolve_all().expect("static resolve_all");
        let mut style = ComputedStyle::default();
        let mut traces = BTreeMap::new();
        static_res.commit_into_style(&mut style, &mut traces, false);
        assert_eq!(static_res.revision(), 0);
        assert_eq!(
            style
                .custom
                .as_deref()
                .and_then(|c| c.values.get(&radius_lg_id)),
            Some(&CustomPropValue::Valid("0px".to_owned()))
        );
        assert!(
            style
                .static_custom_ast()
                .and_then(|m| m.get(&radius_sm_id))
                .is_some(),
            "recomputed derived --radius-sm must propagate AST to children"
        );

        // 继承到子节点：验证 `Inherited::from_parent` 正确传递 `static_custom_ast`
        let child_inherited = Inherited::from_parent(&style);
        assert!(
            child_inherited
                .static_custom_ast()
                .and_then(|m| m.get(&radius_sm_id))
                .is_some()
        );
        let facts_child = Facts::standalone(NodeFacts::new("view"));
        let empty_raw = BTreeMap::new();
        let mut child_res = StaticCustomResolver::new(
            &empty_props,
            &empty_asts,
            &empty_raw,
            &empty_defaults,
            &empty_defaults_ast,
            &empty_ephemeral,
            &facts_child,
            &child_inherited,
            Some(&style),
            &env,
        );
        child_res.resolve_all().expect("child resolve");
        let border_val =
            zenui_css_value_parse::value::parse_value("1px solid var(--color-border)").unwrap();
        let (sub_border, sub_border_raw) = child_res
            .substitute_standard_value(
                &border_val,
                super::super::facts::StrictMissing::from_env(&env),
            )
            .expect("substitute border")
            .expect("valid border ast");
        let expanded = expand_shorthand_after_var_ast(
            StandardProperty::Border,
            sub_border,
            sub_border_raw.as_deref(),
            CascadeDirection::Ltr,
            CapabilityMatrix::CURRENT,
        )
        .expect("expand border shorthand");
        assert!(!expanded.is_empty());

        // 2. 互环带回退：`--a: var(--b, 10px); --b: var(--a); --c: var(--a, 20px)`
        // 规范要求：环成员 `--a` 与 `--b` 均为 GuaranteedInvalid（绝不取 10px），非环成员 `--c` 取 20px！
        let id_a = CustomPropId::try_intern("--p3b-cyc-a").unwrap();
        let id_b = CustomPropId::try_intern("--p3b-cyc-b").unwrap();
        let id_c = CustomPropId::try_intern("--p3b-cyc-c").unwrap();
        let make_cand = |prop: &str, raw: &str| super::super::resolve::RawCandidate {
            key: super::super::CascadeKey::new(
                super::super::Origin::Utilities,
                super::super::Importance::Normal,
                0,
                super::super::CascadeSpecificity::ZERO,
                0,
                0,
                0,
            ),
            logical_layer: 1,
            decl: InlineDecl::parse_single_property(prop, raw, CapabilityMatrix::CURRENT).unwrap()
                [0]
            .decl(),
            label: None,
            from_default_sheet: false,
        };
        let mut cyc_map = BTreeMap::new();
        cyc_map.insert(
            id_a,
            vec![make_cand("--p3b-cyc-a", "var(--p3b-cyc-b, 10px)")],
        );
        cyc_map.insert(id_b, vec![make_cand("--p3b-cyc-b", "var(--p3b-cyc-a)")]);
        cyc_map.insert(
            id_c,
            vec![make_cand("--p3b-cyc-c", "var(--p3b-cyc-a, 20px)")],
        );
        let mut cyc_res = StaticCustomResolver::new(
            &empty_props,
            &empty_asts,
            &cyc_map,
            &empty_defaults,
            &empty_defaults_ast,
            &empty_ephemeral,
            &facts_root,
            &inherited_root,
            None,
            &env,
        );
        cyc_res.resolve_all().expect("cycle resolve");
        let mut cyc_style = ComputedStyle::default();
        cyc_res.commit_into_style(&mut cyc_style, &mut traces, false);
        let custom_vals = &cyc_style.custom.as_deref().unwrap().values;
        assert_eq!(
            custom_vals.get(&id_a),
            Some(&CustomPropValue::GuaranteedInvalid)
        );
        assert_eq!(
            custom_vals.get(&id_b),
            Some(&CustomPropValue::GuaranteedInvalid)
        );
        assert_eq!(
            custom_vals.get(&id_c),
            Some(&CustomPropValue::Valid(" 20px".to_owned()))
        );
        assert!(cyc_res.is_var_missing_or_invalid("--p3b-cyc-a"));
        assert!(!cyc_res.is_var_missing_or_invalid("--p3b-cyc-c"));

        // 3. `strict_theme_tokens` 报错与直连查找
        let strict_env = Environment {
            theme_vars: Arc::new(theme.to_cascade_theme_vars()),
            strict_theme_tokens: true,
            ..Default::default()
        };
        let strict_inherited = Inherited::root(&strict_env);
        let mut strict_res = StaticCustomResolver::new(
            &empty_props,
            &empty_asts,
            &empty_raw,
            &empty_defaults,
            &empty_defaults_ast,
            &empty_ephemeral,
            &facts_root,
            &strict_inherited,
            None,
            &strict_env,
        );
        strict_res.resolve_all().expect("strict resolve");
        let primary_id = CustomPropId::try_intern("--color-primary").unwrap();
        assert!(strict_res.lookup_direct_theme_var(primary_id).is_some());
        let missing_var =
            zenui_css_value_parse::value::parse_value("var(--color-nonexistent)").unwrap();
        let err = strict_res
            .substitute_standard_value(
                &missing_var,
                super::super::facts::StrictMissing::from_env(&strict_env),
            )
            .expect_err("strict_theme_tokens must error on missing var");
        assert!(matches!(
            err,
            ResolveError::MissingThemeToken { ref name } if name == "--color-nonexistent"
        ));
        let (dir, won, _) = strict_res
            .resolve_direction_static(&[], &facts_root, &inherited_root, false, &strict_env, false)
            .expect("resolve_direction_static");
        assert_eq!(dir, CascadeDirection::Ltr);
        assert!(!won);
    }
}
