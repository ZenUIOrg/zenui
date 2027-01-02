//! Stage 3B-2B 端到端 GPU 回归套件（挂入 `tests/gpu.rs` 串行执行）：
//! 1. 原生 `sdf_image` 2D 图像管线（`object-fill`/`contain`/`cover`、`rounded-full` 圆形四角解析裁剪、
//!    `opacity-50` 离屏不透明度组、`image-rendering: pixelated`、占位框、格式切换复用零重传与 100% Zero-Vello）；
//! 2. 原生多页彩色字形与 `FontEmbolden`（`COLOR_EMOJI_COLR`、`COLOR_EMOJI_CBDT`、`COLOR_EMOJI_UNSUPPORTED`、
//!    `> 128 ppem` 豆腐块计数、纯 Rust 合成 `sbix` `Origin::BottomLeft` PNG 字体、纯 Rust 合成 `COLRv1`
//!    线性渐变 + `CompositeMode::Multiply` + `0xFFFF` 前景色字体，以及 `Tuffy` 合成加粗墨迹增量，100% Zero-Vello）；
//! 3. 多页 Shelf-LRU 跨帧驱逐、`GpuRenderer::composite_external_surface_lease`（裁剪/旋转/直通 Alpha/失效拒绝）
//!    与端到端双源 LCD `SubpixelLayout::Rgb` vs `Bgr`（含 `AlphaBearing` 不透明度组安全路由与零泄漏）。

use super::*;
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use zenui_render::zenui_gpu::{
    ClearColor, ColorSpace, Extent3d, ExternalAlphaMode, ExternalOrientation, ExternalSyncKind,
    ExternalTextureDesc, LiveResourceCounts, Origin3d, RectU32, RenderDevice, SubpixelLayout,
    SurfaceLease, TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureFormat,
    TextureUsages, TextureViewDescriptor,
};
use zenui_render::{ImageAsset, ImageInfo, ImageRegistry, PersistentTarget};

fn css_text_snapshot(text: &str, css: &str) -> PresentationSnapshot {
    let key = NodeId::mint(1, NodeRef::new(10, 1).expect("nonzero")).presentation_key();
    let id = NodeId::mint(1, NodeRef::new(11, 1).expect("nonzero"));
    let text_node = SnapshotNode::Element(
        SnapshotElement::new(
            id,
            "text",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Text(SnapshotText::new(key, text.to_owned()))],
        )
        .with_inline_decls(gpu_inline_css(css)),
    );
    let root = SnapshotNode::Element(SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(9, 1).expect("nonzero")),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        vec![text_node],
    ));
    PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1)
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
            TokenId::Color(ColorToken::Surface),
            TokenValue::Color([255, 255, 255, 255]),
        )
        .expect("surface");
    theme
        .set(
            TokenId::Color(ColorToken::Foreground),
            TokenValue::Color([0, 0, 0, 255]),
        )
        .expect("fg");
    SceneEnv::default().with_theme(theme)
}

fn read_persistent_rgba(
    ctx: &GpuContext,
    persistent: &PersistentTarget,
    w: u16,
    h: u16,
) -> Vec<u8> {
    let px = Pixels::read_persistent(ctx, persistent, w, h);
    let mut out = Vec::with_capacity(usize::from(w) * usize::from(h) * 4);
    for y in 0..u32::from(h) {
        for x in 0..u32::from(w) {
            let p = px.at(x, y);
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    out
}

fn px_at(rgba: &[u8], w: u16, x: u32, y: u32) -> [u8; 4] {
    let off = ((y * u32::from(w) + x) * 4) as usize;
    [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]]
}

fn render_with_config(
    ctx: &GpuContext,
    sc: &Scene,
    cfg: RenderTargetConfig,
) -> (Vec<u8>, PaintStats, GpuRenderer) {
    let w = cfg.width();
    let h = cfg.height();
    let mut renderer = GpuRenderer::new(ctx, cfg);
    let mut paint = PaintCache::new();
    let mut persistent = PersistentTarget::new();
    let stats = render_persistent(ctx, &mut renderer, sc, &mut paint, &mut persistent)
        .expect("render persistent");
    persistent.commit_submitted(1, !stats.partial_encode());
    paint.commit();
    let rgba = read_persistent_rgba(ctx, &persistent, w, h);
    (rgba, stats, renderer)
}

fn render_full(ctx: &GpuContext, sc: &Scene, w: u16, h: u16) -> (Vec<u8>, PaintStats, GpuRenderer) {
    let cfg = RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, w, h).expect("cfg");
    render_with_config(ctx, sc, cfg)
}

