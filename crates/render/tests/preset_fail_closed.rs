//! Phase 4A 内容预设与双层闭默认契约集成测试。
//!
//! 本测试目标刻意不依赖 `standard`/`full` 专属符号，在 `--no-default-features --features minimal`、
//! `--no-default-features --features standard` 与 `--no-default-features --features full` 下均可独立编译运行，
//! 逐项核对：
//! 1. 核心最小 UI 在所有预设下正常构图；
//! 2. 全部 7 项可选 CSS 能力（直接声明、`var(--*)` 主题变量间接求值与 `::before` 伪元素）在对应 feature
//!    关闭时于 `Scene::build_with` 返回显式 `Err(SceneError::UnsupportedCapability { feature, .. })`，
//!    开启时正常通过；
//! 3. 编译期 `IconGlyph` 与自定义 `IconRegistry` 在全预设（含 `minimal`）下零 `UnknownIcon` 均可用，未注册名称显式返回 `UnknownIcon`；
//! 4. `assert_target_caps`（Layer-1 共享 `const fn`）对每个缺失能力位均触发携带准确 feature 名的 panic。

use std::convert::Infallible;

use zenui::style::cascade::{
    COMPILED_RENDER_CAPS, CapabilityFlags, CapabilityMatrix, CompiledSheet, Compose, ComposeInput,
    ENFORCE_RENDER_CAPS, InlineDecl, Sheet, assert_target_caps,
};
use zenui::style::theme::Theme;
use zenui_presentation::{
    Appearance, NodeId, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode,
    SnapshotSemantics, SnapshotText, SnapshotValue,
};
use zenui_render::{
    IconRegistry, IconShape, InteractionPaths, Scene, SceneEnv, SceneError, Viewport,
};

fn text_attr(name: &'static str, value: &str) -> SnapshotAttr {
    SnapshotAttr::new(name, SnapshotValue::text(value.to_owned()))
}

fn node_id(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("nonzero"))
}

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn style_set_from_inline(css: &str) -> zenui::style::cascade::StyleSet {
    let decls = InlineDecl::parse_css(css, CapabilityMatrix::CURRENT)
        .unwrap_or_else(|err| panic!("parse inline {css:?}: {err}"));
    let mut input = ComposeInput::new();
    for d in decls {
        input = input.with_inline(d);
    }
    Compose::run(input).expect("compose style set")
}

fn snapshot_with_inline(css: &str, attrs: Vec<SnapshotAttr>) -> PresentationSnapshot {
    let style_set = style_set_from_inline(css);
    let root = SnapshotNode::Element(
        SnapshotElement::new(
            node_id(1),
            "view",
            attrs,
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(style_set),
    );
    PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1)
}

fn assert_capability_outcome(
    res: Result<Scene, SceneError>,
    enabled: bool,
    expected_feature: &'static str,
    label: &str,
) {
    if enabled {
        res.unwrap_or_else(|err| {
            panic!("{label}: expected Ok when `{expected_feature}` is enabled, got {err:?}")
        });
    } else {
        match res {
            Err(SceneError::UnsupportedCapability { feature, .. }) => {
                assert_eq!(
                    feature, expected_feature,
                    "{label}: wrong missing feature name"
                );
            }
            other => {
                panic!(
                    "{label}: expected Err(SceneError::UnsupportedCapability {{ feature: {expected_feature:?} }}) when disabled, got {other:?}"
                );
            }
        }
    }
}

#[test]
fn core_minimal_ui_builds_cleanly_in_every_preset() {
    const {
        assert!(
            ENFORCE_RENDER_CAPS,
            "zenui-render must enable enforce-render-caps"
        );
    }

    let text_key = node_id(3).presentation_key();
    let label_el = SnapshotNode::Element(
        SnapshotElement::new(
            node_id(2),
            "text",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Text(SnapshotText::new(
                text_key,
                "Minimal Preset OK".to_owned(),
            ))],
        )
        .with_style_set(style_set_from_inline(
            "font-size: 16px; color: rgb(20, 20, 20); opacity: 0.9",
        )),
    );
    let root = SnapshotNode::Element(
        SnapshotElement::new(
            node_id(1),
            "view",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![label_el],
        )
        .with_style_set(style_set_from_inline(
            "display: flex; flex-direction: column; padding: 16px; gap: 8px; background-color: rgb(245, 245, 245); border: 1px solid rgb(200, 200, 200); border-radius: 8px",
        )),
    );
    let snapshot = PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1);
    let scene = Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("core flex/solid/rounded/opacity UI must build in every preset");
    assert!(scene.elements().len() >= 2);
}

