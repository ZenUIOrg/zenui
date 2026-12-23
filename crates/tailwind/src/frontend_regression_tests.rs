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

    // S02 解锁项在 CURRENT 下应正常通过。
    for ok_s02 in [
        "m-4",
        "-mx-2",
        "mx-auto",
        "ms-2",
        "me-4",
        "block",
        "flow-root",
        "w-min",
        "w-max",
        "w-fit",
        "flex-auto",
        "basis-1/2",
        "font-sans",
        "[color-scheme:dark]",
        "fixed",
        "visible",
        "invisible",
        "collapse",
        "float-left",
        "float-start",
        "clear-both",
        "order-2",
        "content-between",
        "justify-items-center",
        "justify-self-end",
        "place-items-center",
        "overflow-clip",
        "space-x-4",
        "space-y-2",
        "space-x-reverse",
    ] {
        assert!(
            ds.compile_checked(ok_s02, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("S02 utility `{ok_s02}` rejected: {err}"))
                .is_some(),
            "`{ok_s02}` should compile in S02"
        );
    }

    for ok_s03 in [
        "shadow-sm",
        "before:content-['x']",
        "placeholder-red-500",
        "[&::before]:p-4",
        "skew-x-6",
        "skew-y-12",
        "overline",
        "[background:red_no-repeat]",
        "[border-radius:4px_8px]",
        "[text-decoration:underline_dashed_red]",
        "[box-shadow:inset_0_2px_4px_#000]",
        "[forced-color-adjust:none]",
    ] {
        assert!(
            ds.compile_checked(ok_s03, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("S03 utility `{ok_s03}` rejected: {err}"))
                .is_some(),
            "`{ok_s03}` should compile in S03"
        );
    }

    for ok_s05 in [
        "blur-sm",
        "blur-none",
        "brightness-125",
        "contrast-75",
        "grayscale",
        "hue-rotate-90",
        "-hue-rotate-30",
        "invert",
        "saturate-150",
        "sepia",
        "drop-shadow-md",
        "drop-shadow-none",
        "mix-blend-multiply",
        "mix-blend-plus-lighter",
        "bg-blend-overlay",
    ] {
        assert!(
            ds.compile_checked(ok_s05, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("S05 utility `{ok_s05}` rejected: {err}"))
                .is_some(),
            "`{ok_s05}` should compile in S05"
        );
    }

    // S06 动效与 `@starting-style` 工具类在 CURRENT 中放行。
    for ok_s06 in [
        "starting:opacity-0",
        "[@starting-style]:opacity-0",
        "transition-[width]",
        "[transition:150ms_ease]",
        "delay-100",
        "delay-[250ms]",
        "transition-discrete",
        "transition-normal",
        "animate-ping",
        "animate-bounce",
        "animate-[fade_200ms_ease_forwards]",
        "ease-[steps(4,end)]",
        "ease-[linear(0,0.5,1)]",
    ] {
        assert!(
            ds.compile_checked(ok_s06, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("S06 utility `{ok_s06}` rejected: {err}"))
                .is_some(),
            "`{ok_s06}` should compile in S06"
        );
    }

    // S08 文本引擎扩展工具类在 CURRENT 中放行（含成对遗留供应商前缀剥离的 `hyphens-*` / `antialiased`）。
    for ok_s08 in [
        "text-balance",
        "text-pretty",
        "text-justify",
        "whitespace-pre",
        "whitespace-pre-line",
        "whitespace-pre-wrap",
        "whitespace-break-spaces",
        "uppercase",
        "lowercase",
        "capitalize",
        "normal-case",
        "indent-4",
        "-indent-px",
        "tab-4",
        "tab-[10px]",
        "hyphens-none",
        "hyphens-manual",
        "hyphens-auto",
        "antialiased",
        "subpixel-antialiased",
        "font-features-[\"smcp\"]",
        "[font:italic_bold_16px/1.5_sans-serif]",
        "[font-variant-caps:small-caps]",
        "[text-overflow:\"...\"]",
        "[word-spacing:4px]",
        "[-webkit-font-smoothing:none]",
    ] {
        assert!(
            ds.compile_checked(ok_s08, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("S08 utility `{ok_s08}` rejected: {err}"))
                .is_some(),
            "`{ok_s08}` should compile in S08"
        );
    }

    // 独立遗留供应商前缀（未与标准属性成对）及 SVG 专用 `mask-type` 在 CURRENT 中闭默认拒绝。
    for bad_vendor in [
        "[-webkit-hyphens:auto]",
        "[-moz-osx-font-smoothing:grayscale]",
        "[-webkit-backdrop-filter:blur(8px)]",
        "mask-type-luminance",
        "mask-[url(https://example.com/a.svg)]",
        "backdrop-filter-[url(#f)]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_vendor, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "standalone legacy vendor prefix or unsupported S09 syntax `{bad_vendor}` must remain Unsupported in CURRENT"
        );
    }

    // `backdrop-*` 与 `mask-*` 工具族在 CURRENT 中放行。
    for ok_s09 in [
        "backdrop-blur-sm",
        "[backdrop-filter:blur(8px)]",
        "mask-t-from-50%",
        "mask-luminance",
        "mask-intersect",
    ] {
        assert!(
            ds.compile_checked(ok_s09, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("S09 utility `{ok_s09}` rejected: {err}"))
                .is_some(),
            "`{ok_s09}` should compile in CURRENT"
        );
    }

    // 滚动行为与滚动条样式扩展工具族在 CURRENT 中放行。
    for ok_scroll in [
        "scroll-m-2",
        "scroll-px-4",
        "snap-x",
        "snap-mandatory",
        "snap-start",
        "snap-always",
        "overscroll-contain",
        "scroll-smooth",
        "scrollbar-thumb-red-500",
        "scrollbar-track-blue-500",
        "[scrollbar-gutter:stable_both-edges]",
    ] {
        assert!(
            ds.compile_checked(ok_scroll, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("scroll utility `{ok_scroll}` rejected: {err}"))
                .is_some(),
            "`{ok_scroll}` should compile in CURRENT"
        );
    }

    // `contain`、`will-change` 与 `all` 在 CURRENT 中全量放行；冲突/非法取值与永久不支持项仍显式拒绝。
    for ok_containment in [
        "contain-none",
        "contain-content",
        "contain-strict",
        "contain-size",
        "contain-inline-size",
        "contain-layout",
        "contain-paint",
        "contain-style",
        "contain-[layout_paint]",
        "will-change-auto",
        "will-change-scroll",
        "will-change-contents",
        "will-change-transform",
        "will-change-[opacity,transform]",
        "[will-change:transform]",
        "[all:unset]",
        "[all:initial]",
        "[all:inherit]",
    ] {
        assert!(
            ds.compile_checked(ok_containment, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|err| panic!("`{ok_containment}` rejected in CURRENT: {err}"))
                .is_some(),
            "`{ok_containment}` should compile in CURRENT"
        );
    }
    for bad_containment in [
        "contain-[size_inline-size]",
        "contain-[strict_layout]",
        "will-change-[none]",
        "will-change-[perspective]",
        "[all:none]",
        "border-spacing-2",
    ] {
        let err = ds
            .compile_checked(bad_containment, CapabilityMatrix::CURRENT)
            .expect_err(&format!("expected `{bad_containment}` to fail CURRENT"));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{bad_containment}` expected Unsupported, got {:?}",
            err.status
        );
    }

    // 永久不支持或畸形输入必须闭默认拒绝（fail-closed）并给出建议。
    let unsupported = [
        "inline-flex",
        "[background:url(https://example.com/a_b.png)]",
        "cursor-cell",
        "cursor-copy",
        "cursor-context-menu",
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
        "-100%"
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
fn container_name_preserves_color_collision_casing_and_order_types_resist_dos() {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::sync::Arc;

    use zenui_style::cascade::{
        CapabilityMatrix, ContainerTypeFact, ElementTree, Environment, Facts, FixedPx, Inherited,
        LengthPercentage, NodeFacts, Resolve, StyleLayers, ThemeVars,
    };

    use crate::order::{AstNode, Variant, VariantMask, VariantRegistry, compute_property_sort};

    // 1. Tailwind `@container/Field` 与 `@md/Field:p-4` 在大小写敏感容器匹配下端到端贯通。
    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates_checked(
            &["@container/Field", "@md/Field:p-4", "@md/field:p-8"],
            CapabilityMatrix::CURRENT,
        )
        .unwrap();
    let mut theme_vars = ThemeVars::new();
    theme_vars.insert("--spacing", "0.25rem").unwrap();
    let env = Environment {
        theme_vars: Arc::new(theme_vars),
        ..Environment::new()
    };
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };
    let host_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_class("@container/Field")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(host_tr.style.props.container_name.as_deref(), Some("Field"));

    let mut tree = ElementTree::new();
    let host_id = tree
        .add_node(
            None,
            NodeFacts::new("div").with_container(
                ContainerTypeFact::InlineSize,
                vec![
                    host_tr
                        .style
                        .props
                        .container_name
                        .clone()
                        .unwrap()
                        .to_string(),
                ],
                Some((FixedPx::from_px_i32(500), FixedPx::from_px_i32(200))),
            ),
        )
        .unwrap();
    let child_id = tree
        .add_node(
            Some(host_id),
            NodeFacts::new("div")
                .with_class("@md/Field:p-4")
                .with_class("@md/field:p-8"),
        )
        .unwrap();
    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::in_tree(Arc::new(tree), child_id),
        &Inherited::from_parent(&host_tr.style),
        Some(&host_tr.style),
        &env,
    )
    .unwrap();
    // `@md/Field:p-4` 命中（`16px`），大小写不匹配的 `@md/field:p-8`（`32px`）不命中。
    assert_eq!(
        child_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(16))
    );

    // 2. 100,000 层程序化 `Variant::Compound` 的 `compare`、`==`、`Hash`、`Debug`、`Drop` 均 O(1) 栈安全。
    let build_deep_variant = || {
        let mut v = Variant::Static {
            root: "hover".to_owned(),
        };
        for _ in 0..100_000 {
            v = Variant::Compound {
                root: "group".to_owned(),
                variant: Arc::new(v),
                modifier: None,
            };
        }
        v
    };
    let va = build_deep_variant();
    let vb = build_deep_variant();
    let reg = VariantRegistry::new();
    assert_eq!(reg.compare(Some(&va), Some(&va)), 0);
    let _ = reg.compare(Some(&va), Some(&vb));
    assert_eq!(va, vb);
    let mut ha = DefaultHasher::new();
    let mut hb = DefaultHasher::new();
    va.hash(&mut ha);
    vb.hash(&mut hb);
    assert_eq!(ha.finish(), hb.finish());
    assert!(!format!("{va:?}").is_empty());
    drop(va);
    drop(vb);

    // 3. 100,000 层程序化 `AstNode` 的 `==`、`Clone`、`Debug`、`compute_property_sort`、`Drop` 均 O(1) 栈安全。
    let mut node = AstNode::decl("color", "red");
    for _ in 0..100_000 {
        node = AstNode::rule("&", vec![node]);
    }
    let cloned = node.clone();
    assert_eq!(node, cloned);
    assert_eq!(compute_property_sort(std::slice::from_ref(&node)).count, 1);
    assert!(!format!("{node:?}").is_empty());
    drop(cloned);
    drop(node);

    // 4. `VariantMask::set_bit(usize::MAX)` 稀疏存储无 panic / OOM，保持严格 BigInt 序。
    let empty = VariantMask::empty();
    let mut m0 = VariantMask::empty();
    m0.set_bit(0);
    let mut m_prev = VariantMask::empty();
    m_prev.set_bit(usize::MAX - 1);
    let mut m_max = VariantMask::empty();
    m_max.set_bit(usize::MAX);
    let mut m_max_dup = m_max.clone();
    m_max_dup.set_bit(usize::MAX);
    assert_eq!(m_max, m_max_dup);
    assert!(empty < m0);
    assert!(m0 < m_prev);
    assert!(m_prev < m_max);
    assert!(!m_max.is_zero());
}

#[test]
fn arbitrary_variant_ampersand_and_compound_variants_match_tailwind_4_3_5_end_to_end() {
    use std::sync::Arc;
    use zenui_style::cascade::{
        ElementTree, Environment, Facts, Inherited, NodeFacts, Resolve, StyleLayers,
    };

    let env = Environment::full_cascade();

    // 1. Plain arbitrary variant with quoted/escaped `&` compiles as descendant (`& ...`) and
    //    NEVER leaks globally; `[&[data-x="&"]]` matches self.
    let resolve_pair = |cls: &str, tree: Arc<ElementTree>, target| {
        let mut ds = DesignSystem::new();
        let lowered = ds
            .lower_candidates_checked(&[cls], CapabilityMatrix::FULL_CASCADE)
            .expect(cls);
        let layers = StyleLayers {
            utilities: &[&lowered.sheet],
            ..StyleLayers::EMPTY
        };
        let facts = Facts::in_tree(tree, target);
        Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::default(), None, &env)
            .expect("resolve")
            .computed_value("z-index")
    };

    for desc_cls in [
        r#"[[data-x="&"]]:z-10"#,
        r#"[[data-x='&']]:z-10"#,
        r#"[[data-x="a&b"]]:z-10"#,
        r#"[[data-x=\&]]:z-10"#,
        r#"[div[data-x="&"]]:z-10"#,
    ] {
        let attr_val = if desc_cls.contains("a&b") { "a&b" } else { "&" };
        let mut tree = ElementTree::new();
        let host = tree
            .add_node(
                None,
                NodeFacts::new("div")
                    .with_class(desc_cls)
                    .with_attr("data-x", attr_val),
            )
            .expect("host");
        let child = tree
            .add_node(
                Some(host),
                NodeFacts::new("div").with_attr("data-x", attr_val),
            )
            .expect("child");
        let unrelated = tree
            .add_node(None, NodeFacts::new("div").with_attr("data-x", attr_val))
            .expect("unrelated");
        let tree = Arc::new(tree);
        assert_eq!(
            resolve_pair(desc_cls, tree.clone(), child),
            "10",
            "descendant must match for `{desc_cls}`"
        );
        assert_eq!(
            resolve_pair(desc_cls, tree.clone(), host),
            "auto",
            "host must not self-match for `{desc_cls}`"
        );
        assert_eq!(
            resolve_pair(desc_cls, tree, unrelated),
            "auto",
            "unrelated must not leak for `{desc_cls}`"
        );
    }

    // Unquoted `[[data-x=&]]:z-10` compiles with selector `[data-x=&]` (not `&:is(...)`) matching
    // Tailwind 4.3.5, and Chrome 158 / CSS Selectors 4 drops `[data-x=&]` as an invalid selector.
    {
        let cls = "[[data-x=&]]:z-10";
        let mut ds = DesignSystem::new();
        let compiled = ds.compile_candidate(cls).expect("compile unquoted amp");
        let rendered = format!("{compiled:?}");
        assert!(
            rendered.contains("[data-x=&]") && !rendered.contains("&:is([data-x=&])"),
            "expected raw `[data-x=&]` rule matching Tailwind 4.3.5, got `{rendered}`"
        );
        let mut tree = ElementTree::new();
        let host = tree
            .add_node(
                None,
                NodeFacts::new("div")
                    .with_class(cls)
                    .with_attr("data-x", "&"),
            )
            .expect("host");
        let child = tree
            .add_node(Some(host), NodeFacts::new("div").with_attr("data-x", "&"))
            .expect("child");
        let tree = Arc::new(tree);
        assert_eq!(resolve_pair(cls, tree.clone(), host), "auto");
        assert_eq!(resolve_pair(cls, tree, child), "auto");
    }

    // Self-matching `[&[data-x="&"]]:z-10` matches self only.
    {
        let cls = r#"[&[data-x="&"]]:z-10"#;
        let mut tree = ElementTree::new();
        let host = tree
            .add_node(
                None,
                NodeFacts::new("div")
                    .with_class(cls)
                    .with_attr("data-x", "&"),
            )
            .expect("host");
        let other = tree
            .add_node(None, NodeFacts::new("div").with_attr("data-x", "&"))
            .expect("other");
        let tree = Arc::new(tree);
        assert_eq!(resolve_pair(cls, tree.clone(), host), "10");
        assert_eq!(resolve_pair(cls, tree, other), "auto");
    }

    // 2. Compound variants (`has`/`group-has`/`peer-has`/`not`/`in`) literally replace `&` -> `*`
    //    and strip redundant compound-leading `*+`, matching Tailwind 4.3.5.
    for cls in [r#"has-[[data-x="&"]]:z-10"#, r#"has-[>[data-x="&"]]:z-10"#] {
        let mut tree = ElementTree::new();
        let host_star = tree
            .add_node(None, NodeFacts::new("div").with_class(cls))
            .expect("host_star");
        tree.add_node(
            Some(host_star),
            NodeFacts::new("span").with_attr("data-x", "*"),
        )
        .expect("span_star");
        let host_amp = tree
            .add_node(None, NodeFacts::new("div").with_class(cls))
            .expect("host_amp");
        tree.add_node(
            Some(host_amp),
            NodeFacts::new("span").with_attr("data-x", "&"),
        )
        .expect("span_amp");
        let tree = Arc::new(tree);
        assert_eq!(
            resolve_pair(cls, tree.clone(), host_star),
            "10",
            "`{cls}` must match data-x=*"
        );
        assert_eq!(
            resolve_pair(cls, tree, host_amp),
            "auto",
            "`{cls}` must not match data-x=&"
        );
    }

    // `group-has-[&[data-x="&"]]:z-10` and `peer-has-[[data-x="&"]]:z-10` match `data-x="*"`!
    {
        let cls = r#"group-has-[&[data-x="&"]]:z-10"#;
        let mut tree = ElementTree::new();
        let grp_star = tree
            .add_node(None, NodeFacts::new("div").with_class("group"))
            .expect("grp_star");
        let child_star = tree
            .add_node(Some(grp_star), NodeFacts::new("div").with_class(cls))
            .expect("child_star");
        tree.add_node(
            Some(grp_star),
            NodeFacts::new("span").with_attr("data-x", "*"),
        )
        .expect("span_star");
        let grp_amp = tree
            .add_node(None, NodeFacts::new("div").with_class("group"))
            .expect("grp_amp");
        let child_amp = tree
            .add_node(Some(grp_amp), NodeFacts::new("div").with_class(cls))
            .expect("child_amp");
        tree.add_node(
            Some(grp_amp),
            NodeFacts::new("span").with_attr("data-x", "&"),
        )
        .expect("span_amp");
        let tree = Arc::new(tree);
        assert_eq!(resolve_pair(cls, tree.clone(), child_star), "10");
        assert_eq!(resolve_pair(cls, tree, child_amp), "auto");
    }
    {
        let cls = r#"peer-has-[[data-x="&"]]:z-10"#;
        let mut tree = ElementTree::new();
        let root = tree.add_node(None, NodeFacts::new("div")).expect("root");
        let peer = tree
            .add_node(Some(root), NodeFacts::new("div").with_class("peer"))
            .expect("peer");
        tree.add_node(Some(peer), NodeFacts::new("span").with_attr("data-x", "*"))
            .expect("span");
        let target = tree
            .add_node(Some(root), NodeFacts::new("div").with_class(cls))
            .expect("target");
        let tree = Arc::new(tree);
        assert_eq!(resolve_pair(cls, tree, target), "10");
    }

    // `group-[[data-x="&"]]:z-10` / `peer-[[data-x="&"]]:z-10` / `group-[&[data-x="&"]]:z-10`
    // literally replace `&` with `:where(.group)` / `:where(.peer)` matching Tailwind 4.3.5.
    {
        let cls = r#"group-[&[data-x="&"]]:z-10"#;
        let mut tree = ElementTree::new();
        let grp = tree
            .add_node(
                None,
                NodeFacts::new("div")
                    .with_class("group")
                    .with_attr("data-x", ":where(.group)"),
            )
            .expect("grp");
        let child = tree
            .add_node(Some(grp), NodeFacts::new("div").with_class(cls))
            .expect("child");
        let grp_amp = tree
            .add_node(
                None,
                NodeFacts::new("div")
                    .with_class("group")
                    .with_attr("data-x", "&"),
            )
            .expect("grp_amp");
        let child_amp = tree
            .add_node(Some(grp_amp), NodeFacts::new("div").with_class(cls))
            .expect("child_amp");
        let tree = Arc::new(tree);
        assert_eq!(resolve_pair(cls, tree.clone(), child), "10");
        assert_eq!(resolve_pair(cls, tree, child_amp), "auto");
    }

    // `not-[[data-x="&"]]:z-10`, `in-[[data-x="&"]]:z-10`, and compound-leading `*` stripping.
    {
        let mut ds = DesignSystem::new();
        for cls in [
            r#"not-[[data-x="&"]]:z-10"#,
            r#"in-[[data-x="&"]]:z-10"#,
            "group-has-[&&]:z-10",
            "group-has-[&&.foo]:z-10",
            "group-has-[.a&]:z-10",
            "group-has-[.a&&.b]:z-10",
            "has-[&|div]:z-10",
            "has-[&div]:z-10",
        ] {
            let lowered = ds.lower_candidates_checked(&[cls], CapabilityMatrix::FULL_CASCADE);
            assert!(
                lowered.is_ok(),
                "expected `{cls}` to lower cleanly: {lowered:?}"
            );
        }
    }

    // DoS guard: `group-[&&&...]` hits `MAX_LOWERED_SELECTOR_BYTES` cleanly without panic/OOM.
    {
        let mut ds = DesignSystem::new();
        let huge = format!("group-[{}]:z-10", "&".repeat(5_000));
        assert!(
            ds.lower_candidates_checked(&[huge.as_str()], CapabilityMatrix::FULL_CASCADE)
                .is_err()
        );
    }
}

#[test]
fn tailwind_calc_size_interpolate_size_and_supports_font_functions_resolve_end_to_end() {
    use zenui_style::cascade::{Environment, Facts, Inherited, NodeFacts, Resolve, StyleLayers};

    let env = Environment::full_cascade();
    let classes: Vec<&str> = vec![
        "w-[calc-size(auto,size_+_10px)]",
        "max-w-[calc-size(min-content,size_+_1rem)]",
        "basis-[calc-size(content,size_*_2)]",
        "[interpolate-size:allow-keywords]",
        "supports-[font-tech(variations)]:z-10",
        "supports-[font-format(woff2)]:order-2",
        "supports-[font-format(svg)]:z-50",
    ];
    let mut ds = DesignSystem::new();
    let lowered = ds
        .lower_candidates_checked(&classes, CapabilityMatrix::FULL_CASCADE)
        .expect("lower");
    let layers = StyleLayers {
        utilities: &[&lowered.sheet],
        ..StyleLayers::EMPTY
    };
    let node = NodeFacts::new("div").with_classes(classes);
    let trace = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(node),
        &Inherited::default(),
        None,
        &env,
    )
    .expect("resolve");
    assert_eq!(
        trace.computed_value("width"),
        "calc-size(auto, 10px + size)"
    );
    assert_eq!(
        trace.computed_value("max-width"),
        "calc-size(min-content, 16px + size)"
    );
    assert_eq!(
        trace.computed_value("flex-basis"),
        "calc-size(content, 2 * size)"
    );
    assert_eq!(trace.computed_value("interpolate-size"), "allow-keywords");
    assert_eq!(trace.computed_value("z-index"), "10");
    assert_eq!(trace.computed_value("order"), "2");
}