#[test]
fn stage3b2b_native_images_zero_vello_fit_modes_rounded_opacity_pixelated_and_placeholder() {
    let Some(ctx) = context() else {
        return;
    };
    // 2×2 棋盘资产：左上红、右上绿、左下蓝、右下黄（全部不透明预乘 RGBA8）。
    let checker = ImageAsset::from_pixels(
        ImageInfo::new(2, 2).expect("info"),
        vec![
            255, 0, 0, 255, 0, 255, 0, 255, // row 0
            0, 0, 255, 255, 255, 255, 0, 255, // row 1
        ],
    )
    .expect("checker asset");
    let env = white_env().with_images(ImageRegistry::new().with("checker", checker));

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="root"
                style="width: 400px; height: 180px; background-color: #ffffff; position: relative"
            >
                // 1. object-fill + pixelated（2×2 放大至 60×60 必须保持 4 块锐利纯色象限，无中间过渡像素）
                <image
                    name="checker"
                    style="position: absolute; left: 10px; top: 10px; width: 60px; height: 60px; object-fit: fill; image-rendering: pixelated"
                />
                // 2. rounded-full 圆形解析裁剪（四角外部必须是纯白背景，中心可见图像像素）
                <image
                    name="checker"
                    style="position: absolute; left: 80px; top: 10px; width: 60px; height: 60px; border-radius: 30px; object-fit: fill; image-rendering: pixelated"
                />
                // 3. opacity-50 隔离不透明度组内的原生图像（纯 SDF 离屏合成，零 Vello）
                <view style="position: absolute; left: 150px; top: 10px; width: 60px; height: 60px; opacity: 0.5">
                    <image
                        name="checker"
                        style="width: 60px; height: 60px; object-fit: fill; image-rendering: pixelated"
                    />
                </view>
                // 4. object-contain（2×2 正方形放入 80×40 容器 -> 居中 40×40，左右 20px 留白）
                <image
                    name="checker"
                    style="position: absolute; left: 220px; top: 10px; width: 80px; height: 40px; object-fit: contain; image-rendering: pixelated"
                />
                // 5. object-cover（2×2 铺满 40×80 容器 -> 水平裁切两侧，仅展示中间部分）
                <image
                    name="checker"
                    style="position: absolute; left: 310px; top: 10px; width: 40px; height: 80px; object-fit: cover; image-rendering: pixelated"
                />
                // 6. 占位图像（无 `name`/`handle`，原生 SDF Quad 渲染）
                <image
                    style="position: absolute; left: 10px; top: 90px; width: 60px; height: 40px; border-radius: 8px"
                />
            </view>
        }
    })
    .expect("mount image scene");

    let snap = app.presentation().expect("snap");
    let vp = Viewport::new(400.0, 180.0, 1.0).expect("vp");
    let sc = Scene::build_with(&snap, vp, &env, &InteractionPaths::default()).expect("sc");
    let (rgba, _stats, mut renderer) = render_full(&ctx, &sc, 400, 180);

    assert!(
        renderer.last_sparse_strip_count() == 0 && renderer.last_isolation_layer_count() == 0,
        "standard <image> (fill/contain/cover/rounded/opacity/pixelated/placeholder) must stay pure Tier-0 SDF"
    );
    assert_eq!(
        renderer.last_sdf_image_count(),
        5,
        "all 5 real <image> elements must lower to native sdf_image instances"
    );
    assert_eq!(
        renderer.image_texture_stats().uploads(),
        1,
        "all 5 elements share the same ImageAsset and must upload exactly once"
    );

    // 1. pixelated 四个象限必须严格保持纯色红/绿/蓝/黄
    assert_eq!(px_at(&rgba, 400, 20, 20), [255, 0, 0, 255]);
    assert_eq!(px_at(&rgba, 400, 55, 20), [0, 255, 0, 255]);
    assert_eq!(px_at(&rgba, 400, 20, 55), [0, 0, 255, 255]);
    assert_eq!(px_at(&rgba, 400, 55, 55), [255, 255, 0, 255]);

    // 2. rounded-full 左上角外侧 `(82, 12)` 必须严格为纯白背景，圆心内侧 `(98, 28)` 必须为红色
    assert_eq!(
        px_at(&rgba, 400, 82, 12),
        [255, 255, 255, 255],
        "outside rounded-full corner must stay white background"
    );
    assert_eq!(px_at(&rgba, 400, 98, 28), [255, 0, 0, 255]);

    // 3. opacity-50 红色象限叠加在纯白背景上应混合为粉红 `[255, ~128, ~128, 255]`
    let op_px = px_at(&rgba, 400, 165, 25);
    assert!(
        op_px[0] > 250 && (120..=136).contains(&op_px[1]) && (120..=136).contains(&op_px[2]),
        "opacity-50 image red quadrant over white must blend to ~[255, 128, 128, 255], got {op_px:?}"
    );

    // 4. object-contain 左侧留白 `(225, 30)` 为白，中间 `(250, 20)` 为红
    assert_eq!(px_at(&rgba, 400, 225, 30), [255, 255, 255, 255]);
    assert_eq!(px_at(&rgba, 400, 250, 20), [255, 0, 0, 255]);

    // 5. object-cover（40×80 容器裁切 80×80 居中画布）：容器内四象限准确落位，左右外侧严格裁剪为纯白。
    assert_eq!(px_at(&rgba, 400, 308, 45), [255, 255, 255, 255]);
    assert_eq!(px_at(&rgba, 400, 352, 45), [255, 255, 255, 255]);
    assert_eq!(px_at(&rgba, 400, 320, 25), [255, 0, 0, 255]);
    assert_eq!(px_at(&rgba, 400, 340, 25), [0, 255, 0, 255]);
    assert_eq!(px_at(&rgba, 400, 320, 75), [0, 0, 255, 255]);
    assert_eq!(px_at(&rgba, 400, 340, 75), [255, 255, 0, 255]);

    // 6. 占位图内部非纯白（绘制 `palette.control`）
    assert_ne!(px_at(&rgba, 400, 35, 110), [255, 255, 255, 255]);

    // 格式切换 `Bgra8Unorm -> Bgra8UnormSrgb`：清理图像 BindGroup 后重建，但绝不重复上传纹理！
    renderer.resize(
        RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8UnormSrgb, 400, 180).expect("srgb"),
    );
    let mut paint2 = PaintCache::new();
    let mut persistent2 = PersistentTarget::new();
    let _ = render_persistent(&ctx, &mut renderer, &sc, &mut paint2, &mut persistent2)
        .expect("render srgb");
    assert_eq!(renderer.last_sparse_strip_count(), 0);
    assert_eq!(
        renderer.image_texture_stats().uploads(),
        1,
        "format change resize must reuse resident image textures without re-uploading"
    );

    drop(persistent2);
    drop(renderer);
    assert_eq!(
        ctx.backend_device().live_resource_counts(),
        LiveResourceCounts::ZERO
    );
}

// ============================================================================
// 纯 Rust 合成 OpenType `sbix`（`Origin::BottomLeft` PNG）与 `COLRv1` 测试字体构建器
// ============================================================================

fn read_sfnt_tables(data: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let num_tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    let mut out = Vec::with_capacity(num_tables);
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        let tag = [data[rec], data[rec + 1], data[rec + 2], data[rec + 3]];
        let offset =
            u32::from_be_bytes([data[rec + 8], data[rec + 9], data[rec + 10], data[rec + 11]])
                as usize;
        let length = u32::from_be_bytes([
            data[rec + 12],
            data[rec + 13],
            data[rec + 14],
            data[rec + 15],
        ]) as usize;
        out.push((tag, data[offset..offset + length].to_vec()));
    }
    out
}

fn sfnt_checksum(bytes: &[u8]) -> u32 {
    let mut sum = 0_u32;
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i];
        let b1 = bytes.get(i + 1).copied().unwrap_or(0);
        let b2 = bytes.get(i + 2).copied().unwrap_or(0);
        let b3 = bytes.get(i + 3).copied().unwrap_or(0);
        sum = sum.wrapping_add(u32::from_be_bytes([b0, b1, b2, b3]));
        i += 4;
    }
    sum
}

