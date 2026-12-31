//! 无 GPU 依赖的 [`InfiniteCanvasScene`] 与 [`SpatialChunkGrid`] 确定性 IEEE-754 边界对拍单测。

use super::{InfiniteCanvasCamera, InfiniteCanvasNode, InfiniteCanvasScene, SpatialChunkGrid};

fn node(id: u64, x: f32, y: f32, w: f32, h: f32, r: f32, z: u32) -> InfiniteCanvasNode {
    InfiniteCanvasNode {
        id,
        x,
        y,
        width: w,
        height: h,
        corner_radius: r,
        color: [255, 255, 255, 255],
        z_rank: z,
        enabled: true,
    }
}

fn cam(origin_x: f32, origin_y: f32, zoom: f32, dpr: f32, min_px: f32) -> InfiniteCanvasCamera {
    InfiniteCanvasCamera {
        origin_x,
        origin_y,
        zoom,
        dpr,
        viewport_phys_width: 2_000,
        viewport_phys_height: 400,
        min_size_phys_px: min_px,
    }
}

#[test]
fn screen_to_world_returns_nan_for_invalid_scale_and_preserves_tiny_positive_scale() {
    let invalid = [
        cam(10.0, 20.0, 0.0, 1.0, 0.0),
        cam(10.0, 20.0, -1.0, 1.0, 0.0),
        cam(10.0, 20.0, f32::NAN, 1.0, 0.0),
        cam(10.0, 20.0, f32::INFINITY, 1.0, 0.0),
        cam(10.0, 20.0, 1.0e-30, 1.0e-30, 0.0),
    ];
    for c in invalid {
        let (wx, wy) = c.screen_to_world(5.0, 5.0);
        assert!(
            wx.is_nan() && wy.is_nan(),
            "expected NaN for invalid scale camera {c:?}, got ({wx}, {wy})"
        );
    }

    let tiny = cam(0.0, 0.0, 1.0e-14, 1.0, 0.0);
    let (wx, wy) = tiny.screen_to_world(5.0, 2.0);
    assert_eq!(wx, 5.0 / 1.0e-14);
    assert_eq!(wy, 2.0 / 1.0e-14);
}

#[test]
fn hit_test_parity_for_ultra_small_scales_below_1e_12() {
    let cases = [
        (512.0, 1.0e7, 5000.0, 0.0, 1.0e-13, 1.0e-6, Some(1)),
        (512.0, 1.0e7, 5000.0, 0.0, 1.0e-13, 5.0e-6, None),
        (512.0, 5.0e14, 5.0e12, 0.0, 1.0e-14, 5.02, Some(1)),
        (512.0, 5.0e14, 5.0e12, 0.0, 1.0e-14, 50.0, None),
        // `w_phys` 低于 `x0` 的半 ULP 使 `x1 == x0` 时，Oracle 与分块索引一致返回 `None`
        (512.0, 5.0e14, 5000.0, 0.0, 1.0e-14, 5.0, None),
        (512.0, 1.0e15, 1.0e15, 0.0, 1.0e-15, 1.5, Some(1)),
        (512.0, 1.0e15, 1.0e15, 0.0, 1.0e-15, 0.5, None),
    ];
    for (chunk_size, nx, nw, ox, zoom, px_x, expected) in cases {
        let scene =
            InfiniteCanvasScene::from_nodes(vec![node(1, nx, 0.0, nw, 5000.0, 0.0, 0)], chunk_size);
        let c = cam(ox, 0.0, zoom, 1.0, 0.0);
        let oracle = scene.hit_test_oracle(&c, px_x, 0.0);
        let grid = scene.hit_test_screen(&c, px_x, 0.0);
        assert_eq!(
            oracle, expected,
            "oracle mismatch for tiny scale zoom={zoom}, nx={nx}, px_x={px_x}"
        );
        assert_eq!(
            grid, expected,
            "grid mismatch for tiny scale zoom={zoom}, nx={nx}, px_x={px_x}"
        );
    }
}

#[test]
fn hit_test_parity_for_subnormal_scale_underflow() {
    let sub_scale = f32::from_bits(1);
    let scene =
        InfiniteCanvasScene::from_nodes(vec![node(42, 1000.0, 0.0, 500.0, 500.0, 0.0, 0)], 1000.0);
    let c = cam(999.9, 0.0, sub_scale, 1.0, 0.0);
    assert_eq!(scene.hit_test_oracle(&c, 0.0, 0.0), Some(42));
    assert_eq!(scene.hit_test_screen(&c, 0.0, 0.0), Some(42));
    assert_eq!(scene.hit_test_oracle(&c, 1.0, 0.0), None);
    assert_eq!(scene.hit_test_screen(&c, 1.0, 0.0), None);
}

#[test]
fn spatial_chunk_grid_rejects_i32_max_as_f32_saturation_into_oversized() {
    let chunk_size = 512.0_f32;
    let boundary_x = (i32::MAX as f32) * chunk_size;
    let n = node(99, boundary_x, 0.0, 64.0, 64.0, 0.0, 0);
    let grid = SpatialChunkGrid::build(&[n], chunk_size);
    assert_eq!(grid.oversized_nodes(), &[0]);
    assert_eq!(grid.chunk_count(), 0);
    assert!(grid.candidates_at_world(boundary_x, 0.0).is_empty());

    let scene = InfiniteCanvasScene::from_nodes(vec![n], chunk_size);
    let c = cam(boundary_x, 0.0, 1.0, 1.0, 0.0);
    assert_eq!(scene.hit_test_oracle(&c, 10.0, 10.0), Some(99));
    assert_eq!(scene.hit_test_screen(&c, 10.0, 10.0), Some(99));
}

