//! Stage 4A-1 门禁验证：
//! 1. 分轨能量守恒双源 LCD 文本与极性感知 Stem Darkening LUT（`LegacySrgb8` + `LinearExtendedFP16`、
//!    P3 负通道、HDR `> 1.0`、半透明 `F_a < 1`、子像素裁剪、同设备 RGB vs BGR 跨屏空间重排不翻转前景色，
//!    以及 `SubpixelLayout::Unknown`/`VerticalRgb` 静态门控回退）；
//! 2. 公有领域 `Slug` GPU 二次贝塞尔直接矢量文本（`> 64 ppem` 巨幅标题、任意角度旋转内联 Tier-0 SDF、
//!    跨字号零图集增长、隔离不透明度组与 `Rgba16Float` 端到端渲染）；
//! 3. 时域稳定场景空间 IGN -> 零均值 TPDF `[-0.5/255, +0.5/255]` 8-bit 梯度抖动（打破浅梯度色带、
//!    跨帧 0-LSB 静态稳定、全帧与 `PersistentTarget` 局部提交 0-LSB 对等，且严格排除纯色、常量渐变与锐利文本）。

use std::sync::Arc;

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_presentation::{
    NodeRef, PresentationSnapshot, SnapshotElement, SnapshotNode, SnapshotSemantics, SnapshotText,
};
use zenui_render::gpu::aot_shaders;
use zenui_render::zenui_gpu::{
    AddressMode, BindGroupDescriptor, BindSlotEntry, BindSlotResource, BindingSlotKind, BlendMode,
    BufferDescriptor, BufferUsages, ClearColor, ColorAttachment, ColorTargetState, ColorWrites,
    CommandRecorder, Extent3d, FilterMode, LiveResourceCounts, LoadOp, Origin3d, PrimitiveTopology,
    RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor, SamplerDescriptor,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, StoreOp, SubpixelLayout, TargetOpacityClass, TextureCopyOrigin,
    TextureDataLayout, TextureDescriptor, TextureFormat, TextureUsages, TextureViewDescriptor,
    VertexAttribute, VertexBufferLayout, VertexFormat, VertexStepMode,
};
use zenui_render::{
    FontAsset, GpuContext, GpuRenderer, InteractionPaths, PaintCache, PersistentTarget,
    RenderTargetConfig, Scene, SceneCache, SceneEnv, TextAssets, Viewport,
};
use zenui_test_support::TUFFY;

use super::{context, gpu_inline_css, render_persistent};

fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1) << 31;
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x3ff);
    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127_u32 - 14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3ff;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | (0xff << 23) | (mant << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

fn read_fp16_pixel(bytes: &[u8], bytes_per_row: u32, x: u32, y: u32) -> [f32; 4] {
    let off = (y * bytes_per_row + x * 8) as usize;
    [
        f16_bits_to_f32(u16::from_le_bytes([bytes[off], bytes[off + 1]])),
        f16_bits_to_f32(u16::from_le_bytes([bytes[off + 2], bytes[off + 3]])),
        f16_bits_to_f32(u16::from_le_bytes([bytes[off + 4], bytes[off + 5]])),
        f16_bits_to_f32(u16::from_le_bytes([bytes[off + 6], bytes[off + 7]])),
    ]
}

fn white_env() -> SceneEnv {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("bg");
    theme
        .set(
            TokenId::Color(ColorToken::Foreground),
            TokenValue::Color([0, 0, 0, 255]),
        )
        .expect("fg");
    SceneEnv::default().with_theme(theme)
}

fn black_env() -> SceneEnv {
    let mut theme = Theme::dark();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([0, 0, 0, 255]),
        )
        .expect("bg");
    theme
        .set(
            TokenId::Color(ColorToken::Foreground),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("fg");
    SceneEnv::default().with_theme(theme)
}

fn tuffy_assets() -> TextAssets {
    TextAssets::new("Tuffy")
        .with_font(FontAsset::new(Arc::from(TUFFY)))
        .with_system_fallback(false)
}

fn css_text_snapshot(text: &str, css: &str) -> PresentationSnapshot {
    let root_id = NodeId::mint(1, NodeRef::new(1, 1).expect("node ref"));
    let text_id = NodeId::mint(1, NodeRef::new(2, 1).expect("node ref"));
    let el = SnapshotElement::new(
        root_id,
        "text",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        vec![SnapshotNode::Text(SnapshotText::new(
            text_id.presentation_key(),
            text.to_owned(),
        ))],
    )
    .with_inline_decls(gpu_inline_css(css));
    PresentationSnapshot::new(
        vec![SnapshotNode::Element(el)],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    )
}

fn render_scene_rgba(
    ctx: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    w: u16,
    h: u16,
) -> Vec<u8> {
    let dev = ctx.backend_device();
    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4a1 bgra target"),
            u32::from(w),
            u32::from(h),
            TextureFormat::Bgra8Unorm,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("target view");
    renderer.render_to_view(scene, view).expect("render");
    let rb = dev
        .readback_texture(
            tex,
            Extent3d::d2(u32::from(w), u32::from(h)),
            TextureFormat::Bgra8Unorm,
        )
        .expect("readback");
    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    let mut rgba = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            let p = rb.pixel_4(x, y).expect("pixel");
            rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    rgba
}

fn render_scene_fp16(
    ctx: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    w: u16,
    h: u16,
) -> Vec<[f32; 4]> {
    let dev = ctx.backend_device();
    let tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4a1 fp16 target"),
            u32::from(w),
            u32::from(h),
            TextureFormat::Rgba16Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target tex");
    let view = dev
        .create_texture_view(tex, &TextureViewDescriptor::default())
        .expect("target view");
    renderer.render_to_view(scene, view).expect("render fp16");
    let rb = dev
        .readback_texture(
            tex,
            Extent3d::d2(u32::from(w), u32::from(h)),
            TextureFormat::Rgba16Float,
        )
        .expect("readback fp16");
    dev.destroy_texture_view(view);
    dev.destroy_texture(tex);
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h));
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            out.push(read_fp16_pixel(&rb.bytes, rb.bytes_per_row, x, y));
        }
    }
    out
}

