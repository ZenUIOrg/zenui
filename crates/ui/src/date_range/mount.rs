//! `DateRangePicker` 的挂载：两个日期输入框、一个范围日历弹层与提交策略。
//!
//! 每个输入框只持有草稿文本；提交（Enter、失焦、触发按钮、Alt+Down 和
//! 日历手势）才解析并写回范围。两个端点必须同时解析成功：只有一个端点或
//! 任一端点非法/越界/被禁用时保留原文并显示一次错误，不猜测另一半。提交
//! 成功时 `DateRange::new` 把反向输入有序化，两个输入框在下一次渲染收敛为
//! 较早/较晚端点。
//!
//! 打开状态、外点/Escape 关闭与关闭后的焦点恢复由 C05 弹层栈拥有；范围
//! 日历的两次提交（单日锚点、完整区间）都在同一弹层内完成，因此弹层不在
//! 第一次提交后关闭。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::LazyLock;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};
use zenui_behavior::locale::calendar::{DateRange, YearMonth};
use zenui_runtime::{
    BlurEvent, ClickEvent, InputEvent, Key, KeyEvent, MountError, MountPlan, MountResult, Read,
    Signal, WindowClosedEvent, WindowHiddenEvent, memo, signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, StyleDeclaration, parse_class_literal, token::ColorToken};
use zenui_view::{
    keyed_attr, on_blur, on_click, on_input, on_keydown, on_window_closed, on_window_hidden,
    semantic_label, semantic_relation, semantic_role, semantic_state, show, style_color,
    styled_element, styled_element_with_ref,
};

use super::options::DateRangePickerOptions;
use crate::calendar::controller::date_enabled;
use crate::calendar::{
    CalendarMonth, CalendarMonthHandler, DateRangeHandler, DateRangeValue, RangeCalendarOptions,
    mount_range_calendar,
};
use crate::date_picker::policy::{ParsedDate, format_date, parse_typed};
use crate::field::mount::require_label;
use crate::overlay_shell::{AnchoredSurface, SurfacePanel};
use crate::popover::{
    PopoverChangeHandler, PopoverController, PopoverOpen, PopoverOptions, PopoverTrigger,
};

const ROOT_CLASSES: &str = "flex flex-col gap-1";
const ROW_CLASSES: &str = "flex flex-row items-center gap-1";
const LABEL_CLASSES: &str = "text-sm text-default font-medium";
const DESCRIPTION_CLASSES: &str = "text-sm text-muted";
const INPUT_CLASSES: &str = "flex-1 min-w-0 px-3 py-2 rounded-sm text-sm bg-surface text-default border border-default focus-visible:ring outline-offset-2 disabled:opacity-50 disabled:text-disabled";
const TRIGGER_CLASSES: &str = "w-8 h-8 flex flex-row items-center justify-center rounded-sm bg-control text-default hover:bg-control-hover focus-visible:ring outline-offset-2 disabled:opacity-50 disabled:text-disabled";
const ICON_CLASSES: &str = "w-4 h-4";
const ERROR_CLASSES: &str = "text-sm";
const PANEL_CLASSES: &str =
    "flex flex-col gap-2 bg-surface text-default border border-default rounded-md shadow-lg p-2";
const OVERLAY_CLASSES: &str = "z-overlay";

static ROOT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROOT_CLASSES));
static ROW_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROW_CLASSES));
static LABEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(LABEL_CLASSES));
static DESCRIPTION_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(DESCRIPTION_CLASSES));
static INPUT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(INPUT_CLASSES));
static TRIGGER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TRIGGER_CLASSES));
static ICON_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ICON_CLASSES));
static ERROR_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ERROR_CLASSES));
static PANEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(PANEL_CLASSES));
static OVERLAY_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(OVERLAY_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal date range picker class literal {classes:?}: {errors:?}")
    })
}

/// 一次文本提交来自哪个输入；`Both` 表示两侧都是草稿或没有明确来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditField {
    Start,
    End,
    Both,
}

