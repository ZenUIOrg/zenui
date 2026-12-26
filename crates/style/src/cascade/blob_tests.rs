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
    //    混入 `CURRENT`：必须在 Phase 1 触碰全局池前被单源门禁拒绝，且哨兵自定义属性零写入。
    let forged_prop = "--blob-forged-tier-a-sentinel-913";
    let forged_val = "forged-tier-a-val-sentinel-913";
    assert!(CustomPropId::lookup_existing(forged_prop).is_none());
    assert!(!value_pool_contains_custom_raw(forged_val));

    let full_sheet = CompiledSheet::parse_css(
        &format!(
            "@layer custom {{ .bad {{ mask-type: luminance; {forged_prop}: {forged_val}; }} }}"
        ),
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("FULL_CASCADE parses @layer");
    let mut forged_sheet_blob = encode_compiled_sheet(&full_sheet);
    // Byte 8 is `sheet_flags`; bit 0 is `checked_current`.
    assert_eq!(forged_sheet_blob[8] & 1, 0);
    forged_sheet_blob[8] |= 1;
    let err = decode_compiled_sheet(&forged_sheet_blob)
        .expect_err("forged checked_current on @layer sheet must fail");
    assert!(
        matches!(err, super::super::sheet::SheetParseError::Capability(_)),
        "expected Capability error, got {err:?}"
    );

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

    let mut bad_pseudo_bits = valid_sheet.clone();
    bad_pseudo_bits[9] |= 0x10;
    assert!(decode_compiled_sheet(&bad_pseudo_bits).is_err());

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
