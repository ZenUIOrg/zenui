//! Phase 3B 回归与安全不变量测试：
//! - 类型化 145 变量主题调色板与 `:root` 覆写动态重算；
//! - `ZCT1` 静态级联 IR（[`StaticSheet`] / [`StaticInlineDecls`]）抗恶意构造、DAG 字节放大 DoS、
//!   原文↔AST 伪造拦截与零全局池污染；
//! - 单一真值源 `CustomResolver` + `zenui-css-value-parse` 在默认特性与 `--all-features` 下的端到端语义。

use std::collections::BTreeMap;
use std::sync::Arc;

use super::capability::SelectorCheckMode;
use super::resolve_custom::CustomResolver;
use super::resolve_var::substitute_resolved_vars_checked;
use super::shorthand::expand_shorthand_after_var;
use super::static_ir::{
    NONE_U32, StaticCalc, StaticCond, StaticContainerNode, StaticDecl, StaticDeclVal,
    StaticInlineDecls, StaticKeyframe, StaticKfStop, StaticMediaNode, StaticMediaType,
    StaticPoolEntry, StaticPropId, StaticPropRule, StaticRangeOp, StaticRule, StaticSelNode,
    StaticSheet, StaticSimplePseudo, StaticSyntaxNode, StaticThemeDefault, StaticUnit, StaticVal,
};
use super::static_ir_hydrate::{hydrate_static_inline_decls, hydrate_static_sheet};
use super::{
    CapabilityFlags, CapabilityMatrix, CascadeDirection, CompactUnit, ComputedStyle,
    ContainerTypeFact, CustomPropId, CustomPropValue, ElementTree, Environment, Facts,
    FixedPercent, FixedPx, Inherited, InlineDecl, LengthPercentage, NodeFacts, PropertySyntax,
    PseudoStateFlags, Resolve, ResolveError, SizeValue, StandardProperty, StyleLayers,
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
    let mut list_vals: Vec<StaticVal> = Vec::with_capacity(21);
    let mut list_u32s: Vec<u32> = Vec::with_capacity(40);
    list_vals.push(StaticVal::Num(0));
    for level in 0u32..20 {
        let start = list_u32s.len() as u32;
        list_u32s.push(level);
        list_u32s.push(level);
        list_vals.push(StaticVal::Func(0, start, 2));
    }
    let dag_bomb = StaticSheet {
        strings: &["fn"],
        f64s: &[1.0],
        u32s: Box::leak(list_u32s.into_boxed_slice()),
        val_nodes: Box::leak(list_vals.into_boxed_slice()),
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

    // 7. CURRENT 排除的值（如 `display: contents` / `position: sticky`）在 StaticInlineDecls 与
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
            .expect("trailing `!important` matches single-property parsing");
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

    // 4. 单源 `CustomResolver`：`:root` 覆写 `--radius: 0px` 重算 `--radius-lg`/`--radius-sm`、
    // 互环带回退、以及 `strict_theme_tokens` 与 O(1) 主题直查（默认特性与 `--all-features` 双轨均执行）
    let theme = Theme::light().with_style_preset(StylePreset::Maia);
    let env = Environment {
        theme_vars: Arc::new(theme.to_cascade_theme_vars()),
        ..Default::default()
    };
    let facts_root = Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
    let inherited_root = Inherited::root(&env);

    let radius_id = CustomPropId::try_intern("--radius").expect("intern --radius");
    let radius_lg_id = CustomPropId::try_intern("--radius-lg").expect("intern --radius-lg");
    let override_decl =
        InlineDecl::parse_single_property("--radius", "0px", CapabilityMatrix::CURRENT)
            .expect("parse --radius")[0]
            .decl();
    let mut raw_custom = BTreeMap::new();
    raw_custom.insert(
        radius_id,
        vec![super::resolve::RawCandidate {
            key: super::CascadeKey::new(
                super::Origin::Utilities,
                super::Importance::Normal,
                0,
                super::CascadeSpecificity::ZERO,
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
    let empty_defaults = BTreeMap::new();
    let empty_ephemeral = BTreeMap::new();
    let mut resolver = CustomResolver::new(
        &empty_props,
        &raw_custom,
        &empty_defaults,
        &empty_ephemeral,
        &facts_root,
        &inherited_root,
        None,
        &env,
    );
    resolver.resolve_all().expect("resolve_all");
    let mut style = ComputedStyle::default();
    let mut traces = BTreeMap::new();
    resolver.commit_into_style(&mut style, &mut traces, false);
    assert_eq!(
        style
            .custom
            .as_deref()
            .and_then(|c| c.values.get(&radius_lg_id)),
        Some(&CustomPropValue::Valid("0px".to_owned()))
    );

    let child_inherited = Inherited::from_parent(&style);
    let facts_child = Facts::standalone(NodeFacts::new("view"));
    let empty_raw = BTreeMap::new();
    let mut child_res = CustomResolver::new(
        &empty_props,
        &empty_raw,
        &empty_defaults,
        &empty_ephemeral,
        &facts_child,
        &child_inherited,
        Some(&style),
        &env,
    );
    child_res.resolve_all().expect("child resolve");
    let sub_border = substitute_resolved_vars_checked(
        "1px solid var(--color-border)",
        &child_res,
        &facts_child,
        super::facts::StrictMissing::from_env(&env),
        0,
    )
    .expect("substitute border")
    .expect("valid border text");
    let expanded = expand_shorthand_after_var(
        StandardProperty::Border,
        &sub_border.text,
        CascadeDirection::Ltr,
        CapabilityMatrix::CURRENT,
    )
    .expect("expand border shorthand");
    assert!(!expanded.is_empty());

    // 互环带回退：`--a: var(--b, 10px); --b: var(--a); --c: var(--a, 20px)`
    let id_a = CustomPropId::try_intern("--p3b-cyc-a").unwrap();
    let id_b = CustomPropId::try_intern("--p3b-cyc-b").unwrap();
    let id_c = CustomPropId::try_intern("--p3b-cyc-c").unwrap();
    let make_cand = |prop: &str, raw: &str| super::resolve::RawCandidate {
        key: super::CascadeKey::new(
            super::Origin::Utilities,
            super::Importance::Normal,
            0,
            super::CascadeSpecificity::ZERO,
            0,
            0,
            0,
        ),
        logical_layer: 1,
        decl: InlineDecl::parse_single_property(prop, raw, CapabilityMatrix::CURRENT).unwrap()[0]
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
    let mut cyc_res = CustomResolver::new(
        &empty_props,
        &cyc_map,
        &empty_defaults,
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
        Some(&CustomPropValue::Valid("20px".to_owned()))
    );

    // `strict_theme_tokens` 报错与 O(1) 主题直查
    let strict_env = Environment {
        theme_vars: Arc::new(theme.to_cascade_theme_vars()),
        strict_theme_tokens: true,
        ..Default::default()
    };
    let strict_inherited = Inherited::root(&strict_env);
    let mut strict_res = CustomResolver::new(
        &empty_props,
        &empty_raw,
        &empty_defaults,
        &empty_ephemeral,
        &facts_root,
        &strict_inherited,
        None,
        &strict_env,
    );
    strict_res.resolve_all().expect("strict resolve");
    let primary_id = CustomPropId::try_intern("--color-primary").unwrap();
    assert!(
        strict_res
            .lookup_direct_theme_var(primary_id, false)
            .is_some()
    );
    let Err(err) = substitute_resolved_vars_checked(
        "var(--color-nonexistent)",
        &strict_res,
        &facts_root,
        super::facts::StrictMissing::from_env(&strict_env),
        0,
    ) else {
        panic!("strict_theme_tokens must error on missing var");
    };
    assert!(matches!(
        err,
        ResolveError::MissingThemeToken { ref name } if name == "--color-nonexistent"
    ));
}

#[test]
fn property_syntax_parse_has_no_default_feature_shadow_divergence() {
    assert_eq!(
        PropertySyntax::parse("<length> | auto"),
        Some(PropertySyntax::Union(vec![
            PropertySyntax::Length,
            PropertySyntax::Ident("auto".to_owned()),
        ]))
    );
    assert_eq!(
        PropertySyntax::parse("<length>+"),
        Some(PropertySyntax::Multiplier(
            Box::new(PropertySyntax::Length),
            '+',
        ))
    );
    assert_eq!(
        PropertySyntax::parse("<color>#"),
        Some(PropertySyntax::Multiplier(
            Box::new(PropertySyntax::Color),
            '#',
        ))
    );
    assert_eq!(
        PropertySyntax::parse(" auto "),
        Some(PropertySyntax::Ident("auto".to_owned()))
    );
    assert_eq!(
        PropertySyntax::parse(" <length> "),
        Some(PropertySyntax::Length)
    );
    assert_eq!(PropertySyntax::parse("<LENGTH>"), None);
    assert_eq!(PropertySyntax::parse("initial"), None);
    assert_eq!(PropertySyntax::parse("* | <length>"), None);
}

#[test]
fn escaped_container_name_matches_in_default_and_all_features() {
    // `@container foo\ bar (inline-size >= 50px) { .x { color: rgb(17, 34, 51); } }`
    const U32S: &[u32] = &[
        0, // simple .x
        2, // complex
    ];
    const SEL_NODES: &[StaticSelNode] = &[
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
    const VAL_NODES: &[StaticVal] = &[StaticVal::Dim(0, StaticUnit::Px)];
    const CONTAINER_NODES: &[StaticContainerNode] = &[
        StaticContainerNode::InlineSize(StaticRangeOp::Ge, 0),
        StaticContainerNode::Query {
            name: 1,
            negated: false,
            condition: 0,
        },
    ];
    const CONDS: &[StaticCond] = &[StaticCond::Container(1)];
    const DECLS: &[StaticDecl] = &[StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Color),
        val: StaticDeclVal::Srgba([17, 34, 51, 255]),
        important: false,
    }];
    const RULES: &[StaticRule] = &[StaticRule {
        sel_list: 3,
        cond_start: 0,
        cond_len: 1,
        decl_start: 0,
        decl_len: 1,
        label: NONE_U32,
        match_subject_directly: false,
    }];
    const SHEET: StaticSheet = StaticSheet {
        strings: &["x", "foo bar"],
        f64s: &[50.0],
        u32s: U32S,
        val_nodes: VAL_NODES,
        decls: DECLS,
        sel_nodes: SEL_NODES,
        container_nodes: CONTAINER_NODES,
        conditions: CONDS,
        rules: RULES,
        ..StaticSheet::EMPTY
    };

    let sheet = hydrate_static_sheet(&SHEET, SelectorCheckMode::Strict)
        .expect("hydrate escaped container sheet");
    let env = Environment::new();
    let layers = StyleLayers {
        base: &[],
        components: &[&sheet],
        utilities: &[],
        inline: &[],
    };

    // 正例：祖先 container_names 含 CSSOM 转义名 `"foo\\ bar"`，必须命中查询
    let mut tree_ok = ElementTree::new();
    let mut parent_ok = NodeFacts::new("view");
    parent_ok.container_type = ContainerTypeFact::InlineSize;
    parent_ok.container_names = vec!["foo\\ bar".to_owned()];
    parent_ok.container_size = Some((FixedPx::from_px_i32(100), FixedPx::from_px_i32(100)));
    let p_ok = tree_ok.add_node(None, parent_ok).unwrap();
    let c_ok = tree_ok
        .add_node(Some(p_ok), NodeFacts::new("view").with_class("x"))
        .unwrap();
    let tree_ok = Arc::new(tree_ok);
    let st_ok = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(tree_ok, c_ok),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve matched container");
    assert_eq!(st_ok.text.color, super::ColorRgba([17, 34, 51, 255]));

    // 反例：不同容器名 `"foo\\ baz"` 不得误匹配
    let mut tree_miss = ElementTree::new();
    let mut parent_miss = NodeFacts::new("view");
    parent_miss.container_type = ContainerTypeFact::InlineSize;
    parent_miss.container_names = vec!["foo\\ baz".to_owned()];
    parent_miss.container_size = Some((FixedPx::from_px_i32(100), FixedPx::from_px_i32(100)));
    let p_miss = tree_miss.add_node(None, parent_miss).unwrap();
    let c_miss = tree_miss
        .add_node(Some(p_miss), NodeFacts::new("view").with_class("x"))
        .unwrap();
    let tree_miss = Arc::new(tree_miss);
    let st_miss = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(tree_miss, c_miss),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve mismatched container");
    assert_ne!(st_miss.text.color, super::ColorRgba([17, 34, 51, 255]));
}

#[test]
fn root_property_registration_invalidates_derived_theme_vars_on_root_and_descendants() {
    // `@property --focus-ring-width { syntax: "<color>"; inherits: true; initial-value: rgb(10, 20, 30); }`
    // `@property --radius { syntax: "<percentage>"; inherits: true; initial-value: 50%; }`
    // `:root { color: var(--ring-width-focus); width: var(--radius-lg); }`
    // `.child { color: var(--ring-width-focus); width: var(--radius-control); }`
    const STRINGS: &[&str] = &[
        "--focus-ring-width",      // 0
        "rgb(10, 20, 30)",         // 1
        "--radius",                // 2
        "50%",                     // 3
        "child",                   // 4
        "--ring-width-focus",      // 5
        "var(--ring-width-focus)", // 6
        "--radius-lg",             // 7
        "var(--radius-lg)",        // 8
        "--radius-control",        // 9
        "var(--radius-control)",   // 10
    ];
    const U32S: &[u32] = &[
        0, // simple :root
        2, // complex :root
        4, // simple .child
        6, // complex .child
    ];
    const SEL_NODES: &[StaticSelNode] = &[
        StaticSelNode::Pseudo(StaticSimplePseudo::Root),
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
        StaticSelNode::Class(4),
        StaticSelNode::Compound {
            element: None,
            simples_start: 2,
            simples_len: 1,
            pseudo_element: None,
        },
        StaticSelNode::Complex {
            head: 5,
            tail_start: 0,
            tail_len: 0,
        },
        StaticSelNode::List(3, 1),
    ];
    const VAL_NODES: &[StaticVal] = &[
        StaticVal::Var(5, NONE_U32, NONE_U32),
        StaticVal::Var(7, NONE_U32, NONE_U32),
        StaticVal::Var(9, NONE_U32, NONE_U32),
    ];
    const POOL_ENTRIES: &[StaticPoolEntry] = &[
        StaticPoolEntry::Css { val: 0, raw: 6 },
        StaticPoolEntry::Css { val: 1, raw: 8 },
        StaticPoolEntry::Css { val: 2, raw: 10 },
    ];
    const DECLS: &[StaticDecl] = &[
        StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Color),
            val: StaticDeclVal::Var(0),
            important: false,
        },
        StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Width),
            val: StaticDeclVal::Var(1),
            important: false,
        },
        StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Color),
            val: StaticDeclVal::Var(0),
            important: false,
        },
        StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Width),
            val: StaticDeclVal::Var(2),
            important: false,
        },
    ];
    const SYNTAXES: &[StaticSyntaxNode] = &[StaticSyntaxNode::Color, StaticSyntaxNode::Percentage];
    const PROPS: &[StaticPropRule] = &[
        StaticPropRule {
            custom_idx: 0,
            syntax: 0,
            inherits: true,
            initial_raw: 1,
            cond_start: 0,
            cond_len: 0,
        },
        StaticPropRule {
            custom_idx: 1,
            syntax: 1,
            inherits: true,
            initial_raw: 3,
            cond_start: 0,
            cond_len: 0,
        },
    ];
    const RULES: &[StaticRule] = &[
        StaticRule {
            sel_list: 3,
            cond_start: 0,
            cond_len: 0,
            decl_start: 0,
            decl_len: 2,
            label: NONE_U32,
            match_subject_directly: false,
        },
        StaticRule {
            sel_list: 7,
            cond_start: 0,
            cond_len: 0,
            decl_start: 2,
            decl_len: 2,
            label: NONE_U32,
            match_subject_directly: false,
        },
    ];
    const SHEET: StaticSheet = StaticSheet {
        strings: STRINGS,
        u32s: U32S,
        val_nodes: VAL_NODES,
        pool_entries: POOL_ENTRIES,
        custom_props: &[0, 2],
        decls: DECLS,
        sel_nodes: SEL_NODES,
        syntax_nodes: SYNTAXES,
        rules: RULES,
        properties: PROPS,
        ..StaticSheet::EMPTY
    };

    let sheet = hydrate_static_sheet(&SHEET, SelectorCheckMode::Strict)
        .expect("hydrate @property theme override sheet");
    let mut env = Environment::new();
    env.theme_vars = Arc::new(Theme::light().to_cascade_theme_vars());
    let layers = StyleLayers {
        base: &[],
        components: &[&sheet],
        utilities: &[],
        inline: &[],
    };

    let mut tree = ElementTree::new();
    let root_id = tree.add_node(None, NodeFacts::new("view")).unwrap();
    let child_id = tree
        .add_node(Some(root_id), NodeFacts::new("view").with_class("child"))
        .unwrap();
    let tree = Arc::new(tree);

    let root_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(Arc::clone(&tree), root_id),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve root");
    assert_eq!(root_style.text.color, super::ColorRgba([10, 20, 30, 255]));
    assert_eq!(
        root_style.layout.width,
        SizeValue::Length(LengthPercentage::Percent(FixedPercent::from_f64_percent(
            50.0
        )))
    );

    let child_inherited = Inherited::from_parent(&root_style);
    let child_style = Resolve::resolve_layers(
        &layers,
        &Facts::in_tree(tree, child_id),
        &child_inherited,
        Some(&root_style),
        &env,
    )
    .expect("resolve child");
    assert_eq!(child_style.text.color, super::ColorRgba([10, 20, 30, 255]));
    assert_eq!(
        child_style.layout.width,
        SizeValue::Length(LengthPercentage::Percent(FixedPercent::from_f64_percent(
            50.0
        )))
    );
}

