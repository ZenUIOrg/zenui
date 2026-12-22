//! Tailwind 前端能力门禁、变体标识与数据类型提示回归测试。

use zenui_style::cascade::{CapabilityMatrix, CapabilityStatus};

use crate::order::AstNode;
use crate::utility::DesignSystem;

#[test]
fn variant_identity_paren_hints_supports_comments_and_tw_slots() {
    let mut ds = DesignSystem::new();

    // 1. 归一化等价的不同任意变体保留各自实例名次（与 Tailwind 4.3.5 `getClassOrder` 一致）。
    let b = "[@media(width>=calc(100%-1rem))]";
    let a = "[@media(width>=calc(100%_-_1rem))]";
    let x = format!("{b}:{a}:p-4");
    let y = format!("{b}:p-4");
    let order_xy = ds.get_class_order(&[&x, &y]);
    assert_eq!(order_xy[0].1, Some(1), "multi-variant `{x}` must rank 1");
    assert_eq!(order_xy[1].1, Some(0), "single-variant `{y}` must rank 0");
    let (_, by_raw) = ds.get_variant_order_by_raw();
    assert_ne!(by_raw[b], by_raw[a]);

    // 2. `(type:--var)` 简写与多声明 `transition-[time:var(--x)]` 显式数据类型门禁。
    for mismatched in [
        "p-(color:--x)",
        "w-(time:--x)",
        "duration-(color:--x)",
        "opacity-(color:--x)",
        "rotate-(color:--x)",
        "scale-x-(length:--x)",
        "translate-x-(color:--x)",
        "z-(color:--x)",
        "rounded-(color:--x)",
        "p-(bogus:--x)",
        "transition-[time:var(--x)]",
        "transition-(time:--x)",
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
        assert!(
            ds.compile_checked(mismatched, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{mismatched}` must keep Tailwind 4.3.5 parity in FULL_CASCADE"
        );
    }
    for matched in [
        "p-(length:--x)",
        "w-(percentage:--x)",
        "w-[length:calc(1px_+_2px)]",
        "duration-(time:--x)",
        "translate-x-(length:--x)",
        "scale-x-(number:--x)",
        "transition-[var(--x)]",
        "transition-(--x)",
    ] {
        assert!(
            ds.compile_checked(matched, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{matched}` should pass CURRENT"
        );
    }

    // 3. 单轴 `--tw-translate-*` / `--tw-scale-*` 拒绝 `none`，但独立 `translate-none`/`scale-none` 保持放行。
    for bad_none in [
        "translate-x-[none]",
        "translate-y-[none]",
        "translate-[none]",
        "scale-x-[none]",
        "scale-y-[none]",
        "[--tw-translate-x:none]",
        "[--tw-scale-x:none]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_none, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_none}` must be rejected in CURRENT"
        );
    }
    for ok_none in ["translate-none", "scale-none"] {
        assert!(
            ds.compile_checked(ok_none, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some()
        );
    }

    // 4. `--tw-*` 内部槽位在直接写入时按目标属性门禁校验（已支持属性放行，未支持步骤延后，非法值拒绝）。
    for ok_slot in [
        "[--tw-border-style:dashed]",
        "[--tw-outline-style:dashed]",
        "[--tw-blur:blur(4px)]",
        "[--tw-saturate:saturate(50%)]",
        "[--tw-backdrop-blur:blur(4px)]",
        "[--tw-mask-linear-position:45deg]",
        "[--tw-mask-linear-from-position:50%]",
        "[--tw-mask-linear-stops:black_0%,transparent_100%]",
        "[--tw-mask-radial-stops:black_0%,transparent_100%]",
        "[--tw-mask-conic-stops:black_0deg,transparent_180deg]",
        "[--tw-scroll-snap-strictness:mandatory]",
        "[--tw-scrollbar-thumb:red]",
        "[--tw-scrollbar-track:transparent]",
        "[--tw-ease:steps(4,end)]",
    ] {
        assert!(
            ds.compile_checked(ok_slot, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{ok_slot}` should pass CURRENT: {e}"))
                .is_some()
        );
    }
    {
        let (slot_cls, expected_step) = ("[--tw-contain-size:size]", "S07");
        let err = ds
            .compile_checked(slot_cls, CapabilityMatrix::CURRENT)
            .unwrap_err();
        assert!(
            matches!(err.status, CapabilityStatus::Deferred { step, .. } if step == expected_step),
            "`{slot_cls}` should be Deferred({expected_step}), got {:?}",
            err.status
        );
    }
    for invalid_slot in [
        "[--tw-outline-style:solid_solid]",
        "[--tw-duration:bogus]",
        "[--tw-font-weight:bogus]",
        "[--tw-mask-linear-position:50%]",
        "[--tw-mask-linear-stops:bogus]",
        "[--tw-mask-radial-stops:bogus]",
        "[--tw-mask-conic-stops:bogus]",
        "[--tw-scroll-snap-strictness:bogus]",
        "[--tw-scroll-snap-strictness:var(--x,bogus)]",
        "[--tw-scrollbar-thumb:bogus]",
    ] {
        assert!(matches!(
            ds.compile_checked(invalid_slot, CapabilityMatrix::CURRENT)
                .unwrap_err()
                .status,
            CapabilityStatus::Unsupported { .. }
        ));
    }

    // 5. 注释分隔 `@supports` 变体不产生假阳性/假阴性，且畸形 `nth-[n-1_2]` 被拒绝。
    for inactive in [
        "supports-[display:fl/*x*/ex]:p-4",
        "supports-[padding:1/*x*/px]:p-4",
        "[@supports_(display:fl/*x*/ex)]:p-4",
        "[@supports_selector(vi/*x*/ew)]:p-4",
    ] {
        let compiled = ds
            .compile_checked(inactive, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap();
        assert!(
            compiled.is_empty(),
            "`{inactive}` must be pruned as inactive in CURRENT"
        );
    }
    let active_border = ds
        .compile_checked(
            "[@supports_(border:1px/*x*/solid/*x*/red)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(!active_border.is_empty());

    for bad_nth in ["nth-[n-1_2]:p-4", "nth-[2n-1_2]:p-4", "nth-[-/*c*/3]:p-4"] {
        assert!(
            matches!(
                ds.compile_checked(bad_nth, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_nth}` must be rejected"
        );
    }

    // 6. `before:content-none` AST 与 Tailwind 4.3.5 一致，引号/转义括号与伴随默认声明无法绕过
    //    数据类型门禁，科学计数法转义维度与自定义属性顶层 `!` 在 `@supports` 变体中被静态裁剪。
    let before_none = ds.compile_candidate("before:content-none").unwrap();
    let before_none_decls: Vec<(&str, Option<&str>)> = before_none
        .all_nodes()
        .filter_map(|n| match n {
            AstNode::Declaration {
                property, value, ..
            } => Some((property.as_str(), value.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(
        before_none_decls,
        vec![
            ("content", Some("var(--tw-content)")),
            ("--tw-content", Some("none")),
            ("content", Some("none")),
        ]
    );
    let before_val = ds.compile_candidate("before:content-['x']").unwrap();
    let before_val_contents = before_val
        .all_nodes()
        .filter(|n| matches!(n, AstNode::Declaration { property, .. } if property == "content"))
        .count();
    assert_eq!(before_val_contents, 1);

    for bypass in [
        r#"p-[color:var(--x,"]")]"#,
        r#"p-[color:var(--x,'a]b')]"#,
        r#"p-[color:var(--x,"[")]"#,
        r#"p-[color:var(--x,"-[")]"#,
        r#"p-[color:var(--x,_\])]"#,
        "transition-(time:--default-transition-duration)",
        "transition-[time:var(--default-transition-duration)]",
        "transition-(easing-function:--default-transition-timing-function)",
        "transition-[time:var(--tw-duration,_var(--default-transition-duration))]",
        "translate-x-[color:var(--tw-translate-y)]",
        "scale-x-[length:var(--tw-scale-y)]",
        "border-[time:var(--tw-border-style)]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bypass, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bypass}` must be rejected in CURRENT"
        );
    }

    for pruned_supports in [
        r"supports-[opacity:0\65_0]:p-4",
        r"[@supports_(padding:1\65_1px)]:p-4",
        "supports-[--x:1_!_bogus]:p-4",
        "supports-[--x:1_!important_bogus]:p-4",
    ] {
        let compiled = ds
            .compile_checked(pruned_supports, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap();
        assert!(
            compiled.is_empty(),
            "`{pruned_supports}` must be statically pruned in CURRENT"
        );
    }

    // 7. `transition-[--]` 在 S06 放行；`object-[length:var(--x)]` 仍被拒绝。
    assert!(
        ds.compile_checked("transition-[--]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        ds.compile_checked("object-[length:var(--x)]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(
        ds.compile_checked("object-[position:var(--x)]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );

    // 8. 顶层 `;` 在候选解析阶段即被拒绝（与 Tailwind 4.3.5 一致），内嵌 `!important` 在 `CURRENT` 被拒；
    // `@starting-style` 注释前奏按词法判空；全量 `--tw-*` 槽穷举拦截；变体缓存饱和闭默认。
    for semi_rejected in [
        "p-[10px;]",
        "[--x:1;]",
        "duration-[150ms;]",
        "[--tw-sort:1;]",
        "[--tw-sort:1;display:inline-flex]",
        "bg-red-500/[50%;]",
        "supports-[(--tokens:{color:red;});]:p-4",
        "supports-[display:flex;color:red]:p-4",
        "supports-[color:red;background:blue]:p-4",
    ] {
        assert!(
            ds.compile_candidate(semi_rejected).is_none(),
            "top-level `;` candidate `{semi_rejected}` must be rejected at parse time"
        );
        assert!(
            ds.compile_checked(semi_rejected, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_none(),
            "`{semi_rejected}` must return Ok(None) in FULL_CASCADE"
        );
        assert!(
            ds.compile_checked(semi_rejected, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_none(),
            "`{semi_rejected}` must return Ok(None) in CURRENT"
        );
    }
    for smuggled in [
        "p-[10px!important]",
        "[--x:1!important]",
        "duration-[150ms!important]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(smuggled, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{smuggled}` must be Unsupported"
        );
    }
    for valid_imp in ["p-4!", "p-[10px]!", "duration-[150ms]!", "[--x:1]!"] {
        assert!(
            ds.compile_checked(valid_imp, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{valid_imp}` should compile cleanly"
        );
    }

    for bad_hint in [
        "z-[number:var(--z)]",
        "z-[custom-ident:var(--z)]",
        "col-start-[custom-ident:var(--c)]",
        "flex-[length:var(--f)]",
        "flex-[percentage:var(--f)]",
        "border-[number:0]",
        "border-[number:var(--w)]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_hint, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_hint}` must be Unsupported in CURRENT"
        );
    }
    for ok_hint in [
        "z-[integer:var(--z)]",
        "border-[line-width:var(--w)]",
        "flex-[number:var(--f)]",
    ] {
        assert!(
            ds.compile_checked(ok_hint, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_hint}` should be accepted in CURRENT"
        );
    }

    assert!(
        ds.compile_checked("[@starting-style/*note*/]:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        ds.compile_checked("[@starting-style_screen]:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

    // 全量 127 个 `TW_PROPERTIES` 槽位均由 `check_tailwind_internal_prop` 显式分类，禁止落入未分类默认放行分支。
    assert_eq!(crate::properties::TW_PROPERTIES.len(), 127);
    for def in crate::properties::TW_PROPERTIES {
        let probe_val = def.initial_value.unwrap_or("1px");
        let res = crate::utility_capability_slots::check_tailwind_internal_prop(
            def.name,
            probe_val,
            CapabilityMatrix::CURRENT,
        );
        assert!(
            !matches!(res, Ok(false)),
            "Tailwind internal property `{}` fell through unclassified",
            def.name
        );
    }
    // `--tw-saturate` 须为合法 `<filter-function>`，裸 `50%` 闭默认拒绝；`saturate(50%)` 放行。
    assert!(matches!(
        ds.compile_checked("[--tw-saturate:50%]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(
        ds.compile_checked("[--tw-saturate:saturate(50%)]", CapabilityMatrix::CURRENT)
            .expect("--tw-saturate filter function should pass CURRENT in S05")
            .is_some()
    );
    assert!(matches!(
        ds.compile_checked("[--tw-backdrop-blur:4px]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));
    assert!(
        ds.compile_checked("[--tw-backdrop-blur:blur(4px)]", CapabilityMatrix::CURRENT)
            .expect("--tw-backdrop-blur filter function should pass CURRENT")
            .is_some()
    );
    assert!(
        ds.compile_checked("[--tw-content:'x']", CapabilityMatrix::CURRENT)
            .expect("--tw-content string should pass CURRENT in S03")
            .is_some()
    );
    assert!(
        ds.compile_checked("[--tw-ordinal:ordinal]", CapabilityMatrix::CURRENT)
            .expect("--tw-ordinal should pass CURRENT in S03")
            .is_some()
    );
    for unsupported_tw_slot in [
        "[--tw-translate-z:4px]",
        "[--tw-rotate-x:45deg]",
        "[--tw-pan-x:pan-x]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(unsupported_tw_slot, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{unsupported_tw_slot}` must be Unsupported in CURRENT"
        );
    }

    // 变体缓存达到容量上限时，不再继续写入缓存（守住内存上界），但合法变体仍按需临时解析并保持
    // 完整级联排序与能力校验，绝不静默丢入 `unknown`。
    let mut capped = DesignSystem::new();
    capped.set_variant_cache_limit_for_test(2);
    assert!(capped.parse_variant("hover").is_some());
    assert!(capped.parse_variant("focus").is_some());
    assert!(capped.parse_variant("active").is_some());
    assert_eq!(capped.get_variant_order_by_raw().1.len(), 2);
    assert!(capped.compile_candidate("active:p-4").is_some());
    assert!(capped.compile_candidate("[&>.a]:p-4").is_some());
    let order = capped.get_class_order(&["p-4", "hover:p-4", "focus:p-4", "active:p-4"]);
    assert_eq!(order[0].1, Some(0));
    assert!(order[1].1.is_some());
    assert!(order[2].1.is_some());
    assert!(order[3].1.is_some());
    assert!(order[1].1 < order[2].1 && order[2].1 < order[3].1);
    let lowered_capped = capped
        .lower_candidates_checked(
            &["active:flex", "p-4", "hover:flex"],
            CapabilityMatrix::CURRENT,
        )
        .expect("saturated cache must still lower valid CURRENT candidates");
    assert!(lowered_capped.unknown.is_empty());
    assert!(
        capped
            .compile_checked("active:inline-flex", CapabilityMatrix::CURRENT)
            .is_err(),
        "saturated cache must still report CapabilityError rather than Ok(None)"
    );

    // 饱和缓存批内排位必须与未饱和实例保持完全一致的右到左解析身份序、复合内层身份序与共享内层修饰符比较：
    for batch in [
        vec![
            "supports-[width:calc(1px+2px)]:supports-[width:calc(1px_+_2px)]:flex",
            "supports-[width:calc(1px+2px)]:flex",
            "supports-[width:calc(1px_+_2px)]:flex",
        ],
        vec![
            "not-supports-[width:calc(1px+2px)]:not-supports-[width:calc(1px_+_2px)]:flex",
            "not-supports-[width:calc(1px+2px)]:flex",
            "not-supports-[width:calc(1px_+_2px)]:flex",
        ],
        vec!["group-[.a]/b:flex", "group-[.a]/a:flex", "group-[.a]:flex"],
    ] {
        let mut fresh = DesignSystem::new();
        let expected = fresh.get_class_order(&batch);
        let mut sat = DesignSystem::new();
        sat.set_variant_cache_limit_for_test(1);
        assert!(sat.parse_variant("hover").is_some());
        let actual = sat.get_class_order(&batch);
        assert_eq!(
            actual, expected,
            "saturated order must match unsaturated for {batch:?}"
        );
        assert_eq!(sat.get_variant_order_by_raw().1.len(), 1);
    }
    // 混合已缓存 + 溢出变体时仍与未饱和实例保持一致：
    let mixed_batch = [
        "supports-[width:calc(1px+2px)]:supports-[width:calc(1px_+_2px)]:flex",
        "supports-[width:calc(1px+2px)]:flex",
        "supports-[width:calc(1px_+_2px)]:flex",
    ];
    let mut fresh_mixed = DesignSystem::new();
    assert!(
        fresh_mixed
            .parse_variant("supports-[width:calc(1px+2px)]")
            .is_some()
    );
    let expected_mixed = fresh_mixed.get_class_order(&mixed_batch);
    let mut sat_mixed = DesignSystem::new();
    sat_mixed.set_variant_cache_limit_for_test(1);
    assert!(
        sat_mixed
            .parse_variant("supports-[width:calc(1px+2px)]")
            .is_some()
    );
    assert_eq!(sat_mixed.get_class_order(&mixed_batch), expected_mixed);

    // 9. `--tw-sort` 不再绕过分号/`!important` 门禁；`aspect-*`/`flex-*` 放行 `var()`/`calc()`；
    // `<integer>` 严格记号校验；`--tw-scale-z` 与自定义属性任意 `<declaration-value>` 边界覆盖。
    for bad_sort in ["[--tw-sort:1!important]", "z-[2.0]", "[--tw-scale-z:bogus]"] {
        assert!(
            matches!(
                ds.compile_checked(bad_sort, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_sort}` must be Unsupported in CURRENT"
        );
    }
    for ok_custom_and_calc in [
        "[--tw-sort:size]",
        "size-4",
        "scale-50",
        "aspect-[var(--w)/var(--h)]",
        "aspect-[calc(16)/9]",
        "flex-[calc(1+1)]",
        "flex-[number:calc(1+1)]",
        "[--tokens:({color:red;})]",
        "[--token:@foo]",
    ] {
        assert!(
            ds.compile_checked(ok_custom_and_calc, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_custom_and_calc}` should compile cleanly in CURRENT"
        );
    }

    // 10. `repeat()`/`steps()` `<integer>` 严格校验；嵌套 `{...;}` `@supports` 变体放行且顶层/未闭合仍拒；
    //     `infer_data_type` 覆盖全量长度单位且区分无单位 `0`；未加引号 `url(...)` 在 `@supports` 中按支持度裁剪。
    for bad_prelude_or_int in ["grid-cols-[repeat(2.0,1fr)]", "ease-[steps(2.0)]"] {
        assert!(
            matches!(
                ds.compile_checked(bad_prelude_or_int, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_prelude_or_int}` must be Unsupported in CURRENT"
        );
    }
    for bad_top_level_brace in [
        "supports-[--tokens:{unclosed]:p-4",
        "supports-[--tokens:{color:red;}]:p-4",
        "[--tokens:{color:red;}]",
        "[@media_screen_{_.x_{_color:red_}_}]:p-4",
    ] {
        assert!(
            ds.compile_checked(bad_top_level_brace, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_none(),
            "`{bad_top_level_brace}` must be rejected at candidate parse time"
        );
    }
    for ok_supports_and_len in [
        "supports-[(--tokens:{color:red;})]:p-4",
        "[@supports_(--tokens:{color:red;})]:p-4",
        "border-[10svmin]",
        "text-[10svmin]",
        "border-[0.0]",
        "border-[+0]",
    ] {
        let compiled = ds
            .compile_checked(ok_supports_and_len, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap();
        assert!(
            !compiled.is_empty(),
            "`{ok_supports_and_len}` should remain active"
        );
    }
    let pruned_url = ds
        .compile_checked(
            "supports-[background-image:url(data:image/png;base64,abc)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .unwrap();
    assert!(
        pruned_url.is_empty(),
        "data-URL background-image `@supports` variant must be pruned cleanly in CURRENT"
    );

    // 11. 与 Tailwind 4.3.5 对齐 `outline-*`/`stroke-*`/`text-*`/`border-*` 的任意值类型路由。
    for (cls, expected_prop, expected_val) in [
        ("outline-[number:0]", "outline-width", "0"),
        ("outline-[number:var(--w)]", "outline-width", "var(--w)"),
        ("outline-[percentage:var(--w)]", "outline-width", "var(--w)"),
        ("stroke-[2]", "stroke-width", "2"),
        ("stroke-[1.5]", "stroke-width", "1.5"),
        ("text-[percentage:var(--fs)]", "font-size", "var(--fs)"),
        ("text-(percentage:--fs)", "font-size", "var(--fs)"),
        ("border-[1px_2px]", "border-width", "1px 2px"),
    ] {
        let compiled = ds
            .compile_checked(cls, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap_or_else(|| panic!("`{cls}` should compile in CURRENT"));
        assert!(
            compiled.all_nodes().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == expected_prop && v == expected_val
            )),
            "`{cls}` should emit `{expected_prop}: {expected_val}`, got {:?}",
            compiled.emissions()
        );
    }
    assert!(
        ds.compile_checked("stroke-[2]/50", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_none()
    );
    for invalid_outline_literal in ["outline-[number:2]", "outline-[percentage:50%]"] {
        assert!(
            ds.compile_checked(invalid_outline_literal, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "`{invalid_outline_literal}` should keep Tailwind 4.3.5 parity in FULL_CASCADE"
        );
        assert!(
            matches!(
                ds.compile_checked(invalid_outline_literal, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{invalid_outline_literal}` must be rejected in CURRENT"
        );
    }

    // 12. `text-*` 全部字号提示在 CURRENT 与前端路由一致；`auto-rows-*`/`auto-cols-*` 任意值与间距倍率可用；
    //     整数 `calc(infinity)` 与非法 `animate-[123px]` 在 CURRENT 被拒绝。
    for (cls, expected_prop, expected_val) in [
        ("text-[size:16px]", "font-size", "16px"),
        ("text-(size:--fs)", "font-size", "var(--fs)"),
        ("text-[absolute-size:large]", "font-size", "large"),
        ("text-[relative-size:larger]", "font-size", "larger"),
        ("text-[absolute-size:var(--fs)]", "font-size", "var(--fs)"),
        ("text-(absolute-size:--fs)", "font-size", "var(--fs)"),
        ("text-[relative-size:var(--fs)]", "font-size", "var(--fs)"),
        ("text-(relative-size:--fs)", "font-size", "var(--fs)"),
        ("auto-rows-[200px]", "grid-auto-rows", "200px"),
        ("auto-cols-[200px]", "grid-auto-columns", "200px"),
        (
            "auto-rows-[minmax(0,2fr)]",
            "grid-auto-rows",
            "minmax(0,2fr)",
        ),
        ("auto-rows-(--row)", "grid-auto-rows", "var(--row)"),
        (
            "auto-cols-4",
            "grid-auto-columns",
            "calc(var(--spacing) * 4)",
        ),
    ] {
        let compiled = ds
            .compile_checked(cls, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap_or_else(|| panic!("`{cls}` should compile in CURRENT"));
        assert!(
            compiled.all_nodes().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == expected_prop && v == expected_val
            )),
            "`{cls}` should emit `{expected_prop}: {expected_val}`, got {:?}",
            compiled.emissions()
        );
    }
    for bad_calc_and_hint in [
        "text-[absolute-size:bogus]",
        "auto-rows-[color:var(--row)]",
        "z-[calc(infinity)]",
        "grid-cols-[repeat(calc(infinity),1fr)]",
        "animate-[123px]",
        // 全量数值/百分比 `calc(infinity)`、`cubic-bezier` 常量 x 越界。
        "ease-[cubic-bezier(calc(-1),0,0,1)]",
        "grow-[calc(infinity)]",
        "shrink-[calc(infinity)]",
        "flex-[calc(infinity)]",
        "aspect-[calc(infinity)]",
        "leading-[calc(infinity)]",
        "font-[number:calc(infinity)]",
        "stroke-[calc(infinity)]",
        "scale-[calc(infinity*1%)]",
        "opacity-[calc(infinity*1%)]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_calc_and_hint, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_calc_and_hint}` must be Unsupported in CURRENT"
        );
    }

    // `outline-[line-width:2px]` 按 Tailwind 4.3.5 落入默认颜色分支 `outline-color: 2px`，在 CURRENT 下被闭默认拒绝；
    // 引号内 `_` 按 Tailwind 4.3.5 还原为空格；`cubic-bezier(calc(0.5),...)` 放行，`linear(...)` 缓动延后至 S06。
    assert!(
        ds.compile_checked("outline-[line-width:2px]", CapabilityMatrix::CURRENT)
            .is_err()
    );
    assert!(
        ds.compile_checked(
            "ease-[cubic-bezier(calc(0.5),0,0,1)]",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_some()
    );
    assert!(
        ds.compile_checked("ease-[linear(0,0.25,1)]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("'Hello_World'"),
        "'Hello World'"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value(r"'Hello\_World'"),
        "'Hello_World'"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("url('a_b.png')"),
        "url('a_b.png')"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("foo_url(a_b.png)"),
        "foo url(a_b.png)"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value(r"foo\_url(a_b.png)"),
        "foo_url(a_b.png)"
    );
    let content_decoded = ds.compile_candidate("content-['Hello_World']").unwrap();
    assert!(content_decoded.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration {
            property,
            value: Some(v),
            ..
        } if property == "--tw-content" && v == "'Hello World'"
    )));
    let font_decoded = ds.compile_candidate("font-['Open_Sans']").unwrap();
    assert!(font_decoded.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration {
            property,
            value: Some(v),
            ..
        } if property == "font-family" && v == "'Open Sans'"
    )));
    let data_variant = ds.parse_variant("data-[state='in_progress']").unwrap();
    assert!(matches!(
        data_variant,
        crate::order::Variant::Functional {
            root,
            value: Some(crate::order::VariantValue { value, .. }),
            ..
        } if root == "data" && value == "state='in progress'"
    ));

    // `supports-*` 包裹前分隔符平衡、`var()` 任意回退值、禁止 `<number> + <percentage>`、
    // 规范数值准入与 Tailwind 4.3.5 S01/常见工具类回归。
    assert!(
        ds.compile_checked(
            "supports-[color:var(--x,@foo)]:p-4",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_some()
    );
    assert!(
        ds.compile_checked(
            "supports-[color:var(--x,{color:red;})]:p-4",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_some()
    );
    assert!(
        ds.compile_checked(
            "supports-[display:flex)and(color:red]:p-4",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_none()
    );
    let synthetic_unbalanced = crate::order::Variant::Functional {
        root: "supports".to_owned(),
        value: Some(crate::order::VariantValue {
            kind: crate::order::VariantValueKind::Arbitrary,
            value: "display:flex)and(color:red".to_owned(),
        }),
        modifier: None,
    };
    assert!(matches!(
        crate::utility_capability::eval_variant_supports(
            &synthetic_unbalanced,
            CapabilityMatrix::CURRENT,
            &crate::utility_capability::ResolvedVariantThresholds::default(),
        )
        .unwrap_err()
        .status,
        CapabilityStatus::Unsupported { .. }
    ));
    for bad_calc_tw in ["opacity-[calc(50%+0.5)]", "scale-[calc(100%+1)]"] {
        assert!(matches!(
            ds.compile_checked(bad_calc_tw, CapabilityMatrix::CURRENT)
                .unwrap_err()
                .status,
            CapabilityStatus::Unsupported { .. }
        ));
    }
    for ok_s01_util in [
        "inset-s-4",
        "inset-e-4",
        "inset-bs-2",
        "inset-be-2",
        "col-auto",
        "col-2",
        "-col-1",
        "col-[1_/_-1]",
        "col-span-[2]",
        "row-2",
        "row-span-[3]",
        "opacity-12.5",
        "bg-red-500/12.5",
    ] {
        assert!(
            ds.compile_checked(ok_s01_util, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_s01_util}` should compile and pass CURRENT"
        );
    }
    assert!(
        ds.compile_checked("order-[5]", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some(),
        "`order-[5]` should pass CURRENT in S02"
    );
    for scroll_tw in ["scroll-mx-4", "-scroll-mt-2", "scroll-px-4"] {
        assert!(
            ds.compile_candidate(scroll_tw).is_some(),
            "`{scroll_tw}` should compile"
        );
    }
    for rejected_num_util in [
        "-scroll-px-4",
        "p-04",
        "p-0.3",
        "z-01",
        "grid-cols-0",
        "grid-rows-0",
        "columns-00",
        "bg-red-500/050",
        "bg-red-500/0.3",
    ] {
        assert!(
            ds.compile_candidate(rejected_num_util).is_none(),
            "`{rejected_num_util}` must not compile as a Tailwind candidate"
        );
    }
}

#[test]
fn non_at_byte_zero_variants_and_post_not_container_modifiers_match_tailwind() {
    let mut ds = DesignSystem::new();

    // 1. 字节 0 非 `@` 的任意变体均按选择器规则编译（含 `group`/`peer`/`has`/`in`/`not`），
    //    并在 `CapabilityMatrix::CURRENT` 下作为非法选择器闭默认报错（不可被当作 `@supports` 误裁剪）。
    let non_at_cases = [
        "[_@media_(width>=1px)_/*&*/]:p-4",
        "[/*x*/@media_(width>=1px)_/*&*/]:p-4",
        "not-[_@media_(width>=1px)_/*&*/]:p-4",
        "[/*x*/@supports_(display:table)_/*&*/]:p-4",
        "group-[/*x*/@media_(width>=1px)_/*&*/]:p-4",
        "group-[_@media_(width>=1px)_/*&*/]:p-4",
        "peer-[/*x*/@media_(width>=1px)_/*&*/]:p-4",
        "has-[/*x*/@media_(width>=1px)_/*&*/]:p-4",
        "in-[/*x*/@media_(width>=1px)_/*&*/]:p-4",
    ];
    for cls in non_at_cases {
        assert!(
            ds.compile_candidate(cls).is_some(),
            "`{cls}` must compile as style rule in FullCascade parity"
        );
        assert!(
            ds.compile_checked(cls, CapabilityMatrix::CURRENT).is_err(),
            "`{cls}` must fail closed under CURRENT selector validation (not prune)"
        );
    }
    let mut order_ds = DesignSystem::new();
    let order = order_ds.get_class_order(&non_at_cases);
    for (cls, rank) in &order {
        assert!(
            rank.is_some(),
            "`{cls}` must receive a non-None get_class_order rank"
        );
    }

    // 字节 0 为 `@` 的 CSS 注释/转义 `@supports` 保持受支持与裁剪语义；外层 `not-` 仍因非精确小写而拒编。
    for ok_at_sup in [
        "[@supports/*x*/(display:flex)]:p-4",
        "[@sup\\70_orts(display:flex)]:p-4",
    ] {
        let compiled = ds
            .compile_checked(ok_at_sup, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap_or_else(|| panic!("`{ok_at_sup}` must compile"));
        assert!(!compiled.is_empty(), "`{ok_at_sup}` must stay active");
    }
    let pruned_at_sup = ds
        .compile_checked(
            "[@supports/*x*/(display:table)]:p-4",
            CapabilityMatrix::CURRENT,
        )
        .unwrap()
        .expect("commented @supports with unsupported decl should compile and prune");
    assert!(pruned_at_sup.is_empty());
    for rejected_not_at in [
        "not-[@supports/*x*/(display:flex)]:p-4",
        "not-[@sup\\70_orts(display:flex)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(rejected_not_at).is_none(),
            "`{rejected_not_at}` must fail compilation"
        );
    }

    // 2. `@*` 容器修饰符按最终 post-`not` `@container` 前奏校验：注释与多词被拒，`not-@md/[not]` 合法。
    for bad_not_container in [
        "not-@md/[/*x*/card]:p-4",
        "not-@md/[card/*x*/]:p-4",
        "not-not-@md/[/*x*/card]:p-4",
        "not-@md/[a_b]:p-4",
        "@md/[card_(width>=1px)_and]:p-4",
    ] {
        assert!(
            ds.compile_candidate(bad_not_container).is_some(),
            "`{bad_not_container}` compiles in Tailwind"
        );
        assert!(
            ds.compile_checked(bad_not_container, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{bad_not_container}` must fail CURRENT post-not container validation"
        );
    }
    assert!(
        ds.compile_checked("not-@md/[not]:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );

    // 3. `CompiledCandidate` 只读访问器、多特性容器诊断语义与人工构造 `relative: true`/修饰符闭默认校验。
    let ok_compiled = ds
        .compile_checked("md:p-4", CapabilityMatrix::CURRENT)
        .unwrap()
        .unwrap();
    assert_eq!(ok_compiled.raw(), "md:p-4");
    assert_eq!(ok_compiled.candidate().variants.len(), 1);
    assert_eq!(ok_compiled.emissions().len(), 1);

    let multi_cq_err = ds
        .compile_checked("@md/[card_(width>=1px)_and]:p-4", CapabilityMatrix::CURRENT)
        .unwrap_err();
    assert!(matches!(
        multi_cq_err.status,
        CapabilityStatus::Unsupported { reason, .. } if reason.contains("single size feature")
    ));

    use crate::order::{Variant, VariantModifier, VariantRegistry, VariantValue, VariantValueKind};
    use crate::utility_capability::{
        ResolvedVariantThresholds, VariantCtx, VariantThresholdLookup,
        check_variant_capability_ctx, eval_variant_supports,
    };
    use std::sync::Arc;

    let reg = VariantRegistry::new();
    let lookup = VariantThresholdLookup::Registry(&reg);
    let rel_hover = Variant::Arbitrary {
        selector: "&:hover".into(),
        relative: true,
    };
    let rel_media = Variant::Arbitrary {
        selector: "@media (width>=1px)".into(),
        relative: true,
    };
    let rel_sup = Variant::Arbitrary {
        selector: "@supports (display:table)".into(),
        relative: true,
    };
    for bad_rel in [
        rel_hover.clone(),
        rel_media.clone(),
        rel_sup.clone(),
        Variant::Compound {
            root: "not".into(),
            variant: Arc::new(rel_hover.clone()),
            modifier: None,
        },
        Variant::Compound {
            root: "not".into(),
            variant: Arc::new(rel_media),
            modifier: None,
        },
        Variant::Compound {
            root: "group".into(),
            variant: Arc::new(rel_hover.clone()),
            modifier: None,
        },
        Variant::Compound {
            root: "peer".into(),
            variant: Arc::new(rel_hover),
            modifier: None,
        },
    ] {
        assert!(
            check_variant_capability_ctx(
                &bad_rel,
                CapabilityMatrix::CURRENT,
                VariantCtx::default(),
                lookup
            )
            .is_err(),
            "synthetic relative variant `{bad_rel:?}` must fail closed outside has/in"
        );
    }
    for ok_rel in ["has-[>view]:p-4", "not-has-[>view]:p-4"] {
        assert!(
            ds.compile_checked(ok_rel, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_rel}` must stay accepted"
        );
    }
    let empty_snap = ResolvedVariantThresholds::default();
    let sup_with_mod = Variant::Functional {
        root: "supports".into(),
        value: Some(VariantValue {
            kind: VariantValueKind::Arbitrary,
            value: "display:table".into(),
        }),
        modifier: Some(VariantModifier {
            value: "foo".into(),
            arbitrary: false,
        }),
    };
    let not_sup_with_mod = Variant::Compound {
        root: "not".into(),
        variant: Arc::new(Variant::Functional {
            root: "supports".into(),
            value: Some(VariantValue {
                kind: VariantValueKind::Arbitrary,
                value: "display:table".into(),
            }),
            modifier: None,
        }),
        modifier: Some(VariantModifier {
            value: "foo".into(),
            arbitrary: false,
        }),
    };
    for bad_sup_fallback in [rel_sup, sup_with_mod, not_sup_with_mod] {
        assert!(
            eval_variant_supports(&bad_sup_fallback, CapabilityMatrix::CURRENT, &empty_snap)
                .is_err(),
            "`{bad_sup_fallback:?}` must fail closed in eval_variant_supports"
        );
    }
}

#[test]
fn saturated_variant_cache_replays_skipped_and_unknown_candidates_identically_to_fresh() {
    use zenui_style::cascade::{Environment, Facts, Inherited, NodeFacts, Resolve, StyleLayers};

    let make_saturated = |limit: usize| -> DesignSystem {
        let mut ds = DesignSystem::new();
        ds.set_variant_cache_limit_for_test(limit);
        assert!(ds.parse_variant("hover").is_some());
        ds
    };
    let resolve_display = |sheet: &zenui_style::cascade::CompiledSheet,
                           classes: &[&str],
                           env: &Environment|
     -> String {
        let mut node = NodeFacts::new("view");
        for &c in classes {
            node = node.with_class(c);
        }
        Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[sheet],
                ..StyleLayers::EMPTY
            },
            &Facts::standalone(node),
            &Inherited::root(env),
            None,
            env,
        )
        .expect("resolve lowered sheet")
        .computed_value("display")
    };

    // 1. Unknown utility with overflow variant warms variant identity before valid compiled candidates.
    let unknown_warmup = [
        "supports-[width:calc(1px+2px)]:unknown-xyz",
        "supports-[width:calc(1px_+_2px)]:grid",
        "supports-[width:calc(1px+2px)]:flex",
    ];
    let mut fresh = DesignSystem::new();
    let mut sat = make_saturated(1);
    let fresh_order = fresh.get_class_order(&unknown_warmup);
    let sat_order = sat.get_class_order(&unknown_warmup);
    assert_eq!(sat_order, fresh_order);
    assert_eq!(sat_order[0].1, None);
    assert_eq!(sat_order[1].1, Some(1));
    assert_eq!(sat_order[2].1, Some(0));

    // End-to-end lowering + cascade resolution: later-ordered `grid` (rank 1) must beat `flex` (rank 0).
    let cur_env = Environment::new();
    let full_env = Environment::full_cascade();
    let fresh_lowered = DesignSystem::new()
        .lower_candidates(&unknown_warmup)
        .expect("fresh lower");
    let sat_lowered = make_saturated(1)
        .lower_candidates(&unknown_warmup)
        .expect("sat lower");
    assert_eq!(
        resolve_display(&sat_lowered.sheet, &unknown_warmup, &full_env),
        "grid"
    );
    assert_eq!(
        resolve_display(&sat_lowered.sheet, &unknown_warmup, &full_env),
        resolve_display(&fresh_lowered.sheet, &unknown_warmup, &full_env)
    );

    let fresh_cur = DesignSystem::new()
        .lower_candidates_checked(&unknown_warmup, CapabilityMatrix::CURRENT)
        .expect("fresh checked lower");
    let sat_cur = make_saturated(1)
        .lower_candidates_checked(&unknown_warmup, CapabilityMatrix::CURRENT)
        .expect("sat checked lower");
    assert_eq!(
        resolve_display(&sat_cur.sheet, &unknown_warmup, &cur_env),
        "grid"
    );
    assert_eq!(
        resolve_display(&sat_cur.sheet, &unknown_warmup, &cur_env),
        resolve_display(&fresh_cur.sheet, &unknown_warmup, &cur_env)
    );

    // 2. Compound inner variant identity warmed by preceding unknown candidate.
    let compound_warmup = [
        "supports-[width:calc(1px+2px)]:unknown-xyz",
        "not-supports-[width:calc(1px_+_2px)]:grid",
        "not-supports-[width:calc(1px+2px)]:flex",
    ];
    assert_eq!(
        make_saturated(1).get_class_order(&compound_warmup),
        DesignSystem::new().get_class_order(&compound_warmup)
    );

    // 3. Right-to-left invalid-variant short-circuit must NOT warm variants to the left of the invalid variant.
    let rtl_short_circuit = [
        "supports-[width:calc(1px+2px)]:bogus-var:flex",
        "supports-[width:calc(1px_+_2px)]:grid",
        "supports-[width:calc(1px+2px)]:flex",
    ];
    let fresh_rtl = DesignSystem::new().get_class_order(&rtl_short_circuit);
    let sat_rtl = make_saturated(1).get_class_order(&rtl_short_circuit);
    assert_eq!(sat_rtl, fresh_rtl);
    assert_eq!(sat_rtl[1].1, Some(0));
    assert_eq!(sat_rtl[2].1, Some(1));

    // 4. Dead `@supports` candidate pruned under CURRENT still warms its right-to-left parsed variants.
    let dead_supports_warmup = [
        "supports-[backdrop-filter:blur(4px)]:supports-[width:calc(1px+2px)]:flex",
        "supports-[width:calc(1px_+_2px)]:grid",
        "supports-[width:calc(1px+2px)]:flex",
    ];
    let fresh_checked = DesignSystem::new()
        .compile_candidates_checked(&dead_supports_warmup, CapabilityMatrix::CURRENT)
        .expect("fresh compile_checked");
    let sat_checked = make_saturated(1)
        .compile_candidates_checked(&dead_supports_warmup, CapabilityMatrix::CURRENT)
        .expect("sat compile_checked");
    assert_eq!(
        sat_checked.iter().map(|e| &e.raw).collect::<Vec<_>>(),
        fresh_checked.iter().map(|e| &e.raw).collect::<Vec<_>>()
    );
    let fresh_checked_lower = DesignSystem::new()
        .lower_candidates_checked(&dead_supports_warmup, CapabilityMatrix::CURRENT)
        .expect("fresh lower_checked");
    let sat_checked_lower = make_saturated(1)
        .lower_candidates_checked(&dead_supports_warmup, CapabilityMatrix::CURRENT)
        .expect("sat lower_checked");
    assert_eq!(
        resolve_display(&sat_checked_lower.sheet, &dead_supports_warmup, &cur_env),
        "grid"
    );
    assert_eq!(
        resolve_display(&sat_checked_lower.sheet, &dead_supports_warmup, &cur_env),
        resolve_display(&fresh_checked_lower.sheet, &dead_supports_warmup, &cur_env)
    );

    // 5. Mid-batch saturation where an unknown candidate fills the last persistent cache slot.
    let mid_batch = [
        "supports-[width:calc(1px+2px)]:unknown-xyz",
        "supports-[width:calc(1px_+_2px)]:grid",
        "supports-[width:calc(1px+2px)]:flex",
    ];
    assert_eq!(
        make_saturated(2).get_class_order(&mid_batch),
        DesignSystem::new().get_class_order(&mid_batch)
    );
}

#[test]
fn scroll_data_type_hints_and_strict_slot_fallbacks_gate_cleanly() {
    let mut ds = DesignSystem::new();
    // Deep nested `var()` fallback chain (depth 30, where O(2^D) would hang at 2^30 calls):
    // the slot gate expands fallbacks in a single linear O(N) pass without exponential blowup.
    let deep_var = format!(
        "[--tw-scrollbar-thumb:{}red{}]",
        "var(--a,".repeat(30),
        ")".repeat(30)
    );
    let mut valid_cases: Vec<&str> = vec![
        "scroll-m-[length:16px]",
        "scroll-m-(length:--gap)",
        "scroll-mt-[length:8px]",
        "scroll-p-[length:16px]",
        "scroll-p-[percentage:10%]",
        "scroll-pt-(length:--header-h)",
        "scroll-pe-(percentage:--pad)",
        "[--tw-scrollbar-thumb:var(--x,#ff0000)]",
        "[--tw-scrollbar-track:var(--a,var(--b,currentColor))]",
        "[--tw-scrollbar-thumb:initial]",
        "scrollbar-thumb-red-500/(--alpha,50%)",
        "scrollbar-track-blue-500/[var(--op,50%)]",
        "scrollbar-thumb-[rgb(var(--r,255)_0_0)]",
        "scrollbar-thumb-[hsl(var(--h,120deg)_50%_50%)]",
        "scrollbar-thumb-[oklch(0.6_0.2_var(--h,25))]",
        "scrollbar-thumb-[rgb(255_0_0/var(--a,0.5))]",
        "scrollbar-thumb-[hsl(var(--primary,222.2_47.4%_11.2%))]",
        "scrollbar-thumb-[hsl(var(--primary,222.2_47.4%_11.2%))]/50",
        "scrollbar-thumb-[rgb(var(--channels,255_0_0))]",
        "scrollbar-thumb-[rgb(var(--ch,255_0_0)/50%)]",
        "scrollbar-thumb-[oklch(var(--brand,0.6_0.2_25))]",
        "scrollbar-thumb-[rgb(var(--rg,255,0),0)]",
        "scrollbar-thumb-[color-mix(in_oklab,var(--stop,red_50%),blue)]",
        "scrollbar-thumb-[rgb(from_var(--c,red)_var(--ch,r_g_b))]",
        "scrollbar-thumb-[rgb(from_var(--c,red)_var(--r,calc(r_*_0.5))_g_b)]",
        "scrollbar-thumb-[rgb(from_red_r_g_b/var(--a,calc(alpha_/_2)))]",
        "scrollbar-thumb-[oklch(from_var(--c,red)_var(--l,calc(l_*_0.8))_c_h)]",
        "scrollbar-thumb-[hsl(var(--h,120de\\67)_50%_50%)]",
        "scrollbar-thumb-[rgb(from_var(--c,re\\64)_r_g_b)]",
        "scrollbar-thumb-[color-mix(in_oklab,var(--c,re\\64)_50%,blue)]",
        "scrollbar-thumb-[color-mix(in_oklab,var(--c,#ff\\30)_50%,blue)]",
        "scrollbar-track-[hsl(var(--primary,222.2_47.4%_11.2%))]",
        "scrollbar-thumb-[rgb(var(--r,255)0_0)]",
        "scrollbar-thumb-[rgb(calc(var(--r,12)_+_1)_0_0)]",
        "[--tw-scrollbar-thumb:var(--c,color-mix(in_oklab,red_var(--p,50%),blue))]",
        "[--tw-scroll-snap-strictness:mandatory]",
        "[--tw-scroll-snap-strictness:var(--x,proximity)]",
        "[--tw-scroll-snap-strictness:inherit]",
    ];
    valid_cases.push(&deep_var);
    for valid in valid_cases {
        assert!(
            ds.compile_checked(valid, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{valid}` should pass CURRENT, got {e:?}"))
                .is_some(),
            "`{valid}` must compile in CURRENT"
        );
    }
    for invalid in [
        "scroll-m-[percentage:10%]",
        "scroll-p-[color:red]",
        "[--tw-scroll-snap-strictness:var(--x,inherit)]",
        "[--tw-scroll-snap-strictness:var(--x,initial)]",
        "[--tw-scrollbar-thumb:var(--x,bogus)]",
        "[--tw-scrollbar-track:var(--x,bogus)]",
        "[--tw-scrollbar-thumb:var(--x,inherit)]",
        "[--tw-scrollbar-thumb:var(--x,var(--y,initial))]",
        "[--tw-scrollbar-thumb:var(--x,)]",
        "[--tw-scrollbar-thumb:var(--x,red_blue)]",
        "[--tw-scrollbar-thumb:red_blue]",
        "[--tw-scrollbar-thumb:rgb(var(--r,inherit)_0_0)]",
        "[--tw-scrollbar-thumb:rgb(var(--r,)_0_0)]",
        "[--tw-scrollbar-thumb:rgb(var(--r,red_blue)_0_0)]",
        "[--tw-scrollbar-thumb:rgb(var(--r,bogus)_0_0)]",
        "[--tw-scrollbar-thumb:rgb(var(--r,12px)_0_0)]",
        "[--tw-scrollbar-thumb:rgb(calc(var(--r,)_+_1)_0_0)]",
        "[--tw-scrollbar-thumb:rgb(calc(var(--r,red_blue)_+_1)_0_0)]",
        "[--tw-scrollbar-thumb:rgb(from_red_var(--r,calc(x_*_0.5))_g_b)]",
        "scrollbar-thumb-[color-mix(in_oklab,var(--x,dar\\6b)_red,blue)]",
        "[--tw-scrollbar-thumb:color-mix(in_oklab,var(--a,\\\n)red,blue)]",
        "[--tw-scrollbar-thumb:rgb(from_red_var(--x,\\\n)r_g_b)]",
        "[--tw-scrollbar-thumb:var(--x,rgb(var(--r,inherit)_0_0))]",
    ] {
        let err = ds
            .compile_checked(invalid, CapabilityMatrix::CURRENT)
            .expect_err(&format!("`{invalid}` must fail closed in CURRENT"));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{invalid}` must be Unsupported, got {:?}",
            err.status
        );
    }
}
