use super::{
    ICON_DESIGN_SIZE, IconCommand, IconElement, IconFlags, IconPath, IconPoint, IconRegistry,
    IconShape, ResolvedIconGlyph, SvgPathError,
};
use crate::icon::decode::should_auto_mirror_icon;
use crate::layout::geometry::{Point, Rect};
use zenui_style::Direction;

#[test]
fn design_points_round_trip_through_fixed_units() {
    let point = IconPoint::new(12.5, 3.25);
    assert!((point.x() - 12.5).abs() < 0.001);
    assert!((point.y() - 3.25).abs() < 0.001);
    assert_eq!(IconPoint::from_fixed(64, 0).x(), 1.0);
    assert_eq!(
        IconPoint::new(f32::NAN, f32::INFINITY),
        IconPoint::from_fixed(0, 0),
        "non-finite coordinates degrade to zero instead of trapping"
    );
}

#[test]
fn compiled_lucide_glyphs_have_valid_q88_bytecode_and_rtl_flags() {
    let required = [
        zenui_icons_lucide::ARROW_DOWN,
        zenui_icons_lucide::CHECK,
        zenui_icons_lucide::CHEVRON_DOWN,
        zenui_icons_lucide::CHEVRON_LEFT,
        zenui_icons_lucide::CHEVRON_RIGHT,
        zenui_icons_lucide::CHEVRON_UP,
        zenui_icons_lucide::CIRCLE_CHECK,
        zenui_icons_lucide::COPY,
        zenui_icons_lucide::INFO,
        zenui_icons_lucide::LOADER_2,
        zenui_icons_lucide::MINUS,
        zenui_icons_lucide::MORE_HORIZONTAL,
        zenui_icons_lucide::OCTAGON_X,
        zenui_icons_lucide::PANEL_LEFT,
        zenui_icons_lucide::SEARCH,
        zenui_icons_lucide::TRIANGLE_ALERT,
        zenui_icons_lucide::X,
    ];
    for glyph in required {
        assert!(!glyph.bytecode().is_empty(), "{glyph:?} bytecode empty");
        let layers = crate::icon::decode::decode_icon_layers(glyph.bytecode());
        assert!(!layers.is_empty(), "{glyph:?} decoded zero layers");
    }
    assert!(zenui_icons_lucide::CHEVRON_RIGHT.is_rtl_mirror());
    assert!(zenui_icons_lucide::PANEL_LEFT.is_rtl_mirror());
    assert!(!zenui_icons_lucide::CHECK.is_rtl_mirror());
    assert!(!zenui_icons_lucide::SEARCH.is_rtl_mirror());
    assert_eq!(
        zenui_icons_lucide::LOADER_2.bytecode(),
        zenui_icons_lucide::LOADER_CIRCLE.bytecode(),
        "loader-2 alias matches loader-circle geometry"
    );
    assert!(should_auto_mirror_icon(
        IconFlags::RTL_MIRROR,
        Direction::Rtl,
        false,
        true,
        1.0,
        true
    ));
    assert!(
        !should_auto_mirror_icon(IconFlags::NONE, Direction::Rtl, false, true, 1.0, true),
        "non-directional icon must never auto-mirror in RTL"
    );
    assert!(
        !should_auto_mirror_icon(
            zenui_icons_lucide::CHECK.flags(),
            Direction::Rtl,
            false,
            true,
            1.0,
            true
        ),
        "CHECK must not auto-mirror in RTL"
    );
    assert!(
        !should_auto_mirror_icon(
            zenui_icons_lucide::SEARCH.flags(),
            Direction::Rtl,
            false,
            true,
            1.0,
            true
        ),
        "SEARCH must not auto-mirror in RTL"
    );
    assert!(!should_auto_mirror_icon(
        IconFlags::RTL_MIRROR,
        Direction::Rtl,
        true,
        true,
        1.0,
        true
    ));
    assert!(!should_auto_mirror_icon(
        IconFlags::RTL_MIRROR,
        Direction::Rtl,
        false,
        true,
        -1.0,
        true
    ));
    assert!(!should_auto_mirror_icon(
        IconFlags::RTL_MIRROR,
        Direction::Rtl,
        false,
        false,
        1.0,
        false
    ));
}

