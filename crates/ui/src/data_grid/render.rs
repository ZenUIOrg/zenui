//! 数据网格的挂载计划：槽位式表头、窗口化正文行与单元格编辑器。
//!
//! 表头在正文滚动视口之外，因此始终可见；表头与正文行用同一份槽位布局，
//! 固定列与水平列窗口因此天然对齐。每个槽位是一个稳定元素：列顺序或窗口
//! 变化只更新槽位内容（列键、文本、宽度与角色），不重挂载单元格；行仍是
//! 窗口化 `For`，只挂载可见行。编辑器常驻于活动单元格的槽位，空闲时高度
//! 为零且透明，因此不可命中；进入编辑时由同一元素铺满单元格，所以进入
//! 编辑不需要等下一次提交才创建焦点目标。

use std::rc::Rc;
use std::sync::LazyLock;

use zenui_behavior::kernel::ChangeSource;
use zenui_runtime::{
    Field, Memo, MountError, MountPlan, MountResult, Read, RowField, RowView, element_ref, memo,
};
use zenui_style::token::ColorToken;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{
    Color, Length, Opacity, Property, StyleDeclaration, TextAlign, parse_class_literal,
};
use zenui_view::{
    BlurEvent, ClickEvent, FocusEvent, InlineStyle, InputEvent, KeyEvent, PlanNode, PointerEvent,
    StyleSlot, attr, for_each_windowed, keyed_attr, on_blur, on_change, on_click, on_focus,
    on_input, on_keydown, on_pointer_cancel, on_pointer_down, on_pointer_move, on_pointer_up,
    on_wheel, semantic_label, semantic_role, semantic_state, semantic_text, show, style_background,
    style_height, style_opacity, style_width, styled_element, styled_element_with_ref,
};

use crate::table::{AllTableRows, CELLS_FIELD, DISABLED_FIELD, TableRow};

use super::controller::GridInner;
use super::entry::DataGridSortDirection;

/// 整张网格：表头行 + 正文滚动视口。
pub(crate) fn plan(inner: &Rc<GridInner>) -> PlanNode {
    let header = header_row(inner);
    let body = body_view(inner);
    styled_element(
        "view",
        vec![
            semantic_role(Role::Table),
            semantic_label(inner.label.clone()),
            semantic_text(
                AttrKey::ColumnCount,
                Read::Static(inner.specs.len().to_string()),
            ),
        ],
        grid_styles(),
        Vec::new(),
        vec![header, body],
    )
}

fn slot_count(inner: &GridInner) -> usize {
    inner.slot_layout.get().slots.len()
}

/// 槽位分组：起始固定、水平窗口、结束固定。分组边界在挂载期固定。
fn slot_groups(inner: &GridInner) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
    let layout = inner.slot_layout.get();
    let start = layout.start_count;
    let middle_end = start + layout.middle_slots;
    let total = layout.slots.len();
    (
        (0..start).collect(),
        (start..middle_end).collect(),
        (middle_end..total).collect(),
    )
}

/// 固定组当前总宽度；随列宽信号更新。
fn group_width(inner: &Rc<GridInner>, slots: &[usize]) -> Memo<Length> {
    let layout = inner.slot_layout;
    let table = Rc::clone(inner);
    let slots = slots.to_vec();
    memo(move || {
        let layout = layout.get();
        let widths = table.widths.get();
        let total: f32 = slots
            .iter()
            .filter_map(|slot| layout.column_at(*slot))
            .map(|key| {
                table
                    .specs
                    .iter()
                    .find(|spec| spec.key == key)
                    .map_or(0.0, |spec| {
                        widths
                            .get(key)
                            .map_or(spec.width, |width| width.resolve(16.0))
                            .clamp(spec.min_width, spec.max_width)
                    })
            })
            .sum();
        Length::px(total)
    })
}

fn flow_spacer(width: Memo<Length>) -> PlanNode {
    styled_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        flow_spacer_styles(),
        vec![style_width(Read::from(width))],
        Vec::new(),
    )
}

fn pinned_overlay(
    inner: &Rc<GridInner>,
    start: bool,
    width: Memo<Length>,
    background: Read<Color>,
    cells: Vec<PlanNode>,
) -> PlanNode {
    let rtl = inner.direction().is_rtl();
    let classes = match (start, rtl) {
        (true, false) | (false, true) => pinned_left_styles(),
        (true, true) | (false, false) => pinned_right_styles(),
    };
    styled_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        classes,
        vec![style_width(Read::from(width)), style_background(background)],
        cells,
    )
}

