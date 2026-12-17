//! Calendar 的挂载计划：月份标题、翻月按钮与 6×7 日期网格。
//!
//! 网格的辅助功能结构直接来自已提交角色：`table` 派生 UIA Grid/Table，
//! 每周是 `row`，每天是带 `selected` 状态的 `cell`，因此单元格是 DataItem
//! 并暴露 SelectionItem；列头是表内第一行的 `columnheader`。所有可见文本
//! 与名称都从同一份月份/选中/活动读源派生，不保存第二份渲染状态。

use std::sync::LazyLock;

use zenui_behavior::kernel::ChangeSource;
use zenui_behavior::locale::calendar::MonthGrid;
use zenui_behavior::locale::{CivilDate, LocaleProvider, Weekday};
use zenui_runtime::{ClickEvent, FocusEvent, KeyEvent, MountPlan, Read, memo};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, StyleDeclaration, parse_class_literal, token::ColorToken};
use zenui_view::{
    ChangeEvent, ChangeSubject, PlanNode, attr, keyed_attr, on_change, on_click, on_focus,
    on_keydown, semantic_label, semantic_role, semantic_state, semantic_text, show, style_color,
    styled_element, styled_element_with_ref,
};

use super::controller::{CalendarController, CalendarView, date_enabled, month_has_enabled};

const ROOT_CLASSES: &str =
    "flex flex-col gap-2 p-2 bg-surface text-default border border-default rounded-md";
const HEADER_CLASSES: &str = "flex flex-row items-center justify-between gap-2";
const TITLE_CLASSES: &str = "text-sm font-semibold text-default";
const NAV_CLASSES: &str = "w-6 h-6 flex flex-row items-center justify-center rounded-sm bg-surface text-default hover:bg-control focus-visible:ring outline-offset-2 disabled:opacity-50 disabled:text-disabled";
const TABLE_CLASSES: &str = "flex flex-col gap-1";
const ROW_CLASSES: &str = "flex flex-row gap-1";
const WEEKDAY_CLASSES: &str =
    "w-8 h-6 flex flex-row items-center justify-center text-xs text-muted";
const CELL_CLASSES: &str = "w-8 h-8 flex flex-col items-center justify-center rounded-sm text-sm bg-surface text-default cursor-pointer hover:bg-control focus-visible:ring outline-offset-2 selected:bg-accent selected:text-inverse disabled:opacity-50";
const DAY_TEXT_CLASSES: &str = "text-sm";
const DOT_CLASSES: &str = "w-1 h-1 rounded-full";
const ICON_CLASSES: &str = "w-4 h-4 mirror-rtl";

static ROOT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROOT_CLASSES));
static HEADER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(HEADER_CLASSES));
static TITLE_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TITLE_CLASSES));
static NAV_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(NAV_CLASSES));
static TABLE_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TABLE_CLASSES));
static ROW_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROW_CLASSES));
static WEEKDAY_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(WEEKDAY_CLASSES));
static CELL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(CELL_CLASSES));
static DAY_TEXT_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(DAY_TEXT_CLASSES));
static DOT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(DOT_CLASSES));
static ICON_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ICON_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal calendar class literal {classes:?}: {errors:?}")
    })
}

