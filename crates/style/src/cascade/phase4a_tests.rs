//! Phase 4A 渲染引擎内容预设与双层闭默认能力握手单元测试。
//!
//! 本模块不依赖 `runtime-css`，在 `--no-default-features`、`--features enforce-render-caps`
//! 与 `--all-features` 下均可独立编译并验证单源能力位掩码与 `attr()` 闭默认桩。

use super::*;

#[test]
fn first_missing_feature_covers_all_seven_bits_and_unknown_fallback() {
    let cases = [
        (CapabilityFlags::CSS_GRID, "css-grid"),
        (CapabilityFlags::GRADIENTS, "gradients"),
        (CapabilityFlags::DASHED_BORDERS, "dashed-borders"),
        (CapabilityFlags::MOTION, "motion"),
        (CapabilityFlags::SHADOWS, "shadows"),
        (CapabilityFlags::EFFECTS, "effects"),
        (CapabilityFlags::CSS_ATTR, "css-attr"),
    ];
    for (flag, expected_feature) in cases {
        assert_eq!(
            flag.first_missing_feature(CapabilityFlags::NONE)
                .map(|(_, feat)| feat),
            Some(expected_feature),
            "missing feature name mismatch for {flag:?}"
        );
        assert_eq!(flag.first_missing_feature(flag), None);
        assert_eq!(
            flag.first_missing_feature(CapabilityFlags(CapabilityFlags::ALL_KNOWN_MASK)),
            None
        );
    }

    // 组合掩码按位序返回首个缺失能力，并在提供该能力后推进到下一个缺失能力。
    let combined = CapabilityFlags::SHADOWS.union(CapabilityFlags::EFFECTS);
    assert_eq!(
        combined
            .first_missing_feature(CapabilityFlags::NONE)
            .map(|(_, f)| f),
        Some("shadows")
    );
    assert_eq!(
        combined
            .first_missing_feature(CapabilityFlags::SHADOWS)
            .map(|(_, f)| f),
        Some("effects")
    );
    assert_eq!(combined.first_missing_feature(combined), None);

    // 未知保留位在无可用位覆盖时指向 `full`。
    let unknown = CapabilityFlags(1 << 31);
    assert_eq!(
        unknown
            .first_missing_feature(CapabilityFlags(CapabilityFlags::ALL_KNOWN_MASK))
            .map(|(_, f)| f),
        Some("full")
    );
}

#[test]
fn compiled_render_caps_matches_active_features() {
    assert_eq!(ENFORCE_RENDER_CAPS, cfg!(feature = "enforce-render-caps"));
    if !ENFORCE_RENDER_CAPS {
        assert_eq!(COMPILED_RENDER_CAPS.bits(), CapabilityFlags::ALL_KNOWN_MASK);
    } else {
        let mut expected = 0u32;
        if cfg!(feature = "render-cap-css-grid") {
            expected |= CapabilityFlags::CSS_GRID.bits();
        }
        if cfg!(feature = "render-cap-gradients") {
            expected |= CapabilityFlags::GRADIENTS.bits();
        }
        if cfg!(feature = "render-cap-dashed-borders") {
            expected |= CapabilityFlags::DASHED_BORDERS.bits();
        }
        if cfg!(feature = "render-cap-motion") {
            expected |= CapabilityFlags::MOTION.bits();
        }
        if cfg!(feature = "render-cap-shadows") {
            expected |= CapabilityFlags::SHADOWS.bits();
        }
        if cfg!(feature = "render-cap-effects") {
            expected |= CapabilityFlags::EFFECTS.bits();
        }
        if cfg!(feature = "render-cap-css-attr") {
            expected |= CapabilityFlags::CSS_ATTR.bits();
        }
        assert_eq!(COMPILED_RENDER_CAPS.bits(), expected);
    }

    // 零能力位在任何特性组合下均合法。
    const { assert_target_caps::<0>() };
}

