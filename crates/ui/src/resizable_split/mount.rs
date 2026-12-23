//! `ResizableSplit` 的挂载：行为宿主、比例投影、窗格布局与语义。
//!
//! 分隔条是唯一可交互元素：它承载 `separator` 角色、范围值语义与
//! `input` 动作；根容器只排布两个窗格。窗格 A 用百分比尺寸表达比例，
//! 窗格 B 占据剩余空间；指针映射使用按下时命中路径里的容器主轴范围，
//! 与滑块使用已提交轨道矩形的方式一致。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::drag::DragBehavior;
use zenui_behavior::kernel::BehaviorHost;
use zenui_runtime::{
    ChildrenFactory, MountError, MountPlan, MountResult, Read, element_ref, memo, mount_cx, signal,
};
use zenui_style::Length;
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    PlanNode, keyed_attr, on_blur, on_dblclick, on_focus, on_input, on_keydown, on_pointer_cancel,
    on_pointer_down, on_pointer_move, on_pointer_up, semantic_label, semantic_role, semantic_state,
    semantic_text,
};

use super::adapter::{
    Callbacks, RatioModel, SplitAdapter, blur_handler, double_click_handler, focus_handler,
    input_handler, key_handler, pointer_handler,
};
use super::props::{SplitHandler, SplitOptions, SplitOrientation, SplitRatio};

/// 分隔条在主轴上的厚度（逻辑点）。
const DIVIDER_THICKNESS: f32 = 6.0;

/// 挂载一个分栏。
pub(super) fn mount_split(
    label: String,
    ratio: SplitRatio,
    start: ChildrenFactory,
    end: ChildrenFactory,
    on_change: SplitHandler,
    on_change_end: SplitHandler,
    options: SplitOptions,
) -> MountResult<MountPlan> {
    options.validate()?;
    let orientation = options.get_orientation();
    let direction = options.get_direction();
    let min_ratio = options.get_min_ratio();
    let max_ratio = options.get_max_ratio();
    let step = options.get_step();
    let initial_raw = ratio.initial();
    if !initial_raw.is_finite() {
        return Err(MountError::Component("ResizableSplit"));
    }
    let initial_ratio = initial_raw.clamp(min_ratio, max_ratio);
    let reset_ratio = options
        .get_reset_ratio()
        .unwrap_or(initial_ratio)
        .clamp(min_ratio, max_ratio);
    let disabled = options.get_disabled().clone();
    let gesture_active = signal(false);

    let divider = element_ref();
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let behavior = DragBehavior::new(divider).enabled(!disabled.read_once_or(true));
    let key = host
        .start(behavior)
        .map_err(|_| MountError::Setup("split behavior host is stopped or exhausted"))?;

    let model = match ratio {
        SplitRatio::Uncontrolled(_) => RatioModel::Local(signal(initial_ratio)),
        SplitRatio::Controlled(signal) => RatioModel::Signal(signal),
        SplitRatio::Computed(memo) => RatioModel::Memo(memo),
    };

    // 显示比例来自权威来源并夹到声明边界；受控外部值越界时可见布局也收敛。
    let model_for_ratio = model;
    let fraction = memo(move || clamp_fraction(model_for_ratio.raw(), min_ratio, max_ratio));
    let value_text = memo(move || format_number(fraction.get() * 100.0));
    let pane_extent = memo(move || Length::percent(fraction.get() * 100.0));

    let disabled_for_attr = disabled.clone();
    let gesture_guard = memo(move || disabled_for_attr.current_or(true) && !gesture_active.get());
    let disabled_read = Read::from(gesture_guard);

    let slot = Rc::new(RefCell::new(SplitAdapter::new(
        host,
        key,
        model,
        orientation,
        direction,
        min_ratio,
        max_ratio,
        step,
        reset_ratio,
        disabled,
        Callbacks {
            on_change,
            on_change_end,
        },
        gesture_active,
    )));

    let divider_orientation = orientation.divider_orientation();
    let mut divider_attrs = vec![
        semantic_role(Role::Separator),
        semantic_label(Read::Static(label)),
        semantic_text(
            AttrKey::Orientation,
            Read::Static(divider_orientation.to_owned()),
        ),
        keyed_attr("value", AttrKey::Value, Read::from(value_text)),
        semantic_text(
            AttrKey::ValueMin,
            Read::Static(format_number(min_ratio * 100.0)),
        ),
        semantic_text(
            AttrKey::ValueMax,
            Read::Static(format_number(max_ratio * 100.0)),
        ),
        semantic_text(
            AttrKey::ValueStep,
            Read::Static(format_number(step * 100.0)),
        ),
        semantic_state(AttrKey::ReadOnly, disabled_read.clone()),
        keyed_attr("disabled", AttrKey::Disabled, disabled_read),
        on_focus(focus_handler(Rc::clone(&slot))),
        on_blur(blur_handler(Rc::clone(&slot))),
        on_keydown(key_handler(Rc::clone(&slot))),
        on_input(input_handler(Rc::clone(&slot))),
        on_dblclick(double_click_handler(Rc::clone(&slot))),
        on_pointer_down(pointer_handler(Rc::clone(&slot))),
        on_pointer_move(pointer_handler(Rc::clone(&slot))),
        on_pointer_up(pointer_handler(Rc::clone(&slot))),
        on_pointer_cancel(pointer_handler(Rc::clone(&slot))),
    ];
    divider_attrs.shrink_to_fit();

    let divider_inline = match orientation {
        SplitOrientation::Horizontal => {
            vec![zenui_view::style_css(
                "width",
                Read::Static(Length::px(DIVIDER_THICKNESS)),
            )]
        }
        SplitOrientation::Vertical => {
            vec![zenui_view::style_css(
                "height",
                Read::Static(Length::px(DIVIDER_THICKNESS)),
            )]
        }
    };
    let divider_node = crate::ui_element_with_ref(
        "view",
        divider,
        divider_attrs,
        divider_styles(orientation),
        divider_inline,
        Vec::new(),
    );

    let start_pane_inline = match orientation {
        SplitOrientation::Horizontal => {
            vec![zenui_view::style_css("width", Read::from(pane_extent))]
        }
        SplitOrientation::Vertical => {
            vec![zenui_view::style_css("height", Read::from(pane_extent))]
        }
    };
    let start_pane = crate::ui_element(
        "view",
        Vec::new(),
        start_pane_styles(),
        start_pane_inline,
        vec![PlanNode::Factory(start)],
    );
    let end_pane = crate::ui_element(
        "view",
        Vec::new(),
        end_pane_styles(),
        Vec::new(),
        vec![PlanNode::Factory(end)],
    );

    let root_inline = root_size_styles(&options);
    let root = crate::ui_element(
        "view",
        Vec::new(),
        root_styles(orientation),
        root_inline,
        vec![start_pane, divider_node, end_pane],
    );
    Ok(MountPlan::new(vec![root]))
}

