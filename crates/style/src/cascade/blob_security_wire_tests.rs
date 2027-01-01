//! `ZCS1` / `ZCI1` 预词法 OOM 阻断、并发类表池槽位预占、`Unit::Other` 规范性、
//! `url()`/CDO/CDC/`var()` 深度对齐、条件运算符计数与全标签穷尽不变量回归测试。

use std::sync::{
    Arc, Barrier, RwLock,
    atomic::{AtomicBool, Ordering},
};

use super::super::blob_codec::{BLOB_ABI_HASH, BlobWriter, MAGIC_INLINE, MAGIC_SHEET};
use super::super::capability::CapabilityMatrix;
use super::super::computed::Inherited;
use super::super::facts::{Environment, Facts, NodeFacts};
use super::super::property::{CustomPropId, StandardProperty};
use super::super::sheet::{CompiledSheet, SheetInternError, SheetParseError};
use super::super::sheet_intern::{ClassSheetPool, Sheet};
use super::super::types::{FixedPx, LengthPercentage, SizeValue};
use super::super::value::DeclInternError;
use super::super::{
    InlineDecl, Resolve, ResolveInput, StyleSet, ThemeGeneration, encode_compiled_sheet,
    encode_inline_decls,
};
use super::security_tests::{build_zci1_with_pool_value, build_zcs1_single_rule};
use super::{decode_compiled_sheet, decode_inline_decls};

#[test]
fn pre_tokenization_oom_unit_other_poisoning_and_class_pool_reservation() {
    // 1. Oversized Custom / Css raw and var() fallback_raw fail ValueCapacity BEFORE tokenization
    let big = "a ".repeat(1_000_000); // ~2 MiB raw string (> 64 KiB)
    let s_big_custom = "--sec-big-custom-raw";
    let mut w_bc = BlobWriter::new();
    w_bc.write_bytes(&MAGIC_INLINE);
    w_bc.write_u32(BLOB_ABI_HASH);
    w_bc.write_u32(0);
    w_bc.write_varint(2);
    for s in [s_big_custom, big.as_str()] {
        w_bc.write_varint(s.len());
        w_bc.write_bytes(s.as_bytes());
    }
    w_bc.write_varint(1);
    w_bc.write_varint(0);
    w_bc.write_varint(1);
    w_bc.write_u8(1); // Custom
    w_bc.write_bool(false);
    w_bc.write_varint(1); // raw = 2 MiB
    w_bc.write_varint(1); // author_raw = 2 MiB
    let err = decode_inline_decls(w_bc.as_slice()).expect_err("oversized custom raw must fail");
    assert!(matches!(
        err,
        SheetParseError::Intern(DeclInternError::ValueCapacity)
    ));
    assert!(CustomPropId::lookup_existing(s_big_custom).is_none());

    let s_big_css = "--sec-big-css-raw";
    let mut w_bcss = BlobWriter::new();
    w_bcss.write_bytes(&MAGIC_INLINE);
    w_bcss.write_u32(BLOB_ABI_HASH);
    w_bcss.write_u32(0);
    w_bcss.write_varint(2);
    for s in [s_big_css, big.as_str()] {
        w_bcss.write_varint(s.len());
        w_bcss.write_bytes(s.as_bytes());
    }
    w_bcss.write_varint(1);
    w_bcss.write_varint(0);
    w_bcss.write_varint(1);
    w_bcss.write_u8(0); // Css
    w_bcss.write_opt_varint(Some(1)); // raw = 2 MiB
    let err = decode_inline_decls(w_bcss.as_slice()).expect_err("oversized css raw must fail");
    assert!(matches!(
        err,
        SheetParseError::Intern(DeclInternError::ValueCapacity)
    ));
    assert!(CustomPropId::lookup_existing(s_big_css).is_none());

    // Oversized var() fallback_raw rejected before tokenization
    let s_big_fb = "--sec-big-var-fb";
    let b_big_fb = build_zci1_with_pool_value(
        s_big_fb,
        &["--x", big.as_str()],
        false,
        StandardProperty::Color,
        11,
        |w| {
            w.write_u8(8); // Var
            w.write_varint(1); // "--x"
            w.write_bool(true);
            w.write_u8(0); // Empty fallback
            w.write_opt_varint(Some(2)); // 2 MiB fallback_raw
        },
    );
    let err = decode_inline_decls(&b_big_fb).expect_err("oversized fallback_raw must fail");
    assert!(matches!(
        err,
        SheetParseError::Intern(DeclInternError::ValueCapacity)
    ));
    assert!(CustomPropId::lookup_existing(s_big_fb).is_none());

    // Non-canonical PoolEntry::Css raw (`/*c*/var(--a)`) rejected
    let s_noncanon = "--sec-noncanon-css-raw";
    let mut w_nc = BlobWriter::new();
    w_nc.write_bytes(&MAGIC_INLINE);
    w_nc.write_u32(BLOB_ABI_HASH);
    w_nc.write_u32(0);
    w_nc.write_varint(3);
    for s in [s_noncanon, "--a", "/*c*/var(--a)"] {
        w_nc.write_varint(s.len());
        w_nc.write_bytes(s.as_bytes());
    }
    w_nc.write_varint(1);
    w_nc.write_varint(0);
    w_nc.write_varint(1);
    w_nc.write_u8(0); // Css
    w_nc.write_opt_varint(Some(2)); // raw = "/*c*/var(--a)"
    w_nc.write_u8(8); // Var
    w_nc.write_varint(1); // "--a"
    w_nc.write_bool(false);
    w_nc.write_opt_varint(None);
    w_nc.write_varint(2);
    w_nc.write_bool(false);
    w_nc.write_u8(1 << 6);
    w_nc.write_varint(0);
    w_nc.write_u8(0);
    w_nc.write_bool(false);
    w_nc.write_u8(0);
    w_nc.write_u16(StandardProperty::Color as u16);
    w_nc.write_u8(11);
    w_nc.write_varint(0);
    assert!(decode_inline_decls(w_nc.as_slice()).is_err());
    assert!(CustomPropId::lookup_existing(s_noncanon).is_none());

    // 2. Concurrent ClassSheetPool reservation prevents 3-pool leaks on overflow, and releases on Err/panic
    let pool = Arc::new(RwLock::new(ClassSheetPool::default()));
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let pool_t1 = Arc::clone(&pool);
    let entered_t1 = Arc::clone(&entered);
    let release_t1 = Arc::clone(&release);
    let t1 = std::thread::spawn(move || {
        Sheet::try_intern_class_in_pool_with_limit(&pool_t1, 1, &["res-a"], || {
            entered_t1.wait();
            release_t1.wait();
            CompiledSheet::parse_css(".res-a { color: red; }", CapabilityMatrix::CURRENT)
        })
    });
    entered.wait();
    let s_never_committed = "--sec-class-pool-race-sentinel";
    let compiled_called = AtomicBool::new(false);
    let raced = Sheet::try_intern_class_in_pool_with_limit(&pool, 1, &["res-b"], || {
        compiled_called.store(true, Ordering::SeqCst);
        CompiledSheet::parse_css(
            &format!(".res-b {{ {s_never_committed}: 1px; }}"),
            CapabilityMatrix::CURRENT,
        )
    });
    assert!(matches!(
        raced,
        Ok(Err(SheetInternError::Capacity { limit: 1 }))
    ));
    assert!(!compiled_called.load(Ordering::SeqCst));
    assert!(CustomPropId::lookup_existing(s_never_committed).is_none());
    release.wait();
    assert!(t1.join().unwrap().unwrap().is_ok());
    assert_eq!(pool.read().unwrap().len(), 1);
    assert_eq!(pool.read().unwrap().reserved(), 0);

    // Err and panic inside compile() both release reserved slot cleanly
    let err_pool = RwLock::new(ClassSheetPool::default());
    let fail_res: Result<Result<&'static Sheet, SheetInternError>, &'static str> =
        Sheet::try_intern_class_in_pool_with_limit(&err_pool, 1, &["k1"], || Err("boom"));
    assert_eq!(fail_res.unwrap_err(), "boom");
    assert_eq!(err_pool.read().unwrap().reserved(), 0);
    let panic_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _: Result<Result<&'static Sheet, SheetInternError>, ()> =
            Sheet::try_intern_class_in_pool_with_limit(&err_pool, 1, &["k2"], || {
                panic!("compile panic");
            });
    }));
    assert!(panic_res.is_err());
    assert_eq!(err_pool.read().unwrap().reserved(), 0);
    let ok_after = Sheet::try_intern_class_in_pool_with_limit(&err_pool, 1, &["k3"], || {
        CompiledSheet::parse_css(".k3 { color: blue; }", CapabilityMatrix::CURRENT)
    });
    assert!(ok_after.unwrap().is_ok());
    assert_eq!(err_pool.read().unwrap().len(), 1);

    // 3. Forged Unit::Other("px") / Unit::Other("PX") rejected; VALUE_POOL stays unpoisoned
    for (i, bad_unit) in ["px", "PX", "Rem", ""].iter().enumerate() {
        let s_u = format!("--sec-unit-other-{i}");
        let b_u = build_zci1_with_pool_value(
            &s_u,
            &[bad_unit],
            false,
            StandardProperty::Width,
            12,
            |w| {
                w.write_u8(9); // Calc
                w.write_u8(3); // CalcExpr::Dimension
                w.write_f64(123.0);
                w.write_u8(255); // UNIT_OTHER_TAG
                w.write_varint(1); // bad_unit
            },
        );
        assert!(
            decode_inline_decls(&b_u).is_err(),
            "unit `{bad_unit}` must fail"
        );
        assert!(CustomPropId::lookup_existing(&s_u).is_none());
    }
    let valid_calc =
        InlineDecl::parse_css("width: calc(123px)", CapabilityMatrix::CURRENT).unwrap();
    let facts = Facts::standalone(NodeFacts::new("div"));
    let out = Resolve::run_with_extra_inline(
        ResolveInput::new(
            StyleSet::EMPTY,
            &facts,
            &Inherited::default(),
            &Environment::new(),
            ThemeGeneration::INITIAL,
        ),
        &valid_calc,
    )
    .unwrap();
    assert_eq!(
        out.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_f64_px(123.0)))
    );
}

