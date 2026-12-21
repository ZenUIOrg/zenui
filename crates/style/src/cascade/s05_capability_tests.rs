//! S05 能力门禁（`filter`、`mix-blend-mode`、`background-blend-mode`）与类型化 [`FilterOp`] /
//! 多层背景混合回归测试。

use super::{
    BlendModeVal, CapabilityMatrix, CapabilityStatus, ColorRgba, CompiledSheet, ComputedStyle,
    Environment, Facts, FilterOp, FixedDeg, FixedFactor, FixedPx, Inherited, InlineDecl, NodeFacts,
    Resolve, StyleLayers, filter_ops_has_active,
};

fn resolve_cur(css: &str) -> ComputedStyle {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT)
        .unwrap_or_else(|e| panic!("expected CURRENT to accept `{css}`, got {e}"));
    let env = Environment::new();
    Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("x")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve under CURRENT")
    .style
}

#[test]
fn s05_computed_style_size_budget_preserved() {
    assert!(
        std::mem::size_of::<ComputedStyle>() <= 1024,
        "ComputedStyle must stay within <= 1024 B budget after S05 IR additions, got {}",
        std::mem::size_of::<ComputedStyle>()
    );
}

#[test]
fn s05_filter_op_ir_parses_all_ten_functions_clamping_calc_and_identity() {
    let s = resolve_cur(
        ".x { filter: blur(calc(2px + 3px)) brightness(250%) contrast(1.5) grayscale(200%) \
         hue-rotate(calc(90deg * 2)) invert(150%) opacity(50%) saturate(3) sepia(120%) \
         drop-shadow(4px 8px 2px rgb(10, 20, 30)); }",
    );
    let ops = s
        .effects
        .as_deref()
        .and_then(|e| e.filter_ops.as_deref())
        .expect("typed filter_ops materialized");
    assert_eq!(ops.len(), 10);
    assert_eq!(ops[0], FilterOp::Blur(FixedPx::from_f64_px(5.0)));
    assert_eq!(ops[1], FilterOp::Brightness(FixedFactor::from_f64(2.5)));
    assert_eq!(ops[2], FilterOp::Contrast(FixedFactor::from_f64(1.5)));
    assert_eq!(ops[3], FilterOp::Grayscale(FixedFactor::ONE));
    assert_eq!(ops[4], FilterOp::HueRotate(FixedDeg::from_f64_deg(180.0)));
    assert_eq!(ops[5], FilterOp::Invert(FixedFactor::ONE));
    assert_eq!(ops[6], FilterOp::Opacity(FixedFactor::from_f64(0.5)));
    assert_eq!(ops[7], FilterOp::Saturate(FixedFactor::from_f64(3.0)));
    assert_eq!(ops[8], FilterOp::Sepia(FixedFactor::ONE));
    assert_eq!(
        ops[9],
        FilterOp::DropShadow {
            offset_x: FixedPx::from_f64_px(4.0),
            offset_y: FixedPx::from_f64_px(8.0),
            blur_radius: FixedPx::from_f64_px(2.0),
            color: ColorRgba([10, 20, 30, 255]),
        }
    );
    assert!(filter_ops_has_active(ops));

    // 恒等滤镜链：`filter_ops` 非 `None`（建立层叠上下文与 `fixed` 包含块），但 `filter_ops_has_active` 为 `false`。
    let id_style = resolve_cur(
        ".x { filter: blur(0px) brightness(1) contrast(100%) grayscale(0) hue-rotate(360deg) \
         hue-rotate(-720deg) invert(0%) opacity(1) saturate(1) sepia(0) \
         drop-shadow(10px 10px 5px transparent); }",
    );
    let id_ops = id_style
        .effects
        .as_deref()
        .and_then(|e| e.filter_ops.as_deref())
        .expect("identity filter chain preserves typed ops");
    assert!(
        !filter_ops_has_active(id_ops),
        "all-identity filter ops must report inactive for GPU fast-path elision"
    );

    // `opacity(0)` 改变像素为全透明，属于活跃滤镜操作。
    assert!(FilterOp::Opacity(FixedFactor::ONE).is_identity());
    assert!(!FilterOp::Opacity(FixedFactor::ZERO).is_identity());
}

