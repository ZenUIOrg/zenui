//! S09 能力矩阵、级联求值、多图层蒙版规范化、`currentColor` 重算与动效插值回归测试。

use crate::cascade::animate::{
    AnimCategoryFlags, AnimatableProp, anim_category, interpolate_property_into,
};
use crate::cascade::capability::{CapabilityMatrix, CapabilityStatus};
use crate::cascade::computed_mask::{
    MaskBoxVal, MaskClipVal, MaskCompositeVal, MaskLayers, MaskModeVal,
};
use crate::cascade::property::{PropertyId, StandardProperty};
use crate::cascade::types::{FixedPercent, FixedPx, LengthPercentage};
use crate::cascade::{
    BackgroundImageLayer, BackgroundRepeatAxis, BackgroundRepeatLayer, ColorRgba, CompiledSheet,
    ComputedStyle, Environment, Facts, FilterOp, FixedFactor, ForcedColorsPref, Inherited,
    InlineDecl, NodeFacts, Resolve, StyleLayers,
};

fn resolve_inline(decls: &[(&str, &str)], env: &Environment) -> ComputedStyle {
    let body = decls
        .iter()
        .map(|(p, v)| format!("{p}: {v};"))
        .collect::<Vec<_>>()
        .join(" ");
    let css = format!(".x {{ {body} }}");
    let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT)
        .unwrap_or_else(|e| panic!("expected CURRENT to accept `{css}`, got {e}"));
    Resolve::resolve_layers_with_trace(
        &StyleLayers {
            utilities: &[&sheet],
            ..StyleLayers::EMPTY
        },
        &Facts::standalone(NodeFacts::new("view").with_class("x")),
        &Inherited::root(env),
        None,
        env,
    )
    .expect("resolve under CURRENT")
    .style
}

