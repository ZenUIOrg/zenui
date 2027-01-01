//! Phase 3B 双轨一致性、ADR-0086 Tier-A `var()` 后置校验、静态 IR 纵深安全与纯静态求值器回归测试。
//!
//! 全部核心断言在默认特性（`not(feature = "runtime-css")`）与 `--all-features` 双轨均运行，
//! 确保零影子校验器漂移、零未引用池写入、零 DAG 放大 DoS 与完整 W3C `@property`/`var()`/`attr()` 语义。

use std::collections::BTreeMap;
use std::sync::Arc;

use zenui_css_ir::value::{ColorChannelSlot, CssValue, Unit, check_relative_color_math_fn};

use super::capability::SelectorCheckMode;
use super::computed::{ComputedStyle, CustomPropValue, DisplayVal, Inherited, PositionVal};
use super::facts::{Environment, Facts, NodeFacts, PseudoStateFlags};
use super::property::{CustomPropId, StandardProperty};
use super::resolve::RawCandidate;
use super::resolve_var_static::StaticCustomResolver;
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::static_ir::{
    NONE_U32, StaticColorSpace, StaticDecl, StaticDeclVal, StaticHueMethod, StaticKeyframe,
    StaticKfStop, StaticPoolEntry, StaticPropId, StaticPropRule, StaticRule, StaticSelNode,
    StaticSyntaxNode, StaticUnit, StaticVal,
};
use super::static_ir_hydrate::{
    StaticInlineView, StaticSheetView, hydrate_static_inline_view, hydrate_static_sheet_view,
};
use super::types::{CascadeDirection, ColorRgba, FixedPx, LengthPercentage, SizeValue};
use super::value::CascadeWideKeyword;
use super::{
    CapabilityFlags, CapabilityMatrix, CascadeKey, CascadeSpecificity, Importance, InlineDecl,
    Origin, Resolve, StyleLayers,
};
use crate::theme::Theme;

fn resolve_inline_decls(
    inline: &[InlineDecl],
    facts: &Facts,
    inherited: &Inherited,
    parent: Option<&ComputedStyle>,
    env: &Environment,
) -> ComputedStyle {
    Resolve::resolve_layers(
        &StyleLayers {
            base: &[],
            components: &[],
            utilities: &[],
            inline,
        },
        facts,
        inherited,
        parent,
        env,
    )
    .expect("resolve inline layers")
}

