//! CSS 词法器、记号边界裁剪与 `\<newline>` 转义边界单元测试。

use crate::lexer::{
    CssToken, Span, normalize_token_slice, slice_trimmed_tokens, tokenize, tokenize_tolerant,
    trim_css_ascii_ws, trim_end_css_ascii_ws, trim_ws_tokens,
};

#[test]
fn decodes_tailwind_escaped_class_and_dimensions() {
    let tokens = tokenize(".hover\\:p-4:hover { padding: calc(var(--spacing) * 4); }").unwrap();
    assert!(matches!(&tokens[0].token, CssToken::Delim('.')));
    assert!(matches!(&tokens[1].token, CssToken::Ident(s) if s == "hover:p-4"));
    assert!(matches!(&tokens[2].token, CssToken::Colon));
    assert!(matches!(&tokens[3].token, CssToken::Ident(s) if s == "hover"));
}

#[test]
fn decodes_hex_escape_and_consumes_trailing_space() {
    let tokens = tokenize(".\\32 xl\\:p-4").unwrap();
    assert!(matches!(&tokens[1].token, CssToken::Ident(s) if s == "2xl:p-4"));
}

#[test]
fn rejects_unterminated_string_and_comment() {
    assert!(tokenize("\"unterminated").is_err());
    assert!(tokenize("/* unterminated").is_err());
}

#[test]
fn tokenizes_non_ascii_identifiers_and_rejects_form_feed_escape() {
    let dash = tokenize(".-é").unwrap();
    assert!(matches!(&dash[0].token, CssToken::Delim('.')));
    assert!(matches!(&dash[1].token, CssToken::Ident(s) if s == "-é"));

    let escaped = tokenize(r"\é").unwrap();
    assert!(matches!(&escaped[0].token, CssToken::Ident(s) if s == "é"));

    let dash_escaped = tokenize(r"-\é").unwrap();
    assert!(matches!(&dash_escaped[0].token, CssToken::Ident(s) if s == "-é"));

    let ff = tokenize("\\\x0Ca").unwrap();
    assert!(matches!(&ff[0].token, CssToken::Delim('\\')));

    // CSS Syntax 3 强制将输入中的 NUL（`\0`）预处理为 U+FFFD，并保持精确原始字节 Span。
    let nul_ident = tokenize("\0").unwrap();
    assert_eq!(nul_ident.len(), 1);
    assert_eq!(nul_ident[0].token, CssToken::Ident("\u{FFFD}".to_owned()));
    assert_eq!(nul_ident[0].span, Span::new(0, 1));

    let nul_str = tokenize("\"a\0b\"").unwrap();
    assert_eq!(nul_str[0].token, CssToken::String("a\u{FFFD}b".to_owned()));
    assert_eq!(nul_str[0].span, Span::new(0, 5));

    let nul_url = tokenize("url(a\0b)").unwrap();
    assert_eq!(nul_url[0].token, CssToken::Url("a\u{FFFD}b".to_owned()));
    assert_eq!(nul_url[0].span, Span::new(0, 8));

    let nul_esc = tokenize("\\\0").unwrap();
    assert_eq!(nul_esc[0].token, CssToken::Ident("\u{FFFD}".to_owned()));
    assert_eq!(nul_esc[0].span, Span::new(0, 2));
}