#[test]
fn s05_fail_closed_rejects_unsupported_filter_blend_and_keeps_s09_deferred() {
    let rejected = [
        "filter: url(#svg-filter)",
        "filter: url(\"#svg-filter\")",
        "filter: blur(4px) url(#svg-filter)",
        "filter: blur(-1px)",
        "filter: blur(50%)",
        "filter: brightness(-0.5)",
        "filter: contrast(-1)",
        "filter: grayscale(-10%)",
        "filter: invert(-1)",
        "filter: opacity(-0.2)",
        "filter: saturate(-1)",
        "filter: sepia(-1)",
        "filter: drop-shadow(1px 2px 3px 4px red)",
        "filter: drop-shadow(inset 1px 2px red)",
        "filter: drop-shadow(1px 2px -3px red)",
        "filter: bogus(10px)",
        "mix-blend-mode: plus-darker",
        "mix-blend-mode: normal, multiply",
        "mix-blend-mode: bogus",
        "background-blend-mode: plus-lighter",
        "background-blend-mode: plus-darker",
        "background-blend-mode: multiply, plus-lighter",
        "background-blend-mode: bogus",
    ];

    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view").with_class("x"));

    for decl_css in rejected {
        let sheet_css = format!(".x {{ {decl_css}; }}");
        assert!(
            CapabilityMatrix::CURRENT
                .check_stylesheet_css(&sheet_css)
                .is_err(),
            "check_stylesheet_css must reject `{decl_css}` under CURRENT"
        );
        assert!(
            CompiledSheet::parse_css(&sheet_css, CapabilityMatrix::CURRENT).is_err(),
            "CompiledSheet::parse_css must reject `{decl_css}` under CURRENT"
        );
        assert!(
            CapabilityMatrix::CURRENT
                .check_inline_style_css(decl_css)
                .is_err(),
            "check_inline_style_css must reject `{decl_css}` under CURRENT"
        );
        assert!(
            InlineDecl::parse_css(decl_css, CapabilityMatrix::CURRENT).is_err(),
            "InlineDecl::parse_css must reject `{decl_css}` under CURRENT"
        );

        let supports_css = format!("@supports ({decl_css}) {{ .x {{ opacity: 0.25; }} }}");
        let sheet = CompiledSheet::parse_css(&supports_css, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|e| panic!("@supports probe must parse for `{decl_css}`: {e}"));
        let tr = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&sheet],
                ..StyleLayers::EMPTY
            },
            &facts,
            &Inherited::root(&env),
            None,
            &env,
        )
        .expect("resolve @supports");
        assert_eq!(
            tr.style.paint.opacity,
            FixedFactor::ONE,
            "@supports ({decl_css}) must evaluate false under CURRENT"
        );
    }

    // `var(--bad)` 运行期展开为 `url(#svg-filter)` 时，CURRENT 必须按 IACVT 闭默认拒绝（不落影子文本或残缺状态）。
    let var_url = resolve_cur(".x { --bad: url(#svg-filter); filter: var(--bad); }");
    assert_eq!(
        var_url.effects.as_deref().and_then(|e| e.filter.as_deref()),
        None
    );
    assert_eq!(
        var_url
            .effects
            .as_deref()
            .and_then(|e| e.filter_ops.as_deref()),
        None
    );

    // 确认 `mix-blend-mode: plus-lighter` 与多层 `background-blend-mode` 在 CURRENT 放行。
    let pl = resolve_cur(".x { mix-blend-mode: plus-lighter; }");
    assert_eq!(
        pl.effects.as_deref().map(|e| e.mix_blend_mode),
        Some(BlendModeVal::PlusLighter)
    );
    let bg = resolve_cur(
        ".x { background-image: linear-gradient(red, red), linear-gradient(blue, blue); \
         background-blend-mode: screen, multiply; }",
    );
    assert_eq!(
        bg.paint.background_blend_modes_typed(),
        &[BlendModeVal::Screen, BlendModeVal::Multiply]
    );

    // S09 落地后：标准 `backdrop-filter` / `mask*` 已放行，而遗留 `-webkit-backdrop-filter` 与
    // SVG `<mask>` 专用的 `mask-type` 保持显式 `Unsupported`。
    for ok_s09_decl in [
        "backdrop-filter: blur(8px)",
        "mask-image: linear-gradient(black, transparent)",
        "mask: none",
    ] {
        CapabilityMatrix::CURRENT
            .check_inline_style_css(ok_s09_decl)
            .unwrap_or_else(|err| panic!("S09 `{ok_s09_decl}` should pass CURRENT, got {err}"));
    }
    for unsupported_s09_decl in ["-webkit-backdrop-filter: blur(8px)", "mask-type: luminance"] {
        let err = CapabilityMatrix::CURRENT
            .check_inline_style_css(unsupported_s09_decl)
            .expect_err("unsupported legacy/SVG S09 property must be rejected under CURRENT");
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "`{unsupported_s09_decl}` must be Unsupported, got {:?}",
            err.status
        );
    }
}