fn write_sfnt_tables(mut tables: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    tables.sort_by_key(|(tag, _)| *tag);
    // 先清零 `head.checksumAdjustment` 字段。
    for (tag, bytes) in &mut tables {
        if tag == b"head" && bytes.len() >= 12 {
            bytes[8..12].copy_from_slice(&[0, 0, 0, 0]);
        }
    }
    let num = tables.len() as u16;
    let max_pow2 = num.next_power_of_two() >> if num.is_power_of_two() { 0 } else { 1 };
    let search_range = max_pow2 * 16;
    let entry_selector = max_pow2.trailing_zeros() as u16;
    let range_shift = num * 16 - search_range;

    let header_len = 12 + tables.len() * 16;
    let mut out = Vec::new();
    out.extend_from_slice(&[0x00, 0x01, 0x00, 0x00]); // TrueType sfntVersion
    out.extend_from_slice(&num.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut cur_off = header_len;
    let mut head_off = None;
    for (tag, bytes) in &tables {
        if tag == b"head" {
            head_off = Some(cur_off);
        }
        out.extend_from_slice(tag);
        out.extend_from_slice(&sfnt_checksum(bytes).to_be_bytes());
        out.extend_from_slice(&(cur_off as u32).to_be_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        cur_off += (bytes.len() + 3) & !3;
    }
    for (_, bytes) in &tables {
        out.extend_from_slice(bytes);
        let pad = (4 - (bytes.len() & 3)) & 3;
        out.resize(out.len() + pad, 0);
    }
    if let Some(ho) = head_off {
        let adj = 0xB1B0_AFBA_u32.wrapping_sub(sfnt_checksum(&out));
        out[ho + 8..ho + 12].copy_from_slice(&adj.to_be_bytes());
    }
    out
}

fn encode_rgba_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = 0xFFFF_FFFF_u32;
        for &b in kind.iter().chain(data.iter()) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }

    assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
    let mut raw = Vec::with_capacity(rgba.len() + h as usize);
    for row in rgba.chunks_exact((w as usize) * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    assert!(raw.len() <= 65_535, "single stored-DEFLATE block");
    let (mut a, mut b) = (1_u32, 0_u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    let mut zlib = Vec::with_capacity(raw.len() + 11);
    zlib.extend_from_slice(&[0x78, 0x01, 0x01]);
    zlib.extend_from_slice(&(raw.len() as u16).to_le_bytes());
    zlib.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut buf = b"\x89PNG\r\n\x1a\n".to_vec();
    push_chunk(&mut buf, b"IHDR", &ihdr);
    push_chunk(&mut buf, b"IDAT", &zlib);
    push_chunk(&mut buf, b"IEND", &[]);
    buf
}

fn build_synthetic_sbix_font() -> Vec<u8> {
    let mut tables: Vec<_> = read_sfnt_tables(COLOR_EMOJI_COLR)
        .into_iter()
        .filter(|(tag, _)| tag != b"COLR" && tag != b"CPAL")
        .collect();
    let base_ref = skrifa::FontRef::from_index(COLOR_EMOJI_COLR, 0).expect("base font");
    let num_glyphs = base_ref.maxp().expect("maxp").num_glyphs() as usize;
    let emoji_gid = base_ref
        .charmap()
        .map('\u{1F600}')
        .expect("emoji gid")
        .to_u32() as usize;

    // 16×16 RGBA PNG：上半部分纯青色 `[0, 255, 255, 255]`，下半部分纯品红 `[255, 0, 255, 255]`。
    let mut img = vec![0_u8; 16 * 16 * 4];
    for y in 0..16 {
        for x in 0..16 {
            let off = (y * 16 + x) * 4;
            if y < 8 {
                img[off..off + 4].copy_from_slice(&[0, 255, 255, 255]);
            } else {
                img[off..off + 4].copy_from_slice(&[255, 0, 255, 255]);
            }
        }
    }
    let png_bytes = encode_rgba_png(16, 16, &img);

    // 构造 `sbix` 表：`version=1, flags=1, numStrikes=1, strikeOffsets=[12]`。
    let mut strike = Vec::new();
    strike.extend_from_slice(&16_u16.to_be_bytes()); // ppem = 16
    strike.extend_from_slice(&72_u16.to_be_bytes()); // ppi = 72
    let data_start = 4 + (num_glyphs + 1) * 4;
    let glyph_record_len = 8 + png_bytes.len();
    for g in 0..=num_glyphs {
        let off = if g <= emoji_gid {
            data_start
        } else {
            data_start + glyph_record_len
        };
        strike.extend_from_slice(&(off as u32).to_be_bytes());
    }
    strike.extend_from_slice(&0_i16.to_be_bytes()); // originOffsetX
    strike.extend_from_slice(&0_i16.to_be_bytes()); // originOffsetY
    strike.extend_from_slice(b"png ");
    strike.extend_from_slice(&png_bytes);

    let mut sbix = Vec::new();
    sbix.extend_from_slice(&1_u16.to_be_bytes()); // version
    sbix.extend_from_slice(&1_u16.to_be_bytes()); // flags
    sbix.extend_from_slice(&1_u32.to_be_bytes()); // numStrikes
    sbix.extend_from_slice(&12_u32.to_be_bytes()); // strikeOffsets[0]
    sbix.extend_from_slice(&strike);

    tables.push((*b"sbix", sbix));
    write_sfnt_tables(tables)
}

#[derive(Default)]
struct BboxPen {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
    any: bool,
}

impl BboxPen {
    fn pt(&mut self, x: f32, y: f32) {
        if !self.any {
            self.min_x = x;
            self.max_x = x;
            self.min_y = y;
            self.max_y = y;
            self.any = true;
        } else {
            self.min_x = self.min_x.min(x);
            self.max_x = self.max_x.max(x);
            self.min_y = self.min_y.min(y);
            self.max_y = self.max_y.max(y);
        }
    }
}

impl OutlinePen for BboxPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.pt(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.pt(x, y);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.pt(cx0, cy0);
        self.pt(x, y);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.pt(cx0, cy0);
        self.pt(cx1, cy1);
        self.pt(x, y);
    }
    fn close(&mut self) {}
}

fn push_u24_be(out: &mut Vec<u8>, v: u32) {
    out.push(((v >> 16) & 0xff) as u8);
    out.push(((v >> 8) & 0xff) as u8);
    out.push((v & 0xff) as u8);
}

fn build_synthetic_colrv1_font() -> Vec<u8> {
    let mut tables: Vec<_> = read_sfnt_tables(COLOR_EMOJI_COLR)
        .into_iter()
        .filter(|(tag, _)| tag != b"COLR" && tag != b"CPAL")
        .collect();
    let base_ref = skrifa::FontRef::from_index(COLOR_EMOJI_COLR, 0).expect("base font");
    let emoji_gid = base_ref
        .charmap()
        .map('\u{1F600}')
        .expect("emoji gid")
        .to_u32() as u16;
    let outlines = base_ref.outline_glyphs();
    let num_glyphs = base_ref.maxp().expect("maxp").num_glyphs();
    // 选取字体中面积最大的实心轮廓作为 COLRv1 渐变与混合画布。
    let mut best_gid = 1_u16;
    let mut best_area = -1.0_f32;
    let mut best_box = (0_i16, 0_i16, 500_i16, 500_i16);
    for g in 1..num_glyphs {
        let mut pen = BboxPen::default();
        if let Some(o) = outlines.get(skrifa::GlyphId::from(g))
            && o.draw(
                DrawSettings::unhinted(Size::unscaled(), LocationRef::default()),
                &mut pen,
            )
            .is_ok()
            && pen.any
        {
            let area = (pen.max_x - pen.min_x) * (pen.max_y - pen.min_y);
            if area > best_area {
                best_area = area;
                best_gid = g;
                best_box = (
                    pen.min_x.round() as i16,
                    pen.min_y.round() as i16,
                    pen.max_x.round() as i16,
                    pen.max_y.round() as i16,
                );
            }
        }
    }

    // 构造 CPAL v0（2 色：index 0 = 纯红 BGRA=[0,0,255,255], index 1 = 纯白 BGRA=[255,255,255,255]）。
    let mut cpal = Vec::new();
    cpal.extend_from_slice(&0_u16.to_be_bytes()); // version
    cpal.extend_from_slice(&2_u16.to_be_bytes()); // numPaletteEntries
    cpal.extend_from_slice(&1_u16.to_be_bytes()); // numPalettes
    cpal.extend_from_slice(&2_u16.to_be_bytes()); // numColorRecords
    cpal.extend_from_slice(&14_u32.to_be_bytes()); // colorRecordsArrayOffset
    cpal.extend_from_slice(&0_u16.to_be_bytes()); // colorRecordIndices[0]
    cpal.extend_from_slice(&[0, 0, 255, 255]); // index 0: red
    cpal.extend_from_slice(&[255, 255, 255, 255]); // index 1: white

    // 构造 COLR v1：`PaintComposite(Multiply)` 合成前景 `PaintSolid(0xFFFF)` 与背景水平 `PaintLinearGradient(red -> white)`。
    let (x0, y0, x1, y1) = best_box;
    let mut bgl = Vec::new();
    bgl.extend_from_slice(&1_u32.to_be_bytes()); // numBaseGlyphPaintRecords
    bgl.extend_from_slice(&emoji_gid.to_be_bytes());
    bgl.extend_from_slice(&10_u32.to_be_bytes()); // paintOffset (right after BaseGlyphList header+1 record = 4+6=10)

    // Offset 10: PaintComposite (format=32, 8 bytes): src at +8 (offset 18), dst at +20 (offset 30)
    // Src (offset 18): PaintGlyph (format=10, 6 bytes): child at +6 (offset 24), glyphID=best_gid
    // SrcChild (offset 24): PaintSolid (format=2, 5 bytes): palette=0xFFFF, alpha=0x4000 (1.0)
    // Padding 1 byte at offset 29 -> Dst starts at offset 30
    // Dst (offset 30): PaintGlyph (format=10, 6 bytes): child at +6 (offset 36), glyphID=best_gid
    // DstChild (offset 36): PaintLinearGradient (format=4, 16 bytes): colorLine at +16 (offset 52)
    // ColorLine (offset 52): extend=0 (Pad), numStops=2, stop0=(0, idx=0, 1.0), stop1=(1.0, idx=1, 1.0)
    let mut paints = Vec::new();
    // PaintComposite at rel 0
    paints.push(32_u8);
    push_u24_be(&mut paints, 8); // sourcePaintOffset
    paints.push(23_u8); // CompositeMode::Multiply
    push_u24_be(&mut paints, 20); // backdropPaintOffset
    debug_assert_eq!(paints.len(), 8);

    // Src PaintGlyph at rel 8
    paints.push(10_u8);
    push_u24_be(&mut paints, 6);
    paints.extend_from_slice(&best_gid.to_be_bytes());
    debug_assert_eq!(paints.len(), 14);

    // Src PaintSolid(0xFFFF) at rel 14
    paints.push(2_u8);
    paints.extend_from_slice(&0xFFFF_u16.to_be_bytes());
    paints.extend_from_slice(&0x4000_i16.to_be_bytes());
    paints.push(0_u8); // pad to rel 20
    debug_assert_eq!(paints.len(), 20);

    // Dst PaintGlyph at rel 20
    paints.push(10_u8);
    push_u24_be(&mut paints, 6);
    paints.extend_from_slice(&best_gid.to_be_bytes());
    debug_assert_eq!(paints.len(), 26);

    // Dst PaintLinearGradient at rel 26 (16 bytes)
    paints.push(4_u8);
    push_u24_be(&mut paints, 16); // colorLineOffset
    paints.extend_from_slice(&x0.to_be_bytes());
    paints.extend_from_slice(&y0.to_be_bytes());
    paints.extend_from_slice(&x1.to_be_bytes());
    paints.extend_from_slice(&y0.to_be_bytes());
    paints.extend_from_slice(&x0.to_be_bytes());
    paints.extend_from_slice(&y1.to_be_bytes());
    debug_assert_eq!(paints.len(), 42);

    // ColorLine at rel 42
    paints.push(0_u8); // Extend::Pad
    paints.extend_from_slice(&2_u16.to_be_bytes()); // numStops
    // stop 0: offset=0.0, paletteIndex=0 (red), alpha=1.0
    paints.extend_from_slice(&0_i16.to_be_bytes());
    paints.extend_from_slice(&0_u16.to_be_bytes());
    paints.extend_from_slice(&0x4000_i16.to_be_bytes());
    // stop 1: offset=1.0, paletteIndex=1 (white), alpha=1.0
    paints.extend_from_slice(&0x4000_i16.to_be_bytes());
    paints.extend_from_slice(&1_u16.to_be_bytes());
    paints.extend_from_slice(&0x4000_i16.to_be_bytes());

    bgl.extend_from_slice(&paints);

    let mut colr = Vec::new();
    colr.extend_from_slice(&1_u16.to_be_bytes()); // version = 1
    colr.extend_from_slice(&0_u16.to_be_bytes()); // numBaseGlyphRecords
    colr.extend_from_slice(&0_u32.to_be_bytes()); // baseGlyphRecordsOffset
    colr.extend_from_slice(&0_u32.to_be_bytes()); // layerRecordsOffset
    colr.extend_from_slice(&0_u16.to_be_bytes()); // numLayerRecords
    colr.extend_from_slice(&34_u32.to_be_bytes()); // baseGlyphListOffset
    colr.extend_from_slice(&0_u32.to_be_bytes()); // layerListOffset
    colr.extend_from_slice(&0_u32.to_be_bytes()); // clipListOffset
    colr.extend_from_slice(&0_u32.to_be_bytes()); // varIdxMapOffset
    colr.extend_from_slice(&0_u32.to_be_bytes()); // itemVariationStoreOffset
    debug_assert_eq!(colr.len(), 34);
    colr.extend_from_slice(&bgl);

    tables.push((*b"COLR", colr));
    tables.push((*b"CPAL", cpal));
    write_sfnt_tables(tables)
}

#[test]
fn stage3b2b_color_glyphs_colr_cbdt_sbix_colrv1_tofu_and_embolden_all_zero_vello() {
    let Some(ctx) = context() else {
        return;
    };

    // 1. 内置 COLR + CBDT + UNSUPPORTED(tofu) + >128ppem CBDT 全部 100% Zero-Vello。
    let render_single_emoji = |family: &str,
                               font_bytes: Vec<u8>,
                               font_size_px: u32,
                               color_hex: &str,
                               text: &str| {
        let mut cache = SceneCache::with_text_assets(
            TextAssets::new(family).with_font(FontAsset::from_vec(font_bytes)),
        )
        .expect("register color font");
        let env = white_env();
        let css = format!(
            "width: 220px; height: 220px; padding: 16px; background-color: #ffffff; font-size: {font_size_px}px; color: {color_hex}"
        );
        let snap = css_text_snapshot(text, &css);
        let vp = Viewport::new(220.0, 220.0, 1.0).expect("vp");
        let sc = Scene::build_cached(&snap, vp, &env, &InteractionPaths::default(), &mut cache)
            .expect("sc");
        render_full(&ctx, &sc, 220, 220)
    };

    let (colr_px, colr_stats, colr_r) = render_single_emoji(
        "ZenUI Color Colr",
        COLOR_EMOJI_COLR.to_vec(),
        64,
        "#000000",
        "\u{1F600}",
    );
    assert!(
        colr_r.last_sparse_strip_count() == 0 && colr_r.last_isolation_layer_count() == 0,
        "COLRv0 must stay pure Tier-0 SDF"
    );
    assert_eq!(colr_stats.glyph_fallbacks(), 0);
    assert!(
        colr_r.atlas_page_counts().2 >= 1,
        "ColorRgba8 pool must be active"
    );
    assert!(
        colr_px
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 220 && p[1] < 20 && p[2] < 20)
    );
    assert!(
        colr_px
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[1] > 220 && p[0] < 20 && p[2] < 20)
    );

    let (cbdt_px, cbdt_stats, cbdt_r) = render_single_emoji(
        "ZenUI Color Cbdt",
        COLOR_EMOJI_CBDT.to_vec(),
        48,
        "#000000",
        "\u{1F600}",
    );
    assert!(
        cbdt_r.last_sparse_strip_count() == 0 && cbdt_r.last_isolation_layer_count() == 0,
        "CBDT PNG must stay pure Tier-0 SDF"
    );
    assert_eq!(cbdt_stats.glyph_fallbacks(), 0);
    assert!(
        cbdt_px
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 220 && p[1] > 220 && p[2] < 20)
    );

    let (_over_px, over_stats, over_r) = render_single_emoji(
        "ZenUI Color Cbdt",
        COLOR_EMOJI_CBDT.to_vec(),
        150,
        "#000000",
        "\u{1F600}",
    );
    assert!(
        over_r.last_sparse_strip_count() == 0 && over_r.last_isolation_layer_count() == 0,
        ">128 ppem bitmap tofu fallback must stay pure Tier-0 SDF"
    );
    assert_eq!(over_stats.glyph_fallbacks(), 1);

    let (_unsup_px, unsup_stats, unsup_r) = render_single_emoji(
        "ZenUI Color Unsupported",
        COLOR_EMOJI_UNSUPPORTED.to_vec(),
        48,
        "#000000",
        "\u{1F600}",
    );
    assert!(
        unsup_r.last_sparse_strip_count() == 0 && unsup_r.last_isolation_layer_count() == 0,
        "unsupported bitmap tofu must stay pure Tier-0 SDF"
    );
    assert_eq!(unsup_stats.glyph_fallbacks(), 1);

    // 2. 纯 Rust 合成 `sbix` PNG（`Origin::BottomLeft`）端到端验证：上半纯青、下半纯品红且零 Vello！
    let sbix_bytes = build_synthetic_sbix_font();
    let (sbix_px, sbix_stats, sbix_r) =
        render_single_emoji("ZenUI Color Colr", sbix_bytes, 48, "#000000", "\u{1F600}");
    assert!(
        sbix_r.last_sparse_strip_count() == 0 && sbix_r.last_isolation_layer_count() == 0,
        "sbix PNG must stay pure Tier-0 SDF"
    );
    assert_eq!(sbix_stats.glyph_fallbacks(), 0);
    let mut cyan_ys = Vec::new();
    let mut magenta_ys = Vec::new();
    for y in 0..220_u32 {
        for x in 0..220_u32 {
            let p = px_at(&sbix_px, 220, x, y);
            if p[0] < 30 && p[1] > 220 && p[2] > 220 {
                cyan_ys.push(y);
            } else if p[0] > 220 && p[1] < 30 && p[2] > 220 {
                magenta_ys.push(y);
            }
        }
    }
    assert!(
        !cyan_ys.is_empty() && !magenta_ys.is_empty(),
        "sbix PNG must paint both cyan and magenta halves"
    );
    let avg_cyan_y = cyan_ys.iter().sum::<u32>() as f32 / cyan_ys.len() as f32;
    let avg_magenta_y = magenta_ys.iter().sum::<u32>() as f32 / magenta_ys.len() as f32;
    let max_magenta_y = magenta_ys.iter().copied().max().unwrap_or(0);
    assert!(
        avg_cyan_y < avg_magenta_y,
        "sbix Origin::BottomLeft must place top cyan half ({avg_cyan_y}) above bottom magenta half ({avg_magenta_y})"
    );
    // `sbix` `Origin::BottomLeft` 将位图底边对齐基线（`padding: 16px` + 48px 字号基线约 64px，
    // 若误用 `Origin::TopLeft` 则底边会下移至 ~112px）。
    assert!(
        max_magenta_y <= 82,
        "sbix Origin::BottomLeft must anchor bottom above baseline, got max_magenta_y={max_magenta_y}"
    );

    // 3. 纯 Rust 合成 `COLRv1`（`LinearGradient` × `CompositeMode::Multiply` × `0xFFFF` 前景色）端到端验证！
    let colrv1_bytes = build_synthetic_colrv1_font();
    let (v1_cyan_px, v1_cyan_stats, v1_cyan_r) = render_single_emoji(
        "ZenUI Color Colr",
        colrv1_bytes.clone(),
        64,
        "#00ffff",
        "\u{1F600}",
    );
    assert!(
        v1_cyan_r.last_sparse_strip_count() == 0 && v1_cyan_r.last_isolation_layer_count() == 0,
        "COLRv1 must stay pure Tier-0 SDF"
    );
    assert_eq!(v1_cyan_stats.glyph_fallbacks(), 0);
    // Multiply(red..white, cyan) -> 左侧黑 `[0, 0, 0]`，右侧青 `[0, 255, 255]`。
    assert!(
        v1_cyan_px
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] < 30 && p[1] < 30 && p[2] < 30),
        "COLRv1 Multiply(red, cyan) must produce black pixels"
    );
    assert!(
        v1_cyan_px
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] < 40 && p[1] > 200 && p[2] > 200),
        "COLRv1 Multiply(white, cyan) must produce cyan pixels"
    );

    let (v1_yellow_px, v1_yellow_stats, v1_yellow_r) =
        render_single_emoji("ZenUI Color Colr", colrv1_bytes, 64, "#ffff00", "\u{1F600}");
    assert_eq!(v1_yellow_r.last_sparse_strip_count(), 0);
    assert_eq!(v1_yellow_stats.glyph_fallbacks(), 0);
    // Multiply(red..white, yellow) -> 左侧红 `[255, 0, 0]`，右侧黄 `[255, 255, 0]`，无黑色！
    assert!(
        v1_yellow_px
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 210 && p[1] < 40 && p[2] < 30),
        "COLRv1 Multiply(red, yellow) must produce red pixels"
    );
    assert!(
        v1_yellow_px
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 210 && p[1] > 200 && p[2] < 30),
        "COLRv1 Multiply(white, yellow) must produce yellow pixels"
    );

    // 4. `FontEmbolden` 合成加粗（`Tuffy` 的 `OS/2 usWeightClass = 500`，`font-weight: 800` 触发 `fontique`
    //    `synthesis().embolden() == true` 并经 `kurbo::expand_path` 产生显著更多墨迹，100% Zero-Vello）。
    let render_weight = |weight: u16, expect_embolden: bool| {
        let mut cache =
            SceneCache::with_text_assets(fixture_assets("Tuffy", TUFFY)).expect("register tuffy");
        let env = white_env();
        let css = format!(
            "width: 240px; height: 80px; padding: 12px; background-color: #ffffff; font-size: 28px; font-weight: {weight}; color: #000000"
        );
        let snap = css_text_snapshot("ZenUI Bold", &css);
        let vp = Viewport::new(240.0, 80.0, 1.0).expect("vp");
        let sc = Scene::build_cached(&snap, vp, &env, &InteractionPaths::default(), &mut cache)
            .expect("sc");
        let text_id = NodeId::mint(1, NodeRef::new(11, 1).expect("nonzero"));
        let run = sc
            .node(text_id)
            .expect("text node")
            .text()
            .first()
            .expect("text run");
        assert_eq!(
            run.embolden(),
            expect_embolden,
            "weight {weight} embolden flag mismatch"
        );
        render_full(&ctx, &sc, 240, 80)
    };
    let (reg_px, _, reg_r) = render_weight(400, false);
    let (bold_px, _, bold_r) = render_weight(800, true);
    assert!(reg_r.last_sparse_strip_count() == 0 && bold_r.last_sparse_strip_count() == 0);
    let dark_ink = |pxs: &[u8]| -> usize {
        pxs.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] < 128 && p[1] < 128 && p[2] < 128)
            .count()
    };
    let reg_ink = dark_ink(&reg_px);
    let bold_ink = dark_ink(&bold_px);
    assert!(
        bold_ink > reg_ink + 40,
        "FontEmbolden (weight 800) must increase dark ink coverage significantly over weight 400 (bold={bold_ink}, regular={reg_ink})"
    );

    // 5. HiDPI（`scale = 2.0`）`FontEmbolden` 原生 SDF 与 Vello/glifo 严格等价回归：
    //    `font-size: 96px; font-weight: 800` 逻辑扩张 `1.92px` -> 物理 `3.84px`（若错误地在缩放后夹紧到 `2.0px` 将严重偏细）。
    let render_hidpi_bold = |force_vello: bool| {
        let mut cache =
            SceneCache::with_text_assets(fixture_assets("Tuffy", TUFFY)).expect("register tuffy");
        let env = white_env();
        let extra = if force_vello {
            "; text-shadow: 0px 0px 0px rgba(0, 0, 0, 0.01)"
        } else {
            ""
        };
        let css = format!(
            "width: 140px; height: 140px; padding: 12px; background-color: #ffffff; font-size: 96px; font-weight: 800; color: #000000{extra}"
        );
        let snap = css_text_snapshot("H", &css);
        let vp = Viewport::new(140.0, 140.0, 2.0).expect("vp 2x");
        let sc = Scene::build_cached(&snap, vp, &env, &InteractionPaths::default(), &mut cache)
            .expect("sc 2x");
        render_full(&ctx, &sc, 280, 280)
    };
    let (sdf_2x_px, _, sdf_2x_r) = render_hidpi_bold(false);
    let (native_2x_px, _, native_2x_r) = render_hidpi_bold(true);
    assert!(
        sdf_2x_r.last_sparse_strip_count() == 0 && native_2x_r.last_sparse_strip_count() > 0,
        "must compare pure Tier-0 SDF vs native Tier-1 SparseStrips outline path at 2x HiDPI"
    );
    let sdf_2x_ink = dark_ink(&sdf_2x_px);
    let native_2x_ink = dark_ink(&native_2x_px);
    let rel_diff = (sdf_2x_ink as f32 - native_2x_ink as f32).abs() / (native_2x_ink.max(1) as f32);
    assert!(
        rel_diff < 0.08,
        "2x HiDPI FontEmbolden SDF ink ({sdf_2x_ink}) must match native SparseStrips ({native_2x_ink}), rel_diff={rel_diff:.3}"
    );

    drop((
        colr_r,
        cbdt_r,
        over_r,
        unsup_r,
        sbix_r,
        v1_cyan_r,
        v1_yellow_r,
        reg_r,
        bold_r,
        sdf_2x_r,
        native_2x_r,
    ));
    assert_eq!(
        ctx.backend_device().live_resource_counts(),
        LiveResourceCounts::ZERO
    );
}

