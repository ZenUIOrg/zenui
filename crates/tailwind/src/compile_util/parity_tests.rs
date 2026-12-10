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