/// 辅助：直接经离线 AOT `SDF_LCD_TEXT` 管线与 `BlendMode::DualSourceLcd` 在指定格式目标上绘制单个
/// 1×1 亚像素覆盖率实例并读回中心像素（支持 `Rgba8Unorm` 与 `Rgba16Float`、P3 负值、HDR `> 1.0`）。
#[allow(clippy::too_many_arguments)]
fn run_direct_lcd_probe(
    ctx: &GpuContext,
    format: TextureFormat,
    bg_clear: ClearColor,
    atlas_cov_rgb: [u8; 3],
    fg_color: [f32; 4],
    mode_bits: f32,
    clip_rect: [f32; 4],
) -> [f32; 4] {
    let dev = ctx.backend_device();
    let vp_bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("stage4a1 lcd vp bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: true,
                        min_size: 80,
                    },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: false },
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 64 },
                },
            ],
        })
        .expect("vp bgl");
    let atlas_bgl = dev
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("stage4a1 lcd atlas bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: true },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Sampler,
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Sampler,
                },
            ],
        })
        .expect("atlas bgl");

    const ATTRS: [VertexAttribute; 6] = [
        VertexAttribute {
            format: VertexFormat::Float32x4,
            offset: 0,
            shader_location: 0,
        },
        VertexAttribute {
            format: VertexFormat::Float32x4,
            offset: 16,
            shader_location: 1,
        },
        VertexAttribute {
            format: VertexFormat::Float32x4,
            offset: 32,
            shader_location: 2,
        },
        VertexAttribute {
            format: VertexFormat::Float32x4,
            offset: 48,
            shader_location: 3,
        },
        VertexAttribute {
            format: VertexFormat::Float32x4,
            offset: 64,
            shader_location: 4,
        },
        VertexAttribute {
            format: VertexFormat::Uint32x4,
            offset: 80,
            shader_location: 5,
        },
    ];
    let pipe = dev
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("stage4a1 lcd probe pipe"),
            bind_slot_layouts: &[vp_bgl, atlas_bgl],
            root_constants_bytes: 0,
            shader: ShaderModuleDescriptor {
                label: Some("stage4a1 lcd probe shader"),
                source: ShaderSourcePayload::Aot(aot_shaders::SDF_LCD_TEXT.payload()),
                vertex_entry: Some("vs_lcd_text"),
                fragment_entry: Some("fs_lcd_text"),
                compute_entry: None,
                sha256: Some(aot_shaders::SDF_LCD_TEXT.artifact_sha256),
            },
            vertex_buffers: &[VertexBufferLayout {
                array_stride: 96,
                step_mode: VertexStepMode::Instance,
                attributes: &ATTRS,
            }],
            topology: PrimitiveTopology::TriangleStrip,
            color_targets: &[ColorTargetState {
                format,
                blend: BlendMode::DualSourceLcd,
                write_mask: ColorWrites::ALL,
            }],
            depth_stencil: None,
        })
        .expect("lcd probe pipeline");

    let target_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4a1 lcd probe target"),
            8,
            8,
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("target");
    let target_view = dev
        .create_texture_view(target_tex, &TextureViewDescriptor::default())
        .expect("target view");

    let mask_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4a1 lcd dummy mask"),
            1,
            1,
            TextureFormat::R8Unorm,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("mask");
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: mask_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &[255_u8],
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 1,
            rows_per_image: Some(1),
        },
        Extent3d::d2(1, 1),
    )
    .expect("write mask");
    let mask_view = dev
        .create_texture_view(mask_tex, &TextureViewDescriptor::default())
        .expect("mask view");

    let atlas_tex = dev
        .create_texture(&TextureDescriptor::d2(
            Some("stage4a1 lcd probe atlas"),
            1,
            1,
            TextureFormat::Rgba8Unorm,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        ))
        .expect("atlas");
    dev.write_texture_region(
        TextureCopyOrigin {
            texture: atlas_tex,
            mip_level: 0,
            origin: Origin3d::ZERO,
        },
        &[atlas_cov_rgb[0], atlas_cov_rgb[1], atlas_cov_rgb[2], 255],
        TextureDataLayout {
            offset: 0,
            bytes_per_row: 4,
            rows_per_image: Some(1),
        },
        Extent3d::d2(1, 1),
    )
    .expect("write atlas");
    let atlas_view = dev
        .create_texture_view(atlas_tex, &TextureViewDescriptor::default())
        .expect("atlas view");

    let s_near = dev
        .create_sampler(&SamplerDescriptor {
            label: Some("stage4a1 near"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Nearest,
            min_filter: FilterMode::Nearest,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("s_near");
    let s_lin = dev
        .create_sampler(&SamplerDescriptor {
            label: Some("stage4a1 lin"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: FilterMode::Nearest,
        })
        .expect("s_lin");

    let ubo = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage4a1 vp ubo"),
            size: 256,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        })
        .expect("ubo");
    let mut ubo_bytes = [0u8; 80];
    for (i, v) in [0.25f32, 0.25, 8.0, 8.0].iter().enumerate() {
        ubo_bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    dev.write_buffer(ubo, 0, &ubo_bytes).expect("write ubo");

    let vb = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage4a1 lcd vb"),
            size: 96,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        })
        .expect("vb");
    let mut inst_bytes = Vec::with_capacity(96);
    for v in [
        [0.0f32, 0.0, 8.0, 0.0],
        [0.0, 8.0, 0.0, mode_bits],
        [0.0, 0.0, 1.0, 1.0],
        clip_rect,
        fg_color,
    ] {
        for f in v {
            inst_bytes.extend_from_slice(&f.to_le_bytes());
        }
    }
    inst_bytes.extend_from_slice(&[0_u8; 16]);
    dev.write_buffer(vb, 0, &inst_bytes).expect("write vb");

    let cc_buf = dev
        .create_buffer(&BufferDescriptor {
            label: Some("stage4a1 lcd cc"),
            size: 64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        })
        .expect("cc");
    dev.write_buffer(cc_buf, 0, &[0_u8; 64]).expect("write cc");

    let vp_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("stage4a1 vp bg"),
            layout: vp_bgl,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: ubo,
                        offset: 0,
                        size: Some(80),
                    },
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::TextureView(mask_view),
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Buffer {
                        buffer: cc_buf,
                        offset: 0,
                        size: None,
                    },
                },
            ],
        })
        .expect("vp bg");
    let atlas_bg = dev
        .create_bind_group(&BindGroupDescriptor {
            label: Some("stage4a1 atlas bg"),
            layout: atlas_bgl,
            entries: &[
                BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(atlas_view),
                },
                BindSlotEntry {
                    binding: 1,
                    resource: BindSlotResource::Sampler(s_near),
                },
                BindSlotEntry {
                    binding: 2,
                    resource: BindSlotResource::Sampler(s_lin),
                },
            ],
        })
        .expect("atlas bg");

    let mut rec = dev.create_command_recorder(Some("stage4a1 lcd probe"));
    rec.begin_render_pass(&RenderPassDescriptor {
        label: Some("stage4a1 lcd pass"),
        color_attachments: &[ColorAttachment {
            view: target_view,
            load_op: LoadOp::Clear(bg_clear),
            store_op: StoreOp::Store,
        }],
        depth_stencil_attachment: None,
        opacity_class: TargetOpacityClass::OpaqueScanout,
    });
    rec.set_pipeline(pipe);
    rec.set_bind_slots(0, vp_bg, &[0]);
    rec.set_bind_slots(1, atlas_bg, &[]);
    rec.set_vertex_buffer(0, vb, 0, None);
    rec.draw(0..4, 0..1);
    rec.end_render_pass();
    let cmd = dev.finish_recorder(rec);
    dev.submit(cmd).expect("submit lcd probe");

    let rb = dev
        .readback_texture(target_tex, Extent3d::d2(8, 8), format)
        .expect("readback lcd probe");
    let out = if format == TextureFormat::Rgba16Float {
        read_fp16_pixel(&rb.bytes, rb.bytes_per_row, 4, 4)
    } else {
        let p = rb.pixel_4(4, 4).expect("px");
        [
            f32::from(p[0]) / 255.0,
            f32::from(p[1]) / 255.0,
            f32::from(p[2]) / 255.0,
            f32::from(p[3]) / 255.0,
        ]
    };

    dev.destroy_bind_group(atlas_bg);
    dev.destroy_bind_group(vp_bg);
    dev.destroy_buffer(vb);
    dev.destroy_buffer(cc_buf);
    dev.destroy_buffer(ubo);
    dev.destroy_sampler(s_lin);
    dev.destroy_sampler(s_near);
    dev.destroy_texture_view(atlas_view);
    dev.destroy_texture(atlas_tex);
    dev.destroy_texture_view(mask_view);
    dev.destroy_texture(mask_tex);
    dev.destroy_texture_view(target_view);
    dev.destroy_texture(target_tex);
    dev.destroy_render_pipeline(pipe);
    dev.destroy_bind_slot_layout(atlas_bgl);
    dev.destroy_bind_slot_layout(vp_bgl);
    out
}