#[test]
fn svg_path_api_parses_primitives_arcs_micro_dots_and_rejects_invalid_inputs() {
    let stroked =
        IconPath::from_svg_d("M2 12A10 10 0 1 0 22 12a10 10 0 1 0 -20 0Z").expect("circle arc");
    assert!(!stroked.is_filled());
    assert!(
        stroked
            .commands()
            .iter()
            .any(|cmd| matches!(cmd, IconCommand::CubicTo { .. })),
        "elliptical arcs expand to cubic beziers"
    );
    assert!(matches!(
        stroked.commands().last(),
        Some(IconCommand::Close)
    ));

    let filled =
        IconPath::filled_from_svg_d("M4 4L20 4L12 20Z").expect("filled triangle from svg d");
    assert!(filled.is_filled());
    assert_eq!(filled.commands().len(), 4);

    let shape = IconShape::from_svg_paths(["M12 5v14", "m19 12-7 7-7-7"]).expect("multi-path");
    assert_eq!(shape.paths().len(), 2);

    let single = IconShape::from_svg_path("M5 12h14").expect("single-path");
    assert_eq!(single.paths().len(), 1);

    let empty_shape = IconShape::from_svg_paths(std::iter::empty::<&str>()).expect("empty shape");
    assert!(empty_shape.is_empty());

    // 微点段在靠近量化半步边界时不得坍缩为零长（如 Lucide info / triangle-alert 的 h.01）。
    let boundary_dot = IconPath::from_svg_d("M11.993 16h.01").expect("micro dot");
    assert_eq!(boundary_dot.commands().len(), 2);
    let (IconCommand::MoveTo(p0), IconCommand::LineTo(p1)) =
        (boundary_dot.commands()[0], boundary_dot.commands()[1])
    else {
        panic!("expected MoveTo + LineTo");
    };
    assert_ne!(
        p0, p1,
        "micro dot must remain non-degenerate after quantization"
    );

    // 显式零长描边圆点（M12 16L12 16）保留最小位移，而多段路径中的重合顶点不产生毛刺。
    let explicit_dot = IconPath::from_svg_d("M12 16L12 16").expect("zero-length stroked dot");
    let (IconCommand::MoveTo(d0), IconCommand::LineTo(d1)) =
        (explicit_dot.commands()[0], explicit_dot.commands()[1])
    else {
        panic!("expected MoveTo + LineTo");
    };
    assert_ne!(d0, d1, "zero-length stroked dot subpath keeps 1/64 segment");

    let coincident_vertex = IconPath::from_svg_d("M4 4L4 4L20 4").expect("multi-segment path");
    assert_eq!(
        coincident_vertex.commands()[1],
        IconCommand::LineTo(IconPoint::new(4.0, 4.0)),
        "multi-segment path with a coincident vertex must not inject a 1/64 spur"
    );

    // 闭合零长描边子路径（M12 16Z）与退化曲线子路径保留最小段；填充路径与孤立 MoveTo 保持原样。
    let closed_dot = IconPath::from_svg_d("M12 16Z").expect("closed zero-length stroked dot");
    assert_eq!(closed_dot.commands().len(), 3);
    assert!(matches!(closed_dot.commands()[0], IconCommand::MoveTo(_)));
    assert!(
        matches!(closed_dot.commands()[1], IconCommand::LineTo(p) if p != IconPoint::new(12.0, 16.0))
    );
    assert_eq!(closed_dot.commands()[2], IconCommand::Close);

    let filled_closed = IconPath::filled_from_svg_d("M12 16Z").expect("filled closed dot");
    assert_eq!(
        filled_closed.commands().len(),
        2,
        "filled path does not inject stroked dot segment"
    );

    let lone_move = IconPath::from_svg_d("M12 16").expect("lone moveto");
    assert_eq!(
        lone_move.commands().len(),
        1,
        "lone moveto without drawing or Close is not nudged"
    );

    let degenerate_quad =
        IconPath::from_svg_d("M12 16Q12 16 12 16").expect("degenerate stroked quad");
    assert!(matches!(
        degenerate_quad.commands()[1],
        IconCommand::QuadTo { to, .. } if to != IconPoint::new(12.0, 16.0)
    ));

    assert_eq!(IconPath::from_svg_d(""), Err(SvgPathError::InvalidSyntax));
    assert_eq!(
        IconPath::from_svg_d("L10 10"),
        Err(SvgPathError::InvalidSyntax)
    );
    assert_eq!(
        IconPath::from_svg_d("M0 0 X 1 2"),
        Err(SvgPathError::InvalidSyntax)
    );
    assert_eq!(
        IconPath::from_svg_d("M10000000 0L0 0"),
        Err(SvgPathError::CoordinateOutOfRange)
    );
    assert_eq!(
        IconPath::from_svg_d("M0 0A1e100 1 0 1 0 10 10"),
        Err(SvgPathError::CoordinateOutOfRange),
        "oversized arc radii must fail fast before subdivision"
    );
    assert_eq!(
        IconPath::from_svg_d("M0 0A0.001 100000 0 1 0 10 0"),
        Err(SvgPathError::CoordinateOutOfRange),
        "extreme arc eccentricity that scales radii past range must fail fast"
    );
    assert_eq!(
        IconPath::from_svg_d("M0 0A1e-50 1 0 0 1 10 0"),
        Err(SvgPathError::CoordinateOutOfRange),
        "tiny rx with huge eccentricity must follow SVG 2 F.6.6.2 scaling and fail range check"
    );

    // 极小非零半径仍须按 SVG 2 F.6.6.2 等比放大为真实半圆弧，不得提前退化为直线。
    for tiny_arc_d in [
        "M0 0a0.000001 0.000001 0 0 1 10 0",
        "M0 0a1e-5 1e-5 0 0 1 10 0",
    ] {
        let semi = IconPath::from_svg_d(tiny_arc_d).expect("SVG 2 F.6.6.2 tiny-radius semicircle");
        let cubics: Vec<_> = semi
            .commands()
            .iter()
            .filter_map(|cmd| match *cmd {
                IconCommand::CubicTo { to, .. } => Some(to),
                _ => None,
            })
            .collect();
        assert!(
            !cubics.is_empty(),
            "`{tiny_arc_d}` must scale to cubic arc segments, not a straight line"
        );
        assert!(
            cubics.iter().any(|pt| pt.y() < -4.0),
            "`{tiny_arc_d}` semicircle should bulge to y ≈ -5, got endpoints {cubics:?}"
        );
    }

    // 亚正规/极小弦长椭圆弧不得在 debug 触发 kurbo sum_of_sq 断言 panic 或在 release 误报越界。
    for tiny_chord_d in [
        "M0 0A0.0001 0.0001 0 0 1 1e-158 0",
        "M0 0A1 1 0 0 1 3e-162 0",
        "M0 0A1e-4 1e-4 0 0 0 1e-159 0",
        "M0 0A1 1 0 0 0 1e-159 0",
        "M0 0A0.00002 1 0 0 0 2e-162 0",
    ] {
        let tiny = IconPath::from_svg_d(tiny_chord_d).expect("tiny-chord arc must not panic");
        assert!(
            tiny.commands().len() >= 2,
            "tiny-chord stroked arc `{tiny_chord_d}` degrades cleanly to a micro segment"
        );
        assert!(
            IconPath::filled_from_svg_d(tiny_chord_d).is_ok(),
            "filled tiny-chord arc `{tiny_chord_d}` must not panic"
        );
    }

    // 极小弦长的 large_arc 属于近整圆弧（SVG 2 F.6.6），不得退化为微线段，
    // 且在任意旋转角与极小弦长下圆心角均不得发生相消退化。
    for (near_full_d, expect_span) in [
        ("M2 12A10 10 0 1 1 2.0000001 12", 18.0_f32),
        ("M2 12A10 10 0 1 0 2.0000001 12", 18.0_f32),
        ("M2 12A10 10 45 1 1 2.0000001 12", 18.0_f32),
        ("M0 0A1 1 45 1 1 1e-158 0", 1.8_f32),
    ] {
        for filled_mode in [false, true] {
            let parsed = if filled_mode {
                IconPath::filled_from_svg_d(near_full_d)
            } else {
                IconPath::from_svg_d(near_full_d)
            }
            .expect("near-full large-arc ellipse must parse");
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            let mut cubic_count = 0usize;
            for cmd in parsed.commands() {
                if let IconCommand::CubicTo { to, .. } = *cmd {
                    cubic_count += 1;
                    min_x = min_x.min(to.x());
                    max_x = max_x.max(to.x());
                    min_y = min_y.min(to.y());
                    max_y = max_y.max(to.y());
                }
            }
            assert!(
                cubic_count >= 4,
                "`{near_full_d}` (filled={filled_mode}) must emit full-ellipse cubic segments, got {cubic_count}"
            );
            assert!(
                (max_x - min_x) >= expect_span && (max_y - min_y) >= expect_span,
                "`{near_full_d}` (filled={filled_mode}) must span full diameter >= {expect_span}, got dx={} dy={}",
                max_x - min_x,
                max_y - min_y
            );
        }
    }

    // 轴对齐极扁椭圆与大旋转角均可安全完成 F.6.6 参数化。
    assert!(IconPath::from_svg_d("M0 0A1e-50 1 0 0 1 0 10").is_ok());
    assert!(IconPath::from_svg_d("M0 0A10 10 1e20 0 1 10 0").is_ok());
    let oversized = format!("M0 0{}", "L1 1".repeat(20_000));
    assert_eq!(
        IconPath::from_svg_d(&oversized),
        Err(SvgPathError::LimitExceeded)
    );
    let many_paths = vec!["M0 0L1 1"; 10_000];
    assert_eq!(
        IconShape::from_svg_paths(many_paths),
        Err(SvgPathError::LimitExceeded),
        "multi-path shape must enforce cumulative command budget"
    );
    let padded_path = format!("M0 0{}", " ".repeat(60_000));
    assert_eq!(
        IconShape::from_svg_paths(vec![padded_path; 5]),
        Err(SvgPathError::LimitExceeded),
        "multi-path shape must enforce cumulative byte budget"
    );
    assert_eq!(
        IconShape::from_svg_paths(["M0 0L10 10", "invalid"]),
        Err(SvgPathError::InvalidSyntax)
    );
}

