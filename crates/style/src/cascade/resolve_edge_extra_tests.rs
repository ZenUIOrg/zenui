//! 级联与 resolve 深度边界回归测试（自定义属性、`@property`、Color 4/5、简写与文法校验）。

use std::sync::Arc;

use super::{
    AspectRatioVal, CapabilityMatrix, CascadeDirection, ColorRgba, CompiledSheet, ElementTree,
    Environment, Facts, FixedFactor, FixedPercent, FixedPx, ForcedColorsPref, Inherited,
    LengthPercentage, MAX_CSS_PX_VALUE, NodeFacts, Parse, ParseInput, Resolve, ResolveError,
    ResolveTrace, SheetBuilder, SizeValue, StyleLayers, ThemeVars,
};

fn resolve_css_default(css: &str, env: &Environment) -> ResolveTrace {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).expect("parse css");
    let util = [&sheet];
    let layers = StyleLayers {
        utilities: &util,
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(NodeFacts::new("div").with_classes(["box"]));
    Resolve::resolve_layers_with_trace(&layers, &facts, &Inherited::root(env), None, env)
        .expect("resolve")
}

#[test]
fn custom_prop_string_var_theme_aliases_semicolon_injection_and_wide_fallbacks() {
    // 1. 字符串字面量与非 `var(` 函数名（如 `myvar(`）不得陷入死循环，应原样保留。
    let env = Environment::full_cascade();
    let tr_lit = resolve_css_default(
        r#".box { --s: "var(--missing)"; --m: myvar(1); --u: url("var(--x)"); }"#,
        &env,
    );
    assert_eq!(tr_lit.computed_value("--s"), "\"var(--missing)\"");
    assert_eq!(tr_lit.computed_value("--m"), "myvar(1)");
    assert_eq!(tr_lit.computed_value("--u"), "url(\"var(--x)\")");

    // 2. `ThemeVars` 别名链可递归求值；`strict_theme_tokens` 仅在无回退消费时报错。
    let mut theme = ThemeVars::new();
    theme.insert("--base", "12px").unwrap();
    theme.insert("--space", "var(--base)").unwrap();
    theme.insert("--broken", "var(--ghost)").unwrap();
    let strict_env = Environment {
        theme_vars: Arc::new(theme.clone()),
        strict_theme_tokens: true,
        ..Environment::full_cascade()
    };
    let tr_alias = resolve_css_default(
        ".box { padding-top: var(--space); padding-bottom: var(--broken, 4px); }",
        &strict_env,
    );
    assert_eq!(
        tr_alias.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(12))
    );
    assert_eq!(
        tr_alias.style.layout.padding.bottom,
        LengthPercentage::Px(FixedPx::from_px_i32(4))
    );

    let err_sheet = CompiledSheet::parse_css(
        ".box { padding-top: var(--broken); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let err_layers = StyleLayers {
        utilities: &[&err_sheet],
        ..StyleLayers::EMPTY
    };
    let facts = Facts::standalone(NodeFacts::new("div").with_classes(["box"]));
    let err = Resolve::resolve_layers_with_trace(
        &err_layers,
        &facts,
        &Inherited::root(&strict_env),
        None,
        &strict_env,
    )
    .unwrap_err();
    assert_eq!(
        err,
        ResolveError::MissingThemeToken {
            name: "--ghost".to_owned(),
        }
    );

    // 3. 尾部 `;` 注入触发 IACVT，禁止截断生效。
    let mut semi_theme = ThemeVars::new();
    semi_theme.insert("--v", "10px;").unwrap();
    let semi_env = Environment {
        theme_vars: Arc::new(semi_theme),
        ..Environment::full_cascade()
    };
    let tr_semi = resolve_css_default(
        ".box { padding-top: 8px; padding-top: var(--v); }",
        &semi_env,
    );
    assert_eq!(
        tr_semi.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert!(tr_semi.properties["padding-top"].invalid_at_computed_value_time);

    // 4. `var()` 回退产出 CSS 全局关键字（`initial` / `revert-layer`）须按级联语义生效。
    let tr_wide = resolve_css_default(
        "@layer base, top;
         @layer base { .box { --v: 20px; padding-left: 14px; } }
         @layer top {
           .box {
             --b: var(--missing, initial);
             background-color: var(--b, rgb(255, 0, 0));
             --v: var(--missing, revert-layer);
             padding-top: var(--v);
             padding-left: var(--missing, revert-layer);
           }
         }",
        &env,
    );
    assert_eq!(
        tr_wide.style.paint.background_color,
        ColorRgba::new(255, 0, 0, 255)
    );
    assert_eq!(
        tr_wide.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(20))
    );
    assert_eq!(
        tr_wide.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(14))
    );
}

