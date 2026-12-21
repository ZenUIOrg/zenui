//! 基于 [`ClipTree`] 的 LCA 裁剪栈（[`ActiveClipStack`]）与面向 `vello_gpu 0.4.0` 的泛化 N 层裁剪屏障（[`ClipBarrier`]）。
//!
//! 关键 `vello_gpu 0.4.0` 机械契约：
//! 1. 非隔离裁剪（`push_clip_rect` / `push_clip_path`）在 CPU `ClipContext` 上维护，零 GPU 纹理；
//!    当栈内全为轴对齐矩形时保留 `RecordedDraw::Rect` 快路径；
//! 2. 滤镜层 `push_filter_layer` 触发 `push_root_viewport`，会把所有未弹出的 `raw_clips` 重放到滤镜源
//!    `ClipContext` 中导致模糊前源内容被裁切变暗；同时 `push_layer(Some(clip), ..., Some(filter))`
//!    在 `source_shift != (0, 0)` 时发生坐标偏移错位；
//! 3. 因此进入任意滤镜层（S03 模糊阴影或 S05 `filter`）前，[`ClipBarrier`] 将当前全部 `N` 层 `raw_clips`
//!    （及可选局部附加裁剪 `extra_clip`，如外阴影 `EvenOdd` 挖空路径）烘焙进**单个**非滤镜 `Regular`
//!    `push_clip_layer`，清空 `raw_clips` 后再压入滤镜层；退出滤镜层后依次弹出并原样恢复 `raw_clips`。

use vello_gpu::filter_effects::Filter;
use vello_gpu::kurbo::{Affine, BezPath, Rect as KurboRect, Shape};
use vello_gpu::peniko::Fill;

use crate::layout::geometry::Rect;
use crate::scene::{ClipId, ClipShape, ClipTree, EffectId, TransformTree};

use super::shape::build_rounded_rect_path;

/// 压入 `vello_gpu::Scene` 的单条 `raw_clips` 记录（用于退出滤镜屏障后原样恢复）。
#[derive(Clone)]
pub(crate) struct PushedRawClip {
    pub(crate) clip_id: ClipId,
    pub(crate) transform: Affine,
    pub(crate) shape: RawClipKind,
    pub(crate) fill_rule: Fill,
}

#[derive(Clone)]
pub(crate) enum RawClipKind {
    Rect(KurboRect),
    Path(BezPath),
}

impl RawClipKind {
    pub(crate) fn to_path(&self) -> BezPath {
        match self {
            Self::Rect(r) => r.to_path(0.1),
            Self::Path(p) => p.clone(),
        }
    }
}

/// 局部附加裁剪（如外阴影 `EvenOdd` 边框挖空路径或内阴影圆角内盒路径）。
pub(crate) struct ExtraClip<'a> {
    pub(crate) transform: Affine,
    pub(crate) path: &'a BezPath,
    pub(crate) fill_rule: Fill,
}

/// 供 `ActiveClipStack` 区分底层固定裁剪与元素临时裁剪的哨兵句柄。
const PINNED_CLIP_ID: ClipId = ClipId(u32::MAX - 1);
const EPHEMERAL_CLIP_ID: ClipId = ClipId(u32::MAX);

/// 跟踪当前已压入 `vello_gpu::Scene` `raw_clips` 栈的 [`ClipTree`] 节点链。
pub(crate) struct ActiveClipStack {
    /// 当前逻辑裁剪目标（位于 `ClipTree`）。
    current_clip: ClipId,
    /// 实际已压入 `vello_gpu::Scene` 的 `raw_clips` 条目（跳过已被外层 `EffectNode` 图层烘焙的 `clip-path`）。
    pushed: Vec<PushedRawClip>,
    /// 位于 `pushed` 最底层、跨越 [`Self::clear`] 仍保持生效的固定裁剪数量（如离屏滤镜图集 slot 边界）。
    pinned_count: usize,
    /// 当前打开且已把自身 `clip-path` 烘焙进 `Regular` 图层的 [`EffectId`] 集合。
    baked_effects: Vec<EffectId>,
    /// 离屏滤镜渲染期间须跳过的祖先裁剪集合（将在滤镜后回贴父场景时施加）。
    ignored_clips: Vec<ClipId>,
    /// 供 LCA 过渡复用的临时路径缓冲（避免逐元素堆分配）。
    scratch_path: Vec<ClipId>,
}

