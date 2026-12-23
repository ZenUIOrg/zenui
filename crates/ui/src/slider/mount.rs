//! 滑块与范围滑块的挂载：行为宿主、值来源、可见树与语义投影。
//!
//! 两个组件共享同一份挂载实现：轨道、填充、thumb、刻度、值文本与语义属性
//! 只在数量与命名上不同。可交互元素（单值轨道或两个范围 thumb）承载
//! `slider` 角色、值范围语义与 `input` 动作；装饰性结构标记为 `spacer`，
//! 不进入辅助功能树。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::drag::{
    SliderBehavior, SliderConfig, SliderMode, SliderThumb, SliderValues, ValueRange,
};
use zenui_behavior::kernel::{Behavior, BehaviorHost};
use zenui_runtime::{
    ElementRef, Memo, MountError, MountPlan, MountResult, Read, Signal, element_ref, memo,
    mount_cx, signal,
};
use zenui_style::Length;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Attr, PlanNode, keyed_attr, on_blur, on_focus, on_input, on_keydown, on_pointer_cancel,
    on_pointer_down, on_pointer_move, on_pointer_up, semantic_label, semantic_relation,
    semantic_role, semantic_state, semantic_text,
};

use super::adapter::{
    Callbacks, FocusTarget, SliderAdapter, ValueModel, blur_handler, focus_handler,
    focus_proxy_handler, input_handler, key_handler, pointer_handler,
};
use super::props::{RangeSliderValue, SliderOptions, SliderOrientation, SliderValue};

/// thumb 的可见尺寸（逻辑点）。
const THUMB_SIZE: f32 = 12.0;
/// 轨道厚度（逻辑点）。
const TRACK_THICKNESS: f32 = 16.0;
/// 轨道线条厚度（逻辑点）。
const RAIL_THICKNESS: f32 = 4.0;
/// 刻度条厚度（逻辑点）。
const TICK_STRIP: f32 = 6.0;
/// 刻度数量上限；更多刻度只是视觉噪声。
const MAX_TICKS: u32 = 64;

/// 组件传给共享挂载实现的值来源。
pub(super) enum ValueProp {
    /// 单值滑块。
    Single(SliderValue),
    /// 范围滑块。
    Range(RangeSliderValue),
}

/// 一次挂载的完整输入。
pub(super) struct SliderSpec {
    /// 组件名；挂载错误使用同一标签。
    pub name: &'static str,
    /// 可访问名称。
    pub label: String,
    /// 值形态。
    pub mode: SliderMode,
    /// 值范围。
    pub range: ValueRange,
    /// 值来源。
    pub value: ValueProp,
    /// 共享选项。
    pub options: SliderOptions,
    /// 变化与结束回调。
    pub callbacks: Callbacks,
    /// 范围 thumb 名称；单值只使用第一个。
    pub thumb_labels: [String; 2],
}

/// 外部值来源；挂载后转成 [`ValueModel`]。
enum Source {
    Local,
    SignalSingle(Signal<f64>),
    MemoSingle(Memo<f64>),
    SignalRange(Signal<(f64, f64)>),
    MemoRange(Memo<(f64, f64)>),
}

