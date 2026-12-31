//! `ZCS1` / `ZCI1` 二进制载荷安全边界、深层 AST 迭代稳定性、堆预算防放大与解析器一致性回归测试。

use std::sync::Arc;

use super::super::blob_codec::{BLOB_ABI_HASH, BlobWriter, MAGIC_INLINE, MAGIC_SHEET};
use super::super::capability::CapabilityMatrix;
use super::super::computed::Inherited;
use super::super::facts::{ElementTree, Environment, Facts, NodeFacts};
use super::super::property::{CustomPropId, StandardProperty};
use super::super::sheet::{CompiledSheet, LoweredSheetBuilder, StyleLayers};
use super::super::value_helpers::{
    css_value_contains_attr, css_value_contains_var, serialize_css_value_raw,
};
use super::super::{InlineDecl, encode_compiled_sheet, encode_inline_decls};
use super::{decode_compiled_sheet, decode_inline_decls};
use crate::cascade::Resolve;

/// 构造包含 1 个哨兵自定义属性、1 个 CSS 池值（由 `write_val` 写入）与 1 条引用的 `ZCI1` 载荷。
pub(super) fn build_zci1_with_pool_value(
    sentinel_prop: &str,
    extra_strings: &[&str],
    checked_current: bool,
    std_prop: StandardProperty,
    value_tag: u8,
    write_val: impl FnOnce(&mut BlobWriter),
) -> Vec<u8> {
    let mut w = BlobWriter::new();
    w.write_bytes(&MAGIC_INLINE);
    w.write_u32(BLOB_ABI_HASH);
    w.write_u32(0);
    // String table: [0] = sentinel_prop, [1..] = extra_strings
    w.write_varint(1 + extra_strings.len());
    w.write_varint(sentinel_prop.len());
    w.write_bytes(sentinel_prop.as_bytes());
    for s in extra_strings {
        w.write_varint(s.len());
        w.write_bytes(s.as_bytes());
    }
    // Custom prop table: [0] -> string 0
    w.write_varint(1);
    w.write_varint(0);
    // Pool table: [0] = Css { raw: None, value }
    w.write_varint(1);
    w.write_u8(0); // kind = Css
    w.write_opt_varint(None); // raw = None
    write_val(&mut w);
    // Decls: 2 decls — [0] references sentinel custom prop (Value::Empty), [1] references pool[0]
    w.write_varint(2);
    // Decl 0: custom prop 0 = Empty
    w.write_bool(checked_current);
    w.write_u8(1 << 6); // is_custom = true
    w.write_varint(0);
    w.write_u8(0); // Value::Empty
    // Decl 1: standard prop = pool[0]
    w.write_bool(checked_current);
    w.write_u8(0); // standard
    w.write_u16(std_prop as u16);
    w.write_u8(value_tag);
    w.write_varint(0);
    w.into_bytes()
}

/// 构造携带 `MediaFeature::Other { name: "x", value: Some(<write_val>) }` 的 `ZCS1` 载荷，
/// 使 `read_css_value(..., validate_fallback_raw = true)` 直接校验内部 `var()` 规则而不受外层池 `raw` 遮蔽。
pub(super) fn build_zcs1_with_media_other_value(
    sentinel_prop: &str,
    extra_strings: &[&str],
    write_val: impl FnOnce(&mut BlobWriter),
) -> Vec<u8> {
    let mut strings = Vec::with_capacity(2 + extra_strings.len());
    strings.push("a");
    strings.push("x");
    strings.extend_from_slice(extra_strings);
    // String indices: 0 = sentinel_prop, 1 = "a", 2 = "x", 3.. = extra_strings
    build_zcs1_single_rule(
        false,
        sentinel_prop,
        &strings,
        |w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1); // .a
            w.write_bool(false);
            w.write_varint(0);
        },
        |w| {
            w.write_varint(1); // 1 condition
            w.write_u8(0); // Media
            w.write_varint(1); // 1 MediaQuery
            w.write_bool(false); // not negated
            w.write_u8(0); // MediaType::All
            w.write_bool(true); // has condition
            w.write_u8(0); // MediaCondition::Feature
            w.write_u8(17); // MediaFeature::Other
            w.write_varint(2); // name = "x"
            w.write_bool(true); // has value
            write_val(w);
        },
    )
}

/// 构造最小 `ZCS1` 载荷壳（含 1 个哨兵自定义属性用于验证失败零池污染）。
pub(super) fn build_zcs1_single_rule(
    checked_current: bool,
    sentinel_prop: &str,
    extra_strings: &[&str],
    write_selector: impl FnOnce(&mut BlobWriter),
    write_conditions: impl FnOnce(&mut BlobWriter),
) -> Vec<u8> {
    let mut w = BlobWriter::new();
    w.write_bytes(&MAGIC_SHEET);
    w.write_u32(BLOB_ABI_HASH);
    w.write_u8(u8::from(checked_current));
    w.write_u32(0);
    // String table: [0] = sentinel_prop, [1..] = extra_strings
    w.write_varint(1 + extra_strings.len());
    w.write_varint(sentinel_prop.len());
    w.write_bytes(sentinel_prop.as_bytes());
    for s in extra_strings {
        w.write_varint(s.len());
        w.write_bytes(s.as_bytes());
    }
    // Custom prop table: [0] -> string 0
    w.write_varint(1);
    w.write_varint(0);
    // Pool table: empty
    w.write_varint(0);
    // Rules: 1 rule referencing custom prop 0 so used_custom passes
    w.write_varint(1);
    w.write_u8(0); // flags: match_subject_directly = false
    w.write_opt_varint(None); // layer
    w.write_opt_varint(None); // label
    write_selector(&mut w);
    write_conditions(&mut w);
    // Decls: 1 decl (--sentinel: ;)
    w.write_varint(1);
    w.write_u8(1 << 6);
    w.write_varint(0);
    w.write_u8(0);
    // Properties, Keyframes, LayerOrder, Hooks, ThemeDefaults = 0
    for _ in 0..5 {
        w.write_varint(0);
    }
    w.into_bytes()
}

fn write_simple_class_selector(w: &mut BlobWriter, class_str_idx: usize) {
    w.write_varint(1); // selector list len = 1
    w.write_u8(0); // element = None
    w.write_varint(1); // simples len = 1
    w.write_u8(1); // Class
    w.write_varint(class_str_idx);
    w.write_bool(false); // pseudo_element = None
    w.write_varint(0); // tail len = 0
}

