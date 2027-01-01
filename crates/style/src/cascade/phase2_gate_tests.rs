//! Phase 2 三层 `zenui-css` 拆分、零绕过 `CURRENT` 门禁、`ZCS1`/`ZCI1` v3 `required_caps`
//! 校验与强类型 `InlineDecl::from_typed_*` 等价性回归测试（默认特性与 `--all-features` 双轨运行）。

use crate::cascade::{
    CapabilityFlags, CapabilityMatrix, Environment, Facts, Inherited, InlineDecl, NodeFacts, Parse,
    ParseInput, Resolve, StyleLayers, decode_inline_decls, encode_inline_decls,
};
use crate::token::ColorToken;
use crate::{Color, Length, LengthUnit, Opacity};

#[test]
fn typed_inline_decl_constructors_match_parse_single_property_across_all_types() {
    for matrix in [CapabilityMatrix::CURRENT, CapabilityMatrix::FULL_CASCADE] {
        for prop in [
            "width",
            "height",
            "padding-top",
            "margin-left",
            "font-size",
            "--custom-len",
        ] {
            for len in [
                Length::px(0.0),
                Length::px(16.0),
                Length::px(12.5),
                Length::px(200.3),
                Length::px(1024.1),
                Length::from_fixed(i32::MAX, LengthUnit::Points),
                Length::from_fixed(i32::MIN + 1, LengthUnit::Points),
                Length::em(1.5),
                Length::em(1024.1),
                Length::percent(50.0),
                Length::percent(33.3),
                Length::px(-8.0),
            ] {
                let typed = InlineDecl::from_typed_length(prop, len, matrix);
                let parsed = InlineDecl::parse_single_property(prop, &len.to_css_value(), matrix);
                assert_eq!(
                    typed.is_ok(),
                    parsed.is_ok(),
                    "ok/err mismatch for length matrix={matrix:?} prop={prop} val={len:?}: typed={typed:?} parsed={parsed:?}"
                );
                if let (Ok(t), Ok(p)) = (typed, parsed) {
                    assert_eq!(
                        t, p,
                        "decl mismatch for length matrix={matrix:?} prop={prop} val={len:?}"
                    );
                }
            }
        }

        for prop in [
            "color",
            "background-color",
            "border-top-color",
            "width",
            "--custom-col",
        ] {
            for col in [
                Color::Literal([0x12, 0x34, 0x56, 0xff]),
                Color::Literal([0x12, 0x34, 0x56, 0x80]),
                Color::Token(ColorToken::Primary),
                Color::TokenAlpha(ColorToken::Destructive, 40),
            ] {
                let typed = InlineDecl::from_typed_color(prop, col, matrix);
                let parsed = InlineDecl::parse_single_property(prop, &col.to_css_value(), matrix);
                assert_eq!(
                    typed.is_ok(),
                    parsed.is_ok(),
                    "ok/err mismatch for color matrix={matrix:?} prop={prop} val={col:?}: typed={typed:?} parsed={parsed:?}"
                );
                if prop != "width" {
                    assert!(
                        typed.is_ok(),
                        "color constructor must succeed on `{prop}` for {col:?} under {matrix:?}: {typed:?}"
                    );
                }
                if let (Ok(t), Ok(p)) = (typed, parsed) {
                    assert_eq!(
                        t, p,
                        "decl mismatch for color matrix={matrix:?} prop={prop} val={col:?}"
                    );
                }
            }
        }

        for prop in [
            "opacity",
            "line-height",
            "animation",
            "animation-iteration-count",
            "z-index",
            "order",
            "width",
            "--custom-op",
        ] {
            for raw_pct in 0u8..=100 {
                let op = Opacity::percent(raw_pct);
                let typed = InlineDecl::from_typed_opacity(prop, op, matrix);
                let parsed = InlineDecl::parse_single_property(prop, &op.to_css_value(), matrix);
                assert_eq!(
                    typed.is_ok(),
                    parsed.is_ok(),
                    "ok/err mismatch for opacity matrix={matrix:?} prop={prop} pct={raw_pct}: typed={typed:?} parsed={parsed:?}"
                );
                if let (Ok(t), Ok(p)) = (typed, parsed) {
                    assert_eq!(
                        t, p,
                        "decl mismatch for opacity matrix={matrix:?} prop={prop} pct={raw_pct}"
                    );
                }
            }
        }
    }

    // 校验非二进小数在计算样式层（line-height / animation-iteration-count / animation）与文本解析 100% 比特等价。
    let cur = CapabilityMatrix::CURRENT;
    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view"));
    let inherited = Inherited::root(&env);
    for pct in [10u8, 20, 33, 50, 67, 99] {
        let op = Opacity::percent(pct);
        for prop in [
            "opacity",
            "line-height",
            "animation-iteration-count",
            "animation",
        ] {
            let typed = InlineDecl::from_typed_opacity(prop, op, cur).expect("typed");
            let parsed =
                InlineDecl::parse_single_property(prop, &op.to_css_value(), cur).expect("parsed");
            assert_eq!(typed, parsed, "decl parity prop={prop} pct={pct}");
            let s_typed = Resolve::resolve_layers(
                &StyleLayers {
                    inline: &typed,
                    ..StyleLayers::default()
                },
                &facts,
                &inherited,
                None,
                &env,
            )
            .expect("resolve typed");
            let s_parsed = Resolve::resolve_layers(
                &StyleLayers {
                    inline: &parsed,
                    ..StyleLayers::default()
                },
                &facts,
                &inherited,
                None,
                &env,
            )
            .expect("resolve parsed");
            assert_eq!(s_typed, s_parsed, "computed parity prop={prop} pct={pct}");
        }
    }

    assert!(InlineDecl::from_typed_length("unknown-prop", Length::px(4.0), cur).is_err());
    assert!(
        InlineDecl::from_typed_color("unknown-prop", Color::Literal([0, 0, 0, 255]), cur).is_err()
    );
    assert!(InlineDecl::from_typed_opacity("unknown-prop", Opacity::percent(50), cur).is_err());
}

