//! 后端无关的场景绘制汇聚抽象（[`PaintSink`]）与 `vello_gpu` 过渡适配器（`#![forbid(unsafe_code)]`）。
//!
//! 将 `paint` 模块中的全部几何编码、裁剪栈、隔离图层、阴影、渐变与字形录制逻辑从具体的
//! `vello_gpu::Scene` 解耦，仅依赖 `vello_common` 共享几何/色彩/画笔值类型：
//! - [`VelloPaintSink`]：过渡期主适配器，打包 `&mut vello_gpu::Scene` 与 `&mut vello_gpu::Resources`；
//! - [`VelloSceneSink`]：仅几何与渐变的轻量适配器（用于蒙版图层离屏光栅化）；
//! - [`RecordingPaintSink`]（`cfg(test)`）：纯 CPU 记录器，支持无 GPU 单测校验绘制命令与裁剪/图层栈平衡。

use vello_common::color::{AlphaColor, Srgb};
use vello_common::geometry::RectU16;
use vello_common::kurbo::{Affine, BezPath, Rect as KurboRect, Stroke};
use vello_common::peniko::{BlendMode, Fill, Gradient, ImageQuality};

/// 后端无关的外部 GPU 纹理采样区域。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaintTextureRegion {
    /// 采样整张纹理。
    Full,
    /// 采样物理像素半开矩形 `[x0, x1) × [y0, y1)`。
    Rect(RectU16),
}

/// 后端无关的外部纹理绘制源。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaintExternalImage {
    pub(crate) texture_id: u64,
    pub(crate) region: PaintTextureRegion,
    pub(crate) has_transparency: bool,
    pub(crate) alpha: f32,
    pub(crate) quality: ImageQuality,
}

/// 后端无关的绘制画笔。
#[derive(Clone, Debug)]
pub(crate) enum PaintBrush {
    Solid(AlphaColor<Srgb>),
    Gradient(Gradient),
    ExternalImage(PaintExternalImage),
}

impl From<AlphaColor<Srgb>> for PaintBrush {
    #[inline]
    fn from(color: AlphaColor<Srgb>) -> Self {
        Self::Solid(color)
    }
}

impl From<Gradient> for PaintBrush {
    #[inline]
    fn from(gradient: Gradient) -> Self {
        Self::Gradient(gradient)
    }
}

impl From<&Gradient> for PaintBrush {
    #[inline]
    fn from(gradient: &Gradient) -> Self {
        Self::Gradient(gradient.clone())
    }
}

impl From<PaintExternalImage> for PaintBrush {
    #[inline]
    fn from(image: PaintExternalImage) -> Self {
        Self::ExternalImage(image)
    }
}

/// 后端无关的离屏局部滤镜层（当前用于非等径模糊盒阴影与文本阴影）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PaintFilter {
    /// 透明边界高斯模糊（标准差以当前有效路径坐标系下的逻辑像素计）。
    GaussianBlur { std_deviation: f32 },
}

/// 后端无关的字形批次绘制参数。
pub(crate) struct PaintGlyphRun<'a> {
    pub(crate) font: &'a parley::FontData,
    pub(crate) font_size: f32,
    pub(crate) normalized_coords: &'a [i16],
    pub(crate) hint: bool,
    pub(crate) atlas_cache: bool,
    pub(crate) skew_tan: Option<f64>,
    pub(crate) embolden: bool,
    pub(crate) aliased: bool,
}

/// 后端无关的字形绘制部分跳过报告（对应 `glifo::GlyphRenderError`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GlyphDrawError {
    pub(crate) first_skipped_index: usize,
    pub(crate) skipped_count: usize,
}

/// 后端无关的 2D 场景绘制汇聚接口。
///
/// 过渡期由 [`VelloPaintSink`] / [`VelloSceneSink`] 承接至 `vello_gpu`，
/// 后续阶段可直接对接原生内联 `SparseStrips` 与直绘渲染图而无需重写 `paint` 编码逻辑。
pub(crate) trait PaintSink {
    /// 目标场景的物理像素宽度。
    fn width(&self) -> u16;

    /// 目标场景的物理像素高度。
    fn height(&self) -> u16;

    /// 设置当前几何变换矩阵。
    fn set_transform(&mut self, transform: Affine);

