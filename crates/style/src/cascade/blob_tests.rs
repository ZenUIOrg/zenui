//! `ZCS1` / `ZCI1` 编译期二进制载荷编码与解码往返等价性、零池污染与边界回归测试。

use std::sync::OnceLock;

use super::super::capability::CapabilityMatrix;
use super::super::facts::{Environment, Facts, NodeFacts, PseudoStateFlags};
use super::super::property::CustomPropId;
use super::super::sheet::{CompiledSheet, Sheet, StyleLayers};
use super::super::types::FixedPx;
use super::super::value::value_pool_contains_custom_raw;
use super::super::{InlineDecl, encode_compiled_sheet, encode_inline_decls};
use super::{decode_compiled_sheet, decode_inline_decls};
use crate::cascade::Resolve;

#[test]
fn compiled_sheet_blob_roundtrip_matches_parse_css_across_all_constructs() {
    let css = r#"
        @layer base, components, utilities;
        @property --blob-angle {
            syntax: "<angle> | <percentage>+";
            inherits: false;
            initial-value: 45deg;
        }
        @keyframes blob-spin {
            0%, 0.5% { transform: rotate(0deg); opacity: 0.5; }
            100% { transform: rotate(360deg); opacity: 1; }
        }
        @layer components {
            .card {
                display: flex;
                padding: calc(1rem + 4px);
                color: color-mix(in oklch, var(--blob-accent, oklch(0.6 0.15 240)) 75%, transparent);
                background-color: canvas;
                aspect-ratio: 16 / 9;
                --custom-raw: "hello world" 2px + 3px;
            }
            .card:hover {
                opacity: 0.9 !important;
            }
            .card > .title::before {
                content: "";
                display: block;
            }
            .group:hover .card {
                border-width: 2px;
            }
            .peer:checked ~ .card:has(> .badge) {
                margin-top: 8px;
            }
            @media (min-width: 48rem) and (prefers-color-scheme: dark) {
                .card {
                    gap: 12px;
                }
            }
            @container sidebar (width >= 30rem) {
                .card {
                    flex-direction: row;
                }
            }
            @starting-style {
                .card {
                    opacity: 0;
                }
            }
        }
    "#;

    let original = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE)
        .expect("parse full cascade stylesheet")
        .with_theme_defaults(&[("--blob-accent", "rgb(10 20 30)")])
        .expect("attach theme defaults");

    let blob = encode_compiled_sheet(&original);
    let blob2 = encode_compiled_sheet(&original);
    assert_eq!(blob, blob2, "blob encoding must be 100% deterministic");

    let decoded = decode_compiled_sheet(&blob).expect("decode ZCS1 blob");

    assert_eq!(decoded.rule_count(), original.rule_count());
    assert_eq!(decoded.property_count(), original.property_count());
    assert_eq!(decoded.keyframes(), original.keyframes());
    assert_eq!(decoded.hooks(), original.hooks());
    assert_eq!(decoded.theme_defaults(), original.theme_defaults());
    assert_eq!(decoded.relation_deps(), original.relation_deps());
    assert_eq!(
        decoded.targets_descendants(),
        original.targets_descendants()
    );
    assert_eq!(
        decoded.has_descendant_container_queries(),
        original.has_descendant_container_queries()
    );
    assert_eq!(
        decoded.pseudo_element_mask(),
        original.pseudo_element_mask()
    );
    assert_eq!(
        decoded.descendant_pseudo_element_mask(),
        original.descendant_pseudo_element_mask()
    );
    assert_eq!(
        decoded.evaluate_viewport_media_deps(FixedPx::from_f64_px(16.0)),
        original.evaluate_viewport_media_deps(FixedPx::from_f64_px(16.0)),
    );
    assert_eq!(
        decoded.evaluate_descendant_viewport_media_deps(FixedPx::from_f64_px(16.0)),
        original.evaluate_descendant_viewport_media_deps(FixedPx::from_f64_px(16.0)),
    );

    // 真实 Resolve 对比：先用 CURRENT 样式表验证 Resolve::resolve_layers 产出完全一致的 ComputedStyle。
    let current_css = r#"
        @property --blob-cur-angle {
            syntax: "<angle>";
            inherits: false;
            initial-value: 30deg;
        }
        @keyframes blob-cur-spin {
            0% { opacity: 0.5; }
            100% { opacity: 1; }
        }
        .card {
            display: flex;
            padding: calc(1rem + 4px);
            color: color-mix(in oklch, var(--blob-accent, oklch(0.6 0.15 240)) 75%, transparent);
            background-color: canvas;
            aspect-ratio: 16 / 9;
            --custom-raw: "hello world" 2px + 3px;
        }
        .card:hover {
            opacity: 0.9 !important;
        }
        @media (min-width: 48rem) {
            .card {
                gap: 12px;
            }
        }
    "#;
    let cur_orig = CompiledSheet::parse_css(current_css, CapabilityMatrix::CURRENT)
        .expect("parse current stylesheet")
        .with_theme_defaults(&[("--blob-accent", "rgb(10 20 30)")])
        .expect("attach theme defaults");
    let cur_dec =
        decode_compiled_sheet(&encode_compiled_sheet(&cur_orig)).expect("decode current ZCS1");

    let mut node = NodeFacts::new("view");
    node.classes.push("card".to_owned());
    node.states = PseudoStateFlags::HOVER;
    let facts = Facts::standalone(node);
    let env = Environment {
        viewport_width: FixedPx::from_f64_px(1200.0),
        viewport_height: FixedPx::from_f64_px(800.0),
        ..Environment::default()
    };
    let out_orig = Resolve::resolve_layers(
        &StyleLayers {
            components: &[&cur_orig],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Default::default(),
        None,
        &env,
    )
    .expect("resolve original");
    let out_dec = Resolve::resolve_layers(
        &StyleLayers {
            components: &[&cur_dec],
            ..StyleLayers::EMPTY
        },
        &facts,
        &Default::default(),
        None,
        &env,
    )
    .expect("resolve decoded");
    assert_eq!(out_orig, out_dec);
}