/// 挂载两个组件之一的完整界面。
pub(super) fn mount_slider(spec: SliderSpec) -> MountResult<MountPlan> {
    let SliderSpec {
        name,
        label,
        mode,
        range,
        value,
        options,
        callbacks,
        thumb_labels,
    } = spec;
    let orientation = options.get_orientation();
    let axis = orientation.axis();
    let direction = options.get_direction();
    let track_length = options.get_track_length();
    if !track_length.is_finite() || track_length <= 0.0 {
        return Err(MountError::Component(name));
    }
    let disabled = options.get_disabled().clone();
    let read_only = options.get_read_only().clone();
    let gesture_active = signal(false);

    let (initial_raw, source) = match value {
        ValueProp::Single(SliderValue::Uncontrolled(value)) => {
            (SliderValues::Single(value), Source::Local)
        }
        ValueProp::Single(SliderValue::Controlled(signal)) => (
            SliderValues::Single(signal.get()),
            Source::SignalSingle(signal),
        ),
        ValueProp::Single(SliderValue::Computed(memo)) => {
            (SliderValues::Single(memo.get()), Source::MemoSingle(memo))
        }
        ValueProp::Range(RangeSliderValue::Uncontrolled { lower, upper }) => {
            (SliderValues::Range { lower, upper }, Source::Local)
        }
        ValueProp::Range(RangeSliderValue::Controlled(signal)) => {
            let (lower, upper) = signal.get();
            (
                SliderValues::Range { lower, upper },
                Source::SignalRange(signal),
            )
        }
        ValueProp::Range(RangeSliderValue::Computed(memo)) => {
            let (lower, upper) = memo.get();
            (
                SliderValues::Range { lower, upper },
                Source::MemoRange(memo),
            )
        }
    };

    let track = element_ref();
    let range_mode = mode == SliderMode::Range;
    // 单值滑块也有独立的 thumb 元素：指针捕获目标是未禁用的轨道容器，
    // 禁用语义只落在可聚焦的 slider 节点上，运行时不因此丢弃进行中的捕获，
    // 适配器才有机会把行为收束到取消。
    let single_thumb = element_ref();
    let lower_thumb = if range_mode {
        element_ref()
    } else {
        single_thumb
    };
    let upper_thumb = if range_mode {
        element_ref()
    } else {
        single_thumb
    };
    let lower_value_text = element_ref();
    let upper_value_text = if range_mode {
        element_ref()
    } else {
        lower_value_text
    };

    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let config = SliderConfig::new(axis, direction).with_page_steps(options.get_page_steps());
    let enabled = !disabled.value_or(true);
    let initial_read_only = read_only.value_or(true);
    let behavior = match mode {
        SliderMode::Single => SliderBehavior::single(track, range, initial_raw.lower())
            .with_config(config)
            .enabled(enabled)
            .read_only(initial_read_only),
        SliderMode::Range => {
            SliderBehavior::range(track, range, initial_raw.lower(), initial_raw.upper())
                .with_config(config)
                .enabled(enabled)
                .read_only(initial_read_only)
        }
    };
    let initial_values = Behavior::initial(&behavior).values();
    let key = host
        .start(behavior)
        .map_err(|_| MountError::Setup("slider behavior host is stopped or exhausted"))?;

    let model = match source {
        Source::Local => ValueModel::Local(signal(initial_values)),
        Source::SignalSingle(signal) => ValueModel::SignalSingle(signal),
        Source::MemoSingle(memo) => ValueModel::MemoSingle(memo),
        Source::SignalRange(signal) => ValueModel::SignalRange(signal),
        Source::MemoRange(memo) => ValueModel::MemoRange(memo),
    };
    let display = {
        let model = model.clone();
        memo(move || model.normalized(range, mode))
    };

    let focus = if range_mode {
        FocusTarget::Range {
            lower: lower_thumb,
            upper: upper_thumb,
        }
    } else {
        FocusTarget::Single(single_thumb)
    };
    let slot = Rc::new(RefCell::new(SliderAdapter::new(
        host,
        key,
        mode,
        range,
        axis,
        direction,
        model,
        callbacks,
        focus,
        disabled.clone(),
        read_only.clone(),
        gesture_active,
    )));

    let disabled_read = {
        let disabled = disabled.clone();
        memo(move || disabled.value_or(true))
    };
    let read_only_read = {
        let read_only = read_only.clone();
        memo(move || read_only.value_or(true))
    };
    // 轨道容器在拖拽期间保持启用，宿主才不会在适配器看到取消事件之前
    // 丢弃指针捕获；空闲时的禁用投影落到轨道上，press/pointer 都不再进入。
    let track_disabled = {
        let disabled = disabled.clone();
        memo(move || disabled.value_or(true) && !gesture_active.get())
    };

    let value_numbers = [
        endpoint_number(display, Endpoint::Lower),
        endpoint_number(display, Endpoint::Upper),
    ];
    let value_texts = [
        endpoint_text(display, Endpoint::Lower, options.clone(), range.step()),
        endpoint_text(display, Endpoint::Upper, options.clone(), range.step()),
    ];

    let thumb_count = if range_mode { 2.0 } else { 1.0 };
    let usable = (track_length - thumb_count * THUMB_SIZE).max(0.0);
    let fills = [
        endpoint_fill(display, range, Endpoint::Lower, usable),
        endpoint_fill(display, range, Endpoint::Upper, usable),
    ];
    let selected = selected_fill(display, range, usable);

    let plan = build_plan(PlanInputs {
        mode,
        orientation,
        label,
        range,
        track_length,
        tick_count: options.get_ticks().min(MAX_TICKS),
        track,
        single_thumb,
        lower_thumb,
        upper_thumb,
        lower_value_text,
        upper_value_text,
        value_numbers,
        value_texts,
        fills,
        selected,
        thumb_labels,
        disabled_read,
        read_only_read,
        track_disabled,
        slot,
    });
    Ok(MountPlan::new(vec![plan]))
}