#[test]
fn registered_property_layers_currentcolor_multipliers_downstream_and_em_font_size_cycle() {
    let env = Environment::full_cascade();

    // 1. `@property` 遵守 `@layer` 优先级。
    let tr_layer = resolve_css_default(
        "@layer a, b;
         @layer b { @property --c { syntax: \"*\"; inherits: false; initial-value: rgb(0, 0, 255); } }
         @layer a { @property --c { syntax: \"*\"; inherits: false; initial-value: rgb(255, 0, 0); } }
         .box { background-color: var(--c); }",
        &env,
    );
    assert_eq!(
        tr_layer.style.paint.background_color,
        ColorRgba::new(0, 0, 255, 255)
    );

    // 2. `@property <color>` 保留 `currentColor` 并跨继承按消费者自身 `color` 求值；`light-dark()` 随 `color-scheme` 切换。
    let sheet_col = CompiledSheet::parse_css(
        "@property --ink { syntax: \"<color>\"; inherits: true; initial-value: currentColor; }
         @property --ld { syntax: \"<color>\"; inherits: false; initial-value: rgb(0, 0, 0); }
         .parent { color: rgb(255, 0, 0); --ink: currentColor; }
         .child {
           color: rgb(0, 0, 255);
           color-scheme: dark;
           --ld: light-dark(rgb(10, 20, 30), rgb(40, 50, 60));
           background-color: var(--ink);
           border-top-color: var(--ld);
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let layers = StyleLayers {
        utilities: &[&sheet_col],
        ..StyleLayers::EMPTY
    };
    let parent_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["parent"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(parent_tr.computed_value("--ink"), "currentcolor");
    let child_inherited = Inherited::from_parent(&parent_tr.style);
    let child_tr = Resolve::resolve_layers_with_trace(
        &layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["child"])),
        &child_inherited,
        Some(&parent_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(
        child_tr.style.paint.background_color,
        ColorRgba::new(0, 0, 255, 255)
    );
    assert_eq!(
        child_tr.style.paint.border_color.top,
        ColorRgba::new(40, 50, 60, 255)
    );

    // 3. `<length>#`、`<length-percentage>` 混合 `em` 绝对化、非法延迟值回退与下游 `--copy: var(--len)` 传播。
    let tr_em = resolve_css_default(
        "@property --len { syntax: \"<length>\"; inherits: false; initial-value: 1px; }
         @property --bad { syntax: \"<length>\"; inherits: false; initial-value: 3px; }
         @property --list { syntax: \"<length>#\"; inherits: false; initial-value: 0px; }
         @property --lp { syntax: \"<length-percentage>\"; inherits: false; initial-value: 0px; }
         .box {
           font-size: 20px;
           --len: 2em;
           --copy: var(--len);
           --bad: 2em bogus;
           --list: 2em, 3em;
           --lp: calc(50% + 2em);
           width: var(--copy);
         }",
        &env,
    );
    assert_eq!(tr_em.computed_value("--len"), "40px");
    assert_eq!(tr_em.computed_value("--copy"), "40px");
    assert_eq!(tr_em.computed_value("--bad"), "3px");
    assert_eq!(tr_em.computed_value("--list"), "40px, 60px");
    assert_eq!(tr_em.computed_value("--lp"), "calc(50% + 40px)");
    assert_eq!(tr_em.computed_value("width"), "40px");

    // 4. `font-size` 与已注册 `em` 自定义属性成环时回退至初始/父级值。
    let parent_fs_sheet = CompiledSheet::parse_css(
        ".parent { font-size: 10px; }
         @property --x { syntax: \"<length>\"; inherits: false; initial-value: 1px; }
         .child { --x: 2em; font-size: var(--x); width: var(--x); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let fs_layers = StyleLayers {
        utilities: &[&parent_fs_sheet],
        ..StyleLayers::EMPTY
    };
    let p_tr = Resolve::resolve_layers_with_trace(
        &fs_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["parent"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    let child_inherited = Inherited::from_parent(&p_tr.style);
    let c_tr = Resolve::resolve_layers_with_trace(
        &fs_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["child"])),
        &child_inherited,
        Some(&p_tr.style),
        &env,
    )
    .unwrap();
    assert_eq!(c_tr.computed_value("--x"), "1px");
    assert_eq!(c_tr.style.text.font_size, FixedPx::from_px_i32(10));
    assert_eq!(c_tr.computed_value("width"), "1px");
}

#[test]
fn style_text_scope_builder_anon_layers_dir_hint_and_supports_custom_prop() {
    let env = Environment::full_cascade();

    // 1. `Parse::run(ParseInput::StyleText)` 无需手工设 `SCOPE` 标志即可命中独立节点与树中子节点。
    let inline_sheet = Parse::run(
        ParseInput::StyleText("color: rgb(255, 0, 0); padding-top: 6px;"),
        CapabilityMatrix::FULL_CASCADE,
    )
    .expect("parse StyleText");
    let inline_layers = StyleLayers {
        components: &[&inline_sheet],
        ..StyleLayers::EMPTY
    };
    let standalone_tr = Resolve::resolve_layers_with_trace(
        &inline_layers,
        &Facts::standalone(NodeFacts::new("div")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        standalone_tr.style.text.color,
        ColorRgba::new(255, 0, 0, 255)
    );
    assert_eq!(
        standalone_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(6))
    );

    let mut tree = ElementTree::new();
    let root = tree.add_node(None, NodeFacts::new("div")).unwrap();
    let child = tree.add_node(Some(root), NodeFacts::new("span")).unwrap();
    let tree = Arc::new(tree);
    let child_tr = Resolve::resolve_layers_with_trace(
        &inline_layers,
        &Facts::in_tree(Arc::clone(&tree), child),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(child_tr.style.text.color, ColorRgba::new(255, 0, 0, 255));

    // `:scope` 在独立节点默认匹配，在树中默认匹配根节点。
    let scope_sheet = CompiledSheet::parse_css(
        ":scope { padding-left: 9px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let scope_layers = StyleLayers {
        utilities: &[&scope_sheet],
        ..StyleLayers::EMPTY
    };
    let tr_scope_root = Resolve::resolve_layers_with_trace(
        &scope_layers,
        &Facts::in_tree(Arc::clone(&tree), root),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_scope_root.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::from_px_i32(9))
    );
    let tr_scope_child = Resolve::resolve_layers_with_trace(
        &scope_layers,
        &Facts::in_tree(tree, child),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        tr_scope_child.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    // 2. `SheetBuilder` 多次 `push_stylesheet` 的匿名 `@layer` 各自独立，不合并冲突。
    let mut builder = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
    builder
        .push_stylesheet("@layer { #id.box { color: rgb(255, 0, 0); } }")
        .unwrap();
    builder
        .push_stylesheet("@layer { .box { color: rgb(0, 128, 0); } }")
        .unwrap();
    let built = builder.build();
    let b_layers = StyleLayers {
        utilities: &[&built],
        ..StyleLayers::EMPTY
    };
    let b_tr = Resolve::resolve_layers_with_trace(
        &b_layers,
        &Facts::standalone(NodeFacts::new("div").with_id("id").with_classes(["box"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(b_tr.style.text.color, ColorRgba::new(0, 128, 0, 255));

    // 3. `dir="rtl"` 属性在无显式 CSS `direction` 时驱动逻辑属性映射到物理右侧。
    let rtl_sheet = CompiledSheet::parse_css(
        ".box { padding-inline-start: 14px; }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let rtl_layers = StyleLayers {
        utilities: &[&rtl_sheet],
        ..StyleLayers::EMPTY
    };
    let rtl_tr = Resolve::resolve_layers_with_trace(
        &rtl_layers,
        &Facts::standalone(
            NodeFacts::new("div")
                .with_classes(["box"])
                .with_attr("dir", "rtl"),
        ),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(rtl_tr.style.props.direction, CascadeDirection::Rtl);
    assert_eq!(
        rtl_tr.style.layout.padding.right,
        LengthPercentage::Px(FixedPx::from_px_i32(14))
    );
    assert_eq!(
        rtl_tr.style.layout.padding.left,
        LengthPercentage::Px(FixedPx::ZERO)
    );

    // 4. `@supports (--x: ...)` 严格语法与 `svmin`..`dvmax` 视口单位一致求值。
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(--x: !)")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(--x: 1 ! bogus)")
            .unwrap()
    );
    assert!(!matches!(
        CapabilityMatrix::FULL_CASCADE.evaluate_supports_css("(--x: 1; 2)"),
        Ok(true)
    ));
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(--x: !important)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(--x:)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(--x: (!))")
            .unwrap()
    );

    let vp_env = Environment {
        viewport_width: FixedPx::from_px_i32(1000),
        viewport_height: FixedPx::from_px_i32(600),
        ..Environment::full_cascade()
    };
    let vp_tr = resolve_css_default(
        ".box { width: 10svmin; height: 10vi; }
         @media (width >= 10svmin) { .box { padding-top: 12px; } }",
        &vp_env,
    );
    assert_eq!(vp_tr.computed_value("width"), "60px");
    assert_eq!(vp_tr.computed_value("height"), "100px");
    assert_eq!(
        vp_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::from_px_i32(12))
    );
}

#[test]
fn css_color_4_5_display_p3_matrix_hsl_hwb_none_zero_mix_analogous_and_relative_rgb() {
    let env = Environment::full_cascade();

    // 1. Display-P3 逆矩阵精度（白点近似 `1 1 1`，`xyz-d65 0.5 0.4 0.3` 匹配 Chrome 158）。
    let p3_tr = resolve_css_default(
        ".box {
           color: color(from white display-p3 r g b);
           background-color: color(from color(xyz-d65 0.5 0.4 0.3) display-p3 r g b);
         }",
        &env,
    );
    let parse_3 = |s: &str| -> [f64; 3] {
        let inner = s
            .strip_prefix("color(display-p3 ")
            .and_then(|t| t.strip_suffix(')'))
            .unwrap_or_else(|| panic!("unexpected display-p3 string: {s}"));
        let nums: Vec<f64> = inner
            .split_ascii_whitespace()
            .map(|p| p.parse::<f64>().unwrap())
            .collect();
        [nums[0], nums[1], nums[2]]
    };
    let white_p3 = parse_3(&p3_tr.computed_value("color"));
    for ch in white_p3 {
        assert!((ch - 1.0).abs() < 1e-3, "white display-p3 channel {ch}");
    }
    let xyz_p3 = parse_3(&p3_tr.computed_value("background-color"));
    assert!((xyz_p3[0] - 0.882581).abs() < 1e-3);
    assert!((xyz_p3[1] - 0.581526).abs() < 1e-3);
    assert!((xyz_p3[2] - 0.560637).abs() < 1e-3);

    // 2. `hsl(none ...)` / `hwb(none ...)` 保留 `none` 与 `color-mix()` 同类结转。
    let none_tr = resolve_css_default(
        ".box {
           color: hsl(none 100% 50%);
           background-color: hwb(none 20% 20%);
           border-top-color: color-mix(in hsl, hsl(120 none none), red);
           border-right-color: color-mix(in hsl, hsl(none 100% 50%), hsl(240 100% 50%));
           border-bottom-color: color-mix(in hwb, hwb(none 20% 20%), hwb(120 20% 20%));
           border-left-color: color-mix(in oklch, hsl(none 100% 50%), oklch(0.5 0.1 200));
         }",
        &env,
    );
    assert_eq!(none_tr.computed_value("color"), "hsl(none 100% 50%)");
    assert_eq!(
        none_tr.computed_value("background-color"),
        "hwb(none 20% 20%)"
    );
    assert_eq!(
        none_tr.computed_value("border-top-color"),
        "color(srgb 1 1 0)"
    );
    assert_eq!(
        none_tr.computed_value("border-right-color"),
        "color(srgb 0 0 1)"
    );
    assert_eq!(
        none_tr.computed_value("border-bottom-color"),
        "color(srgb 0.2 0.8 0.2)"
    );
    assert!(
        none_tr
            .computed_value("border-left-color")
            .ends_with(" 200)"),
        "expected carried hue 200, got {}",
        none_tr.computed_value("border-left-color")
    );

    // 3. 同空间显式零彩度色相不被抹除、跨空间转换白色色相无力、双 `0%` 混合、XYZ/HWB 同类映射与相对 `rgb()` 超色域。
    let mix_tr = resolve_css_default(
        ".box {
           color: color-mix(in oklch, oklch(0.5 0 0), oklch(0.7 0.2 120));
           background-color: color-mix(in oklch, white, oklch(0.7 0.2 120));
           border-top-color: color-mix(in srgb, red 0%, blue 0%);
           border-right-color: color-mix(in srgb, rgb(255 0 0 / 0.5) 0%, rgb(0 0 255 / 0.2) 0%);
           border-bottom-color: color-mix(in srgb, hwb(120 none 20%), hwb(120 20% 20%));
           border-left-color: rgb(from color(srgb 1.5 -0.2 0.5) r g b);
           outline-color: color-mix(in srgb, color(xyz-d65 none 0.5 0.5), color(xyz-d65 1 0.5 0.5));
         }",
        &env,
    );
    assert_eq!(mix_tr.computed_value("color"), "oklch(0.6 0.1 60)");
    assert!(
        mix_tr.computed_value("background-color").ends_with(" 120)"),
        "white -> oklch powerless hue should carry 120, got {}",
        mix_tr.computed_value("background-color")
    );
    assert_eq!(
        mix_tr.computed_value("border-top-color"),
        "color(srgb 0.5 0 0.5 / 0)"
    );
    assert_eq!(
        mix_tr.computed_value("border-right-color"),
        "color(srgb 0.714286 0 0.285714 / 0)"
    );
    assert_eq!(
        mix_tr.computed_value("border-bottom-color"),
        "color(srgb 0.1 0.8 0.1)"
    );
    assert_eq!(
        mix_tr.computed_value("border-left-color"),
        "color(srgb 1.5 -0.2 0.5)"
    );
    assert!(
        mix_tr
            .computed_value("outline-color")
            .starts_with("color(srgb 1.416"),
        "xyz none X should carry to srgb R, got {}",
        mix_tr.computed_value("outline-color")
    );
}

#[test]
fn shorthands_elliptical_radius_aspect_ratio_validators_and_mixed_negative_calc_clamping() {
    let env = Environment::full_cascade();

    // 1. 含 `var()` 简写全有或全无 IACVT，且禁止简写内嵌套全局关键字。
    let sh_tr = resolve_css_default(
        ".box {
           --bad: bogus;
           padding: 8px;
           padding: 10px var(--bad);
           margin: 6px;
           margin: inherit 4px;
         }",
        &env,
    );
    assert_eq!(
        sh_tr.style.layout.padding.top,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert_eq!(
        sh_tr.style.layout.padding.right,
        LengthPercentage::Px(FixedPx::ZERO)
    );
    assert!(sh_tr.properties["padding-top"].invalid_at_computed_value_time);
    assert_eq!(
        sh_tr.computed_value("margin-top"),
        "6px",
        "nested CSS-wide `margin: inherit 4px` must be dropped pre-cascade"
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(padding: inherit 4px)")
            .unwrap()
    );

    // 2. `font` 简写支持回退字体链并重置 `font-feature-settings` / `font-variation-settings`。
    let font_tr = resolve_css_default(
        r#".box {
             font-feature-settings: "liga" 0;
             font-variation-settings: "wght" 700;
             font: 700 16px/1.5 "Inter", sans-serif;
           }"#,
        &env,
    );
    assert_eq!(font_tr.style.text.font_weight, 700);
    assert_eq!(font_tr.style.text.font_size, FixedPx::from_px_i32(16));
    assert_eq!(font_tr.computed_value("font-family"), "Inter, sans-serif");
    assert_eq!(font_tr.computed_value("font-feature-settings"), "normal");
    assert_eq!(font_tr.computed_value("font-variation-settings"), "normal");

    // 3. 多层 `background`、双值 `repeat no-repeat`、垂直在前位置与 `object-position`。
    let bg_tr = resolve_css_default(
        r#".box {
             background: url("a.png") repeat no-repeat, url("b.png") bottom left rgb(10, 20, 30);
             object-position: bottom left;
             object-position: left right;
           }"#,
        &env,
    );
    assert_eq!(
        bg_tr.computed_value("background-image"),
        "url(\"a.png\"), url(\"b.png\")"
    );
    assert_eq!(
        bg_tr.computed_value("background-repeat"),
        "repeat-x, repeat"
    );
    assert_eq!(bg_tr.computed_value("background-position-x"), "0%, 0%");
    assert_eq!(bg_tr.computed_value("background-position-y"), "0%, 100%");
    assert_eq!(
        bg_tr.style.paint.background_color,
        ColorRgba::new(10, 20, 30, 255)
    );
    assert_eq!(bg_tr.computed_value("object-position"), "0% 100%");
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(background-position: top 10px)")
            .unwrap()
    );

    // 4. 椭圆 `border-radius: 10px / 20px` 与 `aspect-ratio: auto 16 / 9`。
    let shape_sheet = CompiledSheet::parse_css(
        ".parent {
           border-radius: 10px / 20px;
           border-bottom-right-radius: 8px 8px;
           aspect-ratio: auto 16 / 9;
           aspect-ratio: auto auto;
         }
         .child {
           border-top-left-radius: inherit;
           border-top-right-radius: initial;
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let shape_layers = StyleLayers {
        utilities: &[&shape_sheet],
        ..StyleLayers::EMPTY
    };
    let p_shape = Resolve::resolve_layers_with_trace(
        &shape_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["parent"])),
        &Inherited::root(&env),
        None,
        &env,
    )
    .unwrap();
    assert_eq!(
        p_shape.computed_value("border-top-left-radius"),
        "10px 20px"
    );
    assert_eq!(p_shape.computed_value("border-bottom-right-radius"), "8px");
    assert_eq!(p_shape.computed_value("aspect-ratio"), "auto 16 / 9");
    assert!(matches!(
        p_shape.style.layout.aspect_ratio,
        AspectRatioVal::AutoRatio(_, _)
    ));
    let c_shape = Resolve::resolve_layers_with_trace(
        &shape_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["child"])),
        &Inherited::from_parent(&p_shape.style),
        Some(&p_shape.style),
        &env,
    )
    .unwrap();
    assert_eq!(
        c_shape.computed_value("border-top-left-radius"),
        "10px 20px"
    );
    assert_eq!(c_shape.computed_value("border-top-right-radius"), "0px");

    // 5. 严格 `<integer>`、`calc()` 维度、`cursor`、缓动函数与滤镜参数校验。
    let val_tr = resolve_css_default(
        ".box {
           order: 2; order: 1.0; order: 1e2;
           z-index: 7; z-index: 3.0;
           cursor: pointer; cursor: garbage, auto;
           font-weight: 700; font-weight: calc(10px);
           font-stretch: 75%; font-stretch: calc(10px);
           zoom: 2; zoom: calc(10px);
           transition-timing-function: ease;
           transition-timing-function: cubic-bezier(bogus);
           transition-timing-function: cubic-bezier(2, 0, 0.5, 1);
           transition-timing-function: steps(1, jump-none);
           filter: blur(2px);
           filter: blur(bogus);
           filter: blur(50%);
           filter: drop-shadow(inset 2px 2px red);
         }",
        &env,
    );
    assert_eq!(val_tr.style.layout.order, 2);
    assert_eq!(val_tr.computed_value("z-index"), "7");
    assert_eq!(val_tr.computed_value("cursor"), "pointer");
    assert_eq!(val_tr.style.text.font_weight, 700);
    assert_eq!(val_tr.computed_value("font-stretch"), "75%");
    assert_eq!(val_tr.computed_value("zoom"), "2");
    assert_eq!(val_tr.computed_value("transition-timing-function"), "ease");
    assert_eq!(val_tr.computed_value("filter"), "blur(2px)");
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(font-weight: calc(10px))")
            .unwrap()
    );
    assert!(
        !CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(order: 1.0)")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(order: calc(1.5))")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(filter: blur())")
            .unwrap()
    );
    assert!(
        CapabilityMatrix::FULL_CASCADE
            .evaluate_supports_css("(transition-timing-function: steps(2, jump-none))")
            .unwrap()
    );

    // 6. 混合负 `calc()` 非负属性钳制与 `font-weight`/`tab-size`/`box-shadow` blur 钳制。
    let clamp_tr = resolve_css_default(
        ".box {
           padding-top: calc(-10% + 5px);
           font-weight: calc(-50);
           tab-size: calc(-2);
           box-shadow: 2px 2px calc(-5px) rgb(255, 0, 0);
         }",
        &env,
    );
    assert_eq!(clamp_tr.style.layout.padding.top.resolve_px(100.0), 0.0);
    assert!((clamp_tr.style.layout.padding.top.resolve_px(20.0) - 3.0).abs() < 1e-3);
    assert_eq!(clamp_tr.style.text.font_weight, 1);
    assert_eq!(clamp_tr.computed_value("tab-size"), "0");
    assert_eq!(
        clamp_tr.computed_value("box-shadow"),
        "rgb(255, 0, 0) 2px 2px 0px 0px"
    );
}

#[test]
fn custom_prop_cycle_context_revert_theme_deferral_and_viewport_initial_value() {
    let env = Environment::full_cascade();

    // 1. Pass 5b `font-size` 断环与 Pass 5b½ `line-height` 断环不向自定义属性重算泄漏 `percent_basis_px` 或 `scale_absolute_lengths`。
    let scaled_env = Environment {
        text_scale: FixedFactor::from_f64(2.0),
        ..Environment::full_cascade()
    };
    let tr_fs_cyc = resolve_css_default(
        "@property --b { syntax: \"<length>\"; inherits: false; initial-value: 10px; }
         @property --pct { syntax: \"<percentage>\"; inherits: false; initial-value: 10%; }
         @property --lp { syntax: \"<length-percentage>\"; inherits: false; initial-value: 0px; }
         @property --d { syntax: \"<length>\"; inherits: false; initial-value: 0px; }
         .box {
           --b: 1em;
           --u: var(--b);
           font-size: var(--u);
           --pct: var(--u, 50%);
           --lp: var(--u, 50%);
           --d: var(--u, 20px);
           width: var(--pct);
           height: var(--lp);
           margin-top: var(--d);
         }",
        &scaled_env,
    );
    assert_eq!(
        tr_fs_cyc.style.layout.width,
        SizeValue::Length(LengthPercentage::Percent(FixedPercent::from_f64_percent(
            50.0
        )))
    );
    assert_eq!(
        tr_fs_cyc.style.layout.height,
        SizeValue::Length(LengthPercentage::Percent(FixedPercent::from_f64_percent(
            50.0
        )))
    );
    assert_eq!(
        tr_fs_cyc.style.layout.margin.top,
        super::types::LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(20)))
    );

    let tr_lh_cyc = resolve_css_default(
        "@property --b { syntax: \"<length>\"; inherits: false; initial-value: 10px; }
         @property --pct { syntax: \"<percentage>\"; inherits: false; initial-value: 10%; }
         .box {
           --b: 1lh;
           --u: var(--b);
           line-height: var(--u);
           --pct: var(--u, 50%);
           width: var(--pct);
         }",
        &env,
    );
    assert_eq!(
        tr_lh_cyc.style.layout.width,
        SizeValue::Length(LengthPercentage::Percent(FixedPercent::from_f64_percent(
            50.0
        )))
    );

    // 2. Pass 5b½ 脏重算期间 `revert-layer` / `revert` 保留实时 `color-scheme` 与 `font-size` 上下文。
    let tr_rev = resolve_css_default(
        "@property --lh { syntax: \"<length>\"; inherits: true; initial-value: 0px; }
         @property --x { syntax: \"<length>\"; inherits: true; initial-value: 0px; }
         @property --c { syntax: \"<color>\"; inherits: true; initial-value: rgb(0, 0, 0); }
         @layer l1, l2;
         @layer l1 {
           .box { --x: 2em; --c: light-dark(rgb(255, 0, 0), rgb(0, 0, 255)); }
         }
         @layer l2 {
           .box {
             font-size: 30px;
             color-scheme: dark;
             --lh: 1lh;
             --flag: var(--lh);
             line-height: var(--flag);
             --x: var(--flag, revert-layer);
             --c: var(--flag, revert-layer);
             width: var(--x);
             color: var(--c);
           }
         }",
        &env,
    );
    assert_eq!(
        tr_rev.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(60)))
    );
    assert_eq!(tr_rev.style.text.color, ColorRgba::new(0, 0, 255, 255));

    // 3. `ThemeVars` 在 `:root` 上纳入 `light-dark()` / `em` 延迟求值，显式 `:root { --*: unset; }` 覆盖并重置为 `initial-value`，成环时回退至 `initial-value`。
    let mut theme = ThemeVars::new();
    theme
        .insert("--brand", "light-dark(rgb(255,0,0), rgb(0,0,255))")
        .unwrap();
    theme.insert("--size", "1em").unwrap();
    let theme_env = Environment {
        theme_vars: Arc::new(theme),
        ..Environment::full_cascade()
    };
    let sheet_theme = CompiledSheet::parse_css(
        "@property --brand { syntax: \"<color>\"; inherits: true; initial-value: rgb(0,0,0); }
         @property --size { syntax: \"<length>\"; inherits: true; initial-value: 7px; }
         :root { color-scheme: dark; font-size: 20px; background-color: var(--brand); width: var(--size); }
         .cyc { font-size: var(--size); width: var(--size); }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let t_layers = StyleLayers {
        components: &[&sheet_theme],
        ..StyleLayers::EMPTY
    };
    let mut tree = ElementTree::new();
    let root = tree.add_node(None, NodeFacts::new("html")).unwrap();
    let tr_theme_root = Resolve::resolve_layers_with_trace(
        &t_layers,
        &Facts::in_tree(Arc::new(tree), root),
        &Inherited::root(&theme_env),
        None,
        &theme_env,
    )
    .unwrap();
    assert_eq!(
        tr_theme_root.style.paint.background_color,
        ColorRgba::new(0, 0, 255, 255)
    );
    assert_eq!(
        tr_theme_root.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(20)))
    );
    let tr_theme_cyc = Resolve::resolve_layers_with_trace(
        &t_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["cyc"])),
        &Inherited::root(&theme_env),
        None,
        &theme_env,
    )
    .unwrap();
    assert_eq!(
        tr_theme_cyc.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(7)))
    );

    // 4. `@property initial-value` 允许全部视口单位并按实时视口动态求值，同时拒绝字体/容器单位。
    let vp_sheet = CompiledSheet::parse_css(
        "@property --vw { syntax: \"<length>\"; inherits: false; initial-value: 2vw; }
         @property --calc-vw { syntax: \"<length>\"; inherits: false; initial-value: calc(10px + 2vw); }
         @property --dvi { syntax: \"<length>\"; inherits: false; initial-value: 2dvi; }
         @property --svmin { syntax: \"<length>\"; inherits: false; initial-value: 2svmin; }
         @property --bad-cq { syntax: \"<length>\"; inherits: false; initial-value: 2cqw; }
         @property --bad-em { syntax: \"<length>\"; inherits: false; initial-value: 1em; }
         .box {
           width: var(--vw);
           height: var(--calc-vw);
           min-width: var(--dvi);
           min-height: var(--svmin);
           margin-left: var(--bad-cq, 5px);
           margin-right: var(--bad-em, 6px);
         }",
        CapabilityMatrix::FULL_CASCADE,
    )
    .unwrap();
    let vp_layers = StyleLayers {
        components: &[&vp_sheet],
        ..StyleLayers::EMPTY
    };
    let env_1000 = Environment {
        viewport_width: FixedPx::from_px_i32(1000),
        viewport_height: FixedPx::from_px_i32(600),
        ..Environment::full_cascade()
    };
    let env_500 = Environment {
        viewport_width: FixedPx::from_px_i32(500),
        viewport_height: FixedPx::from_px_i32(600),
        ..Environment::full_cascade()
    };
    let tr_1000 = Resolve::resolve_layers_with_trace(
        &vp_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["box"])),
        &Inherited::root(&env_1000),
        None,
        &env_1000,
    )
    .unwrap();
    let tr_500 = Resolve::resolve_layers_with_trace(
        &vp_layers,
        &Facts::standalone(NodeFacts::new("div").with_classes(["box"])),
        &Inherited::root(&env_500),
        None,
        &env_500,
    )
    .unwrap();
    assert_eq!(
        tr_1000.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(20)))
    );
    assert_eq!(
        tr_1000.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(30)))
    );
    assert_eq!(
        tr_1000.style.layout.min_width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(20)))
    );
    assert_eq!(
        tr_1000.style.layout.min_height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(12)))
    );
    assert_eq!(
        tr_500.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(10)))
    );
    assert_eq!(
        tr_500.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(20)))
    );
    assert_eq!(
        tr_1000.style.layout.margin.left,
        super::types::LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(5)))
    );
    assert_eq!(
        tr_1000.style.layout.margin.right,
        super::types::LengthPercentageOrAuto::Value(LengthPercentage::Px(FixedPx::from_px_i32(6)))
    );
}