#[test]
fn forged_deep_css_value_and_calc_dos_rejected_with_zero_pool_pollution() {
    // 1. 69-deep ParenBlock
    let s1 = "--sec-deep-paren-69";
    let blob1 = build_zci1_with_pool_value(s1, &[], false, StandardProperty::Width, 13, |w| {
        for _ in 0..69 {
            w.write_u8(15); // ParenBlock
        }
        w.write_u8(4); // Number(1.0)
        w.write_f64(1.0);
    });
    assert!(decode_inline_decls(&blob1).is_err());
    assert!(CustomPropId::lookup_existing(s1).is_none());

    // 2. 69-deep Function
    let s2 = "--sec-deep-fn-69";
    let blob2 = build_zci1_with_pool_value(s2, &["f"], false, StandardProperty::Width, 13, |w| {
        for _ in 0..69 {
            w.write_u8(11); // Function
            w.write_varint(1); // "f"
            w.write_varint(1); // 1 arg
        }
        w.write_u8(4);
        w.write_f64(1.0);
    });
    assert!(decode_inline_decls(&blob2).is_err());
    assert!(CustomPropId::lookup_existing(s2).is_none());

    // 3. 69-deep ColorMix (even with checked_current = true)
    let s3 = "--sec-deep-colormix-69";
    let blob3 = build_zci1_with_pool_value(s3, &[], true, StandardProperty::Color, 13, |w| {
        for _ in 0..69 {
            w.write_u8(7); // Color
            w.write_u8(8); // ColorMix
            w.write_u8(0); // Srgb
            w.write_u8(0); // hue_method = None
        }
        w.write_u8(7); // Hex leaf
        w.write_u8(0);
        w.write_bytes(&[0, 0, 0, 255]);
        for _ in 0..69 {
            w.write_bool(false); // left pct = None
            w.write_u8(7); // right Hex
            w.write_u8(0);
            w.write_bytes(&[255, 255, 255, 255]);
            w.write_bool(false); // right pct = None
        }
    });
    assert!(decode_inline_decls(&blob3).is_err());
    assert!(CustomPropId::lookup_existing(s3).is_none());

    // 4. 69-deep CssVar
    let s4 = "--sec-deep-var-69";
    let blob4 = build_zci1_with_pool_value(
        s4,
        &["--x", "1px"],
        false,
        StandardProperty::Width,
        11,
        |w| {
            for _ in 0..69 {
                w.write_u8(8); // Var
                w.write_varint(1); // "--x"
                w.write_bool(true); // has fallback
            }
            w.write_u8(4);
            w.write_f64(1.0);
            for _ in 0..69 {
                w.write_opt_varint(Some(2)); // fallback_raw = "1px"
            }
        },
    );
    assert!(decode_inline_decls(&blob4).is_err());
    assert!(CustomPropId::lookup_existing(s4).is_none());

    // 5. 65-op CalcExpr::Add chain
    let s5 = "--sec-calc-ops-65";
    let blob5 = build_zci1_with_pool_value(s5, &[], true, StandardProperty::Width, 12, |w| {
        w.write_u8(9); // CssValue::Calc
        for _ in 0..65 {
            w.write_u8(7); // Add
        }
        w.write_u8(3); // Dimension 1px
        w.write_f64(1.0);
        w.write_u8(0); // Unit::Px
        for _ in 0..65 {
            w.write_u8(3);
            w.write_f64(1.0);
            w.write_u8(0);
        }
    });
    assert!(decode_inline_decls(&blob5).is_err());
    assert!(CustomPropId::lookup_existing(s5).is_none());

    // 6. 129-deep CalcExpr::Neg chain
    let s6 = "--sec-calc-neg-129";
    let blob6 = build_zci1_with_pool_value(s6, &[], true, StandardProperty::Width, 12, |w| {
        w.write_u8(9); // CssValue::Calc
        for _ in 0..129 {
            w.write_u8(6); // Neg
        }
        w.write_u8(3);
        w.write_f64(1.0);
        w.write_u8(0);
    });
    assert!(decode_inline_decls(&blob6).is_err());
    assert!(CustomPropId::lookup_existing(s6).is_none());

    // 7. Nested List(Comma) inside List(Comma) & List(Space) inside List(Space) with n = 2 (isolates nested-list guard)
    let s7_comma = "--sec-list-chain-comma";
    let blob7_comma =
        build_zci1_with_pool_value(s7_comma, &[], false, StandardProperty::Width, 13, |w| {
            w.write_u8(12); // outer List(Comma, 2)
            w.write_u8(1); // Comma
            w.write_varint(2);
            w.write_u8(12); // nested List(Comma, 2) -> forbidden!
            w.write_u8(1); // Comma
            w.write_varint(2);
            w.write_u8(4);
            w.write_f64(1.0);
            w.write_u8(4);
            w.write_f64(2.0);
            w.write_u8(4);
            w.write_f64(3.0);
        });
    let err7_comma = decode_inline_decls(&blob7_comma).unwrap_err();
    assert!(
        err7_comma.to_string().contains("nested CssValue::List"),
        "expected nested CssValue::List error, got {err7_comma}"
    );
    assert!(CustomPropId::lookup_existing(s7_comma).is_none());

    let s7_space = "--sec-list-chain-space";
    let blob7_space =
        build_zci1_with_pool_value(s7_space, &[], false, StandardProperty::Width, 13, |w| {
            w.write_u8(12); // outer List(Space, 2)
            w.write_u8(0); // Space
            w.write_varint(2);
            w.write_u8(12); // nested List(Space, 2) -> forbidden!
            w.write_u8(0); // Space
            w.write_varint(2);
            w.write_u8(4);
            w.write_f64(1.0);
            w.write_u8(4);
            w.write_f64(2.0);
            w.write_u8(4);
            w.write_f64(3.0);
        });
    let err7_space = decode_inline_decls(&blob7_space).unwrap_err();
    assert!(
        err7_space.to_string().contains("nested CssValue::List"),
        "expected nested CssValue::List error, got {err7_space}"
    );
    assert!(CustomPropId::lookup_existing(s7_space).is_none());

    // 7b. Single-item CssValue::List (n = 1) hits arity guard directly
    let s7_one = "--sec-list-arity-one";
    let blob7_one =
        build_zci1_with_pool_value(s7_one, &[], false, StandardProperty::Width, 13, |w| {
            w.write_u8(12); // List(Comma, 1)
            w.write_u8(1);
            w.write_varint(1);
            w.write_u8(4);
            w.write_f64(1.0);
        });
    let err7_one = decode_inline_decls(&blob7_one).unwrap_err();
    assert!(
        err7_one.to_string().contains("at least two items"),
        "expected list arity error, got {err7_one}"
    );
    assert!(CustomPropId::lookup_existing(s7_one).is_none());
}

