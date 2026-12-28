//! SVG 2 路径数据（`d="..."`）到矢量图标 [`IconPath`] / [`IconShape`] 的单源转换。
//!
//! 语法解析复用 [`zenui_style::cascade::parse_svg_path_data`]，椭圆弧（`A`/`a`）经显式
//! SVG 2 F.6.6 端点转中心参数化（`svg_arc_to_kurbo`）与 `kurbo::Arc::append_iter` 展开为
//! 三次贝塞尔段，确保与 `clip-path: path(...)` 共享同一路径文法事实源且在帧路径之外一次完成。

use std::fmt;

use vello_common::kurbo::{Arc as KurboArc, PathEl, Point as KurboPoint, Vec2};
use zenui_style::cascade::{ClipPathSegment, parse_svg_path_data};

use super::{IconCommand, IconPath, IconPoint, IconShape};

/// 单条 SVG 路径 `d` 字符串的最大字节上限，防止畸形输入触发超大分配。
const MAX_SVG_PATH_BYTES: usize = 65_536;

/// 单个字形全部 SVG 路径合计的最大字节上限，防止多路径组合耗尽内存与 CPU。
const MAX_SVG_SHAPE_BYTES: usize = 262_144;

/// 单条路径或整张字形展开后的最大命令数上限（含椭圆弧细分）。
const MAX_SVG_PATH_COMMANDS: usize = 16_384;

/// 图标坐标与弧半径允许的最大绝对值，确保乘以 64 转为 1/64 定点 `i32` 时永不饱和溢出，
/// 并将椭圆弧细分步数稳定限制在常数上界内。
const MAX_ICON_COORD: f64 = 1_000_000.0;

/// 椭圆弧离散为三次贝塞尔的容差（24×24 设计坐标单位）。
const ARC_TOLERANCE: f64 = 0.05;

/// 解析 SVG 2 路径数据构造 [`IconPath`] 或 [`IconShape`] 时的错误。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SvgPathError {
    /// 输入为空或不符合 SVG 2 路径数据文法（必须以 `M`/`m` 起始）。
    InvalidSyntax,
    /// 输入超出单条路径字节数或展开命令数上限。
    LimitExceeded,
    /// 坐标超出可精确表示的设计坐标范围（或非有限值）。
    CoordinateOutOfRange,
}

impl fmt::Display for SvgPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSyntax => formatter.write_str(
                "invalid SVG path data (must start with `M`/`m` and use valid SVG 2 commands)",
            ),
            Self::LimitExceeded => {
                formatter.write_str("SVG path data exceeded icon byte or command budget")
            }
            Self::CoordinateOutOfRange => formatter
                .write_str("SVG path coordinate is non-finite or out of icon fixed-point range"),
        }
    }
}

impl std::error::Error for SvgPathError {}

fn point_from_f64(x: f64, y: f64) -> Result<IconPoint, SvgPathError> {
    if !x.is_finite() || !y.is_finite() || x.abs() > MAX_ICON_COORD || y.abs() > MAX_ICON_COORD {
        return Err(SvgPathError::CoordinateOutOfRange);
    }
    Ok(IconPoint::from_fixed(
        (x * 64.0).round() as i32,
        (y * 64.0).round() as i32,
    ))
}

fn push_cmd(
    out: &mut Vec<IconCommand>,
    cmd: IconCommand,
    remaining_commands: &mut usize,
) -> Result<(), SvgPathError> {
    if *remaining_commands == 0 {
        return Err(SvgPathError::LimitExceeded);
    }
    *remaining_commands -= 1;
    out.push(cmd);
    Ok(())
}

/// 在不引入中间溢出/下溢的前提下计算 `coord * (num_r / den_r)`，并避免 `0.0 * Inf = NaN`。
fn scaled_axis_term(coord: f64, num_r: f64, den_r: f64) -> f64 {
    if coord == 0.0 {
        return 0.0;
    }
    let ratio = coord / den_r;
    if ratio.is_finite() && ratio != 0.0 {
        ratio * num_r
    } else {
        coord * (num_r / den_r)
    }
}

