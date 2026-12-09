//! Tailwind 前端能力门禁、实用类展开、变体注入防护与回归测试。

use zenui_style::cascade::{CapabilityMatrix, CapabilityStatus};

use crate::candidate::decode_arbitrary_value;
use crate::frontend_tests::class_sign;
use crate::order::{AstNode, Variant, VariantMask, natural_compare};
use crate::utility::DesignSystem;

#[test]
fn capability_matrix_gates_tailwind_utilities_honestly_for_s01() {
    let mut ds = DesignSystem::new();

    // S01 当前可绘制/布局的工具应顺利通过 CapabilityMatrix::CURRENT。
    for ok_cls in [
        "flex",
        "grid",
        "p-4",
        "px-2",
        "gap-4",
        "bg-blue-500",
        "bg-red-500/50",
        "text-sm",
        "text-red-500",
        "hover:bg-blue-500",
        "dark:p-2",
        "rounded-lg",
        "border",
        "opacity-50",
        "@container",
        "@container/card",
        "@container-size",
        "transition-transform",
        "transition-shadow",
        "has-[:checked]:text-blue-500",
        "h-[calc(100%-1rem)]",
        "w-[min(100%-1rem,40rem)]",
        "nth-[2n+1]:p-4",
        "min-[40rem]:p-4",
        "@[30rem]/card:p-4",
        "supports-[display:flex]:p-4",
        "data-[state=open]:p-4",
        "aria-[sort=ascending]:p-4",
        "not-md:p-4",
        "not-dark:p-4",
        "not-hover:p-4",
        "not-has-[:checked]:p-4",
        "duration-[1s]",
        "ease-[cubic-bezier(0.4,0,0.2,1)]",
        "rotate-[45deg]",
        "scale-x-50",
        "scale-[1.2]",
        "translate-x-full",
        "text-lg/none",
        "text-lg/[1.5]",
        "text-[2rem]/[1.5]",
        "font-[700]",
        "[color:red]/50",
        "[--sheen:oklch(1_0_0/0.35)]",
        "[box-shadow:0_2px_4px_#000]",
    ] {
        let compiled = ds
            .compile_checked(ok_cls, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|err| panic!("S01 utility `{ok_cls}` unexpectedly rejected: {err}"));
        assert!(compiled.is_some(), "`{ok_cls}` should compile");
    }

    // 延后步骤项在 CURRENT 中必须返回对应步骤编号（S02–S09），在 FULL_CASCADE 中放行。
    let deferred = [
        ("m-4", "S02"),
        ("block", "S02"),
        ("w-min", "S02"),
        ("flex-auto", "S02"),
        ("font-sans", "S02"),
        ("[color-scheme:dark]", "S02"),
        ("shadow-sm", "S03"),
        ("before:content-['x']", "S03"),
        ("placeholder-red-500", "S03"),
        ("[&::before]:p-4", "S03"),
        ("skew-x-6", "S03"),
        ("skew-y-12", "S03"),
        ("overline", "S03"),
        ("[background:url(https://example.com/a_b.png)]", "S03"),
        ("[background:red_no-repeat]", "S03"),
        ("[border-radius:4px_8px]", "S03"),
        ("[text-decoration:underline_dashed_red]", "S03"),
        ("[box-shadow:inset_0_2px_4px_#000]", "S03"),
        ("[forced-color-adjust:none]", "S03"),
        ("blur-sm", "S05"),
        ("starting:opacity-0", "S06"),
        ("[@starting-style]:opacity-0", "S06"),
        ("transition-[width]", "S06"),
        ("[transition:150ms_ease]", "S06"),
        ("delay-100", "S06"),
        ("delay-[250ms]", "S06"),
        ("text-balance", "S08"),
        ("text-justify", "S08"),
        ("backdrop-blur-sm", "S09"),
        ("[backdrop-filter:blur(8px)]", "S09"),
    ];
    for (cls, expected_step) in deferred {
        let err = ds
            .compile_checked(cls, CapabilityMatrix::CURRENT)
            .expect_err(&format!("expected `{cls}` to be deferred in S01"));
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step, .. } if step == expected_step),
            "`{cls}` should be Deferred({expected_step}), got {:?}",
            err.status
        );
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{cls}` should pass FULL_CASCADE"
        );
    }

    // 永久不支持或畸形输入必须闭默认拒绝（fail-closed）并给出建议。
    let unsupported = [
        "inline-flex",
        "cursor-wait",
        "cursor-move",
        "cursor-auto",
        "[&::marker]:p-4",
        "[&:visited]:p-4",
        "[&:popover-open]:p-4",
        "has-[:has(.a)]:p-4",
        "has-has-[:checked]:p-4",
        "has-has-checked:p-4",
        "has-not-has-checked:p-4",
        "not-group-hover:p-4",
        "not-peer-checked:p-4",
        "not-in-focus:p-4",
        "has-group-hover:p-4",
        "has-peer-checked:p-4",
        "[&:has(.a_.b)]:p-4",
        "[&:has(view_>_text)]:p-4",
        "not-[.a_.b]:p-4",
        "nth-[bogus]:p-4",
        "nth-[2n_1]:p-4",
        "min-[red]:p-4",
        "@[red]:p-4",
        "supports-[display:]:p-4",
        "data-[a|=b]:p-4",
        "inverted-colors:p-4",
        "noscript:p-4",
        "[@media(width>=red)]:p-4",
        "bg-red-500/[calc(1px)]",
        "[width:red]",
        "[color:NaNpx]",
    ];
    for cls in unsupported {
        let err = ds
            .compile_checked(cls, CapabilityMatrix::CURRENT)
            .expect_err(&format!("expected `{cls}` to be rejected in S01"));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{cls}` should be Unsupported, got {:?}",
            err.status
        );
        assert!(err.suggestion().is_some(), "`{cls}` must give a suggestion");
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{cls}` should pass FULL_CASCADE"
        );
    }

    // 括号未闭合或带多余分隔符的畸形候选在候选解析阶段即被拒绝（与 Tailwind 4.3.5 一致，两档均返回 Ok(None)）。
    for malformed in [
        "nth-[2n+1):hover]:p-4",
        "data-[x][y]:p-4",
        "[color:rgb(1,2]",
    ] {
        assert!(
            ds.compile_candidate(malformed).is_none(),
            "malformed delimiter candidate `{malformed}` must be rejected at parse time"
        );
        assert!(
            ds.compile_checked(malformed, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_none(),
            "`{malformed}` must return Ok(None) in CURRENT"
        );
        assert!(
            ds.compile_checked(malformed, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_none(),
            "`{malformed}` must return Ok(None) in FULL_CASCADE"
        );
    }
}

#[test]
fn regression_tests_for_ordering_parsing_utilities_and_settings_card() {
    // 1. natural_compare 在超过 IEEE-754 f64 53 位尾数精度时与 JS `Number(a) - Number(b)` 对齐。
    assert_eq!(
        natural_compare("100000000000000000000", "99999999999999999999").signum(),
        -1
    );

    // 2. get_variant_order 在非反对称修饰符对与同值断点复合变体上保持严格弱序、不 panic 且确定性。
    let mut ds = DesignSystem::new();
    let _ = ds.parse_variant("group-hover/foo");
    let _ = ds.parse_variant("group-hover/[foo]");
    let _ = ds.parse_variant("group-md/foo");
    let _ = ds.parse_variant("group-min-md/foo");
    let (gen1, order1) = ds.get_variant_order();
    assert!(order1.len() >= 4);
    let (gen2, _) = ds.get_variant_order();
    assert_eq!(gen1, gen2, "repeated get_variant_order must hit cache");
    ds.register_static_variant("custom-v", 10);
    let (gen3, _) = ds.get_variant_order();
    assert_ne!(
        gen1, gen3,
        "register_static_variant must invalidate cached variant order"
    );

    // 3. VariantMask 高于 63 位（多字）比较单调有序。
    let mut m0 = VariantMask::empty();
    m0.set_bit(0);
    let mut m63 = VariantMask::empty();
    m63.set_bit(63);
    let mut m64 = VariantMask::empty();
    m64.set_bit(64);
    let mut m130 = VariantMask::empty();
    m130.set_bit(130);
    assert!(VariantMask::empty() < m0);
    assert!(m0 < m63);
    assert!(m63 < m64);
    assert!(m64 < m130);

    // 4. 自定义主题断点同步刷新注册表：自定义 `--breakpoint-tablet` 可编译，被移除的默认 `md:` 被拒。
    let mut custom_ds =
        DesignSystem::with_theme(&[("--breakpoint-tablet", "50rem"), ("--spacing", "0.25rem")]);
    assert!(custom_ds.compile_candidate("tablet:p-4").is_some());
    assert!(custom_ds.compile_candidate("md:p-4").is_none());

    // 5. 空后缀与非法混合模式必须返回 None。
    let mut ds = DesignSystem::new();
    for invalid in [
        "border-",
        "border-t-",
        "z-",
        "order-",
        "opacity-",
        "rotate-",
        "ring-",
        "ring-offset-",
        "outline-",
        "outline-offset-",
        "grid-cols-",
        "grid-rows-",
        "col-span-",
        "row-span-",
        "columns-",
        "duration-",
        "delay-",
        "scale-",
        "brightness-",
        "contrast-",
        "saturate-",
        "hue-rotate-",
        "skew-x-",
        "skew-y-",
        "line-clamp-",
        "decoration-",
        "underline-offset-",
        "stroke-",
        "mix-blend-bogus",
        "bg-blend-bogus",
        "bg-blend-plus-darker",
        "bg-blend-plus-lighter",
        "bg-[linear-gradient(red,blue)]/50",
        "bg-[url(foo.png)]/50",
        "border-[2px]/50",
        "outline-[2px]/50",
        "ring-[2px]/50",
        "stroke-[2px]/50",
        "decoration-[3px]/50",
        "w-1/00",
        "p-(--)",
        "p-(--a)(--b)",
        "w-none",
        "size-screen",
        "[_]:p-4",
        "data-[x]::before:p-4",
        "bg-red-500/bogus",
        "bg-red-500/[_]",
        "shadow-sm/bogus",
        "text-lg/bogus",
        "text-[2rem]/bogus",
        "has-checked/foo:p-4",
        "not-hover/foo:p-4",
        "in-focus/foo:p-4",
        "rotate-1.5",
    ] {
        assert!(
            ds.compile_candidate(invalid).is_none(),
            "`{invalid}` must not compile"
        );
    }

    // 6. 变体栈深度与复合嵌套深度上限防止病态输入（且缓存命中与失败均不绕过/污染深度限制）。
    let too_many_variants = format!("{}p-4", "hover:".repeat(65));
    assert!(ds.compile_candidate(&too_many_variants).is_none());
    let max_compound = format!("{}hover:p-4", "in-".repeat(16));
    let over_compound = format!("{}hover:p-4", "in-".repeat(17));
    assert!(ds.compile_candidate(&max_compound).is_some());
    assert!(
        ds.compile_candidate(&over_compound).is_none(),
        "cached inner compound variant must not defeat MAX_COMPOUND_DEPTH"
    );
    let mut fresh_ds = DesignSystem::new();
    assert!(fresh_ds.compile_candidate(&over_compound).is_none());
    assert!(
        fresh_ds.compile_candidate(&max_compound).is_some(),
        "failed deep compound parse must not poison inner variant cache"
    );
    assert!(fresh_ds.compile_candidate("hover:p-4").is_some());

    // 6b. 负向与冲突正向缓存项在 register_static_variant 后均应清除，避免返回陈旧变体。
    assert!(fresh_ds.parse_variant("late-variant").is_none());
    fresh_ds.register_static_variant("late-variant", 10);
    assert!(fresh_ds.parse_variant("late-variant").is_some());
    assert!(fresh_ds.compile_candidate("in-late-variant:p-4").is_some());
    assert!(matches!(
        fresh_ds.parse_variant("data-foo"),
        Some(Variant::Functional { root, .. }) if root == "data"
    ));
    fresh_ds.register_static_variant("data-foo", 10);
    assert!(matches!(
        fresh_ds.parse_variant("data-foo"),
        Some(Variant::Static { root }) if root == "data-foo"
    ));

    // 6c. 多字节 UTF-8 紧邻 `(` 时解码不得 panic。
    assert_eq!(decode_arbitrary_value("中文(1)"), "中文(1)");
    assert!(ds.compile_candidate("content-[中文(1)]").is_some());
    assert!(ds.compile_candidate("[--label:中文(x)]").is_some());

    // 7. 尺寸轴向、数据类型提示、下划线解码、透明度与阴影/渐变精确展开。
    let decl_val = |ds: &mut DesignSystem, cls: &str, prop: &str| -> String {
        let compiled = ds
            .compile_candidate(cls)
            .unwrap_or_else(|| panic!("`{cls}` failed to compile"));
        compiled
            .nodes
            .iter()
            .find_map(|n| match n {
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } if property == prop => Some(v.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{cls}` missing `{prop}` in {:?}", compiled.nodes))
    };
    assert_eq!(decl_val(&mut ds, "w-screen", "width"), "100vw");
    assert_eq!(decl_val(&mut ds, "h-screen", "height"), "100vh");
    assert_eq!(decl_val(&mut ds, "min-h-screen", "min-height"), "100vh");
    assert_eq!(decl_val(&mut ds, "max-w-none", "max-width"), "none");
    assert_eq!(
        decl_val(&mut ds, "text-[length:var(--my-fs)]", "font-size"),
        "var(--my-fs)"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-[color:red]", "background-color"),
        "red"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-[url(a_b.png)]", "background-image"),
        "url(a_b.png)"
    );
    assert_eq!(
        decl_val(&mut ds, "p-[var(--my_var)]", "padding"),
        "var(--my_var)"
    );
    assert_eq!(
        decl_val(&mut ds, "p-[var(--my_var,1px_2px)]", "padding"),
        "var(--my_var,1px 2px)"
    );
    assert_eq!(decl_val(&mut ds, "border-[3px]", "border-width"), "3px");
    assert_eq!(decl_val(&mut ds, "outline-[3px]", "outline-width"), "3px");
    assert_eq!(decl_val(&mut ds, "stroke-[3px]", "stroke-width"), "3px");
    assert_eq!(
        decl_val(&mut ds, "decoration-[3px]", "text-decoration-thickness"),
        "3px"
    );
    assert_eq!(decl_val(&mut ds, "text-[color:0]", "color"), "0");
    assert_eq!(decl_val(&mut ds, "text-[NaNpx]", "color"), "NaNpx");
    assert_eq!(decl_val(&mut ds, "text-lg/none", "line-height"), "1");
    assert_eq!(decl_val(&mut ds, "text-lg/[1.5]", "line-height"), "1.5");
    assert_eq!(decl_val(&mut ds, "text-[2rem]/[1.5]", "line-height"), "1.5");
    assert_eq!(decl_val(&mut ds, "font-[700]", "font-weight"), "700");
    assert_eq!(decl_val(&mut ds, "font-[number:700]", "font-weight"), "700");
    assert_eq!(decl_val(&mut ds, "font-[Inter]", "font-family"), "Inter");
    assert_eq!(
        decl_val(&mut ds, "via-blue-500", "--tw-gradient-stops"),
        "var(--tw-gradient-via-stops)"
    );
    assert_eq!(
        decl_val(&mut ds, "[color:red]/50", "color"),
        "color-mix(in oklab, red 50%, transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "duration-[1s]", "transition-duration"),
        "1s"
    );
    assert_eq!(
        decl_val(&mut ds, "delay-[250ms]", "transition-delay"),
        "250ms"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "ease-[cubic-bezier(0.4,0,0.2,1)]",
            "transition-timing-function"
        ),
        "cubic-bezier(0.4,0,0.2,1)"
    );
    assert_eq!(decl_val(&mut ds, "rotate-[45deg]", "rotate"), "45deg");
    assert_eq!(decl_val(&mut ds, "scale-x-50", "--tw-scale-x"), "50%");
    assert_eq!(decl_val(&mut ds, "scale-[1.2]", "scale"), "1.2");
    assert_eq!(
        decl_val(&mut ds, "translate-x-full", "--tw-translate-x"),
        "100%"
    );
    assert_eq!(
        decl_val(&mut ds, "-translate-y-full", "--tw-translate-y"),
        "calc(100% * -1)"
    );
    // `before:` 自动注入 `content: var(--tw-content)`，使 `before:p-4` 排在 `before:content-['x']` 之前。
    assert_eq!(
        class_sign(&mut ds, "before:p-4", "before:content-['x']"),
        -1
    );
    assert_eq!(
        decl_val(&mut ds, "text-shadow-[0_2px_4px_#000]", "text-shadow"),
        "0 2px 4px var(--tw-text-shadow-color, #000)"
    );
    assert_eq!(
        decl_val(&mut ds, "@container-size", "container-type"),
        "size"
    );
    assert_eq!(
        decl_val(&mut ds, "h-[calc(100%-1rem)]", "height"),
        "calc(100% - 1rem)"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[calc(100%+1rem)]", "width"),
        "calc(100% + 1rem)"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[calc(-1rem+2px)]", "width"),
        "calc(-1rem + 2px)"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[calc(1e-3+2px)]", "width"),
        "calc(1e-3 + 2px)"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[calc(100%-var(--x))]", "width"),
        "calc(100% - var(--x))"
    );
    assert_eq!(
        decl_val(&mut ds, "w-[min(100%-1rem,40rem)]", "width"),
        "min(100% - 1rem, 40rem)"
    );
    assert!(
        decl_val(&mut ds, "ring-[3px]", "--tw-ring-shadow").contains("calc(3px + "),
        "ring-[3px] should emit ring width"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-[0_4px_12px_#000]", "--tw-shadow"),
        "0 4px 12px var(--tw-shadow-color, #000)"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-sm/50", "--tw-shadow-alpha"),
        "50%"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-sm", "--tw-shadow"),
        "0 1px 3px 0 var(--tw-shadow-color, rgb(0 0 0 / 0.1)), 0 1px 2px -1px var(--tw-shadow-color, rgb(0 0 0 / 0.1))"
    );
    assert_eq!(
        decl_val(&mut ds, "shadow-red-500", "--tw-shadow-color"),
        "color-mix(in oklab, var(--color-red-500) var(--tw-shadow-alpha), transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "text-shadow-sm", "text-shadow"),
        "0px 1px 0px var(--tw-text-shadow-color, rgb(0 0 0 / 0.075)), 0px 1px 1px var(--tw-text-shadow-color, rgb(0 0 0 / 0.075)), 0px 2px 2px var(--tw-text-shadow-color, rgb(0 0 0 / 0.075))"
    );
    assert_eq!(
        decl_val(&mut ds, "drop-shadow-md", "--tw-drop-shadow-size"),
        "drop-shadow(0 3px 3px var(--tw-drop-shadow-color, rgb(0 0 0 / 0.12)))"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[0.31]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) 31%, transparent)"
    );
    for opaque in ["bg-red-500/100", "bg-red-500/[1]", "bg-red-500/[100%]"] {
        assert_eq!(
            decl_val(&mut ds, opaque, "background-color"),
            "var(--color-red-500)",
            "`{opaque}` must short-circuit 100% opacity"
        );
    }
    assert_eq!(
        decl_val(&mut ds, "bg-radial", "--tw-gradient-position"),
        "in oklab"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-radial", "background-image"),
        "radial-gradient(var(--tw-gradient-stops))"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-conic", "--tw-gradient-position"),
        "in oklab"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-conic", "background-image"),
        "conic-gradient(var(--tw-gradient-stops))"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "bg-linear-[90deg,transparent,var(--sheen),transparent]",
            "--tw-gradient-position"
        ),
        "90deg,transparent,var(--sheen),transparent"
    );
    assert_eq!(
        decl_val(
            &mut ds,
            "bg-linear-[90deg,transparent,var(--sheen),transparent]",
            "background-image"
        ),
        "linear-gradient(var(--tw-gradient-stops,90deg,transparent,var(--sheen),transparent))"
    );

    // 8. 端到端编译 `SettingsCard`（完整语义主题覆盖 + 全部工具类）。
    let mut settings_ds = DesignSystem::with_theme_overrides(&[
        ("--color-border", "oklch(0.92 0.01 260)"),
        ("--color-card", "oklch(1 0 0)"),
        ("--color-card-foreground", "oklch(0.18 0.02 260)"),
        ("--color-ring", "oklch(0.62 0.18 250)"),
        ("--color-brand", "oklch(0.62 0.18 250)"),
        ("--color-muted", "oklch(0.95 0.01 260)"),
        ("--color-muted-foreground", "oklch(0.55 0.02 260)"),
        ("--color-accent", "oklch(0.94 0.02 250)"),
        ("--color-input", "oklch(0.88 0.01 260)"),
        ("--color-background", "oklch(1 0 0)"),
    ]);
    let settings_card_utilities = [
        "@container",
        "flex",
        "flex-col",
        "gap-4",
        "rounded-xl",
        "border",
        "border-border",
        "bg-card",
        "p-5",
        "text-card-foreground",
        "shadow-sm",
        "hover:border-ring/60",
        "data-[state=open]:border-brand",
        "data-[state=open]:shadow-lg",
        "@md:flex-row",
        "gap-1",
        "text-base",
        "font-semibold",
        "text-sm",
        "text-muted-foreground",
        "grid",
        "gap-x-3",
        "gap-y-2",
        "items-center",
        "gap-3",
        "rounded-md",
        "px-2",
        "py-1.5",
        "hover:bg-accent/50",
        "has-[:checked]:text-brand",
        "group-hover:underline",
        "sr-only",
        "relative",
        "h-5",
        "w-9",
        "rounded-full",
        "bg-input",
        "transition-colors",
        "peer-checked:bg-brand",
        "peer-focus-visible:ring-2",
        "peer-focus-visible:ring-ring",
        "absolute",
        "top-0.5",
        "left-0.5",
        "size-4",
        "bg-background",
        "transition-transform",
        "group-has-[:checked]:translate-x-4",
        "rotate-180",
        "rotate-0",
        "h-1.5",
        "w-full",
        "overflow-hidden",
        "bg-muted",
        "h-full",
        "bg-brand",
        "transition-[width]",
        "w-[13.5rem]",
        "p-3",
        "text-xs",
    ];
    for cls in settings_card_utilities {
        assert!(
            settings_ds.compile_candidate(cls).is_some(),
            "SettingsCard utility `{cls}` failed to compile"
        );
    }
    for hook in ["card", "group", "peer"] {
        assert!(
            settings_ds.compile_candidate(hook).is_none(),
            "non-utility class hook `{hook}` must not compile as a utility"
        );
    }
}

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
        find_decl(&compiled.nodes, prop)
            .unwrap_or_else(|| panic!("missing `{prop}` in `{cls}`: {:?}", compiled.nodes))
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
    for (cls, expected_step) in [
        ("box-content", "S02"),
        ("box-border", "S02"),
        ("flex-[2_2_100px]", "S02"),
        ("pointer-events-none", "S04"),
        ("blur-[4px]", "S05"),
        ("brightness-[150%]", "S05"),
        ("contrast-[125%]", "S05"),
        ("saturate-[150%]", "S05"),
        ("hue-rotate-[30deg]", "S05"),
        ("skew-x-[10deg]", "S03"),
        ("skew-y-[10deg]", "S03"),
        ("skew-[10deg]", "S03"),
        ("border-t", "S03"),
        ("border-x", "S03"),
        ("bg-none", "S03"),
    ] {
        let err = ds
            .compile_checked(cls, CapabilityMatrix::CURRENT)
            .expect_err(&format!("expected CURRENT to defer `{cls}`"));
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step, .. } if step == expected_step),
            "`{cls}` should be Deferred({expected_step}), got {:?}",
            err.status
        );
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some()
        );
    }
    assert!(matches!(
        ds.compile_checked("divide-red-500", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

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
        "bg-linear-to-r/bogus",
        "bg-linear-[90deg]/oklab",
        "bg-linear-[90deg,red,blue]/bogus",
        "font-sans/foo",
        "font-bold/50",
        "font-[700]/6",
        "bg-red-500/[1e308]",
    ] {
        assert!(
            ds.compile_candidate(invalid_cls).is_none(),
            "`{invalid_cls}` must be rejected (compile to None)"
        );
    }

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
        "color-mix(in oklab, var(--color-red-500) 99.99999999%, transparent)"
    );

    // 8. `@supports` 静态求值与裁剪（真分支校验主体，假分支静态置空）。
    let active_sup = ds
        .compile_checked("supports-[display:grid]:p-4", CapabilityMatrix::CURRENT)
        .unwrap()
        .unwrap();
    assert!(active_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(!active_sup.nodes.is_empty());

    let escaped_sel_sup = ds
        .compile_checked(
            r"supports-[selector(.sm\:flex)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(escaped_sel_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(!escaped_sel_sup.nodes.is_empty());

    let false_sup = ds
        .compile_checked("supports-[display:bogus]:p-4", CapabilityMatrix::CURRENT)
        .unwrap()
        .unwrap();
    assert!(!false_sup.supports_active(CapabilityMatrix::CURRENT));
    assert!(false_sup.nodes.is_empty());

    let guarded_deferred = ds
        .compile_checked(
            "supports-[backdrop-filter:blur(8px)]:backdrop-blur-md",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(!guarded_deferred.supports_active(CapabilityMatrix::CURRENT));
    assert!(guarded_deferred.nodes.is_empty());

    assert!(matches!(
        ds.compile_checked(
            "supports-[display:grid]:backdrop-blur-md",
            CapabilityMatrix::CURRENT
        )
        .unwrap_err()
        .status,
        CapabilityStatus::Deferred { step: "S09", .. }
    ));

    // 9. `container` 工具跟随主题自定义断点动态展开。
    let mut custom_bp_ds = DesignSystem::with_theme_overrides(&[("--breakpoint-xs", "20rem")]);
    let container_compiled = custom_bp_ds.compile_candidate("container").unwrap();
    let media_params: Vec<&str> = container_compiled
        .nodes
        .iter()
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
            .nodes
            .iter()
            .find_map(|n| match n {
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } if property == prop => Some(v.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{cls}` missing `{prop}` in {:?}", compiled.nodes))
    };

    // 1. 多字节 UTF-8 在 `shadow-[...]` 中不再于 `is_shadow_var` 触发字节切片 panic。
    let utf8_shadow = ds.compile_candidate("shadow-[0_0_aéé]").unwrap();
    assert!(!utf8_shadow.nodes.is_empty());

    // 2. 任意透明度修饰符拒绝非法标识、规范化 `[-0]` / `[-0%]`，放行 `var()` / `calc()`。
    for bad in [
        "bg-red-500/[foo]",
        "bg-red-500/[foo%]",
        "shadow-sm/[foo]",
        "bg-linear-to-r/none",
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
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[-0]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) 0%, transparent)"
    );
    assert_eq!(
        decl_val(&mut ds, "bg-red-500/[-0%]", "background-color"),
        "color-mix(in oklab, var(--color-red-500) 0%, transparent)"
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

    // 3. 阴影 `/100`、`/[100%]`、`/[1]` 仍显式发出 `--tw-*-alpha: 100%`（与 Tailwind 4.3.5 一致）。
    for (cls, alpha_prop, shadow_prop) in [
        ("shadow-sm/100", "--tw-shadow-alpha", "--tw-shadow"),
        ("shadow-sm/[100%]", "--tw-shadow-alpha", "--tw-shadow"),
        ("shadow-sm/[1]", "--tw-shadow-alpha", "--tw-shadow"),
        (
            "inset-shadow-sm/100",
            "--tw-inset-shadow-alpha",
            "--tw-inset-shadow",
        ),
        (
            "text-shadow-sm/100",
            "--tw-text-shadow-alpha",
            "text-shadow",
        ),
    ] {
        assert_eq!(decl_val(&mut ds, cls, alpha_prop), "100%");
        assert!(
            decl_val(&mut ds, cls, shadow_prop).contains("/ 100%)"),
            "`{cls}` should embed `/ 100%)` fallback alpha"
        );
    }

    // 4. `not-supports-*`、`not-[@supports(...)]` 与混合大小写 `[@Supports(...)]` 正确取反和静态裁剪。
    let not_sup_active = ds
        .compile_checked(
            "not-supports-[backdrop-filter:blur(8px)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(not_sup_active.supports_active(CapabilityMatrix::CURRENT));
    assert!(!not_sup_active.nodes.is_empty());

    assert!(matches!(
        ds.compile_checked(
            "not-supports-[backdrop-filter:blur(8px)]:backdrop-blur-md",
            CapabilityMatrix::CURRENT,
        )
        .unwrap_err()
        .status,
        CapabilityStatus::Deferred { step: "S09", .. }
    ));

    let not_sup_pruned = ds
        .compile_checked(
            "not-supports-[display:grid]:backdrop-blur-md",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(!not_sup_pruned.supports_active(CapabilityMatrix::CURRENT));
    assert!(not_sup_pruned.nodes.is_empty());

    let not_arb_sup_active = ds
        .compile_checked(
            "not-[@supports(backdrop-filter:blur(8px))]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(not_arb_sup_active.supports_active(CapabilityMatrix::CURRENT));
    assert!(!not_arb_sup_active.nodes.is_empty());

    let mixed_case_pruned = ds
        .compile_checked("[@Supports(display:bogus)]:p-4", CapabilityMatrix::CURRENT)
        .unwrap()
        .unwrap();
    assert!(!mixed_case_pruned.supports_active(CapabilityMatrix::CURRENT));
    assert!(mixed_case_pruned.nodes.is_empty());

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
        "@container-[inline-size]/card",
    ] {
        assert!(
            ds.compile_checked(ok_s01, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_s01}` should pass S01 CURRENT"
        );
    }
    assert!(matches!(
        ds.compile_checked("whitespace-pre", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
}

#[test]
fn at_rule_injection_compound_and_grammar_regressions() {
    let mut ds = DesignSystem::new();

    // 1. 任意 `@` 规则花括号/分号注入绕过必须被闭默认拒绝。
    for injected in [
        "[@starting-style{}@media(width>=1px)]:p-4",
        "not-[@media(width>=1px){}]:p-4",
        "[@media(prefers-color-scheme:neon){}@media(width>=1px)]:p-4",
        "[@media(width>=var(--bp)){}@media(width>=1px)]:p-4",
        "[@container(width>=var(--bp)){}@media(width>=1px)]:p-4",
        "[@media(width>=1px){}@supports(display:bogus)]:p-4",
        "[@supports(display:flex){}@media(width>=1px)]:p-4",
        "[@starting-style_foo]:p-4",
    ] {
        let err = ds
            .compile_checked(injected, CapabilityMatrix::CURRENT)
            .expect_err(&format!("injected at-rule `{injected}` must be rejected"));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{injected}` should be Unsupported, got {:?}",
            err.status
        );
    }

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
        "bg-red-500/[50_%]",
    ] {
        assert!(
            ds.compile_candidate(bad_compound).is_none(),
            "`{bad_compound}` must compile to None"
        );
    }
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

    // 4. `container` 无 `/` 简写与 `line-clamp-2` 均按步骤延后，非法过渡/阴影/无单位 0 均被拒绝。
    assert!(matches!(
        ds.compile_checked("[container:inline-size]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S02", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[container:sidebar]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S02", .. }
    ));
    assert!(matches!(
        ds.compile_checked("line-clamp-2", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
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
        "[@supports/*x*/(backdrop-filter:blur(8px))]:backdrop-blur-md",
    ] {
        let compiled = ds
            .compile_checked(pruned_sup, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{pruned_sup}` should statically prune, got {e}"))
            .unwrap();
        assert!(
            !compiled.supports_active(CapabilityMatrix::CURRENT) && compiled.nodes.is_empty(),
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
    // 顶层 `{` 注入被拒为 Unsupported；顶层 `;` 在候选解析阶段即被拒绝（与 Tailwind 4.3.5 一致）。
    assert!(matches!(
        ds.compile_checked(
            "[@supports_(display:flex)_{_.x_{_color:red_}_}]:p-4",
            CapabilityMatrix::CURRENT
        )
        .unwrap_err()
        .status,
        CapabilityStatus::Unsupported { .. }
    ));
    for bad_semi_sup in [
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
        !ds.compile_checked("supports-[--a:1{}]:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap()
            .nodes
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
            compiled.nodes.is_empty(),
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
    // `space-*-reverse` / `divide-*-reverse` 受限于 `:where(& > :not(:last-child))` 组合器（与 `divide-red-500` 同属 `Unsupported`），
    // 直接写入对应 `--tw-*` 槽位也由内部槽门禁延后。
    for restricted_reverse in ["space-x-reverse", "space-y-reverse", "divide-x-reverse"] {
        assert!(matches!(
            ds.compile_checked(restricted_reverse, CapabilityMatrix::CURRENT)
                .unwrap_err()
                .status,
            CapabilityStatus::Unsupported { .. }
        ));
    }
    for (deferred_tw, expected_step) in [
        ("[--tw-space-x-reverse:1]", "S02"),
        ("[--tw-space-y-reverse:1]", "S02"),
        ("from-red-500", "S03"),
        ("via-blue-500", "S03"),
        ("to-green-500", "S03"),
        ("shadow-red-500", "S03"),
        ("inset-shadow-red-500", "S03"),
        ("text-shadow-red-500", "S03"),
        ("ring-red-500", "S03"),
        ("ring-inset", "S03"),
        ("ring-offset-2", "S03"),
        ("ring-offset-[2px]", "S03"),
        ("ring-offset-white", "S03"),
        ("[--tw-divide-x-reverse:1]", "S03"),
        ("snap-mandatory", "S06"),
        ("snap-proximity", "S06"),
    ] {
        let err = ds
            .compile_checked(deferred_tw, CapabilityMatrix::CURRENT)
            .expect_err(&format!("`{deferred_tw}` must be deferred in S01"));
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step, .. } if step == expected_step),
            "`{deferred_tw}` should be Deferred({expected_step}), got {:?}",
            err.status
        );
    }
    // `ring-offset-[2px]` 归类为宽度而非颜色。
    let ring_off = ds.compile_candidate("ring-offset-[2px]").unwrap();
    assert!(ring_off.nodes.iter().any(|n| matches!(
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