#[test]
fn valid_deep_calc_and_clamp_none_boundaries_roundtrip_cleanly() {
    // 1. 64-op mixed Add/Sub/Mul/Div calc(): 5*(4) + 5*(2) + 34 = 64 ops
    let mut calc64 = "1px".to_owned();
    for i in 0..10 {
        calc64.push_str(match i % 2 {
            0 => " + 2px * 1 - 1px / 1",
            _ => " + 1px + 1px",
        });
    }
    for _ in 0..34 {
        calc64.push_str(" + 1px");
    }
    let css_calc = format!("width: calc({calc64})");
    let decls = InlineDecl::parse_css(&css_calc, CapabilityMatrix::CURRENT)
        .expect("64-op mixed calc parses in CURRENT");
    let blob = encode_inline_decls(&decls);
    let decoded = decode_inline_decls(&blob).expect("64-op mixed calc decodes");
    assert_eq!(decoded, decls);
    let css_val = decoded[0].decl().value.to_css_value_cow();
    assert!(!css_value_contains_var(&css_val));
    assert!(!css_value_contains_attr(&css_val));
    let raw = serialize_css_value_raw(&css_val);
    assert!(raw.starts_with("calc("));

    // 2. 40 nested clamp(none, ..., 100px) desugaring to 40 nested CalcExpr::Min (40 ops <= 64)
    let mut clamp_expr = "10px".to_owned();
    for _ in 0..40 {
        clamp_expr = format!("clamp(none, {clamp_expr}, 100px)");
    }
    let css_clamp = format!("width: {clamp_expr}");
    let decls_clamp = InlineDecl::parse_css(&css_clamp, CapabilityMatrix::CURRENT)
        .expect("40 nested clamp(none, ..) parses");
    let blob_clamp = encode_inline_decls(&decls_clamp);
    let decoded_clamp =
        decode_inline_decls(&blob_clamp).expect("40 nested clamp(none, ..) decodes");
    assert_eq!(decoded_clamp, decls_clamp);

    // 3. 16-level interleaved calc(var(--v, ...) + 1px * 50)
    let mut nested = "1px".to_owned();
    let add50 = " + 1px".repeat(50);
    for i in 0..16 {
        nested = format!("calc(var(--sec-cv-{i}, {nested}){add50})");
    }
    let css_nested = format!("width: {nested}");
    let decls_nested = InlineDecl::parse_css(&css_nested, CapabilityMatrix::CURRENT)
        .expect("16-level interleaved calc(var(...)) parses");
    let blob_nested = encode_inline_decls(&decls_nested);
    let decoded_nested = decode_inline_decls(&blob_nested).expect("16-level interleaved decodes");
    assert_eq!(decoded_nested, decls_nested);
}

#[test]
fn valid_deep_full_cascade_css_nesting_selectors_roundtrip_and_resolve_identically() {
    // 16 nested blocks × 28-deep `:is(...:is(&)...)` => ~460 nested `:is(...)` levels (< 2048 nodes)
    // plus a child combinator `> .leaf` to exercise relation.rs, sheet_descendant.rs, deps.rs, and matcher.rs.
    let mut outer = ".root".to_owned();
    for _ in 0..28 {
        outer = format!(":is({outer})");
    }
    let mut inner_step = "&".to_owned();
    for _ in 0..28 {
        inner_step = format!(":is({inner_step})");
    }
    let mut css = format!("{outer} {{ ");
    for _ in 0..15 {
        css.push_str(&inner_step);
        css.push_str(" { ");
    }
    css.push_str("& > .leaf { padding-top: 17px; }");
    for _ in 0..16 {
        css.push_str(" }");
    }

    let original = CompiledSheet::parse_css(&css, CapabilityMatrix::FULL_CASCADE)
        .expect("deep FULL_CASCADE nested stylesheet must parse");
    let blob = encode_compiled_sheet(&original);
    let decoded = decode_compiled_sheet(&blob)
        .expect("deep FULL_CASCADE nested stylesheet must round-trip through ZCS1");
    assert_eq!(encode_compiled_sheet(&decoded), blob);

    let mut tree = ElementTree::new();
    let root_id = tree
        .add_node(None, NodeFacts::new("div").with_class("root"))
        .expect("add root");
    let leaf_id = tree
        .add_node(Some(root_id), NodeFacts::new("div").with_class("leaf"))
        .expect("add leaf");
    let other_id = tree
        .add_node(Some(root_id), NodeFacts::new("div").with_class("other"))
        .expect("add other");
    let tree = Arc::new(tree);
    let env = Environment::full_cascade();
    let inherited = Inherited::root(&env);

    let layers_orig = StyleLayers {
        components: &[&original],
        ..StyleLayers::EMPTY
    };
    let layers_dec = StyleLayers {
        components: &[&decoded],
        ..StyleLayers::EMPTY
    };

    let r_orig = Resolve::resolve_layers_with_trace(
        &layers_orig,
        &Facts::in_tree(Arc::clone(&tree), leaf_id),
        &inherited,
        None,
        &env,
    )
    .expect("resolve original deep nested selector");
    let r_dec = Resolve::resolve_layers_with_trace(
        &layers_dec,
        &Facts::in_tree(Arc::clone(&tree), leaf_id),
        &inherited,
        None,
        &env,
    )
    .expect("resolve decoded deep nested selector");
    assert_eq!(r_orig.computed_value("padding-top"), "17px");
    assert_eq!(r_dec.computed_value("padding-top"), "17px");
    assert_eq!(r_dec.style, r_orig.style);

    let r_other = Resolve::resolve_layers_with_trace(
        &layers_dec,
        &Facts::in_tree(Arc::clone(&tree), other_id),
        &inherited,
        None,
        &env,
    )
    .expect("resolve non-matching node");
    assert_eq!(r_other.computed_value("padding-top"), "0px");
}

#[test]
fn combinator_chain_65_allowed_in_full_cascade_and_rejected_in_current() {
    // Valid FULL_CASCADE CSS Nesting producing tail.len() == 65 (MAX_COMBINATOR_CHAIN + 1)
    let mut child_chain = ".c0".to_owned();
    for i in 1..=64 {
        child_chain.push_str(&format!(" > .c{i}"));
    }
    let css = format!(".parent {{ > {child_chain} {{ padding-top: 9px; }} }}");
    let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::FULL_CASCADE)
        .expect("65-combinator nested FULL_CASCADE rule parses");
    let blob = encode_compiled_sheet(&sheet);
    let decoded = decode_compiled_sheet(&blob).expect("65-combinator FULL_CASCADE blob decodes");
    assert_eq!(decoded.rule_count(), 1);

    // Forged CURRENT (checked_current = true) with 65 combinators must be rejected
    let s_comb = "--sec-current-comb-65";
    let forged_comb = build_zcs1_single_rule(
        true,
        s_comb,
        &["a"],
        |w| {
            w.write_varint(1); // list len
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1); // .a
            w.write_varint(1);
            w.write_bool(false);
            w.write_varint(65); // 65 combinators
            for _ in 0..65 {
                w.write_u8(1); // Child
                w.write_u8(0);
                w.write_varint(1);
                w.write_u8(1);
                w.write_varint(1);
                w.write_bool(false);
            }
        },
        |w| w.write_varint(0),
    );
    assert!(decode_compiled_sheet(&forged_comb).is_err());
    assert!(CustomPropId::lookup_existing(s_comb).is_none());

    // Forged CURRENT 37-deep :is(...) must be rejected
    let s_cur_depth = "--sec-current-is-37";
    let forged_cur_depth = build_zcs1_single_rule(
        true,
        s_cur_depth,
        &["a"],
        |w| {
            w.write_varint(1);
            for _ in 0..37 {
                w.write_u8(0);
                w.write_varint(1);
                w.write_u8(4); // PseudoClass
                w.write_u8(52); // Is
                w.write_varint(1);
            }
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1); // .a
            w.write_varint(1);
            w.write_bool(false);
            w.write_varint(0);
            for _ in 0..37 {
                w.write_bool(false);
                w.write_varint(0);
            }
        },
        |w| w.write_varint(0),
    );
    assert!(decode_compiled_sheet(&forged_cur_depth).is_err());
    assert!(CustomPropId::lookup_existing(s_cur_depth).is_none());

    // Forged FULL_CASCADE 1,025-deep :is(...) must be rejected
    let s_fc_depth = "--sec-fc-is-1025";
    let forged_fc_depth = build_zcs1_single_rule(
        false,
        s_fc_depth,
        &["a"],
        |w| {
            w.write_varint(1);
            for _ in 0..1_025 {
                w.write_u8(0);
                w.write_varint(1);
                w.write_u8(4);
                w.write_u8(52);
                w.write_varint(1);
            }
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_bool(false);
            w.write_varint(0);
            for _ in 0..1_025 {
                w.write_bool(false);
                w.write_varint(0);
            }
        },
        |w| w.write_varint(0),
    );
    assert!(decode_compiled_sheet(&forged_fc_depth).is_err());
    assert!(CustomPropId::lookup_existing(s_fc_depth).is_none());
}