fn header_row(inner: &Rc<GridInner>) -> PlanNode {
    let (start, middle, end) = slot_groups(inner);
    let start_width = group_width(inner, &start);
    let end_width = group_width(inner, &end);
    let start_cells = start.iter().map(|slot| header_cell(inner, *slot)).collect();
    let end_cells = end.iter().map(|slot| header_cell(inner, *slot)).collect();
    let middle_cells = middle
        .iter()
        .map(|slot| header_cell(inner, *slot))
        .collect::<Vec<_>>();
    let mut flow = Vec::with_capacity(middle_cells.len() + 2);
    if !start.is_empty() {
        flow.push(flow_spacer(start_width));
    }
    flow.extend(middle_cells);
    if !end.is_empty() {
        flow.push(flow_spacer(end_width));
    }
    let flow = styled_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        header_flow_styles(),
        Vec::new(),
        flow,
    );
    let mut children = Vec::with_capacity(3);
    if !start.is_empty() {
        children.push(pinned_overlay(
            inner,
            true,
            start_width,
            Read::Static(Color::Token(ColorToken::Muted)),
            start_cells,
        ));
    }
    children.push(flow);
    if !end.is_empty() {
        children.push(pinned_overlay(
            inner,
            false,
            end_width,
            Read::Static(Color::Token(ColorToken::Muted)),
            end_cells,
        ));
    }
    styled_element(
        "view",
        vec![semantic_role(Role::Row)],
        header_row_styles(),
        vec![style_height(Read::Static(inner.row_height))],
        children,
    )
}

/// 槽位当前列键的响应式读源。
fn slot_key(inner: &GridInner, slot: usize) -> Memo<Option<String>> {
    let layout = inner.slot_layout;
    memo(move || layout.get().slots.get(slot).cloned().flatten())
}

fn slot_spec(inner: &GridInner, key: Memo<Option<String>>) -> Memo<Option<InputColumn>> {
    let specs = Rc::clone(&inner.specs);
    memo(move || {
        let key = key.get()?;
        specs
            .iter()
            .find(|spec| spec.key == key)
            .map(InputColumn::from)
    })
}

/// 渲染读取的列字段快照；避免在闭包里长期持有 `Rc<Vec<ColumnSpec>>` 的借用。
#[derive(Clone, Debug, PartialEq)]
struct InputColumn {
    key: String,
    label: String,
    index: usize,
    align: TextAlign,
    row_header: bool,
    sortable: bool,
    resizable: bool,
    editable: bool,
}

impl From<&super::columns::ColumnSpec> for InputColumn {
    fn from(spec: &super::columns::ColumnSpec) -> Self {
        Self {
            key: spec.key.clone(),
            label: spec.label.clone(),
            index: spec.index,
            align: spec.align,
            row_header: spec.row_header,
            sortable: spec.sortable,
            resizable: spec.resizable,
            editable: spec.editable,
        }
    }
}