    /// 重置当前几何变换为单位矩阵。
    fn reset_transform(&mut self);

    /// 设置当前画笔变换矩阵。
    fn set_paint_transform(&mut self, transform: Affine);

    /// 重置当前画笔变换为单位矩阵。
    fn reset_paint_transform(&mut self);

    /// 设置后续路径填充与裁剪使用的填充规则。
    fn set_fill_rule(&mut self, fill_rule: Fill);

    /// 设置后续描边操作使用的笔触样式。
    fn set_stroke(&mut self, stroke: Stroke);

    /// 设置当前填充/描边画笔。
    fn set_brush(&mut self, brush: PaintBrush);

    /// 便捷入口：接受任意可转换为 [`PaintBrush`] 的画笔（颜色、渐变或外部纹理）。
    #[inline]
    fn set_paint(&mut self, paint: impl Into<PaintBrush>)
    where
        Self: Sized,
    {
        self.set_brush(paint.into());
    }

    /// 压入非隔离矩形裁剪。
    fn push_clip_rect(&mut self, rect: &KurboRect);

    /// 压入非隔离路径裁剪（受当前变换与填充规则约束）。
    fn push_clip_path(&mut self, path: &BezPath);

    /// 弹出最近压入的非隔离裁剪。
    fn pop_clip(&mut self);

    /// 压入隔离合成图层（可选路径裁剪、混合模式与组不透明度）。
    fn push_layer(
        &mut self,
        clip_path: Option<&BezPath>,
        blend_mode: Option<BlendMode>,
        opacity: Option<f32>,
    );

    /// 压入带路径裁剪的常规隔离图层（用于滤镜裁剪屏障）。
    fn push_clip_layer(&mut self, clip_path: &BezPath);

    /// 压入混合模式图层。
    fn push_blend_layer(&mut self, blend_mode: BlendMode);

    /// 压入不透明度图层。
    fn push_opacity_layer(&mut self, opacity: f32);

    /// 压入离屏局部滤镜图层。
    fn push_filter_layer(&mut self, filter: PaintFilter);

    /// 弹出最近压入的图层。
    fn pop_layer(&mut self);

    /// 填充轴对齐矩形（受当前变换与画笔约束）。
    fn fill_rect(&mut self, rect: &KurboRect);

    /// 填充矢量路径（受当前变换、填充规则与画笔约束）。
    fn fill_path(&mut self, path: &BezPath);

    /// 描边矩形（受当前变换、笔触与画笔约束）。
    fn stroke_rect(&mut self, rect: &KurboRect);

    /// 描边矢量路径（受当前变换、笔触与画笔约束）。
    fn stroke_path(&mut self, path: &BezPath);

    /// 在指定边界路径内解析绘制等径圆角高斯模糊阴影（外阴影或内阴影）。
    fn fill_blurred_rounded_rect_in(
        &mut self,
        shape: &BezPath,
        rect: &KurboRect,
        radius: f32,
        std_dev: f32,
        inset: bool,
    );

    /// 绘制一组定位字形；无法光栅化的字形返回跳过索引与数量供调用方补绘确定性占位符。
    fn fill_glyphs(
        &mut self,
        params: &PaintGlyphRun<'_>,
        glyphs: &[glifo::Glyph],
    ) -> Result<(), GlyphDrawError>;

    /// 探针探测批量跳过时具体失败的候选字形下标（最多收集 `max_skipped` 个）。
    fn probe_skipped_glyphs(
        &mut self,
        item_transform: Affine,
        params: &PaintGlyphRun<'_>,
        candidates: &[glifo::Glyph],
        max_skipped: usize,
        out_indices: &mut Vec<usize>,
    );
}

fn apply_vello_brush(scene: &mut vello_gpu::Scene, brush: PaintBrush) {
    match brush {
        PaintBrush::Solid(color) => scene.set_paint(color),
        PaintBrush::Gradient(gradient) => scene.set_paint(gradient),
        PaintBrush::ExternalImage(img) => {
            let region = match img.region {
                PaintTextureRegion::Full => vello_gpu::TextureRegion::Full,
                PaintTextureRegion::Rect(r) => vello_gpu::TextureRegion::Rect(r),
            };
            scene.set_paint(vello_gpu::peniko::ImageBrush {
                image: vello_gpu::ImageSource::external_texture(
                    vello_gpu::TextureId(img.texture_id),
                    region,
                    img.has_transparency,
                ),
                sampler: vello_gpu::peniko::ImageSampler {
                    alpha: img.alpha,
                    quality: img.quality,
                    ..Default::default()
                },
            });
        }
    }
}

