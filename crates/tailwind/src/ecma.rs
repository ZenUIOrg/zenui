//! ECMAScript 运行时语义原语（供 Tailwind 4.3.5 前端全仓共享）。
//!
//! 严格复刻 ECMA-262 规范：
//! - `StrWhiteSpace`（[`is_ecmascript_whitespace`] / [`trim_js`]），含 NBSP/BOM/Unicode 空白，排除 U+0085；
//! - `ToNumber(String)` / `StringNumericLiteral`（[`js_number`]），含 `0x`/`0b`/`0o`/`±Infinity`/任意长整型上溢；
//! - `Number::toString(10)`（[`js_number_to_string`]），逐字符对齐 V8 最短往返小数与科学计数法阈值；
//! - `parseFloat`（[`js_parse_float`]），供断点数值比较复用。

/// 按 ECMAScript `StrWhiteSpace`（WhiteSpace | LineTerminator）判断字符，明确排除 U+0085 (NEL)。
pub(crate) fn is_ecmascript_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\x0B'
            | '\x0C'
            | ' '
            | '\u{00A0}'
            | '\u{FEFF}'
            | '\n'
            | '\r'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// 按 ECMAScript `String.prototype.trim()` 裁剪首尾 `StrWhiteSpace`。
pub(crate) fn trim_js(s: &str) -> &str {
    s.trim_matches(is_ecmascript_whitespace)
}

/// 按 ECMAScript `String.prototype.trimStart()` 裁剪前导 `StrWhiteSpace`。
pub(crate) fn trim_js_start(s: &str) -> &str {
    s.trim_start_matches(is_ecmascript_whitespace)
}

/// 按 ECMAScript `String.prototype.trimEnd()` 裁剪尾随 `StrWhiteSpace`。
pub(crate) fn trim_js_end(s: &str) -> &str {
    s.trim_end_matches(is_ecmascript_whitespace)
}

/// 精确将任意长度的 2/8/16 进制无符号整数串按 IEEE-754 round-to-nearest-even 转为 `f64`。
fn parse_radix_int_to_f64(digits: &str, radix_bits: u32) -> f64 {
    if digits.is_empty() {
        return f64::NAN;
    }
    let radix = 1u32 << radix_bits;
    let mut parsed_digits = Vec::with_capacity(digits.len());
    for b in digits.bytes() {
        let d = match b {
            b'0'..=b'9' => (b - b'0') as u32,
            b'a'..=b'f' => (b - b'a' + 10) as u32,
            b'A'..=b'F' => (b - b'A' + 10) as u32,
            _ => return f64::NAN,
        };
        if d >= radix {
            return f64::NAN;
        }
        parsed_digits.push(d);
    }
    let first_nz = match parsed_digits.iter().position(|&d| d != 0) {
        Some(idx) => idx,
        None => return 0.0,
    };
    let sig = &parsed_digits[first_nz..];
    let lead_bits = 32 - sig[0].leading_zeros();
    let total_bits = lead_bits as usize + (sig.len() - 1) * radix_bits as usize;
    if total_bits > 1024 {
        return f64::INFINITY;
    }
    if total_bits <= 128 {
        let mut acc = 0u128;
        for &d in sig {
            acc = (acc << radix_bits) | u128::from(d);
        }
        return acc as f64;
    }
    // 超过 128 位：提取最高 55 位（53 位尾数 + guard + round）与其余位的 sticky 标志，
    // 按 IEEE-754 round-to-nearest-even 舍入后乘 2^shift。
    let mut top: u64 = 0;
    let mut top_bits: usize = 0;
    let mut sticky = false;
    for &d in sig {
        for bit_pos in (0..radix_bits).rev() {
            let bit = u64::from((d >> bit_pos) & 1);
            if top_bits == 0 && bit == 0 {
                continue;
            }
            if top_bits < 55 {
                top = (top << 1) | bit;
                top_bits += 1;
            } else if bit != 0 {
                sticky = true;
            }
        }
    }
    let mantissa = top >> 2;
    let guard = (top >> 1) & 1;
    let round_sticky = (top & 1) | u64::from(sticky);
    let rounded = if guard == 1 && (round_sticky != 0 || (mantissa & 1) == 1) {
        mantissa + 1
    } else {
        mantissa
    };
    let exp = (total_bits - 53) as i32;
    (rounded as f64) * 2.0f64.powi(exp)
}

fn is_js_decimal_literal(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let has_int = i > int_start;
    let mut has_frac = false;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        has_frac = i > frac_start;
    }
    if !has_int && !has_frac {
        return false;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len()
}

