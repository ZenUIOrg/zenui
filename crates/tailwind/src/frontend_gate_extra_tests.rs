//! Tailwind 前端能力门禁、任意值解码、阴影与主题回退回归测试（补充集）。

use zenui_style::cascade::{CapabilityMatrix, CapabilityStatus};

use crate::order::AstNode;
use crate::utility::DesignSystem;

#[test]
fn non_ascii_decode_arbitrary_amp_drop_shadow_and_theme_slot_regressions() {
    let mut ds = DesignSystem::new();

    // 非 ASCII 函数名与 Tailwind 4.3.5 `ae()` 数学空白规范化精确对齐：
    // `url`/`var` 按完整函数名匹配保持不跳过，而 `ae()` 仅向前扫描 `[0-9a-z]` 且不跳过引号。
    assert_eq!(
        crate::candidate::decode_arbitrary_value("éurl(a_b.png)"),
        "éurl(a b.png)"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("évar(--my_var)"),
        "évar(--my var)"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("écalc(100%-1rem)"),
        "écalc(100% - 1rem)"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("calc(épi-1px)"),
        "calc(épi - 1px)"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value(r#""calc(1+2)""#),
        r#""calc(1 + 2)""#
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("Xcalc(1+2)"),
        "Xcalc(1 + 2)"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("calc(a+1)"),
        "calc(a + 1)"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("calc(1,)"),
        "calc(1, )"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("calc(10px\u{00A0}+1px)"),
        "calc(10px\u{00A0} + 1px)"
    );
    let cols_zero = ds.compile_candidate("columns-0").unwrap();
    assert!(cols_zero.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration {
            property,
            value: Some(v),
            ..
        } if property == "columns" && v == "0"
    )));
    assert!(matches!(
        ds.compile_checked("flex-[calc(var(--x))_1_1]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S02", .. }
    ));

    // 重复与非前导 `&` 任意变体通过 `CURRENT`，`[::before&]` 被拒；
    // `js_parse_float` 维持 ECMAScript `StrWhiteSpace` 语义（包含 NBSP/BOM，排除 U+0085 NEL）。
    for ok_amp_tw in [
        "[&&]:p-4",
        "[.dark&]:p-4",
        "[[data-open]&]:p-4",
        "[view&]:p-4",
    ] {
        assert!(
            ds.compile_checked(ok_amp_tw, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_amp_tw}` should compile and pass CURRENT"
        );
    }
    assert!(matches!(
        ds.compile_checked("[::before&]:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    let nbsp_bp = ds.get_class_order(&["min-[\u{00A0}1rem]:p-4", "min-[\u{00A0}0.5rem]:p-4"]);
    assert!(nbsp_bp[1].1 < nbsp_bp[0].1);
    assert_eq!(
        crate::order::compare_breakpoints(
            "\u{0085}10rem",
            "\u{0085}2rem",
            crate::order::BreakpointDirection::Asc
        ),
        -1
    );
    let nel_bp = ds.get_class_order(&["min-[\u{0085}2rem]:p-4", "min-[\u{0085}10rem]:p-4"]);
    assert!(
        nel_bp[1].1 < nel_bp[0].1,
        "U+0085 NEL is not ECMAScript StrWhiteSpace; `10rem` must fall back to lexicographic order before `2rem`"
    );

    // 完整 `backdrop-*` 工具族在 `FULL_CASCADE` 正常编译，在 `CURRENT` 诚实返回 `Deferred(S09)` 而非 `Ok(None)`。
    for backdrop_cls in [
        "backdrop-filter",
        "backdrop-filter-none",
        "backdrop-blur",
        "backdrop-blur-none",
        "backdrop-blur-sm",
        "backdrop-blur-[6px]",
        "backdrop-brightness-0",
        "backdrop-brightness-50",
        "backdrop-brightness-[1.75]",
        "backdrop-contrast-50",
        "backdrop-grayscale",
        "backdrop-grayscale-0",
        "backdrop-grayscale-50",
        "backdrop-hue-rotate-90",
        "-backdrop-hue-rotate-90",
        "backdrop-hue-rotate-[180deg]",
        "backdrop-invert",
        "backdrop-invert-0",
        "backdrop-invert-50",
        "backdrop-opacity-50",
        "backdrop-opacity-50.5",
        "backdrop-opacity-[.25]",
        "backdrop-saturate-50",
        "backdrop-sepia",
        "backdrop-sepia-0",
        "backdrop-sepia-50",
        "backdrop-filter-[blur(4px)]",
        "backdrop-filter-(--my-bf)",
    ] {
        assert!(
            ds.compile_checked(backdrop_cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{backdrop_cls}` must compile in FULL_CASCADE"
        );
        assert!(
            matches!(
                ds.compile_checked(backdrop_cls, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Deferred { step: "S09", .. }
            ),
            "`{backdrop_cls}` must defer to S09 in CURRENT"
        );
    }
    for filter_cls in [
        "filter",
        "filter-[blur(4px)]",
        "filter-(--my-filter)",
        "blur",
        "blur-none",
        "grayscale-50",
        "invert-50",
        "sepia-50",
        "drop-shadow",
        "drop-shadow-none",
        "drop-shadow-sm",
        "drop-shadow-[0_4px_8px_#000]",
        "drop-shadow-[shadow:0_4px_8px_#000]",
        "drop-shadow-(--my-shadow)",
        "drop-shadow-red-500",
        "drop-shadow-red-500/50",
        "drop-shadow-inherit",
        "drop-shadow-[color:red]",
    ] {
        assert!(
            ds.compile_checked(filter_cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{filter_cls}` must compile in FULL_CASCADE"
        );
        assert!(
            matches!(
                ds.compile_checked(filter_cls, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Deferred { step: "S05", .. }
            ),
            "`{filter_cls}` must defer to S05 in CURRENT"
        );
    }

    // 核对 `drop-shadow-*` / `filter-*` / `backdrop-*` 与自定义 `--blur` 主题覆盖的精确槽位声明。
    let decl_pairs = |ds: &mut DesignSystem, cls: &str| -> Vec<(String, String)> {
        ds.compile_candidate(cls)
            .unwrap_or_else(|| panic!("`{cls}` should compile"))
            .all_nodes()
            .filter_map(|n| match n {
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } => Some((property.clone(), v.clone())),
                _ => None,
            })
            .collect()
    };
    let ds_none = decl_pairs(&mut ds, "drop-shadow-none");
    assert_eq!(ds_none[0], ("--tw-drop-shadow".to_owned(), " ".to_owned()));
    assert!(ds_none[1].0 == "filter" && ds_none[1].1.contains("var(--tw-drop-shadow, )"));
    let ds_arb = decl_pairs(&mut ds, "drop-shadow-[0_4px_8px_#000]");
    assert_eq!(
        ds_arb[0],
        (
            "--tw-drop-shadow-size".to_owned(),
            "drop-shadow(0 4px 8px var(--tw-drop-shadow-color, #000))".to_owned()
        )
    );
    assert_eq!(
        ds_arb[1],
        (
            "--tw-drop-shadow".to_owned(),
            "var(--tw-drop-shadow-size)".to_owned()
        )
    );
    let ds_var = decl_pairs(&mut ds, "drop-shadow-(--my-shadow)");
    assert_eq!(
        ds_var[0],
        (
            "--tw-drop-shadow-size".to_owned(),
            "drop-shadow(var(--my-shadow))".to_owned()
        )
    );
    assert_eq!(
        decl_pairs(&mut ds, "filter-[blur(4px)]"),
        vec![("filter".to_owned(), "blur(4px)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ds, "backdrop-filter-[blur(4px)]"),
        vec![
            ("-webkit-backdrop-filter".to_owned(), "blur(4px)".to_owned()),
            ("backdrop-filter".to_owned(), "blur(4px)".to_owned()),
        ]
    );
    let bd_bright = decl_pairs(&mut ds, "backdrop-brightness-50");
    assert_eq!(
        bd_bright[0],
        (
            "--tw-backdrop-brightness".to_owned(),
            "brightness(50%)".to_owned()
        )
    );
    assert!(
        bd_bright[1].0 == "-webkit-backdrop-filter"
            && bd_bright[1].1.contains("var(--tw-backdrop-brightness, )")
    );
    assert!(
        bd_bright[2].0 == "backdrop-filter"
            && bd_bright[2].1.contains("var(--tw-backdrop-brightness, )")
    );
    // 默认主题下 `@theme default inline reference` 变量（`--blur`、`--radius`、`--max-width-prose`、`--drop-shadow`、`--shadow`）
    // 必须内联字面值而非引用未发出的 `var(...)`；显式覆写后才转为 `var(...)`；缺失的自定义主题返回 `None`。
    assert_eq!(
        decl_pairs(&mut ds, "blur")[0],
        ("--tw-blur".to_owned(), "blur(8px)".to_owned())
    );
    assert_eq!(
        decl_pairs(&mut ds, "backdrop-blur")[0],
        ("--tw-backdrop-blur".to_owned(), "blur(8px)".to_owned())
    );
    assert_eq!(
        decl_pairs(&mut ds, "rounded"),
        vec![("border-radius".to_owned(), "0.25rem".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ds, "max-w-prose"),
        vec![("max-width".to_owned(), "65ch".to_owned())]
    );
    assert!(ds.compile_candidate("shadow").is_some());
    assert!(ds.compile_candidate("inset-shadow").is_none());

    let mut custom_blur_ds = DesignSystem::with_theme_overrides(&[
        ("--blur", "12px"),
        ("--radius", "8px"),
        ("--max-width-prose", "70ch"),
        ("--drop-shadow", "0 2px 4px #111"),
        ("--drop-shadow-multi", "0 1px 2px #000, 0 2px 4px #111"),
        ("--inset-shadow", "inset 0 1px 2px #000"),
    ]);
    assert_eq!(
        decl_pairs(&mut custom_blur_ds, "blur")[0],
        ("--tw-blur".to_owned(), "blur(var(--blur))".to_owned())
    );
    assert_eq!(
        decl_pairs(&mut custom_blur_ds, "backdrop-blur")[0],
        (
            "--tw-backdrop-blur".to_owned(),
            "blur(var(--blur))".to_owned()
        )
    );
    assert_eq!(
        decl_pairs(&mut custom_blur_ds, "rounded"),
        vec![("border-radius".to_owned(), "var(--radius)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut custom_blur_ds, "max-w-prose"),
        vec![("max-width".to_owned(), "var(--max-width-prose)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut custom_blur_ds, "drop-shadow")[1],
        (
            "--tw-drop-shadow".to_owned(),
            "drop-shadow(var(--drop-shadow))".to_owned()
        )
    );
    let ds_multi_named = decl_pairs(&mut custom_blur_ds, "drop-shadow-multi");
    assert_eq!(
        ds_multi_named[0],
        (
            "--tw-drop-shadow-size".to_owned(),
            "drop-shadow(0 1px 2px var(--tw-drop-shadow-color, #000)) drop-shadow(0 2px 4px var(--tw-drop-shadow-color, #111))".to_owned()
        )
    );
    assert_eq!(
        ds_multi_named[1],
        (
            "--tw-drop-shadow".to_owned(),
            "drop-shadow(var(--drop-shadow-multi))".to_owned()
        )
    );
    let ds_multi_named_50 = decl_pairs(&mut custom_blur_ds, "drop-shadow-multi/50");
    assert_eq!(
        ds_multi_named_50[2],
        (
            "--tw-drop-shadow".to_owned(),
            "var(--tw-drop-shadow-size)".to_owned()
        )
    );
    assert!(custom_blur_ds.compile_candidate("inset-shadow").is_some());

    let mut minimal_theme_ds = DesignSystem::with_theme(&[("--spacing", "0.25rem")]);
    for absent_bare in ["blur", "backdrop-blur", "rounded", "drop-shadow", "shadow"] {
        assert!(
            minimal_theme_ds.compile_candidate(absent_bare).is_none(),
            "`{absent_bare}` must return None when its theme variable is absent"
        );
    }

    // `drop-shadow-*` 透明度修饰符、多层阴影拆分与 `(shadow:--var)` / `[shadow:var(...)]` 回归。
    let ds_md_50 = decl_pairs(&mut ds, "drop-shadow-md/50");
    assert_eq!(
        ds_md_50[0],
        ("--tw-drop-shadow-alpha".to_owned(), "50%".to_owned())
    );
    assert_eq!(
        ds_md_50[2],
        (
            "--tw-drop-shadow".to_owned(),
            "var(--tw-drop-shadow-size)".to_owned()
        )
    );
    let ds_bare_50 = decl_pairs(&mut ds, "drop-shadow/50");
    assert_eq!(
        ds_bare_50[0],
        ("--tw-drop-shadow-alpha".to_owned(), "50%".to_owned())
    );
    assert_eq!(
        ds_bare_50[2],
        (
            "--tw-drop-shadow".to_owned(),
            // Tailwind 4.3.5 按 `,` 拆分默认多层阴影时保留逗号后的前导空格。
            "drop-shadow(0 1px 2px rgb(0 0 0 / 0.1)) drop-shadow( 0 1px 1px rgb(0 0 0 / 0.06))"
                .to_owned()
        )
    );
    let ds_multi_arb = decl_pairs(&mut ds, "drop-shadow-[0_1px_2px_#000,0_2px_4px_#111]");
    assert_eq!(
        ds_multi_arb[0],
        (
            "--tw-drop-shadow-size".to_owned(),
            "drop-shadow(0 1px 2px var(--tw-drop-shadow-color, #000)) drop-shadow(0 2px 4px var(--tw-drop-shadow-color, #111))".to_owned()
        )
    );
    for typed_var_ds in [
        "drop-shadow-(shadow:--my-shadow)",
        "drop-shadow-[shadow:var(--my-shadow)]",
    ] {
        let pairs = decl_pairs(&mut ds, typed_var_ds);
        assert_eq!(
            pairs[0],
            (
                "--tw-drop-shadow-size".to_owned(),
                "drop-shadow(var(--my-shadow))".to_owned()
            ),
            "`{typed_var_ds}` must not append a duplicate fallback color"
        );
    }

    // `bg-[hsl(var(--primary))]/50` 生成的 `color-mix()` 在 `CURRENT` 下可完整通过。
    assert!(
        ds.compile_checked("bg-[hsl(var(--primary))]/50", CapabilityMatrix::CURRENT)
            .expect("bg-[hsl(var(--primary))]/50 must pass CURRENT")
            .is_some()
    );

    // 转义或注释拼写不能绕过 `--tw-*` 内部槽位门禁与条件 `container-type` 禁止，同时合法转义标准属性放行。
    for escaped_deferred in [
        r"[--tw-border-\73tyle:dashed]",
        r"[--tw-border-\000073tyle:dashed]",
        r"[--tw-border-\style:dashed]",
        "[--tw-border-style/**/:dashed]",
        "[--tw-shadow/**/:0_0_#000]",
    ] {
        let err = ds
            .compile_checked(escaped_deferred, CapabilityMatrix::CURRENT)
            .expect_err(&format!(
                "escaped/commented `{escaped_deferred}` must not bypass --tw-* gate"
            ));
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step: "S03", .. }),
            "`{escaped_deferred}` expected Deferred(S03), got {err:?}"
        );
    }
    assert!(
        ds.compile_checked(r"[--tw-border-\73tyle:solid]", CapabilityMatrix::CURRENT)
            .expect("valid S01 value on escaped --tw-border-style must pass")
            .is_some()
    );
    assert!(
        ds.compile_checked(
            r"hover:[c\6fntainer-type:inline-size]",
            CapabilityMatrix::CURRENT
        )
        .is_err(),
        "escaped conditional container-type must remain forbidden"
    );
    assert!(
        ds.compile_checked(r"[c\6flor:red]", CapabilityMatrix::CURRENT)
            .expect("valid escaped standard property must pass CURRENT")
            .is_some()
    );
    // 首字符非 `-` 或小写 `a..=z` 的任意属性（如 `[\63olor:red]`、`[Color:red]`）在候选解析阶段与 Tailwind 4.3.5 一致返回 None。
    for non_tw_prop in [r"[\63olor:red]", r"hover:[\63ontainer-type:inline-size]"] {
        assert!(
            ds.compile_checked(non_tw_prop, CapabilityMatrix::CURRENT)
                .expect("non-Tailwind arbitrary property should return Ok(None)")
                .is_none(),
            "leading-escaped property must be ignored like Tailwind 4.3.5: `{non_tw_prop}`"
        );
    }
    // 已转义含字面 `/*` 或 `\` 的自定义属性名不得被二次解码误拒。
    for escaped_custom_ok in [
        r"[--a\/\*b\*\/c:1]",
        r"[--foo\/\*bar:1]",
        r"[--\2f\2a\2a\2f:1]",
        r"[--a\5c\0a:1]",
    ] {
        assert!(
            ds.compile_checked(escaped_custom_ok, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{escaped_custom_ok}` must not double-decode: {e}"))
                .is_some(),
            "`{escaped_custom_ok}` must compile and pass CURRENT"
        );
    }

    // 引号内与 `url(...)` 内的 `;` 不是顶层分号，必须保留放行。
    assert!(ds.compile_candidate("content-['a;b']").is_some());
    assert!(
        ds.compile_candidate("bg-[url(data:image/svg+xml;utf8,<svg></svg>)]")
            .is_some()
    );

    // `shadow-*` / `inset-shadow-*` / `text-shadow-*` 裸 `var(...)` 不追加重复回退颜色。
    for (cls, expected_prop, expected_val) in [
        (
            "shadow-(shadow:--my-shadow)",
            "--tw-shadow",
            "var(--my-shadow)",
        ),
        (
            "shadow-[shadow:var(--my-shadow)]",
            "--tw-shadow",
            "var(--my-shadow)",
        ),
        (
            "inset-shadow-(shadow:--my-shadow)",
            "--tw-inset-shadow",
            "inset var(--my-shadow)",
        ),
        (
            "inset-shadow-[shadow:var(--my-shadow)]",
            "--tw-inset-shadow",
            "inset var(--my-shadow)",
        ),
        (
            "text-shadow-(shadow:--my-shadow)",
            "text-shadow",
            "var(--my-shadow)",
        ),
        (
            "text-shadow-[shadow:var(--my-shadow)]",
            "text-shadow",
            "var(--my-shadow)",
        ),
    ] {
        let pairs = decl_pairs(&mut ds, cls);
        assert!(
            pairs
                .iter()
                .any(|(p, v)| p == expected_prop && v == expected_val),
            "`{cls}` expected `{expected_prop}: {expected_val}`, got {pairs:?}"
        );
    }

    // 工具专用颜色主题命名空间、默认线宽与方向性裸 `rounded-*` 回归。
    let mut ns_ds = DesignSystem::with_theme_overrides(&[
        ("--outline-color-brand", "red"),
        ("--background-color-brand", "blue"),
        ("--text-color-brand", "green"),
        ("--border-color-brand", "purple"),
        ("--ring-color-brand", "orange"),
        ("--box-shadow-color-brand", "pink"),
        ("--drop-shadow-color-brand", "teal"),
        ("--fill-brand", "cyan"),
        ("--stroke-brand", "lime"),
        ("--default-border-width", "2px"),
        ("--default-outline-width", "3px"),
        ("--default-ring-width", "4px"),
        ("--radius", "8px"),
    ]);
    assert_eq!(
        decl_pairs(&mut ns_ds, "outline-brand"),
        vec![(
            "outline-color".to_owned(),
            "var(--outline-color-brand)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ns_ds, "bg-brand"),
        vec![(
            "background-color".to_owned(),
            "var(--background-color-brand)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ns_ds, "text-brand"),
        vec![("color".to_owned(), "var(--text-color-brand)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ns_ds, "border-brand"),
        vec![(
            "border-color".to_owned(),
            "var(--border-color-brand)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ns_ds, "ring-brand"),
        vec![(
            "--tw-ring-color".to_owned(),
            "var(--ring-color-brand)".to_owned()
        )]
    );
    assert!(
        decl_pairs(&mut ns_ds, "shadow-brand")[0]
            .1
            .contains("var(--box-shadow-color-brand)")
    );
    assert!(
        decl_pairs(&mut ns_ds, "drop-shadow-brand")[0]
            .1
            .contains("var(--drop-shadow-color-brand)")
    );
    assert_eq!(
        decl_pairs(&mut ns_ds, "fill-brand"),
        vec![("fill".to_owned(), "var(--fill-brand)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ns_ds, "stroke-brand"),
        vec![("stroke".to_owned(), "var(--stroke-brand)".to_owned())]
    );
    assert!(
        decl_pairs(&mut ns_ds, "border")
            .iter()
            .any(|(p, v)| p == "border-width" && v == "2px")
    );
    assert!(
        decl_pairs(&mut ns_ds, "outline")
            .iter()
            .any(|(p, v)| p == "outline-width" && v == "3px")
    );
    assert!(
        decl_pairs(&mut ns_ds, "ring")[0]
            .1
            .contains("calc(4px + var(--tw-ring-offset-width))")
    );
    assert_eq!(
        decl_pairs(&mut ds, "rounded-t"),
        vec![
            ("border-top-left-radius".to_owned(), "0.25rem".to_owned()),
            ("border-top-right-radius".to_owned(), "0.25rem".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ns_ds, "rounded-tl"),
        vec![(
            "border-top-left-radius".to_owned(),
            "var(--radius)".to_owned()
        )]
    );

    // `line-clamp-none` / `line-clamp-[123]` 与 `underline-offset-*` 完整变体编译回归。
    assert!(
        decl_pairs(&mut ds, "line-clamp-[123]")
            .iter()
            .any(|(p, v)| p == "-webkit-line-clamp" && v == "123")
    );
    assert!(
        decl_pairs(&mut ds, "line-clamp-none")
            .iter()
            .any(|(p, v)| p == "-webkit-line-clamp" && v == "unset")
    );
    assert_eq!(
        decl_pairs(&mut ds, "underline-offset-auto"),
        vec![("text-underline-offset".to_owned(), "auto".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ds, "-underline-offset-4"),
        vec![(
            "text-underline-offset".to_owned(),
            "calc(4px * -1)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ds, "underline-offset-[var(--x)]"),
        vec![("text-underline-offset".to_owned(), "var(--x)".to_owned())]
    );

    // 直接 `AstNode::AtRule { name: "@property", .. }` 按 `@property` 描述符规则校验，而非当作样式声明。
    let mut prop_ds = DesignSystem::new();
    prop_ds.register_static_utility(
        "custom-prop-ok",
        vec![AstNode::at_rule(
            "@property",
            "--custom-len",
            vec![
                AstNode::decl("syntax", "\"<length>\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "0px"),
            ],
        )],
    );
    prop_ds.register_static_utility(
        "custom-prop-bad",
        vec![AstNode::at_rule(
            "@property",
            "--custom-bad",
            vec![
                AstNode::decl("syntax", "\"<length>\""),
                AstNode::decl("inherits", "false"),
                AstNode::decl("initial-value", "red"),
            ],
        )],
    );
    assert!(
        prop_ds
            .compile_checked("custom-prop-ok", CapabilityMatrix::CURRENT)
            .expect("valid @property AtRule must pass CURRENT")
            .is_some()
    );
    assert!(
        prop_ds
            .compile_checked("custom-prop-bad", CapabilityMatrix::CURRENT)
            .is_err(),
        "invalid @property AtRule must fail CURRENT"
    );

    // 全部 127 项内置 Tailwind `--tw-*` `@property` 定义均通过 `CURRENT` 样式表注册校验。
    assert_eq!(crate::properties::TW_PROPERTIES.len(), 127);
    for def in crate::properties::TW_PROPERTIES {
        let mut rule_css = format!(
            "@property {} {{ syntax: {:?}; inherits: {}; ",
            def.name, def.syntax, def.inherits
        );
        if let Some(init) = def.initial_value {
            rule_css.push_str(&format!("initial-value: {init}; "));
        }
        rule_css.push('}');
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(&rule_css)
                .is_ok(),
            "built-in TW_PROPERTIES entry `{}` failed CURRENT @property check: {rule_css}",
            def.name
        );
    }

    // 多余闭括号、未闭合分隔符、悬空转义符、变量简写内 `;` 以及含分隔符字符的命名变体值/修饰符在候选解析阶段即被拒绝。
    for bad_delim in [
        "data-open]]:p-4",
        "p-4]",
        "hover):p-4",
        "p-[10px]]",
        "p-[10px",
        "p-4}",
        "p-4{",
        "p-4\\",
        "p-(--my-pad))",
        "p-(--x;background:red)",
        "data-foo[bar]:p-4",
        "data-foo(bar):p-4",
        "group-hover/foo]:p-4",
        "group-hover/foo[bar]:p-4",
    ] {
        assert!(
            ds.compile_candidate(bad_delim).is_none(),
            "`{bad_delim}` must be rejected at candidate parse time"
        );
        assert!(
            ds.compile_checked(bad_delim, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_none(),
            "`{bad_delim}` must return Ok(None) in FULL_CASCADE"
        );
    }
    for ok_quoted_or_escaped in [
        "content-[']']",
        "content-['a)b']",
        r"data-[a\]b]:p-4",
        "p-[calc(100%-1rem)]",
    ] {
        assert!(
            ds.compile_candidate(ok_quoted_or_escaped).is_some(),
            "valid quoted/escaped delimiter candidate `{ok_quoted_or_escaped}` must still compile"
        );
    }

    // 7. 自定义 `--breakpoint-before`/`--breakpoint-after` 覆写同名伪元素变体时按 `@media` 断点编译，
    //    不注入 `--tw-content`/`content: var(--tw-content)`，且允许 `not-before:` 而拒绝 `group-before:`。
    let mut bp_override_ds = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-before", "40rem"),
        ("--breakpoint-after", "48rem"),
    ]);
    for ok_bp in ["before:p-4", "after:p-4", "not-before:p-4", "not-after:p-4"] {
        let compiled = bp_override_ds
            .compile_checked(ok_bp, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{ok_bp}` with breakpoint override failed CURRENT: {e}"))
            .unwrap_or_else(|| panic!("`{ok_bp}` should compile"));
        assert!(
            !compiled.all_nodes().any(|n| matches!(
                n,
                AstNode::Declaration { property, .. } if property == "content"
            )),
            "`{ok_bp}` overridden as breakpoint must not inject `content: var(--tw-content)`"
        );
    }
    assert!(
        bp_override_ds
            .compile_candidate("group-before:p-4")
            .is_none()
    );
    assert!(matches!(
        ds.compile_checked("before:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));

    // 8. `ResolvedVariantThresholds::collect_from` 长度失配时闭默认返回空快照（不依赖 debug_assert）。
    let md_var = crate::order::Variant::Static { root: "md".into() };
    let mismatched = crate::utility_capability::ResolvedVariantThresholds::collect_from(
        std::slice::from_ref(&md_var),
        ds.variants(),
        Vec::new(),
    );
    assert!(mismatched.lowered_at_rule(&md_var).is_none());
    assert!(mismatched.breakpoint_value("md").is_none());
}