fn apply_vello_filter_layer(scene: &mut vello_gpu::Scene, filter: PaintFilter) {
    match filter {
        PaintFilter::GaussianBlur { std_deviation } => {
            let vf = vello_gpu::filter_effects::Filter::from_primitive(
                vello_gpu::filter_effects::FilterPrimitive::gaussian_blur(
                    std_deviation,
                    vello_gpu::filter_effects::EdgeMode::None,
                ),
            );
            scene.push_filter_layer(vf);
        }
    }
}

/// 单源 `FontEmbolden` 逻辑像素扩张量（供 `VelloPaintSink` 与原生 `SdfMaskAtlas` 共享，确保任意 DPI 缩放一致）。
#[inline]
pub(crate) fn font_embolden_logical_amount(logical_font_size: f32) -> f64 {
    (f64::from(logical_font_size) * 0.02).clamp(0.25, 2.0)
}

fn run_vello_glyphs(
    scene: &mut vello_gpu::Scene,
    resources: &mut vello_gpu::Resources,
    params: &PaintGlyphRun<'_>,
    glyphs: &[glifo::Glyph],
) -> Result<(), GlyphDrawError> {
    if params.aliased {
        scene.set_aliasing_threshold(Some(128));
    }
    let iter = glyphs.iter().copied();
    let embolden = if params.embolden {
        let amt = font_embolden_logical_amount(params.font_size);
        glifo::FontEmbolden::new(vello_common::kurbo::Diagonal2::new(amt, amt))
    } else {
        glifo::FontEmbolden::default()
    };
    let builder = scene
        .glyph_run(resources, params.font)
        .font_size(params.font_size)
        .normalized_coords(params.normalized_coords)
        .font_embolden(embolden)
        .hint(params.hint)
        .atlas_cache(params.atlas_cache);
    let result = if let Some(tan) = params.skew_tan {
        builder
            .glyph_transform(Affine::skew(-tan, 0.0))
            .fill_glyphs(iter)
    } else {
        builder.fill_glyphs(iter)
    };
    if params.aliased {
        scene.set_aliasing_threshold(None);
    }
    result.map_err(|error| GlyphDrawError {
        first_skipped_index: error.first_skipped.index,
        skipped_count: error.skipped_count,
    })
}

/// 过渡期 `vello_gpu` 场景 + 资源池适配器（实现 [`PaintSink`]）。
pub(crate) struct VelloPaintSink<'a> {
    scene: &'a mut vello_gpu::Scene,
    resources: &'a mut vello_gpu::Resources,
}

impl<'a> VelloPaintSink<'a> {
    #[inline]
    pub(crate) fn new(
        scene: &'a mut vello_gpu::Scene,
        resources: &'a mut vello_gpu::Resources,
    ) -> Self {
        Self { scene, resources }
    }
}

