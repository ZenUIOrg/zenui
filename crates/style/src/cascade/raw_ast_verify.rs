//! 静态级联 IR（`ZCT1`）与二进制载荷（`ZCS1`/`ZCI1`）共享的单一真值源原文↔AST 校验与字节预算抽象。
//!
//! 统一复用 `zenui-css-value-parse` 的词法器、`<declaration-value>` 校验器与值解析器，
//! 彻底杜绝静态水合与二进制解码两端的手写扫描分叉、原始字符串/AST 伪造及瞬时峰值 OOM。

use zenui_css_ir::value::{CssValue, ListSeparator};
use zenui_css_value_parse::at_rule::render_tokens_raw;
use zenui_css_value_parse::lexer::{CssToken, SpannedToken, tokenize};
use zenui_css_value_parse::value::{parse_value_tokens, validate_declaration_value_tokens};

use super::sheet::SheetParseError;
use super::value::{
    DeclInternError, MAX_INTERNED_VALUE_BYTES, parse_custom_css_wide_keyword_tokens,
};

/// 估算 CSS 源码串词法化最多产出的记号数量：
/// - 连续 ASCII 空白折叠为 1 个记号；
/// - 连续 ASCII 字母/数字/下划线（`[A-Za-z0-9_]`）在 CSS Syntax Level 3 中绝不拆分为多个记号，折叠为 1 个记号；
/// - 其余字节按最坏 1 字节 1 记号计费，严格满足 `tokenize(s).len() <= max_possible_css_tokens(s)`。
pub(crate) fn max_possible_css_tokens(s: &str) -> usize {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Run {
        Other,
        Ws,
        Word,
    }
    let mut count = 0usize;
    let mut run = Run::Other;
    for &b in s.as_bytes() {
        let next = if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0C) {
            Run::Ws
        } else if b.is_ascii_alphanumeric() || b == b'_' {
            Run::Word
        } else {
            Run::Other
        };
        if next == Run::Other || next != run {
            count += 1;
            run = next;
        }
    }
    count
}

/// 静态 IR 水合器（`HydrateBudget`）与二进制解码器（`BlobReader`）共享的堆字节预算接口。
pub(crate) trait DecodeByteBudget {
    /// 将持久物化的堆字节计入累计预算；超限时返回错误。
    fn charge_bytes(&mut self, bytes: usize) -> Result<(), SheetParseError>;

    /// 校验单次瞬时峰值分配不越过绝对内存上限（不永久累加入已扣预算）。
    fn check_transient_bytes(&self, bytes: usize) -> Result<(), SheetParseError>;

    /// 校验对 CSS 源码串执行词法化/规范重排/语法解析时的瞬时堆峰值不越过绝对预算。
    fn check_css_tokenize_transient(
        &self,
        s: &str,
        parse_ast: bool,
        src_copies: usize,
    ) -> Result<(), SheetParseError> {
        self.check_css_tokenize_transient_with_extra(s, parse_ast, src_copies, 0)
    }

    /// 校验 CSS 词法化/解析瞬时峰值（额外叠加调用方同时存活的临时缓冲字节数）。
    fn check_css_tokenize_transient_with_extra(
        &self,
        s: &str,
        parse_ast: bool,
        src_copies: usize,
        extra_live_bytes: usize,
    ) -> Result<(), SheetParseError> {
        const TOKEN_BYTES: usize = std::mem::size_of::<SpannedToken>();
        const AST_BYTES: usize = std::mem::size_of::<CssValue>();
        let tokens = max_possible_css_tokens(s);
        let per_tok = if parse_ast {
            TOKEN_BYTES
                .saturating_mul(2)
                .saturating_add(AST_BYTES.saturating_mul(2))
        } else {
            TOKEN_BYTES.saturating_mul(2)
        };
        let peak = tokens
            .saturating_mul(per_tok)
            .saturating_add(s.len().saturating_mul(src_copies))
            .saturating_add(extra_live_bytes);
        self.check_transient_bytes(peak)
    }
}

#[inline]
fn bad(msg: &'static str) -> SheetParseError {
    SheetParseError::Parse(msg.to_owned())
}

/// 单次词法化并校验自定义属性原文：
/// 必须至少包含一个非空白记号（允许 `U+00A0` 等非 ASCII 标识符、拒绝 `""`/`"   "`/`"/*c*/"`），
/// 不能为已折叠为内联 `Value::Wide` 的 CSS 全局关键字，且满足 `<declaration-value>` 语法。
pub(crate) fn tokenize_and_validate_custom_raw(
    raw: &str,
) -> Result<Vec<SpannedToken>, SheetParseError> {
    let tokens = tokenize(raw)
        .map_err(|_| bad("invalid custom property raw value syntax in compiled style payload"))?;
    if !tokens
        .iter()
        .any(|tok| !matches!(tok.token, CssToken::Whitespace))
    {
        return Err(bad(
            "empty custom property must use inline Value::Empty in compiled style payload",
        ));
    }
    if parse_custom_css_wide_keyword_tokens(&tokens).is_some() {
        return Err(bad(
            "CSS-wide keyword custom property must use inline Value::Wide in compiled style payload",
        ));
    }
    validate_declaration_value_tokens(&tokens, 0, true)
        .map_err(|_| bad("invalid custom property raw value syntax in compiled style payload"))?;
    Ok(tokens)
}

