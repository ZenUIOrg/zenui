//! 辅助功能树的结构语义派生：表格行列、表头与树层级。
//!
//! 只读取已提交的树形状与行带元数据，不保存第二份业务状态；结果写回
//! 同一批 [`AccessibleNode`]，UIA provider 只读取派生后的字段。

use std::collections::HashMap;

use zenui_presentation::{NodeId, PresentationSnapshot, SnapshotElement, SnapshotNode};
use zenui_style::vocabulary::Role;

use super::{AccessibleNode, GridInfo, GridItemInfo, TableInfo, TableItemInfo};

/// 一个行带在父节点子序列中的位置与声明的逻辑范围。
///
/// `from_row` 是顶端 spacer 之前同一父节点下已有的 `row` 子元素数：同一
/// 父节点可以挂多个窗口化 `For`，每个行带只在各自的起始位置生效。
#[derive(Clone, Copy)]
pub(super) struct BandSpan {
    from_row: usize,
    first_row: usize,
    total_rows: usize,
}

/// 行带按父节点归档：父节点下的已挂载行使用行带的起始行与总行数。
///
/// 顶端的 spacer 本身不进入辅助功能树；父节点、子序列与行来自同一份已
/// 提交快照。
pub(super) fn band_parents(snapshot: &PresentationSnapshot) -> HashMap<NodeId, Vec<BandSpan>> {
    fn collect(
        element: &SnapshotElement,
        bands: &HashMap<NodeId, (usize, usize)>,
        parents: &mut HashMap<NodeId, Vec<BandSpan>>,
    ) {
        let mut row_children = 0;
        for child in element.children() {
            let SnapshotNode::Element(child) = child else {
                continue;
            };
            if let Some((first_row, total_rows)) = bands.get(&child.id()) {
                parents.entry(element.id()).or_default().push(BandSpan {
                    from_row: row_children,
                    first_row: *first_row,
                    total_rows: *total_rows,
                });
            }
            if child.semantics().role() == Some(Role::Row) {
                row_children += 1;
            }
            collect(child, bands, parents);
        }
    }

    let bands: HashMap<NodeId, (usize, usize)> = snapshot
        .row_bands()
        .iter()
        .map(|band| (band.top(), (band.first_row(), band.total_rows())))
        .collect();
    let mut parents: HashMap<NodeId, Vec<BandSpan>> = HashMap::new();
    for root in snapshot.roots() {
        if let SnapshotNode::Element(element) = root {
            collect(element, &bands, &mut parents);
        }
    }
    for spans in parents.values_mut() {
        crate::sort_util::sort_by_u64_key(spans, |span| span.from_row as u64);
    }
    parents
}

/// 从已提交的树形状派生结构语义；不读取第二份业务状态。
pub(super) fn derive_structure(
    nodes: &mut [AccessibleNode],
    bands: &HashMap<NodeId, Vec<BandSpan>>,
) {
    derive_tree_levels(nodes);
    derive_set_positions(nodes);
    derive_tables(nodes, bands);
    derive_radio_groups(nodes);
}

