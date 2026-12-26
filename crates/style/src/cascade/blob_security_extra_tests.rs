//! `ZCS1` / `ZCI1` 精确字节预算、深层迭代树匹配器与规范池标签不变量扩展安全回归测试。

use std::sync::Arc;

use super::super::blob_codec::{BLOB_ABI_HASH, BlobWriter, MAGIC_INLINE, MAGIC_SHEET};
use super::super::capability::CapabilityMatrix;
use super::super::computed::Inherited;
use super::super::facts::{ElementTree, Environment, Facts, NodeFacts, PseudoStateFlags};
use super::super::property::{CustomPropId, StandardProperty};
use super::super::sheet::{CompiledSheet, StyleLayers};
use super::super::{InlineDecl, encode_compiled_sheet, encode_inline_decls};
use super::security_tests::{build_zci1_with_pool_value, build_zcs1_single_rule};
use super::{decode_compiled_sheet, decode_inline_decls};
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
        &["red"],
        false,
        StandardProperty::Color,
        13,
        |w| {
            w.write_u8(2); // Ident
            w.write_varint(1);
        },
    );
    assert!(decode_inline_decls(&b_t13_id).is_err());
    assert!(CustomPropId::lookup_existing(s_t13_id).is_none());

    // 2. Tag 10 (Ident) carrying raw = Some(...) must be rejected
    let s_t10_raw = "--sec-tag10-with-raw";
    let mut w_t10 = BlobWriter::new();
    w_t10.write_bytes(&MAGIC_INLINE);
    w_t10.write_u32(BLOB_ABI_HASH);
    w_t10.write_varint(2);
    for s in [s_t10_raw, "red"] {
        w_t10.write_varint(s.len());
        w_t10.write_bytes(s.as_bytes());
    }
    w_t10.write_varint(1);
    w_t10.write_varint(0);
    w_t10.write_varint(1);
    w_t10.write_u8(0); // Css
    w_t10.write_opt_varint(Some(1)); // raw = Some("red") forbidden on Tag 10 Ident!
    w_t10.write_u8(2); // Ident("red")
    w_t10.write_varint(1);
    w_t10.write_varint(2);
    w_t10.write_bool(false);
    w_t10.write_u8(1 << 6);
    w_t10.write_varint(0);
    w_t10.write_u8(0);
    w_t10.write_bool(false);
    w_t10.write_u8(0);
    w_t10.write_u16(StandardProperty::Color as u16);
    w_t10.write_u8(10); // Ident
    w_t10.write_varint(0);
    assert!(decode_inline_decls(w_t10.as_slice()).is_err());
    assert!(CustomPropId::lookup_existing(s_t10_raw).is_none());

    // 3. Custom pool entry (kind 1) with Wide/Empty/wide-keyword raw or malformed author_raw rejected
    let build_custom_pool_zci =
        |sentinel: &str,
         checked: bool,
         raw: &str,
         author_raw: &str,
         write_val: &dyn Fn(&mut BlobWriter)| {
            let mut w = BlobWriter::new();
            w.write_bytes(&MAGIC_INLINE);
            w.write_u32(BLOB_ABI_HASH);
            w.write_varint(3);
            for s in [sentinel, raw, author_raw] {
                w.write_varint(s.len());
                w.write_bytes(s.as_bytes());
            }
            w.write_varint(1);
            w.write_varint(0);
            w.write_varint(1);
            w.write_u8(1); // Custom
            w.write_bool(false);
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
    let custom_bad_cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "--sec-cust-wide-val",
            build_custom_pool_zci("--sec-cust-wide-val", false, "1px", "1px", &|w| {
                w.write_u8(1); // CssValue::Wide
                w.write_u8(4); // RevertLayer
            }),
        ),
        (
            "--sec-cust-empty-val",
            build_custom_pool_zci("--sec-cust-empty-val", false, "1px", "1px", &|w| {
                w.write_u8(0); // CssValue::Empty
            }),
        ),
        (
            "--sec-cust-wide-raw",
            build_custom_pool_zci("--sec-cust-wide-raw", false, "revert-layer", "1px", &|w| {
                w.write_u8(4);
                w.write_f64(1.0);
            }),
        ),
        (
            "--sec-cust-wide-author",
            build_custom_pool_zci("--sec-cust-wide-author", true, "1px", "initial", &|w| {
                w.write_u8(4);
                w.write_f64(1.0);
            }),
        ),
        (
            "--sec-cust-bad-raw",
            build_custom_pool_zci("--sec-cust-bad-raw", false, "var()", "1px", &|w| {
                w.write_u8(4);
                w.write_f64(1.0);
            }),
        ),
        (
            "--sec-cust-bad-author-fc",
            build_custom_pool_zci(
                "--sec-cust-bad-author-fc",
                false,
                "1px",
                "red; !important",
                &|w| {
                    w.write_u8(4);
                    w.write_f64(1.0);
                },
            ),
        ),
        (
            "--sec-cust-bad-author-cur",
            build_custom_pool_zci("--sec-cust-bad-author-cur", true, "1px", "var()", &|w| {
                w.write_u8(4);
                w.write_f64(1.0);
            }),
        ),
    ];
    for (sentinel, blob) in custom_bad_cases {
        assert!(decode_inline_decls(&blob).is_err(), "{sentinel} must fail");
        assert!(CustomPropId::lookup_existing(sentinel).is_none());
    }

    // 4. Duplicate custom property names at distinct table indices rejected
    let s_dup = "--sec-dup-custom-table";
    let mut w_dup = BlobWriter::new();
    w_dup.write_bytes(&MAGIC_INLINE);
    w_dup.write_u32(BLOB_ABI_HASH);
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
