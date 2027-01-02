//! 从单源 `crates/icons-lucide/data/lucide.tsv` 离线编译生成 `zenui-icons-lucide`
//! 与 `zenui-icons-lucide-catalog` 的零链接开销 Q8.8 字节码表，并在 `check-architecture`
//! 中做字节级新鲜度校验。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use kurbo::{Arc as KurboArc, PathEl, Point, SvgArc, Vec2};
use svgtypes::{PathParser, PathSegment};
use zenui_asset::{
    IconFlags, IconLayerPaint, compute_bounds_q256, compute_icon_content_hash, encode_q256_i16,
    icon_bytecode::IconBytecodeEncoder,
};

use crate::budgets::GENERATED_HEADER_PREFIX;
use crate::metadata::Workspace;

/// 官方 Lucide 路径单一事实源（相对工作区根）。
pub const LUCIDE_TSV_REL: &str = "crates/icons-lucide/data/lucide.tsv";
/// 生成的零未用链接开销常量表（相对工作区根）。
pub const LUCIDE_ICONS_GEN_REL: &str = "crates/icons-lucide/src/icons.rs";
/// 生成的可枚举画廊目录表（相对工作区根）。
pub const LUCIDE_CATALOG_GEN_REL: &str = "crates/icons-lucide-catalog/src/catalog_gen.rs";

/// 椭圆弧展开容差（24×24 设计坐标单位）。
const ARC_TOLERANCE: f64 = 0.05;
/// Lucide 24×24 归一化 viewBox（`24.0 * 256`）。
const LUCIDE_VIEWBOX_Q256: u16 = 6144;
/// Lucide 默认描边宽度（`2.0 * 256`）。
const LUCIDE_STROKE_Q256: u16 = 512;

#[derive(Debug)]
struct LucideRow {
    name: String,
    canonical_name: String,
    const_ident: String,
    canonical_ident: String,
    directional: bool,
    paths: Option<Vec<(bool, String)>>,
}

/// 将 Lucide kebab-case 名称转为 `SCREAMING_SNAKE_CASE` 常量标识符并做合法性校验。
fn kebab_to_screaming_snake(name: &str) -> Result<String, String> {
    if name.is_empty() {
        return Err("lucide.tsv 包含空图标名".to_owned());
    }
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            out.push(ch.to_ascii_uppercase());
        } else if ch == '-' {
            out.push('_');
        } else {
            return Err(format!("lucide.tsv 含非法图标名 `{name}`"));
        }
    }
    if out.as_bytes()[0].is_ascii_digit() {
        out.insert_str(0, "ICON_");
    }
    Ok(out)
}

