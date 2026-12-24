//! 窗口化 `For` 行带在 [`ElementTree`] 上的逻辑兄弟位与断档分段映射。
//!
//! 职责：
//! - 递归解析同父容器下（含直接嵌套透明窗口化 `For`）的行带嵌套结构；
//! - 将每条行带的上下定位 spacer 标记为合成占位节点（摘出兄弟链与 `:empty`/`:nth-*` 计数）；
//! - 在未挂载窗口边界、已删除幽灵行断档与零元素槽位处截断兄弟链并分段，阻止跨断档误匹配；
//! - 按每行稳定逻辑行槽计算窗口不变的 `(1-based, total)`，并在无断档侧提供精确有向 `:*-of-type`。

use std::collections::HashMap;

use zenui_presentation::{NodeId, PresentationSnapshot, SnapshotMountedRow, SnapshotRowBand};
use zenui_style::cascade::{ElementTree, LogicalSiblingPosition, NodeId as CascadeNodeId};

/// 将快照中的全部窗口化 `For` 行带应用到 [`ElementTree`]。
pub(super) fn apply_windowed_row_bands(
    tree: &mut ElementTree,
    snapshot: &PresentationSnapshot,
    id_to_node: &HashMap<NodeId, CascadeNodeId>,
    root_nodes: &[CascadeNodeId],
) {
    let mut top_to_band: HashMap<CascadeNodeId, (usize, SnapshotRowBand)> = HashMap::new();
    let mut parents: Vec<Option<CascadeNodeId>> = Vec::new();
    for (band_idx, &band) in snapshot.row_bands().iter().enumerate() {
        let Some(&top_nid) = id_to_node.get(&band.top()) else {
            continue;
        };
        top_to_band.insert(top_nid, (band_idx, band));
        let parent = tree.parent(top_nid);
        if !parents.contains(&parent) {
            parents.push(parent);
        }
    }
    for parent in parents {
        let children: Vec<CascadeNodeId> = match parent {
            Some(p) => tree.children(p).to_vec(),
            None => root_nodes.to_vec(),
        };
        apply_bands_in_sibling_list(tree, snapshot, &children, &top_to_band, id_to_node, false);
    }
}

/// 增量拓扑批处理专用：仅对指定单个父容器重新应用窗口化 `For` 行带，
/// 保持 `TreeIndex` 与 `TreeRelationFacts` 不被提前丢弃（由批末同步函数统一收口）。
pub(super) fn apply_windowed_row_bands_for_parent_in_topology(
    tree: &mut ElementTree,
    snapshot: &PresentationSnapshot,
    parent: CascadeNodeId,
    id_to_node: &HashMap<NodeId, CascadeNodeId>,
) {
    if snapshot.row_bands().is_empty() {
        return;
    }
    let mut top_to_band: HashMap<CascadeNodeId, (usize, SnapshotRowBand)> = HashMap::new();
    for (band_idx, &band) in snapshot.row_bands().iter().enumerate() {
        let Some(&top_nid) = id_to_node.get(&band.top()) else {
            continue;
        };
        if tree.parent(top_nid) == Some(parent) {
            top_to_band.insert(top_nid, (band_idx, band));
        }
    }
    if top_to_band.is_empty() {
        return;
    }
    let children = tree.children(parent).to_vec();
    apply_bands_in_sibling_list(tree, snapshot, &children, &top_to_band, id_to_node, true);
}

struct MountedRowSegment {
    row_index: usize,
    children: Vec<SiblingSegment>,
    logical_len: usize,
    /// 本行在父级行带中占用的逻辑槽数：至少为 1，使零元素行与离屏未挂载行保持窗口不变的 `:nth-child`。
    slot_len: usize,
}

enum SiblingSegment {
    Static(CascadeNodeId),
    Band {
        top: CascadeNodeId,
        bottom: CascadeNodeId,
        rows: Vec<MountedRowSegment>,
        total_rows: usize,
        uniform_slot: Option<usize>,
        logical_total: usize,
    },
}

impl SiblingSegment {
    fn logical_len(&self) -> usize {
        match self {
            Self::Static(_) => 1,
            Self::Band { logical_total, .. } => *logical_total,
        }
    }
}

fn next_of_type_index(
    tree: &ElementTree,
    nid: CascadeNodeId,
    seen_gap: bool,
    counts: &mut HashMap<String, usize>,
) -> Option<usize> {
    if seen_gap {
        return None;
    }
    let tag = tree
        .node(nid)
        .map(|f| f.tag.to_ascii_lowercase())
        .unwrap_or_default();
    let entry = counts.entry(tag).or_insert(0);
    *entry += 1;
    Some(*entry)
}

