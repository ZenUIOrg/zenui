//! Flex、Grid（`grid-area`/`grid-template`/`grid`/`grid-template-areas`）、`animation-range` 与 `mask` 简写展开辅助。

use std::collections::HashMap;
use std::sync::Arc;

use zenui_css_value_parse::value::{CssValue, ListSeparator};

use super::computed_typed::{GridTemplateAreaRect, GridTemplateAreasVal};

use super::decl_validate_fn::{is_track_size, is_valid_line_names_block};
use super::property::StandardProperty;
use super::resolve_custom::escape_css_string_literal;
use super::shorthand::space_items;
use super::shorthand_bg_font::{
    is_any_repeat_kw, is_bg_image_item, is_bg_position_item, is_bg_size_item,
    is_single_axis_repeat_kw, normalize_position_strict, wrap_comma_layers,
};
use super::shorthand_expand::{is_length_or_pct_val, slice_to_css_value};

fn kw(v: &CssValue, allowed: &[&str]) -> bool {
    matches!(v, CssValue::Ident(s) if allowed.iter().any(|k| s.eq_ignore_ascii_case(k)))
}

/// 展开 `flex-flow: <'flex-direction'> || <'flex-wrap'>`。
pub(crate) fn expand_flex_flow(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let mut dir: Option<CssValue> = None;
    let mut wrap: Option<CssValue> = None;
    for item in items {
        if kw(item, &["row", "row-reverse", "column", "column-reverse"]) {
            if dir.is_some() {
                return None;
            }
            dir = Some(item.clone());
        } else if kw(item, &["nowrap", "wrap", "wrap-reverse"]) {
            if wrap.is_some() {
                return None;
            }
            wrap = Some(item.clone());
        } else {
            return None;
        }
    }
    Some(vec![
        (
            P::FlexDirection,
            dir.unwrap_or_else(|| CssValue::Ident("row".to_owned())),
        ),
        (
            P::FlexWrap,
            wrap.unwrap_or_else(|| CssValue::Ident("nowrap".to_owned())),
        ),
    ])
}

fn is_single_grid_custom_ident(part: &[CssValue]) -> bool {
    matches!(
        part,
        [item] if super::value::extract_custom_ident_excluding(item, &["auto", "span"]).is_some()
    )
}

/// 展开 `grid-area: <grid-line> [ / <grid-line> ]{0,3}`，严格遵循 CSS Grid 2 省略复制规则。
pub(crate) fn expand_grid_area(items: &[CssValue]) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() {
        return None;
    }
    let mut parts: Vec<&[CssValue]> = Vec::with_capacity(4);
    let mut start = 0usize;
    for (idx, item) in items.iter().enumerate() {
        if matches!(item, CssValue::Delim('/')) {
            if idx == start {
                return None;
            }
            parts.push(&items[start..idx]);
            start = idx + 1;
        }
    }
    if start >= items.len() {
        return None;
    }
    parts.push(&items[start..]);
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let default_from = |part: &[CssValue]| -> Option<CssValue> {
        if is_single_grid_custom_ident(part) {
            slice_to_css_value(part)
        } else {
            Some(CssValue::Ident("auto".to_owned()))
        }
    };
    let (rs, cs, re, ce) = match parts.as_slice() {
        [a] => (
            slice_to_css_value(a)?,
            default_from(a)?,
            default_from(a)?,
            default_from(a)?,
        ),
        [a, b] => (
            slice_to_css_value(a)?,
            slice_to_css_value(b)?,
            default_from(a)?,
            default_from(b)?,
        ),
        [a, b, c] => (
            slice_to_css_value(a)?,
            slice_to_css_value(b)?,
            slice_to_css_value(c)?,
            default_from(b)?,
        ),
        [a, b, c, d] => (
            slice_to_css_value(a)?,
            slice_to_css_value(b)?,
            slice_to_css_value(c)?,
            slice_to_css_value(d)?,
        ),
        _ => return None,
    };
    Some(vec![
        (P::GridRowStart, rs),
        (P::GridColumnStart, cs),
        (P::GridRowEnd, re),
        (P::GridColumnEnd, ce),
    ])
}

