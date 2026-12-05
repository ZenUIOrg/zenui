//! class 字面量解析：坏 token、字符偏移与状态变体规则。
//!
//! 每个输入都在 unwind 边界内解析，因此 panic 会带着 seed 与用例编码失败。
//! 坏 token 的期望偏移由逐 token 解析独立得出，与整段解析的错误列表逐项
//! 比较；这也是"坏 token 全部报告、顺序与源码一致"的差分证明。

use zenui_style::{ClassError, StyleDeclaration, StyleOrigin, parse_class_literal};
use zenui_test_support::fuzz::{Rng, corpus_lines, minimize, text_candidates};

use crate::support::{cases_from_env, caught, check, check_case, fail, seed_from_env};

const SUITE: &str = "class";
const SEED: u64 = 0x0C1A_55F0_0000_0001;
const DEFAULT_CASES: usize = 512;

const VALID: &str = include_str!("corpus/class_valid.txt");
const INVALID: &str = include_str!("corpus/class_invalid.txt");

/// 生成用例使用的已知或接近合法的 token。
const TOKENS: &[&str] = &[
    "w-full",
    "p-4",
    "flex-row",
    "hover:bg-accent",
    "hover:flex-row",
    "text-sm",
    "nope",
    "hover:",
    "border-x-2",
];

/// 生成用例使用的字符；包含多字节字符与 Unicode 空白。
const ALPHABET: &[char] = &[
    'a', 'b', 'c', '-', '0', '4', ':', ' ', '\t', '\n', '\u{3000}', 'é', '中', '🦀', '_', '/', '#',
];

fn parse(text: &str) -> Result<Result<Vec<StyleDeclaration>, Vec<ClassError>>, String> {
    // 模糊用例是运行时生成的字符串，解析器要求 `'static` 字面量；测试在这里
    // 驻留它，用例数有界。
    let text: &'static str = Box::leak(text.to_owned().into_boxed_str());
    caught(|| parse_class_literal(text))
}

/// 按与解析器相同的字符遍历得到 token 与字符偏移。
fn words(text: &str) -> Vec<(usize, &str)> {
    let mut words = Vec::new();
    let mut start: Option<(usize, usize)> = None;
    for (char_offset, (byte, character)) in text.char_indices().enumerate() {
        if character.is_whitespace() {
            if let Some((start_byte, start_char)) = start.take() {
                words.push((start_char, &text[start_byte..byte]));
            }
        } else if start.is_none() {
            start = Some((byte, char_offset));
        }
    }
    if let Some((start_byte, start_char)) = start {
        words.push((start_char, &text[start_byte..]));
    }
    words
}

/// 坏 token 列表必须逐项对应"单独解析会失败"的 token。
fn verify_errors(text: &str, errors: &[ClassError]) -> Result<(), String> {
    let mut expected = Vec::new();
    for (offset, token) in words(text) {
        match parse(token)? {
            Ok(_) => {}
            Err(_) => expected.push((offset, token)),
        }
    }
    if errors.len() != expected.len() {
        return Err(format!(
            "expected {} bad token(s) {expected:?}, got {} error(s) {:?}",
            expected.len(),
            errors.len(),
            errors
                .iter()
                .map(|error| (error.offset(), error.token()))
                .collect::<Vec<_>>()
        ));
    }
    for (error, (offset, token)) in errors.iter().zip(&expected) {
        if error.offset() != *offset {
            return Err(format!(
                "error {:?} reports offset {} but the token starts at {offset}",
                error.token(),
                error.offset()
            ));
        }
        if error.token() != *token {
            return Err(format!(
                "error reports token {:?} but the source token is {token:?}",
                error.token()
            ));
        }
        if error.message().is_empty() {
            return Err(format!("token {token:?} has an empty diagnostic"));
        }
        // 偏移是字符偏移，不是字节偏移；重取切片必须回到同一 token。
        let chars = error.token().chars().count();
        let slice: String = text.chars().skip(error.offset()).take(chars).collect();
        if slice != error.token() {
            return Err(format!(
                "char offset {} does not slice token {:?} (got {slice:?})",
                error.offset(),
                error.token()
            ));
        }
        if error.offset() > 0
            && !text
                .chars()
                .nth(error.offset() - 1)
                .is_some_and(char::is_whitespace)
        {
            return Err(format!(
                "token {:?} at {} is not preceded by whitespace",
                error.token(),
                error.offset()
            ));
        }
        if !text
            .chars()
            .nth(error.offset() + chars)
            .is_none_or(char::is_whitespace)
        {
            return Err(format!(
                "token {:?} at {} is not followed by whitespace",
                error.token(),
                error.offset()
            ));
        }
    }
    Ok(())
}

