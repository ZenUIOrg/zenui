//! 表格的挂载计划：表头行、滚动正文、窗口化行与单元格。
//!
//! 表头在正文滚动视口之外，因此始终可见；正文是覆盖式滚动条的裁剪容器，
//! 内容视图零间距承载窗口化 `For`，行带元数据因此落在正文内容视图上，
//! 结构派生仍能看到完整的表头行与逻辑行号。行的选中、禁用与斑马纹都从同一
//! 份已提交视图与行字段派生；斑马与状态层是跳过辅助功能树的装饰层。

use std::rc::Rc;
use std::sync::LazyLock;

use zenui_runtime::{
    Field, Memo, MountError, MountPlan, MountResult, Read, RowField, RowView, element_ref, memo,
};
use zenui_style::token::ColorToken;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, Length, Property, StyleDeclaration, TextAlign, parse_class_literal};
use zenui_view::{
    BlurEvent, ChildrenFactory, ClickEvent, FocusEvent, InlineStyle, KeyEvent, PlanNode, StyleSlot,
    for_each_windowed, keyed_attr, on_blur, on_change, on_click, on_focus, on_keydown,
    semantic_label, semantic_role, semantic_state, show, style_color, style_height, styled_element,
    styled_element_with_ref,
};

use super::controller::{ColumnSpec, TableInner};
use super::entry::{AllTableRows, CELLS_FIELD, DISABLED_FIELD, TableColumnWidth, TableRow};

/// 整张表：表头行 + 正文滚动视口。
pub(crate) fn plan(inner: &Rc<TableInner>) -> PlanNode {
    let header = header_row(inner);
    let body = body_view(inner);
    styled_element(
        "view",
        vec![
            semantic_role(Role::Table),
            semantic_label(inner.label.clone()),
        ],
        table_styles(),
        Vec::new(),
        vec![header, body],
    )
}

fn header_row(inner: &Rc<TableInner>) -> PlanNode {
    let cells = inner.columns.iter().map(header_cell).collect::<Vec<_>>();
    styled_element(
        "view",
        vec![semantic_role(Role::Row)],
        header_row_styles(),
        vec![style_height(Read::Static(inner.row_height))],
        cells,
    )
}

fn header_cell(column: &ColumnSpec) -> PlanNode {
    let text = styled_element(
        "text",
        Vec::new(),
        header_text_styles(column.align),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(column.label.clone()))],
    );
    let (classes, inline) = cell_geometry(column.width);
    styled_element(
        "view",
        vec![
            semantic_role(Role::ColumnHeader),
            semantic_label(Read::Static(column.label.clone())),
        ],
        classes,
        inline,
        vec![text],
    )
}

/// 正文滚动视口：覆盖式滚动条、键盘入口与语义滚动节点。
fn body_view(inner: &Rc<TableInner>) -> PlanNode {
    let content = body_content(inner);
    let keydown = {
        let inner = Rc::clone(inner);
        move |event: &mut KeyEvent| inner.body_key(event)
    };
    styled_element(
        "view",
        vec![
            semantic_role(Role::ScrollView),
            semantic_label(Read::Static(format!("{} rows", inner.label_name))),
            on_focus(|_: &mut FocusEvent| {}),
            on_blur(|_: &mut BlurEvent| {}),
            on_keydown(keydown),
            keyed_attr("disabled", AttrKey::Disabled, inner.disabled_read()),
        ],
        body_styles(),
        vec![max_height(inner.body_max_height)],
        vec![content],
    )
}

/// 正文内容视图：零间距纵向布局承载窗口化 `For`。
fn body_content(inner: &Rc<TableInner>) -> PlanNode {
    let loading = inner.loading_read();
    let rows_table = Rc::clone(inner);
    let store = inner.store.clone();
    let empty_at_mount = inner.empty_at_mount;
    let rows_factory: ChildrenFactory = (move || -> MountResult<MountPlan> {
        let rows = store.rows(AllTableRows).map_err(MountError::Store)?;
        let table = Rc::clone(&rows_table);
        let row_height = rows_table.row_height;
        let list = for_each_windowed(
            rows,
            |row: &TableRow| row.key(),
            row_height,
            move |row_view| row_plan(&table, row_view),
        );
        let mut nodes = vec![list];
        if empty_at_mount {
            nodes.push(message(rows_table.empty_text.clone(), empty_styles()));
        }
        Ok(MountPlan::new(nodes))
    })
    .into();
    let loading_table = Rc::clone(inner);
    let loading_factory: ChildrenFactory = (move || {
        Ok(MountPlan::new(vec![message(
            loading_table.loading_text.clone(),
            empty_styles(),
        )]))
    })
    .into();
    let rows = show(loading, loading_factory, Some(rows_factory));
    styled_element("view", Vec::new(), content_styles(), Vec::new(), vec![rows])
}