fn header_cell(inner: &Rc<GridInner>, slot: usize) -> PlanNode {
    let key = slot_key(inner, slot);
    let spec = slot_spec(inner, key);
    let label = { memo(move || spec.get().map(|spec| spec.label).unwrap_or_default()) };
    let role = {
        memo(move || {
            if spec.get().is_some() {
                Role::ColumnHeader
            } else {
                Role::Spacer
            }
        })
    };
    let index = {
        let layout = inner.slot_layout;
        memo(
            move || match layout.get().slots.get(slot).and_then(Option::as_deref) {
                Some(key) => layout
                    .get()
                    .visual_index(key)
                    .map_or_else(String::new, |index| index.to_string()),
                None => String::new(),
            },
        )
    };
    let sort_text = {
        let sort = inner.sort;
        memo(move || {
            let Some(spec) = spec.get() else {
                return String::new();
            };
            match sort
                .get()
                .iter()
                .find(|key| key.column() == spec.key)
                .map(super::entry::DataGridSortKey::direction)
            {
                Some(DataGridSortDirection::Ascending) => String::from("ascending"),
                Some(DataGridSortDirection::Descending) => String::from("descending"),
                None => String::new(),
            }
        })
    };
    let ascending = {
        let sort = inner.sort;
        memo(move || {
            let Some(spec) = spec.get() else {
                return false;
            };
            sort.get().iter().any(|key| {
                key.column() == spec.key && key.direction() == DataGridSortDirection::Ascending
            })
        })
    };
    let descending = {
        let sort = inner.sort;
        memo(move || {
            let Some(spec) = spec.get() else {
                return false;
            };
            sort.get().iter().any(|key| {
                key.column() == spec.key && key.direction() == DataGridSortDirection::Descending
            })
        })
    };
    let resizable = { memo(move || spec.get().is_some_and(|spec| spec.resizable)) };
    let width = cell_width(inner, key);
    let align = { memo(move || spec.get().map_or(TextAlign::Start, |spec| spec.align)) };
    let (cell_ref, separator_ref) = inner
        .header_refs(slot)
        .expect("header refs cover every slot");
    let click = {
        let inner = Rc::clone(inner);
        move |event: &mut ClickEvent| inner.header_click(slot, event)
    };
    let focus = {
        let inner = Rc::clone(inner);
        move |_event: &mut FocusEvent| inner.header_focus(slot)
    };
    let blur = {
        let inner = Rc::clone(inner);
        move |_event: &mut BlurEvent| inner.header_blur(slot)
    };
    let keydown = {
        let inner = Rc::clone(inner);
        move |event: &mut KeyEvent| inner.header_keydown(slot, event)
    };
    let pointer_down = {
        let inner = Rc::clone(inner);
        move |event: &mut PointerEvent| inner.header_pointer(slot, event)
    };
    let pointer_move = {
        let inner = Rc::clone(inner);
        move |event: &mut PointerEvent| inner.header_pointer(slot, event)
    };
    let pointer_up = {
        let inner = Rc::clone(inner);
        move |event: &mut PointerEvent| inner.header_pointer(slot, event)
    };
    let pointer_cancel = {
        let inner = Rc::clone(inner);
        move |event: &mut PointerEvent| inner.header_pointer(slot, event)
    };
    let icon_up = show(
        Read::from(ascending),
        || Ok(MountPlan::new(vec![sort_icon("chevron-up")])),
        None,
    );
    let icon_down = show(
        Read::from(descending),
        || Ok(MountPlan::new(vec![sort_icon("chevron-down")])),
        None,
    );
    let separator = show(
        Read::from(resizable),
        {
            let inner = Rc::clone(inner);
            move || {
                Ok(MountPlan::new(vec![separator_plan(
                    Rc::clone(&inner),
                    slot,
                    separator_ref,
                    label,
                )]))
            }
        },
        None,
    );
    let children = vec![
        aligned_text(Read::from(label), align, header_text_styles, None),
        icon_up,
        icon_down,
        separator,
    ];
    let attrs = vec![
        semantic_role(Read::from(role)),
        semantic_label(Read::from(label)),
        semantic_text(AttrKey::ColumnIndex, Read::from(index)),
        semantic_text(AttrKey::Sort, Read::from(sort_text)),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(false)),
        on_click(click),
        on_focus(focus),
        on_blur(blur),
        on_keydown(keydown),
        on_pointer_down(pointer_down),
        on_pointer_move(pointer_move),
        on_pointer_up(pointer_up),
        on_pointer_cancel(pointer_cancel),
    ];
    styled_element_with_ref(
        "view",
        cell_ref,
        attrs,
        header_cell_styles(),
        width_inline(&width),
        children,
    )
}

fn separator_plan(
    inner: Rc<GridInner>,
    slot: usize,
    reference: zenui_runtime::ElementRef,
    label: Memo<String>,
) -> PlanNode {
    let down = {
        let inner = Rc::clone(&inner);
        move |event: &mut PointerEvent| inner.separator_pointer(slot, event)
    };
    let moved = {
        let inner = Rc::clone(&inner);
        move |event: &mut PointerEvent| inner.separator_pointer(slot, event)
    };
    let up = {
        let inner = Rc::clone(&inner);
        move |event: &mut PointerEvent| inner.separator_pointer(slot, event)
    };
    let cancel = {
        let inner = Rc::clone(&inner);
        move |event: &mut PointerEvent| inner.separator_pointer(slot, event)
    };
    let name = memo(move || format!("Resize {}", label.get()));
    styled_element_with_ref(
        "view",
        reference,
        vec![
            semantic_role(Role::Separator),
            semantic_label(Read::from(name)),
            on_pointer_down(down),
            on_pointer_move(moved),
            on_pointer_up(up),
            on_pointer_cancel(cancel),
        ],
        separator_styles(),
        Vec::new(),
        Vec::new(),
    )
}