/// 单选组容器派生：当 `RadioGroup` 的 `Radio` 成员被布局 `<view>` 包裹时，
/// 仍由 `RadioGroup` 拥有 UIA `Selection`，中间纯布局包装器让位而不误成为选择容器。
fn derive_radio_groups(nodes: &mut [AccessibleNode]) {
    fn is_semantic_selection_container(role: Option<Role>) -> bool {
        matches!(
            role,
            Some(
                Role::RadioGroup
                    | Role::Table
                    | Role::Grid
                    | Role::Listbox
                    | Role::List
                    | Role::TabList
                    | Role::Tree
            )
        )
    }

    fn scan_radios(
        nodes: &[AccessibleNode],
        current: usize,
        radios: &mut Vec<usize>,
        wrappers: &mut Vec<usize>,
    ) {
        for &child in &nodes[current].children {
            let role = nodes[child].role;
            if is_semantic_selection_container(role) {
                continue;
            }
            if role == Some(Role::Radio) && nodes[child].selected.is_some() {
                radios.push(child);
                continue;
            }
            let before = radios.len();
            scan_radios(nodes, child, radios, wrappers);
            if radios.len() > before {
                wrappers.push(child);
            }
        }
    }

    let groups: Vec<usize> = (1..nodes.len())
        .filter(|&index| nodes[index].role == Some(Role::RadioGroup))
        .collect();
    if groups.is_empty() {
        return;
    }
    let mut overrides: Vec<Option<bool>> = vec![None; nodes.len()];
    for group in groups {
        let mut radios = Vec::new();
        let mut wrappers = Vec::new();
        scan_radios(nodes, group, &mut radios, &mut wrappers);
        if radios.is_empty() {
            continue;
        }
        overrides[group] = Some(true);
        for wrapper in wrappers {
            let has_other_selected = nodes[wrapper]
                .children
                .iter()
                .any(|&child| nodes[child].selected.is_some() && !radios.contains(&child));
            if !has_other_selected {
                overrides[wrapper] = Some(false);
            }
        }
    }
    for (node, ov) in nodes.iter_mut().zip(overrides) {
        if let Some(container) = ov {
            node.selection_container = container;
        }
    }
}

/// 树项层级：显式 `level` 优先，否则按树项祖先数派生一基层级。
fn derive_tree_levels(nodes: &mut [AccessibleNode]) {
    let levels: Vec<Option<u8>> = (0..nodes.len())
        .map(|index| {
            let node = &nodes[index];
            if node.role != Some(Role::TreeItem) {
                return node.level;
            }
            if node.level.is_some() {
                return node.level;
            }
            let mut depth = 0u16;
            let mut parent = node.parent;
            while let Some(parent_index) = parent {
                if nodes[parent_index].role == Some(Role::TreeItem) {
                    depth = depth.saturating_add(1);
                }
                parent = nodes[parent_index].parent;
            }
            Some(u8::try_from(depth.saturating_add(1)).unwrap_or(u8::MAX))
        })
        .collect();
    for (node, level) in nodes.iter_mut().zip(levels) {
        node.level = level;
    }
}

/// 列表项与树项在同类直接兄弟中的一基位置与集合大小。
fn derive_set_positions(nodes: &mut [AccessibleNode]) {
    let mut positions = vec![None; nodes.len()];
    let mut sizes = vec![None; nodes.len()];
    for parent in 0..nodes.len() {
        let mut tree_items = Vec::new();
        let mut list_items = Vec::new();
        for child in &nodes[parent].children {
            match nodes[*child].role {
                Some(Role::TreeItem) => tree_items.push(*child),
                Some(Role::ListItem | Role::Option) => list_items.push(*child),
                _ => {}
            }
        }
        for siblings in [tree_items, list_items] {
            let size = i32::try_from(siblings.len()).ok();
            for (position, child) in siblings.into_iter().enumerate() {
                positions[child] = i32::try_from(position.saturating_add(1)).ok();
                sizes[child] = size;
            }
        }
    }
    for (index, node) in nodes.iter_mut().enumerate() {
        if node.position_in_set.is_none() {
            node.position_in_set = positions[index];
        }
        if node.size_of_set.is_none() {
            node.size_of_set = sizes[index];
        }
    }
}

/// 一次表格扫描的中间结果。
struct RowScan<'a> {
    bands: &'a HashMap<NodeId, Vec<BandSpan>>,
    /// 已挂载行及其逻辑行号，按前序。
    rows: Vec<(usize, i32)>,
    /// 行带声明的逻辑总行数；没有行带时为 0。
    band_total: usize,
}

