//! 纯无样式 `@ui-sdk` 滑块 6 部件原语：[`Slider`]、[`SliderControl`]、[`SliderTrack`]、
//! [`SliderIndicator`]、[`SliderThumb`] 与 [`SliderValue`]。
//!
//! 几何定位完全由类型化 CSS 百分比内联属性（`CssStyleValue::Length(Read<Length>)`）驱动：
//! - 零硬编码 `track_length` 像素假设，自动响应任意容器宽度、窗口缩放、DPI、RTL 与垂直模式；
//! - 240Hz 拖拽帧更新零堆字符串分配与零 CSS 解析；
//! - 指针坐标优先通过 `HitLevel::scene_to_local` 逆变换投影到轨道本地尺寸，2D 旋转/缩放完全不变。

use std::rc::Rc;

use zenui_behavior::kernel::ChangeSource;
use zenui_macro::{component, view};
use zenui_runtime::{
    BlurEvent, FocusEvent, InputEvent, KeyEvent, MountError, PointerEvent, PointerEventKind, Read,
    element_ref, memo, mount_cx,
};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::Length;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Children, PartContext, PartRenderer, PlanNode, attr, keyed_attr, on_blur, on_focus, on_input,
    on_keydown, on_pointer_cancel, on_pointer_down, on_pointer_move, on_pointer_up, semantic_role,
    semantic_state, semantic_text,
};

use super::context::{SliderContext, SliderController, SliderCore, SliderThumbAlignment};
use super::model::normalize_zero;

fn apply_shared_data_attrs(core: &Rc<SliderCore>, mut part: PartContext) -> PartContext {
    let orient_str = core.orientation.as_str();
    let orient_flag = if core.orientation.is_vertical() {
        "data-vertical"
    } else {
        "data-horizontal"
    };
    let dragging = {
        let d = core.dragging_thumb;
        Read::from(memo(move || d.try_get().ok().flatten().is_some()))
    };
    part = part
        .attr(attr("data-orientation", orient_str))
        .attr(attr(orient_flag, Read::Static(true)))
        .attr(attr("data-dragging", dragging));
    if !core.disabled.is_static_false() {
        part = part.attr(attr("data-disabled", core.disabled.as_read()));
    }
    if !core.read_only.is_static_false() {
        part = part.attr(attr("data-readonly", core.read_only.as_read()));
    }
    if !core.required.is_static_false() {
        part = part.attr(attr("data-required", core.required.as_read()));
    }
    part
}

fn format_num(v: f64) -> String {
    format!("{}", normalize_zero(v))
}