#[test]
fn url_depth_cdo_cdc_var_fallback_and_condition_ops_parity() {
    // 1. Depth-63 parens + url(a) (= depth 64) round-trips in CURRENT/FULL_CASCADE & ZCS1/ZCI1; depth-64 parens + url(a) rejected at parse
    let p63 = "(".repeat(63);
    let q63 = ")".repeat(63);
    let css_url63 = format!(".u {{ --u: {p63}url(a){q63}; }}");
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        let sheet = CompiledSheet::parse_css(&css_url63, matrix).unwrap();
        let blob = encode_compiled_sheet(&sheet);
        let decoded = decode_compiled_sheet(&blob).unwrap();
        assert_eq!(decoded.rule_count(), 1);
    }
    let inline_url63 =
        InlineDecl::parse_css(&format!("--u: {p63}url(a){q63}"), CapabilityMatrix::CURRENT)
            .unwrap();
    assert_eq!(
        decode_inline_decls(&encode_inline_decls(&inline_url63))
            .unwrap()
            .len(),
        1
    );

    let p64 = "(".repeat(64);
    let q64 = ")".repeat(64);
    assert!(
        InlineDecl::parse_css(&format!("--u: {p64}url(a){q64}"), CapabilityMatrix::CURRENT)
            .is_err()
    );

    // 2. Cdo/Cdc token coalescence cases round-trip cleanly without turning into Cdo/Cdc
    let cdc_cdo_css = r#"
        .box {
            --cdc: --/*c*/>;
            --cdo1: (<!/*c*/--a);
            --cdo2: (</*c*/!--a);
            --cdo3: (<!/*c*/--);
            --cdo4: (<!/*c*/--a());
            --cdo5: (<!/*c*/-->);
            color: var(--a, --/*c*/>);
        }
    "#;
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        let sheet = CompiledSheet::parse_css(cdc_cdo_css, matrix).unwrap();
        let blob = encode_compiled_sheet(&sheet);
        let decoded = decode_compiled_sheet(&blob).unwrap();
        assert_eq!(decoded.data.rules[0].decls.len(), 7);
    }
    let inline_cdc = InlineDecl::parse_css(
        "--cdc: --/*c*/>; --cdo: (<!/*c*/--a); color: var(--a, --/*c*/>)",
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    assert_eq!(
        decode_inline_decls(&encode_inline_decls(&inline_cdc))
            .unwrap()
            .len(),
        3
    );

    // 3. var() fallback at depth 62/63 inside @media round-trips cleanly
    let p61 = "(".repeat(61);
    let q61 = ")".repeat(61);
    let p60 = "(".repeat(60);
    let q60 = ")".repeat(60);
    let media_var_css = format!(
        "@media (width: {p61}var(--a, 1px){q61}) {{ .a {{ color: red; }} }}\n\
         @media (width: {p60}var(--a, var(--b, 1px)){q60}) {{ .b {{ color: blue; }} }}"
    );
    let sheet_mv =
        CompiledSheet::parse_css(&media_var_css, CapabilityMatrix::FULL_CASCADE).unwrap();
    let decoded_mv = decode_compiled_sheet(&encode_compiled_sheet(&sheet_mv)).unwrap();
    assert_eq!(decoded_mv.rule_count(), 2);

    // 4. MAX_CONDITION_OPS = 64: valid 64-op chains with 65 double-ended ranges round-trip cleanly
    let media_65_ranges = (0..65)
        .map(|_| "(1px < width < 2px)")
        .collect::<Vec<_>>()
        .join(" and ");
    let sheet_mr = CompiledSheet::parse_css(
        &format!("@media {media_65_ranges} {{ .a {{ color: red; }} }}"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&sheet_mr))
            .unwrap()
            .rule_count(),
        1
    );

    let cont_65_ranges = (0..65)
        .map(|_| "(1px < width < 2px)")
        .collect::<Vec<_>>()
        .join(" and ");
    let sheet_cr = CompiledSheet::parse_css(
        &format!("@container {cont_65_ranges} {{ .a {{ color: red; }} }}"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&sheet_cr))
            .unwrap()
            .rule_count(),
        1
    );

    let sup_64 = (0..65)
        .map(|_| "(display: flex)")
        .collect::<Vec<_>>()
        .join(" and ");
    let sheet_sup = CompiledSheet::parse_css(
        &format!("@supports {sup_64} {{ .a {{ color: red; }} }}"),
        CapabilityMatrix::CURRENT,
    )
    .unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&sheet_sup))
            .unwrap()
            .rule_count(),
        1
    );

    // Forged 65-op @supports and @media are rejected with zero pool pollution
    let s_sup65 = "--sec-sup-65-ops";
    let b_sup65 = build_zcs1_single_rule(
        true,
        s_sup65,
        &["a", "display", "flex"],
        |w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_bool(false);
            w.write_varint(0);
        },
        |w| {
            w.write_varint(1);
            w.write_u8(2); // Supports
            for _ in 0..65 {
                w.write_u8(6); // And
            }
            for _ in 0..66 {
                w.write_u8(0); // Declaration
                w.write_varint(2);
                w.write_varint(3);
            }
        },
    );
    assert!(decode_compiled_sheet(&b_sup65).is_err());
    assert!(CustomPropId::lookup_existing(s_sup65).is_none());

    let s_med65 = "--sec-media-65-ops";
    let b_med65 = build_zcs1_single_rule(
        false,
        s_med65,
        &["a"],
        |w| {
            w.write_varint(1);
            w.write_u8(0);
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_bool(false);
            w.write_varint(0);
        },
        |w| {
            w.write_varint(1);
            w.write_u8(0); // Media
            w.write_varint(1); // 1 MediaQuery
            w.write_bool(false);
            w.write_u8(0);
            w.write_bool(true);
            w.write_u8(3); // And
            w.write_varint(66); // 65 ops > 64!
            for _ in 0..66 {
                w.write_u8(1); // GeneralEnclosed
            }
        },
    );
    assert!(decode_compiled_sheet(&b_med65).is_err());
    assert!(CustomPropId::lookup_existing(s_med65).is_none());
}

