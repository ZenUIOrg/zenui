//! `ZCS1` / `ZCI1` 精确字节预算、深层迭代树匹配器与规范池标签不变量扩展安全回归测试。

use std::sync::Arc;

use super::super::blob_codec::{BLOB_ABI_HASH, BlobWriter, MAGIC_INLINE, MAGIC_SHEET};
use super::super::capability::{CapabilityMatrix, SelectorCheckMode};
use super::super::computed::Inherited;
use super::super::facts::{ElementTree, Environment, Facts, NodeFacts, PseudoStateFlags};
use super::super::property::{CustomPropId, StandardProperty};
use super::super::sheet::{CompiledSheet, StyleLayers};
use super::super::{InlineDecl, encode_compiled_sheet, encode_inline_decls};
use super::security_tests::{
    build_zci1_with_pool_value, build_zcs1_single_rule, build_zcs1_with_media_other_value,
};
use super::{decode_compiled_sheet, decode_compiled_sheet_with_mode, decode_inline_decls};
use crate::cascade::Resolve;

#[test]
fn exact_size_of_budget_rejects_staged_vector_oom_bombs() {
    let assert_budget_err = |label: &str, bytes: &[u8], sentinel: Option<&str>| {
        let err = decode_compiled_sheet(bytes)
            .expect_err(&format!("{label} must fail decoded memory budget"));
        assert!(
            format!("{err:?}").contains("budget"),
            "{label}: expected budget error, got {err:?}"
        );
        if let Some(s) = sentinel {
            assert!(CustomPropId::lookup_existing(s).is_none());
        }
    };

    // 1. Forged 15 rules × 262,144 custom declarations (~150 MiB staged without exact size_of)
    let s_decls = "--sec-oom-decls-bomb";
    let mut w1 = BlobWriter::new();
    w1.write_bytes(&MAGIC_SHEET);
    w1.write_u32(BLOB_ABI_HASH);
    w1.write_u8(0);
    w1.write_u32(0);
    w1.write_varint(1);
    w1.write_varint(s_decls.len());
    w1.write_bytes(s_decls.as_bytes());
    w1.write_varint(1);
    w1.write_varint(0);
    w1.write_varint(0); // pool
    w1.write_varint(15); // rules
    for _ in 0..15 {
        w1.write_u8(0);
        w1.write_opt_varint(None);
        w1.write_opt_varint(None);
        w1.write_varint(1);
        w1.write_u8(1); // Universal
        w1.write_varint(0);
        w1.write_bool(false);
        w1.write_varint(0); // tail
        w1.write_varint(0); // conds
        w1.write_varint(262_144); // decls
        for _ in 0..262_144 {
            w1.write_u8(1 << 6);
            w1.write_varint(0);
            w1.write_u8(0);
        }
    }
    for _ in 0..5 {
        w1.write_varint(0);
    }
    assert_budget_err("15x262k decls bomb", w1.as_slice(), Some(s_decls));

    // 2. Forged 5 rules × 262,144 universal selectors (~140 MiB ComplexSelector Vecs)
    let mut w2 = BlobWriter::new();
    w2.write_bytes(&MAGIC_SHEET);
    w2.write_u32(BLOB_ABI_HASH);
    w2.write_u8(0);
    w2.write_u32(0);
    w2.write_varint(0);
    w2.write_varint(0);
    w2.write_varint(0);
    w2.write_varint(5);
    for _ in 0..5 {
        w2.write_u8(0);
        w2.write_opt_varint(None);
        w2.write_opt_varint(None);
        w2.write_varint(262_144);
        for _ in 0..262_144 {
            w2.write_bytes(&[1, 0, 0, 0]);
        }
        w2.write_varint(0);
        w2.write_varint(0);
    }
    for _ in 0..5 {
        w2.write_varint(0);
    }
    assert_budget_err("5x262k universal selectors bomb", w2.as_slice(), None);

    // 3. Forged 25,000 root selectors × 65 combinator tail segments (~156 MiB tail Vecs)
    let mut w3 = BlobWriter::new();
    w3.write_bytes(&MAGIC_SHEET);
    w3.write_u32(BLOB_ABI_HASH);
    w3.write_u8(0);
    w3.write_u32(0);
    w3.write_varint(0);
    w3.write_varint(0);
    w3.write_varint(0);
    w3.write_varint(1);
    w3.write_u8(0);
    w3.write_opt_varint(None);
    w3.write_opt_varint(None);
    w3.write_varint(25_000);
    for _ in 0..25_000 {
        w3.write_bytes(&[1, 0, 0]);
        w3.write_varint(65);
        for _ in 0..65 {
            w3.write_bytes(&[0, 1, 0, 0]);
        }
    }
    w3.write_varint(0);
    w3.write_varint(0);
    for _ in 0..5 {
        w3.write_varint(0);
    }
    assert_budget_err("25kx65 combinator tail bomb", w3.as_slice(), None);

    // 4. Forged multi-section bomb (131,072 pool + 65,536 rules/props/kfs/layers + 262,144 hooks)
    let s_multi = "--sec-oom-multi-section";
    let mut w4 = BlobWriter::new();
    w4.write_bytes(&MAGIC_SHEET);
    w4.write_u32(BLOB_ABI_HASH);
    w4.write_u8(0);
    w4.write_u32(0);
    w4.write_varint(2);
    w4.write_varint(1);
    w4.write_bytes(b"k");
    w4.write_varint(s_multi.len());
    w4.write_bytes(s_multi.as_bytes());
    w4.write_varint(1);
    w4.write_varint(1); // s_multi
    w4.write_varint(131_072);
    for _ in 0..131_072 {
        w4.write_bytes(&[0, 0, 2, 0]); // Css(raw=None, Ident("k"))
    }
    w4.write_varint(65_536);
    for _ in 0..65_536 {
        w4.write_bytes(&[0, 0, 0, 1, 1, 0, 0, 0, 0, 4]);
        for _ in 0..4 {
            w4.write_u8(0);
            w4.write_u16(0);
            w4.write_u8(2);
            w4.write_u32(1.0_f32.to_bits());
        }
    }
    w4.write_varint(65_536);
    for _ in 0..65_536 {
        w4.write_bytes(&[0, 0, 0, 0, 0, 0]);
    }
    w4.write_varint(65_536);
    for _ in 0..65_536 {
        w4.write_bytes(&[0, 0, 0, 0]);
    }
    w4.write_varint(65_536);
    for _ in 0..65_536 {
        w4.write_bytes(&[0, 0]);
    }
    w4.write_varint(262_144);
    for _ in 0..262_144 {
        w4.write_u8(0);
    }
    w4.write_varint(0);
    assert_budget_err(
        "multi-section staged Vec bomb",
        w4.as_slice(),
        Some(s_multi),
    );
}