#[test]
fn static_sheet_prescan_rejects_overlapping_rules_and_keyframes_fast() {
    let decls: Vec<StaticDecl> = (0..1024)
        .map(|_| StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Opacity),
            val: StaticDeclVal::Num(1.0_f32.to_bits()),
            important: false,
        })
        .collect();
    let decls_static: &'static [StaticDecl] = Box::leak(decls.into_boxed_slice());
    let u32s: &'static [u32] = &[0, 2, 0];
    let sel_nodes: &'static [StaticSelNode] = &[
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

    // 1. 128 条规则共享 1,024 条声明 = 131,072 > MAX_HYDRATED_TREE_NODES (65,536)
    let rules_overlap: Vec<StaticRule> = (0..128)
        .map(|_| StaticRule {
            sel_list: 3,
            cond_start: 0,
            cond_len: 0,
            decl_start: 0,
            decl_len: 1024,
            label: NONE_U32,
            match_subject_directly: false,
        })
        .collect();
    let sheet_rules = StaticSheet {
        strings: &["dup"],
        u32s,
        decls: decls_static,
        sel_nodes,
        rules: Box::leak(rules_overlap.into_boxed_slice()),
        ..StaticSheet::EMPTY
    };
    let err_rules = hydrate_static_sheet(&sheet_rules, SelectorCheckMode::Strict)
        .expect_err("overlapping rule decl slices exceeding node budget must fail fast in prescan");
    assert!(err_rules.to_string().contains("budget"));

    // 2. 关键帧嵌套停点 × 声明重叠切片（阻断 O(N^3) 预扫描）
    let kf_stops: Vec<StaticKfStop> = (0..256)
        .map(|_| StaticKfStop {
            off_start: 2,
            off_len: 1,
            decl_start: 0,
            decl_len: 1024,
        })
        .collect();
    let kfs: Vec<StaticKeyframe> = (0..64)
        .map(|_| StaticKeyframe {
            name: 0,
            stop_start: 0,
            stop_len: 256,
            cond_start: 0,
            cond_len: 0,
        })
        .collect();
    let sheet_kf = StaticSheet {
        required_caps: CapabilityFlags::MOTION.bits(),
        strings: &["spin"],
        u32s,
        decls: decls_static,
        kf_stops: Box::leak(kf_stops.into_boxed_slice()),
        keyframes: Box::leak(kfs.into_boxed_slice()),
        ..StaticSheet::EMPTY
    };
    let err_kf = hydrate_static_sheet(&sheet_kf, SelectorCheckMode::Strict)
        .expect_err("overlapping keyframe stop/decl slices must fail fast in prescan");
    assert!(err_kf.to_string().contains("MAX_KEYFRAME_DECLS_PER_RULE"));
}

