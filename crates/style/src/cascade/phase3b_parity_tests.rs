//! Phase 3B 单源双轨一致性、ADR-0086 Tier-A `var()` 后置校验、ZCT1 纵深安全（DAG 字节放大 OOM 与
//! 5 类原文↔AST 伪造拦截）以及完整 W3C `var()`/`@property`/`revert-layer`/`<declaration-value>` 回归测试。
//!
//! 全部用例在默认特性（`not(feature = "runtime-css")`）与 `--all-features` 双轨均运行，
//! 强制验证零影子校验器漂移、零未引用池写入、零 DAG 放大 DoS 与完整 W3C 语义等价。

use std::collections::BTreeMap;
use std::sync::Arc;

use zenui_css_ir::value::{ColorChannelSlot, CssValue, Unit, check_relative_color_math_fn};

use super::capability::SelectorCheckMode;
use super::computed::{ComputedStyle, CustomPropValue, DisplayVal, Inherited, PositionVal};
use super::facts::{Environment, Facts, NodeFacts, PseudoStateFlags};
use super::property::{CustomPropId, StandardProperty};
use super::resolve::RawCandidate;
use super::resolve_custom::CustomResolver;
use super::sheet::{PropertySyntax, RegisteredProperty};
use super::static_ir::{
    NONE_U32, StaticCalc, StaticColorSpace, StaticCond, StaticContainerNode, StaticDecl,
    StaticDeclVal, StaticHueMethod, StaticKeyframe, StaticKfStop, StaticMediaNode, StaticPoolEntry,
    StaticPropId, StaticPropRule, StaticRangeOp, StaticRule, StaticSelNode, StaticSyntaxNode,
    StaticThemeDefault, StaticUnit, StaticVal,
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

    // 1. position: var(--p) — `sticky` 拒绝、`relative` 生效
    let mut bad_pos = InlineDecl::parse_single_property("--p", "sticky", cur).unwrap();
    bad_pos.extend(InlineDecl::parse_single_property("position", "var(--p)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_pos, &facts, &inherited, None, &env);
    assert_eq!(s_bad.layout.position, PositionVal::Static);

    let mut ok_pos = InlineDecl::parse_single_property("--p", "relative", cur).unwrap();
    ok_pos.extend(InlineDecl::parse_single_property("position", "var(--p)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_pos, &facts, &inherited, None, &env);
    assert_eq!(s_ok.layout.position, PositionVal::Relative);

    // 2. display: var(--d) — `inline` 拒绝、`flex` 生效
    let mut bad_disp = InlineDecl::parse_single_property("--d", "inline", cur).unwrap();
    bad_disp.extend(InlineDecl::parse_single_property("display", "var(--d)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_disp, &facts, &inherited, None, &env);
    assert_ne!(s_bad.layout.display, DisplayVal::Flex);

    let mut ok_disp = InlineDecl::parse_single_property("--d", "flex", cur).unwrap();
    ok_disp.extend(InlineDecl::parse_single_property("display", "var(--d)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_disp, &facts, &inherited, None, &env);
    assert_eq!(s_ok.layout.display, DisplayVal::Flex);

    // 3. order: var(--n) — `1.0` 浮点词素拒绝、`3` 严格整数生效
    let mut bad_order = InlineDecl::parse_single_property("--n", "1.0", cur).unwrap();
    bad_order.extend(InlineDecl::parse_single_property("order", "var(--n)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_order, &facts, &inherited, None, &env);
    assert_eq!(s_bad.layout.order, 0);

    let mut ok_order = InlineDecl::parse_single_property("--n", "3", cur).unwrap();
    ok_order.extend(InlineDecl::parse_single_property("order", "var(--n)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_order, &facts, &inherited, None, &env);
    assert_eq!(s_ok.layout.order, 3);

    // 4. transform: var(--t) — 3D `rotate3d(...)` 拒绝、`translateX(12px)` 生效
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

    // 5. color: var(--c) — 废弃系统色 `ActiveBorder` 拒绝、标准十六进制色生效
    let mut bad_col = InlineDecl::parse_single_property("--c", "ActiveBorder", cur).unwrap();
    bad_col.extend(InlineDecl::parse_single_property("color", "var(--c)", cur).unwrap());
    let s_bad = resolve_inline_decls(&bad_col, &facts, &inherited, None, &env);
    assert_eq!(s_bad.text.color, inherited.color);

    let mut ok_col = InlineDecl::parse_single_property("--c", "#112233", cur).unwrap();
    ok_col.extend(InlineDecl::parse_single_property("color", "var(--c)", cur).unwrap());
    let s_ok = resolve_inline_decls(&ok_col, &facts, &inherited, None, &env);
    assert_eq!(s_ok.text.color, ColorRgba([0x11, 0x22, 0x33, 0xff]));

    // 6. width: var(--w) — `10cqw` 在 CURRENT 下拒绝、`48px` 生效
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

    // 7. border shorthand: var(--b) — 废弃系统色拒绝、标准十六进制色生效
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
fn static_ir_hardening_blocks_dag_byte_oom_bombs_across_all_tables() {
    // 1. 16 MiB 叶子在 SpaceList 中复用 1,024 次：节点数仅 1,026，但子树字节达 16 GiB，必须先于克隆拒绝且零池污染
    const LEAF_SENTINEL: &str = "--p3b-dag-byte-bomb-sentinel-a";
    assert!(CustomPropId::lookup_existing(LEAF_SENTINEL).is_none());
    let big_str = "a".repeat(16 * 1024 * 1024);
    let repeat_ids = vec![0u32; 1_024];
    let vals = [StaticVal::Str(0), StaticVal::SpaceList(0, 1_024)];
    let pool = [StaticPoolEntry::Css {
        val: 1,
        raw: NONE_U32,
    }];
    let decls = [
        StaticDecl {
            prop: StaticPropId::Custom(0),
            val: StaticDeclVal::Empty,
            important: false,
        },
        StaticDecl {
            prop: StaticPropId::Std(StandardProperty::FontFamily),
            val: StaticDeclVal::Complex(0),
            important: false,
        },
    ];
    let leaf_bomb = StaticInlineView {
        required_caps: 0,
        strings: &[big_str.as_str(), LEAF_SENTINEL],
        f64s: &[],
        u32s: &repeat_ids,
        calc_nodes: &[],
        val_nodes: &vals,
        pool_entries: &pool,
        custom_props: &[1],
        decls: &decls,
    };
    assert!(
        hydrate_static_inline_view(&leaf_bomb).is_err(),
        "16 MiB leaf cloned 1,024x must trip subtree byte budget before allocation"
    );
    assert!(
        CustomPropId::lookup_existing(LEAF_SENTINEL).is_none(),
        "rejected byte-bomb must not pollute global PROP_INTERNER"
    );

    // 2. 15 层二元 DAG 复用 64 KiB 字符串（2^15 × 64 KiB = 2 GiB，节点数仅 65,535 < 65,536）
    let chunk_64k = "b".repeat(64 * 1024);
    let mut bin_vals = Vec::with_capacity(16);
    let mut bin_u32s = Vec::with_capacity(30);
    bin_vals.push(StaticVal::Str(1));
    for level in 0u32..15 {
        let start = bin_u32s.len() as u32;
        bin_u32s.push(level);
        bin_u32s.push(level);
        bin_vals.push(StaticVal::Func(0, start, 2));
    }
    let bin_pool = [StaticPoolEntry::Css {
        val: 15,
        raw: NONE_U32,
    }];
    let bin_decls = [StaticDecl {
        prop: StaticPropId::Std(StandardProperty::FontFamily),
        val: StaticDeclVal::Complex(0),
        important: false,
    }];
    let bin_bomb = StaticInlineView {
        required_caps: 0,
        strings: &["fn", chunk_64k.as_str()],
        f64s: &[],
        u32s: &bin_u32s,
        calc_nodes: &[],
        val_nodes: &bin_vals,
        pool_entries: &bin_pool,
        custom_props: &[],
        decls: &bin_decls,
    };
    assert!(
        hydrate_static_inline_view(&bin_bomb).is_err(),
        "15-level binary DAG over 64 KiB string must trip byte budget before OOM"
    );

    // 3. 选择器 DAG 字节炸弹（2 MiB 类名经 8 层 :is(...) 二元复用到 512 MiB）
    let big_cls = "c".repeat(2 * 1024 * 1024);
    let mut sel_nodes = vec![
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
    ];
    let mut sel_u32s = vec![0u32];
    let mut last_complex = 2u32;
    for _ in 0..8 {
        let pair_start = sel_u32s.len() as u32;
        sel_u32s.push(last_complex);
        sel_u32s.push(last_complex);
        let is_idx = sel_nodes.len() as u32;
        sel_nodes.push(StaticSelNode::Is(pair_start, 2));
        let sim_start = sel_u32s.len() as u32;
        sel_u32s.push(is_idx);
        let comp_idx = sel_nodes.len() as u32;
        sel_nodes.push(StaticSelNode::Compound {
            element: None,
            simples_start: sim_start,
            simples_len: 1,
            pseudo_element: None,
        });
        let cx_idx = sel_nodes.len() as u32;
        sel_nodes.push(StaticSelNode::Complex {
            head: comp_idx,
            tail_start: 0,
            tail_len: 0,
        });
        last_complex = cx_idx;
    }
    let list_start = sel_u32s.len() as u32;
    sel_u32s.push(last_complex);
    let list_idx = sel_nodes.len() as u32;
    sel_nodes.push(StaticSelNode::List(list_start, 1));
    let sel_rules = [StaticRule {
        sel_list: list_idx,
        cond_start: 0,
        cond_len: 0,
        decl_start: 0,
        decl_len: 0,
        label: NONE_U32,
        match_subject_directly: false,
    }];
    let sel_bomb = StaticSheetView {
        required_caps: 0,
        strings: &[big_cls.as_str()],
        f64s: &[],
        u32s: &sel_u32s,
        calc_nodes: &[],
        val_nodes: &[],
        pool_entries: &[],
        custom_props: &[],
        decls: &[],
        sel_nodes: &sel_nodes,
        media_nodes: &[],
        container_nodes: &[],
        conditions: &[],
        syntax_nodes: &[],
        rules: &sel_rules,
        properties: &[],
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(
        hydrate_static_sheet_view(&sel_bomb, SelectorCheckMode::Strict).is_err(),
        "selector DAG byte bomb must trip byte budget"
    );

    // 4. @media 与 @container 2× 叶子副本 DAG 字节炸弹
    let mut media_nodes = vec![StaticMediaNode::Width(StaticRangeOp::Ge, 0)];
    let mut media_u32s = Vec::new();
    for level in 0u32..16 {
        let start = media_u32s.len() as u32;
        media_u32s.push(level);
        media_u32s.push(level);
        media_nodes.push(StaticMediaNode::And(start, 2));
    }
    let media_vals = [StaticVal::Dim(0, StaticUnit::Px)];
    let media_bomb = StaticSheetView {
        required_caps: 0,
        strings: &[],
        f64s: &[320.0],
        u32s: &media_u32s,
        calc_nodes: &[],
        val_nodes: &media_vals,
        pool_entries: &[],
        custom_props: &[],
        decls: &[],
        sel_nodes: &[],
        media_nodes: &media_nodes,
        container_nodes: &[],
        conditions: &[],
        syntax_nodes: &[],
        rules: &[],
        properties: &[],
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(hydrate_static_sheet_view(&media_bomb, SelectorCheckMode::Strict).is_err());

    let mut cont_nodes = vec![StaticContainerNode::InlineSize(StaticRangeOp::Ge, 0)];
    let mut cont_u32s = Vec::new();
    for level in 0u32..16 {
        let start = cont_u32s.len() as u32;
        cont_u32s.push(level);
        cont_u32s.push(level);
        cont_nodes.push(StaticContainerNode::And(start, 2));
    }
    let cont_bomb = StaticSheetView {
        container_nodes: &cont_nodes,
        media_nodes: &[],
        u32s: &cont_u32s,
        ..media_bomb
    };
    assert!(hydrate_static_sheet_view(&cont_bomb, SelectorCheckMode::Strict).is_err());

    // 5. @property syntax Union 大 Ident 字节炸弹
    let big_ident = "x".repeat(4000);
    let syn_u32s = vec![0u32; 20_000];
    let syn_nodes = [
        StaticSyntaxNode::Ident(0),
        StaticSyntaxNode::Union(0, 20_000),
    ];
    let syn_bomb = StaticSheetView {
        strings: &[big_ident.as_str()],
        f64s: &[],
        u32s: &syn_u32s,
        val_nodes: &[],
        media_nodes: &[],
        syntax_nodes: &syn_nodes,
        ..media_bomb
    };
    assert!(hydrate_static_sheet_view(&syn_bomb, SelectorCheckMode::Strict).is_err());

    // 6. 顶层未引用 70,000 条 decls 超过 MAX_HYDRATED_TREE_NODES 立即拒绝
    let huge_decls = vec![
        StaticDecl {
            prop: StaticPropId::Std(StandardProperty::Opacity),
            val: StaticDeclVal::Num(1.0_f32.to_bits()),
            important: false,
        };
        70_000
    ];
    let decls_cap_bomb = StaticSheetView {
        f64s: &[],
        u32s: &[],
        val_nodes: &[],
        media_nodes: &[],
        decls: &huge_decls,
        ..media_bomb
    };
    assert!(hydrate_static_sheet_view(&decls_cap_bomb, SelectorCheckMode::Strict).is_err());
}

#[test]
fn static_ir_hardening_blocks_all_raw_vs_ast_forgery_and_caps_bypass_vectors() {
    // 1. StaticVal::Var 与 StaticCalc::Var 的 fallback / fallback_raw 伪造与单边缺失
    let var_mismatch_vals = [StaticVal::Dim(0, StaticUnit::Px), StaticVal::Var(0, 0, 1)];
    let var_mismatch_pool = [StaticPoolEntry::Css { val: 1, raw: 2 }];
    let var_mismatch_decls = [StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Width),
        val: StaticDeclVal::Var(0),
        important: false,
    }];
    let forged_var_fb = StaticInlineView {
        required_caps: 0,
        strings: &["--x", "99px", "var(--x, 10px)"],
        f64s: &[10.0],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &var_mismatch_vals,
        pool_entries: &var_mismatch_pool,
        custom_props: &[],
        decls: &var_mismatch_decls,
    };
    assert!(
        hydrate_static_inline_view(&forged_var_fb).is_err(),
        "mismatched var() fallback_raw vs fallback AST must be rejected"
    );

    // 单边 fb == NONE_U32 但 fb_raw != NONE_U32
    let var_half_vals = [StaticVal::Var(0, NONE_U32, 1)];
    let var_half_pool = [StaticPoolEntry::Css { val: 0, raw: 2 }];
    let forged_var_half = StaticInlineView {
        strings: &["--x", "10px", "var(--x)"],
        val_nodes: &var_half_vals,
        pool_entries: &var_half_pool,
        ..forged_var_fb
    };
    assert!(hydrate_static_inline_view(&forged_var_half).is_err());

    // StaticCalc::Var 伪造 fallback_raw
    let calc_vals = [StaticVal::Dim(0, StaticUnit::Px), StaticVal::Calc(0)];
    let calc_nodes = [StaticCalc::Var(0, 0, 1)];
    let calc_pool = [StaticPoolEntry::Css { val: 1, raw: 2 }];
    let calc_decls = [StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Width),
        val: StaticDeclVal::Calc(0),
        important: false,
    }];
    let forged_calc_var = StaticInlineView {
        strings: &["--x", "99px", "calc(var(--x, 10px))"],
        f64s: &[10.0],
        calc_nodes: &calc_nodes,
        val_nodes: &calc_vals,
        pool_entries: &calc_pool,
        decls: &calc_decls,
        ..forged_var_fb
    };
    assert!(hydrate_static_inline_view(&forged_calc_var).is_err());

    // 正例对照：合法 `var(--x, 10px)`（`fallback_raw` 含逗号后规范前导空格 `" 10px"`）
    let ok_var_vals = [StaticVal::Dim(0, StaticUnit::Px), StaticVal::Var(0, 0, 1)];
    let ok_var_pool = [StaticPoolEntry::Css { val: 1, raw: 2 }];
    let ok_var = StaticInlineView {
        strings: &["--x", " 10px", "var(--x, 10px)"],
        f64s: &[10.0],
        calc_nodes: &[],
        val_nodes: &ok_var_vals,
        pool_entries: &ok_var_pool,
        decls: &var_mismatch_decls,
        ..forged_var_fb
    };
    assert!(hydrate_static_inline_view(&ok_var).is_ok());

    // 2. StaticPoolEntry::Css 伪造 raw="linear-gradient(red, blue)" 配 ColorHex（企图绕过 required_caps）
    const CSS_FORGE_SENTINEL: &str = "--p3b-css-forge-sentinel";
    let css_forge_vals = [StaticVal::ColorHex([255, 0, 0, 255])];
    let css_forge_pool = [StaticPoolEntry::Css { val: 0, raw: 0 }];
    let css_forge_decls = [
        StaticDecl {
            prop: StaticPropId::Custom(0),
            val: StaticDeclVal::Empty,
            important: false,
        },
        StaticDecl {
            prop: StaticPropId::Std(StandardProperty::BackgroundImage),
            val: StaticDeclVal::Complex(0),
            important: false,
        },
    ];
    let forged_css_entry = StaticInlineView {
        required_caps: 0,
        strings: &["linear-gradient(red, blue)", CSS_FORGE_SENTINEL],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &css_forge_vals,
        pool_entries: &css_forge_pool,
        custom_props: &[1],
        decls: &css_forge_decls,
    };
    assert!(hydrate_static_inline_view(&forged_css_entry).is_err());
    assert!(CustomPropId::lookup_existing(CSS_FORGE_SENTINEL).is_none());

    // 3. StaticPoolEntry::Custom 伪造 raw/author 与 val 不一致（企图隐藏 attr() 绕过 CSS_ATTR）
    const CUST_FORGE_SENTINEL: &str = "--p3b-cust-forge-sentinel";
    let cust_forge_vals = [StaticVal::Ident(1)];
    let cust_forge_pool = [StaticPoolEntry::Custom {
        val: 0,
        raw: 2,
        author: 2,
    }];
    let cust_forge_decls = [StaticDecl {
        prop: StaticPropId::Custom(0),
        val: StaticDeclVal::CustomRaw(0),
        important: false,
    }];
    let forged_cust = StaticInlineView {
        required_caps: 0,
        strings: &[CUST_FORGE_SENTINEL, "safe", "attr(data-x)"],
        f64s: &[],
        u32s: &[],
        calc_nodes: &[],
        val_nodes: &cust_forge_vals,
        pool_entries: &cust_forge_pool,
        custom_props: &[0],
        decls: &cust_forge_decls,
    };
    assert!(hydrate_static_inline_view(&forged_cust).is_err());
    assert!(CustomPropId::lookup_existing(CUST_FORGE_SENTINEL).is_none());

    // 4. @property 通用语法含 CSS 转义渐变 `linear-grad\69 ent(red, blue)` 伪造 required_caps=0 必须拒绝，
    // 补上 GRADIENTS 位后必须通过（验证彻底消除 `.contains("gradient(")` 字符串漏洞）
    const PROP_ESC_SENTINEL: &str = "--p3b-prop-esc-grad";
    let univ_syn = [StaticSyntaxNode::Universal];
    let esc_props = [StaticPropRule {
        custom_idx: 0,
        syntax: 0,
        inherits: false,
        initial_raw: 1,
        cond_start: 0,
        cond_len: 0,
    }];
    let bad_esc_prop = StaticSheetView {
        required_caps: 0,
        strings: &[PROP_ESC_SENTINEL, r"linear-grad\69 ent(red, blue)"],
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
        properties: &esc_props,
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    assert!(
        hydrate_static_sheet_view(&bad_esc_prop, SelectorCheckMode::Strict).is_err(),
        "CSS-escaped linear-gradient in @property initial-value with required_caps=0 must be rejected"
    );
    assert!(CustomPropId::lookup_existing(PROP_ESC_SENTINEL).is_none());
    let ok_esc_prop = StaticSheetView {
        required_caps: CapabilityFlags::GRADIENTS.bits(),
        ..bad_esc_prop
    };
    assert!(hydrate_static_sheet_view(&ok_esc_prop, SelectorCheckMode::Strict).is_ok());
    assert!(CustomPropId::lookup_existing(PROP_ESC_SENTINEL).is_some());

    // 5. StaticThemeDefault 重复 custom_idx 或非法 `<declaration-value>` 必须拒绝
    let dup_tds = [
        StaticThemeDefault {
            custom_idx: 0,
            raw: 1,
        },
        StaticThemeDefault {
            custom_idx: 0,
            raw: 1,
        },
    ];
    let bad_dup_td = StaticSheetView {
        required_caps: 0,
        strings: &["--p3b-dup-td", "12px"],
        syntax_nodes: &[],
        properties: &[],
        theme_defaults: &dup_tds,
        ..bad_esc_prop
    };
    assert!(hydrate_static_sheet_view(&bad_dup_td, SelectorCheckMode::Strict).is_err());

    let bad_syntax_tds = [StaticThemeDefault {
        custom_idx: 0,
        raw: 1,
    }];
    let bad_syn_td = StaticSheetView {
        strings: &["--p3b-bad-td", "12px; color: red"],
        theme_defaults: &bad_syntax_tds,
        ..bad_dup_td
    };
    assert!(hydrate_static_sheet_view(&bad_syn_td, SelectorCheckMode::Strict).is_err());

    // 6. 其余结构约束：ColorMix 非极坐标带 hue_method、@keyframes 含 !important、`<length>` 含 `1em`、空 Compound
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
        u32s: &[0],
        custom_props: &[],
        decls: &kf_decls,
        syntax_nodes: &[],
        properties: &[],
        kf_stops: &kf_stops,
        keyframes: &kfs,
        theme_defaults: &[],
        ..bad_esc_prop
    };
    assert!(hydrate_static_sheet_view(&bad_kf_imp, SelectorCheckMode::Strict).is_err());

    let len_syn = [StaticSyntaxNode::Length];
    let em_props = [StaticPropRule {
        custom_idx: 0,
        syntax: 0,
        inherits: false,
        initial_raw: 1,
        cond_start: 0,
        cond_len: 0,
    }];
    let bad_em_prop = StaticSheetView {
        required_caps: 0,
        strings: &["--p3b-bad-em", "1em"],
        syntax_nodes: &len_syn,
        properties: &em_props,
        ..bad_dup_td
    };
    assert!(hydrate_static_sheet_view(&bad_em_prop, SelectorCheckMode::Strict).is_err());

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
        u32s: &[1],
        custom_props: &[],
        sel_nodes: &empty_sels,
        rules: &empty_rules,
        syntax_nodes: &[],
        properties: &[],
        theme_defaults: &[],
        ..bad_esc_prop
    };
    assert!(hydrate_static_sheet_view(&bad_empty_compound, SelectorCheckMode::Strict).is_err());
}

#[test]
fn default_mode_full_w3c_var_color_calc_deferred_property_revert_layer_and_decl_syntax() {
    let cur = CapabilityMatrix::CURRENT;
    let env = Environment::new();
    let root_facts = Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
    let root_inherited = Inherited::root(&env);

    // 1. var() 后置复合颜色与多记号 calc(var(--expr)) 全部真实求值（非 IACVT）
    let mut rgb_decls = InlineDecl::parse_single_property("--rgb", "255 0 128", cur).unwrap();
    rgb_decls
        .extend(InlineDecl::parse_single_property("color", "rgb(var(--rgb) / 50%)", cur).unwrap());
    let s_rgb = resolve_inline_decls(&rgb_decls, &root_facts, &root_inherited, None, &env);
    assert_eq!(s_rgb.text.color.0[0], 255);
    assert_eq!(s_rgb.text.color.0[1], 0);
    assert_eq!(s_rgb.text.color.0[2], 128);
    assert!((s_rgb.text.color.0[3] as i16 - 128).abs() <= 1);

    let mut hsl_decls =
        InlineDecl::parse_single_property("--primary", "120 100% 50%", cur).unwrap();
    hsl_decls
        .extend(InlineDecl::parse_single_property("color", "hsl(var(--primary))", cur).unwrap());
    let s_hsl = resolve_inline_decls(&hsl_decls, &root_facts, &root_inherited, None, &env);
    assert_eq!(s_hsl.text.color, ColorRgba([0, 255, 0, 255]));

    let mut oklch_decls = InlineDecl::parse_single_property("--lch", "0.6 0.15 240", cur).unwrap();
    oklch_decls
        .extend(InlineDecl::parse_single_property("color", "oklch(var(--lch))", cur).unwrap());
    let s_oklch = resolve_inline_decls(&oklch_decls, &root_facts, &root_inherited, None, &env);
    assert_ne!(s_oklch.text.color, root_inherited.color);

    let mut mix_stops = InlineDecl::parse_single_property("--stops", "red 50%, blue", cur).unwrap();
    mix_stops.extend(
        InlineDecl::parse_single_property("color", "color-mix(in oklab, var(--stops))", cur)
            .unwrap(),
    );
    let s_mix1 = resolve_inline_decls(&mix_stops, &root_facts, &root_inherited, None, &env);
    assert_ne!(s_mix1.text.color, root_inherited.color);

    let mut mix_space = InlineDecl::parse_single_property("--space", "oklab", cur).unwrap();
    mix_space.extend(
        InlineDecl::parse_single_property("color", "color-mix(in var(--space), red, blue)", cur)
            .unwrap(),
    );
    let s_mix2 = resolve_inline_decls(&mix_space, &root_facts, &root_inherited, None, &env);
    assert_eq!(s_mix1.text.color, s_mix2.text.color);

    let mut calc_decls = InlineDecl::parse_single_property("--expr", "10px + 20px", cur).unwrap();
    calc_decls
        .extend(InlineDecl::parse_single_property("width", "calc(var(--expr))", cur).unwrap());
    let s_calc = resolve_inline_decls(&calc_decls, &root_facts, &root_inherited, None, &env);
    assert_eq!(
        s_calc.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(30.0)))
    );

    // 2. Pass 5 延迟 @property（2em 依赖本元素 font-size + 下游 --b: var(--a) 传播 + text_scale=2.0 不重复缩放）
    let mut reg_sheet_decls = InlineDecl::parse_single_property("font-size", "20px", cur).unwrap();
    reg_sheet_decls.extend(InlineDecl::parse_single_property("--p3b-em-a", "2em", cur).unwrap());
    reg_sheet_decls
        .extend(InlineDecl::parse_single_property("--p3b-em-b", "var(--p3b-em-a)", cur).unwrap());
    reg_sheet_decls
        .extend(InlineDecl::parse_single_property("width", "var(--p3b-em-b)", cur).unwrap());
    let prop_em_syn = [StaticSyntaxNode::Length];
    let prop_em_rules = [StaticPropRule {
        custom_idx: 0,
        syntax: 0,
        inherits: true,
        initial_raw: 1,
        cond_start: 0,
        cond_len: 0,
    }];
    let prop_sheet_view = StaticSheetView {
        required_caps: 0,
        strings: &["--p3b-em-a", "0px"],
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
        syntax_nodes: &prop_em_syn,
        rules: &[],
        properties: &prop_em_rules,
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    let prop_sheet =
        hydrate_static_sheet_view(&prop_sheet_view, SelectorCheckMode::Strict).unwrap();
    let scaled_env = Environment {
        text_scale: super::types::FixedFactor::from_f64(2.0),
        ..Environment::new()
    };
    let scaled_inherited = Inherited::root(&scaled_env);
    let s_em = Resolve::resolve_layers(
        &StyleLayers {
            base: &[],
            components: &[&prop_sheet],
            utilities: &[],
            inline: &reg_sheet_decls,
        },
        &root_facts,
        &scaled_inherited,
        None,
        &scaled_env,
    )
    .expect("resolve deferred @property with text_scale=2.0");
    // 缩放后 `font-size = 20px * 2.0 = 40px`，`width: var(--p3b-em-b)` (`2em`) 得 80px；
    // 子节点 `font-size: var(--p3b-em-b)` 走 `font_size_custom_unscaled` 轨道（未缩放 40px × text_scale 2.0 = 80px），
    // 绝不重复缩放至 160px！
    assert_eq!(
        s_em.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(80.0)))
    );
    let child_fs_decls =
        InlineDecl::parse_single_property("font-size", "var(--p3b-em-b)", cur).unwrap();
    let child_inherited = Inherited::from_parent(&s_em);
    let child_facts = Facts::standalone(NodeFacts::new("view"));
    let s_child_fs = Resolve::resolve_layers(
        &StyleLayers {
            base: &[],
            components: &[&prop_sheet],
            utilities: &[],
            inline: &child_fs_decls,
        },
        &child_facts,
        &child_inherited,
        Some(&s_em),
        &scaled_env,
    )
    .expect("resolve child font-size from deferred @property under text_scale=2.0");
    assert_eq!(
        s_child_fs.text.font_size,
        FixedPx::from_f64_px(80.0),
        "child font-size from inherited em @property must not double-scale under text_scale=2.0"
    );

    // 3. Pass 5 延迟环断环：`font-size: var(--p3b-em-a)` 与 `--p3b-em-a: 2em` 必须断环并回退至 `initial-value`
    let mut cyc_fs =
        InlineDecl::parse_single_property("font-size", "var(--p3b-em-a)", cur).unwrap();
    cyc_fs.extend(InlineDecl::parse_single_property("--p3b-em-a", "2em", cur).unwrap());
    cyc_fs.extend(InlineDecl::parse_single_property("width", "var(--p3b-em-a)", cur).unwrap());
    let s_cyc = Resolve::resolve_layers(
        &StyleLayers {
            base: &[],
            components: &[&prop_sheet],
            utilities: &[],
            inline: &cyc_fs,
        },
        &root_facts,
        &root_inherited,
        None,
        &env,
    )
    .expect("resolve deferred font-size cycle");
    assert_eq!(
        s_cyc.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::ZERO))
    );

    // 4. `var()` 展开的 `revert-layer` 回退到低层作者声明（通过 StaticSheet components 层 + inline 层验证）
    let rev_inline =
        InlineDecl::parse_single_property("color", "var(--p3b-missing-rev, revert-layer)", cur)
            .unwrap();
    let base_sels = [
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
    let base_decls = [StaticDecl {
        prop: StaticPropId::Std(StandardProperty::Color),
        val: StaticDeclVal::Srgba([0x12, 0x34, 0x56, 0xff]),
        important: false,
    }];
    let base_rules = [StaticRule {
        sel_list: 3,
        cond_start: 0,
        cond_len: 0,
        decl_start: 0,
        decl_len: 1,
        label: NONE_U32,
        match_subject_directly: false,
    }];
    let base_sheet_view = StaticSheetView {
        strings: &["card"],
        u32s: &[0, 2],
        custom_props: &[],
        decls: &base_decls,
        sel_nodes: &base_sels,
        rules: &base_rules,
        syntax_nodes: &[],
        properties: &[],
        ..prop_sheet_view
    };
    let base_sheet =
        hydrate_static_sheet_view(&base_sheet_view, SelectorCheckMode::Strict).unwrap();
    let card_facts = Facts::standalone(
        NodeFacts::new("view")
            .with_class("card")
            .with_states(PseudoStateFlags::ROOT),
    );
    let s_rev = Resolve::resolve_layers(
        &StyleLayers {
            base: &[],
            components: &[&base_sheet],
            utilities: &[],
            inline: &rev_inline,
        },
        &card_facts,
        &root_inherited,
        None,
        &env,
    )
    .expect("resolve var()-expanded revert-layer");
    assert_eq!(
        s_rev.text.color,
        ColorRgba([0x12, 0x34, 0x56, 0xff]),
        "var()-expanded revert-layer must unwind inline origin to components layer color"
    );

    // 5. `<declaration-value>` 与 CSS Values 4 词法/语法在默认特性下的单一真值源等价：
    // CDO `<!--` 合法、相对色合法、`round()`/`abs()` 合法、`[line1]` 方括号块合法；
    // 畸形 `url()`、`url(foo bar)`、`attr(data-x type(<bogus>))` 拒绝！
    assert!(
        InlineDecl::parse_css("--cdo: <!--", cur).is_ok(),
        "CDO `<!--` is a valid single token in <declaration-value>"
    );
    assert!(InlineDecl::parse_single_property("--cdo", "<!--", cur).is_ok());
    assert!(
        InlineDecl::parse_single_property("color", "rgb(from red r g b / 50%)", cur).is_ok(),
        "CSS Color 5 relative color must parse in default mode"
    );
    let fc = CapabilityMatrix::FULL_CASCADE;
    let env_fc = Environment {
        capability: fc,
        ..Environment::new()
    };
    let round_decls =
        InlineDecl::parse_single_property("width", "round(nearest, 14px, 4px)", fc).unwrap();
    let s_round = resolve_inline_decls(&round_decls, &root_facts, &root_inherited, None, &env_fc);
    assert_eq!(
        s_round.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(16.0)))
    );
    let abs_decls = InlineDecl::parse_single_property("width", "abs(-12px)", fc).unwrap();
    let s_abs = resolve_inline_decls(&abs_decls, &root_facts, &root_inherited, None, &env_fc);
    assert_eq!(
        s_abs.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(12.0)))
    );
    assert!(
        InlineDecl::parse_single_property("grid-template-columns", "[line1] 100px [line2]", fc)
            .is_ok(),
        "BracketBlock grid line names must parse in default mode"
    );
    assert!(
        InlineDecl::parse_single_property("--bad-url", "url(foo bar)", cur).is_err(),
        "BadUrl must be rejected in custom property <declaration-value>"
    );
    assert!(
        InlineDecl::parse_single_property("--bad-attr", "attr(data-x type(<bogus>))", cur).is_err(),
        "malformed attr(type(<bogus>)) must be rejected"
    );
    assert!(
        InlineDecl::parse_single_property("background-image", "url()", cur).is_err(),
        "empty url() must be rejected"
    );
}

#[test]
fn theme_custom_var_recompute_non_inherited_property_cycles_and_attr_taint() {
    let cur = CapabilityMatrix::CURRENT;

    // 1. `Theme::set_custom_var("--radius", "20px")` 驱动 `--radius-sm` 重算为 12px，孤立节点可虚拟根继承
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
    );

    // 3. `dir="rtl"` 与 `direction: var(--missing)` IACVT
    let rtl_facts = Facts::standalone(NodeFacts::new("view").with_attr("dir", "rtl"));
    let s_rtl = resolve_inline_decls(&[], &rtl_facts, &root_inherited, None, &env);
    assert_eq!(s_rtl.props.direction, CascadeDirection::Rtl);

    let dir_iacvt =
        InlineDecl::parse_single_property("direction", "var(--nonexistent-dir-941)", cur).unwrap();
    let s_iacvt = resolve_inline_decls(&dir_iacvt, &rtl_facts, &root_inherited, None, &env);
    assert_eq!(s_iacvt.props.direction, CascadeDirection::Ltr);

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
    let empty_ephemeral = BTreeMap::new();

    let mut parent_raw = BTreeMap::new();
    parent_raw.insert(prop_id, vec![make_cand("--p3b-r2-noninh", "30px")]);
    let mut parent_res = CustomResolver::new(
        &prop_defs,
        &parent_raw,
        &empty_defaults,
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
    let mut child_res = CustomResolver::new(
        &prop_defs,
        &empty_raw,
        &empty_defaults,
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
    );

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
    let mut child_inherit_res = CustomResolver::new(
        &prop_defs,
        &child_inherit_raw,
        &empty_defaults,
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
    );

    // 5. 8 字形多环 SCC：`--a: var(--b, 10px); --b: var(--c) var(--a); --c: var(--b)`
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
    let mut cyc_res = CustomResolver::new(
        &empty_props,
        &cyc_raw,
        &empty_defaults,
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
        Some(&CustomPropValue::Valid("24px".to_owned()))
    );

    // 6. `attr()` 颜色求值与回退，以及 `attr()` 污点拦截 `url()` + 正例对照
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
    assert!(s_taint.paint.background_image.is_none());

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
    assert!(s_clean.paint.background_image.is_some());
}

#[test]
fn single_property_parsing_quoted_attr_caps_and_relative_color_ast_math() {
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

#[test]
fn shared_media_condition_across_many_properties_stays_deduplicated_in_viewport_deps() {
    // 20,000 条 `@property` 共享同一 1,024 叶子 `@media (width >= 320px)` 条件：
    // 若 `extract_sheet_viewport_media_deps` 未按 `Arc<RuleCondition>` 去重将放大为 40,960,000 份克隆（>2 GiB OOM）。
    let strings = ["--p3b-shared-media-prop"];
    let f64s = [320.0];
    let val_nodes = [StaticVal::Dim(0, StaticUnit::Px)];
    let syntax_nodes = [StaticSyntaxNode::Universal];
    let mut u32s = Vec::with_capacity(21);
    let mut media_nodes = Vec::with_capacity(13);
    media_nodes.push(StaticMediaNode::Width(StaticRangeOp::Ge, 0));
    for depth in 0..10u32 {
        let start = u32s.len() as u32;
        u32s.push(depth);
        u32s.push(depth);
        media_nodes.push(StaticMediaNode::And(start, 2));
    }
    media_nodes.push(StaticMediaNode::Query {
        negated: false,
        media_type: None,
        condition: 10,
    });
    let list_start = u32s.len() as u32;
    u32s.push(11);
    media_nodes.push(StaticMediaNode::List(list_start, 1));
    let conditions = [StaticCond::Media(12)];
    let properties: Vec<StaticPropRule> = (0..20_000)
        .map(|_| StaticPropRule {
            custom_idx: 0,
            syntax: 0,
            inherits: false,
            initial_raw: NONE_U32,
            cond_start: 0,
            cond_len: 1,
        })
        .collect();
    let view = StaticSheetView {
        required_caps: 0,
        strings: &strings,
        f64s: &f64s,
        u32s: &u32s,
        calc_nodes: &[],
        val_nodes: &val_nodes,
        pool_entries: &[],
        custom_props: &[0],
        decls: &[],
        sel_nodes: &[],
        media_nodes: &media_nodes,
        container_nodes: &[],
        conditions: &conditions,
        syntax_nodes: &syntax_nodes,
        rules: &[],
        properties: &properties,
        kf_stops: &[],
        keyframes: &[],
        hooks: &[],
        theme_defaults: &[],
    };
    let sheet = hydrate_static_sheet_view(&view, SelectorCheckMode::Strict)
        .expect("shared media condition across 20,000 properties must hydrate cleanly");
    assert_eq!(sheet.data.self_viewport_media.width_exprs.len(), 1024);
    assert_eq!(sheet.data.descendant_viewport_media.width_exprs.len(), 1024);
    assert!(sheet.data.self_viewport_media.affects_doc_rules);
}

#[cfg(feature = "runtime-css")]
#[test]
fn full_cascade_zcs1_theme_defaults_enforces_transient_tokenize_budget() {
    use super::CompiledSheet;
    use super::blob_decode::decode_compiled_sheet;
    use super::blob_encode::encode_compiled_sheet;

    let attr_bomb = format!("attr(x){}", "a ".repeat(32_764));
    assert!(attr_bomb.len() <= super::value::MAX_INTERNED_VALUE_BYTES);

    // 正例：常规 FULL_CASCADE 样式表携带 64 KiB `attr(...)` theme_default 可正常往返解码
    let small = CompiledSheet::parse_css(".ok { color: red; }", CapabilityMatrix::FULL_CASCADE)
        .expect("parse small")
        .with_theme_defaults(&[("--p3b-td-budget-ok", &attr_bomb)])
        .expect("attach small default");
    let small_blob = encode_compiled_sheet(&small);
    let small_dec = decode_compiled_sheet(&small_blob).expect("small FULL_CASCADE blob must pass");
    assert_eq!(small_dec.required_caps(), CapabilityFlags::CSS_ATTR);

    // 反例：累计解码字节逼近 64 MiB 上限时，FULL_CASCADE `theme_defaults` 的瞬时词法峰值必须被预算拦截
    let mut css = String::with_capacity(32 * 1024 * 1024);
    let payload_tail = "x".repeat(58_000);
    for i in 0..500usize {
        use std::fmt::Write as _;
        let _ = writeln!(css, ".b{i} {{ content: \"{i:04}{payload_tail}\"; }}");
    }
    let heavy = CompiledSheet::parse_css(&css, CapabilityMatrix::FULL_CASCADE)
        .expect("parse heavy FULL_CASCADE")
        .with_theme_defaults(&[("--p3b-td-budget-over", &attr_bomb)])
        .expect("attach heavy default");
    let heavy_blob = encode_compiled_sheet(&heavy);
    let err = decode_compiled_sheet(&heavy_blob)
        .expect_err("FULL_CASCADE ZCS1 theme_defaults exceeding 64 MiB transient budget must fail");
    assert!(err.to_string().contains("budget"));
}