#[test]
fn hit_test_parity_for_chunk_boundaries_large_coords_nan_and_overflow() {
    for (chunk_size, node_x, origin_x, zoom) in [
        (256.0_f32, 256.0_f32, 10.0_f32, 0.33_f32),
        (512.0_f32, 512.0_f32, 0.1_f32, 2.21_f32),
    ] {
        let scene = InfiniteCanvasScene::from_nodes(
            vec![node(77, node_x, 0.0, 100.0, 100.0, 0.0, 0)],
            chunk_size,
        );
        let c = cam(origin_x, 0.0, zoom, 1.0, 1.0);
        let px_x = (node_x - origin_x) * zoom;
        assert_eq!(scene.hit_test_oracle(&c, px_x, 5.0), Some(77));
        assert_eq!(scene.hit_test_screen(&c, px_x, 5.0), Some(77));
    }

    for (chunk_size, nx, nw, ox, zoom, px_x, expected) in [
        (
            512.0_f32,
            1.0e9_f32,
            128.0_f32,
            1.0e9_f32,
            1.0_f32,
            50.0_f32,
            Some(88),
        ),
        (
            64.0_f32,
            150_000_000.0_f32,
            64.0_f32,
            150_000_000.0_f32,
            1.0_f32,
            16.0_f32,
            Some(88),
        ),
        (
            256.0_f32,
            100.0_f32,
            100.0_f32,
            -600_000_000.0_f32,
            1.0e-6_f32,
            600.0001_f32,
            None,
        ),
        (
            256.0_f32,
            0.0_f32,
            100.0_f32,
            0.0_f32,
            1.0_f32,
            f32::NAN,
            None,
        ),
        (
            256.0_f32,
            0.0_f32,
            100.0_f32,
            0.0_f32,
            1.0_f32,
            f32::INFINITY,
            None,
        ),
        (
            256.0_f32, 0.0_f32, 100.0_f32, 0.0_f32, 1.0_f32, -1.0_f32, None,
        ),
        (
            256.0_f32,
            0.0_f32,
            100.0_f32,
            0.0_f32,
            1.0_f32,
            2_000.0_f32,
            None,
        ),
    ] {
        let scene =
            InfiniteCanvasScene::from_nodes(vec![node(88, nx, 0.0, nw, 100.0, 0.0, 0)], chunk_size);
        let c = cam(ox, 0.0, zoom, 1.0, 1.0);
        assert_eq!(scene.hit_test_oracle(&c, px_x, 5.0), expected);
        assert_eq!(scene.hit_test_screen(&c, px_x, 5.0), expected);
    }

    let overflow_scene =
        InfiniteCanvasScene::from_nodes(vec![node(55, -2.0e10, 0.0, 1.0e10, 100.0, 0.0, 0)], 512.0);
    let huge_scale_cam = cam(0.0, 0.0, 1.0e30, 1.0, 0.0);
    assert_eq!(
        overflow_scene.hit_test_oracle(&huge_scale_cam, 10.0, 10.0),
        None
    );
    assert_eq!(
        overflow_scene.hit_test_screen(&huge_scale_cam, 10.0, 10.0),
        None
    );
}

#[test]
fn hit_test_rounded_spandrel_z_order_and_culling_semantics() {
    let mut disabled = node(10, 0.0, 0.0, 100.0, 100.0, 0.0, 100);
    disabled.enabled = false;
    let mut zero_alpha = node(11, 0.0, 0.0, 100.0, 100.0, 0.0, 99);
    zero_alpha.color[3] = 0;

    let scene = InfiniteCanvasScene::from_nodes(
        vec![
            node(1, 0.0, 0.0, 100.0, 100.0, 0.0, 1),
            node(2, 0.0, 0.0, 100.0, 100.0, 40.0, 2),
            node(3, 200.0, 0.0, 40.0, 40.0, 0.0, 5),
            node(4, 200.0, 0.0, 40.0, 40.0, 0.0, 5),
            node(5, 300.0, 0.0, 2.0, 2.0, 0.0, 10),
            disabled,
            zero_alpha,
        ],
        64.0,
    );
    let c = cam(0.0, 0.0, 1.0, 1.0, 4.0);

    assert_eq!(scene.hit_test_oracle(&c, 2.0, 2.0), Some(1));
    assert_eq!(scene.hit_test_screen(&c, 2.0, 2.0), Some(1));
    assert_eq!(scene.hit_test_oracle(&c, 50.0, 50.0), Some(2));
    assert_eq!(scene.hit_test_screen(&c, 50.0, 50.0), Some(2));
    assert_eq!(scene.hit_test_oracle(&c, 210.0, 10.0), Some(4));
    assert_eq!(scene.hit_test_screen(&c, 210.0, 10.0), Some(4));
    assert_eq!(scene.hit_test_oracle(&c, 301.0, 1.0), None);
    assert_eq!(scene.hit_test_screen(&c, 301.0, 1.0), None);
}
