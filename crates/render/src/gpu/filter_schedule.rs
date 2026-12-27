//! 统一 WGSL 滤镜 pass 调度器（色彩批合并、分离高斯模糊、大半径降采样金字塔与投影阴影），
//! 同时服务 S05 `filter`（`EdgeMode::Transparent`）与 S09 `backdrop-filter`（`EdgeMode::Clamp`）。

use zenui_style::cascade::FilterOp;

use super::filter_graph::{ScheduledPass, TexRole};
use super::filter_pipeline::{
    AtlasSlot, DIRECT_BLUR_MAX_SIGMA, EdgeMode, FilterPassKind, MAX_COLOR_OPS_PER_PASS,
    PackedColorOp, UniformStaging,
};

/// 大模糊降采样金字塔最大层数（7 层 = 1/128 边长，配合 `DIRECT_BLUR_MAX_SIGMA = 4.0` 覆盖至 `sigma = 512px`）。
const MAX_PYRAMID_LEVELS: usize = 7;

#[derive(Clone, Copy)]
pub(super) struct PoolSizes {
    pub(super) a: (u32, u32),
    pub(super) b: (u32, u32),
    pub(super) c: (u32, u32),
    pub(super) out: (u32, u32),
}

enum CoalescedStep {
    ColorBatch(Vec<PackedColorOp>),
    Blur {
        sigma_x: f32,
        sigma_y: f32,
    },
    DropShadow {
        dx: f32,
        dy: f32,
        sigma_x: f32,
        sigma_y: f32,
        rgba: [f32; 4],
    },
}

fn coalesce_ops(
    ops: &[FilterOp],
    scale_x: f32,
    scale_y: f32,
    sign_x: f32,
    sign_y: f32,
) -> Vec<CoalescedStep> {
    let mut steps = Vec::new();
    let mut pending_colors: Vec<PackedColorOp> = Vec::new();
    let flush_colors = |pending: &mut Vec<PackedColorOp>, out: &mut Vec<CoalescedStep>| {
        while !pending.is_empty() {
            let take = pending.len().min(MAX_COLOR_OPS_PER_PASS);
            let chunk: Vec<PackedColorOp> = pending.drain(..take).collect();
            out.push(CoalescedStep::ColorBatch(chunk));
        }
    };

    for &op in ops {
        if let Some(packed) = PackedColorOp::from_filter_op(op) {
            pending_colors.push(packed);
            continue;
        }
        flush_colors(&mut pending_colors, &mut steps);
        match op {
            FilterOp::Blur(px) => {
                let r = px.to_f32_px().max(0.0);
                let sx = r * scale_x;
                let sy = r * scale_y;
                if sx > 1e-4 || sy > 1e-4 {
                    steps.push(CoalescedStep::Blur {
                        sigma_x: sx,
                        sigma_y: sy,
                    });
                }
            }
            FilterOp::DropShadow {
                offset_x,
                offset_y,
                blur_radius,
                color,
            } => {
                if color.alpha() == 0 {
                    continue;
                }
                let r = blur_radius.to_f32_px().max(0.0);
                steps.push(CoalescedStep::DropShadow {
                    dx: offset_x.to_f32_px() * scale_x * sign_x,
                    dy: offset_y.to_f32_px() * scale_y * sign_y,
                    sigma_x: r * scale_x,
                    sigma_y: r * scale_y,
                    rgba: [
                        f32::from(color.0[0]) / 255.0,
                        f32::from(color.0[1]) / 255.0,
                        f32::from(color.0[2]) / 255.0,
                        f32::from(color.0[3]) / 255.0,
                    ],
                });
            }
            _ => {}
        }
    }
    flush_colors(&mut pending_colors, &mut steps);
    steps
}

fn tex_size_of(role: TexRole, sizes: PoolSizes) -> (u32, u32) {
    match role {
        TexRole::ScratchA => sizes.a,
        TexRole::ScratchB => sizes.b,
        TexRole::ScratchC => sizes.c,
        TexRole::LevelOutput => sizes.out,
    }
}