fn sort_icon(name: &'static str) -> PlanNode {
    styled_element(
        "icon",
        vec![attr("name", name)],
        sort_icon_styles(),
        Vec::new(),
        Vec::new(),
    )
}

/// 正文滚动视口：覆盖式滚动条、键盘入口与水平滚轮。
fn body_view(inner: &Rc<GridInner>) -> PlanNode {
    let content = body_content(inner);
    let keydown = {
        let inner = Rc::clone(inner);
        move |event: &mut KeyEvent| inner.cell_keydown(event)
    };
    let wheel = {
        let inner = Rc::clone(inner);
        move |event: &mut zenui_runtime::WheelEvent| {
            let _ = inner.body_wheel(event);
        }
    };
    styled_element_with_ref(
        "view",
        inner.body_ref(),
        vec![
            semantic_role(Role::ScrollView),
            semantic_label(Read::Static(format!("{} rows", inner.label_name))),
            on_focus(|_: &mut FocusEvent| {}),
            on_blur(|_: &mut BlurEvent| {}),
            on_keydown(keydown),
            on_wheel(wheel),
            keyed_attr("disabled", AttrKey::Disabled, inner.disabled_read()),
        ],
        body_styles(),
        vec![max_height(inner.body_max_height)],
        vec![content],
    )
}

fn body_content(inner: &Rc<GridInner>) -> PlanNode {
    let loading = inner.loading_read();
    let table = Rc::clone(inner);
    let store = inner.store.clone();
    let empty_at_mount = inner.empty_at_mount;
    let rows_factory: zenui_view::ChildrenFactory = (move || -> MountResult<MountPlan> {
        let rows = store.rows(AllTableRows).map_err(MountError::Store)?;
        let table = Rc::clone(&table);
        let row_height = table.row_height;
        let slots = slot_count(&table);
        let row_table = Rc::clone(&table);
        let list = for_each_windowed(
            rows,
            |row: &TableRow| row.key(),
            row_height,
            move |row_view| row_plan(&row_table, row_view, slots),
        );
        let mut nodes = vec![list];
        if empty_at_mount {
            nodes.push(message(table.empty_text.clone(), empty_styles()));
        }
        Ok(MountPlan::new(nodes))
    })
    .into();
    let loading_table = Rc::clone(inner);
    let loading_factory: zenui_view::ChildrenFactory = (move || {
        Ok(MountPlan::new(vec![message(
            loading_table.loading_text.clone(),
            empty_styles(),
        )]))
    })
    .into();
    let rows = show(loading, loading_factory, Some(rows_factory));
    styled_element("view", Vec::new(), content_styles(), Vec::new(), vec![rows])
}