/// 一个窗口化正文行：选择/禁用/斑马/焦点从同一份行字段与视图派生。
fn row_plan(inner: &Rc<TableInner>, row: RowView<TableRow>) -> MountResult<MountPlan> {
    let key = row.key();
    let cells_field: Field<Vec<String>> = row.field(CELLS_FIELD);
    let disabled_field: Field<bool> = row.field(DISABLED_FIELD);
    let reference = element_ref();
    inner.register_mounted(key, reference);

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
    let cells = inner
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| data_cell(column, index, cells_field, text_color))
        .collect::<Vec<_>>();
    let state_wrapper = styled_element(
        "view",
        vec![
            semantic_role(Role::Spacer),
            semantic_state(AttrKey::Selected, Read::from(selected)),
        ],
        state_wrapper_styles(),
        Vec::new(),
        cells,
    );

    let click_handler = {
        let inner = Rc::clone(inner);
        move |event: &mut ClickEvent| inner.on_row_click(event, key)
    };
    let change_handler = {
        let inner = Rc::clone(inner);
        move |event: &mut zenui_runtime::ChangeEvent| inner.on_row_change(event, key)
    };
    let key_handler = {
        let inner = Rc::clone(inner);
        move |event: &mut KeyEvent| inner.row_key(event)
    };
    let focus_handler = {
        let inner = Rc::clone(inner);
        move |_event: &mut FocusEvent| inner.row_focus(key)
    };
    let blur_handler = {
        let inner = Rc::clone(inner);
        move |_event: &mut BlurEvent| inner.row_blur()
    };
    let attrs = vec![
        semantic_role(Role::Row),
        semantic_label(Read::from(label)),
        semantic_state(AttrKey::Selected, Read::from(selected)),
        semantic_state(AttrKey::ReadOnly, inner.read_only_read()),
        keyed_attr("disabled", AttrKey::Disabled, Read::from(disabled)),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::Static(false)),
        on_click(click_handler),
        on_change(change_handler),
        on_keydown(key_handler),
        on_focus(focus_handler),
        on_blur(blur_handler),
    ];
    Ok(MountPlan::new(vec![styled_element_with_ref(
        "view",
        reference,
        attrs,
        row_styles(),
        vec![style_height(Read::Static(inner.row_height))],
        vec![zebra, state_wrapper],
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

fn data_cell(
    column: &ColumnSpec,
    index: usize,
    cells: Field<Vec<String>>,
    text_color: Memo<Color>,
) -> PlanNode {
    let text: Read<String> = Read::from(memo(move || {
        cells
            .get()
            .ok()
            .and_then(|cells| cells.get(index).cloned())
            .unwrap_or_default()
    }));
    let content = styled_element(
        "text",
        Vec::new(),
        cell_text_styles(column.align),
        vec![style_color(Read::from(text_color))],
        vec![PlanNode::Text(text.clone())],
    );
    let role = if column.row_header {
        Role::RowHeader
    } else {
        Role::Cell
    };
    let (classes, inline) = cell_geometry(column.width);
    styled_element(
        "view",
        vec![semantic_role(role), semantic_label(text)],
        classes,
        inline,
        vec![content],
    )
}

fn cell_geometry(width: TableColumnWidth) -> (&'static [StyleDeclaration], Vec<InlineStyle>) {
    match width {
        TableColumnWidth::Fill => (cell_fill(), Vec::new()),
        TableColumnWidth::Fixed(width) => (
            cell_fixed(),
            vec![
                InlineStyle {
                    property: Property::Width,
                    slot: StyleSlot::Length(Read::Static(width)),
                },
                InlineStyle {
                    property: Property::MinWidth,
                    slot: StyleSlot::Length(Read::Static(width)),
                },
            ],
        ),
    }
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
        panic!("invalid internal table class literal {classes:?}: {errors:?}")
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
    table_styles,
    "flex flex-col w-full bg-surface border border-default rounded-md overflow-hidden"
);
class_styles!(
    header_row_styles,
    "flex flex-row items-center shrink-0 overflow-hidden bg-control border-b border-default"
);
class_styles!(cell_fill, "flex flex-row items-center px-3 flex-1 min-w-0");
class_styles!(cell_fixed, "flex flex-row items-center px-3");
class_styles!(
    row_styles,
    "relative flex flex-row shrink-0 overflow-hidden text-default focus-visible:ring disabled:opacity-50"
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
    fn every_table_class_literal_parses() {
        for styles in [
            table_styles(),
            header_row_styles(),
            cell_fill(),
            cell_fixed(),
            row_styles(),
            state_wrapper_styles(),
            zebra_styles(),
            body_styles(),
            content_styles(),
            empty_styles(),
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

    #[test]
    fn fixed_cells_carry_width_and_minimum_width() {
        let (classes, inline) = cell_geometry(TableColumnWidth::Fixed(Length::px(80.0)));
        assert_eq!(classes.len(), cell_fixed().len());
        assert_eq!(inline.len(), 2);
        assert_eq!(inline[0].property, Property::Width);
        assert_eq!(inline[1].property, Property::MinWidth);
    }

    #[test]
    fn fill_cells_have_no_inline_width() {
        let (classes, inline) = cell_geometry(TableColumnWidth::Fill);
        assert_eq!(classes.len(), cell_fill().len());
        assert!(inline.is_empty());
    }
}