#[test]
fn s09_capability_matrix_accepts_supported_and_rejects_url_mask_type_and_standalone_vendor() {
    let cur = CapabilityMatrix::CURRENT;
    let full = CapabilityMatrix::FULL_CASCADE;

    // 1. 确认全矩阵已无任何 `Deferred("S09")` 残留。
    for &prop in StandardProperty::ALL {
        let status = cur.property_status(PropertyId::Standard(prop));
        assert!(
            !matches!(status, CapabilityStatus::Deferred { step: "S09", .. }),
            "`{}` must no longer be Deferred(S09), got {status:?}",
            prop.css_name()
        );
    }

    // 2. S09 标准属性与合法值在 CURRENT / FULL_CASCADE 下全部放行。
    for (prop, val) in [
        ("backdrop-filter", "none"),
        (
            "backdrop-filter",
            "blur(8px) saturate(150%) brightness(1.1)",
        ),
        ("backdrop-filter", "drop-shadow(0 4px 8px currentColor)"),
        (
            "mask",
            "linear-gradient(black, transparent) 50% 50% / cover no-repeat border-box padding-box alpha intersect",
        ),
        (
            "mask",
            "linear-gradient(black, transparent) border-box, radial-gradient(circle, white, transparent) no-clip",
        ),
        ("mask-image", "none"),
        (
            "mask-image",
            "linear-gradient(to bottom, #000, transparent), none",
        ),
        ("mask-mode", "alpha, luminance, match-source"),
        ("mask-composite", "add, subtract, intersect, exclude"),
        (
            "mask-origin",
            "border-box, padding-box, content-box, fill-box, stroke-box, view-box",
        ),
        ("mask-clip", "border-box, padding-box, content-box, no-clip"),
        ("mask-repeat", "repeat, no-repeat, round space, repeat-x"),
        ("mask-size", "auto, cover, contain, 50% 20px"),
        ("mask-position", "center, left 10px bottom 20px, 0% 0%"),
    ] {
        let decl = format!("{prop}: {val}");
        let sheet = format!(".x {{ {decl}; }}");
        assert!(
            cur.check_inline_style_css(&decl).is_ok(),
            "CURRENT inline must support `{decl}`"
        );
        assert!(
            cur.check_stylesheet_css(&sheet).is_ok(),
            "CURRENT sheet must support `{decl}`"
        );
        assert!(
            full.check_inline_style_css(&decl).is_ok(),
            "FULL_CASCADE inline must support `{decl}`"
        );
        assert!(
            full.check_stylesheet_css(&sheet).is_ok(),
            "FULL_CASCADE sheet must support `{decl}`"
        );
    }

    // 3. `url()` / `image-set()` / `cross-fade()`、`mask-type`、独立 `-webkit-backdrop-filter` 及畸形值在全部入口闭默认拒绝。
    let env = Environment::new();
    let facts = Facts::standalone(NodeFacts::new("view").with_class("x"));
    for (prop, val) in [
        ("backdrop-filter", "url(#blur)"),
        ("mask-image", "url(mask.svg)"),
        ("mask-image", "image-set(url(a.png) 1x)"),
        (
            "mask-image",
            "cross-fade(linear-gradient(red, blue), linear-gradient(green, yellow))",
        ),
        ("mask", "url(#m)"),
        ("mask-type", "luminance"),
        ("mask-type", "alpha"),
        ("-webkit-backdrop-filter", "blur(8px)"),
        ("mask-position", "left 10px center"),
        ("mask-mode", "bogus"),
        ("mask-composite", "xor"),
        ("mask-clip", "text"),
    ] {
        let decl = format!("{prop}: {val}");
        let sheet_css = format!(".x {{ {decl}; }}");
        let err = cur
            .check_inline_style_css(&decl)
            .expect_err(&format!("CURRENT inline must reject `{decl}`"));
        assert!(
            matches!(err.status, CapabilityStatus::Unsupported { .. }),
            "CURRENT must reject `{decl}` as Unsupported, got {:?}",
            err.status
        );
        assert!(
            cur.check_stylesheet_css(&sheet_css).is_err(),
            "CURRENT stylesheet must reject `{decl}`"
        );
        assert!(
            InlineDecl::parse_css(&decl, cur).is_err(),
            "InlineDecl::parse_css must reject `{decl}`"
        );
        assert!(
            CompiledSheet::parse_css(&sheet_css, cur).is_err(),
            "CompiledSheet::parse_css must reject `{decl}`"
        );

        let supports_css = format!("@supports ({decl}) {{ .x {{ opacity: 0.25; }} }}");
        let s_sheet = CompiledSheet::parse_css(&supports_css, cur)
            .unwrap_or_else(|e| panic!("@supports probe must parse for `{decl}`: {e}"));
        let tr = Resolve::resolve_layers_with_trace(
            &StyleLayers {
                utilities: &[&s_sheet],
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
            "@supports ({decl}) must evaluate false under CURRENT"
        );
    }

    // 4. `var()` 运行期展开为 `url()` 时必须按 IACVT 闭默认拒绝（不留残缺状态）。
    let var_bf = resolve_inline(
        &[("--bad", "url(#blur)"), ("backdrop-filter", "var(--bad)")],
        &env,
    );
    assert!(
        var_bf
            .effects
            .as_deref()
            .and_then(|e| e.backdrop_filter_ops.as_deref())
            .is_none(),
        "var() expanding to url() in backdrop-filter must IACVT cleanly"
    );
    let var_mask = resolve_inline(
        &[("--bad", "url(mask.svg)"), ("mask-image", "var(--bad)")],
        &env,
    );
    assert!(
        var_mask
            .effects
            .as_deref()
            .and_then(|e| e.mask.as_deref())
            .is_none_or(|m| !m.has_active_mask()),
        "var() expanding to url() in mask-image must IACVT cleanly"
    );
}

#[test]
fn s09_mask_shorthand_layer_normalization_and_active_mask_detection() {
    let env = Environment::default();

    // 1. 全 `none` 列表不激活遮罩。
    let all_none = resolve_inline(&[("mask-image", "none, none")], &env);
    assert!(
        all_none
            .effects
            .as_deref()
            .and_then(|e| e.mask.as_deref())
            .is_none_or(|m| !m.has_active_mask()),
        "mask-image: none, none must not activate masking"
    );

    // 2. 混合 `linear-gradient(...), none` 激活遮罩并保留 `none` 层。
    let mixed = resolve_inline(
        &[
            ("mask-image", "linear-gradient(#000, transparent), none"),
            ("mask-composite", "intersect"),
            ("mask-mode", "luminance, alpha"),
        ],
        &env,
    );
    let mask = mixed
        .effects
        .as_deref()
        .and_then(|e| e.mask.as_deref())
        .expect("mixed mask layers");
    assert!(mask.has_active_mask());
    let imgs = mask.images_typed().expect("images");
    assert_eq!(imgs.len(), 2);
    assert!(!matches!(imgs[0], BackgroundImageLayer::None));
    assert!(matches!(imgs[1], BackgroundImageLayer::None));
    assert_eq!(
        mask.modes_typed(),
        &[MaskModeVal::Luminance, MaskModeVal::Alpha]
    );
    assert_eq!(mask.composites_typed(), &[MaskCompositeVal::Intersect]);
    assert_eq!(mask.positions_typed(), &[MaskLayers::DEFAULT_POSITION]);
    assert_eq!(
        mask.repeats_typed(),
        &[BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat)]
    );

    // 3. `mask` 简写 1-box 与 2-box 展开及 `no-clip` 规则。
    let sh1 = resolve_inline(
        &[(
            "mask",
            "linear-gradient(#fff, #000) padding-box luminance subtract",
        )],
        &env,
    );
    let m1 = sh1
        .effects
        .as_deref()
        .and_then(|e| e.mask.as_deref())
        .unwrap();
    assert_eq!(m1.origins_typed(), &[MaskBoxVal::PaddingBox]);
    assert_eq!(m1.clips_typed(), &[MaskClipVal::PaddingBox]);
    assert_eq!(m1.modes_typed(), &[MaskModeVal::Luminance]);
    assert_eq!(m1.composites_typed(), &[MaskCompositeVal::Subtract]);

    let sh2 = resolve_inline(
        &[(
            "mask",
            "linear-gradient(#fff, #000) content-box no-clip exclude",
        )],
        &env,
    );
    let m2 = sh2
        .effects
        .as_deref()
        .and_then(|e| e.mask.as_deref())
        .unwrap();
    assert_eq!(m2.origins_typed(), &[MaskBoxVal::ContentBox]);
    assert_eq!(m2.clips_typed(), &[MaskClipVal::NoClip]);
    assert_eq!(m2.composites_typed(), &[MaskCompositeVal::Exclude]);
}