#[test]
fn theme_defaults_required_caps_and_validation_enforced_in_static_ir_and_api() {
    let forged_name = sentinel_prop("td-attr-forged-zero");
    let forged_static: &'static str = Box::leak(forged_name.clone().into_boxed_str());
    let u32s: &'static [u32] = &[0, 2];
    let sel_nodes: &'static [StaticSelNode] = &[
        StaticSelNode::Pseudo(StaticSimplePseudo::Scope),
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
    let val_nodes: &'static [StaticVal] = &[StaticVal::Var(0, NONE_U32, NONE_U32)];
    let pool_entries: &'static [StaticPoolEntry] = &[StaticPoolEntry::Css { val: 0, raw: 2 }];
    let decls: &'static [StaticDecl] = &[StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Color),
        val: StaticDeclVal::Var(0),
        important: false,
    }];
    let rules: &'static [StaticRule] = &[StaticRule {
        sel_list: 3,
        cond_start: 0,
        cond_len: 0,
        decl_start: 0,
        decl_len: 1,
        label: NONE_U32,
        match_subject_directly: true,
    }];
    let var_expr: &'static str = Box::leak(format!("var({forged_name})").into_boxed_str());
    let strings: &'static [&'static str] =
        Box::leak(vec![forged_static, "attr(data-secret)", var_expr].into_boxed_slice());
    let theme_defaults: &'static [StaticThemeDefault] = &[StaticThemeDefault {
        custom_idx: 0,
        raw: 1,
    }];

    // 1. 伪造 required_caps = 0 必须拒绝且不污染 PROP_INTERNER
    let forged_sheet = StaticSheet {
        required_caps: 0,
        strings,
        u32s,
        val_nodes,
        pool_entries,
        custom_props: &[0],
        decls,
        sel_nodes,
        rules,
        theme_defaults,
        ..StaticSheet::EMPTY
    };
    assert!(
        hydrate_static_sheet(&forged_sheet, SelectorCheckMode::Strict).is_err(),
        "theme_defaults carrying attr(...) with forged required_caps = 0 must be rejected"
    );
    assert!(
        CustomPropId::lookup_existing(&forged_name).is_none(),
        "rejected theme_defaults must not pollute PROP_INTERNER"
    );

    // 2. 携带 CSS_ATTR 掩码时合法通过，且 with_theme_defaults 覆写会精确重算 required_caps
    let valid_sheet = StaticSheet {
        required_caps: CapabilityFlags::CSS_ATTR.bits(),
        ..forged_sheet
    };
    let hydrated = hydrate_static_sheet(&valid_sheet, SelectorCheckMode::Strict)
        .expect("valid attr theme_defaults");
    assert!(CustomPropId::lookup_existing(&forged_name).is_some());
    assert_eq!(hydrated.required_caps(), CapabilityFlags::CSS_ATTR);

    let cleared = hydrated
        .with_theme_defaults(&[(&forged_name, "rgb(1, 2, 3)")])
        .expect("overwrite attr theme_default");
    assert_eq!(cleared.required_caps(), CapabilityFlags::NONE);

    let added_attr = cleared
        .with_theme_defaults(&[(&forged_name, "attr(data-other)")])
        .expect("re-add attr theme_default");
    assert_eq!(added_attr.required_caps(), CapabilityFlags::CSS_ATTR);

    // 3. checked_current 样式表的 with_theme_defaults 拒绝畸形声明值且零全局池污染
    let bad_sentinel = sentinel_prop("td-bad-decl-zero-pollute");
    assert!(
        added_attr
            .with_theme_defaults(&[(&bad_sentinel, "10px !important")])
            .is_err()
    );
    assert!(
        CustomPropId::lookup_existing(&bad_sentinel).is_none(),
        "rejected with_theme_defaults must not intern property name"
    );
}

