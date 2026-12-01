use std::collections::HashSet;

use super::{
    BuiltinIcon, ICON_DESIGN_SIZE, IconCommand, IconElement, IconPoint, IconRegistry, IconShape,
};
use crate::layout::geometry::{Point, Rect};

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
fn builtin_names_are_unique_and_round_trip() {
    let mut names = HashSet::new();
    for icon in BuiltinIcon::ALL {
        let name = icon.name();
        assert!(names.insert(name), "duplicate builtin icon name `{name}`");
        assert_eq!(BuiltinIcon::from_name(name), Some(*icon));
        assert!(!icon.shape().is_empty(), "`{name}` has no paths");
        for path in icon.shape().paths() {
            assert!(!path.commands().is_empty(), "`{name}` has an empty subpath");
        }
    }
    assert_eq!(names.len(), BuiltinIcon::ALL.len());
    assert_eq!(BuiltinIcon::from_name("Check"), None);
    assert_eq!(BuiltinIcon::from_name("missing"), None);
}

#[test]
fn only_horizontal_chevrons_are_directional() {
    let directional = BuiltinIcon::ALL
        .iter()
        .filter(|icon| icon.is_directional())
        .map(|icon| icon.name())
        .collect::<Vec<_>>();
    assert_eq!(directional, ["chevron-left", "chevron-right"]);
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