/// 构造日历的完整挂载计划。
pub(crate) fn root(controller: &CalendarController) -> PlanNode {
    let view = controller.view();
    let month = view.month;
    let week_start = view.week_start;
    let grid_memo = memo(move || MonthGrid::new(month.get(), week_start));
    let title_memo = {
        let locale = view.locale.clone();
        memo(move || month_title(&locale, month.get().year(), month.get().month()))
    };
    let active_memo = {
        let active = view.active;
        let selected = view.selected;
        let today = view.today;
        let min = view.min;
        let max = view.max;
        let disabled = view.disabled.clone();
        memo(move || {
            let grid = grid_memo.get();
            let active = active.get();
            if grid.index_of(active).is_some() && date_enabled(active, min, max, &disabled) {
                return Some(active);
            }
            if let Some(selected) = selected
                .get()
                .filter(|date| grid.index_of(*date).is_some())
                .filter(|date| date_enabled(*date, min, max, &disabled))
            {
                return Some(selected);
            }
            if let Some(today) = today
                .filter(|date| grid.index_of(*date).is_some())
                .filter(|date| date_enabled(*date, min, max, &disabled))
            {
                return Some(today);
            }
            grid.cells()
                .into_iter()
                .flatten()
                .find(|date| date_enabled(*date, min, max, &disabled))
        })
    };

    let prev_disabled = nav_disabled(view.clone(), -1);
    let next_disabled = nav_disabled(view.clone(), 1);
    let locale = view.locale.clone();

    let mut header_children = Vec::with_capacity(3);
    header_children.push(nav_button(
        "Previous month",
        "chevron-left",
        Read::<bool>::from(prev_disabled),
        {
            let controller = controller.clone();
            move |event: &mut ClickEvent| {
                let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
                controller.page_by_button(-1, source);
            }
        },
        ICON_STYLES.as_slice(),
    ));
    header_children.push(styled_element(
        "text",
        vec![
            semantic_role(Role::Heading),
            semantic_text(AttrKey::Level, "2"),
        ],
        TITLE_STYLES.as_slice(),
        Vec::new(),
        vec![PlanNode::Text(Read::from(title_memo))],
    ));
    header_children.push(nav_button(
        "Next month",
        "chevron-right",
        Read::<bool>::from(next_disabled),
        {
            let controller = controller.clone();
            move |event: &mut ClickEvent| {
                let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
                controller.page_by_button(1, source);
            }
        },
        ICON_STYLES.as_slice(),
    ));
    let header = styled_element(
        "view",
        Vec::new(),
        HEADER_STYLES.as_slice(),
        Vec::new(),
        header_children,
    );

    let mut rows = Vec::with_capacity(MonthGrid::ROWS + 1);
    let mut header_cells = Vec::with_capacity(MonthGrid::COLUMNS);
    let mut weekday = week_start;
    for _ in 0..MonthGrid::COLUMNS {
        header_cells.push(weekday_header(&locale, weekday));
        weekday = weekday.next();
    }
    rows.push(styled_element(
        "view",
        vec![semantic_role(Role::Row)],
        ROW_STYLES.as_slice(),
        Vec::new(),
        header_cells,
    ));
    for row in 0..MonthGrid::ROWS {
        let mut cells = Vec::with_capacity(MonthGrid::COLUMNS);
        for column in 0..MonthGrid::COLUMNS {
            let index = row * MonthGrid::COLUMNS + column;
            cells.push(day_cell(controller, &view, grid_memo, active_memo, index));
        }
        rows.push(styled_element(
            "view",
            vec![semantic_role(Role::Row)],
            ROW_STYLES.as_slice(),
            Vec::new(),
            cells,
        ));
    }

    let table = {
        let controller = controller.clone();
        styled_element_with_ref(
            "view",
            view.grid,
            vec![
                semantic_role(Role::Table),
                semantic_label(Read::from(title_memo)),
                keyed_attr("tab-index", AttrKey::TabIndex, -1_i32),
                // 空的焦点处理器让网格根可被弹层的初始焦点选中；方向键
                // 随后落到具体日期格子。
                on_focus(|_event: &mut FocusEvent| {}),
                on_keydown(move |event: &mut KeyEvent| {
                    if controller.keydown(event) {
                        event.consume();
                    }
                }),
            ],
            TABLE_STYLES.as_slice(),
            Vec::new(),
            rows,
        )
    };

    styled_element(
        "view",
        Vec::new(),
        ROOT_STYLES.as_slice(),
        Vec::new(),
        vec![header, table],
    )
}