#[test]
fn supports_pseudo_element_and_clone_amplification_bombs_rejected_by_budget_and_structure() {
    // 1. SupportsCondition::And balanced depth-20 binary tree (~2 MiB input => ~112 MiB > 64 MiB ceiling)
    let s_sup = "--sec-supports-tree-bomb";
    let supports_bomb = build_zcs1_single_rule(
        false,
        s_sup,
        &["a"],
        |w| write_simple_class_selector(w, 1),
        |w| {
            w.write_varint(1); // 1 condition
            w.write_u8(2); // Supports
            // Full binary tree of depth 20: 2^20 - 1 internal And nodes + 2^20 GeneralEnclosed leaves
            fn emit_tree(w: &mut BlobWriter, depth: usize) {
                if depth == 0 {
                    w.write_u8(4); // GeneralEnclosed
                } else {
                    w.write_u8(6); // And
                    emit_tree(w, depth - 1);
                    emit_tree(w, depth - 1);
                }
            }
            emit_tree(w, 20);
        },
    );
    let err = decode_compiled_sheet(&supports_bomb)
        .expect_err("supports bomb must fail operator-count / budget guard");
    assert!(
        format!("{err:?}").contains("operator count"),
        "expected operator count error, got {err:?}"
    );
    assert!(CustomPropId::lookup_existing(s_sup).is_none());

    // 2. PseudoElement::Chained right-child Chained binary shape rejected immediately
    let s_pe_right = "--sec-pe-chained-right";
    let pe_right_bomb = build_zcs1_single_rule(
        false,
        s_pe_right,
        &["a"],
        |w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_bool(true); // has pseudo_element
            w.write_u8(6); // Chained
            w.write_u8(0); // left = Before
            w.write_u8(6); // right = Chained (forbidden!)
            w.write_u8(0);
            w.write_u8(1);
            w.write_varint(0);
        },
        |w| w.write_varint(0),
    );
    assert!(decode_compiled_sheet(&pe_right_bomb).is_err());
    assert!(CustomPropId::lookup_existing(s_pe_right).is_none());

    // 3. PseudoElement::Chained left-spine depth 32 rejected (> MAX_PSEUDO_ELEMENT_CHAIN = 31)
    let s_pe_deep = "--sec-pe-chained-32";
    let pe_deep_bomb = build_zcs1_single_rule(
        false,
        s_pe_deep,
        &["a"],
        |w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_bool(true);
            for _ in 0..32 {
                w.write_u8(6); // left-nested Chained
            }
            w.write_u8(0); // base Before
            for _ in 0..32 {
                w.write_u8(1); // right After
            }
            w.write_varint(0);
        },
        |w| w.write_varint(0),
    );
    assert!(decode_compiled_sheet(&pe_deep_bomb).is_err());
    assert!(CustomPropId::lookup_existing(s_pe_deep).is_none());

    // 4. MediaFeature clone-amplification bomb: huge string reused in MediaCondition::And features
    //    so cloning into MediaQuery::features pushes past the 64 MiB absolute decoded byte ceiling.
    let s_mc = "--sec-media-clone-bomb";
    let big = "x".repeat(600_000);
    let media_clone_bomb = build_zcs1_single_rule(
        false,
        s_mc,
        &["a", &big],
        |w| write_simple_class_selector(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(0); // Media
            w.write_varint(1); // 1 MediaQuery
            w.write_bool(false); // negated
            w.write_u8(0); // media_type = None
            w.write_bool(true); // has condition
            w.write_u8(3); // And
            let n = 60usize; // 60 × 600KB = 36MB parsed + 36MB cloned = 72MB > 64 MiB ceiling
            w.write_varint(n);
            for _ in 0..n {
                w.write_u8(0); // Feature
                w.write_u8(17); // Other
                w.write_varint(2); // big
                w.write_bool(false);
            }
        },
    );
    let err_mc = decode_compiled_sheet(&media_clone_bomb)
        .expect_err("media feature clone amplification must hit budget");
    assert!(
        format!("{err_mc:?}").contains("budget"),
        "expected budget error, got {err_mc:?}"
    );
    assert!(CustomPropId::lookup_existing(s_mc).is_none());
}