/// 纯无样式滑块根容器（`role="group"`，共享 [`SliderContext`]）。
#[component(root = ::zenui_runtime)]
pub fn Slider(
    context: SliderContext,
    #[optional] controller: Option<SliderController>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.core().ok_or(MountError::Component("Slider"))?;
    if !core.range.is_valid() {
        return Err(MountError::Component("Slider"));
    }
    if let Some(ctrl) = controller {
        ctrl.attach(&core);
        let mut cx = mount_cx()?;
        cx.on_cleanup(move || ctrl.detach())?;
    }
    let mut part =
        apply_shared_data_attrs(&core, PartContext::new().attr(semantic_role(Role::Group)));
    if core.direction.is_rtl() {
        part = part.attr(keyed_attr("dir", AttrKey::Dir, "rtl"));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块交互控制区（承接指针按下、捕获、拖拽与焦点代理）。
#[component(root = ::zenui_runtime)]
pub fn SliderControl(
    context: SliderContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .core()
        .ok_or(MountError::Component("SliderControl"))?;
    if !core.range.is_valid() {
        return Err(MountError::Component("SliderControl"));
    }
    let core_down = Rc::clone(&core);
    let core_move = Rc::clone(&core);
    let core_up = Rc::clone(&core);
    let core_cancel = Rc::clone(&core);
    let core_focus = Rc::clone(&core);
    let core_blur = Rc::clone(&core);

    // 拖拽期间保持轨道可接收指针取消事件，空闲时禁用才落到控制区。
    let control_disabled = {
        let dis = core.disabled.clone();
        let drag = core.dragging_thumb;
        Read::from(memo(move || {
            dis.current_or(true) && drag.try_get().ok().flatten().is_none()
        }))
    };

    let mut part = apply_shared_data_attrs(
        &core,
        PartContext::new()
            .bind(core.control_ref)
            .attr(keyed_attr("disabled", AttrKey::Disabled, control_disabled))
            .attr(keyed_attr(
                "tab-index",
                AttrKey::TabIndex,
                Read::Static(false),
            ))
            .css_style("position", "relative")
            .attr(on_pointer_down(move |event: &mut PointerEvent| {
                core_down.on_pointer(event);
                event.consume();
            }))
            .attr(on_pointer_move(move |event: &mut PointerEvent| {
                if !matches!(
                    event.kind(),
                    PointerEventKind::Enter | PointerEventKind::Leave
                ) {
                    core_move.on_pointer(event);
                    event.consume();
                }
            }))
            .attr(on_pointer_up(move |event: &mut PointerEvent| {
                core_up.on_pointer(event);
                event.consume();
            }))
            .attr(on_pointer_cancel(move |event: &mut PointerEvent| {
                core_cancel.on_pointer(event);
                event.consume();
            }))
            .attr(on_focus(move |event: &mut FocusEvent| {
                core_focus.on_control_focus_proxy(event);
            }))
            .attr(on_blur(move |event: &mut BlurEvent| {
                core_blur.on_blur(event);
            })),
    );
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块轨道部件（百分比参照框 `position: relative`）。
#[component(root = ::zenui_runtime)]
pub fn SliderTrack(
    context: SliderContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.core().ok_or(MountError::Component("SliderTrack"))?;
    if !core.range.is_valid() {
        return Err(MountError::Component("SliderTrack"));
    }
    let mut part = apply_shared_data_attrs(
        &core,
        PartContext::new()
            .bind(core.track_ref)
            .attr(semantic_role(Role::Presentation))
            .css_style("position", "relative"),
    );
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块已选区间填充条（全类型化百分比定位，240Hz 零字符串分配）。
#[component(root = ::zenui_runtime)]
pub fn SliderIndicator(
    context: SliderContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context
        .core()
        .ok_or(MountError::Component("SliderIndicator"))?;
    if !core.range.is_valid() {
        return Err(MountError::Component("SliderIndicator"));
    }
    let vertical = core.orientation.is_vertical();
    let start_len = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let (start, _) = core.indicator_percents_tracked();
            Length::percent(start)
        }))
    };
    let size_len = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let (_, size) = core.indicator_percents_tracked();
            Length::percent(size)
        }))
    };

    let mut part = apply_shared_data_attrs(
        &core,
        PartContext::new()
            .attr(semantic_role(Role::Presentation))
            .css_style("position", "absolute"),
    );
    if vertical {
        part = part
            .css_style("bottom", start_len)
            .css_style("height", size_len)
            .css_style("left", Length::px(0.0))
            .css_style("right", Length::px(0.0));
    } else {
        part = part
            .css_style("inset-inline-start", start_len)
            .css_style("width", size_len)
            .css_style("top", Length::px(0.0))
            .css_style("bottom", Length::px(0.0));
    }
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块拖动柄原语（`role="slider"`、邻居有界 UIA `RangeValue` 与零分配百分比定位）。
#[component(root = ::zenui_runtime)]
pub fn SliderThumb(
    context: SliderContext,
    #[optional] index: usize,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.core().ok_or(MountError::Component("SliderThumb"))?;
    if !core.range.is_valid() {
        return Err(MountError::Component("SliderThumb"));
    }
    let el_ref = element_ref();
    core.register_thumb(index, el_ref);
    let cleanup_core = Rc::downgrade(&core);
    let mut cx = mount_cx()?;
    cx.on_cleanup(move || {
        if let Some(core) = cleanup_core.upgrade() {
            core.unregister_thumb(index, el_ref);
        }
    })?;

    let vertical = core.orientation.is_vertical();
    let range = core.range;
    let value_str = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let vals = core.values_tracked();
            let v = vals.get(index).copied().unwrap_or(range.min);
            format_num(v)
        }))
    };
    let value_min_str = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let (lo, _) = core.thumb_bounds_tracked(index);
            format_num(lo)
        }))
    };
    let value_max_str = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let (_, hi) = core.thumb_bounds_tracked(index);
            format_num(hi)
        }))
    };
    let value_text_str = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            let vals = core.values_tracked();
            let v = vals.get(index).copied().unwrap_or(range.min);
            core.format_one(v)
        }))
    };
    let pct_len = {
        let core = Rc::clone(&core);
        Read::from(memo(move || {
            Length::percent(core.thumb_percent_tracked(index))
        }))
    };
    let thumb_dragging = {
        let drag = core.dragging_thumb;
        Read::from(memo(move || drag.try_get().ok().flatten() == Some(index)))
    };
    let thumb_last_active = {
        let last = core.last_active_thumb;
        Read::from(memo(move || last.try_get().ok().flatten() == Some(index)))
    };
    let tab_index = {
        let dis = core.disabled.clone();
        Read::from(memo(move || !dis.current_or(true)))
    };

    let key_core = Rc::clone(&core);
    let input_core = Rc::clone(&core);
    let focus_core = Rc::clone(&core);
    let blur_core = Rc::clone(&core);

    let mut part = PartContext::new()
        .bind(el_ref)
        .attr(semantic_role(Role::Slider))
        .attr(semantic_text(
            AttrKey::Orientation,
            core.orientation.as_str(),
        ))
        .attr(keyed_attr("value", AttrKey::Value, value_str))
        .attr(semantic_text(AttrKey::ValueMin, value_min_str))
        .attr(semantic_text(AttrKey::ValueMax, value_max_str))
        .attr(semantic_text(
            AttrKey::ValueStep,
            Read::Static(format_num(range.step)),
        ))
        .attr(semantic_text(AttrKey::ValueText, value_text_str))
        .attr(keyed_attr(
            "disabled",
            AttrKey::Disabled,
            core.disabled.as_read(),
        ))
        .attr(keyed_attr("tab-index", AttrKey::TabIndex, tab_index))
        .attr(attr("data-index", index))
        .attr(attr("data-dragging", thumb_dragging))
        .attr(attr("data-last-active", thumb_last_active))
        .css_style("position", "absolute")
        .attr(on_keydown(move |event: &mut KeyEvent| {
            let modifiers = event.modifiers();
            if modifiers.control() || modifiers.alt() || modifiers.meta() {
                return;
            }
            if key_core.on_key(index, event.key(), modifiers.shift()) {
                event.consume();
            }
        }))
        .attr(on_input(move |event: &mut InputEvent| {
            let Ok(v) = event.value().trim().parse::<f64>() else {
                return;
            };
            let source = Some(ChangeSource::of_input(event.source(), None));
            if input_core.on_a11y_input(index, v, source) {
                event.consume();
            }
        }))
        .attr(on_focus(move |event: &mut FocusEvent| {
            focus_core.on_thumb_focus(index, event);
        }))
        .attr(on_blur(move |event: &mut BlurEvent| {
            blur_core.on_blur(event);
        }));

    if !core.read_only.is_static_false() {
        part = part.attr(semantic_state(AttrKey::ReadOnly, core.read_only.as_read()));
    }

    // 结构定位几何：纯定位与堆叠层级，不含任何视觉样式（对齐 @ui-sdk thumbStyle）。
    if vertical {
        part = part
            .css_style("bottom", pct_len)
            .css_style("left", Length::percent(50.0));
        match core.thumb_alignment {
            SliderThumbAlignment::Center => {
                part = part.sheet(crate::ui_recipe!(
                    "-translate-x-1/2 translate-y-1/2 data-dragging:z-20 data-[last-active=]:z-10"
                ));
            }
            SliderThumbAlignment::Edge => {
                let core = Rc::clone(&core);
                let tr = Read::from(memo(move || {
                    let pct = core.thumb_percent_tracked(index);
                    format!("-50% {pct}%")
                }));
                part = part.css_style("translate", tr).sheet(crate::ui_recipe!(
                    "data-dragging:z-20 data-[last-active=]:z-10"
                ));
            }
        }
    } else {
        part = part
            .css_style("inset-inline-start", pct_len)
            .css_style("top", Length::percent(50.0));
        match core.thumb_alignment {
            SliderThumbAlignment::Center => {
                part = part.sheet(crate::ui_recipe!(
                    "ltr:-translate-x-1/2 rtl:translate-x-1/2 -translate-y-1/2 data-dragging:z-20 data-[last-active=]:z-10"
                ));
            }
            SliderThumbAlignment::Edge => {
                let rtl = core.direction.is_rtl();
                let core = Rc::clone(&core);
                let tr = Read::from(memo(move || {
                    let pct = core.thumb_percent_tracked(index);
                    if rtl {
                        format!("{pct}% -50%")
                    } else {
                        format!("-{pct}% -50%")
                    }
                }));
                part = part.css_style("translate", tr).sheet(crate::ui_recipe!(
                    "data-dragging:z-20 data-[last-active=]:z-10"
                ));
            }
        }
    }

    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 纯无样式滑块格式化值展示部件（默认 `aria-hidden="true"` 避免与 `RangeValue` 重复朗读）。
#[component(root = ::zenui_runtime)]
pub fn SliderValue(
    context: SliderContext,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let core = context.core().ok_or(MountError::Component("SliderValue"))?;
    if !core.range.is_valid() {
        return Err(MountError::Component("SliderValue"));
    }
    let mut part = apply_shared_data_attrs(
        &core,
        PartContext::new().attr(semantic_state(AttrKey::AriaHidden, Read::Static(true))),
    );
    let resolved_children = children.unwrap_or_else(|| {
        let core = Rc::clone(&core);
        let formatted = Read::from(memo(move || core.format_all(&core.values_tracked())));
        Children::from(move || Ok(MountPlan::new(vec![PlanNode::Text(formatted)])))
    });
    part = part.children(resolved_children);
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <text part={part} /> }
}