/// thumb 端点。
#[derive(Clone, Copy)]
enum Endpoint {
    Lower,
    Upper,
}

fn endpoint_value(values: SliderValues, endpoint: Endpoint) -> f64 {
    match endpoint {
        Endpoint::Lower => values.lower(),
        Endpoint::Upper => values.upper(),
    }
}

/// `value` 数据属性：可被 `range_value_of` 解析的数值文本。
fn endpoint_number(values: Memo<SliderValues>, endpoint: Endpoint) -> Memo<String> {
    memo(move || endpoint_value(values.get(), endpoint).to_string())
}

/// 可见文本与描述的格式化输出。
fn endpoint_text(
    values: Memo<SliderValues>,
    endpoint: Endpoint,
    options: SliderOptions,
    step: f64,
) -> Memo<String> {
    memo(move || options.format_value(endpoint_value(values.get(), endpoint), step))
}

/// 从最小值一侧到 thumb 的填充长度。
fn endpoint_fill(
    values: Memo<SliderValues>,
    range: ValueRange,
    endpoint: Endpoint,
    usable: f32,
) -> Memo<Length> {
    memo(move || {
        let fraction = range.fraction(endpoint_value(values.get(), endpoint));
        Length::px((fraction * f64::from(usable)) as f32)
    })
}

/// 两个端点之间的选中段长度。
fn selected_fill(values: Memo<SliderValues>, range: ValueRange, usable: f32) -> Memo<Length> {
    memo(move || {
        let values = values.get();
        let lower = range.fraction(values.lower());
        let upper = range.fraction(values.upper());
        Length::px(((upper - lower).max(0.0) * f64::from(usable)) as f32)
    })
}

/// 已解析的树输入；把挂载期创建的值集中传递，避免构造顺序泄漏到布局代码。
struct PlanInputs {
    mode: SliderMode,
    orientation: SliderOrientation,
    label: String,
    range: ValueRange,
    track_length: f32,
    tick_count: u32,
    track: ElementRef,
    single_thumb: ElementRef,
    lower_thumb: ElementRef,
    upper_thumb: ElementRef,
    lower_value_text: ElementRef,
    upper_value_text: ElementRef,
    value_numbers: [Memo<String>; 2],
    value_texts: [Memo<String>; 2],
    fills: [Memo<Length>; 2],
    selected: Memo<Length>,
    thumb_labels: [String; 2],
    disabled_read: Memo<bool>,
    read_only_read: Memo<bool>,
    track_disabled: Memo<bool>,
    slot: Rc<RefCell<SliderAdapter>>,
}