#[test]
fn long_var_and_style_query_names_and_nested_has_desugaring_roundtrip() {
    // 1. >1,024-byte var() references (ZCS1, ZCI1, calc) and @container style() round-trip cleanly
    let long = format!("--{}", "a".repeat(1_025));
    let sheet_cur = CompiledSheet::parse_css(
        &format!(".a {{ color: var({long}, red); width: calc(var({long}, 10px) + 1px); }}"),
        CapabilityMatrix::CURRENT,
    )
    .expect("long var() ref parses in CURRENT");
    let dec_cur = decode_compiled_sheet(&encode_compiled_sheet(&sheet_cur))
        .expect("long var() ref ZCS1 must round-trip");
    assert_eq!(dec_cur.rule_count(), 1);

    let inline = InlineDecl::parse_css(
        &format!("color: var({long}, red); width: calc(var({long}, 10px) + 1px)"),
        CapabilityMatrix::CURRENT,
    )
    .expect("long var() inline parses");
    assert_eq!(
        decode_inline_decls(&encode_inline_decls(&inline)).expect("long var() ZCI1 round-trips"),
        inline
    );

    let style_q = CompiledSheet::parse_css(
        &format!("@container style({long}: 1) {{ .a {{ color: red; }} }}"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("long style() query parses in FULL_CASCADE");
    assert!(decode_compiled_sheet(&encode_compiled_sheet(&style_q)).is_ok());

    // 2. FULL_CASCADE CSS Nesting desugaring `:has(&)` / `:host(&)` / `:host-context(&)` / `::slotted(&)`
    for css in [
        ".a:has(.x) { :has(&) { color: red; } }",
        ".a:has(.x) { :host(&) { color: red; } }",
        ".a:has(.x) { :host-context(&) { color: red; } }",
        ".a:has(.x) { ::slotted(&) { color: red; } }",
    ] {
        let s = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
            .unwrap_or_else(|e| panic!("valid FULL_CASCADE nesting `{css}` failed parse: {e:?}"));
        let blob = encode_compiled_sheet(&s);
        let dec = decode_compiled_sheet(&blob)
            .unwrap_or_else(|e| panic!("valid FULL_CASCADE nesting `{css}` failed decode: {e:?}"));
        assert_eq!(encode_compiled_sheet(&dec), blob);
    }

    // 3. Forged nested `:has(:has(.a))` with checked_current = true is still rejected
    let s_nested_has = "--sec-cur-nested-has";
    let blob_nested_has = build_zcs1_single_rule(
        true,
        s_nested_has,
        &["a"],
        |w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(4);
            w.write_u8(54); // Has
            w.write_varint(1);
            w.write_u8(0);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(4);
            w.write_u8(54); // nested Has
            w.write_varint(1);
            w.write_u8(0);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_bool(false);
            w.write_varint(0);
            w.write_bool(false);
            w.write_varint(0);
            w.write_bool(false);
            w.write_varint(0);
        },
        |w| w.write_varint(0),
    );
    assert!(decode_compiled_sheet(&blob_nested_has).is_err());
    assert!(CustomPropId::lookup_existing(s_nested_has).is_none());
}

#[test]
fn iterative_tree_matcher_handles_depth_1024_forged_and_nested_selectors_without_overflow() {
    let env = Environment::full_cascade();
    let inherited = Inherited::root(&env);
    let mut single_tree = ElementTree::new();
    let host_root = single_tree
        .add_node(
            None,
            NodeFacts::new("div").with_states(PseudoStateFlags::HOST),
        )
        .expect("add host root");
    let single_tree = Arc::new(single_tree);

    // 1. 1,000 nested `:nth-child(1 of ...)` ending in `*` on 1-node tree
    let blob_nth = build_zcs1_single_rule(
        false,
        "--sec-iter-nth-1000",
        &[],
        |w| {
            w.write_varint(1);
            for _ in 0..1_000 {
                w.write_u8(0);
                w.write_varint(1);
                w.write_u8(4);
                w.write_u8(44); // NthChildOf
                w.write_i32(0);
                w.write_i32(1);
                w.write_varint(1);
            }
            w.write_u8(1); // Universal
            w.write_varint(0);
            w.write_bool(false);
            w.write_varint(0);
            for _ in 0..1_000 {
                w.write_bool(false);
                w.write_varint(0);
            }
        },
        |w| w.write_varint(0),
    );
    let sheet_nth = decode_compiled_sheet(&blob_nth).expect("decode depth-1000 nth-child(of)");
    let _ = Resolve::resolve_layers(
        &StyleLayers {
            components: &[&sheet_nth],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::clone(&single_tree), host_root),
        &inherited,
        None,
        &env,
    )
    .expect("iterative nth-child(of) must not stack overflow");

    // 2. 1,024 nested `:host(...)` ending in `*` on 1-node HOST tree
    let blob_host = build_zcs1_single_rule(
        false,
        "--sec-iter-host-1024",
        &[],
        |w| {
            w.write_varint(1);
            for _ in 0..1_024 {
                w.write_u8(0);
                w.write_varint(1);
                w.write_u8(4);
                w.write_u8(55); // HostSelector
            }
            w.write_u8(1); // Universal
            w.write_varint(0);
            w.write_bool(false);
            for _ in 0..1_024 {
                w.write_bool(false);
            }
            w.write_varint(0);
        },
        |w| w.write_varint(0),
    );
    let sheet_host = decode_compiled_sheet(&blob_host).expect("decode depth-1024 :host()");
    let _ = Resolve::resolve_layers(
        &StyleLayers {
            components: &[&sheet_host],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::clone(&single_tree), host_root),
        &inherited,
        None,
        &env,
    )
    .expect("iterative :host() must not stack overflow");

    // 3. 1,000 nested `* > :is(* > ...)` with non-empty tail inside `:is()` on 1-node tree
    let blob_is_tail = build_zcs1_single_rule(
        false,
        "--sec-iter-is-tail-1000",
        &[],
        |w| {
            w.write_varint(1);
            for _ in 0..1_000 {
                w.write_u8(1); // head = *
                w.write_varint(0);
                w.write_bool(false);
                w.write_varint(1); // tail len = 1
                w.write_u8(1); // Child `>`
                w.write_u8(0);
                w.write_varint(1);
                w.write_u8(4);
                w.write_u8(52); // Is
                w.write_varint(1);
            }
            w.write_u8(1); // leaf = *
            w.write_varint(0);
            w.write_bool(false);
            w.write_varint(0);
            for _ in 0..1_000 {
                w.write_bool(false);
            }
        },
        |w| w.write_varint(0),
    );
    let sheet_is_tail = decode_compiled_sheet(&blob_is_tail).expect("decode depth-1000 *>is()");
    let _ = Resolve::resolve_layers(
        &StyleLayers {
            components: &[&sheet_is_tail],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::clone(&single_tree), host_root),
        &inherited,
        None,
        &env,
    )
    .expect("iterative *>:is(*>...) must not stack overflow");

    // 4. 80 nested `:has(:has(...))` on 2-node tree
    let mut two_tree = ElementTree::new();
    let p = two_tree.add_node(None, NodeFacts::new("div")).unwrap();
    let _c = two_tree.add_node(Some(p), NodeFacts::new("div")).unwrap();
    let two_tree = Arc::new(two_tree);
    let blob_has = build_zcs1_single_rule(
        false,
        "--sec-iter-has-80",
        &[],
        |w| {
            w.write_varint(1);
            for _ in 0..80 {
                w.write_u8(0);
                w.write_varint(1);
                w.write_u8(4);
                w.write_u8(54); // Has
                w.write_varint(1);
                w.write_u8(2); // leading Child
            }
            w.write_u8(1);
            w.write_varint(0);
            w.write_bool(false);
            w.write_varint(0);
            for _ in 0..80 {
                w.write_bool(false);
                w.write_varint(0);
            }
        },
        |w| w.write_varint(0),
    );
    let sheet_has = decode_compiled_sheet(&blob_has).expect("decode depth-80 nested :has()");
    let _ = Resolve::resolve_layers(
        &StyleLayers {
            components: &[&sheet_has],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(two_tree, p),
        &inherited,
        None,
        &env,
    )
    .expect("iterative nested :has() must not stack overflow");

    // 5. Valid deep FULL_CASCADE CSS Nesting `div > :is(div > ... & ...)` (~160 levels) matches cleanly
    let mut step = "&".to_owned();
    for _ in 0..10 {
        step = format!("div > :is({step})");
    }
    let mut nested_css = "div { ".to_owned();
    for _ in 0..15 {
        nested_css.push_str(&step);
        nested_css.push_str(" { ");
    }
    nested_css.push_str("padding-top: 13px;");
    for _ in 0..16 {
        nested_css.push_str(" }");
    }
    let orig = CompiledSheet::parse_css(&nested_css, CapabilityMatrix::FULL_CASCADE)
        .expect("deep div > :is(...) nesting parses");
    let dec = decode_compiled_sheet(&encode_compiled_sheet(&orig))
        .expect("deep div > :is(...) nesting decodes");
    let mut chain_tree = ElementTree::new();
    let mut cur = chain_tree.add_node(None, NodeFacts::new("div")).unwrap();
    for _ in 0..3 {
        cur = chain_tree
            .add_node(Some(cur), NodeFacts::new("div"))
            .unwrap();
    }
    let non_match = chain_tree
        .add_node(Some(cur), NodeFacts::new("span"))
        .unwrap();
    let chain_tree = Arc::new(chain_tree);
    let res_orig = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            components: &[&orig],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::clone(&chain_tree), cur),
        &inherited,
        None,
        &env,
    )
    .expect("resolve original deep div > :is(...) matching node");
    let res_ok = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            components: &[&dec],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(Arc::clone(&chain_tree), cur),
        &inherited,
        None,
        &env,
    )
    .expect("resolve decoded deep div > :is(...) matching node");
    assert_eq!(res_ok.computed_value("padding-top"), "13px");
    assert_eq!(res_ok.style, res_orig.style);
    let res_no = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            components: &[&dec],
            ..StyleLayers::EMPTY
        },
        &Facts::in_tree(chain_tree, non_match),
        &inherited,
        None,
        &env,
    )
    .expect("resolve deep div > :is(...) non-matching node");
    assert_eq!(res_no.computed_value("padding-top"), "0px");
}