#[test]
fn s05_inherit_reset_and_current_color_forced_colors_keep_ir_in_sync() {
    let sheet = CompiledSheet::parse_css(
        ".parent { color: rgb(10, 20, 30); filter: blur(3px) drop-shadow(4px 8px 2px); \
         mix-blend-mode: difference; background-image: linear-gradient(red, red), linear-gradient(blue, blue); \
         background-blend-mode: screen, multiply; } \
         .child-inherited { color: rgb(200, 100, 50); filter: inherit; mix-blend-mode: inherit; \
         background-image: inherit; background-blend-mode: inherit; } \
         .child-rst { filter: initial; mix-blend-mode: initial; background-blend-mode: initial; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse inherit/reset sheet");

    let env = Environment::new();
    let p_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("parent")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve parent");
    assert_eq!(
        p_tr.style
            .effects
            .as_deref()
            .and_then(|e| e.filter_ops.as_deref()),
        Some(
            &[
                FilterOp::Blur(FixedPx::from_f64_px(3.0)),
                FilterOp::DropShadow {
                    offset_x: FixedPx::from_f64_px(4.0),
                    offset_y: FixedPx::from_f64_px(8.0),
                    blur_radius: FixedPx::from_f64_px(2.0),
                    color: ColorRgba([10, 20, 30, 255]),
                },
            ][..]
        )
    );
    assert_eq!(
        p_tr.style.paint.background_blend_modes_typed(),
        &[BlendModeVal::Screen, BlendModeVal::Multiply]
    );

    let inherited = Inherited::from_parent(&p_tr.style);
    let c_inherited = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("child-inherited")),
        &inherited,
        Some(&p_tr.style),
        &env,
    )
    .expect("resolve child-inherited");
    assert_eq!(
        c_inherited
            .style
            .effects
            .as_deref()
            .map(|e| e.mix_blend_mode),
        Some(BlendModeVal::Difference)
    );
    assert_eq!(
        c_inherited.style.paint.background_blend_modes_typed(),
        &[BlendModeVal::Screen, BlendModeVal::Multiply]
    );
    assert_eq!(
        c_inherited
            .style
            .effects
            .as_deref()
            .and_then(|e| e.filter_ops.as_deref()),
        Some(
            &[
                FilterOp::Blur(FixedPx::from_f64_px(3.0)),
                FilterOp::DropShadow {
                    offset_x: FixedPx::from_f64_px(4.0),
                    offset_y: FixedPx::from_f64_px(8.0),
                    blur_radius: FixedPx::from_f64_px(2.0),
                    color: ColorRgba([200, 100, 50, 255]),
                },
            ][..]
        ),
        "filter: inherit copies blur and resolves inherited currentcolor against child's color (CSS Color 4)"
    );

    let c_rst = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("child-rst")),
        &inherited,
        Some(&p_tr.style),
        &env,
    )
    .expect("resolve child-rst");
    assert_eq!(
        c_rst
            .style
            .effects
            .as_deref()
            .and_then(|e| e.filter_ops.as_deref()),
        None
    );
    assert_eq!(
        c_rst
            .style
            .effects
            .as_deref()
            .map_or(BlendModeVal::Normal, |e| e.mix_blend_mode),
        BlendModeVal::Normal
    );
    assert_eq!(
        c_rst.style.paint.background_blend_modes_typed(),
        &[BlendModeVal::Normal]
    );

    // forced-colors 启用时，`drop-shadow` 的 `currentColor` 模板须随系统强制前景色重算类型化 IR。
    let mut fc_env = Environment::new();
    fc_env.forced_colors = super::ForcedColorsPref::Active;
    fc_env.system_colors.canvas_text = ColorRgba([0, 255, 0, 255]);
    let fc_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("parent")),
        &Inherited::root(&fc_env),
        None,
        &fc_env,
    )
    .expect("resolve parent under forced-colors");
    assert_eq!(
        fc_tr
            .style
            .effects
            .as_deref()
            .and_then(|e| e.filter_ops.as_deref()),
        Some(
            &[
                FilterOp::Blur(FixedPx::from_f64_px(3.0)),
                FilterOp::DropShadow {
                    offset_x: FixedPx::from_f64_px(4.0),
                    offset_y: FixedPx::from_f64_px(8.0),
                    blur_radius: FixedPx::from_f64_px(2.0),
                    color: ColorRgba([0, 255, 0, 255]),
                },
            ][..]
        ),
        "forced-colors must re-evaluate currentColor inside typed FilterOp::DropShadow"
    );
}