#[test]
fn inline_blob_v3_covers_two_keyword_grid_logical_dashed_borders_and_shared_pool_fast_decode() {
    let cur = CapabilityMatrix::CURRENT;

    // 1) 双关键字 `display: block grid` / `grid block` 与 `var(--d, grid)` 均须置位 CSS_GRID。
    for css in [
        "display: block grid",
        "display: grid block",
        "display: var(--d, grid)",
    ] {
        let decls = InlineDecl::parse_css(css, cur).expect(css);
        let blob = encode_inline_decls(&decls);
        let encoded_caps = u32::from_le_bytes(blob[8..12].try_into().expect("header caps"));
        assert_eq!(
            encoded_caps,
            CapabilityFlags::CSS_GRID.bits(),
            "CSS_GRID missing for `{css}`"
        );
        assert_eq!(decode_inline_decls(&blob).expect("round-trip"), decls);
    }

    // 2) 全部 6 个逻辑边框样式属性须置位 DASHED_BORDERS。
    for prop in [
        "border-inline-style",
        "border-block-style",
        "border-inline-start-style",
        "border-inline-end-style",
        "border-block-start-style",
        "border-block-end-style",
    ] {
        let decls = InlineDecl::parse_single_property(prop, "dashed", cur).expect(prop);
        let blob = encode_inline_decls(&decls);
        let encoded_caps = u32::from_le_bytes(blob[8..12].try_into().expect("header caps"));
        assert_eq!(
            encoded_caps,
            CapabilityFlags::DASHED_BORDERS.bits(),
            "DASHED_BORDERS missing for `{prop}`"
        );
        assert_eq!(decode_inline_decls(&blob).expect("round-trip"), decls);
    }

    // 3) 共享大驻留池项被大量声明复用时，Phase-1 required_caps 重算按池项去重保持 O(N + M)。
    let big_val = format!("{}linear-gradient(red, blue)", "none, ".repeat(256));
    let one = InlineDecl::parse_single_property("background-image", &big_val, cur)
        .expect("large background-image");
    let repeated: Vec<InlineDecl> = std::iter::repeat_n(one[0], 4_000).collect();
    let mut blob = encode_inline_decls(&repeated);
    let encoded_caps = u32::from_le_bytes(blob[8..12].try_into().expect("header caps"));
    assert_eq!(encoded_caps, CapabilityFlags::GRADIENTS.bits());
    let decoded = decode_inline_decls(&blob).expect("deduped O(N+M) decode");
    assert_eq!(decoded.len(), 4_000);
    blob[8..12].copy_from_slice(&0u32.to_le_bytes());
    assert!(decode_inline_decls(&blob).is_err());
}