#[test]
fn canonical_pool_value_tags_custom_raw_and_duplicate_custom_props_rejected() {
    // 1. Tag 13 (Complex) wrapping Wide(RevertLayer), Ident, Var, Calc must be rejected
    for checked in [false, true] {
        let s = if checked {
            "--sec-tag13-wide-cur"
        } else {
            "--sec-tag13-wide-fc"
        };
        let b = build_zci1_with_pool_value(s, &[], checked, StandardProperty::Direction, 13, |w| {
            w.write_u8(1); // CssValue::Wide
            w.write_u8(4); // RevertLayer
        });
        assert!(decode_inline_decls(&b).is_err());
        assert!(CustomPropId::lookup_existing(s).is_none());
    }
    let s_t13_id = "--sec-tag13-ident";
    let b_t13_id = build_zci1_with_pool_value(
        s_t13_id,
        &["flex"],
        false,
        StandardProperty::Display,
        13,
        |w| {
            w.write_u8(2); // canonical Ident("flex") -> passes read_pool_table, must fail tag 13
            w.write_varint(1);
        },
    );
    let err_t13_id = decode_inline_decls(&b_t13_id).unwrap_err();
    assert!(
        err_t13_id
            .to_string()
            .contains("pool entry tag mismatch for Complex value"),
        "expected tag 13 mismatch, got {err_t13_id}"
    );
    assert!(CustomPropId::lookup_existing(s_t13_id).is_none());

    // 2. Tag 10 (Ident) carrying raw = Some("flex") must pass read_pool_table and fail tag 10 guard
    let s_t10_raw = "--sec-tag10-with-raw";
    let mut w_t10 = BlobWriter::new();
    w_t10.write_bytes(&MAGIC_INLINE);
    w_t10.write_u32(BLOB_ABI_HASH);
    w_t10.write_u32(0);
    w_t10.write_varint(2);
    for s in [s_t10_raw, "flex"] {
        w_t10.write_varint(s.len());
        w_t10.write_bytes(s.as_bytes());
    }
    w_t10.write_varint(1);
    w_t10.write_varint(0);
    w_t10.write_varint(1);
    w_t10.write_u8(0); // Css
    w_t10.write_opt_varint(Some(1)); // raw = Some("flex") matches AST, forbidden on Tag 10 Ident!
    w_t10.write_u8(2); // Ident("flex")
    w_t10.write_varint(1);
    w_t10.write_varint(2);
    w_t10.write_bool(false);
    w_t10.write_u8(1 << 6);
    w_t10.write_varint(0);
    w_t10.write_u8(0);
    w_t10.write_bool(false);
    w_t10.write_u8(0);
    w_t10.write_u16(StandardProperty::Display as u16);
    w_t10.write_u8(10); // Ident
    w_t10.write_varint(0);
    let err_t10 = decode_inline_decls(w_t10.as_slice()).unwrap_err();
    assert!(
        err_t10
            .to_string()
            .contains("pool entry tag mismatch for Ident value"),
        "expected tag 10 mismatch, got {err_t10}"
    );
    assert!(CustomPropId::lookup_existing(s_t10_raw).is_none());

    // 3. Custom pool entry (kind 1) with Wide/Empty/wide-keyword raw or malformed author_raw rejected,
    //    each asserting its exact guard message so an earlier guard cannot mask it.
    let build_custom_pool_zci =
        |sentinel: &str,
         checked: bool,
         has_var_or_attr: bool,
         raw: &str,
         author_raw: &str,
         write_val: &dyn Fn(&mut BlobWriter)| {
            let mut w = BlobWriter::new();
            w.write_bytes(&MAGIC_INLINE);
            w.write_u32(BLOB_ABI_HASH);
            w.write_u32(0);
            w.write_varint(3);
            for s in [sentinel, raw, author_raw] {
                w.write_varint(s.len());
                w.write_bytes(s.as_bytes());
            }
            w.write_varint(1);
            w.write_varint(0);
            w.write_varint(1);
            w.write_u8(1); // Custom
            w.write_bool(has_var_or_attr);
            w.write_varint(1); // raw
            w.write_varint(2); // author_raw
            write_val(&mut w);
            w.write_varint(1);
            w.write_bool(checked);
            w.write_u8(1 << 6);
            w.write_varint(0);
            w.write_u8(14); // CustomRaw
            w.write_varint(0);
            w.into_bytes()
        };
    let custom_bad_cases: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "--sec-cust-wide-val",
            "empty or CSS-wide custom property must use inline Value",
            build_custom_pool_zci("--sec-cust-wide-val", false, false, "1px", "1px", &|w| {
                w.write_u8(1); // CssValue::Wide
                w.write_u8(4); // RevertLayer
            }),
        ),
        (
            "--sec-cust-empty-val",
            "empty or CSS-wide custom property must use inline Value",
            build_custom_pool_zci("--sec-cust-empty-val", false, false, "1px", "1px", &|w| {
                w.write_u8(0); // CssValue::Empty
            }),
        ),
        (
            "--sec-cust-wide-raw",
            "CSS-wide keyword custom property must use inline Value",
            build_custom_pool_zci(
                "--sec-cust-wide-raw",
                false,
                false,
                "revert-layer",
                "revert-layer",
                &|w| {
                    w.write_u8(4); // Number(1.0) passes read_css_value -> author_raw == raw -> hits raw-side wide guard directly
                    w.write_f64(1.0);
                },
            ),
        ),
        (
            "--sec-cust-wide-author",
            "CSS-wide keyword custom property must use inline Value",
            build_custom_pool_zci(
                "--sec-cust-wide-author",
                true,
                false,
                "1px",
                "initial",
                &|w| {
                    w.write_u8(6); // Dimension 1px matches raw = "1px"
                    w.write_f64(1.0);
                    w.write_u8(0);
                },
            ),
        ),
        (
            "--sec-cust-bad-raw",
            "invalid custom property raw value syntax",
            build_custom_pool_zci("--sec-cust-bad-raw", false, true, "var()", "var()", &|w| {
                w.write_u8(17); // RawTokens("var()") — author_raw == raw so raw-side syntax guard fires directly
                w.write_varint(1);
            }),
        ),
        (
            "--sec-cust-bad-author-fc",
            "invalid custom property raw value syntax",
            build_custom_pool_zci(
                "--sec-cust-bad-author-fc",
                false,
                false,
                "1px",
                "red; !important",
                &|w| {
                    w.write_u8(6);
                    w.write_f64(1.0);
                    w.write_u8(0);
                },
            ),
        ),
        (
            "--sec-cust-bad-author-cur",
            "invalid custom property raw value syntax",
            build_custom_pool_zci(
                "--sec-cust-bad-author-cur",
                true,
                false,
                "1px",
                "var()",
                &|w| {
                    w.write_u8(6);
                    w.write_f64(1.0);
                    w.write_u8(0);
                },
            ),
        ),
    ];
    for (sentinel, expected_msg, blob) in custom_bad_cases {
        let err = decode_inline_decls(&blob).expect_err(&format!("{sentinel} must fail"));
        assert!(
            err.to_string().contains(expected_msg),
            "{sentinel}: expected {expected_msg:?}, got {err}"
        );
        assert!(CustomPropId::lookup_existing(sentinel).is_none());
    }

    // 4. Duplicate custom property names at distinct table indices rejected
    let s_dup = "--sec-dup-custom-table";
    let mut w_dup = BlobWriter::new();
    w_dup.write_bytes(&MAGIC_INLINE);
    w_dup.write_u32(BLOB_ABI_HASH);
    w_dup.write_u32(0);
    w_dup.write_varint(1);
    w_dup.write_varint(s_dup.len());
    w_dup.write_bytes(s_dup.as_bytes());
    w_dup.write_varint(2); // 2 custom props pointing to same string 0!
    w_dup.write_varint(0);
    w_dup.write_varint(0);
    w_dup.write_varint(0);
    w_dup.write_varint(2);
    for idx in [0usize, 1] {
        w_dup.write_bool(false);
        w_dup.write_u8(1 << 6);
        w_dup.write_varint(idx);
        w_dup.write_u8(0);
    }
    assert!(decode_inline_decls(w_dup.as_slice()).is_err());
    assert!(CustomPropId::lookup_existing(s_dup).is_none());
}