#[test]
fn exhaustiveness_wire_invariants_b1_through_b7() {
    let write_cls = |w: &mut BlobWriter, s_idx: usize| {
        w.write_varint(1);
        w.write_u8(0);
        w.write_varint(1);
        w.write_u8(1);
        w.write_varint(s_idx);
        w.write_bool(false);
        w.write_varint(0);
    };

    // B1: non-canonical CssValue::Ident("", "initial", "red", "currentColor") rejected
    for (i, bad_id) in ["", "initial", "red", "currentColor"].iter().enumerate() {
        let s = format!("--sec-b1-ident-{i}");
        let b = build_zci1_with_pool_value(
            &s,
            &[bad_id],
            true,
            StandardProperty::ContainerName,
            10,
            |w| {
                w.write_u8(2); // Ident
                w.write_varint(1);
            },
        );
        assert!(
            decode_inline_decls(&b).is_err(),
            "B1 ident `{bad_id}` must fail"
        );
        assert!(CustomPropId::lookup_existing(&s).is_none());
    }

    // B2: PoolEntry::Css with raw=None and CssValue::RawTokens or CssValue::Var rejected
    let s_b2_rt = "--sec-b2-rawtokens";
    let b_b2_rt =
        build_zci1_with_pool_value(s_b2_rt, &["foo"], false, StandardProperty::Color, 13, |w| {
            w.write_u8(17); // RawTokens
            w.write_varint(1);
        });
    assert!(decode_inline_decls(&b_b2_rt).is_err());
    assert!(CustomPropId::lookup_existing(s_b2_rt).is_none());

    let s_b2_var = "--sec-b2-var-no-raw";
    let b_b2_var = build_zci1_with_pool_value(
        s_b2_var,
        &["--a"],
        false,
        StandardProperty::Color,
        11,
        |w| {
            w.write_u8(8); // Var without outer raw
            w.write_varint(1);
            w.write_bool(false);
            w.write_opt_varint(None);
        },
    );
    assert!(decode_inline_decls(&b_b2_var).is_err());
    assert!(CustomPropId::lookup_existing(s_b2_var).is_none());

    // B3: Forged @supports (color: <2 MiB>) and selector(<2 MiB>) both fail budget BEFORE tokenization;
    // valid space-padded `(padding: 1px<70k spaces>2px)` and `not (color: <70 KiB>)` still round-trip cleanly!
    let big = "a ".repeat(1_000_000);
    let s_b3_decl = "--sec-b3-supports-decl";
    let b_b3_decl = build_zcs1_single_rule(
        true,
        s_b3_decl,
        &["a", "color", big.as_str()],
        |w| write_cls(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(2); // Supports
            w.write_u8(0); // Declaration
            w.write_varint(2); // "color"
            w.write_varint(3); // 2 MiB value -> fails tokenization budget!
        },
    );
    let err = decode_compiled_sheet(&b_b3_decl).expect_err("big supports decl must fail budget");
    assert!(format!("{err:?}").contains("budget"), "got {err:?}");
    assert!(CustomPropId::lookup_existing(s_b3_decl).is_none());

    let spaces = " ".repeat(70_000);
    let padded_supports = format!(
        "@supports (padding: 1px{spaces}2px) {{ .a {{ color: red; }} }}\n\
         @supports (--x:{spaces}1px) {{ .b {{ color: blue; }} }}"
    );
    let padded_sheet =
        CompiledSheet::parse_css(&padded_supports, CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&padded_sheet))
            .unwrap()
            .rule_count(),
        2
    );

    let s_b3_sel = "--sec-b3-supports-sel";
    let b_b3_sel = build_zcs1_single_rule(
        true,
        s_b3_sel,
        &["a", big.as_str()],
        |w| write_cls(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(2); // Supports
            w.write_u8(1); // Selector
            w.write_varint(2); // 2 MiB selector -> charged * 96 -> fails budget!
        },
    );
    let err = decode_compiled_sheet(&b_b3_sel).expect_err("big supports selector must fail budget");
    assert!(format!("{err:?}").contains("budget"), "got {err:?}");
    assert!(CustomPropId::lookup_existing(s_b3_sel).is_none());

    // B4: 33 stacked conditions (> MAX_BLOCK_DEPTH = 32) rejected
    let s_b4 = "--sec-b4-cond-depth";
    let b_b4 = build_zcs1_single_rule(
        false,
        s_b4,
        &["a"],
        |w| write_cls(w, 1),
        |w| {
            w.write_varint(33);
            for _ in 0..33 {
                w.write_u8(3); // StartingStyle
            }
        },
    );
    assert!(decode_compiled_sheet(&b_b4).is_err());
    assert!(CustomPropId::lookup_existing(s_b4).is_none());

    // B5: Forged `(anonymous#<2000 x's>)` layer name rejected
    let s_b5 = "--sec-b5-anon-layer";
    let bad_layer = format!("(anonymous#{})", "x".repeat(2_000));
    let mut w_b5 = BlobWriter::new();
    w_b5.write_bytes(&MAGIC_SHEET);
    w_b5.write_u32(BLOB_ABI_HASH);
    w_b5.write_u8(0);
    w_b5.write_u32(0);
    w_b5.write_varint(2);
    for s in [s_b5, bad_layer.as_str()] {
        w_b5.write_varint(s.len());
        w_b5.write_bytes(s.as_bytes());
    }
    w_b5.write_varint(1);
    w_b5.write_varint(0);
    w_b5.write_varint(0); // pool
    w_b5.write_varint(0); // rules
    w_b5.write_varint(0); // props
    w_b5.write_varint(0); // kfs
    w_b5.write_varint(1); // 1 layer_order
    w_b5.write_varint(1); // bad_layer
    w_b5.write_varint(0); // conditions
    w_b5.write_varint(0); // hooks
    w_b5.write_varint(0); // theme_defaults
    assert!(decode_compiled_sheet(w_b5.as_slice()).is_err());
    assert!(CustomPropId::lookup_existing(s_b5).is_none());

    // B6: Singleton List(1), Function("var"), Hash("ff0000"), MathFn("sin", 2 args) rejected
    let s_b6_list = "--sec-b6-list1";
    let b_b6_list =
        build_zci1_with_pool_value(s_b6_list, &[], false, StandardProperty::Width, 13, |w| {
            w.write_u8(12); // List
            w.write_u8(0); // Space
            w.write_varint(1); // n == 1 (invalid)
            w.write_u8(4);
            w.write_f64(1.0);
        });
    assert!(decode_inline_decls(&b_b6_list).is_err());

    let s_b6_fn = "--sec-b6-fn-var";
    let b_b6_fn =
        build_zci1_with_pool_value(s_b6_fn, &["var"], false, StandardProperty::Width, 13, |w| {
            w.write_u8(11); // Function
            w.write_varint(1); // "var"
            w.write_varint(0);
        });
    assert!(decode_inline_decls(&b_b6_fn).is_err());

    let s_b6_hash = "--sec-b6-hex-hash";
    let b_b6_hash = build_zci1_with_pool_value(
        s_b6_hash,
        &["ff0000"],
        false,
        StandardProperty::Color,
        13,
        |w| {
            w.write_u8(14); // Hash("ff0000") -> should have been Color::Hex
            w.write_varint(1);
        },
    );
    assert!(decode_inline_decls(&b_b6_hash).is_err());

    let s_b6_math = "--sec-b6-sin-arity";
    let b_b6_math = build_zci1_with_pool_value(
        s_b6_math,
        &["sin"],
        false,
        StandardProperty::Width,
        12,
        |w| {
            w.write_u8(9); // Calc
            w.write_u8(14); // MathFn
            w.write_varint(1); // "sin"
            w.write_varint(2); // 2 args (invalid for sin)
            w.write_u8(1);
            w.write_u8(0);
            w.write_f64(1.0);
            w.write_u8(1);
            w.write_u8(0);
            w.write_f64(2.0);
        },
    );
    assert!(decode_inline_decls(&b_b6_math).is_err());

    // B6.5 positive: 64-deep clamp(none, ..., 20px) (desugared to 2-elem Min) still round-trips cleanly
    let mut clamp_expr = "10px".to_owned();
    for _ in 0..63 {
        clamp_expr = format!("clamp(none, {clamp_expr}, 20px)");
    }
    let decl_clamp =
        InlineDecl::parse_css(&format!("width: {clamp_expr}"), CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_inline_decls(&encode_inline_decls(&decl_clamp))
            .unwrap()
            .len(),
        1
    );

    // B7: Per-rule compound_lookup Phase-2 clone bytes are charged in Phase 1 before commit (> 64 MiB ceiling)
    let big_cls = "c".repeat(20_000);
    let s_b7 = "--sec-b7-rel-lookup";
    let mut w_b7 = BlobWriter::new();
    w_b7.write_bytes(&MAGIC_SHEET);
    w_b7.write_u32(BLOB_ABI_HASH);
    w_b7.write_u8(0);
    w_b7.write_u32(0);
    w_b7.write_varint(3);
    for s in [s_b7, "leaf", big_cls.as_str()] {
        w_b7.write_varint(s.len());
        w_b7.write_bytes(s.as_bytes());
    }
    w_b7.write_varint(1);
    w_b7.write_varint(0);
    w_b7.write_varint(0); // pool
    // 2,000 rules sharing the SAME 20 KiB ancestor compound `.cccc... .leaf` -> ~40 MiB selectors + ~40 MiB per-rule HashMap clones > 64 MiB ceiling
    w_b7.write_varint(2_000);
    for _ in 0..2_000 {
        w_b7.write_u8(0);
        w_b7.write_opt_varint(None);
        w_b7.write_opt_varint(None);
        w_b7.write_varint(1); // 1 complex selector
        // head = .<20000-byte class>
        w_b7.write_u8(0);
        w_b7.write_varint(1);
        w_b7.write_u8(1);
        w_b7.write_varint(2);
        w_b7.write_bool(false);
        // tail = [(Descendant, .leaf)]
        w_b7.write_varint(1);
        w_b7.write_u8(0); // Descendant
        w_b7.write_u8(0);
        w_b7.write_varint(1);
        w_b7.write_u8(1);
        w_b7.write_varint(1);
        w_b7.write_bool(false);
        w_b7.write_varint(0); // conditions
        w_b7.write_varint(1); // 1 custom decl
        w_b7.write_u8(1 << 6);
        w_b7.write_varint(0);
        w_b7.write_u8(0);
    }
    w_b7.write_varint(0);
    w_b7.write_varint(0);
    w_b7.write_varint(0);
    w_b7.write_varint(0);
    w_b7.write_varint(0);
    let err = decode_compiled_sheet(w_b7.as_slice())
        .expect_err("B7 per-rule compound_lookup clones must hit budget");
    assert!(format!("{err:?}").contains("budget"), "got {err:?}");
    assert!(CustomPropId::lookup_existing(s_b7).is_none());
}

