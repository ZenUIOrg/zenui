//! 相邻两次可访问性发布之间的事件规划与投递。
//!
//! 规划器只比较两棵已提交的树，不读取呈现瞬态：指针 hover/press、caret 闪烁与
//! 滚动几何都不会单独产生事件。节点身份使用 UIA 已经看到的 provider 本地
//! runtime ID，它在发布之间保持稳定，卸载后不再复用。
//!
//! 事件在发布线程上、发布锁释放之后投递。UIA 可能在回调期间同步查询
//! provider，持锁投递会与属性读取互相等待。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, StructureChangeType_ChildAdded, StructureChangeType_ChildRemoved,
    StructureChangeType_ChildrenReordered, ToggleState_Indeterminate, ToggleState_Off,
    ToggleState_On, UIA_AutomationFocusChangedEventId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId, UIA_IsDataValidForFormPropertyId,
    UIA_IsEnabledPropertyId, UIA_LiveRegionChangedEventId, UIA_LiveSettingPropertyId,
    UIA_MenuClosedEventId, UIA_MenuOpenedEventId, UIA_RangeValueIsReadOnlyPropertyId,
    UIA_RangeValueLargeChangePropertyId, UIA_RangeValueMaximumPropertyId,
    UIA_RangeValueMinimumPropertyId, UIA_RangeValueSmallChangePropertyId,
    UIA_RangeValueValuePropertyId, UIA_ScrollHorizontalScrollPercentPropertyId,
    UIA_ScrollHorizontallyScrollablePropertyId, UIA_ScrollVerticalScrollPercentPropertyId,
    UIA_ScrollVerticallyScrollablePropertyId, UIA_Selection_InvalidatedEventId,
    UIA_SelectionCanSelectMultiplePropertyId, UIA_SelectionIsSelectionRequiredPropertyId,
    UIA_SelectionItem_ElementRemovedFromSelectionEventId, UIA_SelectionItem_ElementSelectedEventId,
    UIA_SelectionItemIsSelectedPropertyId, UIA_ToggleToggleStatePropertyId,
    UIA_ToolTipClosedEventId, UIA_ToolTipOpenedEventId, UIA_ValueValuePropertyId,
    UIA_Window_WindowClosedEventId, UIA_Window_WindowOpenedEventId, UIA_WindowIsModalPropertyId,
    UiaAppendRuntimeId, UiaRaiseAutomationEvent, UiaRaiseAutomationPropertyChangedEvent,
    UiaRaiseStructureChangedEvent,
};

use zenui_style::vocabulary::Role;

use super::{
    AccessibilityTree, AccessibleNode, ProviderKey, WindowAccessibility, ZenProvider, bool_variant,
    bstr_variant, expand_collapse_state, f64_variant, i32_variant, live_setting_value,
};

mod planner;

mod change;

use self::change::{PropertyChange, ToggleValue, toggle_value};
use self::planner::{focused_runtime, plan_scroll, selected_items};

/// 一条待投递的 UIA 事件。
///
/// 节点目标使用 runtime ID；`None` 表示窗口根。根没有 provider 本地 runtime ID，
/// 由宿主窗口的默认运行时 ID 标识。
#[derive(Debug, PartialEq)]
pub(super) enum Event {
    /// 窗口内对话框出现；在发布替换后投递。
    WindowOpened {
        node: i32,
    },
    /// 窗口内对话框消失；在发布替换前按旧树投递。
    WindowClosed {
        node: i32,
    },
    /// 菜单出现。
    MenuOpened {
        node: i32,
    },
    /// 菜单消失；在发布替换前按旧树投递。
    MenuClosed {
        node: i32,
    },
    /// 提示气泡出现。
    ToolTipOpened {
        node: i32,
    },
    /// 提示气泡消失；在发布替换前按旧树投递。
    ToolTipClosed {
        node: i32,
    },
    /// 实时区域的播报文本变化或区域新出现。
    LiveRegionChanged {
        node: i32,
    },
    Focus {
        node: i32,
    },
    Property {
        target: Option<i32>,
        change: PropertyChange,
    },
    ChildAdded {
        child: i32,
    },
    ChildRemoved {
        parent: Option<i32>,
        child: i32,
    },
    ChildrenReordered {
        parent: Option<i32>,
    },
    /// SelectionItem 从未选中变为选中。
    ElementSelected {
        node: i32,
    },
    /// SelectionItem 从选中变为未选中。
    ElementRemovedFromSelection {
        node: i32,
    },
    /// 容器的选中集合发生变化，客户端应重新调用 GetSelection。
    SelectionInvalidated {
        container: i32,
    },
}

/// 一次提交产生的事件序列；顺序固定为结构、属性、焦点。
pub(super) struct EventPlan(Vec<Event>);

