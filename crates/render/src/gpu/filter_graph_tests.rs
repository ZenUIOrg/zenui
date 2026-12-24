//! `filter_graph` 单元测试：货架打包、多算子链槽域（含模糊 `drop-shadow` 未偏移光晕）与极小 slot 模糊回退。

use super::*;
use zenui_style::cascade::{ColorRgba, FixedPx};

fn dummy_task(span_idx: u32, slot_w: u32, slot_h: u32) -> FilterTask {
    FilterTask {
        span_idx,
        depth: 0,
        slot_base_transform: Affine::IDENTITY,
        composite_transform: Affine::IDENTITY,
        slot_w,
        slot_h,
        scale_x: 1.0,
        scale_y: 1.0,
        offset_sign_x: 1.0,
        offset_sign_y: 1.0,
        quality: ImageQuality::Low,
        ops: Vec::new(),
        has_mask: false,
        is_nested_backdrop_root: false,
    }
}

#[test]
fn shelf_pack_pages_never_exceeds_max_dim_after_row_wrap() {
    for (max_dim, dims) in [
        (8192_u32, vec![(5000, 4095), (5000, 4095), (5000, 100)]),
        (4096_u32, vec![(4000, 2000), (4000, 2093), (1000, 100)]),
    ] {
        let tasks: Vec<FilterTask> = dims
            .iter()
            .enumerate()
            .map(|(i, &(w, h))| dummy_task(i as u32, w, h))
            .collect();
        let pages = shelf_pack_pages(tasks, max_dim);
        assert_eq!(
            pages.len(),
            2,
            "must split into 2 pages for max_dim={max_dim}"
        );
        let mut total_slots = 0usize;
        for (pw, ph, packed) in &pages {
            assert!(
                *pw >= 1 && *pw <= max_dim,
                "page_w={pw} exceeded max_dim={max_dim}"
            );
            assert!(
                *ph >= 1 && *ph <= max_dim,
                "page_h={ph} exceeded max_dim={max_dim}"
            );
            for (i, a) in packed.iter().enumerate() {
                assert!(a.slot.x1() <= *pw && a.slot.y1() <= *ph);
                for b in &packed[(i + 1)..] {
                    let sep_x = a.slot.x1().saturating_add(ATLAS_SLOT_GUTTER) <= b.slot.x0
                        || b.slot.x1().saturating_add(ATLAS_SLOT_GUTTER) <= a.slot.x0;
                    let sep_y = a.slot.y1().saturating_add(ATLAS_SLOT_GUTTER) <= b.slot.y0
                        || b.slot.y1().saturating_add(ATLAS_SLOT_GUTTER) <= a.slot.y0;
                    assert!(
                        sep_x || sep_y,
                        "slots on same page must keep gutter separation"
                    );
                }
            }
            total_slots += packed.len();
        }
        assert_eq!(total_slots, dims.len());
    }
}