impl PaintSink for VelloPaintSink<'_> {
    #[inline]
    fn width(&self) -> u16 {
        self.scene.width()
    }

    #[inline]
    fn height(&self) -> u16 {
        self.scene.height()
    }

    #[inline]
    fn set_transform(&mut self, transform: Affine) {
        self.scene.set_transform(transform);
    }

    #[inline]
    fn reset_transform(&mut self) {
        self.scene.reset_transform();
    }

    #[inline]
    fn set_paint_transform(&mut self, transform: Affine) {
        self.scene.set_paint_transform(transform);
    }

    #[inline]
    fn reset_paint_transform(&mut self) {
        self.scene.reset_paint_transform();
    }

    #[inline]
    fn set_fill_rule(&mut self, fill_rule: Fill) {
        self.scene.set_fill_rule(fill_rule);
    }

    #[inline]
    fn set_stroke(&mut self, stroke: Stroke) {
        self.scene.set_stroke(stroke);
    }

    #[inline]
    fn set_brush(&mut self, brush: PaintBrush) {
        apply_vello_brush(self.scene, brush);
    }

    #[inline]
    fn push_clip_rect(&mut self, rect: &KurboRect) {
        self.scene.push_clip_rect(rect);
    }

    #[inline]
    fn push_clip_path(&mut self, path: &BezPath) {
        self.scene.push_clip_path(path);
    }

    #[inline]
    fn pop_clip(&mut self) {
        self.scene.pop_clip();
    }

    #[inline]
    fn push_layer(
        &mut self,
        clip_path: Option<&BezPath>,
        blend_mode: Option<BlendMode>,
        opacity: Option<f32>,
    ) {
        self.scene
            .push_layer(clip_path, blend_mode, opacity, None, None);
    }

    #[inline]
    fn push_clip_layer(&mut self, clip_path: &BezPath) {
        self.scene.push_clip_layer(clip_path);
    }

    #[inline]
    fn push_blend_layer(&mut self, blend_mode: BlendMode) {
        self.scene.push_blend_layer(blend_mode);
    }

    #[inline]
    fn push_opacity_layer(&mut self, opacity: f32) {
        self.scene.push_opacity_layer(opacity);
    }

    #[inline]
    fn push_filter_layer(&mut self, filter: PaintFilter) {
        apply_vello_filter_layer(self.scene, filter);
    }

    #[inline]
    fn pop_layer(&mut self) {
        self.scene.pop_layer();
    }

    #[inline]
    fn fill_rect(&mut self, rect: &KurboRect) {
        self.scene.fill_rect(rect);
    }

    #[inline]
    fn fill_path(&mut self, path: &BezPath) {
        self.scene.fill_path(path);
    }

    #[inline]
    fn stroke_rect(&mut self, rect: &KurboRect) {
        self.scene.stroke_rect(rect);
    }

    #[inline]
    fn stroke_path(&mut self, path: &BezPath) {
        self.scene.stroke_path(path);
    }

    #[inline]
    fn fill_blurred_rounded_rect_in(
        &mut self,
        shape: &BezPath,
        rect: &KurboRect,
        radius: f32,
        std_dev: f32,
        inset: bool,
    ) {
        self.scene
            .fill_blurred_rounded_rect_in(shape, rect, radius, std_dev, inset);
    }

    fn fill_glyphs(
        &mut self,
        params: &PaintGlyphRun<'_>,
        glyphs: &[glifo::Glyph],
    ) -> Result<(), GlyphDrawError> {
        run_vello_glyphs(self.scene, self.resources, params, glyphs)
    }

    fn probe_skipped_glyphs(
        &mut self,
        item_transform: Affine,
        params: &PaintGlyphRun<'_>,
        candidates: &[glifo::Glyph],
        max_skipped: usize,
        out_indices: &mut Vec<usize>,
    ) {
        if max_skipped == 0 || candidates.is_empty() {
            return;
        }
        let mut probe = vello_gpu::Scene::new(1, 1);
        let mut remaining = max_skipped;
        for (idx, &glyph) in candidates.iter().enumerate() {
            probe.set_transform(item_transform);
            if run_vello_glyphs(&mut probe, self.resources, params, &[glyph]).is_err() {
                out_indices.push(idx);
                remaining -= 1;
                if remaining == 0 {
                    break;
                }
            }
            probe.reset();
        }
    }
}

/// 仅包装 `vello_gpu::Scene` 的无字形轻量适配器（用于蒙版图层离屏光栅化）。
pub(crate) struct VelloSceneSink<'a> {
    scene: &'a mut vello_gpu::Scene,
}

impl<'a> VelloSceneSink<'a> {
    #[inline]
    pub(crate) fn new(scene: &'a mut vello_gpu::Scene) -> Self {
        Self { scene }
    }
}