fn is_grid_area_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || !ch.is_ascii()
}

fn tokenize_grid_area_row(row: &str) -> Option<Vec<String>> {
    let mut cells = Vec::new();
    let mut chars = row.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C') {
            chars.next();
            continue;
        }
        if ch == '.' {
            while chars.peek() == Some(&'.') {
                chars.next();
            }
            cells.push(".".to_owned());
            continue;
        }
        if is_grid_area_name_char(ch) {
            let mut ident = String::new();
            while let Some(&c) = chars.peek() {
                if is_grid_area_name_char(c) {
                    ident.push(c);
                    chars.next();
                } else {
                    break;
                }
            }
            cells.push(ident);
            continue;
        }
        return None;
    }
    if cells.is_empty() { None } else { Some(cells) }
}

/// 校验并单源产出 `grid-template-areas` 的规范 CSS 文本与类型化矩形表（`none | <string>+`）。
///
/// 强制每行非空、列数完全一致，且每个具名区域覆盖连续轴对齐矩形（拒绝 L 形或分裂同名区域）。
pub(crate) fn parse_grid_template_areas(
    value: &CssValue,
) -> Option<(String, Option<GridTemplateAreasVal>)> {
    if kw(value, &["none"]) {
        return Some(("none".to_owned(), None));
    }
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
        | CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if items.is_empty() {
        return None;
    }
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(items.len());
    let mut expected_cols: Option<usize> = None;
    let mut bounds: HashMap<String, (usize, usize, usize, usize, usize)> = HashMap::new();
    for (r_idx, item) in items.iter().enumerate() {
        let CssValue::String(s) = item else {
            return None;
        };
        let row_cells = tokenize_grid_area_row(s)?;
        match expected_cols {
            Some(cols) if cols != row_cells.len() => return None,
            None => expected_cols = Some(row_cells.len()),
            _ => {}
        }
        for (c_idx, cell) in row_cells.iter().enumerate() {
            if cell == "." {
                continue;
            }
            bounds
                .entry(cell.clone())
                .and_modify(|(min_r, max_r, min_c, max_c, count)| {
                    *min_r = (*min_r).min(r_idx);
                    *max_r = (*max_r).max(r_idx);
                    *min_c = (*min_c).min(c_idx);
                    *max_c = (*max_c).max(c_idx);
                    *count += 1;
                })
                .or_insert((r_idx, r_idx, c_idx, c_idx, 1));
        }
        rows.push(row_cells);
    }
    let row_count = u16::try_from(rows.len()).ok()?;
    let column_count = u16::try_from(expected_cols?).ok()?;
    let mut areas = Vec::with_capacity(bounds.len());
    for (name, (min_r, max_r, min_c, max_c, count)) in bounds {
        let area = (max_r - min_r + 1).checked_mul(max_c - min_c + 1)?;
        if area != count {
            return None;
        }
        areas.push(GridTemplateAreaRect {
            name: Arc::from(name.as_str()),
            row_start: u16::try_from(min_r.checked_add(1)?).ok()?,
            row_end: u16::try_from(max_r.checked_add(2)?).ok()?,
            column_start: u16::try_from(min_c.checked_add(1)?).ok()?,
            column_end: u16::try_from(max_c.checked_add(2)?).ok()?,
        });
    }
    areas.sort_by(|a, b| {
        (a.row_start, a.column_start, a.name.as_ref()).cmp(&(
            b.row_start,
            b.column_start,
            b.name.as_ref(),
        ))
    });
    let formatted: Vec<String> = rows
        .into_iter()
        .map(|cells| escape_css_string_literal(&cells.join(" ")))
        .collect();
    Some((
        formatted.join(" "),
        Some(GridTemplateAreasVal {
            areas: Arc::from(areas),
            row_count,
            column_count,
        }),
    ))
}

/// 校验并按 CSS Grid 2 规范序列化 `grid-template-areas`（`none | <string>+`）。
pub(crate) fn parse_and_format_grid_template_areas(value: &CssValue) -> Option<String> {
    parse_grid_template_areas(value).map(|(txt, _)| txt)
}