/// 校验已词法化的规范池原文与线载 `CssValue` AST 语义严格一致，防止伪造载荷令
/// `direct_var`/AST 快路径与原文替换路径出现分叉。
pub(crate) fn check_tokens_match_css_value(
    raw: &str,
    tokens: &[SpannedToken],
    value: &CssValue,
    allow_empty_comma_raw_tokens: bool,
) -> Result<(), SheetParseError> {
    let matches = match parse_value_tokens(tokens) {
        Ok(parsed) => {
            parsed == *value
                || (allow_empty_comma_raw_tokens
                    && matches!(
                        (&parsed, value),
                        (
                            CssValue::List {
                                separator: ListSeparator::Comma,
                                items,
                            },
                            CssValue::RawTokens(raw_s),
                        ) if items.iter().any(|i| matches!(i, CssValue::Empty)) && raw_s == raw
                    ))
        }
        Err(_) => matches!(value, CssValue::RawTokens(raw_s) if raw_s == raw),
    };
    if !matches {
        return Err(bad(
            "pooled raw text disagrees with decoded CssValue AST in compiled style payload",
        ));
    }
    Ok(())
}

/// 单次词法化并校验标准属性池项携带的规范原文 `raw` 与线载 `CssValue` AST 完全一致。
pub(crate) fn validate_canonical_css_raw_matches_value(
    budget: &dyn DecodeByteBudget,
    raw: &str,
    value: &CssValue,
) -> Result<(), SheetParseError> {
    if raw.len() > MAX_INTERNED_VALUE_BYTES {
        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
    }
    budget.check_css_tokenize_transient(raw, true, 3)?;
    let tokens = tokenize(raw)
        .map_err(|_| bad("invalid pooled declaration raw text syntax in compiled style payload"))?;
    validate_declaration_value_tokens(&tokens, 0, true)
        .map_err(|_| bad("invalid pooled declaration raw text syntax in compiled style payload"))?;
    if render_tokens_raw(&tokens) != raw {
        return Err(bad(
            "non-canonical pooled declaration raw text in compiled style payload",
        ));
    }
    check_tokens_match_css_value(raw, &tokens, value, true)
}

/// 校验 `var(--name, <fallback>)` 携带的 `fallback_raw` 与解码/水合后的 `fallback` AST 严格一致。
pub(crate) fn validate_var_fallback_raw(
    budget: &dyn DecodeByteBudget,
    fb_raw: &str,
    fb: &CssValue,
) -> Result<(), SheetParseError> {
    if fb_raw.len() > MAX_INTERNED_VALUE_BYTES {
        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
    }
    budget.check_css_tokenize_transient(fb_raw, true, 3)?;
    let tokens = tokenize(fb_raw)
        .map_err(|_| bad("invalid var() fallback_raw syntax in compiled style payload"))?;
    validate_declaration_value_tokens(&tokens, 0, true)
        .map_err(|_| bad("invalid var() fallback_raw syntax in compiled style payload"))?;
    if render_tokens_raw(&tokens) != fb_raw {
        return Err(bad(
            "non-canonical var() fallback_raw text in compiled style payload",
        ));
    }
    let matches = match parse_value_tokens(&tokens) {
        Ok(parsed) => parsed == *fb,
        Err(_) => matches!(fb, CssValue::RawTokens(raw_s) if raw_s == fb_raw),
    };
    if !matches {
        return Err(bad(
            "var() fallback_raw disagrees with decoded fallback AST in compiled style payload",
        ));
    }
    Ok(())
}

/// 校验 `attr(...)` 参数中允许出现的原始 `RawTokens` 文本为规范 `<declaration-value>`。
pub(crate) fn validate_attr_raw_tokens(
    budget: &dyn DecodeByteBudget,
    raw: &str,
) -> Result<(), SheetParseError> {
    if raw.len() > MAX_INTERNED_VALUE_BYTES {
        return Err(SheetParseError::Intern(DeclInternError::ValueCapacity));
    }
    budget.check_css_tokenize_transient(raw, false, 2)?;
    let tokens = tokenize(raw)
        .map_err(|_| bad("invalid attr() RawTokens syntax in compiled style payload"))?;
    validate_declaration_value_tokens(&tokens, 0, true)
        .map_err(|_| bad("invalid attr() RawTokens syntax in compiled style payload"))?;
    if render_tokens_raw(&tokens) != raw {
        return Err(bad(
            "non-canonical attr() RawTokens text in compiled style payload",
        ));
    }
    Ok(())
}