/// 为单个 slot 调度全部 WGSL 滤镜 pass（支持 `Transparent` 与 `Clamp` 两种边界模式）。
///
/// - `final_dst = Some(LevelOutput)`：末步直写 `LevelOutput` 并返回 `LevelOutput`；
/// - `final_dst = None`：末步留在 `ScratchA`/`ScratchB`（供后续 `mask` pass 消费）并返回落点角色。
#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_slot_passes_with_edge(
    ops: &[FilterOp],
    scale_x: f32,
    scale_y: f32,
    sign_x: f32,
    sign_y: f32,
    slot: AtlasSlot,
    final_dst: Option<TexRole>,
    edge: EdgeMode,
    sizes: PoolSizes,
    staging: &mut UniformStaging,
    out: &mut Vec<ScheduledPass>,
) -> TexRole {
    let steps = coalesce_ops(ops, scale_x, scale_y, sign_x, sign_y);
    if steps.is_empty() {
        if let Some(target_role) = final_dst {
            let u_off =
                staging.push_scale(slot, tex_size_of(target_role, sizes), slot, edge, false);
            out.push(ScheduledPass {
                kind: FilterPassKind::Scale,
                src0: TexRole::ScratchA,
                src1: None,
                dst: target_role,
                uniform_offset: u_off,
            });
            return target_role;
        }
        return TexRole::ScratchA;
    }

    let mut cur = TexRole::ScratchA;
    let last_idx = steps.len() - 1;
    for (idx, step) in steps.into_iter().enumerate() {
        let is_last_to_out = idx == last_idx && final_dst.is_some();
        let dst = if is_last_to_out {
            final_dst.expect("checked Some")
        } else {
            cur.other_scratch()
        };
        match step {
            CoalescedStep::ColorBatch(ops) => {
                let u_off = staging.push_color_chain(slot, tex_size_of(dst, sizes), slot, &ops);
                out.push(ScheduledPass {
                    kind: FilterPassKind::Color,
                    src0: cur,
                    src1: None,
                    dst,
                    uniform_offset: u_off,
                });
                cur = dst;
            }
            CoalescedStep::Blur { sigma_x, sigma_y } => {
                let temp = cur.other_scratch();
                if is_last_to_out {
                    schedule_gaussian_blur(
                        cur,
                        slot,
                        dst,
                        temp,
                        TexRole::ScratchC,
                        sigma_x,
                        sigma_y,
                        edge,
                        sizes,
                        staging,
                        out,
                    );
                    cur = dst;
                } else {
                    let target = if sigma_x > 1e-4 && sigma_y > 1e-4 {
                        cur
                    } else {
                        temp
                    };
                    schedule_gaussian_blur(
                        cur,
                        slot,
                        target,
                        temp,
                        TexRole::ScratchC,
                        sigma_x,
                        sigma_y,
                        edge,
                        sizes,
                        staging,
                        out,
                    );
                    cur = target;
                }
            }
            CoalescedStep::DropShadow {
                dx,
                dy,
                sigma_x,
                sigma_y,
                rgba,
            } => {
                let orig_tex = cur;
                let blur_temp = orig_tex.other_scratch();
                let shadow_dst = if is_last_to_out { dst } else { blur_temp };
                if sigma_x <= 1e-4 && sigma_y <= 1e-4 {
                    let u_off = staging.push_drop_shadow(
                        slot,
                        tex_size_of(shadow_dst, sizes),
                        slot,
                        slot,
                        (dx, dy),
                        rgba,
                        edge,
                    );
                    out.push(ScheduledPass {
                        kind: FilterPassKind::DropShadow,
                        src0: orig_tex,
                        src1: Some(orig_tex),
                        dst: shadow_dst,
                        uniform_offset: u_off,
                    });
                } else {
                    schedule_gaussian_blur(
                        orig_tex,
                        slot,
                        TexRole::ScratchC,
                        blur_temp,
                        blur_temp,
                        sigma_x,
                        sigma_y,
                        edge,
                        sizes,
                        staging,
                        out,
                    );
                    let u_off = staging.push_drop_shadow(
                        slot,
                        tex_size_of(shadow_dst, sizes),
                        slot,
                        slot,
                        (dx, dy),
                        rgba,
                        edge,
                    );
                    out.push(ScheduledPass {
                        kind: FilterPassKind::DropShadow,
                        src0: orig_tex,
                        src1: Some(TexRole::ScratchC),
                        dst: shadow_dst,
                        uniform_offset: u_off,
                    });
                }
                cur = shadow_dst;
            }
        }
    }
    cur
}

