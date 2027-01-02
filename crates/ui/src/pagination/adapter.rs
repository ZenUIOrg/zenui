//! `Pagination` 的挂载：纯页面数学、可按下控件与受控/非受控值收敛。
//!
//! 每个按钮仍由动作层的 [`Pressable`](zenui_behavior::pressable) 拥有按下
//! 瞬态、Enter/Space 与禁用门；本适配器只计算目标页、提交非受控值并向
//! 父级提案。页码槽位的显示条件、标签与选中状态都是当前页的派生读源，
//! 因此导航后不需要重建整棵分页。

use std::rc::Rc;
use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};

use zenui_runtime::{
    ElementRef, Memo, MountError, MountPlan, MountResult, Read, Signal, element_ref, memo, signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    ChangeEvent, ChangeSubject, ChildrenFactory, PlanNode, on_change, semantic_label,
    semantic_role, semantic_state, semantic_text, show,
};

use super::math::{PageSlot, capacity, clamp_page, slots};
use super::styles::{control_styles, gap_styles, page_styles, root_styles, summary_styles};
use super::{PaginationCurrentSource, PaginationHandler, PaginationOptions};
use crate::action::{BaseOptions, icon_node, mount_action_element, named};
use crate::control::BoolProp;

/// 组合禁用门：整组禁用或边界条件任一成立即禁用。
fn bound_disabled(global: &BoolProp, bound: Memo<bool>) -> BoolProp {
    let global = global.clone();
    BoolProp::from(memo(move || global.current_or(true) || bound.get()))
}

fn stats_base(disabled: BoolProp) -> BaseOptions {
    BaseOptions {
        disabled,
        loading: BoolProp::from(false),
        access_key: None,
    }
}

fn control_button(
    label: &'static str,
    children: Vec<PlanNode>,
    disabled: BoolProp,
    reason: ChangeReason,
    activate: Rc<dyn Fn(Option<ChangeSource>, ChangeReason)>,
) -> MountResult<PlanNode> {
    mount_action_element(
        element_ref(),
        &stats_base(disabled),
        activate,
        reason,
        "button",
        control_styles(),
        Vec::new(),
        vec![named(label)],
        children,
        None,
    )
}

/// 挂载一个分页控件。
pub(crate) fn mount_pagination(
    source: PaginationCurrentSource,
    total_pages: usize,
    label: Read<String>,
    on_change: PaginationHandler,
    options: PaginationOptions,
) -> MountResult<MountPlan> {
    if label
        .clone()
        .read_once()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err(MountError::Component("Pagination"));
    }
    let total = total_pages.max(1);
    let siblings = options.siblings_value();
    let disabled = options.disabled_source();
    let (source_signal, controlled): (Signal<usize>, bool) = match source {
        PaginationCurrentSource::Uncontrolled(page) => (signal(clamp_page(page, total)), false),
        PaginationCurrentSource::Controlled(signal) => (signal, true),
    };
    let current: Memo<usize> = memo(move || clamp_page(source_signal.get(), total));

    let request: Rc<dyn Fn(usize, ChangeDetails)> = {
        let disabled = disabled.clone();
        let handler = on_change;
        let source = source_signal;
        Rc::new(move |page: usize, details: ChangeDetails| {
            if disabled.current_or(true) {
                return;
            }
            let target = clamp_page(page, total);
            if current.get() == target {
                return;
            }
            // 回调先于提交：cancel() 保留当前页。
            handler.call(target, details.clone());
            if details.is_canceled() {
                return;
            }
            if !controlled {
                source.set(target);
            }
        })
    };

    let at_first = memo(move || current.get() <= 1);
    let at_last = memo(move || current.get() >= total);
    let first_disabled = bound_disabled(&disabled, at_first);
    let last_disabled = bound_disabled(&disabled, at_last);

    let first = control_button(
        "First page",
        vec![
            icon_node(zenui_icons_lucide::CHEVRON_LEFT),
            icon_node(zenui_icons_lucide::CHEVRON_LEFT),
        ],
        first_disabled.clone(),
        ChangeReason::FirstPress,
        {
            let request = Rc::clone(&request);
            Rc::new(move |source: Option<ChangeSource>, reason: ChangeReason| {
                request(
                    1,
                    ChangeDetails::new(reason, resolve_source(reason, source, None)),
                );
            })
        },
    )?;
    let previous = control_button(
        "Previous page",
        vec![icon_node(zenui_icons_lucide::CHEVRON_LEFT)],
        first_disabled,
        ChangeReason::PreviousPress,
        {
            let request = Rc::clone(&request);
            Rc::new(move |source: Option<ChangeSource>, reason: ChangeReason| {
                let page = current.get().saturating_sub(1).max(1);
                request(
                    page,
                    ChangeDetails::new(reason, resolve_source(reason, source, None)),
                );
            })
        },
    )?;
    let next = control_button(
        "Next page",
        vec![icon_node(zenui_icons_lucide::CHEVRON_RIGHT)],
        last_disabled.clone(),
        ChangeReason::NextPress,
        {
            let request = Rc::clone(&request);
            Rc::new(move |source: Option<ChangeSource>, reason: ChangeReason| {
                let page = (current.get() + 1).min(total);
                request(
                    page,
                    ChangeDetails::new(reason, resolve_source(reason, source, None)),
                );
            })
        },
    )?;
    let last = control_button(
        "Last page",
        vec![
            icon_node(zenui_icons_lucide::CHEVRON_RIGHT),
            icon_node(zenui_icons_lucide::CHEVRON_RIGHT),
        ],
        last_disabled,
        ChangeReason::LastPress,
        {
            let request = Rc::clone(&request);
            Rc::new(move |source: Option<ChangeSource>, reason: ChangeReason| {
                request(
                    total,
                    ChangeDetails::new(reason, resolve_source(reason, source, None)),
                );
            })
        },
    )?;

    let mut children = vec![first, previous];
    if options.compact_value() {
        let summary = Read::from(memo(move || format!("Page {} of {}", current.get(), total)));
        children.push(crate::ui_element(
            "text",
            Vec::new(),
            summary_styles(),
            Vec::new(),
            vec![PlanNode::Text(summary)],
        ));
    } else {
        // 一个派生窗口服务全部固定槽位：当前页变化只重算一次纯页面数学，
        // 各槽位再按自己的下标取用。
        let window: Memo<Vec<PageSlot>> = memo(move || slots(current.get(), total, siblings));
        for slot_index in 0..capacity(siblings) {
            children.push(page_slot(
                slot_index,
                window,
                current,
                disabled.clone(),
                Rc::clone(&request),
            ));
        }
    }
    children.push(next);
    children.push(last);

    let attrs = vec![
        semantic_role(Role::Group),
        semantic_label(label),
        semantic_text(AttrKey::Orientation, "horizontal"),
    ];
    Ok(MountPlan::new(vec![crate::ui_element(
        "view",
        attrs,
        root_styles(),
        Vec::new(),
        children,
    )]))
}