#[test]
fn all_seven_direct_capabilities_match_compiled_preset() {
    let cases: &[(&str, bool, &str, Vec<SnapshotAttr>)] = &[
        (
            "display: grid; grid-template-columns: 1fr 1fr",
            cfg!(feature = "css-grid"),
            "css-grid",
            Vec::new(),
        ),
        (
            "background-image: linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))",
            cfg!(feature = "gradients"),
            "gradients",
            Vec::new(),
        ),
        (
            "border: 2px dashed rgb(0, 0, 0)",
            cfg!(feature = "dashed-borders"),
            "dashed-borders",
            Vec::new(),
        ),
        (
            "transition: opacity 200ms ease",
            cfg!(feature = "motion"),
            "motion",
            Vec::new(),
        ),
        (
            "box-shadow: 0 2px 6px rgba(0, 0, 0, 0.25)",
            cfg!(feature = "shadows"),
            "shadows",
            Vec::new(),
        ),
        (
            "filter: blur(4px)",
            cfg!(feature = "effects"),
            "effects",
            Vec::new(),
        ),
        (
            "--p4a-c: attr(data-tint type(<color>), rgb(10, 20, 30)); color: var(--p4a-c)",
            cfg!(feature = "css-attr"),
            "css-attr",
            vec![text_attr("data-tint", "rgb(40, 80, 120)")],
        ),
    ];

    for (css, enabled, feature, attrs) in cases {
        let snap = snapshot_with_inline(css, attrs.clone());
        let res = Scene::build_with(
            &snap,
            viewport(),
            &SceneEnv::default(),
            &InteractionPaths::default(),
        );
        assert_capability_outcome(res, *enabled, feature, css);
    }
}

#[test]
fn var_indirection_through_theme_custom_vars_fails_closed() {
    // 覆盖两种间接路径：
    // - `expect_zero_static_caps == true` 的条目在静态内联声明中 `required_caps == 0`，
    //   精准验证级联后 `verify_computed_style_capabilities` 与主题 `ThemeVars::required_caps()` 拦截；
    // - 其余属性（`box-shadow`/`filter`/`background-blend-mode`/`transition`）对 `var()` 在静态阶段即标位，
    //   由级联前 `verify_render_capabilities` 拦截。
    let cases: &[(&str, &str, &str, bool, &str, bool)] = &[
        (
            "display: var(--p4a-disp)",
            "--p4a-disp",
            "grid",
            cfg!(feature = "css-grid"),
            "css-grid",
            true,
        ),
        (
            "background-image: var(--p4a-bg)",
            "--p4a-bg",
            "linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))",
            cfg!(feature = "gradients"),
            "gradients",
            true,
        ),
        (
            "border-width: 2px; border-style: var(--p4a-bs); border-color: rgb(0, 0, 0)",
            "--p4a-bs",
            "dashed",
            cfg!(feature = "dashed-borders"),
            "dashed-borders",
            true,
        ),
        (
            "box-shadow: var(--p4a-sh)",
            "--p4a-sh",
            "0 2px 4px rgba(0, 0, 0, 0.2)",
            cfg!(feature = "shadows"),
            "shadows",
            false,
        ),
        (
            "filter: var(--p4a-fl)",
            "--p4a-fl",
            "blur(4px)",
            cfg!(feature = "effects"),
            "effects",
            false,
        ),
        (
            "background-blend-mode: var(--p4a-bm)",
            "--p4a-bm",
            "normal, multiply",
            cfg!(feature = "effects"),
            "effects",
            false,
        ),
        (
            "transition: var(--p4a-tr)",
            "--p4a-tr",
            "opacity 200ms",
            cfg!(feature = "motion"),
            "motion",
            false,
        ),
        (
            "color: var(--p4a-at)",
            "--p4a-at",
            "attr(data-tint type(<color>), rgb(10, 20, 30))",
            cfg!(feature = "css-attr"),
            "css-attr",
            true,
        ),
    ];

    for (inline_css, var_name, var_val, enabled, feature, expect_zero_static_caps) in cases {
        if *expect_zero_static_caps {
            let ss = style_set_from_inline(inline_css);
            assert_eq!(
                ss.try_required_caps().expect("required_caps"),
                CapabilityFlags::NONE,
                "{inline_css:?} must have static required_caps == 0 to exercise post-cascade / theme check"
            );
        }
        let mut theme = Theme::light();
        theme
            .set_custom_var(*var_name, *var_val)
            .unwrap_or_else(|err| panic!("set_custom_var({var_name}) failed: {err}"));
        let env = SceneEnv::default().with_theme(theme);
        let snap =
            snapshot_with_inline(inline_css, vec![text_attr("data-tint", "rgb(10, 20, 30)")]);
        let res = Scene::build_with(&snap, viewport(), &env, &InteractionPaths::default());
        assert_capability_outcome(res, *enabled, feature, inline_css);
    }
}