impl PaintSink for VelloSceneSink<'_> {
    #[inline]
    fn width(&self) -> u16 {
        self.scene.width()
    }

    #[inline]
    fn height(&self) -> u16 {
        self.scene.height()
    }

    #[inline]
    fn set_transform(&mut self, transform: Affine) {
        self.scene.set_transform(transform);
    }

    #[inline]
    fn reset_transform(&mut self) {
        self.scene.reset_transform();
    }

    #[inline]
    fn set_paint_transform(&mut self, transform: Affine) {
        self.scene.set_paint_transform(transform);
    }

    #[inline]
    fn reset_paint_transform(&mut self) {
        self.scene.reset_paint_transform();
    }

    #[inline]
    fn set_fill_rule(&mut self, fill_rule: Fill) {
        self.scene.set_fill_rule(fill_rule);
    }

    #[inline]
    fn set_stroke(&mut self, stroke: Stroke) {
        self.scene.set_stroke(stroke);
    }

    #[inline]
    fn set_brush(&mut self, brush: PaintBrush) {
        apply_vello_brush(self.scene, brush);
    }

    #[inline]
    fn push_clip_rect(&mut self, rect: &KurboRect) {
        self.scene.push_clip_rect(rect);
    }

    #[inline]
    fn push_clip_path(&mut self, path: &BezPath) {
        self.scene.push_clip_path(path);
    }

    #[inline]
    fn pop_clip(&mut self) {
        self.scene.pop_clip();
    }

    #[inline]
    fn push_layer(
        &mut self,
        clip_path: Option<&BezPath>,
        blend_mode: Option<BlendMode>,
        opacity: Option<f32>,
    ) {
        self.scene
            .push_layer(clip_path, blend_mode, opacity, None, None);
    }

    #[inline]
    fn push_clip_layer(&mut self, clip_path: &BezPath) {
        self.scene.push_clip_layer(clip_path);
    }

    #[inline]
    fn push_blend_layer(&mut self, blend_mode: BlendMode) {
        self.scene.push_blend_layer(blend_mode);
    }

    #[inline]
    fn push_opacity_layer(&mut self, opacity: f32) {
        self.scene.push_opacity_layer(opacity);
    }

    #[inline]
    fn push_filter_layer(&mut self, filter: PaintFilter) {
        apply_vello_filter_layer(self.scene, filter);
    }

    #[inline]
    fn pop_layer(&mut self) {
        self.scene.pop_layer();
    }

    #[inline]
    fn fill_rect(&mut self, rect: &KurboRect) {
        self.scene.fill_rect(rect);
    }

    #[inline]
    fn fill_path(&mut self, path: &BezPath) {
        self.scene.fill_path(path);
    }

    #[inline]
    fn stroke_rect(&mut self, rect: &KurboRect) {
        self.scene.stroke_rect(rect);
    }

    #[inline]
    fn stroke_path(&mut self, path: &BezPath) {
        self.scene.stroke_path(path);
    }

    #[inline]
    fn fill_blurred_rounded_rect_in(
        &mut self,
        shape: &BezPath,
        rect: &KurboRect,
        radius: f32,
        std_dev: f32,
        inset: bool,
    ) {
        self.scene
            .fill_blurred_rounded_rect_in(shape, rect, radius, std_dev, inset);
    }

    fn fill_glyphs(
        &mut self,
        _params: &PaintGlyphRun<'_>,
        glyphs: &[glifo::Glyph],
    ) -> Result<(), GlyphDrawError> {
        debug_assert!(
            false,
            "VelloSceneSink cannot render glyphs without Resources"
        );
        if glyphs.is_empty() {
            Ok(())
        } else {
            Err(GlyphDrawError {
                first_skipped_index: 0,
                skipped_count: glyphs.len(),
            })
        }
    }

    fn probe_skipped_glyphs(
        &mut self,
        _item_transform: Affine,
        _params: &PaintGlyphRun<'_>,
        _candidates: &[glifo::Glyph],
        _max_skipped: usize,
        _out_indices: &mut Vec<usize>,
    ) {
        debug_assert!(
            false,
            "VelloSceneSink cannot probe glyphs without Resources"
        );
    }
}

/// 纯 CPU 测试用 [`PaintSink`] 记录器：无需 GPU 上下文即可校验命令序列与裁剪/图层栈平衡。
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct RecordingPaintSink {
    width: u16,
    height: u16,
    pub(crate) clip_depth: usize,
    pub(crate) max_clip_depth: usize,
    pub(crate) layer_depth: usize,
    pub(crate) max_layer_depth: usize,
    pub(crate) fill_rects: usize,
    pub(crate) fill_paths: usize,
    pub(crate) stroke_rects: usize,
    pub(crate) stroke_paths: usize,
    pub(crate) blurred_rects: usize,
    pub(crate) glyph_runs: usize,
    pub(crate) glyphs_drawn: usize,
    pub(crate) filter_layers: usize,
    pub(crate) external_images: Vec<u64>,
    pub(crate) transform: Affine,
    pub(crate) paint_transform: Affine,
    pub(crate) fill_rule: Fill,
}

