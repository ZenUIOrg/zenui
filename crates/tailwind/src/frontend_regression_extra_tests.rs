//! Tailwind 前端能力门禁、实用类展开与回归测试（补充集）。

use zenui_style::cascade::{CapabilityMatrix, CapabilityStatus};

use crate::order::AstNode;
use crate::utility::DesignSystem;

#[test]
fn grid_container_injection_shadows_gradients_and_supports_regressions() {
    let mut ds = DesignSystem::new();
    let decl_val = |ds: &mut DesignSystem, cls: &str, prop: &str| -> String {
        let compiled = ds
            .compile_candidate(cls)
            .unwrap_or_else(|| panic!("expected `{cls}` to compile"));
        fn find_decl(nodes: &[AstNode], prop: &str) -> Option<String> {
            let mut found = None;
            for node in nodes {
                match node {
                    AstNode::Declaration {
                        property,
                        value: Some(v),
                        ..
                    } if property == prop => found = Some(v.clone()),
                    AstNode::Rule { nodes, .. }
                    | AstNode::AtRule { nodes, .. }
                    | AstNode::AtRoot { nodes } => {
                        if let Some(v) = find_decl(nodes, prop) {
                            found = Some(v);
                        }
                    }
                    _ => {}
                }
            }
            found
        }
        compiled
            .emissions()
            .iter()
            .rev()
            .find_map(|em| find_decl(&em.nodes, prop))
            .unwrap_or_else(|| panic!("missing `{prop}` in `{cls}`: {:?}", compiled.emissions()))
    };

    // 1. S01 放行 `col-span-full`、`row-span-full`、`col-start-*`、颜色同名 `@container/<name>` 与新增规范 S01 工具。
    for ok_cls in [
        "col-span-full",
        "row-span-full",
        "col-start-1",
        "col-end-3",
        "col-start-auto",
        "col-start-[2]",
        "row-start-1",
        "row-end-3",
        "@container/field",
        "@container/canvas",
        "@container/mark",
        "@container/red",
        "outline-offset-[2px]",
        "tracking-[0.2em]",
        "cursor-col-resize",
        "cursor-row-resize",
        "object-center",
        "object-left-top",
        "flex-2",
        "flex-[2_2_0%]",
    ] {
        let res = ds
            .compile_checked(ok_cls, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("expected CURRENT to accept `{ok_cls}`: {e}"));
        assert!(res.is_some(), "expected `{ok_cls}` to compile");
    }

    // 2. S02/S03/S04/S05 延后能力与受限选择器门禁（`divide-red-500`、任意滤镜/skew、`box-content`、`pointer-events-none`）。
    for ok_s02 in ["box-content", "box-border", "flex-[2_2_100px]"] {
        assert!(
            ds.compile_checked(ok_s02, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_s02}` should pass CURRENT in S02"
        );
    }
    for ok_s03 in [
        "skew-x-[10deg]",
        "skew-y-[10deg]",
        "skew-[10deg]",
        "border-t",
        "border-x",
        "bg-none",
        "divide-x",
    ] {
        assert!(
            ds.compile_checked(ok_s03, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_s03}` should pass CURRENT in S03: {e}"))
                .is_some(),
            "`{ok_s03}` should pass CURRENT in S03"
        );
    }
    for ok_s04 in [
        "isolate",
        "isolation-auto",
        "pointer-events-none",
        "pointer-events-auto",
        "select-none",
        "select-text",
        "select-all",
        "select-auto",
        "sr-only",
        "not-sr-only",
        "[clip-path:circle(50%)]",
        "[clip-path:inset(10px_round_8px)]",
    ] {
        assert!(
            ds.compile_checked(ok_s04, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_s04}` should pass CURRENT in S04: {e}"))
                .is_some(),
            "`{ok_s04}` should pass CURRENT in S04"
        );
    }
    for bad_s04 in [
        "[pointer-events:visiblePainted]",
        "[clip-path:url(#clip)]",
        "[clip-path:fill-box]",
        "[user-select:contain]",
    ] {
        assert!(
            ds.compile_checked(bad_s04, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{bad_s04}` must fail closed under CURRENT in S04"
        );
    }
    for cls in [
        "blur-[4px]",
        "brightness-[150%]",
        "contrast-[125%]",
        "saturate-[150%]",
        "hue-rotate-[30deg]",
        "drop-shadow-[0_4px_8px_rgba(0,0,0,0.25)]",
        "mix-blend-multiply",
        "bg-blend-screen",
    ] {
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("expected CURRENT to accept `{cls}` in S05: {e}"))
                .is_some()
        );
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some()
        );
    }
    assert!(
        ds.compile_checked("divide-red-500", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );

    // 3. 括号逃逸注入被拒绝（`min-[...]`、`@[...]`、`@md/[...]`）：未配对分隔符在候选解析阶段
    //    直接拒绝（`Ok(None)`），配对但非法的容器名在能力门禁阶段拒绝（`Err(Unsupported)`），绝不允许返回 `Ok(Some(_))`。
    let injected_err = "@md/[card_(width>=1px)_and]:p-4";
    let err = ds
        .compile_checked(injected_err, CapabilityMatrix::CURRENT)
        .expect_err(&format!(
            "expected injection `{injected_err}` to be rejected"
        ));
    assert!(
        matches!(err.status, CapabilityStatus::Unsupported { .. }),
        "`{injected_err}` should be Unsupported, got {:?}",
        err.status
    );
    for injected_unbalanced in [
        "min-[40rem),_screen]:p-4",
        "min-[40rem)_and_screen]:p-4",
        "@[30rem)_or_(width>=1px)]:p-4",
        "min-[40rem)_and_(prefers-color-scheme:dark]:p-4",
        "min-[40rem),_(width>=1px]:p-4",
    ] {
        assert!(
            ds.compile_checked(injected_unbalanced, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_none(),
            "unbalanced injection `{injected_unbalanced}` must return Ok(None) in CURRENT"
        );
        assert!(
            ds.compile_checked(injected_unbalanced, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_none(),
            "unbalanced injection `{injected_unbalanced}` must return Ok(None) in FULL_CASCADE"
        );
    }

    // 4. 含 `calc()` / `var()` 长度或颜色前置的任意 shadow 不被误判为颜色。
    assert_eq!(
        decl_val(&mut ds, "shadow-[0_calc(2px+2px)_4px_#000]", "--tw-shadow"),
        "0 calc(2px + 2px) 4px var(--tw-shadow-color, #000)"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "shadow-[calc(1px+1px)_2px_4px_#000]",
            "--tw-shadow"
        ),
        "calc(1px + 1px) 2px 4px var(--tw-shadow-color, #000)"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "inset-shadow-[0_calc(2px+2px)_4px_#000]",
            "--tw-inset-shadow"
        ),
        "inset 0 calc(2px + 2px) 4px var(--tw-inset-shadow-color, #000)"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "text-shadow-[0_calc(2px+2px)_4px_#000]",
            "text-shadow"
        ),
        "0 calc(2px + 2px) 4px var(--tw-text-shadow-color, #000)"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-[0_var(--y)_4px_#000]", "--tw-shadow"),
        "0 var(--y) 4px var(--tw-shadow-color, #000)"
    );

    // 5. `bg-linear-*` 插值空间修饰符、角度与非法修饰符拒绝；`font-*` 拒绝任何 `/modifier`。
    assert_eq!(
        decl_val(&mut ds, "bg-linear-to-r/oklch", "--tw-gradient-position"),
        "to right in oklch"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-linear-to-r/srgb", "--tw-gradient-position"),
        "to right in srgb"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-linear-to-r/longer", "--tw-gradient-position"),
        "to right in oklch longer hue"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "bg-linear-to-r/[in_hsl_longer_hue]",
            "--tw-gradient-position"
        ),
        "to right in hsl longer hue"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-linear-45", "--tw-gradient-position"),
        "45deg in oklab"
    );
    assert_eq!(
        decl_val(&mut ds, "-bg-linear-45", "--tw-gradient-position"),
        "calc(45deg * -1) in oklab"
    );
    for invalid_cls in [
        "bg-linear-[90deg]/oklab",
        "bg-linear-[90deg,red,blue]/bogus",
        "font-sans/foo",
        "font-bold/50",
        "font-[700]/6",
    ] {
        assert!(
            ds.compile_candidate(invalid_cls).is_none(),
            "`{invalid_cls}` must be rejected (compile to None)"
        );
    }
    // Tailwind 4.3.5 在语法层按原样展开任意/未知插值与溢出透明度，由 zenui-css / CURRENT 门禁拦截。
    assert_eq!(
        decl_val(&mut ds, "bg-linear-to-r/bogus", "--tw-gradient-position"),
        "to right in bogus"
    );
    assert!(
        ds.compile_checked("bg-linear-to-r/bogus", CapabilityMatrix::CURRENT)
            .is_err()
    );
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[1e308]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) Infinity%, transparent)"
    );
    let inf_err = ds
        .compile_checked("bg-red-500/[1e308]", CapabilityMatrix::CURRENT)
        .expect_err("`bg-red-500/[1e308]` must fail CURRENT capability gate");
    assert!(matches!(
        inf_err.status,
        CapabilityStatus::Unsupported { .. }
    ));

    // 6. `space-x-0` / `space-y-0` 零值优化与 `before:[--foo:1]` 排序键隔离。
    assert_eq!(decl_val(&mut ds, "space-x-0", "margin-inline-start"), "0");
    assert_eq!(decl_val(&mut ds, "space-x-0", "margin-inline-end"), "0");
    assert_eq!(
        decl_val(&mut ds, "space-x-[0px]", "margin-inline-start"),
        "0"
    );
    assert_eq!(decl_val(&mut ds, "space-x-[-0]", "margin-inline-end"), "0");
    assert_eq!(decl_val(&mut ds, "space-y-0", "margin-block-start"), "0");
    assert_eq!(
        decl_val(&mut ds, "space-x-reverse", "--tw-space-x-reverse"),
        "1"
    );
    assert_eq!(
        decl_val(&mut ds, "divide-y-2", "border-top-width"),
        "calc(2px * var(--tw-divide-y-reverse))"
    );
    assert_eq!(
        decl_val(&mut ds, "divide-y-2", "border-bottom-width"),
        "calc(2px * calc(1 - var(--tw-divide-y-reverse)))"
    );
    assert_eq!(
        ds.get_class_order(&["before:[--foo:1]", "before:content-['x']"]),
        vec![
            ("before:[--foo:1]".to_owned(), Some(1)),
            ("before:content-['x']".to_owned(), Some(0)),
        ]
    );
    assert_eq!(
        ds.get_class_order(&["before:p-4", "before:content-['x']"]),
        vec![
            ("before:p-4".to_owned(), Some(0)),
            ("before:content-['x']".to_owned(), Some(1)),
        ]
    );

    // 7. 透明度修饰符全精度且无 `1e-9` epsilon 短路。
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[0.123456789]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) 12.3456789%, transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[0.9999999999]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) 99.99999998999999%, transparent)"
    );

    // 8. `@supports` 静态求值与裁剪（真分支校验主体，假分支静态置空）。
    let active_sup = ds
        .compile_checked("supports-[display:grid]:p-4", CapabilityMatrix::CURRENT)
        .unwrap()
        .unwrap();
    assert!(active_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(!active_sup.is_empty());

    let escaped_sel_sup = ds
        .compile_checked(
            r"supports-[selector(.sm\:flex)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(escaped_sel_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(!escaped_sel_sup.is_empty());

    let false_sup = ds
        .compile_checked("supports-[display:bogus]:p-4", CapabilityMatrix::CURRENT)
        .unwrap()
        .unwrap();
    assert!(!false_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(false_sup.is_empty());

    let guarded_unsupported = ds
        .compile_checked(
            "supports-[perspective:400px]:border-spacing-2",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(!guarded_unsupported.supports_active(CapabilityMatrix::CURRENT));
    assert!(guarded_unsupported.is_empty());

    assert!(matches!(
        ds.compile_checked(
            "supports-[display:grid]:border-spacing-2",
            CapabilityMatrix::CURRENT
        )
        .unwrap_err()
        .status,
        CapabilityStatus::Unsupported { .. }
    ));

    let active_contain_sup = ds
        .compile_checked(
            "supports-[will-change:transform]:contain-layout",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(active_contain_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(!active_contain_sup.is_empty());

    let active_backdrop_sup = ds
        .compile_checked(
            "supports-[backdrop-filter:blur(8px)]:backdrop-blur-md",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(active_backdrop_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(!active_backdrop_sup.is_empty());

    // 9. `container` 工具跟随主题自定义断点动态展开。
    let mut custom_bp_ds = DesignSystem::with_theme_overrides(&[("--breakpoint-xs", "20rem")]);
    let container_compiled = custom_bp_ds.compile_candidate("container").unwrap();
    let media_params: Vec<&str> = container_compiled
        .all_nodes()
        .filter_map(|n| match n {
            AstNode::AtRule { params, .. } => Some(params.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(media_params[0], "(width >= 20rem)");
    assert_eq!(media_params.len(), 6);
}

#[test]
fn utf8_opacity_supports_and_s01_utility_regressions() {
    let mut ds = DesignSystem::new();
    let decl_val = |ds: &mut DesignSystem, cls: &str, prop: &str| -> String {
        let compiled = ds
            .compile_candidate(cls)
            .unwrap_or_else(|| panic!("`{cls}` failed to compile"));
        compiled
            .all_nodes()
            .find_map(|n| match n {
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } if property == prop => Some(v.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{cls}` missing `{prop}` in {:?}", compiled.emissions()))
    };

    // 1. 多字节 UTF-8 在 `shadow-[...]` 中不再于 `is_shadow_var` 触发字节切片 panic。
    let utf8_shadow = ds.compile_candidate("shadow-[0_0_aéé]").unwrap();
    assert!(!utf8_shadow.is_empty());

    // 2. 非法负值/修饰符/复合变体按 Tailwind 4.3.5 在编译期返回 `None`；
    //    任意透明度修饰符按上游 `ie()` 忠实展开，再由 `CURRENT` 能力矩阵拒绝非法 CSS 值。
    for bad in [
        "-bg-linear-[red]",
        "flex-2/bogus",
        "grow-0.5",
        "shrink-0.5",
        "group-supports-[display:flex]:p-4",
        "peer-supports-[display:flex]:p-4",
        "has-supports-[display:flex]:p-4",
        "in-supports-[display:flex]:p-4",
        "group-[@supports(display:flex)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(bad).is_none(),
            "`{bad}` must return None"
        );
    }
    for rejected_in_current in [
        "bg-red-500/[foo]",
        "bg-red-500/[foo%]",
        "bg-red-500/[-50%]",
        "bg-red-500/[150%]",
        "shadow-sm/[foo]",
        "bg-linear-to-r/none",
    ] {
        assert!(
            ds.compile_candidate(rejected_in_current).is_some(),
            "`{rejected_in_current}` compiles in Tailwind 4.3.5 FullCascade"
        );
        assert!(
            ds.compile_checked(rejected_in_current, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{rejected_in_current}` must fail CURRENT gate"
        );
    }
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[-0]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) 0%, transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[-0%]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) -0%, transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[var(--a)]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) var(--a), transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[calc(50%+10%)]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) calc(50% + 10%), transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "-bg-linear-[45deg]", "--tw-gradient-position"),
        "calc(45deg * -1)"
    );

    // 3. 阴影 `/100`、`/[100%]`、`/[1]` 与 Tailwind 4.3.5 逐项对齐（`[1]` 保留原始 `--tw-shadow-alpha: 1`）。
    for (cls, alpha_prop, expected_alpha, shadow_prop) in [
        ("shadow-sm/100", "--tw-shadow-alpha", "100%", "--tw-shadow"),
        (
            "shadow-sm/[100%]",
            "--tw-shadow-alpha",
            "100%",
            "--tw-shadow",
        ),
        ("shadow-sm/[1]", "--tw-shadow-alpha", "1", "--tw-shadow"),
        (
            "inset-shadow-sm/100",
            "--tw-inset-shadow-alpha",
            "100%",
            "--tw-inset-shadow",
        ),
        (
            "text-shadow-sm/100",
            "--tw-text-shadow-alpha",
            "100%",
            "text-shadow",
        ),
    ] {
        assert_eq!(decl_val(&mut ds, cls, alpha_prop), expected_alpha);
        assert!(
            decl_val(&mut ds, cls, shadow_prop).contains("/ 100%)"),
            "`{cls}` should embed `/ 100%)` fallback alpha"
        );
    }

    // 4. `not-supports-*`、`not-[@supports(...)]` 与混合大小写 `[@Supports(...)]` 正确取反和静态裁剪。
    let not_sup_active = ds
        .compile_checked(
            "not-supports-[perspective:400px]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(not_sup_active.supports_active(CapabilityMatrix::CURRENT));
    assert!(!not_sup_active.is_empty());

    assert!(matches!(
        ds.compile_checked(
            "not-supports-[perspective:400px]:border-spacing-2",
            CapabilityMatrix::CURRENT,
        )
        .unwrap_err()
        .status,
        CapabilityStatus::Unsupported { .. }
    ));

    let not_sup_pruned = ds
        .compile_checked(
            "not-supports-[display:grid]:border-spacing-2",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(!not_sup_pruned.supports_active(CapabilityMatrix::CURRENT));
    assert!(not_sup_pruned.is_empty());

    let not_arb_sup_active = ds
        .compile_checked(
            "not-[@supports(perspective:400px)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(not_arb_sup_active.supports_active(CapabilityMatrix::CURRENT));
    assert!(!not_arb_sup_active.is_empty());

    let mixed_case_pruned = ds
        .compile_checked("[@Supports(display:bogus)]:p-4", CapabilityMatrix::CURRENT)
        .unwrap()
        .unwrap();
    assert!(!mixed_case_pruned.supports_active(CapabilityMatrix::CURRENT));
    assert!(mixed_case_pruned.is_empty());

    // 5. 不变量 8：动态变体修饰的 `@container` / `container-type` 在 CURRENT 下被拒绝；无条件与 `container-name` 放行。
    for bad_ct in [
        "md:@container",
        "hover:@container",
        "data-[open]:@container/card",
        "@md:@container",
        "hover:[container:card/inline-size]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_ct, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_ct}` must be rejected by ADR-0075 invariant 8"
        );
    }
    assert!(
        ds.compile_checked("md:[container-name:wide]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    assert!(
        ds.compile_checked(
            "supports-[display:flex]:@container/card",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_some()
    );

    // `@media` / `@container` 任意变体拒绝 `var()`（`min-[var(...)]`/`@[var(...)]` 按 Tailwind 4.3.5 归 `None`）与保留容器名 `default`。
    for none_q in ["min-[var(--bp)]:p-4", "@[var(--bp)]:p-4"] {
        assert!(ds.compile_candidate(none_q).is_none());
    }
    for bad_q in ["[@media(width>=var(--bp))]:p-4", "@md/default:p-4"] {
        assert!(
            ds.compile_checked(bad_q, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{bad_q}` must fail CURRENT capability check"
        );
    }

    // 6. 补齐 S01 常用工具与 `flex-1/2`、`truncate`。
    assert_eq!(decl_val(&mut ds, "flex-1/2", "flex"), "calc(1/2 * 100%)");
    assert_eq!(decl_val(&mut ds, "translate-none", "translate"), "none");
    assert_eq!(
        decl_val(&mut ds, "translate-full", "--tw-translate-x"),
        "100%"
    );
    assert_eq!(
        decl_val(&mut ds, "translate-4", "--tw-translate-y"),
        "calc(var(--spacing) * 4)"
    );
    assert_eq!(
        decl_val(&mut ds, "-translate-4", "--tw-translate-x"),
        "calc(var(--spacing) * -4)"
    );
    assert_eq!(decl_val(&mut ds, "scale-none", "scale"), "none");
    assert_eq!(decl_val(&mut ds, "rotate-none", "rotate"), "none");
    assert_eq!(decl_val(&mut ds, "outline-solid", "outline-style"), "solid");
    assert_eq!(
        decl_val(&mut ds, "outline-dashed", "--tw-outline-style"),
        "dashed"
    );
    assert_eq!(decl_val(&mut ds, "grow-2", "flex-grow"), "2");
    assert_eq!(decl_val(&mut ds, "shrink-3", "flex-shrink"), "3");
    assert_eq!(
        decl_val(&mut ds, "pbs-4", "padding-block-start"),
        "calc(var(--spacing) * 4)"
    );
    assert_eq!(
        decl_val(&mut ds, "pbe-4", "padding-block-end"),
        "calc(var(--spacing) * 4)"
    );
    assert_eq!(
        decl_val(&mut ds, "@container-[inline-size]/card", "container-type"),
        "inline-size"
    );
    assert_eq!(
        decl_val(&mut ds, "@container-[inline-size]/card", "container-name"),
        "card"
    );

    for ok_s01 in [
        "truncate",
        "whitespace-nowrap",
        "whitespace-normal",
        "translate-none",
        "translate-4",
        "scale-none",
        "rotate-none",
        "outline-solid",
        "grow-2",
        "shrink-3",
        "pbs-4",
        "pbe-4",
        "whitespace-pre",
        "whitespace-pre-wrap",
        "whitespace-pre-line",
        "whitespace-break-spaces",
        "@container-[inline-size]/card",
    ] {
        assert!(
            ds.compile_checked(ok_s01, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_s01}` should pass CURRENT"
        );
    }
}

#[test]
fn at_rule_injection_compound_and_grammar_regressions() {
    let mut ds = DesignSystem::new();

    // 1. 任意 `@` 规则顶层花括号在候选解析阶段直接拒绝（对齐 Tailwind 4.3.5 `xt()`），非法尾随前奏仍被门禁拒绝。
    for injected_brace in [
        "[@starting-style{}@media(width>=1px)]:p-4",
        "not-[@media(width>=1px){}]:p-4",
        "[@media(prefers-color-scheme:neon){}@media(width>=1px)]:p-4",
        "[@media(width>=var(--bp)){}@media(width>=1px)]:p-4",
        "[@container(width>=var(--bp)){}@media(width>=1px)]:p-4",
        "[@media(width>=1px){}@supports(display:bogus)]:p-4",
        "[@supports(display:flex){}@media(width>=1px)]:p-4",
    ] {
        assert!(
            ds.compile_checked(injected_brace, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_none(),
            "top-level brace at-rule `{injected_brace}` must return Ok(None)"
        );
    }
    let err = ds
        .compile_checked("[@starting-style_foo]:p-4", CapabilityMatrix::CURRENT)
        .expect_err("injected at-rule `[@starting-style_foo]:p-4` must be rejected");
    assert!(matches!(err.status, CapabilityStatus::Unsupported { .. }));

    // 2. 选择器复合变体（group/peer/has/in）包裹任意 at-rule 变体与 Tailwind 4.3.5 一致返回 None。
    for bad_compound in [
        "group-md:p-4",
        "peer-md:p-4",
        "has-dark:p-4",
        "in-dark:p-4",
        "has-@md:p-4",
        "group-[@media(width>=48rem)]:p-4",
        "peer-[@container(width>=30rem)]:p-4",
        "in-[@media(width>=48rem)]:p-4",
        "has-not-[@media(width>=48rem)]:p-4",
        "has-[@media(width>=48rem)]:p-4",
        "not-[@starting-style{}@media(width>=1px)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(bad_compound).is_none(),
            "`{bad_compound}` must compile to None"
        );
    }
    // `bg-red-500/[50_%]` 在 Tailwind 4.3.5 语法层展开为 `50 %`，由 CURRENT 门禁拒绝非法 CSS 百分比。
    let spaced_pct = ds
        .compile_candidate("bg-red-500/[50_%]")
        .expect("`bg-red-500/[50_%]` compiles in Tailwind 4.3.5 syntax layer");
    let spaced_pct_bg = spaced_pct
        .all_nodes()
        .find_map(|n| match n {
            AstNode::Declaration {
                property,
                value: Some(v),
                ..
            } if property == "background-color" => Some(v.as_str()),
            _ => None,
        })
        .expect("background-color declaration");
    assert_eq!(
        spaced_pct_bg,
        "color-mix(in oklab, var(--color-red-500) 50 %, transparent)"
    );
    let spaced_pct_err = ds
        .compile_checked("bg-red-500/[50_%]", CapabilityMatrix::CURRENT)
        .expect_err("`bg-red-500/[50_%]` must fail CURRENT capability gate");
    assert!(matches!(
        spaced_pct_err.status,
        CapabilityStatus::Unsupported { .. }
    ));
    let mut custom_bp = DesignSystem::with_theme_overrides(&[("--breakpoint-tablet", "50rem")]);
    assert!(custom_bp.compile_candidate("group-tablet:p-4").is_none());
    assert!(custom_bp.compile_candidate("not-tablet:p-4").is_some());

    // 3. 受限复合选择器 `not-[.foo]`、`has-[.foo]`、`has-[>view]` 正常通过 CURRENT 门禁。
    for ok_sel in ["not-[.foo]:p-4", "has-[.foo]:p-4", "has-[>view]:p-4"] {
        assert!(
            ds.compile_checked(ok_sel, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_sel}` should pass CURRENT"
        );
    }

    // 4. `container` 无 `/` 简写与 `line-clamp-2` 均已放行，非法过渡/阴影/无单位 0 均被拒绝。
    assert!(
        ds.compile_checked("[container:inline-size]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    assert!(
        ds.compile_checked("[container:sidebar]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    assert!(
        ds.compile_checked("line-clamp-2", CapabilityMatrix::CURRENT)
            .expect("line-clamp-2 should pass CURRENT in S03")
            .is_some()
    );
    for bad_decl in [
        "transition-[color,initial]",
        "transition-[none,color]",
        "[transition-duration:0]",
        "[rotate:0]",
        "[box-shadow:2px_red_4px]",
        "[container:and]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_decl, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_decl}` must be Unsupported in S01"
        );
    }
}

#[test]
fn total_order_supports_escape_tw_props_and_data_type_gates() {
    let mut ds = DesignSystem::new();

    // 1. 断点/容器变体全序排序在有限值 + `NaN` 同桶三元环下绝不触发 `sort_by` panic。
    let asc_cycle = ["min-[0.5rem]:p-4", "min-[.9rem]:p-4", "min-[.rem]:p-4"];
    let desc_cycle = ["max-[2rem]:p-4", "max-[.5rem]:p-4", "max-[.rem]:p-4"];
    let cq_cycle = ["@min-[0.5rem]:p-4", "@min-[.9rem]:p-4", "@min-[.rem]:p-4"];
    let all_cycle: Vec<&str> = asc_cycle
        .into_iter()
        .chain(desc_cycle)
        .chain(cq_cycle)
        .collect();
    let ordered = ds.get_class_order(&all_cycle);
    assert_eq!(ordered.len(), all_cycle.len());
    assert!(ordered.iter().all(|(_, rank)| rank.is_some()));

    let mut custom_cycle_ds = DesignSystem::with_theme_overrides(&[
        ("--breakpoint-a", "0.5rem"),
        ("--breakpoint-b", ".9rem"),
        ("--breakpoint-c", ".rem"),
    ]);
    assert!(custom_cycle_ds.compile_candidate("container").is_some());

    // 2. `@supports` 注释/转义变体走统一词法路径，`{`/`}`/`;` 在静态剪枝前直接拒绝。
    for pruned_sup in [
        "[@supports/*x*/(display:bogus)]:p-4",
        r"[@sup\70_orts(display:bogus)]:p-4",
        "not-[@supports_/*x*/(display:flex)]:p-4",
        "[@supports/*x*/(perspective:400px)]:border-spacing-2",
    ] {
        let compiled = ds
            .compile_checked(pruned_sup, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{pruned_sup}` should statically prune, got {e}"))
            .unwrap();
        assert!(
            !compiled.supports_active(CapabilityMatrix::CURRENT) && compiled.is_empty(),
            "`{pruned_sup}` must be pruned"
        );
    }
    assert!(
        ds.compile_checked(
            "[@supports/*x*/(display:flex)]:@container",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_some()
    );
    // 顶层 `{` 与 `;` 均在候选解析阶段拒绝（对齐 Tailwind 4.3.5）；圆括号内嵌 `{...}` 合法通过。
    for bad_semi_sup in [
        "[@supports_(display:flex)_{_.x_{_color:red_}_}]:p-4",
        "supports-[--a:1{}]:p-4",
        "supports-[--a:1;]:p-4",
        "[@supports_(display:flex);]:p-4",
        "[color:;]",
        "[color:red;filter:blur(4px)]",
    ] {
        assert!(
            ds.compile_candidate(bad_semi_sup).is_none(),
            "`{bad_semi_sup}` must be rejected at candidate parse time"
        );
        assert!(
            ds.compile_checked(bad_semi_sup, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_none(),
            "`{bad_semi_sup}` must return Ok(None) in FULL_CASCADE"
        );
    }
    assert!(
        !ds.compile_checked("supports-[(--a:1{})]:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    for pruned_sup in [
        "[@supports_(display:bogus{})]:p-4",
        "[@supports_selector(a;b)]:p-4",
    ] {
        let compiled = ds
            .compile_checked(pruned_sup, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap();
        assert!(
            compiled.is_empty(),
            "`{pruned_sup}` must evaluate false and be pruned cleanly"
        );
    }

    // 3. `--tw-*` 内部槽校验：单轴 2D 变换拒绝非法值/3D/延后单位，延后步骤配套工具返回明确 Deferred。
    for bad_tw_axis in [
        "translate-x-[red]",
        "translate-y-[10cqw]",
        "translate-[10px_20px_30px]",
        "scale-x-[red]",
        "scale-y-[10px]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_tw_axis, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_tw_axis}` must be rejected as Unsupported in S01"
        );
    }
    // S02 解锁 `space-x-*`/`space-y-*` 与 `space-*-reverse` 及对应 `--tw-space-*-reverse` 槽位；
    // `divide-*-reverse` 亦在 S03 解锁。
    for ok_space in [
        "space-x-4",
        "space-y-2",
        "space-x-reverse",
        "space-y-reverse",
        "[--tw-space-x-reverse:1]",
        "[--tw-space-y-reverse:1]",
    ] {
        assert!(
            ds.compile_checked(ok_space, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_space}` should pass CURRENT in S02"
        );
    }
    for ok_s03_tw in [
        "divide-x-reverse",
        "from-red-500",
        "via-blue-500",
        "to-green-500",
        "shadow-red-500",
        "inset-shadow-red-500",
        "text-shadow-red-500",
        "ring-red-500",
        "ring-inset",
        "ring-offset-2",
        "ring-offset-[2px]",
        "ring-offset-white",
        "[--tw-divide-x-reverse:1]",
    ] {
        assert!(
            ds.compile_checked(ok_s03_tw, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_s03_tw}` should pass CURRENT in S03: {e}"))
                .is_some(),
            "`{ok_s03_tw}` should pass CURRENT in S03"
        );
    }
    for ok_snap_tw in ["snap-mandatory", "snap-proximity"] {
        assert!(
            ds.compile_checked(ok_snap_tw, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_snap_tw}` should pass CURRENT: {e}"))
                .is_some(),
            "`{ok_snap_tw}` should pass CURRENT"
        );
    }
    // `ring-offset-[2px]` 归类为宽度而非颜色。
    let ring_off = ds.compile_candidate("ring-offset-[2px]").unwrap();
    assert!(ring_off.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration { property, value: Some(v), .. }
            if property == "--tw-ring-offset-width" && v == "2px"
    )));

    // 4. 任意值显式数据类型提示在 CURRENT 下必须与目标属性兼容（FULL_CASCADE 保持 Tailwind 4.3.5 语义）。
    for mismatched in [
        "p-[color:var(--x)]",
        "w-[time:var(--x)]",
        "duration-[color:var(--x)]",
        "opacity-[color:var(--x)]",
        "rotate-[color:var(--x)]",
        "scale-x-[length:var(--x)]",
        "translate-x-[color:var(--x)]",
        "z-[color:var(--x)]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(mismatched, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{mismatched}` must be rejected by data-type check in CURRENT"
        );
    }
    for matched in [
        "p-[length:var(--x)]",
        "p-[percentage:var(--x)]",
        "w-[length:var(--x)]",
        "duration-[time:var(--x)]",
        "rotate-[angle:var(--x)]",
        "border-[length:var(--x)]",
    ] {
        assert!(
            ds.compile_checked(matched, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{matched}` should pass CURRENT"
        );
    }
}

#[test]
fn variant_sort_identity_shared_order_and_infinite_breakpoint_regressions() {
    use std::cmp::Ordering;
    use std::collections::HashMap;
    use std::sync::Arc;

    use crate::order::{
        BreakpointDirection, Variant, VariantModifier, VariantRegistry, VariantValue,
        VariantValueKind, total_cmp_breakpoints,
    };

    // 1. 复合变体携带同归一化文本但异对象身份的内层（任意变体与功能变体）时不得穿透到修饰符重排；
    //    共享同一内层缓存对象时仍按修饰符排序；同值有限断点内层仍合并并穿透到修饰符。
    for pair in [
        ["group-[.foo]/z:p-4", "group-[&:is(.foo)]/a:p-4"],
        ["group-[&:is(.foo)]/a:p-4", "group-[.foo]/z:p-4"],
        ["not-group-[.foo]/z:p-4", "not-group-[&:is(.foo)]/a:p-4"],
        ["not-group-[&:is(.foo)]/a:p-4", "not-group-[.foo]/z:p-4"],
        ["group-not-[.foo]/z:p-4", "group-not-[&:is(.foo)]/a:p-4"],
        ["group-not-[&:is(.foo)]/a:p-4", "group-not-[.foo]/z:p-4"],
        ["group-has-[.foo]/z:p-4", "group-has-[&:is(.foo)]/a:p-4"],
        ["group-has-[&:is(.foo)]/a:p-4", "group-has-[.foo]/z:p-4"],
        ["group-nth-(--foo)/z:p-4", "group-nth-[var(--foo)]/a:p-4"],
        ["group-nth-[var(--foo)]/a:p-4", "group-nth-(--foo)/z:p-4"],
        [
            "group-data-[a=calc(1+2)]/z:p-4",
            "group-data-[a=calc(1_+_2)]/a:p-4",
        ],
        [
            "group-data-[a=calc(1_+_2)]/a:p-4",
            "group-data-[a=calc(1+2)]/z:p-4",
        ],
        ["group-hover/foo:p-4", "group-hover/[foo]:p-4"],
        ["group-hover/[foo]:p-4", "group-hover/foo:p-4"],
    ] {
        let mut ds = DesignSystem::new();
        assert_eq!(
            ds.get_class_order(&pair),
            vec![(pair[0].to_owned(), Some(0)), (pair[1].to_owned(), Some(1))],
            "distinct inner/modifier identity pair `{pair:?}` must preserve input order"
        );
    }

    let mut shared_ds = DesignSystem::new();
    assert_eq!(
        shared_ds.get_class_order(&["group-[.foo]/z:p-4", "group-[.foo]/b:p-4"]),
        vec![
            ("group-[.foo]/z:p-4".to_owned(), Some(1)),
            ("group-[.foo]/b:p-4".to_owned(), Some(0)),
        ]
    );
    let mut eq_bp_ds = DesignSystem::new();
    assert_eq!(
        eq_bp_ds.get_class_order(&["not-min-[400px]:p-4", "not-min-[400.0px]:p-4"]),
        vec![
            ("not-min-[400px]:p-4".to_owned(), Some(1)),
            ("not-min-[400.0px]:p-4".to_owned(), Some(0)),
        ]
    );
    let mut eq_bp_mod_ds = DesignSystem::new();
    assert!(
        eq_bp_mod_ds
            .parse_variant("group-not-min-[400px]/z")
            .is_some()
    );
    assert!(
        eq_bp_mod_ds
            .parse_variant("group-not-min-[400.0px]/a")
            .is_some()
    );
    let (_, raw_ranks) = eq_bp_mod_ds.get_variant_order_by_raw();
    assert!(
        raw_ranks["group-not-min-[400.0px]/a"] < raw_ranks["group-not-min-[400px]/z"],
        "equal finite breakpoint inner must collapse and compare modifiers"
    );

    // 3 元素混合共享 + 异指针排列：严格弱序无 panic，且共享内层的 `/b` 始终早于 `/z`。
    let z = "group-[.foo]/z:p-4";
    let a = "group-[&:is(.foo)]/a:p-4";
    let b = "group-[.foo]/b:p-4";
    for perm in [
        [z, a, b],
        [z, b, a],
        [a, z, b],
        [a, b, z],
        [b, z, a],
        [b, a, z],
    ] {
        let mut ds = DesignSystem::new();
        let ord: HashMap<String, Option<usize>> = ds.get_class_order(&perm).into_iter().collect();
        assert!(
            ord[b].unwrap() < ord[z].unwrap(),
            "shared inner `/b` must sort before `/z` for permutation {perm:?}"
        );
    }

    // 2. 与复合/组内变体共享 `order` 的自定义静态变体按根名与组比较规则排序，不强行排在复合变体之后。
    let mut shared_group_ds = DesignSystem::new();
    shared_group_ds.register_static_variant("aaa", 4);
    shared_group_ds.register_static_variant("zzz", 4);
    assert_eq!(
        shared_group_ds.get_class_order(&[
            "zzz:p-4",
            "group-focus:p-4",
            "group-hover:p-4",
            "aaa:p-4"
        ]),
        vec![
            ("zzz:p-4".to_owned(), Some(3)),
            ("group-focus:p-4".to_owned(), Some(2)),
            ("group-hover:p-4".to_owned(), Some(1)),
            ("aaa:p-4".to_owned(), Some(0)),
        ]
    );

    let mut shared_not_ds = DesignSystem::new();
    shared_not_ds.register_static_variant("aaa", 3);
    assert_eq!(
        shared_not_ds.get_class_order(&["not-hover:p-4", "aaa:p-4"]),
        vec![
            ("not-hover:p-4".to_owned(), Some(1)),
            ("aaa:p-4".to_owned(), Some(0)),
        ]
    );

    let mut shared_asc_ds = DesignSystem::new();
    shared_asc_ds.register_static_variant("aaa", 64);
    shared_asc_ds.register_static_variant("bbb", 64);
    assert_eq!(
        shared_asc_ds.get_class_order(&["aaa:p-4", "bbb:p-4", "md:p-4", "sm:p-4"]),
        vec![
            ("aaa:p-4".to_owned(), Some(1)),
            ("bbb:p-4".to_owned(), Some(0)),
            ("md:p-4".to_owned(), Some(3)),
            ("sm:p-4".to_owned(), Some(2)),
        ]
    );

    let mut shared_desc_ds = DesignSystem::new();
    shared_desc_ds.register_static_variant("aaa", 63);
    shared_desc_ds.register_static_variant("bbb", 63);
    assert_eq!(
        shared_desc_ds.get_class_order(&["aaa:p-4", "bbb:p-4", "max-sm:p-4", "max-md:p-4"]),
        vec![
            ("aaa:p-4".to_owned(), Some(2)),
            ("bbb:p-4".to_owned(), Some(3)),
            ("max-sm:p-4".to_owned(), Some(1)),
            ("max-md:p-4".to_owned(), Some(0)),
        ]
    );

    // 3. 等号无穷大断点（`±Infinity - ±Infinity = NaN`）按升序字典序破平，并同步覆盖 `container` 顺序。
    let mut inf_ds = DesignSystem::with_theme(&[
        ("--spacing", "0.25rem"),
        ("--breakpoint-a", "2e999px"),
        ("--breakpoint-b", "10e999px"),
    ]);
    assert_eq!(
        inf_ds.get_class_order(&["a:p-4", "b:p-4"]),
        vec![("a:p-4".to_owned(), Some(1)), ("b:p-4".to_owned(), Some(0))]
    );
    assert_eq!(
        inf_ds.get_class_order(&["max-a:p-4", "max-b:p-4"]),
        vec![
            ("max-a:p-4".to_owned(), Some(1)),
            ("max-b:p-4".to_owned(), Some(0)),
        ]
    );
    let cont_pos: Vec<String> = inf_ds
        .compile_candidate("container")
        .unwrap()
        .all_nodes()
        .filter_map(|n| match n {
            AstNode::AtRule { params, .. } => Some(params.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(cont_pos, vec!["(width >= 10e999px)", "(width >= 2e999px)"]);

    let mut neg_inf_ds = DesignSystem::with_theme(&[
        ("--spacing", "0.25rem"),
        ("--breakpoint-a", "-2e999px"),
        ("--breakpoint-b", "-10e999px"),
        ("--breakpoint-c", "-1e2px"),
    ]);
    assert_eq!(
        neg_inf_ds.get_class_order(&["c:p-4", "a:p-4", "b:p-4"]),
        vec![
            ("c:p-4".to_owned(), Some(2)),
            ("a:p-4".to_owned(), Some(1)),
            ("b:p-4".to_owned(), Some(0)),
        ]
    );
    assert_eq!(
        neg_inf_ds.get_class_order(&["max-b:p-4", "max-a:p-4", "max-c:p-4"]),
        vec![
            ("max-b:p-4".to_owned(), Some(1)),
            ("max-a:p-4".to_owned(), Some(2)),
            ("max-c:p-4".to_owned(), Some(0)),
        ]
    );
    let cont_neg: Vec<String> = neg_inf_ds
        .compile_candidate("container")
        .unwrap()
        .all_nodes()
        .filter_map(|n| match n {
            AstNode::AtRule { params, .. } => Some(params.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        cont_neg,
        vec![
            "(width >= -10e999px)",
            "(width >= -2e999px)",
            "(width >= -1e2px)",
        ]
    );
    assert_eq!(
        total_cmp_breakpoints("-0px", "0-px", BreakpointDirection::Asc),
        Ordering::Equal
    );

    // 4. 严格弱序公理穷举自检（自反、反对称、`<` 与 `==` 传递性）：断点与变体（含合成同序多复合）零违例。
    let bp_samples = [
        "0.5rem",
        ".9rem",
        ".rem",
        "..rem",
        "0px",
        "-0px",
        "0-px",
        "00px",
        "10px",
        "10.0px",
        "1e2px",
        "2e999px",
        "10e999px",
        "epx",
        "-1e2px",
        "-2e999px",
        "-10e999px",
        "-epx",
        "2e+999px",
        "calc(1px)",
        "var(--x)",
        "",
    ];
    for dir in [BreakpointDirection::Asc, BreakpointDirection::Desc] {
        for &x in &bp_samples {
            assert_eq!(total_cmp_breakpoints(x, x, dir), Ordering::Equal);
            for &y in &bp_samples {
                let xy = total_cmp_breakpoints(x, y, dir);
                let yx = total_cmp_breakpoints(y, x, dir);
                assert_eq!(xy, yx.reverse(), "antisymmetry failed on ({x}, {y})");
                for &z in &bp_samples {
                    let yz = total_cmp_breakpoints(y, z, dir);
                    let xz = total_cmp_breakpoints(x, z, dir);
                    if xy == Ordering::Less && yz != Ordering::Greater {
                        assert_eq!(xz, Ordering::Less, "transitivity < failed on ({x},{y},{z})");
                    }
                    if xy == Ordering::Equal && yz == Ordering::Equal {
                        assert_eq!(
                            xz,
                            Ordering::Equal,
                            "transitivity == failed on ({x},{y},{z})"
                        );
                    }
                }
            }
        }
    }

    let mut reg = VariantRegistry::new();
    reg.register_static("aaa", 4);
    reg.register_static("zzz", 4);
    let inner1 = Arc::new(Variant::Arbitrary {
        selector: "&:is(.x)".into(),
        relative: false,
    });
    let inner2 = Arc::new(Variant::Arbitrary {
        selector: "&:is(.x)".into(),
        relative: false,
    });
    let hover = Arc::new(Variant::Static {
        root: "hover".into(),
    });
    let focus = Arc::new(Variant::Static {
        root: "focus".into(),
    });
    let variants = vec![
        Variant::Static { root: "aaa".into() },
        Variant::Static { root: "zzz".into() },
        Variant::Static { root: "m".into() },
        Variant::Compound {
            root: "agroup".into(),
            variant: Arc::clone(&hover),
            modifier: None,
        },
        Variant::Compound {
            root: "zgroup".into(),
            variant: Arc::clone(&focus),
            modifier: None,
        },
        Variant::Compound {
            root: "group".into(),
            variant: Arc::clone(&inner1),
            modifier: Some(VariantModifier {
                arbitrary: false,
                value: "z".into(),
            }),
        },
        Variant::Compound {
            root: "group".into(),
            variant: Arc::clone(&inner2),
            modifier: Some(VariantModifier {
                arbitrary: false,
                value: "a".into(),
            }),
        },
        Variant::Compound {
            root: "group".into(),
            variant: Arc::clone(&inner1),
            modifier: Some(VariantModifier {
                arbitrary: false,
                value: "b".into(),
            }),
        },
        Variant::Functional {
            root: "data".into(),
            value: Some(VariantValue {
                kind: VariantValueKind::Arbitrary,
                value: "a=1".into(),
            }),
            modifier: None,
        },
        Variant::Functional {
            root: "data".into(),
            value: None,
            modifier: None,
        },
        (*inner1).clone(),
        (*inner2).clone(),
    ];
    let mut ptr_ids = HashMap::new();
    ptr_ids.insert(std::ptr::from_ref(inner1.as_ref()), 0);
    ptr_ids.insert(std::ptr::from_ref(inner2.as_ref()), 1);
    ptr_ids.insert(std::ptr::from_ref(hover.as_ref()), 2);
    ptr_ids.insert(std::ptr::from_ref(focus.as_ref()), 3);
    for (i, v) in variants.iter().enumerate() {
        ptr_ids.insert(std::ptr::from_ref(v), 10 + i);
    }
    for x in &variants {
        assert_eq!(
            reg.total_cmp_for_sort(Some(x), Some(x), &ptr_ids),
            Ordering::Equal
        );
        for y in &variants {
            let xy = reg.total_cmp_for_sort(Some(x), Some(y), &ptr_ids);
            let yx = reg.total_cmp_for_sort(Some(y), Some(x), &ptr_ids);
            assert_eq!(xy, yx.reverse());
            for z in &variants {
                let yz = reg.total_cmp_for_sort(Some(y), Some(z), &ptr_ids);
                let xz = reg.total_cmp_for_sort(Some(x), Some(z), &ptr_ids);
                if xy == Ordering::Less && yz != Ordering::Greater {
                    assert_eq!(xz, Ordering::Less);
                }
                if xy == Ordering::Equal && yz == Ordering::Equal {
                    assert_eq!(xz, Ordering::Equal);
                }
            }
        }
    }
}