/// 一个窗口化正文行：选择/斑马/禁用从同一份视图与行字段派生。
fn row_plan(inner: &Rc<GridInner>, row: RowView<TableRow>, slots: usize) -> MountResult<MountPlan> {
    let key = row.key();
    let cells_field: Field<Vec<String>> = row.field(CELLS_FIELD);
    let disabled_field: Field<bool> = row.field(DISABLED_FIELD);
    let view = inner.view;
    let selected: Memo<bool> = memo(move || view.get().is_selected(key));
    let odd: Memo<bool> = memo(move || view.get().is_odd(key));
    let disabled: Memo<bool> = {
        let inner = Rc::clone(inner);
        memo(move || disabled_field.get().unwrap_or(false) || inner.is_disabled())
    };
    let label: Memo<String> = memo(move || match cells_field.get() {
        Ok(cells) => cells
            .iter()
            .find(|cell| !cell.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Row {}", key.raw())),
        Err(_) => format!("Row {}", key.raw()),
    });
    let text_color: Memo<Color> = memo(move || {
        if disabled.get() {
            Color::Token(ColorToken::DisabledForeground)
        } else if selected.get() {
            Color::Token(ColorToken::PrimaryForeground)
        } else {
            Color::Token(ColorToken::Foreground)
        }
    });
    let zebra = show(
        Read::from(odd),
        || Ok(MountPlan::new(vec![zebra_layer()])),
        None,
    );
    let (start, middle, end) = slot_groups(inner);
    debug_assert_eq!(start.len() + middle.len() + end.len(), slots);
    let start_width = group_width(inner, &start);
    let end_width = group_width(inner, &end);
    let start_cells = start
        .iter()
        .map(|slot| body_cell(inner, key, *slot, cells_field, text_color))
        .collect();
    let end_cells = end
        .iter()
        .map(|slot| body_cell(inner, key, *slot, cells_field, text_color))
        .collect();
    let mut flow = Vec::with_capacity(3);
    if !start.is_empty() {
        flow.push(flow_spacer(start_width));
    }
    flow.extend(
        middle
            .iter()
            .map(|slot| body_cell(inner, key, *slot, cells_field, text_color)),
    );
    if !end.is_empty() {
        flow.push(flow_spacer(end_width));
    }
    let overlay_background: Memo<Color> = memo(move || {
        if selected.get() {
            Color::Token(ColorToken::Primary)
        } else if odd.get() {
            Color::Token(ColorToken::Muted)
        } else {
            Color::Token(ColorToken::Surface)
        }
    });
    let state_wrapper = styled_element(
        "view",
        vec![
            semantic_role(Role::Spacer),
            semantic_state(AttrKey::Selected, Read::from(selected)),
        ],
        state_wrapper_styles(),
        Vec::new(),
        flow,
    );
    let mut children = Vec::with_capacity(4);
    if !start.is_empty() {
        children.push(pinned_overlay(
            inner,
            true,
            start_width,
            Read::from(overlay_background),
            start_cells,
        ));
    }
    children.push(state_wrapper);
    if !end.is_empty() {
        children.push(pinned_overlay(
            inner,
            false,
            end_width,
            Read::from(overlay_background),
            end_cells,
        ));
    }
    let click = {
        let inner = Rc::clone(inner);
        move |event: &mut ClickEvent| inner.on_row_click(key, event)
    };
    let change = {
        let inner = Rc::clone(inner);
        move |event: &mut zenui_runtime::ChangeEvent| inner.on_row_change(event, key)
    };
    let attrs = vec![
        semantic_role(Role::Row),
        semantic_label(Read::from(label)),
        semantic_state(AttrKey::Selected, Read::from(selected)),
        semantic_state(AttrKey::ReadOnly, inner.read_only_read()),
        keyed_attr("disabled", AttrKey::Disabled, Read::from(disabled)),
        on_click(click),
        on_change(change),
    ];
    children.insert(0, zebra);
    Ok(MountPlan::new(vec![styled_element(
        "view",
        attrs,
        row_styles(),
        vec![style_height(Read::Static(inner.row_height))],
        children,
    )]))
}

fn zebra_layer() -> PlanNode {
    styled_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        zebra_styles(),
        Vec::new(),
        Vec::new(),
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "the cell plan is assembled once per slot from the shared grid inputs"
)]
fn body_cell(
    inner: &Rc<GridInner>,
    row: crate::table::TableRowKey,
    slot: usize,
    cells: Field<Vec<String>>,
    text_color: Memo<Color>,
) -> PlanNode {
    let key = slot_key(inner, slot);
    let spec = slot_spec(inner, key);
    let index = { memo(move || spec.get().map_or(0, |spec| spec.index)) };
    let text: Memo<String> = memo(move || {
        cells
            .get()
            .ok()
            .and_then(|cells| cells.get(index.get()).cloned())
            .unwrap_or_default()
    });
    let role = {
        memo(move || match spec.get() {
            Some(spec) if spec.row_header => Role::RowHeader,
            Some(_) => Role::Cell,
            None => Role::Spacer,
        })
    };
    let column_index = {
        let layout = inner.slot_layout;
        memo(move || {
            let layout = layout.get();
            match layout.column_at(slot) {
                Some(key) => layout
                    .visual_index(key)
                    .map_or_else(String::new, |index| index.to_string()),
                None => String::new(),
            }
        })
    };
    let align = { memo(move || spec.get().map_or(TextAlign::Start, |spec| spec.align)) };
    let width = cell_width(inner, key);
    let active = {
        let view = inner.view;
        memo(move || {
            let Some(column) = key.get() else {
                return false;
            };
            view.get()
                .active
                .as_ref()
                .is_some_and(|active| active.row == row && active.column == column)
        })
    };
    let editing = {
        let view = inner.view;
        memo(move || {
            let Some(column) = key.get() else {
                return false;
            };
            view.get()
                .editing
                .as_ref()
                .is_some_and(|editing| editing.row == row && editing.column == column)
        })
    };
    let editable = {
        let table = Rc::clone(inner);
        memo(move || table.can_start_editing() && spec.get().is_some_and(|spec| spec.editable))
    };
    let editor_mounted = { memo(move || active.get() && editable.get()) };
    let editor_opacity = {
        memo(move || {
            if editing.get() {
                Opacity::percent(100)
            } else {
                Opacity::percent(0)
            }
        })
    };
    let editor_extent = {
        memo(move || {
            if editing.get() {
                Length::percent(100.0)
            } else {
                Length::px(0.0)
            }
        })
    };
    let text_opacity = {
        memo(move || {
            if editing.get() {
                Opacity::percent(0)
            } else {
                Opacity::percent(100)
            }
        })
    };
    let editor_value = {
        let buffer = inner.edit_buffer;
        memo(move || {
            if editing.get() {
                buffer.get()
            } else {
                text.get()
            }
        })
    };
    let editor_label = {
        memo(move || {
            spec.get()
                .map_or_else(String::new, |spec| format!("Edit {}", spec.label))
        })
    };
    let cell_ref = element_ref();
    let editor_ref = element_ref();
    inner.register_cell(row, slot, cell_ref, editor_ref);
    let click = {
        let inner = Rc::clone(inner);
        move |event: &mut ClickEvent| inner.on_cell_click(row, slot, event)
    };
    let focus = {
        let inner = Rc::clone(inner);
        move |_event: &mut FocusEvent| inner.cell_focus(row, slot)
    };
    let blur = {
        let inner = Rc::clone(inner);
        move |_event: &mut BlurEvent| inner.cell_blur(row, slot)
    };
    let keydown = {
        let inner = Rc::clone(inner);
        move |event: &mut KeyEvent| inner.cell_keydown(event)
    };
    let editor = show(
        Read::from(editor_mounted),
        {
            let inner = Rc::clone(inner);
            let value = Read::from(editor_value);
            let label = Read::from(editor_label);
            move || {
                Ok(MountPlan::new(vec![editor_plan(
                    &inner,
                    row,
                    slot,
                    editor_ref,
                    value.clone(),
                    label.clone(),
                    editor_extent,
                    editor_opacity,
                )]))
            }
        },
        None,
    );
    let text_node = aligned_text(
        Read::from(text),
        align,
        cell_text_styles,
        Some(Read::from(text_opacity)),
    );
    let attrs = vec![
        semantic_role(Read::from(role)),
        semantic_label(Read::from(text)),
        semantic_text(AttrKey::ColumnIndex, Read::from(column_index)),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(false)),
        on_click(click),
        on_focus(focus),
        on_blur(blur),
        on_keydown(keydown),
    ];
    let mut inline = width_inline(&width);
    inline.push(zenui_view::style_color(Read::from(text_color)));
    styled_element_with_ref(
        "view",
        cell_ref,
        attrs,
        cell_styles(),
        inline,
        vec![text_node, editor],
    )
}