fn parse_lucide_tsv(tsv: &str) -> Result<Vec<LucideRow>, String> {
    let mut rows = Vec::new();
    let mut prev_name: Option<String> = None;
    let mut seen_idents: BTreeMap<String, String> = BTreeMap::new();
    let mut canonical_names: BTreeSet<String> = BTreeSet::new();

    for (line_idx, raw_line) in tsv.lines().enumerate() {
        let line_no = line_idx + 1;
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() != 4 {
            return Err(format!(
                "lucide.tsv:{line_no} 必须恰好有 4 列，实得 {} 列",
                cols.len()
            ));
        }
        let name = cols[0];
        let canonical = cols[1];
        let directional = match cols[2] {
            "true" => true,
            "false" => false,
            other => {
                return Err(format!(
                    "lucide.tsv:{line_no} directional 必须为 true/false，实得 `{other}`"
                ));
            }
        };
        if let Some(prev) = &prev_name
            && name <= prev.as_str()
        {
            return Err(format!(
                "lucide.tsv:{line_no} 未按字典序严格递增：`{name}` <= `{prev}`"
            ));
        }
        prev_name = Some(name.to_owned());

        let const_ident = kebab_to_screaming_snake(name)?;
        let canonical_ident = kebab_to_screaming_snake(canonical)?;
        if let Some(existing) = seen_idents.insert(const_ident.clone(), name.to_owned()) {
            return Err(format!(
                "lucide.tsv:{line_no} 常量名 `{const_ident}` 重复：`{existing}` 与 `{name}`"
            ));
        }

        let paths = if cols[3] == "@alias" {
            if name == canonical {
                return Err(format!(
                    "lucide.tsv:{line_no} 规范条目 `{name}` 不得标记为 @alias"
                ));
            }
            None
        } else {
            if name != canonical {
                return Err(format!(
                    "lucide.tsv:{line_no} 别名条目 `{name}` -> `{canonical}` 必须使用 @alias"
                ));
            }
            let mut parsed = Vec::new();
            for part in cols[3].split('|') {
                if part.is_empty() {
                    return Err(format!("lucide.tsv:{line_no} 图标 `{name}` 含空路径段"));
                }
                if let Some(d) = part.strip_prefix("F:") {
                    parsed.push((true, d.to_owned()));
                } else {
                    parsed.push((false, part.to_owned()));
                }
            }
            if parsed.is_empty() {
                return Err(format!("lucide.tsv:{line_no} 图标 `{name}` 无路径数据"));
            }
            canonical_names.insert(name.to_owned());
            Some(parsed)
        };

        rows.push(LucideRow {
            name: name.to_owned(),
            canonical_name: canonical.to_owned(),
            const_ident,
            canonical_ident,
            directional,
            paths,
        });
    }

    for row in &rows {
        if row.paths.is_none() && !canonical_names.contains(&row.canonical_name) {
            return Err(format!(
                "lucide.tsv 别名 `{}` 指向不存在的规范图标 `{}`",
                row.name, row.canonical_name
            ));
        }
    }

    Ok(rows)
}

#[derive(Clone, Copy)]
enum PathOp {
    MoveTo(i16, i16),
    LineTo(i16, i16),
    QuadTo(i16, i16, i16, i16),
    CubicTo(i16, i16, i16, i16, i16, i16),
    Close,
}

fn q(v: f64, ctx: &str) -> Result<i16, String> {
    encode_q256_i16(v).ok_or_else(|| format!("{ctx}: 坐标 {v} 超出 Q8.8 范围"))
}