fn extract_line_names(block: &CssValue) -> Vec<CssValue> {
    let CssValue::BracketBlock(inner) = block else {
        return Vec::new();
    };
    if matches!(inner.as_ref(), CssValue::Empty) {
        return Vec::new();
    }
    space_items(inner).into_owned()
}

fn build_line_names_block(names: Vec<CssValue>) -> Option<CssValue> {
    if names.is_empty() {
        return None;
    }
    Some(CssValue::BracketBlock(Box::new(slice_to_css_value(
        &names,
    )?)))
}

fn parse_explicit_track_list(items: &[CssValue]) -> Option<CssValue> {
    if items.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    let mut track_count = 0usize;
    let mut prev_bracket = false;
    for item in items {
        if is_valid_line_names_block(item) {
            if prev_bracket {
                return None;
            }
            prev_bracket = true;
            if let Some(block) = build_line_names_block(extract_line_names(item)) {
                out.push(block);
            }
        } else if is_track_size(item) {
            out.push(item.clone());
            track_count += 1;
            prev_bracket = false;
        } else {
            return None;
        }
    }
    if track_count == 0 {
        return None;
    }
    slice_to_css_value(&out)
}

fn split_single_slash(items: &[CssValue]) -> Option<(&[CssValue], Option<&[CssValue]>)> {
    let mut slashes = items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| matches!(v, CssValue::Delim('/')).then_some(i));
    if let Some(idx) = slashes.next() {
        if slashes.next().is_some() || idx == 0 || idx + 1 >= items.len() {
            return None;
        }
        Some((&items[..idx], Some(&items[idx + 1..])))
    } else {
        Some((items, None))
    }
}

/// 展开 `grid-template`：支持 `none`、`<rows> / <cols>` 与 ASCII-art 区域行模板。
pub(crate) fn expand_grid_template(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() {
        return None;
    }
    if items.len() == 1 && kw(&items[0], &["none"]) {
        return Some(vec![
            (P::GridTemplateRows, CssValue::Ident("none".to_owned())),
            (P::GridTemplateColumns, CssValue::Ident("none".to_owned())),
            (P::GridTemplateAreas, CssValue::Ident("none".to_owned())),
        ]);
    }
    let (lhs, rhs_opt) = split_single_slash(items)?;
    let has_string = lhs.iter().any(|v| matches!(v, CssValue::String(_)));
    if has_string {
        let mut area_strings: Vec<CssValue> = Vec::new();
        let mut row_tracks: Vec<CssValue> = Vec::new();
        let mut pending_names: Option<Vec<CssValue>> = None;
        let mut i = 0usize;
        while i < lhs.len() {
            if is_valid_line_names_block(&lhs[i]) {
                let mut names = pending_names.take().unwrap_or_default();
                names.extend(extract_line_names(&lhs[i]));
                pending_names = Some(names);
                i += 1;
            }
            if let Some(names) = pending_names.take()
                && let Some(block) = build_line_names_block(names)
            {
                row_tracks.push(block);
            }
            let Some(CssValue::String(_)) = lhs.get(i) else {
                return None;
            };
            area_strings.push(lhs[i].clone());
            i += 1;
            if lhs.get(i).is_some_and(is_track_size) {
                row_tracks.push(lhs[i].clone());
                i += 1;
            } else {
                row_tracks.push(CssValue::Ident("auto".to_owned()));
            }
            if lhs.get(i).is_some_and(is_valid_line_names_block) {
                pending_names = Some(extract_line_names(&lhs[i]));
                i += 1;
            }
        }
        if area_strings.is_empty() {
            return None;
        }
        if let Some(names) = pending_names.take()
            && let Some(block) = build_line_names_block(names)
        {
            row_tracks.push(block);
        }
        let areas_val = slice_to_css_value(&area_strings)?;
        parse_and_format_grid_template_areas(&areas_val)?;
        let cols_val = match rhs_opt {
            Some(cols_part) => parse_explicit_track_list(cols_part)?,
            None => CssValue::Ident("none".to_owned()),
        };
        let rows_val = slice_to_css_value(&row_tracks)?;
        return Some(vec![
            (P::GridTemplateRows, rows_val),
            (P::GridTemplateColumns, cols_val),
            (P::GridTemplateAreas, areas_val),
        ]);
    }
    let rhs = rhs_opt?;
    if rhs.iter().any(|v| matches!(v, CssValue::String(_))) {
        return None;
    }
    Some(vec![
        (P::GridTemplateRows, slice_to_css_value(lhs)?),
        (P::GridTemplateColumns, slice_to_css_value(rhs)?),
        (P::GridTemplateAreas, CssValue::Ident("none".to_owned())),
    ])
}