fn cell_width(inner: &Rc<GridInner>, key: Memo<Option<String>>) -> Memo<Length> {
    let table = Rc::clone(inner);
    memo(move || {
        let Some(key) = key.get() else {
            return Length::px(0.0);
        };
        let Some(spec) = table.specs.iter().find(|spec| spec.key == key) else {
            return Length::px(0.0);
        };
        let width = table
            .widths
            .get()
            .get(&key)
            .map_or(spec.width, |width| width.resolve(16.0))
            .clamp(spec.min_width, spec.max_width);
        Length::px(width)
    })
}

fn width_inline(width: &Memo<Length>) -> Vec<InlineStyle> {
    let width = Read::from(*width);
    vec![
        style_width(width.clone()),
        InlineStyle {
            property: Property::MinWidth,
            slot: StyleSlot::Length(width),
        },
    ]
}

#[allow(
    clippy::too_many_arguments,
    reason = "the editor plan is rebuilt by a factory from the shared cell inputs"
)]
fn editor_plan(
    inner: &Rc<GridInner>,
    row: crate::table::TableRowKey,
    slot: usize,
    reference: zenui_runtime::ElementRef,
    value: Read<String>,
    label: Read<String>,
    extent: Memo<Length>,
    opacity: Memo<Opacity>,
) -> PlanNode {
    let input = {
        let inner = Rc::clone(inner);
        move |event: &mut InputEvent| inner.editor_input(event)
    };
    let keydown = {
        let inner = Rc::clone(inner);
        move |event: &mut KeyEvent| inner.editor_key(event)
    };
    let focus = {
        let inner = Rc::clone(inner);
        move |_event: &mut FocusEvent| inner.editor_focus(row, slot)
    };
    let blur = {
        let inner = Rc::clone(inner);
        move |event: &mut BlurEvent| {
            inner.editor_blur(
                row,
                slot,
                Some(ChangeSource::of_focus_origin(event.origin())),
            )
        }
    };
    styled_element_with_ref(
        "text-input",
        reference,
        vec![
            keyed_attr("value", AttrKey::Value, value),
            semantic_label(label),
            keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::Static(false)),
            on_input(input),
            on_keydown(keydown),
            on_focus(focus),
            on_blur(blur),
        ],
        editor_styles(),
        vec![
            style_width(Read::from(extent)),
            style_height(Read::from(extent)),
            style_opacity(Read::from(opacity)),
        ],
        Vec::new(),
    )
}

