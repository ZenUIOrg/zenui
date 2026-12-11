//! `DesignSystem` 候选解析、变体缓存、复合规则与能力门禁回归测试。

use zenui_style::cascade::CapabilityMatrix;

use super::*;
use crate::candidate::parse_candidate;

#[test]
fn rejects_double_top_level_slash_on_nested_compounds_and_utilities() {
    let mut ds = DesignSystem::new();
    for bad in [
        "group-peer-checked/a/b:p-4",
        "group-group-checked/a/b:p-4",
        "peer-group-checked/a/b:p-4",
        "in-group-peer-checked/a/b:p-4",
        "group-has-peer-checked/a/b:p-4",
        "not-group-peer-checked/a/b:p-4",
        "has-group-peer-checked/a/b:p-4",
        "w-1/2/3",
        "bg-red-500/50/50",
    ] {
        assert!(
            parse_candidate(ds.variants(), bad).is_none(),
            "standalone parse_candidate must reject double top-level `/`: `{bad}`"
        );
        assert!(
            ds.compile_candidate(bad).is_none(),
            "compile_candidate must reject double top-level `/`: `{bad}`"
        );
        assert_eq!(ds.get_class_order(&[bad])[0].1, None);
    }
}

#[test]
fn enforces_lowercase_data_type_hints_and_full_bracket_hint_stripping() {
    let mut ds = DesignSystem::new();
    for bad_paren in [
        "p-(LENGTH:--x)",
        "w-(LENGTH:--x)",
        "gap-(LENGTH:--x)",
        "rotate-(ANGLE:--x)",
        "duration-(TIME:--x)",
        "opacity-(NUMBER:--x)",
        "z-(INTEGER:--x)",
        "scale-(PERCENTAGE:--x)",
        "p-(length.a:--x)",
        "p-(123:--x)",
    ] {
        assert!(
            ds.compile_candidate(bad_paren).is_none(),
            "non-[a-z-]+ parenthesized data-type hint must be rejected: `{bad_paren}`"
        );
        assert!(
            ds.compile_checked(bad_paren, CapabilityMatrix::CURRENT)
                .expect("non-candidate should return Ok(None)")
                .is_none()
        );
    }
    assert!(
        ds.compile_checked("p-[LENGTH:10px]", CapabilityMatrix::CURRENT)
            .is_err()
    );
    for ok_bracket in [
        "ease-[easing-function:var(--x)]",
        "ease-[timing-function:var(--x)]",
        "grid-cols-[track-list:var(--x)]",
        "transition-[custom-ident:var(--x)]",
        "text-[size:var(--x)]",
        "border-[line-width:var(--x)]",
    ] {
        let compiled = ds
            .compile_checked(ok_bracket, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("valid bracket hint `{ok_bracket}` failed: {e:?}"))
            .unwrap_or_else(|| panic!("valid bracket hint `{ok_bracket}` must compile"));
        assert!(
            compiled.all_nodes().any(|n| matches!(
                n,
                AstNode::Declaration { value: Some(v), .. } if v == "var(--x)"
            )),
            "bracket hint prefix must be stripped to `var(--x)` for `{ok_bracket}`: {:?}",
            compiled.emissions
        );
    }
    // `font-[family-name:var(--x)]` / `font-[generic-name:var(--x)]` 在 FULL_CASCADE 下可剥离，
    // 在 S01 CURRENT 下因 `font-family` 延后至 S02 返回 Deferred。
    for deferred_font in [
        "font-[family-name:var(--x)]",
        "font-[generic-name:var(--x)]",
    ] {
        let compiled = ds
            .compile_checked(deferred_font, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .unwrap();
        assert!(compiled.all_nodes().any(|n| matches!(
            n,
            AstNode::Declaration { property, value: Some(v), .. }
                if property == "font-family" && v == "var(--x)"
        )));
        assert!(matches!(
            ds.compile_checked(deferred_font, CapabilityMatrix::CURRENT),
            Err(e) if matches!(e.status, zenui_style::cascade::CapabilityStatus::Deferred { step: "S02", .. })
        ));
    }
    // 未知小写提示（如 `p-[foo-bar:10px]`）在 FULL_CASCADE 下可剥离，在 CURRENT 下闭默认拒绝。
    assert!(
        ds.compile_checked("p-[foo-bar:10px]", CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .is_some()
    );
    assert!(
        ds.compile_checked("p-[foo-bar:10px]", CapabilityMatrix::CURRENT)
            .is_err()
    );
}

#[test]
fn validates_compound_modifiers_and_blocks_injection_and_compounds_never() {
    let mut ds = DesignSystem::new();
    for parse_rejected in [
        "group-hover/[a{color:red;}]:p-4",
        "peer-checked/[a{color:red;}]:p-4",
        "@md/[a{color:red;}]:p-4",
        "group-*:p-4",
        "peer-*:p-4",
        "in-*:p-4",
        "has-*:p-4",
        "not-*:p-4",
        "group-**:p-4",
        "peer-**:p-4",
        "in-**:p-4",
        "in-group-*:p-4",
        "group-before:p-4",
        "not-before:p-4",
        "has-before:p-4",
        "not-starting:p-4",
        "group-[&::before]:p-4",
        "group-[::before]:p-4",
        "group-[.a::after]:p-4",
        "not-[&::before]:p-4",
        "not-[::before]:p-4",
        "has-[&::before]:p-4",
        "has-[::before]:p-4",
        "[>p]:p-4",
        "not-[>p]:p-4",
        "group-[>p]:p-4",
        "peer-[>p]:p-4",
        "nth-9007199254740993:p-4",
    ] {
        assert!(
            ds.compile_candidate(parse_rejected).is_none(),
            "Tailwind-invalid compound/modifier candidate must return None: `{parse_rejected}`"
        );
        assert_eq!(ds.get_class_order(&[parse_rejected])[0].1, None);
    }
    // Tailwind 4.3.5 允许 `in-[>p]` 编译（但在 S01 CURRENT 下因 `:where(>p)` 非法而被拒绝）。
    assert!(
        ds.compile_checked("in-[>p]:p-4", CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .is_some()
    );
    // JS `f64` 精确整数上界 `9007199254740992` 在 Tailwind 4.3.5 / FULL_CASCADE 下合法，
    // 而 S01 `AnPlusB` 使用 `i32` 存储，因此在 `CURRENT` 下仅接受 `<= i32::MAX`。
    assert!(
        ds.compile_checked("nth-9007199254740992:p-4", CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .is_some()
    );
    assert!(
        ds.compile_checked("nth-2147483647:p-4", CapabilityMatrix::CURRENT)
            .unwrap()
            .is_some()
    );
    for current_rejected in [
        "group-hover/[a::before]:p-4",
        "peer-checked/[a::before]:p-4",
        "group-hover/[a:visited]:p-4",
        "group-hover/[a_b]:p-4",
        "group-hover/a%b:p-4",
        "peer-checked/a%b:p-4",
        "group-hover/(--alpha):p-4",
        "@md/(--card):p-4",
        "in-[>p]:p-4",
        "[_@media(width>=1px)]:p-4",
        "not-[&_>_view]:p-4",
        "has-[.a_&]:p-4",
    ] {
        assert!(
            ds.compile_checked(current_rejected, CapabilityMatrix::CURRENT)
                .is_err(),
            "unsafe or invalid compound/container modifier must fail CURRENT: `{current_rejected}`"
        );
    }
    for current_ok in [
        "group-hover/sidebar:p-4",
        "group-hover/123:p-4",
        "group-hover/foo-bar_1:p-4",
        "group-hover/[foo]:p-4",
        "peer-checked/nav:p-4",
        "not-has-[>view]:p-4",
    ] {
        assert!(
            ds.compile_checked(current_ok, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("valid modifier `{current_ok}` failed: {e:?}"))
                .is_some()
        );
    }
    // 验证 `utility_capability` 对手动构造的 `group-*` 仍闭默认拒绝（防御纵深）。
    let mut manual = ds.compile_candidate("p-4").unwrap();
    manual.candidate.variants.push(Variant::Compound {
        root: "group".to_owned(),
        variant: Arc::new(Variant::Static {
            root: "*".to_owned(),
        }),
        modifier: None,
    });
    assert!(manual.check_capability(CapabilityMatrix::CURRENT).is_err());
}

#[test]
fn normalizes_equivalent_arbitrary_variants_for_cascade_order_and_rejects_non_ascii_named_utilities()
 {
    let mut ds1 = DesignSystem::new();
    let ord1 = ds1.get_class_order(&["[.foo]:p-2", "[&:is(.foo)]:p-4"]);
    assert_eq!(ord1[0].1, Some(0));
    assert_eq!(ord1[1].1, Some(1));

    let mut ds2 = DesignSystem::new();
    let ord2 = ds2.get_class_order(&["[&:is(.foo)]:p-4", "[.foo]:p-2"]);
    assert_eq!(ord2[0].1, Some(0));
    assert_eq!(ord2[1].1, Some(1));

    let mut ds3 = DesignSystem::new();
    let ord3 = ds3.get_class_order(&["[:hover]:p-2", "[&:hover]:p-4", "[&:is(:hover)]:p-6"]);
    assert_eq!(ord3[0].1, Some(1));
    assert_eq!(ord3[1].1, Some(0));
    assert_eq!(ord3[2].1, Some(2));

    let mut themed = DesignSystem::with_theme_overrides(&[("--color-r\u{00e9}d", "red")]);
    assert!(themed.compile_candidate("bg-r\u{00e9}d").is_none());
    assert_eq!(themed.get_class_order(&["bg-r\u{00e9}d"])[0].1, None);
    assert!(themed.compile_candidate("content-[\"你好\"]").is_some());
}

#[test]
fn enforces_fraction_aspect_parity_and_var_breakpoint_rejection() {
    let mut ds = DesignSystem::new();
    for (cand, expected_ratio) in [
        ("aspect-16/9", "16/9"),
        ("aspect-4/3", "4/3"),
        ("aspect-3/2", "3/2"),
    ] {
        let compiled = ds
            .compile_checked(cand, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("valid fraction aspect `{cand}` failed: {e:?}"))
            .unwrap_or_else(|| panic!("valid fraction aspect `{cand}` must compile"));
        assert!(compiled.all_nodes().any(|n| matches!(
            n,
            AstNode::Declaration { property, value: Some(v), .. }
                if property == "aspect-ratio" && v == expected_ratio
        )));
        assert!(ds.get_class_order(&[cand])[0].1.is_some());
    }
    // 前导零分数与 `var(...)` 断点/容器阈值均按 Tailwind 4.3.5 在解析/编译期返回 `None`。
    for parse_rejected in [
        "aspect-01/2",
        "aspect-1/02",
        "w-01/2",
        "w-1/02",
        "flex-01/2",
        "inset-01/2",
        "translate-x-01/2",
        "min-[var(--x)]:p-4",
        "max-[var(--x)]:p-4",
        "min-[calc(var(--x)_+_1px)]:p-4",
        "@[var(--x)]:p-4",
        "@min-[var(--x)]:p-4",
        "@max-[var(--x)]:p-4",
        "@[calc(var(--x)_+_1px)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(parse_rejected).is_none(),
            "Tailwind-invalid fraction or var-threshold must return None: `{parse_rejected}`"
        );
        assert_eq!(ds.get_class_order(&[parse_rejected])[0].1, None);
    }
    // 规范非负整数 `0` 分母分数在 Tailwind 4.3.5 / FULL_CASCADE 下可编译，但在 CURRENT 下被闭默认拒绝。
    for zero_den in [
        "w-0/0",
        "w-1/0",
        "flex-0/0",
        "inset-0/0",
        "translate-x-0/0",
        "aspect-0/0",
        "aspect-1/0",
    ] {
        assert!(
            ds.compile_checked(zero_den, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some(),
            "zero-denominator canonical fraction must compile in FULL_CASCADE: `{zero_den}`"
        );
        assert!(
            ds.compile_checked(zero_den, CapabilityMatrix::CURRENT)
                .is_err(),
            "zero-denominator fraction must fail CURRENT: `{zero_den}`"
        );
    }
}

#[test]
fn preserves_has_variant_cache_identity_and_enforces_compound_not_and_in_rules() {
    let mut ds = DesignSystem::new();
    let ord = ds.get_class_order(&["has-[.foo]:p-2", "[&:is(.foo)]:p-4", "[.foo]:p-6"]);
    assert_eq!(ord[0].1, Some(0));
    assert_eq!(ord[1].1, Some(2));
    assert_eq!(ord[2].1, Some(1));

    let va = ds.parse_variant("has-group-[.foo]/a").cloned().unwrap();
    let vb = ds.parse_variant("has-group-[.foo]/b").cloned().unwrap();
    assert_eq!(ds.variants().compare(Some(&va), Some(&vb)), -1);
    assert_eq!(ds.variants().compare(Some(&vb), Some(&va)), 1);

    let ha = ds.parse_variant("has-group-hover/a").cloned().unwrap();
    let hb = ds.parse_variant("has-group-hover/b").cloned().unwrap();
    assert_eq!(ds.variants().compare(Some(&ha), Some(&hb)), -1);
    assert_eq!(ds.variants().compare(Some(&hb), Some(&ha)), 1);

    for parse_rejected in [
        "not-[@starting-style]:p-4",
        "not-[@layer_base]:p-4",
        "not-[@keyframes_foo]:p-4",
        "not-[@MEDIA(width>=1px)]:p-4",
        "group-not-hover:p-4",
        "peer-not-hover:p-4",
        "has-not-hover:p-4",
        "in-not-hover:p-4",
        "not-not-hover:p-4",
        "group-not-group-hover:p-4",
        "not-not-group-hover:p-4",
        "group-not-peer-hover:p-4",
        "has-not-group-hover:p-4",
        "in-not-group-hover:p-4",
        "[@media(width>=1px)&]:p-4",
        "[@media(width>=1px)_&]:p-4",
        "not-[@media(width>=1px),(height>=1px)]:p-4",
        "not-[@media_screen,_print]:p-4",
        "not-[@supports(display:flex),(color:red)]:p-4",
        "not-[@container(width>=1px),(height>=1px)]:p-4",
    ] {
        assert!(
            ds.compile_candidate(parse_rejected).is_none(),
            "Tailwind-invalid compound/@-variant must return None: `{parse_rejected}`"
        );
        assert_eq!(ds.get_class_order(&[parse_rejected])[0].1, None);
    }

    // `has-`/`not-`/`in-` 合法选择器列表与前导 `&` 均在 CURRENT 下放行。
    for ok_current in [
        "not-hover:p-4",
        "not-[@media(width>=1px)]:p-4",
        "not-[.a,.b]:p-4",
        "has-[.a,.b]:p-4",
        "in-[.a,.b]:p-4",
        "has-[&view]:p-4",
        "not-[&view]:p-4",
        "in-[&view]:p-4",
        "in-[&.a]:p-4",
    ] {
        assert!(
            ds.compile_checked(ok_current, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("valid variant `{ok_current}` failed: {e:?}"))
                .is_some()
        );
    }

    // `has-`/`not-`/`in-` 中的尾随/中置 `&`（展开为无效 `view*`/`.a*`/`.a*.b`）与 `in-[&_>_view]` 必须在 CURRENT 下拒绝。
    for bad_current in [
        "has-[view&]:p-4",
        "not-[view&]:p-4",
        "in-[view&]:p-4",
        "has-[.a&]:p-4",
        "not-[.a&]:p-4",
        "in-[.a&]:p-4",
        "not-[.a&.b]:p-4",
        "in-[.a&.b]:p-4",
        "in-[&_>_view]:p-4",
        "not-[&:hover&]:p-4",
    ] {
        assert!(
            ds.compile_checked(bad_current, CapabilityMatrix::CURRENT)
                .is_err(),
            "invalid `& -> *` compound variant must fail CURRENT: `{bad_current}`"
        );
    }
}

#[test]
fn infers_font_shadow_and_bg_arbitrary_targets_like_tailwind_v4() {
    let mut ds = DesignSystem::new();
    for (cand, prop) in [
        ("font-(--x)", "font-weight"),
        ("font-[var(--x)]", "font-weight"),
        ("font-[calc(600)]", "font-weight"),
        ("font-[integer:700]", "font-weight"),
        ("font-(integer:--w)", "font-weight"),
    ] {
        let compiled = ds
            .compile_checked(cand, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("valid font-weight `{cand}` failed: {e:?}"))
            .unwrap_or_else(|| panic!("valid font-weight `{cand}` must compile"));
        assert!(
            compiled
                .all_nodes()
                .any(|n| matches!(n, AstNode::Declaration { property, .. } if property == prop)),
            "`{cand}` must emit `{prop}`: {:?}",
            compiled.emissions
        );
    }

    for (cand, expected_prop, expected_val) in [
        ("shadow-(--x)", "--tw-shadow", "var(--x)"),
        ("shadow-[var(--x)]", "--tw-shadow", "var(--x)"),
        ("inset-shadow-(--x)", "--tw-inset-shadow", "inset var(--x)"),
        (
            "inset-shadow-[var(--x)]",
            "--tw-inset-shadow",
            "inset var(--x)",
        ),
        ("text-shadow-(--x)", "text-shadow", "var(--x)"),
        ("text-shadow-[var(--x)]", "text-shadow", "var(--x)"),
        (
            "drop-shadow-[var(--x)]",
            "--tw-drop-shadow-size",
            "drop-shadow(var(--x))",
        ),
        ("bg-[length:100px]", "background-size", "100px"),
        ("bg-[size:100px]", "background-size", "100px"),
        ("bg-[bg-size:100px]", "background-size", "100px"),
        ("bg-[cover]", "background-size", "cover"),
        ("bg-[auto_10px]", "background-size", "auto 10px"),
        ("bg-[position:center]", "background-position", "center"),
        ("bg-[percentage:50%]", "background-position", "50%"),
        ("bg-[10px]", "background-position", "10px"),
        ("bg-[center]", "background-position", "center"),
        ("bg-[50%_50%]", "background-position", "50% 50%"),
    ] {
        let compiled = ds
            .compile_checked(cand, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .unwrap_or_else(|| panic!("`{cand}` must compile in FULL_CASCADE"));
        assert!(
            compiled.all_nodes().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == expected_prop && v == expected_val
            )),
            "`{cand}` must emit `{expected_prop}: {expected_val}`, got {:?}",
            compiled.emissions
        );
    }
}

#[test]
fn enforces_not_at_rule_negation_nested_is_ampersand_and_safe_int_bounds() {
    let mut ds = DesignSystem::new();
    for bad_not in [
        "not-[@media(width>=1px)_and_(height>=1px)]:p-4",
        "not-[@media_only_screen]:p-4",
        "not-[@container(width>=1px)_and_(height>=1px)]:p-4",
        "not-supports-[(display:bogus)_and_(color:red)]:p-4",
        "not-[@supports(display:bogus)_and_(color:red)]:p-4",
        "not-[&:is(view&)]:p-4",
    ] {
        assert!(
            ds.compile_checked(bad_not, CapabilityMatrix::CURRENT)
                .is_err(),
            "invalid negated at-rule or trailing-& `:is()` must fail CURRENT: `{bad_not}`"
        );
    }
    for ok_current in [
        "not-[@media((width>=1px)_and_(height>=1px))]:p-4",
        "not-not-[@media(width>=1px)_and_(height>=1px)]:p-4",
        "not-supports-[((display:bogus)_and_(color:red))]:p-4",
        "not-[&:is(&.a)]:p-4",
        "has-[&:is(&.a)]:p-4",
        "in-[&:is(&.a)]:p-4",
    ] {
        assert!(
            ds.compile_checked(ok_current, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("valid variant `{ok_current}` failed: {e:?}"))
                .is_some()
        );
    }
    for huge_int in [
        "z-9007199254740993",
        "w-9007199254740993/2",
        "columns-9007199254740993",
    ] {
        assert!(ds.compile_candidate(huge_int).is_none());
    }
}

#[test]
fn matches_tailwind_v4_infer_data_type_shadows_backdrop_and_theme_namespaces() {
    let mut ds = DesignSystem::new();

    // 1. `font-*` 推导与 `get_class_order` 对齐 Tailwind 4.3.5。
    assert!(
        ds.compile_checked("font-[round(600)]", CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .unwrap()
            .all_nodes()
            .any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == "font-weight" && v == "round(600)"
            ))
    );
    for weight_cand in ["font-[var(--a),var(--b)]", "font-[10px]", "font-[foo:700]"] {
        let c = ds
            .compile_checked(weight_cand, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .unwrap();
        assert!(c.all_nodes().any(|n| matches!(
            n,
            AstNode::Declaration { property, .. } if property == "font-weight"
        )));
    }
    assert!(matches!(
        ds.compile_checked("font-[10px]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        zenui_style::cascade::CapabilityStatus::Unsupported { .. }
    ));
    assert!(
        ds.compile_checked("font-[foo:700]", CapabilityMatrix::CURRENT)
            .is_err()
    );
    let font_ord = ds.get_class_order(&["font-[var(--a),var(--b)]", "font-sans"]);
    assert_eq!(font_ord[0].1, Some(1));
    assert_eq!(font_ord[1].1, Some(0));

    // 2. `bg-*` 推导（含多层 size、动态 position、cross-fade、无单位 0 落颜色）与 `get_class_order`。
    for (cand, expected_prop) in [
        ("bg-[cover,contain]", "background-size"),
        ("bg-[10px,20px]", "background-size"),
        ("bg-[10px_20px,30px_40px]", "background-size"),
        ("bg-[0]", "background-color"),
        ("bg-[0_0]", "background-color"),
        ("bg-[center_var(--x)]", "background-position"),
        ("bg-[10px_var(--y)]", "background-position"),
        ("bg-[top_var(--y)]", "background-position"),
        (
            "bg-[cross-fade(50%_url(a.png),url(b.png))]",
            "background-image",
        ),
        ("bg-[foo:red]", "background-color"),
    ] {
        let c = ds
            .compile_checked(cand, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .unwrap_or_else(|| panic!("`{cand}` must compile"));
        assert!(
            c.all_nodes().any(|n| matches!(
                n,
                AstNode::Declaration { property, .. } if property == expected_prop
            )),
            "`{cand}` must emit `{expected_prop}`, got {:?}",
            c.emissions
        );
    }
    let bg_size_ord = ds.get_class_order(&["bg-[cover,contain]", "bg-red-500"]);
    assert_eq!((bg_size_ord[0].1, bg_size_ord[1].1), (Some(1), Some(0)));
    let bg_zero_ord = ds.get_class_order(&["bg-[0]", "bg-red-500"]);
    assert_eq!((bg_zero_ord[0].1, bg_zero_ord[1].1), (Some(0), Some(1)));
    let bg_pos_ord = ds.get_class_order(&["bg-[10px_var(--y)]", "bg-red-500"]);
    assert_eq!((bg_pos_ord[0].1, bg_pos_ord[1].1), (Some(1), Some(0)));
    assert!(matches!(
        ds.compile_checked("bg-[0]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        zenui_style::cascade::CapabilityStatus::Unsupported { .. }
    ));
    assert!(matches!(
        ds.compile_checked("bg-[10px_var(--y)]", CapabilityMatrix::CURRENT)
            .unwrap_err()
            .status,
        zenui_style::cascade::CapabilityStatus::Deferred { step: "S03", .. }
    ));

    // 3. 主题命名空间 `--background-image-*` 与 `--aspect-*`。
    let mut themed = DesignSystem::with_theme_overrides(&[
        ("--background-image-grid", "linear-gradient(red, blue)"),
        ("--aspect-photo", "4/3"),
    ]);
    let bg_grid = themed
        .compile_checked("bg-grid", CapabilityMatrix::FULL_CASCADE)
        .unwrap()
        .unwrap();
    assert!(bg_grid.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration { property, value: Some(v), .. }
            if property == "background-image" && v == "var(--background-image-grid)"
    )));
    let aspect_photo = themed
        .compile_checked("aspect-photo", CapabilityMatrix::CURRENT)
        .unwrap()
        .unwrap();
    assert!(aspect_photo.all_nodes().any(|n| matches!(
        n,
        AstNode::Declaration { property, value: Some(v), .. }
            if property == "aspect-ratio" && v == "var(--aspect-photo)"
    )));

    // 4. 阴影家族默认走阴影分支、`inset-shadow-none`、`inherit`/`initial`、`currentcolor` 与 `@supports` 覆写。
    for (cand, prop, val) in [
        (
            "shadow-[var(--x)_var(--y)]",
            "--tw-shadow",
            "var(--x) var(--y)",
        ),
        (
            "shadow-[var(--x)_var(--y)_4px_red]",
            "--tw-shadow",
            "var(--x) var(--y) 4px var(--tw-shadow-color, red)",
        ),
        ("shadow-[none]", "--tw-shadow", "none"),
        ("inset-shadow-[none]", "--tw-inset-shadow", "inset none"),
        ("text-shadow-[none]", "text-shadow", "none"),
        (
            "drop-shadow-[none]",
            "--tw-drop-shadow-size",
            "drop-shadow(none)",
        ),
        ("inset-shadow-none", "--tw-inset-shadow", "inset 0 0 #0000"),
        ("shadow-inherit", "--tw-shadow-color", "inherit"),
        ("shadow-initial", "--tw-shadow-color", "initial"),
        ("inset-shadow-inherit", "--tw-inset-shadow-color", "inherit"),
        ("inset-shadow-initial", "--tw-inset-shadow-color", "initial"),
        ("text-shadow-inherit", "--tw-text-shadow-color", "inherit"),
        ("text-shadow-initial", "--tw-text-shadow-color", "initial"),
        (
            "shadow-[0_0_2px_currentcolor]/50",
            "--tw-shadow",
            "0 0 2px var(--tw-shadow-color, color-mix(in oklab, currentcolor 50%, transparent))",
        ),
    ] {
        let c = ds
            .compile_checked(cand, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .unwrap_or_else(|| panic!("`{cand}` must compile"));
        assert!(
            c.all_nodes().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == prop && v == val
            )),
            "`{cand}` must emit `{prop}: {val}`, got {:?}",
            c.emissions
        );
    }
    assert!(ds.compile_candidate("shadow-inherit/50").is_none());
    let sh_ord = ds.get_class_order(&["shadow-[var(--x)_var(--y)_4px_red]", "shadow-[#000]"]);
    assert_eq!((sh_ord[0].1, sh_ord[1].1), (Some(0), Some(1)));

    for (cand, prop, base_val, ov_val) in [
        (
            "shadow-[0_0_2px_var(--c)]/50",
            "--tw-shadow",
            "0 0 2px var(--tw-shadow-color, var(--c))",
            "0 0 2px var(--tw-shadow-color, oklab(from var(--c) l a b / 50%))",
        ),
        (
            "inset-shadow-[0_0_2px_var(--c)]/50",
            "--tw-inset-shadow",
            "inset 0 0 2px var(--tw-inset-shadow-color, var(--c))",
            "inset 0 0 2px var(--tw-inset-shadow-color, oklab(from var(--c) l a b / 50%))",
        ),
        (
            "text-shadow-[0_0_2px_var(--c)]/50",
            "text-shadow",
            "0 0 2px var(--tw-text-shadow-color, var(--c))",
            "0 0 2px var(--tw-text-shadow-color, oklab(from var(--c) l a b / 50%))",
        ),
        (
            "drop-shadow-[0_0_2px_var(--c)]/50",
            "--tw-drop-shadow-size",
            "drop-shadow(0 0 2px var(--tw-drop-shadow-color, var(--c)))",
            "drop-shadow(0 0 2px var(--tw-drop-shadow-color, oklab(from var(--c) l a b / 50%)))",
        ),
        (
            "shadow-[0_0_2px_red]/[var(--a)]",
            "--tw-shadow",
            "0 0 2px var(--tw-shadow-color, red)",
            "0 0 2px var(--tw-shadow-color, oklab(from red l a b / var(--a)))",
        ),
    ] {
        let c = ds
            .compile_checked(cand, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .unwrap();
        assert!(c.all_nodes().any(|n| matches!(
            n,
            AstNode::Declaration { property, value: Some(v), .. }
                if property == prop && v == base_val
        )));
        assert!(c.all_nodes().any(|n| matches!(
            n,
            AstNode::AtRule { name, params, nodes }
                if name == "@supports"
                    && params == "(color: lab(from red l a b))"
                    && nodes.iter().any(|inner| matches!(
                        inner,
                        AstNode::Declaration { property, value: Some(v), .. }
                            if property == prop && v == ov_val
                    ))
        )));
    }

    // 5. 全 `backdrop-*` 家族均在 `backdrop-filter` 前紧邻发出 `-webkit-backdrop-filter` 并在 CURRENT 下归 S09。
    for bd in [
        "backdrop-filter",
        "backdrop-filter-none",
        "backdrop-filter-[blur(4px)]",
        "backdrop-blur",
        "backdrop-blur-md",
        "backdrop-blur-none",
        "backdrop-brightness-50",
        "backdrop-contrast-125",
        "backdrop-grayscale",
        "backdrop-hue-rotate-90",
        "backdrop-invert",
        "backdrop-opacity-50",
        "backdrop-saturate-150",
        "backdrop-sepia",
    ] {
        let c = ds
            .compile_checked(bd, CapabilityMatrix::FULL_CASCADE)
            .unwrap()
            .unwrap_or_else(|| panic!("`{bd}` must compile"));
        let props: Vec<&str> = c
            .all_nodes()
            .filter_map(|n| match n {
                AstNode::Declaration { property, .. } => Some(property.as_str()),
                _ => None,
            })
            .collect();
        let wk = props
            .iter()
            .position(|&p| p == "-webkit-backdrop-filter")
            .unwrap_or_else(|| panic!("`{bd}` missing -webkit-backdrop-filter: {props:?}"));
        let std = props
            .iter()
            .position(|&p| p == "backdrop-filter")
            .unwrap_or_else(|| panic!("`{bd}` missing backdrop-filter: {props:?}"));
        assert_eq!(
            wk + 1,
            std,
            "`{bd}` must emit -webkit-backdrop-filter right before backdrop-filter: {props:?}"
        );
        assert!(matches!(
            ds.compile_checked(bd, CapabilityMatrix::CURRENT)
                .unwrap_err()
                .status,
            zenui_style::cascade::CapabilityStatus::Deferred { step: "S09", .. }
        ));
    }
}

#[test]
fn aligns_visual_infer_data_type_comma_splits_math_ops_large_ints_shadows_supports_and_zero_spacing()
 {
    let mut ds = DesignSystem::new();

    let assert_decl = |ds: &mut DesignSystem, cand: &str, prop: &str, expected: &str| {
        let compiled = ds
            .compile_checked(cand, CapabilityMatrix::FULL_CASCADE)
            .unwrap_or_else(|e| panic!("`{cand}` failed FULL_CASCADE: {e}"))
            .unwrap_or_else(|| panic!("`{cand}` returned None"));
        assert!(
            compiled.all_nodes().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == prop && v == expected
            )),
            "`{cand}` expected `{prop}: {expected}`, got {:?}",
            compiled.emissions
        );
    };

    // 1. `visual.rs` 8 类工具全部统一走 `infer_data_type`：
    //    无单位 `0`、大小写敏感单位/关键字、`round()`/`--spacing()`、颜色优先于数学函数、`bg-linear` 角度判定。
    for (cand, prop, val) in [
        ("text-[0]", "color", "0"),
        ("decoration-[0]", "text-decoration-color", "0"),
        ("ring-[0]", "--tw-ring-color", "0"),
        ("ring-offset-[0]", "--tw-ring-offset-color", "0"),
        ("text-[10PX]", "color", "10PX"),
        ("text-[LARGE]", "color", "LARGE"),
        ("border-[THIN]", "border-color", "THIN"),
        ("border-[10PX]", "border-color", "10PX"),
        ("text-[round(16px,2px)]", "font-size", "round(16px, 2px)"),
        ("border-[round(2px,1px)]", "border-width", "round(2px, 1px)"),
        (
            "text-[--spacing(4)]",
            "font-size",
            "calc(var(--spacing) * 4)",
        ),
        ("text-[rgb(calc(10)_0_0)]", "color", "rgb(calc(10) 0 0)"),
        (
            "border-[rgb(calc(10)_0_0)]",
            "border-color",
            "rgb(calc(10) 0 0)",
        ),
        (
            "outline-[rgb(calc(10)_0_0)]",
            "outline-color",
            "rgb(calc(10) 0 0)",
        ),
        (
            "decoration-[rgb(calc(10)_0_0)]",
            "text-decoration-color",
            "rgb(calc(10) 0 0)",
        ),
        ("stroke-[rgb(calc(10)_0_0)]", "stroke", "rgb(calc(10) 0 0)"),
        ("border-[0]", "border-width", "0"),
        ("border-t-[0]", "border-top-width", "0"),
        ("outline-[0]", "outline-width", "0"),
        ("stroke-[0]", "stroke-width", "0"),
        ("border-(--x)", "border-color", "var(--x)"),
        ("border-(length:--x)", "border-width", "var(--x)"),
        ("outline-(--x)", "outline-color", "var(--x)"),
        ("ring-(--x)", "--tw-ring-color", "var(--x)"),
        ("ring-offset-(--x)", "--tw-ring-offset-color", "var(--x)"),
        ("text-(--x)", "color", "var(--x)"),
        ("decoration-(--x)", "text-decoration-color", "var(--x)"),
        ("stroke-(--x)", "stroke", "var(--x)"),
        (
            "-bg-linear-[45deg]",
            "--tw-gradient-position",
            "calc(45deg * -1)",
        ),
        (
            "-bg-linear-[angle:calc(45deg+90deg)]",
            "--tw-gradient-position",
            "calc(calc(45deg + 90deg) * -1)",
        ),
        (
            "-bg-linear-(angle:--ang)",
            "--tw-gradient-position",
            "calc(var(--ang) * -1)",
        ),
    ] {
        assert_decl(&mut ds, cand, prop, val);
    }
    for invalid_color_fallback in [
        "text-[0]",
        "text-[10PX]",
        "text-[LARGE]",
        "border-[THIN]",
        "border-[10PX]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(invalid_color_fallback, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                zenui_style::cascade::CapabilityStatus::Unsupported { .. }
            ),
            "`{invalid_color_fallback}` must be Unsupported in CURRENT"
        );
    }
    for s03_deferred in [
        "decoration-[0]",
        "ring-[0]",
        "ring-offset-[0]",
        "border-t-[0]",
    ] {
        assert!(
            matches!(
                ds.compile_checked(s03_deferred, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                zenui_style::cascade::CapabilityStatus::Deferred { step: "S03", .. }
            ),
            "`{s03_deferred}` must be Deferred(S03) in CURRENT"
        );
    }
    for valid_zero_width in ["border-[0]", "outline-[0]", "stroke-[0]"] {
        assert!(
            ds.compile_checked(valid_zero_width, CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some(),
            "`{valid_zero_width}` must pass CURRENT"
        );
    }
    for rejected_neg_linear in [
        "-bg-linear-[calc(45deg+90deg)]",
        "-bg-linear-[45DEG]",
        "-bg-linear-(--ang)",
        "-bg-linear-[to_right]",
    ] {
        assert!(
            ds.compile_candidate(rejected_neg_linear).is_none(),
            "`{rejected_neg_linear}` must not compile"
        );
    }

    // 2. `infer.rs` 逗号分段不做首尾空白裁剪（与 Tailwind 4.3.5 `isImage`/`isBackgroundSize`/`isFamilyName` 一致）。
    for (cand, prop, val) in [
        (
            "bg-[linear-gradient(red,_blue),_url(b.png)]",
            "background-color",
            "linear-gradient(red, blue), url(b.png)",
        ),
        (
            "bg-[linear-gradient(red,_blue),url(b.png)]",
            "background-image",
            "linear-gradient(red, blue),url(b.png)",
        ),
        (
            "bg-[10px_10px,_20px_20px]",
            "background-color",
            "10px 10px, 20px 20px",
        ),
        (
            "bg-[10px_10px,20px_20px]",
            "background-size",
            "10px 10px,20px 20px",
        ),
        (
            "bg-[url(a.png),_url(b.png)]",
            "background-image",
            "url(a.png), url(b.png)",
        ),
        ("font-[Inter,_123]", "font-family", "Inter, 123"),
        ("font-[Inter,123]", "font-weight", "Inter,123"),
    ] {
        assert_decl(&mut ds, cand, prop, val);
    }

    // 3. `normalize_math_operators` 覆盖全部 19 个小写 CSS 数学函数、空白折叠与统一解析器往返校验。
    for &math_fn in crate::compile_util::infer::MATH_FUNCTION_NAMES {
        let raw_cand = if matches!(math_fn, "mod" | "rem" | "atan2" | "pow") {
            format!("w-[{math_fn}(1+2,3+4)]")
        } else if math_fn == "clamp" {
            format!("w-[{math_fn}(1+2,3+4,5+6)]")
        } else {
            format!("w-[{math_fn}(1+2)]")
        };
        let expected_val = if matches!(math_fn, "mod" | "rem" | "atan2" | "pow") {
            format!("{math_fn}(1 + 2, 3 + 4)")
        } else if math_fn == "clamp" {
            format!("{math_fn}(1 + 2, 3 + 4, 5 + 6)")
        } else {
            format!("{math_fn}(1 + 2)")
        };
        assert_decl(&mut ds, &raw_cand, "width", &expected_val);
        let inline_css = format!("width: {expected_val}");
        assert!(
            zenui_css::parser::parse_inline_style(&inline_css).is_ok(),
            "`{inline_css}` emitted by `{raw_cand}` must parse in zenui-css"
        );
    }
    for (cand, prop, val) in [
        ("w-[calc(round(1+2))]", "width", "calc(round(1 + 2))"),
        (
            "w-[calc(round(10px,2px))]",
            "width",
            "calc(round(10px, 2px))",
        ),
        (
            "text-[oklch(mod(0.5+0.1,1)_0.2_120)]",
            "color",
            "oklch(mod(0.5 + 0.1, 1) 0.2 120)",
        ),
        ("w-[calc(10px__+__2px)]", "width", "calc(10px + 2px)"),
    ] {
        assert_decl(&mut ds, cand, prop, val);
        assert!(
            zenui_css::parser::parse_inline_style(&format!("{prop}: {val}")).is_ok(),
            "`{prop}: {val}` emitted by `{cand}` must parse in zenui-css"
        );
    }
    assert_decl(&mut ds, "w-[CALC(1+2)]", "width", "CALC(1+2)");
    assert!(zenui_css::parser::parse_inline_style("width: CALC(1+2)").is_err());

    // 4. `is_canonical_non_negative_int` 精确对齐 JS `String(Number(s)) === s`。
    for valid_int in [
        "z-0",
        "z-9007199254740992",
        "z-9007199254740994",
        "z-99999999999999980000",
        "z-100000000000000000000",
        "z-999999999999999900000",
    ] {
        let num = valid_int.strip_prefix("z-").unwrap();
        assert_decl(&mut ds, valid_int, "z-index", num);
    }
    for invalid_int in [
        "z-01",
        "z-9007199254740993",
        "z-99999999999999990000",
        "z-99999999999999991808",
        "z-1000000000000000000000",
    ] {
        assert!(
            ds.compile_candidate(invalid_int).is_none(),
            "`{invalid_int}` must be rejected"
        );
    }

    // 5. `replaceShadowColors` 关键字/函数/长度字面量与大小写敏感 `current` 前缀对齐上游。
    for (cand, expected) in [
        (
            "shadow-[0_0_2px_round(2px)]",
            "0 0 2px var(--tw-shadow-color, round(2px))",
        ),
        (
            "shadow-[0_0_2px_revert-layer]",
            "0 0 2px var(--tw-shadow-color, revert-layer)",
        ),
        ("shadow-[+0_+0_2px_foo]", "+0 +0 2px foo"),
        (
            "shadow-[0_0_2px_CURRENTCOLOR]/50",
            "0 0 2px var(--tw-shadow-color, oklab(from CURRENTCOLOR l a b / 50%))",
        ),
        (
            "shadow-[0_0_2px_currentColor]/50",
            "0 0 2px var(--tw-shadow-color, color-mix(in oklab, currentColor 50%, transparent))",
        ),
        (
            "shadow-[0_0_2px_CALC(2px)_foo]",
            "0 0 2px CALC(2px) var(--tw-shadow-color, foo)",
        ),
        (
            "shadow-[0_0_2px_--foo]",
            "0 0 2px var(--tw-shadow-color, --foo)",
        ),
        (
            "shadow-[0_0_2px_contrast-color(red)]",
            "0 0 2px var(--tw-shadow-color, contrast-color(red))",
        ),
    ] {
        assert_decl(&mut ds, cand, "--tw-shadow", expected);
    }

    // 6. `supports` 变体对 `selector(...)` 之外的小写 `not(`/`and(`/`or(` 补齐运算符空白。
    for pruned in [
        "supports-[not(display:flex)]:p-4",
        "supports-[not(display:flex)]:backdrop-blur-md",
        "not-supports-[not(display:bogus)]:p-4",
        "supports-[not(selector(:not(.a)))]:p-4",
        "not-supports-[((display:flex)and(color:red))]:p-4",
    ] {
        let c = ds
            .compile_checked(pruned, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{pruned}` unexpected err: {e}"))
            .unwrap_or_else(|| panic!("`{pruned}` must still resolve as recognized candidate"));
        assert!(
            !c.supports_active(CapabilityMatrix::CURRENT) && c.is_empty(),
            "`{pruned}` should evaluate false and prune nodes in CURRENT"
        );
    }
    for active in [
        "supports-[not(display:bogus)]:p-4",
        "not-supports-[not(display:flex)]:p-4",
        "supports-[(display:flex)and(color:red)]:p-4",
        "supports-[(display:bogus)or(color:red)]:p-4",
        "supports-[(display:flex)and(not(color:bogus))]:p-4",
        "not-supports-[not(selector(:not(.a)))]:p-4",
        "supports-[selector(:not(.a))]:p-4",
        r"supports-[selector(.a\()and(display:flex)]:p-4",
    ] {
        let c = ds
            .compile_checked(active, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("`{active}` unexpected err: {e}"))
            .unwrap_or_else(|| panic!("`{active}` must compile"));
        assert!(
            c.supports_active(CapabilityMatrix::CURRENT) && !c.is_empty(),
            "`{active}` should evaluate true and keep nodes active in CURRENT"
        );
    }
    assert!(matches!(
        ds.compile_checked(
            "not-supports-[not(display:flex)]:backdrop-blur-md",
            CapabilityMatrix::CURRENT,
        )
        .unwrap_err()
        .status,
        zenui_style::cascade::CapabilityStatus::Deferred { step: "S09", .. }
    ));
    for invalid_supports in [
        "supports-[NOT(display:flex)]:p-4",
        "not-supports-[(display:flex)and(color:red)]:p-4",
    ] {
        assert!(
            matches!(
                ds.compile_checked(invalid_supports, CapabilityMatrix::CURRENT)
                    .unwrap_err()
                    .status,
                zenui_style::cascade::CapabilityStatus::Unsupported { .. }
            ),
            "`{invalid_supports}` must be Unsupported in CURRENT"
        );
    }

    // 7. 零间距工具统一输出 `0px`，保留 `start-0`/`end-0` 旧式 `calc(...)` 并尊重 `--spacing-0` / 缺省 `--spacing`。
    for (cand, prop) in [
        ("p-0", "padding"),
        ("-m-0", "margin"),
        ("gap-0", "gap"),
        ("leading-0", "line-height"),
        ("text-sm/0", "line-height"),
        ("indent-0", "text-indent"),
        ("-indent-0", "text-indent"),
        ("translate-x-0", "--tw-translate-x"),
        ("-translate-x-0", "--tw-translate-x"),
        ("scroll-m-0", "scroll-margin"),
        ("-scroll-m-0", "scroll-margin"),
        ("scroll-p-0", "scroll-padding"),
        ("inset-0", "inset"),
        ("-inset-0", "inset"),
        ("top-0", "top"),
        ("-top-0", "top"),
        ("inset-s-0", "inset-inline-start"),
        ("-inset-s-0", "inset-inline-start"),
        ("auto-cols-0", "grid-auto-columns"),
        ("auto-rows-0", "grid-auto-rows"),
        ("w-0", "width"),
        ("h-0", "height"),
    ] {
        assert_decl(&mut ds, cand, prop, "0px");
    }
    for (cand, prop, expected) in [
        ("start-0", "inset-inline-start", "calc(var(--spacing) * 0)"),
        (
            "-start-0",
            "inset-inline-start",
            "calc(var(--spacing) * -0)",
        ),
        ("end-0", "inset-inline-end", "calc(var(--spacing) * 0)"),
        ("-end-0", "inset-inline-end", "calc(var(--spacing) * -0)"),
        ("start-1", "inset-inline-start", "calc(var(--spacing) * 1)"),
        (
            "-start-1",
            "inset-inline-start",
            "calc(var(--spacing) * -1)",
        ),
        ("end-1", "inset-inline-end", "calc(var(--spacing) * 1)"),
        ("-end-1", "inset-inline-end", "calc(var(--spacing) * -1)"),
    ] {
        assert_decl(&mut ds, cand, prop, expected);
    }
    let mut custom_zero = DesignSystem::with_theme_overrides(&[("--spacing-0", "4px")]);
    assert_decl(&mut custom_zero, "p-0", "padding", "var(--spacing-0)");
    assert_decl(
        &mut custom_zero,
        "-m-0",
        "margin",
        "calc(var(--spacing-0) * -1)",
    );
    assert_decl(&mut custom_zero, "inset-0", "inset", "var(--spacing-0)");
    assert_decl(
        &mut custom_zero,
        "start-0",
        "inset-inline-start",
        "var(--spacing-0)",
    );
    assert_decl(&mut custom_zero, "auto-cols-0", "grid-auto-columns", "0px");

    let mut no_spacing = DesignSystem::with_theme(&[]);
    for cand in [
        "p-0",
        "-m-0",
        "inset-0",
        "start-0",
        "auto-cols-0",
        "w-0",
        "leading-0",
    ] {
        assert!(
            no_spacing.compile_candidate(cand).is_none(),
            "`{cand}` must return None when `--spacing` is absent"
        );
    }

    // 8. 多字节 UTF-8 任意值跨越第 10 字节边界不得 panic，且在 CURRENT 下正常拒收。
    for utf8_cand in [
        "text-[中文测试]",
        "text-[aaaaaaaaaé]",
        "bg-[aaaaaaaaaé]",
        "border-[aaaaaaaaaé]",
        "outline-[aaaaaaaaaé]",
        "ring-[aaaaaaaaaé]",
        "ring-offset-[aaaaaaaaaé]",
        "decoration-[aaaaaaaaaé]",
        "stroke-[aaaaaaaaaé]",
        "text-[--spacingé(4)]",
        "shadow-[0_0_2px_aaaaaaaaaé]",
    ] {
        assert!(
            ds.parse_candidate(utf8_cand).is_some(),
            "`{utf8_cand}` should parse without panicking"
        );
        assert!(
            ds.compile_candidate(utf8_cand).is_some(),
            "`{utf8_cand}` should compile without panicking"
        );
        assert!(
            ds.get_class_order(&[utf8_cand])[0].1.is_some(),
            "`{utf8_cand}` should order without panicking"
        );
        assert!(
            ds.compile_checked(utf8_cand, CapabilityMatrix::CURRENT)
                .is_err(),
            "`{utf8_cand}` must fail cleanly in CURRENT"
        );
    }

    // 9. 超精度小数间距/透明度倍数、空任意数据类型提示与行高/space-0 主题覆写对齐上游。
    assert_decl(
        &mut ds,
        "p-4503599627370495.5",
        "padding",
        "calc(var(--spacing) * 4503599627370495.5)",
    );
    for rejected_frac_or_hint in [
        "p-4503599627370496.5",
        "p-9007199254740992.5",
        "p-100000000000000000000.5",
        "p-1000000000000000.25",
        "opacity-9007199254740992.5",
        "bg-red-500/9007199254740992.5",
        "text-[:x]",
        "text-[length:]",
        "text-[:]",
        "text-[length:_]",
        "text-[_]",
        "p-[length:]",
        "text-sm/px",
        "text-[16px]/px",
    ] {
        assert!(
            ds.compile_candidate(rejected_frac_or_hint).is_none(),
            "`{rejected_frac_or_hint}` must be rejected"
        );
    }
    assert_decl(&mut ds, "text-[foo.bar:baz]", "color", "foo.bar:baz");
    assert_decl(&mut ds, "text-[a:b]", "color", "b");
    assert_decl(&mut ds, "text-[a_b:c]", "color", "a b:c");
    assert_decl(&mut custom_zero, "text-sm/0", "line-height", "0px");
    let sx0 = custom_zero.compile_candidate("space-x-0").unwrap();
    assert!(sx0.all_nodes().any(|n| matches!(
        n,
        AstNode::Rule { nodes, .. }
            if nodes.iter().any(|inner| matches!(
                inner,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == "margin-inline-start"
                        && v == "calc(var(--spacing-0) * var(--tw-space-x-reverse))"
            ))
    )));
    let sy0 = custom_zero.compile_candidate("space-y-0").unwrap();
    assert!(sy0.all_nodes().any(|n| matches!(
        n,
        AstNode::Rule { nodes, .. }
            if nodes.iter().any(|inner| matches!(
                inner,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == "margin-block-start"
                        && v == "calc(var(--spacing-0) * var(--tw-space-y-reverse))"
            ))
    )));
    let mut custom_leading = DesignSystem::with_theme_overrides(&[("--leading-none", "1.1")]);
    assert_decl(
        &mut custom_leading,
        "text-sm/none",
        "line-height",
        "var(--leading-none)",
    );
    assert_decl(
        &mut custom_leading,
        "leading-none",
        "line-height",
        "var(--leading-none)",
    );
    assert!(
        ds.compile_checked(
            "supports-[(--x:and(1))]:p-4",
            CapabilityMatrix::FULL_CASCADE
        )
        .unwrap()
        .is_some()
    );

    // 10. Tailwind 主题函数（`--spacing()`、`--alpha()`、`--theme()`、`theme()`）统一展开与错误拦截。
    for (cand, prop, expected) in [
        ("w-[--spacing(0)]", "width", "0px"),
        ("w-[--spacing(-0)]", "width", "0px"),
        ("w-[--spacing(1)]", "width", "var(--spacing)"),
        ("w-[--spacing(-4)]", "width", "calc(var(--spacing) * -4)"),
        (
            "w-[--spacing(0_+_4)]",
            "width",
            "calc(var(--spacing) * 0 + 4)",
        ),
        (
            "w-[--spacing(1_+_2)]",
            "width",
            "calc(var(--spacing) * 1 + 2)",
        ),
        (
            "w-[calc(--spacing(4)+1px)]",
            "width",
            "calc(calc(var(--spacing) * 4) + 1px)",
        ),
        (
            "[--card-spacing:--spacing(3)]",
            "--card-spacing",
            "calc(var(--spacing) * 3)",
        ),
        (
            "bg-[--alpha(var(--color-red-500)/50%)]",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) 50%, transparent)",
        ),
        ("bg-[--alpha(red/100%)]", "background-color", "red"),
        (
            "bg-[--alpha(red/0.5)]",
            "background-color",
            "color-mix(in oklab, red 50%, transparent)",
        ),
        (
            "bg-[--alpha(red/-0.5)]",
            "background-color",
            "color-mix(in oklab, red -50%, transparent)",
        ),
        (
            "shadow-[0_0_2px_--alpha(var(--c)/50%)]",
            "--tw-shadow",
            "0 0 2px var(--tw-shadow-color, color-mix(in oklab, var(--c) 50%, transparent))",
        ),
        (
            "bg-[--alpha(--theme(--color-red-500)/50%)]",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) 50%, transparent)",
        ),
        ("w-[--theme(--spacing)]", "width", "var(--spacing)"),
        ("w-[--theme(--spacing_inline)]", "width", "0.25rem"),
        (
            "w-[--theme(--spacing,_8px)]",
            "width",
            "var(--spacing, 8px)",
        ),
        (
            "bg-[--theme(--color-red-500/50%)]",
            "background-color",
            "color-mix(in oklab, var(--color-red-500) 50%, transparent)",
        ),
        ("bg-[--theme(--missing,_blue)]", "background-color", "blue"),
        ("w-[theme(--spacing)]", "width", "0.25rem"),
        ("w-[theme(spacing.4)]", "width", "1rem"),
        (
            "bg-[theme('colors.red.500/50%')]",
            "background-color",
            "color-mix(in oklab, oklch(63.7% 0.237 25.331) 50%, transparent)",
        ),
    ] {
        assert_decl(&mut ds, cand, prop, expected);
    }
    for current_ok_theme_fn in [
        "text-[--spacing(4)]",
        "w-[theme(--spacing)]",
        "bg-[--alpha(var(--color-red-500)/50%)]",
        "bg-[--theme(--color-red-500/50%)]",
        "w-[calc(--spacing(4)+1px)]",
    ] {
        assert!(
            ds.compile_checked(current_ok_theme_fn, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("`{current_ok_theme_fn}` should pass CURRENT: {e}"))
                .is_some()
        );
    }
    for invalid_theme_fn in [
        "w-[--spacing()]",
        "w-[--spacing(1,2)]",
        "bg-[--theme(--missing)]",
        "bg-[--alpha(red)]",
    ] {
        assert!(
            ds.compile_candidate(invalid_theme_fn).is_none(),
            "`{invalid_theme_fn}` must fail to compile"
        );
    }
    assert!(
        no_spacing
            .compile_candidate("text-[--spacing(4)]")
            .is_none()
    );
}

#[test]
fn variant_bound_snapshots_resist_in_place_mutation_and_fail_closed_on_unknown_variants() {
    use zenui_style::cascade::CapabilityStatus;

    let cur = CapabilityMatrix::CURRENT;
    let sv = |r: &str| Variant::Static { root: r.into() };
    let cv = |r: &str, v: Variant| Variant::Compound {
        root: r.into(),
        variant: Arc::new(v),
        modifier: None,
    };
    let mut ds = DesignSystem::new();
    let pv = |ds: &mut DesignSystem, s: &str| ds.parse_variant(s).unwrap().clone();
    let (starting, sup_table, sup_flex, hover, before) = (
        pv(&mut ds, "[@starting-style]"),
        pv(&mut ds, "supports-[display:table]"),
        pv(&mut ds, "supports-[display:flex]"),
        pv(&mut ds, "hover"),
        pv(&mut ds, "before"),
    );
    let bad_sup = Variant::Functional {
        root: "supports".into(),
        value: Some(VariantValue {
            kind: VariantValueKind::Arbitrary,
            value: "display:flex)and(color:red".into(),
        }),
        modifier: None,
    };

    // 1. 替换 `md:p-4` 的 `variants[0]` 不得复用旧 `md` 下标快照。
    let mut c = ds.compile_candidate("md:p-4").unwrap();
    c.candidate.variants = vec![starting.clone()];
    assert!(matches!(
        c.check_capability(cur).unwrap_err().status,
        CapabilityStatus::Deferred { step: "S06", .. }
    ));
    c.candidate.variants = vec![sup_table];
    assert!(!c.supports_active(cur));
    c.candidate.variants = vec![bad_sup];
    assert!(c.check_capability(cur).is_err());

    // 2. 反向绕过：死/活动 `@supports` 替换为其他变体不得误短路或放行条件 `container-type`。
    let mut c = ds
        .compile_candidate("supports-[display:table]:p-4")
        .unwrap();
    c.candidate.variants = vec![hover.clone()];
    assert!(c.supports_active(cur) && c.check_capability(cur).is_ok());
    c.candidate.variants = vec![starting];
    assert!(c.check_capability(cur).is_err());

    let mut c = ds
        .compile_candidate("supports-[display:table]:m-4")
        .unwrap();
    c.candidate.variants = vec![sup_flex];
    assert!(matches!(
        c.check_capability(cur).unwrap_err().status,
        CapabilityStatus::Deferred { step: "S02", .. }
    ));
    let mut c = ds
        .compile_candidate("supports-[display:flex]:@container")
        .unwrap();
    c.candidate.variants = vec![hover.clone()];
    assert!(c.check_capability(cur).is_err());

    // 3. 插入/删除/重排：`Variant` 键控快照对调序免疫，插入/暴露非法变体闭默认拒。
    let mut c = ds.compile_candidate("md:hover:p-4").unwrap();
    c.candidate.variants.swap(0, 1);
    assert!(c.check_capability(cur).is_ok());
    c.candidate.variants.insert(0, before);
    assert!(c.check_capability(cur).is_err());
    let mut c = ds
        .compile_candidate("supports-[display:table]:before:p-4")
        .unwrap();
    c.candidate.variants.remove(0);
    assert!(c.check_capability(cur).is_err());
    let mut themed = DesignSystem::with_theme_overrides(&[("--sq", "(display: flex)")]);
    let mut c = themed
        .compile_candidate("not-supports-[--theme(--sq)]:hover:p-4")
        .unwrap();
    c.candidate.variants.swap(0, 1);
    assert!(!c.supports_active(cur));

    // 4. 未入快照断点、未知静态/复合变体一律闭默认拒；内置非断点静态变体保持通过。
    let mut p4 = ds.compile_candidate("p-4").unwrap();
    for v in [
        sv("sm"),
        sv("tablet"),
        sv("bogus"),
        cv("group", sv("md")),
        cv("not", sv("sm")),
        cv("bogus", hover.clone()),
    ] {
        p4.candidate.variants = vec![v];
        assert!(p4.check_capability(cur).is_err());
    }
    p4.candidate.variants = vec![hover];
    assert!(p4.check_capability(cur).is_ok());
}