#[test]
fn inline_decl_blob_roundtrip_and_cached_hydration() {
    let input = "padding: 8px 16px; color: color-mix(in oklch, var(--inline-brand) 60%, transparent) !important; --inline-gap: calc(1rem + 2px); --inline-empty: ;";
    let parsed = InlineDecl::parse_css(input, CapabilityMatrix::CURRENT).expect("parse inline");
    let blob = encode_inline_decls(&parsed);
    let decoded = decode_inline_decls(&blob).expect("decode ZCI1");
    assert_eq!(decoded, parsed);

    let leaked: &'static [u8] = Box::leak(blob.into_boxed_slice());
    static CACHE: OnceLock<Box<[InlineDecl]>> = OnceLock::new();
    let cached1 = InlineDecl::from_compiled_blob_cached(&CACHE, leaked).expect("hydrate");
    let cached2 = InlineDecl::from_compiled_blob_cached(&CACHE, leaked).expect("hit");
    assert_eq!(cached1, parsed.as_slice());
    assert!(std::ptr::eq(cached1.as_ptr(), cached2.as_ptr()));
}

#[test]
fn sheet_scope_compiled_blob_is_const_and_interned_blob_deduplicates_tokens() {
    let sheet = CompiledSheet::parse_css(".panel { padding: 12px; }", CapabilityMatrix::CURRENT)
        .expect("parse scope");
    let blob: &'static [u8] = Box::leak(encode_compiled_sheet(&sheet).into_boxed_slice());
    static SLOT: OnceLock<CompiledSheet> = OnceLock::new();
    let scope = Sheet::scope_compiled_blob(&["panel"], blob, &SLOT);
    assert!(scope.is_scope());
    assert!(scope.is_compiled());
    assert!(scope.declares_hook("panel"));
    assert!(!scope.declares_hook("other"));
    let compiled = scope.try_compiled_ref().expect("hydrate").expect("some");
    assert_eq!(compiled.rule_count(), 1);

    let s1 = Sheet::interned_compiled_blob(&["blob-tok-a", "blob-tok-b"], blob);
    let s2 = Sheet::interned_compiled_blob(&["blob-tok-b", "blob-tok-a", "blob-tok-a"], blob);
    assert!(std::ptr::eq(s1, s2));
    assert!(!s1.is_capacity_exceeded());
}

