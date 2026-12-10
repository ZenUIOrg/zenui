//! Tailwind 4.3.5 尺寸、间距、主题命名空间优先级、双轨发射排序键与视觉工具契合测试。

use crate::order::AstNode;
use crate::utility::DesignSystem;
use zenui_style::cascade::CapabilityMatrix;

fn decls(ds: &mut DesignSystem, raw: &str, prop: &str) -> Vec<String> {
    fn walk<'a>(nodes: &'a [AstNode], prop: &str, out: &mut Vec<&'a str>) {
        for n in nodes {
            match n {
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } if property == prop => out.push(v.as_str()),
                AstNode::Rule { nodes, .. }
                | AstNode::AtRule { nodes, .. }
                | AstNode::AtRoot { nodes } => walk(nodes, prop, out),
                AstNode::Declaration { .. } => {}
            }
        }
    }
    let c = ds
        .compile_candidate(raw)
        .unwrap_or_else(|| panic!("expected `{raw}` to compile"));
    let mut out = Vec::new();
    walk(&c.nodes, prop, &mut out);
    out.into_iter().map(str::to_owned).collect()
}

#[test]
fn sizing_and_spacing_theme_precedence_and_keyword_overrides_match_tailwind_4_3_5() {
    // 1. 静态尺寸关键字存在主题覆写时保留静态声明并追加功能声明。
    let mut kw = DesignSystem::with_theme_overrides(&[
        ("--width-auto", "99px"),
        ("--width-full", "50px"),
        ("--width-screen", "60px"),
        ("--width-min", "70px"),
        ("--width-max", "80px"),
        ("--width-fit", "90px"),
        ("--size-auto", "10px"),
        ("--flex-basis-auto", "77px"),
        ("--max-width-none", "500px"),
    ]);
    assert_eq!(
        decls(&mut kw, "w-auto", "width"),
        vec!["auto", "var(--width-auto)"]
    );
    assert_eq!(
        decls(&mut kw, "w-full", "width"),
        vec!["100%", "var(--width-full)"]
    );
    assert_eq!(
        decls(&mut kw, "w-screen", "width"),
        vec!["100vw", "var(--width-screen)"]
    );
    assert_eq!(
        decls(&mut kw, "w-min", "width"),
        vec!["min-content", "var(--width-min)"]
    );
    assert_eq!(
        decls(&mut kw, "w-max", "width"),
        vec!["max-content", "var(--width-max)"]
    );
    assert_eq!(
        decls(&mut kw, "w-fit", "width"),
        vec!["fit-content", "var(--width-fit)"]
    );
    assert_eq!(
        decls(&mut kw, "size-auto", "width"),
        vec!["auto", "var(--size-auto)"]
    );
    assert_eq!(
        decls(&mut kw, "size-auto", "height"),
        vec!["auto", "var(--size-auto)"]
    );
    assert_eq!(
        decls(&mut kw, "basis-auto", "flex-basis"),
        vec!["auto", "var(--flex-basis-auto)"]
    );
    assert_eq!(
        decls(&mut kw, "max-w-none", "max-width"),
        vec!["none", "var(--max-width-none)"]
    );

    // 2. `--spacing-*` 优先于 `--container-*`；仅 `--container-*` 时仍可命中。
    let mut sp_vs_c = DesignSystem::with_theme_overrides(&[
        ("--spacing-sm", "99px"),
        ("--container-px", "19px"),
        ("--spacing-px", "20px"),
    ]);
    for (raw, prop) in [
        ("w-sm", "width"),
        ("min-w-sm", "min-width"),
        ("max-w-sm", "max-width"),
        ("basis-sm", "flex-basis"),
    ] {
        assert_eq!(
            decls(&mut sp_vs_c, raw, prop),
            vec!["var(--spacing-sm)"],
            "{raw}"
        );
    }
    assert_eq!(
        decls(&mut sp_vs_c, "w-px", "width"),
        vec!["1px", "var(--spacing-px)"]
    );
    let mut c_only = DesignSystem::with_theme_overrides(&[
        ("--container-px", "19px"),
        ("--container-4", "44px"),
    ]);
    assert_eq!(
        decls(&mut c_only, "w-px", "width"),
        vec!["1px", "var(--container-px)"]
    );
    assert_eq!(
        decls(&mut c_only, "w-4", "width"),
        vec!["var(--container-4)"]
    );
    assert_eq!(decls(&mut c_only, "h-px", "height"), vec!["1px"]);

    // 3. `min-h-*` / `max-h-*` 遵循 `--min/max-height` -> `--height` -> `--spacing`。
    let mut h_fb = DesignSystem::with_theme_overrides(&[
        ("--height-sm", "99px"),
        ("--height-px", "16px"),
        ("--height-4", "44px"),
    ]);
    assert_eq!(
        decls(&mut h_fb, "min-h-sm", "min-height"),
        vec!["var(--height-sm)"]
    );
    assert_eq!(
        decls(&mut h_fb, "max-h-sm", "max-height"),
        vec!["var(--height-sm)"]
    );
    assert_eq!(
        decls(&mut h_fb, "min-h-px", "min-height"),
        vec!["1px", "var(--height-px)"]
    );
    assert_eq!(
        decls(&mut h_fb, "max-h-px", "max-height"),
        vec!["1px", "var(--height-px)"]
    );
    assert_eq!(
        decls(&mut h_fb, "min-h-4", "min-height"),
        vec!["var(--height-4)"]
    );
    assert_eq!(
        decls(&mut h_fb, "max-h-4", "max-height"),
        vec!["var(--height-4)"]
    );

    // 4. 小数点归一化 `--spacing-0_5` 与间距族专属命名空间。
    let mut dot_sp = DesignSystem::with_theme_overrides(&[("--spacing-0_5", "3px")]);
    assert_eq!(
        decls(&mut dot_sp, "p-0.5", "padding"),
        vec!["var(--spacing-0_5)"]
    );
    assert_eq!(
        decls(&mut dot_sp, "w-0.5", "width"),
        vec!["var(--spacing-0_5)"]
    );
    assert_eq!(
        decls(&mut dot_sp, "-m-0.5", "margin"),
        vec!["calc(var(--spacing-0_5) * -1)"]
    );

    let mut family = DesignSystem::with_theme_overrides(&[
        ("--padding-4", "11px"),
        ("--margin-auto", "6px"),
        ("--margin-4", "12px"),
        ("--gap-4", "13px"),
        ("--space-4", "14px"),
        ("--scroll-margin-4", "15px"),
        ("--scroll-padding-4", "21px"),
        ("--inset-4", "22px"),
        ("--text-indent-4", "16px"),
        ("--translate-4", "18px"),
        ("--outline-offset-4", "19px"),
    ]);
    assert_eq!(
        decls(&mut family, "p-4", "padding"),
        vec!["var(--padding-4)"]
    );
    assert_eq!(
        decls(&mut family, "m-auto", "margin"),
        vec!["auto", "var(--margin-auto)"]
    );
    assert_eq!(decls(&mut family, "m-4", "margin"), vec!["var(--margin-4)"]);
    assert_eq!(decls(&mut family, "gap-4", "gap"), vec!["var(--gap-4)"]);
    assert_eq!(
        decls(&mut family, "space-x-4", "margin-inline-start"),
        vec!["calc(var(--space-4) * var(--tw-space-x-reverse))"]
    );
    assert_eq!(
        decls(&mut family, "scroll-m-4", "scroll-margin"),
        vec!["var(--scroll-margin-4)"]
    );
    assert_eq!(
        decls(&mut family, "scroll-p-4", "scroll-padding"),
        vec!["var(--scroll-padding-4)"]
    );
    assert_eq!(decls(&mut family, "top-4", "top"), vec!["var(--inset-4)"]);
    assert_eq!(
        decls(&mut family, "indent-4", "text-indent"),
        vec!["var(--text-indent-4)"]
    );
    assert_eq!(
        decls(&mut family, "translate-x-4", "--tw-translate-x"),
        vec!["var(--translate-4)"]
    );
    assert_eq!(
        decls(&mut family, "outline-offset-4", "outline-offset"),
        vec!["var(--outline-offset-4)"]
    );

    // 5. `n(...)` 静态表项（`rounded-none`/`rounded-full`/`aspect-*`/`z-auto`）优先读取主题覆写。
    let mut rad = DesignSystem::with_theme_overrides(&[
        ("--radius-none", "7px"),
        ("--radius-full", "11px"),
        ("--aspect-auto", "2/1"),
        ("--z-index-auto", "99"),
    ]);
    assert_eq!(
        decls(&mut rad, "rounded-none", "border-radius"),
        vec!["var(--radius-none)"]
    );
    assert_eq!(
        decls(&mut rad, "rounded-full", "border-radius"),
        vec!["var(--radius-full)"]
    );
    assert_eq!(
        decls(&mut rad, "rounded-t-none", "border-top-left-radius"),
        vec!["var(--radius-none)"]
    );
    assert_eq!(
        decls(&mut rad, "rounded-tl-full", "border-top-left-radius"),
        vec!["var(--radius-full)"]
    );
    assert_eq!(
        decls(&mut rad, "aspect-auto", "aspect-ratio"),
        vec!["var(--aspect-auto)"]
    );
    assert_eq!(
        decls(&mut rad, "z-auto", "z-index"),
        vec!["var(--z-index-auto)"]
    );

    // 6. `leading-px` 静态与双轨覆写 + `leading-none` 主题优先。
    let mut def = DesignSystem::new();
    assert_eq!(decls(&mut def, "leading-px", "line-height"), vec!["1px"]);
    assert!(
        def.compile_checked("leading-px", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    let mut lead =
        DesignSystem::with_theme_overrides(&[("--leading-px", "1.5"), ("--leading-none", "1.2")]);
    let lead_px = lead.compile_candidate("leading-px").unwrap();
    assert_eq!(lead_px.property_sort.count, 2);
    assert_eq!(
        decls(&mut lead, "leading-px", "line-height"),
        vec!["1px", "var(--leading-px)"]
    );
    assert_eq!(
        decls(&mut lead, "leading-none", "line-height"),
        vec!["var(--leading-none)"]
    );

    // 7. 全部 10 处点号归一化主题键发出合法 `_` 变量名并过 CURRENT；阴影族保持精确匹配。
    let mut dotted = DesignSystem::with_theme_overrides(&[
        ("--text-1_5", "1.5rem"),
        ("--text-1_5--line-height", "2rem"),
        ("--font-1_5", "Georgia, serif"),
        ("--font-weight-4_5", "450"),
        ("--tracking-0_5", "0.05em"),
        ("--opacity-12_5", "12.5%"),
        ("--grid-auto-columns-2_5", "10px"),
        ("--blur-1_5", "6px"),
        ("--ease-1_5", "linear"),
        ("--animate-1_5", "spin 1s linear infinite"),
        ("--shadow-1_5", "0 1px 2px #000"),
        ("--inset-shadow-1_5", "inset 0 1px #000"),
        ("--drop-shadow-1_5", "0 1px #000"),
        ("--text-shadow-1_5", "0 1px #000"),
    ]);
    for (raw, prop, expected) in [
        ("text-1.5", "font-size", "var(--text-1_5)"),
        (
            "text-1.5",
            "line-height",
            "var(--tw-leading, var(--text-1_5--line-height))",
        ),
        ("font-1.5", "font-family", "var(--font-1_5)"),
        ("font-4.5", "font-weight", "var(--font-weight-4_5)"),
        ("tracking-0.5", "letter-spacing", "var(--tracking-0_5)"),
        (
            "auto-cols-2.5",
            "grid-auto-columns",
            "var(--grid-auto-columns-2_5)",
        ),
        ("ease-1.5", "transition-timing-function", "var(--ease-1_5)"),
        ("blur-1.5", "--tw-blur", "blur(var(--blur-1_5))"),
        (
            "backdrop-blur-1.5",
            "--tw-backdrop-blur",
            "blur(var(--blur-1_5))",
        ),
        ("animate-1.5", "animation", "var(--animate-1_5)"),
    ] {
        assert_eq!(
            decls(&mut dotted, raw, prop),
            vec![expected],
            "{raw} {prop}"
        );
    }
    assert!(
        decls(&mut dotted, "bg-red-500/12.5", "background-color")[0]
            .contains("var(--opacity-12_5)")
    );
    for ok_current in ["text-1.5", "font-4.5", "bg-red-500/12.5"] {
        assert!(
            dotted
                .compile_checked(ok_current, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_current}` must pass CURRENT"
        );
    }
    for ok_full in [
        "text-1.5",
        "font-1.5",
        "font-4.5",
        "tracking-0.5",
        "bg-red-500/12.5",
        "auto-cols-2.5",
        "ease-1.5",
    ] {
        assert!(
            dotted
                .compile_checked(ok_full, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{ok_full}` must pass FULL_CASCADE"
        );
    }
    for bad_shadow in [
        "shadow-1.5",
        "inset-shadow-1.5",
        "drop-shadow-1.5",
        "text-shadow-1.5",
    ] {
        assert!(
            dotted.compile_candidate(bad_shadow).is_none(),
            "{bad_shadow}"
        );
    }

    // 8. `resolve_var` 对含 `/`、`.` 的自定义属性名执行 CSSOM 转义并过 CURRENT。
    let mut escaped = DesignSystem::with_theme_overrides(&[
        ("--width-1/2", "48%"),
        ("--spacing-2.5", "11px"),
        ("--aspect-16/9", "16 / 9"),
        ("--radius-1.5", "6px"),
        ("--z-index-1.5", "15"),
    ]);
    for (raw, prop, expected) in [
        ("w-1/2", "width", r"var(--width-1\/2)"),
        ("p-2.5", "padding", r"var(--spacing-2\.5)"),
        ("aspect-16/9", "aspect-ratio", r"var(--aspect-16\/9)"),
        ("rounded-1.5", "border-radius", r"var(--radius-1\.5)"),
        ("z-1.5", "z-index", r"var(--z-index-1\.5)"),
    ] {
        assert_eq!(decls(&mut escaped, raw, prop), vec![expected], "{raw}");
        assert!(
            escaped
                .compile_checked(raw, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{raw}` must pass CURRENT"
        );
    }

    // 9. 双轨合并发射保持单次发射 `PropertySort.count`，不破坏 `get_class_order`。
    let mut dual_ord = DesignSystem::with_theme_overrides(&[
        ("--spacing-px", "2px"),
        ("--space-px", "3px"),
        ("--translate-px", "4px"),
        ("--size-auto", "10px"),
    ]);
    dual_ord.register_static_utility(
        "zzz",
        vec![
            AstNode::decl("padding", "1px"),
            AstNode::decl("padding", "2px"),
        ],
    );
    assert_eq!(
        dual_ord
            .compile_candidate("p-px")
            .unwrap()
            .property_sort
            .count,
        1
    );
    assert_eq!(
        dual_ord
            .compile_candidate("translate-x-px")
            .unwrap()
            .property_sort
            .count,
        2
    );
    assert_eq!(
        dual_ord
            .compile_candidate("translate-px")
            .unwrap()
            .property_sort
            .count,
        3
    );
    assert_eq!(
        dual_ord
            .compile_candidate("space-x-px")
            .unwrap()
            .property_sort
            .count,
        4
    );
    assert_eq!(
        dual_ord
            .compile_candidate("size-auto")
            .unwrap()
            .property_sort
            .count,
        3
    );
    let ord = dual_ord.get_class_order(&["p-px", "zzz"]);
    assert_eq!(
        ord,
        vec![("p-px".to_owned(), Some(1)), ("zzz".to_owned(), Some(0))]
    );

    // 10. `text-*` / `font-*` / `ease-*` / `animate-*` 优先级与子属性，`border`/`outline`/`ring`/`divide` 主题宽度与渐变停点。
    let mut parity = DesignSystem::with_theme_overrides(&[
        ("--text-hero", "3rem"),
        ("--text-title", "2rem"),
        ("--text-title--letter-spacing", "-0.02em"),
        ("--text-title--font-weight", "700"),
        ("--text-foo", "2rem"),
        ("--color-foo", "red"),
        ("--font-dual", "Inter, sans-serif"),
        ("--font-dual--font-feature-settings", "\"cv02\""),
        ("--font-weight-dual", "600"),
        ("--ease-linear", "cubic-bezier(0,0,1,1)"),
        ("--animate-none", "my-anim 1s"),
        ("--border-width-thick", "5px"),
        ("--color-thick", "blue"),
        ("--border-width-onlyw", "6px"),
        ("--outline-width-onlyw", "7px"),
        ("--ring-width-onlyw", "8px"),
        ("--ring-offset-width-onlyw", "8px"),
        ("--divide-width-onlyw", "9px"),
        ("--border-width-divfb", "10px"),
        ("--gradient-color-stop-positions-mid", "35%"),
    ]);
    assert!(decls(&mut parity, "text-hero", "line-height").is_empty());
    assert_eq!(
        decls(&mut parity, "text-hero", "font-size"),
        vec!["var(--text-hero)"]
    );
    assert_eq!(
        decls(&mut parity, "text-title", "letter-spacing"),
        vec!["var(--tw-tracking, var(--text-title--letter-spacing))"]
    );
    assert_eq!(
        decls(&mut parity, "text-title", "font-weight"),
        vec!["var(--tw-font-weight, var(--text-title--font-weight))"]
    );
    assert_eq!(
        decls(&mut parity, "text-foo", "color"),
        vec!["var(--color-foo)"]
    );
    assert_eq!(
        decls(&mut parity, "font-dual", "font-family"),
        vec!["var(--font-dual)"]
    );
    assert_eq!(
        decls(&mut parity, "font-dual", "font-feature-settings"),
        vec!["var(--font-dual--font-feature-settings)"]
    );
    assert_eq!(
        decls(&mut parity, "ease-linear", "transition-timing-function"),
        vec!["var(--ease-linear)"]
    );
    assert_eq!(
        decls(&mut parity, "animate-none", "animation"),
        vec!["var(--animate-none)"]
    );
    assert_eq!(
        decls(&mut parity, "border-thick", "border-color"),
        vec!["var(--color-thick)"]
    );
    assert_eq!(
        decls(&mut parity, "border-onlyw", "border-width"),
        vec!["var(--border-width-onlyw)"]
    );
    assert_eq!(
        decls(&mut parity, "border-t-onlyw", "border-top-width"),
        vec!["var(--border-width-onlyw)"]
    );
    assert_eq!(
        decls(&mut parity, "outline-onlyw", "outline-width"),
        vec!["var(--outline-width-onlyw)"]
    );
    assert!(
        decls(&mut parity, "ring-onlyw", "--tw-ring-shadow")[0].contains("var(--ring-width-onlyw)")
    );
    assert_eq!(
        decls(&mut parity, "ring-offset-onlyw", "--tw-ring-offset-width"),
        vec!["var(--ring-offset-width-onlyw)"]
    );
    assert!(
        decls(&mut parity, "divide-x-onlyw", "border-inline-start-width")[0]
            .contains("var(--divide-width-onlyw)")
    );
    assert!(
        decls(&mut parity, "divide-x-divfb", "border-inline-start-width")[0]
            .contains("var(--border-width-divfb)")
    );
    assert!(
        decls(&mut parity, "divide-y-divfb", "border-top-width")[0]
            .contains("var(--border-width-divfb)")
    );
    assert_eq!(
        decls(&mut parity, "from-10%", "--tw-gradient-from-position"),
        vec!["10%"]
    );
    assert_eq!(
        decls(&mut parity, "via-50%", "--tw-gradient-via-position"),
        vec!["50%"]
    );
    assert_eq!(
        decls(&mut parity, "to-90%", "--tw-gradient-to-position"),
        vec!["90%"]
    );
    assert_eq!(
        decls(&mut parity, "from-mid", "--tw-gradient-from-position"),
        vec!["var(--gradient-color-stop-positions-mid)"]
    );
    assert_eq!(
        decls(
            &mut parity,
            "from-[length:10%]",
            "--tw-gradient-from-position"
        ),
        vec!["10%"]
    );
    assert_eq!(
        decls(
            &mut parity,
            "from-[percentage:25%]",
            "--tw-gradient-from-position"
        ),
        vec!["25%"]
    );
    assert_eq!(
        decls(&mut parity, "via-none", "--tw-gradient-via-stops"),
        vec!["initial"]
    );
    assert!(parity.compile_candidate("from-10.5%").is_none());
}

#[test]
fn custom_prop_fallbacks_filter_namespaces_and_n_helper_precedence_match_tailwind_4_3_5() {
    // 1. CSS 自定义属性简写回退值：`(--var,fallback)`、`(type:--var,fallback)`、`/(--var,fallback)`。
    let mut def = DesignSystem::new();
    for (raw, prop, expected) in [
        ("p-(--space,1rem)", "padding", "var(--space,1rem)"),
        ("text-(length:--fs,1rem)", "font-size", "var(--fs,1rem)"),
        ("bg-(color:--bg,red)", "background-color", "var(--bg,red)"),
        ("p-(--pad,1px_2px)", "padding", "var(--pad,1px 2px)"),
        ("p-(--a_b,1px_2px)", "padding", "var(--a_b,1px 2px)"),
        (
            "bg-red-500/(--alpha,50%)",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) var(--alpha,50%), transparent)",
        ),
        (
            "p-(--x,calc(100%-1rem))",
            "padding",
            "var(--x,calc(100% - 1rem))",
        ),
    ] {
        assert_eq!(decls(&mut def, raw, prop), vec![expected], "{raw}");
        assert!(
            def.compile_checked(raw, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{raw}` must pass CURRENT"
        );
    }
    for bad in [
        "p-(--x,1px;color:red)",
        "bg-red-500/(--a;b)",
        "p-(LENGTH:--x,1rem)",
        "p-(--,1rem)",
        "p-(:--x,1rem)",
    ] {
        assert!(def.compile_candidate(bad).is_none(), "`{bad}` must fail");
    }

    // 2. `border-bs` / `border-be` 逻辑块边与 `-translate-full` 字面 `-100%`。
    assert_eq!(
        decls(&mut def, "border-bs", "border-block-start-width"),
        vec!["1px"]
    );
    assert_eq!(
        decls(&mut def, "border-be-2", "border-block-end-width"),
        vec!["2px"]
    );
    assert_eq!(
        decls(&mut def, "border-bs-red-500", "border-block-start-color"),
        vec!["var(--color-red-500)"]
    );
    assert!(
        def.compile_checked("border-bs-2", CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .is_some()
    );
    assert!(
        def.compile_checked("border-bs-2", CapabilityMatrix::CURRENT)
            .is_err()
    );
    assert_eq!(
        decls(&mut def, "-translate-full", "--tw-translate-x"),
        vec!["-100%"]
    );
    assert_eq!(
        decls(&mut def, "-translate-x-full", "--tw-translate-x"),
        vec!["-100%"]
    );

    // 3. `auto-cols/rows`、`grid-cols/rows`、`col/row`、`order`、`columns`、`object`、`list`、`origin`、
    //    `underline-offset`、`line-clamp`、`decoration`、`stroke`、`transition`、`duration`、`delay`。
    let mut ov = DesignSystem::with_theme_overrides(&[
        ("--grid-auto-columns-auto", "20px"),
        ("--grid-auto-columns-fr", "2fr"),
        ("--grid-auto-rows-min", "50px"),
        ("--grid-template-columns-4", "repeat(2, 1fr)"),
        ("--grid-template-rows-none", "1fr"),
        ("--grid-column-4", "3"),
        ("--grid-column-start-auto", "2"),
        ("--grid-row-auto", "5"),
        ("--order-first", "42"),
        ("--order-none", "7"),
        ("--columns-4", "20rem"),
        ("--object-position-top", "50% 10%"),
        ("--object-position-left-top", "1px 2px"),
        ("--object-position-top-left", "3px 4px"),
        ("--list-style-type-disc", "square"),
        ("--transform-origin-center", "10% 20%"),
        ("--text-underline-offset-auto", "9px"),
        ("--line-clamp-none", "5"),
        ("--text-decoration-thickness-thick", "4px"),
        ("--color-2", "red"),
        ("--stroke-width-thick", "3"),
        ("--transition-property-colors", "color"),
        ("--transition-property-none", "opacity"),
        ("--transition-duration-initial", "50ms"),
        ("--transition-duration-fast", "100ms"),
        ("--transition-delay-short", "25ms"),
        ("--opacity-50", "0.42"),
        ("--opacity-12_5", "12.5%"),
        ("--opacity-disabled", "0.35"),
        ("--backdrop-opacity-dim", "20%"),
        ("--blur-none", "2px"),
        ("--backdrop-blur", "12px"),
        ("--backdrop-blur-sm", "3px"),
        ("--backdrop-blur-none", "1px"),
        ("--brightness-dim", "40%"),
        ("--backdrop-brightness-dim", "30%"),
        ("--grayscale-0", "10%"),
        ("--grayscale-dim", "60%"),
        ("--hue-rotate-spin", "45deg"),
        ("--backdrop-hue-rotate-spin", "90deg"),
        ("--drop-shadow", "0 1px 2px red, 0 2px 4px blue"),
        ("--drop-shadow-custom", "0 1px 2px red, 0 2px 4px blue"),
        ("--drop-shadow-none", "0 0 3px red"),
    ]);

    for (raw, prop, expected) in [
        (
            "auto-cols-auto",
            "grid-auto-columns",
            "var(--grid-auto-columns-auto)",
        ),
        (
            "auto-cols-fr",
            "grid-auto-columns",
            "var(--grid-auto-columns-fr)",
        ),
        (
            "auto-rows-min",
            "grid-auto-rows",
            "var(--grid-auto-rows-min)",
        ),
        (
            "grid-cols-4",
            "grid-template-columns",
            "var(--grid-template-columns-4)",
        ),
        (
            "grid-rows-none",
            "grid-template-rows",
            "var(--grid-template-rows-none)",
        ),
        ("col-4", "grid-column", "var(--grid-column-4)"),
        (
            "col-start-auto",
            "grid-column-start",
            "var(--grid-column-start-auto)",
        ),
        ("row-auto", "grid-row", "var(--grid-row-auto)"),
        ("order-first", "order", "var(--order-first)"),
        ("columns-4", "columns", "var(--columns-4)"),
        ("columns-xs", "columns", "var(--container-xs)"),
        ("columns-[10rem]", "columns", "10rem"),
        (
            "object-top",
            "object-position",
            "var(--object-position-top)",
        ),
        (
            "object-top-left",
            "object-position",
            "var(--object-position-top-left)",
        ),
        (
            "list-disc",
            "list-style-type",
            "var(--list-style-type-disc)",
        ),
        (
            "origin-center",
            "transform-origin",
            "var(--transform-origin-center)",
        ),
        (
            "underline-offset-auto",
            "text-underline-offset",
            "var(--text-underline-offset-auto)",
        ),
        (
            "line-clamp-none",
            "-webkit-line-clamp",
            "var(--line-clamp-none)",
        ),
        (
            "decoration-thick",
            "text-decoration-thickness",
            "var(--text-decoration-thickness-thick)",
        ),
        ("stroke-2", "stroke", "var(--color-2)"),
        ("stroke-thick", "stroke-width", "var(--stroke-width-thick)"),
        (
            "transition-colors",
            "transition-property",
            "var(--transition-property-colors)",
        ),
        (
            "transition-none",
            "transition-property",
            "var(--transition-property-none)",
        ),
        (
            "duration-fast",
            "transition-duration",
            "var(--transition-duration-fast)",
        ),
        (
            "delay-short",
            "transition-delay",
            "var(--transition-delay-short)",
        ),
        ("opacity-50", "opacity", "var(--opacity-50)"),
        ("opacity-12.5", "opacity", "var(--opacity-12_5)"),
        ("opacity-disabled", "opacity", "var(--opacity-disabled)"),
        (
            "backdrop-opacity-50",
            "--tw-backdrop-opacity",
            "opacity(var(--opacity-50))",
        ),
        (
            "backdrop-opacity-disabled",
            "--tw-backdrop-opacity",
            "opacity(var(--opacity-disabled))",
        ),
        (
            "backdrop-opacity-dim",
            "--tw-backdrop-opacity",
            "opacity(var(--backdrop-opacity-dim))",
        ),
        ("blur-none", "--tw-blur", "blur(var(--blur-none))"),
        (
            "backdrop-blur",
            "--tw-backdrop-blur",
            "blur(var(--backdrop-blur))",
        ),
        (
            "backdrop-blur-sm",
            "--tw-backdrop-blur",
            "blur(var(--backdrop-blur-sm))",
        ),
        (
            "backdrop-blur-none",
            "--tw-backdrop-blur",
            "blur(var(--backdrop-blur-none))",
        ),
        (
            "brightness-dim",
            "--tw-brightness",
            "brightness(var(--brightness-dim))",
        ),
        (
            "backdrop-brightness-dim",
            "--tw-backdrop-brightness",
            "brightness(var(--backdrop-brightness-dim))",
        ),
        (
            "grayscale-0",
            "--tw-grayscale",
            "grayscale(var(--grayscale-0))",
        ),
        (
            "grayscale-dim",
            "--tw-grayscale",
            "grayscale(var(--grayscale-dim))",
        ),
        (
            "hue-rotate-spin",
            "--tw-hue-rotate",
            "hue-rotate(var(--hue-rotate-spin))",
        ),
        (
            "-hue-rotate-spin",
            "--tw-hue-rotate",
            "hue-rotate(calc(var(--hue-rotate-spin) * -1))",
        ),
        (
            "backdrop-hue-rotate-spin",
            "--tw-backdrop-hue-rotate",
            "hue-rotate(var(--backdrop-hue-rotate-spin))",
        ),
        (
            "drop-shadow",
            "--tw-drop-shadow",
            "drop-shadow(var(--drop-shadow))",
        ),
        (
            "drop-shadow-custom",
            "--tw-drop-shadow",
            "drop-shadow(var(--drop-shadow-custom))",
        ),
    ] {
        assert_eq!(decls(&mut ov, raw, prop), vec![expected], "{raw} {prop}");
    }

    // 4. 双轨发射：`order-none`、`object-left-top`、`drop-shadow-none`、`duration-initial` 保持单次发射计数。
    assert_eq!(
        decls(&mut ov, "order-none", "order"),
        vec!["0", "var(--order-none)"]
    );
    assert_eq!(
        ov.compile_candidate("order-none")
            .unwrap()
            .property_sort
            .count,
        1
    );
    assert_eq!(
        decls(&mut ov, "object-left-top", "object-position"),
        vec!["left top", "var(--object-position-left-top)"]
    );
    assert_eq!(
        ov.compile_candidate("object-left-top")
            .unwrap()
            .property_sort
            .count,
        1
    );
    assert_eq!(
        decls(&mut ov, "drop-shadow-none", "--tw-drop-shadow"),
        vec!["drop-shadow(var(--drop-shadow-none))", " "]
    );
    assert_eq!(
        ov.compile_candidate("drop-shadow-none")
            .unwrap()
            .property_sort
            .count,
        3
    );
    assert_eq!(
        ov.get_class_order(&["blur-sm", "drop-shadow-none", "drop-shadow-sm"]),
        vec![
            ("blur-sm".to_owned(), Some(0)),
            ("drop-shadow-none".to_owned(), Some(1)),
            ("drop-shadow-sm".to_owned(), Some(2)),
        ]
    );
    assert_eq!(
        decls(&mut ov, "duration-initial", "--tw-duration"),
        vec!["var(--transition-duration-initial)", "initial"]
    );
    assert_eq!(
        ov.compile_candidate("duration-initial")
            .unwrap()
            .property_sort
            .count,
        2
    );
    assert_eq!(
        ov.get_class_order(&["duration-150", "duration-initial", "ease-in"]),
        vec![
            ("duration-150".to_owned(), Some(0)),
            ("duration-initial".to_owned(), Some(1)),
            ("ease-in".to_owned(), Some(2)),
        ]
    );
}

#[test]
fn multi_emission_transforms_shadow_modifiers_and_xt_braces_match_tailwind_4_3_5() {
    let decl_pairs = |ds: &mut DesignSystem, raw: &str| -> Vec<(String, String)> {
        fn collect(nodes: &[AstNode], out: &mut Vec<(String, String)>) {
            for n in nodes {
                match n {
                    AstNode::Declaration {
                        property,
                        value: Some(v),
                        ..
                    } if property != "--tw-sort" => out.push((property.clone(), v.clone())),
                    AstNode::Rule { nodes, .. }
                    | AstNode::AtRule { nodes, .. }
                    | AstNode::AtRoot { nodes } => collect(nodes, out),
                    _ => {}
                }
            }
        }
        let compiled = ds
            .compile_candidate(raw)
            .unwrap_or_else(|| panic!("expected `{raw}` to compile"));
        let mut out = Vec::new();
        collect(&compiled.nodes, &mut out);
        out
    };

    // 1. `scale-*` / `rotate-*` / `skew-*` 主题命名空间、负值 `calc(... * -1)` 与双轨合并。
    let mut tr = DesignSystem::with_theme_overrides(&[
        ("--scale-50", "0.42"),
        ("--scale-half", "0.55"),
        ("--scale-x-50", "0.88"),
        ("--scale-none", "2"),
        ("--rotate-45", "42deg"),
        ("--rotate-tilt", "17deg"),
        ("--rotate-none", "15deg"),
        ("--skew-12", "11deg"),
        ("--skew-brand", "9deg"),
        ("--skew-x-12", "22deg"),
        ("--translate-full", "9rem"),
        ("--translate-x-full", "5rem"),
        ("--translate-x-4", "3rem"),
        ("--translate-none", "10px"),
    ]);
    assert_eq!(
        decl_pairs(&mut tr, "scale-50"),
        vec![
            ("--tw-scale-x".to_owned(), "var(--scale-50)".to_owned()),
            ("--tw-scale-y".to_owned(), "var(--scale-50)".to_owned()),
            ("--tw-scale-z".to_owned(), "var(--scale-50)".to_owned()),
            (
                "scale".to_owned(),
                "var(--tw-scale-x) var(--tw-scale-y)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut tr, "-scale-50")[0],
        (
            "--tw-scale-x".to_owned(),
            "calc(var(--scale-50) * -1)".to_owned()
        )
    );
    assert_eq!(
        decl_pairs(&mut tr, "-scale-75")[0],
        ("--tw-scale-x".to_owned(), "calc(75% * -1)".to_owned())
    );
    assert_eq!(
        decl_pairs(&mut tr, "scale-half")[0],
        ("--tw-scale-x".to_owned(), "var(--scale-half)".to_owned())
    );
    assert_eq!(
        decl_pairs(&mut tr, "scale-x-half")[0],
        ("--tw-scale-x".to_owned(), "var(--scale-half)".to_owned())
    );
    assert_eq!(
        decl_pairs(&mut tr, "scale-x-50"),
        vec![
            ("--tw-scale-x".to_owned(), "var(--scale-x-50)".to_owned()),
            ("--tw-scale-y".to_owned(), "var(--scale-x-50)".to_owned()),
            ("--tw-scale-z".to_owned(), "var(--scale-x-50)".to_owned()),
            ("--tw-scale-x".to_owned(), "var(--scale-50)".to_owned()),
            (
                "scale".to_owned(),
                "var(--tw-scale-x) var(--tw-scale-y)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut tr, "scale-none"),
        vec![
            ("--tw-scale-x".to_owned(), "var(--scale-none)".to_owned()),
            ("--tw-scale-y".to_owned(), "var(--scale-none)".to_owned()),
            ("--tw-scale-z".to_owned(), "var(--scale-none)".to_owned()),
            (
                "scale".to_owned(),
                "var(--tw-scale-x) var(--tw-scale-y)".to_owned()
            ),
            ("scale".to_owned(), "none".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut tr, "rotate-45"),
        vec![("rotate".to_owned(), "var(--rotate-45)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut tr, "-rotate-45"),
        vec![(
            "rotate".to_owned(),
            "calc(var(--rotate-45) * -1)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut tr, "rotate-tilt"),
        vec![("rotate".to_owned(), "var(--rotate-tilt)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut tr, "rotate-none"),
        vec![
            ("rotate".to_owned(), "none".to_owned()),
            ("rotate".to_owned(), "var(--rotate-none)".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut tr, "skew-12")[0],
        ("--tw-skew-x".to_owned(), "skewX(var(--skew-12))".to_owned())
    );
    assert_eq!(
        decl_pairs(&mut tr, "-skew-6")[0],
        (
            "--tw-skew-x".to_owned(),
            "skewX(calc(6deg * -1))".to_owned()
        )
    );
    assert_eq!(
        decl_pairs(&mut tr, "skew-brand")[0],
        (
            "--tw-skew-x".to_owned(),
            "skewX(var(--skew-brand))".to_owned()
        )
    );
    assert_eq!(
        decl_pairs(&mut tr, "skew-x-12"),
        vec![
            (
                "--tw-skew-x".to_owned(),
                "skewX(var(--skew-x-12))".to_owned()
            ),
            (
                "--tw-skew-y".to_owned(),
                "skewY(var(--skew-x-12))".to_owned()
            ),
            (
                "--tw-skew-x".to_owned(),
                "skewX(var(--skew-12))".to_owned()
            ),
            (
                "transform".to_owned(),
                "var(--tw-rotate-x, ) var(--tw-rotate-y, ) var(--tw-rotate-z, ) var(--tw-skew-x, ) var(--tw-skew-y, )".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut tr, "translate-x-full"),
        vec![
            (
                "--tw-translate-x".to_owned(),
                "var(--translate-x-full)".to_owned()
            ),
            (
                "--tw-translate-y".to_owned(),
                "var(--translate-x-full)".to_owned()
            ),
            ("--tw-translate-x".to_owned(), "100%".to_owned()),
            (
                "--tw-translate-x".to_owned(),
                "var(--translate-full)".to_owned()
            ),
            (
                "translate".to_owned(),
                "var(--tw-translate-x) var(--tw-translate-y)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut tr, "translate-x-4"),
        vec![
            (
                "--tw-translate-x".to_owned(),
                "var(--translate-x-4)".to_owned()
            ),
            (
                "--tw-translate-y".to_owned(),
                "var(--translate-x-4)".to_owned()
            ),
            (
                "--tw-translate-x".to_owned(),
                "calc(var(--spacing) * 4)".to_owned()
            ),
            (
                "translate".to_owned(),
                "var(--tw-translate-x) var(--tw-translate-y)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut tr, "translate-none"),
        vec![
            (
                "--tw-translate-x".to_owned(),
                "var(--translate-none)".to_owned()
            ),
            (
                "--tw-translate-y".to_owned(),
                "var(--translate-none)".to_owned()
            ),
            (
                "translate".to_owned(),
                "var(--tw-translate-x) var(--tw-translate-y)".to_owned()
            ),
            ("translate".to_owned(), "none".to_owned()),
        ]
    );

    // 2. 阴影透明度修饰符不查 `--opacity-*`，且裸 `drop-shadow/50` 保持解析层展开。
    let mut sh = DesignSystem::with_theme_overrides(&[
        ("--opacity-50", "0.42"),
        ("--opacity-disabled", "0.35"),
    ]);
    let sh_md_50 = sh.compile_candidate("shadow-md/50").unwrap();
    assert!(
        sh_md_50
            .nodes
            .iter()
            .all(|n| !matches!(n, AstNode::AtRule { name, .. } if name == "@supports")),
        "shadow-md/50 must not wrap @supports when --opacity-50 is overridden"
    );
    assert_eq!(
        decl_pairs(&mut sh, "shadow-md/50")[0],
        ("--tw-shadow-alpha".to_owned(), "50%".to_owned())
    );
    for invalid_shadow_mod in [
        "shadow-md/disabled",
        "inset-shadow-sm/disabled",
        "drop-shadow-md/disabled",
        "text-shadow-md/disabled",
    ] {
        assert!(
            sh.compile_candidate(invalid_shadow_mod).is_none(),
            "`{invalid_shadow_mod}` must not consult --opacity-*"
        );
    }

    // 3. 静态+功能、嵌套前缀双轨合并与新增主题/静态覆盖。
    let mut ov = DesignSystem::with_theme_overrides(&[
        ("--grid-column-span-custom", "span 5"),
        ("--grid-column-span-2", "1 / 3"),
        ("--grid-row-span-custom", "span 3"),
        ("--stroke-none", "#111"),
        ("--fill-none", "#222"),
        ("--content-hello", "\"hi\""),
        ("--content-none", "\"override\""),
        ("--cursor-fancy", "crosshair"),
        ("--cursor-pointer", "wait"),
        ("--list-style-image-check", "url(check.png)"),
        ("--list-style-image-none", "url(none.png)"),
        ("--list-style-type-image-check", "square"),
        ("--border-color-brand", "#123456"),
        ("--color-2", "red"),
        ("--border-width-t-2", "9px"),
        ("--radius-t-md", "99px"),
        ("--inset-x-4", "77px"),
        ("--gap-x-4", "66px"),
        ("--color-x-2", "blue"),
        ("--text-left", "20px"),
        ("--color-none", "green"),
        ("--outline-offset-2", "8px"),
        ("--outline-color-offset-2", "green"),
        ("--shadow-initial", "0 2px 2px black"),
    ]);
    assert_eq!(
        decl_pairs(&mut ov, "col-span-custom"),
        vec![(
            "grid-column".to_owned(),
            "var(--grid-column-span-custom)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ov, "col-span-2"),
        vec![
            ("grid-column".to_owned(), "span 2 / span 2".to_owned()),
            (
                "grid-column".to_owned(),
                "var(--grid-column-span-2)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "row-span-custom"),
        vec![(
            "grid-row".to_owned(),
            "var(--grid-row-span-custom)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ov, "stroke-none"),
        vec![
            ("stroke".to_owned(), "none".to_owned()),
            ("stroke".to_owned(), "var(--stroke-none)".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "stroke-none/50"),
        vec![(
            "stroke".to_owned(),
            "color-mix(in oklab, var(--stroke-none) 50%, transparent)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ov, "fill-none/50"),
        vec![(
            "fill".to_owned(),
            "color-mix(in oklab, var(--fill-none) 50%, transparent)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ov, "content-hello"),
        vec![
            ("--tw-content".to_owned(), "var(--content-hello)".to_owned()),
            ("content".to_owned(), "var(--tw-content)".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "content-none"),
        vec![
            ("--tw-content".to_owned(), "none".to_owned()),
            ("content".to_owned(), "none".to_owned()),
            ("--tw-content".to_owned(), "var(--content-none)".to_owned()),
            ("content".to_owned(), "var(--tw-content)".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "cursor-fancy"),
        vec![("cursor".to_owned(), "var(--cursor-fancy)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ov, "cursor-pointer"),
        vec![
            ("cursor".to_owned(), "pointer".to_owned()),
            ("cursor".to_owned(), "var(--cursor-pointer)".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "cursor-[grab]"),
        vec![("cursor".to_owned(), "grab".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ov, "list-image-check"),
        vec![
            (
                "list-style-type".to_owned(),
                "var(--list-style-type-image-check)".to_owned()
            ),
            (
                "list-style-image".to_owned(),
                "var(--list-style-image-check)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "list-image-none"),
        vec![(
            "list-style-image".to_owned(),
            "var(--list-style-image-none)".to_owned()
        )]
    );
    assert_eq!(
        decl_pairs(&mut ov, "list-image-[url(a.png)]"),
        vec![("list-style-image".to_owned(), "url(a.png)".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ov, "divide-brand"),
        vec![(
            "border-color".to_owned(),
            "var(--border-color-brand)".to_owned()
        )]
    );
    assert!(ov.compile_candidate("ring-offset-2/50").is_none());
    assert_eq!(
        decl_pairs(&mut ov, "aspect-1.5/2"),
        vec![("aspect-ratio".to_owned(), "1.5/2".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ov, "aspect-2/1.5"),
        vec![("aspect-ratio".to_owned(), "2/1.5".to_owned())]
    );
    assert_eq!(
        decl_pairs(&mut ov, "text-left"),
        vec![
            ("text-align".to_owned(), "left".to_owned()),
            ("font-size".to_owned(), "var(--text-left)".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "bg-none"),
        vec![
            (
                "background-color".to_owned(),
                "var(--color-none)".to_owned()
            ),
            ("background-image".to_owned(), "none".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "border-t-2"),
        vec![
            (
                "border-style".to_owned(),
                "var(--tw-border-style)".to_owned()
            ),
            (
                "border-width".to_owned(),
                "var(--border-width-t-2)".to_owned()
            ),
            ("border-top-color".to_owned(), "var(--color-2)".to_owned()),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "rounded-t-md"),
        vec![
            ("border-radius".to_owned(), "var(--radius-t-md)".to_owned()),
            (
                "border-top-left-radius".to_owned(),
                "var(--radius-md)".to_owned()
            ),
            (
                "border-top-right-radius".to_owned(),
                "var(--radius-md)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "inset-x-4"),
        vec![
            ("inset".to_owned(), "var(--inset-x-4)".to_owned()),
            (
                "inset-inline".to_owned(),
                "calc(var(--spacing) * 4)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "gap-x-4"),
        vec![
            ("gap".to_owned(), "var(--gap-x-4)".to_owned()),
            (
                "column-gap".to_owned(),
                "calc(var(--spacing) * 4)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "outline-offset-2"),
        vec![
            (
                "outline-offset".to_owned(),
                "var(--outline-offset-2)".to_owned()
            ),
            (
                "outline-color".to_owned(),
                "var(--outline-color-offset-2)".to_owned()
            ),
        ]
    );
    assert_eq!(
        decl_pairs(&mut ov, "shadow-initial").last().unwrap(),
        &("--tw-shadow-color".to_owned(), "initial".to_owned())
    );
    for (cls, prop, expected) in [
        ("decoration-solid", "text-decoration-style", "solid"),
        ("decoration-double", "text-decoration-style", "double"),
        ("decoration-dotted", "text-decoration-style", "dotted"),
        ("decoration-dashed", "text-decoration-style", "dashed"),
        ("decoration-wavy", "text-decoration-style", "wavy"),
        ("decoration-auto", "text-decoration-thickness", "auto"),
        (
            "decoration-from-font",
            "text-decoration-thickness",
            "from-font",
        ),
        (
            "transform-cpu",
            "transform",
            "var(--tw-rotate-x, ) var(--tw-rotate-y, ) var(--tw-rotate-z, ) var(--tw-skew-x, ) var(--tw-skew-y, )",
        ),
        (
            "transition-discrete",
            "transition-behavior",
            "allow-discrete",
        ),
        ("transition-normal", "transition-behavior", "normal"),
    ] {
        assert_eq!(
            decl_pairs(&mut ov, cls),
            vec![(prop.to_owned(), expected.to_owned())],
            "{cls}"
        );
    }

    // 4. 候选与变体的顶层 `{}` / `:` / 空白严格对齐 Tailwind 4.3.5 `xt()` 与 `parseCandidate`。
    let mut base = DesignSystem::new();
    for rejected in [
        "p-[{}]",
        "p-(--x,{a})",
        "p-(--x,a:b)",
        "p-(length:--x,a:b)",
        "[--tokens:{color:red;}]",
        "supports-[--tokens:{color:red;}]:p-4",
        "bg-red-500/(--op,{a})",
        "bg-red-500/[{a}]",
    ] {
        assert!(
            base.compile_candidate(rejected).is_none(),
            "`{rejected}` must return None"
        );
    }
    for accepted in [
        "p-[({a})]",
        "p-[var(--x,{a})]",
        "p-(--x,({a}))",
        "p-(length:--x,(a:b))",
        "[--tokens:({color:red;})]",
        "supports-[(--tokens:{color:red;})]:p-4",
        "[@supports_(--tokens:{color:red;})]:p-4",
        "bg-red-500/(--op,({a}))",
    ] {
        assert!(
            base.compile_candidate(accepted).is_some(),
            "`{accepted}` must compile"
        );
    }
    let reg = crate::order::VariantRegistry::new();
    assert!(crate::candidate::parse_variant(&reg, "group-hover/( --foo)").is_none());
    assert!(crate::candidate::parse_variant(&reg, "@md/( --foo)").is_none());
    assert!(crate::candidate::parse_variant(&reg, "group-hover/(--foo,{a})").is_none());
    assert!(crate::candidate::parse_variant(&reg, "group-hover/(--foo,({a}))").is_some());
}