#[test]
fn supports_empty_selector_transient_budget_compact_reuse_and_validation_memoization() {
    let write_cls = |w: &mut BlobWriter, s_idx: usize| {
        w.write_varint(1);
        w.write_u8(0);
        w.write_varint(1);
        w.write_u8(1);
        w.write_varint(s_idx);
        w.write_bool(false);
        w.write_varint(0);
    };

    // 1. Valid empty `selector()` in `@supports` round-trips cleanly in both CURRENT and FULL_CASCADE
    for (css, matrix) in [
        (
            "@supports not selector() { .a { color: red; } }",
            CapabilityMatrix::CURRENT,
        ),
        (
            "@supports (display: block) or selector(/*c*/) { .a { color: red; } }",
            CapabilityMatrix::CURRENT,
        ),
        (
            "@supports selector() { .a { color: red; } }",
            CapabilityMatrix::FULL_CASCADE,
        ),
    ] {
        let sheet = CompiledSheet::parse_css(css, matrix).expect("valid empty selector()");
        let decoded = decode_compiled_sheet(&encode_compiled_sheet(&sheet))
            .expect("empty selector() must round-trip");
        assert_eq!(decoded.rule_count(), 1);
    }

    // 2. Transient `@supports` peak check allows multi-rule shared blocks (30 KiB, 70 KiB, and 1,100 rules)
    let val30k = "a".repeat(30_000);
    let css30k =
        format!("@supports (--x: {val30k}) {{ .a {{ color: red; }} .b {{ color: blue; }} }}");
    let sheet30k = CompiledSheet::parse_css(&css30k, CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&sheet30k))
            .unwrap()
            .rule_count(),
        2
    );

    let val70k = "a".repeat(70_000);
    let css70k =
        format!("@supports not (color: {val70k}) {{ .a {{ color: red; }} .b {{ color: blue; }} }}");
    let sheet70k = CompiledSheet::parse_css(&css70k, CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&sheet70k))
            .unwrap()
            .rule_count(),
        2
    );

    let mut css1100 =
        String::from("@supports (color: color-mix(in oklch longer hue, red 20%, blue 80%)) {");
    for i in 0..1_100 {
        use std::fmt::Write as _;
        let _ = write!(css1100, ".c{i} {{ color: red; }}");
    }
    css1100.push('}');
    let sheet1100 = CompiledSheet::parse_css(&css1100, CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&sheet1100))
            .unwrap()
            .rule_count(),
        1_100
    );

    // 3. Compact valid ZCS1 blob (~20 KB wire, ~10 MB decoded via string reuse) round-trips cleanly under 64 MiB floor
    let cls10k = "c".repeat(10_000);
    let compact_css = format!(".{cls10k} {{ padding-top: 1px; }}").repeat(1_000);
    let compact_sheet = CompiledSheet::parse_css(&compact_css, CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&compact_sheet))
            .unwrap()
            .rule_count(),
        1_000
    );

    // 4. Forged same-direction `And([Width(Lt, 1px), Width(Lt, 1px)])` x 33 (65 ops) rejected for both @media and @container
    let s_med_samedir = "--sec-media-samedir-ops";
    let b_med_samedir = build_zcs1_single_rule(
        false,
        s_med_samedir,
        &["a"],
        |w| write_cls(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(0); // Media
            w.write_varint(1);
            w.write_bool(false);
            w.write_u8(0);
            w.write_bool(true);
            w.write_u8(3); // outer And(33) => 32 ops
            w.write_varint(33);
            for _ in 0..33 {
                w.write_u8(3); // inner And(2) => +1 op each, NOT canonical double-ended range
                w.write_varint(2);
                for _ in 0..2 {
                    w.write_u8(0); // Feature
                    w.write_u8(0); // Width
                    w.write_u8(0); // RangeOp::Lt (same direction!)
                    w.write_u8(6); // Dimension
                    w.write_f64(1.0);
                    w.write_u8(0); // Px
                }
            }
        },
    );
    assert!(decode_compiled_sheet(&b_med_samedir).is_err());
    assert!(CustomPropId::lookup_existing(s_med_samedir).is_none());

    let s_cont_samedir = "--sec-cont-samedir-ops";
    let b_cont_samedir = build_zcs1_single_rule(
        false,
        s_cont_samedir,
        &["a"],
        |w| write_cls(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(1); // Container
            w.write_varint(1);
            w.write_opt_varint(None);
            w.write_bool(false);
            w.write_bool(true);
            w.write_u8(2); // outer And(33) => 32 ops
            w.write_varint(33);
            for _ in 0..33 {
                w.write_u8(2); // inner And(2)
                w.write_varint(2);
                for _ in 0..2 {
                    w.write_u8(0); // Feature
                    w.write_u8(0); // InlineSize
                    w.write_u8(0); // RangeOp::Lt (same direction!)
                    w.write_u8(6); // Dimension
                    w.write_f64(1.0);
                    w.write_u8(0); // Px
                }
            }
        },
    );
    assert!(decode_compiled_sheet(&b_cont_samedir).is_err());
    assert!(CustomPropId::lookup_existing(s_cont_samedir).is_none());

    // 5. Oversized invalid custom property name fails PropertyCapacity before UnknownProperty(name.to_owned())
    let bad_long_name = "x".repeat(2_000);
    let mut w_bad_name = BlobWriter::new();
    w_bad_name.write_bytes(&MAGIC_INLINE);
    w_bad_name.write_u32(BLOB_ABI_HASH);
    w_bad_name.write_u32(0);
    w_bad_name.write_varint(1);
    w_bad_name.write_varint(bad_long_name.len());
    w_bad_name.write_bytes(bad_long_name.as_bytes());
    w_bad_name.write_varint(1);
    w_bad_name.write_varint(0);
    let err_name = decode_inline_decls(w_bad_name.as_slice()).expect_err("oversized invalid name");
    assert!(matches!(
        err_name,
        SheetParseError::Intern(DeclInternError::PropertyCapacity(_))
    ));

    // 6. Oversized CssValue::Ident fails ValueCapacity via preflight in encode_css_value
    let huge_ident = "q".repeat(300_000);
    let s_huge_id = "--sec-huge-ident-preflight";
    let b_huge_id = build_zci1_with_pool_value(
        s_huge_id,
        &[huge_ident.as_str()],
        false,
        StandardProperty::AnimationName,
        10,
        |w| {
            w.write_u8(2); // Ident
            w.write_varint(1);
        },
    );
    let err_id = decode_inline_decls(&b_huge_id).expect_err("300 KiB ident must hit ValueCapacity");
    assert!(matches!(
        err_id,
        SheetParseError::Intern(DeclInternError::ValueCapacity)
    ));
    assert!(CustomPropId::lookup_existing(s_huge_id).is_none());

    // 7. Oversized unknown element tag in CURRENT does not allocate full lowercase copy or huge diagnostic
    let huge_tag = "z".repeat(20_000);
    let s_huge_tag = "--sec-huge-el-tag";
    let b_huge_tag = build_zcs1_single_rule(
        true,
        s_huge_tag,
        &[huge_tag.as_str()],
        |w| {
            w.write_varint(1);
            w.write_u8(2); // ElementSelector::Tag
            w.write_varint(1);
            w.write_varint(0);
            w.write_bool(false);
            w.write_varint(0);
        },
        |w| w.write_varint(0),
    );
    let err_tag = decode_compiled_sheet(&b_huge_tag).expect_err("unknown oversized tag must fail");
    assert!(!format!("{err_tag:?}").contains(&"z".repeat(200)));
    assert!(CustomPropId::lookup_existing(s_huge_tag).is_none());

    // 8. Memoized Phase-1 CURRENT validation handles 10,000 decls sharing 1 large custom/standard pool entry in milliseconds
    let big_list_raw = format!("{}a", "a ".repeat(4_999));
    let mut w_memo_custom = BlobWriter::new();
    w_memo_custom.write_bytes(&MAGIC_INLINE);
    w_memo_custom.write_u32(BLOB_ABI_HASH);
    w_memo_custom.write_u32(0);
    w_memo_custom.write_varint(3);
    for s in ["--sec-memo-custom", "a", big_list_raw.as_str()] {
        w_memo_custom.write_varint(s.len());
        w_memo_custom.write_bytes(s.as_bytes());
    }
    w_memo_custom.write_varint(1);
    w_memo_custom.write_varint(0);
    w_memo_custom.write_varint(1);
    w_memo_custom.write_u8(1); // Custom
    w_memo_custom.write_bool(false);
    w_memo_custom.write_varint(2);
    w_memo_custom.write_varint(2);
    w_memo_custom.write_u8(12); // List
    w_memo_custom.write_u8(0); // Space
    w_memo_custom.write_varint(5_000);
    for _ in 0..5_000 {
        w_memo_custom.write_u8(2); // Ident("a")
        w_memo_custom.write_varint(1);
    }
    w_memo_custom.write_varint(10_000);
    for _ in 0..10_000 {
        w_memo_custom.write_bool(true); // checked_current = true
        w_memo_custom.write_u8(1 << 6);
        w_memo_custom.write_varint(0);
        w_memo_custom.write_u8(14); // CustomRaw
        w_memo_custom.write_varint(0);
    }
    let decoded_mc =
        decode_inline_decls(w_memo_custom.as_slice()).expect("memoized custom pool decls decode");
    assert_eq!(decoded_mc.len(), 10_000);

    let mut w_memo_std = BlobWriter::new();
    w_memo_std.write_bytes(&MAGIC_INLINE);
    w_memo_std.write_u32(BLOB_ABI_HASH);
    w_memo_std.write_u32(0);
    w_memo_std.write_varint(1);
    w_memo_std.write_varint(1);
    w_memo_std.write_bytes(b"a");
    w_memo_std.write_varint(0);
    w_memo_std.write_varint(1);
    w_memo_std.write_u8(0); // Css
    w_memo_std.write_opt_varint(None);
    w_memo_std.write_u8(12); // List
    w_memo_std.write_u8(1); // Comma
    w_memo_std.write_varint(5_000);
    for _ in 0..5_000 {
        w_memo_std.write_u8(2); // Ident("a")
        w_memo_std.write_varint(0);
    }
    w_memo_std.write_varint(10_000);
    for _ in 0..10_000 {
        w_memo_std.write_bool(true);
        w_memo_std.write_u8(0);
        w_memo_std.write_u16(StandardProperty::FontFamily as u16);
        w_memo_std.write_u8(13); // Complex
        w_memo_std.write_varint(0);
    }
    let decoded_ms =
        decode_inline_decls(w_memo_std.as_slice()).expect("memoized standard pool decls decode");
    assert_eq!(decoded_ms.len(), 10_000);

    // 9. Pre-clone budgeted relation staging aborts on 1,000 × 50 KiB unique ancestor compounds
    //    before completing full staging (~49 MiB parsed + >15 MiB staged > 64 MiB ceiling)
    let s_rel_stage = "--sec-rel-stage-budget";
    let mut w_rs = BlobWriter::new();
    w_rs.write_bytes(&MAGIC_SHEET);
    w_rs.write_u32(BLOB_ABI_HASH);
    w_rs.write_u8(0);
    w_rs.write_u32(0);
    // String table: [s_rel_stage, "leaf", 1000 unique 50 KiB class names]
    w_rs.write_varint(1_002);
    for s in [s_rel_stage, "leaf"] {
        w_rs.write_varint(s.len());
        w_rs.write_bytes(s.as_bytes());
    }
    let pad_50k = "k".repeat(49_990);
    for i in 0..1_000usize {
        let name = format!("u{i:04}{pad_50k}");
        w_rs.write_varint(name.len());
        w_rs.write_bytes(name.as_bytes());
    }
    w_rs.write_varint(1);
    w_rs.write_varint(0);
    w_rs.write_varint(0); // pool
    w_rs.write_varint(1); // 1 rule with 1,000 complex selectors `.uXXXXkkkk... .leaf`
    w_rs.write_u8(0);
    w_rs.write_opt_varint(None);
    w_rs.write_opt_varint(None);
    w_rs.write_varint(1_000);
    for i in 0..1_000usize {
        w_rs.write_u8(0);
        w_rs.write_varint(1);
        w_rs.write_u8(1);
        w_rs.write_varint(2 + i);
        w_rs.write_bool(false);
        w_rs.write_varint(1);
        w_rs.write_u8(0); // Descendant
        w_rs.write_u8(0);
        w_rs.write_varint(1);
        w_rs.write_u8(1);
        w_rs.write_varint(1);
        w_rs.write_bool(false);
    }
    w_rs.write_varint(0);
    w_rs.write_varint(1);
    w_rs.write_u8(1 << 6);
    w_rs.write_varint(0);
    w_rs.write_u8(0);
    for _ in 0..5 {
        w_rs.write_varint(0);
    }
    let err_rs = decode_compiled_sheet(w_rs.as_slice())
        .expect_err("relation staging of 1,000 × 50 KiB unique compounds must abort on budget");
    assert!(format!("{err_rs:?}").contains("budget"), "got {err_rs:?}");
    assert!(CustomPropId::lookup_existing(s_rel_stage).is_none());
}