/// 按前序收集表格的行，并把行带起点之后的已挂载行映射到逻辑行号。
///
/// 行带按父节点归档：同一父节点可以挂多个行带，行带在它的 `from_row`
/// 处生效。进入父节点时先记下表格已收集的行数；每个行带的逻辑起点是
/// “之前已收集的行 + 父节点内本行带之前的行 + 声明的起始行”，因此静态
/// 表头行与前面其它行带的已挂载行都计入基准。嵌套表格是独立容器，不参与
/// 外层扫描。
fn scan_table_rows(nodes: &[AccessibleNode], parent: usize, scan: &mut RowScan<'_>) {
    let spans = nodes[parent]
        .node_id
        .and_then(|id| scan.bands.get(&id))
        .map(Vec::as_slice)
        .unwrap_or_default();
    let rows_at_entry = scan.rows.len();
    let mut local_rows = 0usize;
    let mut next_span = 0usize;
    let mut band: Option<(i32, i32)> = None;

    let activate_bands = |local_rows: usize,
                          next_span: &mut usize,
                          band: &mut Option<(i32, i32)>,
                          band_total: &mut usize| {
        while let Some(span) = spans
            .get(*next_span)
            .filter(|span| span.from_row <= local_rows)
        {
            let base = rows_at_entry
                .saturating_add(local_rows)
                .saturating_add(span.first_row);
            *band = Some((i32::try_from(base).unwrap_or(i32::MAX), 0));
            *band_total = (*band_total).max(
                rows_at_entry
                    .saturating_add(local_rows)
                    .saturating_add(span.total_rows),
            );
            *next_span += 1;
        }
    };

    for child in &nodes[parent].children {
        let node = &nodes[*child];
        if matches!(node.role, Some(Role::Table | Role::Grid)) {
            continue;
        }
        if node.role == Some(Role::Row) {
            activate_bands(local_rows, &mut next_span, &mut band, &mut scan.band_total);
            local_rows += 1;
            let logical = match band.as_mut() {
                Some((base, offset)) => {
                    let logical = base.saturating_add(*offset);
                    *offset = offset.saturating_add(1);
                    logical
                }
                None => i32::try_from(scan.rows.len()).unwrap_or(i32::MAX),
            };
            scan.rows.push((*child, logical));
            // 行是表格结构的叶子；单元格里的嵌套表格由它自己的扫描处理。
            continue;
        }
        scan_table_rows(nodes, *child, scan);
    }
    // 空行带（没有挂载行）仍贡献声明的总行数。
    activate_bands(local_rows, &mut next_span, &mut band, &mut scan.band_total);
}

/// 单元格角色是表格结构的一部分；行头与列头同时是单元格。
fn is_cell_role(role: Option<Role>) -> bool {
    matches!(
        role,
        Some(Role::Cell | Role::GridCell | Role::RowHeader | Role::ColumnHeader)
    )
}