#[cfg(test)]
impl RecordingPaintSink {
    pub(crate) fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            transform: Affine::IDENTITY,
            paint_transform: Affine::IDENTITY,
            fill_rule: Fill::NonZero,
            ..Self::default()
        }
    }

    pub(crate) fn is_balanced(&self) -> bool {
        self.clip_depth == 0 && self.layer_depth == 0
    }
}

#[cfg(test)]
impl PaintSink for RecordingPaintSink {
    fn width(&self) -> u16 {
        self.width
    }

    fn height(&self) -> u16 {
        self.height
    }

    fn set_transform(&mut self, transform: Affine) {
        self.transform = transform;
    }

    fn reset_transform(&mut self) {
        self.transform = Affine::IDENTITY;
    }

    fn set_paint_transform(&mut self, transform: Affine) {
        self.paint_transform = transform;
    }

    fn reset_paint_transform(&mut self) {
        self.paint_transform = Affine::IDENTITY;
    }

    fn set_fill_rule(&mut self, fill_rule: Fill) {
        self.fill_rule = fill_rule;
    }

    fn set_stroke(&mut self, _stroke: Stroke) {}

    fn set_brush(&mut self, brush: PaintBrush) {
        if let PaintBrush::ExternalImage(img) = brush {
            self.external_images.push(img.texture_id);
        }
    }

    fn push_clip_rect(&mut self, _rect: &KurboRect) {
        self.clip_depth += 1;
        self.max_clip_depth = self.max_clip_depth.max(self.clip_depth);
    }

    fn push_clip_path(&mut self, _path: &BezPath) {
        self.clip_depth += 1;
        self.max_clip_depth = self.max_clip_depth.max(self.clip_depth);
    }

    fn pop_clip(&mut self) {
        assert!(
            self.clip_depth > 0,
            "RecordingPaintSink clip stack underflow"
        );
        self.clip_depth -= 1;
    }

    fn push_layer(
        &mut self,
        _clip_path: Option<&BezPath>,
        _blend_mode: Option<BlendMode>,
        _opacity: Option<f32>,
    ) {
        self.layer_depth += 1;
        self.max_layer_depth = self.max_layer_depth.max(self.layer_depth);
    }

    fn push_clip_layer(&mut self, _clip_path: &BezPath) {
        self.layer_depth += 1;
        self.max_layer_depth = self.max_layer_depth.max(self.layer_depth);
    }

    fn push_blend_layer(&mut self, _blend_mode: BlendMode) {
        self.layer_depth += 1;
        self.max_layer_depth = self.max_layer_depth.max(self.layer_depth);
    }

    fn push_opacity_layer(&mut self, _opacity: f32) {
        self.layer_depth += 1;
        self.max_layer_depth = self.max_layer_depth.max(self.layer_depth);
    }

    fn push_filter_layer(&mut self, _filter: PaintFilter) {
        self.layer_depth += 1;
        self.max_layer_depth = self.max_layer_depth.max(self.layer_depth);
        self.filter_layers += 1;
    }

    fn pop_layer(&mut self) {
        assert!(
            self.layer_depth > 0,
            "RecordingPaintSink layer stack underflow"
        );
        self.layer_depth -= 1;
    }

    fn fill_rect(&mut self, _rect: &KurboRect) {
        self.fill_rects += 1;
    }

    fn fill_path(&mut self, _path: &BezPath) {
        self.fill_paths += 1;
    }

    fn stroke_rect(&mut self, _rect: &KurboRect) {
        self.stroke_rects += 1;
    }

    fn stroke_path(&mut self, _path: &BezPath) {
        self.stroke_paths += 1;
    }

    fn fill_blurred_rounded_rect_in(
        &mut self,
        _shape: &BezPath,
        _rect: &KurboRect,
        _radius: f32,
        _std_dev: f32,
        _inset: bool,
    ) {
        self.blurred_rects += 1;
    }