#[test]
fn post_var_adr0086_current_gates_block_disallowed_values_and_allow_valid_controls() {
    let cur = CapabilityMatrix::CURRENT;
    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
    let inherited = Inherited::root(&env);

    // 1. position: var(--p) — `sticky` (Tier-A 拒绝) 回退初始 Static，`relative` 生效
    let mut bad_pos = InlineDecl::parse_single_property("--p", "sticky", cur).unwrap();
    bad_pos.extend(InlineDecl::parse_single_property("position", "var(--p)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_pos, &facts, &inherited, None, &env);
    assert_eq!(s_bad.layout.position, PositionVal::Static);

    let mut ok_pos = InlineDecl::parse_single_property("--p", "relative", cur).unwrap();
    ok_pos.extend(InlineDecl::parse_single_property("position", "var(--p)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_pos, &facts, &inherited, None, &env);
    assert_eq!(s_ok.layout.position, PositionVal::Relative);

    // 2. display: var(--d) — `inline` 拒绝，`flex` 生效
    let mut bad_disp = InlineDecl::parse_single_property("--d", "inline", cur).unwrap();
    bad_disp.extend(InlineDecl::parse_single_property("display", "var(--d)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_disp, &facts, &inherited, None, &env);
    assert_ne!(s_bad.layout.display, DisplayVal::Flex);

    let mut ok_disp = InlineDecl::parse_single_property("--d", "flex", cur).unwrap();
    ok_disp.extend(InlineDecl::parse_single_property("display", "var(--d)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_disp, &facts, &inherited, None, &env);
    assert_eq!(s_ok.layout.display, DisplayVal::Flex);

    // 3. order: var(--n) — `1.0` 浮点词素拒绝（回退 0），`3` 严格整数生效
    let mut bad_order = InlineDecl::parse_single_property("--n", "1.0", cur).unwrap();
    bad_order.extend(InlineDecl::parse_single_property("order", "var(--n)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_order, &facts, &inherited, None, &env);
    assert_eq!(s_bad.layout.order, 0);

    let mut ok_order = InlineDecl::parse_single_property("--n", "3", cur).unwrap();
    ok_order.extend(InlineDecl::parse_single_property("order", "var(--n)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_order, &facts, &inherited, None, &env);
    assert_eq!(s_ok.layout.order, 3);

    // 4. transform: var(--t) — 3D `rotate3d(...)` 拒绝，`translateX(12px)` 生效
    let mut bad_tf =
        InlineDecl::parse_single_property("--t", "rotate3d(1, 0, 0, 45deg)", cur).unwrap();
    bad_tf.extend(InlineDecl::parse_single_property("transform", "var(--t)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_tf, &facts, &inherited, None, &env);
    assert!(
        s_bad
            .effects
            .as_ref()
            .and_then(|e| e.transform_ops.as_ref())
            .is_none()
    );

    let mut ok_tf = InlineDecl::parse_single_property("--t", "translateX(12px)", cur).unwrap();
    ok_tf.extend(InlineDecl::parse_single_property("transform", "var(--t)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_tf, &facts, &inherited, None, &env);
    assert!(
        s_ok.effects
            .as_ref()
            .and_then(|e| e.transform_ops.as_ref())
            .is_some()
    );

    // 5. color: var(--c) — 废弃系统色 `ActiveBorder` 拒绝，标准十六进制色生效
    let mut bad_col = InlineDecl::parse_single_property("--c", "ActiveBorder", cur).unwrap();
    bad_col.extend(InlineDecl::parse_single_property("color", "var(--c)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_col, &facts, &inherited, None, &env);
    assert_eq!(s_bad.text.color, inherited.color);

    let mut ok_col = InlineDecl::parse_single_property("--c", "#112233", cur).unwrap();
    ok_col.extend(InlineDecl::parse_single_property("color", "var(--c)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_col, &facts, &inherited, None, &env);
    assert_eq!(s_ok.text.color, ColorRgba([0x11, 0x22, 0x33, 0xff]));

    // 6. width: var(--w) — `10cqw` 不支持单位拒绝，`48px` 生效
    let mut bad_w = InlineDecl::parse_single_property("--w", "10cqw", cur).unwrap();
    bad_w.extend(InlineDecl::parse_single_property("width", "var(--w)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_w, &facts, &inherited, None, &env);
    assert_eq!(s_bad.layout.width, SizeValue::Auto);

    let mut ok_w = InlineDecl::parse_single_property("--w", "48px", cur).unwrap();
    ok_w.extend(InlineDecl::parse_single_property("width", "var(--w)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_w, &facts, &inherited, None, &env);
    assert_eq!(
        s_ok.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(48.0)))
    );

    // 7. border shorthand: var(--b) — 废弃系统色 `ActiveBorder` 拒绝，标准十六进制色生效
    let mut bad_b =
        InlineDecl::parse_single_property("--b", "2px solid ActiveBorder", cur).unwrap();
    bad_b.extend(InlineDecl::parse_single_property("border", "var(--b)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_b, &facts, &inherited, None, &env);
    assert_eq!(s_bad.layout.border_width.top, FixedPx::ZERO);

    let mut ok_b = InlineDecl::parse_single_property("--b", "2px solid #223344", cur).unwrap();
    ok_b.extend(InlineDecl::parse_single_property("border", "var(--b)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_b, &facts, &inherited, None, &env);
    assert_eq!(s_ok.layout.border_width.top, FixedPx::from_f64_px(2.0));
    assert_eq!(
        s_ok.paint.border_color.top,
        ColorRgba([0x22, 0x33, 0x44, 0xff])
    );
}

#[test]
fn static_ir_hardening_blocks_dag_oom_unreferenced_pool_leaks_and_forged_nodes() {
    // 1. 3 节点 30k×30k DAG 炸弹必须在分配巨量 Vec 之前被预算器立即拒绝
    let mut u32s = vec![0u32; 30_000];
    u32s.extend(std::iter::repeat_n(1u32, 30_000));
    let val_nodes = [
        StaticVal::Ident(0),
        StaticVal::SpaceList(0, 30_000),
        StaticVal::SpaceList(30_000, 30_000),
    ];
    let pool_dag = [StaticPoolEntry::Css {
        val: 2,
        raw: NONE_U32,
    }];
    let decls_dag = [StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Margin),
        val: StaticDeclVal::Complex(0),
        important: false,
    }];
    let dag_bomb = StaticInlineView {
        required_caps: 0,
        strings: &["auto"],
        f64s: &[],
        u32s: &u32s,
        calc_nodes: &[],
        val_nodes: &val_nodes,
        pool_entries: &pool_dag,
        custom_props: &[],
        decls: &decls_dag,
    };
    assert!(
        hydrate_static_inline_view(&dag_bomb).is_err(),
        "3-node 30k×30k DAG bomb must fail closed before OOM allocation"
    );

    // 2. 未引用 `custom_props` 必须被拒绝且零写入全局 `PROP_INTERNER`（带唯一哨兵探针与正例对照）
    const UNREF_SENTINEL: &str = "--p3b-r2-unref-sentinel-941";
    const REF_SENTINEL: &str = "--p3b-r2-ref-sentinel-941";
    assert!(CustomPropId::lookup_existing(UNREF_SENTINEL).is_none());
    let unref_inline = StaticInlineView {
        required_caps: 0,
        strings: &[UNREF_SENTINEL],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[0],
        decls: &[],
    };
    assert!(hydrate_static_inline_view(&unref_inline).is_err());
    assert!(
        CustomPropId::lookup_existing(UNREF_SENTINEL).is_none(),
        "unreferenced custom_prop must not leak into global PROP_INTERNER"
    );
    let ref_vals = [StaticVal::Dim(0, StaticUnit::Px)];
    let ref_pool = [StaticPoolEntry::Custom {
        val: 0,
        raw: 1,
        author: 1,
    }];
    let ref_decls = [StaticDecl {
        prop: StaticPropId::Custom(0),
        val: StaticDeclVal::CustomRaw(0),
        important: false,
    }];
    let ref_inline = StaticInlineView {
        required_caps: 0,
        strings: &[REF_SENTINEL, "1px"],
        f64s: &[1.0],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &ref_vals,
        pool_entries: &ref_pool,
        custom_props: &[0],
        decls: &ref_decls,
    };
    assert!(hydrate_static_inline_view(&ref_inline).is_ok());
    assert!(CustomPropId::lookup_existing(REF_SENTINEL).is_some());

    // 3. 伪造 `StaticPoolEntry::Css`：`val = var(--ok)` 与 `raw = Some("attr(data-x)")` 矛盾必须拒绝
    let mm_vals = [StaticVal::Var(0, NONE_U32, NONE_U32)];
    let mm_pool = [StaticPoolEntry::Css { val: 0, raw: 1 }];
    let mm_decls = [StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Color),
        val: StaticDeclVal::Var(0),
        important: false,
    }];
    let mismatched_raw = StaticInlineView {
        required_caps: 0,
        strings: &["--ok", "attr(data-x)"],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &mm_vals,
        pool_entries: &mm_pool,
        custom_props: &[],
        decls: &mm_decls,
    };
    assert!(hydrate_static_inline_view(&mismatched_raw).is_err());

    // 4. 伪造 `ColorMix` 非极坐标空间（Srgb）带 `hue_method` 必须拒绝
    let cm_vals = [
        StaticVal::ColorHex([255, 0, 0, 255]),
        StaticVal::ColorHex([0, 0, 255, 255]),
        StaticVal::ColorMix(StaticColorSpace::Srgb, Some(StaticHueMethod::Longer), 0),
    ];
    let cm_pool = [StaticPoolEntry::Css {
        val: 2,
        raw: NONE_U32,
    }];
    let cm_decls = [StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Color),
        val: StaticDeclVal::Complex(0),
        important: false,
    }];
    let bad_colormix = StaticInlineView {
        required_caps: 0,
        strings: &[],
        f64s: &[],
        u32s: &[0, NONE_U32, 1, NONE_U32],
        calc_nodes: &[],
        val_nodes: &cm_vals,
        pool_entries: &cm_pool,
        custom_props: &[],
        decls: &cm_decls,
    };
    assert!(hydrate_static_inline_view(&bad_colormix).is_err());

    // 5. 伪造 `@keyframes` 中 `!important` 声明必须拒绝
    let kf_decls = [StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Opacity),
        val: StaticDeclVal::Num(0.5_f32.to_bits()),
        important: true,
    }];
    let kf_stops = [StaticKfStop {
        off_start: 0,
        off_len: 1,
        decl_start: 0,
        decl_len: 1,
    }];
    let kfs = [StaticKeyframe {
        name: 0,
        stop_start: 0,
        stop_len: 1,
        cond_start: 0,
        cond_len: 0,
    }];
    let bad_kf_imp = StaticSheetView {
        required_caps: CapabilityFlags::MOTION.bits(),
        strings: &["fade"],
        f64s: &[],
        u32s: &[0],
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[],
        decls: &kf_decls,
        sel_nodes: &[],
        media_nodes: &[],
        container_nodes: &[],
        conditions: &[],
        syntax_nodes: &[],
        rules: &[],
        properties: &[],
        kf_stops: &kf_stops,
        keyframes: &kfs,
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(hydrate_static_sheet_view(&bad_kf_imp, SelectorCheckMode::Strict).is_err());

    // 6. 伪造 `@property`：通用语法借 `initial_val == NONE_U32` 隐藏渐变，以及 `<length>` 接收 `1em`
    let univ_syn = [StaticSyntaxNode::Universal];
    let univ_props = [StaticPropRule {
        custom_idx: 0,
        syntax: 0,
        inherits: false,
        initial_raw: 1,
        initial_val: NONE_U32,
        cond_start: 0,
        cond_len: 0,
    }];
    let bad_univ_prop = StaticSheetView {
        required_caps: 0,
        strings: &["--p3b-bad-univ", "linear-gradient(red, blue)"],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[0],
        decls: &[],
        sel_nodes: &[],
        media_nodes: &[],
        container_nodes: &[],
        conditions: &[],
        syntax_nodes: &univ_syn,
        rules: &[],
        properties: &univ_props,
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(hydrate_static_sheet_view(&bad_univ_prop, SelectorCheckMode::Strict).is_err());

    let em_vals = [StaticVal::Dim(0, StaticUnit::Em)];
    let len_syn = [StaticSyntaxNode::Length];
    let em_props = [StaticPropRule {
        custom_idx: 0,
        syntax: 0,
        inherits: false,
        initial_raw: 1,
        initial_val: 0,
        cond_start: 0,
        cond_len: 0,
    }];
    let bad_em_prop = StaticSheetView {
        required_caps: 0,
        strings: &["--p3b-bad-em", "1em"],
        f64s: &[1.0],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &em_vals,
        pool_entries: &[],
        custom_props: &[0],
        decls: &[],
        sel_nodes: &[],
        media_nodes: &[],
        container_nodes: &[],
        conditions: &[],
        syntax_nodes: &len_syn,
        rules: &[],
        properties: &em_props,
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(hydrate_static_sheet_view(&bad_em_prop, SelectorCheckMode::Strict).is_err());

    // 7. 伪造空 `CompoundSelector` 必须拒绝
    let empty_sels = [
        StaticSelNode::Compound {
            element: None,
            simples_start: 0,
            simples_len: 0,
            pseudo_element: None,
        },
        StaticSelNode::Complex {
            head: 0,
            tail_start: 0,
            tail_len: 0,
        },
        StaticSelNode::List(0, 1),
    ];
    let empty_rules = [StaticRule {
        sel_list: 2,
        cond_start: 0,
        cond_len: 0,
        decl_start: 0,
        decl_len: 0,
        label: NONE_U32,
        match_subject_directly: false,
    }];
    let bad_empty_compound = StaticSheetView {
        required_caps: 0,
        strings: &[],
        f64s: &[],
        u32s: &[1],
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[],
        decls: &[],
        sel_nodes: &empty_sels,
        media_nodes: &[],
        container_nodes: &[],
        conditions: &[],
        syntax_nodes: &[],
        rules: &empty_rules,
        properties: &[],
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(hydrate_static_sheet_view(&bad_empty_compound, SelectorCheckMode::Strict).is_err());
}

#[test]
fn static_resolver_virtual_root_theme_custom_var_recompute_non_inherited_property_and_cycles() {
    let cur = CapabilityMatrix::CURRENT;

    // 1. `Theme::with_custom_var("--radius", "20px")` 必须驱动 `--radius-sm` 动态重算为 12px，
    // 且孤立非 `:root` 节点（`!inherited.from_parent`）同样可虚拟根继承主题变量。
    let mut theme = Theme::light();
    theme
        .set_custom_var("--radius", "20px")
        .expect("custom --radius");
    let env = Environment {
        theme_vars: Arc::new(theme.to_cascade_theme_vars()),
        ..Default::default()
    };
    let detached_facts = Facts::standalone(NodeFacts::new("button"));
    let root_inherited = Inherited::root(&env);
    let rad_inline =
        InlineDecl::parse_single_property("border-top-left-radius", "var(--radius-sm)", cur)
            .unwrap();
    let detached_style =
        resolve_inline_decls(&rad_inline, &detached_facts, &root_inherited, None, &env);
    assert_eq!(
        detached_style.paint.border_radius.top_left,
        LengthPercentage::Px(FixedPx::from_f64_px(12.0)),
        "Theme::with_custom_var(--radius, 20px) must recompute --radius-sm to 12px on detached node"
    );

    // 2. `:root` 上 `--radius: unset` 绝不恢复 `ThemeVars`
    let root_facts = Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
    let mut root_unset = InlineDecl::parse_single_property("--radius", "unset", cur).unwrap();
    root_unset.extend(
        InlineDecl::parse_single_property("border-top-left-radius", "var(--radius, 7px)", cur)
            .unwrap(),
    );
    let s_unset = resolve_inline_decls(&root_unset, &root_facts, &root_inherited, None, &env);
    assert_eq!(
        s_unset.paint.border_radius.top_left,
        LengthPercentage::Px(FixedPx::from_f64_px(7.0)),
        ":root `--radius: unset` must not resurrect ThemeVars"
    );

    // 3. `dir="rtl"` 提示与 `direction: var(--missing)` IACVT 不回落至 `dir="rtl"` 提示
    let rtl_facts = Facts::standalone(NodeFacts::new("view").with_attr("dir", "rtl"));
    let s_rtl = resolve_inline_decls(&[], &rtl_facts, &root_inherited, None, &env);
    assert_eq!(s_rtl.props.direction, CascadeDirection::Rtl);

    let dir_iacvt =
        InlineDecl::parse_single_property("direction", "var(--nonexistent-dir-941)", cur).unwrap();
    let s_iacvt = resolve_inline_decls(&dir_iacvt, &rtl_facts, &root_inherited, None, &env);
    assert_eq!(
        s_iacvt.props.direction,
        CascadeDirection::Ltr,
        "IACVT on direction must fall back to inherited.direction (Ltr), not dir=\"rtl\" hint"
    );

    // 4. 非继承 `@property`（`inherits: false`）在子节点隔离且显式 `inherit` 可读取父值
    let prop_id = CustomPropId::try_intern("--p3b-r2-noninh").unwrap();
    let mut prop_defs = BTreeMap::new();
    prop_defs.insert(
        prop_id,
        RegisteredProperty {
            name: prop_id,
            syntax: PropertySyntax::Length,
            inherits: false,
            initial_value: Some("10px".to_owned()),
        },
    );
    let mut prop_asts = BTreeMap::new();
    prop_asts.insert(
        prop_id,
        Arc::new(CssValue::Dimension {
            value: 10.0,
            unit: Unit::Px,
        }),
    );
    let make_cand = |prop: &str, raw: &str| RawCandidate {
        key: CascadeKey::new(
            Origin::Utilities,
            Importance::Normal,
            0,
            CascadeSpecificity::ZERO,
            0,
            0,
            0,
        ),
        logical_layer: 1,
        decl: InlineDecl::parse_single_property(prop, raw, cur).unwrap()[0].decl(),
        label: None,
        from_default_sheet: false,
    };
    let empty_defaults = BTreeMap::new();
    let empty_defaults_ast = BTreeMap::new();
    let empty_ephemeral = BTreeMap::new();

    let mut parent_raw = BTreeMap::new();
    parent_raw.insert(prop_id, vec![make_cand("--p3b-r2-noninh", "30px")]);
    let mut parent_res = StaticCustomResolver::new(
        &prop_defs,
        &prop_asts,
        &parent_raw,
        &empty_defaults,
        &empty_defaults_ast,
        &empty_ephemeral,
        &root_facts,
        &root_inherited,
        None,
        &env,
    );
    parent_res.resolve_all().expect("parent resolve");
    let mut parent_style = ComputedStyle::default();
    let mut traces = BTreeMap::new();
    parent_res.commit_into_style(&mut parent_style, &mut traces, false);
    assert_eq!(
        parent_style
            .slots
            .as_deref()
            .and_then(|s| s.values.get(&prop_id)),
        Some(&CustomPropValue::Valid("30px".to_owned()))
    );

    let child_inherited = Inherited::from_parent(&parent_style);
    let child_facts = Facts::standalone(NodeFacts::new("view"));
    let empty_raw = BTreeMap::new();
    let mut child_res = StaticCustomResolver::new(
        &prop_defs,
        &prop_asts,
        &empty_raw,
        &empty_defaults,
        &empty_defaults_ast,
        &empty_ephemeral,
        &child_facts,
        &child_inherited,
        Some(&parent_style),
        &env,
    );
    child_res.resolve_all().expect("child resolve");
    let mut child_style = ComputedStyle::default();
    child_res.commit_into_style(&mut child_style, &mut traces, false);
    assert_eq!(
        child_style
            .slots
            .as_deref()
            .and_then(|s| s.values.get(&prop_id)),
        Some(&CustomPropValue::Valid("10px".to_owned())),
        "non-inherited @property must reset to initial-value 10px on child"
    );

    // 显式 `inherit` 可读取父节点的 `parent_style.slots`（30px）
    let mut child_inherit_raw = BTreeMap::new();
    child_inherit_raw.insert(
        prop_id,
        vec![RawCandidate {
            key: CascadeKey::new(
                Origin::Utilities,
                Importance::Normal,
                0,
                CascadeSpecificity::ZERO,
                0,
                0,
                0,
            ),
            logical_layer: 1,
            decl: super::value::Decl {
                property: super::property::PropertyId::Custom(prop_id),
                value: super::value::Value::Wide(CascadeWideKeyword::Inherit),
                important: false,
            },
            label: None,
            from_default_sheet: false,
        }],
    );
    let mut child_inherit_res = StaticCustomResolver::new(
        &prop_defs,
        &prop_asts,
        &child_inherit_raw,
        &empty_defaults,
        &empty_defaults_ast,
        &empty_ephemeral,
        &child_facts,
        &child_inherited,
        Some(&parent_style),
        &env,
    );
    child_inherit_res
        .resolve_all()
        .expect("child explicit inherit");
    let mut child_inherit_style = ComputedStyle::default();
    child_inherit_res.commit_into_style(&mut child_inherit_style, &mut traces, false);
    assert_eq!(
        child_inherit_style
            .slots
            .as_deref()
            .and_then(|s| s.values.get(&prop_id)),
        Some(&CustomPropValue::Valid("30px".to_owned())),
        "explicit `inherit` on non-inherited @property must read parent slot 30px"
    );

    // 5. 8 字形多环 SCC：`--a: var(--b, 10px); --b: var(--c) var(--a); --c: var(--b)` 全员 GuaranteedInvalid，外部 `--d: var(--a, 24px)` 得 24px
    let id_a = CustomPropId::try_intern("--p3b-fig8-a").unwrap();
    let id_b = CustomPropId::try_intern("--p3b-fig8-b").unwrap();
    let id_c = CustomPropId::try_intern("--p3b-fig8-c").unwrap();
    let id_d = CustomPropId::try_intern("--p3b-fig8-d").unwrap();
    let mut cyc_raw = BTreeMap::new();
    cyc_raw.insert(
        id_a,
        vec![make_cand("--p3b-fig8-a", "var(--p3b-fig8-b, 10px)")],
    );
    cyc_raw.insert(
        id_b,
        vec![make_cand(
            "--p3b-fig8-b",
            "var(--p3b-fig8-c) var(--p3b-fig8-a)",
        )],
    );
    cyc_raw.insert(id_c, vec![make_cand("--p3b-fig8-c", "var(--p3b-fig8-b)")]);
    cyc_raw.insert(
        id_d,
        vec![make_cand("--p3b-fig8-d", "var(--p3b-fig8-a, 24px)")],
    );
    let empty_props = BTreeMap::new();
    let empty_asts = BTreeMap::new();
    let mut cyc_res = StaticCustomResolver::new(
        &empty_props,
        &empty_asts,
        &cyc_raw,
        &empty_defaults,
        &empty_defaults_ast,
        &empty_ephemeral,
        &root_facts,
        &root_inherited,
        None,
        &env,
    );
    cyc_res.resolve_all().expect("fig8 cycle resolve");
    let mut cyc_style = ComputedStyle::default();
    cyc_res.commit_into_style(&mut cyc_style, &mut traces, false);
    let custom = cyc_style.custom.as_deref().expect("custom props");
    assert_eq!(
        custom.values.get(&id_a),
        Some(&CustomPropValue::GuaranteedInvalid)
    );
    assert_eq!(
        custom.values.get(&id_b),
        Some(&CustomPropValue::GuaranteedInvalid)
    );
    assert_eq!(
        custom.values.get(&id_c),
        Some(&CustomPropValue::GuaranteedInvalid)
    );
    assert_eq!(
        custom.values.get(&id_d),
        Some(&CustomPropValue::Valid(" 24px".to_owned()))
    );

    // 6. AST `attr()` 颜色求值与回退（`CURRENT` 下经自定义属性转发、`FULL_CASCADE` 下直写标准属性）
    // 以及 `attr()` 污点拦截 `url()`
    let mut attr_via_var = InlineDecl::parse_single_property(
        "--p3b-attr-col",
        "attr(data-c type(<color>), rgb(7, 8, 9))",
        cur,
    )
    .unwrap();
    attr_via_var
        .extend(InlineDecl::parse_single_property("color", "var(--p3b-attr-col)", cur).unwrap());
    let with_attr = Facts::standalone(NodeFacts::new("view").with_attr("data-c", "#112233"));
    let s_hit = resolve_inline_decls(&attr_via_var, &with_attr, &root_inherited, None, &env);
    assert_eq!(s_hit.text.color, ColorRgba([0x11, 0x22, 0x33, 0xff]));
    let no_attr = Facts::standalone(NodeFacts::new("view"));
    let s_fb = resolve_inline_decls(&attr_via_var, &no_attr, &root_inherited, None, &env);
    assert_eq!(s_fb.text.color, ColorRgba([7, 8, 9, 255]));

    let fc = CapabilityMatrix::FULL_CASCADE;
    let env_fc = Environment {
        capability: fc,
        ..env.clone()
    };
    let attr_direct =
        InlineDecl::parse_single_property("color", "attr(data-c type(<color>), rgb(7, 8, 9))", fc)
            .unwrap();
    let s_fc_hit = resolve_inline_decls(&attr_direct, &with_attr, &root_inherited, None, &env_fc);
    assert_eq!(s_fc_hit.text.color, ColorRgba([0x11, 0x22, 0x33, 0xff]));
    let s_fc_fb = resolve_inline_decls(&attr_direct, &no_attr, &root_inherited, None, &env_fc);
    assert_eq!(s_fc_fb.text.color, ColorRgba([7, 8, 9, 255]));

    let mut attr_url_taint =
        InlineDecl::parse_single_property("--p3b-attr-url", "attr(data-u type(*))", fc).unwrap();
    attr_url_taint.extend(
        InlineDecl::parse_single_property("background-image", "var(--p3b-attr-url)", fc).unwrap(),
    );
    let url_facts = Facts::standalone(
        NodeFacts::new("view").with_attr("data-u", "url(\"https://evil.example/x.png\")"),
    );
    let s_taint = resolve_inline_decls(&attr_url_taint, &url_facts, &root_inherited, None, &env_fc);
    assert!(
        s_taint.paint.background_image.is_none(),
        "attr()-tainted url() must be rejected"
    );
    // 正例对照：无 `attr()` 污点的普通自定义属性 `url(...)` 在 FULL_CASCADE 下可正常生效
    let mut clean_url = InlineDecl::parse_single_property(
        "--p3b-clean-url",
        "url(\"https://safe.example/ok.png\")",
        fc,
    )
    .unwrap();
    clean_url.extend(
        InlineDecl::parse_single_property("background-image", "var(--p3b-clean-url)", fc).unwrap(),
    );
    let s_clean = resolve_inline_decls(&clean_url, &url_facts, &root_inherited, None, &env_fc);
    assert!(
        s_clean.paint.background_image.is_some(),
        "non-attr-tainted url() positive control must resolve"
    );
}

#[test]
fn single_property_static_parsing_quoted_attr_caps_and_relative_color_ast_math() {
    let cur = CapabilityMatrix::CURRENT;

    // 1. `font: menu` 系统字体合法，而 `color: Menu` 废弃系统色在 CURRENT 下拒绝
    assert!(InlineDecl::parse_single_property("font", "menu", cur).is_ok());
    assert!(InlineDecl::parse_single_property("color", "Menu", cur).is_err());

    // 2. 复杂值单属性解析：`calc()`、`oklch()`、`color-mix()`、逗号列表
    assert!(InlineDecl::parse_single_property("width", "calc(10px + 20px)", cur).is_ok());
    assert!(InlineDecl::parse_single_property("color", "oklch(0.6 0.15 240)", cur).is_ok());
    assert!(
        InlineDecl::parse_single_property(
            "color",
            "color-mix(in oklab, var(--color-primary) 50%, transparent)",
            cur
        )
        .is_ok()
    );
    assert!(InlineDecl::parse_single_property("font-family", "\"Inter\", sans-serif", cur).is_ok());

    // 3. 引号内的 `"attr(data-x)"` 不是真实 `attr()` 调用，不得误置 `CSS_ATTR`
    let quoted =
        InlineDecl::parse_single_property("--quoted-attr", "\"attr(data-x)\"", cur).unwrap();
    assert_eq!(
        super::caps::required_caps_for_decl(quoted[0].decl()),
        CapabilityFlags::NONE,
        "quoted \"attr(data-x)\" must not set CSS_ATTR"
    );

    // 4. 单源纯 AST 相对颜色数学函数校验：`calc(10deg)` 在 NumPct 槽位拒绝，`clamp(none, r, 100)` 通过
    let bad_angle = [CssValue::Dimension {
        value: 10.0,
        unit: Unit::Deg,
    }];
    assert!(!check_relative_color_math_fn(
        "calc",
        &bad_angle,
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));
    let ok_clamp = [
        CssValue::Ident("none".to_owned()),
        CssValue::Ident("r".to_owned()),
        CssValue::Number(100.0),
    ];
    assert!(check_relative_color_math_fn(
        "clamp",
        &ok_clamp,
        ColorChannelSlot::NumPct,
        &["r", "g", "b", "alpha"],
    ));
}