/// 调度 2D 可分离高斯模糊（支持各向异性 `(sigma_x, sigma_y)`；超大半径自动降采样金字塔有界执行）。
///
/// 约束：`temp` 必须与 `src` 及 `dst` 均不同（单轴直通时 `dst != src`）。
/// 金字塔中间层均落在 `slot` 内部子矩形 `(slot.x0, slot.y0, cur_w, cur_h)`，绝不污染相邻 slot。
#[allow(clippy::too_many_arguments)]
pub(super) fn schedule_gaussian_blur(
    src: TexRole,
    slot: AtlasSlot,
    dst: TexRole,
    temp: TexRole,
    pyramid_alt: TexRole,
    sigma_x: f32,
    sigma_y: f32,
    edge: EdgeMode,
    sizes: PoolSizes,
    staging: &mut UniformStaging,
    out: &mut Vec<ScheduledPass>,
) {
    let needs_pyramid = sigma_x > DIRECT_BLUR_MAX_SIGMA || sigma_y > DIRECT_BLUR_MAX_SIGMA;
    if !needs_pyramid {
        schedule_direct_separable_blur(
            src, slot, dst, temp, sigma_x, sigma_y, edge, sizes, staging, out,
        );
        return;
    }

    let mut level_slots = vec![slot];
    let mut eff_sx = sigma_x;
    let mut eff_sy = sigma_y;
    for _ in 0..MAX_PYRAMID_LEVELS {
        if eff_sx <= DIRECT_BLUR_MAX_SIGMA && eff_sy <= DIRECT_BLUR_MAX_SIGMA {
            break;
        }
        let prev = *level_slots.last().expect("at least one level");
        if prev.width <= 4 && prev.height <= 4 {
            break;
        }
        let next = AtlasSlot {
            x0: slot.x0,
            y0: slot.y0,
            width: prev.width.div_ceil(2).max(1),
            height: prev.height.div_ceil(2).max(1),
        };
        level_slots.push(next);
        eff_sx *= 0.5;
        eff_sy *= 0.5;
    }
    eff_sx = eff_sx.min(DIRECT_BLUR_MAX_SIGMA);
    eff_sy = eff_sy.min(DIRECT_BLUR_MAX_SIGMA);

    if level_slots.len() == 1 {
        schedule_direct_separable_blur(
            src, slot, dst, temp, eff_sx, eff_sy, edge, sizes, staging, out,
        );
        return;
    }

    let (p0, p1) = if pyramid_alt != temp && pyramid_alt != src {
        (temp, pyramid_alt)
    } else {
        (temp, dst)
    };
    debug_assert_ne!(p0, src);
    debug_assert_ne!(p0, p1);

    let mut cur_tex = src;
    for i in 1..level_slots.len() {
        let next_tex = if cur_tex == p0 { p1 } else { p0 };
        let u_off = staging.push_scale(
            level_slots[i],
            tex_size_of(next_tex, sizes),
            level_slots[i - 1],
            edge,
            true,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Scale,
            src0: cur_tex,
            src1: None,
            dst: next_tex,
            uniform_offset: u_off,
        });
        cur_tex = next_tex;
    }

    let small_slot = *level_slots.last().expect("small level");
    let other_p = if cur_tex == p0 { p1 } else { p0 };
    if eff_sx > 1e-4 && eff_sy > 1e-4 {
        schedule_direct_separable_blur(
            cur_tex, small_slot, cur_tex, other_p, eff_sx, eff_sy, edge, sizes, staging, out,
        );
    } else {
        schedule_direct_separable_blur(
            cur_tex, small_slot, other_p, cur_tex, eff_sx, eff_sy, edge, sizes, staging, out,
        );
        cur_tex = other_p;
    }

    for i in (0..(level_slots.len() - 1)).rev() {
        let target = if i == 0 {
            dst
        } else if cur_tex == p0 {
            p1
        } else {
            p0
        };
        let (read_tex, src_slot) = if target == cur_tex {
            let hop = if cur_tex == p0 { p1 } else { p0 };
            let hop_off = staging.push_scale(
                level_slots[i + 1],
                tex_size_of(hop, sizes),
                level_slots[i + 1],
                edge,
                false,
            );
            out.push(ScheduledPass {
                kind: FilterPassKind::Scale,
                src0: cur_tex,
                src1: None,
                dst: hop,
                uniform_offset: hop_off,
            });
            (hop, level_slots[i + 1])
        } else {
            (cur_tex, level_slots[i + 1])
        };
        let u_off = staging.push_scale(
            level_slots[i],
            tex_size_of(target, sizes),
            src_slot,
            edge,
            false,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Scale,
            src0: read_tex,
            src1: None,
            dst: target,
            uniform_offset: u_off,
        });
        cur_tex = target;
    }
}