    fn fill_glyphs(
        &mut self,
        _params: &PaintGlyphRun<'_>,
        glyphs: &[glifo::Glyph],
    ) -> Result<(), GlyphDrawError> {
        self.glyph_runs += 1;
        self.glyphs_drawn += glyphs.len();
        Ok(())
    }

    fn probe_skipped_glyphs(
        &mut self,
        _item_transform: Affine,
        _params: &PaintGlyphRun<'_>,
        _candidates: &[glifo::Glyph],
        _max_skipped: usize,
        _out_indices: &mut Vec<usize>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use zenui_presentation::{
        Appearance, NodeId, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement,
        SnapshotNode, SnapshotSemantics, SnapshotText, SnapshotValue,
    };
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, Sheet, SheetRef,
    };
    use zenui_style::theme::Theme;

    use super::*;
    use crate::layout::geometry::Viewport;
    use crate::paint::{MAX_FRAME_BG_TILES, PaintCache, encode};
    use crate::scene::{InteractionPaths, Scene, SceneEnv};

    #[test]
    fn paint_encode_to_recording_sink_keeps_clips_and_layers_balanced_without_gpu() {
        let css = "\
            [data-k=\"root\"] { width: 200px; height: 120px; }\n\
            [data-k=\"card\"] { width: 140px; height: 60px; overflow: hidden; opacity: 0.75; border: 2px solid rgb(10, 20, 30); border-radius: 8px; background: linear-gradient(90deg, rgb(255, 0, 0), rgb(0, 0, 255)); box-shadow: 0px 4px 8px rgba(0, 0, 0, 0.3); }\n";
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("parse css");
        let sref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern css"));
        let mut compose = ComposeInput::new();
        compose.push_scope(sref);
        let styles = Compose::run(compose).expect("compose");

        let nid = |raw: u32| NodeId::mint(1, NodeRef::new(raw, 1).expect("node ref"));
        let attr =
            |k: &'static str, v: &str| SnapshotAttr::new(k, SnapshotValue::Text(v.to_owned()));

        let text_el = SnapshotNode::Element(
            SnapshotElement::new(
                nid(3),
                "text",
                Vec::new(),
                None,
                SnapshotSemantics::default(),
                vec![SnapshotNode::Text(SnapshotText::new(
                    nid(4).presentation_key(),
                    String::from("PaintSink CPU Test"),
                ))],
            )
            .with_style_set(styles),
        );
        let card = SnapshotNode::Element(
            SnapshotElement::new(
                nid(2),
                "view",
                vec![attr("data-k", "card")],
                None,
                SnapshotSemantics::default(),
                vec![text_el],
            )
            .with_style_set(styles),
        );
        let root = SnapshotNode::Element(
            SnapshotElement::new(
                nid(1),
                "view",
                vec![attr("data-k", "root")],
                None,
                SnapshotSemantics::default(),
                vec![card],
            )
            .with_style_set(styles),
        );
        let snap = PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1);
        let env = SceneEnv::default().with_theme(Theme::light());
        let vp = Viewport::new(200.0, 120.0, 1.0).expect("viewport");
        let scene =
            Scene::build_with(&snap, vp, &env, &InteractionPaths::default()).expect("scene");

        let mut cache = PaintCache::new();
        cache.prepare(&scene);
        let frame = cache.frame().expect("prepared frame");

        let mut sink = RecordingPaintSink::new(200, 120);
        let mut tile_budget = MAX_FRAME_BG_TILES;
        let stats = encode(
            frame,
            1.0,
            frame.palette,
            (4096, 4096),
            &HashMap::new(),
            &HashMap::new(),
            None,
            &mut tile_budget,
            &mut sink,
        )
        .expect("encode into RecordingPaintSink");

        assert!(sink.is_balanced(), "clips and layers must balance cleanly");
        assert!(stats.ops_encoded > 0);
        assert!(sink.fill_rects + sink.fill_paths > 0);
        assert!(sink.glyph_runs > 0 && sink.glyphs_drawn > 0);
        assert!(sink.max_clip_depth > 0);
        assert!(sink.max_layer_depth > 0);
        assert!(sink.blurred_rects > 0);
    }
}
