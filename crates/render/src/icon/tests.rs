use std::collections::HashSet;

use super::{
    BuiltinIcon, ICON_DESIGN_SIZE, IconCommand, IconElement, IconPath, IconPoint, IconRegistry,
    IconShape, SvgPathError,
};
use crate::layout::geometry::{Point, Rect};

/// shadcn `bases/ui-sdk/ui` 组件直接引用的全部 17 个必需 Lucide 图标名称。
const REQUIRED_SHADCN_ICONS: &[&str] = &[
    "arrow-down",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "circle-check",
    "copy",
    "info",
    "loader-2",
    "minus",
    "more-horizontal",
    "octagon-x",
    "panel-left",
    "search",
    "triangle-alert",
    "x",
];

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
fn builtin_names_are_unique_sorted_and_produce_valid_lucide_geometry() {
    let mut names = HashSet::new();
    let mut prev_name: Option<&str> = None;
    for (index, &icon) in BuiltinIcon::ALL.iter().enumerate() {
        assert_eq!(
            icon as usize, index,
            "BuiltinIcon::ALL order must match enum discriminants"
        );
        let name = icon.name();
        if let Some(prev) = prev_name {
            assert!(
                prev < name,
                "BuiltinIcon::ALL must stay strictly sorted: `{prev}` >= `{name}`"
            );
        }
        prev_name = Some(name);
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "builtin icon name `{name}` must be ASCII kebab-case"
        );
        assert!(names.insert(name), "duplicate builtin icon name `{name}`");
        assert_eq!(BuiltinIcon::from_name(name), Some(icon));

        let shape = icon.shape();
        assert!(!shape.is_empty(), "`{name}` has no paths");
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for path in shape.paths() {
            assert!(
                !path.is_filled(),
                "builtin Lucide icon `{name}` must use uniform stroked paths"
            );
            assert!(!path.commands().is_empty(), "`{name}` has an empty subpath");
            assert!(
                matches!(path.commands()[0], IconCommand::MoveTo(_)),
                "`{name}` subpath must begin with MoveTo"
            );
            for cmd in path.commands() {
                let mut visit = |pt: IconPoint| {
                    let (x, y) = (pt.x(), pt.y());
                    assert!(
                        x.is_finite() && y.is_finite(),
                        "`{name}` produced non-finite coordinate"
                    );
                    assert!(
                        (-0.5..=24.5).contains(&x) && (-0.5..=24.5).contains(&y),
                        "`{name}` coordinate ({x}, {y}) exceeds 24x24 design bounds"
                    );
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                };
                match *cmd {
                    IconCommand::MoveTo(p) | IconCommand::LineTo(p) => visit(p),
                    IconCommand::QuadTo { control, to } => {
                        visit(control);
                        visit(to);
                    }
                    IconCommand::CubicTo {
                        control1,
                        control2,
                        to,
                    } => {
                        visit(control1);
                        visit(control2);
                        visit(to);
                    }
                    IconCommand::Close => {}
                }
            }
        }
        assert!(
            (max_x - min_x) > 1.0 || (max_y - min_y) > 1.0,
            "`{name}` bounding box is degenerate: ({min_x}, {min_y})..({max_x}, {max_y})"
        );
    }
    assert_eq!(names.len(), BuiltinIcon::ALL.len());
    assert_eq!(BuiltinIcon::from_name("Check"), None);
    assert_eq!(BuiltinIcon::from_name("ArrowDown"), None);
    assert_eq!(BuiltinIcon::from_name("missing"), None);
}

#[test]
fn all_required_shadcn_lucide_icons_and_unified_semantics_resolve() {
    let registry = IconRegistry::new();
    for &name in REQUIRED_SHADCN_ICONS {
        let icon = BuiltinIcon::from_name(name)
            .unwrap_or_else(|| panic!("required lucide icon `{name}` missing from BuiltinIcon"));
        let shape = registry
            .resolve(name)
            .unwrap_or_else(|| panic!("required lucide icon `{name}` failed to resolve"));
        assert_eq!(shape, icon.shape());
        assert!(!shape.is_empty(), "`{name}` must not be empty");
    }
    assert_eq!(
        BuiltinIcon::Loader.shape().paths().len(),
        8,
        "`loader` uses Lucide's 8-spoke spinner"
    );
    assert_eq!(
        BuiltinIcon::Loader2.shape().paths().len(),
        1,
        "`loader-2` uses Lucide's single-arc loader-circle"
    );
    assert_eq!(
        BuiltinIcon::DragHandle.shape(),
        BuiltinIcon::GripVertical.shape(),
        "`drag-handle` and `grip-vertical` share the exact Lucide grip-vertical geometry"
    );
    assert_eq!(
        BuiltinIcon::MoreHorizontal.shape().paths().len(),
        3,
        "`more-horizontal` uses 3 Lucide circle paths"
    );
    assert_eq!(
        BuiltinIcon::MoreVertical.shape().paths().len(),
        3,
        "`more-vertical` uses 3 Lucide circle paths"
    );
    assert_ne!(
        BuiltinIcon::MoreHorizontal.shape(),
        BuiltinIcon::MoreVertical.shape(),
        "`more-horizontal` and `more-vertical` arrange their 3 dots along different axes"
    );
}

