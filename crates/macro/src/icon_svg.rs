//! 编译期 SVG 图标过程宏实现：`icon_svg!` 与 `icon_file!`。
//!
//! 在宿主宏展开阶段使用 `roxmltree` + `svgtypes` + `kurbo` 将内联或文件 SVG 解析、归一化至
//! `max(viewbox_w, viewbox_h) == 24.0` 的 Q8.8 字节码，输出 `const` 右值提升的
//! `#root::asset::IconGlyph::new(&#root::asset::IconGlyphData { ... })`，运行期零 XML 解析器开销。

use std::path::PathBuf;

use kurbo::{Affine, Arc as KurboArc, PathEl, Point, SvgArc, Vec2};
use proc_macro2::{Span, TokenStream};
use quote::quote;
use svgtypes::{
    Color as SvgColor, PathParser, PathSegment, PointsParser, TransformListParser,
    TransformListToken, ViewBox,
};
use syn::parse::{Parse, ParseStream};
use syn::{LitBool, LitStr};
use zenui_asset::{
    ICON_DESIGN_SIZE, IconCap, IconFlags, IconJoin, IconLayerPaint, MAX_MITER_LIMIT,
    compute_bounds_q256, compute_icon_content_hash, encode_q256_i16, encode_q256_u16,
    icon_bytecode::IconBytecodeEncoder,
};

use crate::{default_root, scope};

const ARC_TOLERANCE: f64 = 0.05;
const MAX_ICON_PATH_OPS: usize = 8192;

struct IconMacroInput {
    root: syn::Path,
    name: Option<String>,
    rtl_mirror: bool,
    literal: LitStr,
}

impl Parse for IconMacroInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut root: Option<syn::Path> = None;
        let mut name: Option<String> = None;
        let mut rtl_mirror: Option<bool> = None;

        while input.peek(syn::Ident) {
            let fork = input.fork();
            let _ident: syn::Ident = fork.parse()?;
            if !fork.peek(syn::Token![=]) {
                break;
            }
            let ident: syn::Ident = input.parse()?;
            let _: syn::Token![=] = input.parse()?;
            if scope::is_ident(&ident, "root") {
                if root.is_some() {
                    return Err(syn::Error::new(
                        ident.span(),
                        "duplicate `root = <path>;` prefix",
                    ));
                }
                root = Some(input.parse()?);
            } else if scope::is_ident(&ident, "name") {
                if name.is_some() {
                    return Err(syn::Error::new(
                        ident.span(),
                        "duplicate `name = \"...\";` prefix",
                    ));
                }
                let lit: LitStr = input.parse()?;
                let val = lit.value();
                if val.is_empty() {
                    return Err(syn::Error::new(
                        lit.span(),
                        "`name` must be a non-empty string",
                    ));
                }
                name = Some(val);
            } else if scope::is_ident(&ident, "rtl_mirror") {
                if rtl_mirror.is_some() {
                    return Err(syn::Error::new(
                        ident.span(),
                        "duplicate `rtl_mirror = true|false;` prefix",
                    ));
                }
                let lit: LitBool = input.parse()?;
                rtl_mirror = Some(lit.value);
            } else {
                return Err(syn::Error::new(
                    ident.span(),
                    format!(
                        "unknown icon macro option `{ident}`; supported options are `root`, `name`, `rtl_mirror`"
                    ),
                ));
            }
            let _: syn::Token![;] = input.parse()?;
        }

        let literal: LitStr = input.parse()?;
        if !input.is_empty() {
            return Err(input.error("unexpected trailing tokens after SVG string/path literal"));
        }
        Ok(Self {
            root: root.unwrap_or_else(default_root),
            name,
            rtl_mirror: rtl_mirror.unwrap_or(false),
            literal,
        })
    }
}

pub(crate) fn expand_icon_svg(input: TokenStream) -> syn::Result<TokenStream> {
    let parsed: IconMacroInput = syn::parse2(input)?;
    let compiled = compile_svg_document(
        &parsed.literal.value(),
        parsed.name.as_deref(),
        parsed.rtl_mirror,
        parsed.literal.span(),
    )?;
    Ok(emit_icon_glyph(&parsed.root, &compiled, None))
}

pub(crate) fn expand_icon_file(input: TokenStream) -> syn::Result<TokenStream> {
    let parsed: IconMacroInput = syn::parse2(input)?;
    let rel_path = parsed.literal.value();
    if rel_path.is_empty() {
        return Err(syn::Error::new(
            parsed.literal.span(),
            "`icon_file!` expects a non-empty relative SVG file path",
        ));
    }
    if std::path::Path::new(&rel_path).is_absolute() {
        return Err(syn::Error::new(
            parsed.literal.span(),
            "`icon_file!` expects a relative SVG file path, not an absolute path",
        ));
    }
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").map_err(|_| {
        syn::Error::new(
            parsed.literal.span(),
            "`icon_file!` requires CARGO_MANIFEST_DIR to resolve relative SVG paths",
        )
    })?;
    let abs_path = PathBuf::from(&manifest_dir).join(&rel_path);
    let svg_text = std::fs::read_to_string(&abs_path).map_err(|err| {
        syn::Error::new(
            parsed.literal.span(),
            format!("failed to read SVG file `{}`: {err}", abs_path.display()),
        )
    })?;
    let abs_str = abs_path.to_str().ok_or_else(|| {
        syn::Error::new(
            parsed.literal.span(),
            "SVG file path contains non-UTF-8 characters",
        )
    })?;
    let compiled = compile_svg_document(
        &svg_text,
        parsed.name.as_deref(),
        parsed.rtl_mirror,
        parsed.literal.span(),
    )?;
    Ok(emit_icon_glyph(&parsed.root, &compiled, Some(abs_str)))
}

struct CompiledSvgIcon {
    content_hash: u64,
    bytecode: Vec<u8>,
    name: Option<String>,
    viewbox_w_q256: u16,
    viewbox_h_q256: u16,
    default_stroke_q256: u16,
    flags: IconFlags,
    bounds_q256: [i16; 4],
}