fn parse_svg_d_to_ops(d: &str, ctx: &str, is_stroked: bool) -> Result<Vec<PathOp>, String> {
    let mut ops = Vec::new();
    let mut cur = Point::ZERO;
    let mut subpath_start = Point::ZERO;
    let mut last_cubic_ctrl: Option<Point> = None;
    let mut last_quad_ctrl: Option<Point> = None;
    let mut has_move = false;

    for seg in PathParser::from(d) {
        let seg = seg.map_err(|e| format!("{ctx}: SVG 路径语法错误 ({e})"))?;
        match seg {
            PathSegment::MoveTo { abs, x, y } => {
                let pt = if abs {
                    Point::new(x, y)
                } else {
                    Point::new(cur.x + x, cur.y + y)
                };
                ops.push(PathOp::MoveTo(q(pt.x, ctx)?, q(pt.y, ctx)?));
                cur = pt;
                subpath_start = pt;
                has_move = true;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::LineTo { abs, x, y } => {
                if !has_move {
                    return Err(format!("{ctx}: 路径必须以 M/m 开头"));
                }
                let pt = if abs {
                    Point::new(x, y)
                } else {
                    Point::new(cur.x + x, cur.y + y)
                };
                let (mut qx, mut qy) = (q(pt.x, ctx)?, q(pt.y, ctx)?);
                let (cx, cy) = (q(cur.x, ctx)?, q(cur.y, ctx)?);
                // 保留 Lucide 微点描边（如 `M12 16h.01`）在 Q8.8 量化后的非零长度
                if is_stroked && qx == cx && qy == cy && (pt.x != cur.x || pt.y != cur.y) {
                    let dx = pt.x - cur.x;
                    let dy = pt.y - cur.y;
                    if dx.abs() >= dy.abs() {
                        qx = cx.saturating_add(if dx >= 0.0 { 4 } else { -4 });
                    } else {
                        qy = cy.saturating_add(if dy >= 0.0 { 4 } else { -4 });
                    }
                }
                ops.push(PathOp::LineTo(qx, qy));
                cur = pt;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::HorizontalLineTo { abs, x } => {
                if !has_move {
                    return Err(format!("{ctx}: 路径必须以 M/m 开头"));
                }
                let nx = if abs { x } else { cur.x + x };
                let mut qx = q(nx, ctx)?;
                let cx = q(cur.x, ctx)?;
                if is_stroked && qx == cx && nx != cur.x {
                    qx = cx.saturating_add(if nx >= cur.x { 4 } else { -4 });
                }
                ops.push(PathOp::LineTo(qx, q(cur.y, ctx)?));
                cur.x = nx;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::VerticalLineTo { abs, y } => {
                if !has_move {
                    return Err(format!("{ctx}: 路径必须以 M/m 开头"));
                }
                let ny = if abs { y } else { cur.y + y };
                let mut qy = q(ny, ctx)?;
                let cy = q(cur.y, ctx)?;
                if is_stroked && qy == cy && ny != cur.y {
                    qy = cy.saturating_add(if ny >= cur.y { 4 } else { -4 });
                }
                ops.push(PathOp::LineTo(q(cur.x, ctx)?, qy));
                cur.y = ny;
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
            } => {
                if !has_move {
                    return Err(format!("{ctx}: 路径必须以 M/m 开头"));
                }
                let (p1, p2, p3) = if abs {
                    (Point::new(x1, y1), Point::new(x2, y2), Point::new(x, y))
                } else {
                    (
                        Point::new(cur.x + x1, cur.y + y1),
                        Point::new(cur.x + x2, cur.y + y2),
                        Point::new(cur.x + x, cur.y + y),
                    )
                };
                ops.push(PathOp::CubicTo(
                    q(p1.x, ctx)?,
                    q(p1.y, ctx)?,
                    q(p2.x, ctx)?,
                    q(p2.y, ctx)?,
                    q(p3.x, ctx)?,
                    q(p3.y, ctx)?,
                ));
                last_cubic_ctrl = Some(p2);
                last_quad_ctrl = None;
                cur = p3;
            }
            PathSegment::SmoothCurveTo { abs, x2, y2, x, y } => {
                if !has_move {
                    return Err(format!("{ctx}: 路径必须以 M/m 开头"));
                }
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
                ops.push(PathOp::CubicTo(
                    q(p1.x, ctx)?,
                    q(p1.y, ctx)?,
                    q(p2.x, ctx)?,
                    q(p2.y, ctx)?,
                    q(p3.x, ctx)?,
                    q(p3.y, ctx)?,
                ));
                last_cubic_ctrl = Some(p2);
                last_quad_ctrl = None;
                cur = p3;
            }
            PathSegment::Quadratic { abs, x1, y1, x, y } => {
                if !has_move {
                    return Err(format!("{ctx}: 路径必须以 M/m 开头"));
                }
                let (p1, p2) = if abs {
                    (Point::new(x1, y1), Point::new(x, y))
                } else {
                    (
                        Point::new(cur.x + x1, cur.y + y1),
                        Point::new(cur.x + x, cur.y + y),
                    )
                };
                ops.push(PathOp::QuadTo(
                    q(p1.x, ctx)?,
                    q(p1.y, ctx)?,
                    q(p2.x, ctx)?,
                    q(p2.y, ctx)?,
                ));
                last_quad_ctrl = Some(p1);
                last_cubic_ctrl = None;
                cur = p2;
            }
            PathSegment::SmoothQuadratic { abs, x, y } => {
                if !has_move {
                    return Err(format!("{ctx}: 路径必须以 M/m 开头"));
                }
                let p1 = match last_quad_ctrl {
                    Some(prev) => Point::new(2.0 * cur.x - prev.x, 2.0 * cur.y - prev.y),
                    None => cur,
                };
                let p2 = if abs {
                    Point::new(x, y)
                } else {
                    Point::new(cur.x + x, cur.y + y)
                };
                ops.push(PathOp::QuadTo(
                    q(p1.x, ctx)?,
                    q(p1.y, ctx)?,
                    q(p2.x, ctx)?,
                    q(p2.y, ctx)?,
                ));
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
            } => {
                if !has_move {
                    return Err(format!("{ctx}: 路径必须以 M/m 开头"));
                }
                let to = if abs {
                    Point::new(x, y)
                } else {
                    Point::new(cur.x + x, cur.y + y)
                };
                if (to - cur).hypot() > 1e-9 {
                    let svg_arc = SvgArc {
                        from: cur,
                        to,
                        radii: Vec2::new(rx.abs(), ry.abs()),
                        x_rotation: x_axis_rotation.to_radians(),
                        large_arc,
                        sweep,
                    };
                    if let Some(kurbo_arc) = KurboArc::from_svg_arc(&svg_arc) {
                        for el in kurbo_arc.append_iter(ARC_TOLERANCE) {
                            match el {
                                PathEl::CurveTo(c1, c2, p) => {
                                    ops.push(PathOp::CubicTo(
                                        q(c1.x, ctx)?,
                                        q(c1.y, ctx)?,
                                        q(c2.x, ctx)?,
                                        q(c2.y, ctx)?,
                                        q(p.x, ctx)?,
                                        q(p.y, ctx)?,
                                    ));
                                }
                                PathEl::LineTo(p) => {
                                    ops.push(PathOp::LineTo(q(p.x, ctx)?, q(p.y, ctx)?));
                                }
                                PathEl::QuadTo(c, p) => {
                                    ops.push(PathOp::QuadTo(
                                        q(c.x, ctx)?,
                                        q(c.y, ctx)?,
                                        q(p.x, ctx)?,
                                        q(p.y, ctx)?,
                                    ));
                                }
                                _ => {}
                            }
                        }
                    } else {
                        ops.push(PathOp::LineTo(q(to.x, ctx)?, q(to.y, ctx)?));
                    }
                }
                cur = to;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            PathSegment::ClosePath { .. } => {
                if has_move {
                    ops.push(PathOp::Close);
                    cur = subpath_start;
                }
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
        }
    }
    Ok(ops)
}

fn compile_lucide_icon(row: &LucideRow) -> Result<(Vec<u8>, IconFlags, [i16; 4], u64), String> {
    let paths = row
        .paths
        .as_ref()
        .ok_or_else(|| format!("内部错误：别名 `{}` 不应直接编译", row.name))?;
    let has_filled = paths.iter().any(|(filled, _)| *filled);
    let has_stroked = paths.iter().any(|(filled, _)| !*filled);

    let mut enc = IconBytecodeEncoder::new();
    let mut flags = IconFlags::HAS_STROKE;
    if row.directional {
        flags = flags.union(IconFlags::RTL_MIRROR);
    }
    if has_filled {
        flags = flags.union(IconFlags::HAS_FILL).union(IconFlags::MULTI_OP);
    }

    if !has_filled {
        // 99% Lucide 纯描边图标：直接编码路径操作码，零图层头字节开销。
        let mut cur_x = 0_i16;
        let mut cur_y = 0_i16;
        let mut sub_x = 0_i16;
        let mut sub_y = 0_i16;
        for (_, d) in paths {
            let ops = parse_svg_d_to_ops(d, &row.name, true)?;
            encode_ops(
                &mut enc, &ops, &mut cur_x, &mut cur_y, &mut sub_x, &mut sub_y,
            );
        }
    } else {
        // 含 `fill="currentColor"` 圆点的 Lucide 图标（如 palette/chart-scatter/key-round）：
        // 先写纯描边图层，再写 `fill + stroke` 图层（匹配 SVG 根 `stroke="currentColor"` 语义）。
        if has_stroked {
            enc.begin_layer(IconLayerPaint {
                fill: false,
                stroke: true,
                ..IconLayerPaint::default()
            });
            let mut cur_x = 0_i16;
            let mut cur_y = 0_i16;
            let mut sub_x = 0_i16;
            let mut sub_y = 0_i16;
            for (filled, d) in paths {
                if !*filled {
                    let ops = parse_svg_d_to_ops(d, &row.name, true)?;
                    encode_ops(
                        &mut enc, &ops, &mut cur_x, &mut cur_y, &mut sub_x, &mut sub_y,
                    );
                }
            }
            enc.end_layer();
        }
        enc.begin_layer(IconLayerPaint {
            fill: true,
            stroke: true,
            ..IconLayerPaint::default()
        });
        let mut cur_x = 0_i16;
        let mut cur_y = 0_i16;
        let mut sub_x = 0_i16;
        let mut sub_y = 0_i16;
        for (filled, d) in paths {
            if *filled {
                let ops = parse_svg_d_to_ops(d, &row.name, true)?;
                encode_ops(
                    &mut enc, &ops, &mut cur_x, &mut cur_y, &mut sub_x, &mut sub_y,
                );
            }
        }
        enc.end_layer();
    }

    let bytecode = enc.finish();
    let bounds = compute_bounds_q256(&bytecode)
        .ok_or_else(|| format!("lucide 图标 `{}` 字节码自检失败", row.name))?;
    let hash = compute_icon_content_hash(
        &bytecode,
        Some(&row.name),
        LUCIDE_VIEWBOX_Q256,
        LUCIDE_VIEWBOX_Q256,
        LUCIDE_STROKE_Q256,
        flags,
        bounds,
    );
    Ok((bytecode, flags, bounds, hash))
}

fn encode_ops(
    enc: &mut IconBytecodeEncoder,
    ops: &[PathOp],
    cur_x: &mut i16,
    cur_y: &mut i16,
    sub_x: &mut i16,
    sub_y: &mut i16,
) {
    for &op in ops {
        match op {
            PathOp::MoveTo(x, y) => {
                enc.move_to(x, y);
                *cur_x = x;
                *cur_y = y;
                *sub_x = x;
                *sub_y = y;
            }
            PathOp::LineTo(x, y) => {
                enc.line_to(*cur_x, *cur_y, x, y);
                *cur_x = x;
                *cur_y = y;
            }
            PathOp::QuadTo(cx, cy, x, y) => {
                enc.quad_to(cx, cy, x, y);
                *cur_x = x;
                *cur_y = y;
            }
            PathOp::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                enc.cubic_to(c1x, c1y, c2x, c2y, x, y);
                *cur_x = x;
                *cur_y = y;
            }
            PathOp::Close => {
                enc.close();
                *cur_x = *sub_x;
                *cur_y = *sub_y;
            }
        }
    }
}

/// 生成 `crates/icons-lucide/src/icons.rs` 与 `crates/icons-lucide-catalog/src/catalog_gen.rs` 源码文本。
pub fn generate_lucide_sources(tsv: &str) -> Result<(String, String), String> {
    let rows = parse_lucide_tsv(tsv)?;
    if rows.is_empty() {
        return Err("lucide.tsv 没有任何图标条目".to_owned());
    }

    let mut icons_src = String::with_capacity(600_000);
    writeln!(
        icons_src,
        "{GENERATED_HEADER_PREFIX} gen-lucide. Do not edit manually."
    )
    .unwrap();
    writeln!(
        icons_src,
        "// Source: {LUCIDE_TSV_REL} (lucide-react@0.511.0, ISC License)."
    )
    .unwrap();
    writeln!(icons_src).unwrap();
    writeln!(
        icons_src,
        "use zenui_asset::{{IconFlags, IconGlyph, IconGlyphData}};"
    )
    .unwrap();
    writeln!(icons_src).unwrap();

    for row in &rows {
        if row.paths.is_some() {
            let (bytecode, flags, bounds, hash) = compile_lucide_icon(row)?;
            let dir_note = if row.directional {
                "（方向性图标，`:dir(rtl)` 自动镜像）"
            } else {
                ""
            };
            writeln!(icons_src, "/// Lucide `{}` 图标{dir_note}。", row.name).unwrap();
            writeln!(
                icons_src,
                "pub const {}: IconGlyph = IconGlyph::new(&IconGlyphData {{",
                row.const_ident
            )
            .unwrap();
            writeln!(icons_src, "    content_hash: 0x{hash:016x},").unwrap();
            write!(icons_src, "    bytecode: &[").unwrap();
            for (idx, b) in bytecode.iter().enumerate() {
                if idx > 0 {
                    icons_src.push(',');
                }
                write!(icons_src, "{b}").unwrap();
            }
            writeln!(icons_src, "],").unwrap();
            writeln!(icons_src, "    name: Some({:?}),", row.name).unwrap();
            writeln!(icons_src, "    viewbox_w_q256: {LUCIDE_VIEWBOX_Q256},").unwrap();
            writeln!(icons_src, "    viewbox_h_q256: {LUCIDE_VIEWBOX_Q256},").unwrap();
            writeln!(icons_src, "    default_stroke_q256: {LUCIDE_STROKE_Q256},").unwrap();
            writeln!(icons_src, "    flags: IconFlags(0x{:04x}),", flags.bits()).unwrap();
            writeln!(
                icons_src,
                "    bounds_q256: [{}, {}, {}, {}],",
                bounds[0], bounds[1], bounds[2], bounds[3]
            )
            .unwrap();
            writeln!(icons_src, "}});").unwrap();
        } else {
            writeln!(
                icons_src,
                "/// Lucide `{}` 别名（指向 [`{}`]）。",
                row.name, row.canonical_ident
            )
            .unwrap();
            writeln!(
                icons_src,
                "pub const {}: IconGlyph = {};",
                row.const_ident, row.canonical_ident
            )
            .unwrap();
        }
    }

    let mut catalog_src = String::with_capacity(260_000);
    writeln!(
        catalog_src,
        "{GENERATED_HEADER_PREFIX} gen-lucide. Do not edit manually."
    )
    .unwrap();
    writeln!(
        catalog_src,
        "// Source: {LUCIDE_TSV_REL} (lucide-react@0.511.0, ISC License)."
    )
    .unwrap();
    writeln!(catalog_src).unwrap();
    writeln!(catalog_src, "use crate::LucideCatalogEntry;").unwrap();
    writeln!(catalog_src).unwrap();

    writeln!(
        catalog_src,
        "pub(crate) const ALL_CANONICAL: &[LucideCatalogEntry] = &["
    )
    .unwrap();
    for row in rows.iter().filter(|r| r.paths.is_some()) {
        writeln!(
            catalog_src,
            "    LucideCatalogEntry {{ name: {:?}, canonical_name: {:?}, const_ident: {:?}, glyph: zenui_icons_lucide::{}, directional: {}, is_alias: false }},",
            row.name, row.canonical_name, row.const_ident, row.const_ident, row.directional
        )
        .unwrap();
    }
    writeln!(catalog_src, "];").unwrap();
    writeln!(catalog_src).unwrap();

    writeln!(
        catalog_src,
        "pub(crate) const ALL: &[LucideCatalogEntry] = &["
    )
    .unwrap();
    for row in &rows {
        let is_alias = row.paths.is_none();
        writeln!(
            catalog_src,
            "    LucideCatalogEntry {{ name: {:?}, canonical_name: {:?}, const_ident: {:?}, glyph: zenui_icons_lucide::{}, directional: {}, is_alias: {is_alias} }},",
            row.name, row.canonical_name, row.const_ident, row.const_ident, row.directional
        )
        .unwrap();
    }
    writeln!(catalog_src, "];").unwrap();

    Ok((icons_src, catalog_src))
}

/// 生成或只读校验 Lucide 图标生成文件。
pub fn generate(workspace: &Workspace, check_only: bool) -> Result<(), String> {
    let tsv_path = workspace.root.join(LUCIDE_TSV_REL);
    let tsv = fs::read_to_string(&tsv_path)
        .map_err(|e| format!("读取 `{}` 失败：{e}", tsv_path.display()))?;
    let (icons_src, catalog_src) = generate_lucide_sources(&tsv)?;
    let outputs = [
        (LUCIDE_ICONS_GEN_REL, icons_src),
        (LUCIDE_CATALOG_GEN_REL, catalog_src),
    ];

    if check_only {
        let mut drifted = Vec::new();
        for (rel, expected) in &outputs {
            let path = workspace.root.join(rel);
            let actual = fs::read_to_string(&path).unwrap_or_default();
            if normalize_lf(&actual) != normalize_lf(expected) {
                drifted.push(*rel);
            }
        }
        if !drifted.is_empty() {
            return Err(format!(
                "以下 Lucide 生成文件与 `{LUCIDE_TSV_REL}` 存在漂移：{}\n请运行 `cargo run -p xtask --locked -- gen-lucide` 重新生成。",
                drifted.join("、")
            ));
        }
        println!("Lucide 图标离线生成表（icons.rs / catalog_gen.rs）字节级零漂移。");
        return Ok(());
    }

    for (rel, content) in &outputs {
        write_if_changed(&workspace.root.join(rel), content)?;
    }
    println!("已重新生成 `{LUCIDE_ICONS_GEN_REL}` 与 `{LUCIDE_CATALOG_GEN_REL}`。");
    Ok(())
}

/// `check-architecture` 只读校验入口。
pub fn verify_lucide_generated(workspace: &Workspace) -> Result<String, Vec<String>> {
    match generate(workspace, true) {
        Ok(()) => Ok("Lucide 图标生成表（icons.rs / catalog_gen.rs）：字节级零漂移".to_owned()),
        Err(err) => Err(vec![err]),
    }
}

fn normalize_lf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn write_if_changed(path: &Path, content: &str) -> Result<(), String> {
    if let Ok(existing) = fs::read_to_string(path)
        && normalize_lf(&existing) == normalize_lf(content)
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录 `{}` 失败：{e}", parent.display()))?;
    }
    fs::write(path, content).map_err(|e| format!("写入 `{}` 失败：{e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_lucide_constants_and_rejects_duplicate_idents() {
        let sample = concat!(
            "# header\n",
            "arrow-right\tarrow-right\ttrue\tM5 12h14|m12 5 7 7-7 7\n",
            "check\tcheck\tfalse\tM20 6 9 17l-5-5\n",
            "home\tcheck\tfalse\t@alias\n",
        );
        let (icons, catalog) = generate_lucide_sources(sample).expect("valid sample");
        assert!(icons.contains("pub const ARROW_RIGHT: IconGlyph"));
        assert!(icons.contains("pub const CHECK: IconGlyph"));
        assert!(icons.contains("pub const HOME: IconGlyph = CHECK;"));
        assert!(!icons.contains("pub static "));
        assert!(catalog.contains("ALL_CANONICAL"));
        assert!(catalog.contains("is_alias: true"));

        // 乱序拒绝
        let unsorted = "check\tcheck\tfalse\tM0 0L1 1\narrow-right\tarrow-right\ttrue\tM0 0L1 1\n";
        assert!(generate_lucide_sources(unsorted).is_err());

        // 悬空别名拒绝
        let bad_alias = "home\tmissing\tfalse\t@alias\n";
        assert!(generate_lucide_sources(bad_alias).is_err());
    }
}