#[test]
fn directional_builtin_icons_match_expected_horizontal_set() {
    let directional = BuiltinIcon::ALL
        .iter()
        .filter(|icon| icon.is_directional())
        .map(|icon| icon.name())
        .collect::<Vec<_>>();
    assert_eq!(
        directional,
        [
            "arrow-left",
            "arrow-right",
            "arrow-up-right",
            "chevron-left",
            "chevron-right",
            "chevrons-left",
            "chevrons-right",
            "circle-arrow-left",
            "circle-arrow-right",
            "external-link",
            "log-in",
            "log-out",
            "panel-left",
            "panel-right",
            "panels-top-left",
            "send",
        ]
    );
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
    let mut registry = IconRegistry::new();
    assert!(registry.is_empty());
    assert_eq!(registry.resolve("check"), Some(BuiltinIcon::Check.shape()));
    assert_eq!(
        registry.resolve("triangle-alert"),
        Some(BuiltinIcon::TriangleAlert.shape())
    );
    assert_eq!(registry.resolve("app-mark"), None);

    registry.register("app-mark", first.clone());
    registry.register("check", second.clone());
    assert_eq!(registry.len(), 2);
    assert_eq!(registry.get("app-mark"), Some(&first));
    assert_eq!(registry.resolve("app-mark"), Some(first.clone()));
    assert_eq!(
        registry.resolve("check"),
        Some(second.clone()),
        "a custom entry shadows the builtin name"
    );

    registry.register("app-mark", second.clone());
    assert_eq!(registry.len(), 2, "same name keeps one entry");
    assert_eq!(registry.get("app-mark"), Some(&second));
    assert_eq!(
        registry.names().collect::<Vec<_>>(),
        ["app-mark", "check"],
        "replacement keeps registration order"
    );
}

#[test]
fn placement_fits_and_centers_the_design_box() {
    let shape = IconShape::new([super::IconPath::stroked([IconCommand::move_to(0.0, 0.0)])]);
    let icon = IconElement::new(shape.clone(), Rect::new(10.0, 20.0, 48.0, 48.0), false, 2.0);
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

    let wide = IconElement::new(shape, Rect::new(0.0, 0.0, 48.0, 24.0), false, 1.0);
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
fn mirroring_reflects_the_placed_point_around_the_content_box() {
    let shape = IconShape::new([super::IconPath::stroked([IconCommand::move_to(0.0, 0.0)])]);
    let rect = Rect::new(10.0, 20.0, 48.0, 48.0);
    let plain = IconElement::new(shape.clone(), rect, false, 2.0);
    let mirrored = IconElement::new(shape, rect, true, 2.0);
    let left = IconPoint::new(0.0, 6.0);
    let right = IconPoint::new(24.0, 6.0);
    assert_eq!(plain.point(left).x, rect.x);
    assert_eq!(mirrored.point(left).x, rect.right());
    assert_eq!(plain.point(right).x, rect.right());
    assert_eq!(mirrored.point(right).x, rect.x);
    assert_eq!(
        plain.point(IconPoint::new(12.0, 6.0)).x,
        mirrored.point(IconPoint::new(12.0, 6.0)).x,
        "mirroring keeps the horizontal center"
    );
    assert_eq!(
        plain.point(left).y,
        mirrored.point(left).y,
        "mirroring is horizontal only"
    );
}

#[test]
fn scroll_offsets_translate_the_content_box() {
    let shape = IconShape::new([super::IconPath::stroked([IconCommand::move_to(0.0, 0.0)])]);
    let icon = IconElement::new(shape, Rect::new(4.0, 30.0, 24.0, 24.0), false, 2.0);
    let shifted = icon.clone().translated(Point::new(-3.0, -10.0));
    assert_eq!(shifted.rect(), Rect::new(1.0, 20.0, 24.0, 24.0));
    assert_eq!(
        shifted.point(IconPoint::new(0.0, 0.0)),
        Point::new(1.0, 20.0)
    );
    assert_ne!(shifted, icon);
}