#[test]
fn keyframes_whitespace_name_roundtrips_and_important_in_full_cascade_is_rejected() {
    // Positive: `@keyframes " "` and `@keyframes \20` in both CURRENT and FULL_CASCADE
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        for css in [
            "@keyframes \" \" { from { opacity: 0; } to { opacity: 1; } }",
            "@keyframes \\20 { from { opacity: 0; } to { opacity: 1; } }",
        ] {
            let sheet = CompiledSheet::parse_css(css, matrix).expect("whitespace keyframes parses");
            assert_eq!(sheet.keyframes().len(), 1);
            assert_eq!(sheet.keyframes()[0].name, " ");
            let blob = encode_compiled_sheet(&sheet);
            let decoded = decode_compiled_sheet(&blob).expect("whitespace keyframes decodes");
            assert_eq!(decoded.keyframes()[0].name, " ");
        }
    }

    // LoweredSheetBuilder also accepts `" "` and still rejects `""`
    let mut ok_builder = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
    assert!(ok_builder.push_lowered_keyframes(" ", &[]).is_ok());
    let mut bad_builder = LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
    assert!(bad_builder.push_lowered_keyframes("", &[]).is_err());

    // Negative: Forged FULL_CASCADE `@keyframes` with `!important` declaration must fail Phase 1
    let sentinel = "--sec-kf-important-fc";
    let mut w = BlobWriter::new();
    w.write_bytes(&MAGIC_SHEET);
    w.write_u32(BLOB_ABI_HASH);
    w.write_u8(0); // checked_current = false (FULL_CASCADE)
    w.write_u32(0);
    w.write_varint(2);
    w.write_varint(sentinel.len());
    w.write_bytes(sentinel.as_bytes());
    w.write_varint(4);
    w.write_bytes(b"spin");
    w.write_varint(1); // 1 custom prop
    w.write_varint(0);
    w.write_varint(0); // 0 pool
    w.write_varint(0); // 0 rules
    w.write_varint(0); // 0 properties
    w.write_varint(1); // 1 keyframes
    w.write_varint(1); // "spin"
    w.write_varint(1); // 1 stop
    w.write_varint(1); // 1 offset
    w.write_varint(0); // 0%
    w.write_varint(1); // 1 decl with !important = true
    w.write_u8((1 << 7) | (1 << 6)); // important + custom
    w.write_varint(0);
    w.write_u8(0); // Empty
    w.write_varint(0); // conditions
    w.write_opt_varint(None); // layer
    w.write_varint(0); // layer_order
    w.write_varint(0); // hooks
    w.write_varint(0); // theme_defaults
    assert!(decode_compiled_sheet(&w.into_bytes()).is_err());
    assert!(CustomPropId::lookup_existing(sentinel).is_none());
}

#[test]
fn selector_parser_parity_invariants_enforced_in_full_cascade_blobs() {
    type SelCase<'a> = (&'a str, &'a dyn Fn(&mut BlobWriter));
    let cases: &[SelCase<'_>] = &[
        ("--sec-sel-empty-list", &|w| {
            w.write_varint(0);
        }),
        ("--sec-sel-empty-comp", &|w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(0);
            w.write_bool(false);
            w.write_varint(0);
        }),
        ("--sec-sel-nesting", &|w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(0); // SimpleSelector::Nesting
            w.write_bool(false);
            w.write_varint(0);
        }),
        ("--sec-sel-pe-before-comb", &|w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_bool(true);
            w.write_u8(0); // ::before on head
            w.write_varint(1); // tail len 1
            w.write_u8(0); // Descendant
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_bool(false);
        }),
        ("--sec-sel-pe-inside-is", &|w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(4); // PseudoClass
            w.write_u8(52); // Is
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(0);
            w.write_bool(true);
            w.write_u8(0); // ::before inside :is()
            w.write_varint(0);
            w.write_bool(false);
            w.write_varint(0);
        }),
        ("--sec-sel-empty-not", &|w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(4);
            w.write_u8(51); // Not
            w.write_varint(0); // empty!
            w.write_bool(false);
            w.write_varint(0);
        }),
        ("--sec-sel-empty-lang", &|w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(4);
            w.write_u8(50); // Lang
            w.write_varint(0); // empty!
            w.write_bool(false);
            w.write_varint(0);
        }),
    ];
    for (sentinel, write_sel) in cases {
        let blob = build_zcs1_single_rule(false, sentinel, &["a"], write_sel, |w| {
            w.write_varint(0);
        });
        assert!(
            decode_compiled_sheet(&blob).is_err(),
            "forged selector case {sentinel} must be rejected"
        );
        assert!(
            CustomPropId::lookup_existing(sentinel).is_none(),
            "forged selector case {sentinel} must not pollute custom prop pool"
        );
    }
}

