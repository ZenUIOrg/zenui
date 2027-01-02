//! Q8.8 图标字节码解码、遗留 [`IconShape`] 到 [`ResolvedIconGlyph`] 单源转换与 RTL 自动镜像判定。
//!
//! 本模块是 `zenui-render` 三泳道图标管线（Lane 1 `MaskR8`、Lane 2 `ColorRgba8`、Lane 3 `SparseStrips`）
//! 及原生合成器离载共享的唯一解码与镜像判定源，彻底消除各渲染路径的分叉实现。

use vello_common::kurbo::{BezPath, Cap, Join, Point as KurboPoint};
use zenui_asset::{
    ByteCursor, DecodedIconOp, ICON_DESIGN_SIZE, IconBytecodeEncoder, IconCap, IconFlags, IconJoin,
    IconLayerPaint, OwnedIconGlyph, ResolvedIconGlyph, compute_bounds_q256, decode_q256_i16,
    encode_q256_i16, icon_bytecode::MAX_MITER_LIMIT_Q256,
};
use zenui_style::Direction;

use super::{IconCommand, IconShape};

/// 解码后的单条图标绘制图层（24×24 归一化设计坐标 `BezPath` + 图层着色状态）。
#[derive(Clone, Debug)]
pub(crate) struct DecodedIconLayer {
    pub(crate) paint: IconLayerPaint,
    pub(crate) path: BezPath,
}

/// 将 `IconCap` 映射为 `kurbo::Cap`。
#[inline]
pub(crate) const fn to_kurbo_cap(cap: IconCap) -> Cap {
    match cap {
        IconCap::Round => Cap::Round,
        IconCap::Butt => Cap::Butt,
        IconCap::Square => Cap::Square,
    }
}

/// 将 `IconJoin` 映射为 `kurbo::Join`。
#[inline]
pub(crate) const fn to_kurbo_join(join: IconJoin) -> Join {
    match join {
        IconJoin::Round => Join::Round,
        IconJoin::Miter => Join::Miter,
        IconJoin::Bevel => Join::Bevel,
    }
}

/// 单源 RTL 方向性图标自动镜像判定（Lane 1/2、Lane 3 `SparseStrips` 与 DComp 离载全链路共用）。
///
/// 仅当同时满足：
/// 1. 字形携带 [`IconFlags::RTL_MIRROR`]；
/// 2. 计算方向为 [`Direction::Rtl`]；
/// 3. 未通过 `<icon mirror={false} />` 显式关闭；
/// 4. 世界 2D 变换行列式 `> 0`（避免对已由自身或祖先 `rtl:-scale-x-100` 翻转的图标二次翻转）；
/// 5. 自身局部变换为单位阵，或 `transform-origin` 为默认中心（支持带 `padding` 的静态图标与居中旋转图标，
///    同时避免破坏偏心 `transform-origin` 变换几何）。
#[inline]
pub(crate) fn should_auto_mirror_icon(
    flags: IconFlags,
    computed_dir: Direction,
    opt_out: bool,
    resolved_transform_is_identity: bool,
    world_matrix_det: f32,
    transform_origin_is_default_center: bool,
) -> bool {
    flags.contains(IconFlags::RTL_MIRROR)
        && computed_dir == Direction::Rtl
        && !opt_out
        && world_matrix_det > 0.0
        && (resolved_transform_is_identity || transform_origin_is_default_center)
}