#[test]
fn s05_background_shorthand_resets_background_blend_mode_per_w3c() {
    // 1. 同规则中 `background` 简写位于 `background-blend-mode` 之后 -> 重置标量与多层列表为 `normal`。
    let reset_single =
        resolve_cur(".x { background-blend-mode: multiply; background: rgb(255, 0, 0); }");
    assert_eq!(
        reset_single.paint.background_blend_mode,
        BlendModeVal::Normal
    );
    assert_eq!(
        reset_single.paint.background_blend_modes_typed(),
        &[BlendModeVal::Normal]
    );

    let reset_multi =
        resolve_cur(".x { background-blend-mode: screen, multiply; background: rgb(255, 0, 0); }");
    assert_eq!(
        reset_multi.paint.background_blend_mode,
        BlendModeVal::Normal
    );
    assert_eq!(
        reset_multi.paint.background_blend_modes_typed(),
        &[BlendModeVal::Normal]
    );
    assert!(
        reset_multi
            .paint
            .bg_layers
            .as_deref()
            .and_then(|l| l.blend_modes.as_deref())
            .is_none(),
        "background shorthand must clear multi-layer bg_layers.blend_modes"
    );

    // 2. `background-blend-mode` 声明在 2 层 `background` 简写之后 -> 保留全部 2 层声明值。
    let kept = resolve_cur(
        ".x { background: linear-gradient(rgb(255, 0, 0), rgb(255, 0, 0)), \
         linear-gradient(rgb(0, 0, 255), rgb(0, 0, 255)); \
         background-blend-mode: screen, multiply; }",
    );
    assert_eq!(
        kept.paint.background_blend_modes_typed(),
        &[BlendModeVal::Screen, BlendModeVal::Multiply]
    );

    // 3. 跨规则与长手共存：同优先级后出现的 `background` 重置；长手 `background-color` 不重置 `background-blend-mode`。
    let cross_rule =
        resolve_cur(".x { background-blend-mode: difference; } .x { background: rgb(0, 255, 0); }");
    assert_eq!(cross_rule.paint.background_blend_mode, BlendModeVal::Normal);
    let longhand_kept = resolve_cur(
        ".x { background-blend-mode: screen; background-color: rgb(255, 0, 0); \
         background-image: linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0)); }",
    );
    assert_eq!(
        longhand_kept.paint.background_blend_mode,
        BlendModeVal::Screen
    );

    // 4. `background: var(--bg)` 代换与 `background: initial` / `inherit` 均须按简写子属性同步处理 `background-blend-mode`。
    let var_reset = resolve_cur(
        ".x { --bg: rgb(10, 20, 30); background-blend-mode: overlay; background: var(--bg); }",
    );
    assert_eq!(var_reset.paint.background_blend_mode, BlendModeVal::Normal);

    let sheet = CompiledSheet::parse_css(
        ".parent { background-image: linear-gradient(rgb(255, 0, 0), rgb(255, 0, 0)), \
         linear-gradient(rgb(0, 0, 255), rgb(0, 0, 255)); background-blend-mode: screen, multiply; } \
         .child-inherited { background: inherit; } \
         .child-init { background-blend-mode: difference; background: initial; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("parse inherit/initial sheet");
    let env = Environment::new();
    let p_tr = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("parent")),
        &Inherited::root(&env),
        None,
        &env,
    )
    .expect("resolve parent");
    let inherited = Inherited::from_parent(&p_tr.style);
    let c_inherited = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("child-inherited")),
        &inherited,
        Some(&p_tr.style),
        &env,
    )
    .expect("resolve child-inherited");
    assert_eq!(
        c_inherited.style.paint.background_blend_modes_typed(),
        &[BlendModeVal::Screen, BlendModeVal::Multiply],
        "background: inherit must propagate background-blend-mode as a shorthand target"
    );
    let c_init = Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("child-init")),
        &inherited,
        Some(&p_tr.style),
        &env,
    )
    .expect("resolve child-init");
    assert_eq!(
        c_init.style.paint.background_blend_modes_typed(),
        &[BlendModeVal::Normal],
        "background: initial must reset background-blend-mode to normal"
    );
}