#[test]
fn s09_current_color_and_forced_colors_recompute_backdrop_filter_and_mask_image() {
    let env = Environment::default();
    let style = resolve_inline(
        &[
            ("color", "#ff0000"),
            ("backdrop-filter", "drop-shadow(2px 4px 0px currentColor)"),
            ("mask-image", "linear-gradient(currentColor, transparent)"),
        ],
        &env,
    );
    let fx = style.effects.as_deref().expect("effects");
    let bf = fx.backdrop_filter_ops.as_deref().expect("backdrop ops");
    assert_eq!(
        bf,
        &[FilterOp::DropShadow {
            offset_x: FixedPx::from_px_i32(2),
            offset_y: FixedPx::from_px_i32(4),
            blur_radius: FixedPx::ZERO,
            color: ColorRgba([255, 0, 0, 255]),
        }]
    );
    let mask_imgs = fx
        .mask
        .as_deref()
        .and_then(|m| m.images_typed())
        .expect("mask images");
    assert_eq!(mask_imgs.len(), 1);

    // 强制高对比度（forced-colors: active）重算 currentColor。
    let fc_env = Environment {
        forced_colors: ForcedColorsPref::Active,
        ..Environment::default()
    };
    let fc_style = resolve_inline(
        &[
            ("color", "#00ff00"),
            ("backdrop-filter", "drop-shadow(1px 1px 0px currentColor)"),
        ],
        &fc_env,
    );
    let fc_bf = fc_style
        .effects
        .as_deref()
        .and_then(|e| e.backdrop_filter_ops.as_deref())
        .expect("fc backdrop ops");
    match fc_bf[0] {
        FilterOp::DropShadow { color, .. } => {
            assert_eq!(
                color, fc_style.text.color,
                "forced-colors backdrop-filter drop-shadow currentColor must follow effective text color"
            );
        }
        other => panic!("expected DropShadow, got {other:?}"),
    }
}