fn build_plan(inputs: PlanInputs) -> PlanNode {
    let PlanInputs {
        mode,
        orientation,
        label,
        range,
        track_length,
        tick_count,
        track,
        single_thumb,
        lower_thumb,
        upper_thumb,
        lower_value_text,
        upper_value_text,
        value_numbers,
        value_texts,
        fills,
        selected,
        thumb_labels,
        disabled_read,
        read_only_read,
        track_disabled,
        slot,
    } = inputs;
    let vertical = orientation == SliderOrientation::Vertical;
    let range_mode = mode == SliderMode::Range;

    let ticks = ticks_node(tick_count, orientation, track_length);
    let track_node = if range_mode {
        range_track(
            orientation,
            range,
            track,
            lower_thumb,
            upper_thumb,
            lower_value_text,
            upper_value_text,
            &value_numbers,
            &fills,
            &selected,
            &thumb_labels,
            disabled_read,
            read_only_read,
            track_disabled,
            track_length,
            Rc::clone(&slot),
        )
    } else {
        single_track(
            orientation,
            range,
            &label,
            track,
            single_thumb,
            lower_value_text,
            &value_numbers,
            &fills,
            disabled_read,
            read_only_read,
            track_disabled,
            track_length,
            Rc::clone(&slot),
        )
    };

    let mut outer_children = Vec::new();
    if vertical {
        let mut row = Vec::new();
        if let Some(ticks) = ticks {
            row.push(ticks);
        }
        row.push(track_node);
        outer_children.push(crate::ui_element(
            "view",
            vec![semantic_role(Role::Spacer)],
            row_styles(),
            Vec::new(),
            row,
        ));
    } else {
        if let Some(ticks) = ticks {
            outer_children.push(ticks);
        }
        outer_children.push(track_node);
    }
    if range_mode {
        outer_children.push(range_value_row(
            track_length,
            lower_value_text,
            upper_value_text,
            &value_texts,
        ));
    } else {
        outer_children.push(single_value_text(lower_value_text, &value_texts[0]));
    }

    if range_mode {
        let attrs = vec![
            semantic_role(Role::Group),
            semantic_label(Read::Static(label)),
        ];
        crate::ui_element("view", attrs, column_styles(), Vec::new(), outer_children)
    } else {
        crate::ui_element(
            "view",
            vec![semantic_role(Role::Spacer)],
            column_styles(),
            Vec::new(),
            outer_children,
        )
    }
}

/// 单值滑块：轨道容器承载指针会话，thumb 是唯一可交互的 slider 节点。
#[allow(
    clippy::too_many_arguments,
    reason = "the track is assembled once per mode; grouping the fields into another struct would only move the same list"
)]
fn single_track(
    orientation: SliderOrientation,
    range: ValueRange,
    label: &str,
    track: ElementRef,
    thumb: ElementRef,
    value_text: ElementRef,
    value_numbers: &[Memo<String>; 2],
    fills: &[Memo<Length>; 2],
    disabled_read: Memo<bool>,
    read_only_read: Memo<bool>,
    track_disabled: Memo<bool>,
    track_length: f32,
    slot: Rc<RefCell<SliderAdapter>>,
) -> PlanNode {
    let vertical = orientation == SliderOrientation::Vertical;
    let inline = if vertical {
        vec![
            zenui_view::style_css("width", Read::Static(Length::px(TRACK_THICKNESS))),
            zenui_view::style_css("height", Read::Static(Length::px(track_length))),
        ]
    } else {
        vec![
            zenui_view::style_css("width", Read::Static(Length::px(track_length))),
            zenui_view::style_css("height", Read::Static(Length::px(TRACK_THICKNESS))),
        ]
    };

    let fill_node = crate::ui_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        if vertical {
            fill_vertical_styles()
        } else {
            fill_styles()
        },
        vec![if vertical {
            zenui_view::style_css("height", Read::from(fills[0]))
        } else {
            zenui_view::style_css("width", Read::from(fills[0]))
        }],
        Vec::new(),
    );
    let thumb_node = interactive_thumb(
        None,
        Some(label),
        thumb,
        value_text,
        &value_numbers[0],
        range,
        orientation,
        disabled_read,
        read_only_read,
        Rc::clone(&slot),
    );
    let rail = crate::ui_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        if vertical {
            rail_vertical_styles()
        } else {
            rail_styles()
        },
        Vec::new(),
        Vec::new(),
    );
    let mut children = vec![fill_node, thumb_node, rail];
    if vertical {
        children.reverse();
    }
    crate::ui_element_with_ref(
        "view",
        track,
        track_attrs(&slot, track_disabled),
        if vertical {
            track_vertical_styles()
        } else {
            track_styles()
        },
        inline,
        children,
    )
}