#[test]
fn unquoted_url_escapes_and_hex_newline_boundaries_match_css_syntax_3() {
    for (input, expected) in [
        (r"url(foo\ bar)", "foo bar"),
        ("url(foo\\\tbar)", "foo\tbar"),
        (r"url(foo\ )", "foo "),
        ("url(foo )", "foo"),
        (r"url(foo\  )", "foo "),
        (r"url(\ foo)", " foo"),
        (r"url(foo\20 bar)", "foo bar"),
        ("url(foo\\20\r\nbar)", "foo bar"),
        ("url(foo\\20\x0cbar)", "foo bar"),
        (r"url(foo\)bar)", "foo)bar"),
        (r#"url(foo\"bar)"#, "foo\"bar"),
        (r#"url(\"foo\")"#, "\"foo\""),
        (r"u\72 l(foo\ bar)", "foo bar"),
        (r"u\72 l(a/*c*/b.png)", "a/*c*/b.png"),
        ("url(foo\\\x0bbar)", "foo\x0bbar"),
    ] {
        let tokens = tokenize(input).unwrap_or_else(|e| panic!("`{input:?}` failed: {e}"));
        assert_eq!(tokens.len(), 1, "`{input:?}`");
        assert_eq!(
            tokens[0].token,
            CssToken::Url(expected.to_owned()),
            "`{input:?}`"
        );
    }
    for invalid in [
        "url(foo\\20  bar)",
        "url(foo\\\nbar)",
        "url(foo\\\rbar)",
        "url(foo\\\r\nbar)",
        "url(foo\\\x0cbar)",
        "url(foo\x01bar)",
        "url(foo\x0bbar)",
        "url(foo\x7fbar)",
    ] {
        assert!(tokenize(invalid).is_err(), "`{invalid:?}` must fail");
    }
    // 十六进制转义后的 `\r\n` 按单个空白吞并，而 `\r\x0c` 仅吞并 `\r` 并保留 `\x0c` 空白 token。
    let crlf = tokenize(".\\61\r\nb").unwrap();
    assert_eq!(crlf.len(), 2);
    assert_eq!(crlf[1].token, CssToken::Ident("ab".to_owned()));
    let crff = tokenize(".\\61\r\x0cb").unwrap();
    assert_eq!(crff.len(), 4);
    assert_eq!(crff[1].token, CssToken::Ident("a".to_owned()));
    assert_eq!(crff[2].token, CssToken::Whitespace);
    assert_eq!(crff[3].token, CssToken::Ident("b".to_owned()));
}

#[test]
fn token_trimming_preserves_backslash_newline_boundary_and_strips_extra_spaces() {
    for (input, want_slice, want_norm, want_trim_end) in [
        ("foo\\\n", "foo\\\n", "foo\\\n", "foo\\\n"),
        ("foo\\\r", "foo\\\r", "foo\\\r", "foo\\\r"),
        ("foo\\\x0C", "foo\\\x0C", "foo\\\x0C", "foo\\\x0C"),
        ("foo\\\r\n", "foo\\\r\n", "foo\\\r\n", "foo\\\r\n"),
        ("  foo\\\n   ", "foo\\\n", "foo\\\n", "  foo\\\n"),
        ("  foo\\\r\n  ", "foo\\\r\n", "foo\\\r\n", "  foo\\\r\n"),
        ("foo\\\n/*c*/ ", "foo\\\n", "foo\\\n", "foo\\\n/*c*/"),
        ("foo\\\\\n", r"foo\\", r"foo\\", r"foo\\"),
        ("foo\\\\\\\n  ", "foo\\\\\\\n", "foo\\\\\\\n", "foo\\\\\\\n"),
        (r"  foo\   ", r"foo\ ", r"foo\ ", r"  foo\ "),
        ("   \\\n  ", "\\\n", "\\\n", "   \\\n"),
        ("\"bad\n", "\"bad\n", "\"bad\n", "\"bad\n"),
        ("\"bad\r\n   ", "\"bad\r\n", "\"bad\r\n", "\"bad\r\n"),
        ("'bad\r  ", "'bad\r", "'bad\r", "'bad\r"),
        ("\"bad\x0C  ", "\"bad\x0C", "\"bad\x0C", "\"bad\x0C"),
    ] {
        let tokens = tokenize_tolerant(input);
        let trimmed = trim_ws_tokens(&tokens);
        assert_eq!(
            slice_trimmed_tokens(input, &tokens),
            want_slice,
            "slice_trimmed_tokens `{input:?}`"
        );
        assert_eq!(
            normalize_token_slice(input, trimmed),
            want_norm,
            "normalize_token_slice `{input:?}`"
        );
        assert_eq!(
            trim_end_css_ascii_ws(input),
            want_trim_end,
            "trim_end_css_ascii_ws `{input:?}`"
        );
        assert_eq!(
            trim_css_ascii_ws(input),
            want_trim_end.trim_ascii_start(),
            "trim_css_ascii_ws `{input:?}`"
        );
    }
}
