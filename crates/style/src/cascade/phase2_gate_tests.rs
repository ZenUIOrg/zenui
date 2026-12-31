//! Phase 2 三层 `zenui-css` 拆分、零绕过 `CURRENT` 门禁、`ZCS1`/`ZCI1` v3 `required_caps`
//! 校验与强类型 `InlineDecl::from_typed_*` 等价性回归测试（默认特性与 `--all-features` 双轨运行）。

use crate::cascade::{
    CapabilityFlags, CapabilityMatrix, InlineDecl, Parse, ParseInput, decode_inline_decls,
    encode_inline_decls,
};
use crate::token::ColorToken;
use crate::{Color, Length, Opacity};

#[test]
fn typed_inline_decl_constructors_match_parse_single_property_across_all_types() {
    let cur = CapabilityMatrix::CURRENT;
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
            Length::em(1.5),
            Length::percent(50.0),
            Length::px(-8.0),
        ] {
            let typed = InlineDecl::from_typed_length(prop, len, cur);
            let parsed = InlineDecl::parse_single_property(prop, &len.to_css_value(), cur);
            assert_eq!(
                typed.is_ok(),
                parsed.is_ok(),
                "ok/err mismatch for length prop={prop} val={len:?}: typed={typed:?} parsed={parsed:?}"
            );
            if let (Ok(t), Ok(p)) = (typed, parsed) {
                assert_eq!(t, p, "decl mismatch for length prop={prop} val={len:?}");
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
            let typed = InlineDecl::from_typed_color(prop, col, cur);
            let parsed = InlineDecl::parse_single_property(prop, &col.to_css_value(), cur);
            assert_eq!(
                typed.is_ok(),
                parsed.is_ok(),
                "ok/err mismatch for color prop={prop} val={col:?}: typed={typed:?} parsed={parsed:?}"
            );
            if let (Ok(t), Ok(p)) = (typed, parsed) {
                assert_eq!(t, p, "decl mismatch for color prop={prop} val={col:?}");
            }
        }
    }

    for prop in ["opacity", "z-index", "width", "--custom-op"] {
        for op in [
            Opacity::percent(0),
            Opacity::percent(50),
            Opacity::percent(100),
        ] {
            let typed = InlineDecl::from_typed_opacity(prop, op, cur);
            let parsed = InlineDecl::parse_single_property(prop, &op.to_css_value(), cur);
            assert_eq!(
                typed.is_ok(),
                parsed.is_ok(),
                "ok/err mismatch for opacity prop={prop} val={op:?}: typed={typed:?} parsed={parsed:?}"
            );
            if let (Ok(t), Ok(p)) = (typed, parsed) {
                assert_eq!(t, p, "decl mismatch for opacity prop={prop} val={op:?}");
            }
        }
    }

    assert!(InlineDecl::from_typed_length("unknown-prop", Length::px(4.0), cur).is_err());
    assert!(
        InlineDecl::from_typed_color("unknown-prop", Color::Literal([0, 0, 0, 255]), cur).is_err()
    );
    assert!(InlineDecl::from_typed_opacity("unknown-prop", Opacity::percent(50), cur).is_err());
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
}
