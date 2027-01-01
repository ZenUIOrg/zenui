use zenui_style::PaintTransform;
use zenui_style::cascade::FixedPx;
#[cfg(feature = "effects")]
use zenui_style::cascade::{
    ClipBasicShape, ClipGeometryBox, ClipPathVal, FixedPercent, LengthPercentage,
};

use super::*;
#[cfg(feature = "effects")]
use crate::scene::clip_path::resolve_clip_path;

#[cfg(feature = "effects")]
#[test]
fn clip_tree_tracks_sr_only_overflow_aabb_separately_from_clip_path() {
    let mut pt = PropertyTrees::new(Viewport::new(800.0, 600.0, 1.0).unwrap());
    let overflow_clip = pt.clips.push(
        &pt.transforms,
        ClipId::ROOT,
        TransformId::ROOT,
        Point::new(10.0, 20.0),
        ClipShape::Rect(Rect::new(0.0, 0.0, 1.0, 1.0)),
        false,
        None,
    );
    let lp50 = LengthPercentage::Percent(FixedPercent::from_f64_percent(50.0));
    let sr_cp = Arc::new(resolve_clip_path(
        &ClipPathVal {
            reference_box: ClipGeometryBox::BorderBox,
            shape: Some(ClipBasicShape::Inset {
                top: lp50,
                right: lp50,
                bottom: lp50,
                left: lp50,
                round: None,
            }),
        },
        Rect::new(0.0, 0.0, 1.0, 1.0),
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        CornerRadii::ZERO,
    ));
    let eff = pt.effects.push(
        &pt.transforms,
        EffectId::ROOT,
        EffectGroupKey::Root,
        TransformId::ROOT,
        Point::new(10.0, 20.0),
        overflow_clip,
        1.0,
        Some(Arc::clone(&sr_cp)),
        BlendModeVal::Normal,
        None,
        true,
        true,
    );
    let cp_clip = pt.clips.push(
        &pt.transforms,
        overflow_clip,
        TransformId::ROOT,
        Point::new(10.0, 20.0),
        ClipShape::ClipPath(sr_cp),
        true,
        Some(eff),
    );

    let node = pt.clips.get(cp_clip);
    assert!(node.is_empty);
    assert_eq!(node.world_aabb.width, 0.0);
    // `overflow_world_aabb` excludes `clip-path` so UIA keeps `sr-only`'s 1×1 rect!
    assert_eq!(node.overflow_world_aabb, Rect::new(10.0, 20.0, 1.0, 1.0));
    assert!(
        !pt.clips
            .contains_point(&pt.transforms, cp_clip, Point::new(10.5, 20.5))
    );
    assert!(pt.effects.get(eff).is_invisible());
}

#[test]
fn rotated_rounded_clip_and_singular_transform_hit_test() {
    let mut pt = PropertyTrees::new(Viewport::new(400.0, 400.0, 1.0).unwrap());
    let rot = PaintMatrix::from_transform(PaintTransform::rotate(45.0), Point::new(100.0, 100.0));
    let t_rot = pt
        .transforms
        .push(TransformId::ROOT, None, rot, rot, true, false, false);
    let clip_rot = pt.clips.push(
        &pt.transforms,
        ClipId::ROOT,
        t_rot,
        Point::new(50.0, 50.0),
        ClipShape::RoundedRect {
            rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            radii: CornerRadii::uniform(20.0, 20.0),
        },
        false,
        None,
    );
    // Center (100, 100) stays inside rotated rounded rect.
    assert!(
        pt.clips
            .contains_point(&pt.transforms, clip_rot, Point::new(100.0, 100.0))
    );
    // Far tip of rotated square at (100, 100 - 50*sqrt(2) + 2) ≈ (100, 31) is shaved off by 20px corner radius!
    assert!(
        !pt.clips
            .contains_point(&pt.transforms, clip_rot, Point::new(100.0, 32.0))
    );

    // Singular `scale(0)` transform returns `None` on inverse map and rejects hit-test.
    let singular = PaintMatrix::from_transform(PaintTransform::scale(0.0), Point::new(0.0, 0.0));
    let t_zero = pt.transforms.push(
        TransformId::ROOT,
        None,
        singular,
        singular,
        true,
        false,
        false,
    );
    assert!(pt.transforms.get(t_zero).inv_world.is_none());
    assert!(
        pt.transforms
            .scene_to_local(t_zero, Point::ZERO, Point::new(10.0, 10.0))
            .is_none()
    );
}