/// 合法输入：Ok、非空、顺序与逐 token 解析一致、全部声明来自 class。
fn verify_valid(text: &str) -> Result<(), String> {
    let declarations = match parse(text)? {
        Ok(declarations) => declarations,
        Err(errors) => {
            return Err(format!(
                "expected a valid literal, got {:?}",
                errors
                    .iter()
                    .map(|error| (error.token(), error.message()))
                    .collect::<Vec<_>>()
            ));
        }
    };
    if declarations.is_empty() {
        return Err("a non-empty corpus literal parsed to zero declarations".to_owned());
    }
    if declarations
        .iter()
        .any(|declaration| declaration.origin() != StyleOrigin::Class)
    {
        return Err("class parsing produced a non-class declaration".to_owned());
    }
    let mut combined = Vec::new();
    for (_, token) in words(text) {
        let mut parsed = match parse(token)? {
            Ok(parsed) => parsed,
            Err(errors) => {
                return Err(format!(
                    "token {token:?} fails alone but the whole literal parses: {:?}",
                    errors.iter().map(|error| error.token()).collect::<Vec<_>>()
                ));
            }
        };
        combined.append(&mut parsed);
    }
    if combined != declarations {
        return Err("whole-literal declarations differ from per-token concatenation".to_owned());
    }
    Ok(())
}

/// 任意输入：不 panic；错误显式且逐项定位。
fn verify_any(text: &str) -> Result<(), String> {
    match parse(text)? {
        Ok(declarations) => {
            if declarations
                .iter()
                .any(|declaration| declaration.origin() != StyleOrigin::Class)
            {
                return Err("class parsing produced a non-class declaration".to_owned());
            }
            Ok(())
        }
        Err(errors) => {
            if errors.is_empty() {
                return Err("a failed parse returned an empty error list".to_owned());
            }
            verify_errors(text, &errors)
        }
    }
}

fn generated(rng: &mut Rng) -> String {
    let mut text = String::new();
    let pieces = rng.below(5) as usize;
    for index in 0..pieces {
        if index > 0 {
            let whitespace = *rng.pick(&[' ', ' ', '\t', '\n', '\u{3000}']);
            text.push(whitespace);
        }
        if rng.below(3) == 0 {
            text.push_str(rng.pick(TOKENS));
        } else {
            let length = rng.below(12) as usize;
            for _ in 0..length {
                text.push(*rng.pick(ALPHABET));
            }
        }
    }
    text
}

#[test]
fn the_valid_corpus_parses_in_source_order() {
    let seed = seed_from_env(SEED);
    for line in corpus_lines(VALID) {
        let case = format!("line {}: {:?}", line.line(), line.text());
        check(SUITE, seed, &case, verify_valid(line.text()));
    }
}

#[test]
fn the_invalid_corpus_reports_every_bad_token_at_its_offset() {
    let seed = seed_from_env(SEED);
    for line in corpus_lines(INVALID) {
        let case = format!("line {}: {:?}", line.line(), line.text());
        let result = match parse(line.text()) {
            Ok(Ok(declarations)) => Err(format!(
                "expected an error, got {} declaration(s)",
                declarations.len()
            )),
            Ok(Err(errors)) => verify_errors(line.text(), &errors),
            Err(detail) => Err(detail),
        };
        check(SUITE, seed, &case, result);
    }
}

#[test]
fn generated_literals_never_panic_and_locate_every_error() {
    let seed = seed_from_env(SEED);
    let cases = cases_from_env(DEFAULT_CASES);
    let mut rng = Rng::new(seed);
    for index in 0..cases {
        let text = generated(&mut rng);
        let label = format!("case {index}: {text:?}");
        check_case(
            SUITE,
            seed,
            &label,
            text.clone(),
            |text| text.chars().count(),
            |text: &String| text_candidates(text),
            |text| {
                if text.contains(['\n', '\r']) {
                    format!("{text:?}")
                } else {
                    text.clone()
                }
            },
            |text| verify_any(text),
        );
    }
}