impl ActiveClipStack {
    pub(crate) fn new() -> Self {
        Self {
            current_clip: ClipId::ROOT,
            pushed: Vec::new(),
            pinned_count: 0,
            baked_effects: Vec::new(),
            ignored_clips: Vec::new(),
            scratch_path: Vec::new(),
        }
    }

    /// 压入跨越 [`Self::clear`] 保持生效的底层固定矩形裁剪（供离屏滤镜图集 slot 隔离边界与单矩形局部编码使用，
    /// 并完整纳入 [`Self::with_filter_layer`] 的 N 层裁剪屏障烘焙与恢复流程，杜绝模糊阴影跨区渗色或预模糊裁切）。
    pub(crate) fn push_pinned_rect(&mut self, target: &mut vello_gpu::Scene, rect: KurboRect) {
        debug_assert_eq!(self.pushed.len(), self.pinned_count);
        let shape = RawClipKind::Rect(rect);
        push_raw_clip(target, Affine::IDENTITY, &shape, Fill::NonZero);
        self.pushed.push(PushedRawClip {
            clip_id: PINNED_CLIP_ID,
            transform: Affine::IDENTITY,
            shape,
            fill_rule: Fill::NonZero,
        });
        self.pinned_count += 1;
        target.reset_transform();
        target.set_fill_rule(Fill::NonZero);
    }

    /// 弹出 [`Self::push_pinned_rect`] 压入的底层固定裁剪（须在清空普通裁剪后成对调用）。
    pub(crate) fn pop_pinned(&mut self, target: &mut vello_gpu::Scene) {
        debug_assert!(self.pinned_count > 0);
        debug_assert_eq!(self.pushed.len(), self.pinned_count);
        let popped = self.pushed.pop();
        debug_assert!(popped.is_some_and(|p| p.clip_id == PINNED_CLIP_ID));
        self.pinned_count -= 1;
        target.pop_clip();
    }

    /// 登记需要跳过的祖先裁剪链（包含 `stop_clip` 直至 `ClipId::ROOT`），用于离屏滤镜 pass。
    pub(crate) fn ignore_clip_ancestors(&mut self, clips: &ClipTree, mut stop_clip: ClipId) {
        while stop_clip != ClipId::ROOT {
            self.ignored_clips.push(stop_clip);
            match clips.get(stop_clip).parent {
                Some(p) => stop_clip = p,
                None => break,
            }
        }
    }

    /// 登记一个已将自身 `clip-path` 烘焙进外层 `Regular` 图层的 [`EffectId`]。
    pub(crate) fn push_baked_effect(&mut self, effect_id: EffectId) {
        self.baked_effects.push(effect_id);
    }

    /// 注销离开作用域的烘焙 [`EffectId`]。
    pub(crate) fn pop_baked_effect(&mut self, effect_id: EffectId) {
        let popped = self.baked_effects.pop();
        debug_assert_eq!(popped, Some(effect_id));
    }