#[test]
fn division_precision_grid_lines_timing_fns_clip_path_and_parity_wins() {
    let env = Environment::full_cascade();

    // 1. 直接 IEEE-754 除法与无损延迟数学节点（消除 `1/d` 乘法舍入与 `FixedFactor` 截断）。
    let tr_div = resolve_css_default(
        ".box {
           width: calc(round(down, 49px / 49, 1px));
           height: calc(mod(49px / 49, 1px));
           z-index: calc(sign(49 / 49 - 1));
           order: calc(round(down, 49 / 49, 1));
           min-width: calc(min(100%, 90000px) / 3);
           max-width: calc(min(100%, 100px) / 0);
           min-height: calc(min(100%, 10000000px) / 1000000);
         }",
        &env,
    );
    assert_eq!(
        tr_div.style.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(1)))
    );
    assert_eq!(
        tr_div.style.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::ZERO))
    );
    assert_eq!(
        tr_div.style.layout.z_index,
        super::computed::ZIndexVal::Integer(0)
    );
    assert_eq!(tr_div.style.layout.order, 1);
    let SizeValue::Length(min_w) = tr_div.style.layout.min_width else {
        panic!("expected deferred math width");
    };
    assert!((min_w.resolve_px(30_000.0) - 10_000.0).abs() < 1e-3);
    let SizeValue::Length(max_w) = tr_div.style.layout.max_width else {
        panic!("expected deferred math max-width");
    };
    assert_eq!(max_w.resolve_px(200.0), MAX_CSS_PX_VALUE as f32);
    let SizeValue::Length(min_h) = tr_div.style.layout.min_height else {
        panic!("expected deferred math min-height");
    };
    assert!((min_h.resolve_px(10_000_000.0) - 10.0).abs() < 1e-3);

    // 2. CSS Grid `<grid-line>` `calc()` 与轨道无单位 `0px` 规范化。
    for bad in [
        "(grid-column-start: calc(0))",
        "(grid-column-start: calc(NaN))",
        "(grid-column-start: calc(infinity - infinity))",
        "(grid-column-start: calc(0.4))",
        "(grid-column-start: calc(-0.5))",
        "(grid-column-start: calc(1px / 1px - 1))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "expected `{bad}` to be rejected"
        );
    }
    for ok in [
        "(grid-column-start: calc(0.5))",
        "(grid-column-start: calc(-0.6))",
        "(grid-column-start: calc(infinity))",
        "(grid-column-start: calc(1em / 16px - 1))",
        "(grid-column-start: span calc(0))",
        "(grid-column-start: span calc(NaN))",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(ok)
                .unwrap(),
            "expected `{ok}` to be accepted"
        );
    }
    let tr_grid = resolve_css_default(
        ".box {
           font-size: 32px;
           grid-column-start: calc(1em / 16px - 2);
           grid-column-end: calc(1em / 16px - 2) foo;
           grid-row-start: span calc(NaN);
           grid-row-end: calc(-0.6);
           grid-auto-columns: 0 50px;
           grid-template-columns: 0 1fr;
           grid-template-rows: repeat(2, 0 1fr);
           grid-auto-rows: minmax(0, 1fr) fit-content(0);
         }",
        &env,
    );
    let g = tr_grid.style.grid.as_ref().expect("grid");
    assert_eq!(g.column_start.as_deref(), Some("1"));
    assert_eq!(g.column_end.as_deref(), Some("1 foo"));
    assert_eq!(g.row_start.as_deref(), Some("span 1"));
    assert_eq!(g.row_end.as_deref(), Some("-1"));
    assert_eq!(g.auto_columns.as_deref(), Some("0px 50px"));
    assert_eq!(g.template_columns.as_deref(), Some("0px 1fr"));
    assert_eq!(g.template_rows.as_deref(), Some("repeat(2, 0px 1fr)"));
    assert_eq!(
        g.auto_rows.as_deref(),
        Some("minmax(0px, 1fr) fit-content(0px)")
    );

    // 3. 缓动函数校验与规范化（`cubic-bezier` / `steps` / `linear` / 逗号列表）。
    for bad in [
        "(transition-timing-function: cubic-bezier(calc(1.5), 0, 0.5, 1))",
        "(transition-timing-function: cubic-bezier(calc(-0.1), 0, 0.5, 1))",
        "(transition-timing-function: cubic-bezier(calc(infinity), 0, 0.5, 1))",
        "(transition-timing-function: cubic-bezier(calc(1em / 16px), 0, 0.5, 1))",
        "(transition-timing-function: steps(calc(1), jump-none))",
        "(transition-timing-function: steps(calc(-3), jump-none))",
        "(transition-timing-function: steps(calc(NaN), jump-none))",
        "(transition-timing-function: linear(calc(1em / 16px), 1))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "expected `{bad}` to be rejected"
        );
    }
    for ok in [
        "(transition-timing-function: cubic-bezier(calc(NaN), 0, 0.5, 1))",
        "(transition-timing-function: steps(calc(0)))",
        "(transition-timing-function: steps(calc(NaN)))",
        "(transition-timing-function: steps(calc(1em / 16px), jump-none))",
        "(transition-timing-function: linear(calc(infinity), 1))",
        "(transition-timing-function: linear(calc(NaN), 1))",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(ok)
                .unwrap(),
            "expected `{ok}` to be accepted"
        );
    }
    let tr_tf = resolve_css_default(
        ".box {
           transition-timing-function: cubic-bezier(calc(0.2 + 0.3), 0, calc(NaN), 1), steps(calc(0)), steps(calc(1em / 16px), jump-none), steps(2, end);
           animation-timing-function: linear(0, calc(0.25 + 0.25) 50%, 1), linear(0 50%, 1 10%), linear(0 10% 30%, 1);
         }",
        &env,
    );
    let eff = tr_tf.style.effects.as_ref().expect("effects");
    assert_eq!(
        eff.transition_timing_function.as_deref(),
        Some("cubic-bezier(0.5, 0, 0, 1), steps(1), steps(2, jump-none), steps(2)")
    );
    assert_eq!(
        eff.animation_timing_function.as_deref(),
        Some("linear(0 0%, 0.5 50%, 1 100%), linear(0 50%, 1 50%), linear(0 10%, 0 30%, 1 100%)")
    );

    // 4. `clip-path: path()` 与 `shape()` 严格语法校验。
    for bad in [
        "(clip-path: path(\"\"))",
        "(clip-path: path(\"bogus\"))",
        "(clip-path: path(\"L 10 10\"))",
        "(clip-path: path(\"M0 0 A 5 5 0 2 0 10 10\"))",
        "(clip-path: path(\"M0 0 Z, L10 10\"))",
        "(clip-path: shape(from 0 0, move))",
        "(clip-path: shape(from 0 0, close 10px))",
        "(clip-path: shape(from 0 0, arc to 10px 10px of 5px rotate 0))",
        "(clip-path: shape(from 0 0, smooth to 10px 10px with 5px 5px / 8px 8px))",
        "(clip-path: shape(from 0 0, move by center top))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "expected `{bad}` to be rejected"
        );
    }
    for ok in [
        "(clip-path: path(\"M0 0 a5 5 0 1010 10\"))",
        "(clip-path: path(evenodd, \"M 0 0 L 10 10 Z\"))",
        "(clip-path: shape(evenodd from 0 0, move to 10px 20px, hline to center, curve to 10px 10px with 5px 5px / 8px 8px, arc to 10px 10px of 5px 10px cw large rotate 45deg, close))",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(ok)
                .unwrap(),
            "expected `{ok}` to be accepted"
        );
    }

    // 5. 强制配色 `image-set(url(...))` 置 `none`、纯注释自定义属性归空与 OpenType 标签转义。
    let fc_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::full_cascade()
    };
    let tr_fc = resolve_css_default(
        ".box {
           background-image: image-set(url(\"x.png\") 1x);
           --comment-only: /**/;
           --comment-mid: 1 /*c*/ 2;
           font-feature-settings: \"a\\\"bc\" 1;
           font-variation-settings: \"x\\\\yz\" 2;
         }",
        &fc_env,
    );
    assert_eq!(tr_fc.style.paint.background_image, None);
    assert_eq!(tr_fc.computed_value("--comment-only"), "");
    assert_eq!(tr_fc.computed_value("--comment-mid"), "1 /*c*/ 2");
    assert_eq!(
        tr_fc.style.props.font_feature_settings.as_deref(),
        Some("\"a\\\"bc\"")
    );
    assert_eq!(
        tr_fc.style.props.font_variation_settings.as_deref(),
        Some("\"x\\\\yz\" 2")
    );
}