/// 按 SVG 2 F.6.6（Endpoint-to-Center Parameterization）将非退化椭圆弧转为 [`KurboArc`]。
///
/// 在单位圆坐标中用 `m = u.hypot(v)` 与单位方向 `(du, dv) = (u / m, v / m)` 直接求解中心偏移
/// `±sqrt((1 - m)(1 + m))` 与闭式圆心角 `2 * atan2(m, h)`：
/// - 完整保留 `0 < r <= 1e-5` 的 F.6.6.2 半径放大语义，也完整保留 `large_arc == true` 的极小弦长近整圆弧；
/// - 避免平方 `u^2 + v^2` 下溢与旋转坐标下 `ux*vy - uy*vx` 的大数相消；
/// - 仅当 `m` 真正亚正规下溢到 `0.0` 时返回 `Ok(None)`，由调用方退化为直线段。
fn svg_arc_to_kurbo(
    from: (f64, f64),
    to: (f64, f64),
    rx_v: f64,
    ry_v: f64,
    rot_deg: f64,
    large_arc: bool,
    sweep: bool,
) -> Result<Option<KurboArc>, SvgPathError> {
    let angle_rad = rot_deg.rem_euclid(360.0).to_radians();
    let (sin_a, cos_a) = angle_rad.sin_cos();
    let hx = 0.5 * (from.0 - to.0);
    let hy = 0.5 * (from.1 - to.1);
    let x1p = cos_a * hx + sin_a * hy;
    let y1p = -sin_a * hx + cos_a * hy;

    // SVG 2 F.6.6.2：直接求缩放后半径 rx*sqrt(Lambda) / ry*sqrt(Lambda)。
    let s_rx = x1p.hypot(scaled_axis_term(y1p, rx_v, ry_v));
    let s_ry = scaled_axis_term(x1p, ry_v, rx_v).hypot(y1p);
    if !s_rx.is_finite() || !s_ry.is_finite() {
        return Err(SvgPathError::CoordinateOutOfRange);
    }
    let (rx_eff, ry_eff) = if s_rx > rx_v || s_ry > ry_v {
        (s_rx, s_ry)
    } else {
        (rx_v, ry_v)
    };
    let scaled_limit = 2.0 * MAX_ICON_COORD;
    if rx_eff <= 0.0
        || ry_eff <= 0.0
        || !rx_eff.is_finite()
        || !ry_eff.is_finite()
        || rx_eff > scaled_limit
        || ry_eff > scaled_limit
    {
        return Err(SvgPathError::CoordinateOutOfRange);
    }

    // 归一化到单位圆坐标 `(u, v)` 并直接取模长 `m = hypot(u, v)` 与单位方向 `(du, dv)`，
    // 既不对极小值求平方，也能在不丢失精度的前提下处理极小弦长与近整圆弧。
    let u = x1p / rx_eff;
    let v = y1p / ry_eff;
    let m = u.hypot(v);
    if !m.is_finite() {
        return Err(SvgPathError::CoordinateOutOfRange);
    }
    if m == 0.0 {
        return Ok(None);
    }
    let du = u / m;
    let dv = v / m;
    let h = ((1.0 - m) * (1.0 + m)).max(0.0).sqrt();
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let cu = sign * h * dv;
    let cv = -sign * h * du;
    let cxp = rx_eff * cu;
    let cyp = ry_eff * cv;
    let cx = cos_a * cxp - sin_a * cyp + 0.5 * (from.0 + to.0);
    let cy = sin_a * cxp + cos_a * cyp + 0.5 * (from.1 + to.1);

    // 起点单位向量 `U = m*(du, dv) - sign*h*(dv, -du)` 恒满足 `|U| = 1`，
    // 闭式圆心角 `2 * atan2(m, h)` 对任意旋转角与极小 `m` 均无相消误差。
    let ux = m * du - sign * h * dv;
    let uy = m * dv + sign * h * du;
    let start_angle = uy.atan2(ux);
    let half_angle = m.atan2(h);
    let sweep_mag = if large_arc {
        std::f64::consts::TAU - 2.0 * half_angle
    } else {
        2.0 * half_angle
    };
    let sweep_angle = if sweep { sweep_mag } else { -sweep_mag };

    let center_limit = 4.0 * MAX_ICON_COORD;
    if !cx.is_finite()
        || !cy.is_finite()
        || !start_angle.is_finite()
        || !sweep_angle.is_finite()
        || cx.abs() > center_limit
        || cy.abs() > center_limit
    {
        return Err(SvgPathError::CoordinateOutOfRange);
    }

    Ok(Some(KurboArc::new(
        KurboPoint::new(cx, cy),
        Vec2::new(rx_eff, ry_eff),
        start_angle,
        sweep_angle,
        angle_rad,
    )))
}