#[test]
fn registries_prefer_custom_entries_and_replace_duplicates() {
    let first = IconShape::new([super::IconPath::stroked([
        IconCommand::move_to(0.0, 0.0),
        IconCommand::line_to(24.0, 24.0),
    ])]);
    let second = IconShape::new([super::IconPath::filled([IconCommand::move_to(12.0, 12.0)])]);
    let first_resolved = ResolvedIconGlyph::from(first.clone());
    let second_resolved = ResolvedIconGlyph::from(second.clone());
    let mut registry = IconRegistry::new();
    assert!(registry.is_empty());
    assert_eq!(registry.version(), 0);
    assert_eq!(registry.resolve("check"), None);
    assert_eq!(registry.resolve("app-mark"), None);
    assert_eq!(
        registry.resolve_glyph(zenui_icons_lucide::CHECK),
        ResolvedIconGlyph::Static(zenui_icons_lucide::CHECK)
    );

    registry.register("app-mark", first);
    let v1 = registry.version();
    assert!(v1 > 0);
    registry.register("check", second.clone());
    let v2 = registry.version();
    assert!(v2 > v1);
    assert_eq!(registry.len(), 2);
    assert_eq!(registry.get("app-mark"), Some(&first_resolved));
    assert_eq!(registry.resolve("app-mark"), Some(first_resolved));
    assert_eq!(
        registry.resolve_glyph(zenui_icons_lucide::CHECK),
        second_resolved,
        "a custom entry shadows the named static glyph"
    );

    registry.register("app-mark", second);
    assert_eq!(registry.len(), 2, "same name keeps one entry");
    assert_eq!(registry.get("app-mark"), Some(&second_resolved));
    assert_eq!(
        registry.names().collect::<Vec<_>>(),
        ["app-mark", "check"],
        "replacement keeps registration order"
    );
}

