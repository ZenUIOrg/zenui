//! Stage 4A-2 边界回归子套件（从 `stage4a2_extended_analytic_geometry.rs` 拆分以守住单文件 1,500 行预算）：
//! 覆盖叠角外框包含、旋转/镜像叠角回退、大单角仿射扫描轴、单调高阶超椭圆、`se_eval_unit` 精度对齐、
//! 窄内孔统一 `dashed` 超椭圆角环满覆与零跨孔渗色、`SharpOffset` `ClipChain` 扫描轴及占位 `<image>` 叠角回退。

use super::*;

#[test]
fn stage4a2_clamped_bevel_outer_containment_affine_large_corner_and_monotone_superellipse() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // 1. Overlap-clamped `bevel` dashed border + `padding-box` background (`100x200` TL=100/200,
    //    `200x40` BL=200/40, explicit `box-sizing: border-box`): post-inset `clamp_overlap` must
    //    NEVER leak border or bg ink outside the element's outer bevel boundary.
    let mut app_bevel = Runtime::new();
    app_bevel
        .mount(|| {
            view! {
                <view style="width: 340px; height: 220px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 200px; box-sizing: border-box; border: 10px dashed #000000; border-radius: 100px 0px 0px 0px / 200px 0px 0px 0px; corner-shape: bevel; background-color: #ff0000; background-clip: padding-box" />
                    <view style="position: absolute; left: 125px; top: 10px; width: 200px; height: 40px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 0px 0px 0px 200px / 0px 0px 0px 40px; corner-shape: bevel" />
                </view>
            }
        })
        .expect("mount bevel clamp");
    let snap_b = app_bevel.presentation().expect("snap bevel");
    let mut c_b = SceneCache::new();
    let sc_b = Scene::build_cached(
        &snap_b,
        Viewport::new(340.0, 220.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_b,
    )
    .expect("sc bevel");
    let (rgba_b, rb) = render_rgba_with_stats(&ctx, &sc_b, 340, 220);
    // Card 1 (`[10..110, 10..210]`): outer bevel line `(x-10)/100 + (y-10)/200 = 1`.
    // Every pixel strictly outside (`sum < 0.96`) must remain pure white.
    for &(dx, dy) in &[(50u16, 92u16), (10, 174), (85, 12), (25, 140)] {
        assert_eq!(
            px_rgba(&rgba_b, 340, 10 + dx, 10 + dy),
            [255, 255, 255, 255],
            "overlap-clamped bevel dashed/padding-box leaked outside outer curve at local ({dx},{dy})"
        );
    }
    // Card 2 (`[125..325, 10..50]`): BL bevel line `y_rel = x_rel / 5`; `(100, 23)` is 3.3 px outside outer.
    assert_eq!(
        px_rgba(&rgba_b, 340, 125 + 100, 10 + 23),
        [255, 255, 255, 255],
        "overlap-clamped BL bevel dashed border leaked outside outer curve at local (100,23)"
    );
    drop(rb);

    // 2. Overlap-clamped rotated border (`100x30` border-box, `border-radius: 20px 20px 0 0`,
    //    `border-bottom: 16px solid #ff0000`, `rotate(25deg)`): `ih = 14 < 20` triggers overlap clamp,
    //    so `sdf_quad_affine` must roll back atomically to Tier-1 (`fill_border_ring` with outer clip)
    //    and match the exact 16x16 supersampled analytical oracle (zero border erasure on the seam).
    let mut app_rot = Runtime::new();
    app_rot
        .mount(|| {
            view! {
                <view style="width: 180px; height: 140px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 40px; top: 55px; width: 100px; height: 30px; box-sizing: border-box; border-radius: 20px 20px 0px 0px; border-bottom: 16px solid #ff0000; transform: rotate(25deg)" />
                </view>
            }
        })
        .expect("mount rot");
    let snap_rot = app_rot.presentation().expect("snap rot");
    let mut c_rot = SceneCache::new();
    let sc_rot = Scene::build_cached(
        &snap_rot,
        Viewport::new(180.0, 140.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_rot,
    )
    .expect("sc rot");
    let (rgba_rot, r_rot) = render_rgba_with_stats(&ctx, &sc_rot, 180, 140);
    assert!(
        r_rot.last_sparse_strip_count() > 0,
        "overlap-clamped rotated border must roll back atomically from sdf_quad_affine to Tier-1"
    );
    let ang = -25.0_f64.to_radians();
    let (sin_a, cos_a) = ang.sin_cos();
    let in_rrect_top = |lx: f64, ly: f64, w: f64, h: f64, r: f64| -> bool {
        if lx < 0.0 || lx > w || ly < 0.0 || ly > h {
            return false;
        }
        if lx < r && ly < r {
            let dx = r - lx;
            let dy = r - ly;
            return dx * dx + dy * dy <= r * r;
        }
        if lx > w - r && ly < r {
            let dx = lx - (w - r);
            let dy = r - ly;
            return dx * dx + dy * dy <= r * r;
        }
        true
    };
    let mut interior_seam_pixels = 0usize;
    let mut corner_seam_pixels = 0usize;
    let mut max_interior_seam_err = 0i32;
    let mut max_corner_seam_err = 0i32;
    for y in 20..120u16 {
        for x in 20..160u16 {
            let mut n_inner = 0u32;
            let mut n_red = 0u32;
            for sy in 0..16u32 {
                let py = f64::from(y) + (f64::from(sy) + 0.5) / 16.0 - 70.0;
                for sx in 0..16u32 {
                    let px = f64::from(x) + (f64::from(sx) + 0.5) / 16.0 - 90.0;
                    let lx = px * cos_a - py * sin_a + 50.0;
                    let ly = px * sin_a + py * cos_a + 15.0;
                    let in_o = in_rrect_top(lx, ly, 100.0, 30.0, 20.0);
                    let in_i = in_rrect_top(lx, ly, 100.0, 14.0, 14.0);
                    if in_o && in_i {
                        n_inner += 1;
                    } else if in_o {
                        n_red += 1;
                    }
                }
            }
            let got = px_rgba(&rgba_rot, 180, x, y);
            if n_red == 0 && n_inner == 0 {
                // Strictly outside outer: verify zero border protrusion (only allow 1px AA halo).
                let px_c = f64::from(x) + 0.5 - 90.0;
                let py_c = f64::from(y) + 0.5 - 70.0;
                let lx_c = px_c * cos_a - py_c * sin_a + 50.0;
                let ly_c = px_c * sin_a + py_c * cos_a + 15.0;
                if lx_c < -1.5 || lx_c > 101.5 || ly_c < -1.5 || ly_c > 31.5 {
                    assert_eq!(got, [255, 255, 255, 255]);
                }
            } else if n_red > 0 && n_inner > 0 && n_red + n_inner == 256 {
                interior_seam_pixels += 1;
                let exp_gb = ((1.0 - f64::from(n_red) / 256.0) * 255.0).round() as i32;
                max_interior_seam_err =
                    max_interior_seam_err.max((i32::from(got[1]) - exp_gb).abs());
            } else if n_red > 0 && n_inner > 0 {
                // Corner seam pixel straddling both `outer` arc and `y_local = 14`:
                // verify Tier-1 rollback preserves border coverage without erasure or overshoot.
                corner_seam_pixels += 1;
                let cov_outer = f64::from(n_red + n_inner) / 256.0;
                let cov_ring = f64::from(n_red) / 256.0;
                let got_cov = 1.0 - f64::from(got[1]) / 255.0;
                if cov_outer > 0.5
                    && cov_ring > 0.15
                    && (got_cov < cov_ring * 0.65 || got_cov > cov_ring + 0.15)
                {
                    max_corner_seam_err = max_corner_seam_err
                        .max(((got_cov - cov_ring).abs() * 255.0).round() as i32);
                }
            }
        }
    }
    assert!(
        interior_seam_pixels >= 40 && corner_seam_pixels >= 2,
        "expected >= 40 interior and >= 2 corner rotated seam pixels, got {interior_seam_pixels}/{corner_seam_pixels}"
    );
    assert!(
        max_interior_seam_err <= 2,
        "overlap-clamped rotated border interior seam exceeded 2 LSB (err={max_interior_seam_err})"
    );
    assert_eq!(
        max_corner_seam_err, 0,
        "overlap-clamped rotated border corner seam erased or overshot border ink (err={max_corner_seam_err})"
    );
    drop(r_rot);

    // 2b. Axis-flipped `scale(-1, 1)` overlap-clamped border (`100x30`, `border-radius: 20px 20px 0 0`,
    //     `border-bottom: 15.5px solid #ff0000`): must roll back to Tier-1 so screen `(95, 14)` stays red.
    let mut app_flip_clamp = Runtime::new();
    app_flip_clamp
        .mount(|| {
            view! {
                <view style="width: 100px; height: 30px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 100px; height: 30px; box-sizing: border-box; border-radius: 20px 20px 0px 0px; border-bottom: 15.5px solid #ff0000; transform: scale(-1, 1)" />
                </view>
            }
        })
        .expect("mount flip clamp");
    let snap_fc = app_flip_clamp.presentation().expect("snap fc");
    let mut c_fc = SceneCache::new();
    let sc_fc = Scene::build_cached(
        &snap_fc,
        Viewport::new(100.0, 30.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_fc,
    )
    .expect("sc fc");
    let (rgba_fc, r_fc) = render_rgba_with_stats(&ctx, &sc_fc, 100, 30);
    assert!(
        r_fc.last_sparse_strip_count() > 0,
        "scale(-1, 1) overlap-clamped border must roll back atomically to Tier-1"
    );
    let px_seam = px_rgba(&rgba_fc, 100, 95, 14);
    assert!(
        px_seam[0] == 255 && px_seam[1] <= 150,
        "scale(-1, 1) overlap-clamped border erased ink at screen (95,14): got {px_seam:?}"
    );
    drop(r_fc);

    // 3. Single large corner (`rx = 180 > W/2 = 100`, `ry = 100`, surviving `clamp_overlap(200, 100)`
    //    unmodified!) on affine `scale(-1, 1)` `squircle` card: must stay on Tier-0
    //    (`last_sparse_strip_count() == 0`), exercise genuine AA curve pixels (`partial_aa_pixels >= 20`),
    //    and match the horizontally mirrored unflipped Tier-0 card within `<= 1 LSB`.
    let mut app_flip = Runtime::new();
    app_flip
        .mount(|| {
            view! {
                <view style="width: 200px; height: 100px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 100px; border-radius: 180px 0px 0px 0px / 100px 0px 0px 0px; corner-shape: squircle; background-color: #000000; transform: scale(-1, 1)" />
                </view>
            }
        })
        .expect("mount flip");
    let mut app_unflip = Runtime::new();
    app_unflip
        .mount(|| {
            view! {
                <view style="width: 200px; height: 100px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 100px; border-radius: 180px 0px 0px 0px / 100px 0px 0px 0px; corner-shape: squircle; background-color: #000000" />
                </view>
            }
        })
        .expect("mount unflip");
    let snap_fl = app_flip.presentation().expect("snap fl");
    let snap_uf = app_unflip.presentation().expect("snap uf");
    let mut c_fl = SceneCache::new();
    let mut c_uf = SceneCache::new();
    let sc_fl = Scene::build_cached(
        &snap_fl,
        Viewport::new(200.0, 100.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_fl,
    )
    .expect("sc fl");
    let sc_uf = Scene::build_cached(
        &snap_uf,
        Viewport::new(200.0, 100.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_uf,
    )
    .expect("sc uf");
    let (rgba_fl, r_fl) = render_rgba_with_stats(&ctx, &sc_fl, 200, 100);
    let (rgba_uf, r_uf) = render_rgba_with_stats(&ctx, &sc_uf, 200, 100);
    assert_eq!(r_fl.last_sparse_strip_count(), 0);
    assert_eq!(r_uf.last_sparse_strip_count(), 0);
    let mut max_flip_diff = 0i32;
    let mut partial_aa_pixels = 0usize;
    for y in 0..20u16 {
        for lx in 60..180u16 {
            let sx = 199 - lx;
            let pf = px_rgba(&rgba_fl, 200, sx, y);
            let pu = px_rgba(&rgba_uf, 200, lx, y);
            if pu[0] > 5 && pu[0] < 250 {
                partial_aa_pixels += 1;
            }
            for ch in 0..4 {
                max_flip_diff = max_flip_diff.max((i32::from(pf[ch]) - i32::from(pu[ch])).abs());
            }
        }
    }
    assert!(
        partial_aa_pixels >= 20,
        "expected >= 20 curved AA pixels in local x=60..180 (r=180 > W/2), got {partial_aa_pixels}"
    );
    assert!(
        max_flip_diff <= 1,
        "affine single large corner (`rx = 180 > W/2`) scan-axis diverged from unflipped ref (max_diff={max_flip_diff})"
    );
    drop((r_fl, r_uf));

    // 4. High-exponent `superellipse(6)` (`p = 64`, Tier-1): must have ZERO out-of-box bulge
    //    outside `[20..220, 20..220]`.
    let mut app_se6 = Runtime::new();
    app_se6
        .mount(|| {
            view! {
                <view style="width: 240px; height: 240px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 20px; top: 20px; width: 200px; height: 200px; border-radius: 100px; corner-shape: superellipse(6); background-color: #ff0000" />
                </view>
            }
        })
        .expect("mount se6");
    let snap_se6 = app_se6.presentation().expect("snap se6");
    let mut c_se6 = SceneCache::new();
    let sc_se6 = Scene::build_cached(
        &snap_se6,
        Viewport::new(240.0, 240.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_se6,
    )
    .expect("sc se6");
    let (rgba_se6, r_se6) = render_rgba_with_stats(&ctx, &sc_se6, 240, 240);
    for x in 20..220u16 {
        assert_eq!(px_rgba(&rgba_se6, 240, x, 19), [255, 255, 255, 255]);
        assert_eq!(px_rgba(&rgba_se6, 240, x, 220), [255, 255, 255, 255]);
    }
    for y in 20..220u16 {
        assert_eq!(px_rgba(&rgba_se6, 240, 19, y), [255, 255, 255, 255]);
        assert_eq!(px_rgba(&rgba_se6, 240, 220, y), [255, 255, 255, 255]);
    }
    drop(r_se6);

    // 5. `se_eval_unit` `< 1e-4` snap alignment: `superellipse(0.9993)` (`p = 1.99903`, `r = 4096`)
    //    must NOT falsely snap to `p = 2` and drop active `ClipChain` clipping at `(30, 30)`
    //    (analytic coverage ≈ 0.563 -> gray ≈ 111.5).
    let mut app_snap = Runtime::new();
    app_snap
        .mount(|| {
            view! {
                <view style="width: 64px; height: 64px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: -1350px; top: -1000px; width: 8192px; height: 8192px; overflow: hidden; border-radius: 4096px; corner-shape: superellipse(0.9993)">
                        <view style="width: 8192px; height: 8192px; background-color: #000000" />
                    </view>
                </view>
            }
        })
        .expect("mount snap");
    let snap_sn = app_snap.presentation().expect("snap sn");
    let mut c_sn = SceneCache::new();
    let sc_sn = Scene::build_cached(
        &snap_sn,
        Viewport::new(64.0, 64.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_sn,
    )
    .expect("sc sn");
    let (rgba_sn, r_sn) = render_rgba_with_stats(&ctx, &sc_sn, 64, 64);
    assert_eq!(r_sn.last_sparse_strip_count(), 0);
    let px_sn = px_rgba(&rgba_sn, 64, 30, 30);
    assert!(
        (108..=116).contains(&px_sn[0]),
        "superellipse(0.9993) r=4096 ClipChain pixel (30,30) expected ~112 gray, got {px_sn:?}"
    );
    drop(r_sn);

    // 6. Uniform dashed `squircle` & `square` corner coverage + zero cross-hole bleed + zero seam overdraw:
    //    - Card 1 (`180x41`, `border: 20px dashed black`, `r=20`, `squircle`):
    //      straight edges stay at `w=20` so bottom dash gap `(150, 21)` stays pure white,
    //      AND TL corner supplement covers diagonal pixel `(3, 3)` (`<= 24`, ~93% squircle coverage) & `(4, 4)` black.
    //    - Card 2 (`180x42`, `r=10`, `square`, `scale(-1, 1)`): zero bleed across 2px hole at `(20, 77)` (mirror of `x_local=160`: top `s=150` ON, bottom `s=192` OFF).
    //    - Card 3 (`180x180`, `border: 20px dashed black`, `r=20`, `squircle`):
    //      BR diagonal pixel `(176, 176)` (~93% ring coverage) must be dark (`<= 32`), not white.
    //    - Card 4 (`180x41`, `border: 20px dashed rgba(0, 0, 0, 0.5)`, `r=20`, `squircle`):
    //      seam across `(18..=21, 10)` must stay single-blended (`120..=136`, zero double-blending).
    let mut app_narrow_dash = Runtime::new();
    app_narrow_dash
        .mount(|| {
            view! {
                <view style="width: 400px; height: 220px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 180px; height: 41px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px; corner-shape: squircle" />
                    <view style="position: absolute; left: 0px; top: 55px; width: 180px; height: 42px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 10px; corner-shape: square; transform: scale(-1, 1)" />
                    <view style="position: absolute; left: 200px; top: 0px; width: 180px; height: 180px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px; corner-shape: squircle" />
                    <view style="position: absolute; left: 0px; top: 120px; width: 180px; height: 41px; box-sizing: border-box; border: 20px dashed rgba(0, 0, 0, 0.5); border-radius: 20px; corner-shape: squircle" />
                </view>
            }
        })
        .expect("mount narrow dash");
    let snap_dash = app_narrow_dash.presentation().expect("snap dash");
    let mut cache_dash = SceneCache::new();
    let sc_dash = Scene::build_cached(
        &snap_dash,
        Viewport::new(400.0, 220.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut cache_dash,
    )
    .expect("sc dash");
    let (rgba_dash, r_dash) = render_rgba_with_stats(&ctx, &sc_dash, 400, 220);
    assert_eq!(
        px_rgba(&rgba_dash, 400, 150, 21),
        [255, 255, 255, 255],
        "uniform dashed squircle bled across 1px hole into bottom dash gap at (150,21)"
    );
    // Outer squircle cuts across `[3,4]²` at `(3.182, 3.182)` -> exact ring coverage ≈ 93% (gray ≈ 18);
    // without corner widening, `(3, 3)` rendered pure white `[255, 255, 255, 255]`.
    let px_tl_diag = px_rgba(&rgba_dash, 400, 3, 3);
    assert!(
        px_tl_diag[0] <= 24,
        "uniform dashed squircle TL diagonal (3,3) lost border ink: got {px_tl_diag:?}"
    );
    assert_eq!(
        px_rgba(&rgba_dash, 400, 4, 4),
        [0, 0, 0, 255],
        "uniform dashed squircle TL interior (4,4) must be solid black"
    );
    // Card 2 (`180x42`, `w=20`, `r=10`, `corner-shape: square`, `scale(-1, 1)`):
    // `square` 内缩归零，真实中线 `160x22` 上 `x_local = 160`（屏幕 `x = 20`）处顶边 `s = 150` 为实墨、
    // 底边 `s = 192` 为间隙；隔 `2px` 内孔严禁渗色，而 `x_local = 151`（屏幕 `x = 29`）处底边 `s = 201` 为实墨。
    assert_eq!(
        px_rgba(&rgba_dash, 400, 20, 55 + 10),
        [0, 0, 0, 255],
        "uniform dashed square top border at (20, 65) (s=150) must be solid black"
    );
    assert_eq!(
        px_rgba(&rgba_dash, 400, 20, 55 + 22),
        [255, 255, 255, 255],
        "uniform dashed square bled across 2px hole into bottom dash gap at (20, 77) (s=192)"
    );
    assert_eq!(
        px_rgba(&rgba_dash, 400, 29, 55 + 22),
        [0, 0, 0, 255],
        "uniform dashed square bottom border at (29, 77) (s=201) must align with sharp phase"
    );
    let px_br_diag = px_rgba(&rgba_dash, 400, 200 + 176, 176);
    assert!(
        px_br_diag[0] <= 32,
        "uniform dashed squircle 180x180 BR diagonal (176,176) lost border ink: got {px_br_diag:?}"
    );
    // Card 4 semi-transparent `rgba(0,0,0,0.5)` over white: expected gray ≈ 128 on BOTH sides of
    // the `x = 20` TL-to-top seam (double-blending would darken to ≈ 64).
    for &sx in &[18u16, 19, 20, 21] {
        let p = px_rgba(&rgba_dash, 400, sx, 120 + 10);
        assert!(
            (120..=136).contains(&p[0]),
            "semi-transparent dashed squircle seam at ({sx}, 10) double-blended or gapped: {p:?}"
        );
    }
    drop(r_dash);

    // 6b. Unified `Fill::NonZero` dashed superellipse adversarial pixel regressions:
    //     - `140x140`, `w=20`, `r=15`, `rgba(0,0,0,0.5)` (`w/2 < r < w`): inner corner overlap `(122, 17)` single-blended (~128).
    //     - `200x200`, `w=20`, `40px / 12px` elliptical `squircle`: transition strip `(25, 15)` solid black.
    //     - `210x40`, `w=20`, `TL=30` (`H = 2w`, zero-height inner): bottom dash gap `(28, 21)` pure white.
    //     - `96x96`, `w=20`, `TL=86` (`rx > W - w`, zero-length sides): BL sharp miter `(5, 91)` solid black.
    //     - `100x100`, `w=20`, `TL=100/50`, `rgba(0,0,0,0.5)`: clamped TR miter `(95, 5)` & overlap `(85, 15)` single-blended (~128).
    //     - `100x100`, `w=20`, `TL=50 squircle, TR=50 bevel`: intact bevel join at `(50, 10)` solid black.
    //     - `180x41`, `w=20`, `r=19.5` at `1.5x` DPR: fractional-pixel tangency seam has zero conflation crack (solid black).
    //     - `1_000_020 x 100`, `w=20`, `TR=20` squircle (huge box): TL sharp miter `(5, 5)` wrapped & solid black.
    let mut app_adv_dash = Runtime::new();
    app_adv_dash
        .mount(|| {
            view! {
                <view style="width: 660px; height: 420px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 140px; height: 140px; box-sizing: border-box; border: 20px dashed rgba(0, 0, 0, 0.5); border-radius: 15px; corner-shape: squircle" />
                    <view style="position: absolute; left: 160px; top: 0px; width: 200px; height: 200px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 40px 0px 0px 0px / 12px 0px 0px 0px; corner-shape: squircle" />
                    <view style="position: absolute; left: 380px; top: 0px; width: 210px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 30px 0px 0px 0px; corner-shape: squircle" />
                    <view style="position: absolute; left: 380px; top: 60px; width: 96px; height: 96px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 86px 0px 0px 0px; corner-shape: squircle" />
                    <view style="position: absolute; left: 500px; top: 60px; width: 100px; height: 100px; box-sizing: border-box; border: 20px dashed rgba(0, 0, 0, 0.5); border-radius: 100px 0px 0px 0px / 50px 0px 0px 0px; corner-shape: squircle" />
                    <view style="position: absolute; left: 0px; top: 220px; width: 100px; height: 100px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 50px 50px 0px 0px; corner-top-left-shape: squircle; corner-top-right-shape: bevel" />
                    <view style="position: absolute; left: 120px; top: 220px; width: 1000020px; height: 100px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 0px 20px 0px 0px; corner-shape: squircle" />
                </view>
            }
        })
        .expect("mount adv dash");
    let snap_ad = app_adv_dash.presentation().expect("snap ad");
    let mut cache_ad = SceneCache::new();
    let sc_ad = Scene::build_cached(
        &snap_ad,
        Viewport::new(660.0, 420.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut cache_ad,
    )
    .expect("sc ad");
    let (rgba_ad, r_ad) = render_rgba_with_stats(&ctx, &sc_ad, 660, 420);
    let px_r15 = px_rgba(&rgba_ad, 660, 122, 17);
    assert!(
        (120..=136).contains(&px_r15[0]),
        "140x140 r=15 rgba(0.5) inner overlap (122,17) double-blended: {px_r15:?}"
    );
    assert_eq!(
        px_rgba(&rgba_ad, 660, 160 + 25, 15),
        [0, 0, 0, 255],
        "200x200 elliptical 40/12 squircle transition strip (25,15) missing ink"
    );
    assert_eq!(
        px_rgba(&rgba_ad, 660, 380 + 28, 21),
        [255, 255, 255, 255],
        "210x40 zero-height hole TL=30 squircle bled into bottom dash gap at (28,21)"
    );
    assert_eq!(
        px_rgba(&rgba_ad, 660, 380 + 5, 60 + 91),
        [0, 0, 0, 255],
        "96x96 TL=86 squircle lost BL sharp miter at (5,91)"
    );
    for &(lx, ly) in &[(95u16, 5u16), (85, 15)] {
        let p = px_rgba(&rgba_ad, 660, 500 + lx, 60 + ly);
        assert!(
            (120..=136).contains(&p[0]),
            "100x100 TL=100/50 rgba(0.5) at ({lx},{ly}) lost miter or double-blended: {p:?}"
        );
    }
    assert_eq!(
        px_rgba(&rgba_ad, 660, 50, 220 + 10),
        [0, 0, 0, 255],
        "100x100 squircle+bevel tangent discontinuity seam at (50,10) missing ink"
    );
    assert_eq!(
        px_rgba(&rgba_ad, 660, 120 + 5, 220 + 5),
        [0, 0, 0, 255],
        "1_000_020x100 huge-box TR=20 squircle lost TL wrapped miter at (5,5)"
    );
    drop(r_ad);

    // 6c. Fractional-pixel seam (`r = 19.5` at `1.5x` DPR -> physical seam `29.25`): must stay solid black (zero 0.75 conflation crack).
    let mut app_frac = Runtime::new();
    app_frac
        .mount(|| {
            view! {
                <view style="width: 180px; height: 44px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 180px; height: 41px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 19.5px; corner-shape: squircle" />
                </view>
            }
        })
        .expect("mount frac dash");
    let snap_fr = app_frac.presentation().expect("snap fr");
    let mut cache_fr = SceneCache::new();
    let sc_fr = Scene::build_cached(
        &snap_fr,
        Viewport::new(180.0, 44.0, 1.5).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut cache_fr,
    )
    .expect("sc fr");
    let (rgba_fr, r_fr) = render_rgba_with_stats(&ctx, &sc_fr, 270, 66);
    for sx in 26..=33u16 {
        assert_eq!(
            px_rgba(&rgba_fr, 270, sx, 15),
            [0, 0, 0, 255],
            "fractional-DPI 19.5px dashed squircle showed conflation crack at phys ({sx}, 15)"
        );
    }
    drop(r_fr);

    // 6d. Thin/medium width & high-K inner-ribbon normal-cut coverage + zero cross-arm gap bleed +
    //     rotated `5e-6` slit / thin `inner_rect` zero phantom coverage (`sdf_quad_affine` `return 0.0`).
    let mut app_inner = Runtime::new();
    app_inner
        .mount(|| {
            view! {
                <view style="width: 660px; height: 640px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 10px; top: 10px; width: 160px; height: 160px; box-sizing: border-box; border: 8px dashed #000000; border-radius: 40px; corner-shape: squircle" />
                    <view style="position: absolute; left: 190px; top: 10px; width: 180px; height: 180px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 60px; corner-shape: superellipse(3)" />
                    <view style="position: absolute; left: 10px; top: 210px; width: 405px; height: 405px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 200px; corner-shape: superellipse(10)" />
                    <view style="position: absolute; left: 400px; top: 20px; width: 1px; height: 100px; box-sizing: border-box; background-color: #ff0000; border-left: 0.5px solid #0000ff; border-right: 0.499995px solid #0000ff; transform: rotate(4deg)" />
                    <view style="position: absolute; left: 440px; top: 10px; width: 200px; height: 200px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 120px 0px 120px 0px; corner-shape: squircle" />
                </view>
            }
        })
        .expect("mount inner ribbon");
    let snap_in = app_inner.presentation().expect("snap in");
    let mut c_in = SceneCache::new();
    let sc_in = Scene::build_cached(
        &snap_in,
        Viewport::new(660.0, 640.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_in,
    )
    .expect("sc in");
    let (rgba_in, r_in) = render_rgba_with_stats(&ctx, &sc_in, 660, 640);
    // For `160x160 w=8 r=40 squircle`, pixels `(12,13)` / `(13,12)` / `(147,146)` / `(146,147)` lie
    // beyond Part A's `4px` half-stroke (would be `255` white if inner ribbon dropped) and straddle the
    // inner `ring_clip` squircle with exact analytical ring coverage `0.72` (gray `≈ 71`).
    for &(lx, ly) in &[(12u16, 13u16), (13, 12), (147, 146), (146, 147)] {
        let p = px_rgba(&rgba_in, 660, 10 + lx, 10 + ly);
        assert!(
            (60..=85).contains(&p[0]) && p[0] == p[1] && p[1] == p[2] && p[3] == 255,
            "160x160 w=8 squircle inner diagonal ({lx},{ly}) expected ~71 AA coverage (not 255 white), got {p:?}"
        );
    }
    // For `180x180 w=20 r=60 superellipse(3)` TR Steiner dash start at `s_tr = 40.0`:
    // exact inner normal ray passes through `Q=(154.82, 21.95)` -> `(160.98, 10.5)` (`phi = 28.26deg`),
    // so `(159, 10)` stays pure white gap while `(162, 10)` and inner diagonal `(157, 22)/(158, 21)/(158, 22)` are solid black.
    assert_eq!(
        px_rgba(&rgba_in, 660, 190 + 159, 10 + 10),
        [255, 255, 255, 255],
        "180x180 w=20 superellipse(3) TR gap (159,10) before Steiner cut must remain white"
    );
    for &(lx, ly) in &[(162u16, 10u16), (157, 22), (158, 21), (158, 22)] {
        assert_eq!(
            px_rgba(&rgba_in, 660, 190 + lx, 10 + ly),
            [0, 0, 0, 255],
            "180x180 w=20 superellipse(3) TR active Steiner dash ({lx},{ly}) missing ink"
        );
    }
    // `405x405 w=20 r=200 superellipse(10)`: active border pixel stays black while TR top-arm dash gaps remain pure white.
    assert_eq!(
        px_rgba(&rgba_in, 660, 10 + 230, 210 + 10),
        [0, 0, 0, 255],
        "405x405 superellipse(10) active top dash must render solid black"
    );
    for &(lx, ly) in &[(280u16, 17u16), (370, 17)] {
        assert_eq!(
            px_rgba(&rgba_in, 660, 10 + lx, 210 + ly),
            [255, 255, 255, 255],
            "405x405 superellipse(10) TR top-arm gap ({lx},{ly}) bled from right arm"
        );
    }
    // Distant opposite convex corners (`200x200 w=20 border-radius: 120px 0 120px 0; corner-shape: squircle`):
    // `pad` stays enabled so BR inner diagonal AA pixels `(163,164)` & `(164,163)` preserve single-edge
    // coverage `0.345` (gray `≈ 167`), rather than double-AA fading to `≈ 225`.
    for &(lx, ly) in &[(163u16, 164u16), (164, 163)] {
        let p = px_rgba(&rgba_in, 660, 440 + lx, 10 + ly);
        assert!(
            (152..=182).contains(&p[0]) && p[0] == p[1] && p[1] == p[2] && p[3] == 255,
            "200x200 120/0/120/0 squircle BR inner diagonal ({lx},{ly}) expected ~167 single-AA (not ~225 double-AA), got {p:?}"
        );
    }
    // Rotated `5e-6`-wide `inner_rect` slit (red background inside blue border, `rotate(4deg)`):
    // must draw visible blue border pixels while opposite-normal slit guard returns `0.0` symmetrically (zero red spike).
    let mut slit_saw_blue = false;
    for sy in 16..=124u16 {
        for sx in 390..=412u16 {
            let p = px_rgba(&rgba_in, 660, sx, sy);
            if p[2] >= 200 && p[0] <= 180 {
                slit_saw_blue = true;
            }
            assert!(
                p[0] <= p[1].saturating_add(2),
                "rotated 5e-6 inner_rect slit leaked phantom red at ({sx},{sy}): {p:?}"
            );
        }
    }
    assert!(
        slit_saw_blue,
        "rotated 5e-6 inner_rect slit must actually render visible blue border pixels"
    );
    drop(r_in);

    // 7. `SharpOffset` shadow clipped by `squircle` ancestor (`[0..200, 0..200]`, `r=100`, child
    //    `[78..-10]` `100x100` `r=20` with `box-shadow: -6px -2px 0 0 black`): pixel `(79, 0)` must
    //    consult `clip_chain_nodes` for scan axis (`exact cov = 0.9558`, gray `≈ 11`, `<= 1 LSB`).
    let mut app_sh = Runtime::new();
    app_sh
        .mount(|| {
            view! {
                <view style="width: 200px; height: 120px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; overflow: hidden; border-radius: 100px; corner-shape: squircle">
                        <view style="position: absolute; left: 78px; top: -10px; width: 100px; height: 100px; border-radius: 20px; box-shadow: -6px -2px 0px 0px #000000" />
                    </view>
                </view>
            }
        })
        .expect("mount sharp offset");
    let snap_sh = app_sh.presentation().expect("snap sh");
    let mut c_sh = SceneCache::new();
    let sc_sh = Scene::build_cached(
        &snap_sh,
        Viewport::new(200.0, 120.0, 1.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_sh,
    )
    .expect("sc sh");
    let (rgba_sh, r_sh) = render_rgba_with_stats(&ctx, &sc_sh, 200, 120);
    assert_eq!(r_sh.last_sparse_strip_count(), 0);
    let px_sh = px_rgba(&rgba_sh, 200, 79, 0);
    let exp_sh = ((1.0 - 0.955_766_f64) * 255.0).round() as i32;
    assert!(
        (i32::from(px_sh[0]) - exp_sh).abs() <= 1,
        "SharpOffset shadow under squircle ClipChain at (79,0) expected {exp_sh} (+/- 1), got {px_sh:?}"
    );
    drop(r_sh);

    // 8. Placeholder `<image>` with overlap-clamped `bevel` (`100x20`, `TL=100/20`, `bevel` at 2x DPR):
    //    `emit_image_foreground` must roll back to Tier-1 so the diagonal `palette.border` is NOT erased.
    let mut app_img_ph = Runtime::new();
    app_img_ph
        .mount(|| {
            view! {
                <view style="width: 120px; height: 40px; background-color: #ffffff; position: relative">
                    <image style="position: absolute; left: 10px; top: 10px; width: 100px; height: 20px; border-radius: 100px 0px 0px 0px / 20px 0px 0px 0px; corner-shape: bevel" />
                </view>
            }
        })
        .expect("mount placeholder bevel");
    let snap_ip = app_img_ph.presentation().expect("snap ip");
    let mut c_ip = SceneCache::new();
    let sc_ip = Scene::build_cached(
        &snap_ip,
        Viewport::new(120.0, 40.0, 2.0).expect("vp"),
        &white_env(),
        &InteractionPaths::default(),
        &mut c_ip,
    )
    .expect("sc ip");
    let (rgba_ip, r_ip) = render_rgba_with_stats(&ctx, &sc_ip, 240, 80);
    assert!(
        r_ip.last_sparse_strip_count() > 0,
        "overlap-clamped bevel placeholder <image> must roll back atomically to Tier-1"
    );
    let ctrl_px = px_rgba(&rgba_ip, 240, 20 + 160, 20 + 30);
    let diag_border_visible = (95..=115u16).any(|dx| {
        let p = px_rgba(&rgba_ip, 240, 20 + dx, 20 + 20);
        p[0] < ctrl_px[0].saturating_sub(8)
    });
    assert!(
        diag_border_visible,
        "overlap-clamped bevel placeholder <image> diagonal border was erased (ctrl={ctrl_px:?})"
    );
    drop(r_ip);

    // 9. WARP software rasterizer regression for `sdf_quad_affine`: zero-`alloca` Green's-theorem
    //    clipping + depth-<=3 flattened GL4 loop must JIT-compile and render plain rotated, bordered
    //    `squircle`, and `superellipse(3)` (`p = 8`) cards well inside the 10s readback fence timeout.
    if let Ok(warp_ctx) = GpuContext::with_request(&zenui_render::zenui_gpu::DeviceRequest {
        force_fallback_adapter: true,
        ..zenui_render::zenui_gpu::DeviceRequest::default()
    }) {
        let warp_base = warp_ctx.backend_device().live_resource_counts();
        let mut app_warp = Runtime::new();
        app_warp
            .mount(|| {
                view! {
                    <view style="width: 300px; height: 120px; background-color: #ffffff; position: relative">
                        <view style="position: absolute; left: 10px; top: 20px; width: 70px; height: 70px; background-color: #ff0000; transform: rotate(15deg)" />
                        <view style="position: absolute; left: 110px; top: 20px; width: 70px; height: 70px; box-sizing: border-box; border: 6px solid #0000ff; border-radius: 18px; corner-shape: squircle; background-color: #ff0000; transform: rotate(15deg)" />
                        <view style="position: absolute; left: 210px; top: 20px; width: 70px; height: 70px; box-sizing: border-box; border: 6px solid #00aa00; border-radius: 20px; corner-shape: superellipse(3); background-color: #ff0000; transform: rotate(-20deg)" />
                    </view>
                }
            })
            .expect("mount warp affine");
        let snap_w = app_warp.presentation().expect("snap warp");
        let mut c_w = SceneCache::new();
        let sc_w = Scene::build_cached(
            &snap_w,
            Viewport::new(300.0, 120.0, 1.0).expect("vp"),
            &white_env(),
            &InteractionPaths::default(),
            &mut c_w,
        )
        .expect("sc warp");
        let (rgba_w, r_w) = render_rgba_with_stats(&warp_ctx, &sc_w, 300, 120);
        assert_eq!(r_w.last_sparse_strip_count(), 0);
        assert_eq!(
            px_rgba(&rgba_w, 300, 45, 55),
            [255, 0, 0, 255],
            "WARP rotated rect center must be solid red"
        );
        assert_eq!(
            px_rgba(&rgba_w, 300, 145, 55),
            [255, 0, 0, 255],
            "WARP rotated squircle center must be solid red"
        );
        // Observe blue/green border pixels on Cards 2 and 3 (including the rotated TL corner region).
        let card2_has_blue_border = (105..=140u16).any(|x| {
            (15..=50u16).any(|y| {
                let p = px_rgba(&rgba_w, 300, x, y);
                p[2] >= 240 && p[0] <= 15 && p[1] <= 15
            })
        });
        assert!(
            card2_has_blue_border,
            "WARP rotated squircle must render blue border near its rotated TL corner"
        );
        assert_eq!(
            px_rgba(&rgba_w, 300, 245, 55),
            [255, 0, 0, 255],
            "WARP rotated superellipse(3) center must be solid red"
        );
        let card3_has_green_border = (195..=245u16).any(|x| {
            (15..=50u16).any(|y| {
                let p = px_rgba(&rgba_w, 300, x, y);
                p[1] >= 155 && p[0] <= 15 && p[2] <= 15
            })
        });
        assert!(
            card3_has_green_border,
            "WARP rotated superellipse(3) must render green border near its rotated TL corner"
        );
        assert_eq!(
            px_rgba(&rgba_w, 300, 2, 2),
            [255, 255, 255, 255],
            "WARP background corner must remain pure white"
        );
        drop(r_w);
        assert_eq!(warp_ctx.backend_device().live_resource_counts(), warp_base);
    }

    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a2_tier0_vs_tier1a_dashed_superellipse_parity() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();

    let run_scene = |force_tier1: bool, scale: f32| -> (Vec<u8>, u32) {
        let mut app = Runtime::new();
        if force_tier1 {
            app.mount(|| {
                view! {
                    <view style="width: 470px; height: 475px; background-color: #ffffff; position: relative">
                        <view style="position: absolute; left: 10px; top: 10px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 40px; corner-shape: bevel; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        <view style="position: absolute; left: 165px; top: 10px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 40px; corner-shape: superellipse(0.5); background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        <view style="position: absolute; left: 320px; top: 10px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 40px; corner-shape: squircle; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        <view style="position: absolute; left: 10px; top: 165px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 40px; corner-shape: superellipse(3); background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        <view style="position: absolute; left: 165px; top: 165px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 70px / 32px; corner-shape: squircle; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        <view style="position: absolute; left: 320px; top: 165px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 80px 0px 80px 0px; corner-shape: squircle; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        <view style="position: absolute; left: 10px; top: 320px; width: 100px; height: 100px; box-sizing: border-box; border: 10px dashed #000000; border-radius: 80px 0px 80px 0px; corner-shape: bevel; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        <view style="position: absolute; left: 130px; top: 320px; width: 40px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                    </view>
                }
            })
            .expect("mount tier1a parity");
        } else {
            app.mount(|| {
                view! {
                    <view style="width: 470px; height: 475px; background-color: #ffffff; position: relative">
                        <view style="position: absolute; left: 10px; top: 10px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 40px; corner-shape: bevel" />
                        <view style="position: absolute; left: 165px; top: 10px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 40px; corner-shape: superellipse(0.5)" />
                        <view style="position: absolute; left: 320px; top: 10px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 40px; corner-shape: squircle" />
                        <view style="position: absolute; left: 10px; top: 165px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 40px; corner-shape: superellipse(3)" />
                        <view style="position: absolute; left: 165px; top: 165px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 70px / 32px; corner-shape: squircle" />
                        <view style="position: absolute; left: 320px; top: 165px; width: 140px; height: 140px; box-sizing: border-box; border: 12px dashed #000000; border-radius: 80px 0px 80px 0px; corner-shape: squircle" />
                        <view style="position: absolute; left: 10px; top: 320px; width: 100px; height: 100px; box-sizing: border-box; border: 10px dashed #000000; border-radius: 80px 0px 80px 0px; corner-shape: bevel" />
                        <view style="position: absolute; left: 130px; top: 320px; width: 40px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px" />
                    </view>
                }
            })
            .expect("mount tier0 parity");
        }
        let snap = app.presentation().expect("snap");
        let mut cache = SceneCache::new();
        let sc = Scene::build_cached(
            &snap,
            Viewport::new(470.0, 475.0, scale).expect("vp"),
            &white_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("scene");
        let pw = (470.0 * scale).round() as u16;
        let ph = (475.0 * scale).round() as u16;
        let (rgba, r) = render_rgba_with_stats(&ctx, &sc, pw, ph);
        let strips = r.last_sparse_strip_count();
        drop(r);
        (rgba, strips)
    };

    for scale in [1.0_f32, 1.25_f32] {
        let (t0, s0) = run_scene(false, scale);
        let (t1, s1) = run_scene(true, scale);
        assert_eq!(
            s0, 0,
            "all 8 convex elliptical/superellipse/diagonal-leaf/zero-inner-r dashed cards at {scale}x must stay pure Tier-0 SDF (0 sparse strips)"
        );
        assert!(
            s1 > 0,
            "linear-gradient forced parity reference at {scale}x must execute via Tier-1A SparseStrips"
        );
        let pw = (470.0 * scale).round() as usize;
        let ph = (475.0 * scale).round() as usize;
        let mut max_diff = 0u8;
        let mut worst_xy = (0usize, 0usize);
        let mut flips_ge128 = 0usize;
        let mut interior_mismatches = 0usize;
        let mut edge_gt28 = 0usize;
        let mut ink_pixels = 0usize;
        let mut per_card_gt28 = [0usize; 8];
        let mut per_card_max = [0u8; 8];
        for y in 1..(ph - 1) {
            for x in 1..(pw - 1) {
                let off = (y * pw + x) * 4;
                let a = t0[off];
                let b = t1[off];
                if b < 128 {
                    ink_pixels += 1;
                }
                let d = a.abs_diff(b);
                if d > max_diff {
                    max_diff = d;
                    worst_xy = (x, y);
                }
                if d >= 128 {
                    flips_ge128 += 1;
                }
                if d > 28 {
                    edge_gt28 += 1;
                }
                let lx = (x as f32) / scale;
                let ly = (y as f32) / scale;
                let ci = if ly < 160.0 {
                    if lx < 160.0 {
                        0
                    } else if lx < 315.0 {
                        1
                    } else {
                        2
                    }
                } else if ly < 315.0 {
                    if lx < 160.0 {
                        3
                    } else if lx < 315.0 {
                        4
                    } else {
                        5
                    }
                } else if lx < 120.0 {
                    6
                } else {
                    7
                };
                if d > per_card_max[ci] {
                    per_card_max[ci] = d;
                }
                if d > 28 {
                    per_card_gt28[ci] += 1;
                }
                // 非 1px 抗锯齿边缘（`t1` 3×3 邻域全实墨 `0` 或全白隙 `255`）须逐像素 0 LSB 一致。
                let all_same_solid = (b == 0 || b == 255)
                    && (-1i32..=1).all(|dy| {
                        (-1i32..=1).all(|dx| {
                            let no = ((y as i32 + dy) as usize * pw + (x as i32 + dx) as usize) * 4;
                            t1[no] == b
                        })
                    });
                if all_same_solid && a != b {
                    interior_mismatches += 1;
                }
            }
        }
        assert!(
            ink_pixels > 5_000,
            "parity scene at {scale}x must render substantial border ink (got {ink_pixels})"
        );
        // Tier-0 解析 SDF + Steiner 弧长与 Tier-1A 凸环切片 + `vello_cpu` 0.25px 弦高扁平化在全图
        // 8 张卡片上零相位跳变、非边缘像素 0 LSB 一致；`r = 20` 整圆（卡片 8）因 `vello_cpu` 单段
        // 90° 三次贝塞尔 0.25px 弦高扁平化在圆周处存在约 0.20px (<= 55 LSB) 固有边缘差，其余 7 张
        // 卡片绝大多数边缘差 <= 28 LSB（仅少数虚线切口与曲线交汇 2D 拐角受可分离乘积 0.25 约束，<= 66 LSB）。
        assert_eq!(
            flips_ge128, 0,
            "Tier-0 vs Tier-1A at {scale}x had {flips_ge128} dash/gap flips (worst={max_diff} at {worst_xy:?}, per_card_max={per_card_max:?})"
        );
        assert_eq!(
            interior_mismatches, 0,
            "Tier-0 vs Tier-1A at {scale}x had {interior_mismatches} interior (non-AA-edge) pixel mismatches (per_card_max={per_card_max:?})"
        );
        let non_circle_gt28: usize = per_card_gt28[..7].iter().sum();
        assert!(
            non_circle_gt28 <= 20 && max_diff <= 66,
            "Tier-0 vs Tier-1A dashed superellipse edge AA at {scale}x drifted: max_diff={max_diff} at {worst_xy:?}, per_card_gt28={per_card_gt28:?}, per_card_max={per_card_max:?}, total_gt28={edge_gt28}"
        );
    }

    // 混合尖圆角在退化 `oh == 2w` / `ow == 2w` 时须拒绝 Tier-0 并统一落入 Tier-1A，保证零相位分叉。
    for (label, is_square_box, probe_x, probe_y) in [
        ("oh_eq_2w", false, 125usize, 40usize),
        ("ow_oh_eq_2w", true, 18usize, 18usize),
    ] {
        let mut app = Runtime::new();
        if is_square_box {
            app.mount(|| {
                view! {
                    <view style="width: 240px; height: 80px; background-color: #ffffff; position: relative">
                        <view style="position: absolute; left: 10px; top: 10px; width: 40px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px 0px 0px 0px" />
                    </view>
                }
            })
            .expect("mount mixed slit square guard");
        } else {
            app.mount(|| {
                view! {
                    <view style="width: 240px; height: 80px; background-color: #ffffff; position: relative">
                        <view style="position: absolute; left: 10px; top: 10px; width: 200px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px 0px 0px 0px" />
                    </view>
                }
            })
            .expect("mount mixed slit rect guard");
        }
        let snap = app.presentation().expect("snap");
        let mut cache = SceneCache::new();
        let sc = Scene::build_cached(
            &snap,
            Viewport::new(240.0, 80.0, 1.0).expect("vp"),
            &white_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("scene");
        let (rgba, r) = render_rgba_with_stats(&ctx, &sc, 240, 80);
        assert!(
            r.last_sparse_strip_count() > 0,
            "mixed sharp+curved box ({label}) must route to Tier-1A instead of diverging on Tier-0"
        );
        let off = (probe_y * 240 + probe_x) * 4;
        assert_eq!(
            rgba[off], 0,
            "mixed sharp+curved box ({label}) active dash probe must be solid black via Tier-1A"
        );
        drop(r);
    }

    // 补充三项高敏 Tier-0 vs Tier-1A 奇偶一致性验证：
    // 1. `80×40 w=20 r=20` 胶囊在亚像素偏移 `(10.58, 10.5)` 下（`L > period` 且 `r_in == 0`，验证 `dash_1d_cov` O(1) 积分与 `grad_s` 角跨度夹紧）；
    // 2. `249.5435px` 盒 `border-radius: 20% 80% 0 0; corner-shape: squircle`（验证 1-ulp 边界舍入不误切 Tier-1B）；
    // 3. `100×100 w=20 border-radius: 60px 40px 0 0; corner-shape: square round round round`（验证 `square` 非零半径与 Tier-0 一致）。
    {
        let run_edge_parity = |force_tier1: bool| -> (Vec<u8>, u32) {
            let mut app = Runtime::new();
            if force_tier1 {
                app.mount(|| {
                    view! {
                        <view style="width: 390px; height: 330px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 10.58px; top: 10.5px; width: 80px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 10px; top: 65px; width: 249.5435087px; height: 249.5435087px; box-sizing: border-box; border: 13.7px dashed #000000; border-radius: 20% 80% 0px 0px; corner-shape: squircle; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 275px; top: 65px; width: 100px; height: 100px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 60px 40px 0px 0px; corner-shape: square round round round; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        </view>
                    }
                })
                .expect("mount edge parity tier1");
            } else {
                app.mount(|| {
                    view! {
                        <view style="width: 390px; height: 330px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 10.58px; top: 10.5px; width: 80px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px" />
                            <view style="position: absolute; left: 10px; top: 65px; width: 249.5435087px; height: 249.5435087px; box-sizing: border-box; border: 13.7px dashed #000000; border-radius: 20% 80% 0px 0px; corner-shape: squircle" />
                            <view style="position: absolute; left: 275px; top: 65px; width: 100px; height: 100px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 60px 40px 0px 0px; corner-shape: square round round round" />
                        </view>
                    }
                })
                .expect("mount edge parity tier0");
            }
            let snap = app.presentation().expect("snap");
            let mut cache = SceneCache::new();
            let sc = Scene::build_cached(
                &snap,
                Viewport::new(390.0, 330.0, 1.0).expect("vp"),
                &white_env(),
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("scene");
            let (rgba, r) = render_rgba_with_stats(&ctx, &sc, 390, 330);
            let strips = r.last_sparse_strip_count();
            drop(r);
            (rgba, strips)
        };
        let (t0, s0) = run_edge_parity(false);
        let (t1, s1) = run_edge_parity(true);
        assert_eq!(
            s0, 0,
            "capsule(80x40 r=20), 20%/80% squircle, and square+round cards must stay pure Tier-0 SDF"
        );
        assert!(s1 > 0, "forced parity reference must run via Tier-1A");
        // 左帽中心像素 `(30, 30)`（`10.58 + 20 = 30.58` 距像素中心 `30.5` 仅 `0.08 px`）须逐像素全黑 0 LSB 一致。
        let cap_off = (30 * 390 + 30) * 4;
        assert_eq!(
            t0[cap_off], 0,
            "80x40 w=20 r=20 capsule left cap center pixel must be solid black on Tier-0 (got {})",
            t0[cap_off]
        );
        assert_eq!(t1[cap_off], 0);
        let mut flips = 0usize;
        let mut interior_mismatches = 0usize;
        for y in 1..329usize {
            for x in 1..389usize {
                let off = (y * 390 + x) * 4;
                let a = t0[off];
                let b = t1[off];
                if a.abs_diff(b) >= 128 {
                    flips += 1;
                }
                let all_same_solid = (b == 0 || b == 255)
                    && (-1i32..=1).all(|dy| {
                        (-1i32..=1).all(|dx| {
                            let no =
                                ((y as i32 + dy) as usize * 390 + (x as i32 + dx) as usize) * 4;
                            t1[no] == b
                        })
                    });
                if all_same_solid && a != b {
                    interior_mismatches += 1;
                }
            }
        }
        assert_eq!(
            flips, 0,
            "capsule / 20%-80% squircle / square+round Tier-0 vs Tier-1A must have 0 dash/gap flips"
        );
        assert_eq!(
            interior_mismatches, 0,
            "capsule / 20%-80% squircle / square+round Tier-0 vs Tier-1A must have 0 interior mismatches"
        );
    }

    // 4. 4×4 子像素条件积分回归（覆盖近零正内半径、转置胶囊与跨直边对称窗口间隙）：
    //    - `80×40 w=19.9995 r=20` @ `(10.58, 10.5)`（近零正圆左帽中心全黑）；
    //    - `104.5×40 w=19.9995 r=20` @ `(100.58, 10.5)`（间隙内零渗色翻转）；
    //    - `80×40 w=20 r=20` @ `(10.5, 65.42)`（Y 方向亚像素偏移胶囊）；
    //    - `520×200.005 w=100 r=100.002` @ `(0.42, 120.51)`（右帽间隙中心 `(420, 220)` 纯白无渗色）；
    //    - `496×496 w=200 r=200` @ `(0.51, 330)`（`x=200, y=627..649` 纯白零跨边灰纹）。
    {
        let run_phys_clamp = |force_tier1: bool| -> (Vec<u8>, u32) {
            let mut app = Runtime::new();
            if force_tier1 {
                app.mount(|| {
                    view! {
                        <view style="width: 530px; height: 830px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 10.58px; top: 10.5px; width: 80px; height: 40px; box-sizing: border-box; border: 19.9995px dashed #000000; border-radius: 20px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 100.58px; top: 10.5px; width: 104.5px; height: 40px; box-sizing: border-box; border: 19.9995px dashed #000000; border-radius: 20px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 10.5px; top: 65.42px; width: 80px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 0.42px; top: 120.51px; width: 520px; height: 200.005px; box-sizing: border-box; border: 100px dashed #000000; border-radius: 100.002px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 0.51px; top: 330px; width: 496px; height: 496px; box-sizing: border-box; border: 200px dashed #000000; border-radius: 200px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        </view>
                    }
                })
                .expect("mount phys clamp tier1");
            } else {
                app.mount(|| {
                    view! {
                        <view style="width: 530px; height: 830px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 10.58px; top: 10.5px; width: 80px; height: 40px; box-sizing: border-box; border: 19.9995px dashed #000000; border-radius: 20px" />
                            <view style="position: absolute; left: 100.58px; top: 10.5px; width: 104.5px; height: 40px; box-sizing: border-box; border: 19.9995px dashed #000000; border-radius: 20px" />
                            <view style="position: absolute; left: 10.5px; top: 65.42px; width: 80px; height: 40px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 20px" />
                            <view style="position: absolute; left: 0.42px; top: 120.51px; width: 520px; height: 200.005px; box-sizing: border-box; border: 100px dashed #000000; border-radius: 100.002px" />
                            <view style="position: absolute; left: 0.51px; top: 330px; width: 496px; height: 496px; box-sizing: border-box; border: 200px dashed #000000; border-radius: 200px" />
                        </view>
                    }
                })
                .expect("mount phys clamp tier0");
            }
            let snap = app.presentation().expect("snap");
            let mut cache = SceneCache::new();
            let sc = Scene::build_cached(
                &snap,
                Viewport::new(530.0, 830.0, 1.0).expect("vp"),
                &white_env(),
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("scene");
            let (rgba, r) = render_rgba_with_stats(&ctx, &sc, 530, 830);
            let strips = r.last_sparse_strip_count();
            drop(r);
            (rgba, strips)
        };
        let (t0, s0) = run_phys_clamp(false);
        let (t1, s1) = run_phys_clamp(true);
        assert_eq!(
            s0, 0,
            "near-zero r_in & 496x496 cards must stay pure Tier-0 SDF"
        );
        assert!(s1 > 0, "forced parity reference must run via Tier-1A");
        // 近零正圆胶囊左帽 `(30, 30)` 与转置胶囊 `(30, 85)` 须为纯黑 `0`。
        assert_eq!(t0[(30 * 530 + 30) * 4], 0);
        assert_eq!(t0[(85 * 530 + 30) * 4], 0);
        // `520×200.005` 右帽间隙 `(420, 220)` 与 `496×496` `x=200, y=627..649` 须为纯白 `255`。
        assert_eq!(t0[(220 * 530 + 420) * 4], 255);
        for y in 627..=649usize {
            assert_eq!(
                t0[(y * 530 + 200) * 4],
                255,
                "496x496 gap column (200, {y}) must be pure white without cross-edge streak"
            );
        }
        // 紧邻切线像素须无 1/g 密度稀释（与 Tier-1A 误差 <= 32 LSB）。
        for (px, py) in [(120usize, 29usize), (120, 28), (200, 529), (200, 528)] {
            let off = (py * 530 + px) * 4;
            assert!(
                t0[off].abs_diff(t1[off]) <= 32,
                "tangent-straddling pixel ({px}, {py}) drifted: t0={}, t1={}",
                t0[off],
                t1[off]
            );
        }
        let mut flips = 0usize;
        for y in 1..829usize {
            for x in 1..529usize {
                let off = (y * 530 + x) * 4;
                if t0[off].abs_diff(t1[off]) >= 128 {
                    flips += 1;
                }
            }
        }
        assert_eq!(
            flips, 0,
            "physical-extent clamped Tier-0 vs Tier-1A must have 0 dash/gap flips"
        );
    }

    // 5. 4×4 拉丁超立方 2D 子像素条件积分回归（覆盖跨切线零稀释、窄直边零阶跃、斜角 45° 法线与低 p 折角）：
    //    - `169.603×379.508 w=r=59.634` @ `(49.889, 20.352)`：`(109, 79)` 与 Tier-1A 误差 <= 32 LSB；
    //    - `400.45×687 w=r=200` @ `(450.51, 0)`：`x=650, y=490..=509` 纯白 `255`；
    //    - `631×631 w=r=200 bevel`：42 像素对角线 `(349+k, 432+k)` 纯白 `255`；
    //    - `896.45×400 w=100 border-radius: 158.58px / 63.58px`（`bevel` 与 `superellipse(0.07)`）：`(696, 96..=98)` 纯白 `255`。
    {
        let run_2d_subpixel_a = |force_tier1: bool| -> (Vec<u8>, u32) {
            let mut app = Runtime::new();
            if force_tier1 {
                app.mount(|| {
                    view! {
                        <view style="width: 860px; height: 700px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 49.889px; top: 20.352px; width: 169.603px; height: 379.508px; box-sizing: border-box; border: 59.634px dashed #000000; border-radius: 59.634px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 450.51px; top: 0px; width: 400.45px; height: 687px; box-sizing: border-box; border: 200px dashed #000000; border-radius: 200px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        </view>
                    }
                })
                .expect("mount 2d subpixel a tier1");
            } else {
                app.mount(|| {
                    view! {
                        <view style="width: 860px; height: 700px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 49.889px; top: 20.352px; width: 169.603px; height: 379.508px; box-sizing: border-box; border: 59.634px dashed #000000; border-radius: 59.634px" />
                            <view style="position: absolute; left: 450.51px; top: 0px; width: 400.45px; height: 687px; box-sizing: border-box; border: 200px dashed #000000; border-radius: 200px" />
                        </view>
                    }
                })
                .expect("mount 2d subpixel a tier0");
            }
            let snap = app.presentation().expect("snap");
            let mut cache = SceneCache::new();
            let sc = Scene::build_cached(
                &snap,
                Viewport::new(860.0, 700.0, 1.0).expect("vp"),
                &white_env(),
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("scene");
            let (rgba, r) = render_rgba_with_stats(&ctx, &sc, 860, 700);
            let strips = r.last_sparse_strip_count();
            drop(r);
            (rgba, strips)
        };
        let (t0, s0) = run_2d_subpixel_a(false);
        let (t1, s1) = run_2d_subpixel_a(true);
        assert_eq!(
            s0, 0,
            "tangent & narrow-edge cards must stay pure Tier-0 SDF"
        );
        assert!(s1 > 0);
        let off_109 = (79 * 860 + 109) * 4;
        assert!(
            t0[off_109].abs_diff(t1[off_109]) <= 32,
            "169.603x379.508 tangent pixel (109, 79) drifted: t0={}, t1={}",
            t0[off_109],
            t1[off_109]
        );
        for y in 490..=509usize {
            assert_eq!(
                t0[(y * 860 + 650) * 4],
                255,
                "400.45x687 narrow-edge gap pixel (650, {y}) must be pure white"
            );
        }
        let mut flips = 0usize;
        for y in 1..699usize {
            for x in 1..859usize {
                let off = (y * 860 + x) * 4;
                if t0[off].abs_diff(t1[off]) >= 128 {
                    flips += 1;
                }
            }
        }
        assert_eq!(flips, 0, "tangent & narrow-edge cards must have 0 flips");

        let run_2d_subpixel_b = |force_tier1: bool| -> (Vec<u8>, u32) {
            let mut app = Runtime::new();
            if force_tier1 {
                app.mount(|| {
                    view! {
                        <view style="width: 910px; height: 1460px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 0px; top: 0px; width: 631px; height: 631px; box-sizing: border-box; border: 200px dashed #000000; border-radius: 200px; corner-shape: bevel; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 0px; top: 640px; width: 896.45px; height: 400px; box-sizing: border-box; border: 100px dashed #000000; border-radius: 158.58px / 63.58px; corner-shape: bevel; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            <view style="position: absolute; left: 0px; top: 1050px; width: 896.45px; height: 400px; box-sizing: border-box; border: 100px dashed #000000; border-radius: 158.58px / 63.58px; corner-shape: superellipse(0.07); background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                        </view>
                    }
                })
                .expect("mount 2d subpixel b tier1");
            } else {
                app.mount(|| {
                    view! {
                        <view style="width: 910px; height: 1460px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 0px; top: 0px; width: 631px; height: 631px; box-sizing: border-box; border: 200px dashed #000000; border-radius: 200px; corner-shape: bevel" />
                            <view style="position: absolute; left: 0px; top: 640px; width: 896.45px; height: 400px; box-sizing: border-box; border: 100px dashed #000000; border-radius: 158.58px / 63.58px; corner-shape: bevel" />
                            <view style="position: absolute; left: 0px; top: 1050px; width: 896.45px; height: 400px; box-sizing: border-box; border: 100px dashed #000000; border-radius: 158.58px / 63.58px; corner-shape: superellipse(0.07)" />
                        </view>
                    }
                })
                .expect("mount 2d subpixel b tier0");
            }
            let snap = app.presentation().expect("snap");
            let mut cache = SceneCache::new();
            let sc = Scene::build_cached(
                &snap,
                Viewport::new(910.0, 1460.0, 1.0).expect("vp"),
                &white_env(),
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("scene");
            let (rgba, r) = render_rgba_with_stats(&ctx, &sc, 910, 1460);
            let strips = r.last_sparse_strip_count();
            drop(r);
            // 硬件机上同步用 WARP 软件光栅化器跑通同一 `910×1460` 低 `p` 帧，防止 16 采样退化超时回归。
            if !force_tier1
                && !ctx.adapter_info().fallback
                && let Ok(warp_ctx) =
                    GpuContext::with_request(&zenui_render::zenui_gpu::DeviceRequest {
                        force_fallback_adapter: true,
                        ..zenui_render::zenui_gpu::DeviceRequest::default()
                    })
            {
                let warp_base = warp_ctx.backend_device().live_resource_counts();
                let (w_rgba, r_w) = render_rgba_with_stats(&warp_ctx, &sc, 910, 1460);
                assert_eq!(r_w.last_sparse_strip_count(), 0);
                assert_eq!(w_rgba[((1050 + 97) * 910 + 696) * 4], 255);
                assert_eq!(w_rgba[(432 * 910 + 349) * 4], 255);
                drop(r_w);
                assert_eq!(warp_ctx.backend_device().live_resource_counts(), warp_base);
            }
            (rgba, strips)
        };
        let (t0, s0) = run_2d_subpixel_b(false);
        let (t1, s1) = run_2d_subpixel_b(true);
        assert_eq!(
            s0, 0,
            "bevel & low-p superellipse cards must stay pure Tier-0 SDF"
        );
        assert!(s1 > 0);
        for k in 0..42usize {
            assert_eq!(
                t0[((432 + k) * 910 + (349 + k)) * 4],
                255,
                "631x631 bevel 45-deg gap diagonal k={k} must be pure white"
            );
        }
        for dy in 96..=98usize {
            assert_eq!(
                t0[((640 + dy) * 910 + 696) * 4],
                255,
                "896.45x400 bevel gap pixel (696, {dy}) must be pure white"
            );
        }
        assert_eq!(
            t0[((1050 + 97) * 910 + 696) * 4],
            255,
            "896.45x400 superellipse(0.07) gap pixel (696, 97) must be pure white"
        );
        let mut flips = 0usize;
        for y in 1..1459usize {
            for x in 1..909usize {
                let off = (y * 910 + x) * 4;
                if t0[off].abs_diff(t1[off]) >= 128 {
                    flips += 1;
                }
            }
        }
        assert_eq!(
            flips, 0,
            "bevel & low-p superellipse cards must have 0 flips"
        );
    }

    // 6. 凸超椭圆求解器、4 段 round 精度与超大周长 TL 接缝回归（9 窗 `1900×260`）：
    //    窗 1–5 覆盖 RTSAFE/噪声底/近斜角端点锥/远场初值；窗 6 `8400×8400 r=4000 round` 左直边；
    //    窗 7–9 覆盖 ~250k 周长 TL 接缝 `ph_end == dash_len`、`0 < ph_end = 0.44`、`ph_end = dash_len + 0.02`。
    {
        let run_solver_edge = |force_tier1: bool| -> (Vec<u8>, u32) {
            let mut app = Runtime::new();
            if force_tier1 {
                app.mount(|| {
                    view! {
                        <view style="width: 1900px; height: 260px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 0px; top: 0px; width: 240px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -520px; top: -1160px; width: 740px; height: 1400px; box-sizing: border-box; border: 200px dashed #000000; border-radius: 205px / 600px; corner-shape: squircle; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                            <view style="position: absolute; left: 240px; top: 0px; width: 260px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -4800px; top: -100px; width: 9029.5px; height: 8300px; box-sizing: border-box; border: 300px dashed #000000; border-radius: 4000px; corner-shape: superellipse(0.0014); background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                            <view style="position: absolute; left: 500px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -1000px; top: -180px; width: 1323px; height: 4700px; box-sizing: border-box; border: 300px dashed #000000; border-radius: 250px / 2225px; corner-shape: superellipse(0.4853); background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                            <view style="position: absolute; left: 700px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -15700px; top: -1970px; width: 15901px; height: 7202px; box-sizing: border-box; border: 3600px dashed #000000; border-radius: calc(22% + 101.7815px) / calc(50% - 0.985px); corner-shape: superellipse(3); background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                            <view style="position: absolute; left: 900px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -1000px; top: -200px; width: 1435px; height: 6400px; box-sizing: border-box; border: 300px dashed #000000; border-radius: 300px / 3000px; corner-shape: superellipse(0.3785); background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                            <view style="position: absolute; left: 1100px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: 0px; top: -3990px; width: 8400px; height: 8400px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 4000px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                            <view style="position: absolute; left: 1300px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -1916px; top: 0px; width: 63936px; height: 63937px; box-sizing: border-box; border: 2000px dashed #000000; border-radius: 2017px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                            <view style="position: absolute; left: 1500px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -3032px; top: 0px; width: 63701px; height: 63701px; box-sizing: border-box; border: 3000px dashed #000000; border-radius: 3133px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                            <view style="position: absolute; left: 1700px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -104px; top: 0px; width: 65234px; height: 65234px; box-sizing: border-box; border: 205px dashed #000000; border-radius: 205px; background-image: linear-gradient(90deg, transparent 0%, transparent 50%, transparent 100%)" />
                            </view>
                        </view>
                    }
                })
                .expect("mount solver edge tier1");
            } else {
                app.mount(|| {
                    view! {
                        <view style="width: 1900px; height: 260px; background-color: #ffffff; position: relative">
                            <view style="position: absolute; left: 0px; top: 0px; width: 240px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -520px; top: -1160px; width: 740px; height: 1400px; box-sizing: border-box; border: 200px dashed #000000; border-radius: 205px / 600px; corner-shape: squircle" />
                            </view>
                            <view style="position: absolute; left: 240px; top: 0px; width: 260px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -4800px; top: -100px; width: 9029.5px; height: 8300px; box-sizing: border-box; border: 300px dashed #000000; border-radius: 4000px; corner-shape: superellipse(0.0014)" />
                            </view>
                            <view style="position: absolute; left: 500px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -1000px; top: -180px; width: 1323px; height: 4700px; box-sizing: border-box; border: 300px dashed #000000; border-radius: 250px / 2225px; corner-shape: superellipse(0.4853)" />
                            </view>
                            <view style="position: absolute; left: 700px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -15700px; top: -1970px; width: 15901px; height: 7202px; box-sizing: border-box; border: 3600px dashed #000000; border-radius: calc(22% + 101.7815px) / calc(50% - 0.985px); corner-shape: superellipse(3)" />
                            </view>
                            <view style="position: absolute; left: 900px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -1000px; top: -200px; width: 1435px; height: 6400px; box-sizing: border-box; border: 300px dashed #000000; border-radius: 300px / 3000px; corner-shape: superellipse(0.3785)" />
                            </view>
                            <view style="position: absolute; left: 1100px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: 0px; top: -3990px; width: 8400px; height: 8400px; box-sizing: border-box; border: 20px dashed #000000; border-radius: 4000px" />
                            </view>
                            <view style="position: absolute; left: 1300px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -1916px; top: 0px; width: 63936px; height: 63937px; box-sizing: border-box; border: 2000px dashed #000000; border-radius: 2017px" />
                            </view>
                            <view style="position: absolute; left: 1500px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -3032px; top: 0px; width: 63701px; height: 63701px; box-sizing: border-box; border: 3000px dashed #000000; border-radius: 3133px" />
                            </view>
                            <view style="position: absolute; left: 1700px; top: 0px; width: 200px; height: 260px; overflow: hidden">
                                <view style="position: absolute; left: -104px; top: 0px; width: 65234px; height: 65234px; box-sizing: border-box; border: 205px dashed #000000; border-radius: 205px" />
                            </view>
                        </view>
                    }
                })
                .expect("mount solver edge tier0");
            }
            let snap = app.presentation().expect("snap");
            let mut cache = SceneCache::new();
            let sc = Scene::build_cached(
                &snap,
                Viewport::new(1900.0, 260.0, 1.0).expect("vp"),
                &white_env(),
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("scene");
            let (rgba, r) = render_rgba_with_stats(&ctx, &sc, 1900, 260);
            (rgba, r.last_sparse_strip_count())
        };
        let (t0, s0) = run_solver_edge(false);
        let (t1, s1) = run_solver_edge(true);
        assert_eq!(s0, 0, "solver edge cards must stay Tier-0 SDF");
        assert!(s1 > 0);
        let probes: [(usize, usize, u8); 12] = [
            (124, 115, 0),
            (127, 116, 0),
            (110, 111, 0),
            (607, 118, 255),
            (609, 118, 255),
            (612, 118, 255),
            (801, 129, 0),
            (976, 117, 255),
            (1110, 13, 255),
            (1110, 53, 0),
            (1400, 10, 0),
            (1400, 100, 0),
        ];
        for (px, py, exp) in probes {
            let off = (py * 1900 + px) * 4;
            assert_eq!(
                (t0[off], t1[off]),
                (exp, exp),
                "probe ({px}, {py}) mismatch"
            );
        }
        for (px, py, tol) in [(439usize, 106usize, 32u8), (1600, 10, 64), (1800, 50, 48)] {
            let off = (py * 1900 + px) * 4;
            assert!(
                t0[off].abs_diff(t1[off]) <= tol && (px < 1500 || t0[off] <= tol),
                "seam ({px},{py}): t0={}, t1={}",
                t0[off],
                t1[off]
            );
        }
        let seams = [240usize, 500, 700, 900, 1100, 1300, 1500, 1700];
        let flips = (1..259usize).fold(0usize, |acc, y| {
            acc + (1..1899usize)
                .filter(|&x| !seams.iter().any(|&s| x.abs_diff(s) <= 1))
                .filter(|&x| t0[(y * 1900 + x) * 4].abs_diff(t1[(y * 1900 + x) * 4]) >= 128)
                .count()
        });
        assert_eq!(flips, 0, "solver edge cards must have 0 flips");
    }

    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}