/// 零 panic 解码 Q8.8 图标字节码为有序图层列表；遇截断或非法操作码时 fail-closed 返回空列表。
pub(crate) fn decode_icon_layers(bytecode: &[u8]) -> Vec<DecodedIconLayer> {
    if bytecode.is_empty() {
        return Vec::new();
    }
    let mut cursor = ByteCursor::new(bytecode);
    let mut layers: Vec<DecodedIconLayer> = Vec::new();
    let mut current_paint: Option<IconLayerPaint> = None;
    let mut current_path = BezPath::new();
    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;
    let mut start_x = 0.0_f64;
    let mut start_y = 0.0_f64;
    let mut started = false;

    let flush_layer = |layers: &mut Vec<DecodedIconLayer>,
                       paint: &mut Option<IconLayerPaint>,
                       path: &mut BezPath| {
        if let Some(p) = paint.take()
            && !path.elements().is_empty()
        {
            layers.push(DecodedIconLayer {
                paint: p,
                path: std::mem::take(path),
            });
        } else {
            path.truncate(0);
        }
    };

    while !cursor.is_empty() {
        let op = match cursor.next_op() {
            Ok(Some(op)) => op,
            Ok(None) => break,
            Err(_) => return Vec::new(),
        };
        match op {
            DecodedIconOp::BeginLayer(flags) => {
                flush_layer(&mut layers, &mut current_paint, &mut current_path);
                current_paint = Some(IconLayerPaint::from_flags_byte(flags));
                started = false;
            }
            DecodedIconOp::EndLayer => {
                flush_layer(&mut layers, &mut current_paint, &mut current_path);
                started = false;
            }
            DecodedIconOp::SetFillRgba(rgba) => {
                current_paint
                    .get_or_insert_with(IconLayerPaint::default)
                    .fill_rgba = Some(rgba);
            }
            DecodedIconOp::SetStrokeRgba(rgba) => {
                current_paint
                    .get_or_insert_with(IconLayerPaint::default)
                    .stroke_rgba = Some(rgba);
            }
            DecodedIconOp::SetOpacity(fill_op, stroke_op) => {
                let p = current_paint.get_or_insert_with(IconLayerPaint::default);
                p.fill_opacity = fill_op;
                p.stroke_opacity = stroke_op;
            }
            DecodedIconOp::SetStrokeWidth(width_q256) => {
                let p = current_paint.get_or_insert_with(IconLayerPaint::default);
                p.stroke_width_q256 = (width_q256 > 0).then_some(width_q256);
            }
            DecodedIconOp::SetStrokeStyle(cap, join) => {
                let p = current_paint.get_or_insert_with(IconLayerPaint::default);
                p.cap = cap;
                p.join = join;
            }
            DecodedIconOp::SetMiterLimit(limit_q256) => {
                let p = current_paint.get_or_insert_with(IconLayerPaint::default);
                p.miter_limit_q256 = limit_q256.min(MAX_MITER_LIMIT_Q256);
            }
            DecodedIconOp::MoveTo(qx, qy) => {
                current_paint.get_or_insert_with(IconLayerPaint::default);
                let x = f64::from(decode_q256_i16(qx));
                let y = f64::from(decode_q256_i16(qy));
                current_path.move_to(KurboPoint::new(x, y));
                cur_x = x;
                cur_y = y;
                start_x = x;
                start_y = y;
                started = true;
            }
            DecodedIconOp::LineTo(qx, qy) if started => {
                let x = f64::from(decode_q256_i16(qx));
                let y = f64::from(decode_q256_i16(qy));
                current_path.line_to(KurboPoint::new(x, y));
                cur_x = x;
                cur_y = y;
            }
            DecodedIconOp::HLineTo(qx) if started => {
                let x = f64::from(decode_q256_i16(qx));
                current_path.line_to(KurboPoint::new(x, cur_y));
                cur_x = x;
            }
            DecodedIconOp::VLineTo(qy) if started => {
                let y = f64::from(decode_q256_i16(qy));
                current_path.line_to(KurboPoint::new(cur_x, y));
                cur_y = y;
            }
            DecodedIconOp::QuadTo(qcx, qcy, qx, qy) if started => {
                let cx = f64::from(decode_q256_i16(qcx));
                let cy = f64::from(decode_q256_i16(qcy));
                let x = f64::from(decode_q256_i16(qx));
                let y = f64::from(decode_q256_i16(qy));
                current_path.quad_to(KurboPoint::new(cx, cy), KurboPoint::new(x, y));
                cur_x = x;
                cur_y = y;
            }
            DecodedIconOp::CubicTo(qc1x, qc1y, qc2x, qc2y, qx, qy) if started => {
                let c1x = f64::from(decode_q256_i16(qc1x));
                let c1y = f64::from(decode_q256_i16(qc1y));
                let c2x = f64::from(decode_q256_i16(qc2x));
                let c2y = f64::from(decode_q256_i16(qc2y));
                let x = f64::from(decode_q256_i16(qx));
                let y = f64::from(decode_q256_i16(qy));
                current_path.curve_to(
                    KurboPoint::new(c1x, c1y),
                    KurboPoint::new(c2x, c2y),
                    KurboPoint::new(x, y),
                );
                cur_x = x;
                cur_y = y;
            }
            DecodedIconOp::Close if started => {
                current_path.close_path();
                cur_x = start_x;
                cur_y = start_y;
            }
            _ => {}
        }
    }
    flush_layer(&mut layers, &mut current_paint, &mut current_path);
    layers
}

