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

    // 4. 被 S01 工具通过 `var()` 消费的 `--tw-*` 槽位在直接写入时按目标属性门禁校验。
    for (slot_cls, expected_step) in [
        ("[--tw-border-style:dashed]", "S03"),
        ("[--tw-outline-style:dashed]", "S03"),
        ("[--tw-ease:steps(4,end)]", "S06"),
    ] {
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
            compiled.nodes.is_empty(),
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
    assert!(!active_border.nodes.is_empty());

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
        .nodes
        .iter()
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
        .nodes
        .iter()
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
            compiled.nodes.is_empty(),
            "`{pruned_supports}` must be statically pruned in CURRENT"
        );
    }

    // 7. `transition-[--]` 延后至 S06；`object-[length:var(--x)]` 在 S01 中被拒绝。
    assert!(matches!(
        ds.compile_checked("transition-[--]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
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

    assert!(matches!(
        ds.compile_checked("[@starting-style/*note*/]:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[@starting-style_screen]:p-4", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Unsupported { .. }
    ));

    // 全量 79 个 `TW_PROPERTIES` 槽位均由 `check_tailwind_internal_prop` 显式分类，禁止落入未分类默认放行分支。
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
    assert!(matches!(
        ds.compile_checked("[--tw-saturate:50%]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S05", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[--tw-backdrop-blur:4px]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S09", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[--tw-content:'x']", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
    assert!(matches!(
        ds.compile_checked("[--tw-ordinal:ordinal]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S03", .. }
    ));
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

    // 变体缓存达到容量上限时，新未缓存变体闭默认返回 `None`，不会静默丢失变体位掩码并改写级联排序。
    let mut capped = DesignSystem::new();
    capped.set_variant_cache_limit_for_test(2);
    assert!(capped.parse_variant("hover").is_some());
    assert!(capped.parse_variant("focus").is_some());
    assert!(capped.parse_variant("active").is_none());
    assert!(capped.compile_candidate("active:p-4").is_none());
    assert!(capped.compile_candidate("[&>.a]:p-4").is_none());
    let order = capped.get_class_order(&["p-4", "hover:p-4", "focus:p-4", "active:p-4"]);
    assert_eq!(order[0].1, Some(0));
    assert!(order[1].1.is_some());
    assert!(order[2].1.is_some());
    assert_eq!(order[3].1, None);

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
            !compiled.nodes.is_empty(),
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
        pruned_url.nodes.is_empty(),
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
            compiled.nodes.iter().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == expected_prop && v == expected_val
            )),
            "`{cls}` should emit `{expected_prop}: {expected_val}`, got {:?}",
            compiled.nodes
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
            compiled.nodes.iter().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == expected_prop && v == expected_val
            )),
            "`{cls}` should emit `{expected_prop}: {expected_val}`, got {:?}",
            compiled.nodes
        );
    }
    for bad_calc_and_hint in [
        "text-[absolute-size:large]",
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
    assert!(matches!(
        ds.compile_checked("ease-[linear(0,0.25,1)]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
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
    assert!(content_decoded.nodes.iter().any(|n| matches!(
        n,
        AstNode::Declaration {
            property,
            value: Some(v),
            ..
        } if property == "--tw-content" && v == "'Hello World'"
    )));
    let font_decoded = ds.compile_candidate("font-['Open_Sans']").unwrap();
    assert!(font_decoded.nodes.iter().any(|n| matches!(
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
            &mut 0,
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
    assert!(matches!(
        ds.compile_checked("order-[5]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        CapabilityStatus::Deferred { step: "S02", .. }
    ));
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

    // 非 ASCII 函数名解码、`columns-0` 与 Tailwind 4.3.5 `isPositiveInteger` 对齐、
    // 以及动态 `flex-[calc(var(--x))_1_1]` 延后分级。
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
        "écalc(100%-1rem)"
    );
    assert_eq!(
        crate::candidate::decode_arbitrary_value("calc(épi-1px)"),
        "calc(épi-1px)"
    );
    let cols_zero = ds.compile_candidate("columns-0").unwrap();
    assert!(cols_zero.nodes.iter().any(|n| matches!(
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
            .nodes
            .into_iter()
            .filter_map(|n| match n {
                AstNode::Declaration {
                    property,
                    value: Some(v),
                    ..
                } => Some((property, v)),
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
            "drop-shadow(0 1px 2px rgb(0 0 0 / 0.1)) drop-shadow(0 1px 1px rgb(0 0 0 / 0.06))"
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

    // 全部 79 项内置 Tailwind `--tw-*` `@property` 定义均通过 `CURRENT` 样式表注册校验。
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
}