#[test]
fn stage3b2b_multipage_shelf_lru_eviction_external_lease_and_lcd_end_to_end() {
    let Some(ctx) = context() else {
        return;
    };

    // 1. 多页 Shelf-LRU 跨帧增长与驱逐压力测试（同一 `GpuRenderer` 连续渲染多种大字号占满 >4 页触发真实 LRU 驱逐）。
    {
        let mut cache =
            SceneCache::with_text_assets(fixture_assets("Tuffy", TUFFY)).expect("register tuffy");
        let env = white_env();
        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, 768, 512).expect("cfg"),
        );
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();
        let sample_str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

        for frame_i in 0..96_u32 {
            // 使用 <= 64px 的 96 档 0.125px 步进字号（52.0..=63.875px，确保留在 Path A MaskR8 池），
            // 累计占满 > 4 页（> 4M 像素）触发真实跨帧 LRU 驱逐。
            let sz = 52.0 + (frame_i as f32) * 0.125;
            let css = format!(
                "width: 768px; height: 512px; background-color: #ffffff; font-size: {sz:.3}px; color: #000000; overflow: hidden"
            );
            let snap = css_text_snapshot(sample_str, &css);
            let vp = Viewport::new(768.0, 512.0, 1.0).expect("vp");
            let sc = Scene::build_cached(&snap, vp, &env, &InteractionPaths::default(), &mut cache)
                .expect("sc");
            let stats = render_persistent(&ctx, &mut renderer, &sc, &mut paint, &mut persistent)
                .expect("render lru");
            persistent.commit_submitted(u64::from(frame_i) + 1, !stats.partial_encode());
            paint.commit();
            assert!(
                renderer.last_sparse_strip_count() == 0
                    && renderer.last_isolation_layer_count() == 0,
                "frame {frame_i} must remain pure Tier-0 SDF"
            );
        }
        let (mask_pages, _, _) = renderer.atlas_page_counts();
        let (mask_evictions, _, _) = renderer.atlas_eviction_counts();
        assert!(
            mask_pages >= 2,
            "large glyph stress must grow MaskR8 pool to multiple pages, got {mask_pages}"
        );
        assert!(
            mask_evictions >= 1,
            "24 frames of distinct large glyph sizes must trigger cross-frame LRU page eviction, got {mask_evictions}"
        );
        // 确认最后一帧仍然清晰绘制可见黑色文字像素（驱逐+清零无撕裂或残影）。
        let last_rgba = read_persistent_rgba(&ctx, &persistent, 768, 512);
        assert!(
            last_rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] < 40 && p[1] < 40 && p[2] < 40)
                .count()
                > 200
        );
    }

    // 2. `GpuRenderer::composite_external_surface_lease` 端到端验证（`BottomLeft` + `Straight` + `source_crop` + 失效拒绝）。
    {
        let dev = ctx.backend_device();
        let src_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage3b2b ext src"),
                4,
                4,
                TextureFormat::Rgba8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("src tex");
        // 上两行纯红，下两行半透明纯绿 `[0, 255, 0, 128]`（Straight Alpha）；
        // `BottomLeft` 翻转后，下两行绿色应出现在目标顶部，上两行红色出现在目标底部！
        let mut bytes = vec![0_u8; 4 * 4 * 4];
        for y in 0..4 {
            for x in 0..4 {
                let off = (y * 4 + x) * 4;
                if y < 2 {
                    bytes[off..off + 4].copy_from_slice(&[255, 0, 0, 255]);
                } else {
                    bytes[off..off + 4].copy_from_slice(&[0, 255, 0, 128]);
                }
            }
        }
        dev.write_texture_region(
            TextureCopyOrigin {
                texture: src_tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            &bytes,
            TextureDataLayout {
                offset: 0,
                bytes_per_row: 16,
                rows_per_image: Some(4),
            },
            Extent3d::d2(4, 4),
        )
        .expect("upload ext");
        let src_view = dev
            .create_texture_view(src_tex, &TextureViewDescriptor::default())
            .expect("src view");

        let desc = ExternalTextureDesc {
            width: 4,
            height: 4,
            format: TextureFormat::Rgba8Unorm,
            color_space: ColorSpace::LegacySrgb8,
            alpha_mode: ExternalAlphaMode::Straight,
            source_crop: Some(RectU32::new(0, 0, 4, 4)),
            orientation: ExternalOrientation::BottomLeft,
            sync: ExternalSyncKind::SameQueue,
        };
        let handle = dev
            .register_external_texture_view(desc, src_view)
            .expect("register ext");
        let mut lease = SurfaceLease::new(handle, dev.epoch().get(), 1, dev.adapter_luid(), desc);

        let dst_tex = dev
            .create_texture(&TextureDescriptor::d2(
                Some("stage3b2b ext dst"),
                64,
                64,
                TextureFormat::Bgra8Unorm,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .expect("dst tex");
        let dst_view = dev
            .create_texture_view(dst_tex, &TextureViewDescriptor::default())
            .expect("dst view");

        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, 64, 64).expect("cfg"),
        );
        renderer
            .composite_external_surface_lease(
                &lease,
                [8.0, 8.0, 56.0, 56.0],
                [12.0; 4],
                1.0,
                false,
                dst_view,
                Some(ClearColor::from_straight_rgba8([0, 0, 255, 255])),
            )
            .expect("composite lease");
        let rb = dev
            .readback_texture(dst_tex, Extent3d::d2(64, 64), TextureFormat::Bgra8Unorm)
            .expect("readback");
        // BGRA8 字节序：`[b, g, r, a]`。
        let corner = rb.pixel_4(9, 9).expect("corner");
        assert_eq!(
            corner,
            [255, 0, 0, 255],
            "outside rounded corner must remain blue clear"
        );
        let top_px = rb.pixel_4(32, 16).expect("top");
        assert!(
            top_px[1] > 115 && top_px[0] > 115 && top_px[2] < 10,
            "BottomLeft must put straight 50% green over blue at top (~B=127, G=128, R=0), got {top_px:?}"
        );
        let bot_px = rb.pixel_4(32, 48).expect("bot");
        assert_eq!(
            bot_px,
            [0, 0, 255, 255],
            "BottomLeft must put solid red at bottom"
        );

        lease.invalidate();
        assert!(
            renderer
                .composite_external_surface_lease(
                    &lease,
                    [8.0, 8.0, 56.0, 56.0],
                    [0.0; 4],
                    1.0,
                    false,
                    dst_view,
                    None,
                )
                .is_err(),
            "invalidated SurfaceLease must be rejected"
        );

        drop(renderer);
        dev.unregister_external_texture(handle);
        dev.destroy_texture_view(src_view);
        dev.destroy_texture(src_tex);
        dev.destroy_texture_view(dst_view);
        dev.destroy_texture(dst_tex);
    }

    // 3. 端到端 `GpuRenderer` 双源 LCD（`SubpixelLayout::Rgb` vs `Bgr` + `opacity-50` `AlphaBearing` 灰阶路由）。
    if ctx.capabilities().dual_source_blending {
        let mut cache =
            SceneCache::with_text_assets(fixture_assets("Tuffy", TUFFY)).expect("register tuffy");
        let env = white_env();
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view style="width: 220px; height: 140px; background-color: #ffffff; position: relative">
                    <view style="position: absolute; left: 8px; top: 4px; font-size: 36px; color: #ff0000">"HH"</view>
                    <view style="position: absolute; left: 8px; top: 48px; font-size: 32px; color: #000000">"HH"</view>
                    <view style="position: absolute; left: 8px; top: 96px; opacity: 0.5; font-size: 24px; color: #000000">"Alpha"</view>
                </view>
            }
        })
        .expect("mount lcd");
        let snap = app.presentation().expect("snap");
        let vp = Viewport::new(220.0, 140.0, 1.0).expect("vp");
        let sc = Scene::build_cached(&snap, vp, &env, &InteractionPaths::default(), &mut cache)
            .expect("sc");

        let cfg_rgb = RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, 220, 140)
            .expect("cfg")
            .with_subpixel_layout(SubpixelLayout::Rgb);
        let cfg_bgr = RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, 220, 140)
            .expect("cfg")
            .with_subpixel_layout(SubpixelLayout::Bgr);

        let (rgb_px, _, r_rgb) = render_with_config(&ctx, &sc, cfg_rgb);
        let (bgr_px, _, r_bgr) = render_with_config(&ctx, &sc, cfg_bgr);
        assert!(r_rgb.last_sparse_strip_count() == 0 && r_bgr.last_sparse_strip_count() == 0);
        // 主目标走 `LcdRgba8`（池 1 >= 1），`opacity: 0.5` 离屏组静态路由至 `MaskR8`（池 0 >= 1）。
        assert!(r_rgb.atlas_page_counts().0 >= 1 && r_rgb.atlas_page_counts().1 >= 1);
        assert!(r_bgr.atlas_page_counts().0 >= 1 && r_bgr.atlas_page_counts().1 >= 1);

        // BGR 上方纯红字必须保持纯红（绝不反色变蓝）。
        let mut red_count = 0usize;
        let mut blue_count = 0usize;
        for y in 0..48_u32 {
            for x in 0..220_u32 {
                let p = px_at(&bgr_px, 220, x, y);
                if p[0] > 240 && p[1] < 15 && p[2] < 15 {
                    red_count += 1;
                } else if p[2] > 240 && p[0] < 15 && p[1] < 15 {
                    blue_count += 1;
                }
            }
        }
        assert!(red_count > 30, "BGR screen must keep solid red text ink");
        assert_eq!(
            blue_count, 0,
            "BGR screen must never invert red text to blue"
        );

        // 中部黑字在 RGB vs BGR 屏上必须存在 R/B 镜像彩边。
        let mut mirrored = false;
        for y in 48..96_u32 {
            for x in 0..220_u32 {
                let a = px_at(&rgb_px, 220, x, y);
                let b = px_at(&bgr_px, 220, x, y);
                if a[0] == b[2] && a[2] == b[0] && a[0] != a[2] {
                    mirrored = true;
                }
            }
        }
        assert!(
            mirrored,
            "RGB vs BGR surfaces must mirror horizontal subpixel fringes on black text"
        );
    }

    // 4. 满 4 页 `MaskR8` 下 `ScenePatchManifest` 局部增量规划（旋转/缩放图标补丁触发图集分配）回归：
    //    确认增量快路径预钉活跃页并在发生 LRU 驱逐时回退全量重规划，重叠静态文字像素零损坏。
    {
        let mut cache =
            SceneCache::with_text_assets(fixture_assets("Tuffy", TUFFY)).expect("register tuffy");
        let env = white_env();
        let mut renderer = GpuRenderer::new(
            &ctx,
            RenderTargetConfig::from_gpu_format(TextureFormat::Bgra8Unorm, 768, 512).expect("cfg"),
        );
        let mut paint = PaintCache::new();
        let mut persistent = PersistentTarget::new();
        let filler = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

        // 先用 <= 64px Path A 字号（52.0..=63.875px）撑满全部 4 页 MaskR8。
        for frame_i in 0..96_u32 {
            let sz = 52.0 + (frame_i as f32) * 0.125;
            let css = format!(
                "width: 768px; height: 512px; background-color: #ffffff; font-size: {sz:.3}px; color: #000000; overflow: hidden"
            );
            let snap = css_text_snapshot(filler, &css);
            let vp = Viewport::new(768.0, 512.0, 1.0).expect("vp");
            let sc = Scene::build_cached(&snap, vp, &env, &InteractionPaths::default(), &mut cache)
                .expect("sc");
            let stats = render_persistent(&ctx, &mut renderer, &sc, &mut paint, &mut persistent)
                .expect("warm fill");
            persistent.commit_submitted(u64::from(frame_i) + 1, !stats.partial_encode());
            paint.commit();
        }
        assert_eq!(renderer.atlas_page_counts().0, 4);

        // 挂载静态文字 + 连续缩放动画图标（`@keyframes` 驱动真实 Tier-1C `ScenePatchManifest` 局部帧），
        // 连续放大 96px 图标迫使满 4 页 `MaskR8` 池在增量补丁阶段触发真实 LRU 驱逐，验证重叠静态文字零损坏。
        use zenui_style::cascade::{CapabilityMatrix, CompiledSheet, Compose, ComposeInput};
        let css = "@keyframes grow { from { transform: scale(1); } to { transform: scale(2.4); } }\n\
             [data-k=\"root\"] { position: relative; width: 768px; height: 512px; background-color: #ffffff; }\n\
             [data-k=\"txt\"] { position: absolute; left: 24px; top: 24px; font-size: 40px; color: #000000; }\n\
             [data-k=\"ico\"] { position: absolute; left: 24px; top: 24px; width: 96px; height: 96px; color: #ff0000; animation: grow 1s linear infinite; }\n";
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("parse css");
        let sref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern css"));
        let mut compose = ComposeInput::new();
        compose.push_scope(sref);
        let styles = Compose::run(compose).expect("compose");
        let nid = |raw: u32| NodeId::mint(1, NodeRef::new(raw, 1).expect("node ref"));
        let attr =
            |k: &'static str, v: &str| SnapshotAttr::new(k, SnapshotValue::text(v.to_owned()));
        let text_el = SnapshotElement::new(
            nid(2),
            "view",
            vec![attr("data-k", "txt")],
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Text(SnapshotText::new(
                nid(3).presentation_key(),
                "STAY".to_owned(),
            ))],
        )
        .with_style_set(styles);
        let icon_el = SnapshotElement::new(
            nid(4),
            "icon",
            vec![
                SnapshotAttr::new("glyph", SnapshotValue::Icon(zenui_icons_lucide::CHECK)),
                attr("data-k", "ico"),
            ],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(styles);
        let root = SnapshotElement::new(
            nid(1),
            "view",
            vec![attr("data-k", "root")],
            None,
            SnapshotSemantics::default(),
            vec![
                SnapshotNode::Element(text_el),
                SnapshotNode::Element(icon_el),
            ],
        )
        .with_style_set(styles);
        let anim_snap = PresentationSnapshot::new(
            vec![SnapshotNode::Element(root)],
            None,
            Appearance::Light,
            Vec::new(),
            1,
        );
        let vp = Viewport::new(768.0, 512.0, 1.0).expect("vp");

        // 建立基线帧（Frame 0 + Frame 1 触发动画变换层），随后连续推进触发 Tier-1C `ScenePatchManifest`。
        for step in 0..2_u64 {
            if step > 0 {
                cache.advance(std::time::Duration::from_millis(50));
            }
            let sc = Scene::build_cached(
                &anim_snap,
                vp,
                &env,
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("sc base");
            let st = render_persistent(&ctx, &mut renderer, &sc, &mut paint, &mut persistent)
                .expect("render base");
            persistent.commit_submitted(100 + step, !st.partial_encode());
            paint.commit();
        }

        let mut saw_partial = false;
        for step in 0..8_u64 {
            cache.advance(std::time::Duration::from_millis(90));
            let sc_k = Scene::build_cached(
                &anim_snap,
                vp,
                &env,
                &InteractionPaths::default(),
                &mut cache,
            )
            .expect("sc_k");
            let st_k = render_persistent(&ctx, &mut renderer, &sc_k, &mut paint, &mut persistent)
                .expect("render patched");
            if st_k.partial_encode() {
                saw_partial = true;
            }
            assert!(
                renderer.last_sparse_strip_count() == 0
                    && renderer.last_isolation_layer_count() == 0,
                "patched icon frame {step} must remain pure Tier-0 SDF"
            );
            persistent.commit_submitted(110 + step, !st_k.partial_encode());
            paint.commit();
            let frame_px = read_persistent_rgba(&ctx, &persistent, 768, 512);
            let black_text_px = frame_px
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] < 30 && p[1] < 30 && p[2] < 30)
                .count();
            assert!(
                black_text_px > 250,
                "patched icon frame {step} must never corrupt cached static text glyphs (black_text_px={black_text_px})"
            );
        }
        assert!(
            saw_partial,
            "animated icon scale sequence must exercise persistent partial encoding"
        );
    }

    assert_eq!(
        ctx.backend_device().live_resource_counts(),
        LiveResourceCounts::ZERO
    );
}