fn clamp_fraction(ratio: f32, min: f32, max: f32) -> f32 {
    if ratio.is_nan() {
        min
    } else {
        ratio.clamp(min, max)
    }
}

/// 数值文本：最多三位小数并去掉无意义的尾零；UIA 按可解析数值读取。
fn format_number(value: f32) -> String {
    if !value.is_finite() {
        return String::from("0");
    }
    let text = format!("{value:.3}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        String::from("0")
    } else {
        trimmed.to_owned()
    }
}

fn root_size_styles(options: &SplitOptions) -> Vec<zenui_view::CssInlineStyle> {
    let mut styles = Vec::new();
    if let Some(width) = options.get_width() {
        styles.push(zenui_view::style_css("width", Read::Static(width)));
    }
    if let Some(height) = options.get_height() {
        styles.push(zenui_view::style_css("height", Read::Static(height)));
    }
    styles
}

fn root_styles(orientation: SplitOrientation) -> &'static ::zenui_style::cascade::Sheet {
    match orientation {
        SplitOrientation::Horizontal => *HORIZONTAL_ROOT,
        SplitOrientation::Vertical => *VERTICAL_ROOT,
    }
}

fn divider_styles(orientation: SplitOrientation) -> &'static ::zenui_style::cascade::Sheet {
    match orientation {
        SplitOrientation::Horizontal => *VERTICAL_DIVIDER,
        SplitOrientation::Vertical => *HORIZONTAL_DIVIDER,
    }
}

fn start_pane_styles() -> &'static ::zenui_style::cascade::Sheet {
    *START_PANE
}

fn end_pane_styles() -> &'static ::zenui_style::cascade::Sheet {
    *END_PANE
}

static HORIZONTAL_ROOT: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-row w-full h-full min-w-0 min-h-0"));
static VERTICAL_ROOT: ::std::sync::LazyLock<&'static Sheet> =
    ::std::sync::LazyLock::new(|| crate::ui_recipe!("flex flex-col w-full h-full min-w-0 min-h-0"));
static START_PANE: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!("flex flex-col min-w-0 min-h-0 overflow-hidden")
});
static END_PANE: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!("flex flex-1 flex-col min-w-0 min-h-0 overflow-hidden")
});
static VERTICAL_DIVIDER: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(|| {
    crate::ui_recipe!(
        "h-full shrink-0 bg-muted hover:bg-muted-hover focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 rounded-full"
    )
});
static HORIZONTAL_DIVIDER: ::std::sync::LazyLock<&'static Sheet> = ::std::sync::LazyLock::new(
    || {
        crate::ui_recipe!(
            "w-full shrink-0 bg-muted hover:bg-muted-hover focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2 rounded-full"
        )
    },
);
