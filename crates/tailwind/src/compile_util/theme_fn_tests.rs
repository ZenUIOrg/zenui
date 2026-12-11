//! 主题函数展开与遗留 `theme()` 兼容表的回归测试。

use zenui_style::cascade::CapabilityMatrix;

use crate::order::{AstNode, Variant};
use crate::utility::DesignSystem;

use super::theme_fn::inject_var_fallbacks;

fn find_decl<'a>(nodes: &'a [AstNode], prop: &str) -> Option<&'a str> {
    for n in nodes {
        match n {
            AstNode::Declaration {
                property,
                value: Some(v),
                ..
            } if property == prop => return Some(v.as_str()),
            AstNode::Rule { nodes, .. }
            | AstNode::AtRule { nodes, .. }
            | AstNode::AtRoot { nodes } => {
                if let Some(found) = find_decl(nodes, prop) {
                    return Some(found);
                }
            }
            AstNode::Declaration { .. } => {}
        }
    }
    None
}

fn collect_decls<'a>(nodes: &'a [AstNode], prop: &str, out: &mut Vec<&'a str>) {
    for n in nodes {
        match n {
            AstNode::Declaration {
                property,
                value: Some(v),
                ..
            } if property == prop => out.push(v.as_str()),
            AstNode::Rule { nodes, .. }
            | AstNode::AtRule { nodes, .. }
            | AstNode::AtRoot { nodes } => collect_decls(nodes, prop, out),
            AstNode::Declaration { .. } => {}
        }
    }
}

fn compiled_decls(ds: &mut DesignSystem, raw: &str, prop: &str) -> Vec<String> {
    let c = ds
        .compile_candidate(raw)
        .unwrap_or_else(|| panic!("expected `{raw}` to compile"));
    let mut vals = Vec::new();
    for em in c.emissions() {
        collect_decls(&em.nodes, prop, &mut vals);
    }
    vals.into_iter().map(str::to_owned).collect()
}

fn compiled_decl(ds: &mut DesignSystem, raw: &str, prop: &str) -> String {
    let c = ds
        .compile_candidate(raw)
        .unwrap_or_else(|| panic!("expected `{raw}` to compile"));
    c.emissions()
        .iter()
        .find_map(|em| find_decl(&em.nodes, prop))
        .unwrap_or_else(|| {
            panic!(
                "expected `{prop}` declaration in `{raw}`: {:?}",
                c.emissions()
            )
        })
        .to_owned()
}