/// 轨道容器：承载指针会话与 press intent 的焦点代理。
///
/// 宿主只把焦点放在命中节点的最近可聚焦祖先上；轨道因此注册焦点/失焦
/// 处理器并移出 Tab 顺序（`tab-index=-1`），由焦点处理器转给活动 thumb。
/// 角色是 `spacer`：辅助功能树跳过这个技术性节点。
fn track_attrs(slot: &Rc<RefCell<SliderAdapter>>, track_disabled: Memo<bool>) -> Vec<Attr> {
    vec![
        semantic_role(Role::Spacer),
        keyed_attr("disabled", AttrKey::Disabled, Read::from(track_disabled)),
        keyed_attr(
            "tab-index",
            AttrKey::TabIndex,
            Read::Static("-1".to_owned()),
        ),
        on_pointer_down(pointer_handler(Rc::clone(slot))),
        on_pointer_move(pointer_handler(Rc::clone(slot))),
        on_pointer_up(pointer_handler(Rc::clone(slot))),
        on_pointer_cancel(pointer_handler(Rc::clone(slot))),
        on_focus(focus_proxy_handler(Rc::clone(slot))),
        on_blur(blur_handler(Rc::clone(slot))),
    ]
}

/// 范围滑块：轨道是装饰容器，两个 thumb 是可交互元素。
#[allow(
    clippy::too_many_arguments,
    reason = "the range track is assembled once; the inputs are the memo set created above"
)]
fn range_track(
    orientation: SliderOrientation,
    range: ValueRange,
    track: ElementRef,
    lower_thumb: ElementRef,
    upper_thumb: ElementRef,
    lower_value_text: ElementRef,
    upper_value_text: ElementRef,
    value_numbers: &[Memo<String>; 2],
    fills: &[Memo<Length>; 2],
    selected: &Memo<Length>,
    thumb_labels: &[String; 2],
    disabled_read: Memo<bool>,
    read_only_read: Memo<bool>,
    track_disabled: Memo<bool>,
    track_length: f32,
    slot: Rc<RefCell<SliderAdapter>>,
) -> PlanNode {
    let vertical = orientation == SliderOrientation::Vertical;
    let attrs = track_attrs(&slot, track_disabled);
    let track_inline = if vertical {
        vec![
            zenui_view::style_css("width", Read::Static(Length::px(TRACK_THICKNESS))),
            zenui_view::style_css("height", Read::Static(Length::px(track_length))),
        ]
    } else {
        vec![
            zenui_view::style_css("width", Read::Static(Length::px(track_length))),
            zenui_view::style_css("height", Read::Static(Length::px(TRACK_THICKNESS))),
        ]
    };

    let lower_fill = crate::ui_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        if vertical {
            muted_fill_vertical_styles()
        } else {
            muted_fill_styles()
        },
        vec![if vertical {
            zenui_view::style_css("height", Read::from(fills[0]))
        } else {
            zenui_view::style_css("width", Read::from(fills[0]))
        }],
        Vec::new(),
    );
    let selected_fill = crate::ui_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        if vertical {
            fill_vertical_styles()
        } else {
            fill_styles()
        },
        vec![if vertical {
            zenui_view::style_css("height", Read::from(*selected))
        } else {
            zenui_view::style_css("width", Read::from(*selected))
        }],
        Vec::new(),
    );
    let rail = crate::ui_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        if vertical {
            rail_vertical_styles()
        } else {
            rail_styles()
        },
        Vec::new(),
        Vec::new(),
    );

    let lower = interactive_thumb(
        Some(SliderThumb::Lower),
        Some(&thumb_labels[0]),
        lower_thumb,
        lower_value_text,
        &value_numbers[0],
        range,
        orientation,
        disabled_read,
        read_only_read,
        Rc::clone(&slot),
    );
    let upper = interactive_thumb(
        Some(SliderThumb::Upper),
        Some(&thumb_labels[1]),
        upper_thumb,
        upper_value_text,
        &value_numbers[1],
        range,
        orientation,
        disabled_read,
        read_only_read,
        slot,
    );
    let mut children = vec![lower_fill, lower, selected_fill, upper, rail];
    if vertical {
        children.reverse();
    }
    crate::ui_element_with_ref(
        "view",
        track,
        attrs,
        if vertical {
            track_vertical_styles()
        } else {
            track_styles()
        },
        track_inline,
        children,
    )
}