fn resolve_mounted_rows(
    snapshot: &PresentationSnapshot,
    band_idx: usize,
    band: SnapshotRowBand,
    mounted_len: usize,
) -> Vec<SnapshotMountedRow> {
    match snapshot.row_band_mounted_rows(band_idx) {
        Some(rows)
            if rows.len() == band.mounted_rows()
                && rows.iter().map(|r| r.element_count()).sum::<usize>() == mounted_len
                && rows.windows(2).all(|w| w[0].row_index() < w[1].row_index())
                && rows
                    .last()
                    .is_none_or(|r| r.row_index() < band.total_rows()) =>
        {
            rows.to_vec()
        }
        _ => {
            if band.mounted_rows() > 0
                && mounted_len > 0
                && mounted_len.is_multiple_of(band.mounted_rows())
            {
                let stride = mounted_len / band.mounted_rows();
                (0..band.mounted_rows())
                    .map(|k| SnapshotMountedRow::new(band.first_row().saturating_add(k), stride))
                    .collect()
            } else {
                (0..mounted_len)
                    .map(|k| SnapshotMountedRow::new(band.first_row().saturating_add(k), 1))
                    .collect()
            }
        }
    }
}

/// 递归解析同父子序列中的静态节点与（可能直接嵌套的）窗口化 `For` 行带。
///
/// 每次递归至少剥离外层行带的 `top`/`bottom` 两个 spacer，切片长度严格递减。
fn parse_sibling_segments(
    snapshot: &PresentationSnapshot,
    children: &[CascadeNodeId],
    top_to_band: &HashMap<CascadeNodeId, (usize, SnapshotRowBand)>,
    id_to_node: &HashMap<NodeId, CascadeNodeId>,
) -> Vec<SiblingSegment> {
    let mut segments = Vec::new();
    let mut i = 0usize;
    while i < children.len() {
        let cid = children[i];
        if let Some(&(band_idx, band)) = top_to_band.get(&cid)
            && let Some(&bot_nid) = id_to_node.get(&band.bottom())
            && let Some(rel_end) = children[i + 1..].iter().position(|&n| n == bot_nid)
        {
            let bot_idx = i + 1 + rel_end;
            let mounted = &children[i + 1..bot_idx];
            let mounted_rows = resolve_mounted_rows(snapshot, band_idx, band, mounted.len());
            let mut rows = Vec::with_capacity(mounted_rows.len());
            let mut cursor = 0usize;
            for row in &mounted_rows {
                let count = row.element_count();
                let row_slice = &mounted[cursor..cursor + count];
                let row_children =
                    parse_sibling_segments(snapshot, row_slice, top_to_band, id_to_node);
                let logical_len: usize = row_children.iter().map(SiblingSegment::logical_len).sum();
                let slot_len = logical_len.max(1);
                rows.push(MountedRowSegment {
                    row_index: row.row_index(),
                    children: row_children,
                    logical_len,
                    slot_len,
                });
                cursor += count;
            }
            let uniform_slot = rows
                .first()
                .map(|r| r.slot_len)
                .filter(|&s| rows.iter().all(|r| r.slot_len == s));
            let total_rows = band
                .total_rows()
                .max(rows.last().map_or(0, |r| r.row_index.saturating_add(1)));
            let logical_total = if let Some(s) = uniform_slot {
                total_rows.saturating_mul(s)
            } else {
                let unmounted_slots = total_rows.saturating_sub(rows.len());
                let mounted_slots: usize = rows.iter().map(|r| r.slot_len).sum();
                mounted_slots.saturating_add(unmounted_slots)
            };
            segments.push(SiblingSegment::Band {
                top: cid,
                bottom: bot_nid,
                rows,
                total_rows,
                uniform_slot,
                logical_total,
            });
            i = bot_idx + 1;
            continue;
        }
        segments.push(SiblingSegment::Static(cid));
        i += 1;
    }
    segments
}

/// 第一遍：递归标记全部层级行带的合成 spacer，并返回本层的逻辑总长度。
fn mark_spacers_and_total(
    tree: &mut ElementTree,
    segments: &[SiblingSegment],
    in_topology: bool,
) -> usize {
    let mut total = 0usize;
    for seg in segments {
        match seg {
            SiblingSegment::Static(_) => total += 1,
            SiblingSegment::Band {
                top,
                bottom,
                rows,
                logical_total,
                ..
            } => {
                if in_topology {
                    tree.set_synthetic_spacer_in_topology(*top);
                    tree.set_synthetic_spacer_in_topology(*bottom);
                } else {
                    tree.set_synthetic_spacer(*top);
                    tree.set_synthetic_spacer(*bottom);
                }
                for row in rows {
                    let _ = mark_spacers_and_total(tree, &row.children, in_topology);
                }
                total += *logical_total;
            }
        }
    }
    total
}

struct ForwardWalkState {
    pending_break: bool,
    seen_gap_before: bool,
    tag_from_start: HashMap<String, usize>,
    entries: Vec<(CascadeNodeId, usize, Option<usize>)>,
}