#[test]
fn stage4a1_dual_track_lcd_stem_darkening_p3_hdr_translucent_and_bgr_on_same_device() {
    let Some(ctx) = context() else {
        return;
    };
    if !ctx.capabilities().dual_source_blending {
        return;
    }
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    let full_clip = [0.0, 0.0, 8.0, 8.0];
    let white = ClearColor {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };
    let black = ClearColor {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };

    // 1. LinearExtendedFP16 轨（mode_bits = 6 = is_linear_fp16 | contrast_enabled）：
    //    深色前景 Stem Darkening（0.5 覆盖率压暗至 ~0.366）与浅色前景防光晕对称（~0.366），中灰精确对称 0.5。
    let fp16_black_on_white = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        white,
        [128, 128, 128],
        [0.0, 0.0, 0.0, 1.0],
        6.0,
        full_clip,
    );
    assert!(
        (fp16_black_on_white[0] - 0.366).abs() < 0.02,
        "FP16 black-on-white must apply stem darkening (~0.366 < 0.5), got {fp16_black_on_white:?}"
    );
    let fp16_white_on_black = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        black,
        [128, 128, 128],
        [1.0, 1.0, 1.0, 1.0],
        6.0,
        full_clip,
    );
    assert!(
        (fp16_white_on_black[0] - 0.366).abs() < 0.02,
        "FP16 white-on-black must apply anti-bloom (~0.366 < 0.5), got {fp16_white_on_black:?}"
    );
    assert!(
        (fp16_black_on_white[0] - fp16_white_on_black[0]).abs() < 0.01,
        "FP16 dark-on-light and light-on-dark contrast curves must be symmetric"
    );

    // 中灰（sRGB 0.5 -> linear 0.21404）在 50% 覆盖率下精确对称 0.50。
    let lin_mid = 0.21404_f32;
    let fp16_mid_on_black = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        black,
        [128, 128, 128],
        [lin_mid, lin_mid, lin_mid, 1.0],
        6.0,
        full_clip,
    );
    assert!(
        (fp16_mid_on_black[0] - lin_mid * 0.5).abs() < 0.01,
        "FP16 mid-gray must stay symmetric at c_adj=0.5, got {fp16_mid_on_black:?}"
    );

    // 精确端点不变式：cov=0 保持底色不变，cov=1 精确等于前景色。
    let fp16_zero = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        white,
        [0, 0, 0],
        [0.0, 0.0, 0.0, 1.0],
        6.0,
        full_clip,
    );
    assert!((fp16_zero[0] - 1.0).abs() < 1e-3);
    let fp16_full = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        white,
        [255, 255, 255],
        [0.0, 0.0, 0.0, 1.0],
        6.0,
        full_clip,
    );
    assert!(fp16_full[0].abs() < 1e-3);

    // 2. LegacySrgb8 轨（mode_bits = 4 = contrast_enabled）：
    //    亮底黑字略提亮防过黑（~0.549 > 0.5），暗底白字略增重防发虚（~0.549 > 0.5）。
    let srgb_black_on_white = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba8Unorm,
        white,
        [128, 128, 128],
        [0.0, 0.0, 0.0, 1.0],
        4.0,
        full_clip,
    );
    let srgb_white_on_black = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba8Unorm,
        black,
        [128, 128, 128],
        [1.0, 1.0, 1.0, 1.0],
        4.0,
        full_clip,
    );
    assert!(
        (srgb_black_on_white[0] - 0.549).abs() < 0.02,
        "LegacySrgb8 black-on-white expected ~0.549, got {srgb_black_on_white:?}"
    );
    assert!(
        (srgb_white_on_black[0] - 0.549).abs() < 0.02,
        "LegacySrgb8 white-on-black expected ~0.549, got {srgb_white_on_black:?}"
    );

    // 3. Display P3 负通道 + HDR > 1.0 + 半透明 F_a = 0.5 + 子像素裁剪（FP16 零 NaN 与能量守恒）。
    let bg_mid = ClearColor {
        r: 0.2,
        g: 0.4,
        b: 0.6,
        a: 1.0,
    };
    let p3_out = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        bg_mid,
        [255, 128, 0],
        [1.09, -0.05, 0.02, 1.0],
        6.0,
        full_clip,
    );
    assert!(
        p3_out.iter().all(|v| v.is_finite()),
        "P3 must not NaN: {p3_out:?}"
    );
    assert!(
        (p3_out[0] - 1.09).abs() < 0.01,
        "P3 red > 1.0 must stay unclamped, got {}",
        p3_out[0]
    );
    assert!(
        p3_out[1] < 0.25 && p3_out[1] > 0.0,
        "P3 negative green channel must blend energy-conservingly without NaN, got {}",
        p3_out[1]
    );
    assert!(
        (p3_out[2] - 0.6).abs() < 0.01,
        "P3 zero-coverage blue subpixel must preserve destination 0.6, got {}",
        p3_out[2]
    );

    let hdr_out = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        ClearColor {
            r: 0.1,
            g: 0.1,
            b: 0.1,
            a: 1.0,
        },
        [255, 255, 255],
        [3.5, 2.0, 1.5, 1.0],
        6.0,
        full_clip,
    );
    assert!(
        (hdr_out[0] - 3.5).abs() < 0.02
            && (hdr_out[1] - 2.0).abs() < 0.02
            && (hdr_out[2] - 1.5).abs() < 0.02,
        "HDR > 1.0 foreground must not clamp in FP16 dual-source LCD: {hdr_out:?}"
    );

    // 半透明 F_a = 0.5 与子像素半像素裁剪 [4.5, 0.0, 8.0, 8.0]（像素 (4,4) 中心在 4.5 -> 精确 50% 裁剪覆盖）。
    let half_alpha = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        black,
        [255, 255, 255],
        [1.0, 0.5, 0.0, 0.5],
        6.0,
        full_clip,
    );
    assert!(
        (half_alpha[0] - 0.5).abs() < 0.01 && (half_alpha[1] - 0.25).abs() < 0.01,
        "translucent F_a=0.5 must scale alpha_rgb linearly: {half_alpha:?}"
    );
    let subpx_clip = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        black,
        [255, 255, 255],
        [1.0, 1.0, 1.0, 1.0],
        6.0,
        [4.5, 0.0, 8.0, 8.0],
    );
    assert!(
        (subpx_clip[0] - 0.5).abs() < 0.01,
        "subpixel clip_rect cutting pixel center must scale alpha_rgb by 0.5: {subpx_clip:?}"
    );

    // 4. 同一 RenderDevice 上 RGB（mode_bits = 6）vs BGR（mode_bits = 7）：
    //    仅重排空间覆盖率 .bgr，绝不重排纯红/纯蓝前景色！
    let red_on_rgb = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        black,
        [255, 128, 0],
        [1.0, 0.0, 0.0, 1.0],
        6.0,
        full_clip,
    );
    let red_on_bgr = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        black,
        [255, 128, 0],
        [1.0, 0.0, 0.0, 1.0],
        7.0,
        full_clip,
    );
    assert!(
        red_on_rgb[0] > 0.99 && red_on_rgb[2] < 0.01,
        "pure red on RGB with left=1 must illuminate R only: {red_on_rgb:?}"
    );
    assert!(
        red_on_bgr[0] < 0.01 && red_on_bgr[2] < 0.01,
        "pure red on BGR with left=1/right=0 must NOT turn blue: {red_on_bgr:?}"
    );
    let blue_on_bgr = run_direct_lcd_probe(
        &ctx,
        TextureFormat::Rgba16Float,
        black,
        [255, 128, 0],
        [0.0, 0.0, 1.0, 1.0],
        7.0,
        full_clip,
    );
    assert!(
        blue_on_bgr[2] > 0.99 && blue_on_bgr[0] < 0.01,
        "pure blue on BGR with left=1 must illuminate B only: {blue_on_bgr:?}"
    );

    // 5. 端到端 GpuRenderer：同设备同时渲染 Bgra8Unorm（LegacySrgb8）与 Rgba16Float（LinearExtendedFP16）
    //    上的 RGB/BGR LCD 文本，并验证 Unknown / VerticalRgb 静态门控不进入 LCD 图集。
    {
        let mut cache = SceneCache::with_text_assets(tuffy_assets()).expect("cache");
        let snap_light = css_text_snapshot(
            "Hamburgefonstiv",
            "width: 240px; height: 48px; background-color: #ffffff; color: #000000; font-size: 20px",
        );
        let snap_dark = css_text_snapshot(
            "Hamburgefonstiv",
            "width: 240px; height: 48px; background-color: #000000; color: #ffffff; font-size: 20px",
        );
        let vp = Viewport::new(240.0, 48.0, 1.0).expect("vp");
        let sc_light = Scene::build_cached(
            &snap_light,
            vp,
            &white_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc_light");
        let sc_dark = Scene::build_cached(
            &snap_dark,
            vp,
            &black_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc_dark");

        let mut r_fp16_rgb = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Rgba16Float, 240, 48)
                .expect("fp16 cfg")
                .with_subpixel_layout(SubpixelLayout::Rgb),
        );
        let mut r_fp16_bgr = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Rgba16Float, 240, 48)
                .expect("fp16 cfg")
                .with_subpixel_layout(SubpixelLayout::Bgr),
        );
        let fp16_rgb_px = render_scene_fp16(&ctx, &mut r_fp16_rgb, &sc_light, 240, 48);
        let fp16_bgr_px = render_scene_fp16(&ctx, &mut r_fp16_bgr, &sc_light, 240, 48);
        assert!(
            r_fp16_rgb.atlas_page_counts().1 >= 1,
            "FP16 RGB must use LcdRgba8"
        );
        assert!(
            r_fp16_bgr.atlas_page_counts().1 >= 1,
            "FP16 BGR must use LcdRgba8"
        );
        let mut mirrored = false;
        for (a, b) in fp16_rgb_px.iter().zip(fp16_bgr_px.iter()) {
            if (a[0] - b[2]).abs() < 0.01
                && (a[2] - b[0]).abs() < 0.01
                && (a[0] - a[2]).abs() > 0.05
            {
                mirrored = true;
                break;
            }
        }
        assert!(
            mirrored,
            "FP16 RGB vs BGR end-to-end scenes must mirror horizontal subpixel fringes"
        );

        let fp16_dark_px = render_scene_fp16(&ctx, &mut r_fp16_rgb, &sc_dark, 240, 48);
        let bright_ink = fp16_dark_px
            .iter()
            .filter(|p| p[0] > 0.8 && p[1] > 0.8 && p[2] > 0.8)
            .count();
        assert!(
            bright_ink > 60,
            "FP16 dark-mode white text must render crisp bright pixels, got {bright_ink}"
        );

        // Unknown / VerticalRgb 静态门控：绝不分配 LcdRgba8 页。
        for layout in [SubpixelLayout::Unknown, SubpixelLayout::VerticalRgb] {
            let mut r_gray = GpuRenderer::new(
                &ctx,
                RenderTargetConfig::new(TextureFormat::Rgba16Float, 240, 48)
                    .expect("cfg")
                    .with_subpixel_layout(layout),
            );
            let _ = render_scene_fp16(&ctx, &mut r_gray, &sc_light, 240, 48);
            assert_eq!(
                r_gray.atlas_page_counts().1,
                0,
                "{layout:?} must statically bypass LCD pool and stay grayscale"
            );
            assert!(r_gray.atlas_page_counts().0 >= 1);
        }
    }

    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a1_slug_bezier_text_large_rotated_opacity_and_zero_atlas_churn() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    // 1. 巨幅标题（> 64 ppem）跨多个大字号缩放：直走 Slug、零图集分配、零驱逐、字形缓存完全字号无关。
    {
        let mut cache = SceneCache::with_text_assets(tuffy_assets()).expect("cache");
        let env = white_env();
        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 640, 260).expect("cfg"),
        );
        let mut cached_after_first = None;
        for sz in [96_u32, 128, 160, 200] {
            let css = format!(
                "width: 640px; height: 260px; background-color: #ffffff; color: #000000; font-size: {sz}px"
            );
            let snap = css_text_snapshot("ZEN", &css);
            let sc = Scene::build_cached(
                &snap,
                Viewport::new(640.0, 260.0, 1.0).expect("vp"),
                &env,
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("sc");
            let rgba = render_scene_rgba(&ctx, &mut renderer, &sc, 640, 260);
            assert!(
                renderer.last_sdf_slug_count() >= 3,
                "size {sz}px must route all 3 glyphs to Slug, got {}",
                renderer.last_sdf_slug_count()
            );
            assert_eq!(
                renderer.last_sparse_strip_count(),
                0,
                "size {sz}px Slug text must not fall back to Tier-1 SparseStrips"
            );
            assert_eq!(
                renderer.atlas_page_counts(),
                (0, 0, 0),
                "size {sz}px Slug text must allocate 0 glyph atlas pages"
            );
            assert_eq!(renderer.atlas_eviction_counts(), (0, 0, 0));
            let dark_px = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] < 30 && p[1] < 30 && p[2] < 30)
                .count();
            assert!(
                dark_px > 500,
                "size {sz}px Slug text must render rich solid ink, got {dark_px} dark pixels"
            );
            let (cached_glyphs, cached_curves, throttles) = renderer.slug_cache_stats();
            assert_eq!(throttles, 0);
            assert!(cached_curves > 20);
            if let Some(prev) = cached_after_first {
                assert_eq!(
                    cached_glyphs, prev,
                    "Slug cache must be 100% font-size independent across 96..200px"
                );
            } else {
                cached_after_first = Some(cached_glyphs);
            }
        }
    }

    // 2. 任意角度旋转文本（30°）直接内联 Tier-0 SDF Slug 管线（零 Tier-1 退回），且清晰绘于斜线区域。
    {
        let mut cache = SceneCache::with_text_assets(tuffy_assets()).expect("cache");
        let env = white_env();
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 320px; height: 220px; background-color: #ffffff; position: relative">
                    <text style="position: absolute; left: 72px; top: 84px; font-size: 40px; color: #000000; transform: rotate(30deg)">
                        "ROT"
                    </text>
                </view>
            }
        })
        .expect("mount rotated text");
        let sc = Scene::build_cached(
            &app.presentation().expect("snap"),
            Viewport::new(320.0, 220.0, 1.0).expect("vp"),
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc");
        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 320, 220).expect("cfg"),
        );
        let rgba = render_scene_rgba(&ctx, &mut renderer, &sc, 320, 220);
        assert!(
            renderer.last_sdf_slug_count() >= 3,
            "30deg rotated text must run inline on Slug, got {}",
            renderer.last_sdf_slug_count()
        );
        assert_eq!(
            renderer.last_sparse_strip_count(),
            0,
            "rotated pure text must remain on Tier-0 SDF without Tier-1 fallback"
        );
        // 比较左侧与右侧墨迹像素质心 Y：顺时针旋转 30° 后右侧字形质心显著低于左侧。
        let mut left_y_sum = 0.0_f64;
        let mut left_cnt = 0_u32;
        let mut right_y_sum = 0.0_f64;
        let mut right_cnt = 0_u32;
        for y in 0..220_u32 {
            for x in 0..320_u32 {
                let off = ((y * 320 + x) * 4) as usize;
                if rgba[off] < 60 && rgba[off + 1] < 60 && rgba[off + 2] < 60 {
                    if x < 120 {
                        left_y_sum += f64::from(y);
                        left_cnt += 1;
                    } else {
                        right_y_sum += f64::from(y);
                        right_cnt += 1;
                    }
                }
            }
        }
        assert!(
            left_cnt > 40 && right_cnt > 40,
            "rotated text must emit ink on both halves"
        );
        let left_y = left_y_sum / f64::from(left_cnt);
        let right_y = right_y_sum / f64::from(right_cnt);
        assert!(
            right_y > left_y + 12.0,
            "30deg clockwise rotation must tilt right half lower than left half: left_y={left_y:.1}, right_y={right_y:.1}"
        );
    }

    // 3. Slug 文本在 `opacity: 0.5` 纯 SDF 离屏不透明度组（`SdfOpacityScratch`）与 `Rgba16Float` 目标上正确合成。
    {
        let mut cache = SceneCache::with_text_assets(tuffy_assets()).expect("cache");
        let env = white_env();
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 320px; height: 160px; background-color: #ffffff; position: relative">
                    <view style="opacity: 0.5; position: absolute; left: 20px; top: 16px">
                        <text style="font-size: 96px; color: #000000">"H"</text>
                    </view>
                </view>
            }
        })
        .expect("mount opacity slug");
        let sc = Scene::build_cached(
            &app.presentation().expect("snap"),
            Viewport::new(320.0, 160.0, 1.0).expect("vp"),
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc");

        let mut r_srgb = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 320, 160).expect("cfg"),
        );
        let rgba = render_scene_rgba(&ctx, &mut r_srgb, &sc, 320, 160);
        assert!(r_srgb.last_sdf_slug_count() >= 1);
        assert_eq!(r_srgb.last_sparse_strip_count(), 0);
        let mid_gray_px = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| (115..=140).contains(&p[0]) && p[0] == p[1] && p[1] == p[2])
            .count();
        assert!(
            mid_gray_px > 200,
            "opacity: 0.5 Slug glyph inside SdfOpacityScratch must blend to ~128 gray, got {mid_gray_px} pixels"
        );

        let mut r_fp16 = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Rgba16Float, 320, 160).expect("fp16 cfg"),
        );
        let fp16_px = render_scene_fp16(&ctx, &mut r_fp16, &sc, 320, 160);
        assert!(r_fp16.last_sdf_slug_count() >= 1);
        let fp16_mid = fp16_px
            .iter()
            .filter(|p| (p[0] - 0.5).abs() < 0.05 && (p[1] - 0.5).abs() < 0.05)
            .count();
        assert!(
            fp16_mid > 200,
            "opacity: 0.5 Slug glyph on Rgba16Float must blend to ~0.5 linear, got {fp16_mid} pixels"
        );
    }

    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[test]