#[cfg(feature = "effects")]
#[test]
fn effect_tree_finalize_propagates_filter_and_elides_isolation_without_blend() {
    let mut pt = PropertyTrees::new(Viewport::new(400.0, 400.0, 1.0).unwrap());
    let iso = pt.effects.push(
        &pt.transforms,
        EffectId::ROOT,
        EffectGroupKey::Root,
        TransformId::ROOT,
        Point::ZERO,
        ClipId::ROOT,
        1.0,
        None,
        BlendModeVal::Normal,
        None,
        true,
        true,
    );
    let lp10 = LengthPercentage::Px(FixedPx::from_px_i32(10));
    let cp = Arc::new(resolve_clip_path(
        &ClipPathVal {
            reference_box: ClipGeometryBox::BorderBox,
            shape: Some(ClipBasicShape::Inset {
                top: lp10,
                right: lp10,
                bottom: lp10,
                left: lp10,
                round: None,
            }),
        },
        Rect::new(0.0, 0.0, 100.0, 100.0),
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        CornerRadii::ZERO,
    ));
    let cp_eff = pt.effects.push(
        &pt.transforms,
        iso,
        EffectGroupKey::Root,
        TransformId::ROOT,
        Point::ZERO,
        ClipId::ROOT,
        1.0,
        Some(cp),
        BlendModeVal::Normal,
        None,
        true,
        true,
    );
    pt.effects
        .include_bounds(cp_eff, Rect::new(10.0, 10.0, 80.0, 80.0));
    pt.effects.finalize(&pt.transforms);
    // No filter, no blend -> BOTH `isolation` and pure `clip-path` need 0 GPU layers!
    assert!(!pt.effects.get(iso).needs_gpu_layer());
    assert!(!pt.effects.get(cp_eff).needs_gpu_layer());
    assert_eq!(
        pt.effects.get(iso).subtree_world_bounds,
        Rect::new(10.0, 10.0, 80.0, 80.0)
    );

    // Once a child item marks `has_filter`, `cp_eff` promotes to GPU layer so `raw_clips` stay empty for filters!
    pt.effects.mark_has_filter(cp_eff);
    pt.effects.finalize(&pt.transforms);
    assert!(pt.effects.get(cp_eff).needs_gpu_layer());
    assert!(pt.effects.get(cp_eff).clip_path_baked_by_layer());
    // `isolation` STILL elides its GPU layer because `subtree_has_blend == false`.
    assert!(!pt.effects.get(iso).needs_gpu_layer());
}

#[test]
fn effect_tree_finalize_is_idempotent_for_active_filters() {
    let mut pt = PropertyTrees::new(Viewport::new(400.0, 400.0, 1.0).unwrap());
    let ops: Arc<[FilterOp]> = Arc::from([FilterOp::DropShadow {
        offset_x: FixedPx::from_px_i32(40),
        offset_y: FixedPx::from_px_i32(0),
        blur_radius: FixedPx::from_px_i32(0),
        color: zenui_style::cascade::ColorRgba::new(0, 255, 0, 255),
    }]);
    let f = pt.effects.push(
        &pt.transforms,
        EffectId::ROOT,
        EffectGroupKey::Root,
        TransformId::ROOT,
        Point::ZERO,
        ClipId::ROOT,
        1.0,
        None,
        BlendModeVal::Normal,
        Some(ops),
        true,
        true,
    );
    pt.effects
        .include_bounds(f, Rect::new(10.0, 10.0, 20.0, 20.0));
    pt.effects.finalize(&pt.transforms);
    let first = pt.effects.get(f).subtree_world_bounds;
    assert_eq!(first, Rect::new(10.0, 10.0, 60.0, 20.0));
    pt.effects.finalize(&pt.transforms);
    assert_eq!(
        pt.effects.get(f).subtree_world_bounds,
        first,
        "second finalize call must not double-expand world_filter_outset"
    );
}