fn parse_grid_auto_flow_side(side: &[CssValue], axis: &str) -> Option<(CssValue, CssValue)> {
    let (has_dense, track_start) = match side {
        [a, b, ..] if kw(a, &["auto-flow"]) && kw(b, &["dense"]) => (true, 2),
        [a, b, ..] if kw(a, &["dense"]) && kw(b, &["auto-flow"]) => (true, 2),
        [a, ..] if kw(a, &["auto-flow"]) => (false, 1),
        _ => return None,
    };
    let tracks = &side[track_start..];
    let auto_track = if tracks.is_empty() {
        CssValue::Ident("auto".to_owned())
    } else {
        if !tracks.iter().all(is_track_size) {
            return None;
        }
        slice_to_css_value(tracks)?
    };
    let flow = if has_dense {
        CssValue::List {
            separator: ListSeparator::Space,
            items: vec![
                CssValue::Ident(axis.to_owned()),
                CssValue::Ident("dense".to_owned()),
            ],
        }
    } else {
        CssValue::Ident(axis.to_owned())
    };
    Some((flow, auto_track))
}

/// 展开 `grid` 简写：始终重置 6 个网格容器长手（`grid-template-*` 与 `grid-auto-*`）。
pub(crate) fn expand_grid_shorthand(
    items: &[CssValue],
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    if items.is_empty() {
        return None;
    }
    if !items.iter().any(|v| kw(v, &["auto-flow"]))
        && let Some(mut out) = expand_grid_template(items)
    {
        out.push((P::GridAutoRows, CssValue::Ident("auto".to_owned())));
        out.push((P::GridAutoColumns, CssValue::Ident("auto".to_owned())));
        out.push((P::GridAutoFlow, CssValue::Ident("row".to_owned())));
        return Some(out);
    }
    let (lhs, Some(rhs)) = split_single_slash(items)? else {
        return None;
    };
    let lhs_has_auto = lhs.iter().any(|v| kw(v, &["auto-flow"]));
    let rhs_has_auto = rhs.iter().any(|v| kw(v, &["auto-flow"]));
    if lhs_has_auto && rhs_has_auto {
        return None;
    }
    if rhs_has_auto {
        let (flow, auto_cols) = parse_grid_auto_flow_side(rhs, "column")?;
        return Some(vec![
            (P::GridTemplateRows, slice_to_css_value(lhs)?),
            (P::GridTemplateColumns, CssValue::Ident("none".to_owned())),
            (P::GridTemplateAreas, CssValue::Ident("none".to_owned())),
            (P::GridAutoRows, CssValue::Ident("auto".to_owned())),
            (P::GridAutoColumns, auto_cols),
            (P::GridAutoFlow, flow),
        ]);
    }
    if lhs_has_auto {
        let (flow, auto_rows) = parse_grid_auto_flow_side(lhs, "row")?;
        return Some(vec![
            (P::GridTemplateRows, CssValue::Ident("none".to_owned())),
            (P::GridTemplateColumns, slice_to_css_value(rhs)?),
            (P::GridTemplateAreas, CssValue::Ident("none".to_owned())),
            (P::GridAutoRows, auto_rows),
            (P::GridAutoColumns, CssValue::Ident("auto".to_owned())),
            (P::GridAutoFlow, flow),
        ]);
    }
    None
}

pub(crate) fn is_animation_range_name(v: &CssValue) -> bool {
    kw(
        v,
        &[
            "cover",
            "contain",
            "entry",
            "exit",
            "entry-crossing",
            "exit-crossing",
            "scroll",
        ],
    )
}