#[test]
fn descendant_filter_budget_blocks_forged_fanout_and_preserves_valid_multi_site_roundtrips() {
    // 1. Anchor-position 65× `:is(.a, .x) > .big` with `label = Some("a")` and `checked_current = true` (Strict!)
    let s_anchor = "--sec-df-anchor-strict-65";
    let big = "b".repeat(4_096);
    let mut w_anchor = BlobWriter::new();
    w_anchor.write_bytes(&MAGIC_SHEET);
    w_anchor.write_u32(BLOB_ABI_HASH);
    w_anchor.write_u8(1); // checked_current = true
    w_anchor.write_u32(0);
    w_anchor.write_varint(4);
    for s in [s_anchor, "a", "x", &big] {
        w_anchor.write_varint(s.len());
        w_anchor.write_bytes(s.as_bytes());
    }
    w_anchor.write_varint(1);
    w_anchor.write_varint(0); // s_anchor
    w_anchor.write_varint(0); // pool
    w_anchor.write_varint(1); // 1 rule
    w_anchor.write_u8(0); // match_subject_directly = false
    w_anchor.write_opt_varint(None); // layer
    w_anchor.write_opt_varint(Some(1)); // label = Some("a")
    w_anchor.write_varint(1); // 1 ComplexSelector
    // head: 65 copies of :is(.a, .x)
    w_anchor.write_u8(0);
    w_anchor.write_varint(65);
    for _ in 0..65 {
        w_anchor.write_u8(4); // PseudoClass
        w_anchor.write_u8(52); // Is
        w_anchor.write_varint(2); // 2 branches: .a, .x
        for cls_idx in [1usize, 2] {
            w_anchor.write_u8(0);
            w_anchor.write_varint(1);
            w_anchor.write_u8(1); // Class
            w_anchor.write_varint(cls_idx);
            w_anchor.write_bool(false);
            w_anchor.write_varint(0);
        }
    }
    w_anchor.write_bool(false);
    // tail: Child `>` + 400 copies of Class(big)
    w_anchor.write_varint(1);
    w_anchor.write_u8(1); // Child
    w_anchor.write_u8(0);
    w_anchor.write_varint(400);
    for _ in 0..400 {
        w_anchor.write_u8(1);
        w_anchor.write_varint(3); // big
    }
    w_anchor.write_bool(false);
    w_anchor.write_varint(0); // conditions
    w_anchor.write_varint(1); // 1 decl referencing s_anchor
    w_anchor.write_u8(1 << 6);
    w_anchor.write_varint(0);
    w_anchor.write_u8(0);
    for _ in 0..5 {
        w_anchor.write_varint(0);
    }
    let anchor_bytes = w_anchor.into_bytes();
    let err_strict =
        decode_compiled_sheet_with_mode(&anchor_bytes, SelectorCheckMode::Strict, true).expect_err(
            "anchor-position 65x fanout bomb must fail decoded memory budget in Strict",
        );
    assert!(
        format!("{err_strict:?}").contains("budget"),
        "expected budget error, got {err_strict:?}"
    );
    assert!(CustomPropId::lookup_existing(s_anchor).is_none());

    // 2. Nested `:is(65× :is(.A .B, .B))` bomb via public FULL_CASCADE encode -> decode
    let big_a = "a".repeat(8_000);
    let big_b = "b".repeat(8_000);
    let nested_site = format!(":is(.{big_a} .{big_b}, .{big_b})");
    let nested_css = format!(":is({}) {{ color: red; }}", nested_site.repeat(65));
    let nested_sheet = CompiledSheet::parse_css(&nested_css, CapabilityMatrix::FULL_CASCADE)
        .expect("nested 65-site CSS parses");
    let nested_blob = encode_compiled_sheet(&nested_sheet);
    let err_nested = decode_compiled_sheet(&nested_blob)
        .expect_err("nested 65-site fanout bomb must hit decoded memory budget");
    assert!(
        format!("{err_nested:?}").contains("budget"),
        "expected budget error, got {err_nested:?}"
    );

    // 3. Valid FULL_CASCADE 7 direct mixed sites with 4 KiB class names round-trips cleanly
    let valid_a = "a".repeat(4_096);
    let valid_b = "b".repeat(4_096);
    let valid_site = format!(":is(.{valid_a} .{valid_b}, .{valid_b})");
    let valid_7_css = format!("{} {{ color: red; }}", valid_site.repeat(7));
    let valid_7 = CompiledSheet::parse_css(&valid_7_css, CapabilityMatrix::FULL_CASCADE)
        .expect("valid 7-site FULL_CASCADE parses");
    let valid_7_blob = encode_compiled_sheet(&valid_7);
    let decoded_7 = decode_compiled_sheet(&valid_7_blob)
        .expect("valid 7-site FULL_CASCADE must not be overcharged past budget");
    assert_eq!(encode_compiled_sheet(&decoded_7), valid_7_blob);

    // 4. Valid FULL_CASCADE 7 mixed sites + 2,000 class simples round-trips cleanly
    let mut classes = String::new();
    for i in 0..2_000 {
        use std::fmt::Write as _;
        let _ = write!(classes, ".c{i}");
    }
    let valid_many_css = format!(
        ".t{}{classes} {{ padding-top: 4px; }}",
        ":is(.a .b,.c)".repeat(7)
    );
    let valid_many = CompiledSheet::parse_css(&valid_many_css, CapabilityMatrix::FULL_CASCADE)
        .expect("valid 7-site + 2000-class FULL_CASCADE parses");
    let valid_many_blob = encode_compiled_sheet(&valid_many);
    let decoded_many = decode_compiled_sheet(&valid_many_blob)
        .expect("valid 7-site + 2000-class FULL_CASCADE must decode");
    assert_eq!(encode_compiled_sheet(&decoded_many), valid_many_blob);
}

