//! 部件模型垂直切片：root 上下文、部件组件、调用方自定义元素与合并语义。
//!
//! 部件不拥有元素：它把属性、class、引用与处理函数交给调用方渲染闭包，
//! 调用方构建自己的元素后用 `PartContext::apply_to` 合并。这里验证四条
//! 合并规则、事件链式顺序与多引用绑定。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::style::token::ColorToken;
use zenui::view::{
    PartContext, PartRenderer, PlanNode, attr, element_with_ref, on_click0, semantic_label,
};
use zenui::{component, recipe, view};

/// root 部件创建的显式上下文：部件组件把它作为参数接收。
#[derive(Clone)]
struct TriggerContext {
    log: Rc<RefCell<Vec<&'static str>>>,
    part_ref: ElementRef,
}

/// 部件：算好上下文后交给调用方渲染闭包。
#[component]
fn Trigger(context: TriggerContext, render: PartRenderer) -> MountResult<MountPlan> {
    let log = Rc::clone(&context.log);
    let part = PartContext::new()
        .attr(attr("data-slot", "trigger"))
        .attr(semantic_label("part label"))
        .attr(on_click0(move || log.borrow_mut().push("part")))
        .sheet(recipe!("bg-primary p-2"))
        .bind(context.part_ref);
    render.render(part)
}

fn mount_trigger(
    caller_fails: bool,
) -> (
    Runtime,
    Rc<RefCell<Vec<&'static str>>>,
    ElementRef,
    ElementRef,
) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let refs: Rc<RefCell<Option<(ElementRef, ElementRef)>>> = Rc::new(RefCell::new(None));
    let refs_in_setup = Rc::clone(&refs);
    let log_in_setup = Rc::clone(&log);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            // 引用只能在 setup 里创建；部件与调用方各拿一份。
            let part_ref = element_ref();
            let caller_ref = element_ref();
            let part_ref_for_button = part_ref;
            let caller_ref_for_button = caller_ref;
            *refs_in_setup.borrow_mut() = Some((part_ref, caller_ref));
            let context = TriggerContext {
                log: Rc::clone(&log_in_setup),
                part_ref,
            };
            let log_for_caller = Rc::clone(&log_in_setup);
            let part_ref_for_focus = part_ref_for_button;
            let caller_ref_for_focus = caller_ref_for_button;
            view! {
                <view>
                <Trigger
                    context={context}
                    render={move |part: PartContext| {
                        let node = PlanNode::with_caller_sheet(
                            element_with_ref(
                                "button",
                                caller_ref,
                                vec![
                                    semantic_label("caller label"),
                                    on_click0(move || {
                                        log_for_caller.borrow_mut().push("caller");
                                        if caller_fails {
                                            Err(zenui::view::HandlerError::new("caller failed"))
                                        } else {
                                            Ok(())
                                        }
                                    }),
                                ],
                                Vec::new(),
                            ),
                            recipe!("bg-surface"),
                        );
                        Ok(MountPlan::new(vec![part.apply_to(node)?]))
                    }}
                />
                <button
                    label="focus part"
                    on:click={move || {
                        let _ = part_ref_for_focus.focus();
                    }}
                >"Focus part"</button>
                <button
                    label="focus caller"
                    on:click={move || {
                        let _ = caller_ref_for_focus.focus();
                    }}
                >"Focus caller"</button>
                </view>
            }
        })
        .expect("mount");
    let (part_ref, caller_ref) = (*refs.borrow()).expect("refs created in setup");
    (runtime, log, part_ref, caller_ref)
}

#[test]
fn a_part_publishes_its_attributes_without_overriding_the_caller() {
    let (runtime, _log, _part_ref, _caller_ref) = mount_trigger(false);
    let snapshot = runtime.presentation().expect("snapshot");
    let element = snapshot
        .find_label("caller label")
        .expect("调用方的名称优先于部件默认值");

    assert_eq!(
        element.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("trigger"),
        "部件属性补进调用方没有声明的位置"
    );
    let resolved = crate::cascade_probe::resolve(element);
    assert_eq!(
        resolved.paint.background_color.0,
        crate::cascade_probe::token_rgba(ColorToken::Surface),
        "调用方 class 在级联中覆盖部件配方背景"
    );
    assert_eq!(
        resolved.layout.padding.top,
        zenui::style::cascade::LengthPercentage::Px(zenui::style::cascade::FixedPx::from_px_i32(8)),
        "部件配方未冲突的 p-2 声明仍保留"
    );
}

#[test]
fn a_part_and_its_caller_both_run_their_click_handlers_in_order() {
    let (mut runtime, log, _part_ref, _caller_ref) = mount_trigger(false);
    runtime
        .click_label("caller label")
        .expect("click the trigger");

    assert_eq!(
        *log.borrow(),
        vec!["caller", "part"],
        "同种事件链式合并：调用方处理器先运行，部件处理器随后运行"
    );
}

#[test]
fn a_part_and_its_caller_bind_their_references_to_the_same_element() {
    let (mut runtime, _log, _part_ref, _caller_ref) = mount_trigger(false);
    let node = runtime
        .presentation()
        .expect("snapshot")
        .find_label("caller label")
        .expect("trigger")
        .id();

    // 引用能力只能在已安装 runtime 的上下文里结算，因此经处理器触发。
    runtime.click_label("focus part").expect("click part focus");
    assert_eq!(
        runtime.presentation().expect("snapshot").focus(),
        Some(node),
        "部件引用绑定到触发元素"
    );

    runtime
        .click_label("focus caller")
        .expect("click caller focus");
    assert_eq!(
        runtime.presentation().expect("snapshot").focus(),
        Some(node),
        "调用方引用绑定到同一个元素"
    );
}

#[test]
fn a_failing_caller_handler_stops_the_part_handler() {
    let (mut runtime, log, _part_ref, _caller_ref) = mount_trigger(true);
    let _ = runtime.click_label("caller label");

    assert_eq!(
        *log.borrow(),
        vec!["caller"],
        "调用方处理器失败时停止，部件处理器不运行"
    );
}