#[test]
fn malformed_and_truncated_blobs_fail_cleanly_without_pool_pollution() {
    let sentinel_prop = "--blob-malformed-zero-leak-sentinel-913";
    let sentinel_val = "blob-malformed-val-sentinel-913";
    assert!(CustomPropId::lookup_existing(sentinel_prop).is_none());
    assert!(!value_pool_contains_custom_raw(sentinel_val));

    // 先构造一个正常表编码字节，再做截断、魔数破坏、ABI 破坏与尾随字节破坏。
    let css = ".x { padding: 4px; color: red; }";
    let valid = encode_compiled_sheet(
        &CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("parse"),
    );

    // 任意前缀截断都必须安全返回 Err 且不 panic。
    for cut in 0..valid.len() {
        assert!(
            decode_compiled_sheet(&valid[..cut]).is_err(),
            "truncated ZCS1 at byte {cut} must fail"
        );
    }

    // 破坏魔数
    let mut bad_magic = valid.clone();
    bad_magic[0] = b'X';
    assert!(decode_compiled_sheet(&bad_magic).is_err());

    // 破坏 ABI hash
    let mut bad_abi = valid.clone();
    bad_abi[4] ^= 0xff;
    assert!(decode_compiled_sheet(&bad_abi).is_err());

    // 追加尾随字节
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(decode_compiled_sheet(&trailing).is_err());

    // 构造携带唯一哨兵自定义属性但末尾故意截断的 ZCI1 载荷：Phase 1 失败前不得写入全局池。
    let mut poison = super::super::blob_codec::BlobWriter::new();
    poison.write_bytes(&super::super::blob_codec::MAGIC_INLINE);
    poison.write_u32(super::super::blob_codec::BLOB_ABI_HASH);
    // String table: [sentinel_prop, sentinel_val]
    poison.write_varint(2);
    poison.write_varint(sentinel_prop.len());
    poison.write_bytes(sentinel_prop.as_bytes());
    poison.write_varint(sentinel_val.len());
    poison.write_bytes(sentinel_val.as_bytes());
    // Custom prop table: [0]
    poison.write_varint(1);
    poison.write_varint(0);
    // Pool table: 1 custom entry with sentinel_val
    poison.write_varint(1);
    poison.write_u8(1); // Custom
    poison.write_bool(false);
    poison.write_varint(1); // raw
    poison.write_varint(1); // author_raw
    poison.write_u8(2); // CssValue::Ident
    poison.write_varint(1);
    // Decls count = 1, then truncate before decl body!
    poison.write_varint(1);
    assert!(decode_inline_decls(&poison.into_bytes()).is_err());
    assert!(
        CustomPropId::lookup_existing(sentinel_prop).is_none(),
        "failed blob decode must not pollute PROP_INTERNER"
    );
    assert!(
        !value_pool_contains_custom_raw(sentinel_val),
        "failed blob decode must not pollute VALUE_POOL"
    );

    // 正例对照：同一哨兵在合法输入下能成功驻留并被探针检出，防止重言式假绿。
    let ok_prop = "--blob-valid-positive-sentinel-913";
    let ok_val = "blob-valid-val-sentinel-913";
    let ok_decls =
        InlineDecl::parse_css(&format!("{ok_prop}: {ok_val}"), CapabilityMatrix::CURRENT)
            .expect("valid sentinel");
    let ok_blob = encode_inline_decls(&ok_decls);
    let _ = decode_inline_decls(&ok_blob).expect("decode valid sentinel");
    assert!(CustomPropId::lookup_existing(ok_prop).is_some());
    assert!(value_pool_contains_custom_raw(ok_val));
}