#[test]
fn compute_chain_slot_bounds_preserves_intermediate_offscreen_shadow_for_downstream_blur() {
    let ops = vec![
        FilterOp::DropShadow {
            offset_x: FixedPx::from_px_i32(-30),
            offset_y: FixedPx::from_px_i32(0),
            blur_radius: FixedPx::from_px_i32(0),
            color: ColorRgba::new(255, 0, 0, 255),
        },
        FilterOp::Blur(FixedPx::from_px_i32(10)),
    ];
    let sub_f = KurboRect::new(10.0, 20.0, 30.0, 60.0);
    let vis_f = KurboRect::new(0.0, 0.0, 200.0, 100.0);
    let combined =
        compute_chain_slot_bounds(sub_f, vis_f, &ops, 1.0, 1.0, 1.0, 1.0).expect("slot bounds");
    assert!(
        combined.x0 <= -20.0 + 1e-6,
        "slot must cover offscreen drop-shadow at x=-20..0 before blur(10px), got {combined:?}"
    );
    assert!(combined.x1 >= 60.0 - 1e-6);

    // 非零偏移模糊 `drop-shadow`：必须保留未偏移 `ScratchC` 的反侧模糊光晕（`[70..100]` 与 `[-10..5]`）。
    let blur_shadow = vec![FilterOp::DropShadow {
        offset_x: FixedPx::from_px_i32(80),
        offset_y: FixedPx::from_px_i32(0),
        blur_radius: FixedPx::from_px_i32(10),
        color: ColorRgba::new(0, 255, 0, 255),
    }];
    let b_unclipped = compute_chain_slot_bounds(
        KurboRect::new(100.0, 50.0, 120.0, 70.0),
        KurboRect::new(0.0, 0.0, 400.0, 200.0),
        &blur_shadow,
        1.0,
        1.0,
        1.0,
        1.0,
    )
    .expect("blurred drop-shadow slot");
    assert!(
        b_unclipped.x0 <= 70.0 + 1e-6 && b_unclipped.x1 >= 230.0 - 1e-6,
        "unshifted ScratchC blur halo [70..100] must fit inside slot, got {b_unclipped:?}"
    );

    let clipped_shadow = vec![FilterOp::DropShadow {
        offset_x: FixedPx::from_px_i32(30),
        offset_y: FixedPx::from_px_i32(0),
        blur_radius: FixedPx::from_px_i32(20),
        color: ColorRgba::new(0, 255, 0, 255),
    }];
    let b_clipped = compute_chain_slot_bounds(
        KurboRect::new(5.0, 10.0, 20.0, 30.0),
        KurboRect::new(20.0, 0.0, 60.0, 60.0),
        &clipped_shadow,
        1.0,
        1.0,
        1.0,
        1.0,
    )
    .expect("clipped blurred drop-shadow slot");
    assert!(
        b_clipped.x0 <= -10.0 + 1e-6,
        "ancestor-clipped blurred drop-shadow must keep unshifted blur range [-10..5], got {b_clipped:?}"
    );

    // `<= 4×4` 极小 slot 在大半径模糊下须命中 `level_slots.len() == 1` 回退：2 步分离模糊，0 次降采样。
    let tiny_slot = AtlasSlot {
        x0: 0,
        y0: 0,
        width: 4,
        height: 4,
    };
    let sizes = PoolSizes {
        a: (16, 16),
        b: (16, 16),
        c: (16, 16),
        out: (16, 16),
    };
    let mut staging = UniformStaging::new(256);
    let mut passes = Vec::new();
    schedule_gaussian_blur(
        TexRole::ScratchA,
        tiny_slot,
        TexRole::LevelOutput,
        TexRole::ScratchB,
        TexRole::ScratchC,
        24.0,
        24.0,
        EdgeMode::Transparent,
        sizes,
        &mut staging,
        &mut passes,
    );
    assert_eq!(passes.len(), 2);
    assert!(passes.iter().all(|p| p.kind == FilterPassKind::Blur));
    assert_eq!(passes[0].src0, TexRole::ScratchA);
    assert_eq!(passes[0].dst, TexRole::ScratchB);
    assert_eq!(passes[1].src0, TexRole::ScratchB);
    assert_eq!(passes[1].dst, TexRole::LevelOutput);
}

#[test]
fn precomputed_gaussian_weights_are_normalized_and_monotonic() {
    for (sigma, radius) in [(0.5_f32, 2), (2.5, 8), (6.0, 18), (12.0, 36), (16.0, 48)] {
        let weights = compute_gaussian_weights(sigma, radius);
        let mut sum = f64::from(weights[0]);
        for k in 1..=(radius as usize) {
            assert!(
                weights[k] > 0.0 && weights[k] <= weights[k - 1] + 1e-7,
                "weights must decrease monotonically at k={k} for sigma={sigma}"
            );
            sum += 2.0 * f64::from(weights[k]);
        }
        assert!(
            (sum - 1.0).abs() < 1e-5,
            "symmetric Gaussian kernel sum must equal 1.0, got {sum} for sigma={sigma}, radius={radius}"
        );
        for &tail in &weights[(radius as usize + 1)..] {
            assert_eq!(tail, 0.0, "unused tail weight slots must stay zero");
        }
    }
}

#[test]
fn coalesce_independent_slot_passes_groups_by_dst_and_preserves_per_slot_fifo() {
    let mk = |src0: TexRole, dst: TexRole, off: u32| ScheduledPass {
        kind: FilterPassKind::Blur,
        src0,
        src1: None,
        dst,
        uniform_offset: off,
    };
    // 4 independent blurred slots: each has ScratchA->ScratchB followed by ScratchB->LevelOutput.
    let queues: Vec<Vec<ScheduledPass>> = (0..4_u32)
        .map(|i| {
            vec![
                mk(TexRole::ScratchA, TexRole::ScratchB, i * 2),
                mk(TexRole::ScratchB, TexRole::LevelOutput, i * 2 + 1),
            ]
        })
        .collect();
    let merged = coalesce_independent_slot_passes(&queues);
    assert_eq!(merged.len(), 8);
    // All 4 ScratchB passes collapse into run 0, then all 4 LevelOutput passes into run 1.
    assert!(merged[..4].iter().all(|p| p.dst == TexRole::ScratchB));
    assert!(merged[4..].iter().all(|p| p.dst == TexRole::LevelOutput));
    // Verify per-slot FIFO order strictly preserved: (i*2) precedes (i*2+1).
    for i in 0..4_u32 {
        let p0 = merged
            .iter()
            .position(|p| p.uniform_offset == i * 2)
            .unwrap();
        let p1 = merged
            .iter()
            .position(|p| p.uniform_offset == i * 2 + 1)
            .unwrap();
        assert!(p0 < p1, "slot {i} pass order violated");
    }
}