#[test]
fn calc_percent_resolution_frequency_infinity_grid_line_deferred_and_strict_theme_regressions() {
    let env = Environment::full_cascade();

    // 1. 纯 `%`、`resolution` 与 `frequency` 的静态折叠在缓动函数、`steps()` 与 `<grid-line>` 生效，
    //    `em`/`vw` 仍按上下文相关单位处理，混合 `%`+`px` 仍被拒绝。
    for ok in [
        "(transition-timing-function: linear(0, 0.5 calc(25% + 25%), 1))",
        "(transition-timing-function: linear(0, 0.5 min(50%, 40%), 1))",
        "(transition-timing-function: linear(0, 0.5 calc(50% * (2px / 4px)), 1))",
        "(transition-timing-function: cubic-bezier(calc(50% / 100%), 0, 1, 1))",
        "(transition-timing-function: steps(calc(200% / 100%), jump-none))",
        "(transition-timing-function: linear(calc(96dpi / 96dpi), 1))",
        "(transition-timing-function: linear(calc(100hz / 100hz), 1))",
        "(transition-timing-function: cubic-bezier(calc(96dpi / 96dpi), 0, 1, 1))",
        "(transition-timing-function: steps(calc(192dpi / 96dpi), jump-none))",
        "(grid-column-start: calc(100% / 100%))",
        "(grid-column-start: calc(0em / 1em))",
        "(grid-column-start: calc(0vw / 1vw))",
        "(background-image: image-set(url(\"a.png\") calc(96dpi / 2)))",
        "(background-image: image-set(url(\"a.png\") calc(-1dppx)))",
    ] {
        assert!(
            CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(ok)
                .unwrap(),
            "expected `{ok}` to be accepted"
        );
    }
    assert!(
        CompiledSheet::parse_css(
            "@property --r { syntax: \"<resolution>\"; inherits: false; initial-value: calc(96dpi / 2); }",
            CapabilityMatrix::CURRENT,
        )
        .is_ok()
    );
    assert!(
        CompiledSheet::parse_css(
            "@property --r { syntax: \"<resolution>\"; inherits: false; initial-value: calc(10px); }",
            CapabilityMatrix::CURRENT,
        )
        .is_err()
    );
    for bad in [
        "(transition-timing-function: linear(0, 0.5 calc(50% * (1em / 1em)), 1))",
        "(transition-timing-function: linear(0, 0.5 calc(50% + 10px), 1))",
        "(transition-timing-function: cubic-bezier(calc(50% / 100% + 1), 0, 1, 1))",
        "(transition-timing-function: steps(calc(50% / 50%), jump-none))",
        "(transition-timing-function: steps(calc(96dpi / 96dpi), jump-none))",
        "(grid-column-start: calc(0% / 1%))",
        "(grid-column-start: calc(96dpi / 96dpi - 1))",
        "(grid-column-start: calc(1khz / 500hz - 2))",
        "(grid-column-start: foo span 2)",
        "(grid-column-start: 2 span foo)",
        "(background-image: image-set(url(\"a.png\") -1dppx))",
    ] {
        assert!(
            !CapabilityMatrix::FULL_CASCADE
                .evaluate_supports_css(bad)
                .unwrap(),
            "expected `{bad}` to be rejected"
        );
    }

    // 2. `linear()` 百分比停点求值、`±infinity` 规范 `f64::MAX` 格式化、防 `NaN` 停点插值与 `flex-grow` 的 `f32::MAX` 边界。
    let tr_ease = resolve_css_default(
        ".box {
           transition-timing-function: linear(0, 0.5 calc(25% + 25%), 1), linear(0, 0.5 min(50%, 40%), 1), linear(0, 0.5 calc(50% * (2px / 4px)), 1), cubic-bezier(calc(50% / 100%), 0, 1, 1), steps(calc(200% / 100%), jump-none), linear(calc(96dpi / 96dpi), 1), linear(calc(100hz / 100hz), 1);
           animation-timing-function: linear(calc(infinity), 1), cubic-bezier(0, calc(infinity), 1, 1), linear(0, 0.5 calc(infinity * 1%), 0.8, 1), linear(0 calc(-infinity * 1%), 0.5, 1), linear(0, 0.5, 1 calc(infinity * 1%));
           scale: calc(infinity);
           flex-grow: calc(infinity);
         }",
        &env,
    );
    assert_eq!(
        tr_ease.computed_value("transition-timing-function"),
        "linear(0 0%, 0.5 50%, 1 100%), linear(0 0%, 0.5 40%, 1 100%), linear(0 0%, 0.5 25%, 1 100%), cubic-bezier(0.5, 0, 1, 1), steps(2, jump-none), linear(1 0%, 1 100%), linear(1 0%, 1 100%)"
    );
    assert_eq!(
        tr_ease.computed_value("animation-timing-function"),
        "linear(1.79769e+308 0%, 1 100%), cubic-bezier(0, 1.79769e+308, 1, 1), linear(0 0%, 0.5 1.79769e+308%, 0.8 1.79769e+308%, 1 1.79769e+308%), linear(0 -1.79769e+308%, 0.5 -8.98847e+307%, 1 100%), linear(0 0%, 0.5 8.98847e+307%, 1 1.79769e+308%)"
    );
    assert_eq!(tr_ease.computed_value("scale"), "1.79769e+308");
    assert_eq!(tr_ease.computed_value("flex-grow"), "3.40282e+38");

    // 3. `@property <resolution>` 与 `<number>` 规范序列化（`dppx`、`calc()`、负数夹零与 `initial-value` 相对单位拒绝）。
    let tr_res = resolve_css_default(
        "@property --r-init { syntax: \"<resolution>\"; inherits: false; initial-value: calc(96dpi / 2); }
         @property --r-sum { syntax: \"<resolution>\"; inherits: false; initial-value: 1dppx; }
         @property --r-neg { syntax: \"<resolution>\"; inherits: false; initial-value: 1dppx; }
         @property --r-min { syntax: \"<resolution>\"; inherits: false; initial-value: 1dppx; }
         @property --r-inf { syntax: \"<resolution>\"; inherits: false; initial-value: 1dppx; }
         @property --r-ninf { syntax: \"<resolution>\"; inherits: false; initial-value: 1dppx; }
         @property --r-nan { syntax: \"<resolution>\"; inherits: false; initial-value: 1dppx; }
         @property --r-litneg { syntax: \"<resolution>\"; inherits: false; initial-value: 2x; }
         @property --r-rel-ok { syntax: \"<resolution>\"; inherits: false; initial-value: 1dppx; }
         @property --r-rel-bad { syntax: \"<resolution>\"; inherits: false; initial-value: calc(1dppx * (1em / 1em)); }
         @property --n-inf { syntax: \"<number>\"; inherits: false; initial-value: 0; }
         @property --n-ninf { syntax: \"<number>\"; inherits: false; initial-value: 0; }
         .box {
           --r-sum: calc(1dppx + 96dpi);
           --r-neg: calc(-1dppx);
           --r-min: min(192dpi, 1.5dppx);
           --r-inf: calc(infinity * 1dppx);
           --r-ninf: calc(-infinity * 1dppx);
           --r-nan: calc(NaN * 1dppx);
           --r-litneg: -1dppx;
           --r-rel-ok: calc(1dppx * (1em / 1em));
           --n-inf: calc(infinity);
           --n-ninf: calc(-infinity);
         }",
        &env,
    );
    assert_eq!(tr_res.computed_value("--r-init"), "0.5dppx");
    assert_eq!(tr_res.computed_value("--r-sum"), "2dppx");
    assert_eq!(tr_res.computed_value("--r-neg"), "0dppx");
    assert_eq!(tr_res.computed_value("--r-min"), "1.5dppx");
    assert_eq!(tr_res.computed_value("--r-inf"), "1.79769e+308dppx");
    assert_eq!(tr_res.computed_value("--r-ninf"), "0dppx");
    assert_eq!(tr_res.computed_value("--r-nan"), "0dppx");
    assert_eq!(tr_res.computed_value("--r-litneg"), "2dppx");
    assert_eq!(tr_res.computed_value("--r-rel-ok"), "1dppx");
    assert_eq!(tr_res.computed_value("--r-rel-bad"), "");
    assert_eq!(tr_res.computed_value("--n-inf"), "1.79769e+308");
    assert_eq!(tr_res.computed_value("--n-ninf"), "-1.79769e+308");

    // 4. `<grid-line>` 规范顺序 `[span] [<int>] [<ident>]`（`span 1 foo` 省略 `1`）与非法中置 `span` 拒绝。
    for (input, expected) in [
        ("2 span", "span 2"),
        ("foo 2", "2 foo"),
        ("foo span", "span foo"),
        ("2 foo span", "span 2 foo"),
        ("foo 2 span", "span 2 foo"),
        ("span 1 foo", "span foo"),
        ("1 foo", "1 foo"),
        ("span 1", "span 1"),
        ("foo span 2", "auto"),
        ("2 span foo", "auto"),
        ("calc(0% / 1%)", "auto"),
        ("calc(0em / 1em)", "1"),
    ] {
        let tr = resolve_css_default(&format!(".box {{ grid-column-start: {input}; }}"), &env);
        assert_eq!(
            tr.computed_value("grid-column-start"),
            expected,
            "grid-column-start: {input}"
        );
    }

    // 5. 延迟集合在重算/校验失败时彻底清理，避免伪 `line-height` / `font-size` 循环误伤回退初值。
    let tr_defer = resolve_css_default(
        "@property --c { syntax: \"<color>\"; inherits: false; initial-value: rgb(0, 0, 0); }
         @property --a { syntax: \"<length>\"; inherits: false; initial-value: 20px; }
         @property --b { syntax: \"<length>\"; inherits: false; initial-value: 24px; }
         .box {
           color-scheme: dark;
           --c: light-dark(rgb(1, 2, 3), rgb(4, 5, 6));
           --a: 2lh var(--c);
           --b: 2em var(--c);
           font-size: var(--b);
           line-height: var(--a);
         }",
        &env,
    );
    assert_eq!(tr_defer.computed_value("font-size"), "24px");
    assert_eq!(tr_defer.computed_value("line-height"), "20px");

    // 6. 主题回退经 `unset`/`inherit`/`revert`/`revert-layer` 保留 `strict_theme_tokens` 病因，
    //    同时非严格模式下不覆盖已注册 `@property` 的合法 `initial-value`，且主题内环不误取内层回退。
    let mut theme = ThemeVars::new();
    theme.insert("--a", "var(--ghost)").unwrap();
    theme.insert("--reg-ref", "var(--reg-no-init)").unwrap();
    theme.insert("--cyc", "var(--cyc, 10px)").unwrap();
    let theme = Arc::new(theme);
    let strict_env = Environment {
        theme_vars: Arc::clone(&theme),
        strict_theme_tokens: true,
        ..Environment::full_cascade()
    };
    let facts = Facts::standalone(NodeFacts::new("div").with_class("box"));
    for css in [
        ".box { --a: unset; width: var(--a); }",
        ".box { --a: inherit; width: var(--a); }",
        ".box { --a: revert; width: var(--a); }",
        "@layer top { .box { --a: revert-layer; width: var(--a); } }",
    ] {
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::FULL_CASCADE).unwrap();
        let sheets = [&sheet];
        let layers = StyleLayers {
            components: &sheets,
            ..StyleLayers::default()
        };
        let err = Resolve::resolve_layers_with_trace(
            &layers,
            &facts,
            &Inherited::root(&strict_env),
            None,
            &strict_env,
        )
        .expect_err(&format!("expected MissingThemeToken for `{css}`"));
        assert_eq!(
            err,
            ResolveError::MissingThemeToken {
                name: "--ghost".to_owned()
            }
        );
    }
    let tr_reg_no_init = resolve_css_default(
        "@property --reg-no-init { syntax: \"*\"; inherits: false; }
         .box { --reg-ref: unset; width: var(--reg-ref); }",
        &strict_env,
    );
    assert_eq!(tr_reg_no_init.computed_value("width"), "auto");

    let non_strict_env = Environment {
        theme_vars: theme,
        strict_theme_tokens: false,
        ..Environment::full_cascade()
    };
    for css in [
        "@property --a { syntax: \"<length>\"; inherits: true; initial-value: 12px; }
         .box { --a: unset; width: var(--a); }",
        "@property --a { syntax: \"<length>\"; inherits: true; initial-value: 12px; }
         .box { width: var(--a); }",
    ] {
        let tr = resolve_css_default(css, &non_strict_env);
        assert_eq!(tr.computed_value("width"), "12px", "non-strict `{css}`");
    }
    let tr_cyc = resolve_css_default(
        ".box { --cyc: unset; width: var(--cyc, 24px); --ws: a   b; --tab: a\t\tb; --comment-mid: 1 /*c*/ 2; }",
        &non_strict_env,
    );
    assert_eq!(tr_cyc.computed_value("width"), "24px");
    assert_eq!(tr_cyc.computed_value("--ws"), "a   b");
    assert_eq!(tr_cyc.computed_value("--tab"), "a\t\tb");
    assert_eq!(tr_cyc.computed_value("--comment-mid"), "1 /*c*/ 2");
}

#[test]
fn deferred_math_resolve_px_f64_preserves_full_precision_and_clamps_non_finite() {
    let env = Environment::full_cascade();
    let tr = resolve_css_default(
        ".box {
           width: min(100%, 33554431px);
           min-width: calc(min(100%, 0px) / 0);
           max-width: calc(min(100%, 100px) / 0);
           background-position-x: calc(min(100%, -100px) / 0);
         }",
        &env,
    );
    let SizeValue::Length(w_lp) = tr.style.layout.width else {
        panic!("expected deferred math width");
    };
    assert!(matches!(w_lp, LengthPercentage::Math(_)));
    assert_eq!(
        w_lp.resolve_px_f64(33_554_432.0),
        33_554_431.0,
        "MathLengthId::resolve_px_f64 must preserve exact 1px difference at 2^25"
    );
    let SizeValue::Length(nan_lp) = tr.style.layout.min_width else {
        panic!("expected deferred math min-width");
    };
    assert!(matches!(nan_lp, LengthPercentage::Math(_)));
    assert_eq!(nan_lp.resolve_px_f64(100.0), 0.0);
    let SizeValue::Length(pos_inf) = tr.style.layout.max_width else {
        panic!("expected deferred math max-width");
    };
    assert!(matches!(pos_inf, LengthPercentage::Math(_)));
    assert_eq!(pos_inf.resolve_px_f64(100.0), f64::from(MAX_CSS_PX_VALUE));
    let neg_inf = tr.style.paint.background_position_x;
    assert!(matches!(neg_inf, LengthPercentage::Math(_)));
    assert_eq!(neg_inf.resolve_px_f64(100.0), -f64::from(MAX_CSS_PX_VALUE));
}