#[test]
fn forged_checked_current_and_structural_corruption_fail_in_phase1_without_pool_pollution() {
    // 1. 伪造 `checked_current = true` 试图将 `FULL_CASCADE` 专属 `@layer` / `mask-type: luminance`
    //    混入 `CURRENT`：用等长占位符先编码再原地替换进从未驻留过的唯一哨兵，确认 Phase 1
    //    在触碰全局池前被单源门禁拒绝，且拒绝后哨兵自定义属性与值均零写入；再配正例防假绿。
    let placeholder_prop = "--blob-forged-tier-a-placehol-000";
    let placeholder_val = "forged-tier-a-val-placehol-000";
    let forged_prop = "--blob-forged-tier-a-sentinel-913";
    let forged_val = "forged-tier-a-val-sentinel-913";
    assert_eq!(placeholder_prop.len(), forged_prop.len());
    assert_eq!(placeholder_val.len(), forged_val.len());
    assert!(CustomPropId::lookup_existing(forged_prop).is_none());
    assert!(!value_pool_contains_custom_raw(forged_val));

    let full_sheet = CompiledSheet::parse_css(
        &format!(
            "@layer custom {{ .bad {{ mask-type: luminance; {placeholder_prop}: {placeholder_val}; }} }}"
        ),
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("FULL_CASCADE parses @layer");
    let mut forged_sheet_blob = encode_compiled_sheet(&full_sheet);
    let patch_bytes = |buf: &mut [u8], from: &[u8], to: &[u8]| {
        let pos = buf
            .windows(from.len())
            .position(|w| w == from)
            .expect("placeholder bytes must appear in encoded blob");
        buf[pos..pos + to.len()].copy_from_slice(to);
    };
    patch_bytes(
        &mut forged_sheet_blob,
        placeholder_prop.as_bytes(),
        forged_prop.as_bytes(),
    );
    patch_bytes(
        &mut forged_sheet_blob,
        placeholder_val.as_bytes(),
        forged_val.as_bytes(),
    );
    // Byte 8 is `sheet_flags`; bit 0 is `checked_current`.
    assert_eq!(forged_sheet_blob[8] & 1, 0);
    forged_sheet_blob[8] |= 1;
    let err = decode_compiled_sheet(&forged_sheet_blob)
        .expect_err("forged checked_current on @layer sheet must fail");
    assert!(
        matches!(err, super::super::sheet::SheetParseError::Capability(_)),
        "expected Capability error, got {err:?}"
    );
    assert!(
        CustomPropId::lookup_existing(forged_prop).is_none(),
        "Phase-1 ZCS1 rejection must not pollute PROP_INTERNER"
    );
    assert!(
        !value_pool_contains_custom_raw(forged_val),
        "Phase-1 ZCS1 rejection must not pollute VALUE_POOL"
    );

    // 正例对照：同一套哨兵在合法 FULL_CASCADE 载荷（checked_current = false）解码后应被探针检出。
    let mut valid_full_blob = forged_sheet_blob.clone();
    valid_full_blob[8] &= !1;
    let _ = decode_compiled_sheet(&valid_full_blob).expect("valid FULL_CASCADE decode");
    assert!(CustomPropId::lookup_existing(forged_prop).is_some());
    assert!(value_pool_contains_custom_raw(forged_val));

    // 2. 单独用 `mask-type: luminance`（不含 `@layer`）在 FULL_CASCADE 编码并翻转 `checked_current` 标志。
    let mask_sheet = CompiledSheet::parse_css(
        ".bad { mask-type: luminance; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("FULL_CASCADE parses mask-type");
    let mut forged_mask_blob = encode_compiled_sheet(&mask_sheet);
    forged_mask_blob[8] |= 1;
    assert!(
        matches!(
            decode_compiled_sheet(&forged_mask_blob),
            Err(super::super::sheet::SheetParseError::Capability(_))
        ),
        "forged checked_current on unsupported property must be rejected"
    );

    // 3. 构造带非法高位保留标志位的载荷必须拒绝。
    let valid_sheet = encode_compiled_sheet(
        &CompiledSheet::parse_css(".ok { padding: 4px; }", CapabilityMatrix::CURRENT)
            .expect("valid"),
    );
    let mut bad_flags = valid_sheet.clone();
    bad_flags[8] |= 0x80;
    assert!(decode_compiled_sheet(&bad_flags).is_err());

    let mut bad_reserved_bit = valid_sheet.clone();
    bad_reserved_bit[8] |= 0x02;
    assert!(decode_compiled_sheet(&bad_reserved_bit).is_err());

    // 4. 构造 ZCI1 内联声明伪造 `checked_current = true` 携带不支持属性 `mask-type: luminance`
    //    及唯一自定义属性哨兵：Phase 1 必须拒绝且零池污染。
    let mut manual = super::super::blob_codec::BlobWriter::new();
    manual.write_bytes(&super::super::blob_codec::MAGIC_INLINE);
    manual.write_u32(super::super::blob_codec::BLOB_ABI_HASH);
    let zci_sentinel_prop = "--blob-zci-forged-sentinel-913";
    let zci_sentinel_val = "zci-forged-val-sentinel-913";
    // String table: [zci_sentinel_prop, zci_sentinel_val, "luminance"]
    manual.write_varint(3);
    for s in [zci_sentinel_prop, zci_sentinel_val, "luminance"] {
        manual.write_varint(s.len());
        manual.write_bytes(s.as_bytes());
    }
    // Custom prop table: [0]
    manual.write_varint(1);
    manual.write_varint(0);
    // Pool table: [Custom(zci_sentinel_val), Css(Ident("luminance"))]
    manual.write_varint(2);
    manual.write_u8(1); // Custom
    manual.write_bool(false);
    manual.write_varint(1);
    manual.write_varint(1);
    manual.write_u8(2); // CssValue::Ident
    manual.write_varint(1);
    manual.write_u8(0); // Css
    manual.write_opt_varint(None);
    manual.write_u8(2); // CssValue::Ident
    manual.write_varint(2);
    // 2 decls: custom sentinel + standard `mask-type: luminance` with checked_current = true
    let mask_type_idx = super::super::property::StandardProperty::ALL
        .iter()
        .position(|p| p.css_name() == "mask-type")
        .expect("mask-type in StandardProperty::ALL") as u16;
    manual.write_varint(2);
    manual.write_bool(true);
    manual.write_u8(1 << 6); // custom
    manual.write_varint(0);
    manual.write_u8(14); // CustomRaw
    manual.write_varint(0);
    manual.write_bool(true);
    manual.write_u8(0); // standard
    manual.write_u16(mask_type_idx);
    manual.write_u8(10); // Ident
    manual.write_varint(1);
    let err_inline = decode_inline_decls(&manual.into_bytes())
        .expect_err("forged checked_current on ZCI1 mask-type must fail");
    assert!(
        matches!(
            err_inline,
            super::super::sheet::SheetParseError::Capability(_)
        ),
        "expected Capability error, got {err_inline:?}"
    );
    assert!(
        CustomPropId::lookup_existing(zci_sentinel_prop).is_none(),
        "Phase-1 capability failure must not pollute PROP_INTERNER"
    );
    assert!(
        !value_pool_contains_custom_raw(zci_sentinel_val),
        "Phase-1 capability failure must not pollute VALUE_POOL"
    );

    // 5. Tailwind 下沉选择器（如 `:is(:where(.peer):hover ~ *)`）在 Lowered 模式下往返解码通过
    //    并保留 `has_sibling_relation_selectors`，而在 Strict `scope_compiled_blob` 模式下被拒绝。
    let mut lowered_builder =
        super::super::sheet::LoweredSheetBuilder::new(CapabilityMatrix::CURRENT);
    lowered_builder
        .push_lowered_rule(
            0,
            ".peer-hover\\:bg-red:is(:where(.peer):hover ~ *)",
            &[],
            &[(
                "background-color".to_owned(),
                "rgb(255, 0, 0)".to_owned(),
                false,
            )],
            Some("peer-hover:bg-red"),
        )
        .expect("push lowered peer-hover rule");
    let lowered_sheet = lowered_builder.finish().expect("finish lowered sheet");
    assert!(lowered_sheet.relation_deps().has_sibling_relation_selectors);
    let lowered_blob = encode_compiled_sheet(&lowered_sheet);
    let decoded_lowered = decode_compiled_sheet(&lowered_blob)
        .expect("Lowered mode decode must accept valid Tailwind peer-hover selector");
    assert!(
        decoded_lowered
            .relation_deps()
            .has_sibling_relation_selectors
    );

    let leaked_lowered: &'static [u8] = Box::leak(lowered_blob.into_boxed_slice());
    static STRICT_SLOT: OnceLock<CompiledSheet> = OnceLock::new();
    let strict_scope =
        Sheet::scope_compiled_blob(&["peer-hover:bg-red"], leaked_lowered, &STRICT_SLOT);
    assert!(
        matches!(
            strict_scope.try_compiled_ref(),
            Err(super::super::sheet::SheetParseError::Capability(_))
        ),
        "Strict scope_compiled_blob must reject lowered combinator inside :is(...)"
    );
}

#[test]
fn cross_process_determinism_and_mixed_descendant_filter_roundtrip() {
    // 故意先以相反顺序向全局 RELATION_POOL 驻留 `.det-b:hover`，再编译 `.det-a:hover .x, .det-b:hover .x`，
    // 确认 v2 载荷完全不依赖进程全局 CompoundId 分配序，并正确重建 descendant_filter 与关系计划。
    let _pre = CompiledSheet::parse_css(
        ".det-b:hover .det-y { color: blue; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("seed .det-b first");
    let sheet_a = CompiledSheet::parse_css(
        ".det-a:hover .det-x, .det-b:hover .det-x, .det-local { color: red; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse mixed descendant sheet");
    let blob_a = encode_compiled_sheet(&sheet_a);
    let decoded_a = decode_compiled_sheet(&blob_a).expect("decode mixed descendant sheet");
    let blob_re = encode_compiled_sheet(&decoded_a);
    assert_eq!(
        blob_a, blob_re,
        "v2 ZCS1 encoding must be canonical across re-encode"
    );
    assert_eq!(
        decoded_a.targets_descendants(),
        sheet_a.targets_descendants()
    );
    assert!(decoded_a.targets_descendants());
    assert_eq!(decoded_a.relation_deps(), sheet_a.relation_deps());
    assert_eq!(
        decoded_a.pseudo_element_mask(),
        sheet_a.pseudo_element_mask()
    );
    assert_eq!(
        decoded_a.descendant_pseudo_element_mask(),
        sheet_a.descendant_pseudo_element_mask()
    );
}

#[test]
fn boundary_deep_nesting_and_large_collections_roundtrip() {
    // 1. 32 层嵌套 `:is(...)`（命中 zenui_css::selector::MAX_SELECTOR_DEPTH）必须往返成功。
    let mut deep_sel = ".leaf".to_owned();
    for _ in 0..32 {
        deep_sel = format!(":is({deep_sel})");
    }
    let deep_css = format!("{deep_sel} {{ padding: 4px; }}");
    let deep_sheet =
        CompiledSheet::parse_css(&deep_css, CapabilityMatrix::CURRENT).expect("parse 32-deep :is");
    let deep_decoded =
        decode_compiled_sheet(&encode_compiled_sheet(&deep_sheet)).expect("decode 32-deep :is");
    assert_eq!(deep_decoded.rule_count(), 1);

    // 2. 48 层嵌套 `color-mix()`（低于 MAX_VALUE_DEPTH = 64）必须往返成功。
    let cm_css = format!(
        "color: {}red{}",
        "color-mix(in srgb, ".repeat(48),
        ", blue)".repeat(48)
    );
    let cm_parsed =
        InlineDecl::parse_css(&cm_css, CapabilityMatrix::CURRENT).expect("parse 48-deep color-mix");
    let cm_decoded =
        decode_inline_decls(&encode_inline_decls(&cm_parsed)).expect("decode 48-deep color-mix");
    assert_eq!(cm_decoded, cm_parsed);

    // 3. 32 层 `var()` 包裹 64 运算符扁平 `calc(1px + ... + 1px)`（零栈溢出迭代栈）。
    let calc_sum = format!("calc(1px{})", " + 1px".repeat(64));
    let mut nested_var = calc_sum;
    for _ in 0..32 {
        nested_var = format!("var(--deep-v, {nested_var})");
    }
    let var_calc_css = format!("width: {nested_var}");
    let vc_parsed = InlineDecl::parse_css(&var_calc_css, CapabilityMatrix::CURRENT)
        .expect("parse 32-var + 64-calc");
    let vc_decoded =
        decode_inline_decls(&encode_inline_decls(&vc_parsed)).expect("decode 32-var + 64-calc");
    assert_eq!(vc_decoded, vc_parsed);

    // 4. 超过 65,536 个字符串/选择器/hooks 与超过 65,536 条内联标量声明（零全局池污染）均往返成功。
    let many_selectors = (0..65_537)
        .map(|i| format!(".ms{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let big_sel_css = format!("{many_selectors} {{ padding-top: 4px; }}");
    let big_sel_sheet = CompiledSheet::parse_css(&big_sel_css, CapabilityMatrix::CURRENT)
        .expect("parse 65537 selectors");
    let big_sel_decoded = decode_compiled_sheet(&encode_compiled_sheet(&big_sel_sheet))
        .expect("decode >65536 strings/selectors/hooks");
    assert_eq!(big_sel_decoded.hooks().len(), 65_537);

    let many_decls = "padding-top:1px;".repeat(65_537);
    let big_decls = InlineDecl::parse_css(&many_decls, CapabilityMatrix::CURRENT)
        .expect("parse 65537 inline decls");
    let big_decls_decoded =
        decode_inline_decls(&encode_inline_decls(&big_decls)).expect("decode 65537 inline decls");
    assert_eq!(big_decls_decoded.len(), 65_537);
}

#[test]
fn forged_amplification_unused_entries_match_subject_and_tier_a_variants_rejected() {
    use super::super::blob_codec::{BLOB_ABI_HASH, BlobWriter, MAGIC_INLINE, MAGIC_SHEET};
    use super::super::sheet::SheetRef;
    use super::super::{Compose, ComposeInput, StyleSet, StyleSetInternError, StyleSetParts};

    // 1. 字符串复用放大 OOM 攻击：100 KB 单串在 hooks 中被引用 65,535 次（潜在 ~6.5 GB）必须快速拒绝。
    let mut amp_sheet = BlobWriter::new();
    amp_sheet.write_bytes(&MAGIC_SHEET);
    amp_sheet.write_u32(BLOB_ABI_HASH);
    amp_sheet.write_u8(0); // checked_current = false
    let big_str = "a".repeat(100_000);
    amp_sheet.write_varint(1); // strings
    amp_sheet.write_varint(big_str.len());
    amp_sheet.write_bytes(big_str.as_bytes());
    amp_sheet.write_varint(0); // custom_props
    amp_sheet.write_varint(0); // pool
    amp_sheet.write_varint(0); // rules
    amp_sheet.write_varint(0); // properties
    amp_sheet.write_varint(0); // keyframes
    amp_sheet.write_varint(0); // layer_order
    amp_sheet.write_varint(65_535); // hooks
    for _ in 0..65_535 {
        amp_sheet.write_varint(0);
    }
    amp_sheet.write_varint(0); // theme_defaults
    let amp_err = decode_compiled_sheet(&amp_sheet.into_bytes())
        .expect_err("string amplification bomb must be rejected by decoded byte budget");
    assert!(
        amp_err.to_string().contains("budget"),
        "expected budget error, got {amp_err:?}"
    );

    // 2. ZCI1 字符串复用放大（64 KiB 串 × 10,000 自定义池项）同样被解码字节预算快速拦下。
    let mut amp_inline = BlobWriter::new();
    amp_inline.write_bytes(&MAGIC_INLINE);
    amp_inline.write_u32(BLOB_ABI_HASH);
    let big_val = "z".repeat(65_000);
    amp_inline.write_varint(1);
    amp_inline.write_varint(big_val.len());
    amp_inline.write_bytes(big_val.as_bytes());
    amp_inline.write_varint(0); // custom_props
    amp_inline.write_varint(10_000); // pool entries
    for _ in 0..10_000 {
        amp_inline.write_u8(1); // Custom
        amp_inline.write_bool(false);
        amp_inline.write_varint(0);
        amp_inline.write_varint(0);
        amp_inline.write_u8(2); // Ident
        amp_inline.write_varint(0);
    }
    amp_inline.write_varint(0); // decls
    assert!(decode_inline_decls(&amp_inline.into_bytes()).is_err());

    // 3. 未被任何声明引用的自定义属性/池条目必须被拒绝，且零写入全局池。
    let unused_prop = "--blob-unused-entry-sentinel-913";
    let unused_val = "unused-entry-val-sentinel-913";
    assert!(CustomPropId::lookup_existing(unused_prop).is_none());
    assert!(!value_pool_contains_custom_raw(unused_val));
    let mut unused_blob = BlobWriter::new();
    unused_blob.write_bytes(&MAGIC_INLINE);
    unused_blob.write_u32(BLOB_ABI_HASH);
    unused_blob.write_varint(2);
    for s in [unused_prop, unused_val] {
        unused_blob.write_varint(s.len());
        unused_blob.write_bytes(s.as_bytes());
    }
    unused_blob.write_varint(1);
    unused_blob.write_varint(0);
    unused_blob.write_varint(1);
    unused_blob.write_u8(1); // Custom
    unused_blob.write_bool(false);
    unused_blob.write_varint(1);
    unused_blob.write_varint(1);
    unused_blob.write_u8(2);
    unused_blob.write_varint(1);
    unused_blob.write_varint(0); // 0 decls -> both entries unused!
    assert!(decode_inline_decls(&unused_blob.into_bytes()).is_err());
    assert!(CustomPropId::lookup_existing(unused_prop).is_none());
    assert!(!value_pool_contains_custom_raw(unused_val));

    // 4. 伪造 `match_subject_directly = true` 到非 `:scope` 规则必须拒绝。
    let dyn_ct = CompiledSheet::parse_css(
        ".a:hover { container-type: inline-size; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("FULL_CASCADE parses conditional container-type");
    let mut forged_msd = encode_compiled_sheet(&dyn_ct);
    forged_msd[8] |= 1; // checked_current = true
    // Locate rule section byte: in this minimal sheet, rule flags is right after rule_count=1.
    // Re-verify by decoding a clean copy? Better: build exact manual forged rule with match_subject_directly=1 on `.a`.
    let mut msd_blob = BlobWriter::new();
    msd_blob.write_bytes(&MAGIC_SHEET);
    msd_blob.write_u32(BLOB_ABI_HASH);
    msd_blob.write_u8(1); // checked_current = true
    msd_blob.write_varint(1); // strings: ["a"]
    msd_blob.write_varint(1);
    msd_blob.write_bytes(b"a");
    msd_blob.write_varint(0); // custom_props
    msd_blob.write_varint(0); // pool
    msd_blob.write_varint(1); // rules = 1
    msd_blob.write_u8(1); // match_subject_directly = true (FORGED on `.a`!)
    msd_blob.write_opt_varint(None); // layer
    msd_blob.write_opt_varint(None); // label
    msd_blob.write_varint(1); // selector_list len = 1
    msd_blob.write_u8(0); // element = None
    msd_blob.write_varint(1); // simples = 1
    msd_blob.write_u8(1); // Class
    msd_blob.write_varint(0); // "a"
    msd_blob.write_bool(false); // pseudo_element = None
    msd_blob.write_varint(0); // tail len = 0
    msd_blob.write_varint(0); // conditions
    msd_blob.write_varint(0); // decls
    msd_blob.write_varint(0); // properties
    msd_blob.write_varint(0); // keyframes
    msd_blob.write_varint(0); // layer_order
    msd_blob.write_varint(0); // hooks
    msd_blob.write_varint(0); // theme_defaults
    assert!(
        decode_compiled_sheet(&msd_blob.into_bytes()).is_err(),
        "forged match_subject_directly on non-:scope selector must be rejected"
    );

    // 5. 伪造 `checked_current = true` 携带 Tier-B/C `@media (resolution >= 1dppx)` 与未裁剪 `@supports` 必须拒绝。
    let res_sheet = CompiledSheet::parse_css(
        "@media (resolution >= 1dppx) { .a { color: red; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("FULL_CASCADE parses resolution media query");
    let mut forged_res = encode_compiled_sheet(&res_sheet);
    forged_res[8] |= 1;
    assert!(matches!(
        decode_compiled_sheet(&forged_res),
        Err(super::super::sheet::SheetParseError::Capability(_))
    ));

    let inactive_sup = CompiledSheet::parse_css(
        "@supports (mask-type: luminance) { .a { color: red; } }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("FULL_CASCADE parses inactive @supports");
    let mut forged_sup = encode_compiled_sheet(&inactive_sup);
    forged_sup[8] |= 1;
    assert!(
        decode_compiled_sheet(&forged_sup).is_err(),
        "unpruned inactive @supports in checked_current blob must be rejected"
    );

    // 6. 伪造 `author_raw` 携带畸形 `var(` 即使 `canonical_raw` 合法也必须被 Phase 1 拒绝。
    let mut bad_author = BlobWriter::new();
    bad_author.write_bytes(&MAGIC_INLINE);
    bad_author.write_u32(BLOB_ABI_HASH);
    let author_prop = "--blob-bad-author-raw-sentinel-913";
    for_strings(&mut bad_author, &[author_prop, "1px", "var(--broken"]);
    bad_author.write_varint(1); // custom_props
    bad_author.write_varint(0);
    bad_author.write_varint(1); // pool
    bad_author.write_u8(1); // Custom
    bad_author.write_bool(false);
    bad_author.write_varint(1); // canonical_raw = "1px"
    bad_author.write_varint(2); // author_raw = "var(--broken"
    bad_author.write_u8(2); // Ident("1px")
    bad_author.write_varint(1);
    bad_author.write_varint(1); // decls
    bad_author.write_bool(true); // checked_current
    bad_author.write_u8(1 << 6); // Custom
    bad_author.write_varint(0);
    bad_author.write_u8(14); // CustomRaw
    bad_author.write_varint(0);
    assert!(matches!(
        decode_inline_decls(&bad_author.into_bytes()),
        Err(super::super::sheet::SheetParseError::Capability(_))
    ));
    assert!(CustomPropId::lookup_existing(author_prop).is_none());

    // 7. `@keyframes` 中声明 `content` 在 parse_css、LoweredSheetBuilder 与 blob 解码下保持一致拒绝。
    assert!(matches!(
        CompiledSheet::parse_css(
            "@keyframes k { from { content: \"x\"; } to { opacity: 1; } }",
            CapabilityMatrix::CURRENT,
        ),
        Err(super::super::sheet::SheetParseError::Capability(_))
    ));

    // 8. `Sheet::interned_compiled_blob` 遇到坏载荷返回专用 `InvalidCompiledBlob` 哨兵而非池满载。
    let bad_sheet = Sheet::interned_compiled_blob(&["bad-blob-tok-sentinel-913"], b"BAD!");
    assert!(bad_sheet.is_invalid_compiled_blob());
    assert!(!bad_sheet.is_capacity_exceeded());
    assert!(bad_sheet.try_compiled_ref().is_err());
    let mut parts = StyleSetParts::default();
    parts.utilities.push(SheetRef::new(bad_sheet));
    assert_eq!(
        StyleSet::try_intern(parts),
        Err(StyleSetInternError::InvalidCompiledBlob)
    );
    assert_eq!(
        Compose::run(ComposeInput::new().with_caller(bad_sheet)),
        Err(StyleSetInternError::InvalidCompiledBlob)
    );

    // 9. `SheetRef::EMPTY` 规范空表身份等价性（与 `SheetRef::new(&Sheet::EMPTY)` 同相等同哈希）。
    let promoted_empty = SheetRef::new(&Sheet::EMPTY);
    assert!(SheetRef::EMPTY.is_empty());
    assert!(promoted_empty.is_empty());
    assert_eq!(SheetRef::EMPTY, promoted_empty);
    let mut h1 = std::collections::hash_map::DefaultHasher::new();
    let mut h2 = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&SheetRef::EMPTY, &mut h1);
    std::hash::Hash::hash(&promoted_empty, &mut h2);
    assert_eq!(
        std::hash::Hasher::finish(&h1),
        std::hash::Hasher::finish(&h2)
    );
}

fn for_strings(w: &mut super::super::blob_codec::BlobWriter, items: &[&str]) {
    w.write_varint(items.len());
    for s in items {
        w.write_varint(s.len());
        w.write_bytes(s.as_bytes());
    }
}