fn parse_animation_range_component(
    items: &[CssValue],
    pos: usize,
) -> Option<(CssValue, Option<CssValue>, usize)> {
    let first = items.get(pos)?;
    if kw(first, &["normal"]) {
        return Some((first.clone(), None, pos + 1));
    }
    if is_animation_range_name(first) {
        if let Some(off) = items.get(pos + 1)
            && is_length_or_pct_val(off)
        {
            return Some((
                CssValue::List {
                    separator: ListSeparator::Space,
                    items: vec![first.clone(), off.clone()],
                },
                Some(first.clone()),
                pos + 2,
            ));
        }
        return Some((first.clone(), Some(first.clone()), pos + 1));
    }
    if is_length_or_pct_val(first) {
        return Some((first.clone(), None, pos + 1));
    }
    None
}

/// 展开 `animation-range`（逗号分层；单分量具名范围将 `end` 设为同名，否则置为 `normal`）。
pub(crate) fn expand_animation_range(
    value: &CssValue,
) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut starts = Vec::with_capacity(layers.len());
    let mut ends = Vec::with_capacity(layers.len());
    for layer in layers {
        let items = space_items(layer);
        if items.is_empty() {
            return None;
        }
        let (start_val, start_name, next) = parse_animation_range_component(&items, 0)?;
        let end_val = if next == items.len() {
            start_name.unwrap_or_else(|| CssValue::Ident("normal".to_owned()))
        } else {
            let (ev, _, done) = parse_animation_range_component(&items, next)?;
            if done != items.len() {
                return None;
            }
            ev
        };
        starts.push(start_val);
        ends.push(end_val);
    }
    Some(vec![
        (P::AnimationRangeStart, wrap_comma_layers(starts)),
        (P::AnimationRangeEnd, wrap_comma_layers(ends)),
    ])
}

struct MaskLayerValues {
    image: CssValue,
    position: CssValue,
    size: CssValue,
    repeat: CssValue,
    origin: CssValue,
    clip: CssValue,
    composite: CssValue,
    mode: CssValue,
}