/// 完整实现 ECMA-262 `ToNumber(String)` / `StringNumericLiteral`。
pub(crate) fn js_number(s: &str) -> f64 {
    let trimmed = trim_js(s);
    if trimmed.is_empty() {
        return 0.0;
    }
    match trimmed {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return parse_radix_int_to_f64(hex, 4);
    }
    if let Some(bin) = trimmed
        .strip_prefix("0b")
        .or_else(|| trimmed.strip_prefix("0B"))
    {
        return parse_radix_int_to_f64(bin, 1);
    }
    if let Some(oct) = trimmed
        .strip_prefix("0o")
        .or_else(|| trimmed.strip_prefix("0O"))
    {
        return parse_radix_int_to_f64(oct, 3);
    }
    if !is_js_decimal_literal(trimmed) {
        return f64::NAN;
    }
    trimmed.parse::<f64>().unwrap_or(f64::NAN)
}

/// 完整实现 ECMA-262 `Number::toString(10)`：复用 Rust stdlib 最短往返十进制算法并按 ECMA-262 阈值排版。
pub(crate) fn js_number_to_string(v: f64) -> String {
    if v.is_nan() {
        return "NaN".to_owned();
    }
    if v == 0.0 {
        return "0".to_owned();
    }
    if v.is_infinite() {
        return if v.is_sign_negative() {
            "-Infinity".to_owned()
        } else {
            "Infinity".to_owned()
        };
    }

    let neg = v.is_sign_negative();
    let sci = format!("{:e}", v.abs());
    let (mantissa, exp_str) = sci.split_once('e').expect("LowerExp always contains `e`");
    let e: i32 = exp_str.parse().expect("valid decimal exponent");
    let digits: String = mantissa
        .bytes()
        .filter(|&b| b != b'.')
        .map(char::from)
        .collect();
    let k = digits.len() as i32;
    let n = e + 1;

    let mut out = String::with_capacity(digits.len() + 12);
    if neg {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        for _ in 0..(n - k) {
            out.push('0');
        }
    } else if 0 < n && n <= 21 {
        let split = n as usize;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        for _ in 0..(-n) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        if e >= 0 {
            out.push('+');
        }
        out.push_str(&e.to_string());
    }
    out
}

/// 模拟 JS `parseFloat`：跳过 ECMAScript `StrWhiteSpace`（不含 U+0085）后解析最长合法浮点前缀，不合法时返回 `NaN`。
pub(crate) fn js_parse_float(s: &str) -> f64 {
    let trimmed = trim_js_start(s);
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let start_digits = i;
    let mut saw_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        saw_digit = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            saw_digit = true;
            i += 1;
        }
    }
    if !saw_digit {
        if trimmed[start_digits..].starts_with("Infinity") {
            return if bytes.first() == Some(&b'-') {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
        }
        return f64::NAN;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let exp_start = i;
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_digits = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_digits {
            i = exp_start;
        }
    }
    trimmed[..i].parse::<f64>().unwrap_or(f64::NAN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_number_and_to_string_match_ecmascript_v8_boundaries() {
        assert_eq!(js_number(""), 0.0);
        assert_eq!(js_number("\u{00A0}0.5\u{FEFF}"), 0.5);
        assert!(js_number("\u{0085}0.5").is_nan());
        assert_eq!(js_number("0x10"), 16.0);
        assert_eq!(js_number("0X64"), 100.0);
        assert_eq!(js_number("0b10"), 2.0);
        assert_eq!(js_number("0o10"), 8.0);
        assert!(js_number("-0x10").is_nan());
        assert!(js_number("+0x10").is_nan());
        assert!(js_number("inf").is_nan());
        assert!(js_number("NaN").is_nan());
        assert_eq!(js_number("Infinity"), f64::INFINITY);
        assert_eq!(js_number("+Infinity"), f64::INFINITY);
        assert_eq!(js_number("-Infinity"), f64::NEG_INFINITY);
        assert_eq!(js_number(&format!("0x{}", "f".repeat(300))), f64::INFINITY);

        assert_eq!(js_number_to_string(-0.0), "0");
        assert_eq!(js_number_to_string(f64::INFINITY), "Infinity");
        assert_eq!(js_number_to_string(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(js_number_to_string(0.29_f64 * 100.0), "28.999999999999996");
        assert_eq!(js_number_to_string(0.07_f64 * 100.0), "7.000000000000001");
        assert_eq!(
            js_number_to_string(0.9999999999_f64 * 100.0),
            "99.99999998999999"
        );
        assert_eq!(
            js_number_to_string(1e-7_f64 * 100.0),
            "0.000009999999999999999"
        );
        assert_eq!(js_number_to_string(1e-8_f64 * 100.0), "0.000001");
        assert_eq!(
            js_number_to_string(1e-9_f64 * 100.0),
            "1.0000000000000001e-7"
        );
        assert_eq!(js_number_to_string(1e19_f64 * 100.0), "1e+21");
        assert_eq!(js_number_to_string(1e21_f64 * 100.0), "1e+23");
        assert_eq!(
            js_number_to_string(1e18_f64 * 100.0),
            "100000000000000000000"
        );
        assert_eq!(js_number_to_string(5e-324_f64 * 100.0), "4.94e-322");
    }
}
