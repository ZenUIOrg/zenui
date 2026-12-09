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
    assert!(
        ds.compile_checked(
            "border-[time:var(--tw-border-style)]",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_none()
    );

    for pruned_r9 in [
        r"supports-[opacity:0\65_0]:p-4",
        r"[@supports_(padding:1\65_1px)]:p-4",
        "supports-[--x:1_!_bogus]:p-4",
        "supports-[--x:1_!important_bogus]:p-4",
    ] {
        let compiled = ds
            .compile_checked(pruned_r9, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap();
        assert!(
            compiled.nodes.is_empty(),
            "`{pruned_r9}` must be statically pruned in CURRENT"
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

    // 8. 拒绝任意值/内部槽尾部 `;` 与内嵌 `!important`；收紧数据类型提示；
    // `@starting-style` 注释前奏按词法判空；全量 `--tw-*` 槽穷举拦截；变体缓存饱和闭默认。
    for smuggled in [
        "p-[10px;]",
        "p-[10px!important]",
        "[--x:1;]",
        "[--x:1!important]",
        "duration-[150ms;]",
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
    // `border` 仅将 `length`/`line-width` 路由至宽度，且 `resolve_color_value` 严格拒绝非 `color` 提示（返回 `None`）。
    for unmatched_hint in ["border-[number:0]", "border-[number:var(--w)]"] {
        assert!(
            ds.compile_checked(unmatched_hint, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_none(),
            "`{unmatched_hint}` should not compile as a border width utility"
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
    for bad_sort in [
        "[--tw-sort:1;]",
        "[--tw-sort:1;display:inline-flex]",
        "[--tw-sort:1!important]",
        "z-[2.0]",
        "[--tw-scale-z:bogus]",
    ] {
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
    for ok_r12 in [
        "[--tw-sort:size]",
        "size-4",
        "scale-50",
        "aspect-[var(--w)/var(--h)]",
        "aspect-[calc(16)/9]",
        "flex-[calc(1+1)]",
        "flex-[number:calc(1+1)]",
        "[--tokens:{color:red;}]",
        "[--token:@foo]",
    ] {
        assert!(
            ds.compile_checked(ok_r12, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_r12}` should compile cleanly in CURRENT"
        );
    }

    // 10. `repeat()`/`steps()` `<integer>` 严格校验；嵌套 `{...;}` `@supports` 变体放行且顶层/未闭合仍拒；
    //     `looks_like_length` 覆盖全量长度单位与零数值字面量；未加引号 `url(...)` 在 `@supports` 中按支持度裁剪。
    for bad_r13 in [
        "grid-cols-[repeat(2.0,1fr)]",
        "ease-[steps(2.0)]",
        "supports-[(--tokens:{color:red;});]:p-4",
        "supports-[display:flex;color:red]:p-4",
        "[@media_screen_{_.x_{_color:red_}_}]:p-4",
    ] {
        assert!(
            matches!(
                ds.compile_checked(bad_r13, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_r13}` must be Unsupported in CURRENT"
        );
    }
    assert!(
        ds.compile_checked(
            "supports-[--tokens:{unclosed]:p-4",
            CapabilityMatrix::CURRENT
        )
        .unwrap()
        .is_none()
    );
    for ok_r13 in [
        "supports-[--tokens:{color:red;}]:p-4",
        "[@supports_(--tokens:{color:red;})]:p-4",
        "border-[10svmin]",
        "text-[10svmin]",
        "border-[0.0]",
        "border-[+0]",
    ] {
        let compiled = ds
            .compile_checked(ok_r13, CapabilityMatrix::CURRENT)
            .unwrap()
            .unwrap();
        assert!(
            !compiled.nodes.is_empty(),
            "`{ok_r13}` should remain active"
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
    for bad_r15_tw in [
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
                ds.compile_checked(bad_r15_tw, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                CapabilityStatus::Unsupported { .. }
            ),
            "`{bad_r15_tw}` must be Unsupported in CURRENT"
        );
    }

    // `outline-[line-width:2px]` 不在 Tailwind 4.3.5 路由中；引号内 `_` 按 Tailwind 4.3.5 还原为空格；
    // `cubic-bezier(calc(0.5),...)` 放行，`linear(...)` 缓动延后至 S06。
    assert!(ds.compile_candidate("outline-[line-width:2px]").is_none());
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
    assert!(matches!(
        ds.compile_checked(
            "supports-[color:red;background:blue]:p-4",
            CapabilityMatrix::CURRENT
        )
        .unwrap_err()
        .status,
        CapabilityStatus::Unsupported { .. }
    ));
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
            CapabilityMatrix::CURRENT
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
    for ok_tw_r18 in [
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
            ds.compile_checked(ok_tw_r18, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{ok_tw_r18}` should compile and pass CURRENT"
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
    for rejected_tw_r18 in [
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
            ds.compile_candidate(rejected_tw_r18).is_none(),
            "`{rejected_tw_r18}` must not compile as a Tailwind candidate"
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
        "blur",
        "blur-none",
        "grayscale-50",
        "invert-50",
        "sepia-50",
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

    // 多余闭括号、未闭合分隔符以及含分隔符字符的命名变体值/修饰符在候选解析阶段即被拒绝。
    for bad_delim in [
        "data-open]]:p-4",
        "p-4]",
        "hover):p-4",
        "p-[10px]]",
        "p-[10px",
        "p-4}",
        "p-4{",
        "p-(--my-pad))",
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