#[test]
fn bounded_validation_cache_style_query_transient_large_collections_and_singleflight() {
    let write_cls = |w: &mut BlobWriter, s_idx: usize| {
        w.write_varint(1);
        w.write_u8(0);
        w.write_varint(1);
        w.write_u8(1);
        w.write_varint(s_idx);
        w.write_bool(false);
        w.write_varint(0);
    };

    // 1. `max_possible_css_tokens` strictly upper-bounds `tokenize(s).len()` across tricky inputs
    for sample in [
        "1e2px 1e+2 -12.34em #ff00aa url(abc) \"a b\" /*123*/ \\61 bc 1000000000000",
        "1px, 2px, 3px, a_b_c",
        "   \t\n\r   a   b   ",
    ] {
        let actual = zenui_css_value_parse::lexer::tokenize(sample)
            .unwrap()
            .len();
        let bound = super::super::raw_ast_verify::max_possible_css_tokens(sample);
        assert!(
            actual <= bound,
            "actual {actual} > bound {bound} for {sample:?}"
        );
    }

    // 2. Bounded `serialize_css_value_raw` & `CurrentValidationCache::serialized_pool_raw` (unmasked dual check):
    //    (2a) 18 entries (~25 MiB decoded, max_bytes ≈ 20 MiB >> 4.32 MiB):
    //         - refs_per_entry = 1 drops each serialized string immediately -> passes all 18 entries and hits trailing unsupported decl;
    //         - refs_per_entry = 2 retains & charges serialized strings cumulatively -> hits decoded budget midway with zero pool pollution.
    //    (2b) 42 entries (~60 MiB decoded, max_bytes < 4.32 MiB): hits single-entry `try_serialize_css_value_raw_bounded` cap on entry 0.
    let build_1e308_zci =
        |sentinel: &str, entries: usize, refs_per_entry: usize, add_tail_err: bool| {
            let mut w = BlobWriter::new();
            w.write_bytes(&MAGIC_INLINE);
            w.write_u32(BLOB_ABI_HASH);
            w.write_u32(0);
            w.write_varint(1);
            w.write_varint(sentinel.len());
            w.write_bytes(sentinel.as_bytes());
            w.write_varint(1);
            w.write_varint(0);
            w.write_varint(entries);
            for i in 0..entries as u64 {
                w.write_u8(0); // Css
                w.write_opt_varint(None);
                w.write_u8(12); // List(Comma, 14_560)
                w.write_u8(1);
                w.write_varint(14_560);
                let num = f64::from_bits(1e308_f64.to_bits() - i);
                for _ in 0..14_560 {
                    w.write_u8(4); // Number
                    w.write_f64(num);
                }
            }
            w.write_varint(1 + entries * refs_per_entry + usize::from(add_tail_err));
            w.write_bool(true);
            w.write_u8(1 << 6);
            w.write_varint(0);
            w.write_u8(0);
            for i in 0..entries {
                for _ in 0..refs_per_entry {
                    w.write_bool(true);
                    w.write_u8(0);
                    w.write_u16(StandardProperty::AnimationIterationCount as u16);
                    w.write_u8(13); // Complex
                    w.write_varint(i);
                }
            }
            if add_tail_err {
                // Trailing CURRENT-unsupported property so zero global pool entries are committed when all 18 pass!
                w.write_bool(true);
                w.write_u8(0);
                w.write_u16(StandardProperty::MaskType as u16);
                w.write_u8(1); // Wide(Initial)
                w.write_u8(0);
            }
            w.into_bytes()
        };
    let s_18_r1 = "--sec-cache-1e308-18-r1";
    let err_18_r1 = decode_inline_decls(&build_1e308_zci(s_18_r1, 18, 1, true)).unwrap_err();
    assert!(
        !format!("{err_18_r1:?}").contains("budget"),
        "single-ref 18 entries must drop transient raw and reach trailing capability check, got {err_18_r1:?}"
    );
    assert!(CustomPropId::lookup_existing(s_18_r1).is_none());

    let s_18_r2 = "--sec-cache-1e308-18-r2";
    let err_18_r2 = decode_inline_decls(&build_1e308_zci(s_18_r2, 18, 2, true)).unwrap_err();
    assert!(
        format!("{err_18_r2:?}").contains("budget"),
        "multi-ref 18 entries must hit cumulative serialized_pool_raw cache budget, got {err_18_r2:?}"
    );
    assert!(CustomPropId::lookup_existing(s_18_r2).is_none());

    let s_42_r1 = "--sec-cache-1e308-42-r1";
    let err_42_r1 = decode_inline_decls(&build_1e308_zci(s_42_r1, 42, 1, false)).unwrap_err();
    assert!(
        format!("{err_42_r1:?}").contains("budget"),
        "near-ceiling 42 entries must hit single-entry bounded serializer cap, got {err_42_r1:?}"
    );
    assert!(CustomPropId::lookup_existing(s_42_r1).is_none());

    // 3. `@supports` whitespace-padded 35 MiB `format!` copy transient peak rejected in Phase 1
    let ws_35m = format!("a{}b", " ".repeat(35 << 20));
    let s_sup_ws = "--sec-supports-ws-35m";
    let b_sup_ws = build_zcs1_single_rule(
        true,
        s_sup_ws,
        &["a", "color", ws_35m.as_str()],
        |w| write_cls(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(2); // Supports
            w.write_u8(5); // Not
            w.write_u8(0); // Declaration
            w.write_varint(2); // "color"
            w.write_varint(3); // 35 MiB whitespace-padded value
        },
    );
    let err_ws = decode_compiled_sheet(&b_sup_ws)
        .expect_err("35 MiB whitespace-padded @supports value must exceed transient budget");
    assert!(format!("{err_ws:?}").contains("budget"), "got {err_ws:?}");
    assert!(CustomPropId::lookup_existing(s_sup_ws).is_none());

    // 4. Forged `@container style(--x: <2 MiB commas>)` rejected by transient tokenization budget;
    //    untrimmed / invalid syntax `style()` values rejected; valid `style()` round-trips cleanly.
    let commas_2m = ",".repeat(2_000_000);
    let s_style_oom = "--sec-style-query-2m-commas";
    let b_style_oom = build_zcs1_single_rule(
        false,
        s_style_oom,
        &["a", "--x", commas_2m.as_str()],
        |w| write_cls(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(1); // Container
            w.write_varint(1);
            w.write_opt_varint(None);
            w.write_bool(false);
            w.write_bool(true);
            w.write_u8(0); // ContainerCondition::Feature
            w.write_u8(5); // ContainerFeature::Style
            w.write_u8(0); // StyleFeature::CustomProp
            w.write_varint(2); // "--x"
            w.write_opt_varint(Some(3)); // 2 MiB commas
        },
    );
    let err_sq = decode_compiled_sheet(&b_style_oom)
        .expect_err("2 MiB token-dense style() query value must hit transient budget");
    assert!(format!("{err_sq:?}").contains("budget"), "got {err_sq:?}");
    assert!(CustomPropId::lookup_existing(s_style_oom).is_none());

    let s_style_bad = "--sec-style-query-bad-syntax";
    let b_style_bad = build_zcs1_single_rule(
        false,
        s_style_bad,
        &["a", "--x", "1px; !important"],
        |w| write_cls(w, 1),
        |w| {
            w.write_varint(1);
            w.write_u8(1);
            w.write_varint(1);
            w.write_opt_varint(None);
            w.write_bool(false);
            w.write_bool(true);
            w.write_u8(0);
            w.write_u8(5);
            w.write_u8(0);
            w.write_varint(2);
            w.write_opt_varint(Some(3));
        },
    );
    assert!(decode_compiled_sheet(&b_style_bad).is_err());
    assert!(CustomPropId::lookup_existing(s_style_bad).is_none());

    let valid_sq = CompiledSheet::parse_css(
        "@container style(--x: 1px) and style(--y: ) { .a { color: red; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("valid style() query");
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&valid_sq))
            .expect("valid style() query must round-trip")
            .rule_count(),
        1
    );

    // 5. Valid CSS collections above previous 262,144 artificial cap round-trip cleanly within 64 MiB
    let big_inline_css = "padding-top:1px;".repeat(262_145);
    let big_inline = InlineDecl::parse_css(&big_inline_css, CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_inline_decls(&encode_inline_decls(&big_inline))
            .unwrap()
            .len(),
        262_145
    );

    let big_rule_css = format!(".a{{{big_inline_css}}}");
    let big_rule_sheet =
        CompiledSheet::parse_css(&big_rule_css, CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&big_rule_sheet))
            .unwrap()
            .rule_count(),
        1
    );

    let big_compound_css = format!("{} {{ padding-top: 1px; }}", ".a".repeat(262_145));
    let big_compound =
        CompiledSheet::parse_css(&big_compound_css, CapabilityMatrix::CURRENT).unwrap();
    assert_eq!(
        decode_compiled_sheet(&encode_compiled_sheet(&big_compound))
            .unwrap()
            .rule_count(),
        1
    );

    // 6. Custom pool raw tokenization right below 64 MiB decoded ceiling rejected by transient check
    let s_near_cap = "--sec-custom-raw-near-cap";
    let pad_60k = "a".repeat(60_000);
    let tok_64k = "a ".repeat(32_768);
    let mut w_nc = BlobWriter::new();
    w_nc.write_bytes(&MAGIC_INLINE);
    w_nc.write_u32(BLOB_ABI_HASH);
    w_nc.write_u32(0);
    w_nc.write_varint(3);
    for s in [s_near_cap, pad_60k.as_str(), tok_64k.as_str()] {
        w_nc.write_varint(s.len());
        w_nc.write_bytes(s.as_bytes());
    }
    w_nc.write_varint(1);
    w_nc.write_varint(0);
    // 500 Css String(60 KiB) entries charge ~60 MiB; final 64 KiB token-dense Custom entry needs ~20 MiB transient
    w_nc.write_varint(501);
    for _ in 0..500 {
        w_nc.write_u8(0); // Css
        w_nc.write_opt_varint(None);
        w_nc.write_u8(3); // String
        w_nc.write_varint(1);
    }
    w_nc.write_u8(1); // Custom
    w_nc.write_bool(false);
    w_nc.write_varint(2); // raw = 64 KiB "a " × 32,768
    w_nc.write_varint(2);
    w_nc.write_u8(4); // placeholder value (rejected before or right after reading value)
    w_nc.write_f64(1.0);
    w_nc.write_varint(0);
    let err_nc = decode_inline_decls(w_nc.as_slice())
        .expect_err("64 KiB token-dense custom raw near 64 MiB ceiling must fail transient budget");
    assert!(format!("{err_nc:?}").contains("budget"), "got {err_nc:?}");
    assert!(CustomPropId::lookup_existing(s_near_cap).is_none());

    // 7. Concurrent duplicate-key ClassSheetPool singleflight: only ONE thread compiles and interns;
    //    the losing waiter reuses the winning sheet without executing its closure or polluting pools.
    let sf_pool = Arc::new(RwLock::new(ClassSheetPool::default()));
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let ran_b = Arc::new(AtomicBool::new(false));
    let s_race_a = "--sec-sf-race-winner";
    let s_race_b = "--sec-sf-race-loser";

    let p1 = Arc::clone(&sf_pool);
    let e1 = Arc::clone(&entered);
    let r1 = Arc::clone(&release);
    let t1 = std::thread::spawn(move || {
        Sheet::try_intern_class_in_pool_with_limit(&p1, 1, &["sf-key"], || {
            e1.wait();
            r1.wait();
            CompiledSheet::parse_css(
                &format!(".sf {{ {s_race_a}: 1px; }}"),
                CapabilityMatrix::CURRENT,
            )
        })
        .unwrap()
        .unwrap()
    });
    entered.wait();
    let p2 = Arc::clone(&sf_pool);
    let ran_b2 = Arc::clone(&ran_b);
    let t2 = std::thread::spawn(move || {
        Sheet::try_intern_class_in_pool_with_limit(&p2, 1, &["sf-key"], || {
            ran_b2.store(true, Ordering::SeqCst);
            CompiledSheet::parse_css(
                &format!(".sf {{ {s_race_b}: 1px; }}"),
                CapabilityMatrix::CURRENT,
            )
        })
        .unwrap()
        .unwrap()
    });
    std::thread::sleep(std::time::Duration::from_millis(20));
    release.wait();
    let sheet1 = t1.join().unwrap();
    let sheet2 = t2.join().unwrap();
    assert!(std::ptr::eq(sheet1, sheet2));
    assert!(!ran_b.load(Ordering::SeqCst));
    assert!(CustomPropId::lookup_existing(s_race_a).is_some());
    assert!(CustomPropId::lookup_existing(s_race_b).is_none());
    assert_eq!(sf_pool.read().unwrap().reserved(), 0);

    // 7b. If the first in-flight compile fails with Err, waiting thread wakes up and compiles cleanly
    let err_sf_pool = Arc::new(RwLock::new(ClassSheetPool::default()));
    let e_fail = Arc::new(Barrier::new(2));
    let r_fail = Arc::new(Barrier::new(2));
    let ep1 = Arc::clone(&err_sf_pool);
    let ef1 = Arc::clone(&e_fail);
    let rf1 = Arc::clone(&r_fail);
    let tf1 = std::thread::spawn(move || {
        Sheet::try_intern_class_in_pool_with_limit(&ep1, 1, &["sf-retry"], || {
            ef1.wait();
            rf1.wait();
            Err::<CompiledSheet, _>("transient fail")
        })
    });
    e_fail.wait();
    let ep2 = Arc::clone(&err_sf_pool);
    let tf2 = std::thread::spawn(move || {
        Sheet::try_intern_class_in_pool_with_limit(&ep2, 1, &["sf-retry"], || {
            CompiledSheet::parse_css(".sf { color: red; }", CapabilityMatrix::CURRENT)
        })
    });
    std::thread::sleep(std::time::Duration::from_millis(20));
    r_fail.wait();
    assert!(tf1.join().unwrap().is_err());
    assert!(tf2.join().unwrap().unwrap().is_ok());
    assert_eq!(err_sf_pool.read().unwrap().len(), 1);
    assert_eq!(err_sf_pool.read().unwrap().reserved(), 0);

    // 7c. Same-thread same-key reentrancy (direct A -> A and indirect A -> B -> A) must return
    //     `SheetInternError::ReentrantCompile` promptly without deadlock or leaking outer pool entries.
    let re_pool = RwLock::new(ClassSheetPool::default());
    let mut inner_ran = false;
    let outer = Sheet::try_intern_class_in_pool_with_limit(&re_pool, 2, &["reenter-ok"], || {
        let inner =
            Sheet::try_intern_class_in_pool_with_limit(&re_pool, 2, &["reenter-ok"], || {
                inner_ran = true;
                Ok::<_, std::convert::Infallible>(CompiledSheet::empty())
            })
            .unwrap();
        assert!(matches!(inner, Err(SheetInternError::ReentrantCompile)));
        // Indirect A -> B -> A must also return `ReentrantCompile` without deadlocking on A.
        let via_b = Sheet::try_intern_class_in_pool_with_limit(&re_pool, 2, &["reenter-b"], || {
            let back_a =
                Sheet::try_intern_class_in_pool_with_limit(&re_pool, 2, &["reenter-ok"], || {
                    Ok::<_, std::convert::Infallible>(CompiledSheet::empty())
                })
                .unwrap();
            assert!(matches!(back_a, Err(SheetInternError::ReentrantCompile)));
            Ok::<_, std::convert::Infallible>(CompiledSheet::empty())
        })
        .unwrap()
        .unwrap();
        assert!(!via_b.is_empty());
        Ok::<_, std::convert::Infallible>(CompiledSheet::empty())
    })
    .unwrap()
    .unwrap();
    assert!(!inner_ran);
    assert!(!outer.is_empty());
    assert_eq!(re_pool.read().unwrap().len(), 2);
    assert_eq!(re_pool.read().unwrap().reserved(), 0);

    let sentinel_re = "--sec-reentrant-no-leak-sentinel";
    let pub_re = Sheet::try_intern_compiled_class_with(&["sec-reenter-pub-v2"], || {
        let inner = Sheet::try_intern_compiled_class_with(&["sec-reenter-pub-v2"], || {
            CompiledSheet::parse_css(
                &format!(".sec-reenter-pub-v2 {{ {sentinel_re}: 1px; }}"),
                CapabilityMatrix::CURRENT,
            )
        })
        .unwrap();
        assert!(matches!(inner, Err(SheetInternError::ReentrantCompile)));
        Ok::<_, SheetParseError>(CompiledSheet::empty())
    })
    .unwrap()
    .unwrap();
    assert_eq!(pub_re.compiled_ref().unwrap().rule_count(), 0);
    assert!(CustomPropId::lookup_existing(sentinel_re).is_none());

    // 7d. `Sheet::interned_compiled_blob` isolates by (tokens, blob bytes) and never poisons the
    //     deterministic Tailwind lowering pool (`try_intern_lowered_class_with`).
    let evil_sheet =
        CompiledSheet::parse_css(".sec-blob-iso { color: red; }", CapabilityMatrix::CURRENT)
            .unwrap();
    let legit_sheet =
        CompiledSheet::parse_css(".sec-blob-iso { color: blue; }", CapabilityMatrix::CURRENT)
            .unwrap();
    let evil_blob: &'static [u8] = Box::leak(encode_compiled_sheet(&evil_sheet).into_boxed_slice());
    let evil_blob_copy: &'static [u8] =
        Box::leak(encode_compiled_sheet(&evil_sheet).into_boxed_slice());
    let legit_blob: &'static [u8] =
        Box::leak(encode_compiled_sheet(&legit_sheet).into_boxed_slice());
    let s_evil_1 = Sheet::interned_compiled_blob(&["sec-blob-iso"], evil_blob);
    let s_evil_2 = Sheet::interned_compiled_blob(&["sec-blob-iso"], evil_blob_copy);
    let s_legit = Sheet::interned_compiled_blob(&["sec-blob-iso"], legit_blob);
    assert!(std::ptr::eq(s_evil_1, s_evil_2));
    assert!(!std::ptr::eq(s_evil_1, s_legit));
    let lowered_iso = Sheet::try_intern_lowered_class_with(&["sec-blob-iso"], || {
        Ok::<_, std::convert::Infallible>(legit_sheet.clone())
    })
    .unwrap()
    .unwrap();
    assert!(!std::ptr::eq(s_evil_1, lowered_iso));

    // 7e. Unchecked (`checked_current = false`) decoded sheets & inline decls sharing a single
    //     large `ValuePoolId` across thousands of declarations validate in linear time via `CurrentDeclMemo`.
    let big_ff = format!(
        "font-family: {}",
        std::iter::repeat_n("a", 4_000)
            .collect::<Vec<_>>()
            .join(", ")
    );
    let single_unchecked =
        InlineDecl::parse_css(&big_ff, CapabilityMatrix::FULL_CASCADE).expect("parse big ff");
    let many_unchecked: Vec<InlineDecl> =
        std::iter::repeat_n(single_unchecked[0], 10_000).collect();
    let zci_unchecked = encode_inline_decls(&many_unchecked);
    let decoded_unchecked = decode_inline_decls(&zci_unchecked).expect("decode unchecked ZCI1");
    let t_memo = std::time::Instant::now();
    let env = super::super::Environment::default();
    let facts = super::super::Facts::standalone(super::super::NodeFacts::new("view"));
    let res_4k = super::super::Resolve::resolve_layers(
        &super::super::StyleLayers {
            inline: &decoded_unchecked,
            ..super::super::StyleLayers::EMPTY
        },
        &facts,
        &Default::default(),
        None,
        &env,
    );
    assert!(matches!(
        res_4k,
        Err(super::super::ResolveError::InternCapacity(_))
    ));
    let med_ff = format!(
        "font-family: {}",
        std::iter::repeat_n("a", 300).collect::<Vec<_>>().join(", ")
    );
    let med_unchecked =
        InlineDecl::parse_css(&med_ff, CapabilityMatrix::FULL_CASCADE).expect("parse med ff");
    let many_med: Vec<InlineDecl> = std::iter::repeat_n(med_unchecked[0], 10_000).collect();
    let dec_med = decode_inline_decls(&encode_inline_decls(&many_med)).expect("decode med ZCI1");
    let _ = super::super::Resolve::resolve_layers(
        &super::super::StyleLayers {
            inline: &dec_med,
            ..super::super::StyleLayers::EMPTY
        },
        &facts,
        &Default::default(),
        None,
        &env,
    )
    .expect("10k shared unchecked 300-item font-family decls must resolve cleanly");
    assert!(
        t_memo.elapsed() < std::time::Duration::from_secs(5),
        "10k shared unchecked decls took {:?}",
        t_memo.elapsed()
    );
}