fn parse_single_mask_layer(items: &[CssValue]) -> Option<MaskLayerValues> {
    if items.is_empty() {
        return None;
    }
    let mut image = CssValue::Ident("none".to_owned());
    let mut position = CssValue::List {
        separator: ListSeparator::Space,
        items: vec![CssValue::Percentage(0.0), CssValue::Percentage(0.0)],
    };
    let mut size = CssValue::Ident("auto".to_owned());
    let mut repeat = CssValue::Ident("repeat".to_owned());
    let mut origin = CssValue::Ident("border-box".to_owned());
    let mut clip = CssValue::Ident("border-box".to_owned());
    let mut composite = CssValue::Ident("add".to_owned());
    let mut mode = CssValue::Ident("match-source".to_owned());

    let mut seen_image = false;
    let mut seen_pos = false;
    let mut seen_repeat = false;
    let mut seen_composite = false;
    let mut seen_mode = false;
    let mut coord_boxes = 0u8;
    let mut seen_no_clip = false;

    let mut i = 0usize;
    while i < items.len() {
        let item = &items[i];
        if is_bg_image_item(item) {
            if seen_image {
                return None;
            }
            seen_image = true;
            image = item.clone();
            i += 1;
        } else if is_any_repeat_kw(item) {
            if seen_repeat {
                return None;
            }
            seen_repeat = true;
            if is_single_axis_repeat_kw(item)
                && let Some(next) = items.get(i + 1)
                && is_single_axis_repeat_kw(next)
            {
                repeat = CssValue::List {
                    separator: ListSeparator::Space,
                    items: vec![item.clone(), next.clone()],
                };
                i += 2;
            } else {
                repeat = item.clone();
                i += 1;
            }
        } else if kw(item, &["add", "subtract", "intersect", "exclude"]) {
            if seen_composite {
                return None;
            }
            seen_composite = true;
            composite = item.clone();
            i += 1;
        } else if kw(item, &["alpha", "luminance", "match-source"]) {
            if seen_mode {
                return None;
            }
            seen_mode = true;
            mode = item.clone();
            i += 1;
        } else if kw(item, &["no-clip"]) {
            if seen_no_clip || coord_boxes >= 2 {
                return None;
            }
            seen_no_clip = true;
            clip = item.clone();
            i += 1;
        } else if kw(
            item,
            &[
                "border-box",
                "padding-box",
                "content-box",
                "fill-box",
                "stroke-box",
                "view-box",
            ],
        ) {
            if seen_no_clip {
                if coord_boxes == 0 {
                    origin = item.clone();
                    coord_boxes = 1;
                } else {
                    return None;
                }
            } else if coord_boxes == 0 {
                origin = item.clone();
                clip = item.clone();
                coord_boxes = 1;
            } else if coord_boxes == 1 {
                clip = item.clone();
                coord_boxes = 2;
            } else {
                return None;
            }
            i += 1;
        } else if is_bg_position_item(item) {
            if seen_pos {
                return None;
            }
            seen_pos = true;
            let pos_start = i;
            let mut max_end = i + 1;
            while max_end < items.len()
                && max_end - pos_start < 4
                && is_bg_position_item(&items[max_end])
            {
                max_end += 1;
            }
            let mut chosen_end = None;
            for end in (pos_start + 1..=max_end).rev() {
                if normalize_position_strict(&items[pos_start..end]).is_some() {
                    chosen_end = Some(end);
                    break;
                }
            }
            let end = chosen_end?;
            position = slice_to_css_value(&items[pos_start..end])?;
            i = end;
            if matches!(items.get(i), Some(CssValue::Delim('/'))) {
                i += 1;
                let size_start = i;
                if i >= items.len() || !is_bg_size_item(&items[i]) {
                    return None;
                }
                let is_cover_contain = kw(&items[i], &["cover", "contain"]);
                i += 1;
                if !is_cover_contain
                    && i < items.len()
                    && is_bg_size_item(&items[i])
                    && !kw(&items[i], &["cover", "contain"])
                {
                    i += 1;
                }
                size = slice_to_css_value(&items[size_start..i])?;
            }
        } else {
            return None;
        }
    }
    Some(MaskLayerValues {
        image,
        position,
        size,
        repeat,
        origin,
        clip,
        composite,
        mode,
    })
}

/// 展开 CSS Masking 1 `mask` 简写（重置 8 个图层长手，不影响 `mask-type`）。
pub(crate) fn expand_mask_shorthand(value: &CssValue) -> Option<Vec<(StandardProperty, CssValue)>> {
    use StandardProperty as P;
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        CssValue::Empty => return None,
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut images = Vec::with_capacity(layers.len());
    let mut positions = Vec::with_capacity(layers.len());
    let mut sizes = Vec::with_capacity(layers.len());
    let mut repeats = Vec::with_capacity(layers.len());
    let mut origins = Vec::with_capacity(layers.len());
    let mut clips = Vec::with_capacity(layers.len());
    let mut composites = Vec::with_capacity(layers.len());
    let mut modes = Vec::with_capacity(layers.len());
    for layer in layers {
        let items = space_items(layer);
        let parsed = parse_single_mask_layer(&items)?;
        images.push(parsed.image);
        positions.push(parsed.position);
        sizes.push(parsed.size);
        repeats.push(parsed.repeat);
        origins.push(parsed.origin);
        clips.push(parsed.clip);
        composites.push(parsed.composite);
        modes.push(parsed.mode);
    }
    Some(vec![
        (P::MaskImage, wrap_comma_layers(images)),
        (P::MaskPosition, wrap_comma_layers(positions)),
        (P::MaskSize, wrap_comma_layers(sizes)),
        (P::MaskRepeat, wrap_comma_layers(repeats)),
        (P::MaskOrigin, wrap_comma_layers(origins)),
        (P::MaskClip, wrap_comma_layers(clips)),
        (P::MaskComposite, wrap_comma_layers(composites)),
        (P::MaskMode, wrap_comma_layers(modes)),
    ])
}
