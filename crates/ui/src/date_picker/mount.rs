//! DatePicker 的挂载：文本提交策略、日历弹层与字段组合。
//!
//! 文本是组件自己的草稿信号；只有提交（Enter、失焦、日历按钮、Alt+Down）
//! 才解析并写回日期。解析失败保留原文并让字段进入无效状态，不回退、截断或
//! 夹取。日期本身可以是受控 signal：输入与日历手势都只提案，父级写回后
//! 显示与日历收敛。打开状态、外点/Escape 关闭与关闭后的焦点恢复由 C05
//! 弹层栈拥有；组件只把触发按钮、输入框与日历面板接到同一个控制器上。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::LazyLock;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};
use zenui_behavior::locale::CivilDate;
use zenui_behavior::locale::calendar::YearMonth;
use zenui_runtime::{
    BlurEvent, ClickEvent, InputEvent, Key, KeyEvent, MountError, MountPlan, MountResult, Read,
    Signal, WindowClosedEvent, WindowHiddenEvent, memo, mount_cx, signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{
    keyed_attr, on_blur, on_click, on_input, on_keydown, on_window_closed, on_window_hidden,
    semantic_label, semantic_relation, semantic_role, semantic_state, show, styled_element,
};

use super::options::{DatePickerHandler, DatePickerOpen, DatePickerOptions, DatePickerValue};
use super::policy::{ParsedDate, format_date, parse_typed};
use crate::calendar::controller::date_enabled;
use crate::calendar::{
    CalendarHandler, CalendarMonth, CalendarMonthHandler, CalendarOptions, CalendarValue,
};
use crate::field::FieldFlag;
use crate::field::mount::{FieldSpec, mount_field, require_label, text_input_plan};
use crate::overlay_shell::{AnchoredSurface, SurfacePanel};
use crate::popover::{
    PopoverChangeHandler, PopoverController, PopoverOpen, PopoverOptions, PopoverTrigger,
};

const ROOT_CLASSES: &str = "flex flex-col";
const ROW_CLASSES: &str = "flex flex-row items-center gap-1";
const TRIGGER_CLASSES: &str = "w-8 h-8 flex flex-row items-center justify-center rounded-sm bg-control text-default hover:bg-control-hover focus-visible:ring outline-offset-2 disabled:opacity-50 disabled:text-disabled";
const ICON_CLASSES: &str = "w-4 h-4";
const PANEL_CLASSES: &str =
    "flex flex-col gap-2 bg-surface text-default border border-default rounded-md shadow-lg p-2";
const OVERLAY_CLASSES: &str = "z-overlay";

static ROOT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROOT_CLASSES));
static ROW_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ROW_CLASSES));
static TRIGGER_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(TRIGGER_CLASSES));
static ICON_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ICON_CLASSES));
static PANEL_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(PANEL_CLASSES));
static OVERLAY_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(OVERLAY_CLASSES));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal date picker class literal {classes:?}: {errors:?}")
    })
}