#[test]
fn placement_fits_and_centers_the_design_box() {
    let shape = IconShape::new([super::IconPath::stroked([IconCommand::move_to(0.0, 0.0)])]);
    let icon = IconElement::new(
        shape.clone(),
        Rect::new(10.0, 20.0, 48.0, 48.0),
        2.0,
        true,
        false,
    );
    assert_eq!(icon.scale(), 2.0);
    assert_eq!(icon.point(IconPoint::new(0.0, 0.0)), Point::new(10.0, 20.0));
    assert_eq!(
        icon.point(IconPoint::new(24.0, 24.0)),
        Point::new(58.0, 68.0)
    );
    assert_eq!(
        icon.point(IconPoint::new(12.0, 12.0)),
        Point::new(34.0, 44.0)
    );
    assert_eq!(icon.stroke_width(), 4.0);

    let wide = IconElement::new(shape, Rect::new(0.0, 0.0, 48.0, 24.0), 1.0, true, false);
    assert_eq!(wide.scale(), 1.0);
    assert_eq!(
        wide.point(IconPoint::new(0.0, 0.0)),
        Point::new(12.0, 0.0),
        "the shorter side wins and the glyph is centered"
    );
    assert_eq!(wide.stroke_width(), 1.0);
    assert_eq!(ICON_DESIGN_SIZE, 24.0);
}