/// 可聚焦的 slider 节点：单值滑块与范围 thumb 共用。
#[allow(
    clippy::too_many_arguments,
    reason = "the single thumb and the two range thumbs share one builder; the endpoint is the only extra input"
)]
fn interactive_thumb(
    thumb: Option<SliderThumb>,
    name: Option<&str>,
    element: ElementRef,
    value_text: ElementRef,
    value_number: &Memo<String>,
    range: ValueRange,
    orientation: SliderOrientation,
    disabled_read: Memo<bool>,
    read_only_read: Memo<bool>,
    slot: Rc<RefCell<SliderAdapter>>,
) -> PlanNode {
    let mut attrs = semantic_attrs(
        *value_number,
        range,
        orientation,
        disabled_read,
        read_only_read,
        value_text,
        name,
    );
    attrs.push(on_focus(focus_handler(Rc::clone(&slot), thumb)));
    attrs.push(on_blur(blur_handler(Rc::clone(&slot))));
    attrs.push(on_keydown(key_handler(Rc::clone(&slot), thumb)));
    attrs.push(on_input(input_handler(Rc::clone(&slot), thumb)));
    crate::ui_element_with_ref(
        "view",
        element,
        attrs,
        thumb_styles(),
        thumb_size_styles(),
        Vec::new(),
    )
}

/// 可交互元素共享的语义：角色、名称、值、范围、方向与只读状态。
fn semantic_attrs(
    value_number: Memo<String>,
    range: ValueRange,
    orientation: SliderOrientation,
    disabled_read: Memo<bool>,
    read_only_read: Memo<bool>,
    value_text: ElementRef,
    name: Option<&str>,
) -> Vec<Attr> {
    let mut attrs = vec![semantic_role(Role::Slider)];
    if let Some(name) = name {
        attrs.push(semantic_label(Read::Static(name.to_owned())));
    }
    attrs.push(keyed_attr(
        "value",
        AttrKey::Value,
        Read::from(value_number),
    ));
    attrs.push(semantic_text(
        AttrKey::ValueMin,
        Read::Static(range.min().to_string()),
    ));
    attrs.push(semantic_text(
        AttrKey::ValueMax,
        Read::Static(range.max().to_string()),
    ));
    attrs.push(semantic_text(
        AttrKey::ValueStep,
        Read::Static(range.step().to_string()),
    ));
    attrs.push(semantic_text(
        AttrKey::Orientation,
        Read::Static(orientation.as_str().to_owned()),
    ));
    attrs.push(semantic_state(
        AttrKey::ReadOnly,
        Read::from(read_only_read),
    ));
    attrs.push(keyed_attr(
        "disabled",
        AttrKey::Disabled,
        Read::from(disabled_read),
    ));
    attrs.push(semantic_relation(AttrKey::DescribedBy, value_text));
    attrs
}