#[test]
fn keyframes_var_indirection_fails_closed_when_target_cap_disabled() {
    // `@keyframes` 内经 `var(--*)` 间接产生已禁用渲染能力（`display: grid` / `border-top-style: dashed`）：
    // 在仅开启 `motion` 而关闭 `css-grid`/`dashed-borders` 的构建中，静态能力掩码仅有 `MOTION`，
    // 基础级联也不含网格/虚线，必须在 `motion_pass` 求值后由 `verify_computed_style_capabilities` 拦截。
    let cases: &[(&str, &str, &str, &str, bool, &str)] = &[
        (
            "@keyframes p4a-kf-grid { from { display: var(--p4a-kf-d); } to { display: var(--p4a-kf-d); } } view { animation: p4a-kf-grid 1s linear infinite; }",
            "p4a-kf-var-grid",
            "--p4a-kf-d",
            "grid",
            cfg!(feature = "css-grid"),
            "css-grid",
        ),
        (
            "@keyframes p4a-kf-dash { from { border-top-style: var(--p4a-kf-b); } to { border-top-style: var(--p4a-kf-b); } } view { border-top-width: 2px; border-top-color: rgb(0, 0, 0); animation: p4a-kf-dash 1s linear infinite; }",
            "p4a-kf-var-dash",
            "--p4a-kf-b",
            "dashed",
            cfg!(feature = "dashed-borders"),
            "dashed-borders",
        ),
    ];

    for (sheet_css, key, var_name, var_val, target_enabled, target_feature) in cases {
        let compiled = CompiledSheet::parse_css(sheet_css, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|err| panic!("parse keyframe sheet {key}: {err}"));
        assert_eq!(
            compiled.required_caps(),
            CapabilityFlags::MOTION,
            "{key}: keyframe var() sheet must carry only MOTION statically"
        );
        let sheet = Sheet::try_intern_lowered_class_with(&[*key], || Ok::<_, Infallible>(compiled))
            .expect("infallible")
            .expect("intern keyframe sheet");
        let style_set = Compose::run(ComposeInput::new().with_base(sheet)).expect("compose kf");
        let snap = PresentationSnapshot::new(
            vec![SnapshotNode::Element(
                SnapshotElement::new(
                    node_id(1),
                    "view",
                    Vec::new(),
                    None,
                    SnapshotSemantics::default(),
                    Vec::new(),
                )
                .with_style_set(style_set),
            )],
            None,
            Appearance::Light,
            Vec::new(),
            1,
        );
        let mut theme = Theme::light();
        theme
            .set_custom_var(*var_name, *var_val)
            .expect("set_custom_var");
        let res = Scene::build_with(
            &snap,
            viewport(),
            &SceneEnv::default().with_theme(theme),
            &InteractionPaths::default(),
        );
        let expected_feature = if !cfg!(feature = "motion") {
            "motion"
        } else {
            target_feature
        };
        let expected_ok = cfg!(feature = "motion") && *target_enabled;
        assert_capability_outcome(res, expected_ok, expected_feature, key);
    }
}

#[test]
fn solid_background_clip_text_builds_in_every_preset() {
    let text_key = node_id(2).presentation_key();
    let root = SnapshotNode::Element(
        SnapshotElement::new(
            node_id(1),
            "text",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Text(SnapshotText::new(
                text_key,
                "Clip Text".to_owned(),
            ))],
        )
        .with_style_set(style_set_from_inline(
            "background-color: rgb(255, 0, 0); background-clip: text; color: transparent",
        )),
    );
    let snap = PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1);
    Scene::build_with(
        &snap,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("solid background-clip: text must build cleanly in every preset");
}