#[test]
fn inline_decl_and_style_set_required_caps_and_atomic_cache() {
    let cases = [
        ("display: flex; padding: 8px", CapabilityFlags::NONE),
        ("display: grid", CapabilityFlags::CSS_GRID),
        (
            "background-image: linear-gradient(red, blue)",
            CapabilityFlags::GRADIENTS,
        ),
        ("border-style: dashed", CapabilityFlags::DASHED_BORDERS),
        ("transition: opacity 200ms", CapabilityFlags::MOTION),
        ("box-shadow: 0 2px 4px black", CapabilityFlags::SHADOWS),
        ("filter: blur(4px)", CapabilityFlags::EFFECTS),
        (
            "--c: attr(data-c type(<color>), rgb(10, 20, 30)); color: var(--c)",
            CapabilityFlags::CSS_ATTR,
        ),
    ];

    for (css, expected) in cases {
        let decls = InlineDecl::parse_css(css, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|err| panic!("parse_css({css:?}) failed: {err}"));
        let mut decl_caps = CapabilityFlags::NONE;
        for &d in &decls {
            decl_caps = decl_caps.union(d.required_caps());
        }
        assert_eq!(decl_caps, expected, "InlineDecl::required_caps for {css:?}");

        let mut input = ComposeInput::new();
        for d in decls {
            input = input.with_inline(d);
        }
        let style_set = Compose::run(input).expect("compose style set");
        // 首次计算并写入原子缓存，二次读取直接命中缓存且结果完全一致。
        let first = style_set.try_required_caps().expect("first required_caps");
        let second = style_set.try_required_caps().expect("cached required_caps");
        assert_eq!(first, expected, "StyleSet::try_required_caps for {css:?}");
        assert_eq!(second, expected);
    }

    // `InlineDecl::from_decl` 哨兵路径对类型化阴影/基础声明均返回正确能力位。
    let shadow_parsed =
        InlineDecl::parse_css("box-shadow: 0 1px 2px black", CapabilityMatrix::CURRENT)
            .expect("parse box-shadow");
    let raw_decl = InlineDecl::from_decl(shadow_parsed[0].decl());
    assert_eq!(raw_decl.required_caps(), CapabilityFlags::SHADOWS);
}

#[test]
fn theme_vars_required_caps_tracks_attr_and_invalidates_on_mutation() {
    let mut vars = ThemeVars::new();
    vars.insert("--brand", "rgb(10, 20, 30)")
        .expect("insert pure literal");
    assert_eq!(vars.required_caps(), CapabilityFlags::NONE);

    // 写入含 `attr(...)` 的主题自定义属性后必须清除缓存并上报 `CSS_ATTR`。
    vars.insert("--dynamic-c", "attr(data-c type(<color>))")
        .expect("insert attr var");
    assert_eq!(vars.required_caps(), CapabilityFlags::CSS_ATTR);

    // 覆写回纯字面量后缓存同步失效并恢复为 `NONE`。
    vars.insert("--dynamic-c", "rgb(255, 0, 0)")
        .expect("overwrite with literal");
    assert_eq!(vars.required_caps(), CapabilityFlags::NONE);
}

#[cfg(all(
    feature = "enforce-render-caps",
    not(feature = "render-cap-css-attr"),
    not(feature = "runtime-css")
))]
#[test]
fn attr_stub_fails_closed_with_unsupported_render_capability() {
    let decls = InlineDecl::parse_css(
        "--c: attr(data-c type(<color>), rgb(10, 20, 30)); color: var(--c)",
        CapabilityMatrix::CURRENT,
    )
    .expect("CURRENT allows attr() inside custom property");
    let mut input = ComposeInput::new();
    for d in decls {
        input = input.with_inline(d);
    }
    let style_set = Compose::run(input).expect("compose style set");
    let env = Environment::default();
    let facts = Facts::standalone(NodeFacts::new("view").with_attr("data-c", "red"));
    let inherited = Inherited::root(&env);
    let input = ResolveInput::new(style_set, &facts, &inherited, &env, ThemeGeneration::new(0));
    let err = Resolve::run(input).expect_err("attr() stub must fail closed");
    assert!(
        matches!(
            err,
            ResolveError::UnsupportedRenderCapability {
                feature: "css-attr",
                ..
            }
        ),
        "expected UnsupportedRenderCapability(css-attr), got {err:?}"
    );
}