/// 刻度条：均匀分布的装饰标记，最多 [`MAX_TICKS`] 个。
fn ticks_node(count: u32, orientation: SliderOrientation, track_length: f32) -> Option<PlanNode> {
    if count == 0 {
        return None;
    }
    let vertical = orientation == SliderOrientation::Vertical;
    let mut ticks = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let inline = if vertical {
            vec![
                zenui_view::style_css("width", Read::Static(Length::px(RAIL_THICKNESS))),
                zenui_view::style_css("height", Read::Static(Length::px(1.0))),
            ]
        } else {
            vec![
                zenui_view::style_css("width", Read::Static(Length::px(1.0))),
                zenui_view::style_css("height", Read::Static(Length::px(RAIL_THICKNESS))),
            ]
        };
        ticks.push(crate::ui_element(
            "view",
            vec![semantic_role(Role::Spacer)],
            tick_styles(),
            inline,
            Vec::new(),
        ));
    }
    let inline = if vertical {
        vec![
            zenui_view::style_css("width", Read::Static(Length::px(TICK_STRIP))),
            zenui_view::style_css("height", Read::Static(Length::px(track_length))),
        ]
    } else {
        vec![
            zenui_view::style_css("width", Read::Static(Length::px(track_length))),
            zenui_view::style_css("height", Read::Static(Length::px(TICK_STRIP))),
        ]
    };
    Some(crate::ui_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        if vertical {
            ticks_vertical_styles()
        } else {
            ticks_styles()
        },
        inline,
        ticks,
    ))
}

fn single_value_text(value_text: ElementRef, text: &Memo<String>) -> PlanNode {
    crate::ui_element_with_ref(
        "text",
        value_text,
        Vec::new(),
        value_text_styles(),
        Vec::new(),
        vec![PlanNode::Text(Read::from(*text))],
    )
}

fn range_value_row(
    track_length: f32,
    lower: ElementRef,
    upper: ElementRef,
    texts: &[Memo<String>; 2],
) -> PlanNode {
    let lower = single_value_text(lower, &texts[0]);
    let upper = single_value_text(upper, &texts[1]);
    let inline = vec![zenui_view::style_css(
        "width",
        Read::Static(Length::px(track_length)),
    )];
    crate::ui_element(
        "view",
        vec![semantic_role(Role::Spacer)],
        value_row_styles(),
        inline,
        vec![lower, upper],
    )
}

fn thumb_size_styles() -> Vec<zenui_view::CssInlineStyle> {
    vec![
        zenui_view::style_css("width", Read::Static(Length::px(THUMB_SIZE))),
        zenui_view::style_css("height", Read::Static(Length::px(THUMB_SIZE))),
    ]
}

macro_rules! class_styles {
    ($name:ident, $literal:literal) => {
        fn $name() -> &'static ::zenui_style::cascade::Sheet {
            crate::ui_recipe!($literal)
        }
    };
}

class_styles!(column_styles, "flex flex-col items-center gap-1");
class_styles!(row_styles, "flex flex-row items-center gap-1");
class_styles!(
    track_styles,
    "flex flex-row items-center cursor-grab rounded-full"
);
class_styles!(
    track_vertical_styles,
    "flex flex-col items-center cursor-grab rounded-full"
);
class_styles!(
    thumb_styles,
    "rounded-full bg-primary cursor-grab focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 disabled:opacity-50"
);
class_styles!(fill_styles, "h-1 rounded-full bg-primary");
class_styles!(fill_vertical_styles, "w-1 rounded-full bg-primary");
class_styles!(muted_fill_styles, "h-1 rounded-full bg-muted");
class_styles!(muted_fill_vertical_styles, "w-1 rounded-full bg-muted");
class_styles!(rail_styles, "flex-1 h-1 rounded-full bg-muted");
class_styles!(rail_vertical_styles, "flex-1 w-1 rounded-full bg-muted");
class_styles!(tick_styles, "bg-muted");
class_styles!(ticks_styles, "flex flex-row items-center justify-between");
class_styles!(
    ticks_vertical_styles,
    "flex flex-col items-center justify-between"
);
class_styles!(
    value_text_styles,
    "text-sm text-muted-foreground text-center"
);
class_styles!(
    value_row_styles,
    "flex flex-row items-center justify-between"
);