#[test]
fn non_ascii_whitespace_custom_prop_roundtrips_and_comment_only_custom_rejected() {
    // 1. Valid CSS Syntax Level 3 non-ASCII whitespace identifiers (`U+00A0`, `U+3000`)
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        for ch in ['\u{00A0}', '\u{3000}'] {
            let sheet_css = format!(".box {{ --nbsp: {ch}; }}");
            let sheet =
                CompiledSheet::parse_css(&sheet_css, matrix).expect("non-ASCII custom prop parses");
            let blob = encode_compiled_sheet(&sheet);
            let dec = decode_compiled_sheet(&blob)
                .expect("non-ASCII whitespace custom prop ZCS1 must round-trip");
            assert_eq!(encode_compiled_sheet(&dec), blob);

            let inline_css = format!("--nbsp: {ch}");
            let inline =
                InlineDecl::parse_css(&inline_css, matrix).expect("non-ASCII inline prop parses");
            let iblob = encode_inline_decls(&inline);
            let idec = decode_inline_decls(&iblob)
                .expect("non-ASCII whitespace custom prop ZCI1 must round-trip");
            assert_eq!(idec, inline);
        }
    }

    // 2. Forged comment-only `"/*c*/"` and ASCII-whitespace-only `"   "` Custom pool entries rejected
    for (sentinel, bad_raw) in [
        ("--sec-cust-comment-only", "/*c*/"),
        ("--sec-cust-ascii-ws", "   "),
    ] {
        let mut w = BlobWriter::new();
        w.write_bytes(&MAGIC_INLINE);
        w.write_u32(BLOB_ABI_HASH);
        w.write_u32(0);
        w.write_varint(3);
        for s in [sentinel, bad_raw, "x"] {
            w.write_varint(s.len());
            w.write_bytes(s.as_bytes());
        }
        w.write_varint(1);
        w.write_varint(0);
        w.write_varint(1);
        w.write_u8(1); // Custom
        w.write_bool(false);
        w.write_varint(1); // raw = bad_raw
        w.write_varint(1); // author_raw = bad_raw
        w.write_u8(2); // Ident("x")
        w.write_varint(2);
        w.write_varint(1);
        w.write_bool(false);
        w.write_u8(1 << 6);
        w.write_varint(0);
        w.write_u8(14);
        w.write_varint(0);
        assert!(decode_inline_decls(w.as_slice()).is_err());
        assert!(CustomPropId::lookup_existing(sentinel).is_none());
    }
}