/// 一个固定槽位：页码按钮或省略号，按当前页派生显示条件。
fn page_slot(
    slot_index: usize,
    window: Memo<Vec<PageSlot>>,
    current: Memo<usize>,
    disabled: BoolProp,
    request: Rc<dyn Fn(usize, ChangeDetails)>,
) -> PlanNode {
    let slot: Memo<PageSlot> = memo(move || window.get()[slot_index]);
    let shown = Read::from(memo(move || matches!(slot.get(), PageSlot::Page(_))));
    let gap_shown = Read::from(memo(move || slot.get() == PageSlot::Gap));
    let label: Read<String> = Read::from(memo(move || match slot.get() {
        PageSlot::Page(page) => page.to_string(),
        PageSlot::Gap | PageSlot::Empty => String::new(),
    }));
    let selected = Read::from(memo(
        move || matches!(slot.get(), PageSlot::Page(page) if page == current.get()),
    ));
    let page_ref: ElementRef = element_ref();
    let button: ChildrenFactory = ChildrenFactory::from({
        let label = label.clone();
        let selected = selected.clone();
        let disabled = disabled.clone();
        let request = Rc::clone(&request);
        move || -> MountResult<MountPlan> {
            let request = Rc::clone(&request);
            let activate = {
                let request = Rc::clone(&request);
                Rc::new(move |source: Option<ChangeSource>, reason: ChangeReason| {
                    if let PageSlot::Page(page) = slot.get() {
                        let details =
                            ChangeDetails::new(reason, resolve_source(reason, source, None));
                        request(page, details);
                    }
                })
            };
            let change = {
                let request = Rc::clone(&request);
                move |event: &mut ChangeEvent| {
                    if event.subject() == ChangeSubject::Selected
                        && event.proposed()
                        && let PageSlot::Page(page) = slot.get()
                    {
                        // 辅助技术的选择提案没有可按下命令：原因仍是这一页
                        // 被选中，来源取事件自带的输入来源。
                        let reason = ChangeReason::ItemPress;
                        let source = ChangeSource::of_input(event.source(), None);
                        let details =
                            ChangeDetails::new(reason, resolve_source(reason, Some(source), None));
                        request(page, details);
                    }
                }
            };
            let node = mount_action_element(
                page_ref,
                &stats_base(disabled.clone()),
                activate,
                ChangeReason::ItemPress,
                "button",
                page_styles(),
                Vec::new(),
                vec![
                    semantic_label(label.clone()),
                    semantic_state(AttrKey::Selected, selected.clone()),
                    on_change(change),
                ],
                vec![PlanNode::Text(label.clone())],
                None,
            )?;
            Ok(MountPlan::new(vec![node]))
        }
    });
    let fallback: ChildrenFactory = ChildrenFactory::from(move || -> MountResult<MountPlan> {
        // 省略号是第二层分支：空槽（未使用的预算位置）保持无结构。
        let gap = ChildrenFactory::from(|| -> MountResult<MountPlan> {
            Ok(MountPlan::new(vec![crate::ui_element(
                "text",
                Vec::new(),
                gap_styles(),
                Vec::new(),
                vec![PlanNode::Text(Read::Static("…".to_owned()))],
            )]))
        });
        Ok(MountPlan::new(vec![show(gap_shown.clone(), gap, None)]))
    });
    // 页码与省略号是互斥分支；Show 在父级子列表里透明展开，页码按钮因此
    // 保持为分页根的直接子级，Selection 容器由结构派生。
    show(shown, button, Some(fallback))
}