    /// 将 `vello_gpu::Scene` 的 `raw_clips` 增量过渡到目标 `target_clip`（基于 `ClipTree` LCA）。
    ///
    /// 始终在调用后重置 `target` 的 `transform` 与 `fill_rule` 为默认值。
    pub(crate) fn sync_to(
        &mut self,
        target: &mut vello_gpu::Scene,
        clips: &ClipTree,
        transforms: &TransformTree,
        window_scale: f32,
        base_transform: Affine,
        target_clip: ClipId,
    ) {
        if self.current_clip == target_clip {
            return;
        }
        let lca = clips.lca(self.current_clip, target_clip);
        // 1. 弹出 `current_clip` 到 `lca`（不含 `lca`）之间的全部已压入 `raw_clips`。
        let mut cursor = self.current_clip;
        while cursor != lca {
            if self.pushed.last().is_some_and(|p| p.clip_id == cursor) {
                target.pop_clip();
                self.pushed.pop();
            }
            cursor = clips.get(cursor).parent.unwrap_or(ClipId::ROOT);
        }
        // 2. 按由浅入深顺序压入 `lca`（不含）到 `target_clip`（含）之间未被外层图层烘焙或跳过的裁剪节点。
        clips.collect_path_below(lca, target_clip, &mut self.scratch_path);
        let scale_affine = base_transform * Affine::scale(f64::from(window_scale));
        for &cid in &self.scratch_path {
            if self.ignored_clips.contains(&cid) {
                continue;
            }
            let node = clips.get(cid);
            if node
                .owner_effect
                .is_some_and(|eff| self.baked_effects.contains(&eff))
            {
                continue;
            }
            let world = transforms.world_with_offset(node.transform_id, node.local_offset);
            let phys_transform = scale_affine * world.to_kurbo();
            let (shape, fill_rule) = match &node.shape {
                ClipShape::Rect(r) => (RawClipKind::Rect(to_kurbo_rect(*r)), Fill::NonZero),
                ClipShape::RoundedRect { rect, radii } => {
                    let kr = to_kurbo_rect(*rect);
                    let kind = if radii.is_zero() {
                        RawClipKind::Rect(kr)
                    } else {
                        RawClipKind::Path(build_rounded_rect_path(kr, *radii))
                    };
                    (kind, Fill::NonZero)
                }
                ClipShape::ClipPath(cp) => (RawClipKind::Path(cp.path.clone()), cp.fill_rule),
            };
            push_raw_clip(target, phys_transform, &shape, fill_rule);
            self.pushed.push(PushedRawClip {
                clip_id: cid,
                transform: phys_transform,
                shape,
                fill_rule,
            });
        }
        target.reset_transform();
        target.set_fill_rule(Fill::NonZero);
        self.current_clip = target_clip;
    }

    /// 弹出全部非固定 `raw_clips`（常用于 `EffectNode` 图层开闭边界与整帧收尾；保留底层固定裁剪）。
    pub(crate) fn clear(&mut self, target: &mut vello_gpu::Scene) {
        while self.pushed.len() > self.pinned_count {
            self.pushed.pop();
            target.pop_clip();
        }
        self.current_clip = ClipId::ROOT;
    }

    /// 临时压入元素自身的非隔离 `overflow` 裁剪（如 `<text-input>` 自身 padding box 裁剪）。
    pub(crate) fn push_ephemeral(
        &mut self,
        target: &mut vello_gpu::Scene,
        transform: Affine,
        shape: RawClipKind,
        fill_rule: Fill,
    ) {
        push_raw_clip(target, transform, &shape, fill_rule);
        self.pushed.push(PushedRawClip {
            clip_id: EPHEMERAL_CLIP_ID,
            transform,
            shape,
            fill_rule,
        });
        target.reset_transform();
        target.set_fill_rule(Fill::NonZero);
    }

    /// 弹出 [`Self::push_ephemeral`] 压入的临时裁剪。
    pub(crate) fn pop_ephemeral(&mut self, target: &mut vello_gpu::Scene) {
        let popped = self.pushed.pop();
        debug_assert!(popped.is_some_and(|p| p.clip_id == EPHEMERAL_CLIP_ID));
        target.pop_clip();
    }