/// 比较上一棵发布树与本次树，生成至多一条事件对应一处变化的计划。
///
/// `foreground` 是发布时的窗口前台状态。后台窗口的焦点变化不投递聚焦事件；
/// 之后窗口激活只改变 `HasKeyboardFocus` 查询结果，不会补发焦点事件。
pub(super) fn plan(
    previous: Option<&AccessibilityTree>,
    next: &AccessibilityTree,
    foreground: bool,
) -> EventPlan {
    let mut events = Vec::new();
    let Some(previous) = previous else {
        return EventPlan(events);
    };
    let previous_by_runtime: HashMap<i32, &AccessibleNode> = previous
        .iter()
        .filter_map(|node| node.runtime_id.map(|id| (id, node)))
        .collect();
    let next_by_runtime: HashMap<i32, &AccessibleNode> = next
        .iter()
        .filter_map(|node| node.runtime_id.map(|id| (id, node)))
        .collect();

    // 关闭事件先于其它事件规划，并留给发布路径在替换树之前按旧树投递：
    // 元素已经消失后 provider 无法再解析它的 runtime ID。倒序前序遍历让
    // 子层 overlay（例如菜单）先于外层对话框关闭。
    for node in previous.nodes.iter().rev() {
        let Some(kind) = overlay_kind(node) else {
            continue;
        };
        let Some(runtime_id) = node.runtime_id else {
            continue;
        };
        let still_present = next_by_runtime
            .get(&runtime_id)
            .and_then(|node| overlay_kind(node))
            == Some(kind);
        if still_present {
            continue;
        }
        events.push(match kind {
            OverlayKind::Window => Event::WindowClosed { node: runtime_id },
            OverlayKind::Menu => Event::MenuClosed { node: runtime_id },
            OverlayKind::ToolTip => Event::ToolTipClosed { node: runtime_id },
        });
    }

    // 打开事件按前序投递：外层对话框先于其内部菜单/提示出现。
    for node in next.iter() {
        let Some(kind) = overlay_kind(node) else {
            continue;
        };
        let Some(runtime_id) = node.runtime_id else {
            continue;
        };
        let was_present = previous_by_runtime
            .get(&runtime_id)
            .and_then(|node| overlay_kind(node))
            == Some(kind);
        if was_present {
            continue;
        }
        events.push(match kind {
            OverlayKind::Window => Event::WindowOpened { node: runtime_id },
            OverlayKind::Menu => Event::MenuOpened { node: runtime_id },
            OverlayKind::ToolTip => Event::ToolTipOpened { node: runtime_id },
        });
    }

    // 结构：按前序遍历本次树的父节点。新子树只在本层产生一条 ChildAdded；
    // 其内部子节点由客户端在收到事件后重新读取。已移除的子树同理。
    for parent in next.iter() {
        let old_parent = match parent.runtime_id {
            None => previous.root(),
            Some(id) => match previous_by_runtime.get(&id) {
                Some(node) => *node,
                None => continue,
            },
        };
        let old_children: Vec<Option<i32>> = previous
            .children(old_parent)
            .map(|node| node.runtime_id)
            .collect();
        let new_children: Vec<Option<i32>> =
            next.children(parent).map(|node| node.runtime_id).collect();
        let old_ids: HashSet<i32> = old_children.iter().flatten().copied().collect();
        let new_ids: HashSet<i32> = new_children.iter().flatten().copied().collect();
        let removed: Vec<i32> = old_children
            .iter()
            .flatten()
            .copied()
            .filter(|id| !new_ids.contains(id))
            .collect();
        let added: Vec<i32> = new_children
            .iter()
            .flatten()
            .copied()
            .filter(|id| !old_ids.contains(id))
            .collect();
        if removed.is_empty() && added.is_empty() {
            let same_order = old_children
                .iter()
                .copied()
                .eq(new_children.iter().copied());
            if !same_order {
                events.push(Event::ChildrenReordered {
                    parent: parent.runtime_id,
                });
            }
        } else {
            // 添加/移除会移动余下子节点的位置；只有幸存子序列的相对顺序才
            // 表示真正的重排，避免把位移误报成 ChildrenReordered。
            let survivors_old: Vec<i32> = old_children
                .iter()
                .flatten()
                .copied()
                .filter(|id| new_ids.contains(id))
                .collect();
            let survivors_new: Vec<i32> = new_children
                .iter()
                .flatten()
                .copied()
                .filter(|id| old_ids.contains(id))
                .collect();
            for child in removed {
                events.push(Event::ChildRemoved {
                    parent: parent.runtime_id,
                    child,
                });
            }
            for child in added {
                events.push(Event::ChildAdded { child });
            }
            if survivors_old != survivors_new {
                events.push(Event::ChildrenReordered {
                    parent: parent.runtime_id,
                });
            }
        }
    }

    // 属性：只比较两次发布都存在的节点；新节点的初始状态由结构事件表达。
    // 根节点对应 HWND，原生启用状态由宿主窗口 provider 自己通知；这里再发
    // 一条同目标事件会让客户端收到两次 IsEnabled。
    for node in next.iter() {
        let Some(runtime_id) = node.runtime_id else {
            continue;
        };
        let Some(old) = previous_by_runtime.get(&runtime_id).copied() else {
            continue;
        };
        if old.enabled != node.enabled {
            events.push(Event::Property {
                target: Some(runtime_id),
                change: PropertyChange::Enabled {
                    old: old.enabled,
                    new: node.enabled,
                },
            });
        }
        if let (Some(old_state), Some(new_state)) = (
            toggle_value(old.toggle_state, old.indeterminate),
            toggle_value(node.toggle_state, node.indeterminate),
        ) && old_state != new_state
        {
            events.push(Event::Property {
                target: Some(runtime_id),
                change: PropertyChange::ToggleState {
                    old: old_state,
                    new: new_state,
                },
            });
        }
        if let (Some(old_value), Some(new_value)) = (old.value.as_deref(), node.value.as_deref())
            && old_value != new_value
        {
            events.push(Event::Property {
                target: Some(runtime_id),
                change: PropertyChange::Value {
                    old: old_value.to_owned(),
                    new: new_value.to_owned(),
                },
            });
        }
        if let (Some(old_selected), Some(new_selected)) = (old.selected, node.selected)
            && old_selected != new_selected
        {
            events.push(Event::Property {
                target: Some(runtime_id),
                change: PropertyChange::IsSelected {
                    old: old_selected,
                    new: new_selected,
                },
            });
            // ElementSelected/Removed 与属性变化成对投递：客户端可以选择
            // 监听事件或轮询属性，两者描述同一次提交。
            if new_selected {
                events.push(Event::ElementSelected { node: runtime_id });
            } else {
                events.push(Event::ElementRemovedFromSelection { node: runtime_id });
            }
        }
        if old.is_selection_container() && node.is_selection_container() {
            let old_multiple = old.multi_selectable == Some(true);
            let new_multiple = node.multi_selectable == Some(true);
            if old_multiple != new_multiple {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::CanSelectMultiple {
                        old: old_multiple,
                        new: new_multiple,
                    },
                });
            }
            if old.required != node.required {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::IsSelectionRequired {
                        old: old.required,
                        new: node.required,
                    },
                });
            }
        }
        if let (Some(old_expanded), Some(new_expanded)) = (old.expanded, node.expanded)
            && old_expanded != new_expanded
        {
            events.push(Event::Property {
                target: Some(runtime_id),
                change: PropertyChange::ExpandCollapseState {
                    old: old_expanded,
                    new: new_expanded,
                },
            });
        }
        if let (Some(old_range), Some(new_range)) = (old.range, node.range) {
            if old_range.value() != new_range.value() {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::RangeValue {
                        old: old_range.value(),
                        new: new_range.value(),
                    },
                });
            }
            if old_range.min() != new_range.min() {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::RangeMinimum {
                        old: old_range.min(),
                        new: new_range.min(),
                    },
                });
            }
            if old_range.max() != new_range.max() {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::RangeMaximum {
                        old: old_range.max(),
                        new: new_range.max(),
                    },
                });
            }
            if old_range.small_change() != new_range.small_change() {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::RangeSmallChange {
                        old: old_range.small_change(),
                        new: new_range.small_change(),
                    },
                });
            }
            if old_range.large_change() != new_range.large_change() {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::RangeLargeChange {
                        old: old_range.large_change(),
                        new: new_range.large_change(),
                    },
                });
            }
            if old_range.read_only() != new_range.read_only() {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::RangeReadOnly {
                        old: old_range.read_only(),
                        new: new_range.read_only(),
                    },
                });
            }
        }
        // 对话框在两次发布之间切换 `modal` 时通知 WindowPattern.IsModal。
        // 对话框新出现或消失由 WindowOpened/WindowClosed 表达。
        if old.is_dialog() && node.is_dialog() {
            let old_modal = old.modal() == Some(true);
            let new_modal = node.modal() == Some(true);
            if old_modal != new_modal {
                events.push(Event::Property {
                    target: Some(runtime_id),
                    change: PropertyChange::IsModal {
                        old: old_modal,
                        new: new_modal,
                    },
                });
            }
        }
        // 实时区域在 `status` 与 `alert` 之间切换时通知 LiveSetting；
        // 从非实时区域变为实时区域由播报事件表达。
        if let (Some(old_live), Some(new_live)) = (old.live_region(), node.live_region())
            && old_live != new_live
        {
            events.push(Event::Property {
                target: Some(runtime_id),
                change: PropertyChange::LiveSetting {
                    old: old_live,
                    new: new_live,
                },
            });
        }
        // 字段无效状态按 IsDataValidForForm 的正向语义比较：未声明 invalid
        // 的节点保持有效默认值，状态的出现在一次发布内也通知客户端。
        let old_valid = old.invalid() != Some(true);
        let new_valid = node.invalid() != Some(true);
        if old_valid != new_valid {
            events.push(Event::Property {
                target: Some(runtime_id),
                change: PropertyChange::FormValidity {
                    old: old_valid,
                    new: new_valid,
                },
            });
        }
    }

    // 滚动只投递属性事件；窗口根没有 provider 本地 runtime ID，目标为空。
    plan_scroll(
        previous.root().scroll,
        next.root().scroll,
        None,
        &mut events,
    );
    for node in next.iter() {
        let Some(runtime_id) = node.runtime_id else {
            continue;
        };
        let Some(old) = previous_by_runtime.get(&runtime_id).copied() else {
            continue;
        };
        plan_scroll(old.scroll, node.scroll, Some(runtime_id), &mut events);
    }

    // 容器的选中集合变化：每个容器在一次发布中至多一条 Invalidate，
    // 直接把客户端引向 GetSelection，而不是为每个子项推断增删。
    for node in next.iter() {
        let Some(runtime_id) = node.runtime_id else {
            continue;
        };
        if !node.is_selection_container() {
            continue;
        }
        let Some(old) = previous_by_runtime.get(&runtime_id).copied() else {
            continue;
        };
        if !old.is_selection_container() {
            continue;
        }
        if selected_items(previous, old) != selected_items(next, node) {
            events.push(Event::SelectionInvalidated {
                container: runtime_id,
            });
        }
    }

    // 实时区域播报：一次发布每个区域至多一条；文本没有变化时不重复播报。
    // 新出现的区域立即播报（toast 在插入的同一份提交里就带有文本）。
    let mut changed: Vec<(usize, i32)> = Vec::new();
    for (index, node) in next.nodes.iter().enumerate() {
        if node.live_region().is_none() {
            continue;
        }
        let Some(text) = node.live_text() else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let Some(runtime_id) = node.runtime_id else {
            continue;
        };
        let announce = match previous_by_runtime.get(&runtime_id) {
            None => true,
            Some(old) => match old.live_region() {
                None => true,
                Some(_) => old.live_text() != node.live_text(),
            },
        };
        if announce {
            changed.push((index, runtime_id));
        }
    }
    // 子树文本变化会同时改变嵌套的实时区域；同一路径只播报最内层，避免
    // 同一段文本被外层与内层各读一次。
    let mut covered = HashSet::new();
    for (index, _) in &changed {
        let mut parent = next.parent_index(*index);
        while let Some(ancestor) = parent {
            covered.insert(ancestor);
            parent = next.parent_index(ancestor);
        }
    }
    for (index, runtime_id) in changed {
        if !covered.contains(&index) {
            events.push(Event::LiveRegionChanged { node: runtime_id });
        }
    }

    // 焦点最后投递：客户端先看到结构变化，再按新节点定位焦点。
    if foreground {
        let old_focus = focused_runtime(previous);
        let new_focus = focused_runtime(next);
        if old_focus != new_focus
            && let Some(node) = new_focus
        {
            events.push(Event::Focus { node });
        }
    }

    EventPlan(events)
}