/// 将 24×24 设计坐标的 [`IconShape`] 编码为统一 Q8.8 [`OwnedIconGlyph`]。
///
/// 使遗留程序化/SVG `d` 构造路径与编译期 `IconGlyph` 共享完全一致的字节码、包围盒与三泳道渲染管线。
impl From<IconShape> for OwnedIconGlyph {
    fn from(shape: IconShape) -> Self {
        let mut enc = IconBytecodeEncoder::new();
        let mut flags = IconFlags::NONE;
        let mut op_count = 0_u32;

        let clamp_q256 = |v: f32| -> i16 {
            let clamped = if v.is_finite() {
                v.clamp(-127.0, 127.0)
            } else {
                0.0
            };
            encode_q256_i16(f64::from(clamped)).unwrap_or(0)
        };

        for path in shape.paths() {
            if path.commands().is_empty() {
                continue;
            }
            let paint = if path.is_filled() {
                flags = flags.union(IconFlags::HAS_FILL);
                IconLayerPaint {
                    fill: true,
                    stroke: false,
                    ..IconLayerPaint::default()
                }
            } else {
                flags = flags.union(IconFlags::HAS_STROKE);
                IconLayerPaint::default()
            };
            enc.begin_layer(paint);
            let mut started = false;
            let mut cur_x = 0_i16;
            let mut cur_y = 0_i16;
            let mut start_x = 0_i16;
            let mut start_y = 0_i16;
            for cmd in path.commands() {
                match *cmd {
                    IconCommand::MoveTo(pt) => {
                        let x = clamp_q256(pt.x());
                        let y = clamp_q256(pt.y());
                        enc.move_to(x, y);
                        cur_x = x;
                        cur_y = y;
                        start_x = x;
                        start_y = y;
                        started = true;
                    }
                    IconCommand::LineTo(pt) if started => {
                        let x = clamp_q256(pt.x());
                        let y = clamp_q256(pt.y());
                        enc.line_to(cur_x, cur_y, x, y);
                        cur_x = x;
                        cur_y = y;
                    }
                    IconCommand::QuadTo { control, to } if started => {
                        let cx = clamp_q256(control.x());
                        let cy = clamp_q256(control.y());
                        let x = clamp_q256(to.x());
                        let y = clamp_q256(to.y());
                        enc.quad_to(cx, cy, x, y);
                        cur_x = x;
                        cur_y = y;
                    }
                    IconCommand::CubicTo {
                        control1,
                        control2,
                        to,
                    } if started => {
                        let c1x = clamp_q256(control1.x());
                        let c1y = clamp_q256(control1.y());
                        let c2x = clamp_q256(control2.x());
                        let c2y = clamp_q256(control2.y());
                        let x = clamp_q256(to.x());
                        let y = clamp_q256(to.y());
                        enc.cubic_to(c1x, c1y, c2x, c2y, x, y);
                        cur_x = x;
                        cur_y = y;
                    }
                    IconCommand::Close if started => {
                        enc.close();
                        cur_x = start_x;
                        cur_y = start_y;
                    }
                    _ => {}
                }
            }
            enc.end_layer();
            op_count += 1;
        }

        if op_count > 1 {
            flags = flags.union(IconFlags::MULTI_OP);
        }
        let bytecode = enc.finish();
        let bounds = compute_bounds_q256(&bytecode).unwrap_or([0, 0, 0, 0]);
        let viewbox_q256 = (ICON_DESIGN_SIZE * 256.0) as u16;
        let default_stroke_q256 = if flags.contains(IconFlags::HAS_STROKE) {
            512
        } else {
            0
        };
        Self::new(
            bytecode,
            None,
            viewbox_q256,
            viewbox_q256,
            default_stroke_q256,
            flags,
            bounds,
        )
    }
}

impl From<IconShape> for ResolvedIconGlyph {
    fn from(shape: IconShape) -> Self {
        Self::from(OwnedIconGlyph::from(shape))
    }
}

impl From<&IconShape> for ResolvedIconGlyph {
    fn from(shape: &IconShape) -> Self {
        Self::from(shape.clone())
    }
}