    /// 在泛化 N 层裁剪屏障保护下执行单个 `vello_gpu` 滤镜层（S03 模糊阴影或 S05 滤镜链单元）。
    ///
    /// - 当 `self.pushed` 与 `extra` 均为空时：零额外 `Regular` 图层，直接压入 `Filter` 层；
    /// - 当存在 `extra` 或 `self.pushed` 非空时：用 1 个 `Regular` `push_clip_layer` 将全部
    ///   `N` 层 `raw_clips`（及 `extra`）精确交集成 `LayerClip`，弹出全部 `N` 层 `raw_clips`
    ///   使滤镜层内部以空 `raw_clips` 运行，执行 `draw_inside_filter` 后逆序弹出并原样恢复 `raw_clips`。
    pub(crate) fn with_filter_layer<E>(
        &self,
        target: &mut vello_gpu::Scene,
        item_transform: Affine,
        filter: Filter,
        extra: Option<ExtraClip<'_>>,
        draw_inside_filter: impl FnOnce(&mut vello_gpu::Scene) -> Result<(), E>,
    ) -> Result<(), E> {
        let n = self.pushed.len();
        let has_clip_layer = extra.is_some() || n > 0;
        if let Some(ex) = extra {
            // 保留全部 N 层 `raw_clips`，`push_clip_layer` 自动与 `existing_clip = C_1 ∩ ... ∩ C_N` 相交。
            target.set_transform(ex.transform);
            target.set_fill_rule(ex.fill_rule);
            target.push_clip_layer(ex.path);
            target.reset_transform();
            target.set_fill_rule(Fill::NonZero);
            for _ in 0..n {
                target.pop_clip();
            }
        } else if n > 0 {
            // 弹出最内层 `C_N` 后，`existing_clip` 恰为 `C_1 ∩ ... ∩ C_{N-1}`；
            // 再用 `C_N` 压入 `Regular` `push_clip_layer` 得到精确 `C_1 ∩ ... ∩ C_N`，无需全视口回退。
            let last = &self.pushed[n - 1];
            target.pop_clip();
            target.set_transform(last.transform);
            target.set_fill_rule(last.fill_rule);
            let path = last.shape.to_path();
            target.push_clip_layer(&path);
            target.reset_transform();
            target.set_fill_rule(Fill::NonZero);
            for _ in 0..(n - 1) {
                target.pop_clip();
            }
        }

        // `vello_gpu` 在 `push_filter_layer` 时按当前 `effective_path_transform` 换算滤镜物理缩放，
        // 因此必须在压入滤镜层之前设置 `item_transform`。
        target.set_transform(item_transform);
        target.set_fill_rule(Fill::NonZero);
        target.push_filter_layer(filter);
        let result = draw_inside_filter(target);
        target.pop_layer();

        if has_clip_layer {
            target.pop_layer();
        }
        // 原样恢复全部 `N` 层 `raw_clips`（外层先压，内层后压），再恢复 `item_transform`。
        for clip in &self.pushed {
            push_raw_clip(target, clip.transform, &clip.shape, clip.fill_rule);
        }
        target.set_transform(item_transform);
        target.set_fill_rule(Fill::NonZero);
        result
    }
}

fn push_raw_clip(
    target: &mut vello_gpu::Scene,
    transform: Affine,
    shape: &RawClipKind,
    fill_rule: Fill,
) {
    target.set_transform(transform);
    target.set_fill_rule(fill_rule);
    match shape {
        RawClipKind::Rect(r) => target.push_clip_rect(r),
        RawClipKind::Path(p) => target.push_clip_path(p),
    }
}

fn to_kurbo_rect(r: Rect) -> KurboRect {
    KurboRect::new(
        f64::from(r.x),
        f64::from(r.y),
        f64::from(r.right()),
        f64::from(r.bottom()),
    )
}

#[cfg(test)]
mod tests {
    use vello_gpu::filter_effects::Filter;
    use vello_gpu::kurbo::Shape;

    use super::*;
    use crate::layout::geometry::{Point, Viewport};
    use crate::scene::PropertyTrees;