/// 挂载日期选择器。
pub(crate) fn mount_date_picker(
    label: String,
    value: DatePickerValue,
    on_change: DatePickerHandler,
    options: DatePickerOptions,
) -> MountResult<MountPlan> {
    let name = "DatePicker";
    require_label(&label, name)?;
    let DatePickerOptions {
        field,
        locale,
        week_start,
        min,
        max,
        disabled_dates,
        today,
        direction,
        open: open_source,
        on_open_change,
        placeholder,
        trigger_label,
        popup_label,
        parse_error,
        side,
        align,
    } = options;
    if let (Some(min), Some(max)) = (min, max)
        && min > max
    {
        return Err(MountError::Component(name));
    }
    let (date, controlled): (Signal<Option<CivilDate>>, bool) = match value {
        DatePickerValue::Uncontrolled(date) => (signal(date), false),
        DatePickerValue::Controlled(signal) => (signal, true),
    };
    if let Some(initial) = date.get()
        && !date_enabled(initial, min, max, &disabled_dates)
    {
        return Err(MountError::Component(name));
    }
    let initial_month = date
        .get()
        .or(today)
        .map(YearMonth::from_date)
        .unwrap_or_else(|| {
            YearMonth::from_ym(1970, 1).expect("1970-01 is inside the supported year range")
        });
    let month = signal(initial_month);
    let draft: Signal<Option<String>> = signal(None);
    let parse_failed = signal(false);
    let display_locale = locale.clone();
    // 编辑器显示“草稿优先，否则已提交日期”的派生文本：受控日期被父级
    // 外部写入时无需额外事件就能更新编辑器；每次 input 事件都会改变这个
    // memo 的输出，因此编辑器仍能在同一 turn 结算本次本地编辑。
    let display = memo(move || match draft.get() {
        Some(text) => text,
        None => format_date(&display_locale, date.get()),
    });
    let filled = memo(move || !display.get().trim().is_empty());
    let app_invalid = field.invalid_flag().clone();
    let read_only = field.read_only_flag().clone();
    let disabled = field.disabled_flag().clone();
    let spec = FieldSpec::new(name, label, &field)
        .with_filled(FieldFlag::Memo(filled))
        .with_invalid(FieldFlag::Memo(memo(move || {
            app_invalid.value_or(false) || parse_failed.get()
        })))
        .with_error_fallback(parse_error);

    let popover_options = {
        let open = match open_source {
            DatePickerOpen::Uncontrolled(open) => PopoverOpen::Uncontrolled(open),
            DatePickerOpen::Controlled(signal) => PopoverOpen::Controlled(signal),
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

    let commit: Rc<dyn Fn(Option<ChangeSource>) -> bool> = {
        let provider = locale.clone();
        let handler = on_change.clone();
        let disabled_dates = disabled_dates.clone();
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        Rc::new(move |source: Option<ChangeSource>| {
            if read_only.value_or(true) || disabled.value_or(true) {
                return false;
            }
            let text = display.get();
            let current = date.get();
            match parse_typed(&provider, &text) {
                ParsedDate::Empty => {
                    if current.is_some() {
                        let reason = ChangeReason::InputCommit;
                        let details =
                            ChangeDetails::new(reason, resolve_source(reason, source, None));
                        handler.call(None, details.clone());
                        if details.is_canceled() {
                            return false;
                        }
                        if !controlled {
                            date.set(None);
                        }
                    }
                    draft.set(None);
                    parse_failed.set(false);
                    true
                }
                ParsedDate::Date(parsed) if date_enabled(parsed, min, max, &disabled_dates) => {
                    if current != Some(parsed) {
                        let reason = ChangeReason::InputCommit;
                        let details =
                            ChangeDetails::new(reason, resolve_source(reason, source, None));
                        handler.call(Some(parsed), details.clone());
                        if details.is_canceled() {
                            return false;
                        }
                        if !controlled {
                            date.set(Some(parsed));
                        }
                    }
                    draft.set(None);
                    parse_failed.set(false);
                    month.set(YearMonth::from_date(parsed));
                    true
                }
                ParsedDate::Date(_) | ParsedDate::Invalid => {
                    parse_failed.set(true);
                    true
                }
            }
        })
    };

    let open_picker: Rc<dyn Fn(Option<ChangeSource>)> = {
        let controller = controller.clone();
        Rc::new(move |source: Option<ChangeSource>| {
            // 触发按钮与 Alt+ArrowDown 都是 trigger 激活，不是控制器调用。
            controller.open_pressed_with_source(source);
            if controller.is_open()
                && let Some(target) = date.get().or(today)
            {
                month.set(YearMonth::from_date(target));
            }
        })
    };

    let calendar_plan = {
        let mut calendar_options = CalendarOptions::new()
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
        let close = controller.clone();
        let handler = on_change.clone();
        let calendar_handler =
            CalendarHandler::new(move |selected: Option<CivilDate>, details: ChangeDetails| {
                handler.call(selected, details.clone());
                if details.is_canceled() {
                    return;
                }
                if !controlled {
                    date.set(selected);
                }
                draft.set(None);
                parse_failed.set(false);
                if let Some(selected) = selected {
                    month.set(YearMonth::from_date(selected));
                }
                // 在日历里选一天就是选中一个集合成员：沿用点击/键盘来源，不是程序化调用。
                close.close_with_source(ChangeReason::ItemPress, Some(details.source()));
            });
        let plan = crate::calendar::mount_calendar(
            CalendarValue::Controlled(date),
            calendar_handler,
            calendar_options,
        )?;
        (plan, grid_probe)
    };
    let (calendar_plan, grid_probe) = calendar_plan;

    let panel_ref = zenui_runtime::element_ref();

    let input_keydown = {
        let controller = controller.clone();
        let commit = Rc::clone(&commit);
        let open_picker = Rc::clone(&open_picker);
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        move |event: &mut KeyEvent| match event.key() {
            Key::Escape => match controller.sync_and_is_open() {
                Some(true) => {
                    if controller.panel_keydown(Key::Escape) {
                        event.consume();
                    }
                }
                Some(false) if draft.get().is_some() || parse_failed.get() => {
                    draft.set(None);
                    parse_failed.set(false);
                    event.consume();
                }
                Some(false) | None => {}
            },
            Key::Enter => {
                if commit(Some(ChangeSource::Keyboard))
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
                    && !read_only.value_or(true)
                    && !disabled.value_or(true) =>
            {
                commit(Some(ChangeSource::Keyboard));
                open_picker(Some(ChangeSource::Keyboard));
                event.consume();
            }
            _ => {}
        }
    };
    let input_blur = {
        let commit = Rc::clone(&commit);
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        move |event: &mut BlurEvent| {
            // 禁用是编辑门：编辑中被禁用/只读时，失焦不提交未确认文本。
            if !read_only.value_or(true) && !disabled.value_or(true) {
                commit(Some(ChangeSource::of_focus_origin(event.origin())));
            }
        }
    };
    let trigger_click = {
        let controller = controller.clone();
        let commit = Rc::clone(&commit);
        let open_picker = Rc::clone(&open_picker);
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        move |event: &mut ClickEvent| {
            if read_only.value_or(true) || disabled.value_or(true) {
                return;
            }
            let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
            commit(source);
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

    let trigger_label = Read::<String>::Static(trigger_label);
    let popup_label = Read::<String>::Static(popup_label);
    let trigger_disabled = {
        let read_only = read_only.clone();
        let disabled = disabled.clone();
        memo(move || read_only.value_or(true) || disabled.value_or(true))
    };

    mount_field(spec, move |context| {
        // 字段的控件引用就是输入框；弹层的事件触发器与焦点恢复目标都用它。
        let input_ref = context.control();
        let token = controller.attach(input_ref, panel_ref, grid_probe.get());
        let mut cx = mount_cx()?;
        {
            let cleanup = controller.clone();
            cx.on_cleanup(move || cleanup.detach(token))?;
        }

        let mut input_attrs = Vec::with_capacity(8);
        input_attrs.push(keyed_attr(
            "value",
            AttrKey::Value,
            Read::<String>::from(display),
        ));
        if !placeholder.is_empty() {
            input_attrs.push(keyed_attr(
                "placeholder",
                AttrKey::Placeholder,
                Read::<String>::Static(placeholder),
            ));
        }
        input_attrs.push(on_input(move |event: &mut InputEvent| {
            draft.set(Some(event.value().to_owned()));
            parse_failed.set(false);
        }));
        input_attrs.push(on_keydown(input_keydown));
        input_attrs.push(on_blur(input_blur));
        // 输入框是始终存活的触发器；窗口隐藏/关闭事实挂在它上面，和
        // Popover 的触发器槽保持同一生命周期。
        input_attrs.push(on_window_hidden({
            let controller = controller.clone();
            move |_event: &mut WindowHiddenEvent| controller.window_hidden()
        }));
        input_attrs.push(on_window_closed({
            let controller = controller.clone();
            move |_event: &mut WindowClosedEvent| controller.window_closed()
        }));
        let input = text_input_plan(&context, input_attrs, Vec::new());

        let trigger = styled_element(
            "button",
            vec![
                semantic_label(trigger_label.clone()),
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
        let row = styled_element(
            "view",
            Vec::new(),
            ROW_STYLES.as_slice(),
            Vec::new(),
            vec![input, trigger],
        );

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
            input_ref,
            open_read,
            side,
            align,
            Read::Static(String::from("4")),
            None,
            OVERLAY_STYLES.as_slice(),
        )
        .overlay(panel);
        Ok(MountPlan::new(vec![styled_element(
            "view",
            Vec::new(),
            ROOT_STYLES.as_slice(),
            Vec::new(),
            vec![dismiss, row, overlay],
        )]))
    })
}