#[test]
fn raw_ast_consistency_color_raw_unused_strings_and_full_pool_tag_coverage() {
    // 1. Patching `raw` string in encoded `color: var(--a)` to `var(--b)` must be rejected
    let decls = InlineDecl::parse_css("color: var(--a)", CapabilityMatrix::CURRENT)
        .expect("parse var(--a)");
    let mut patched = encode_inline_decls(&decls);
    let needle = b"var(--a)";
    let pos = patched
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("raw var(--a) in string table");
    patched[pos..pos + needle.len()].copy_from_slice(b"var(--b)");
    assert!(
        decode_inline_decls(&patched).is_err(),
        "forged raw disagreeing with wire CssValue::Var must be rejected"
    );

    // 2. Forged `fallback_raw` disagreeing with decoded `fallback` AST (via MediaFeature::Other so pool raw does not mask it)
    let s_fb = "--sec-forged-fb-raw";
    let b_fb = build_zcs1_with_media_other_value(s_fb, &["--a", "2px"], |w| {
        w.write_u8(8); // CssValue::Var
        w.write_varint(3); // "--a"
        w.write_bool(true); // has fallback
        w.write_u8(6); // Dimension 1px (disagrees with fallback_raw "2px"!)
        w.write_f64(1.0);
        w.write_u8(0); // Unit::Px
        w.write_opt_varint(Some(4)); // "2px"
    });
    let err_fb = decode_compiled_sheet(&b_fb).unwrap_err();
    assert!(
        err_fb.to_string().contains("fallback_raw disagrees"),
        "expected fallback_raw disagrees error, got {err_fb}"
    );
    assert!(CustomPropId::lookup_existing(s_fb).is_none());

    // 3. Forged `PoolEntry::Custom` where `author_raw` disagrees with `raw`
    let s_auth_diff = "--sec-cust-author-disagree";
    let mut w_auth = BlobWriter::new();
    w_auth.write_bytes(&MAGIC_INLINE);
    w_auth.write_u32(BLOB_ABI_HASH);
    w_auth.write_u32(0);
    w_auth.write_varint(3);
    for s in [s_auth_diff, "1px", "2px"] {
        w_auth.write_varint(s.len());
        w_auth.write_bytes(s.as_bytes());
    }
    w_auth.write_varint(1);
    w_auth.write_varint(0);
    w_auth.write_varint(1);
    w_auth.write_u8(1); // Custom
    w_auth.write_bool(false);
    w_auth.write_varint(1); // raw = "1px"
    w_auth.write_varint(2); // author_raw = "2px"
    w_auth.write_u8(6); // Dimension 1px
    w_auth.write_f64(1.0);
    w_auth.write_u8(0);
    w_auth.write_varint(1);
    w_auth.write_bool(false);
    w_auth.write_u8(1 << 6);
    w_auth.write_varint(0);
    w_auth.write_u8(14);
    w_auth.write_varint(0);
    assert!(decode_inline_decls(w_auth.as_slice()).is_err());
    assert!(CustomPropId::lookup_existing(s_auth_diff).is_none());

    // 4. Forged `CssColor::Named` with mismatched `raw` text rejected
    let s_col_raw = "--sec-bad-color-raw";
    let b_col_raw = build_zci1_with_pool_value(
        s_col_raw,
        &["not-a-color"],
        false,
        StandardProperty::Color,
        13,
        |w| {
            w.write_u8(7); // Color
            w.write_u8(1); // Named
            w.write_u8(0); // first named color
            w.write_opt_varint(Some(1)); // "not-a-color"
        },
    );
    assert!(decode_inline_decls(&b_col_raw).is_err());
    assert!(CustomPropId::lookup_existing(s_col_raw).is_none());

    // 5. Unreferenced string table padding entry rejected in ZCS1 and ZCI1
    let s_pad_zci = "--sec-unused-str-zci";
    let mut w_pad = BlobWriter::new();
    w_pad.write_bytes(&MAGIC_INLINE);
    w_pad.write_u32(BLOB_ABI_HASH);
    w_pad.write_u32(0);
    w_pad.write_varint(2);
    for s in [s_pad_zci, "dead-padding"] {
        w_pad.write_varint(s.len());
        w_pad.write_bytes(s.as_bytes());
    }
    w_pad.write_varint(1);
    w_pad.write_varint(0);
    w_pad.write_varint(0); // pool
    w_pad.write_varint(1);
    w_pad.write_bool(false);
    w_pad.write_u8(1 << 6);
    w_pad.write_varint(0);
    w_pad.write_u8(0);
    assert!(decode_inline_decls(w_pad.as_slice()).is_err());
    assert!(CustomPropId::lookup_existing(s_pad_zci).is_none());

    // 6. Full tag-13 (Complex) rejection coverage for Var (with valid matching pool raw so read_pool_table succeeds)
    //    and Calc + tag-10 non-Ident rejection
    let s_t13_var = "--sec-tag13-var";
    let mut w_t13_var = BlobWriter::new();
    w_t13_var.write_bytes(&MAGIC_INLINE);
    w_t13_var.write_u32(BLOB_ABI_HASH);
    w_t13_var.write_u32(0);
    w_t13_var.write_varint(3);
    for s in [s_t13_var, "--x", "var(--x)"] {
        w_t13_var.write_varint(s.len());
        w_t13_var.write_bytes(s.as_bytes());
    }
    w_t13_var.write_varint(1);
    w_t13_var.write_varint(0);
    w_t13_var.write_varint(1);
    w_t13_var.write_u8(0); // Css
    w_t13_var.write_opt_varint(Some(2)); // raw = Some("var(--x)") -> passes read_pool_table!
    w_t13_var.write_u8(8); // Var("--x")
    w_t13_var.write_varint(1);
    w_t13_var.write_bool(false);
    w_t13_var.write_opt_varint(None);
    w_t13_var.write_varint(2);
    w_t13_var.write_bool(false);
    w_t13_var.write_u8(1 << 6);
    w_t13_var.write_varint(0);
    w_t13_var.write_u8(0);
    w_t13_var.write_bool(false);
    w_t13_var.write_u8(0);
    w_t13_var.write_u16(StandardProperty::Color as u16);
    w_t13_var.write_u8(13); // Complex tag on Var entry -> must hit tag 13 mismatch!
    w_t13_var.write_varint(0);
    let err_t13_var = decode_inline_decls(w_t13_var.as_slice()).unwrap_err();
    assert!(
        err_t13_var
            .to_string()
            .contains("pool entry tag mismatch for Complex value"),
        "expected tag 13 mismatch for Var, got {err_t13_var}"
    );
    assert!(CustomPropId::lookup_existing(s_t13_var).is_none());

    let s_t13_calc = "--sec-tag13-calc";
    let b_t13_calc =
        build_zci1_with_pool_value(s_t13_calc, &[], false, StandardProperty::Width, 13, |w| {
            w.write_u8(9); // Calc
            w.write_u8(0); // Number(1.0)
            w.write_f64(1.0);
        });
    assert!(decode_inline_decls(&b_t13_calc).is_err());
    assert!(CustomPropId::lookup_existing(s_t13_calc).is_none());

    let s_t10_num = "--sec-tag10-non-ident";
    let b_t10_num =
        build_zci1_with_pool_value(s_t10_num, &[], false, StandardProperty::Width, 10, |w| {
            w.write_u8(4); // Number(1.0) on tag 10 Ident!
            w.write_f64(1.0);
        });
    assert!(decode_inline_decls(&b_t10_num).is_err());
    assert!(CustomPropId::lookup_existing(s_t10_num).is_none());
}