/// 表格/网格容器派生 Grid/Table 结构，单元格派生 GridItem/TableItem 位置。
fn derive_tables(nodes: &mut [AccessibleNode], bands: &HashMap<NodeId, Vec<BandSpan>>) {
    let tables: Vec<usize> = (1..nodes.len())
        .filter(|index| matches!(nodes[*index].role, Some(Role::Table | Role::Grid)))
        .collect();
    let mut grids = vec![None; nodes.len()];
    let mut grid_items = vec![None; nodes.len()];
    let mut table_infos = vec![None; nodes.len()];
    let mut table_items = vec![None; nodes.len()];
    let mut positions = vec![None; nodes.len()];
    let mut sizes = vec![None; nodes.len()];
    // 带 `selected` 单元格的网格把选择项放在行下面；若只按直接子节点派生，
    // 行会成为选择容器，UIA Selection pattern 会在行与单元格之间错一层。
    // 此时行让位、由表格承担容器。按行选择的表格不受影响：直接拥有已选行
    // 的普通容器（例如表格正文内容视图）仍是 Selection 容器。
    let mut selection_overrides: Vec<Option<bool>> = vec![None; nodes.len()];

    for table_index in tables {
        let Some(table_id) = nodes[table_index].node_id else {
            continue;
        };
        let mut scan = RowScan {
            bands,
            rows: Vec::new(),
            band_total: 0,
        };
        scan_table_rows(nodes, table_index, &mut scan);

        // (单元格下标, 行, 列)；没有行的表格把直接单元格当作第 0 行。
        // 单元格可以声明 `column-index`：窗口化列只挂载一部分列时，声明的
        // 逻辑列号保持 UIA 列位置与视觉顺序一致；未声明的单元格继续按已
        // 挂载顺序计数。
        let mut cells: Vec<(usize, i32, i32)> = Vec::new();
        for (row_index, logical) in &scan.rows {
            let mut column = 0i32;
            for child in &nodes[*row_index].children {
                if !is_cell_role(nodes[*child].role) {
                    continue;
                }
                let index = nodes[*child]
                    .column_index
                    .and_then(|index| i32::try_from(index).ok())
                    .unwrap_or(column);
                cells.push((*child, *logical, index));
                column = index.saturating_add(1);
            }
        }
        if scan.rows.is_empty() {
            let mut column = 0i32;
            for child in &nodes[table_index].children {
                if !is_cell_role(nodes[*child].role) {
                    continue;
                }
                let index = nodes[*child]
                    .column_index
                    .and_then(|index| i32::try_from(index).ok())
                    .unwrap_or(column);
                cells.push((*child, 0, index));
                column = index.saturating_add(1);
            }
        }
        let implicit_row = scan.rows.is_empty() && !cells.is_empty();
        let has_selected_cells = cells
            .iter()
            .any(|(index, _, _)| nodes[*index].selected.is_some());
        if has_selected_cells {
            for (row_index, _) in &scan.rows {
                selection_overrides[*row_index] = Some(false);
            }
            selection_overrides[table_index] = Some(true);
        }

        // 一基位置用于行；单元格位置由 GridItem 的行列表达。直接单元格
        // 构成的隐式行同样计入 RowCount。
        let row_count = scan
            .band_total
            .max(scan.rows.len())
            .max(usize::from(implicit_row));
        let row_count_i32 = i32::try_from(row_count).unwrap_or(i32::MAX);
        for (row_index, logical) in &scan.rows {
            positions[*row_index] = logical.checked_add(1);
            sizes[*row_index] = Some(row_count_i32);
        }

        // 容器声明的 `column-count` 覆盖已挂载单元格的最大列号：列窗口化
        // 只挂载部分列时，Grid/Table 的列数仍是整张表的逻辑列数。
        let declared_columns = nodes[table_index]
            .column_count
            .and_then(|count| i32::try_from(count).ok())
            .unwrap_or(0);
        let column_count = cells
            .iter()
            .map(|(_, _, column)| column.saturating_add(1))
            .max()
            .unwrap_or(0)
            .max(declared_columns);
        let mut row_headers: Vec<NodeId> = Vec::new();
        let mut column_headers: Vec<NodeId> = Vec::new();
        let mut row_headers_by_row: HashMap<i32, Vec<NodeId>> = HashMap::new();
        let mut column_headers_by_col: HashMap<i32, Vec<NodeId>> = HashMap::new();
        for &(index, row, column) in &cells {
            let Some(node_id) = nodes[index].node_id else {
                continue;
            };
            match nodes[index].role {
                Some(Role::RowHeader) => {
                    row_headers.push(node_id);
                    row_headers_by_row.entry(row).or_default().push(node_id);
                }
                Some(Role::ColumnHeader) => {
                    column_headers.push(node_id);
                    column_headers_by_col
                        .entry(column)
                        .or_default()
                        .push(node_id);
                }
                _ => {}
            }
        }

        for &(index, row, column) in &cells {
            let row_headers_in_row = row_headers_by_row.get(&row).cloned().unwrap_or_default();
            let column_headers_in_column = column_headers_by_col
                .get(&column)
                .cloned()
                .unwrap_or_default();
            grid_items[index] = Some(GridItemInfo::new(row, column, table_id));
            table_items[index] = Some(TableItemInfo::new(
                row,
                column,
                row_headers_in_row,
                column_headers_in_column,
                table_id,
            ));
        }

        grids[table_index] = Some(GridInfo::new(row_count_i32, column_count));
        table_infos[table_index] = Some(TableInfo::new(
            row_count_i32,
            column_count,
            row_headers,
            column_headers,
        ));
    }

    for (index, node) in nodes.iter_mut().enumerate() {
        node.grid = grids[index];
        node.grid_item = grid_items[index];
        node.table = table_infos[index].take();
        node.table_item = table_items[index].take();
        if let Some(container) = selection_overrides[index] {
            node.selection_container = container;
        }
        node.position_in_set = positions[index].or(node.position_in_set);
        node.size_of_set = sizes[index].or(node.size_of_set);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use zenui_presentation::{NodeId, NodeRef, SnapshotActions};
    use zenui_style::vocabulary::Role;

    use crate::Rect;
    use crate::accessibility::{AccessibleNode, ControlType, role_control_type};

    use super::{BandSpan, derive_structure};

    /// 结构派生测试用的最小树：只关心角色、层级、行带与父子关系。
    #[derive(Clone)]
    struct StructureSpec {
        role: Option<Role>,
        level: Option<u8>,
        selected: Option<bool>,
        bands: Vec<(usize, usize, usize)>,
        children: Vec<StructureSpec>,
    }

    impl StructureSpec {
        fn role(role: Role) -> Self {
            Self {
                role: Some(role),
                level: None,
                selected: None,
                bands: Vec::new(),
                children: Vec::new(),
            }
        }

        fn plain() -> Self {
            Self {
                role: None,
                level: None,
                selected: None,
                bands: Vec::new(),
                children: Vec::new(),
            }
        }

        fn level(mut self, level: u8) -> Self {
            self.level = Some(level);
            self
        }

        fn selected(mut self, selected: bool) -> Self {
            self.selected = Some(selected);
            self
        }

        fn band(mut self, first_row: usize, total_rows: usize) -> Self {
            self.bands.push((0, first_row, total_rows));
            self
        }

        fn band_at(mut self, from_row: usize, first_row: usize, total_rows: usize) -> Self {
            self.bands.push((from_row, first_row, total_rows));
            self
        }

        fn child(mut self, child: Self) -> Self {
            self.children.push(child);
            self
        }
    }

    fn structure_node(
        id: Option<NodeId>,
        role: Option<Role>,
        level: Option<u8>,
        selected: Option<bool>,
    ) -> AccessibleNode {
        AccessibleNode {
            node_id: id,
            control_type: role.map_or(ControlType::Custom, role_control_type),
            role,
            modal: None,
            live: None,
            live_text: String::new(),
            tag: "test",
            name: String::new(),
            automation_id: String::new(),
            enabled: true,
            aria_disabled: false,
            focusable: false,
            focused: false,
            active_descendant: None,
            offscreen: false,
            toggle_state: None,
            indeterminate: None,
            selected,
            expanded: None,
            multi_selectable: None,
            access_key: None,
            required: false,
            invalid: None,
            help_text: None,
            value_text: None,
            has_popup: None,
            current: None,
            range: None,
            selection_container: false,
            level,
            position_in_set: None,
            size_of_set: None,
            orientation: None,
            sort_direction: None,
            column_index: None,
            column_count: None,
            grid: None,
            grid_item: None,
            table: None,
            table_item: None,
            actions: SnapshotActions::default(),
            value: None,
            composing: false,
            password: false,
            read_only: false,
            text: None,
            scroll: None,
            rect: Rect::new(0.0, 0.0, 10.0, 10.0),
            parent: None,
            children: Vec::new(),
        }
    }

    /// 把结构规格展开成带 Node ID 的节点表；行带按规格里的 `band` 收集。
    fn structure_nodes(
        roots: &[StructureSpec],
    ) -> (Vec<AccessibleNode>, HashMap<NodeId, Vec<BandSpan>>) {
        fn push(
            nodes: &mut Vec<AccessibleNode>,
            bands: &mut HashMap<NodeId, Vec<BandSpan>>,
            spec: &StructureSpec,
            parent: usize,
            slot: &mut u32,
        ) {
            let id = NodeId::mint(1, NodeRef::new(*slot, 1).expect("structure node"));
            *slot += 1;
            let index = nodes.len();
            nodes.push(structure_node(
                Some(id),
                spec.role,
                spec.level,
                spec.selected,
            ));
            nodes[index].parent = Some(parent);
            nodes[parent].children.push(index);
            for (from_row, first_row, total_rows) in &spec.bands {
                bands.entry(id).or_default().push(BandSpan {
                    from_row: *from_row,
                    first_row: *first_row,
                    total_rows: *total_rows,
                });
            }
            for child in &spec.children {
                push(nodes, bands, child, index, slot);
            }
        }

        let mut nodes = vec![structure_node(None, None, None, None)];
        let mut bands = HashMap::new();
        let mut slot = 1;
        for root in roots {
            push(&mut nodes, &mut bands, root, 0, &mut slot);
        }
        (nodes, bands)
    }

    #[test]
    fn table_rows_cells_and_headers_derive_grid_and_table_items() {
        let table = StructureSpec::role(Role::Table)
            .child(
                StructureSpec::role(Role::Row)
                    .child(StructureSpec::role(Role::ColumnHeader))
                    .child(StructureSpec::role(Role::ColumnHeader)),
            )
            .child(
                StructureSpec::role(Role::Row)
                    .child(StructureSpec::role(Role::RowHeader))
                    .child(StructureSpec::role(Role::Cell)),
            )
            .child(
                StructureSpec::role(Role::Row)
                    .child(StructureSpec::role(Role::RowHeader))
                    .child(StructureSpec::role(Role::Cell)),
            );
        let (mut nodes, bands) = structure_nodes(&[table]);
        derive_structure(&mut nodes, &bands);

        let grid = nodes[1].grid().expect("a table exposes Grid");
        assert_eq!(grid.row_count(), 3);
        assert_eq!(grid.column_count(), 2);
        let info = nodes[1].table().expect("a table exposes Table");
        assert_eq!(info.row_headers().len(), 2);
        assert_eq!(info.column_headers().len(), 2);

        let cell = &nodes[7];
        let item = cell.grid_item().expect("a cell is a GridItem");
        assert_eq!((item.row(), item.column()), (1, 1));
        assert_eq!(item.grid(), nodes[1].node_id().expect("table id"));
        let table_item = cell.table_item().expect("a cell is a TableItem");
        assert_eq!(
            table_item.row_headers(),
            &[nodes[6].node_id().expect("row header")]
        );
        assert_eq!(
            table_item.column_headers(),
            &[nodes[4].node_id().expect("column header")]
        );
        assert_eq!(nodes[5].position_in_set(), Some(2));
        assert_eq!(nodes[5].size_of_set(), Some(3));

        // 列头单元格本身也是 GridItem，并把自己列为所属列的列头。
        let header = nodes[3].grid_item().expect("header grid item");
        assert_eq!((header.row(), header.column()), (0, 0));
        assert!(
            nodes[3]
                .table_item()
                .expect("header table item")
                .column_headers()
                .contains(&nodes[3].node_id().expect("header id"))
        );
    }

    #[test]
    fn nested_tables_keep_their_own_row_and_column_scope() {
        let inner = StructureSpec::role(Role::Table)
            .child(StructureSpec::role(Role::Row).child(StructureSpec::role(Role::Cell)));
        let outer = StructureSpec::role(Role::Table).child(
            StructureSpec::role(Role::Row).child(StructureSpec::role(Role::Cell).child(inner)),
        );
        let (mut nodes, bands) = structure_nodes(&[outer]);
        derive_structure(&mut nodes, &bands);

        assert_eq!(nodes[1].grid().expect("outer grid").row_count(), 1);
        assert_eq!(nodes[4].grid().expect("inner grid").row_count(), 1);
        let outer_cell = nodes[3].grid_item().expect("outer cell item");
        assert_eq!(outer_cell.grid(), nodes[1].node_id().expect("outer id"));
        let inner_cell = nodes[6].grid_item().expect("inner cell item");
        assert_eq!(inner_cell.grid(), nodes[4].node_id().expect("inner id"));
        assert_eq!(
            nodes[1].grid().expect("outer grid").column_count(),
            1,
            "the nested table does not widen the outer grid"
        );
    }

    #[test]
    fn direct_cells_form_one_implicit_row() {
        let table = StructureSpec::role(Role::Table)
            .child(StructureSpec::role(Role::Cell))
            .child(StructureSpec::role(Role::ColumnHeader));
        let (mut nodes, bands) = structure_nodes(&[table]);
        derive_structure(&mut nodes, &bands);

        let grid = nodes[1].grid().expect("a direct-cell table exposes Grid");
        assert_eq!(grid.row_count(), 1);
        assert_eq!(grid.column_count(), 2);
        assert_eq!(nodes[2].grid_item().expect("cell position").row(), 0);
        assert_eq!(nodes[2].grid_item().expect("cell position").column(), 0);
        assert_eq!(nodes[3].grid_item().expect("header position").column(), 1);
    }

    #[test]
    fn cells_outside_a_table_do_not_expose_item_positions() {
        let plain = StructureSpec::role(Role::Row).child(StructureSpec::role(Role::Cell));
        let (mut nodes, bands) = structure_nodes(&[plain]);
        derive_structure(&mut nodes, &bands);
        assert!(nodes[2].grid_item().is_none());
        assert!(nodes[2].table_item().is_none());
        assert!(nodes[2].position_in_set().is_none());
    }

    #[test]
    fn tree_items_derive_levels_and_sibling_sets() {
        let tree = StructureSpec::role(Role::Tree)
            .child(
                StructureSpec::role(Role::TreeItem)
                    .child(StructureSpec::role(Role::TreeItem))
                    .child(StructureSpec::role(Role::TreeItem).level(4)),
            )
            .child(StructureSpec::role(Role::TreeItem));
        let (mut nodes, bands) = structure_nodes(&[tree]);
        derive_structure(&mut nodes, &bands);

        assert_eq!(nodes[2].level(), Some(1));
        assert_eq!(nodes[2].position_in_set(), Some(1));
        assert_eq!(nodes[2].size_of_set(), Some(2));
        assert_eq!(nodes[3].level(), Some(2));
        assert_eq!(nodes[3].position_in_set(), Some(1));
        assert_eq!(nodes[3].size_of_set(), Some(2));
        assert_eq!(
            nodes[4].level(),
            Some(4),
            "an explicit level wins over the structural depth"
        );
        assert_eq!(nodes[4].position_in_set(), Some(2));
        assert_eq!(nodes[5].level(), Some(1));
        assert_eq!(nodes[5].position_in_set(), Some(2));
        assert_eq!(nodes[5].size_of_set(), Some(2));
    }

    #[test]
    fn virtualized_rows_use_the_declared_first_row_and_total() {
        let table = StructureSpec::role(Role::Table)
            .child(StructureSpec::role(Role::Row).child(StructureSpec::role(Role::ColumnHeader)))
            .child(
                StructureSpec::plain()
                    .band(40, 1_000)
                    .child(
                        StructureSpec::role(Role::Row)
                            .child(StructureSpec::role(Role::RowHeader))
                            .child(StructureSpec::role(Role::Cell)),
                    )
                    .child(
                        StructureSpec::role(Role::Row)
                            .child(StructureSpec::role(Role::RowHeader))
                            .child(StructureSpec::role(Role::Cell)),
                    ),
            )
            .child(StructureSpec::plain());
        let (mut nodes, bands) = structure_nodes(&[table]);
        derive_structure(&mut nodes, &bands);

        let grid = nodes[1].grid().expect("a virtualized table exposes Grid");
        assert_eq!(
            grid.row_count(),
            1_001,
            "the static header row plus the declared data rows"
        );
        assert_eq!(grid.column_count(), 2);
        assert_eq!(
            nodes[3].grid_item().expect("header item").row(),
            0,
            "the header row keeps its physical row"
        );
        assert_eq!(
            nodes[7].grid_item().expect("first data cell").row(),
            41,
            "the first mounted data row is the band's declared first row"
        );
        assert_eq!(nodes[10].grid_item().expect("second data cell").row(), 42);
        assert_eq!(nodes[5].position_in_set(), Some(42));
        assert_eq!(nodes[8].position_in_set(), Some(43));
        assert_eq!(nodes[5].size_of_set(), Some(1_001));
    }

    #[test]
    fn a_table_with_selected_cells_is_a_selection_container() {
        let table = StructureSpec::role(Role::Table)
            .child(
                StructureSpec::role(Role::Row)
                    .child(StructureSpec::role(Role::ColumnHeader))
                    .child(StructureSpec::role(Role::Cell).selected(true)),
            )
            .child(
                StructureSpec::role(Role::Row)
                    .child(StructureSpec::role(Role::Cell).selected(false)),
            );
        let (mut nodes, bands) = structure_nodes(&[table]);
        derive_structure(&mut nodes, &bands);
        assert!(
            nodes[1].is_selection_container(),
            "the grid exposes Selection even though its cells sit under rows"
        );
        assert!(
            !nodes[2].is_selection_container() && !nodes[5].is_selection_container(),
            "table rows defer selection to the grid"
        );
        assert!(nodes[4].is_selection_item());
        assert!(nodes[6].is_selection_item());

        let plain = StructureSpec::role(Role::Table)
            .child(StructureSpec::role(Role::Row).child(StructureSpec::role(Role::Cell)));
        let (mut nodes, bands) = structure_nodes(&[plain]);
        derive_structure(&mut nodes, &bands);
        assert!(
            !nodes[1].is_selection_container(),
            "a table without selected cells does not claim Selection"
        );
    }

    #[test]
    fn a_row_selected_table_does_not_override_selection_ownership() {
        let table =
            StructureSpec::role(Role::Table).child(StructureSpec::role(Role::Row).selected(true));
        let (mut nodes, bands) = structure_nodes(&[table]);
        derive_structure(&mut nodes, &bands);
        assert!(
            !nodes[1].is_selection_container(),
            "row selection keeps the table's structural default"
        );
        assert!(nodes[2].is_selection_item());
    }

    #[test]
    fn a_radio_group_with_layout_wrapped_radios_stays_the_sole_selection_container() {
        let rg = StructureSpec::role(Role::RadioGroup)
            .child(StructureSpec {
                role: None,
                level: None,
                selected: None,
                bands: Vec::new(),
                children: vec![StructureSpec::role(Role::Radio).selected(true)],
            })
            .child(StructureSpec {
                role: None,
                level: None,
                selected: None,
                bands: Vec::new(),
                children: vec![StructureSpec::role(Role::Radio).selected(false)],
            });
        let (mut nodes, bands) = structure_nodes(&[rg]);
        // 模拟 builder.rs 的直接子节点初筛：两个包裹 <view> 原本被标为 selection_container。
        nodes[2].selection_container = true;
        nodes[4].selection_container = true;
        derive_structure(&mut nodes, &bands);
        assert!(
            nodes[1].is_selection_container(),
            "RadioGroup must own Selection even when radios sit under layout views"
        );
        assert!(
            !nodes[2].is_selection_container() && !nodes[4].is_selection_container(),
            "intermediate layout wrappers must defer Selection ownership to RadioGroup"
        );
        assert!(nodes[3].is_selection_item());
        assert!(nodes[5].is_selection_item());
    }

    #[test]
    fn adjacent_row_bands_keep_their_own_offsets() {
        let table = StructureSpec::role(Role::Table)
            .child(StructureSpec::role(Role::Row).child(StructureSpec::role(Role::ColumnHeader)))
            .child(
                StructureSpec::plain()
                    .band_at(0, 10, 100)
                    .band_at(2, 50, 200)
                    .child(
                        StructureSpec::role(Role::Row).child(StructureSpec::role(Role::RowHeader)),
                    )
                    .child(
                        StructureSpec::role(Role::Row).child(StructureSpec::role(Role::RowHeader)),
                    )
                    .child(
                        StructureSpec::role(Role::Row).child(StructureSpec::role(Role::RowHeader)),
                    ),
            );
        let (mut nodes, bands) = structure_nodes(&[table]);
        derive_structure(&mut nodes, &bands);

        assert_eq!(
            nodes[6].grid_item().expect("first band cell").row(),
            11,
            "the first band starts at its declared first row after the header row"
        );
        assert_eq!(nodes[8].grid_item().expect("second row cell").row(), 12);
        assert_eq!(
            nodes[10].grid_item().expect("second band cell").row(),
            53,
            "a later band in the same parent uses its own declared first row"
        );
        assert_eq!(
            nodes[1].grid().expect("grid").row_count(),
            203,
            "the table keeps the largest declared extent"
        );
    }
}
