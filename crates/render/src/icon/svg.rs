//! SVG 2 路径数据（`d="..."`）到矢量图标 [`IconPath`] / [`IconShape`] 的单源转换。
//!
//! 语法解析复用 [`zenui_style::cascade::parse_svg_path_data`]，椭圆弧（`A`/`a`）
//! 通过 `kurbo::Arc::from_svg_arc` 展开为三次贝塞尔段，确保与 `clip-path: path(...)`
//! 共享同一路径文法事实源且在帧路径之外一次完成。

use std::fmt;

use vello_gpu::kurbo::{Arc as KurboArc, PathEl, Point as KurboPoint, SvgArc, Vec2};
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
                let from_k = KurboPoint::new(cur.0, cur.1);
                let to_k = KurboPoint::new(nx, ny);
                let dx = nx - cur.0;
                let dy = ny - cur.1;
                if (to_k - from_k).hypot2() > 0.0 {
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
                        let svg_arc = SvgArc {
                            from: from_k,
                            to: to_k,
                            radii: Vec2::new(rx_v, ry_v),
                            x_rotation: rot_deg.to_radians(),
                            large_arc,
                            sweep,
                        };
                        let mut emitted = false;
                        if let Some(arc) = KurboArc::from_svg_arc(&svg_arc) {
                            // SVG 2 F.6.6 会按端点弦长等比放大过小半径；检查放大后的半径，
                            // 防止极端偏心率（如 rx=1e-50, ry=1）把细分步数推向天文数字。
                            let scaled_limit = 2.0 * MAX_ICON_COORD;
                            if !arc.radii.x.is_finite()
                                || !arc.radii.y.is_finite()
                                || !arc.center.x.is_finite()
                                || !arc.center.y.is_finite()
                                || !arc.sweep_angle.is_finite()
                                || arc.radii.x.abs() > scaled_limit
                                || arc.radii.y.abs() > scaled_limit
                            {
                                return Err(SvgPathError::CoordinateOutOfRange);
                            }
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