/// 量化后发生坍缩的描边微段（如 Lucide `M12 16h.01` 圆点）保留 1/64 单位最小位移，
/// 确保渲染器以圆端描边稳定绘制直径等于 `stroke-width` 的圆点而不被零长剪除。
fn nudge_collapsed_point(from: IconPoint, dx: f64, dy: f64) -> IconPoint {
    let (fx, fy) = (from.fixed_x(), from.fixed_y());
    if dy.abs() > dx.abs() {
        let step = if dy < 0.0 { -1 } else { 1 };
        IconPoint::from_fixed(fx, fy.saturating_add(step))
    } else {
        let step = if dx < 0.0 { -1 } else { 1 };
        IconPoint::from_fixed(fx.saturating_add(step), fy)
    }
}

/// 保护整条退化为零长的描边子路径（例如 `M12 16L12 16`、`M12 16Q12 16 12 16` 或 `M12 16Z`）：
/// 按 SVG 2 圆端描边语义保留 1/64 单位最小段，同时不干扰多段路径中的冗余重合顶点，
/// 且全程保持线性复杂度并遵守命令数上限。
fn preserve_zero_length_stroked_subpaths(
    commands: &mut Vec<IconCommand>,
    remaining_commands: &mut usize,
) -> Result<(), SvgPathError> {
    let mut close_only_anchors: Vec<usize> = Vec::new();
    let mut start = 0usize;
    while start < commands.len() {
        let IconCommand::MoveTo(anchor) = commands[start] else {
            start += 1;
            continue;
        };
        let mut end = start + 1;
        while end < commands.len() && !matches!(commands[end], IconCommand::MoveTo(_)) {
            end += 1;
        }
        if end - start >= 2 {
            let mut all_same = true;
            let mut first_draw_idx = None;
            for (offset, cmd) in commands[start + 1..end].iter().enumerate() {
                match *cmd {
                    IconCommand::LineTo(pt) => {
                        if first_draw_idx.is_none() {
                            first_draw_idx = Some(start + 1 + offset);
                        }
                        if pt != anchor {
                            all_same = false;
                            break;
                        }
                    }
                    IconCommand::QuadTo { control, to } => {
                        if first_draw_idx.is_none() {
                            first_draw_idx = Some(start + 1 + offset);
                        }
                        if control != anchor || to != anchor {
                            all_same = false;
                            break;
                        }
                    }
                    IconCommand::CubicTo {
                        control1,
                        control2,
                        to,
                    } => {
                        if first_draw_idx.is_none() {
                            first_draw_idx = Some(start + 1 + offset);
                        }
                        if control1 != anchor || control2 != anchor || to != anchor {
                            all_same = false;
                            break;
                        }
                    }
                    IconCommand::Close => {}
                    IconCommand::MoveTo(_) => break,
                }
            }
            if all_same {
                let nudged = nudge_collapsed_point(anchor, 1.0, 0.0);
                if let Some(draw_idx) = first_draw_idx {
                    match &mut commands[draw_idx] {
                        IconCommand::LineTo(pt) => *pt = nudged,
                        IconCommand::QuadTo { to, .. } => *to = nudged,
                        IconCommand::CubicTo { to, .. } => *to = nudged,
                        IconCommand::MoveTo(_) | IconCommand::Close => {}
                    }
                } else {
                    if *remaining_commands == 0 {
                        return Err(SvgPathError::LimitExceeded);
                    }
                    *remaining_commands -= 1;
                    close_only_anchors.push(start);
                }
            }
        }
        start = end;
    }

    if !close_only_anchors.is_empty() {
        let mut rebuilt = Vec::with_capacity(commands.len() + close_only_anchors.len());
        let mut next_anchor = 0usize;
        for (idx, cmd) in commands.iter().copied().enumerate() {
            rebuilt.push(cmd);
            if next_anchor < close_only_anchors.len() && close_only_anchors[next_anchor] == idx {
                if let IconCommand::MoveTo(anchor) = cmd {
                    rebuilt.push(IconCommand::LineTo(nudge_collapsed_point(anchor, 1.0, 0.0)));
                }
                next_anchor += 1;
            }
        }
        *commands = rebuilt;
    }
    Ok(())
}