fn aligned_text_node(
    align: TextAlign,
    text: &Read<String>,
    opacity: &Option<Read<Opacity>>,
    styles: fn(TextAlign) -> &'static [StyleDeclaration],
) -> PlanNode {
    let mut inline = Vec::new();
    if let Some(opacity) = opacity {
        inline.push(style_opacity(opacity.clone()));
    }
    styled_element(
        "text",
        Vec::new(),
        styles(align),
        inline,
        vec![PlanNode::Text(text.clone())],
    )
}

/// 对齐文本：五种静态对齐各一个条件分支，槽位列变化时只换文本节点。
fn aligned_text(
    text: Read<String>,
    align: Memo<TextAlign>,
    styles: fn(TextAlign) -> &'static [StyleDeclaration],
    opacity: Option<Read<Opacity>>,
) -> PlanNode {
    let candidates = [
        TextAlign::Start,
        TextAlign::Left,
        TextAlign::Center,
        TextAlign::Right,
        TextAlign::End,
    ];
    let mut branches = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let when = memo(move || align.get() == candidate);
        let text = text.clone();
        let opacity = opacity.clone();
        branches.push(show(
            Read::from(when),
            move || {
                Ok(MountPlan::new(vec![aligned_text_node(
                    candidate, &text, &opacity, styles,
                )]))
            },
            None,
        ));
    }
    styled_element(
        "view",
        Vec::new(),
        text_branch_styles(),
        Vec::new(),
        branches,
    )
}

fn max_height(height: Length) -> InlineStyle {
    InlineStyle {
        property: Property::MaxHeight,
        slot: StyleSlot::Length(Read::Static(height)),
    }
}

fn message(text: Read<String>, styles: &'static [StyleDeclaration]) -> PlanNode {
    styled_element(
        "text",
        Vec::new(),
        styles,
        Vec::new(),
        vec![PlanNode::Text(text)],
    )
}

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal data grid class literal {classes:?}: {errors:?}")
    })
}

macro_rules! class_styles {
    ($name:ident, $literal:literal) => {
        fn $name() -> &'static [StyleDeclaration] {
            static PARSED: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed($literal));
            PARSED.as_slice()
        }
    };
}