    #[test]
    fn clip_stack_lca_and_n_clip_barrier_keep_vello_scene_balanced() {
        let mut pt = PropertyTrees::new(Viewport::new(200.0, 200.0, 1.0).unwrap());
        let c1 = pt.clips.push(
            &pt.transforms,
            ClipId::ROOT,
            crate::scene::TransformId::ROOT,
            Point::ZERO,
            ClipShape::Rect(Rect::new(10.0, 10.0, 180.0, 180.0)),
            false,
            None,
        );
        let c2 = pt.clips.push(
            &pt.transforms,
            c1,
            crate::scene::TransformId::ROOT,
            Point::ZERO,
            ClipShape::RoundedRect {
                rect: Rect::new(20.0, 20.0, 100.0, 100.0),
                radii: crate::paint::CornerRadii::uniform(12.0, 12.0),
            },
            false,
            None,
        );
        let c3 = pt.clips.push(
            &pt.transforms,
            c1,
            crate::scene::TransformId::ROOT,
            Point::ZERO,
            ClipShape::Rect(Rect::new(50.0, 50.0, 80.0, 80.0)),
            false,
            None,
        );

        let mut target = vello_gpu::Scene::new(200, 200);
        let mut stack = ActiveClipStack::new();
        stack.sync_to(
            &mut target,
            &pt.clips,
            &pt.transforms,
            1.0,
            Affine::IDENTITY,
            c2,
        );
        assert_eq!(stack.pushed.len(), 2);

        // Run N=2 ClipBarrier both without and with ExtraClip.
        let blur =
            Filter::from_primitive(vello_gpu::filter_effects::FilterPrimitive::gaussian_blur(
                4.0,
                vello_gpu::filter_effects::EdgeMode::None,
            ));
        stack
            .with_filter_layer(
                &mut target,
                Affine::IDENTITY,
                blur.clone(),
                None,
                |s| -> Result<(), ()> {
                    s.fill_rect(&KurboRect::new(30.0, 30.0, 80.0, 80.0));
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(stack.pushed.len(), 2);

        let extra_path = KurboRect::new(25.0, 25.0, 90.0, 90.0).to_path(0.1);
        stack
            .with_filter_layer(
                &mut target,
                Affine::IDENTITY,
                blur,
                Some(ExtraClip {
                    transform: Affine::IDENTITY,
                    path: &extra_path,
                    fill_rule: Fill::EvenOdd,
                }),
                |s| -> Result<(), ()> {
                    s.fill_rect(&KurboRect::new(30.0, 30.0, 80.0, 80.0));
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(stack.pushed.len(), 2);

        // LCA switch c2 -> c3 keeps c1 and swaps c2 for c3.
        stack.sync_to(
            &mut target,
            &pt.clips,
            &pt.transforms,
            1.0,
            Affine::IDENTITY,
            c3,
        );
        assert_eq!(stack.pushed.len(), 2);
        assert_eq!(stack.pushed[0].clip_id, c1);
        assert_eq!(stack.pushed[1].clip_id, c3);

        stack.clear(&mut target);
        assert!(stack.pushed.is_empty());

        // Verify pinned slot clip survives `clear()` and participates in `with_filter_layer` barrier.
        let blur2 =
            Filter::from_primitive(vello_gpu::filter_effects::FilterPrimitive::gaussian_blur(
                4.0,
                vello_gpu::filter_effects::EdgeMode::None,
            ));
        stack.push_pinned_rect(&mut target, KurboRect::new(0.0, 0.0, 80.0, 80.0));
        stack.sync_to(
            &mut target,
            &pt.clips,
            &pt.transforms,
            1.0,
            Affine::IDENTITY,
            c1,
        );
        assert_eq!(stack.pushed.len(), 2);
        stack.clear(&mut target);
        assert_eq!(stack.pushed.len(), 1);
        assert_eq!(stack.pushed[0].clip_id, PINNED_CLIP_ID);
        stack
            .with_filter_layer(
                &mut target,
                Affine::IDENTITY,
                blur2,
                None,
                |s| -> Result<(), ()> {
                    s.fill_rect(&KurboRect::new(10.0, 10.0, 40.0, 40.0));
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(stack.pushed.len(), 1);
        stack.pop_pinned(&mut target);
        assert!(stack.pushed.is_empty());
    }
}