#[test]
fn expands_theme_functions_in_variant_at_rules_and_arbitrary_opacity_modifiers() {
    let mut ds = DesignSystem::new();

    // 1. 变体条件 at-rule 前奏中的 `--theme()` / `theme()` / `--spacing()` 展开与 CURRENT 校验。
    let media = ds
        .compile_checked(
            "[@media(width>=--theme(--breakpoint-md))]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("arbitrary @media with --theme should compile");
    assert!(matches!(
        &media.candidate().variants[0],
        Variant::Arbitrary { selector, relative: false } if selector == "@media(width>=48rem)"
    ));

    let media_legacy = ds
        .compile_checked(
            "[@media(width>=theme(screens.md))]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("arbitrary @media with legacy theme() should compile");
    assert!(matches!(
        &media_legacy.candidate().variants[0],
        Variant::Arbitrary { selector, relative: false } if selector == "@media(width>=48rem)"
    ));

    let min_v = ds
        .compile_checked(
            "min-[--theme(--breakpoint-md)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("min-[--theme(...)] should compile and pass CURRENT");
    assert!(matches!(
        &min_v.candidate().variants[0],
        Variant::Functional { root, value: Some(v), .. } if root == "min" && v.value == "48rem"
    ));

    let container_v = ds
        .compile_checked("@[--theme(--container-sm)]:p-4", CapabilityMatrix::CURRENT)
        .unwrap()
        .expect("@[--theme(...)] should compile and pass CURRENT");
    assert!(matches!(
        &container_v.candidate().variants[0],
        Variant::Functional { root, value: Some(v), .. } if root == "@" && v.value == "24rem"
    ));

    let sup_color = ds
        .compile_checked(
            "supports-[color:--theme(--color-red-500)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("supports-[color:--theme(...)] should pass CURRENT");
    assert!(sup_color.supports_active(CapabilityMatrix::CURRENT));
    assert!(!sup_color.is_empty());

    let sup_spacing = ds
        .compile_checked(
            "supports-[width:--spacing(4)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("supports-[width:--spacing(4)] should pass CURRENT");
    assert!(sup_spacing.supports_active(CapabilityMatrix::CURRENT));
    assert!(!sup_spacing.is_empty());

    let arb_sup = ds
        .compile_checked(
            "[@supports(color:--theme(--color-red-500))]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("[@supports(...)] with --theme should pass CURRENT");
    assert!(arb_sup.supports_active(CapabilityMatrix::CURRENT));

    let not_sup = ds
        .compile_checked(
            "not-supports-[color:--theme(--color-red-500)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("not-supports-[color:--theme(...)] should prune cleanly");
    assert!(!not_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(not_sup.is_empty());

    // 缺失主题项在变体 at-rule 中必须使候选编译为 `None`。
    for missing in [
        "[@media(width>=--theme(--missing))]:p-4",
        "[@supports(color:--theme(--missing))]:p-4",
        "min-[--theme(--missing)]:p-4",
        "@[--theme(--missing)]:p-4",
        "supports-[color:--theme(--missing)]:p-4",
        "not-supports-[color:--theme(--missing)]:p-4",
        "not-[@media(width>=--theme(--missing))]:p-4",
    ] {
        assert!(
            ds.compile_candidate(missing).is_none(),
            "`{missing}` must fail compilation"
        );
        assert!(
            ds.compile_checked(missing, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_none(),
            "`{missing}` must return Ok(None)"
        );
    }

    // 非 at-rule 任意选择器不展开主题函数，也不因 `--missing` 失败。
    let non_at = ds
        .compile_candidate("[&[data-x=--theme(--missing)]]:p-4")
        .expect("non-at-rule arbitrary selector must stay literal");
    assert!(matches!(
        &non_at.candidate().variants[0],
        Variant::Arbitrary { selector, .. } if selector == "&[data-x=--theme(--missing)]"
    ));

    // 变体排序保留原始变体身份，不受展开值干扰；缺失主题候选排位为 None。
    let order = ds.get_class_order(&[
        "min-[--theme(--breakpoint-md)]:p-4",
        "min-[40rem]:p-4",
        "min-[60rem]:p-4",
        "min-[--theme(--missing)]:p-4",
    ]);
    assert_eq!(order[0].1, Some(0));
    assert_eq!(order[1].1, Some(1));
    assert_eq!(order[2].1, Some(2));
    assert_eq!(order[3].1, None);

    // 2. 颜色任意透明度 `/[...]` 中的主题函数展开。
    assert!(
        ds.compile_candidate("bg-red-500/[--theme(--missing)]")
            .is_none()
    );
    assert_eq!(
        compiled_decl(
            &mut ds,
            "bg-red-500/[--theme(--missing,50%)]",
            "background-color"
        ),
        "color-mix(in oklab, var(--color-red-500) 50%, transparent)"
    );
    assert!(
        ds.compile_checked(
            "bg-red-500/[--theme(--missing,50%)]",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_some()
    );
    // `theme(opacity.50)` 展开为无单位 `0.5`，与上游 `compile_candidate` 一致，但 CURRENT 拒绝非法 `color-mix()` 百分比。
    assert_eq!(
        compiled_decl(
            &mut ds,
            "bg-red-500/[theme(opacity.50)]",
            "background-color"
        ),
        "color-mix(in oklab, var(--color-red-500) 0.5, transparent)"
    );
    assert!(
        ds.compile_checked("bg-red-500/[theme(opacity.50)]", CapabilityMatrix::CURRENT)
            .is_err()
    );

    let mut custom_opacity = DesignSystem::with_theme_overrides(&[("--opacity-half", "50%")]);
    assert_eq!(
        compiled_decl(
            &mut custom_opacity,
            "bg-red-500/[--theme(--opacity-half)]",
            "background-color"
        ),
        "color-mix(in oklab, var(--color-red-500) var(--opacity-half), transparent)"
    );
    assert_eq!(
        compiled_decl(
            &mut custom_opacity,
            "bg-red-500/[theme(--opacity-half)]",
            "background-color"
        ),
        "color-mix(in oklab, var(--color-red-500) 50%, transparent)"
    );
    assert!(
        custom_opacity
            .compile_checked(
                "bg-red-500/[theme(--opacity-half)]",
                CapabilityMatrix::CURRENT
            )
            .unwrap()
            .is_some()
    );
}

#[test]
fn aligns_spacing_dimension_theme_inline_escapes_and_var_fallback_injection() {
    let mut ds = DesignSystem::new();

    // `--spacing()` 严格对齐无科学计数法、无字母+%混排正则。
    for (raw, expected) in [
        ("w-[--spacing(1e0)]", "calc(var(--spacing) * 1e0)"),
        ("w-[--spacing(0e5)]", "calc(var(--spacing) * 0e5)"),
        ("w-[--spacing(0px%)]", "calc(var(--spacing) * 0px%)"),
        ("w-[--spacing(0%%)]", "calc(var(--spacing) * 0%%)"),
        ("w-[--spacing(1px%)]", "calc(var(--spacing) * 1px%)"),
        ("w-[--spacing(0px)]", "0px"),
        ("w-[--spacing(1)]", "var(--spacing)"),
    ] {
        assert_eq!(compiled_decl(&mut ds, raw, "width"), expected, "{raw}");
    }

    // `--theme(... inline)` 不吞掉多余空白。
    assert!(
        ds.compile_candidate("w-[--theme(--spacing__inline)]")
            .is_none()
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[--theme(--spacing_inline)]", "width"),
        "0.25rem"
    );

    // 转义、引号与非分隔符（如 `+`）不截断函数词边界。
    for (raw, expected) in [
        (r"w-[\theme(spacing.4)]", r"\theme(spacing.4)"),
        (r"w-[foo\_--spacing(4)]", "foo_--spacing(4)"),
        ("w-[foo+theme(spacing.4)]", "foo+theme(spacing.4)"),
        ("w-[1px+--spacing(4)]", "1px+--spacing(4)"),
        (r#"w-[""--spacing(4)]"#, r#"""--spacing(4)"#),
    ] {
        assert_eq!(compiled_decl(&mut ds, raw, "width"), expected, "{raw}");
    }

    // 多段值中的 `var(...)` 回退注入不破坏后续 `calc(...)`；超深嵌套返回 `None` 不溢出栈。
    assert_eq!(
        inject_var_fallbacks("var(--a) calc(1px + 2px)", "4px").as_deref(),
        Some("var(--a, 4px) calc(1px + 2px)")
    );
    assert_eq!(
        inject_var_fallbacks("var(--a, initial) calc(1px + 2px)", "4px").as_deref(),
        Some("var(--a, 4px) calc(1px + 2px)")
    );
    let deep_var = format!("{}0px{}", "var(--x,".repeat(2_000), ")".repeat(2_000));
    assert!(inject_var_fallbacks(&deep_var, "0px").is_none());
    let mut deep_ds = DesignSystem::with_theme_overrides(&[("--x", &deep_var)]);
    assert!(
        deep_ds
            .compile_candidate("w-[--theme(--x_inline,0px)]")
            .is_none()
    );
}

#[test]
fn matches_tailwind_v4_legacy_theme_compat_table_and_override_precedence() {
    let mut ds = DesignSystem::new();

    // 点/方括号路径切片：允许 `spacing[0.5]`，拒绝 `spacing.0.5`/`spacing.1.5` 并触发回退。
    for (raw, prop, expected) in [
        ("w-[theme(spacing[0.5])]", "width", "0.125rem"),
        ("w-[theme(spacing[1.5])]", "width", "0.375rem"),
        ("w-[theme(spacing[4])]", "width", "1rem"),
        ("w-[theme(spacing.1.5,7px)]", "width", "7px"),
        (
            "w-[theme(colors.red[500])]",
            "width",
            "oklch(63.7% 0.237 25.331)",
        ),
        ("w-[theme(width.4)]", "width", "1rem"),
        ("p-[theme(padding.4)]", "padding", "1rem"),
        ("opacity-[theme(opacity.50)]", "opacity", "0.5"),
        ("z-[theme(zIndex.10)]", "z-index", "10"),
        ("[border-width:theme(borderWidth.2)]", "border-width", "2px"),
        ("[border-width:theme(borderWidth)]", "border-width", "1px"),
        ("[max-width:theme(maxWidth.2xl)]", "max-width", "42rem"),
        ("[max-width:theme(maxWidth.prose)]", "max-width", "65ch"),
        (
            "[transition-duration:theme(transitionDuration.150)]",
            "transition-duration",
            "150ms",
        ),
        (
            "[transition-duration:theme(transitionDuration.DEFAULT)]",
            "transition-duration",
            "150ms",
        ),
        (
            "[border-color:theme(ringColor.blue.500)]",
            "border-color",
            "oklch(62.3% 0.214 259.815)",
        ),
        (
            "[border-color:theme(borderColor.DEFAULT)]",
            "border-color",
            "currentcolor",
        ),
        ("[line-height:theme(lineHeight.none)]", "line-height", "1"),
        (
            "[line-height:theme(lineHeight.tight)]",
            "line-height",
            "1.25",
        ),
        ("[flex:theme(flex.1)]", "flex", "1 1 0%"),
        (
            "[grid-template-columns:theme(gridTemplateColumns.4)]",
            "grid-template-columns",
            "repeat(4, minmax(0, 1fr))",
        ),
        (
            "w-[theme(fontSize.sm.1.lineHeight)]",
            "width",
            "calc(1.25 / 0.875)",
        ),
        ("w-[theme(containers.sm)]", "width", "24rem"),
        ("w-[theme(blur.none,1px)]", "width", "1px"),
        ("w-[theme(backdropBlur.sm)]", "width", "8px"),
        ("blur-[theme(blur.sm)]", "--tw-blur", "blur(4px)"),
        (
            "[box-shadow:theme(dropShadow.md)]",
            "box-shadow",
            "0 4px 3px rgb(0 0 0 / 0.07)",
        ),
        (
            "drop-shadow-[theme(dropShadow.md)]",
            "--tw-drop-shadow-size",
            "drop-shadow(0 4px 3px rgb(0 0 0 / 0.07))",
        ),
        (
            "w-[theme(dropShadow.md[1])]",
            "width",
            "0 2px 2px rgb(0 0 0 / 0.06)",
        ),
    ] {
        assert_eq!(compiled_decl(&mut ds, raw, prop), expected, "{raw}");
    }

    for rejected in [
        "w-[theme(spacing.0.5)]",
        "w-[theme(spacing.1.5)]",
        "w-[theme(spacing.2.5)]",
        "w-[theme(spacing.13)]",
        "w-[theme(colors.transparent)]",
        "w-[theme(colors.current)]",
        "w-[theme(colors.inherit)]",
        "w-[theme(container.sm)]",
        "w-[theme(blur.none)]",
    ] {
        assert!(
            ds.compile_candidate(rejected).is_none(),
            "`{rejected}` must not resolve"
        );
    }

    // 用户显式 `@theme` 覆写优先于遗留默认兼容表，且 `--spacing-px` 优先于内置 `1px`。
    let mut custom = DesignSystem::with_theme_overrides(&[
        ("--blur-sm", "9px"),
        ("--drop-shadow-md", "0 9px 9px black"),
        ("--spacing-4", "99px"),
        ("--spacing-px", "2px"),
    ]);
    assert_eq!(
        compiled_decl(&mut custom, "w-[theme(blur.sm)]", "width"),
        "9px"
    );
    assert_eq!(
        compiled_decl(&mut custom, "w-[theme(dropShadow.md)]", "width"),
        "0 9px 9px black"
    );
    assert_eq!(
        compiled_decl(&mut custom, "w-[theme(spacing.4)]", "width"),
        "99px"
    );
    assert_eq!(
        compiled_decl(&mut custom, "w-[theme(width.4)]", "width"),
        "99px"
    );
    assert_eq!(
        compiled_decls(&mut custom, "p-px", "padding"),
        vec!["1px", "var(--spacing-px)"]
    );
}

#[test]
fn matches_tailwind_v4_space_x_and_space_y_zero_folding() {
    let mut ds = DesignSystem::new();
    assert_eq!(
        compiled_decl(&mut ds, "space-x-[0%]", "margin-inline-start"),
        "calc(0% * var(--tw-space-x-reverse))"
    );
    assert_eq!(
        compiled_decl(&mut ds, "space-y-[0%]", "margin-block-start"),
        "calc(0% * var(--tw-space-y-reverse))"
    );
    assert_eq!(
        compiled_decl(&mut ds, "-space-x-[0px]", "margin-inline-start"),
        "calc(calc(0px * -1) * var(--tw-space-x-reverse))"
    );
    assert_eq!(
        compiled_decl(&mut ds, "-space-y-[0]", "margin-block-start"),
        "calc(calc(0 * -1) * var(--tw-space-y-reverse))"
    );
    assert_eq!(
        compiled_decl(&mut ds, "space-x-[--spacing(0)]", "margin-inline-start"),
        "0"
    );
    assert_eq!(
        compiled_decl(&mut ds, "space-x-[--spacing(-0)]", "margin-inline-start"),
        "0"
    );
    assert_eq!(
        compiled_decl(&mut ds, "space-x-[--spacing(0px)]", "margin-inline-start"),
        "calc(0px * var(--tw-space-x-reverse))"
    );
    for zero_raw in [
        "space-x-[0px]",
        "space-x-[-0px]",
        "space-x-[0]",
        "-space-x-0",
    ] {
        assert_eq!(
            compiled_decl(&mut ds, zero_raw, "margin-inline-start"),
            "0",
            "{zero_raw}"
        );
    }

    // 即使主题未定义 `--spacing`，`space-x-[--spacing(0)]` 也在展开前直接折为 `0`。
    let mut empty_theme = DesignSystem::with_theme(&[]);
    assert_eq!(
        compiled_decl(
            &mut empty_theme,
            "space-x-[--spacing(0)]",
            "margin-inline-start"
        ),
        "0"
    );
}

#[test]
fn enforces_supports_pass_order_exact_at_rule_case_var_ident_sizing_px_and_legacy_shapes() {
    let mut ds = DesignSystem::new();

    // 1. `supports-[...]` 必须在主题函数展开前执行包装与运算符规范化：
    // 裸 `theme(...)`/`--spacing(...)` 命中 `/^[\w-]*\s*\(/` 而不被包成 `(prop: var(--tw))`，在 CURRENT 下应被拒。
    for invalid_supports in [
        "supports-[theme(transitionProperty.opacity)]:p-4",
        "supports-[theme(willChange.transform)]:p-4",
        "not-supports-[theme(transitionProperty.opacity)]:p-4",
        "supports-[--spacing(4)]:p-4",
    ] {
        assert!(
            ds.compile_checked(invalid_supports, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{invalid_supports}` must fail CURRENT capability check"
        );
    }

    let mut sup_custom = DesignSystem::with_theme_overrides(&[
        ("--my-prop", "display"),
        ("--my-decl", "display: flex"),
        ("--my-not", "not(display:flex)"),
        ("--my-paren-cond", "(display: grid)"),
        ("--my-a", "foo and(1)"),
    ]);
    for invalid_custom in [
        "supports-[--theme(--my-prop)]:p-4",
        "supports-[--theme(--my-decl)]:p-4",
        "supports-[--theme(--my-not)]:p-4",
    ] {
        assert!(
            sup_custom
                .compile_checked(invalid_custom, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{invalid_custom}` must fail CURRENT capability check"
        );
    }
    let valid_paren = sup_custom
        .compile_checked(
            "supports-[--theme(--my-paren-cond)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("parenthesized theme condition should compile");
    assert!(valid_paren.supports_active(CapabilityMatrix::CURRENT));
    let valid_and_lit = sup_custom
        .compile_checked(
            "supports-[(--x:--theme(--my-a))]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("theme value containing `and(` must not be mutated post-expansion");
    assert!(valid_and_lit.supports_active(CapabilityMatrix::CURRENT));

    // 2. 任意 at-rule 仅在偏移 0 精确小写匹配 `@media`/`@custom-media`/`@container`/`@supports`。
    for literal_missing in [
        "[@MEDIA(width>=--theme(--missing))]:p-4",
        "[/*x*/@media(width>=--theme(--missing))]:p-4",
    ] {
        assert!(
            ds.compile_candidate(literal_missing).is_some(),
            "`{literal_missing}` must remain unexpanded and compile"
        );
    }
    for unexpanded_err in [
        "[@MEDIA(width>=--theme(--breakpoint-md))]:p-4",
        "[@media/*x*/(width>=--theme(--breakpoint-md))]:p-4",
        r"[@\6dedia(width>=--theme(--breakpoint-md))]:p-4",
        "[_@media(width>=--theme(--breakpoint-md))]:p-4",
    ] {
        assert!(
            ds.compile_checked(unexpanded_err, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{unexpanded_err}` must not expand `--theme(...)` and must fail CURRENT"
        );
    }

    // 3. `@media` 布尔 `or` 与大写 CSS 函数经 Tailwind 端到端通过 CURRENT。
    assert!(
        ds.compile_checked(
            "[@media(width>100px)_or_(height>200px)]:flex",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_some()
    );
    for upper_fn in [
        "w-[CALC(1px_+_2px)]",
        "p-[VAR(--spacing)]",
        "text-[RGB(1_2_3)]",
    ] {
        assert!(
            ds.compile_checked(upper_fn, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{upper_fn}` must pass CURRENT with case-insensitive CSS function dispatch"
        );
    }

    // 4. `decode_arbitrary_value` 在 `var()`/`theme()` 遇到非逗号分隔符时退出 `VarIdent`。
    assert_eq!(
        compiled_decl(
            &mut ds,
            "bg-[theme(colors.red.500/_50%)]",
            "background-color"
        ),
        "color-mix(in oklab, oklch(63.7% 0.237 25.331) 50%, transparent)"
    );
    assert!(
        ds.compile_checked("bg-[theme(colors.red.500/_50%)]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[var(--a_b/_c)]", "width"),
        "var(--a_b/ c)"
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[var(--a_b:c_d)]", "width"),
        "var(--a_b:c d)"
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[var(_--a_b_)]", "width"),
        "var(_--a_b_)"
    );

    // 5. 尺寸工具 `*-px` 保留静态 `1px` 声明并在存在 `--<sizing>-px` / `--spacing-px` 时追加覆写声明。
    let mut spacing_px = DesignSystem::with_theme_overrides(&[("--spacing-px", "2px")]);
    for (raw, prop) in [
        ("w-px", "width"),
        ("h-px", "height"),
        ("size-px", "width"),
        ("min-w-px", "min-width"),
        ("max-w-px", "max-width"),
        ("min-h-px", "min-height"),
        ("max-h-px", "max-height"),
        ("basis-px", "flex-basis"),
    ] {
        assert_eq!(
            compiled_decls(&mut spacing_px, raw, prop),
            vec!["1px", "var(--spacing-px)"],
            "{raw}"
        );
    }
    let mut axis_px = DesignSystem::with_theme_overrides(&[
        ("--width-px", "3px"),
        ("--height-px", "4px"),
        ("--spacing-px", "2px"),
    ]);
    assert_eq!(
        compiled_decls(&mut axis_px, "w-px", "width"),
        vec!["1px", "var(--width-px)"]
    );
    assert_eq!(
        compiled_decls(&mut axis_px, "h-px", "height"),
        vec!["1px", "var(--height-px)"]
    );
    assert_eq!(
        compiled_decls(&mut axis_px, "min-h-px", "min-height"),
        vec!["1px", "var(--height-px)"]
    );
    assert_eq!(
        compiled_decls(&mut axis_px, "size-px", "width"),
        vec!["1px", "var(--spacing-px)"]
    );

    // 6. 遗留 `theme()` 根解析、聚合/标量 `/alpha` 形态、数组索引与空主题/空内联值行为。
    for (raw, prop, expected) in [
        ("[--x:theme(width)]", "--x", "0.25rem"),
        ("[--x:theme(width.DEFAULT)]", "--x", "0.25rem"),
        ("[--x:theme(maxWidth)]", "--x", "0.25rem"),
        ("[--x:theme(padding)]", "--x", "0.25rem"),
        ("w-[theme(fontFamily.sans[0])]", "width", "-apple-system"),
        (
            "w-[theme(fontFamily.sans[1])]",
            "width",
            "BlinkMacSystemFont",
        ),
        ("w-[theme(fontFamily.serif[0])]", "width", "ui-serif"),
        ("w-[theme(fontFamily.mono[0])]", "width", "ui-monospace"),
        // 聚合节点（对象根 / 元组 / 数组）不套用 `/alpha`
        ("w-[theme(fontSize.sm/50)]", "width", "0.875rem"),
        ("w-[theme(spacing/50)]", "width", "0.25rem"),
        ("w-[theme(width/50)]", "width", "0.25rem"),
        ("w-[theme(transitionDuration/50)]", "width", "150ms"),
        (
            "w-[theme(dropShadow/50)]",
            "width",
            "0 1px 2px rgb(0 0 0 / 0.1), 0 1px 1px rgb(0 0 0 / 0.06)",
        ),
        (
            "w-[theme(dropShadow.DEFAULT/50)]",
            "width",
            "0 1px 2px rgb(0 0 0 / 0.1)",
        ),
        (
            "w-[theme(dropShadow.md/50)]",
            "width",
            "0 4px 3px rgb(0 0 0 / 0.07)",
        ),
        ("w-[theme(blur/50)]", "width", "8px"),
        ("w-[theme(borderColor/50)]", "width", "currentcolor"),
        ("w-[theme(borderWidth/50)]", "width", "1px"),
        // 标量叶节点套用 `/alpha`
        (
            "w-[theme(fontSize.sm[0]/50)]",
            "width",
            "color-mix(in oklab, 0.875rem 5000%, transparent)",
        ),
        (
            "w-[theme(spacing.DEFAULT/50)]",
            "width",
            "color-mix(in oklab, 0.25rem 5000%, transparent)",
        ),
        (
            "w-[theme(width.DEFAULT/50)]",
            "width",
            "color-mix(in oklab, 0.25rem 5000%, transparent)",
        ),
        (
            "w-[theme(transitionDuration.DEFAULT/50)]",
            "width",
            "color-mix(in oklab, 150ms 5000%, transparent)",
        ),
        (
            "w-[theme(dropShadow.sm/50)]",
            "width",
            "color-mix(in oklab, 0 1px 1px rgb(0 0 0 / 0.05) 5000%, transparent)",
        ),
        (
            "w-[theme(dropShadow.md[0]/50)]",
            "width",
            "color-mix(in oklab, 0 4px 3px rgb(0 0 0 / 0.07) 5000%, transparent)",
        ),
        (
            "w-[theme(fontFamily.sans[0]/50)]",
            "width",
            "color-mix(in oklab, -apple-system 5000%, transparent)",
        ),
        (
            "w-[theme(blur.sm/50)]",
            "width",
            "color-mix(in oklab, 4px 5000%, transparent)",
        ),
        (
            "w-[theme(blur.DEFAULT/50)]",
            "width",
            "color-mix(in oklab, 8px 5000%, transparent)",
        ),
        (
            "w-[theme(borderColor.DEFAULT/50)]",
            "width",
            "color-mix(in oklab, currentcolor 5000%, transparent)",
        ),
        (
            "w-[theme(borderWidth.DEFAULT/50)]",
            "width",
            "color-mix(in oklab, 1px 5000%, transparent)",
        ),
    ] {
        assert_eq!(compiled_decl(&mut ds, raw, prop), expected, "{raw}");
    }
    assert!(
        !compiled_decl(&mut ds, "w-[theme(fontFamily.sans/50)]", "width").starts_with("color-mix(")
    );

    // 空主题下不编造 `--default-transition-*`、`--spacing` 或两层 `--drop-shadow`。
    let mut empty = DesignSystem::with_theme(&[]);
    assert_eq!(
        compiled_decl(&mut empty, "[--x:theme(dropShadow)]", "--x"),
        "0 1px 2px rgb(0 0 0 / 0.1)"
    );
    assert_eq!(
        compiled_decl(
            &mut empty,
            "w-[theme(transitionDuration.DEFAULT,1s)]",
            "width"
        ),
        "1s"
    );
    assert_eq!(
        compiled_decl(
            &mut empty,
            "w-[theme(transitionTimingFunction.DEFAULT,linear)]",
            "width"
        ),
        "linear"
    );
    for empty_none in [
        "[--x:theme(width)]",
        "[--x:theme(width.DEFAULT)]",
        "w-[theme(transitionDuration.DEFAULT)]",
        "w-[theme(transitionTimingFunction.DEFAULT)]",
    ] {
        assert!(
            empty.compile_candidate(empty_none).is_none(),
            "{empty_none}"
        );
    }

    // 空内联 `--theme()` 视为未解析（触发回退或失败）；非内联空变量保持 `var(--x)`；子属性与覆写生效。
    let mut custom = DesignSystem::with_theme_overrides(&[
        ("--x", ""),
        ("--drop-shadow", ""),
        ("--text-sm", "1.5rem"),
        ("--text-sm--letter-spacing", "0.1em"),
        ("--text-sm--font-weight", "600"),
        ("--font-sans", "Inter"),
    ]);
    assert_eq!(
        compiled_decl(&mut custom, "[--y:--theme(--x_inline,red)]", "--y"),
        "red"
    );
    assert!(
        custom
            .compile_candidate("[--y:--theme(--x_inline)]")
            .is_none()
    );
    assert_eq!(
        compiled_decl(&mut custom, "[--y:--theme(--x/50%_inline,blue)]", "--y"),
        "blue"
    );
    assert_eq!(
        compiled_decl(&mut custom, "[--y:--theme(--x,red)]", "--y"),
        "var(--x, red)"
    );
    assert_eq!(
        compiled_decl(&mut custom, "[--y:--theme(--x)]", "--y"),
        "var(--x)"
    );
    assert!(
        custom
            .compile_candidate("[--x:theme(dropShadow)]")
            .is_none()
    );
    assert_eq!(
        compiled_decl(
            &mut custom,
            "w-[theme(fontSize.sm.1.letterSpacing)]",
            "width"
        ),
        "0.1em"
    );
    assert_eq!(
        compiled_decl(&mut custom, "w-[theme(fontSize.sm.1.fontWeight)]", "width"),
        "600"
    );
    assert_eq!(
        compiled_decl(&mut custom, "w-[theme(fontSize.sm/50)]", "width"),
        "1.5rem"
    );
    assert_eq!(
        compiled_decl(&mut custom, "w-[theme(fontFamily.sans/50)]", "width"),
        "color-mix(in oklab, Inter 5000%, transparent)"
    );
    assert_eq!(
        compiled_decl(&mut custom, "w-[theme(fontFamily.sans[0])]", "width"),
        "-apple-system"
    );

    // 7. `unquote_theme_path` 面对尾随多字节 UTF-8 或未闭合引号不 panic 且按 Tailwind 4.3.5 回退/返回 None。
    for no_panic_none in [
        "w-[theme('a'é)]",
        "w-[theme('a'中)]",
        "w-[theme(\"a\"ü)]",
        "w-[theme('colors.red.500'x)]",
        "[--x:theme('a'中)]",
        "[@media(width>=theme('a'中))]:p-4",
    ] {
        assert!(
            ds.compile_candidate(no_panic_none).is_none(),
            "`{no_panic_none}` must return None without panicking"
        );
    }
    assert_eq!(
        compiled_decl(&mut ds, "w-[theme('a'é,red)]", "width"),
        "red"
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[theme(\"a\"中,red)]", "width"),
        "red"
    );

    // 8. 标量 `--text-<key>`（无 `--text-<key>--*` 子属性）覆盖 `fontSize.<key>` 后不得再按元组索引 `.0`/`.1.*`。
    let mut scalar_text = DesignSystem::with_theme_overrides(&[("--text-foo", "3rem")]);
    assert_eq!(
        compiled_decl(&mut scalar_text, "w-[theme(fontSize.foo)]", "width"),
        "3rem"
    );
    for none_scalar in [
        "w-[theme(fontSize.foo[0])]",
        "w-[theme(fontSize.foo.0)]",
        "w-[theme(fontSize.foo.1.lineHeight)]",
    ] {
        assert!(
            scalar_text.compile_candidate(none_scalar).is_none(),
            "{none_scalar}"
        );
    }
    let mut empty_scalar_sm = DesignSystem::with_theme(&[("--text-sm", "1.5rem")]);
    assert_eq!(
        compiled_decl(&mut empty_scalar_sm, "w-[theme(fontSize.sm)]", "width"),
        "1.5rem"
    );
    assert_eq!(
        compiled_decl(&mut empty_scalar_sm, "w-[theme(fontSize.sm/50)]", "width"),
        "color-mix(in oklab, 1.5rem 5000%, transparent)"
    );
    assert_eq!(
        compiled_decl(&mut empty_scalar_sm, "w-[theme(fontSize.base[0])]", "width"),
        "1rem"
    );
    for none_sm in [
        "w-[theme(fontSize.sm[0])]",
        "w-[theme(fontSize.sm.0)]",
        "w-[theme(fontSize.sm.1.lineHeight)]",
    ] {
        assert!(
            empty_scalar_sm.compile_candidate(none_sm).is_none(),
            "{none_sm}"
        );
    }
    let mut empty_sub_sm = DesignSystem::with_theme(&[
        ("--text-sm", "1.5rem"),
        ("--text-sm--letter-spacing", "0.1em"),
    ]);
    assert_eq!(
        compiled_decl(&mut empty_sub_sm, "w-[theme(fontSize.sm[0])]", "width"),
        "1.5rem"
    );
    assert_eq!(
        compiled_decl(
            &mut empty_sub_sm,
            "w-[theme(fontSize.sm.1.letterSpacing)]",
            "width"
        ),
        "0.1em"
    );
    assert!(
        empty_sub_sm
            .compile_candidate("w-[theme(fontSize.sm.1.lineHeight)]")
            .is_none()
    );
}

#[test]
fn theme_fn_and_var_fallbacks_match_tailwind_value_ast_on_cr_comments_and_whitespace() {
    let mut ds = DesignSystem::new();

    // 裸 `\r` 不是 `Y()` 分隔符，不触发主题函数展开。
    assert_eq!(
        compiled_decl(&mut ds, "w-[10px\r--spacing(4)]", "width"),
        "10px\r--spacing(4)"
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[10px\r--theme(--missing)]", "width"),
        "10px\r--theme(--missing)"
    );
    let media_cr = ds
        .compile_candidate("[@media(width>=\r--theme(--breakpoint-md))]:p-4")
        .expect("bare CR before --theme inside @media must stay literal");
    assert!(matches!(
        media_cr.candidate().variants.as_slice(),
        [crate::order::Variant::Arbitrary { selector, .. }]
            if selector == "@media(width>=\r--theme(--breakpoint-md))"
    ));

    // `Y()` 不剥离 CSS 注释，注释内的主题函数按 Tailwind `yi()` 照常展开或报缺。
    assert_eq!(
        compiled_decl(&mut ds, "w-[/*_--spacing(4)_*/10px]", "width"),
        "/* calc(var(--spacing) * 4) */10px"
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[/*(--spacing(4))*/10px]", "width"),
        "/*(calc(var(--spacing) * 4))*/10px"
    );
    assert!(
        ds.compile_candidate("w-[/*_--theme(--missing)_*/10px]")
            .is_none()
    );
    assert!(
        ds.compile_candidate("[@supports(color:red)_/*_--theme(--missing)_*/]:p-4")
            .is_none()
    );

    // `inject_var_fallbacks` 与 Tailwind `Sl()` 1:1 对齐。
    assert_eq!(
        inject_var_fallbacks("var(--y) /* var(--z) */", "10px").as_deref(),
        Some("var(--y, 10px) /* var(--z, 10px) */")
    );
    assert_eq!(
        inject_var_fallbacks("var(--a)\rvar(--b)", "10px").as_deref(),
        Some("var(--a, 10px)\rvar(--b)")
    );
    assert_eq!(
        inject_var_fallbacks("var(--x )", "10px").as_deref(),
        Some("var(--x )")
    );
    assert_eq!(
        inject_var_fallbacks("var(--x, initial )", "10px").as_deref(),
        Some("var(--x, initial )")
    );
    assert_eq!(
        inject_var_fallbacks("var(--a, var(--b, initial))", "10px").as_deref(),
        Some("var(--a, var(--b, 10px))")
    );
}

#[test]
fn variant_at_rule_qe_trim_not_before_theme_and_container_modifiers() {
    let mut ds = DesignSystem::with_theme_overrides(&[
        ("--mq", "(width >= 1px)"),
        ("--sq", "(display: flex)"),
        ("--cq", "(width >= 1px)"),
        ("--name", "card"),
        ("--bp-ok", "48rem"),
        ("--cq-ok", "28rem"),
        ("--breakpoint-fn-th", "--theme(--bp-ok)"),
        ("--container-fn-th", "--theme(--cq-ok)"),
        ("--breakpoint-miss", "--theme(--missing)"),
    ]);

    // 1. `Qe()` 先对前奏执行 ECMA-262 `trim_js`，再执行 `Me()` 主题展开。
    for missing_qe in [
        "[@media_\u{00A0}--theme(--missing)]:p-4",
        "[@media_\u{FEFF}--theme(--missing)]:p-4",
        "[@media_\r--theme(--missing)]:p-4",
        "[@media_\x0C--theme(--missing)]:p-4",
        "not-[@media_\u{00A0}--theme(--missing)]:p-4",
        "[@custom-media_--foo_--theme(--missing)]:p-4",
        "miss:p-4",
        "min-miss:p-4",
        "@md/[--theme(--missing)]:p-4",
        "@[30rem]/[--theme(--missing)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(missing_qe).is_none(),
            "`{missing_qe:?}` must fail compilation"
        );
        assert!(
            ds.compile_checked(missing_qe, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_none(),
            "`{missing_qe:?}` must return Ok(None)"
        );
    }

    for ok_at in [
        "[@media_\u{00A0}--theme(--mq)]:p-4",
        "[@media_\r--theme(--mq)]:p-4",
        "[@media_\x0C--theme(--mq)]:p-4",
        "[@media\u{00A0}(--theme(--mq))]:p-4",
        "[@supports_\r--theme(--sq)]:p-4",
        "[@container_\x0C--theme(--cq)]:p-4",
        "fn-th:p-4",
        "min-fn-th:p-4",
        "not-fn-th:p-4",
        "@fn-th:p-4",
        "not-@fn-th:p-4",
        "@md/[--theme(--missing,_card)]:p-4",
        "@[30rem]/[--theme(--missing,_card)]:p-4",
        "not-not-@md/[--theme(--missing,_card)]:p-4",
    ] {
        let compiled = ds
            .compile_checked(ok_at, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{ok_at:?}` should pass CURRENT, got {e:?}"))
            .unwrap_or_else(|| panic!("`{ok_at:?}` should compile"));
        assert!(!compiled.is_empty(), "`{ok_at:?}` must stay active");
    }

    // `Qe()` 拆分点不在 NBSP，且 `Me()` 仅精确小写匹配 `@media`；保留原样并在 CURRENT 报错。
    for literal_err in [
        "[@media\u{00A0}--theme(--mq)]:p-4",
        "[@MEDIA_--theme(--missing)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(literal_err).is_some(),
            "`{literal_err:?}` compiles without Me() expansion"
        );
        assert!(
            ds.compile_checked(literal_err, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{literal_err:?}` must fail CURRENT validation"
        );
    }

    // 2. `not` 严格早于 `Me()` 展开：双 `not` 与错误 `not card` 均被 CURRENT 闭默认拒绝。
    for bad_post_not in [
        "not-supports-[--theme(--missing,_not_(display:flex))]:p-4",
        "not-supports-[--theme(--missing,_not_(display:flex)_and_(color:red))]:p-4",
        "not-[@media_--theme(--missing,_not_(width>=1px))]:p-4",
        "not-[@container_--theme(--missing,_card_(width>=1px))]:p-4",
        "not-[@container_--theme(--missing,_not_(width>=1px))]:p-4",
        "not-[@container_--theme(--name)_(width>=1px)]:p-4",
        "not-@md/[--theme(--missing,_card)]:p-4",
        "not-@md/[--theme(--name)]:p-4",
        "not-@md/[\u{00A0}--theme(--missing)]:p-4",
        "@md/[\u{00A0}--theme(--missing)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(bad_post_not).is_some(),
            "`{bad_post_not:?}` compiles in Tailwind"
        );
        assert!(
            ds.compile_checked(bad_post_not, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{bad_post_not:?}` must fail CURRENT post-not validation"
        );
    }

    // `not-not-supports-[--theme(--missing, not (display:flex))]` -> `@supports not (display:flex)`，静态裁剪为空。
    let pruned_double_not = ds
        .compile_checked(
            "not-not-supports-[--theme(--missing,_not_(display:flex))]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("double-negated supports should compile");
    assert!(pruned_double_not.is_empty());

    // 合法的 `not` + 主题展开组合保持活动。
    for active_post_not in [
        "not-supports-[not_--theme(--missing,_(display:flex))]:p-4",
        "not-supports-[not(--theme(--missing,_display:flex))]:p-4",
        "not-not-[@media_--theme(--missing,_not_(width>=1px))]:p-4",
        "not-not-[@container_--theme(--name)_(width>=1px)]:p-4",
        "not-[@container_card_(--theme(--missing,_width>=1px))]:p-4",
        "not-[@container_card_--theme(--missing,_(width>=1px))]:p-4",
    ] {
        let compiled = ds
            .compile_checked(active_post_not, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{active_post_not}` should pass CURRENT, got {e:?}"))
            .unwrap_or_else(|| panic!("`{active_post_not}` should compile"));
        assert!(!compiled.is_empty(), "`{active_post_not}` must stay active");
    }

    // 选择器变体永不进入 `Me()`，保留字面 `--theme(--missing)`。
    for literal_selector in [
        "data-[x=--theme(--missing)]:p-4",
        "aria-[x=--theme(--missing)]:p-4",
        "nth-[--theme(--missing)]:p-4",
        "group-hover/[--theme(--missing)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(literal_selector).is_some(),
            "`{literal_selector}` selector variant must not expand theme functions"
        );
    }
}

#[test]
fn theme_fn_single_pass_replace_empty_var_and_dos_bounds() {
    let mut ds = DesignSystem::with_theme_overrides(&[
        ("--v-empty", "var()"),
        ("--v-nested", "var(--a, var())"),
        ("--v-ws", "var( )"),
        ("--x", "0 2px ) red"),
        ("--crlf", "0 2px\r\nred"),
        ("--my-sp", "--spacing"),
        ("--bad-inj", "40rem) and (height >= 10px"),
        ("--u1", "--spacing(4 "),
        ("--u4", "var(--a"),
        ("--cycle", "--theme(--cycle inline)"),
        ("--b0", "--theme(--b1 inline) --theme(--b1 inline)"),
        ("--b1", "--theme(--b2 inline) --theme(--b2 inline)"),
        ("--b2", "--theme(--b3 inline) --theme(--b3 inline)"),
        ("--b3", "--theme(--b4 inline) --theme(--b4 inline)"),
        ("--b4", "--theme(--b5 inline) --theme(--b5 inline)"),
        ("--b5", "--theme(--b6 inline) --theme(--b6 inline)"),
        ("--b6", "--theme(--b7 inline) --theme(--b7 inline)"),
        ("--b7", "--theme(--b8 inline) --theme(--b8 inline)"),
        ("--b8", "--theme(--b9 inline) --theme(--b9 inline)"),
        ("--b9", "--theme(--b10 inline) --theme(--b10 inline)"),
        ("--b10", "--theme(--b11 inline) --theme(--b11 inline)"),
        ("--b11", "1px"),
    ]);

    // 1. `Sl()` 对空 `var()` / 嵌套 `var()` / 未闭合 `var(--a` 返回 None，无回退或 `var( )` 保留原语义。
    assert!(
        ds.compile_candidate("w-[--theme(--v-empty_inline,10px)]")
            .is_none()
    );
    assert!(
        ds.compile_candidate("w-[--theme(--v-nested_inline,10px)]")
            .is_none()
    );
    assert!(
        ds.compile_candidate("w-[--theme(--u4_inline,10px)]")
            .is_none()
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[--theme(--v-empty_inline)]", "width"),
        "var()"
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[--theme(--v-ws_inline,10px)]", "width"),
        "var( , 10px)"
    );
    assert_eq!(
        compiled_decl(&mut ds, "[--y:--theme(--u4_inline)]", "--y"),
        "var()--a"
    );
    assert_eq!(
        compiled_decl(&mut ds, "[--y:--theme(--u1_inline)]", "--y"),
        "calc(var(--spacing) * 4)"
    );

    // 2. `yi()` 单遍 `V.Replace(Y(l))`：剔除未配对 `)`、规范化 CRLF、不跨兄弟合并、外层优先前序展开。
    assert_eq!(
        compiled_decl(&mut ds, "[--y:--theme(--x_inline)]", "--y"),
        "0 2px  red"
    );
    assert_eq!(
        compiled_decl(&mut ds, "[--y:--theme(--crlf_inline)]", "--y"),
        "0 2px\nred"
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[theme(--my-sp)(4)]", "width"),
        "--spacing(4)"
    );
    assert_eq!(
        compiled_decl(
            &mut ds,
            "w-[--alpha(--theme(--color-red-500)/50%)]",
            "width"
        ),
        "color-mix(in oklab, var(--color-red-500) 50%, transparent)"
    );
    assert_eq!(
        compiled_decl(&mut ds, "w-[--spacing(--theme(--missing,_0))]", "width"),
        "calc(var(--spacing) * 0)"
    );

    // 3. `Y(l)` 阻止右括号逃逸注入，最终畸形 `@media` 前奏被 CURRENT 拒绝。
    assert!(
        ds.compile_candidate("min-[--theme(--bad-inj)]:p-4")
            .is_some()
    );
    assert!(
        ds.compile_checked("min-[--theme(--bad-inj)]:p-4", CapabilityMatrix::CURRENT)
            .is_err()
    );

    // 4. 自引用环与指数扇出均在有界步数内安全返回 `None`。
    assert!(
        ds.compile_candidate("w-[--theme(--cycle_inline)]")
            .is_none()
    );
    assert!(ds.compile_candidate("w-[--theme(--b0_inline)]").is_none());
}