#[allow(clippy::too_many_arguments)]
fn schedule_direct_separable_blur(
    src: TexRole,
    slot: AtlasSlot,
    dst: TexRole,
    temp: TexRole,
    sigma_x: f32,
    sigma_y: f32,
    edge: EdgeMode,
    sizes: PoolSizes,
    staging: &mut UniformStaging,
    out: &mut Vec<ScheduledPass>,
) {
    let mut push_axis = |in_role: TexRole, out_role: TexRole, dir: (f32, f32), sigma: f32| {
        let radius = (3.0 * sigma).ceil().clamp(1.0, 48.0) as i32;
        let u = staging.push_blur(
            slot,
            tex_size_of(out_role, sizes),
            slot,
            dir,
            sigma,
            radius,
            edge,
        );
        out.push(ScheduledPass {
            kind: FilterPassKind::Blur,
            src0: in_role,
            src1: None,
            dst: out_role,
            uniform_offset: u,
        });
    };
    let (do_x, do_y) = (sigma_x > 1e-4, sigma_y > 1e-4);
    if do_x && do_y {
        push_axis(src, temp, (1.0, 0.0), sigma_x);
        push_axis(temp, dst, (0.0, 1.0), sigma_y);
    } else if do_x {
        push_axis(src, dst, (1.0, 0.0), sigma_x);
    } else if do_y {
        push_axis(src, dst, (0.0, 1.0), sigma_y);
    }
}

/// 将同图集页上互不重叠的多槽位独立 pass 队列按同目标 `TexRole` 贪心合批：
/// - 单个槽位内部严格保持 FIFO 依赖顺序；
/// - 每次批选出就绪队头数量最多的目标 `TexRole`（平局按 `ScratchB -> ScratchC -> ScratchA -> LevelOutput`），
///   每槽位本批最多推进 1 步，确保无写后读与同纹理读写冲突，最大化单次 `RenderPass` 合并度。
pub(super) fn coalesce_independent_slot_passes(
    slot_queues: &[Vec<ScheduledPass>],
) -> Vec<ScheduledPass> {
    let total: usize = slot_queues.iter().map(Vec::len).sum();
    if total == 0 {
        return Vec::new();
    }
    if slot_queues.len() == 1 {
        return slot_queues[0].clone();
    }
    let mut merged = Vec::with_capacity(total);
    let mut heads = vec![0usize; slot_queues.len()];
    const ORDER: [TexRole; 4] = [
        TexRole::ScratchB,
        TexRole::ScratchC,
        TexRole::ScratchA,
        TexRole::LevelOutput,
    ];
    let role_idx = |r: TexRole| match r {
        TexRole::ScratchB => 0,
        TexRole::ScratchC => 1,
        TexRole::ScratchA => 2,
        TexRole::LevelOutput => 3,
    };
    while merged.len() < total {
        let mut counts = [0usize; 4];
        for (q, &h) in slot_queues.iter().zip(heads.iter()) {
            if let Some(p) = q.get(h) {
                counts[role_idx(p.dst)] += 1;
            }
        }
        let mut best_i = 0usize;
        for i in 1..4 {
            if counts[i] > counts[best_i] {
                best_i = i;
            }
        }
        if counts[best_i] == 0 {
            break;
        }
        let target_role = ORDER[best_i];
        for (q, h) in slot_queues.iter().zip(heads.iter_mut()) {
            if let Some(&p) = q.get(*h)
                && p.dst == target_role
            {
                merged.push(p);
                *h += 1;
            }
        }
    }
    merged
}