#[test]
fn condition_and_property_and_value_parser_parity_invariants_enforced() {
    // 1. Positive: `@media {}` valid in FULL_CASCADE
    let empty_media = CompiledSheet::parse_css(
        "@media {} .m { padding-top: 1px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("empty @media parses in FULL_CASCADE");
    assert!(decode_compiled_sheet(&encode_compiled_sheet(&empty_media)).is_ok());

    // 2. Negative: empty MediaQueryList with checked_current = true rejected
    let s_mq_cur = "--sec-empty-mql-cur";
    let blob_mq_cur = build_zcs1_single_rule(
        true,
        s_mq_cur,
        &["a"],
        |w| write_simple_class_selector(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(0); // Media
            w.write_varint(0); // empty queries!
        },
    );
    assert!(decode_compiled_sheet(&blob_mq_cur).is_err());
    assert!(CustomPropId::lookup_existing(s_mq_cur).is_none());

    // 3. Negative: MediaQuery { media_type: None, condition: None }
    let s_mq_empty = "--sec-empty-mq";
    let blob_mq_empty = build_zcs1_single_rule(
        false,
        s_mq_empty,
        &["a"],
        |w| write_simple_class_selector(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(0); // Media
            w.write_varint(1);
            w.write_bool(false);
            w.write_u8(0); // None
            w.write_bool(false); // None
        },
    );
    assert!(decode_compiled_sheet(&blob_mq_empty).is_err());
    assert!(CustomPropId::lookup_existing(s_mq_empty).is_none());

    // 4. Negative: empty ContainerQueryList & ContainerQuery { name: None, condition: None }
    let s_cq_empty = "--sec-empty-cql";
    let blob_cq_empty = build_zcs1_single_rule(
        false,
        s_cq_empty,
        &["a"],
        |w| write_simple_class_selector(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(1); // Container
            w.write_varint(0);
        },
    );
    assert!(decode_compiled_sheet(&blob_cq_empty).is_err());
    assert!(CustomPropId::lookup_existing(s_cq_empty).is_none());

    // 5. Negative: StyleFeature::CustomProp with invalid name "not-custom"
    let s_sf = "--sec-bad-style-prop";
    let blob_sf = build_zcs1_single_rule(
        false,
        s_sf,
        &["a", "not-custom"],
        |w| write_simple_class_selector(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(1); // Container
            w.write_varint(1);
            w.write_opt_varint(None);
            w.write_bool(false);
            w.write_bool(true);
            w.write_u8(0); // Feature
            w.write_u8(5); // Style
            w.write_u8(0); // CustomProp
            w.write_varint(2); // "not-custom"
            w.write_opt_varint(None);
        },
    );
    assert!(decode_compiled_sheet(&blob_sf).is_err());
    assert!(CustomPropId::lookup_existing(s_sf).is_none());

    // 6. Negative: FULL_CASCADE forged `@property` rules (Union([]), Multiplier(TransformList), Ident("initial"), missing initial-value, var() initial-value)
    let build_prop_blob = |sentinel: &str,
                           extra: &[&str],
                           write_syntax: &dyn Fn(&mut BlobWriter),
                           init_idx: Option<u32>| {
        let mut w = BlobWriter::new();
        w.write_bytes(&MAGIC_SHEET);
        w.write_u32(BLOB_ABI_HASH);
        w.write_u8(0); // FULL_CASCADE
        w.write_u32(0);
        w.write_varint(1 + extra.len());
        w.write_varint(sentinel.len());
        w.write_bytes(sentinel.as_bytes());
        for s in extra {
            w.write_varint(s.len());
            w.write_bytes(s.as_bytes());
        }
        w.write_varint(1);
        w.write_varint(0);
        w.write_varint(0); // pool
        w.write_varint(0); // rules
        w.write_varint(1); // 1 @property
        w.write_varint(0); // custom prop 0
        write_syntax(&mut w);
        w.write_bool(false); // inherits
        w.write_opt_varint(init_idx);
        w.write_varint(0); // conditions
        w.write_opt_varint(None); // layer
        for _ in 0..4 {
            w.write_varint(0);
        }
        w.into_bytes()
    };

    let prop_cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "--sec-prop-union-empty",
            build_prop_blob(
                "--sec-prop-union-empty",
                &["0px"],
                &|w| {
                    w.write_u8(17);
                    w.write_varint(0);
                },
                Some(1),
            ),
        ),
        (
            "--sec-prop-mult-tlist",
            build_prop_blob(
                "--sec-prop-mult-tlist",
                &["rotate(0deg)"],
                &|w| {
                    w.write_u8(18);
                    w.write_u8(0);
                    w.write_u8(15); // TransformList forbidden under Multiplier
                },
                Some(1),
            ),
        ),
        (
            "--sec-prop-ident-reserved",
            build_prop_blob(
                "--sec-prop-ident-reserved",
                &["initial"],
                &|w| {
                    w.write_u8(16);
                    w.write_varint(1); // "initial"
                },
                Some(1),
            ),
        ),
        (
            "--sec-prop-missing-init",
            build_prop_blob(
                "--sec-prop-missing-init",
                &[],
                &|w| {
                    w.write_u8(1); // Length requires initial-value
                },
                None,
            ),
        ),
        (
            "--sec-prop-var-init",
            build_prop_blob(
                "--sec-prop-var-init",
                &["var(--x)"],
                &|w| {
                    w.write_u8(1); // Length
                },
                Some(1),
            ),
        ),
    ];
    for (sentinel, blob) in prop_cases {
        assert!(
            decode_compiled_sheet(&blob).is_err(),
            "{sentinel} must fail"
        );
        assert!(CustomPropId::lookup_existing(sentinel).is_none());
    }

    // 7. Negative: StandardProperty + Value::Empty
    let s_std_empty = "--sec-std-empty";
    let mut w = BlobWriter::new();
    w.write_bytes(&MAGIC_INLINE);
    w.write_u32(BLOB_ABI_HASH);
    w.write_u32(0);
    w.write_varint(1);
    w.write_varint(s_std_empty.len());
    w.write_bytes(s_std_empty.as_bytes());
    w.write_varint(1);
    w.write_varint(0);
    w.write_varint(0);
    w.write_varint(2);
    w.write_bool(false);
    w.write_u8(1 << 6);
    w.write_varint(0);
    w.write_u8(0);
    w.write_bool(false);
    w.write_u8(0);
    w.write_u16(StandardProperty::Width as u16);
    w.write_u8(0); // Value::Empty on StandardProperty!
    assert!(decode_inline_decls(&w.into_bytes()).is_err());
    assert!(CustomPropId::lookup_existing(s_std_empty).is_none());

    // 8. Negative: invalid Var name (via MediaFeature::Other so pool `raw = None` does not mask it),
    //    non-polar ColorMix hue_method, empty CalcExpr::Min, unknown MathFn
    let s_bad_var = "--sec-bad-var-name";
    let b_bad_var = build_zcs1_with_media_other_value(s_bad_var, &["foo"], |w| {
        w.write_u8(8); // CssValue::Var
        w.write_varint(3); // "foo" (not --*)
        w.write_bool(false);
        w.write_opt_varint(None);
    });
    let err_bad_var = decode_compiled_sheet(&b_bad_var).unwrap_err();
    assert!(
        err_bad_var
            .to_string()
            .contains("invalid var() custom property name"),
        "expected var name error, got {err_bad_var}"
    );
    assert!(CustomPropId::lookup_existing(s_bad_var).is_none());

    let s_bad_hue = "--sec-bad-colormix-hue";
    let b_bad_hue =
        build_zci1_with_pool_value(s_bad_hue, &[], false, StandardProperty::Color, 13, |w| {
            w.write_u8(7);
            w.write_u8(8); // ColorMix
            w.write_u8(0); // Srgb (rectangular!)
            w.write_u8(2); // Longer hue (forbidden!)
            w.write_u8(7);
            w.write_u8(0);
            w.write_bytes(&[0, 0, 0, 255]);
            w.write_bool(false);
            w.write_u8(7);
            w.write_u8(0);
            w.write_bytes(&[255, 255, 255, 255]);
            w.write_bool(false);
        });
    assert!(decode_inline_decls(&b_bad_hue).is_err());
    assert!(CustomPropId::lookup_existing(s_bad_hue).is_none());

    let s_empty_min = "--sec-empty-calc-min";
    let b_empty_min =
        build_zci1_with_pool_value(s_empty_min, &[], false, StandardProperty::Width, 12, |w| {
            w.write_u8(9);
            w.write_u8(11); // Min
            w.write_varint(0); // 0 args
        });
    assert!(decode_inline_decls(&b_empty_min).is_err());
    assert!(CustomPropId::lookup_existing(s_empty_min).is_none());

    let s_bad_math = "--sec-bad-mathfn";
    let b_bad_math = build_zci1_with_pool_value(
        s_bad_math,
        &["evil"],
        false,
        StandardProperty::Width,
        12,
        |w| {
            w.write_u8(9);
            w.write_u8(14); // MathFn
            w.write_varint(1); // "evil"
            w.write_varint(1);
            w.write_u8(1);
            w.write_u8(0);
            w.write_f64(1.0);
        },
    );
    assert!(decode_inline_decls(&b_bad_math).is_err());
    assert!(CustomPropId::lookup_existing(s_bad_math).is_none());

    // 9. Negative: duplicate theme_defaults custom prop index, empty/over-limit @layer name, empty hook, mismatched var() fallback_raw
    let s_dup_td = "--sec-dup-theme-default";
    let mut w_td = BlobWriter::new();
    w_td.write_bytes(&MAGIC_SHEET);
    w_td.write_u32(BLOB_ABI_HASH);
    w_td.write_u8(1);
    w_td.write_u32(0);
    w_td.write_varint(2);
    w_td.write_varint(s_dup_td.len());
    w_td.write_bytes(s_dup_td.as_bytes());
    w_td.write_varint(3);
    w_td.write_bytes(b"red");
    w_td.write_varint(1);
    w_td.write_varint(0);
    w_td.write_varint(0); // pool
    for _ in 0..5 {
        w_td.write_varint(0); // rules, props, kfs, layer_order, hooks
    }
    w_td.write_varint(2); // 2 theme defaults referencing same custom prop 0!
    w_td.write_varint(0);
    w_td.write_varint(1);
    w_td.write_varint(0);
    w_td.write_varint(1);
    assert!(decode_compiled_sheet(&w_td.into_bytes()).is_err());
    assert!(CustomPropId::lookup_existing(s_dup_td).is_none());

    let s_bad_layer = "--sec-overlong-layer";
    let long_layer = "a".repeat(zenui_css_value_parse::at_rule::MAX_LAYER_NAME_BYTES + 1);
    let mut w_lo = BlobWriter::new();
    w_lo.write_bytes(&MAGIC_SHEET);
    w_lo.write_u32(BLOB_ABI_HASH);
    w_lo.write_u8(0);
    w_lo.write_u32(0);
    w_lo.write_varint(2);
    w_lo.write_varint(s_bad_layer.len());
    w_lo.write_bytes(s_bad_layer.as_bytes());
    w_lo.write_varint(long_layer.len());
    w_lo.write_bytes(long_layer.as_bytes());
    w_lo.write_varint(1);
    w_lo.write_varint(0);
    w_lo.write_varint(0); // pool
    w_lo.write_varint(0); // rules
    w_lo.write_varint(0); // props
    w_lo.write_varint(0); // kfs
    w_lo.write_varint(1); // 1 layer_order
    w_lo.write_varint(1); // long_layer
    w_lo.write_varint(0); // conditions
    w_lo.write_varint(0); // hooks
    w_lo.write_varint(1); // theme_defaults referencing s_bad_layer
    w_lo.write_varint(0);
    w_lo.write_varint(0);
    assert!(decode_compiled_sheet(&w_lo.into_bytes()).is_err());
    assert!(CustomPropId::lookup_existing(s_bad_layer).is_none());

    let s_bad_var_raw = "--sec-var-raw-mismatch";
    let b_var_raw = build_zcs1_with_media_other_value(s_bad_var_raw, &["--ok", "1px"], |w| {
        w.write_u8(8); // Var
        w.write_varint(3); // "--ok"
        w.write_bool(false); // no fallback
        w.write_opt_varint(Some(4)); // mismatched fallback_raw!
    });
    let err_var_raw = decode_compiled_sheet(&b_var_raw).unwrap_err();
    assert!(
        err_var_raw
            .to_string()
            .contains("var() without fallback must not carry fallback_raw"),
        "expected var() without fallback_raw error, got {err_var_raw}"
    );
    assert!(CustomPropId::lookup_existing(s_bad_var_raw).is_none());
}