#[test]
fn scroll_offsets_translate_the_content_box() {
    let shape = IconShape::new([super::IconPath::stroked([IconCommand::move_to(0.0, 0.0)])]);
    let icon = IconElement::new(shape, Rect::new(4.0, 30.0, 24.0, 24.0), 2.0, true, false);
    let shifted = icon.clone().translated(Point::new(-3.0, -10.0));
    assert_eq!(shifted.rect(), Rect::new(1.0, 20.0, 24.0, 24.0));
    assert_eq!(
        shifted.point(IconPoint::new(0.0, 0.0)),
        Point::new(1.0, 20.0)
    );
    assert_ne!(shifted, icon);
}

#[test]
fn compositor_raster_lane2_color_rgba8_and_group_opacity_algebra() {
    use crate::icon::compositor_raster::{
        IconPaintPlan, rasterize_compositor_icon_bgra, resolve_icon_layers_and_ops,
    };
    use crate::palette::RenderPalette;
    use crate::scene::{CompositorSpriteSpec, ResolvedStyle, TintBackdrop};
    use std::sync::Arc;
    use zenui_asset::{
        IconBytecodeEncoder, IconCap, IconGlyph, IconGlyphData, IconJoin, IconLayerPaint,
        compute_bounds_q256, compute_icon_content_hash,
    };

    // 构造双层彩色图标：完整实心红底 [255,0,0,255] + 中心半透明蓝块 [0,0,255,128]。
    let mut enc = IconBytecodeEncoder::new();
    enc.begin_layer(IconLayerPaint {
        fill: true,
        stroke: false,
        even_odd: false,
        fill_rgba: Some([255, 0, 0, 255]),
        stroke_rgba: None,
        fill_opacity: 255,
        stroke_opacity: 255,
        stroke_width_q256: None,
        cap: IconCap::Round,
        join: IconJoin::Round,
        miter_limit_q256: zenui_asset::MAX_MITER_LIMIT_Q256,
    });
    enc.move_to(0, 0);
    enc.line_to(0, 0, 24 * 256, 0);
    enc.line_to(24 * 256, 0, 24 * 256, 24 * 256);
    enc.line_to(24 * 256, 24 * 256, 0, 24 * 256);
    enc.close();
    enc.end_layer();
    enc.begin_layer(IconLayerPaint {
        fill: true,
        stroke: false,
        even_odd: false,
        fill_rgba: Some([0, 0, 255, 128]),
        stroke_rgba: None,
        fill_opacity: 255,
        stroke_opacity: 255,
        stroke_width_q256: None,
        cap: IconCap::Round,
        join: IconJoin::Round,
        miter_limit_q256: zenui_asset::MAX_MITER_LIMIT_Q256,
    });
    enc.move_to(6 * 256, 6 * 256);
    enc.line_to(6 * 256, 6 * 256, 18 * 256, 6 * 256);
    enc.line_to(18 * 256, 6 * 256, 18 * 256, 18 * 256);
    enc.line_to(18 * 256, 18 * 256, 6 * 256, 18 * 256);
    enc.close();
    enc.end_layer();
    let bc = enc.finish();
    let bounds = compute_bounds_q256(&bc).expect("bounds");
    let flags = IconFlags::HAS_FILL
        .union(IconFlags::MULTICOLOR)
        .union(IconFlags::DUOTONE)
        .union(IconFlags::MULTI_OP);
    let data = Box::leak(Box::new(IconGlyphData {
        content_hash: compute_icon_content_hash(&bc, None, 6144, 6144, 0, flags, bounds),
        bytecode: Box::leak(bc.into_boxed_slice()),
        name: None,
        viewbox_w_q256: 6144,
        viewbox_h_q256: 6144,
        default_stroke_q256: 0,
        flags,
        bounds_q256: bounds,
    }));
    let glyph = IconGlyph::new(data);
    let icon = IconElement::new(
        ResolvedIconGlyph::Static(glyph),
        Rect::new(0.0, 0.0, 24.0, 24.0),
        0.0,
        false,
        false,
    );
    let palette =
        RenderPalette::from_theme(&zenui_style::theme::Theme::light()).expect("light palette");
    let (_, plan) = resolve_icon_layers_and_ops(&icon, ResolvedStyle::initial(), None, palette);
    let IconPaintPlan::ColorRgba8 { ops } = plan else {
        panic!("multicolor duotone icon must select Lane 2 ColorRgba8, got {plan:?}");
    };
    let ops: Arc<[_]> = ops.into();

    // 1. 无隔离不透明度组：中心像素应为 SrcOver([0,0,255,128], [255,0,0,255]) -> RGBA ≈ (127, 0, 128, 255) -> BGRA ≈ (128, 0, 127, 255)。
    let plain = rasterize_compositor_icon_bgra(&CompositorSpriteSpec {
        icon: icon.clone(),
        ops: Arc::clone(&ops),
        mono_effective_tint_srgb: None,
        tint_backdrop: TintBackdrop::None,
        group_alpha: 1.0,
        auto_mirror: false,
        dpi_scale: 1.0,
    })
    .expect("plain lane2 sprite");
    let pw = usize::from(plain.width) + 2;
    let cx = pw / 2;
    let cy = (usize::from(plain.height) + 2) / 2;
    let off = (cy * pw + cx) * 4;
    let p_bgra = &plain.premul_bgra[off..off + 4];
    assert!(
        p_bgra[0].abs_diff(128) <= 2
            && p_bgra[1] == 0
            && p_bgra[2].abs_diff(127) <= 2
            && p_bgra[3] == 255,
        "lane2 plain center BGRA mismatch: {p_bgra:?}"
    );

    // 2. 隔离不透明度组 `group_alpha = 0.5` + 纯绿底衬 `P = [0, 200, 0, 255]`：
    //    `C_eff = 0.5 * (127, 0, 128) + 0.5 * (0, 200, 0) = (64, 100, 64)` -> BGRA ≈ (64, 100, 64, 255)。
    let grouped = rasterize_compositor_icon_bgra(&CompositorSpriteSpec {
        icon,
        ops,
        mono_effective_tint_srgb: None,
        tint_backdrop: TintBackdrop::OpaqueElement([0, 200, 0, 255]),
        group_alpha: 0.5,
        auto_mirror: false,
        dpi_scale: 1.0,
    })
    .expect("grouped lane2 sprite");
    let g_bgra = &grouped.premul_bgra[off..off + 4];
    assert!(
        g_bgra[0].abs_diff(64) <= 2
            && g_bgra[1].abs_diff(100) <= 2
            && g_bgra[2].abs_diff(64) <= 2
            && g_bgra[3] == 255,
        "lane2 group-opacity center BGRA mismatch: {g_bgra:?}"
    );
}