#[cfg(feature = "effects")]
#[test]
fn propagate_rect_through_effects_respects_pre_vs_post_filter_clip_order() {
    let mut pt = PropertyTrees::new(Viewport::new(200.0, 200.0, 1.0).unwrap());
    let ancestor_ovf = pt.clips.push(
        &pt.transforms,
        ClipId::ROOT,
        TransformId::ROOT,
        Point::ZERO,
        ClipShape::Rect(Rect::new(50.0, 50.0, 100.0, 100.0)),
        false,
        None,
    );
    let ops: Arc<[FilterOp]> = Arc::from([FilterOp::DropShadow {
        offset_x: FixedPx::from_px_i32(40),
        offset_y: FixedPx::from_px_i32(0),
        blur_radius: FixedPx::from_px_i32(0),
        color: zenui_style::cascade::ColorRgba::new(0, 255, 0, 255),
    }]);
    let lp0 = LengthPercentage::Px(FixedPx::from_px_i32(0));
    let lp50 = LengthPercentage::Px(FixedPx::from_px_i32(50));
    let cp = Arc::new(resolve_clip_path(
        &ClipPathVal {
            reference_box: ClipGeometryBox::BorderBox,
            shape: Some(ClipBasicShape::Inset {
                top: lp0,
                right: lp0,
                bottom: lp0,
                left: lp50,
                round: None,
            }),
        },
        Rect::new(0.0, 0.0, 150.0, 150.0),
        [0.0; 4],
        [0.0; 4],
        [0.0; 4],
        CornerRadii::ZERO,
    ));
    let f_eff = pt.effects.push(
        &pt.transforms,
        EffectId::ROOT,
        EffectGroupKey::Root,
        TransformId::ROOT,
        Point::ZERO,
        ancestor_ovf,
        1.0,
        Some(Arc::clone(&cp)),
        BlendModeVal::Normal,
        Some(ops),
        true,
        true,
    );
    let self_clip = pt.clips.push(
        &pt.transforms,
        ancestor_ovf,
        TransformId::ROOT,
        Point::ZERO,
        ClipShape::ClipPath(cp),
        true,
        Some(f_eff),
    );
    // Own pre-filter overflow `[10..40]` is strictly disjoint from ancestor_ovf `[50..150]`!
    let own_ovf = pt.clips.push(
        &pt.transforms,
        self_clip,
        TransformId::ROOT,
        Point::ZERO,
        ClipShape::Rect(Rect::new(10.0, 60.0, 30.0, 30.0)),
        false,
        None,
    );
    // Child inside `[20..40]` casts +40px drop-shadow to `[60..80]` inside both clip-path and ancestor_ovf!
    let propagated = pt.propagate_rect_through_effects(
        Rect::new(20.0, 70.0, 20.0, 20.0),
        own_ovf,
        f_eff,
        true,
        false,
    );
    assert_eq!(propagated, Rect::new(50.0, 70.0, 30.0, 20.0));
    assert!(pt.rect_paint_visible(Rect::new(20.0, 70.0, 20.0, 20.0), own_ovf, f_eff));
    // Child clipped away by pre-filter `own_ovf` `[10..40]` stays culled even though +40px would reach `[50..150]`.
    assert!(!pt.rect_paint_visible(Rect::new(0.0, 70.0, 5.0, 20.0), own_ovf, f_eff));
}