/// 一个日期格子；所有动态值都绑定到月份、选中与活动读源。
fn day_cell(
    controller: &CalendarController,
    view: &CalendarView,
    grid_memo: zenui_runtime::Memo<MonthGrid>,
    active_memo: zenui_runtime::Memo<Option<CivilDate>>,
    index: usize,
) -> PlanNode {
    let date_memo = memo(move || grid_memo.get().cells()[index]);
    let selected = view.selected;
    let min = view.min;
    let max = view.max;
    let disabled_predicate = view.disabled.clone();
    let today = view.today;
    let locale = view.locale.clone();

    let selected_memo = {
        memo(move || {
            date_memo
                .get()
                .is_some_and(|date| selected.get() == Some(date))
        })
    };
    let disabled_memo = {
        let disabled = disabled_predicate.clone();
        memo(move || {
            date_memo
                .get()
                .is_none_or(|date| !date_enabled(date, min, max, &disabled))
        })
    };
    let tab_memo = memo(move || {
        active_memo
            .get()
            .is_some_and(|date| date_memo.get() == Some(date))
    });
    let outside_memo = {
        let month = view.month;
        memo(move || {
            date_memo
                .get()
                .is_some_and(|date| !month.get().contains(date))
        })
    };
    let label_memo = {
        let locale = locale.clone();
        memo(move || {
            date_memo
                .get()
                .map(|date| accessible_date_label(&locale, date))
                .unwrap_or_default()
        })
    };
    let text_memo = {
        let locale = locale.clone();
        memo(move || {
            date_memo
                .get()
                .map(|date| day_number(&locale, date))
                .unwrap_or_default()
        })
    };
    let today_memo = { memo(move || date_memo.get().is_some() && date_memo.get() == today) };
    let color_memo = memo(move || {
        if selected_memo.get() {
            Color::Token(ColorToken::PrimaryForeground)
        } else if disabled_memo.get() {
            Color::Token(ColorToken::DisabledForeground)
        } else if outside_memo.get() {
            Color::Token(ColorToken::MutedForeground)
        } else {
            Color::Token(ColorToken::Foreground)
        }
    });

    let cell_ref = view.cells[index];
    let mut attrs = vec![
        semantic_role(Role::Cell),
        semantic_label(Read::from(label_memo)),
        semantic_state(AttrKey::Selected, Read::<bool>::from(selected_memo)),
        keyed_attr(
            "disabled",
            AttrKey::Disabled,
            Read::<bool>::from(disabled_memo),
        ),
        keyed_attr("tab-index", AttrKey::TabIndex, Read::<bool>::from(tab_memo)),
        on_click({
            let controller = controller.clone();
            move |event: &mut ClickEvent| {
                let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
                controller.click(index, source);
            }
        }),
        on_focus({
            let controller = controller.clone();
            move |_event: &mut FocusEvent| controller.remember(index)
        }),
        on_change({
            let controller = controller.clone();
            move |event: &mut ChangeEvent| {
                if event.subject() == ChangeSubject::Selected && event.proposed() {
                    let source = Some(ChangeSource::of_input(event.source(), None));
                    controller.change(index, source);
                }
            }
        }),
    ];
    attrs.shrink_to_fit();

    let mut children = Vec::with_capacity(2);
    children.push(styled_element(
        "text",
        Vec::new(),
        DAY_TEXT_STYLES.as_slice(),
        vec![style_color(Read::from(color_memo))],
        vec![PlanNode::Text(Read::from(text_memo))],
    ));
    children.push(show(
        today_memo,
        {
            move || {
                let color = memo(move || {
                    if selected_memo.get() {
                        Color::Token(ColorToken::PrimaryForeground)
                    } else {
                        Color::Token(ColorToken::Primary)
                    }
                });
                let dot = styled_element(
                    "view",
                    vec![semantic_role(Role::Presentation)],
                    DOT_STYLES.as_slice(),
                    vec![zenui_view::style_background(Read::from(color))],
                    Vec::new(),
                );
                Ok(MountPlan::new(vec![dot]))
            }
        },
        None,
    ));

    styled_element_with_ref(
        "view",
        cell_ref,
        attrs,
        CELL_STYLES.as_slice(),
        Vec::new(),
        children,
    )
}

fn nav_button(
    label: &'static str,
    icon: &'static str,
    disabled: Read<bool>,
    handler: impl FnMut(&mut ClickEvent) + 'static,
    icon_styles: &'static [StyleDeclaration],
) -> PlanNode {
    styled_element(
        "button",
        vec![
            semantic_label(label),
            keyed_attr("disabled", AttrKey::Disabled, disabled),
            on_click(handler),
        ],
        NAV_STYLES.as_slice(),
        Vec::new(),
        vec![styled_element(
            "icon",
            vec![attr("name", icon)],
            icon_styles,
            Vec::new(),
            Vec::new(),
        )],
    )
}

fn weekday_header(locale: &LocaleProvider, weekday: Weekday) -> PlanNode {
    styled_element(
        "view",
        vec![
            semantic_role(Role::ColumnHeader),
            semantic_label(locale.weekday_name(weekday)),
        ],
        WEEKDAY_STYLES.as_slice(),
        Vec::new(),
        vec![styled_element(
            "text",
            Vec::new(),
            DAY_TEXT_STYLES.as_slice(),
            Vec::new(),
            vec![PlanNode::Text(Read::Static(
                locale.weekday_narrow(weekday).to_owned(),
            ))],
        )],
    )
}

fn nav_disabled(view: CalendarView, delta: i64) -> zenui_runtime::Memo<bool> {
    let month = view.month;
    let min = view.min;
    let max = view.max;
    let disabled = view.disabled.clone();
    memo(move || {
        month
            .get()
            .checked_add_months(delta)
            .is_none_or(|target| !month_has_enabled(target, min, max, &disabled))
    })
}

/// 标题：locale 月名 + locale 数字字形的年份（不分组）。
pub(super) fn month_title(
    locale: &LocaleProvider,
    year: i32,
    month: zenui_behavior::locale::Month,
) -> String {
    format!(
        "{} {}",
        locale.month_name(month),
        locale.localize_digits(&year.to_string())
    )
}

/// 可见日号；使用 locale 数字字形。
fn day_number(locale: &LocaleProvider, date: CivilDate) -> String {
    locale.localize_digits(&date.day().to_string())
}

/// 格子的辅助技术名称：完整星期名 + locale 日期。
pub(super) fn accessible_date_label(locale: &LocaleProvider, date: CivilDate) -> String {
    format!(
        "{}, {}",
        locale.weekday_name(date.weekday()),
        locale.format_date(date)
    )
}
