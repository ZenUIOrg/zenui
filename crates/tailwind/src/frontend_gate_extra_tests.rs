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
    assert!(
        ds.compile_checked("flex-[calc(var(--x))_1_1]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );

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

    // 完整 `backdrop-*` 与 `mask-*` 工具族在 `FULL_CASCADE` 和 `CURRENT` 均正常编译（成对 `-webkit-backdrop-filter` 由 `CURRENT` 自动裁剪）。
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
        "mask-none",
        "mask-alpha",
        "mask-luminance",
        "mask-match",
        "mask-add",
        "mask-subtract",
        "mask-intersect",
        "mask-exclude",
        "mask-clip-border",
        "mask-clip-padding",
        "mask-clip-content",
        "mask-no-clip",
        "mask-origin-border",
        "mask-origin-padding",
        "mask-origin-content",
        "mask-cover",
        "mask-contain",
        "mask-auto",
        "mask-center",
        "mask-top-left",
        "mask-repeat",
        "mask-no-repeat",
        "mask-t-from-50%",
        "mask-b-from-20%",
        "mask-b-to-80%",
        "mask-radial-from-50%",
        "mask-conic-from-50%",
    ] {
        assert!(
            ds.compile_checked(backdrop_cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{backdrop_cls}` must compile in FULL_CASCADE"
        );
        assert!(
            ds.compile_checked(backdrop_cls, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{backdrop_cls}` must compile in CURRENT: {e}"))
                .is_some(),
            "`{backdrop_cls}` must compile in CURRENT"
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
            ds.compile_checked(filter_cls, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{filter_cls}` must pass CURRENT in S05: {e}"))
                .is_some(),
            "`{filter_cls}` must compile in CURRENT in S05"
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

    // 转义或注释拼写不能绕过 `--tw-*` 内部槽位门禁与条件 `container-type` 禁止，同时合法转义标准属性与滤镜/背景滤镜槽放行。
    for escaped_ok in [
        r"[--tw-bl\75r:blur(4px)]",
        "[--tw-saturate/**/:saturate(50%)]",
        r"[--tw-backdrop-bl\75r:blur(4px)]",
        "[--tw-backdrop-blur/**/:blur(4px)]",
    ] {
        assert!(
            ds.compile_checked(escaped_ok, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{escaped_ok}` must pass CURRENT: {e}"))
                .is_some()
        );
    }
    for (escaped_deferred, step) in [
        (r"[--tw-scroll-snap-\73trictness:mandatory]", "S06"),
        ("[--tw-scroll-snap-strictness/**/:mandatory]", "S06"),
    ] {
        let err = ds
            .compile_checked(escaped_deferred, CapabilityMatrix::CURRENT)
            .expect_err(&format!(
                "escaped/commented `{escaped_deferred}` must not bypass --tw-* gate"
            ));
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step: got, .. } if got == step),
            "`{escaped_deferred}` expected Deferred({step}), got {err:?}"
        );
    }
    for escaped_bad in [
        r"[--tw-border-\73tyle:bogus]",
        r"[--tw-border-\000073tyle:bogus]",
        r"[--tw-border-\style:bogus]",
        "[--tw-border-style/**/:bogus]",
        "[--tw-shadow/**/:2px_red_4px]",
    ] {
        let err = ds
            .compile_checked(escaped_bad, CapabilityMatrix::CURRENT)
            .expect_err(&format!(
                "escaped/commented `{escaped_bad}` must not bypass --tw-* gate"
            ));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{escaped_bad}` expected Unsupported, got {err:?}"
        );
    }
    for escaped_ok in [
        r"[--tw-border-\73tyle:solid]",
        r"[--tw-border-\73tyle:dashed]",
        "[--tw-shadow/**/:0_0_#000]",
    ] {
        assert!(
            ds.compile_checked(escaped_ok, CapabilityMatrix::CURRENT)
                .expect("valid S03 value on escaped --tw-* slot must pass")
                .is_some(),
            "`{escaped_ok}` must pass CURRENT in S03"
        );
    }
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

    // 7. 断点组之前注册的内建静态变体（如 `before`/`after`）可被 `--breakpoint-*` 覆写为 `@media` 断点，
    //    不注入 `--tw-content`/`content: var(--tw-content)`，允许 `not-before:` 而拒绝 `group`/`peer`/`has`/`in-before:`；
    //    断点组之后注册的内建变体则保留原语义（详见独立注册顺序测试）。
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
    for rejected in [
        "group-before:p-4",
        "peer-before:p-4",
        "has-before:p-4",
        "in-before:p-4",
    ] {
        assert!(
            bp_override_ds.compile_candidate(rejected).is_none(),
            "`{rejected}` must be rejected when `before` is a breakpoint"
        );
    }
    assert!(
        ds.compile_checked("before:p-4", CapabilityMatrix::CURRENT)
            .expect("before:p-4 should pass CURRENT in S03")
            .is_some()
    );
    assert!(matches!(
        ds.compile_checked("marker:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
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
    assert!(mismatched.static_breakpoint_value("md").is_none());
}

#[test]
fn breakpoint_override_registration_precedence_and_order_parity() {
    // 1. 断点组之后注册的内建变体（`starting`/`inverted-colors`/`noscript`/`min`/`@*`/`ltr`/`rtl`/`dark`）
    //    不被 `--breakpoint-*` 覆写语义，同时仍保留 `Variants.set` 顺序并可供 `min-*`/`max-*` 读取阈值。
    let mut post_ds = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-starting", "50rem"),
        ("--breakpoint-inverted-colors", "40rem"),
        ("--breakpoint-noscript", "40rem"),
        ("--breakpoint-ltr", "30rem"),
        ("--breakpoint-rtl", "50rem"),
        ("--breakpoint-dark", "50rem"),
    ]);
    assert!(
        post_ds
            .compile_checked("starting:p-4", CapabilityMatrix::CURRENT)
            .expect("starting:p-4 passes CURRENT in S06")
            .is_some()
    );
    let starting_css = post_ds
        .lower_candidate_debug_css("starting:p-4")
        .expect("starting:p-4 lowers");
    assert!(
        starting_css.contains("@starting-style") && !starting_css.contains("50rem"),
        "`--breakpoint-starting` must not override built-in `@starting-style` variant: {starting_css}"
    );
    assert!(post_ds.compile_candidate("not-starting:p-4").is_none());
    assert!(
        post_ds
            .compile_checked("min-starting:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    // 跨变体快照隔离：`min-starting:starting:p-4` 同时保留 `min-starting` 断点阈值与 `starting` 的 `@starting-style`。
    let pair_css = post_ds
        .lower_candidate_debug_css("min-starting:starting:p-4")
        .expect("min-starting:starting:p-4 lowers");
    assert!(
        pair_css.contains("50rem") && pair_css.contains("@starting-style"),
        "expected both 50rem media and @starting-style: {pair_css}"
    );
    assert!(
        post_ds
            .compile_checked("min-starting:starting:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    for unsup in [
        "inverted-colors:p-4",
        "not-inverted-colors:p-4",
        "noscript:p-4",
        "not-noscript:p-4",
        "min-noscript:noscript:p-4",
    ] {
        assert!(
            matches!(
                post_ds
                    .compile_checked(unsup, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{unsup}` must fail CURRENT even with `--breakpoint-*` collision"
        );
    }
    for ok_post in [
        "min-noscript:p-4",
        "ltr:p-4",
        "group-ltr:p-4",
        "rtl:p-4",
        "group-rtl:p-4",
        "dark:p-4",
    ] {
        assert!(
            post_ds
                .compile_checked(ok_post, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_post}` failed CURRENT: {e}"))
                .is_some(),
            "`{ok_post}` must remain valid under CURRENT"
        );
    }
    // `starting`/`rtl` 已被断点组占住 order=64，组内按 `--breakpoint-*` 宽度（50rem 介于 md=48rem 与 lg=64rem 之间）排序。
    let post_order =
        post_ds.get_class_order(&["lg:p-4", "starting:p-4", "md:p-4", "sm:p-4", "print:p-4"]);
    assert_eq!(
        post_order,
        vec![
            ("lg:p-4".to_owned(), Some(3)),
            ("starting:p-4".to_owned(), Some(2)),
            ("md:p-4".to_owned(), Some(1)),
            ("sm:p-4".to_owned(), Some(0)),
            ("print:p-4".to_owned(), Some(4)),
        ]
    );

    // 2. `min`/`@`/`@max`/`@min` 在断点循环之后注册：保留功能变体语义，裸静态无效；
    //    `--breakpoint-@` 让 `@` 留在 order=64，组内比较按 `--breakpoint-*`（`@md` -> 48rem）对齐 Tailwind。
    let mut fn_post_ds = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-min", "30rem"),
        ("--breakpoint-@", "30rem"),
        ("--breakpoint-@max", "30rem"),
        ("--breakpoint-@min", "35rem"),
    ]);
    for bare in ["min:p-4", "@:p-4", "@max:p-4", "@min:p-4"] {
        assert!(
            fn_post_ds.compile_candidate(bare).is_none(),
            "post-breakpoint functional root `{bare}` must not compile as bare static"
        );
    }
    for valid_fn in [
        "min-md:p-4",
        "min-min:p-4",
        "min-[40rem]:p-4",
        "@md:p-4",
        "@[30rem]:p-4",
        "@max-md:p-4",
        "@min-md:p-4",
    ] {
        assert!(
            fn_post_ds
                .compile_checked(valid_fn, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{valid_fn}` failed CURRENT: {e}"))
                .is_some(),
            "`{valid_fn}` must pass CURRENT"
        );
    }
    let at_order =
        fn_post_ds.get_class_order(&["lg:p-4", "@[30rem]:p-4", "sm:p-4", "portrait:p-4"]);
    assert_eq!(
        at_order,
        vec![
            ("lg:p-4".to_owned(), Some(2)),
            ("@[30rem]:p-4".to_owned(), Some(0)),
            ("sm:p-4".to_owned(), Some(1)),
            ("portrait:p-4".to_owned(), Some(3)),
        ]
    );

    // 3. 断点组之前注册的内建变体被 `--breakpoint-*` 覆写后保留原 `order`；`hover` 允许 `not-not-hover:`；
    //    `max`/`not`/`group`/`supports` 转为静态断点；混合 `after:before:` 仅覆写一侧时仍注入 `content`。
    let mut pre_order_ds = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-before", "60rem"),
        ("--breakpoint-after", "30rem"),
    ]);
    assert_eq!(
        pre_order_ds.get_class_order(&["hover:p-4", "before:p-4", "after:p-4", "sm:p-4"]),
        vec![
            ("hover:p-4".to_owned(), Some(2)),
            ("before:p-4".to_owned(), Some(0)),
            ("after:p-4".to_owned(), Some(1)),
            ("sm:p-4".to_owned(), Some(3)),
        ]
    );
    let mut half_ds = DesignSystem::with_theme_overrides(&[("--breakpoint-after", "30rem")]);
    let mixed = half_ds
        .compile_candidate("after:before:p-4")
        .expect("after:before:p-4 compiles when only after is overridden");
    assert!(mixed.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration { property, value: Some(v), .. }
            if property == "content" && v == "var(--tw-content)"
    )));
    assert!(
        mixed.check_capability(CapabilityMatrix::CURRENT).is_ok(),
        "after(breakpoint):before:p-4 should pass CURRENT in S03"
    );

    let mut hover_bp_ds = DesignSystem::with_theme_overrides(&[("--breakpoint-hover", "40rem")]);
    for ok_hover in ["hover:p-4", "not-hover:p-4", "not-not-hover:p-4"] {
        assert!(
            hover_bp_ds
                .compile_checked(ok_hover, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_hover}` failed CURRENT: {e}"))
                .is_some()
        );
    }
    assert!(hover_bp_ds.compile_candidate("group-hover:p-4").is_none());
    assert!(hover_bp_ds.compile_candidate("peer-hover:p-4").is_none());
    assert_eq!(
        hover_bp_ds.get_class_order(&["focus:p-4", "hover:p-4", "focus-within:p-4", "sm:p-4"]),
        vec![
            ("focus:p-4".to_owned(), Some(2)),
            ("hover:p-4".to_owned(), Some(1)),
            ("focus-within:p-4".to_owned(), Some(0)),
            ("sm:p-4".to_owned(), Some(3)),
        ]
    );

    let mut pre_fn_ds = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-max", "40rem"),
        ("--breakpoint-not", "40rem"),
        ("--breakpoint-group", "40rem"),
        ("--breakpoint-supports", "40rem"),
        ("--breakpoint-backdrop", "40rem"),
        ("--breakpoint-visited", "40rem"),
        ("--breakpoint-**", "40rem"),
        ("--breakpoint-bad", "invalid-len"),
        ("--breakpoint-varbp", "var(--x)"),
        ("--breakpoint--foo", "50rem"),
    ]);
    for ok_static in [
        "max:p-4",
        "not:p-4",
        "group:p-4",
        "supports:p-4",
        "backdrop:p-4",
        "visited:p-4",
        "**:p-4",
        "--foo:p-4",
        "min--foo:p-4",
    ] {
        assert!(
            pre_fn_ds
                .compile_checked(ok_static, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_static}` failed CURRENT: {e}"))
                .is_some()
        );
    }
    assert_eq!(
        pre_fn_ds.variants().static_breakpoint_value("**"),
        Some("40rem")
    );
    let mut star_bp_ds = DesignSystem::with_theme_overrides(&[("--breakpoint-**", "40rem")]);
    assert!(
        star_bp_ds
            .compile_checked("not-**:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    for dropped in [
        "max-md:p-4",
        "max-[400px]:p-4",
        "not-hover:p-4",
        "group-hover:p-4",
        "supports-[display:grid]:p-4",
    ] {
        assert!(
            pre_fn_ds.compile_candidate(dropped).is_none(),
            "overwritten pre-breakpoint root `{dropped}` must return None"
        );
    }
    for bad_bp in ["bad:p-4", "varbp:p-4"] {
        assert!(pre_fn_ds.compile_candidate(bad_bp).is_some());
        assert!(matches!(
            pre_fn_ds
                .compile_checked(bad_bp, CapabilityMatrix::CURRENT)
                .unwrap_err()
                .status,
            CapabilityStatus::Unsupported { .. }
        ));
    }
    assert_eq!(
        pre_fn_ds.get_class_order(&["sm:p-4", "--foo:p-4"]),
        vec![
            ("sm:p-4".to_owned(), Some(1)),
            ("--foo:p-4".to_owned(), Some(0))
        ]
    );

    // 4. `register_static_variant` 覆写内建/断点变体时在 CURRENT 闭默认拒绝、在 FULL_CASCADE 对齐自定义语义，
    //    并失效复合/功能变体缓存；重复 `VariantRegistry::set_breakpoints` 幂等恢复内建条目。
    let mut custom_ds = DesignSystem::new();
    assert!(custom_ds.compile_candidate("group-hover:p-4").is_some());
    assert!(custom_ds.compile_candidate("data-open:p-4").is_some());
    for name in ["md", "hover", "focus", "before"] {
        custom_ds.register_static_variant(name, 99);
    }
    for denied in [
        "md:p-4",
        "min-md:md:p-4",
        "hover:p-4",
        "focus:p-4",
        "before:p-4",
    ] {
        assert!(
            matches!(
                custom_ds
                    .compile_checked(denied, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "custom-overridden `{denied}` must fail closed under CURRENT"
        );
    }
    assert!(
        custom_ds
            .compile_checked("min-md:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    assert!(custom_ds.compile_candidate("group-md:p-4").is_some());
    assert!(custom_ds.compile_candidate("not-not-hover:p-4").is_some());
    let custom_before = custom_ds.compile_candidate("before:p-4").unwrap();
    assert!(!custom_before.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration { property, .. } if property == "content"
    )));
    custom_ds.register_static_variant("group", 99);
    custom_ds.register_static_variant("data", 99);
    assert!(custom_ds.compile_candidate("group-hover:p-4").is_none());
    assert!(custom_ds.compile_candidate("data-open:p-4").is_none());
    assert!(custom_ds.compile_candidate("group:p-4").is_some());
    assert!(custom_ds.compile_candidate("data:p-4").is_some());

    let mut reg = crate::order::VariantRegistry::new();
    reg.set_breakpoints(std::collections::HashMap::from([
        ("before".to_owned(), "40rem".to_owned()),
        ("starting".to_owned(), "30rem".to_owned()),
    ]));
    assert_eq!(reg.static_breakpoint_value("before"), Some("40rem"));
    assert_eq!(reg.static_breakpoint_value("starting"), None);
    assert_eq!(reg.get("starting").unwrap().order, 64);
    reg.set_breakpoints(std::collections::HashMap::new());
    assert_eq!(reg.static_breakpoint_value("before"), None);
    assert_eq!(reg.get("before").unwrap().order, 14);
    assert_eq!(reg.get("starting").unwrap().order, 72);
}

#[test]
fn theme_initial_and_wildcard_removal_parity() {
    // 1. `--breakpoint-before: initial` 删除覆写（空操作），`before:p-4` 保持 `::before` 并注入 `--tw-content`。
    let mut init_before = DesignSystem::with_theme_overrides(&[("--breakpoint-before", "initial")]);
    let compiled_before = init_before
        .compile_candidate("before:p-4")
        .expect("before:p-4 must still compile as ::before");
    assert!(compiled_before.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration { property, value: Some(v), .. }
            if property == "content" && v == "var(--tw-content)"
    )));
    assert!(
        init_before
            .compile_checked("before:p-4", CapabilityMatrix::CURRENT)
            .expect("before:p-4 should pass CURRENT in S03")
            .is_some()
    );

    // 2. 单键 `initial` 删除在 overrides / inline_overrides / with_theme 均生效；大小写精确区分。
    let mut removed = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-sm", "initial"),
        ("--color-red-500", "initial"),
        ("--spacing", "initial"),
        ("--container-md", "initial"),
    ]);
    for gone in ["sm:p-4", "min-sm:p-4", "text-red-500", "p-4", "@md:flex"] {
        assert!(
            removed.compile_candidate(gone).is_none(),
            "`{gone}` must not compile after `initial` removal"
        );
    }
    let container_nodes = removed.compile_candidate("container").unwrap();
    assert!(!container_nodes.all_nodes().any(|n| matches!(
        n,
        AstNode::AtRule { params, .. } if params.contains("40rem")
    )));
    let fallback = removed
        .compile_candidate("[width:--theme(--breakpoint-sm,20rem)]")
        .unwrap();
    assert!(fallback.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration { property, value: Some(v), .. }
            if property == "width" && v == "20rem"
    )));

    let mut inline_rm =
        DesignSystem::with_theme_inline_overrides(&[("--breakpoint-sm", "initial")]);
    assert!(inline_rm.compile_candidate("sm:flex").is_none());

    let mut pairs_rm =
        DesignSystem::with_theme(&[("--spacing", "0.25rem"), ("--spacing", "initial")]);
    assert!(pairs_rm.compile_candidate("p-4").is_none());

    let mut upper_case = DesignSystem::with_theme_overrides(&[("--breakpoint-sm", "INITIAL")]);
    assert!(upper_case.compile_candidate("sm:p-4").is_some());
    assert!(matches!(
        upper_case
            .compile_checked("sm:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

    // 3. 通配符 `--*: initial` / `--<ns>-*: initial`、子命名空间排除、非 initial 通配符忽略、删后重插与裸 `--breakpoint`。
    let mut bp_reset_then_add = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-*", "initial"),
        ("--breakpoint-tablet", "50rem"),
    ]);
    assert!(bp_reset_then_add.compile_candidate("sm:p-4").is_none());
    assert!(
        bp_reset_then_add
            .compile_checked("tablet:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );

    let mut bp_add_then_reset = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-tablet", "50rem"),
        ("--breakpoint-*", "initial"),
    ]);
    assert!(bp_add_then_reset.compile_candidate("tablet:p-4").is_none());

    let mut clear_all =
        DesignSystem::with_theme_overrides(&[("--*", "initial"), ("--spacing", "0.25rem")]);
    assert!(clear_all.compile_candidate("text-red-500").is_none());
    assert!(clear_all.compile_candidate("sm:p-4").is_none());
    assert!(clear_all.compile_candidate("p-4").is_some());

    let mut excl = DesignSystem::with_theme_overrides(&[
        ("--text-*", "initial"),
        ("--font-*", "initial"),
        ("--inset-*", "initial"),
    ]);
    assert!(excl.compile_candidate("text-sm").is_none());
    assert!(excl.compile_candidate("text-shadow-sm").is_some());
    assert!(excl.compile_candidate("font-sans").is_none());
    assert!(excl.compile_candidate("font-bold").is_some());
    assert!(excl.compile_candidate("inset-shadow-sm").is_some());

    let mut non_init_wild = DesignSystem::with_theme_overrides(&[("--breakpoint-*", "40rem")]);
    assert!(
        non_init_wild
            .variants()
            .static_breakpoint_value("*")
            .is_none()
    );
    assert!(non_init_wild.compile_candidate("*:p-4").is_some());

    let mut reinsert = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-sm", "initial"),
        ("--breakpoint-sm", "48rem"),
        ("--breakpoint", "35rem"),
    ]);
    assert!(
        reinsert
            .compile_checked("sm:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    let cont = reinsert.compile_candidate("container").unwrap();
    assert!(cont.all_nodes().any(|n| matches!(
        n,
        AstNode::AtRule { params, .. } if params.contains("35rem")
    )));
}

#[test]
fn legacy_single_colon_variants_and_paint_sizing_utilities_match_tailwind_4_3_5() {
    let mut ds = DesignSystem::new();

    // 1. Tailwind 4.3.5 `Compounds.Never` 只禁双冒号 `::`，单冒号遗留伪元素任意变体与复合变体照常产出 AST。
    for accepted in [
        "[&:before]:p-4",
        "[&:after]:p-4",
        "[&:first-line]:p-4",
        "[&:first-letter]:p-4",
        "not-[&:before]:p-4",
        "not-[&:after]:p-4",
        "not-[&:first-line]:p-4",
        "not-[&:first-letter]:p-4",
        "group-[&:before]:p-4",
        "peer-[&:before]:p-4",
        "has-[:before]:p-4",
        "in-[&:before]:p-4",
        "fill-[url(#g)_red]",
        "stroke-[url(#g)_none]",
        "fill-[url(#g)_currentcolor]",
        "w-[stretch]",
        "min-w-[stretch]",
        "max-w-[stretch]",
        "basis-[stretch]",
    ] {
        assert!(
            ds.compile_candidate(accepted).is_some(),
            "Tailwind 4.3.5 must compile `{accepted}`"
        );
    }

    // 双冒号伪元素仍禁止被复合变体包裹。
    for rejected in [
        "not-[&::before]:p-4",
        "group-[&::before]:p-4",
        "peer-[&::before]:p-4",
        "has-[::before]:p-4",
        "in-[&::before]:p-4",
        "not-before:p-4",
        "group-before:p-4",
    ] {
        assert!(
            ds.compile_candidate(rejected).is_none(),
            "Tailwind 4.3.5 must reject `{rejected}`"
        );
    }

    // 2. 生产 `CURRENT` 能力门禁闭默认拒绝遗留单冒号伪元素与延后绘制/尺寸项。
    for rejected_current in [
        "[&:before]:p-4",
        "not-[&:before]:p-4",
        "group-[&:before]:p-4",
    ] {
        assert!(
            ds.compile_checked(rejected_current, CapabilityMatrix::CURRENT)
                .is_err(),
            "CURRENT must reject `{rejected_current}`"
        );
    }
    assert!(
        ds.compile_checked("w-[stretch]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some(),
        "S02 must allow w-[stretch] under CURRENT"
    );
    let max_stretch_err = ds
        .compile_checked("max-w-[stretch]", CapabilityMatrix::CURRENT)
        .unwrap_err();
    assert!(
        matches!(max_stretch_err.status, CapabilityStatus::Unsupported { .. }),
        "expected Unsupported for max-w-[stretch], got {max_stretch_err:?}"
    );
    let paint_err = ds
        .compile_checked("fill-[url(#g)_red]", CapabilityMatrix::CURRENT)
        .unwrap_err();
    assert!(
        matches!(paint_err.status, CapabilityStatus::Unsupported { .. }),
        "expected Unsupported for fill-[url(#g)_red], got {paint_err:?}"
    );
}

#[test]
fn current_blocks_open_print_and_deprecated_system_colors_across_checked_lowering() {
    let mut ds = DesignSystem::new();

    for rejected in [
        "open:flex",
        "not-open:flex",
        "group-open:flex",
        "peer-open:flex",
        "in-open:flex",
        "has-open:flex",
        "print:flex",
        "not-print:flex",
        "not-not-print:flex",
        "[@media_print]:flex",
        "not-[@media_print]:flex",
        "text-[ActiveBorder]",
        "bg-[ThreeDFace]",
        "[color:WindowText]",
    ] {
        let compile_err = ds
            .compile_checked(rejected, CapabilityMatrix::CURRENT)
            .expect_err("CURRENT compile_checked must reject Tier-C variant/color");
        assert!(
            matches!(compile_err.status, CapabilityStatus::Unsupported { .. }),
            "`{rejected}` compile_checked expected Unsupported, got {compile_err:?}"
        );
        let lower_err = ds
            .lower_candidates_checked(&[rejected], CapabilityMatrix::CURRENT)
            .expect_err("CURRENT lower_candidates_checked must reject Tier-C variant/color");
        assert!(
            matches!(
                lower_err,
                crate::lower::LowerError::Capability(ref ce)
                    if matches!(ce.status, CapabilityStatus::Unsupported { .. })
            ),
            "`{rejected}` lower_candidates_checked expected Unsupported, got {lower_err:?}"
        );
    }

    for allowed in [
        "ltr:flex",
        "rtl:flex",
        "inert:flex",
        "*:flex",
        "group-hover:flex",
        "[&:open]:flex",
        "data-[state=open]:flex",
        "text-[CanvasText]",
    ] {
        let lowered = ds
            .lower_candidates_checked(&[allowed], CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{allowed}` must pass CURRENT lowering: {e}"));
        assert!(
            lowered.unknown.is_empty(),
            "`{allowed}` must not be unknown"
        );
        assert!(
            lowered.sheet.rule_count() >= 1,
            "`{allowed}` must emit at least one rule"
        );
    }

    for full_only in ["open:flex", "print:flex", "text-[ActiveBorder]"] {
        let lowered = ds
            .lower_candidates_checked(&[full_only], CapabilityMatrix::FULL_CASCADE)
            .unwrap_or_else(|e| panic!("`{full_only}` must still pass FULL_CASCADE: {e}"));
        assert!(
            lowered.unknown.is_empty() && lowered.sheet.rule_count() >= 1,
            "`{full_only}` must lower cleanly in FULL_CASCADE"
        );
    }
}