#[test]
fn pseudo_element_disabled_capability_fails_closed() {
    // 1. 伪元素直接声明阴影：校验 `StyleSet` 携带 `::before` 规则时的能力拦截。
    let direct_css = "view::before { content: \"*\"; box-shadow: 0 2px 4px black; }";
    let compiled_direct = CompiledSheet::parse_css(direct_css, CapabilityMatrix::CURRENT)
        .expect("parse direct pseudo sheet");
    let direct_sheet = Sheet::try_intern_lowered_class_with(&["p4a-pseudo-direct-shadow"], || {
        Ok::<_, Infallible>(compiled_direct)
    })
    .expect("infallible")
    .expect("intern direct sheet");
    let direct_snap = PresentationSnapshot::new(
        vec![SnapshotNode::Element(
            SnapshotElement::new(
                node_id(1),
                "view",
                Vec::new(),
                None,
                SnapshotSemantics::default(),
                Vec::new(),
            )
            .with_style_set(
                Compose::run(ComposeInput::new().with_base(direct_sheet)).expect("compose direct"),
            ),
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let direct_res = Scene::build_with(
        &direct_snap,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    );
    assert_capability_outcome(
        direct_res,
        cfg!(feature = "shadows"),
        "shadows",
        "pseudo ::before direct box-shadow",
    );

    // 2. 伪元素经 `var(--*)` 间接求值渐变：静态 `required_caps == 0`，主元素不受影响，
    //    精准验证 `PseudoResolveCtx::run` 的级联后 `verify_computed_style_capabilities`。
    let var_css = "view::before { content: \"*\"; background-image: var(--p4a-pseudo-grad); }";
    let compiled_var = CompiledSheet::parse_css(var_css, CapabilityMatrix::CURRENT)
        .expect("parse var pseudo sheet");
    let var_sheet = Sheet::try_intern_lowered_class_with(&["p4a-pseudo-var-gradient"], || {
        Ok::<_, Infallible>(compiled_var)
    })
    .expect("infallible")
    .expect("intern var sheet");
    let mut theme = Theme::light();
    theme
        .set_custom_var(
            "--p4a-pseudo-grad",
            "linear-gradient(rgb(255, 0, 0), rgb(0, 0, 255))",
        )
        .expect("set_custom_var");
    let var_snap = PresentationSnapshot::new(
        vec![SnapshotNode::Element(
            SnapshotElement::new(
                node_id(1),
                "view",
                Vec::new(),
                None,
                SnapshotSemantics::default(),
                Vec::new(),
            )
            .with_style_set(
                Compose::run(ComposeInput::new().with_base(var_sheet)).expect("compose var"),
            ),
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );
    let var_res = Scene::build_with(
        &var_snap,
        viewport(),
        &SceneEnv::default().with_theme(theme),
        &InteractionPaths::default(),
    );
    assert_capability_outcome(
        var_res,
        cfg!(feature = "gradients"),
        "gradients",
        "pseudo ::before var() linear-gradient",
    );
}

#[test]
fn builtin_icons_feature_controls_lucide_lookup_while_custom_registry_stays_active() {
    let icon_snap = |name: &str| {
        let icon = SnapshotNode::Element(SnapshotElement::new(
            node_id(2),
            "icon",
            vec![text_attr("name", name)],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        ));
        let root = SnapshotNode::Element(SnapshotElement::new(
            node_id(1),
            "view",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![icon],
        ));
        PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1)
    };

    // 未在 `IconRegistry` 注册的裸名称返回 `UnknownIcon`。
    let unknown_res = Scene::build_with(
        &icon_snap("check"),
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    );
    assert!(
        matches!(unknown_res, Err(SceneError::UnknownIcon { ref name, .. }) if name == "check"),
        "unregistered bare icon name must return UnknownIcon, got {unknown_res:?}"
    );

    // 编译期 `IconGlyph` 在所有预设（含 minimal）下零未用链接开销且 100% 可解析。
    let glyph_icon = SnapshotNode::Element(SnapshotElement::new(
        node_id(4),
        "icon",
        vec![SnapshotAttr::new(
            "glyph",
            SnapshotValue::Icon(zenui_icons_lucide::CHECK),
        )],
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    ));
    let glyph_root = SnapshotNode::Element(SnapshotElement::new(
        node_id(3),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        vec![glyph_icon],
    ));
    let glyph_snap =
        PresentationSnapshot::new(vec![glyph_root], None, Appearance::Light, Vec::new(), 1);
    Scene::build_with(
        &glyph_snap,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("compile-time IconGlyph must work in all presets including minimal");

    // 自定义 IconRegistry 图标在所有预设（含 minimal）下始终可用。
    let custom_registry = IconRegistry::new().with(
        "p4a-custom-line",
        IconShape::from_svg_path("M 4 12 L 20 12").expect("valid svg path"),
    );
    let custom_env = SceneEnv::default().with_icons(custom_registry);
    Scene::build_with(
        &icon_snap("p4a-custom-line"),
        viewport(),
        &custom_env,
        &InteractionPaths::default(),
    )
    .expect("custom IconRegistry must work in all presets");
}

#[test]
fn layer1_assert_target_caps_panics_with_feature_name_when_missing() {
    // 0 能力位在任何预设下均通过编译期 const 断言。
    const { assert_target_caps::<0>() };

    fn check_bit<const BIT: u32>(enabled: bool, expected_feature: &str) {
        let outcome = std::panic::catch_unwind(assert_target_caps::<BIT>);
        if enabled {
            assert!(
                outcome.is_ok(),
                "assert_target_caps::<{BIT}> must succeed when `{expected_feature}` is enabled"
            );
        } else {
            let err = outcome.expect_err(&format!(
                "assert_target_caps::<{BIT}> must panic when `{expected_feature}` is disabled"
            ));
            let msg = err
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| err.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("");
            assert!(
                msg.contains(expected_feature),
                "Layer-1 panic message must name `{expected_feature}`, got {msg:?}"
            );
        }
    }

    check_bit::<{ CapabilityFlags::CSS_GRID.bits() }>(cfg!(feature = "css-grid"), "css-grid");
    check_bit::<{ CapabilityFlags::GRADIENTS.bits() }>(cfg!(feature = "gradients"), "gradients");
    check_bit::<{ CapabilityFlags::DASHED_BORDERS.bits() }>(
        cfg!(feature = "dashed-borders"),
        "dashed-borders",
    );
    check_bit::<{ CapabilityFlags::MOTION.bits() }>(cfg!(feature = "motion"), "motion");
    check_bit::<{ CapabilityFlags::SHADOWS.bits() }>(cfg!(feature = "shadows"), "shadows");
    check_bit::<{ CapabilityFlags::EFFECTS.bits() }>(cfg!(feature = "effects"), "effects");
    check_bit::<{ CapabilityFlags::CSS_ATTR.bits() }>(cfg!(feature = "css-attr"), "css-attr");

    // 未知能力位在 `enforce-render-caps` 下始终 fail-closed。
    let unknown = std::panic::catch_unwind(assert_target_caps::<{ 1u32 << 31 }>);
    assert!(unknown.is_err(), "unknown capability bit must panic");

    // `COMPILED_RENDER_CAPS` 与激活 feature 位图严格一致。
    assert_eq!(
        COMPILED_RENDER_CAPS.contains(CapabilityFlags::CSS_GRID),
        cfg!(feature = "css-grid")
    );
    assert_eq!(
        COMPILED_RENDER_CAPS.contains(CapabilityFlags::GRADIENTS),
        cfg!(feature = "gradients")
    );
    assert_eq!(
        COMPILED_RENDER_CAPS.contains(CapabilityFlags::DASHED_BORDERS),
        cfg!(feature = "dashed-borders")
    );
    assert_eq!(
        COMPILED_RENDER_CAPS.contains(CapabilityFlags::MOTION),
        cfg!(feature = "motion")
    );
    assert_eq!(
        COMPILED_RENDER_CAPS.contains(CapabilityFlags::SHADOWS),
        cfg!(feature = "shadows")
    );
    assert_eq!(
        COMPILED_RENDER_CAPS.contains(CapabilityFlags::EFFECTS),
        cfg!(feature = "effects")
    );
    assert_eq!(
        COMPILED_RENDER_CAPS.contains(CapabilityFlags::CSS_ATTR),
        cfg!(feature = "css-attr")
    );
}