/// 第二遍（正向）：在每一处未挂载/幽灵行断档与零元素槽位后截断兄弟链，计算精确 `index_1based` 与 `of_type_from_start`。
fn walk_forward(
    tree: &mut ElementTree,
    segments: &[SiblingSegment],
    base_pos_0based: usize,
    state: &mut ForwardWalkState,
    in_topology: bool,
) {
    let mut pos_0based = base_pos_0based;
    for seg in segments {
        match seg {
            SiblingSegment::Static(nid) => {
                if state.pending_break {
                    if in_topology {
                        tree.break_sibling_chain_before_in_topology(*nid);
                    } else {
                        tree.break_sibling_chain_before(*nid);
                    }
                    state.pending_break = false;
                }
                pos_0based += 1;
                let of_type_from_start = next_of_type_index(
                    tree,
                    *nid,
                    state.seen_gap_before,
                    &mut state.tag_from_start,
                );
                state.entries.push((*nid, pos_0based, of_type_from_start));
            }
            SiblingSegment::Band {
                rows,
                total_rows,
                uniform_slot,
                logical_total,
                ..
            } => {
                if rows.is_empty() {
                    if *total_rows > 0 {
                        state.pending_break = true;
                        state.seen_gap_before = true;
                    }
                } else {
                    let mut slots_before = 0usize;
                    for (row_pos, row) in rows.iter().enumerate() {
                        let gap_before_row = if row_pos == 0 {
                            row.row_index > 0
                        } else {
                            row.row_index != rows[row_pos - 1].row_index.saturating_add(1)
                        };
                        if gap_before_row {
                            state.pending_break = true;
                            state.seen_gap_before = true;
                        }
                        let row_offset = if let Some(s) = uniform_slot {
                            row.row_index.saturating_mul(*s)
                        } else {
                            row.row_index
                                .saturating_sub(row_pos)
                                .saturating_add(slots_before)
                        };
                        if row.logical_len == 0 {
                            state.pending_break = true;
                        }
                        walk_forward(
                            tree,
                            &row.children,
                            pos_0based + row_offset,
                            state,
                            in_topology,
                        );
                        slots_before += row.slot_len;
                    }
                    if rows
                        .last()
                        .is_some_and(|last| last.row_index.saturating_add(1) < *total_rows)
                    {
                        state.pending_break = true;
                        state.seen_gap_before = true;
                    }
                }
                pos_0based += *logical_total;
            }
        }
    }
}

struct BackwardWalkState {
    seen_gap_after: bool,
    tag_from_end: HashMap<String, usize>,
    from_end_rev: Vec<Option<usize>>,
}

/// 第三遍（反向）：对称计算 `of_type_from_end`，跨任意尾/中/首未挂载或跳过行断档后置 `None`。
fn walk_backward(tree: &ElementTree, segments: &[SiblingSegment], state: &mut BackwardWalkState) {
    for seg in segments.iter().rev() {
        match seg {
            SiblingSegment::Static(nid) => {
                state.from_end_rev.push(next_of_type_index(
                    tree,
                    *nid,
                    state.seen_gap_after,
                    &mut state.tag_from_end,
                ));
            }
            SiblingSegment::Band {
                rows, total_rows, ..
            } => {
                if rows.is_empty() {
                    if *total_rows > 0 {
                        state.seen_gap_after = true;
                    }
                } else {
                    if rows
                        .last()
                        .is_some_and(|last| last.row_index.saturating_add(1) < *total_rows)
                    {
                        state.seen_gap_after = true;
                    }
                    for (row_pos, row) in rows.iter().enumerate().rev() {
                        if row_pos + 1 < rows.len()
                            && rows[row_pos + 1].row_index != row.row_index.saturating_add(1)
                        {
                            state.seen_gap_after = true;
                        }
                        walk_backward(tree, &row.children, state);
                    }
                    if rows.first().is_some_and(|first| first.row_index > 0) {
                        state.seen_gap_after = true;
                    }
                }
            }
        }
    }
}

fn apply_bands_in_sibling_list(
    tree: &mut ElementTree,
    snapshot: &PresentationSnapshot,
    children: &[CascadeNodeId],
    top_to_band: &HashMap<CascadeNodeId, (usize, SnapshotRowBand)>,
    id_to_node: &HashMap<NodeId, CascadeNodeId>,
    in_topology: bool,
) {
    let segments = parse_sibling_segments(snapshot, children, top_to_band, id_to_node);
    let total_logical = mark_spacers_and_total(tree, &segments, in_topology);

    let mut forward = ForwardWalkState {
        pending_break: false,
        seen_gap_before: false,
        tag_from_start: HashMap::new(),
        entries: Vec::new(),
    };
    walk_forward(tree, &segments, 0, &mut forward, in_topology);

    let mut backward = BackwardWalkState {
        seen_gap_after: false,
        tag_from_end: HashMap::new(),
        from_end_rev: Vec::with_capacity(forward.entries.len()),
    };
    walk_backward(tree, &segments, &mut backward);

    debug_assert_eq!(forward.entries.len(), backward.from_end_rev.len());
    for ((nid, index_1based, of_type_from_start), of_type_from_end) in forward
        .entries
        .into_iter()
        .zip(backward.from_end_rev.into_iter().rev())
    {
        tree.set_logical_sibling_position(
            nid,
            LogicalSiblingPosition {
                index_1based,
                total: total_logical,
                of_type_from_start,
                of_type_from_end,
            },
        );
    }
}