/// 挂载日期范围选择器。
pub(crate) fn mount_date_range_picker(
    label: String,
    value: DateRangeValue,
    on_change: DateRangeHandler,
    options: DateRangePickerOptions,
) -> MountResult<MountPlan> {
    let name = "DateRangePicker";
    require_label(&label, name)?;
    let DateRangePickerOptions {
        locale,
        week_start,
        min,
        max,
        disabled_dates,
        today,
        direction,
        open: open_source,
        on_open_change,
        start_label,
        end_label,
        placeholder,
        trigger_label,
        popup_label,
        parse_error,
        description,
        side,
        align,
        read_only,
        disabled,
    } = options;
    if let (Some(min), Some(max)) = (min, max)
        && min > max
    {
        return Err(MountError::Component(name));
    }
    let (range, controlled): (Signal<Option<DateRange>>, bool) = match value {
        DateRangeValue::Uncontrolled(range) => (
            signal(range.and_then(|range| range.clamped_to(min, max))),
            false,
        ),
        DateRangeValue::Controlled(signal) => (signal, true),
    };
    let initial = range.get();
    let initial_month = initial
        .map(|range| range.start())
        .or(today)
        .map(YearMonth::from_date)
        .unwrap_or_else(|| {
            YearMonth::from_ym(1970, 1).expect("1970-01 is inside the supported year range")
        });
    let month = signal(initial_month);
    let start_draft: Signal<Option<String>> = signal(None);
    let end_draft: Signal<Option<String>> = signal(None);
    let parse_failed = signal(false);

    let start_display = {
        let locale = locale.clone();
        memo(move || match start_draft.get() {
            Some(text) => text,
            None => format_date(&locale, range.get().map(|range| range.start())),
        })
    };
    let end_display = {
        let locale = locale.clone();
        memo(move || match end_draft.get() {
            Some(text) => text,
            None => format_date(&locale, range.get().map(|range| range.end())),
        })
    };
    let app_read_only = read_only.clone();
    let app_disabled = disabled.clone();
    let read_only_value = memo({
        let read_only = app_read_only.clone();
        move || read_only.value_or(true)
    });
    let disabled_value = memo({
        let disabled = app_disabled.clone();
        move || disabled.value_or(true)
    });

    let popover_options = {
        let open = match open_source {
            crate::date_picker::DatePickerOpen::Uncontrolled(open) => {
                PopoverOpen::Uncontrolled(open)
            }
            crate::date_picker::DatePickerOpen::Controlled(signal) => {
                PopoverOpen::Controlled(signal)
            }
        };
        let mut options = PopoverOptions::default()
            .open(open)
            .triggers(PopoverTrigger::NONE)
            .side(side)
            .align(align)
            .offset(4.0);
        if let Some(handler) = on_open_change {
            options = options.on_open_change(PopoverChangeHandler::new(move |open, details| {
                handler.call(open, details);
            }));
        }
        options
    };
    let controller = PopoverController::new(popover_options)?;

    let commit: Rc<dyn Fn(EditField, bool, Option<ChangeSource>) -> bool> = {
        let provider = locale.clone();
        let handler = on_change.clone();
        let disabled_dates = disabled_dates.clone();
        let app_read_only = app_read_only.clone();
        let app_disabled = app_disabled.clone();
        Rc::new(
            move |field: EditField, explicit: bool, source: Option<ChangeSource>| {
                if app_read_only.value_or(true) || app_disabled.value_or(true) {
                    return false;
                }
                let start = parse_typed(&provider, &start_display.get());
                let end = parse_typed(&provider, &end_display.get());
                let current = range.get();
                let start_drafting = start_draft.get().is_some();
                let end_drafting = end_draft.get().is_some();
                match (start, end) {
                    (ParsedDate::Empty, ParsedDate::Empty) => {
                        if current.is_some() {
                            let reason = ChangeReason::InputCommit;
                            let details =
                                ChangeDetails::new(reason, resolve_source(reason, source, None));
                            handler.call(None, details.clone());
                            if details.is_canceled() {
                                return false;
                            }
                            if !controlled {
                                range.set(None);
                            }
                        }
                        start_draft.set(None);
                        end_draft.set(None);
                        parse_failed.set(false);
                    }
                    (ParsedDate::Invalid, _) | (_, ParsedDate::Invalid) => {
                        parse_failed.set(true);
                    }
                    // 一个端点为空：显式提交报错；失焦时保留草稿，允许用户
                    // 继续填另一半。从空开始的范围在第二个端点提交时一起成立。
                    (ParsedDate::Date(_), ParsedDate::Empty)
                    | (ParsedDate::Empty, ParsedDate::Date(_)) => {
                        if explicit {
                            parse_failed.set(true);
                        }
                    }
                    (ParsedDate::Date(first), ParsedDate::Date(second)) => {
                        if !start_drafting && !end_drafting {
                            return true;
                        }
                        if !date_enabled(first, min, max, &disabled_dates)
                            || !date_enabled(second, min, max, &disabled_dates)
                        {
                            parse_failed.set(true);
                            return true;
                        }
                        // 只有一侧是新草稿时，另一侧沿用已提交端点，并按编辑
                        // 角色夹取：起点越过终点就把终点抬到起点，终点越过起点
                        // 就把起点压到终点。两侧同时是草稿时按较早/较晚排序。
                        let field = match (start_drafting, end_drafting) {
                            (true, true) => EditField::Both,
                            (true, false) => EditField::Start,
                            (false, true) => EditField::End,
                            (false, false) => field,
                        };
                        let next = match (field, current) {
                            (EditField::Both, _) => DateRange::new(first, second),
                            (EditField::Start, Some(current)) => {
                                DateRange::new(first, current.end().max(first))
                            }
                            (EditField::End, Some(current)) => {
                                DateRange::new(current.start().min(second), second)
                            }
                            (_, None) => return true,
                        };
                        if current != Some(next) {
                            let reason = ChangeReason::InputCommit;
                            let details =
                                ChangeDetails::new(reason, resolve_source(reason, source, None));
                            handler.call(Some(next), details.clone());
                            if details.is_canceled() {
                                return false;
                            }
                            if !controlled {
                                range.set(Some(next));
                            }
                        }
                        start_draft.set(None);
                        end_draft.set(None);
                        parse_failed.set(false);
                        month.set(YearMonth::from_date(next.start()));
                    }
                }
                true
            },
        )
    };

    let open_picker: Rc<dyn Fn(Option<ChangeSource>)> = {
        let controller = controller.clone();
        Rc::new(move |source: Option<ChangeSource>| {
            // 触发按钮与 Alt+ArrowDown 都是 trigger 激活，不是控制器调用。
            controller.open_pressed_with_source(source);
            if controller.is_open()
                && let Some(start) = range.get().map(|range| range.start()).or(today)
            {
                month.set(YearMonth::from_date(start));
            }
        })
    };

    let calendar_plan = {
        let mut calendar_options = RangeCalendarOptions::new()
            .locale(locale.clone())
            .month(CalendarMonth::Controlled(month))
            .direction(direction)
            .on_month_change(CalendarMonthHandler::new(move |next, _details| {
                month.set(next)
            }));
        if let Some(week_start) = week_start {
            calendar_options = calendar_options.week_start(week_start);
        }
        if let Some(min) = min {
            calendar_options = calendar_options.min(min);
        }
        if let Some(max) = max {
            calendar_options = calendar_options.max(max);
        }
        if let Some(predicate) = disabled_dates.clone() {
            calendar_options = calendar_options.disabled_dates(move |date| predicate(date));
        }
        if let Some(today) = today {
            calendar_options = calendar_options.today(today);
        }
        let grid_probe = Rc::new(Cell::new(None));
        calendar_options = calendar_options.grid_probe(Rc::clone(&grid_probe));
        let handler = on_change.clone();
        let calendar_handler =
            DateRangeHandler::new(move |next: Option<DateRange>, details: ChangeDetails| {
                handler.call(next, details.clone());
                if details.is_canceled() {
                    return;
                }
                if !controlled {
                    range.set(next);
                }
                start_draft.set(None);
                end_draft.set(None);
                parse_failed.set(false);
                if let Some(next) = next {
                    month.set(YearMonth::from_date(next.start()));
                }
            });
        let plan = mount_range_calendar(
            DateRangeValue::Controlled(range),
            calendar_handler,
            calendar_options,
        )?;
        (plan, grid_probe)
    };
    let (calendar_plan, grid_probe) = calendar_plan;

    let panel_ref = zenui_runtime::element_ref();
    let start_ref = zenui_runtime::element_ref();
    let end_ref = zenui_runtime::element_ref();

    let input_keydown = |field: EditField| -> Rc<dyn Fn(&mut KeyEvent)> {
        let controller = controller.clone();
        let commit = Rc::clone(&commit);
        let open_picker = Rc::clone(&open_picker);
        let read_only = read_only_value;
        let disabled = disabled_value;
        Rc::new(move |event: &mut KeyEvent| match event.key() {
            Key::Escape => match controller.sync_and_is_open() {
                Some(true) => {
                    if controller.panel_keydown(Key::Escape) {
                        event.consume();
                    }
                }
                Some(false)
                    if start_draft.get().is_some()
                        || end_draft.get().is_some()
                        || parse_failed.get() =>
                {
                    start_draft.set(None);
                    end_draft.set(None);
                    parse_failed.set(false);
                    event.consume();
                }
                Some(false) | None => {}
            },
            Key::Enter => {
                if commit(field, true, Some(ChangeSource::Keyboard))
                    && controller.sync_and_is_open() == Some(true)
                {
                    // Enter 提交了已输入的内容：关闭原因不是程序化调用。
                    controller
                        .close_with_source(ChangeReason::InputCommit, Some(ChangeSource::Keyboard));
                }
            }
            Key::ArrowDown
                if event.modifiers().alt()
                    && !event.modifiers().control()
                    && !event.modifiers().meta()
                    && !read_only.get()
                    && !disabled.get() =>
            {
                commit(field, false, Some(ChangeSource::Keyboard));
                open_picker(Some(ChangeSource::Keyboard));
                event.consume();
            }
            _ => {}
        })
    };
    let input_blur = |field: EditField| -> Rc<dyn Fn(&mut BlurEvent)> {
        let commit = Rc::clone(&commit);
        let read_only = read_only_value;
        let disabled = disabled_value;
        Rc::new(move |event: &mut BlurEvent| {
            if !read_only.get() && !disabled.get() {
                commit(
                    field,
                    false,
                    Some(ChangeSource::of_focus_origin(event.origin())),
                );
            }
        })
    };
    let start_keydown = input_keydown(EditField::Start);
    let end_keydown = input_keydown(EditField::End);
    let start_blur = input_blur(EditField::Start);
    let end_blur = input_blur(EditField::End);
    let trigger_click = {
        let controller = controller.clone();
        let commit = Rc::clone(&commit);
        let open_picker = Rc::clone(&open_picker);
        let read_only = read_only_value;
        let disabled = disabled_value;
        move |event: &mut ClickEvent| {
            if read_only.get() || disabled.get() {
                return;
            }
            let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
            commit(EditField::Both, false, source);
            match controller.sync_and_is_open() {
                Some(true) => controller.close_with_source(ChangeReason::TriggerPress, source),
                Some(false) => open_picker(source),
                None => {}
            }
        }
    };
    let panel_key = {
        let controller = controller.clone();
        move |event: &mut KeyEvent| {
            if controller.panel_keydown(event.key()) {
                event.consume();
            }
        }
    };
    let panel_key_bubble = {
        let controller = controller.clone();
        move |event: &mut KeyEvent| {
            if controller.panel_keydown(event.key()) {
                event.consume();
            }
        }
    };
    let open_read = controller.open_read();
    let dismiss = show(
        open_read.clone(),
        {
            let controller = controller.clone();
            move || {
                Ok(MountPlan::new(vec![crate::popover::outside_press_layer(
                    &controller,
                )]))
            }
        },
        None,
    );

    let token = controller.attach(start_ref, panel_ref, grid_probe.get());
    let mut cx = zenui_runtime::mount_cx()?;
    {
        let cleanup = controller.clone();
        cx.on_cleanup(move || cleanup.detach(token))?;
    }

    let trigger_label = Read::<String>::Static(trigger_label);
    let popup_label = Read::<String>::Static(popup_label);
    let trigger_disabled = {
        let read_only = read_only_value;
        let disabled = disabled_value;
        memo(move || read_only.get() || disabled.get())
    };

    let mut input_attrs = vec![
        semantic_label(Read::<String>::Static(start_label)),
        keyed_attr(
            "disabled",
            AttrKey::Disabled,
            Read::<bool>::from(disabled_value),
        ),
        semantic_state(AttrKey::ReadOnly, Read::<bool>::from(read_only_value)),
        on_input(move |event: &mut InputEvent| {
            start_draft.set(Some(event.value().to_owned()));
            parse_failed.set(false);
        }),
        on_keydown({
            let handler = Rc::clone(&start_keydown);
            move |event: &mut KeyEvent| handler(event)
        }),
        on_blur({
            let handler = Rc::clone(&start_blur);
            move |event: &mut BlurEvent| handler(event)
        }),
        // 起始输入框是始终存活的触发器；窗口事实槽挂在它上面。
        on_window_hidden({
            let controller = controller.clone();
            move |_event: &mut WindowHiddenEvent| controller.window_hidden()
        }),
        on_window_closed({
            let controller = controller.clone();
            move |_event: &mut WindowClosedEvent| controller.window_closed()
        }),
    ];
    if !placeholder.is_empty() {
        input_attrs.push(keyed_attr(
            "placeholder",
            AttrKey::Placeholder,
            Read::<String>::Static(placeholder.clone()),
        ));
    }
    input_attrs.push(keyed_attr(
        "value",
        AttrKey::Value,
        Read::<String>::from(start_display),
    ));
    let start_input = styled_element_with_ref(
        "text-input",
        start_ref,
        input_attrs,
        INPUT_STYLES.as_slice(),
        Vec::new(),
        Vec::new(),
    );

    let mut end_attrs = vec![
        semantic_label(Read::<String>::Static(end_label)),
        keyed_attr(
            "disabled",
            AttrKey::Disabled,
            Read::<bool>::from(disabled_value),
        ),
        semantic_state(AttrKey::ReadOnly, Read::<bool>::from(read_only_value)),
        on_input(move |event: &mut InputEvent| {
            end_draft.set(Some(event.value().to_owned()));
            parse_failed.set(false);
        }),
        on_keydown({
            let handler = Rc::clone(&end_keydown);
            move |event: &mut KeyEvent| handler(event)
        }),
        on_blur({
            let handler = Rc::clone(&end_blur);
            move |event: &mut BlurEvent| handler(event)
        }),
    ];
    if !placeholder.is_empty() {
        end_attrs.push(keyed_attr(
            "placeholder",
            AttrKey::Placeholder,
            Read::<String>::Static(placeholder),
        ));
    }
    end_attrs.push(keyed_attr(
        "value",
        AttrKey::Value,
        Read::<String>::from(end_display),
    ));
    let end_input = styled_element_with_ref(
        "text-input",
        end_ref,
        end_attrs,
        INPUT_STYLES.as_slice(),
        Vec::new(),
        Vec::new(),
    );

    let trigger = styled_element(
        "button",
        vec![
            semantic_label(trigger_label),
            semantic_state(AttrKey::Expanded, open_read.clone()),
            semantic_relation(AttrKey::Controls, panel_ref),
            keyed_attr(
                "disabled",
                AttrKey::Disabled,
                Read::<bool>::from(trigger_disabled),
            ),
            on_click(trigger_click),
        ],
        TRIGGER_STYLES.as_slice(),
        Vec::new(),
        vec![styled_element(
            "icon",
            vec![zenui_view::attr("name", "calendar")],
            ICON_STYLES.as_slice(),
            Vec::new(),
            Vec::new(),
        )],
    );

    let mut root_children = Vec::with_capacity(6);
    root_children.push(styled_element(
        "text",
        Vec::new(),
        LABEL_STYLES.as_slice(),
        Vec::new(),
        vec![zenui_view::PlanNode::Text(Read::<String>::Static(
            label.clone(),
        ))],
    ));
    if !description.is_empty() {
        root_children.push(styled_element(
            "text",
            Vec::new(),
            DESCRIPTION_STYLES.as_slice(),
            Vec::new(),
            vec![zenui_view::PlanNode::Text(Read::<String>::Static(
                description,
            ))],
        ));
    }
    root_children.push(styled_element(
        "view",
        Vec::new(),
        ROW_STYLES.as_slice(),
        Vec::new(),
        vec![start_input, end_input, trigger],
    ));
    root_children.push(show(
        parse_failed,
        {
            let error_text = parse_error;
            move || {
                let attrs = vec![semantic_role(Role::Alert)];
                Ok(MountPlan::new(vec![styled_element(
                    "text",
                    attrs,
                    ERROR_STYLES.as_slice(),
                    vec![style_color(Read::Static(Color::Token(
                        ColorToken::Destructive,
                    )))],
                    vec![zenui_view::PlanNode::Text(Read::<String>::Static(
                        error_text.clone(),
                    ))],
                )]))
            }
        },
        None,
    ));
    root_children.push(dismiss);
    let panel = SurfacePanel::new(PANEL_STYLES.as_slice())
        .with_ref(panel_ref)
        .attr(semantic_role(Role::Group))
        .attr(semantic_label(popup_label))
        .focus_root()
        .attr(zenui_view::on_focus(
            |_event: &mut zenui_runtime::FocusEvent| {},
        ))
        .attr(on_keydown(panel_key))
        .attr(zenui_view::on_keydown_bubble(panel_key_bubble))
        .children(calendar_plan.into_nodes());
    let overlay = AnchoredSurface::new(
        controller.clone(),
        start_ref,
        open_read,
        side,
        align,
        Read::Static(String::from("4")),
        None,
        OVERLAY_STYLES.as_slice(),
    )
    .overlay(panel);
    root_children.push(overlay);

    Ok(MountPlan::new(vec![styled_element(
        "view",
        vec![
            semantic_role(Role::Group),
            semantic_label(Read::<String>::Static(label)),
        ],
        ROOT_STYLES.as_slice(),
        Vec::new(),
        root_children,
    )]))
}