#[test]
fn s09_backdrop_filter_and_mask_position_size_animation_interpolation() {
    let env = Environment::default();
    let from = resolve_inline(
        &[
            ("backdrop-filter", "none"),
            ("mask-image", "linear-gradient(black, transparent)"),
            ("mask-position", "0% 0%"),
            ("mask-size", "100px 50px"),
        ],
        &env,
    );
    let to = resolve_inline(
        &[
            ("backdrop-filter", "blur(10px) brightness(0.5)"),
            (
                "mask-image",
                "linear-gradient(black, transparent), linear-gradient(white, transparent)",
            ),
            ("mask-position", "100% 50%, 50% 100%"),
            ("mask-size", "200px 150px, 50px 100px"),
        ],
        &env,
    );

    assert!(
        anim_category(AnimatableProp::Standard(StandardProperty::BackdropFilter))
            .contains(AnimCategoryFlags::AFFECTS_FIXED_CB),
        "backdrop-filter animation must carry AFFECTS_FIXED_CB"
    );

    let mut mid = to.clone();
    assert!(interpolate_property_into(
        &from,
        &to,
        AnimatableProp::Standard(StandardProperty::BackdropFilter),
        0.5,
        false,
        &mut mid,
    ));
    let ops = mid
        .effects
        .as_deref()
        .and_then(|e| e.backdrop_filter_ops.as_deref())
        .expect("interpolated backdrop ops");
    assert_eq!(ops.len(), 2);
    match ops[0] {
        FilterOp::Blur(px) => assert!((px.to_f32_px() - 5.0).abs() < 0.05),
        other => panic!("expected Blur(5px), got {other:?}"),
    }
    match ops[1] {
        FilterOp::Brightness(f) => assert!((f.to_f32() - 0.75).abs() < 0.02),
        other => panic!("expected Brightness(0.75), got {other:?}"),
    }

    // `mask-position` 1-layer vs 2-layer LCM 插值。
    assert!(interpolate_property_into(
        &from,
        &to,
        AnimatableProp::Standard(StandardProperty::MaskPosition),
        0.5,
        false,
        &mut mid,
    ));
    let pos = mid
        .effects
        .as_deref()
        .and_then(|e| e.mask.as_deref())
        .expect("mask")
        .positions_typed();
    assert_eq!(pos.len(), 2);
    assert_eq!(
        pos[0].x,
        LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0))
    );
    assert_eq!(
        pos[1].y,
        LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0))
    );

    // `mask-size` 1-layer vs 2-layer LCM 插值。
    assert!(interpolate_property_into(
        &from,
        &to,
        AnimatableProp::Standard(StandardProperty::MaskSize),
        0.5,
        false,
        &mut mid,
    ));
    let sizes = mid
        .effects
        .as_deref()
        .and_then(|e| e.mask.as_deref())
        .expect("mask")
        .sizes_typed();
    assert_eq!(sizes.len(), 2);
}

#[test]
fn s09_keyframes_var_expanding_to_url_or_image_set_is_dropped_as_iacvt() {
    use crate::cascade::animate::{CompiledKeyframeTimeline, evaluate_keyframe_timeline};

    let env = Environment::default();
    for prop in ["mask-image", "mask"] {
        for bad_val in ["url(mask.svg)", "image-set(url(a.png) 1x)"] {
            let css = format!(
                "@keyframes k {{ \
                    from {{ {prop}: linear-gradient(black, transparent); }} \
                    to {{ {prop}: var(--bad); }} \
                }} \
                .x {{ \
                    --bad: {bad_val}; \
                    mask-image: linear-gradient(black, transparent); \
                    animation: k 1s linear both; \
                }}"
            );
            let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("stylesheet with runtime var() must parse: {e}"));
            let base = Resolve::resolve_layers_with_trace(
                &StyleLayers {
                    utilities: &[&sheet],
                    ..StyleLayers::EMPTY
                },
                &Facts::standalone(NodeFacts::new("view").with_class("x")),
                &Inherited::root(&env),
                None,
                &env,
            )
            .expect("resolve")
            .style;
            let kf = sheet
                .keyframes()
                .iter()
                .find(|k| k.name == "k")
                .expect("keyframes k");
            let timeline = CompiledKeyframeTimeline::compile(kf, &base, &env);
            let layers = base
                .effects
                .as_deref()
                .and_then(|e| e.motion.as_deref())
                .expect("motion")
                .resolved_animations();
            let layer = layers.first().expect("resolved animation layer");
            let mut at_end = base.clone();
            let _ = evaluate_keyframe_timeline(&timeline, &base, layer, 1000.0, &env, &mut at_end);
            let mask = at_end
                .effects
                .as_deref()
                .and_then(|e| e.mask.as_deref())
                .expect("base active mask must not be clobbered by IACVT keyframe var()");
            assert!(
                mask.has_active_mask(),
                "keyframe `{prop}: var(--bad)` expanding to `{bad_val}` must be dropped as IACVT"
            );
            assert!(
                mask.image_text.as_deref() != Some(bad_val),
                "unsupported `{bad_val}` via `{prop}` must never leak into MaskLayers::image_text"
            );
        }
    }
}