#[cfg(feature = "runtime-css")]
#[test]
fn runtime_css_sheet_caps_and_without_supports_conditions_fail_closed_on_full_cascade() {
    use crate::cascade::{
        CompiledSheet, SheetParseError, decode_compiled_sheet, encode_compiled_sheet,
    };

    // `@property` initial-value 含渐变须纳入 sheet.required_caps() 并通过 ZCS1 往返校验。
    let prop_grad = CompiledSheet::parse_css(
        "@property --g { syntax: \"<image>\"; inherits: false; initial-value: linear-gradient(red, blue); }\n\
         .a { background-image: var(--g); }",
        CapabilityMatrix::CURRENT,
    )
    .expect("CURRENT @property gradient sheet");
    assert_eq!(prop_grad.required_caps(), CapabilityFlags::GRADIENTS);
    let blob = encode_compiled_sheet(&prop_grad);
    let decoded = decode_compiled_sheet(&blob).expect("ZCS1 @property gradient round-trip");
    assert_eq!(decoded.required_caps(), CapabilityFlags::GRADIENTS);

    // `mask-type` 须置位 EFFECTS。
    let mask_type = CompiledSheet::parse_css(
        ".m { mask-type: luminance; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("FULL_CASCADE mask-type");
    assert_eq!(mask_type.required_caps(), CapabilityFlags::EFFECTS);

    // `without_supports_conditions` 拒绝 FULL_CASCADE 表（防止假 `@supports` 或 Tier-C 条件被误激活）。
    for css in [
        "@supports (display: nonexistent-mode) { .a { color: #ff0000; } }",
        "@supports font-tech(color-colrv1) { .a { color: #ff0000; } }",
    ] {
        let fc = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect(css);
        assert!(
            matches!(
                fc.without_supports_conditions(),
                Err(SheetParseError::UnsupportedInput(_))
            ),
            "FULL_CASCADE sheet must fail closed on without_supports_conditions: {css}"
        );
    }

    // CURRENT 表剥离 `@supports` 后保持规则与语义不变，且可正常编码/解码。
    let cur_sup = CompiledSheet::parse_css(
        "@supports (display: flex) { .a { display: block grid; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("CURRENT @supports");
    let stripped = cur_sup
        .without_supports_conditions()
        .expect("CURRENT without_supports_conditions");
    assert_eq!(stripped.required_caps(), CapabilityFlags::CSS_GRID);
    let blob = encode_compiled_sheet(&stripped);
    let decoded = decode_compiled_sheet(&blob).expect("decode stripped CURRENT sheet");
    assert_eq!(decoded.required_caps(), CapabilityFlags::CSS_GRID);
}

#[test]
fn inline_blob_v3_rejects_forged_required_caps_and_unknown_flag_bits() {
    let decls = InlineDecl::parse_css(
        "box-shadow: 0 2px 4px #000000; display: grid",
        CapabilityMatrix::CURRENT,
    )
    .expect("valid CURRENT inline decls");
    let mut blob = encode_inline_decls(&decls);
    let encoded_caps = u32::from_le_bytes(blob[8..12].try_into().expect("header caps bytes"));
    let expected = CapabilityFlags::SHADOWS.union(CapabilityFlags::CSS_GRID);
    assert_eq!(encoded_caps, expected.bits());
    assert_eq!(
        decode_inline_decls(&blob).expect("valid v3 inline blob"),
        decls
    );

    // 伪造 required_caps = 0 必须在 Phase 1 被直接拒绝。
    blob[8..12].copy_from_slice(&0u32.to_le_bytes());
    assert!(
        decode_inline_decls(&blob).is_err(),
        "forged zero required_caps must be rejected"
    );

    // 未知保留位必须在头部解码即刻拒绝。
    blob[8..12].copy_from_slice(&(1u32 << 31).to_le_bytes());
    assert!(
        decode_inline_decls(&blob).is_err(),
        "unknown reserved capability bits must be rejected"
    );
}

#[test]
fn parse_inline_style_text_works_under_current_without_css_parse_crate() {
    let sheet = Parse::run(
        ParseInput::StyleText("padding: 8px; opacity: 0.5"),
        CapabilityMatrix::CURRENT,
    )
    .expect("CURRENT inline style text must construct :scope AST directly");
    assert_eq!(sheet.rule_count(), 1);
    assert_eq!(sheet.required_caps(), CapabilityFlags::NONE);
}

#[cfg(not(feature = "runtime-css"))]
#[test]
fn static_build_enforces_zero_bypass_fail_closed_for_runtime_css_paths() {
    use crate::cascade::blob_codec::{BLOB_ABI_HASH, BlobWriter, MAGIC_INLINE, MAGIC_SHEET};
    use crate::cascade::{Sheet, SheetParseError, decode_compiled_sheet};
    use std::sync::OnceLock;

    assert!(matches!(
        Parse::run(
            ParseInput::ScopeText(".a { color: red; }"),
            CapabilityMatrix::CURRENT
        ),
        Err(SheetParseError::UnsupportedInput(_))
    ));
    assert!(matches!(
        Parse::run(
            ParseInput::StyleText("color: red"),
            CapabilityMatrix::FULL_CASCADE
        ),
        Err(SheetParseError::UnsupportedInput(_))
    ));

    static SLOT: OnceLock<crate::cascade::CompiledSheet> = OnceLock::new();
    let scope = Sheet::scope_css(&["a"], ".a { color: red; }", &SLOT);
    assert!(matches!(
        scope.try_compiled_ref(),
        Err(SheetParseError::UnsupportedInput(_))
    ));

    // checked_current == false 的 ZCS1 载荷在静态构建中必须返回 UnsupportedInput。
    let mut unchecked_sheet = BlobWriter::new();
    unchecked_sheet.write_bytes(&MAGIC_SHEET);
    unchecked_sheet.write_u32(BLOB_ABI_HASH);
    unchecked_sheet.write_u8(0); // checked_current = false
    unchecked_sheet.write_u32(0); // required_caps
    assert!(matches!(
        decode_compiled_sheet(unchecked_sheet.as_slice()),
        Err(SheetParseError::UnsupportedInput(_))
    ));

    // checked_current == false 的 ZCI1 载荷在静态构建中必须返回 UnsupportedInput。
    let mut unchecked_inline = BlobWriter::new();
    unchecked_inline.write_bytes(&MAGIC_INLINE);
    unchecked_inline.write_u32(BLOB_ABI_HASH);
    unchecked_inline.write_u32(0); // required_caps
    unchecked_inline.write_varint(0); // strings
    unchecked_inline.write_varint(0); // custom props
    unchecked_inline.write_varint(0); // pool entries
    unchecked_inline.write_varint(1); // 1 decl
    unchecked_inline.write_bool(false); // checked_current = false
    assert!(matches!(
        decode_inline_decls(unchecked_inline.as_slice()),
        Err(SheetParseError::UnsupportedInput(_))
    ));

    // 含未剥离 `@supports not selector(...)` 的 `checked_current = true` ZCS1 载荷必须返回 UnsupportedInput，
    // 绝不静默返回 Ok(false) 导致取反后放行。
    let mut supports_sheet = BlobWriter::new();
    supports_sheet.write_bytes(&MAGIC_SHEET);
    supports_sheet.write_u32(BLOB_ABI_HASH);
    supports_sheet.write_u8(1); // checked_current = true
    supports_sheet.write_u32(0); // required_caps = 0
    // StringTable: ["view", ".a"]
    supports_sheet.write_varint(2);
    for s in ["view", ".a"] {
        supports_sheet.write_varint(s.len());
        supports_sheet.write_bytes(s.as_bytes());
    }
    supports_sheet.write_varint(0); // custom props
    supports_sheet.write_varint(0); // pool entries
    supports_sheet.write_varint(1); // 1 rule
    // Rule 0: flags=0, layer=None, label=None, SelectorList(1 complex: head Tag("view"), 0 simples, no pseudo, 0 tail)
    supports_sheet.write_u8(0);
    supports_sheet.write_opt_varint(None);
    supports_sheet.write_opt_varint(None);
    supports_sheet.write_varint(1); // 1 selector
    supports_sheet.write_u8(2); // ElementSelector::Tag
    supports_sheet.write_varint(0); // "view"
    supports_sheet.write_varint(0); // 0 simples
    supports_sheet.write_u8(0); // no pseudo_element
    supports_sheet.write_varint(0); // 0 tail
    // Conditions: 1 -> Supports(Not(Selector(".a")))
    supports_sheet.write_varint(1);
    supports_sheet.write_u8(2); // RuleCondition::Supports
    supports_sheet.write_u8(5); // SupportsCondition::Not
    supports_sheet.write_u8(1); // SupportsCondition::Selector
    supports_sheet.write_varint(1); // ".a"
    supports_sheet.write_varint(0); // 0 decls
    // properties, keyframes, layer_order, hooks, theme_defaults = 0
    supports_sheet.write_varint(0);
    supports_sheet.write_varint(0);
    supports_sheet.write_varint(0);
    supports_sheet.write_varint(0);
    supports_sheet.write_varint(0);
    assert!(matches!(
        decode_compiled_sheet(supports_sheet.as_slice()),
        Err(SheetParseError::UnsupportedInput(_))
    ));

    // 静态构建下有效 v3 CURRENT ZCS1 载荷完整端到端水合与求值（无需 zenui-css-parse）。
    let src_sheet = Parse::run(
        ParseInput::StyleText("padding-top: 12px; display: block grid"),
        CapabilityMatrix::CURRENT,
    )
    .expect("inline CURRENT sheet");
    assert_eq!(src_sheet.required_caps(), CapabilityFlags::CSS_GRID);
    let mut zcs_blob = crate::cascade::encode_compiled_sheet(&src_sheet);
    let hydrated = decode_compiled_sheet(&zcs_blob).expect("static ZCS1 v3 decode");
    assert_eq!(hydrated.rule_count(), 1);
    assert_eq!(hydrated.required_caps(), CapabilityFlags::CSS_GRID);

    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view"));
    let inherited = Inherited::root(&env);
    let resolved_src = Resolve::resolve_layers(
        &StyleLayers {
            base: &[&src_sheet],
            ..StyleLayers::default()
        },
        &facts,
        &inherited,
        None,
        &env,
    )
    .expect("resolve src");
    let resolved_hydrated = Resolve::resolve_layers(
        &StyleLayers {
            base: &[&hydrated],
            ..StyleLayers::default()
        },
        &facts,
        &inherited,
        None,
        &env,
    )
    .expect("resolve hydrated");
    assert_eq!(resolved_src, resolved_hydrated);

    // 篡改 ZCS1 头部 required_caps 为 0 在静态构建中亦须在 Phase 1 拒收。
    zcs_blob[9..13].copy_from_slice(&0u32.to_le_bytes());
    assert!(decode_compiled_sheet(&zcs_blob).is_err());
}

#[test]
fn capability_error_display_omits_empty_hint_suffix() {
    use crate::cascade::{CapabilityError, CapabilityStatus};

    let err = CapabilityError::new(
        "demo",
        CapabilityStatus::Unsupported {
            reason: "unsupported in CURRENT",
            suggestion: "",
        },
    );
    let text = err.to_string();
    assert!(
        !text.contains("(hint:"),
        "empty suggestion must not emit empty hint suffix: {text}"
    );
    assert_eq!(err.suggestion(), None);
}
