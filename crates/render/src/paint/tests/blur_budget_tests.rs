use super::*;

fn worst_case_req(
    src_dev: f32,
    scene_dim: u32,
    scale: f32,
    sigma: f32,
    grows_with_blur: bool,
) -> f32 {
    let pad = ((3.0 * sigma * scale).ceil() as u32).next_multiple_of(4) as f32;
    let drawn_src = if grows_with_blur {
        src_dev + (6.0 * sigma + 8.0) * scale
    } else {
        src_dev
    };
    let layer_bbox_by_src = drawn_src.ceil() + 8.0;
    let layer_bbox_by_scene = scene_dim.next_multiple_of(4) as f32 + 2.0 * pad;
    layer_bbox_by_src.min(layer_bbox_by_scene) + 2.0 * pad + 12.0
}

#[test]
fn clamp_filter_blur_sigma_never_exceeds_exact_vello_intermediate_texture_budget() {
    let cases = [
        // (max_w, max_h, scene_w, scene_h, coeffs, win_scale, rect_w, rect_h, grows, req_sigma)
        (
            4096,
            4096,
            800,
            600,
            [1.0, 0.0, 0.0, 1.0],
            1.0,
            100.0,
            60.0,
            false,
            1000.0,
        ),
        (
            4096,
            4096,
            800,
            600,
            [1.0, 0.0, 0.0, 1.0],
            1.0,
            100.0,
            60.0,
            true,
            1000.0,
        ),
        (
            4096,
            4096,
            4096,
            600,
            [1.0, 0.0, 0.0, 1.0],
            1.0,
            4050.0,
            60.0,
            false,
            1.0,
        ),
        (
            4096,
            4096,
            800,
            600,
            [0.707, 0.707, -0.707, 0.707],
            1.5,
            400.0,
            200.0,
            true,
            500.0,
        ),
        (
            5120,
            4096,
            5120,
            600,
            [1.0, 0.0, 0.0, 1.0],
            1.0,
            4800.0,
            100.0,
            false,
            500.0,
        ),
        (
            4096,
            4096,
            800,
            600,
            [1.0, 0.0, 0.0, 1.0],
            1.0,
            9000.0,
            9000.0,
            true,
            500.0,
        ),
    ];
    for (mw, mh, sw, sh, coeffs, ws, rw, rh, grows, req) in cases {
        let ctx = FilterBlurCtx {
            max_filter_w: mw,
            max_filter_h: mh,
            scene_w: sw,
            scene_h: sh,
            transform_coeffs: coeffs,
            window_scale: ws,
        };
        let rect = KurboRect::new(0.0, 0.0, rw, rh);
        let s = clamp_filter_blur_sigma(ctx, req, rect, grows);
        assert!(s.is_finite() && s >= 0.0 && s <= req);
        if s > 0.0 {
            let [a, b, c, d] = coeffs;
            let src_w = (rw as f32 * a.abs() + rh as f32 * c.abs()) * ws;
            let src_h = (rw as f32 * b.abs() + rh as f32 * d.abs()) * ws;
            let sx = (a.abs() + c.abs()) * ws;
            let sy = (b.abs() + d.abs()) * ws;
            assert!(
                worst_case_req(src_w, sw, sx, s, grows) <= mw as f32 + 1e-3,
                "width overflow for s={s}"
            );
            assert!(
                worst_case_req(src_h, sh, sy, s, grows) <= mh as f32 + 1e-3,
                "height overflow for s={s}"
            );
        }
    }
    // Small 1px blur on a 4050px box inside a 4096px scene fits without being dropped!
    let near_edge = clamp_filter_blur_sigma(
        FilterBlurCtx {
            max_filter_w: 4096,
            max_filter_h: 4096,
            scene_w: 4096,
            scene_h: 600,
            transform_coeffs: [1.0, 0.0, 0.0, 1.0],
            window_scale: 1.0,
        },
        1.0,
        KurboRect::new(0.0, 0.0, 4050.0, 60.0),
        false,
    );
    assert!(
        (near_edge - 1.0).abs() < 1e-6,
        "expected 1.0, got {near_edge}"
    );

    // 4096px full-width box with +512px filter headroom preserves blur sigma cleanly.
    let full_4k_ctx = FilterBlurCtx {
        max_filter_w: 4608,
        max_filter_h: 4096,
        scene_w: 4096,
        scene_h: 64,
        transform_coeffs: [1.0, 0.0, 0.0, 1.0],
        window_scale: 1.0,
    };
    assert!(!full_4k_ctx.is_degenerate());
    let full_4k_sigma = clamp_filter_blur_sigma(
        full_4k_ctx,
        6.0,
        KurboRect::new(0.0, 0.0, 4096.0, 24.0),
        false,
    );
    assert!(
        (full_4k_sigma - 6.0).abs() < 1e-6,
        "expected full 6.0 sigma on 4096px box with 512px headroom, got {full_4k_sigma}"
    );

    // Budget-exhausted 4096px target on 4096px GPU limit clamps sigma to 0.0 while remaining non-degenerate
    // (triggering the sharp unblurred shadow fallback instead of silently dropping the shadow).
    let exhausted_ctx = FilterBlurCtx {
        max_filter_w: 4096,
        max_filter_h: 4096,
        scene_w: 4096,
        scene_h: 64,
        transform_coeffs: [1.0, 0.0, 0.0, 1.0],
        window_scale: 1.0,
    };
    assert!(!exhausted_ctx.is_degenerate());
    assert_eq!(
        clamp_filter_blur_sigma(
            exhausted_ctx,
            6.0,
            KurboRect::new(0.0, 0.0, 4096.0, 24.0),
            false
        ),
        0.0
    );

    // Singular zero-scale transform returns 0.0 and is flagged degenerate.
    let singular_ctx = FilterBlurCtx {
        max_filter_w: 4096,
        max_filter_h: 4096,
        scene_w: 800,
        scene_h: 600,
        transform_coeffs: [0.0, 0.0, 0.0, 0.0],
        window_scale: 1.0,
    };
    assert!(singular_ctx.is_degenerate());
    let singular = clamp_filter_blur_sigma(
        singular_ctx,
        10.0,
        KurboRect::new(0.0, 0.0, 100.0, 60.0),
        false,
    );
    assert_eq!(singular, 0.0);
}

#[test]
fn local_visible_clip_preserves_small_invertible_scale_and_rejects_singular() {
    let clip_rect = Rect::new(0.0, 0.0, 800.0, 600.0);
    let clip = local_visible_clip_from_components([0.0005, 0.0, 0.0, 0.0005, 0.0, 0.0], clip_rect)
        .expect("scale(0.0005) has det=2.5e-7 > 0 and must invert");
    assert!((clip.width() - 1_600_000.0).abs() < 1.0);
    assert!((clip.height() - 1_200_000.0).abs() < 1.0);

    assert!(
        local_visible_clip_from_components([0.0, 0.0, 0.0, 1.0, 0.0, 0.0], clip_rect).is_none()
    );
}