#[test]
fn property_union_relation_pool_cap_media_multi_query_and_linear_descendant_pruning() {
    // 1. Multi-query `@media` with two individually 64-op queries round-trips cleanly
    let q64 = (0..65)
        .map(|_| "(min-width: 1px)")
        .collect::<Vec<_>>()
        .join(" and ");
    let mq_sheet = CompiledSheet::parse_css(
        &format!("@media {q64}, {q64} {{ .x {{ color: red; }} }}"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("two 64-op media queries parse");
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&mq_sheet))
            .expect("multi-query 64-op media rule must round-trip")
            .rule_count(),
        1
    );

    // 2. `@property` `Union` zero-clone validation, bounded error summary, & O(|Union| + |raw_init|) single-pass tokenization
    let ctrl_64k = "\x01".repeat(65_536);
    let s_prop_oom = "--sec-prop-union-ctrl";
    let mut w_pu = BlobWriter::new();
    w_pu.write_bytes(&MAGIC_SHEET);
    w_pu.write_u32(BLOB_ABI_HASH);
    w_pu.write_u8(1);
    w_pu.write_u32(0);
    w_pu.write_varint(3);
    for s in [s_prop_oom, ctrl_64k.as_str(), "1px"] {
        w_pu.write_varint(s.len());
        w_pu.write_bytes(s.as_bytes());
    }
    w_pu.write_varint(1);
    w_pu.write_varint(0);
    w_pu.write_varint(0);
    w_pu.write_varint(0); // rules
    w_pu.write_varint(1); // 1 @property with 200 Union(Ident(64 KiB ctrl)) branches
    w_pu.write_varint(0);
    w_pu.write_u8(17); // Union
    w_pu.write_varint(200);
    for _ in 0..200 {
        w_pu.write_u8(16);
        w_pu.write_varint(1);
    }
    w_pu.write_bool(false);
    w_pu.write_opt_varint(Some(2));
    w_pu.write_varint(0);
    w_pu.write_opt_varint(None);
    for _ in 0..4 {
        w_pu.write_varint(0);
    }
    let err_pu = decode_compiled_sheet(w_pu.as_slice()).unwrap_err();
    let err_pu_msg = err_pu.to_string();
    assert!(
        err_pu_msg.len() < 1_024 && err_pu_msg.contains("does not match the declared"),
        "error diagnostic must be bounded and hit initial-value mismatch, got: {err_pu_msg}"
    );
    assert!(CustomPropId::lookup_existing(s_prop_oom).is_none());

    let floats_64k = "1.5 ".repeat(16_384);
    let s_prop_quad = "--sec-prop-union-quad";
    let mut w_pq = BlobWriter::new();
    w_pq.write_bytes(&MAGIC_SHEET);
    w_pq.write_u32(BLOB_ABI_HASH);
    w_pq.write_u8(1);
    w_pq.write_u32(0);
    w_pq.write_varint(2);
    for s in [s_prop_quad, floats_64k.as_str()] {
        w_pq.write_varint(s.len());
        w_pq.write_bytes(s.as_bytes());
    }
    w_pq.write_varint(1);
    w_pq.write_varint(0);
    w_pq.write_varint(0);
    w_pq.write_varint(0);
    w_pq.write_varint(1); // 1 @property with 100,000 Integer branches
    w_pq.write_varint(0);
    w_pq.write_u8(17);
    w_pq.write_varint(100_000);
    for _ in 0..100_000 {
        w_pq.write_u8(6); // Integer
    }
    w_pq.write_bool(false);
    w_pq.write_opt_varint(Some(1));
    w_pq.write_varint(0);
    w_pq.write_opt_varint(None);
    for _ in 0..4 {
        w_pq.write_varint(0);
    }
    let t_pq = std::time::Instant::now();
    let err_pq = decode_compiled_sheet(w_pq.as_slice())
        .unwrap_err()
        .to_string();
    assert!(
        err_pq.contains("does not match the declared"),
        "expected initial-value mismatch, got: {err_pq}"
    );
    assert!(
        t_pq.elapsed() < std::time::Duration::from_secs(5),
        "100k Union branches must tokenize initial-value once, took {:?}",
        t_pq.elapsed()
    );
    assert!(CustomPropId::lookup_existing(s_prop_quad).is_none());

    // 3. Oversized ancestor compounds (> 64 KiB) bypass CompoundPool via structural fallback with zero global pool growth,
    //    and `CompoundPool::with_limits` enforces cumulative byte cap atomically.
    let big_128k = "h".repeat(128 * 1024);
    let big_rel_css = format!(".{big_128k} .leaf {{ padding-top: 7px; }}");
    let big_rel_sheet =
        CompiledSheet::parse_css(&big_rel_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let decoded_rel = decode_compiled_sheet(&encode_compiled_sheet(&big_rel_sheet))
        .expect("oversized ancestor compound must fall back structurally and round-trip");
    assert_eq!(decoded_rel.rule_count(), 1);
    assert!(decoded_rel.relation_deps().has_structural_selectors);

    let mut small_pool = super::super::relation::CompoundPool::with_limits(64, 512);
    let c1 = zenui_css_value_parse::selector::CompoundSelector {
        element: None,
        simples: vec![zenui_css_value_parse::selector::SimpleSelector::Class(
            "a".repeat(300),
        )],
        pseudo_element: None,
    };
    let c2 = zenui_css_value_parse::selector::CompoundSelector {
        element: None,
        simples: vec![zenui_css_value_parse::selector::SimpleSelector::Class(
            "b".repeat(300),
        )],
        pseudo_element: None,
    };
    assert!(small_pool.try_intern_batch(&[c1, c2]).is_err());
    assert_eq!(small_pool.len(), 0);

    // 4. `sheet_descendant` ReachTable + sibling-only ascent finishes 500-deep `:is(.x, :is(... .p .c:hover×2000))` in linear time
    let t_desc = std::time::Instant::now();
    let mut w_desc = BlobWriter::new();
    w_desc.write_bytes(&MAGIC_SHEET);
    w_desc.write_u32(BLOB_ABI_HASH);
    w_desc.write_u8(0);
    w_desc.write_u32(0);
    w_desc.write_varint(4);
    for s in ["--sec-desc-linear", "x", "p", "c"] {
        w_desc.write_varint(s.len());
        w_desc.write_bytes(s.as_bytes());
    }
    w_desc.write_varint(1);
    w_desc.write_varint(0);
    w_desc.write_varint(0);
    w_desc.write_varint(1); // 1 rule
    w_desc.write_u8(0);
    w_desc.write_opt_varint(None);
    w_desc.write_opt_varint(None);
    w_desc.write_varint(1); // 1 complex selector
    for _ in 0..500 {
        w_desc.write_u8(0); // no element
        w_desc.write_varint(1); // 1 simple: :is(.x, <next>)
        w_desc.write_u8(4); // PseudoClass
        w_desc.write_u8(52); // Is
        w_desc.write_varint(2); // 2 branches
        // Branch 0: .x
        w_desc.write_u8(0);
        w_desc.write_varint(1);
        w_desc.write_u8(1);
        w_desc.write_varint(1);
        w_desc.write_bool(false);
        w_desc.write_varint(0);
    }
    // Innermost branch: .p .c:hover×2000
    w_desc.write_u8(0);
    w_desc.write_varint(1);
    w_desc.write_u8(1);
    w_desc.write_varint(2); // .p
    w_desc.write_bool(false);
    w_desc.write_varint(1); // tail = [(Descendant, .c:hover×2000)]
    w_desc.write_u8(0); // Descendant
    w_desc.write_u8(0);
    w_desc.write_varint(2_001);
    w_desc.write_u8(1);
    w_desc.write_varint(3); // .c
    for _ in 0..2_000 {
        w_desc.write_u8(4); // PseudoClass
        w_desc.write_u8(0); // Hover
    }
    w_desc.write_bool(false);
    for _ in 0..500 {
        w_desc.write_bool(false);
        w_desc.write_varint(0);
    }
    w_desc.write_varint(0);
    w_desc.write_varint(1);
    w_desc.write_u8(1 << 6);
    w_desc.write_varint(0);
    w_desc.write_u8(0);
    for _ in 0..5 {
        w_desc.write_varint(0);
    }
    let decoded_desc = decode_compiled_sheet(w_desc.as_slice())
        .expect("500-deep mixed :is() must prune cleanly in linear time");
    assert_eq!(decoded_desc.rule_count(), 1);
    assert!(
        t_desc.elapsed() < std::time::Duration::from_secs(5),
        "500-deep descendant pruning must be linear, took {:?}",
        t_desc.elapsed()
    );

    // 5. Wide `List` (200k items) hits `MAX_ENCODED_KEY_BYTES` in `O(depth)` encoder stack without OOM,
    //    and wide mixed selector (`.a .c×40k, .p`) prunes cleanly in `O(depth)` cursor stack.
    let mut w_wide_val = BlobWriter::new();
    w_wide_val.write_bytes(&MAGIC_INLINE);
    w_wide_val.write_u32(BLOB_ABI_HASH);
    w_wide_val.write_u32(0);
    w_wide_val.write_varint(1);
    w_wide_val.write_varint(1);
    w_wide_val.write_bytes(b"a");
    w_wide_val.write_varint(0);
    w_wide_val.write_varint(1);
    w_wide_val.write_u8(0);
    w_wide_val.write_opt_varint(None);
    w_wide_val.write_u8(12); // CssValue::List
    w_wide_val.write_u8(0); // Space
    w_wide_val.write_varint(200_000);
    for _ in 0..200_000 {
        w_wide_val.write_u8(2); // Ident("a")
        w_wide_val.write_varint(0);
    }
    w_wide_val.write_varint(1);
    w_wide_val.write_bool(false);
    w_wide_val.write_u8(0);
    w_wide_val.write_u16(StandardProperty::FontFamily as u16);
    w_wide_val.write_u8(13);
    w_wide_val.write_varint(0);
    assert!(matches!(
        decode_inline_decls(w_wide_val.as_slice()),
        Err(super::super::sheet::SheetParseError::Intern(
            super::super::value::DeclInternError::ValueCapacity
        ))
    ));

    let mut w_wide_sel = BlobWriter::new();
    w_wide_sel.write_bytes(&MAGIC_SHEET);
    w_wide_sel.write_u32(BLOB_ABI_HASH);
    w_wide_sel.write_u8(0);
    w_wide_sel.write_u32(0);
    w_wide_sel.write_varint(3);
    for s in ["a", "c", "p"] {
        w_wide_sel.write_varint(s.len());
        w_wide_sel.write_bytes(s.as_bytes());
    }
    w_wide_sel.write_varint(0);
    w_wide_sel.write_varint(0);
    w_wide_sel.write_varint(1); // 1 rule with `.a .c×40000, .p`
    w_wide_sel.write_u8(0);
    w_wide_sel.write_opt_varint(None);
    w_wide_sel.write_opt_varint(None);
    w_wide_sel.write_varint(2);
    // selector 0: `.a .c×40000`
    w_wide_sel.write_u8(0);
    w_wide_sel.write_varint(1);
    w_wide_sel.write_u8(1);
    w_wide_sel.write_varint(0);
    w_wide_sel.write_bool(false);
    w_wide_sel.write_varint(1);
    w_wide_sel.write_u8(0); // Descendant
    w_wide_sel.write_u8(0);
    w_wide_sel.write_varint(40_000);
    for _ in 0..40_000 {
        w_wide_sel.write_u8(1);
        w_wide_sel.write_varint(1);
    }
    w_wide_sel.write_bool(false);
    // selector 1: `.p`
    w_wide_sel.write_u8(0);
    w_wide_sel.write_varint(1);
    w_wide_sel.write_u8(1);
    w_wide_sel.write_varint(2);
    w_wide_sel.write_bool(false);
    w_wide_sel.write_varint(0);
    w_wide_sel.write_varint(0);
    w_wide_sel.write_varint(0);
    for _ in 0..5 {
        w_wide_sel.write_varint(0);
    }
    let decoded_wide =
        decode_compiled_sheet(w_wide_sel.as_slice()).expect("wide mixed selector decodes cleanly");
    assert_eq!(decoded_wide.rule_count(), 1);
    assert!(decoded_wide.targets_descendants());

    // 6. Universal `@property` (`syntax: "*"`) enforces single-source `<declaration-value>` validation
    //    (rejects top-level `!` / `!important` and nesting > `MAX_VALUE_DEPTH = 64` in both CURRENT and FULL_CASCADE).
    let deep_1000 = format!("{}{}", "(".repeat(1_000), ")".repeat(1_000));
    let bad_universal_cases: [(&str, &str); 4] = [
        ("--sec-univ-imp", "red !important"),
        ("--sec-univ-wide-imp", "initial !important"),
        ("--sec-univ-bang", "foo !"),
        ("--sec-univ-deep", deep_1000.as_str()),
    ];
    for &(sentinel_name, bad_init) in &bad_universal_cases {
        for checked_current in [true, false] {
            let mut w = BlobWriter::new();
            w.write_bytes(&MAGIC_SHEET);
            w.write_u32(BLOB_ABI_HASH);
            w.write_u8(u8::from(checked_current));
            w.write_u32(0);
            w.write_varint(2);
            for s in [sentinel_name, bad_init] {
                w.write_varint(s.len());
                w.write_bytes(s.as_bytes());
            }
            w.write_varint(1);
            w.write_varint(0);
            w.write_varint(0);
            w.write_varint(0);
            w.write_varint(1); // 1 @property with Universal syntax
            w.write_varint(0);
            w.write_u8(0); // PropertySyntax::Universal
            w.write_bool(false);
            w.write_opt_varint(Some(1));
            w.write_varint(0);
            w.write_opt_varint(None);
            for _ in 0..4 {
                w.write_varint(0);
            }
            let err = decode_compiled_sheet(w.as_slice()).unwrap_err().to_string();
            if checked_current {
                assert!(
                    err.contains("balanced declaration value"),
                    "CURRENT universal `{bad_init}` must hit universal initial-value guard, got: {err}"
                );
            } else {
                assert!(
                    err.contains("FULL_CASCADE"),
                    "FULL_CASCADE universal `{bad_init}` must hit FULL_CASCADE @property guard, got: {err}"
                );
            }
            assert!(CustomPropId::lookup_existing(sentinel_name).is_none());
        }
    }
    // Positive control: exact `MAX_VALUE_DEPTH = 64` balanced parens round-trips cleanly.
    let ok_depth_64 = format!("{}{}", "(".repeat(64), ")".repeat(64));
    let ok_univ_sheet = CompiledSheet::parse_css(
        &format!(r#"@property --sec-univ-d64-ok {{ syntax: "*"; inherits: false; initial-value: {ok_depth_64}; }}"#),
        CapabilityMatrix::CURRENT,
    )
    .expect("depth-64 universal initial-value is valid");
    let ok_univ_dec = decode_compiled_sheet(&encode_compiled_sheet(&ok_univ_sheet))
        .expect("depth-64 universal initial-value round-trips cleanly");
    assert_eq!(ok_univ_dec.property_count(), 1);
}