/// 会改变 UIA 控件生命周期事件的 overlay 角色。
#[derive(Clone, Copy, PartialEq, Eq)]
enum OverlayKind {
    Window,
    Menu,
    ToolTip,
}

/// 角色到 overlay 生命周期类别的映射；其它角色不产生打开/关闭事件。
fn overlay_kind(node: &AccessibleNode) -> Option<OverlayKind> {
    match node.role()? {
        Role::Dialog | Role::AlertDialog => Some(OverlayKind::Window),
        Role::Menu => Some(OverlayKind::Menu),
        Role::Tooltip => Some(OverlayKind::ToolTip),
        _ => None,
    }
}

/// 在发布线程上投递计划；单条事件失败不会阻止后续事件。
///
/// 目标是本次刚发布的树中的节点；`tree` 与计划和发布在同一线程上产生，
/// 中间不会插入另一次发布。
pub(super) fn raise(window: &Arc<WindowAccessibility>, tree: &AccessibilityTree, plan: &EventPlan) {
    if plan.0.is_empty() || !crate::host::uia_clients_listening() {
        return;
    }
    for event in &plan.0 {
        match event {
            // 关闭事件目标已经离开本次发布，由 `raise_closed` 在替换树之前
            // 按旧树投递；这里不能重复投递。
            Event::WindowClosed { .. } | Event::MenuClosed { .. } | Event::ToolTipClosed { .. } => {
                continue;
            }
            Event::WindowOpened { node } => {
                raise_automation_event(window, tree, *node, UIA_Window_WindowOpenedEventId);
            }
            Event::MenuOpened { node } => {
                raise_automation_event(window, tree, *node, UIA_MenuOpenedEventId);
            }
            Event::ToolTipOpened { node } => {
                raise_automation_event(window, tree, *node, UIA_ToolTipOpenedEventId);
            }
            Event::LiveRegionChanged { node } => {
                raise_automation_event(window, tree, *node, UIA_LiveRegionChangedEventId);
            }
            Event::Focus { node } => {
                let Some(provider) = provider_for(window, tree, Some(*node)) else {
                    continue;
                };
                // 安全：provider 在一次调用期间有效；UIA 只读取它并转发事件。
                let _ = unsafe {
                    UiaRaiseAutomationEvent(&provider, UIA_AutomationFocusChangedEventId)
                };
            }
            Event::Property { target, change } => {
                let Some(provider) = provider_for(window, tree, *target) else {
                    continue;
                };
                let (property, old, new) = match change {
                    PropertyChange::Enabled { old, new } => (
                        UIA_IsEnabledPropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                    PropertyChange::ToggleState { old, new } => (
                        UIA_ToggleToggleStatePropertyId,
                        toggle_variant(*old),
                        toggle_variant(*new),
                    ),
                    PropertyChange::Value { old, new } => (
                        UIA_ValueValuePropertyId,
                        bstr_variant(old),
                        bstr_variant(new),
                    ),
                    PropertyChange::IsSelected { old, new } => (
                        UIA_SelectionItemIsSelectedPropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                    PropertyChange::CanSelectMultiple { old, new } => (
                        UIA_SelectionCanSelectMultiplePropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                    PropertyChange::IsSelectionRequired { old, new } => (
                        UIA_SelectionIsSelectionRequiredPropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                    PropertyChange::FormValidity { old, new } => (
                        UIA_IsDataValidForFormPropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                    PropertyChange::ExpandCollapseState { old, new } => (
                        UIA_ExpandCollapseExpandCollapseStatePropertyId,
                        i32_variant(expand_collapse_state(*old).0),
                        i32_variant(expand_collapse_state(*new).0),
                    ),
                    PropertyChange::RangeValue { old, new } => (
                        UIA_RangeValueValuePropertyId,
                        f64_variant(*old),
                        f64_variant(*new),
                    ),
                    PropertyChange::RangeMinimum { old, new } => (
                        UIA_RangeValueMinimumPropertyId,
                        f64_variant(*old),
                        f64_variant(*new),
                    ),
                    PropertyChange::RangeMaximum { old, new } => (
                        UIA_RangeValueMaximumPropertyId,
                        f64_variant(*old),
                        f64_variant(*new),
                    ),
                    PropertyChange::RangeSmallChange { old, new } => (
                        UIA_RangeValueSmallChangePropertyId,
                        f64_variant(*old),
                        f64_variant(*new),
                    ),
                    PropertyChange::RangeLargeChange { old, new } => (
                        UIA_RangeValueLargeChangePropertyId,
                        f64_variant(*old),
                        f64_variant(*new),
                    ),
                    PropertyChange::RangeReadOnly { old, new } => (
                        UIA_RangeValueIsReadOnlyPropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                    PropertyChange::IsModal { old, new } => (
                        UIA_WindowIsModalPropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                    PropertyChange::LiveSetting { old, new } => (
                        UIA_LiveSettingPropertyId,
                        i32_variant(live_setting_value(*old)),
                        i32_variant(live_setting_value(*new)),
                    ),
                    PropertyChange::VerticalScrollPercent { old, new } => (
                        UIA_ScrollVerticalScrollPercentPropertyId,
                        f64_variant(*old),
                        f64_variant(*new),
                    ),
                    PropertyChange::HorizontalScrollPercent { old, new } => (
                        UIA_ScrollHorizontalScrollPercentPropertyId,
                        f64_variant(*old),
                        f64_variant(*new),
                    ),
                    PropertyChange::VerticallyScrollable { old, new } => (
                        UIA_ScrollVerticallyScrollablePropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                    PropertyChange::HorizontallyScrollable { old, new } => (
                        UIA_ScrollHorizontallyScrollablePropertyId,
                        bool_variant(*old),
                        bool_variant(*new),
                    ),
                };
                // 安全：两个 VARIANT 在调用期间存活；UIA 复制事件参数。
                let _ = unsafe {
                    UiaRaiseAutomationPropertyChangedEvent(&provider, property, &old, &new)
                };
            }
            Event::ChildAdded { child } => {
                let Some(provider) = provider_for(window, tree, Some(*child)) else {
                    continue;
                };
                // 安全：新增子节点的 provider 在调用期间有效；其余结构参数为空。
                let _ = unsafe {
                    UiaRaiseStructureChangedEvent(
                        &provider,
                        StructureChangeType_ChildAdded,
                        std::ptr::null_mut(),
                        0,
                    )
                };
            }
            Event::ChildRemoved { parent, child } => {
                let Some(provider) = provider_for(window, tree, *parent) else {
                    continue;
                };
                // 安全：runtime ID 数组在调用期间存活；移除事件按 UIA 契约
                // 携带被移除子节点的 runtime ID。
                let mut runtime_id = [UiaAppendRuntimeId as i32, *child];
                let _ = unsafe {
                    UiaRaiseStructureChangedEvent(
                        &provider,
                        StructureChangeType_ChildRemoved,
                        runtime_id.as_mut_ptr(),
                        runtime_id.len() as i32,
                    )
                };
            }
            Event::ChildrenReordered { parent } => {
                let Some(provider) = provider_for(window, tree, *parent) else {
                    continue;
                };
                // 安全：重排事件的目标是父节点；runtime ID 参数为空。
                let _ = unsafe {
                    UiaRaiseStructureChangedEvent(
                        &provider,
                        StructureChangeType_ChildrenReordered,
                        std::ptr::null_mut(),
                        0,
                    )
                };
            }
            Event::ElementSelected { node } => {
                let Some(provider) = provider_for(window, tree, Some(*node)) else {
                    continue;
                };
                // 安全：provider 在一次调用期间有效；UIA 只读取它并转发事件。
                let _ = unsafe {
                    UiaRaiseAutomationEvent(&provider, UIA_SelectionItem_ElementSelectedEventId)
                };
            }
            Event::ElementRemovedFromSelection { node } => {
                let Some(provider) = provider_for(window, tree, Some(*node)) else {
                    continue;
                };
                // 安全：同上。
                let _ = unsafe {
                    UiaRaiseAutomationEvent(
                        &provider,
                        UIA_SelectionItem_ElementRemovedFromSelectionEventId,
                    )
                };
            }
            Event::SelectionInvalidated { container } => {
                let Some(provider) = provider_for(window, tree, Some(*container)) else {
                    continue;
                };
                // 安全：同上。
                let _ =
                    unsafe { UiaRaiseAutomationEvent(&provider, UIA_Selection_InvalidatedEventId) };
            }
        }
    }
}

/// 在替换发布树之前投递关闭事件。
///
/// `tree` 是即将被替换的旧树；此时窗口仍发布着它，provider 能解析目标。
/// 只处理关闭事件，其它事件由 [`raise`] 在替换之后按新树投递。
pub(super) fn raise_closed(
    window: &Arc<WindowAccessibility>,
    tree: &AccessibilityTree,
    plan: &EventPlan,
) {
    if plan.0.is_empty() || !crate::host::uia_clients_listening() {
        return;
    }
    for event in &plan.0 {
        let (node, event_id) = match event {
            Event::WindowClosed { node } => (*node, UIA_Window_WindowClosedEventId),
            Event::MenuClosed { node } => (*node, UIA_MenuClosedEventId),
            Event::ToolTipClosed { node } => (*node, UIA_ToolTipClosedEventId),
            _ => continue,
        };
        raise_automation_event(window, tree, node, event_id);
    }
}

fn raise_automation_event(
    window: &Arc<WindowAccessibility>,
    tree: &AccessibilityTree,
    node: i32,
    event_id: windows::Win32::UI::Accessibility::UIA_EVENT_ID,
) {
    let Some(provider) = provider_for(window, tree, Some(node)) else {
        return;
    };
    // 安全：provider 在一次调用期间有效；UIA 只读取它并转发事件。
    let _ = unsafe { UiaRaiseAutomationEvent(&provider, event_id) };
}

fn provider_for(
    window: &Arc<WindowAccessibility>,
    tree: &AccessibilityTree,
    target: Option<i32>,
) -> Option<IRawElementProviderSimple> {
    let key = match target {
        None => ProviderKey::Window,
        Some(runtime_id) => {
            let node = tree
                .iter()
                .find(|node| node.runtime_id == Some(runtime_id))?;
            ProviderKey::Node(node.node_id()?)
        }
    };
    Some(
        ZenProvider {
            window: Arc::downgrade(window),
            key,
        }
        .into(),
    )
}

fn toggle_variant(value: ToggleValue) -> VARIANT {
    let state = match value {
        ToggleValue::Off => ToggleState_Off,
        ToggleValue::On => ToggleState_On,
        ToggleValue::Indeterminate => ToggleState_Indeterminate,
    };
    i32_variant(state.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::accessibility::{ControlType, LiveRegion, RangeValue};
    use zenui_presentation::SnapshotActions;
    use zenui_render::Rect;
    use zenui_style::vocabulary::Role;

    #[derive(Clone, Copy)]
    struct Spec {
        runtime: i32,
        parent: Option<usize>,
        enabled: bool,
        focused: bool,
        toggle: Option<bool>,
        indeterminate: Option<bool>,
        value: Option<&'static str>,
        selected: Option<bool>,
        expanded: Option<bool>,
        range: Option<RangeValue>,
        multi_selectable: Option<bool>,
        required: bool,
        invalid: Option<bool>,
        help_text: Option<&'static str>,
        role: Option<Role>,
        modal: Option<bool>,
        live: Option<LiveRegion>,
        live_text: &'static str,
        scroll: Option<super::super::ScrollGeometry>,
    }

    impl Spec {
        fn child(runtime: i32) -> Self {
            Self {
                runtime,
                parent: None,
                enabled: true,
                focused: false,
                toggle: None,
                indeterminate: None,
                value: None,
                selected: None,
                expanded: None,
                range: None,
                multi_selectable: None,
                required: false,
                invalid: None,
                help_text: None,
                role: None,
                modal: None,
                live: None,
                live_text: "",
                scroll: None,
            }
        }

        fn role(self, role: Role) -> Self {
            Self {
                role: Some(role),
                ..self
            }
        }

        fn modal(self, modal: bool) -> Self {
            Self {
                modal: Some(modal),
                ..self
            }
        }

        fn live(self, live: LiveRegion, text: &'static str) -> Self {
            Self {
                live: Some(live),
                live_text: text,
                ..self
            }
        }

        fn under(runtime: i32, parent: usize) -> Self {
            Self {
                parent: Some(parent),
                ..Self::child(runtime)
            }
        }

        fn focused(self) -> Self {
            Self {
                focused: true,
                ..self
            }
        }

        fn disabled(self) -> Self {
            Self {
                enabled: false,
                ..self
            }
        }

        fn toggled(self, state: bool) -> Self {
            Self {
                toggle: Some(state),
                ..self
            }
        }

        fn indeterminate(self, indeterminate: bool) -> Self {
            Self {
                indeterminate: Some(indeterminate),
                ..self
            }
        }

        fn valued(self, value: &'static str) -> Self {
            Self {
                value: Some(value),
                ..self
            }
        }

        fn selected(self, selected: bool) -> Self {
            Self {
                selected: Some(selected),
                ..self
            }
        }

        fn expanded(self, expanded: bool) -> Self {
            Self {
                expanded: Some(expanded),
                ..self
            }
        }

        fn ranged(self, range: RangeValue) -> Self {
            Self {
                range: Some(range),
                ..self
            }
        }

        fn multi(self, multi_selectable: bool) -> Self {
            Self {
                multi_selectable: Some(multi_selectable),
                ..self
            }
        }

        fn required(self) -> Self {
            Self {
                required: true,
                ..self
            }
        }

        fn invalid(self, invalid: bool) -> Self {
            Self {
                invalid: Some(invalid),
                ..self
            }
        }

        fn scrolling(self, scroll: super::super::ScrollGeometry) -> Self {
            Self {
                scroll: Some(scroll),
                ..self
            }
        }
    }

    /// 合成树只用于纯规划测试：节点身份是 runtime ID，不构造 NodeId。
    fn tree(root_enabled: bool, specs: &[Spec]) -> AccessibilityTree {
        let mut nodes = vec![AccessibleNode {
            node_id: None,
            runtime_id: None,
            control_type: ControlType::Window,
            role: None,
            modal: None,
            live: None,
            live_text: String::new(),
            tag: "test",
            name: String::new(),
            automation_id: String::new(),
            access_key: None,
            enabled: root_enabled,
            aria_disabled: false,
            focusable: false,
            focused: false,
            active_descendant: None,
            offscreen: false,
            toggle_state: None,
            indeterminate: None,
            selected: None,
            expanded: None,
            multi_selectable: None,
            required: false,
            invalid: None,
            help_text: None,
            range: None,
            selection_container: false,
            level: None,
            position_in_set: None,
            size_of_set: None,
            orientation: None,
            sort_direction: None,
            column_index: None,
            column_count: None,
            grid: None,
            grid_item: None,
            table: None,
            table_item: None,
            actions: SnapshotActions::default(),
            value: None,
            composing: false,
            password: false,
            read_only: false,
            text: None,
            scroll: None,
            rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            parent: None,
            children: Vec::new(),
        }];
        for spec in specs {
            let index = nodes.len();
            let parent = spec.parent.map_or(0, |parent| parent + 1);
            nodes.push(AccessibleNode {
                node_id: None,
                runtime_id: Some(spec.runtime),
                control_type: ControlType::Custom,
                role: spec.role,
                modal: spec.modal,
                live: spec.live,
                live_text: spec.live_text.to_owned(),
                tag: "test",
                name: String::new(),
                automation_id: String::new(),
                access_key: None,
                enabled: spec.enabled,
                aria_disabled: false,
                focusable: true,
                focused: spec.focused,
                active_descendant: None,
                offscreen: false,
                toggle_state: spec.toggle,
                indeterminate: spec.indeterminate,
                selected: spec.selected,
                expanded: spec.expanded,
                multi_selectable: spec.multi_selectable,
                required: spec.required,
                invalid: spec.invalid,
                help_text: spec.help_text.map(str::to_owned),
                range: spec.range,
                selection_container: false,
                level: None,
                position_in_set: None,
                size_of_set: None,
                orientation: None,
                sort_direction: None,
                column_index: None,
                column_count: None,
                grid: None,
                grid_item: None,
                table: None,
                table_item: None,
                actions: SnapshotActions::default(),
                value: spec.value.map(str::to_owned),
                composing: false,
                password: false,
                read_only: false,
                text: None,
                scroll: spec.scroll,
                rect: Rect::new(0.0, 0.0, 10.0, 10.0),
                parent: Some(parent),
                children: Vec::new(),
            });
            nodes[parent].children.push(index);
        }
        // 与真实派生一致：非根节点只要有直接子节点声明 selected 就是容器。
        let containers: Vec<bool> = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                index > 0
                    && node
                        .children
                        .iter()
                        .any(|child| nodes[*child].selected.is_some())
            })
            .collect();
        for (node, container) in nodes.iter_mut().zip(containers) {
            node.selection_container = container;
        }
        AccessibilityTree {
            nodes,
            by_node: HashMap::new(),
            scale: 1.0,
        }
    }

    fn events(
        previous: &AccessibilityTree,
        next: &AccessibilityTree,
        foreground: bool,
    ) -> Vec<Event> {
        plan(Some(previous), next, foreground).0
    }

    #[test]
    fn form_validity_changes_report_the_positive_uia_property() {
        let valid = tree(true, &[Spec::child(1)]);
        let invalid = tree(true, &[Spec::child(1).invalid(true)]);
        assert_eq!(
            events(&valid, &invalid, true),
            [Event::Property {
                target: Some(1),
                change: PropertyChange::FormValidity {
                    old: true,
                    new: false,
                },
            }]
        );
        assert_eq!(
            events(&invalid, &valid, true),
            [Event::Property {
                target: Some(1),
                change: PropertyChange::FormValidity {
                    old: false,
                    new: true,
                },
            }]
        );
        assert!(
            events(&valid, &tree(true, &[Spec::child(1)]), true).is_empty(),
            "nodes without an invalid state never report form validity changes"
        );
    }

    #[test]
    fn unchanged_and_first_trees_emit_nothing() {
        let old = tree(true, &[Spec::child(1).focused(), Spec::child(2)]);
        let next = tree(true, &[Spec::child(1).focused(), Spec::child(2)]);
        assert!(events(&old, &next, true).is_empty());
        assert!(plan(None, &next, true).0.is_empty());
    }

    #[test]
    fn focus_changes_are_announced_once_only_while_foreground() {
        let old = tree(true, &[Spec::child(1).focused(), Spec::child(2)]);
        let next = tree(true, &[Spec::child(1), Spec::child(2).focused()]);
        assert_eq!(events(&old, &next, true), [Event::Focus { node: 2 }]);
        assert!(events(&old, &next, false).is_empty());
    }

    #[test]
    fn a_background_focus_change_is_not_replayed_on_activation() {
        let old = tree(true, &[Spec::child(1).focused(), Spec::child(2)]);
        let next = tree(true, &[Spec::child(1), Spec::child(2).focused()]);
        assert!(events(&old, &next, false).is_empty());
        // 激活后 HasKeyboardFocus 由查询返回 true，但焦点没有再次变化。
        assert!(events(&next, &next, true).is_empty());
    }

    #[test]
    fn clearing_focus_is_not_a_focus_event() {
        // UIA 没有“焦点丢失”事件；客户端以 GetFocus/GetFocusedElement 为空
        // 观察这一状态，不能把根节点当作新焦点来播报。
        let old = tree(true, &[Spec::child(1).focused(), Spec::child(2)]);
        let next = tree(true, &[Spec::child(1), Spec::child(2)]);
        assert!(events(&old, &next, true).is_empty());
    }

    #[test]
    fn enabled_toggle_and_value_changes_emit_one_property_event_each() {
        // checked 与类型化按下状态都归约为 toggle_state，共用 ToggleState 属性。
        let old = tree(
            true,
            &[Spec::child(1).toggled(false), Spec::child(2).valued("a")],
        );
        let next = tree(
            true,
            &[
                Spec::child(1).disabled().toggled(true),
                Spec::child(2).valued("ab"),
            ],
        );
        assert_eq!(
            events(&old, &next, true),
            [
                Event::Property {
                    target: Some(1),
                    change: PropertyChange::Enabled {
                        old: true,
                        new: false,
                    },
                },
                Event::Property {
                    target: Some(1),
                    change: PropertyChange::ToggleState {
                        old: ToggleValue::Off,
                        new: ToggleValue::On,
                    },
                },
                Event::Property {
                    target: Some(2),
                    change: PropertyChange::Value {
                        old: "a".to_owned(),
                        new: "ab".to_owned(),
                    },
                },
            ]
        );
    }

    #[test]
    fn indeterminate_reports_a_toggle_state_transition_of_its_own() {
        let off = tree(true, &[Spec::child(1).toggled(false)]);
        let mixed = tree(true, &[Spec::child(1).toggled(false).indeterminate(true)]);
        assert_eq!(
            events(&off, &mixed, true),
            [Event::Property {
                target: Some(1),
                change: PropertyChange::ToggleState {
                    old: ToggleValue::Off,
                    new: ToggleValue::Indeterminate,
                },
            }]
        );

        let on = tree(true, &[Spec::child(1).toggled(true).indeterminate(false)]);
        assert_eq!(
            events(&mixed, &on, true),
            [Event::Property {
                target: Some(1),
                change: PropertyChange::ToggleState {
                    old: ToggleValue::Indeterminate,
                    new: ToggleValue::On,
                },
            }]
        );
    }

    #[test]
    fn disabling_and_reenabling_a_window_reports_each_changed_property_once() {
        let enabled_tree = tree(true, &[Spec::child(1), Spec::child(2)]);
        let disabled_tree = tree(
            false,
            &[Spec::child(1).disabled(), Spec::child(2).disabled()],
        );
        let enabled = |target: Option<i32>, old: bool, new: bool| Event::Property {
            target,
            change: PropertyChange::Enabled { old, new },
        };
        // 根是 HWND 的宿主窗口 provider；它自己通知原生 IsEnabled。
        assert_eq!(
            events(&enabled_tree, &disabled_tree, true),
            [enabled(Some(1), true, false), enabled(Some(2), true, false),]
        );
        assert_eq!(
            events(&disabled_tree, &enabled_tree, true),
            [enabled(Some(1), false, true), enabled(Some(2), false, true),]
        );
    }

    #[test]
    fn added_and_removed_children_emit_one_structure_event_each() {
        let old = tree(true, &[Spec::child(1), Spec::child(2)]);
        let next = tree(true, &[Spec::child(2), Spec::child(3)]);
        assert_eq!(
            events(&old, &next, true),
            [
                Event::ChildRemoved {
                    parent: None,
                    child: 1,
                },
                Event::ChildAdded { child: 3 },
            ]
        );
    }

    #[test]
    fn nested_children_report_the_parent_runtime_id() {
        let old = tree(
            true,
            &[Spec::child(10), Spec::under(11, 0), Spec::under(12, 0)],
        );
        let next = tree(
            true,
            &[Spec::child(10), Spec::under(12, 0), Spec::under(13, 0)],
        );
        assert_eq!(
            events(&old, &next, true),
            [
                Event::ChildRemoved {
                    parent: Some(10),
                    child: 11,
                },
                Event::ChildAdded { child: 13 },
            ]
        );
    }

    #[test]
    fn keyed_reordering_emits_one_event_on_the_parent() {
        let old = tree(true, &[Spec::child(1), Spec::child(2), Spec::child(3)]);
        let next = tree(true, &[Spec::child(3), Spec::child(1), Spec::child(2)]);
        assert_eq!(
            events(&old, &next, true),
            [Event::ChildrenReordered { parent: None }]
        );
    }

    #[test]
    fn a_reorder_coinciding_with_add_or_remove_is_still_reported() {
        let old = tree(true, &[Spec::child(1), Spec::child(2), Spec::child(3)]);
        let next = tree(true, &[Spec::child(3), Spec::child(1)]);
        assert_eq!(
            events(&old, &next, true),
            [
                Event::ChildRemoved {
                    parent: None,
                    child: 2,
                },
                Event::ChildrenReordered { parent: None },
            ]
        );

        let old = tree(true, &[Spec::child(1), Spec::child(2)]);
        let next = tree(true, &[Spec::child(3), Spec::child(2), Spec::child(1)]);
        assert_eq!(
            events(&old, &next, true),
            [
                Event::ChildAdded { child: 3 },
                Event::ChildrenReordered { parent: None },
            ]
        );
    }

    #[test]
    fn a_new_or_removed_subtree_reports_only_its_top_level_child() {
        let old = tree(true, &[Spec::child(1)]);
        let next = tree(true, &[Spec::child(1), Spec::child(3), Spec::under(4, 1)]);
        assert_eq!(events(&old, &next, true), [Event::ChildAdded { child: 3 }]);
        assert_eq!(
            events(&next, &old, true),
            [Event::ChildRemoved {
                parent: None,
                child: 3,
            }]
        );
    }

    #[test]
    fn events_are_ordered_structure_then_property_then_focus() {
        let old = tree(
            true,
            &[
                Spec::child(1).focused().toggled(false),
                Spec::child(2).toggled(false),
            ],
        );
        let next = tree(
            true,
            &[Spec::child(2).toggled(true), Spec::child(3).focused()],
        );
        assert_eq!(
            events(&old, &next, true),
            [
                Event::ChildRemoved {
                    parent: None,
                    child: 1,
                },
                Event::ChildAdded { child: 3 },
                Event::Property {
                    target: Some(2),
                    change: PropertyChange::ToggleState {
                        old: ToggleValue::Off,
                        new: ToggleValue::On,
                    },
                },
                Event::Focus { node: 3 },
            ]
        );
    }

    #[test]
    fn a_new_node_reports_no_property_events_for_its_initial_state() {
        let old = tree(true, &[Spec::child(1).valued("a")]);
        let next = tree(
            true,
            &[Spec::child(1).valued("a"), Spec::child(2).valued("b")],
        );
        assert_eq!(events(&old, &next, true), [Event::ChildAdded { child: 2 }]);
    }

    #[test]
    fn selection_expand_and_range_changes_emit_one_event_each_in_order() {
        let range = |value: f64, max: f64, step: f64, read_only: bool| {
            RangeValue::new(value, 0.0, max, Some(step), read_only)
        };
        let old = tree(
            true,
            &[
                Spec::child(1),
                Spec::under(2, 0).selected(false),
                Spec::under(3, 0).selected(true),
                Spec::child(4).expanded(false),
                Spec::child(5).ranged(range(1.0, 10.0, 1.0, false)),
            ],
        );
        let next = tree(
            true,
            &[
                Spec::child(1),
                Spec::under(2, 0).selected(true),
                Spec::under(3, 0).selected(false),
                Spec::child(4).expanded(true),
                Spec::child(5).ranged(range(3.0, 20.0, 2.0, true)),
            ],
        );
        assert_eq!(
            events(&old, &next, true),
            [
                Event::Property {
                    target: Some(2),
                    change: PropertyChange::IsSelected {
                        old: false,
                        new: true,
                    },
                },
                Event::ElementSelected { node: 2 },
                Event::Property {
                    target: Some(3),
                    change: PropertyChange::IsSelected {
                        old: true,
                        new: false,
                    },
                },
                Event::ElementRemovedFromSelection { node: 3 },
                Event::Property {
                    target: Some(4),
                    change: PropertyChange::ExpandCollapseState {
                        old: false,
                        new: true,
                    },
                },
                Event::Property {
                    target: Some(5),
                    change: PropertyChange::RangeValue { old: 1.0, new: 3.0 },
                },
                Event::Property {
                    target: Some(5),
                    change: PropertyChange::RangeMaximum {
                        old: 10.0,
                        new: 20.0,
                    },
                },
                Event::Property {
                    target: Some(5),
                    change: PropertyChange::RangeSmallChange { old: 1.0, new: 2.0 },
                },
                Event::Property {
                    target: Some(5),
                    change: PropertyChange::RangeLargeChange { old: 1.0, new: 2.0 },
                },
                Event::Property {
                    target: Some(5),
                    change: PropertyChange::RangeReadOnly {
                        old: false,
                        new: true,
                    },
                },
                Event::SelectionInvalidated { container: 1 },
            ]
        );
    }

    #[test]
    fn selection_events_need_a_change_and_coalesce_per_publication() {
        let old = tree(
            true,
            &[
                Spec::child(1),
                Spec::under(2, 0).selected(true),
                Spec::under(3, 0).selected(false),
            ],
        );
        // 相同选择与相同展开/范围不产生任何事件。
        let next = tree(
            true,
            &[
                Spec::child(1),
                Spec::under(2, 0).selected(true),
                Spec::under(3, 0).selected(false),
            ],
        );
        assert!(events(&old, &next, true).is_empty());

        // 多个项同时变化时，每个项各一条属性与选择事件，容器只失效一次。
        let next = tree(
            true,
            &[
                Spec::child(1),
                Spec::under(2, 0).selected(false),
                Spec::under(3, 0).selected(true),
            ],
        );
        assert_eq!(
            events(&old, &next, true),
            [
                Event::Property {
                    target: Some(2),
                    change: PropertyChange::IsSelected {
                        old: true,
                        new: false,
                    },
                },
                Event::ElementRemovedFromSelection { node: 2 },
                Event::Property {
                    target: Some(3),
                    change: PropertyChange::IsSelected {
                        old: false,
                        new: true,
                    },
                },
                Event::ElementSelected { node: 3 },
                Event::SelectionInvalidated { container: 1 },
            ]
        );
    }

    #[test]
    fn selection_container_capability_changes_emit_property_events() {
        let old = tree(
            true,
            &[
                Spec::child(1).multi(false),
                Spec::under(2, 0).selected(true),
            ],
        );
        let next = tree(
            true,
            &[
                Spec::child(1).multi(true).required(),
                Spec::under(2, 0).selected(true),
            ],
        );
        assert_eq!(
            events(&old, &next, true),
            [
                Event::Property {
                    target: Some(1),
                    change: PropertyChange::CanSelectMultiple {
                        old: false,
                        new: true,
                    },
                },
                Event::Property {
                    target: Some(1),
                    change: PropertyChange::IsSelectionRequired {
                        old: false,
                        new: true,
                    },
                },
            ]
        );
    }

    #[test]
    fn a_removed_node_produces_no_property_or_focus_event_for_itself() {
        let old = tree(true, &[Spec::child(1).focused().toggled(false)]);
        let next = tree(true, &[Spec::child(2).focused()]);
        assert_eq!(
            events(&old, &next, true),
            [
                Event::ChildRemoved {
                    parent: None,
                    child: 1,
                },
                Event::ChildAdded { child: 2 },
                Event::Focus { node: 2 },
            ]
        );
    }

    #[test]
    fn dialog_open_and_close_are_reported_once_on_appearance_and_removal() {
        let old = tree(true, &[Spec::child(1)]);
        let next = tree(
            true,
            &[
                Spec::child(1),
                Spec::child(2).role(Role::Dialog).modal(true),
            ],
        );
        assert_eq!(
            events(&old, &next, true),
            [
                Event::WindowOpened { node: 2 },
                Event::ChildAdded { child: 2 },
            ]
        );
        // 关闭事件排在结构事件之前，由发布路径按旧树投递。
        assert_eq!(
            events(&next, &old, true),
            [
                Event::WindowClosed { node: 2 },
                Event::ChildRemoved {
                    parent: None,
                    child: 2,
                },
            ]
        );
        // 同一份提交里没有变化时不重复投递。
        assert!(events(&next, &next, true).is_empty());
    }

    #[test]
    fn nested_overlays_close_inside_out_and_open_outside_in() {
        let old = tree(
            true,
            &[
                Spec::child(1).role(Role::Dialog).modal(true),
                Spec::under(2, 0).role(Role::Menu),
                Spec::under(3, 0).role(Role::Tooltip),
            ],
        );
        let next = tree(true, &[Spec::child(1)]);
        assert_eq!(
            events(&old, &next, true),
            [
                Event::ToolTipClosed { node: 3 },
                Event::MenuClosed { node: 2 },
                Event::WindowClosed { node: 1 },
                Event::ChildRemoved {
                    parent: Some(1),
                    child: 2,
                },
                Event::ChildRemoved {
                    parent: Some(1),
                    child: 3,
                },
            ],
            "nested lifecycle events close children before their dialog"
        );

        let reopened = tree(
            true,
            &[
                Spec::child(1).role(Role::Dialog).modal(true),
                Spec::under(2, 0).role(Role::Menu),
            ],
        );
        assert_eq!(
            events(&next, &reopened, true),
            [
                Event::WindowOpened { node: 1 },
                Event::MenuOpened { node: 2 },
                Event::ChildAdded { child: 2 },
            ]
        );
    }

    #[test]
    fn role_changes_close_the_old_overlay_kind_and_open_the_new_one() {
        let old = tree(true, &[Spec::child(1).role(Role::Menu)]);
        let next = tree(true, &[Spec::child(1).role(Role::Tooltip)]);
        assert_eq!(
            events(&old, &next, true),
            [
                Event::MenuClosed { node: 1 },
                Event::ToolTipOpened { node: 1 },
            ]
        );
    }

    #[test]
    fn modal_changes_emit_one_property_event_while_the_dialog_stays_open() {
        let old = tree(true, &[Spec::child(1).role(Role::Dialog).modal(false)]);
        let next = tree(true, &[Spec::child(1).role(Role::Dialog).modal(true)]);
        assert_eq!(
            events(&old, &next, true),
            [Event::Property {
                target: Some(1),
                change: PropertyChange::IsModal {
                    old: false,
                    new: true,
                },
            }]
        );
        assert!(events(&next, &next, true).is_empty());
    }

    #[test]
    fn live_regions_announce_new_and_changed_text_without_duplicates() {
        let old = tree(true, &[Spec::child(1).live(LiveRegion::Polite, "Saved")]);
        let same = tree(true, &[Spec::child(1).live(LiveRegion::Polite, "Saved")]);
        assert!(
            events(&old, &same, true).is_empty(),
            "an unchanged announcement is not repeated"
        );

        let changed = tree(true, &[Spec::child(1).live(LiveRegion::Polite, "Saved 2")]);
        assert_eq!(
            events(&old, &changed, true),
            [Event::LiveRegionChanged { node: 1 }]
        );

        let empty = tree(true, &[Spec::child(1).live(LiveRegion::Polite, "")]);
        assert!(
            events(&old, &empty, true).is_empty(),
            "an empty live region has nothing to announce"
        );

        let plain = tree(true, &[Spec::child(1)]);
        assert!(
            events(&old, &plain, true).is_empty(),
            "leaving a live region is a property change, not an announcement"
        );

        // 新插入的 toast 在同一份提交里已经带文本：结构事件之后播报一次。
        let inserted = tree(
            true,
            &[
                Spec::child(1),
                Spec::child(2).live(LiveRegion::Polite, "Sent"),
            ],
        );
        assert_eq!(
            events(&old, &inserted, true),
            [
                Event::ChildAdded { child: 2 },
                Event::LiveRegionChanged { node: 2 },
            ]
        );
    }

    #[test]
    fn nested_live_regions_announce_only_the_innermost_change() {
        let old = tree(
            true,
            &[
                Spec::child(1)
                    .role(Role::Status)
                    .live(LiveRegion::Polite, "Old"),
                Spec::under(2, 0)
                    .role(Role::Alert)
                    .live(LiveRegion::Assertive, "Old"),
            ],
        );
        let next = tree(
            true,
            &[
                Spec::child(1)
                    .role(Role::Status)
                    .live(LiveRegion::Polite, "New"),
                Spec::under(2, 0)
                    .role(Role::Alert)
                    .live(LiveRegion::Assertive, "New"),
            ],
        );
        assert_eq!(
            events(&old, &next, true),
            [Event::LiveRegionChanged { node: 2 }],
            "the outer region does not repeat the inner announcement"
        );
    }

    #[test]
    fn scroll_offset_and_scrollability_changes_emit_one_property_event_each() {
        use crate::host::accessibility::ScrollGeometry;

        let scrolled = |offset: i32, max: i32| ScrollGeometry::new(100.0, 400.0, offset, max);
        let old = tree(true, &[Spec::child(1).scrolling(scrolled(0, 300))]);
        let next = tree(true, &[Spec::child(1).scrolling(scrolled(100, 300))]);
        assert_eq!(
            events(&old, &next, true),
            [Event::Property {
                target: Some(1),
                change: PropertyChange::VerticalScrollPercent {
                    old: 0.0,
                    new: 100.0 / 300.0 * 100.0,
                },
            }],
            "one publication reports each changed scroll property once"
        );
        assert!(
            events(&next, &next, true).is_empty(),
            "an unchanged offset repeats nothing"
        );

        // 从不可滚动变为可滚动只投递可滚动性；百分比在可滚动前不存在。
        let hidden = tree(true, &[Spec::child(1).scrolling(scrolled(0, 0))]);
        assert_eq!(
            events(&hidden, &next, true),
            [Event::Property {
                target: Some(1),
                change: PropertyChange::VerticallyScrollable {
                    old: false,
                    new: true,
                },
            }]
        );
    }

    #[test]
    fn a_scrolled_virtual_row_window_reports_structure_then_scroll_once() {
        use crate::host::accessibility::ScrollGeometry;

        let scrolled = |offset: i32| ScrollGeometry::new(120.0, 600.0, offset, 480);
        let old = tree(
            true,
            &[
                Spec::child(99).scrolling(scrolled(0)),
                Spec::child(10),
                Spec::child(11),
                Spec::child(12),
            ],
        );
        let next = tree(
            true,
            &[
                Spec::child(99).scrolling(scrolled(20)),
                Spec::child(11),
                Spec::child(12),
                Spec::child(13),
            ],
        );
        assert_eq!(
            events(&old, &next, true),
            [
                Event::ChildRemoved {
                    parent: None,
                    child: 10,
                },
                Event::ChildAdded { child: 13 },
                Event::Property {
                    target: Some(99),
                    change: PropertyChange::VerticalScrollPercent {
                        old: 0.0,
                        new: 20.0 / 480.0 * 100.0,
                    },
                },
            ],
            "the entering row, leaving row and offset each report once"
        );
    }

    #[test]
    fn root_scroll_changes_target_the_window_provider() {
        use crate::host::accessibility::ScrollGeometry;

        let root = |offset: i32| ScrollGeometry::new(100.0, 400.0, offset, 300);
        let old = tree_with_root_scroll(true, root(0));
        let next = tree_with_root_scroll(true, root(150));
        assert_eq!(
            events(&old, &next, true),
            [Event::Property {
                target: None,
                change: PropertyChange::VerticalScrollPercent {
                    old: 0.0,
                    new: 50.0,
                },
            }]
        );
    }

    /// 带窗口根滚动几何的合成树；其它节点与 `tree` 一致。
    fn tree_with_root_scroll(
        enabled: bool,
        scroll: crate::host::accessibility::ScrollGeometry,
    ) -> AccessibilityTree {
        let mut tree = tree(enabled, &[]);
        tree.nodes[0].scroll = Some(scroll);
        tree
    }

    #[test]
    fn live_setting_changes_between_status_and_alert_emit_one_property_event() {
        let old = tree(
            true,
            &[Spec::child(1)
                .role(Role::Status)
                .live(LiveRegion::Polite, "Note")],
        );
        let next = tree(
            true,
            &[Spec::child(1)
                .role(Role::Alert)
                .live(LiveRegion::Assertive, "Note")],
        );
        assert_eq!(
            events(&old, &next, true),
            [Event::Property {
                target: Some(1),
                change: PropertyChange::LiveSetting {
                    old: LiveRegion::Polite,
                    new: LiveRegion::Assertive,
                },
            }]
        );
    }
}