class_styles!(
    grid_styles,
    "flex flex-col w-full bg-surface border border-default rounded-md overflow-hidden"
);
class_styles!(
    header_row_styles,
    "relative flex flex-row items-center shrink-0 overflow-hidden bg-control border-b border-default"
);
class_styles!(
    header_flow_styles,
    "flex flex-row items-center flex-1 min-w-0 self-stretch overflow-hidden"
);
class_styles!(flow_spacer_styles, "shrink-0 self-stretch");
class_styles!(
    pinned_left_styles,
    "absolute inset-y-0 left-0 flex flex-row items-center z-sticky overflow-hidden"
);
class_styles!(
    pinned_right_styles,
    "absolute inset-y-0 right-0 flex flex-row items-center z-sticky overflow-hidden"
);
class_styles!(
    header_cell_styles,
    "relative flex flex-row items-center px-3 shrink-0 self-stretch overflow-hidden cursor-pointer focus-visible:ring outline-offset-2"
);
class_styles!(
    separator_styles,
    "w-2 self-stretch shrink-0 cursor-col-resize rounded-sm hover:bg-accent-pressed"
);
class_styles!(sort_icon_styles, "w-3 h-3 shrink-0 text-muted");
class_styles!(
    cell_styles,
    "relative flex flex-row items-center px-3 shrink-0 self-stretch overflow-hidden focus-visible:ring outline-offset-2"
);
class_styles!(
    row_styles,
    "relative flex flex-row shrink-0 overflow-hidden text-default disabled:opacity-50"
);
class_styles!(
    state_wrapper_styles,
    "relative flex flex-row items-center flex-1 min-w-0 self-stretch hover:bg-control-hover selected:bg-accent"
);
class_styles!(zebra_styles, "absolute inset-0 bg-control");
class_styles!(
    body_styles,
    "flex flex-col overflow-y-auto overflow-x-hidden scrollbar-auto focus-visible:ring outline-offset-2"
);
class_styles!(content_styles, "flex flex-col shrink-0 gap-0");
class_styles!(empty_styles, "p-4 text-sm text-muted");
class_styles!(text_branch_styles, "w-full min-w-0");
class_styles!(
    editor_styles,
    "absolute top-0 left-0 px-3 py-0 min-w-0 min-h-0 text-sm bg-surface border-0 rounded-none focus-visible:ring"
);

class_styles!(
    header_text_start,
    "w-full truncate text-sm font-semibold text-default text-start"
);
class_styles!(
    header_text_left,
    "w-full truncate text-sm font-semibold text-default text-left"
);
class_styles!(
    header_text_center,
    "w-full truncate text-sm font-semibold text-default text-center"
);
class_styles!(
    header_text_right,
    "w-full truncate text-sm font-semibold text-default text-right"
);
class_styles!(
    header_text_end,
    "w-full truncate text-sm font-semibold text-default text-end"
);

class_styles!(cell_text_start, "w-full truncate text-sm text-start");
class_styles!(cell_text_left, "w-full truncate text-sm text-left");
class_styles!(cell_text_center, "w-full truncate text-sm text-center");
class_styles!(cell_text_right, "w-full truncate text-sm text-right");
class_styles!(cell_text_end, "w-full truncate text-sm text-end");

fn header_text_styles(align: TextAlign) -> &'static [StyleDeclaration] {
    match align {
        TextAlign::Start => header_text_start(),
        TextAlign::Left => header_text_left(),
        TextAlign::Center => header_text_center(),
        TextAlign::Right => header_text_right(),
        TextAlign::End => header_text_end(),
    }
}

fn cell_text_styles(align: TextAlign) -> &'static [StyleDeclaration] {
    match align {
        TextAlign::Start => cell_text_start(),
        TextAlign::Left => cell_text_left(),
        TextAlign::Center => cell_text_center(),
        TextAlign::Right => cell_text_right(),
        TextAlign::End => cell_text_end(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_data_grid_class_literal_parses() {
        for styles in [
            grid_styles(),
            header_row_styles(),
            header_cell_styles(),
            separator_styles(),
            sort_icon_styles(),
            cell_styles(),
            row_styles(),
            state_wrapper_styles(),
            zebra_styles(),
            body_styles(),
            content_styles(),
            empty_styles(),
            text_branch_styles(),
            editor_styles(),
            header_text_start(),
            header_text_left(),
            header_text_center(),
            header_text_right(),
            header_text_end(),
            cell_text_start(),
            cell_text_left(),
            cell_text_center(),
            cell_text_right(),
            cell_text_end(),
        ] {
            assert!(!styles.is_empty());
        }
    }
}