fn emit_icon_glyph(
    root: &syn::Path,
    icon: &CompiledSvgIcon,
    tracked_abs_file: Option<&str>,
) -> TokenStream {
    let hash = icon.content_hash;
    let bytecode = &icon.bytecode;
    let name_expr = match &icon.name {
        Some(n) => quote! { ::core::option::Option::Some(#n) },
        None => quote! { ::core::option::Option::None },
    };
    let vw = icon.viewbox_w_q256;
    let vh = icon.viewbox_h_q256;
    let ds = icon.default_stroke_q256;
    let flags_bits = icon.flags.bits();
    let [b0, b1, b2, b3] = icon.bounds_q256;

    let glyph_expr = quote! {
        #root::asset::IconGlyph::new(&#root::asset::IconGlyphData {
            content_hash: #hash,
            bytecode: &[#(#bytecode),*],
            name: #name_expr,
            viewbox_w_q256: #vw,
            viewbox_h_q256: #vh,
            default_stroke_q256: #ds,
            flags: #root::asset::IconFlags(#flags_bits),
            bounds_q256: [#b0, #b1, #b2, #b3],
        })
    };

    if let Some(abs_path) = tracked_abs_file {
        quote! {{
            const _: &[u8] = ::core::include_bytes!(#abs_path);
            #glyph_expr
        }}
    } else {
        glyph_expr
    }
}

#[derive(Clone, Copy, Debug)]
enum PaintSpec {
    None,
    CurrentColor,
    Fixed([u8; 4]),
}

#[derive(Clone, Copy, Debug)]
struct InheritedStyle {
    fill: PaintSpec,
    stroke: PaintSpec,
    stroke_width: f64,
    cap: IconCap,
    join: IconJoin,
    miter_limit: f64,
    even_odd: bool,
    opacity: f64,
    fill_opacity: f64,
    stroke_opacity: f64,
}

impl Default for InheritedStyle {
    fn default() -> Self {
        Self {
            // SVG 默认 fill="black"，stroke="none"；图标在 `<svg>` 根节点可覆写为 `fill="none" stroke="currentColor"`。
            fill: PaintSpec::CurrentColor,
            stroke: PaintSpec::None,
            stroke_width: 1.0,
            cap: IconCap::Butt,
            join: IconJoin::Miter,
            miter_limit: 4.0,
            even_odd: false,
            opacity: 1.0,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
        }
    }
}

struct CompiledLayer {
    paint: IconLayerPaint,
    ops: Vec<PathOp>,
    uses_explicit_color: bool,
    is_duotone: bool,
    has_miter: bool,
    has_square_cap: bool,
}

#[derive(Clone, Copy)]
enum PathOp {
    MoveTo(i16, i16),
    LineTo(i16, i16),
    QuadTo(i16, i16, i16, i16),
    CubicTo(i16, i16, i16, i16, i16, i16),
    Close,
}

fn compile_svg_document(
    svg_text: &str,
    name: Option<&str>,
    rtl_mirror: bool,
    span: Span,
) -> syn::Result<CompiledSvgIcon> {
    let doc = roxmltree::Document::parse(svg_text)
        .map_err(|e| syn::Error::new(span, format!("invalid SVG XML: {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        return Err(syn::Error::new(
            span,
            format!(
                "expected `<svg>` root element, found `<{}>`",
                root.tag_name().name()
            ),
        ));
    }

    let vb = parse_svg_viewbox(&root, span)?;
    let max_dim = vb.w.max(vb.h);
    if !max_dim.is_finite() || max_dim <= 0.0 {
        return Err(syn::Error::new(
            span,
            "SVG viewBox dimensions must be positive",
        ));
    }
    let norm_scale = f64::from(ICON_DESIGN_SIZE) / max_dim;
    let norm_w = vb.w * norm_scale;
    let norm_h = vb.h * norm_scale;
    let viewbox_w_q256 = encode_q256_u16(norm_w)
        .ok_or_else(|| syn::Error::new(span, "normalized SVG viewBox width out of Q8.8 range"))?;
    let viewbox_h_q256 = encode_q256_u16(norm_h)
        .ok_or_else(|| syn::Error::new(span, "normalized SVG viewBox height out of Q8.8 range"))?;
    if viewbox_w_q256 == 0 || viewbox_h_q256 == 0 {
        return Err(syn::Error::new(
            span,
            "SVG viewBox aspect ratio is too extreme for Q8.8 representation",
        ));
    }
    let root_transform = Affine::scale(norm_scale) * Affine::translate((-vb.x, -vb.y));

    let root_style = apply_node_style(InheritedStyle::default(), &root, span)?;
    let default_stroke = match root_style.stroke {
        PaintSpec::None => 0.0,
        _ => (root_style.stroke_width * norm_scale).max(0.0),
    };
    let default_stroke_q256 = if default_stroke > 0.0 {
        encode_q256_u16(default_stroke)
            .ok_or_else(|| syn::Error::new(span, "SVG default stroke-width out of Q8.8 range"))?
            .max(1)
    } else {
        0
    };

    let mut layers: Vec<CompiledLayer> = Vec::new();
    let mut total_ops = 0_usize;
    collect_svg_children(
        &root,
        root_style,
        root_transform,
        default_stroke_q256,
        &mut layers,
        &mut total_ops,
        span,
    )?;

    let mut flags = IconFlags::NONE;
    if rtl_mirror {
        flags = flags.union(IconFlags::RTL_MIRROR);
    }
    let mut draw_ops = 0_usize;
    for layer in &layers {
        if layer.paint.fill {
            flags = flags.union(IconFlags::HAS_FILL);
            draw_ops += 1;
        }
        if layer.paint.stroke {
            flags = flags.union(IconFlags::HAS_STROKE);
            draw_ops += 1;
        }
        if layer.paint.even_odd {
            flags = flags.union(IconFlags::EVEN_ODD);
        }
        if layer.is_duotone {
            flags = flags.union(IconFlags::DUOTONE);
        }
        if layer.uses_explicit_color {
            flags = flags.union(IconFlags::MULTICOLOR);
        }
        if layer.has_miter {
            flags = flags.union(IconFlags::HAS_MITER);
        }
        if layer.has_square_cap {
            flags = flags.union(IconFlags::HAS_SQUARE_CAP);
        }
    }
    if draw_ops > 1 {
        flags = flags.union(IconFlags::MULTI_OP);
    }

    let mut enc = IconBytecodeEncoder::new();
    let is_default_single_stroke =
        layers.len() == 1 && layers[0].paint == IconLayerPaint::default();
    if is_default_single_stroke {
        encode_ops(&mut enc, &layers[0].ops);
    } else {
        for layer in &layers {
            if layer.ops.is_empty() {
                continue;
            }
            enc.begin_layer(layer.paint);
            encode_ops(&mut enc, &layer.ops);
            enc.end_layer();
        }
    }
    let bytecode = enc.finish();
    let bounds_q256 = compute_bounds_q256(&bytecode)
        .ok_or_else(|| syn::Error::new(span, "internal error: invalid compiled icon bytecode"))?;
    let content_hash = compute_icon_content_hash(
        &bytecode,
        name,
        viewbox_w_q256,
        viewbox_h_q256,
        default_stroke_q256,
        flags,
        bounds_q256,
    );

    Ok(CompiledSvgIcon {
        content_hash,
        bytecode,
        name: name.map(str::to_owned),
        viewbox_w_q256,
        viewbox_h_q256,
        default_stroke_q256,
        flags,
        bounds_q256,
    })
}

fn parse_svg_viewbox(root: &roxmltree::Node<'_, '_>, span: Span) -> syn::Result<ViewBox> {
    if let Some(vb_attr) = root.attribute("viewBox") {
        let vb: ViewBox = vb_attr
            .parse()
            .map_err(|e| syn::Error::new(span, format!("invalid SVG viewBox `{vb_attr}`: {e}")))?;
        if !vb.w.is_finite() || !vb.h.is_finite() || vb.w <= 0.0 || vb.h <= 0.0 {
            return Err(syn::Error::new(
                span,
                "SVG viewBox width and height must be finite and positive",
            ));
        }
        return Ok(vb);
    }
    if let (Some(w_attr), Some(h_attr)) = (root.attribute("width"), root.attribute("height")) {
        let w = parse_svg_number(w_attr, span)?;
        let h = parse_svg_number(h_attr, span)?;
        if w > 0.0 && h > 0.0 {
            return Ok(ViewBox::new(0.0, 0.0, w, h));
        }
    }
    Err(syn::Error::new(
        span,
        "SVG root element must specify a valid `viewBox` (or numeric `width` and `height`)",
    ))
}

fn parse_svg_number(raw: &str, span: Span) -> syn::Result<f64> {
    let trimmed = raw.trim().trim_end_matches("px").trim();
    let v: f64 = trimmed
        .parse()
        .map_err(|_| syn::Error::new(span, format!("invalid SVG numeric attribute `{raw}`")))?;
    if !v.is_finite() {
        return Err(syn::Error::new(
            span,
            format!("non-finite SVG number `{raw}`"),
        ));
    }
    Ok(v)
}

fn apply_node_style(
    mut style: InheritedStyle,
    node: &roxmltree::Node<'_, '_>,
    span: Span,
) -> syn::Result<InheritedStyle> {
    for unsupported in [
        "style",
        "class",
        "stroke-dasharray",
        "stroke-dashoffset",
        "clip-path",
        "mask",
        "filter",
        "display",
        "visibility",
    ] {
        if node.attribute(unsupported).is_some() {
            return Err(syn::Error::new(
                span,
                format!("unsupported SVG attribute `{unsupported}` inside icon"),
            ));
        }
    }
    if let Some(fill) = node.attribute("fill") {
        style.fill = parse_paint_str(fill, span)?;
    }
    if let Some(stroke) = node.attribute("stroke") {
        style.stroke = parse_paint_str(stroke, span)?;
    }
    if let Some(sw) = node.attribute("stroke-width") {
        style.stroke_width = parse_svg_number(sw, span)?.max(0.0);
    }
    if let Some(cap) = node.attribute("stroke-linecap") {
        style.cap = match cap.trim() {
            "round" => IconCap::Round,
            "butt" => IconCap::Butt,
            "square" => IconCap::Square,
            other => {
                return Err(syn::Error::new(
                    span,
                    format!("unsupported `stroke-linecap=\"{other}\"`"),
                ));
            }
        };
    }
    if let Some(join) = node.attribute("stroke-linejoin") {
        style.join = match join.trim() {
            "round" => IconJoin::Round,
            "miter" => IconJoin::Miter,
            "bevel" => IconJoin::Bevel,
            other => {
                return Err(syn::Error::new(
                    span,
                    format!("unsupported `stroke-linejoin=\"{other}\"`"),
                ));
            }
        };
    }
    if let Some(ml) = node.attribute("stroke-miterlimit") {
        let v = parse_svg_number(ml, span)?;
        style.miter_limit = v.clamp(1.0, f64::from(MAX_MITER_LIMIT));
    }
    if let Some(fr) = node.attribute("fill-rule") {
        style.even_odd = match fr.trim() {
            "nonzero" => false,
            "evenodd" => true,
            other => {
                return Err(syn::Error::new(
                    span,
                    format!("unsupported `fill-rule=\"{other}\"`"),
                ));
            }
        };
    }
    if let Some(op) = node.attribute("opacity") {
        style.opacity *= parse_svg_number(op, span)?.clamp(0.0, 1.0);
    }
    // SVG 规范：`fill-opacity` 与 `stroke-opacity` 为继承覆写属性，子节点显式声明直接替换而非相乘；
    // 只有组级 `opacity` 沿树累积相乘。
    if let Some(op) = node.attribute("fill-opacity") {
        style.fill_opacity = parse_svg_number(op, span)?.clamp(0.0, 1.0);
    }
    if let Some(op) = node.attribute("stroke-opacity") {
        style.stroke_opacity = parse_svg_number(op, span)?.clamp(0.0, 1.0);
    }
    Ok(style)
}

fn parse_paint_str(raw: &str, span: Span) -> syn::Result<PaintSpec> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(PaintSpec::None);
    }
    if trimmed.eq_ignore_ascii_case("currentColor") {
        return Ok(PaintSpec::CurrentColor);
    }
    if trimmed.starts_with("url(") {
        return Err(syn::Error::new(
            span,
            format!("unsupported SVG paint server `{trimmed}` in icon"),
        ));
    }
    let c: SvgColor = trimmed
        .parse()
        .map_err(|e| syn::Error::new(span, format!("invalid SVG color `{trimmed}`: {e}")))?;
    Ok(PaintSpec::Fixed([c.red, c.green, c.blue, c.alpha]))
}

fn parse_node_transform(node: &roxmltree::Node<'_, '_>, span: Span) -> syn::Result<Affine> {
    let Some(raw) = node.attribute("transform") else {
        return Ok(Affine::IDENTITY);
    };
    let mut acc = Affine::IDENTITY;
    for token in TransformListParser::from(raw) {
        let token = token
            .map_err(|e| syn::Error::new(span, format!("invalid SVG transform `{raw}`: {e}")))?;
        let step = match token {
            TransformListToken::Matrix { a, b, c, d, e, f } => Affine::new([a, b, c, d, e, f]),
            TransformListToken::Translate { tx, ty } => Affine::translate((tx, ty)),
            TransformListToken::Scale { sx, sy } => Affine::scale_non_uniform(sx, sy),
            TransformListToken::Rotate { angle } => Affine::rotate(angle.to_radians()),
            TransformListToken::SkewX { angle } => {
                Affine::new([1.0, 0.0, angle.to_radians().tan(), 1.0, 0.0, 0.0])
            }
            TransformListToken::SkewY { angle } => {
                Affine::new([1.0, angle.to_radians().tan(), 0.0, 1.0, 0.0, 0.0])
            }
        };
        acc *= step;
    }
    Ok(acc)
}

fn collect_svg_children(
    parent: &roxmltree::Node<'_, '_>,
    inherited: InheritedStyle,
    parent_tf: Affine,
    default_stroke_q256: u16,
    layers: &mut Vec<CompiledLayer>,
    total_ops: &mut usize,
    span: Span,
) -> syn::Result<()> {
    for child in parent.children().filter(|n| n.is_element()) {
        let tag = child.tag_name().name();
        match tag {
            "title" | "desc" | "metadata" => continue,
            "g" => {
                let style = apply_node_style(inherited, &child, span)?;
                let tf = parent_tf * parse_node_transform(&child, span)?;
                collect_svg_children(
                    &child,
                    style,
                    tf,
                    default_stroke_q256,
                    layers,
                    total_ops,
                    span,
                )?;
            }
            "path" | "circle" | "ellipse" | "rect" | "line" | "polyline" | "polygon" => {
                let style = apply_node_style(inherited, &child, span)?;
                let tf = parent_tf * parse_node_transform(&child, span)?;
                let eff_fill_op = (style.opacity * style.fill_opacity).clamp(0.0, 1.0);
                let eff_stroke_op = (style.opacity * style.stroke_opacity).clamp(0.0, 1.0);
                let has_fill = !matches!(style.fill, PaintSpec::None) && eff_fill_op > 0.0;
                let has_stroke = !matches!(style.stroke, PaintSpec::None)
                    && style.stroke_width > 0.0
                    && eff_stroke_op > 0.0;
                if !has_fill && !has_stroke {
                    continue;
                }
                let coeff = tf.as_coeffs();
                let sx = coeff[0].hypot(coeff[1]);
                let sy = coeff[2].hypot(coeff[3]);
                let max_linear_scale = sx.max(sy).max(1e-6);
                let arc_tol = (ARC_TOLERANCE / max_linear_scale).clamp(1e-6, 1e6);
                let chord_eps = (1e-6 / max_linear_scale).clamp(1e-12, 1e-4);
                let remaining_ops = MAX_ICON_PATH_OPS.saturating_sub(*total_ops);
                let raw_els =
                    element_to_path_elements(&child, tag, arc_tol, chord_eps, remaining_ops, span)?;
                let ops = transform_and_quantize_path(&raw_els, tf, has_stroke, span)?;
                if ops.is_empty() {
                    continue;
                }
                *total_ops = total_ops.saturating_add(ops.len());
                if *total_ops > MAX_ICON_PATH_OPS {
                    return Err(syn::Error::new(
                        span,
                        format!("SVG icon exceeds maximum path op budget ({MAX_ICON_PATH_OPS})"),
                    ));
                }

                let stroke_scale = (sx * sy).sqrt();
                let scaled_stroke = (style.stroke_width * stroke_scale).max(0.0);
                // 避免极细正描边量化为 `0` 后与 `SetStrokeWidth(0)`（继承默认描边）哨兵碰撞。
                let stroke_width_q256 = if has_stroke {
                    let q = encode_q256_u16(scaled_stroke)
                        .ok_or_else(|| {
                            syn::Error::new(span, "transformed SVG stroke-width out of Q8.8 range")
                        })?
                        .max(1);
                    (q != default_stroke_q256).then_some(q)
                } else {
                    None
                };

                let fill_rgba = match style.fill {
                    PaintSpec::Fixed(c) if has_fill => Some(c),
                    _ => None,
                };
                let stroke_rgba = match style.stroke {
                    PaintSpec::Fixed(c) if has_stroke => Some(c),
                    _ => None,
                };
                let fill_opacity_u8 = (eff_fill_op * 255.0).round().clamp(0.0, 255.0) as u8;
                let stroke_opacity_u8 = (eff_stroke_op * 255.0).round().clamp(0.0, 255.0) as u8;
                let miter_q256 = encode_q256_u16(style.miter_limit.min(f64::from(MAX_MITER_LIMIT)))
                    .unwrap_or(zenui_asset::MAX_MITER_LIMIT_Q256);

                let paint = IconLayerPaint {
                    fill: has_fill,
                    stroke: has_stroke,
                    even_odd: has_fill && style.even_odd,
                    fill_rgba,
                    stroke_rgba,
                    fill_opacity: if has_fill { fill_opacity_u8 } else { 255 },
                    stroke_opacity: if has_stroke { stroke_opacity_u8 } else { 255 },
                    stroke_width_q256,
                    cap: if has_stroke {
                        style.cap
                    } else {
                        IconCap::Round
                    },
                    join: if has_stroke {
                        style.join
                    } else {
                        IconJoin::Round
                    },
                    miter_limit_q256: miter_q256,
                };

                // 仅当连续图层均为不透明纯描边且绘制状态完全一致时合并以压缩字节码；
                // 含填充、半透明或描边+填充的元素必须保留独立图层，防止破坏 evenodd 奇偶规则、
                // 反向绕数抵消、半透明叠色（如 0.5 叠 0.5 = 0.75）及画家序。
                let can_coalesce_opaque_stroke = !paint.fill
                    && paint.stroke
                    && paint.stroke_opacity == 255
                    && paint.stroke_rgba.is_none_or(|c| c[3] == 255);
                if can_coalesce_opaque_stroke
                    && let Some(last) = layers.last_mut()
                    && last.paint == paint
                {
                    last.ops.extend(ops);
                } else {
                    layers.push(CompiledLayer {
                        paint,
                        ops,
                        uses_explicit_color: fill_rgba.is_some() || stroke_rgba.is_some(),
                        is_duotone: (has_fill && fill_opacity_u8 < 255)
                            || (has_stroke && stroke_opacity_u8 < 255),
                        has_miter: has_stroke && style.join == IconJoin::Miter,
                        has_square_cap: has_stroke && style.cap == IconCap::Square,
                    });
                }
            }
            other => {
                return Err(syn::Error::new(
                    span,
                    format!("unsupported SVG element `<{other}>` inside icon"),
                ));
            }
        }
    }
    Ok(())
}

fn element_to_path_elements(
    node: &roxmltree::Node<'_, '_>,
    tag: &str,
    arc_tol: f64,
    chord_eps: f64,
    max_ops: usize,
    span: Span,
) -> syn::Result<Vec<PathEl>> {
    match tag {
        "path" => {
            let d = node
                .attribute("d")
                .ok_or_else(|| syn::Error::new(span, "`<path>` missing `d` attribute"))?;
            parse_d_to_path_els(d, arc_tol, chord_eps, max_ops, span)
        }
        "line" => {
            let x1 = parse_opt_num(node, "x1", 0.0, span)?;
            let y1 = parse_opt_num(node, "y1", 0.0, span)?;
            let x2 = parse_opt_num(node, "x2", 0.0, span)?;
            let y2 = parse_opt_num(node, "y2", 0.0, span)?;
            Ok(vec![
                PathEl::MoveTo(Point::new(x1, y1)),
                PathEl::LineTo(Point::new(x2, y2)),
            ])
        }
        "circle" => {
            let cx = parse_opt_num(node, "cx", 0.0, span)?;
            let cy = parse_opt_num(node, "cy", 0.0, span)?;
            let r = parse_opt_num(node, "r", 0.0, span)?;
            if r <= 0.0 {
                return Ok(Vec::new());
            }
            Ok(ellipse_to_path_els(cx, cy, r, r))
        }
        "ellipse" => {
            let cx = parse_opt_num(node, "cx", 0.0, span)?;
            let cy = parse_opt_num(node, "cy", 0.0, span)?;
            let rx = parse_opt_num(node, "rx", 0.0, span)?;
            let ry = parse_opt_num(node, "ry", 0.0, span)?;
            if rx <= 0.0 || ry <= 0.0 {
                return Ok(Vec::new());
            }
            Ok(ellipse_to_path_els(cx, cy, rx, ry))
        }
        "rect" => {
            let x = parse_opt_num(node, "x", 0.0, span)?;
            let y = parse_opt_num(node, "y", 0.0, span)?;
            let w = parse_opt_num(node, "width", 0.0, span)?;
            let h = parse_opt_num(node, "height", 0.0, span)?;
            if w <= 0.0 || h <= 0.0 {
                return Ok(Vec::new());
            }
            let raw_rx = node.attribute("rx");
            let raw_ry = node.attribute("ry");
            let (mut rx, mut ry) = match (raw_rx, raw_ry) {
                (Some(a), Some(b)) => (parse_svg_number(a, span)?, parse_svg_number(b, span)?),
                (Some(a), None) => {
                    let v = parse_svg_number(a, span)?;
                    (v, v)
                }
                (None, Some(b)) => {
                    let v = parse_svg_number(b, span)?;
                    (v, v)
                }
                (None, None) => (0.0, 0.0),
            };
            rx = rx.clamp(0.0, w * 0.5);
            ry = ry.clamp(0.0, h * 0.5);
            if rx <= 0.0 || ry <= 0.0 {
                Ok(vec![
                    PathEl::MoveTo(Point::new(x, y)),
                    PathEl::LineTo(Point::new(x + w, y)),
                    PathEl::LineTo(Point::new(x + w, y + h)),
                    PathEl::LineTo(Point::new(x, y + h)),
                    PathEl::ClosePath,
                ])
            } else {
                let d = format!(
                    "M{} {}h{}a{} {} 0 0 1 {} {}v{}a{} {} 0 0 1 {} {}h{}a{} {} 0 0 1 {} {}v{}a{} {} 0 0 1 {} {}Z",
                    x + rx,
                    y,
                    w - 2.0 * rx,
                    rx,
                    ry,
                    rx,
                    ry,
                    h - 2.0 * ry,
                    rx,
                    ry,
                    -rx,
                    ry,
                    -(w - 2.0 * rx),
                    rx,
                    ry,
                    -rx,
                    -ry,
                    -(h - 2.0 * ry),
                    rx,
                    ry,
                    rx,
                    -ry
                );
                parse_d_to_path_els(&d, arc_tol, chord_eps, max_ops, span)
            }
        }
        "polyline" | "polygon" => {
            let pts_attr = node.attribute("points").ok_or_else(|| {
                syn::Error::new(span, format!("`<{tag}>` missing `points` attribute"))
            })?;
            let mut out = Vec::new();
            for (idx, (px, py)) in PointsParser::from(pts_attr).enumerate() {
                if idx == 0 {
                    out.push(PathEl::MoveTo(Point::new(px, py)));
                } else {
                    out.push(PathEl::LineTo(Point::new(px, py)));
                }
            }
            if tag == "polygon" && !out.is_empty() {
                out.push(PathEl::ClosePath);
            }
            Ok(out)
        }
        _ => unreachable!(),
    }
}

fn parse_opt_num(
    node: &roxmltree::Node<'_, '_>,
    attr: &str,
    default: f64,
    span: Span,
) -> syn::Result<f64> {
    match node.attribute(attr) {
        Some(raw) => parse_svg_number(raw, span),
        None => Ok(default),
    }
}

fn ellipse_to_path_els(cx: f64, cy: f64, rx: f64, ry: f64) -> Vec<PathEl> {
    // 4 段标准圆弧三次贝塞尔近似（kappa = 4/3 * tan(pi/8)）
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    vec![
        PathEl::MoveTo(Point::new(cx + rx, cy)),
        PathEl::CurveTo(
            Point::new(cx + rx, cy + ky),
            Point::new(cx + kx, cy + ry),
            Point::new(cx, cy + ry),
        ),
        PathEl::CurveTo(
            Point::new(cx - kx, cy + ry),
            Point::new(cx - rx, cy + ky),
            Point::new(cx - rx, cy),
        ),
        PathEl::CurveTo(
            Point::new(cx - rx, cy - ky),
            Point::new(cx - kx, cy - ry),
            Point::new(cx, cy - ry),
        ),
        PathEl::CurveTo(
            Point::new(cx + kx, cy - ry),
            Point::new(cx + rx, cy - ky),
            Point::new(cx + rx, cy),
        ),
        PathEl::ClosePath,
    ]
}

fn parse_d_to_path_els(
    d: &str,
    arc_tol: f64,
    chord_eps: f64,
    max_ops: usize,
    span: Span,
) -> syn::Result<Vec<PathEl>> {
    let mut out = Vec::new();
    let mut cur = Point::ZERO;
    let mut subpath_start = Point::ZERO;
    let mut last_cubic_ctrl: Option<Point> = None;
    let mut last_quad_ctrl: Option<Point> = None;
    let mut has_move = false;

    for seg in PathParser::from(d) {
        let seg = seg.map_err(|e| syn::Error::new(span, format!("invalid SVG path data: {e}")))?;
        match seg {
            PathSegment::MoveTo { abs, x, y } => {
                let pt = if abs {
                    Point::new(x, y)
                } else {
                    Point::new(cur.x + x, cur.y + y)
                };
                out.push(PathEl::MoveTo(pt));
                cur = pt;
                subpath_start = pt;
                has_move = true;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::LineTo { abs, x, y } if has_move => {
                let pt = if abs {
                    Point::new(x, y)
                } else {
                    Point::new(cur.x + x, cur.y + y)
                };
                out.push(PathEl::LineTo(pt));
                cur = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::HorizontalLineTo { abs, x } if has_move => {
                let nx = if abs { x } else { cur.x + x };
                let pt = Point::new(nx, cur.y);
                out.push(PathEl::LineTo(pt));
                cur = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::VerticalLineTo { abs, y } if has_move => {
                let ny = if abs { y } else { cur.y + y };
                let pt = Point::new(cur.x, ny);
                out.push(PathEl::LineTo(pt));
                cur = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::CurveTo {
                abs,
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } if has_move => {
                let (p1, p2, p3) = if abs {
                    (Point::new(x1, y1), Point::new(x2, y2), Point::new(x, y))
                } else {
                    (
                        Point::new(cur.x + x1, cur.y + y1),
                        Point::new(cur.x + x2, cur.y + y2),
                        Point::new(cur.x + x, cur.y + y),
                    )
                };
                out.push(PathEl::CurveTo(p1, p2, p3));
                last_cubic_ctrl = Some(p2);
                last_quad_ctrl = None;
                cur = p3;
            }
            PathSegment::SmoothCurveTo { abs, x2, y2, x, y } if has_move => {
                let p1 = match last_cubic_ctrl {
                    Some(prev) => Point::new(2.0 * cur.x - prev.x, 2.0 * cur.y - prev.y),
                    None => cur,
                };
                let (p2, p3) = if abs {
                    (Point::new(x2, y2), Point::new(x, y))
                } else {
                    (
                        Point::new(cur.x + x2, cur.y + y2),
                        Point::new(cur.x + x, cur.y + y),
                    )
                };
                out.push(PathEl::CurveTo(p1, p2, p3));
                last_cubic_ctrl = Some(p2);
                last_quad_ctrl = None;
                cur = p3;
            }
            PathSegment::Quadratic { abs, x1, y1, x, y } if has_move => {
                let (p1, p2) = if abs {
                    (Point::new(x1, y1), Point::new(x, y))
                } else {
                    (
                        Point::new(cur.x + x1, cur.y + y1),
                        Point::new(cur.x + x, cur.y + y),
                    )
                };
                out.push(PathEl::QuadTo(p1, p2));
                last_quad_ctrl = Some(p1);
                last_cubic_ctrl = None;
                cur = p2;
            }
            PathSegment::SmoothQuadratic { abs, x, y } if has_move => {
                let p1 = match last_quad_ctrl {
                    Some(prev) => Point::new(2.0 * cur.x - prev.x, 2.0 * cur.y - prev.y),
                    None => cur,
                };
                let p2 = if abs {
                    Point::new(x, y)
                } else {
                    Point::new(cur.x + x, cur.y + y)
                };
                out.push(PathEl::QuadTo(p1, p2));
                last_quad_ctrl = Some(p1);
                last_cubic_ctrl = None;
                cur = p2;
            }
            PathSegment::EllipticalArc {
                abs,
                rx,
                ry,
                x_axis_rotation,
                large_arc,
                sweep,
                x,
                y,
            } if has_move => {
                let to = if abs {
                    Point::new(x, y)
                } else {
                    Point::new(cur.x + x, cur.y + y)
                };
                if (to - cur).hypot() > chord_eps {
                    let svg_arc = SvgArc {
                        from: cur,
                        to,
                        radii: Vec2::new(rx.abs(), ry.abs()),
                        x_rotation: x_axis_rotation.to_radians(),
                        large_arc,
                        sweep,
                    };
                    if let Some(kurbo_arc) = KurboArc::from_svg_arc(&svg_arc) {
                        for el in kurbo_arc.append_iter(arc_tol) {
                            out.push(el);
                            if out.len() > max_ops {
                                return Err(syn::Error::new(
                                    span,
                                    format!(
                                        "SVG icon exceeds maximum path op budget ({MAX_ICON_PATH_OPS})"
                                    ),
                                ));
                            }
                        }
                    } else {
                        out.push(PathEl::LineTo(to));
                    }
                }
                cur = to;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::ClosePath { .. } if has_move => {
                out.push(PathEl::ClosePath);
                cur = subpath_start;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            _ => {
                return Err(syn::Error::new(
                    span,
                    "SVG path data must begin with `M` or `m`",
                ));
            }
        }
    }
    Ok(out)
}

fn transform_and_quantize_path(
    els: &[PathEl],
    tf: Affine,
    is_stroked: bool,
    span: Span,
) -> syn::Result<Vec<PathOp>> {
    let q = |v: f64| -> syn::Result<i16> {
        encode_q256_i16(v).ok_or_else(|| {
            syn::Error::new(
                span,
                format!("normalized SVG coordinate {v} exceeds Q8.8 [-128, 127.996] range"),
            )
        })
    };

    let mut ops = Vec::with_capacity(els.len());
    let mut cur_pt = Point::ZERO;
    let mut cur_q = (0_i16, 0_i16);
    let mut sub_pt = Point::ZERO;
    let mut sub_q = (0_i16, 0_i16);
    for &el in els {
        match el {
            PathEl::MoveTo(p) => {
                let tp = tf * p;
                let qp = (q(tp.x)?, q(tp.y)?);
                ops.push(PathOp::MoveTo(qp.0, qp.1));
                cur_pt = tp;
                cur_q = qp;
                sub_pt = tp;
                sub_q = qp;
            }
            PathEl::LineTo(p) => {
                let tp = tf * p;
                let (mut qx, mut qy) = (q(tp.x)?, q(tp.y)?);
                if is_stroked
                    && qx == cur_q.0
                    && qy == cur_q.1
                    && (tp.x != cur_pt.x || tp.y != cur_pt.y)
                {
                    let dx = tp.x - cur_pt.x;
                    let dy = tp.y - cur_pt.y;
                    if dx.abs() >= dy.abs() {
                        qx = cur_q.0.saturating_add(if dx >= 0.0 { 4 } else { -4 });
                    } else {
                        qy = cur_q.1.saturating_add(if dy >= 0.0 { 4 } else { -4 });
                    }
                }
                ops.push(PathOp::LineTo(qx, qy));
                cur_pt = tp;
                cur_q = (qx, qy);
            }
            PathEl::QuadTo(c, p) => {
                let tc = tf * c;
                let tp = tf * p;
                let qp = (q(tp.x)?, q(tp.y)?);
                ops.push(PathOp::QuadTo(q(tc.x)?, q(tc.y)?, qp.0, qp.1));
                cur_pt = tp;
                cur_q = qp;
            }
            PathEl::CurveTo(c1, c2, p) => {
                let tc1 = tf * c1;
                let tc2 = tf * c2;
                let tp = tf * p;
                let qp = (q(tp.x)?, q(tp.y)?);
                ops.push(PathOp::CubicTo(
                    q(tc1.x)?,
                    q(tc1.y)?,
                    q(tc2.x)?,
                    q(tc2.y)?,
                    qp.0,
                    qp.1,
                ));
                cur_pt = tp;
                cur_q = qp;
            }
            PathEl::ClosePath => {
                ops.push(PathOp::Close);
                cur_pt = sub_pt;
                cur_q = sub_q;
            }
        }
    }
    Ok(ops)
}

fn encode_ops(enc: &mut IconBytecodeEncoder, ops: &[PathOp]) {
    let mut cur_x = 0_i16;
    let mut cur_y = 0_i16;
    let mut sub_x = 0_i16;
    let mut sub_y = 0_i16;
    for &op in ops {
        match op {
            PathOp::MoveTo(x, y) => {
                enc.move_to(x, y);
                cur_x = x;
                cur_y = y;
                sub_x = x;
                sub_y = y;
            }
            PathOp::LineTo(x, y) => {
                enc.line_to(cur_x, cur_y, x, y);
                cur_x = x;
                cur_y = y;
            }
            PathOp::QuadTo(cx, cy, x, y) => {
                enc.quad_to(cx, cy, x, y);
                cur_x = x;
                cur_y = y;
            }
            PathOp::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                enc.cubic_to(c1x, c1y, c2x, c2y, x, y);
                cur_x = x;
                cur_y = y;
            }
            PathOp::Close => {
                enc.close();
                cur_x = sub_x;
                cur_y = sub_y;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_inline_svg_with_viewbox_normalization_duotone_and_miter() {
        let svg = r##"<svg viewBox="0 0 48 48" fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="square" stroke-linejoin="miter" stroke-miterlimit="10">
            <rect x="4" y="4" width="40" height="40" fill="#ff0000" fill-opacity="0.5" />
            <path d="M12 24 L24 36 L36 12" />
        </svg>"##;
        let compiled = compile_svg_document(svg, Some("brand-mark"), true, Span::call_site())
            .expect("valid svg");
        assert_eq!(compiled.viewbox_w_q256, 6144);
        assert_eq!(compiled.viewbox_h_q256, 6144);
        assert_eq!(compiled.default_stroke_q256, 512);
        assert!(compiled.flags.contains(IconFlags::RTL_MIRROR));
        assert!(compiled.flags.contains(IconFlags::HAS_FILL));
        assert!(compiled.flags.contains(IconFlags::HAS_STROKE));
        assert!(compiled.flags.contains(IconFlags::DUOTONE));
        assert!(compiled.flags.contains(IconFlags::MULTICOLOR));
        assert!(compiled.flags.contains(IconFlags::HAS_MITER));
        assert!(compiled.flags.contains(IconFlags::HAS_SQUARE_CAP));
        assert_eq!(compiled.bounds_q256, [512, 512, 5632, 5632]);
    }

    #[test]
    fn rejects_unsupported_svg_elements_and_missing_viewbox() {
        let err = compile_svg_document(
            r#"<svg viewBox="0 0 24 24"><script>alert(1)</script></svg>"#,
            None,
            false,
            Span::call_site(),
        );
        assert!(err.is_err());

        let err2 = compile_svg_document(
            r#"<svg><path d="M0 0L10 10" /></svg>"#,
            None,
            false,
            Span::call_site(),
        );
        assert!(err2.is_err());

        for bad in [
            r#"<svg viewBox="0 0 24 24"><path style="fill:red" d="M0 0h10" /></svg>"#,
            r#"<svg viewBox="0 0 24 24"><path stroke-dasharray="2 2" d="M0 0h10" /></svg>"#,
            r#"<svg viewBox="0 0 20000 1"><rect width="20000" height="1" /></svg>"#,
        ] {
            assert!(
                compile_svg_document(bad, None, false, Span::call_site()).is_err(),
                "must fail closed for `{bad}`"
            );
        }
    }

    #[test]
    fn preserves_separate_layers_for_filled_translucent_and_fill_stroke_elements() {
        use zenui_asset::{ByteCursor, DecodedIconOp};

        let count_layers = |bytecode: &[u8]| -> usize {
            let mut cur = ByteCursor::new(bytecode);
            let mut n = 0;
            while let Ok(Some(op)) = cur.next_op() {
                if matches!(op, DecodedIconOp::BeginLayer(_)) {
                    n += 1;
                }
            }
            n
        };

        // 1. 两个重叠 evenodd 矩形不得合并为单一图层（否则会挖空中间区域）
        let evenodd_svg = r#"<svg viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd">
            <rect x="2" y="2" width="20" height="20" />
            <rect x="6" y="6" width="12" height="12" />
        </svg>"#;
        let eo = compile_svg_document(evenodd_svg, None, false, Span::call_site()).expect("eo");
        assert_eq!(count_layers(&eo.bytecode), 2);
        assert!(eo.flags.contains(IconFlags::MULTI_OP));

        // 2. 两个重叠半透明填充元素不得合并（0.5 叠 0.5 应保持独立图层并标记 MULTI_OP）
        let translucent_svg = r#"<svg viewBox="0 0 24 24">
            <circle cx="9" cy="12" r="6" fill="currentColor" fill-opacity="0.5" />
            <circle cx="15" cy="12" r="6" fill="currentColor" fill-opacity="0.5" />
        </svg>"#;
        let tr = compile_svg_document(translucent_svg, None, false, Span::call_site()).expect("tr");
        assert_eq!(count_layers(&tr.bytecode), 2);
        assert!(tr.flags.contains(IconFlags::MULTI_OP));
        assert!(tr.flags.contains(IconFlags::DUOTONE));

        // 3. 两个重叠 fill+stroke 元素必须保持独立图层维持画家序
        let fill_stroke_svg = r##"<svg viewBox="0 0 24 24">
            <rect x="2" y="2" width="14" height="14" fill="#ff0000" stroke="#0000ff" stroke-width="2" />
            <rect x="8" y="8" width="14" height="14" fill="#ff0000" stroke="#0000ff" stroke-width="2" />
        </svg>"##;
        let fs = compile_svg_document(fill_stroke_svg, None, false, Span::call_site()).expect("fs");
        assert_eq!(count_layers(&fs.bytecode), 2);

        // 4. 连续不透明纯描边元素仍可安全合并为单层默认无包络字节码
        let stroke_svg = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M4 12h16" />
            <path d="M12 4v16" />
        </svg>"#;
        let st = compile_svg_document(stroke_svg, None, false, Span::call_site()).expect("st");
        assert_eq!(
            count_layers(&st.bytecode),
            0,
            "default single stroke omits BeginLayer"
        );
    }

    #[test]
    fn fill_and_stroke_opacity_override_inherited_values_while_group_opacity_multiplies() {
        use zenui_asset::{ByteCursor, DecodedIconOp};

        let svg = r#"<svg viewBox="0 0 24 24" fill="currentColor" fill-opacity="0.4" opacity="0.5">
            <g fill-opacity="0.5" stroke="currentColor" stroke-width="2" stroke-opacity="0.5">
                <path d="M2 2h20v20H2z" fill-opacity="1" stroke-opacity="0.8" />
            </g>
        </svg>"#;
        let compiled = compile_svg_document(svg, None, false, Span::call_site()).expect("opacity");
        let mut cur = ByteCursor::new(&compiled.bytecode);
        let mut opacities = None;
        while let Ok(Some(op)) = cur.next_op() {
            if let DecodedIconOp::SetOpacity(f, s) = op {
                opacities = Some((f, s));
            }
        }
        // effective fill = 0.5 * 1.0 = 0.5 -> 128; effective stroke = 0.5 * 0.8 = 0.4 -> 102
        assert_eq!(opacities, Some((128, 102)));
    }

    #[test]
    fn arc_tessellation_normalizes_tolerance_across_viewbox_scales_and_clamps_hairline_stroke() {
        use zenui_asset::{ByteCursor, DecodedIconOp};

        // 极小与极大 viewBox 的同一圆弧必须产出一致的归一化三次贝塞尔细分段数
        let small_vb = r#"<svg viewBox="0 0 1 1" fill="none" stroke="currentColor" stroke-width="0.08">
            <path d="M0.1 0.5 A0.4 0.4 0 1 0 0.9 0.5 A0.4 0.4 0 1 0 0.1 0.5" />
        </svg>"#;
        let large_vb = r#"<svg viewBox="0 0 100000 100000" fill="none" stroke="currentColor" stroke-width="8000">
            <path d="M10000 50000 A40000 40000 0 1 0 90000 50000 A40000 40000 0 1 0 10000 50000" />
        </svg>"#;
        let count_cubics = |bytecode: &[u8]| -> usize {
            let mut cur = ByteCursor::new(bytecode);
            let mut n = 0;
            while let Ok(Some(op)) = cur.next_op() {
                if matches!(op, DecodedIconOp::CubicTo(..)) {
                    n += 1;
                }
            }
            n
        };
        let sm = compile_svg_document(small_vb, None, false, Span::call_site()).expect("small");
        let lg = compile_svg_document(large_vb, None, false, Span::call_site()).expect("large");
        let sm_c = count_cubics(&sm.bytecode);
        let lg_c = count_cubics(&lg.bytecode);
        assert!(
            sm_c >= 4,
            "small viewBox circle arc must subdivide smoothly, got {sm_c}"
        );
        assert!(
            lg_c <= 32,
            "large viewBox circle arc must not explode ops, got {lg_c}"
        );
        assert_eq!(
            sm_c, lg_c,
            "normalized arc subdivision must be scale-invariant"
        );

        // 极细正描边 0.001 不得量化为 0 而回退继承父级 stroke-width="2"
        let hairline = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path stroke-width="0.001" d="M2 12h20" />
        </svg>"#;
        let hl = compile_svg_document(hairline, None, false, Span::call_site()).expect("hairline");
        let mut cur = ByteCursor::new(&hl.bytecode);
        let mut width_override = None;
        while let Ok(Some(op)) = cur.next_op() {
            if let DecodedIconOp::SetStrokeWidth(w) = op {
                width_override = Some(w);
            }
        }
        assert_eq!(
            width_override,
            Some(1),
            "hairline stroke must clamp to 1/256, not 0 sentinel"
        );
    }

    #[test]
    fn icon_file_rejects_empty_and_absolute_paths() {
        let empty = expand_icon_file(quote! { "" });
        assert!(empty.is_err());
        let abs_path = if cfg!(windows) {
            r"C:\definitely\not\relative.svg"
        } else {
            "/definitely/not/relative.svg"
        };
        let abs = expand_icon_file(quote! { #abs_path });
        assert!(abs.is_err());
    }
}