#[test]
fn generated_literals_are_reproducible_from_the_seed() {
    let seed = seed_from_env(SEED);
    let cases = cases_from_env(DEFAULT_CASES);
    let mut first = Rng::new(seed);
    let mut second = Rng::new(seed);
    for index in 0..cases {
        let left = generated(&mut first);
        let right = generated(&mut second);
        assert_eq!(left, right, "case {index} diverged for seed {seed:#x}");
    }
}

#[test]
fn utf8_boundaries_keep_character_offsets() {
    let seed = seed_from_env(SEED);
    for text in [
        "\u{3000}w-full\u{3000}nope\u{3000}",
        "中文 w-full",
        "w-full 中文",
        "é nope",
        "🦀🦀 nope",
        "\u{3000}\u{3000}",
        "",
        "   \t\n  ",
    ] {
        let case = format!("literal {text:?}");
        let result = match parse(text) {
            Ok(Ok(declarations)) => {
                if text.trim().is_empty() && !declarations.is_empty() {
                    Err("whitespace-only input produced declarations".to_owned())
                } else {
                    Ok(())
                }
            }
            Ok(Err(errors)) => verify_errors(text, &errors),
            Err(detail) => Err(detail),
        };
        check(SUITE, seed, &case, result);
    }
}

#[test]
fn duplicate_tokens_expand_in_order() {
    let seed = seed_from_env(SEED);
    let declarations = match parse("w-full w-full") {
        Ok(Ok(declarations)) => declarations,
        Ok(Err(errors)) => fail(SUITE, seed, "w-full w-full", format!("{errors:?}")),
        Err(detail) => fail(SUITE, seed, "w-full w-full", detail),
    };
    assert_eq!(declarations.len(), 2);
    assert_eq!(declarations[0], declarations[1]);
    assert_eq!(
        declarations[0].origin(),
        StyleOrigin::Class,
        "duplicates stay class declarations"
    );
}

#[test]
fn oversized_literals_stay_linear_and_correct() {
    let seed = seed_from_env(SEED);
    let valid = "w-full ".repeat(4096);
    match parse(&valid) {
        Ok(Ok(declarations)) => assert_eq!(declarations.len(), 4096),
        Ok(Err(errors)) => fail(
            SUITE,
            seed,
            "4096 x w-full",
            format!("{} error(s)", errors.len()),
        ),
        Err(detail) => fail(SUITE, seed, "4096 x w-full", detail),
    }
    let invalid = "w-full nope ".repeat(1024);
    match parse(&invalid) {
        Ok(Ok(_)) => fail(SUITE, seed, "1024 x (w-full nope)", "expected errors"),
        Ok(Err(errors)) => {
            assert_eq!(errors.len(), 1024);
            check(
                SUITE,
                seed,
                "1024 x (w-full nope)",
                verify_errors(&invalid, &errors),
            );
        }
        Err(detail) => fail(SUITE, seed, "1024 x (w-full nope)", detail),
    }
}

#[test]
fn a_known_bad_literal_is_minimized() {
    let seed = seed_from_env(SEED);
    let initial = String::from("flex-row w-full broken items-center");
    let minimized = minimize(
        initial.clone(),
        |text| text.chars().count(),
        |text: &String| text_candidates(text),
        |text| match parse(text) {
            Ok(Ok(_)) => false,
            Ok(Err(_)) | Err(_) => true,
        },
    );
    assert!(minimized.accepted > 0, "the fixture must shrink");
    assert!(
        minimized.case.chars().count() < initial.chars().count(),
        "minimized case {:?} is not smaller than the fixture",
        minimized.case
    );
    assert_eq!(
        minimized.case.chars().count(),
        1,
        "the shortest unknown token is a single character: {:?}",
        minimized.case
    );
    match parse(&minimized.case) {
        Ok(Err(errors)) => {
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].offset(), 0);
        }
        other => fail(
            SUITE,
            seed,
            &format!("minimized {:?}", minimized.case),
            format!("expected one explicit error, got {other:?}"),
        ),
    }
}