#[cfg(feature = "runtime-css")]
mod roundtrip_with_runtime_css {
    use super::*;
    use crate::cascade::CompiledSheet;
    use crate::cascade::static_ir_emit::{
        build_static_inline, build_static_sheet, emit_static_inline_rust, emit_static_sheet_rust,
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
    fn zcs1_and_zct1_theme_defaults_attr_caps_and_validation_parity() {
        let base = CompiledSheet::parse_css(
            ".box { color: var(--td-p3b-attr-parity); }",
            CapabilityMatrix::CURRENT,
        )
        .expect("parse base")
        .with_theme_defaults(&[("--td-p3b-attr-parity", "attr(data-c)")])
        .expect("attach attr theme default");
        assert_eq!(base.required_caps(), CapabilityFlags::CSS_ATTR);

        let zct = build_static_sheet(&base).expect("build ZCT1");
        assert_eq!(zct.required_caps, CapabilityFlags::CSS_ATTR.bits());
        let zct_hyd = zct.hydrate(true).expect("hydrate ZCT1");
        assert_eq!(zct_hyd.required_caps(), CapabilityFlags::CSS_ATTR);

        let mut zcs = crate::cascade::blob_encode::encode_compiled_sheet(&base);
        let zcs_dec =
            crate::cascade::blob_decode::decode_compiled_sheet(&zcs).expect("decode ZCS1");
        assert_eq!(zcs_dec.required_caps(), CapabilityFlags::CSS_ATTR);

        // 篡改 ZCS1 头部 required_caps（偏移 9..13）为 0 必须被 Phase 1 拒绝
        zcs[9..13].copy_from_slice(&0u32.to_le_bytes());
        assert!(
            crate::cascade::blob_decode::decode_compiled_sheet(&zcs).is_err(),
            "tampered ZCS1 required_caps = 0 must be rejected when theme_defaults uses attr()"
        );
    }
}