/// 把单条 SVG 2 `d="..."` 字符串解析为 [`IconPath`]。
pub(super) fn parse_icon_path(d: &str, filled: bool) -> Result<IconPath, SvgPathError> {
    let mut remaining_commands = MAX_SVG_PATH_COMMANDS;
    parse_icon_path_with_budget(d, filled, &mut remaining_commands)
}

fn parse_icon_path_with_budget(
    d: &str,
    filled: bool,
    remaining_commands: &mut usize,
) -> Result<IconPath, SvgPathError> {
    if d.len() > MAX_SVG_PATH_BYTES {
        return Err(SvgPathError::LimitExceeded);
    }
    let segments = parse_svg_path_data(d).ok_or(SvgPathError::InvalidSyntax)?;
    if segments.is_empty() {
        return Err(SvgPathError::InvalidSyntax);
    }
    if segments.len() > *remaining_commands {
        return Err(SvgPathError::LimitExceeded);
    }

    let mut commands = Vec::with_capacity(segments.len());
    let mut cur = (0.0_f64, 0.0_f64);
    let mut sub_start = (0.0_f64, 0.0_f64);
    let mut cur_pt = IconPoint::from_fixed(0, 0);
    let mut sub_start_pt = cur_pt;
    let mut sub_open = false;

    for segment in segments {
        match segment {
            ClipPathSegment::MoveTo { x, y } => {
                let (nx, ny) = (x.to_f64(), y.to_f64());
                let pt = point_from_f64(nx, ny)?;
                push_cmd(&mut commands, IconCommand::MoveTo(pt), remaining_commands)?;
                cur = (nx, ny);
                sub_start = cur;
                cur_pt = pt;
                sub_start_pt = pt;
                sub_open = true;
            }
            ClipPathSegment::LineTo { x, y } => {
                let (nx, ny) = (x.to_f64(), y.to_f64());
                let mut pt = point_from_f64(nx, ny)?;
                if !sub_open {
                    push_cmd(
                        &mut commands,
                        IconCommand::MoveTo(cur_pt),
                        remaining_commands,
                    )?;
                    sub_start = cur;
                    sub_start_pt = cur_pt;
                    sub_open = true;
                }
                let dx = nx - cur.0;
                let dy = ny - cur.1;
                if !filled && pt == cur_pt && (dx != 0.0 || dy != 0.0) {
                    pt = nudge_collapsed_point(cur_pt, dx, dy);
                }
                push_cmd(&mut commands, IconCommand::LineTo(pt), remaining_commands)?;
                cur = (nx, ny);
                cur_pt = pt;
            }
            ClipPathSegment::QuadTo { cx, cy, x, y } => {
                let (ncx, ncy) = (cx.to_f64(), cy.to_f64());
                let (nx, ny) = (x.to_f64(), y.to_f64());
                let control = point_from_f64(ncx, ncy)?;
                let to = point_from_f64(nx, ny)?;
                if !sub_open {
                    push_cmd(
                        &mut commands,
                        IconCommand::MoveTo(cur_pt),
                        remaining_commands,
                    )?;
                    sub_start = cur;
                    sub_start_pt = cur_pt;
                    sub_open = true;
                }
                push_cmd(
                    &mut commands,
                    IconCommand::QuadTo { control, to },
                    remaining_commands,
                )?;
                cur = (nx, ny);
                cur_pt = to;
            }
            ClipPathSegment::CubicTo {
                c1x,
                c1y,
                c2x,
                c2y,
                x,
                y,
            } => {
                let control1 = point_from_f64(c1x.to_f64(), c1y.to_f64())?;
                let control2 = point_from_f64(c2x.to_f64(), c2y.to_f64())?;
                let (nx, ny) = (x.to_f64(), y.to_f64());
                let to = point_from_f64(nx, ny)?;
                if !sub_open {
                    push_cmd(
                        &mut commands,
                        IconCommand::MoveTo(cur_pt),
                        remaining_commands,
                    )?;
                    sub_start = cur;
                    sub_start_pt = cur_pt;
                    sub_open = true;
                }
                push_cmd(
                    &mut commands,
                    IconCommand::CubicTo {
                        control1,
                        control2,
                        to,
                    },
                    remaining_commands,
                )?;
                cur = (nx, ny);
                cur_pt = to;
            }
            ClipPathSegment::ArcTo {
                rx,
                ry,
                x_axis_rotation_deg,
                large_arc,
                sweep,
                x,
                y,
            } => {
                let (nx, ny) = (x.to_f64(), y.to_f64());
                let mut to_pt = point_from_f64(nx, ny)?;
                let rx_v = rx.to_f64().abs();
                let ry_v = ry.to_f64().abs();
                let rot_deg = x_axis_rotation_deg.to_f64();
                if !rx_v.is_finite()
                    || !ry_v.is_finite()
                    || !rot_deg.is_finite()
                    || rx_v > MAX_ICON_COORD
                    || ry_v > MAX_ICON_COORD
                {
                    return Err(SvgPathError::CoordinateOutOfRange);
                }
                let dx = nx - cur.0;
                let dy = ny - cur.1;
                let chord = dx.hypot(dy);
                if chord > 0.0 {
                    if !sub_open {
                        push_cmd(
                            &mut commands,
                            IconCommand::MoveTo(cur_pt),
                            remaining_commands,
                        )?;
                        sub_start = cur;
                        sub_start_pt = cur_pt;
                        sub_open = true;
                    }
                    if rx_v == 0.0 || ry_v == 0.0 {
                        if !filled && to_pt == cur_pt {
                            to_pt = nudge_collapsed_point(cur_pt, dx, dy);
                        }
                        push_cmd(
                            &mut commands,
                            IconCommand::LineTo(to_pt),
                            remaining_commands,
                        )?;
                    } else {
                        let mut emitted = false;
                        if let Some(arc) =
                            svg_arc_to_kurbo(cur, (nx, ny), rx_v, ry_v, rot_deg, large_arc, sweep)?
                        {
                            for el in arc.append_iter(ARC_TOLERANCE) {
                                if let PathEl::CurveTo(p1, p2, p3) = el {
                                    let control1 = point_from_f64(p1.x, p1.y)?;
                                    let control2 = point_from_f64(p2.x, p2.y)?;
                                    let to = point_from_f64(p3.x, p3.y)?;
                                    push_cmd(
                                        &mut commands,
                                        IconCommand::CubicTo {
                                            control1,
                                            control2,
                                            to,
                                        },
                                        remaining_commands,
                                    )?;
                                    emitted = true;
                                }
                            }
                        }
                        if !emitted {
                            if !filled && to_pt == cur_pt {
                                to_pt = nudge_collapsed_point(cur_pt, dx, dy);
                            }
                            push_cmd(
                                &mut commands,
                                IconCommand::LineTo(to_pt),
                                remaining_commands,
                            )?;
                        }
                    }
                }
                cur = (nx, ny);
                cur_pt = to_pt;
            }
            ClipPathSegment::Close => {
                if sub_open {
                    push_cmd(&mut commands, IconCommand::Close, remaining_commands)?;
                    sub_open = false;
                }
                cur = sub_start;
                cur_pt = sub_start_pt;
            }
        }
    }

    if !filled {
        preserve_zero_length_stroked_subpaths(&mut commands, remaining_commands)?;
    }

    Ok(if filled {
        IconPath::filled(commands)
    } else {
        IconPath::stroked(commands)
    })
}

/// 把多条 SVG 2 `d="..."` 路径解析为描边 [`IconShape`]。
pub(super) fn parse_icon_shape<I, S>(paths: I) -> Result<IconShape, SvgPathError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = Vec::new();
    let mut remaining_commands = MAX_SVG_PATH_COMMANDS;
    let mut remaining_bytes = MAX_SVG_SHAPE_BYTES;
    for path in paths {
        let d = path.as_ref();
        if d.len() > remaining_bytes {
            return Err(SvgPathError::LimitExceeded);
        }
        remaining_bytes -= d.len();
        out.push(parse_icon_path_with_budget(
            d,
            false,
            &mut remaining_commands,
        )?);
    }
    Ok(IconShape::new(out))
}