fn stage4a1_tpdf_dithering_breaks_banding_keeps_partial_parity_and_excludes_solids_and_text() {
    let Some(ctx) = context() else {
        return;
    };
    let baseline = ctx.backend_device().live_resource_counts();
    assert_eq!(baseline, LiveResourceCounts::ZERO);

    let (w, h) = (400_u16, 220_u16);
    {
        let mut app = Runtime::new();
        app.mount(|| {
            let is_blue = signal(false);
            view! {
                <view style="width: 400px; height: 220px; background-color: #ffffff; position: relative">
                    // 1. 浅斜率 2-stop 线性渐变（Tier-0 sdf_quad Mode 2.0）：16/255 -> 20/255 跨 400px。
                    <view style="position: absolute; left: 0px; top: 0px; width: 400px; height: 64px; background-image: linear-gradient(90deg, #101010 0%, #141414 100%)" />
                    // 2. 浅斜率 3-stop 渐变（Tier-1 sparse_strips_main）：16/255 -> 18/255 -> 20/255 跨 400px。
                    <view style="position: absolute; left: 0px; top: 72px; width: 400px; height: 64px; background-image: linear-gradient(90deg, #101010 0%, #121212 50%, #141414 100%)" />
                    // 3. 纯色与 Tier-0/Tier-1 常量渐变排除对照（绝不允许抖动噪点）。
                    <view style="position: absolute; left: 0px; top: 152px; width: 100px; height: 48px; background-color: #808080" />
                    <view style="position: absolute; left: 108px; top: 152px; width: 84px; height: 48px; background-image: linear-gradient(90deg, #808080 0%, #808080 100%)" />
                    <view style="position: absolute; left: 200px; top: 152px; width: 88px; height: 48px; background-image: linear-gradient(90deg, #aaaaaa 0%, #aaaaaa 50%, #aaaaaa 100%)" />
                    <view style="position: absolute; left: 296px; top: 152px; width: 88px; height: 48px; background-image: radial-gradient(#aaaaaa 0%, #aaaaaa 100%)" />
                    // 4. 跨两条渐变的局部脏区变化徽章（验证 scissor 边界跨渐变重绘 0-LSB 严格一致）。
                    <button
                        aria:label="toggle-badge"
                        style="position: absolute; left: 180px; top: 52px; width: 40px; height: 32px"
                        style:background-color={move || String::from(if is_blue.get() { "#3b82f6" } else { "#ef4444" })}
                        on:click={move |_| is_blue.set(true)}
                    />
                </view>
            }
        })
        .expect("mount dither scene");
        let vp = Viewport::new(f32::from(w), f32::from(h), 1.0).expect("vp");
        let env = white_env();
        let mut cache = SceneCache::new();
        let u_a = app.presentation_update().expect("u_a");
        let sc_a = Scene::build_cached_with_delta(
            u_a.snapshot(),
            u_a.delta(),
            vp,
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc_a");
        let btn_id = u_a
            .snapshot()
            .find_label("toggle-badge")
            .expect("toggle-badge")
            .id();
        app.click_node(btn_id).expect("toggle badge");
        let u_b = app.presentation_update().expect("u_b");
        let sc_b = Scene::build_cached_with_delta(
            u_b.snapshot(),
            u_b.delta(),
            vp,
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc_b");
        let mut r_full = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, w, h).expect("cfg"),
        );
        let frame1 = render_scene_rgba(&ctx, &mut r_full, &sc_a, w, h);
        let frame2 = render_scene_rgba(&ctx, &mut r_full, &sc_a, w, h);
        // 1. 静态帧时域稳定：连续两帧 0 像素差异（绝无闪烁）。
        assert_eq!(
            frame1, frame2,
            "IGN TPDF dithering must be 100% temporally stable"
        );

        // 2. 打破浅梯度色带 + 对称 TPDF 平滑过渡检查（杜绝双峰阶跃跳变）：
        for (band_name, y_lo, y_hi) in [
            ("Tier-0 sdf_quad linear-gradient", 6_u32, 46_u32),
            ("Tier-1 sparse_strips multi-stop gradient", 90_u32, 130_u32),
        ] {
            let mut dithered_cols = 0_u32;
            let mut col_means = Vec::with_capacity(360);
            let mut mid_low_cols = 0_u32;
            let mut mid_high_cols = 0_u32;
            for x in 20..380_u32 {
                let mut col_min = 255_u8;
                let mut col_max = 0_u8;
                let mut sum = 0_u32;
                for y in y_lo..y_hi {
                    let off = ((y * u32::from(w) + x) * 4) as usize;
                    let r = frame1[off];
                    col_min = col_min.min(r);
                    col_max = col_max.max(r);
                    sum += u32::from(r);
                }
                let mean = (sum as f32) / ((y_hi - y_lo) as f32);
                col_means.push(mean);
                if (16.15..=16.45).contains(&mean) {
                    mid_low_cols += 1;
                }
                if (16.55..=16.85).contains(&mean) {
                    mid_high_cols += 1;
                }
                assert!(
                    col_max.saturating_sub(col_min) <= 1,
                    "{band_name} col {x} dither amplitude must stay <= 1 LSB, got [{col_min}, {col_max}]"
                );
                if col_max > col_min {
                    dithered_cols += 1;
                }
            }
            assert!(
                dithered_cols >= 80,
                "{band_name} must spatially dither transition columns to break 8-bit Mach bands, got only {dithered_cols} dithered cols"
            );
            assert!(
                mid_low_cols >= 5 && mid_high_cols >= 5,
                "{band_name} symmetric TPDF must populate both [16.15,16.45] ({mid_low_cols}) and [16.55,16.85] ({mid_high_cols}) without a cliff"
            );
            for win in col_means.windows(5) {
                let jump = (win[4] - win[0]).abs();
                assert!(
                    jump <= 0.45,
                    "{band_name} 4px mean jump {jump} indicates non-TPDF Mach-band cliff"
                );
            }
        }

        // 3. 严格排除纯色与 Tier-0/Tier-1 常量渐变（含 f16 非精确数 #aaaaaa=170）：内部像素 0 抖动噪点。
        for (label, x_lo, x_hi, expected) in [
            ("solid fill", 8_u32, 92_u32, [128_u8, 128, 128, 255]),
            (
                "Tier-0 2-stop constant gradient",
                116,
                184,
                [128, 128, 128, 255],
            ),
            (
                "Tier-1 3-stop constant gradient",
                208,
                280,
                [170, 170, 170, 255],
            ),
            (
                "Tier-1 constant radial gradient",
                304,
                376,
                [170, 170, 170, 255],
            ),
        ] {
            for y in 160..192_u32 {
                for x in x_lo..x_hi {
                    let off = ((y * u32::from(w) + x) * 4) as usize;
                    let px = &frame1[off..off + 4];
                    assert_eq!(
                        px, &expected,
                        "{label} interior ({x},{y}) must have 0 dither noise, got {px:?}"
                    );
                }
            }
        }

        // 4. 全帧 vs PersistentTarget 局部裁剪提交 0-LSB 严格一致（ADR-0078）。
        let full_b = render_scene_rgba(&ctx, &mut r_full, &sc_b, w, h);
        let mut r_pers = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::new(TextureFormat::Bgra8Unorm, w, h).expect("cfg"),
        );
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();
        let s0 = render_persistent(&ctx, &mut r_pers, &sc_a, &mut paint, &mut persistent)
            .expect("pers 0");
        persistent.commit_submitted(1, !s0.partial_encode());
        paint.commit();
        let s1 = render_persistent(&ctx, &mut r_pers, &sc_b, &mut paint, &mut persistent)
            .expect("pers 1");
        assert!(
            s1.partial_encode(),
            "badge color change must use partial encode"
        );
        persistent.commit_submitted(2, !s1.partial_encode());
        paint.commit();

        let rb = ctx
            .readback_texture(
                persistent.texture_id().expect("tex"),
                Extent3d::d2(u32::from(w), u32::from(h)),
                TextureFormat::Bgra8Unorm,
            )
            .expect("readback persistent");
        let mut pers_b = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
        for y in 0..u32::from(h) {
            for x in 0..u32::from(w) {
                let p = rb.pixel_4(x, y).expect("px");
                pers_b.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
            }
        }
        assert_eq!(
            pers_b, full_b,
            "partial encode with scene-space IGN TPDF dithering must match full frame with 0-LSB diff"
        );
    }

    assert_eq!(ctx.backend_device().live_resource_counts(), baseline);
}

#[path = "stage4a1_fp16_and_slug_edge.rs"]
mod fp16_and_slug_edge;
