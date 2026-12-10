//! Tailwind 4.3.5 多发射变换、阴影修饰符与嵌套花括号契合测试。

use crate::order::AstNode;
use crate::utility::DesignSystem;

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
                    AstNode::Rule { nodes, .. } | AstNode::AtRule { nodes, .. } => {
                        collect(nodes, out)
                    }
                    AstNode::AtRoot { .. } | AstNode::Declaration { .. } => {}
                }
            }
        }
        let ordered = ds.compile_candidates(&[raw]);
        assert!(!ordered.is_empty(), "expected `{raw}` to compile");
        let mut out = Vec::new();
        for em in &ordered {
            collect(&em.nodes, &mut out);
        }
        // 与 Tailwind `Gn()` 合并相邻同选择器规则语义一致：后置相同 (prop, val) 保留末尾一条。
        let mut seen = std::collections::HashSet::new();
        let mut deduped = Vec::with_capacity(out.len());
        for pair in out.into_iter().rev() {
            if seen.insert(pair.clone()) {
                deduped.push(pair);
            }
        }
        deduped.reverse();
        deduped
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
            .all_nodes()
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