#[test]
fn property_union_dedup_custom_prop_budget_media_diag_and_clamp() {
    use super::super::blob_codec::MAGIC_INLINE;
    use super::super::blob_decode::{decode_compiled_sheet_with_mode, decode_inline_decls};
    use super::super::capability::SelectorCheckMode;
    use super::super::sheet::SheetParseError;
    use super::super::{Environment, Facts, NodeFacts, Resolve, StyleLayers};

    // 1. Oversized invalid `@media` feature keyword diagnostic must stay bounded (`<= 256` B).
    let huge_kw = "x".repeat(2 << 20);
    let mut w_med = BlobWriter::new();
    w_med.write_bytes(&MAGIC_SHEET);
    w_med.write_u32(BLOB_ABI_HASH);
    w_med.write_u8(1);
    w_med.write_u32(0);
    w_med.write_varint(2);
    for s in ["--sec-media-diag", huge_kw.as_str()] {
        w_med.write_varint(s.len());
        w_med.write_bytes(s.as_bytes());
    }
    w_med.write_varint(1);
    w_med.write_varint(0);
    w_med.write_varint(0);
    w_med.write_varint(1);
    w_med.write_u8(0);
    w_med.write_opt_varint(None);
    w_med.write_opt_varint(None);
    w_med.write_varint(1);
    w_med.write_u8(1);
    w_med.write_varint(0);
    w_med.write_bool(false);
    w_med.write_varint(0);
    w_med.write_varint(1);
    w_med.write_u8(0);
    w_med.write_varint(1);
    w_med.write_bool(false);
    w_med.write_u8(0);
    w_med.write_bool(true);
    w_med.write_u8(0);
    w_med.write_u8(8);
    w_med.write_varint(1);
    w_med.write_varint(1);
    w_med.write_u8(1 << 6);
    w_med.write_varint(0);
    w_med.write_u8(0);
    for _ in 0..5 {
        w_med.write_varint(0);
    }
    match decode_compiled_sheet_with_mode(w_med.as_slice(), SelectorCheckMode::Strict, true) {
        Err(SheetParseError::Capability(err)) => {
            assert!(err.target.len() <= 256, "len {}", err.target.len());
            assert!(err.target.contains("orientation"));
        }
        other => panic!("expected bounded capability error, got {other:?}"),
    }

    // 2. `@property` `Union` typed-component bitmask dedup (CURRENT TransformList, FULL_CASCADE Number#, resolve-time).
    let tf_init = format!("{}bad", "translate(1px) ".repeat(4_000));
    let mut w_tf = BlobWriter::new();
    w_tf.write_bytes(&MAGIC_SHEET);
    w_tf.write_u32(BLOB_ABI_HASH);
    w_tf.write_u8(1);
    w_tf.write_u32(0);
    w_tf.write_varint(2);
    for s in ["--sec-tf-union", tf_init.as_str()] {
        w_tf.write_varint(s.len());
        w_tf.write_bytes(s.as_bytes());
    }
    w_tf.write_varint(1);
    w_tf.write_varint(0);
    w_tf.write_varint(0);
    w_tf.write_varint(0);
    w_tf.write_varint(1);
    w_tf.write_varint(0);
    w_tf.write_u8(17);
    w_tf.write_varint(100_000);
    for _ in 0..100_000 {
        w_tf.write_u8(15);
    }
    w_tf.write_bool(false);
    w_tf.write_opt_varint(Some(1));
    w_tf.write_varint(0);
    w_tf.write_opt_varint(None);
    for _ in 0..4 {
        w_tf.write_varint(0);
    }
    let t_tf = std::time::Instant::now();
    let err_tf = decode_compiled_sheet(w_tf.as_slice())
        .unwrap_err()
        .to_string();
    assert!(err_tf.contains("does not match the declared"), "{err_tf}");
    assert!(t_tf.elapsed() < std::time::Duration::from_secs(5));
    assert!(CustomPropId::lookup_existing("--sec-tf-union").is_none());

    let num_hash_init = format!("{}x", "1,".repeat(16_383));
    let mut w_nh = BlobWriter::new();
    w_nh.write_bytes(&MAGIC_SHEET);
    w_nh.write_u32(BLOB_ABI_HASH);
    w_nh.write_u8(0);
    w_nh.write_u32(0);
    w_nh.write_varint(2);
    for s in ["--sec-nh-union", num_hash_init.as_str()] {
        w_nh.write_varint(s.len());
        w_nh.write_bytes(s.as_bytes());
    }
    w_nh.write_varint(1);
    w_nh.write_varint(0);
    w_nh.write_varint(0);
    w_nh.write_varint(0);
    w_nh.write_varint(1);
    w_nh.write_varint(0);
    w_nh.write_u8(17);
    w_nh.write_varint(100_000);
    for _ in 0..100_000 {
        w_nh.write_u8(18);
        w_nh.write_u8(1);
        w_nh.write_u8(5);
    }
    w_nh.write_bool(false);
    w_nh.write_opt_varint(Some(1));
    w_nh.write_varint(0);
    w_nh.write_opt_varint(None);
    for _ in 0..4 {
        w_nh.write_varint(0);
    }
    let t_nh = std::time::Instant::now();
    let err_nh = decode_compiled_sheet(w_nh.as_slice())
        .unwrap_err()
        .to_string();
    assert!(err_nh.contains("FULL_CASCADE"), "{err_nh}");
    assert!(t_nh.elapsed() < std::time::Duration::from_secs(5));
    assert!(CustomPropId::lookup_existing("--sec-nh-union").is_none());

    let big_idents = vec!["ok"; 2_048].join(" ");
    let mut w_res = BlobWriter::new();
    w_res.write_bytes(&MAGIC_SHEET);
    w_res.write_u32(BLOB_ABI_HASH);
    w_res.write_u8(1);
    w_res.write_u32(0);
    w_res.write_varint(4);
    for s in ["--sec-res-union", "box", "ok", big_idents.as_str()] {
        w_res.write_varint(s.len());
        w_res.write_bytes(s.as_bytes());
    }
    w_res.write_varint(1);
    w_res.write_varint(0);
    w_res.write_varint(1);
    w_res.write_u8(1);
    w_res.write_bool(false);
    w_res.write_varint(3);
    w_res.write_varint(3);
    w_res.write_u8(12);
    w_res.write_u8(0);
    w_res.write_varint(2_048);
    for _ in 0..2_048 {
        w_res.write_u8(2);
        w_res.write_varint(2);
    }
    w_res.write_varint(1);
    w_res.write_u8(0);
    w_res.write_opt_varint(None);
    w_res.write_opt_varint(None);
    w_res.write_varint(1);
    w_res.write_u8(0);
    w_res.write_varint(1);
    w_res.write_u8(1);
    w_res.write_varint(1);
    w_res.write_bool(false);
    w_res.write_varint(0);
    w_res.write_varint(0);
    w_res.write_varint(1);
    w_res.write_u8(1 << 6);
    w_res.write_varint(0);
    w_res.write_u8(14);
    w_res.write_varint(0);
    w_res.write_varint(1);
    w_res.write_varint(0);
    w_res.write_u8(17);
    w_res.write_varint(100_001);
    for _ in 0..100_000 {
        w_res.write_u8(1);
    }
    w_res.write_u8(18);
    w_res.write_u8(0);
    w_res.write_u8(10);
    w_res.write_bool(false);
    w_res.write_opt_varint(Some(2));
    w_res.write_varint(0);
    w_res.write_opt_varint(None);
    for _ in 0..4 {
        w_res.write_varint(0);
    }
    let decoded_res = decode_compiled_sheet(w_res.as_slice()).expect("valid union sheet");
    let t_res = std::time::Instant::now();
    let env = Environment::default();
    let node = NodeFacts::new("view").with_classes(["box"]);
    let facts = Facts::standalone(node);
    let resolved = Resolve::resolve_layers(
        &StyleLayers {
            components: &[&decoded_res],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Default::default(),
        None,
        &env,
    )
    .expect("resolve decoded union sheet");
    assert!(t_res.elapsed() < std::time::Duration::from_secs(5));
    let pid = CustomPropId::lookup_existing("--sec-res-union").unwrap();
    let resolved_text = resolved
        .slots
        .as_deref()
        .and_then(|s| s.values.get(&pid))
        .and_then(|v| v.as_valid());
    assert_eq!(resolved_text, Some(big_idents.as_str()));

    // 3. `read_custom_prop_table` must charge Phase-2 custom name bytes against the 64 MiB ceiling.
    let n_names = 65_536usize;
    let pad = "p".repeat(1_000);
    let mut w_cp = BlobWriter::new();
    w_cp.write_bytes(&MAGIC_SHEET);
    w_cp.write_u32(BLOB_ABI_HASH);
    w_cp.write_u8(0);
    w_cp.write_u32(0);
    w_cp.write_varint(n_names + 1);
    w_cp.write_varint(1);
    w_cp.write_bytes(b"0");
    let mut first_cp_name = String::new();
    for i in 0..n_names {
        let name = format!("--sec-cp-{i:06}-{pad}");
        assert!(name.len() <= 1_024);
        if i == 0 {
            first_cp_name = name.clone();
        }
        w_cp.write_varint(name.len());
        w_cp.write_bytes(name.as_bytes());
    }
    w_cp.write_varint(n_names);
    for i in 0..n_names {
        w_cp.write_varint(i + 1);
    }
    for _ in 0..6 {
        w_cp.write_varint(0);
    }
    w_cp.write_varint(n_names);
    for i in 0..n_names {
        w_cp.write_varint(i);
        w_cp.write_varint(0);
    }
    let err_cp = decode_compiled_sheet(w_cp.as_slice())
        .unwrap_err()
        .to_string();
    assert!(err_cp.contains("budget"), "{err_cp}");
    assert!(CustomPropId::lookup_existing(&first_cp_name).is_none());

    // 4. `CalcExpr::MathFn("clamp")` rejects forged 2-keyword `clamp(none, none)`.
    let mut w_clamp = BlobWriter::new();
    w_clamp.write_bytes(&MAGIC_INLINE);
    w_clamp.write_u32(BLOB_ABI_HASH);
    w_clamp.write_u32(0);
    w_clamp.write_varint(2);
    for s in ["clamp", "none"] {
        w_clamp.write_varint(s.len());
        w_clamp.write_bytes(s.as_bytes());
    }
    w_clamp.write_varint(0);
    w_clamp.write_varint(1);
    w_clamp.write_u8(0);
    w_clamp.write_opt_varint(None);
    w_clamp.write_u8(9);
    w_clamp.write_u8(14);
    w_clamp.write_varint(0);
    w_clamp.write_varint(2);
    w_clamp.write_u8(0);
    w_clamp.write_varint(1);
    w_clamp.write_u8(0);
    w_clamp.write_varint(1);
    w_clamp.write_varint(1);
    w_clamp.write_bool(false);
    w_clamp.write_u8(0);
    w_clamp.write_u16(StandardProperty::Width as u16);
    w_clamp.write_u8(12);
    w_clamp.write_varint(0);
    let err_clamp = decode_inline_decls(w_clamp.as_slice())
        .unwrap_err()
        .to_string();
    assert!(err_clamp.contains("CalcMathArg::Keyword"), "{err_clamp}");
}
