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

    // B7: Per-rule compound_lookup Phase-2 clone bytes are charged in Phase 1 before commit
    let big_cls = "c".repeat(4_000);
    let s_b7 = "--sec-b7-rel-lookup";
    let mut w_b7 = BlobWriter::new();
    w_b7.write_bytes(&MAGIC_SHEET);
    w_b7.write_u32(BLOB_ABI_HASH);
    w_b7.write_u8(0);
    w_b7.write_varint(3);
    for s in [s_b7, "leaf", big_cls.as_str()] {
        w_b7.write_varint(s.len());
        w_b7.write_bytes(s.as_bytes());
    }
    w_b7.write_varint(1);
    w_b7.write_varint(0);
    w_b7.write_varint(0); // pool
    // 1,200 rules sharing the SAME 4 KiB ancestor compound `.cccc... .leaf` -> ~4.8 MiB of per-rule HashMap clones > 4 MiB budget
    w_b7.write_varint(1_200);
    for _ in 0..1_200 {
        w_b7.write_u8(0);
        w_b7.write_opt_varint(None);
        w_b7.write_opt_varint(None);
        w_b7.write_varint(1); // 1 complex selector
        // head = .<4000-byte class>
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
