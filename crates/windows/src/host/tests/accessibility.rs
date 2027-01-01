//! UIA 派生树、provider 身份、模式动作与滚动；写动作经窗口唯一的队列结算（ADR-0012）。

use super::support::*;
use super::*;
use crate::host::accessibility::LiveRegion;
use crate::host::accessibility::ScrollStep;
use crate::host::accessibility::commit_scene;
use crate::host::scroll::{page_step, step_delta};
use std::ffi::c_void;
use zenui_render::ScrollOffset;

use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::UI::Accessibility::{
    ExpandCollapseState_Collapsed, ExpandCollapseState_Expanded, IExpandCollapseProvider,
    IGridItemProvider, IGridProvider, IRangeValueProvider, IScrollItemProvider,
    ISelectionItemProvider, ISelectionProvider, ITableItemProvider, ITableProvider,
    IWindowProvider, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId,
    UIA_ControlTypePropertyId, UIA_DataItemControlTypeId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId, UIA_ExpandCollapsePatternId,
    UIA_GridColumnCountPropertyId, UIA_GridItemColumnPropertyId, UIA_GridItemColumnSpanPropertyId,
    UIA_GridItemPatternId, UIA_GridItemRowPropertyId, UIA_GridItemRowSpanPropertyId,
    UIA_GridPatternId, UIA_GridRowCountPropertyId, UIA_HelpTextPropertyId,
    UIA_HyperlinkControlTypeId, UIA_IsDataValidForFormPropertyId, UIA_IsDialogPropertyId,
    UIA_IsPasswordPropertyId, UIA_IsRequiredForFormPropertyId, UIA_LevelPropertyId,
    UIA_LiveSettingPropertyId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_PROPERTY_ID,
    UIA_PaneControlTypeId, UIA_PositionInSetPropertyId, UIA_RangeValueIsReadOnlyPropertyId,
    UIA_RangeValueLargeChangePropertyId, UIA_RangeValueMaximumPropertyId,
    UIA_RangeValueMinimumPropertyId, UIA_RangeValuePatternId, UIA_RangeValueSmallChangePropertyId,
    UIA_RangeValueValuePropertyId, UIA_SelectionCanSelectMultiplePropertyId,
    UIA_SelectionIsSelectionRequiredPropertyId, UIA_SelectionItemIsSelectedPropertyId,
    UIA_SelectionItemPatternId, UIA_SelectionPatternId, UIA_SizeOfSetPropertyId,
    UIA_TabItemControlTypeId, UIA_TableItemPatternId, UIA_TablePatternId,
    UIA_TableRowOrColumnMajorPropertyId, UIA_TreeItemControlTypeId, UIA_WindowPatternId,
    WindowInteractionState_BlockedByModalWindow, WindowInteractionState_ReadyForUserInteraction,
    WindowVisualState_Normal,
};

#[test]
fn uia_scroll_percent_rounds_to_the_nearest_pixel_and_clamps() {
    assert_eq!(percent_offset(0.0, 101), Some(0));
    assert_eq!(percent_offset(50.0, 101), Some(51));
    assert_eq!(percent_offset(100.0, 101), Some(101));
    assert_eq!(
        percent_offset(-1.0, 101),
        None,
        "NoScroll is not a domain percent"
    );
    assert_eq!(percent_offset(f64::NAN, 101), None);
    assert_eq!(percent_offset(100.1, 101), None);
}

#[test]
fn uia_scroll_amounts_use_page_and_line_steps_and_clamp() {
    let scroll = |current: i32, step: i32, max: i32| (current + step).clamp(0, max);
    assert_eq!(
        scroll(0, step_delta(ScrollStep::Page(true), 40, 72), 100),
        40
    );
    assert_eq!(
        scroll(80, step_delta(ScrollStep::Page(true), 40, 72), 100),
        100
    );
    assert_eq!(
        scroll(0, step_delta(ScrollStep::Page(false), 40, 72), 100),
        0
    );
    assert_eq!(
        scroll(0, step_delta(ScrollStep::Line(true), 40, 72), 100),
        72
    );
    assert_eq!(
        scroll(72, step_delta(ScrollStep::Line(true), 40, 72), 100),
        100
    );
    assert_eq!(
        scroll(100, step_delta(ScrollStep::Line(true), 40, 72), 100),
        100
    );
    assert_eq!(
        step_delta(ScrollStep::Line(true), 40, 0),
        0,
        "a disabled wheel line setting maps to no line movement"
    );
}

#[test]
fn every_scene_commit_replaces_the_publication_atomically() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    let first = host.accessibility_tree(MAIN).expect("tree");
    with_main(&mut host, |host, window| {
        host.explicit_scroll(window, 40);
        Ok(())
    });
    host.render().expect("scroll frame");
    let second = host.accessibility_tree(MAIN).expect("tree");
    assert!(
        !Arc::ptr_eq(&first, &second),
        "a scroll commit publishes a new immutable tree instead of mutating the old one"
    );
    let old_draft = first
        .find_name("What needs to be done?")
        .expect("the draft in the old tree");
    let new_draft = second
        .find_name("What needs to be done?")
        .expect("the draft in the new tree");
    assert_ne!(
        first.logical_rect(old_draft).y,
        second.logical_rect(new_draft).y,
        "the old publication keeps its pre-scroll geometry"
    );
}

#[test]
fn a_close_pending_window_never_publishes_or_keeps_actions() {
    let mut host = open_host();
    host.render().expect("render the window");
    let (snapshot, scene) = {
        let window = host.windows.get_mut(MAIN).expect("window");
        (
            window.last_snapshot.take().expect("the cached snapshot"),
            window.scene.take().expect("the committed scene"),
        )
    };
    let node = snapshot
        .find_label("What needs to be done?")
        .expect("the draft")
        .id();
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue_node(UiAction::Invoke { node })
    );
    host.windows.get_mut(MAIN).expect("window").close_requested = true;
    host.sync_accessibility();
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "a closing window clears its publication"
    );
    with_main(&mut host, |host, window| {
        commit_scene(host, window, &snapshot, scene);
        Ok(())
    });
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "a closing window never republishes a tree"
    );
    assert!(
        host.windows[MAIN].accessibility.take_actions().is_empty(),
        "closing clears pending provider actions"
    );
}

#[test]
fn a_zero_client_area_clears_the_publication() {
    let mut host = open_host();
    host.render().expect("render the window");
    assert!(host.accessibility_tree(MAIN).is_some());
    host.resize(MAIN, 0, 0).expect("zero resize");
    host.render().expect("zero frame");
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "a zero client area publishes no tree"
    );
}

#[test]
fn a_hidden_window_never_republishes_a_tree() {
    let mut host = open_host();
    host.render().expect("render the window");
    assert!(
        host.accessibility_tree(MAIN).is_some(),
        "a visible window publishes"
    );
    let snapshot = host
        .windows
        .get_mut(MAIN)
        .expect("window")
        .last_snapshot
        .take()
        .expect("the cached snapshot");
    let scene = host
        .windows
        .get_mut(MAIN)
        .expect("window")
        .scene
        .take()
        .expect("the committed scene");
    host.hide(MAIN).expect("hide the window");
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "hiding clears the publication"
    );
    // 任何提交路径（包括缓存重绘）都不能把隐藏窗口的树重新发布。
    with_main(&mut host, |host, window| {
        commit_scene(host, window, &snapshot, scene);
        Ok(())
    });
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "a hidden window never republishes a tree"
    );
}

#[test]
fn accessibility_records_the_published_snapshot_revision() {
    let mut host = open_host();
    host.render().expect("render");
    let window = host.windows.get(MAIN).expect("window");
    let published = window
        .accessibility
        .last_published_revision()
        .expect("a published revision");
    assert_eq!(
        published,
        host.runtime
            .presentation_revision_of(window.ctx)
            .expect("revision"),
        "UIA records the revision of the snapshot it published"
    );
    assert!(
        window.accessibility.tree().is_some(),
        "the published tree and its revision travel together"
    );

    host.runtime
        .input("What needs to be done?", "revision row")
        .expect("input");
    host.runtime.submit("Add task").expect("add a row");
    host.render().expect("republish");
    let window = host.windows.get(MAIN).expect("window");
    let next = window
        .accessibility
        .last_published_revision()
        .expect("the republished revision");
    assert!(next > published, "a scene commit advances the publication");
    assert_eq!(
        next,
        host.runtime
            .presentation_revision_of(window.ctx)
            .expect("revision")
    );
}

#[test]
fn accessibility_tree_maps_roles_names_and_states() {
    let mut host = open_host();
    host.render().expect("render");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    assert_eq!(tree.root().control_type(), ControlType::Window);
    assert_eq!(tree.root().name(), "ZenUI Todo");
    assert!(tree.root().node_id().is_none());

    let form = tree.find_name("Add task").expect("the add form");
    assert_eq!(form.control_type(), ControlType::Group);
    let input = tree
        .find_name("What needs to be done?")
        .expect("the draft input");
    assert_eq!(input.control_type(), ControlType::Edit);
    assert!(input.focusable(), "a mounted text input is focusable");

    let toolbar = tree
        .iter()
        .find(|node| node.control_type() == ControlType::ToolBar)
        .expect("a toolbar");
    assert!(
        tree.children(toolbar)
            .any(|node| node.name() == "Reverse" && node.control_type() == ControlType::Button),
        "toolbar children expose their text as names"
    );

    assert_eq!(
        tree.find_name("All").and_then(|node| node.toggle_state()),
        Some(true),
        "aria:pressed maps to the toggle state"
    );
    assert_eq!(
        tree.find_name("Active")
            .and_then(|node| node.toggle_state()),
        Some(false)
    );
    let checkbox = tree
        .find_name("Complete Write tests")
        .expect("the completed task checkbox");
    assert_eq!(checkbox.control_type(), ControlType::CheckBox);
    assert_eq!(checkbox.toggle_state(), Some(true));
    assert!(tree.find_name("Delete Write tests").is_some());
    assert_eq!(
        tree.find_name("Write tests")
            .map(|node| node.control_type()),
        Some(ControlType::Text),
        "text elements keep their own accessible node"
    );
    assert!(tree.find_name("Nothing here yet").is_none());

    let bounds = tree.bounds(form, (0, 0));
    let logical = tree.logical_rect(form);
    assert!((bounds.width - f64::from(logical.width) * f64::from(tree.scale())).abs() < 0.01);
}

#[component]
fn UiaControlTypeProbe() -> MountResult<MountPlan> {
    view! {
        <view role="main">
            <view role="dialog" aria:label="Dialog row" />
            <view role="tree" aria:label="Tree row">
                <view role="treeitem" aria:label="Tree row item" />
            </view>
            <view role="tablist" aria:label="Tab strip">
                <view role="tab" aria:label="Tab one" />
            </view>
            <view role="table" aria:label="Table row">
                <view role="row" aria:label="Data row">
                    <view role="cell" aria:label="Data cell" />
                </view>
            </view>
            <view role="menu" aria:label="Menu row">
                <view role="menuitem" aria:label="Menu command" />
            </view>
            <view role="status" aria:label="Status row" />
            <view role="image" aria:label="Logo row" />
            <view role="link" aria:label="Link row" />
            <view role="switch" aria:label="Switch row" />
            <view role="progressbar" aria:label="Progress row" />
            <view role="meter" aria:label="Meter row" value="42" value-min="0" value-max="100" />
            <view role="searchbox" aria:label="Search row" />
            <text role="kbd" aria:label="Kbd row">"Ctrl"</text>
            <view role="separator" aria:label="Separator row" />
            <view role="scrollview" aria:label="Scroll row" />
        </view>
    }
}

#[test]
fn typed_roles_map_to_uia_control_types_through_providers() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), |_| {
                view! { <UiaControlTypeProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the control type probe window");
    runtime.show(MAIN).expect("show the probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the probe host");
    host.render().expect("render the probe window");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    for (name, expected) in [
        ("Dialog row", ControlType::Pane),
        ("Tree row", ControlType::Tree),
        ("Tree row item", ControlType::TreeItem),
        ("Tab strip", ControlType::Tab),
        ("Tab one", ControlType::TabItem),
        ("Table row", ControlType::Table),
        ("Data row", ControlType::DataItem),
        ("Data cell", ControlType::DataItem),
        ("Menu row", ControlType::Menu),
        ("Menu command", ControlType::MenuItem),
        ("Status row", ControlType::StatusBar),
        ("Logo row", ControlType::Image),
        ("Link row", ControlType::Hyperlink),
        ("Switch row", ControlType::Button),
        ("Progress row", ControlType::ProgressBar),
        ("Meter row", ControlType::ProgressBar),
        ("Search row", ControlType::Edit),
        ("Kbd row", ControlType::Text),
        ("Separator row", ControlType::Separator),
        ("Scroll row", ControlType::Pane),
    ] {
        assert_eq!(
            tree.find_name(name).map(|node| node.control_type()),
            Some(expected),
            "{name}"
        );
    }

    let meter = tree.find_name("Meter row").expect("meter row");
    let range = meter.range_value().expect("the meter exposes a range");
    assert_eq!(range.value(), 42.0);
    assert_eq!(range.min(), 0.0);
    assert_eq!(range.max(), 100.0);
    assert!(
        range.read_only(),
        "a meter without an input action is read-only"
    );

    let root = root_fragment(&mut host);
    for (name, expected) in [
        ("Dialog row", UIA_PaneControlTypeId),
        ("Tree row item", UIA_TreeItemControlTypeId),
        ("Tab one", UIA_TabItemControlTypeId),
        ("Data row", UIA_DataItemControlTypeId),
        ("Data cell", UIA_DataItemControlTypeId),
        ("Switch row", UIA_ButtonControlTypeId),
        ("Link row", UIA_HyperlinkControlTypeId),
    ] {
        let provider = provider_named(&root, name);
        assert_eq!(uia_control_type_id(&provider), expected.0, "{name}");
    }
}

fn uia_control_type_id(provider: &IRawElementProviderSimple) -> i32 {
    let variant = unsafe { provider.GetPropertyValue(UIA_ControlTypePropertyId) }
        .expect("control type property");
    // 安全：provider 把 ControlType 返回为 VT_I4。
    unsafe { variant.Anonymous.Anonymous.Anonymous.lVal }
}

#[test]
fn scrolling_updates_accessibility_bounds_and_keeps_runtime_ids() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render");
    let max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(
        max >= 100,
        "the demo content is taller than the small viewport: {max}"
    );

    let before = host.accessibility_tree(MAIN).expect("published tree");
    let form = before.find_name("Add task").expect("the add form");
    let node = form.node_id().expect("a node id");
    let runtime_id = form.runtime_id().expect("a runtime id");
    let top = before.logical_rect(form).y;

    host.windows
        .get_mut(MAIN)
        .expect("a live window")
        .scroll_offset = 100;
    host.render().expect("render after scrolling");

    let after = host.accessibility_tree(MAIN).expect("republished tree");
    let moved = after.node(node).expect("the form stays mounted");
    assert_eq!(
        moved.runtime_id(),
        Some(runtime_id),
        "runtime ids are stable"
    );
    assert!(
        after.logical_rect(moved).y >= 0.0,
        "UIA bounds are clipped to the published scene"
    );
    let scene_node = host
        .scene(MAIN)
        .expect("scene")
        .node(node)
        .expect("the scrolled node");
    assert_eq!(
        after.logical_rect(moved),
        scene_node.clipped_rect(),
        "bounds follow the applied offset and the element clip"
    );
    assert!(
        after.logical_rect(moved).height < top.max(1.0),
        "the scrolled form is partially or fully clipped"
    );
}

#[test]
fn scroll_pattern_reports_vertical_geometry_and_horizontal_no_scroll() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    let scene = host.scene(MAIN).expect("scene");
    let max = scene.max_scroll_offset();
    let viewport = scene.viewport().height();
    let content = scene.content_extent().height;
    assert!(max >= 100, "the demo content is taller than the viewport");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    let geometry = tree.scroll_geometry().expect("the root overflows");
    assert_eq!(geometry.max_offset(), max);
    assert!(geometry.vertically_scrollable());
    assert_close(
        geometry.vertical_view_size(),
        f64::from(viewport) / f64::from(content) * 100.0,
    );
    assert_eq!(geometry.vertical_scroll_percent(), Some(0.0));

    let scroll = scroll_pattern(&mut host);
    assert!(
        unsafe { scroll.VerticallyScrollable() }
            .expect("vertical")
            .as_bool()
    );
    assert!(
        !unsafe { scroll.HorizontallyScrollable() }
            .expect("horizontal")
            .as_bool()
    );
    assert_eq!(
        unsafe { scroll.HorizontalScrollPercent() }.expect("horizontal percent"),
        UIA_ScrollPatternNoScroll
    );
    assert_eq!(
        unsafe { scroll.HorizontalViewSize() }.expect("horizontal view size"),
        UIA_ScrollPatternNoScroll
    );
    assert_close(
        unsafe { scroll.VerticalViewSize() }.expect("vertical view size"),
        f64::from(viewport) / f64::from(content) * 100.0,
    );
    assert_eq!(
        unsafe { scroll.VerticalScrollPercent() }.expect("vertical percent"),
        0.0
    );
}

#[test]
fn scroll_pattern_set_percent_rounds_and_clamps() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    let max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(max >= 2, "the percent mapping needs a real range");
    let scroll = scroll_pattern(&mut host);

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 50.0) }.expect("queue half");
    host.pump().expect("drain the half scroll");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        percent_offset(50.0, max).expect("domain percent")
    );
    let percent = unsafe { scroll.VerticalScrollPercent() }.expect("vertical percent");
    assert_close(
        percent,
        f64::from(percent_offset(50.0, max).expect("domain percent")) / f64::from(max) * 100.0,
    );

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }.expect("queue end");
    host.pump().expect("drain the end scroll");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), max);
    let end = unsafe { scroll.VerticalScrollPercent() }.expect("vertical percent");
    assert_close(end, 100.0);
    assert!(
        host.accessibility_tree(MAIN)
            .expect("tree")
            .find_name("Add task")
            .expect("the add form")
            .offscreen(),
        "UIA bounds/IsOffscreen follow the translated scene at the end offset"
    );

    let before = host.scene(MAIN).expect("scene").scroll_offset();
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.1) }
        .expect_err("out-of-range percent");
    assert_invalid_operation(error);
    let error = unsafe { scroll.SetScrollPercent(0.0, 50.0) }.expect_err("horizontal percent");
    assert_invalid_operation(error);
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, f64::NAN) }
        .expect_err("NaN percent");
    assert_invalid_operation(error);
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        before,
        "rejected percents leave the offset untouched"
    );

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, UIA_ScrollPatternNoScroll) }
        .expect("NoScroll is a no-op");
    host.pump().expect("drain the no-op");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), max);
}

#[test]
fn scroll_pattern_revalidates_a_queued_percent_against_the_current_scene() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    let first_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(first_max > 0);
    let scroll = scroll_pattern(&mut host);
    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }
        .expect("queue the end scroll");

    host.resize(MAIN, 320, 160).expect("grow the window");
    let second_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(
        second_max > 0 && second_max < first_max,
        "the scene changed before the queued action drained"
    );
    host.pump().expect("drain the queued scroll");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        second_max,
        "the UI thread remaps the percent against the current scene"
    );
}

#[test]
fn scroll_pattern_amounts_match_page_and_line_steps_and_clamp() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    host.windows.get_mut(MAIN).expect("the window").wheel = wheel(WheelLines::Lines(3));
    let scene = host.scene(MAIN).expect("scene");
    let max = scene.max_scroll_offset();
    let page = page_step(Some(scene));
    assert!(max >= page + 72, "the test needs room for both steps");
    let scroll = scroll_pattern(&mut host);

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement) }
        .expect("page down");
    host.pump().expect("drain page down");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), page);

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement) }
        .expect("line down");
    host.pump().expect("drain line down");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        page + 72,
        "the small increment uses the wheel line step"
    );

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallDecrement) }.expect("line up");
    host.pump().expect("drain line up");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        page,
        "the small decrement uses the wheel line step"
    );

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeDecrement) }.expect("page up");
    host.pump().expect("drain page up");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), 0);

    let before = host.scene(MAIN).expect("scene").scroll_offset();
    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_NoAmount) }.expect("no amount");
    host.pump().expect("drain no amount");
    assert_eq!(host.scene(MAIN).expect("scene").scroll_offset(), before);

    let error = unsafe { scroll.Scroll(ScrollAmount_LargeIncrement, ScrollAmount_NoAmount) }
        .expect_err("horizontal scrolling is not exposed");
    assert_invalid_operation(error);
    let error = unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount(99)) }
        .expect_err("unknown vertical amount");
    assert_invalid_operation(error);

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }.expect("go to end");
    host.pump().expect("drain end scroll");
    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement) }
        .expect("page down at the end");
    host.pump().expect("drain clamped page down");
    assert_eq!(
        host.scene(MAIN).expect("scene").scroll_offset(),
        max,
        "large increments never overscroll"
    );
}

#[test]
fn scroll_pattern_changes_only_the_presentation_offset() {
    let (mut host, _probe) = open_uia_probe();
    host.resize(MAIN, 320, 100).expect("shrink the probe");
    host.render().expect("render the probe");
    assert!(
        host.scene(MAIN).expect("scene").max_scroll_offset() > 0,
        "the probe has scrollable content"
    );
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Field")
        .expect("the field")
        .id();
    host.runtime.focus_node(node).expect("focus the field");
    host.runtime
        .set_selection_node(node, 1, 2)
        .expect("place the selection");
    host.render().expect("render the focused field");
    with_main(&mut host, |host, window| {
        host.ime_start(window).expect("start the composition");
        host.apply_ime_composition(window, node, request(false, true), None, Some("ni".into()))
            .expect("preedit");
        window.reveal_requested = false;
        Ok(())
    });
    host.render().expect("render the composition");
    host.pump().expect("settle the composition");
    host.render().expect("render the settled composition");

    let before_snapshot = host.presentation(MAIN).expect("snapshot").clone();
    let builds = host.runtime.presentation_builds();
    let counters = (
        host.runtime.binding_evaluations(),
        host.runtime.memo_recomputes(),
    );
    let revision = host.runtime.presentation_revision();
    let before_tree = host.accessibility_tree(MAIN).expect("tree");
    let before_node = before_tree.node(node).expect("field node");
    let runtime_id = before_node.runtime_id().expect("runtime id");
    let top = before_tree.logical_rect(before_node).y;
    let scroll = scroll_pattern(&mut host);

    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 25.0) }
        .expect("queue a small scroll");
    host.pump().expect("drain the scroll");

    assert_eq!(
        host.runtime.presentation_builds(),
        builds,
        "UIA scrolling reuses the committed snapshot"
    );
    assert_eq!(
        (
            host.runtime.binding_evaluations(),
            host.runtime.memo_recomputes(),
        ),
        counters,
        "UIA scrolling leaves runtime counters flat"
    );
    assert_eq!(
        host.runtime.presentation_revision(),
        revision,
        "UIA scrolling does not advance the presentation revision"
    );
    assert_eq!(
        host.presentation(MAIN).expect("snapshot"),
        before_snapshot,
        "focus, selection, draft and composition are unchanged"
    );
    assert!(
        !host.windows[MAIN].reveal_requested,
        "UIA scrolling does not request reveal"
    );
    let offset = host.scene(MAIN).expect("scene").scroll_offset();
    assert!(offset > 0, "the scroll was applied");
    let after_tree = host.accessibility_tree(MAIN).expect("tree");
    let after_node = after_tree.node(node).expect("field node stays mounted");
    assert_eq!(after_node.runtime_id(), Some(runtime_id));
    assert!(
        (after_tree.logical_rect(after_node).y - (top - offset as f32)).abs() < 0.5,
        "UIA bounds follow the applied offset"
    );
}

#[test]
fn scroll_pattern_rejects_zero_maximum_hidden_and_disabled_targets() {
    let mut zero = open_two_input_host();
    zero.render().expect("render the short window");
    assert_eq!(zero.scene(MAIN).expect("scene").max_scroll_offset(), 0);
    let root = root_fragment(&mut zero);
    let simple: IRawElementProviderSimple = root.cast().expect("simple root");
    assert!(
        unsafe { simple.GetPatternProvider(UIA_ScrollPatternId) }.is_err(),
        "a window whose content fits does not expose ScrollPattern"
    );

    let mut hidden = open_host();
    hidden.resize(MAIN, 320, 100).expect("shrink the window");
    hidden.render().expect("render the small window");
    let scroll = scroll_pattern(&mut hidden);
    hidden.hide(MAIN).expect("hide the window");
    let error = unsafe { scroll.VerticallyScrollable() }.expect_err("hidden tree");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 50.0) }
        .expect_err("hidden window");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    let mut disabled = open_host();
    disabled.resize(MAIN, 320, 100).expect("shrink the window");
    disabled.render().expect("render the small window");
    let scroll = scroll_pattern(&mut disabled);
    disabled
        .set_native_enabled(MAIN, false)
        .expect("disable the window");
    disabled.render().expect("render the disabled window");
    let error = unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 50.0) }
        .expect_err("disabled window");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    let mut closing = open_host();
    closing.resize(MAIN, 320, 100).expect("shrink the window");
    closing.render().expect("render the small window");
    let builds = closing.runtime.presentation_builds();
    let counters = (
        closing.runtime.binding_evaluations(),
        closing.runtime.memo_recomputes(),
    );
    let revision = closing.runtime.presentation_revision();
    with_main(&mut closing, |host, window| {
        window.close_requested = true;
        host.apply_accessibility_scroll(
            window,
            None,
            ScrollCommand::Percent {
                horizontal: None,
                vertical: Some(50.0),
            },
        );
        Ok(())
    });
    assert_eq!(closing.scene(MAIN).expect("scene").scroll_offset(), 0);
    assert_eq!(closing.runtime.presentation_builds(), builds);
    assert_eq!(
        (
            closing.runtime.binding_evaluations(),
            closing.runtime.memo_recomputes(),
        ),
        counters
    );
    assert_eq!(closing.runtime.presentation_revision(), revision);
}

#[test]
fn scroll_pattern_is_exposed_per_scroll_container_and_scroll_item_for_items() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the scrollable window");
    let root = root_fragment(&mut host);
    let simple: IRawElementProviderSimple = root.cast().expect("simple root");
    let _: IScrollProvider = pattern(&simple, UIA_ScrollPatternId);
    let node = provider_named(&root, "What needs to be done?");
    assert!(
        unsafe { node.GetPatternProvider(UIA_ScrollPatternId) }.is_err(),
        "non-container nodes do not expose ScrollPattern"
    );
    assert!(
        unsafe { simple.GetPatternProvider(UIA_ScrollItemPatternId) }.is_err(),
        "the window root has no scroll ancestor"
    );
    let _: IScrollItemProvider = pattern(&node, UIA_ScrollItemPatternId);
}

#[test]
fn spacer_views_are_transparent_for_accessibility() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary(), |_| {
                view! {
                    <view role="spacer">
                        <button id="inner-button" aria:label="Inner">"Go"</button>
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render");

    let tree = host.accessibility_tree(MAIN).expect("published tree");
    assert!(
        tree.iter().all(|node| node.tag() != "view"),
        "spacer layout views do not become accessibility nodes"
    );
    let inner = tree.find_name("Inner").expect("the inner button");
    assert_eq!(inner.control_type(), ControlType::Button);
    assert_eq!(inner.automation_id(), "inner-button");
    assert!(
        tree.children(tree.root())
            .any(|node| node.node_id() == inner.node_id()),
        "the inner button is re-parented to the root"
    );
}

#[test]
fn details_is_an_independent_accessibility_root() {
    let mut host = open_host();
    host.render().expect("render");
    host.show(zenui_demo::DETAILS_WINDOW)
        .expect("show the details window");
    host.render().expect("render details");

    let details = host
        .accessibility_tree(zenui_demo::DETAILS_WINDOW)
        .expect("a details tree");
    assert_eq!(details.root().name(), "ZenUI Details");
    assert!(details.find_name("Details rows").is_some());
    assert_eq!(
        host.accessibility_tree(MAIN)
            .expect("a main tree")
            .root()
            .name(),
        "ZenUI Todo",
        "each window publishes its own root"
    );
}

#[test]
fn the_root_provider_reports_identity_and_rejects_stale_publications() {
    let mut host = open_host();
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let provider = host.accessibility_provider(hwnd).expect("a root provider");

    let options = unsafe { provider.ProviderOptions() }.expect("provider options");
    assert_eq!(options, ProviderOptions_ServerSideProvider);
    let name = unsafe { provider.GetPropertyValue(UIA_NamePropertyId) }.expect("name");
    // 安全：provider 返回的 VT_BSTR 由这个 VARIANT 持有。
    let name = unsafe { &name.Anonymous.Anonymous.Anonymous.bstrVal }.to_string();
    assert_eq!(name, "ZenUI Todo");

    let fragment: IRawElementProviderFragment = provider.cast().expect("fragment");
    let child =
        unsafe { fragment.Navigate(NavigateDirection_FirstChild) }.expect("the root has children");
    let runtime = unsafe { child.GetRuntimeId() }.expect("a runtime id");
    let mut first = 0i32;
    // 安全：runtime 是 UIA 返回的两元素 SAFEARRAY。
    unsafe {
        SafeArrayGetElement(runtime, &0, (&mut first as *mut i32).cast()).expect("element");
        let _ = SafeArrayDestroy(runtime);
    }
    assert_eq!(first, UiaAppendRuntimeId as i32);

    host.hide(MAIN).expect("hide");
    let error = unsafe { provider.GetPropertyValue(UIA_NamePropertyId) }
        .expect_err("a hidden window has no published tree");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
}

#[test]
fn invoke_and_toggle_patterns_enqueue_one_command_each_in_order() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let act = provider_named(&root, "Act");
    let flag = provider_named(&root, "Flag");
    let caption = provider_named(&root, "Caption");
    let invoke: IInvokeProvider = pattern(&act, UIA_InvokePatternId);
    let toggle: IToggleProvider = pattern(&flag, UIA_TogglePatternId);
    assert!(
        unsafe { caption.GetPatternProvider(UIA_InvokePatternId) }.is_err(),
        "pattern presence comes from mounted actions, not the tag"
    );
    assert!(
        unsafe { act.GetPatternProvider(UIA_TogglePatternId) }.is_err(),
        "a button without a change handler has no toggle pattern"
    );
    assert_eq!(
        unsafe { toggle.ToggleState() }.expect("initial state"),
        ToggleState_Off
    );

    unsafe { invoke.Invoke() }.expect("queue invoke");
    unsafe { toggle.Toggle() }.expect("queue toggle");
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "provider calls only enqueue"
    );
    assert!(probe.changes.lock().expect("changes").is_empty());

    host.pump().expect("drain the queued actions");
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        1,
        "Invoke runs the click handler once"
    );
    assert_eq!(
        *probe.changes.lock().expect("changes"),
        [true],
        "Toggle runs one change"
    );
    assert_eq!(
        *probe.events.lock().expect("events"),
        ["click", "change"],
        "actions drain in queue order"
    );
    assert_eq!(
        host.accessibility_tree(MAIN)
            .expect("published tree")
            .find_name("Flag")
            .and_then(|node| node.toggle_state()),
        Some(true)
    );
    assert_eq!(
        unsafe { toggle.ToggleState() }.expect("state after toggling"),
        ToggleState_On
    );

    unsafe { toggle.Toggle() }.expect("queue the reverse toggle");
    host.pump().expect("drain");
    assert_eq!(*probe.changes.lock().expect("changes"), [true, false]);
    assert_eq!(
        unsafe { toggle.ToggleState() }.expect("state after the reverse toggle"),
        ToggleState_Off
    );
}

#[test]
fn a_submit_button_publishes_invoke_and_submits_the_form() {
    let submits = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                view! {
                    <form
                        aria:label="Form"
                        on:submit={move |_event: &mut SubmitEvent| {
                            submits.fetch_add(1, Ordering::SeqCst);
                        }}
                    >
                        <button aria:label="Save" type="submit">"Save"</button>
                    </form>
                }
            })?;
            Ok(())
        })
        .expect("declare the submit window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the submit host");
    host.render().expect("render");

    let root = root_fragment(&mut host);
    let save = provider_named(&root, "Save");
    // 提交按钮没有 click 处理器，内建默认仍然激活它；provider 因此发布
    // Invoke，辅助技术才能提交表单。
    let invoke: IInvokeProvider = pattern(&save, UIA_InvokePatternId);
    unsafe { invoke.Invoke() }.expect("queue invoke");
    assert_eq!(
        submits.load(Ordering::SeqCst),
        0,
        "provider calls only enqueue"
    );
    host.pump().expect("drain the queued action");
    assert_eq!(
        submits.load(Ordering::SeqCst),
        1,
        "invoking a submit button submits the form once"
    );
}

#[test]
fn a_mixed_toggle_reports_indeterminate_and_proposes_on() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let mixed = provider_named(&root, "Mixed");
    let toggle: IToggleProvider = pattern(&mixed, UIA_TogglePatternId);
    assert_eq!(
        unsafe { toggle.ToggleState() }.expect("mixed state"),
        ToggleState_Indeterminate,
        "the Toggle pattern exposes the third state"
    );
    assert_eq!(
        i32_property(&mixed, UIA_ToggleToggleStatePropertyId),
        ToggleState_Indeterminate.0,
        "the property and the pattern read the same state"
    );

    unsafe { toggle.Toggle() }.expect("queue toggle");
    assert!(
        probe.changes.lock().expect("changes").is_empty(),
        "provider calls only enqueue"
    );
    host.pump().expect("drain the queued action");
    assert_eq!(
        *probe.changes.lock().expect("changes"),
        [true],
        "a mixed control activates to on"
    );
}

#[test]
fn actions_report_unavailable_for_disabled_stale_and_hidden_targets() {
    // 静态禁用的控件：provider 在调用线程上直接报告不可用。
    let mut disabled_host = open_disabled_probe();
    let root = root_fragment(&mut disabled_host);
    let dead = provider_named(&root, "Dead");
    let invoke: IInvokeProvider = pattern(&dead, UIA_InvokePatternId);
    let error = unsafe { invoke.Invoke() }.expect_err("disabled targets are unavailable");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    let locked = provider_named(&root, "Locked");
    let value: IValueProvider = pattern(&locked, UIA_ValuePatternId);
    assert_eq!(unsafe { value.IsReadOnly() }.expect("read-only").0, 1);
    let error =
        unsafe { value.SetValue(w!("blocked")) }.expect_err("disabled inputs are read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    disabled_host.pump().expect("drain the rejected actions");

    // 先取到 provider，再让目标卸载：旧 provider 必须报告不可用。
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let ephemeral = provider_named(&root, "Ephemeral");
    let ephemeral_invoke: IInvokeProvider = pattern(&ephemeral, UIA_InvokePatternId);
    let hide = provider_named(&root, "Hide");
    let hide_invoke: IInvokeProvider = pattern(&hide, UIA_InvokePatternId);
    unsafe { hide_invoke.Invoke() }.expect("queue hiding the ephemeral button");
    host.pump().expect("drain the hide");
    assert!(
        host.accessibility_tree(MAIN)
            .expect("published tree")
            .find_name("Ephemeral")
            .is_none(),
        "the gated button is unmounted"
    );
    let error = unsafe { ephemeral_invoke.Invoke() }.expect_err("stale targets are unavailable");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    let act = provider_named(&root, "Act");
    let act_invoke: IInvokeProvider = pattern(&act, UIA_InvokePatternId);
    host.pump().expect("drain the rejected actions");
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "rejected actions run no handler"
    );

    host.hide(MAIN).expect("hide the window");
    let error = unsafe { act_invoke.Invoke() }.expect_err("hidden windows have no tree");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    host.pump().expect("drain after hiding");
    assert_eq!(probe.clicks.load(Ordering::SeqCst), 0);
}

#[test]
fn queued_actions_are_revalidated_against_the_latest_snapshot() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let act = provider_named(&root, "Act");
    let disable = provider_named(&root, "Disable");
    let act_invoke: IInvokeProvider = pattern(&act, UIA_InvokePatternId);
    let disable_invoke: IInvokeProvider = pattern(&disable, UIA_InvokePatternId);

    // provider 在入队时看到的目标仍然启用；中间的动作会禁用它。
    unsafe { act_invoke.Invoke() }.expect("queue the first click");
    unsafe { disable_invoke.Invoke() }.expect("queue disabling the button");
    unsafe { act_invoke.Invoke() }.expect("queue a click that becomes invalid");
    assert_eq!(probe.clicks.load(Ordering::SeqCst), 0);

    host.pump().expect("drain in order");
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        1,
        "the UI thread drops the click queued before the disable"
    );
    assert_eq!(
        *probe.events.lock().expect("events"),
        ["click", "disable"],
        "the disabled target runs no handler"
    );
    assert!(
        !host
            .accessibility_tree(MAIN)
            .expect("published tree")
            .find_name("Act")
            .expect("the button")
            .enabled(),
        "the republished tree reports the disabled button"
    );
}

#[test]
fn value_pattern_replaces_the_draft_once_and_records_one_undo() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let value: IValueProvider = pattern(&field, UIA_ValuePatternId);
    assert_eq!(unsafe { value.Value() }.expect("value").to_string(), "old");
    assert_eq!(unsafe { value.IsReadOnly() }.expect("writable").0, 0);

    unsafe { value.SetValue(w!("new value")) }.expect("queue the replacement");
    assert!(probe.inputs.lock().expect("inputs").is_empty());
    host.pump().expect("drain the replacement");
    assert_eq!(
        *probe.inputs.lock().expect("inputs"),
        [String::from("new value")],
        "SetValue dispatches exactly one input"
    );

    let snapshot = host.presentation(MAIN).expect("snapshot");
    let input = snapshot.find_label("Field").expect("the draft input");
    assert_eq!(input.text_value(), Some("new value"));
    assert_eq!(input.edit().expect("text input").caret(), 9);
    let node = input.id();

    host.runtime.undo_node(node).expect("undo the replacement");
    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .node(node)
            .expect("input")
            .text_value(),
        Some("old"),
        "one undo restores the value before the replacement"
    );
    host.runtime
        .undo_node(node)
        .expect("a second undo is a no-op");
    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .node(node)
            .expect("input")
            .text_value(),
        Some("old"),
        "the replacement recorded exactly one undo entry"
    );
    assert_eq!(
        *probe.inputs.lock().expect("inputs"),
        [String::from("new value"), String::from("old")],
        "the replacement and the undo each dispatch one input"
    );

    // 组合期间：provider 仍按旧树入队，UI 线程按最新快照拒绝。
    host.runtime
        .compose_start_node(node)
        .expect("start composition");
    host.runtime
        .compose_update_node(node, "ka")
        .expect("update the preedit");
    unsafe { value.SetValue(w!("blocked")) }.expect("the stale tree looks writable");
    host.pump().expect("drain the composing action");
    assert_eq!(
        probe.inputs.lock().expect("inputs").len(),
        2,
        "no input is dispatched while composing"
    );

    host.render().expect("republish the composition");
    assert_eq!(unsafe { value.IsReadOnly() }.expect("read-only").0, 1);
    let error =
        unsafe { value.SetValue(w!("blocked")) }.expect_err("a composing input is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
}

#[test]
fn set_focus_only_queues_a_focusable_target_and_never_steals_foreground() {
    let (mut host, _probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let fragment: IRawElementProviderFragment = field.cast().expect("fragment");
    assert!(host.presentation(MAIN).expect("snapshot").focus().is_none());

    unsafe { fragment.SetFocus() }.expect("queue focus for the focusable input");
    host.pump().expect("drain");
    assert!(
        host.presentation(MAIN).expect("snapshot").focus().is_none(),
        "a background window does not move runtime focus"
    );

    let caption = provider_named(&root, "Caption");
    let caption: IRawElementProviderFragment = caption.cast().expect("fragment");
    let error = unsafe { caption.SetFocus() }.expect_err("text is not focusable");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
}

#[test]
fn text_pattern_reads_the_document_and_selection_in_utf16_offsets() {
    let (mut host, _probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    assert_eq!(
        unsafe { text.SupportedTextSelection() }.expect("supported selection"),
        SupportedTextSelection_Single
    );
    let document = unsafe { text.DocumentRange() }.expect("document range");
    assert_eq!(range_text(&document), "old");
    let tree = host.accessibility_tree(MAIN).expect("tree");
    let field_node = tree.find_name("Field").expect("the field");
    assert_range_rectangles(&host, &document, &[tree.logical_rect(field_node)]);
    assert_eq!(
        unsafe { document.GetText(2) }.expect("prefix").to_string(),
        "ol"
    );
    assert_eq!(
        unsafe { document.GetText(0) }
            .expect("empty prefix")
            .to_string(),
        ""
    );
    let visible = unsafe { text.GetVisibleRanges() }.expect("visible ranges");
    assert_eq!(range_text(&text_range_at(visible, 0)), "old");
    let ranges = unsafe { text.GetSelection() }.expect("selection");
    let selection = text_range_at(ranges, 0);
    assert_eq!(range_text(&selection), "");
    assert!(
        rect_values(&selection).is_empty(),
        "an unfocused input has no caret geometry"
    );

    let value: IValueProvider = pattern(&field, UIA_ValuePatternId);
    unsafe { value.SetValue(w!("a中🙂e\u{301}z")) }.expect("replace the value");
    host.pump().expect("drain the replacement");
    let document = unsafe { text.DocumentRange() }.expect("new document range");
    assert_eq!(range_text(&document), "a中🙂e\u{301}z");
    let node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("Field")
        .expect("the field")
        .id();

    host.runtime.focus_node(node).expect("focus the field");
    host.render().expect("render the focus");
    for (range, expected) in [
        ((0usize, 1usize), "a"),
        ((1, 2), "中"),
        ((2, 3), "🙂"),
        ((3, 5), "e\u{301}"),
    ] {
        host.runtime
            .set_selection_node(node, range.0, range.1)
            .expect("select a range");
        host.render().expect("render the selection");
        let snapshot = host.presentation(MAIN).expect("snapshot");
        let edit = snapshot
            .find_label("Field")
            .expect("the field")
            .edit()
            .expect("edit state");
        assert_eq!(edit.caret(), range.1);
        assert_eq!(edit.selection(), Some(range));
        let ranges = unsafe { text.GetSelection() }.expect("selection");
        let selected = text_range_at(ranges, 0);
        assert_eq!(
            range_text(&selected),
            expected,
            "GetSelection matches TextEditState for {range:?}"
        );
        let selections: Vec<Rect> = host
            .scene(MAIN)
            .expect("scene")
            .decorations()
            .iter()
            .filter(|decoration| {
                decoration.node() == node && decoration.kind() == DecorationKind::Selection
            })
            .map(|decoration| decoration.rect())
            .collect();
        assert!(
            !selections.is_empty(),
            "the selection has visible geometry for {range:?}"
        );
        assert_range_rectangles(&host, &selected, &selections);
    }

    host.runtime
        .set_caret_node(node, 4)
        .expect("place the caret");
    host.render().expect("render the caret");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .find_label("Field")
        .expect("the field")
        .edit()
        .expect("edit state");
    assert_eq!(edit.caret(), 4);
    assert_eq!(
        edit.selection(),
        Some((4, 4)),
        "set_caret stores a collapsed selection"
    );
    let ranges = unsafe { text.GetSelection() }.expect("selection");
    let caret = text_range_at(ranges, 0);
    assert_eq!(range_text(&caret), "");
    let caret_rect = host
        .scene(MAIN)
        .expect("scene")
        .caret(node)
        .expect("caret geometry");
    assert_range_rectangles(&host, &caret, &[caret_rect]);
}

#[test]
fn text_pattern_reports_no_visible_text_when_the_input_is_scrolled_out() {
    let mut host = open_long_text_host();
    let mut pages = 0;
    while host.scene(MAIN).expect("scene").scroll_offset()
        < host.scene(MAIN).expect("scene").max_scroll_offset()
        && pages < 40
    {
        send_msg(
            &mut host,
            MSG {
                message: WM_KEYDOWN,
                wParam: WPARAM(VK_NEXT.0 as usize),
                ..Default::default()
            },
        );
        pages += 1;
    }
    assert!(pages > 0, "the long host scrolls");
    let tree = host.accessibility_tree(MAIN).expect("tree");
    assert!(
        tree.find_name("What needs to be done?")
            .expect("the draft input")
            .offscreen(),
        "the draft is scrolled out of view"
    );

    let root = root_fragment(&mut host);
    let field = provider_named(&root, "What needs to be done?");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let visible = unsafe { text.GetVisibleRanges() }.expect("visible ranges");
    let visible = text_range_at(visible, 0);
    assert_eq!(
        range_text(&visible),
        "",
        "no visible text returns a degenerate range"
    );
    assert!(
        rect_values(&visible).is_empty(),
        "a fully offscreen range has no rectangles"
    );
    let document = unsafe { text.DocumentRange() }.expect("document range");
    assert!(
        rect_values(&document).is_empty(),
        "a fully offscreen document returns an empty array, not NULL"
    );
}

#[test]
fn text_pattern_rejects_every_unsupported_range_operation() {
    let (mut host, _probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("document range");
    let other = unsafe { document.Clone() }.expect("cloned range");
    assert_eq!(range_text(&other), "old");

    let error = unsafe { text.RangeFromPoint(UiaPoint { x: 0.0, y: 0.0 }) }
        .expect_err("RangeFromPoint is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { text.RangeFromChild(None) }
        .expect_err("RangeFromChild is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.Move(TextUnit_Character, 1) }
        .expect_err("Move is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.ExpandToEnclosingUnit(TextUnit_Character) }
        .expect_err("ExpandToEnclosingUnit is not part of this surface");
    assert_not_supported(error);
    let error =
        unsafe { document.Compare(&other) }.expect_err("Compare is not part of this surface");
    assert_not_supported(error);
    let error = unsafe {
        document.CompareEndpoints(
            TextPatternRangeEndpoint_Start,
            &other,
            TextPatternRangeEndpoint_End,
        )
    }
    .expect_err("CompareEndpoints is not part of this surface");
    assert_not_supported(error);
    let error = unsafe {
        document.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, 1)
    }
    .expect_err("MoveEndpointByUnit is not part of this surface");
    assert_not_supported(error);
    let error = unsafe {
        document.MoveEndpointByRange(
            TextPatternRangeEndpoint_Start,
            &other,
            TextPatternRangeEndpoint_End,
        )
    }
    .expect_err("MoveEndpointByRange is not part of this surface");
    assert_not_supported(error);
    let error =
        unsafe { document.FindAttribute(UIA_FontNameAttributeId, &VARIANT::default(), false) }
            .expect_err("FindAttribute is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.FindText(&BSTR::from("old"), false, false) }
        .expect_err("FindText is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.GetAttributeValue(UIA_FontNameAttributeId) }
        .expect_err("GetAttributeValue is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.ScrollIntoView(false) }
        .expect_err("ScrollIntoView is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.AddToSelection() }
        .expect_err("AddToSelection is not part of this surface");
    assert_not_supported(error);
    let error = unsafe { document.RemoveFromSelection() }
        .expect_err("RemoveFromSelection is not part of this surface");
    assert_not_supported(error);
    let error =
        unsafe { document.GetChildren() }.expect_err("GetChildren is not part of this surface");
    assert_not_supported(error);

    let enclosing = unsafe { document.GetEnclosingElement() }.expect("enclosing element");
    assert_eq!(provider_name(&enclosing), "Field");
}

#[test]
fn text_pattern_select_moves_the_selection_without_dispatching_input() {
    let (mut host, probe) = open_uia_probe();
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("Field")
        .expect("the field")
        .id();
    host.runtime.focus_node(node).expect("focus the field");
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("select a range");
    host.render().expect("render the selection");

    let ranges = unsafe { text.GetSelection() }.expect("selection");
    let selected = text_range_at(ranges, 0);
    assert_eq!(range_text(&selected), "ld");
    host.runtime
        .set_caret_node(node, 0)
        .expect("move the caret");
    host.render().expect("render the caret");
    unsafe { selected.Select() }.expect("queue the selection");
    assert!(
        probe.inputs.lock().expect("inputs").is_empty(),
        "Select only queues a selection change"
    );
    host.pump().expect("drain the selection");
    assert!(
        probe.inputs.lock().expect("inputs").is_empty(),
        "Select dispatches no on:input"
    );
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .find_label("Field")
        .expect("the field")
        .edit()
        .expect("edit state");
    assert_eq!(edit.caret(), 3, "the caret moves to the range focus");
    assert_eq!(edit.anchor(), 1);
    assert_eq!(edit.selection(), Some((1, 3)));

    let document = unsafe { text.DocumentRange() }.expect("document range");
    unsafe { document.Select() }.expect("queue selecting the document");
    host.pump().expect("drain the selection");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .find_label("Field")
        .expect("the field")
        .edit()
        .expect("edit state");
    assert_eq!(edit.selection(), Some((0, 3)));
    assert_eq!(edit.caret(), 3);
    assert!(
        probe.inputs.lock().expect("inputs").is_empty(),
        "selecting the document keeps on:input silent"
    );
}

#[test]
fn text_pattern_keeps_composing_disabled_and_static_inputs_read_only() {
    let (mut host, probe) = open_uia_probe();
    let node = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("Field")
        .expect("the field")
        .id();
    host.runtime.focus_node(node).expect("focus the field");
    host.runtime
        .set_selection_node(node, 1, 3)
        .expect("select before composing");
    host.runtime
        .compose_start_node(node)
        .expect("start the composition");
    host.runtime
        .compose_update_node(node, "X")
        .expect("update the preedit");
    host.render().expect("render the composition");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let edit = snapshot
        .find_label("Field")
        .expect("the field")
        .edit()
        .expect("edit state");
    assert_eq!(edit.caret(), 2, "the display caret follows the preedit");
    assert_eq!(edit.composition(), Some((1, 3)));
    assert_eq!(edit.selection(), None);
    let tree = host.accessibility_tree(MAIN).expect("tree");
    let geometry = tree
        .find_name("Field")
        .expect("the field")
        .text_geometry()
        .expect("text geometry");
    assert_eq!(
        geometry.caret(),
        3,
        "the document caret is the end of the replaced range, not the display offset"
    );
    assert_eq!(geometry.selection(), None);
    let root = root_fragment(&mut host);
    let field = provider_named(&root, "Field");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("document range");
    assert_eq!(
        range_text(&document),
        "old",
        "the document excludes the preedit"
    );
    let ranges = unsafe { text.GetSelection() }.expect("selection is readable");
    let selection = text_range_at(ranges, 0);
    assert_eq!(range_text(&selection), "");
    let error = unsafe { document.Select() }.expect_err("a composing input is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    host.pump().expect("drain the rejected selection");
    assert!(
        probe.inputs.lock().expect("inputs").is_empty(),
        "a rejected Select dispatches no on:input"
    );

    let mut disabled = open_disabled_probe();
    let root = root_fragment(&mut disabled);
    let locked = provider_named(&root, "Locked");
    let text: ITextProvider = pattern(&locked, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("a disabled document is readable");
    assert_eq!(range_text(&document), "frozen");
    let error = unsafe { document.Select() }.expect_err("a disabled input is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    disabled.pump().expect("drain the rejected selection");

    let mut read_only = open_read_only_probe();
    let root = root_fragment(&mut read_only);
    let field = provider_named(&root, "Static");
    let text: ITextProvider = pattern(&field, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("a static document is readable");
    assert_eq!(range_text(&document), "static text");
    let error = unsafe { document.Select() }.expect_err("an input without on:input is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    read_only.pump().expect("drain the rejected selection");
}

#[test]
fn suspended_parent_targets_report_unavailable_and_keep_their_value() {
    let mut host = open_confirm_host();
    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    assert!(!host.windows[MAIN].enabled, "the parent is close-suspended");

    let root = root_fragment(&mut host);
    let draft = provider_named(&root, "draft");
    let value: IValueProvider = pattern(&draft, UIA_ValuePatternId);
    let error =
        unsafe { value.SetValue(w!("blocked")) }.expect_err("a suspended parent rejects writes");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    let fragment: IRawElementProviderFragment = draft.cast().expect("fragment");
    let error = unsafe { fragment.SetFocus() }.expect_err("a suspended parent rejects focus");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    host.pump().expect("drain the rejected actions");
    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .find_label("draft")
            .expect("the draft input")
            .text_value(),
        Some("")
    );
}

#[test]
fn an_action_enqueued_from_another_thread_runs_only_after_pump() {
    let (mut host, probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    std::thread::spawn(move || {
        assert!(accessibility.enqueue_node(UiAction::Invoke { node }));
    })
    .join()
    .expect("the provider thread enqueues");

    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "off-thread calls only change the queue"
    );
    host.pump().expect("the wake message drains the queue");
    assert_eq!(probe.clicks.load(Ordering::SeqCst), 1);
}

#[component]
fn UiaRequestHost(window: WindowCtx, clicks: &'static AtomicUsize) -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="Hide" on:click={move || {
                let _ = window.request_hide();
            }}>"Hide"</button>
            <button aria:label="Act" on:click={move || {
                clicks.fetch_add(1, Ordering::SeqCst);
            }}>"Act"</button>
            <button aria:label="Fail" on:click={move || -> Result<(), HandlerError> {
                Err(HandlerError::new("uia failed"))
            }}>"Fail"</button>
            <button aria:label="UiaPanic" on:click={move || -> () {
                panic!("uia panic");
            }}>"Panic"</button>
        </view>
    }
}

fn open_uia_request_host() -> (Host, &'static AtomicUsize) {
    let clicks = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new(MAIN).primary().sized(320, 200),
                move |window| {
                    view! { <UiaRequestHost window={window} clicks={clicks} /> }
                },
            )
        })
        .expect("declare the request window");
    runtime.show(MAIN).expect("show the request window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the request host");
    host.render().expect("render the request window");
    (host, clicks)
}

fn enqueue_named_invoke(host: &mut Host, name: &str) {
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name(name)
        .and_then(|node| node.node_id())
        .expect("the action node");
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue_node(UiAction::Invoke { node })
    );
}

#[test]
fn each_accessibility_action_settles_its_window_requests_first() {
    let (mut host, clicks) = open_uia_request_host();
    enqueue_named_invoke(&mut host, "Hide");
    enqueue_named_invoke(&mut host, "Act");
    let hwnd = host.hwnd(MAIN).expect("window handle");
    host.run_queued_accessibility_actions(hwnd);

    assert!(
        host.presentation(MAIN).is_err(),
        "the hide request is settled before the next action"
    );
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        0,
        "the action queued after Hide runs on a hidden window"
    );
}

#[test]
fn accessibility_action_turn_errors_surface_as_diagnostics() {
    let (mut host, _clicks) = open_uia_request_host();
    enqueue_named_invoke(&mut host, "Fail");
    enqueue_named_invoke(&mut host, "UiaPanic");
    let hwnd = host.hwnd(MAIN).expect("window handle");
    host.run_queued_accessibility_actions(hwnd);

    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("uia failed")),
        "a handler Err is surfaced: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("uia panic")),
        "a handler panic is surfaced: {diagnostics:?}"
    );
    assert!(
        host.runtime.presentation().is_ok(),
        "the session survives action errors"
    );
}

#[component]
fn UiaScrollHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let grow_store = store.clone();
    view! {
        <view role="main">
            <button aria:label="Seed" on:click={move || {
                let _ = seed_store.insert_batch((0..10).map(|index| format!("seed {index}")));
            }}>"Seed"</button>
            <button aria:label="Grow" on:click={move || {
                let _ = grow_store.insert_batch((0..40).map(|index| format!("grown {index}")));
            }}>"Grow"</button>
            <view class="gap-0">
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| view! {
                        <view style:height={once(px(20.0))}>
                            <text>{once(format!("row {}", row.key().raw()))}</text>
                        </view>
                    }}
                </For>
            </view>
        </view>
    }
}

#[test]
fn an_accessibility_scroll_uses_the_scene_after_prior_actions() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), |_| {
                view! { <UiaScrollHost /> }
            })
        })
        .expect("declare the scroll window");
    runtime.show(MAIN).expect("show the scroll window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the scroll host");
    host.runtime.click_text("Seed").expect("seed rows");
    host.render().expect("render the seeded list");
    let old_max = host.scene(MAIN).expect("scene").max_scroll_offset();
    assert!(old_max > 0, "the seeded list is scrollable");

    enqueue_named_invoke(&mut host, "Grow");
    let (runtime, activation) = host.windows[MAIN].accessibility.identity();
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue(ProviderAction::Scroll(ScrollRequest {
                runtime,
                activation,
                target: None,
                command: ScrollCommand::Percent {
                    horizontal: None,
                    vertical: Some(100.0)
                },
            }))
    );
    let hwnd = host.hwnd(MAIN).expect("window handle");
    host.run_queued_accessibility_actions(hwnd);

    let scene = host.scene(MAIN).expect("grown scene");
    assert!(
        scene.max_scroll_offset() > old_max,
        "the invoke grew the scrollable content"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset,
        scene.max_scroll_offset(),
        "the scroll clamps to the new content extent, not the stale maximum"
    );
}

#[component]
fn LooseInputHost() -> MountResult<MountPlan> {
    view! {
        <view>
            <text-input aria:label="Loose" on:input={move |_text: String| {}} />
        </view>
    }
}

#[test]
fn a_text_input_without_a_value_binding_reaches_scene_and_uia() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), |_| {
                view! { <LooseInputHost /> }
            })
        })
        .expect("declare the loose input window");
    runtime.show(MAIN).expect("show the loose input window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the loose host");
    host.render().expect("render the empty input");
    host.runtime.focus("Loose").expect("focus the input");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Loose")
        .expect("the input")
        .id();
    host.runtime
        .set_caret_node(node, 0)
        .expect("place the caret");
    host.runtime
        .type_text_node(node, "a")
        .expect("type into the input");
    host.render().expect("render the typed input");

    assert_eq!(
        host.presentation(MAIN)
            .expect("snapshot")
            .find_label("Loose")
            .expect("the input")
            .text_value(),
        Some("a"),
        "the snapshot carries the local edit"
    );
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    let edit = tree.find_name("Loose").expect("the edit node");
    assert_eq!(
        edit.value(),
        Some("a"),
        "UIA reads the committed input value"
    );
    let scene = host.scene(MAIN).expect("scene");
    let glyphs = scene
        .node(node)
        .expect("the input in the scene")
        .text()
        .iter()
        .map(|run| run.glyphs().len())
        .sum::<usize>();
    assert!(glyphs > 0, "the scene paints the typed glyph");
}

#[test]
fn an_accessibility_invoke_that_settles_focus_requests_reveal() {
    let (mut host, _probe) = open_uia_probe();
    host.runtime
        .focus("Ephemeral")
        .expect("focus the ephemeral button");
    host.render().expect("focused frame");
    with_main(&mut host, |_host, window| {
        window.reveal_requested = false;
        Ok(())
    });
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Hide")
        .and_then(|node| node.node_id())
        .expect("the hide node");
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue_node(UiAction::Invoke { node })
    );
    with_main(&mut host, |host, window| {
        host.run_accessibility_actions(window)
    });
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .find_label("Ephemeral")
            .is_none(),
        "the invoke unmounted the focused control"
    );
    assert!(
        host.windows[MAIN].reveal_requested,
        "the settled focus from an accessibility invoke requests reveal"
    );
}

#[test]
fn provider_actions_carry_the_injected_window_identity() {
    let mut host = open_host();
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the small window");
    let (runtime, activation) = host.windows[MAIN].accessibility.identity();
    assert_eq!(runtime, host.windows[MAIN].ctx.runtime_id());
    assert_eq!(activation, host.windows[MAIN].ctx.activation_id());

    let root = root_fragment(&mut host);
    let checkbox = provider_named(&root, "Complete Write tests");
    let toggle: IToggleProvider = pattern(&checkbox, UIA_TogglePatternId);
    unsafe { toggle.Toggle() }.expect("queue the toggle");
    let scroll = scroll_pattern(&mut host);
    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallIncrement) }
        .expect("queue the line scroll");

    let mut actions = host.windows[MAIN].accessibility.take_actions();
    assert_eq!(actions.len(), 2, "node and scroll share one FIFO");
    match actions.remove(0) {
        ProviderAction::Node(request) => {
            assert_eq!(request.runtime, runtime);
            assert_eq!(request.activation, activation);
            assert!(matches!(request.action, UiAction::Toggle { .. }));
        }
        ProviderAction::Scroll(_) | ProviderAction::ScrollItem(_) => {
            panic!("the toggle is queued first")
        }
    }
    match actions.remove(0) {
        ProviderAction::Scroll(request) => {
            assert_eq!(request.runtime, runtime);
            assert_eq!(request.activation, activation);
            assert_eq!(
                request.command,
                ScrollCommand::Steps {
                    horizontal: None,
                    vertical: Some(ScrollStep::Line(true)),
                }
            );
        }
        ProviderAction::Node(_) | ProviderAction::ScrollItem(_) => {
            panic!("the scroll is queued second")
        }
    }
}

#[test]
fn foreign_or_stale_action_identity_is_dropped() {
    let (mut host, probe) = open_uia_probe();
    // 让窗口真的可滚动；否则 Scroll 会被 max == 0 提前拒绝，identity 检查
    // 就没有被测试到。
    host.resize(MAIN, 320, 100).expect("shrink the window");
    host.render().expect("render the scrollable window");
    assert!(
        host.scene(MAIN).expect("scene").max_scroll_offset() > 0,
        "the probe must be scrollable for this test to discriminate"
    );
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let (runtime, activation) = host.windows[MAIN].accessibility.identity();
    let stale = ActivationId::from_bits(activation.to_bits().wrapping_add(1));
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    assert!(accessibility.enqueue(ProviderAction::Node(UiActionRequest {
        runtime: runtime + 1,
        activation,
        action: UiAction::Invoke { node },
    })));
    assert!(accessibility.enqueue(ProviderAction::Node(UiActionRequest {
        runtime,
        activation: stale,
        action: UiAction::Invoke { node },
    })));
    assert!(accessibility.enqueue(ProviderAction::Scroll(ScrollRequest {
        runtime: runtime + 1,
        activation,
        target: None,
        command: ScrollCommand::Steps {
            horizontal: None,
            vertical: Some(ScrollStep::Line(true))
        },
    })));
    assert!(accessibility.enqueue(ProviderAction::Scroll(ScrollRequest {
        runtime,
        activation: stale,
        target: None,
        command: ScrollCommand::Steps {
            horizontal: None,
            vertical: Some(ScrollStep::Line(true))
        },
    })));
    with_main(&mut host, |host, window| {
        host.run_accessibility_actions(window)
    });
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "a foreign runtime or stale activation never runs a node action"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset, 0,
        "a foreign runtime or stale activation never moves the scroll offset"
    );

    // 同一份场景上，身份正确的同类请求必须生效：证明上一条断言不是因为
    // 窗口不可滚动或队列失效而恒真。
    assert!(accessibility.enqueue_scroll(
        None,
        ScrollCommand::Steps {
            horizontal: None,
            vertical: Some(ScrollStep::Line(true))
        }
    ));
    with_main(&mut host, |host, window| {
        host.run_accessibility_actions(window)
    });
    assert!(
        host.windows[MAIN].scroll_offset > 0,
        "a request with the injected identity moves the offset"
    );
}

#[test]
fn hiding_closing_and_zero_area_clear_the_shared_queue() {
    let (mut host, _probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    assert!(accessibility.enqueue_node(UiAction::Invoke { node }));
    assert!(accessibility.enqueue_scroll(
        None,
        ScrollCommand::Steps {
            horizontal: None,
            vertical: Some(ScrollStep::Line(true))
        }
    ));
    host.hide(MAIN).expect("hide the window");
    assert!(
        accessibility.take_actions().is_empty(),
        "hiding clears node and scroll actions"
    );

    let (mut host, _probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    assert!(accessibility.enqueue_node(UiAction::Invoke { node }));
    host.close(MAIN).expect("close the window");
    assert!(
        accessibility.take_actions().is_empty(),
        "closing clears the shared queue"
    );

    let (mut host, _probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    assert!(accessibility.enqueue_scroll(
        None,
        ScrollCommand::Steps {
            horizontal: None,
            vertical: Some(ScrollStep::Line(true))
        }
    ));
    assert!(accessibility.enqueue_node(UiAction::Invoke { node }));
    host.resize(MAIN, 0, 0).expect("zero resize");
    host.render().expect("zero frame");
    assert!(
        accessibility.take_actions().is_empty(),
        "a zero client area clears the shared queue"
    );
}

#[test]
fn a_stale_accessibility_target_is_dropped() {
    let (mut host, probe) = open_uia_probe();
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    let ephemeral = tree
        .find_name("Ephemeral")
        .and_then(|node| node.node_id())
        .expect("the ephemeral button");
    let hide = tree
        .find_name("Hide")
        .and_then(|node| node.node_id())
        .expect("the hide button");
    assert!(
        host.windows[MAIN]
            .accessibility
            .enqueue_node(UiAction::Invoke { node: ephemeral })
    );
    host.runtime
        .click_node(hide)
        .expect("hide the ephemeral button");
    assert!(
        host.runtime
            .presentation()
            .expect("snapshot")
            .find_label("Ephemeral")
            .is_none(),
        "the target unmounted while its action waited"
    );
    with_main(&mut host, |host, window| {
        host.run_accessibility_actions(window)
    });
    assert_eq!(
        probe.clicks.load(Ordering::SeqCst),
        0,
        "a stale NodeId is dropped during revalidation"
    );
}

#[test]
fn the_accessibility_action_queue_rejects_overflow() {
    let (host, _probe) = open_uia_probe();
    let node = host
        .accessibility_tree(MAIN)
        .expect("published tree")
        .find_name("Act")
        .and_then(|node| node.node_id())
        .expect("the action node");
    let accessibility = Arc::clone(&host.windows[MAIN].accessibility);
    let limit = crate::host::accessibility::MAX_PENDING_ACTIONS;
    for index in 0..limit {
        let accepted = if index % 2 == 0 {
            accessibility.enqueue_node(UiAction::Invoke { node })
        } else {
            accessibility.enqueue_scroll(
                None,
                ScrollCommand::Steps {
                    horizontal: None,
                    vertical: Some(ScrollStep::Line(true)),
                },
            )
        };
        assert!(
            accepted,
            "the shared queue accepts both kinds up to the limit"
        );
    }
    assert!(
        !accessibility.enqueue_node(UiAction::Invoke { node }),
        "a full queue rejects the next node action instead of growing"
    );
    assert!(
        !accessibility.enqueue_scroll(
            None,
            ScrollCommand::Steps {
                horizontal: None,
                vertical: Some(ScrollStep::Line(true))
            }
        ),
        "the shared limit rejects scroll actions too"
    );
    assert_eq!(accessibility.take_actions().len(), limit);
}

/// UIA 动作探针：每个 handler 记录自己的调用，便于断言恰好一次与顺序。
struct UiaProbe {
    clicks: &'static AtomicUsize,
    events: &'static Mutex<Vec<&'static str>>,
    changes: &'static Mutex<Vec<bool>>,
    inputs: &'static Mutex<Vec<String>>,
}

fn open_uia_probe() -> (Host, UiaProbe) {
    let clicks = leak(AtomicUsize::new(0));
    let events = leak(Mutex::new(Vec::new()));
    let changes = leak(Mutex::new(Vec::new()));
    let inputs = leak(Mutex::new(Vec::new()));

    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), move |_| {
                // 信号在挂载上下文中创建；测试通过快照与事件日志观察结果。
                let mounted = signal(true);
                let locked = signal(false);
                let checked = signal(false);
                let value = signal(String::from("old"));
                view! {
                    <view>
                        <button
                            aria:label="Act"
                            disabled={locked}
                            on:click={move || {
                                clicks.fetch_add(1, Ordering::SeqCst);
                                events.lock().expect("events").push("click");
                            }}
                        >"Act"</button>
                        <button
                            aria:label="Disable"
                            on:click={move || {
                                events.lock().expect("events").push("disable");
                                locked.set(true);
                            }}
                        >"Disable"</button>
                        <button
                            aria:label="Hide"
                            on:click={move || mounted.set(false)}
                        >"Hide"</button>
                        <Show when={memo(move || mounted.get())}>
                            <button
                                aria:label="Ephemeral"
                                on:click={move || {
                                    clicks.fetch_add(1, Ordering::SeqCst);
                                }}
                            >"Ephemeral"</button>
                        </Show>
                        <text aria:label="Caption">"Caption"</text>
                        <checkbox
                            aria:label="Flag"
                            checked={checked}
                            on:change={move |next: bool| {
                                events.lock().expect("events").push("change");
                                changes.lock().expect("changes").push(next);
                                checked.set(next);
                            }}
                        />
                        <view
                            role="checkbox"
                            aria:label="Mixed"
                            checked={true}
                            indeterminate={true}
                            on:change={move |next: bool| {
                                changes.lock().expect("changes").push(next);
                            }}
                        />
                        <text-input
                            aria:label="Field"
                            value={value}
                            on:input={move |next: String| {
                                events.lock().expect("events").push("input");
                                inputs.lock().expect("inputs").push(next.clone());
                                value.set(next);
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the probe window");
    runtime.show(MAIN).expect("show the probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the probe host");
    host.render().expect("render the probe window");
    (
        host,
        UiaProbe {
            clicks,
            events,
            changes,
            inputs,
        },
    )
}

/// 静态禁用的按钮与输入：任何误派发的 handler 都会让测试失败。
fn open_disabled_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! {
                    <view>
                        <button
                            aria:label="Dead"
                            disabled={true}
                            on:click={move || -> () {
                                panic!("a disabled Invoke ran its handler")
                            }}
                        >"Dead"</button>
                        <text-input
                            aria:label="Locked"
                            value="frozen"
                            disabled={true}
                            on:input={move |_value: String| -> () {
                                panic!("a disabled SetValue ran its handler")
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the disabled probe window");
    runtime.show(MAIN).expect("show the disabled probe window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the disabled host");
    host.render().expect("render the disabled probe window");
    host
}

/// 足够长的 Todo 列表：滚动到底部后草稿输入完全离开视口。
fn open_long_text_host() -> Host {
    let mut runtime = Runtime::new();
    zenui_demo::open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..80 {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        runtime.submit("Add task").expect("add a row");
    }
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open a long host");
    host.render().expect("render the long host");
    host
}

/// 没有 on:input 的静态文本输入：可读但不可选择。
fn open_read_only_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! {
                    <view>
                        <text-input aria:label="Static" value="static text" />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the read-only probe window");
    runtime.show(MAIN).expect("show the read-only probe window");
    let mut host =
        Host::open(runtime, HostConfig::hidden()).expect("open the read-only probe host");
    host.render().expect("render the read-only probe window");
    host
}

fn bstr_property(simple: &IRawElementProviderSimple, id: UIA_PROPERTY_ID) -> String {
    let variant = unsafe { simple.GetPropertyValue(id) }.expect("text property");
    // 安全：provider 返回的 VT_BSTR 由这个 VARIANT 持有。
    unsafe { &variant.Anonymous.Anonymous.Anonymous.bstrVal }.to_string()
}

fn provider_name(simple: &IRawElementProviderSimple) -> String {
    bstr_property(simple, UIA_NamePropertyId)
}

#[component]
fn UiaPatternProbe() -> MountResult<MountPlan> {
    let apples = signal(true);
    let bananas = signal(false);
    let tag_a = signal(false);
    let tag_b = signal(true);
    let details = signal(false);
    let volume = signal(String::from("5"));
    view! {
        <view role="main">
            <view role="list" aria:label="fruit list" multi-selectable={false}>
                <view
                    role="listitem"
                    aria:label="Apples"
                    selected={apples}
                    on:change={move |selected: bool| {
                        apples.set(selected);
                        if selected {
                            bananas.set(false);
                        }
                    }}
                />
                <view
                    role="listitem"
                    aria:label="Bananas"
                    selected={bananas}
                    on:change={move |selected: bool| {
                        bananas.set(selected);
                        if selected {
                            apples.set(false);
                        }
                    }}
                />
            </view>
            <view role="list" aria:label="tag list" multi-selectable={true} required={true}>
                <view
                    role="listitem"
                    aria:label="Tag A"
                    selected={tag_a}
                    on:change={move |selected: bool| tag_a.set(selected)}
                />
                <view
                    role="listitem"
                    aria:label="Tag B"
                    selected={tag_b}
                    on:change={move |selected: bool| tag_b.set(selected)}
                />
            </view>
            <view
                role="button"
                aria:label="Details"
                expanded={details}
                on:change={move |expanded: bool| details.set(expanded)}
            />
            <view role="button" aria:label="Static details" expanded={true} />
            <view
                role="slider"
                aria:label="Volume"
                value={volume}
                value-min="0"
                value-max="10"
                value-step="1"
                on:input={move |text: String| {
                    if text.parse::<f64>().is_ok() {
                        volume.set(text);
                    }
                }}
            />
            <view
                role="slider"
                aria:label="Locked"
                value="2"
                value-min="0"
                value-max="5"
                read-only={true}
                on:input={move |_text: String| {}}
            />
            <view
                role="progressbar"
                aria:label="Progress"
                value="30"
                value-min="0"
                value-max="100"
            />
            <view role="list" aria:label="readonly list">
                <view
                    role="listitem"
                    aria:label="Readonly fruit"
                    selected={true}
                    read-only={true}
                    on:change={move |_selected: bool| {}}
                />
            </view>
            <view role="list" aria:label="disabled list">
                <view
                    role="listitem"
                    aria:label="Disabled fruit"
                    selected={false}
                    disabled={true}
                    on:change={move |_selected: bool| {}}
                />
            </view>
        </view>
    }
}

fn open_pattern_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), |_| {
                view! { <UiaPatternProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the pattern probe window");
    runtime.show(MAIN).expect("show the pattern probe");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the pattern host");
    host.render().expect("render the pattern probe");
    host
}

#[component]
fn UiaFieldProbe() -> MountResult<MountPlan> {
    let control = element_ref();
    let label = element_ref();
    let description = element_ref();
    view! {
        <view role="main">
            <text ref={label}>"Email address"</text>
            <text ref={description}>"We never share it."</text>
            <text-input
                ref={control}
                id="field-control"
                labelled-by={label}
                described-by={description}
                required={true}
                invalid={true}
            />
            <text-input id="valid-control" />
        </view>
    }
}

fn open_field_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <UiaFieldProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the field probe window");
    runtime.show(MAIN).expect("show the field probe");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the field host");
    host.render().expect("render the field probe");
    host
}

fn bool_property(provider: &IRawElementProviderSimple, id: UIA_PROPERTY_ID) -> bool {
    let variant = unsafe { provider.GetPropertyValue(id) }.expect("boolean property");
    // 安全：provider 把布尔属性返回为 VT_BOOL。
    unsafe { variant.Anonymous.Anonymous.Anonymous.boolVal }.0 != 0
}

fn i32_property(provider: &IRawElementProviderSimple, id: UIA_PROPERTY_ID) -> i32 {
    let variant = unsafe { provider.GetPropertyValue(id) }.expect("integer property");
    // 安全：provider 把状态属性返回为 VT_I4。
    unsafe { variant.Anonymous.Anonymous.Anonymous.lVal }
}

fn f64_property(provider: &IRawElementProviderSimple, id: UIA_PROPERTY_ID) -> f64 {
    let variant = unsafe { provider.GetPropertyValue(id) }.expect("numeric property");
    // 安全：provider 把范围属性返回为 VT_R8。
    unsafe { variant.Anonymous.Anonymous.Anonymous.dblVal }
}

/// 读取 Selection.GetSelection 并销毁数组。
fn selected_providers(selection: &ISelectionProvider) -> Vec<IRawElementProviderSimple> {
    let array = unsafe { selection.GetSelection() }.expect("selection array");
    assert!(!array.is_null(), "GetSelection returns an array, not NULL");
    let lower = unsafe { SafeArrayGetLBound(array, 1) }.expect("lower bound");
    let upper = unsafe { SafeArrayGetUBound(array, 1) }.expect("upper bound");
    let mut providers = Vec::new();
    for index in lower..=upper {
        let mut raw: *mut c_void = std::ptr::null_mut();
        // 安全：raw 是本地输出缓冲；索引由数组边界确定。
        unsafe { SafeArrayGetElement(array, &index, (&mut raw as *mut *mut c_void).cast()) }
            .expect("a selected provider");
        // 安全：GetElement 对接口元素增加引用；数组元素是 IUnknown，
        // 必须经 QueryInterface 解析成目标接口，不能重解释指针。
        let unknown = unsafe { windows::core::IUnknown::from_raw(raw) };
        providers.push(
            unknown
                .cast::<IRawElementProviderSimple>()
                .expect("provider interface"),
        );
    }
    let _ = unsafe { SafeArrayDestroy(array) };
    providers
}

#[test]
fn uia_patterns_derive_from_typed_semantics() {
    let mut host = open_pattern_probe();
    let root = root_fragment(&mut host);
    let tree = host.accessibility_tree(MAIN).expect("published tree");

    let fruit = tree.find_name("fruit list").expect("fruit list");
    assert!(fruit.is_selection_container());
    assert_eq!(fruit.multi_selectable(), Some(false));
    let apples = tree.find_name("Apples").expect("Apples");
    assert!(apples.is_selection_item());
    assert_eq!(apples.selected(), Some(true));
    let tags = tree.find_name("tag list").expect("tag list");
    assert!(tags.is_selection_container());
    assert_eq!(tags.multi_selectable(), Some(true));
    assert!(tags.required());
    let details = tree.find_name("Details").expect("Details");
    assert!(details.is_expandable());
    assert_eq!(details.expanded(), Some(false));
    let volume = tree.find_name("Volume").expect("Volume");
    let range = volume.range_value().expect("Volume range");
    assert_eq!(range.value(), 5.0);
    assert_eq!(range.min(), 0.0);
    assert_eq!(range.max(), 10.0);
    assert_eq!(range.step(), Some(1.0));
    assert!(!range.read_only());
    let progress = tree.find_name("Progress").expect("Progress");
    assert!(
        progress.range_value().expect("Progress range").read_only(),
        "a node without an input handler is read-only"
    );

    let fruit_provider = provider_named(&root, "fruit list");
    let item: ISelectionItemProvider =
        pattern(&provider_named(&root, "Apples"), UIA_SelectionItemPatternId);
    assert!(unsafe { item.IsSelected() }.expect("selected").as_bool());
    let container = unsafe { item.SelectionContainer() }.expect("selection container");
    assert_eq!(provider_name(&container), "fruit list");
    let selection: ISelectionProvider = pattern(&fruit_provider, UIA_SelectionPatternId);
    assert!(
        !unsafe { selection.CanSelectMultiple() }
            .expect("multiple")
            .as_bool()
    );
    assert!(
        !unsafe { selection.IsSelectionRequired() }
            .expect("required")
            .as_bool()
    );
    assert!(!bool_property(
        &fruit_provider,
        UIA_SelectionCanSelectMultiplePropertyId
    ));
    assert!(!bool_property(
        &fruit_provider,
        UIA_SelectionIsSelectionRequiredPropertyId
    ));
    assert!(bool_property(
        &provider_named(&root, "Apples"),
        UIA_SelectionItemIsSelectedPropertyId
    ));
    let selected = selected_providers(&selection);
    assert_eq!(
        selected.iter().map(provider_name).collect::<Vec<_>>(),
        ["Apples"]
    );

    let tag_provider = provider_named(&root, "tag list");
    let tag_selection: ISelectionProvider = pattern(&tag_provider, UIA_SelectionPatternId);
    assert!(
        unsafe { tag_selection.CanSelectMultiple() }
            .expect("multiple")
            .as_bool()
    );
    assert!(
        unsafe { tag_selection.IsSelectionRequired() }
            .expect("required")
            .as_bool()
    );
    // 空选择返回长度为 0 的数组，而不是 NULL。
    let empty_provider = provider_named(&root, "disabled list");
    let empty_selection: ISelectionProvider = pattern(&empty_provider, UIA_SelectionPatternId);
    assert!(selected_providers(&empty_selection).is_empty());

    let details_provider = provider_named(&root, "Details");
    assert_eq!(
        i32_property(
            &details_provider,
            UIA_ExpandCollapseExpandCollapseStatePropertyId
        ),
        0,
        "collapsed"
    );
    let volume_provider = provider_named(&root, "Volume");
    assert_eq!(
        f64_property(&volume_provider, UIA_RangeValueValuePropertyId),
        5.0
    );
    assert_eq!(
        f64_property(&volume_provider, UIA_RangeValueMinimumPropertyId),
        0.0
    );
    assert_eq!(
        f64_property(&volume_provider, UIA_RangeValueMaximumPropertyId),
        10.0
    );
    assert_eq!(
        f64_property(&volume_provider, UIA_RangeValueSmallChangePropertyId),
        1.0
    );
    assert_eq!(
        f64_property(&volume_provider, UIA_RangeValueLargeChangePropertyId),
        1.0
    );
    assert!(!bool_property(
        &volume_provider,
        UIA_RangeValueIsReadOnlyPropertyId
    ));
    let progress_provider = provider_named(&root, "Progress");
    assert!(bool_property(
        &progress_provider,
        UIA_RangeValueIsReadOnlyPropertyId
    ));

    // 不支持的 pattern 返回空 provider，而不是暴露后调用失败。
    assert!(
        unsafe { provider_named(&root, "Volume").GetPatternProvider(UIA_InvokePatternId) }.is_err()
    );
    assert!(
        unsafe { provider_named(&root, "Apples").GetPatternProvider(UIA_ScrollPatternId) }.is_err()
    );

    // 禁用目标可读，但写方法报告元素不可用。
    let disabled: ISelectionItemProvider = pattern(
        &provider_named(&root, "Disabled fruit"),
        UIA_SelectionItemPatternId,
    );
    assert!(
        !unsafe { disabled.IsSelected() }
            .expect("disabled state")
            .as_bool()
    );
    let error = unsafe { disabled.Select() }.expect_err("disabled items reject writes");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
}

#[test]
fn field_relations_and_form_states_map_to_uia_properties() {
    let mut host = open_field_probe();
    let root = root_fragment(&mut host);
    let tree = host.accessibility_tree(MAIN).expect("published tree");

    let control = tree
        .iter()
        .find(|node| node.automation_id() == "field-control")
        .expect("field control node");
    assert_eq!(
        control.name(),
        "Email address",
        "the labelled-by target names the control"
    );
    assert_eq!(
        control.help_text(),
        Some("We never share it."),
        "the described-by target supplies help text"
    );
    assert!(control.required());
    assert_eq!(control.invalid(), Some(true));

    let provider = provider_by_automation_id(&root, "field-control");
    assert_eq!(
        bstr_property(&provider, UIA_NamePropertyId),
        "Email address"
    );
    assert_eq!(
        bstr_property(&provider, UIA_HelpTextPropertyId),
        "We never share it."
    );
    assert!(bool_property(&provider, UIA_IsRequiredForFormPropertyId));
    assert!(
        !bool_property(&provider, UIA_IsDataValidForFormPropertyId),
        "an invalid field reports IsDataValidForForm=false"
    );

    let valid = provider_by_automation_id(&root, "valid-control");
    assert!(
        bool_property(&valid, UIA_IsDataValidForFormPropertyId),
        "a node without an invalid state keeps the valid default"
    );
}

#[test]
fn uia_selection_actions_round_trip_single_and_multiple() {
    let mut host = open_pattern_probe();
    let root = root_fragment(&mut host);
    let bananas: ISelectionItemProvider = pattern(
        &provider_named(&root, "Bananas"),
        UIA_SelectionItemPatternId,
    );
    unsafe { bananas.Select() }.expect("queue the single select");
    host.pump().expect("drain the selection");

    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Apples").and_then(|node| node.selected()),
        Some(false),
        "single selection replaces the previous item"
    );
    assert_eq!(
        tree.find_name("Bananas").and_then(|node| node.selected()),
        Some(true)
    );
    // 重复 Select 是成功空操作，不会把项切回未选中。
    unsafe { bananas.Select() }.expect("already selected");
    host.pump().expect("drain the no-op");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Bananas").and_then(|node| node.selected()),
        Some(true)
    );

    let tag_a: ISelectionItemProvider =
        pattern(&provider_named(&root, "Tag A"), UIA_SelectionItemPatternId);
    let tag_b: ISelectionItemProvider =
        pattern(&provider_named(&root, "Tag B"), UIA_SelectionItemPatternId);
    unsafe { tag_a.AddToSelection() }.expect("queue add");
    host.pump().expect("drain the add");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Tag A").and_then(|node| node.selected()),
        Some(true)
    );
    assert_eq!(
        tree.find_name("Tag B").and_then(|node| node.selected()),
        Some(true),
        "a multi-select add keeps the other selected items"
    );

    unsafe { tag_b.RemoveFromSelection() }.expect("queue remove");
    host.pump().expect("drain the remove");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Tag B").and_then(|node| node.selected()),
        Some(false)
    );
    assert_eq!(
        tree.find_name("Tag A").and_then(|node| node.selected()),
        Some(true)
    );
    let tag_selection: ISelectionProvider =
        pattern(&provider_named(&root, "tag list"), UIA_SelectionPatternId);
    assert_eq!(
        selected_providers(&tag_selection)
            .iter()
            .map(provider_name)
            .collect::<Vec<_>>(),
        ["Tag A"],
        "GetSelection reads the republished state"
    );

    // Select 在容器内是排他的：即使目标已经选中，也会取消其它选中项。
    unsafe { tag_b.AddToSelection() }.expect("re-add tag b");
    host.pump().expect("drain the second add");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Tag B").and_then(|node| node.selected()),
        Some(true)
    );
    unsafe { tag_a.Select() }.expect("queue the exclusive select");
    host.pump().expect("drain the exclusive select");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Tag A").and_then(|node| node.selected()),
        Some(true)
    );
    assert_eq!(
        tree.find_name("Tag B").and_then(|node| node.selected()),
        Some(false),
        "Select clears the container's other selected items"
    );

    // 只读项拒绝选择写动作，状态读取仍然可用。
    let readonly: ISelectionItemProvider = pattern(
        &provider_named(&root, "Readonly fruit"),
        UIA_SelectionItemPatternId,
    );
    let error = unsafe { readonly.Select() }.expect_err("read-only selection is unsupported");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));

    // 单选容器拒绝多选方法。
    let apples: ISelectionItemProvider =
        pattern(&provider_named(&root, "Apples"), UIA_SelectionItemPatternId);
    let error = unsafe { apples.AddToSelection() }.expect_err("single selection rejects add");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
    let error =
        unsafe { apples.RemoveFromSelection() }.expect_err("single selection rejects remove");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
}

#[test]
fn uia_expand_collapse_transitions_follow_the_target_state() {
    let mut host = open_pattern_probe();
    let root = root_fragment(&mut host);
    let details: IExpandCollapseProvider = pattern(
        &provider_named(&root, "Details"),
        UIA_ExpandCollapsePatternId,
    );
    unsafe { details.Expand() }.expect("queue expand");
    host.pump().expect("drain the expand");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Details").and_then(|node| node.expanded()),
        Some(true)
    );
    assert_eq!(
        unsafe { details.ExpandCollapseState() }.expect("state").0,
        1,
        "expanded"
    );

    // 目标状态已经成立：成功空操作，不会把项切回折叠。
    unsafe { details.Expand() }.expect("already expanded");
    host.pump().expect("drain the no-op");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Details").and_then(|node| node.expanded()),
        Some(true)
    );

    unsafe { details.Collapse() }.expect("queue collapse");
    host.pump().expect("drain the collapse");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Details").and_then(|node| node.expanded()),
        Some(false)
    );

    // 没有 change 处理器的展开节点可读，但写入返回不支持。
    let static_details: IExpandCollapseProvider = pattern(
        &provider_named(&root, "Static details"),
        UIA_ExpandCollapsePatternId,
    );
    let error = unsafe { static_details.Collapse() }.expect_err("no handler");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
}

#[test]
fn uia_range_value_writes_clamp_quantize_and_respect_read_only() {
    let mut host = open_pattern_probe();
    let root = root_fragment(&mut host);
    let volume: IRangeValueProvider =
        pattern(&provider_named(&root, "Volume"), UIA_RangeValuePatternId);
    unsafe { volume.SetValue(3.4) }.expect("queue a stepped value");
    host.pump().expect("drain the value");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Volume")
            .and_then(|node| node.range_value())
            .map(|range| range.value()),
        Some(3.0),
        "the value is quantized to the step origin"
    );

    unsafe { volume.SetValue(99.0) }.expect("queue an oversized value");
    host.pump().expect("drain the clamp");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Volume")
            .and_then(|node| node.range_value())
            .map(|range| range.value()),
        Some(10.0)
    );

    unsafe { volume.SetValue(-4.0) }.expect("queue an undersized value");
    host.pump().expect("drain the lower clamp");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Volume")
            .and_then(|node| node.range_value())
            .map(|range| range.value()),
        Some(0.0)
    );

    let error = unsafe { volume.SetValue(f64::NAN) }.expect_err("NaN is not a value");
    assert_eq!(error.code(), HRESULT(E_INVALIDARG.0));

    let locked: IRangeValueProvider =
        pattern(&provider_named(&root, "Locked"), UIA_RangeValuePatternId);
    let error = unsafe { locked.SetValue(1.0) }.expect_err("read-only rejects writes");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
    let progress: IRangeValueProvider =
        pattern(&provider_named(&root, "Progress"), UIA_RangeValuePatternId);
    let error = unsafe { progress.SetValue(40.0) }.expect_err("progress is read-only");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
    assert_eq!(
        f64_property(
            &provider_named(&root, "Progress"),
            UIA_RangeValueValuePropertyId
        ),
        30.0,
        "a rejected write leaves the committed value"
    );
}

#[component]
fn UiaModalPatternProbe() -> MountResult<MountPlan> {
    let background = signal(false);
    let inside = signal(false);
    view! {
        <view role="main">
            <view role="list" aria:label="background list">
                <view
                    role="listitem"
                    aria:label="Background"
                    selected={background}
                    on:change={move |selected: bool| background.set(selected)}
                />
            </view>
            <view role="dialog" aria:label="Sheet" modal={true}>
                <view role="list" aria:label="dialog list">
                    <view
                        role="listitem"
                        aria:label="Inside"
                        selected={inside}
                        on:change={move |selected: bool| inside.set(selected)}
                    />
                </view>
            </view>
        </view>
    }
}

#[test]
fn uia_pattern_writes_reject_inert_and_disabled_targets() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), |_| {
                view! { <UiaModalPatternProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the modal probe window");
    runtime.show(MAIN).expect("show the modal probe");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the modal host");
    host.render().expect("render the modal probe");
    assert!(host.runtime.has_modal_scope());

    let root = root_fragment(&mut host);
    let background: ISelectionItemProvider = pattern(
        &provider_named(&root, "Background"),
        UIA_SelectionItemPatternId,
    );
    unsafe { background.Select() }.expect("the queue accepts the write");
    host.pump().expect("drain the inert selection");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Background")
            .and_then(|node| node.selected()),
        Some(false),
        "the modal background is inert for selection writes"
    );

    let inside: ISelectionItemProvider =
        pattern(&provider_named(&root, "Inside"), UIA_SelectionItemPatternId);
    unsafe { inside.Select() }.expect("queue the dialog selection");
    host.pump().expect("drain the dialog selection");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Inside").and_then(|node| node.selected()),
        Some(true),
        "the topmost modal scope accepts writes"
    );
}

#[component]
fn UiaOverlayProbe(clicks: &'static AtomicUsize) -> MountResult<MountPlan> {
    let dialog_open = signal(false);
    let menu_open = signal(true);
    let tip_open = signal(false);
    let compact = signal(false);
    let comfort = signal(true);
    let more = signal(false);
    view! {
        <view role="main">
            <button
                aria:label="Open dialog"
                on:click={move || dialog_open.set(true)}
            >"Open"</button>
            <button
                aria:label="Background action"
                on:click={move || {
                    clicks.fetch_add(1, Ordering::SeqCst);
                }}
            >"Background"</button>
            <Show when={memo(move || dialog_open.get())}>
                <view role="dialog" modal={true} aria:label="Probe dialog">
                    <button
                        aria:label="Dialog action"
                        on:click={move || {
                            clicks.fetch_add(1, Ordering::SeqCst);
                        }}
                    >"Dialog"</button>
                    <button
                        aria:label="Close dialog"
                        on:click={move || dialog_open.set(false)}
                    >"Close"</button>
                </view>
            </Show>
            <view role="dialog" aria:label="Background dialog">
                <button
                    aria:label="Background dialog action"
                    on:click={move || {
                        clicks.fetch_add(1, Ordering::SeqCst);
                    }}
                >"Background dialog"</button>
            </view>
            <button
                aria:label="Toggle tip"
                on:click={move || tip_open.set(!tip_open.get())}
            >"Tip"</button>
            <Show when={memo(move || tip_open.get())}>
                <view role="tooltip" aria:label="Tip text" />
            </Show>
            <button
                aria:label="Toggle menu"
                on:click={move || menu_open.set(!menu_open.get())}
            >"Menu"</button>
            <Show when={memo(move || menu_open.get())}>
                <view role="menu" aria:label="Actions menu">
                    <view
                        role="menuitem"
                        aria:label="Compact"
                        selected={compact}
                        on:change={move |selected: bool| compact.set(selected)}
                    />
                    <view
                        role="menuitem"
                        aria:label="Comfort"
                        selected={comfort}
                        on:change={move |selected: bool| comfort.set(selected)}
                    />
                    <view
                        role="menuitem"
                        aria:label="More"
                        expanded={more}
                        on:change={move |expanded: bool| more.set(expanded)}
                    />
                    <view
                        role="menuitem"
                        aria:label="Reset"
                        on:click={move || {
                            clicks.fetch_add(1, Ordering::SeqCst);
                        }}
                    />
                </view>
            </Show>
            <view role="status"><text>"Saved 2 items"</text></view>
            <view role="alert"><text>"Connection lost"</text></view>
        </view>
    }
}

fn open_overlay_probe() -> (Host, &'static AtomicUsize) {
    let clicks = leak(AtomicUsize::new(0));
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), move |_| {
                view! { <UiaOverlayProbe clicks={clicks} /> }
            })?;
            Ok(())
        })
        .expect("declare the overlay probe window");
    runtime.show(MAIN).expect("show the overlay probe");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the overlay probe host");
    host.render().expect("render the overlay probe");
    (host, clicks)
}

#[test]
fn dialog_roles_expose_is_dialog_and_window_pattern_states() {
    let (mut host, _clicks) = open_overlay_probe();
    let root = root_fragment(&mut host);
    let background = provider_named(&root, "Background dialog");
    assert!(bool_property(&background, UIA_IsDialogPropertyId));
    assert!(
        !bool_property(
            &provider_named(&root, "Background action"),
            UIA_IsDialogPropertyId
        ),
        "non-dialog elements report IsDialog=false, not an unsupported property"
    );
    assert_eq!(
        i32_property(&background, UIA_ControlTypePropertyId),
        UIA_PaneControlTypeId.0,
        "in-window dialogs remain Pane; only the HWND root is Window"
    );

    let window: IWindowProvider = pattern(&background, UIA_WindowPatternId);
    assert!(!unsafe { window.IsModal() }.expect("modal").as_bool());
    assert!(!unsafe { window.IsTopmost() }.expect("topmost").as_bool());
    assert!(!unsafe { window.CanMaximize() }.expect("maximize").as_bool());
    assert!(!unsafe { window.CanMinimize() }.expect("minimize").as_bool());
    assert!(
        unsafe { window.WaitForInputIdle(0) }
            .expect("input idle")
            .as_bool()
    );
    assert_eq!(
        unsafe { window.WindowVisualState() }.expect("visual state"),
        WindowVisualState_Normal
    );
    assert_eq!(
        unsafe { window.WindowInteractionState() }.expect("interaction"),
        WindowInteractionState_ReadyForUserInteraction
    );
    let error = unsafe { window.Close() }.expect_err("closing is not a UIA action");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
    let error = unsafe { window.SetVisualState(WindowVisualState_Normal) }
        .expect_err("in-window visual state is application owned");
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
    assert!(
        unsafe {
            provider_named(&root, "Background action").GetPatternProvider(UIA_WindowPatternId)
        }
        .is_err(),
        "only dialog roles expose WindowPattern"
    );

    // 打开模态对话框后，它是 topmost；对话框之外的对话框被阻塞。
    let open: IInvokeProvider = pattern(&provider_named(&root, "Open dialog"), UIA_InvokePatternId);
    unsafe { open.Invoke() }.expect("queue opening the dialog");
    host.pump().expect("drain the open");
    let root = root_fragment(&mut host);
    let modal = provider_named(&root, "Probe dialog");
    assert!(bool_property(&modal, UIA_IsDialogPropertyId));
    let window: IWindowProvider = pattern(&modal, UIA_WindowPatternId);
    assert!(unsafe { window.IsModal() }.expect("modal").as_bool());
    assert!(unsafe { window.IsTopmost() }.expect("topmost").as_bool());
    assert_eq!(
        unsafe { window.WindowInteractionState() }.expect("interaction"),
        WindowInteractionState_ReadyForUserInteraction
    );
    let background_window: IWindowProvider = pattern(
        &provider_named(&root, "Background dialog"),
        UIA_WindowPatternId,
    );
    assert!(
        !unsafe { background_window.IsModal() }
            .expect("modal")
            .as_bool()
    );
    assert_eq!(
        unsafe { background_window.WindowInteractionState() }.expect("interaction"),
        WindowInteractionState_BlockedByModalWindow,
        "dialogs outside the topmost modal scope are blocked"
    );
}

#[test]
fn menu_items_round_trip_selection_invoke_and_expand() {
    let (mut host, clicks) = open_overlay_probe();
    let root = root_fragment(&mut host);
    let menu = provider_named(&root, "Actions menu");
    assert_eq!(
        i32_property(&menu, UIA_ControlTypePropertyId),
        UIA_MenuControlTypeId.0
    );
    assert_eq!(
        i32_property(&provider_named(&root, "Compact"), UIA_ControlTypePropertyId),
        UIA_MenuItemControlTypeId.0
    );
    let selection: ISelectionProvider = pattern(&menu, UIA_SelectionPatternId);
    assert!(
        !unsafe { selection.CanSelectMultiple() }
            .expect("multiple")
            .as_bool()
    );

    let compact: ISelectionItemProvider = pattern(
        &provider_named(&root, "Compact"),
        UIA_SelectionItemPatternId,
    );
    unsafe { compact.Select() }.expect("queue the exclusive select");
    host.pump().expect("drain the selection");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Compact").and_then(|node| node.selected()),
        Some(true)
    );
    assert_eq!(
        tree.find_name("Comfort").and_then(|node| node.selected()),
        Some(false),
        "a menu selects one item at a time"
    );

    let more: IExpandCollapseProvider =
        pattern(&provider_named(&root, "More"), UIA_ExpandCollapsePatternId);
    unsafe { more.Expand() }.expect("queue the submenu expand");
    host.pump().expect("drain the expand");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("More").and_then(|node| node.expanded()),
        Some(true)
    );

    let reset: IInvokeProvider = pattern(&provider_named(&root, "Reset"), UIA_InvokePatternId);
    unsafe { reset.Invoke() }.expect("queue the menu command");
    host.pump().expect("drain the command");
    assert_eq!(clicks.load(Ordering::SeqCst), 1);
}

#[test]
fn status_and_alert_roles_expose_live_region_settings() {
    let (mut host, _clicks) = open_overlay_probe();
    let root = root_fragment(&mut host);
    let tree = host.accessibility_tree(MAIN).expect("published tree");

    let status = tree.find_name("Saved 2 items").expect("status content");
    assert_eq!(status.control_type(), ControlType::StatusBar);
    assert_eq!(status.live_region(), Some(LiveRegion::Polite));
    assert_eq!(status.live_text(), Some("Saved 2 items"));
    assert_eq!(
        i32_property(
            &provider_named(&root, "Saved 2 items"),
            UIA_LiveSettingPropertyId
        ),
        1,
        "status is polite"
    );

    let alert = tree.find_name("Connection lost").expect("alert content");
    assert_eq!(alert.control_type(), ControlType::Pane);
    assert_eq!(alert.live_region(), Some(LiveRegion::Assertive));
    assert_eq!(alert.live_text(), Some("Connection lost"));
    assert_eq!(
        i32_property(
            &provider_named(&root, "Connection lost"),
            UIA_LiveSettingPropertyId
        ),
        2,
        "alert is assertive"
    );
}

#[test]
fn a_modal_dialog_blocks_background_actions_and_restores_focus() {
    let (mut host, clicks) = open_overlay_probe();
    host.runtime
        .focus("Open dialog")
        .expect("focus the opener before the dialog exists");
    host.render().expect("render the focused frame");

    let root = root_fragment(&mut host);
    let open: IInvokeProvider = pattern(&provider_named(&root, "Open dialog"), UIA_InvokePatternId);
    unsafe { open.Invoke() }.expect("queue opening the dialog");
    host.pump().expect("drain the open");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert!(tree.find_name("Probe dialog").is_some());
    assert_eq!(
        tree.iter()
            .find(|node| node.focused())
            .map(|node| node.name()),
        Some("Dialog action"),
        "opening the modal scope moves focus into the dialog"
    );

    let root = root_fragment(&mut host);
    let background: IInvokeProvider = pattern(
        &provider_named(&root, "Background action"),
        UIA_InvokePatternId,
    );
    unsafe { background.Invoke() }.expect("the provider accepts the queued action");
    host.pump().expect("drain the inert action");
    assert_eq!(
        clicks.load(Ordering::SeqCst),
        0,
        "a background action is rejected on the UI thread behind the modal scope"
    );

    let dialog: IInvokeProvider =
        pattern(&provider_named(&root, "Dialog action"), UIA_InvokePatternId);
    unsafe { dialog.Invoke() }.expect("queue the in-dialog action");
    host.pump().expect("drain the in-dialog action");
    assert_eq!(clicks.load(Ordering::SeqCst), 1);

    let root = root_fragment(&mut host);
    let close: IInvokeProvider =
        pattern(&provider_named(&root, "Close dialog"), UIA_InvokePatternId);
    unsafe { close.Invoke() }.expect("queue closing the dialog");
    host.pump().expect("drain the close");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert!(tree.find_name("Probe dialog").is_none());
    assert_eq!(
        tree.iter()
            .find(|node| node.focused())
            .map(|node| node.name()),
        Some("Open dialog"),
        "closing the dialog restores the saved focus"
    );

    let root = root_fragment(&mut host);
    let background: IInvokeProvider = pattern(
        &provider_named(&root, "Background action"),
        UIA_InvokePatternId,
    );
    unsafe { background.Invoke() }.expect("queue the background action again");
    host.pump().expect("drain the background action");
    assert_eq!(clicks.load(Ordering::SeqCst), 2);
}

#[test]
fn tooltip_and_menu_publications_follow_the_committed_open_state() {
    let (mut host, _clicks) = open_overlay_probe();
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    assert!(tree.find_name("Tip text").is_none());

    click_label_in(&mut host, MAIN, "Toggle tip");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    let tooltip = tree.find_name("Tip text").expect("the open tooltip");
    assert_eq!(tooltip.control_type(), ControlType::ToolTip);

    click_label_in(&mut host, MAIN, "Toggle tip");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert!(
        tree.find_name("Tip text").is_none(),
        "closing the tooltip removes it from the publication"
    );

    assert!(tree.find_name("Actions menu").is_some());
    click_label_in(&mut host, MAIN, "Toggle menu");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert!(
        tree.find_name("Actions menu").is_none(),
        "closing the menu removes it from the publication"
    );
    click_label_in(&mut host, MAIN, "Toggle menu");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Actions menu")
            .map(|node| node.control_type()),
        Some(ControlType::Menu)
    );
}

/// 从根开始按 UIA 导航查找名称匹配的元素 provider。
fn provider_named(root: &IRawElementProviderFragment, name: &str) -> IRawElementProviderSimple {
    fn walk(
        fragment: &IRawElementProviderFragment,
        name: &str,
    ) -> Option<IRawElementProviderSimple> {
        let mut child = unsafe { fragment.Navigate(NavigateDirection_FirstChild) }.ok();
        while let Some(child_fragment) = child {
            let simple: IRawElementProviderSimple = child_fragment.cast().expect("simple provider");
            if provider_name(&simple) == name {
                return Some(simple);
            }
            if let Some(found) = walk(&child_fragment, name) {
                return Some(found);
            }
            child = unsafe { child_fragment.Navigate(NavigateDirection_NextSibling) }.ok();
        }
        None
    }
    walk(root, name).expect("a provider with the requested name")
}

/// 按 AutomationId 找 provider；同一 UIA 名称可能由 label 与控件共享。
fn provider_by_automation_id(
    root: &IRawElementProviderFragment,
    automation_id: &str,
) -> IRawElementProviderSimple {
    fn walk(
        fragment: &IRawElementProviderFragment,
        automation_id: &str,
    ) -> Option<IRawElementProviderSimple> {
        let mut child = unsafe { fragment.Navigate(NavigateDirection_FirstChild) }.ok();
        while let Some(child_fragment) = child {
            let simple: IRawElementProviderSimple = child_fragment.cast().expect("simple provider");
            if bstr_property(&simple, UIA_AutomationIdPropertyId) == automation_id {
                return Some(simple);
            }
            if let Some(found) = walk(&child_fragment, automation_id) {
                return Some(found);
            }
            child = unsafe { child_fragment.Navigate(NavigateDirection_NextSibling) }.ok();
        }
        None
    }
    walk(root, automation_id).expect("a provider with the requested automation id")
}

/// 取出 VT_UNKNOWN SAFEARRAY 的一个元素并销毁数组。
///
/// `SafeArrayGetElement` 对接口元素调用 AddRef，取出的范围持有自己的引用。
fn text_range_at(array: *mut SAFEARRAY, index: i32) -> ITextRangeProvider {
    let mut raw: *mut c_void = std::ptr::null_mut();
    // 安全：raw 是本地输出缓冲；数组由本次调用方的 provider 创建。
    unsafe {
        SafeArrayGetElement(array, &index, (&mut raw as *mut *mut c_void).cast())
            .expect("a range element");
        let range = ITextRangeProvider::from_raw(raw);
        let _ = SafeArrayDestroy(array);
        range
    }
}

fn range_text(range: &ITextRangeProvider) -> String {
    unsafe { range.GetText(-1) }
        .expect("range text")
        .to_string()
}

/// 复制 VT_R8 SAFEARRAY 的矩形值并销毁数组。
fn rect_values(range: &ITextRangeProvider) -> Vec<f64> {
    let array = unsafe { range.GetBoundingRectangles() }.expect("rectangle array");
    assert!(
        !array.is_null(),
        "GetBoundingRectangles returns an empty array, not NULL"
    );
    let lower = unsafe { SafeArrayGetLBound(array, 1) }.expect("lower bound");
    let upper = unsafe { SafeArrayGetUBound(array, 1) }.expect("upper bound");
    let mut values = Vec::with_capacity((upper - lower + 1).max(0) as usize);
    for index in lower..=upper {
        let mut value = 0.0f64;
        // 安全：value 是本地输出缓冲；索引已由数组边界确定。
        unsafe { SafeArrayGetElement(array, &index, (&mut value as *mut f64).cast()) }
            .expect("a rectangle value");
        values.push(value);
    }
    let _ = unsafe { SafeArrayDestroy(array) };
    values
}

/// 范围矩形等于场景矩形按客户端原点和窗口 scale 翻译后的物理值。
fn assert_range_rectangles(host: &Host, range: &ITextRangeProvider, expected: &[Rect]) {
    let values = rect_values(range);
    assert_eq!(values.len(), expected.len() * 4, "one quad per rectangle");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    let mut origin = POINT { x: 0, y: 0 };
    // 安全：origin 是本地输出缓冲；句柄由测试宿主持有。
    assert!(
        unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool(),
        "client origin"
    );
    let scale = f64::from(host.accessibility_tree(MAIN).expect("tree").scale());
    for (actual, rect) in values.chunks(4).zip(expected) {
        assert_close(actual[0], f64::from(origin.x) + f64::from(rect.x) * scale);
        assert_close(actual[1], f64::from(origin.y) + f64::from(rect.y) * scale);
        assert_close(actual[2], f64::from(rect.width) * scale);
        assert_close(actual[3], f64::from(rect.height) * scale);
    }
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "expected {expected}, got {actual}"
    );
}

fn assert_not_supported(error: windows::core::Error) {
    assert_eq!(error.code(), HRESULT(UIA_E_NOTSUPPORTED as i32));
}

fn assert_invalid_operation(error: windows::core::Error) {
    assert_eq!(error.code(), HRESULT(UIA_E_INVALIDOPERATION as i32));
}

fn open_editor_variants_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 100), |_| {
                let body = signal(String::from("one\n两\nthree\nfour"));
                let secret = signal(String::from("hunter2"));
                let locked = signal(String::from("fixed"));
                view! {
                    <view>
                        <text-input
                            aria:label="Body"
                            value={body}
                            multiline={true}
                            rows={2}
                            on:input={move |next: String| body.set(next)}
                        />
                        <text-input
                            aria:label="Secret"
                            value={secret}
                            password={true}
                            on:input={move |next: String| secret.set(next)}
                        />
                        <text-input
                            aria:label="Locked"
                            value={locked}
                            read-only={true}
                            on:input={move |next: String| locked.set(next)}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare the editor variants window");
    runtime.show(MAIN).expect("show the editor variants window");
    let mut host =
        Host::open(runtime, HostConfig::hidden()).expect("open the editor variants host");
    host.render().expect("render the editor variants");
    host
}

#[test]
fn multiline_and_password_inputs_publish_scroll_text_and_password_contracts() {
    let mut host = open_editor_variants_probe();
    let root = root_fragment(&mut host);

    // 多行输入拥有内部滚动：内容溢出时暴露 ScrollPattern。
    let body = provider_named(&root, "Body");
    let _: IScrollProvider = pattern(&body, UIA_ScrollPatternId);
    let text: ITextProvider = pattern(&body, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("document range");
    assert_eq!(
        range_text(&document),
        "one\n两\nthree\nfour",
        "TextPattern covers the committed multi-line value"
    );

    // 跨行 selection 的 UTF-16 范围与运行时字符偏移一致。
    let body_id = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("Body")
        .expect("body input")
        .id();
    host.runtime
        .set_selection_node(body_id, 2, 5)
        .expect("select across the first newline");
    host.render().expect("render the cross-line selection");
    let ranges = unsafe { text.GetSelection() }.expect("selection");
    let selected = text_range_at(ranges, 0);
    assert_eq!(
        range_text(&selected),
        "e\n两",
        "the UTF-16 range spans the newline"
    );

    // 密码输入暴露 IsPassword，文档与 Value 都是逐字符掩码。
    let secret = provider_named(&root, "Secret");
    assert!(
        bool_property(&secret, UIA_IsPasswordPropertyId),
        "UIA reports IsPassword"
    );
    let text: ITextProvider = pattern(&secret, UIA_TextPatternId);
    let document = unsafe { text.DocumentRange() }.expect("document range");
    assert_eq!(
        range_text(&document),
        "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}",
        "TextPattern returns the masked document"
    );
    let value: IValueProvider = pattern(&secret, UIA_ValuePatternId);
    let published = unsafe { value.Value() }.expect("value");
    assert_eq!(
        published.to_string(),
        "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}",
        "ValuePattern never returns the password plaintext"
    );
    let secret_id = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("Secret")
        .expect("password input")
        .id();
    host.runtime
        .set_selection_node(secret_id, 0, 3)
        .expect("select masked characters");
    host.render().expect("render the password selection");
    let ranges = unsafe { text.GetSelection() }.expect("selection");
    let selected = text_range_at(ranges, 0);
    assert_eq!(
        range_text(&selected),
        "\u{2022}\u{2022}\u{2022}",
        "password selections stay masked"
    );

    // 只读输入仍然可读，但 ValuePattern 报告只读并拒绝写入。
    let locked = provider_named(&root, "Locked");
    assert!(
        !bool_property(&locked, UIA_IsPasswordPropertyId),
        "a plain input is not a password field"
    );
    let value: IValueProvider = pattern(&locked, UIA_ValuePatternId);
    assert_eq!(unsafe { value.IsReadOnly() }.expect("read-only").0, 1);
    let error = unsafe { value.SetValue(w!("changed")) }.expect_err("read-only rejects writes");
    assert_eq!(
        error.code(),
        windows::core::HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32)
    );
}

#[component]
fn AccessKeyUiaProbe() -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="Save" access-key="s" on:click={|| {}}>"Save"</button>
            <button
                aria:label="Disabled"
                access-key="d"
                disabled={true}
                on:click={|| {}}
            >"Disabled"</button>
            <button aria:label="Plain" on:click={|| {}}>"Plain"</button>
        </view>
    }
}

/// 结构模式探针：表格（列头/行头/数据单元格）与树（嵌套、展开、选择）。
#[component]
fn UiaStructureProbe() -> MountResult<MountPlan> {
    let points_selected = signal(false);
    let grace_selected = signal(false);
    let src_expanded = signal(false);
    let readme_selected = signal(false);
    view! {
        <view role="main">
            <view role="table" aria:label="Scores">
                <view role="row" aria:label="Header row">
                    <view role="columnheader" aria:label="Player" />
                    <view role="columnheader" aria:label="Points" />
                </view>
                <view role="row" aria:label="Ada row">
                    <view role="rowheader" aria:label="Ada" />
                    <view
                        role="cell"
                        aria:label="Ada points"
                        selected={points_selected}
                        on:change={move |selected: bool| points_selected.set(selected)}
                    />
                </view>
                <view role="row" aria:label="Grace row">
                    <view role="rowheader" aria:label="Grace" />
                    <view
                        role="cell"
                        aria:label="Grace points"
                        selected={grace_selected}
                        on:change={move |selected: bool| grace_selected.set(selected)}
                    />
                </view>
            </view>
            <view
                aria:label="file view"
                class="overflow-y-auto"
                style:height={once(px(80.0))}
            >
                <view role="tree" aria:label="Files">
                    <view
                        role="treeitem"
                        aria:label="src"
                        expanded={src_expanded}
                        style:height={once(px(60.0))}
                        on:change={move |expanded: bool| src_expanded.set(expanded)}
                    >
                        <view role="treeitem" aria:label="main.rs" style:height={once(px(40.0))} />
                    </view>
                    <view
                        role="treeitem"
                        aria:label="README"
                        selected={readme_selected}
                        style:height={once(px(40.0))}
                        on:change={move |selected: bool| readme_selected.set(selected)}
                    />
                </view>
                <view style:height={once(px(300.0))} />
            </view>
        </view>
    }
}

fn open_access_key_uia_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 160), |_| {
                view! { <AccessKeyUiaProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the access key UIA probe");
    runtime.show(MAIN).expect("show the access key UIA probe");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the UIA probe host");
    host.render().expect("render the access key UIA probe");
    host
}

#[test]
fn access_key_and_accelerator_key_publish_the_alt_combination() {
    use windows::Win32::UI::Accessibility::{
        UIA_AcceleratorKeyPropertyId, UIA_AccessKeyPropertyId, UIA_IsEnabledPropertyId,
    };
    let mut host = open_access_key_uia_probe();
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    assert_eq!(
        tree.find_name("Save").and_then(|node| node.access_key()),
        Some('s'),
        "the portable tree carries the typed access key"
    );

    let root = root_fragment(&mut host);
    let save = provider_named(&root, "Save");
    assert_eq!(bstr_property(&save, UIA_AccessKeyPropertyId), "Alt+S");
    assert_eq!(bstr_property(&save, UIA_AcceleratorKeyPropertyId), "Alt+S");
    assert!(bool_property(&save, UIA_IsEnabledPropertyId));

    // 助记符是静态元数据；禁用节点仍报告它，但 IsEnabled 为 false。
    let disabled = provider_named(&root, "Disabled");
    assert_eq!(bstr_property(&disabled, UIA_AccessKeyPropertyId), "Alt+D");
    assert!(!bool_property(&disabled, UIA_IsEnabledPropertyId));

    let plain = provider_named(&root, "Plain");
    assert_eq!(bstr_property(&plain, UIA_AccessKeyPropertyId), "");
    assert_eq!(bstr_property(&plain, UIA_AcceleratorKeyPropertyId), "");
}

fn open_structure_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), |_| {
                view! { <UiaStructureProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the structure probe window");
    runtime.show(MAIN).expect("show the structure probe");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the structure host");
    host.render().expect("render the structure probe");
    host
}

/// 读取 provider SAFEARRAY 的名称并销毁数组。
fn provider_array_names(array: *mut SAFEARRAY) -> Vec<String> {
    assert!(!array.is_null(), "provider arrays are never NULL");
    let lower = unsafe { SafeArrayGetLBound(array, 1) }.expect("lower bound");
    let upper = unsafe { SafeArrayGetUBound(array, 1) }.expect("upper bound");
    let mut names = Vec::new();
    for index in lower..=upper {
        let mut raw: *mut c_void = std::ptr::null_mut();
        // 安全：raw 是本地输出缓冲；索引由数组边界确定。
        unsafe { SafeArrayGetElement(array, &index, (&mut raw as *mut *mut c_void).cast()) }
            .expect("a provider element");
        // 安全：GetElement 增加引用；元素以 IUnknown 存储，必须 QI 后再读取。
        let unknown = unsafe { windows::core::IUnknown::from_raw(raw) };
        let provider = unknown
            .cast::<IRawElementProviderSimple>()
            .expect("an element provider");
        names.push(provider_name(&provider));
    }
    let _ = unsafe { SafeArrayDestroy(array) };
    names
}

#[test]
fn uia_grid_table_and_tree_patterns_derive_from_committed_structure() {
    let mut host = open_structure_probe();
    let root = root_fragment(&mut host);
    let tree = host.accessibility_tree(MAIN).expect("published tree");

    let table = tree.find_name("Scores").expect("the table");
    assert_eq!(table.control_type(), ControlType::Table);
    let grid = table.grid().expect("the table exposes Grid");
    assert_eq!((grid.row_count(), grid.column_count()), (3, 2));
    let info = table.table().expect("the table exposes Table");
    assert_eq!(info.row_headers().len(), 2);
    assert_eq!(info.column_headers().len(), 2);
    assert!(
        table.is_selection_container(),
        "selected cells make the grid a selection container"
    );
    assert!(
        !tree
            .find_name("Ada row")
            .expect("Ada row")
            .is_selection_container(),
        "table rows defer selection to the grid"
    );
    assert_eq!(
        tree.find_name("Player").map(|node| node.control_type()),
        Some(ControlType::HeaderItem)
    );

    let table_provider = provider_named(&root, "Scores");
    let grid_pattern: IGridProvider = pattern(&table_provider, UIA_GridPatternId);
    assert_eq!(unsafe { grid_pattern.RowCount() }.expect("row count"), 3);
    assert_eq!(
        unsafe { grid_pattern.ColumnCount() }.expect("column count"),
        2
    );
    assert_eq!(
        provider_name(&unsafe { grid_pattern.GetItem(1, 1) }.expect("Ada points")),
        "Ada points"
    );
    assert_eq!(
        provider_name(&unsafe { grid_pattern.GetItem(0, 0) }.expect("Player header")),
        "Player",
        "header cells are grid items too"
    );
    assert_invalid_operation(unsafe { grid_pattern.GetItem(3, 0) }.expect_err("out of range row"));
    assert_invalid_operation(
        unsafe { grid_pattern.GetItem(0, 2) }.expect_err("out of range column"),
    );
    assert_invalid_operation(unsafe { grid_pattern.GetItem(-1, 0) }.expect_err("negative row"));

    let table_pattern: ITableProvider = pattern(&table_provider, UIA_TablePatternId);
    assert_eq!(
        provider_array_names(unsafe { table_pattern.GetRowHeaders() }.expect("row headers")),
        ["Ada", "Grace"]
    );
    assert_eq!(
        provider_array_names(unsafe { table_pattern.GetColumnHeaders() }.expect("column headers")),
        ["Player", "Points"]
    );
    assert_eq!(
        unsafe { table_pattern.RowOrColumnMajor() }
            .expect("row major")
            .0,
        0
    );

    let cell = provider_named(&root, "Ada points");
    let grid_item: IGridItemProvider = pattern(&cell, UIA_GridItemPatternId);
    assert_eq!(unsafe { grid_item.Row() }.expect("row"), 1);
    assert_eq!(unsafe { grid_item.Column() }.expect("column"), 1);
    assert_eq!(unsafe { grid_item.RowSpan() }.expect("row span"), 1);
    assert_eq!(unsafe { grid_item.ColumnSpan() }.expect("column span"), 1);
    assert_eq!(
        provider_name(&unsafe { grid_item.ContainingGrid() }.expect("containing grid")),
        "Scores"
    );
    let table_item: ITableItemProvider = pattern(&cell, UIA_TableItemPatternId);
    assert_eq!(
        provider_array_names(unsafe { table_item.GetRowHeaderItems() }.expect("row header items")),
        ["Ada"]
    );
    assert_eq!(
        provider_array_names(
            unsafe { table_item.GetColumnHeaderItems() }.expect("column header items")
        ),
        ["Points"]
    );

    // 标量结构同时以元素属性发布，进程内 client harness 只能读属性。
    assert_eq!(i32_property(&table_provider, UIA_GridRowCountPropertyId), 3);
    assert_eq!(
        i32_property(&table_provider, UIA_GridColumnCountPropertyId),
        2
    );
    assert_eq!(
        i32_property(&table_provider, UIA_TableRowOrColumnMajorPropertyId),
        0
    );
    assert_eq!(i32_property(&cell, UIA_GridItemRowPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemColumnPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemRowSpanPropertyId), 1);
    assert_eq!(i32_property(&cell, UIA_GridItemColumnSpanPropertyId), 1);

    let src = tree.find_name("src").expect("the src tree item");
    assert_eq!(src.level(), Some(1));
    assert_eq!(src.position_in_set(), Some(1));
    assert_eq!(src.size_of_set(), Some(2));
    let main = tree.find_name("main.rs").expect("the nested tree item");
    assert_eq!(main.level(), Some(2));
    assert_eq!(main.position_in_set(), Some(1));
    assert_eq!(main.size_of_set(), Some(1));
    let src_provider = provider_named(&root, "src");
    assert_eq!(i32_property(&src_provider, UIA_LevelPropertyId), 1);
    assert_eq!(i32_property(&src_provider, UIA_PositionInSetPropertyId), 1);
    assert_eq!(i32_property(&src_provider, UIA_SizeOfSetPropertyId), 2);
    let expand: IExpandCollapseProvider = pattern(&src_provider, UIA_ExpandCollapsePatternId);
    assert_eq!(
        unsafe { expand.ExpandCollapseState() }.expect("state").0,
        ExpandCollapseState_Collapsed.0
    );

    // 不承载表格结构的节点不暴露 Grid/Table pattern。
    assert!(
        unsafe { provider_named(&root, "README").GetPatternProvider(UIA_GridItemPatternId) }
            .is_err()
    );
}

#[test]
fn uia_structure_selection_expand_and_scroll_item_actions_round_trip() {
    let mut host = open_structure_probe();
    let root = root_fragment(&mut host);

    let cell: ISelectionItemProvider = pattern(
        &provider_named(&root, "Ada points"),
        UIA_SelectionItemPatternId,
    );
    let container = unsafe { cell.SelectionContainer() }.expect("the grid container");
    assert_eq!(
        provider_name(&container),
        "Scores",
        "a cell reaches the grid through its row"
    );
    unsafe { cell.Select() }.expect("queue the cell selection");
    host.pump().expect("drain the cell selection");
    assert_eq!(
        host.accessibility_tree(MAIN)
            .expect("republished tree")
            .find_name("Ada points")
            .and_then(|node| node.selected()),
        Some(true)
    );
    let selection: ISelectionProvider =
        pattern(&provider_named(&root, "Scores"), UIA_SelectionPatternId);
    assert_eq!(
        selected_providers(&selection)
            .iter()
            .map(provider_name)
            .collect::<Vec<_>>(),
        ["Ada points"],
        "the grid reports its row-nested selection items"
    );

    let grace: ISelectionItemProvider = pattern(
        &provider_named(&root, "Grace points"),
        UIA_SelectionItemPatternId,
    );
    unsafe { grace.Select() }.expect("queue the exclusive cell selection");
    host.pump().expect("drain the exclusive selection");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    assert_eq!(
        tree.find_name("Ada points")
            .and_then(|node| node.selected()),
        Some(false),
        "Select clears the other selected cell in the grid"
    );
    assert_eq!(
        tree.find_name("Grace points")
            .and_then(|node| node.selected()),
        Some(true)
    );
    assert_eq!(
        selected_providers(&selection)
            .iter()
            .map(provider_name)
            .collect::<Vec<_>>(),
        ["Grace points"]
    );

    let src: IExpandCollapseProvider =
        pattern(&provider_named(&root, "src"), UIA_ExpandCollapsePatternId);
    unsafe { src.Expand() }.expect("queue the expand");
    host.pump().expect("drain the expand");
    assert_eq!(
        host.accessibility_tree(MAIN)
            .expect("republished tree")
            .find_name("src")
            .and_then(|node| node.expanded()),
        Some(true)
    );
    assert_eq!(
        unsafe { src.ExpandCollapseState() }
            .expect("expanded state")
            .0,
        ExpandCollapseState_Expanded.0,
        "the provider re-reads the republished state"
    );

    let readme: ISelectionItemProvider =
        pattern(&provider_named(&root, "README"), UIA_SelectionItemPatternId);
    unsafe { readme.Select() }.expect("queue the tree selection");
    host.pump().expect("drain the tree selection");
    let selection: ISelectionProvider =
        pattern(&provider_named(&root, "Files"), UIA_SelectionPatternId);
    assert_eq!(
        selected_providers(&selection)
            .iter()
            .map(provider_name)
            .collect::<Vec<_>>(),
        ["README"],
        "the tree container reports the committed selection"
    );

    let scroll_item: IScrollItemProvider =
        pattern(&provider_named(&root, "README"), UIA_ScrollItemPatternId);
    unsafe { scroll_item.ScrollIntoView() }.expect("queue the reveal");
    host.pump().expect("drain the reveal");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    let container = tree.find_name("file view").expect("the scroll container");
    let offset = host
        .scene(MAIN)
        .expect("scene")
        .scroll_container(container.node_id())
        .expect("container metrics")
        .offset()
        .y();
    assert!(
        offset > 0,
        "ScrollItem reveals the tree item inside its nearest scroll container"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset, 0,
        "the window root does not move"
    );
}

/// 窗口化表格探针：表头行 + 1000 行数据，只挂载滚动窗口内的行。
#[component]
fn UiaVirtualTableProbe() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let row_store = store.clone();
    view! {
        <view role="main">
            <button aria:label="Seed" on:click={move || {
                let _ = seed_store.insert_batch((0..1_000).map(|index| format!("event {index:04}")));
            }}>"Seed"</button>
            <view role="table" aria:label="Log">
                <view role="row" aria:label="Log header">
                    <view role="columnheader" aria:label="Event" />
                    <view role="columnheader" aria:label="Time" />
                </view>
                <view
                    aria:label="Log view"
                    class="overflow-y-auto"
                    style:height={once(px(120.0))}
                >
                    <view class="gap-0">
                        <For
                            each={rows}
                            store={store}
                            key={|row: &TodoRow| row.id}
                            row-height={px(20.0)}
                        >
                            {move |row: RowView<TodoRow>| {
                                let title = row_store.title(row.id()).read_once()?;
                                let row_label = format!("{title} row");
                                let name_label = format!("{title} name");
                                let time_label = format!("{title} time");
                                view! {
                                    <view
                                        role="row"
                                        aria:label={once(row_label)}
                                        style:height={once(px(20.0))}
                                    >
                                        <view role="cell" aria:label={once(name_label)} />
                                        <view role="cell" aria:label={once(time_label)} />
                                    </view>
                                }
                            }}
                        </For>
                    </view>
                </view>
            </view>
        </view>
    }
}

fn open_virtual_table_probe() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), |_| {
                view! { <UiaVirtualTableProbe /> }
            })?;
            Ok(())
        })
        .expect("declare the virtual table window");
    runtime.show(MAIN).expect("show the virtual table window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the virtual table host");
    host.runtime.click_text("Seed").expect("seed the log rows");
    host.render().expect("render the seeded log");
    host
}

fn first_row_of(host: &Host) -> usize {
    host.runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("the published snapshot")
        .row_bands()
        .first()
        .expect("a windowed row band")
        .first_row()
}

#[test]
fn uia_virtualized_table_reports_logical_rows_and_only_mounted_items() {
    let mut host = open_virtual_table_probe();
    let first = first_row_of(&host);
    assert_eq!(first, 0, "the seeded log starts at the top");
    let root = root_fragment(&mut host);
    let tree = host.accessibility_tree(MAIN).expect("published tree");
    let table = tree.find_name("Log").expect("the log table");
    let grid = table.grid().expect("the log exposes Grid");
    assert_eq!(
        grid.row_count(),
        1_001,
        "the header row plus all declared data rows"
    );
    assert_eq!(grid.column_count(), 2);

    let table_provider = provider_named(&root, "Log");
    let grid_pattern: IGridProvider = pattern(&table_provider, UIA_GridPatternId);
    assert_eq!(
        unsafe { grid_pattern.RowCount() }.expect("row count"),
        1_001
    );
    assert_eq!(
        provider_name(&unsafe { grid_pattern.GetItem(0, 0) }.expect("the column header")),
        "Event"
    );

    let row_name = format!("event {first:04} row");
    let cell_name = format!("event {first:04} name");
    assert!(
        tree.find_name(&row_name).is_some(),
        "the first mounted row is in the tree"
    );
    let cell = provider_named(&root, &cell_name);
    let grid_item: IGridItemProvider = pattern(&cell, UIA_GridItemPatternId);
    assert_eq!(
        unsafe { grid_item.Row() }.expect("row"),
        (first + 1) as i32,
        "the logical row includes the static header row"
    );
    assert_eq!(unsafe { grid_item.Column() }.expect("column"), 0);
    assert_eq!(
        provider_name(&unsafe { grid_pattern.GetItem(first as i32 + 1, 0) }.expect("mounted row")),
        cell_name,
        "GetItem resolves mounted rows by their logical position"
    );
    let unmounted = unsafe { grid_pattern.GetItem(first as i32 + 900, 0) }
        .expect_err("virtual rows outside the window have no provider");
    assert_eq!(unmounted.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));

    // 滚动一行：幸存行的 runtime ID 不变，离开窗口的行卸载。
    let container = tree.find_name("Log view").expect("the log viewport");
    let container_id = container.node_id().expect("a container node");
    let max = host
        .scene(MAIN)
        .expect("scene")
        .scroll_container(Some(container_id))
        .expect("container metrics")
        .max_offset()
        .y();
    assert!(max > 0, "the virtual log overflows its viewport");
    with_main(&mut host, |host, window| {
        host.scroll_container_to(window, Some(container_id), ScrollOffset::new(0, 20));
        Ok(())
    });
    host.render().expect("render the scrolled log");
    let next_first = first_row_of(&host);
    assert_eq!(
        next_first,
        first + 1,
        "one row height advances the mounted window"
    );
    let before = tree
        .find_name("event 0001 row")
        .and_then(|node| node.runtime_id());
    let after_tree = host.accessibility_tree(MAIN).expect("republished tree");
    let after = after_tree
        .find_name("event 0001 row")
        .and_then(|node| node.runtime_id());
    assert_eq!(
        before, after,
        "a surviving virtual row keeps its provider runtime ID"
    );
    assert!(
        after_tree.find_name("event 0000 row").is_none(),
        "a row outside the window is unmounted"
    );
    let after_table = after_tree.find_name("Log").expect("the log table");
    assert_eq!(
        after_table.grid().expect("grid").row_count(),
        1_001,
        "the declared row count does not shrink with the mounted window"
    );

    // 滚到中部：逻辑行号跟随行带起点，而不是挂载次序。
    let middle = max / 2;
    with_main(&mut host, |host, window| {
        host.scroll_container_to(window, Some(container_id), ScrollOffset::new(0, middle));
        Ok(())
    });
    host.render().expect("render the middle of the log");
    let middle_first = first_row_of(&host);
    assert!(middle_first > 1, "the row window advanced");
    let tree = host.accessibility_tree(MAIN).expect("republished tree");
    let middle_cell_name = format!("event {middle_first:04} name");
    let middle_cell = provider_named(&root, &middle_cell_name);
    let middle_item: IGridItemProvider = pattern(&middle_cell, UIA_GridItemPatternId);
    assert_eq!(
        unsafe { middle_item.Row() }.expect("row"),
        (middle_first + 1) as i32
    );
    let row = tree
        .find_name(&format!("event {middle_first:04} row"))
        .expect("the first mounted row");
    assert_eq!(row.position_in_set(), Some((middle_first + 2) as i32));
    assert_eq!(row.size_of_set(), Some(1_001));
}

#[test]
fn s07_paint_only_hover_skips_uia_rebuild_while_title_enabled_clear_and_scroll_republish() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new(MAIN)
                    .primary()
                    .titled("S07 UIA Skip")
                    .sized(320, 140),
                |_| {
                    view! {
                        <view class="flex flex-col gap-[8px] p-[8px]">
                            <button
                                aria:label="hover-btn"
                                class="w-[100px] h-[28px] bg-[#202020] hover:bg-[#ff0000]"
                            >"Hover"</button>
                            <view class="w-[200px] h-[300px] bg-[#404040]" />
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.render().expect("initial render");

    let tree1 = host.accessibility_tree(MAIN).expect("tree1");
    let gen1 = host.scene(MAIN).expect("scene1").a11y_generation();
    assert_ne!(
        gen1, 0,
        "first rendered scene must have nonzero a11y_generation"
    );

    // 1. 纯绘制悬停：a11y_generation 不变，必须跳过 UIA 重建与发布，复用同一份 Arc<AccessibilityTree>。
    let hover_lparam = label_center_lparam(&host, MAIN, "hover-btn");
    send_msg(
        &mut host,
        MSG {
            message: WM_MOUSEMOVE,
            wParam: WPARAM(0),
            lParam: hover_lparam,
            ..Default::default()
        },
    );
    host.render().expect("hover render");
    let tree2 = host.accessibility_tree(MAIN).expect("tree2");
    let gen2 = host.scene(MAIN).expect("scene2").a11y_generation();
    assert_eq!(gen2, gen1, "paint-only hover keeps a11y_generation stable");
    assert!(
        Arc::ptr_eq(&tree1, &tree2),
        "unchanged a11y_generation must skip accessibility::build_tree and reuse published Arc"
    );

    // 2. 外部 clear() 清空发布槽后，同代际下一次提交必须重新发布，不可错误跳过。
    with_main(&mut host, |_host, window| {
        window.accessibility.clear();
        window.paint_region = true;
        Ok(())
    });
    host.render().expect("render after clear");
    let tree3 = host.accessibility_tree(MAIN).expect("tree3 after clear");
    assert!(
        !Arc::ptr_eq(&tree2, &tree3),
        "external accessibility.clear() must invalidate skip and republish"
    );

    // 3. 窗口标题变化即使 a11y_generation 未变也必须重新发布。
    with_main(&mut host, |_host, window| {
        window.title = String::from("S07 Renamed");
        window.paint_region = true;
        Ok(())
    });
    host.render().expect("render after rename");
    let tree4 = host.accessibility_tree(MAIN).expect("tree4 after rename");
    assert!(!Arc::ptr_eq(&tree3, &tree4));
    assert_eq!(tree4.root().name(), "S07 Renamed");

    // 4. 窗口启用状态变化必须重新发布。
    with_main(&mut host, |_host, window| {
        window.enabled = false;
        window.paint_region = true;
        Ok(())
    });
    host.render().expect("render after disable");
    let tree5 = host.accessibility_tree(MAIN).expect("tree5 after disable");
    assert!(!Arc::ptr_eq(&tree4, &tree5));

    // 5. 滚动变化必须推进 a11y_generation 并重新发布新树。
    with_main(&mut host, |host, window| {
        host.explicit_scroll(window, 30);
        Ok(())
    });
    host.render().expect("render after scroll");
    let tree6 = host.accessibility_tree(MAIN).expect("tree6 after scroll");
    let gen6 = host.scene(MAIN).expect("scene6").a11y_generation();
    assert_ne!(gen6, gen1, "scroll must advance a11y_generation");
    assert!(!Arc::ptr_eq(&tree5, &tree6));
}

#[test]
fn lazy_uia_materializes_from_committed_snapshot_and_cancelmode_flushes_size_move() {
    let mut host = open_host();
    host.render().expect("initial render");
    // 清空发布槽与 `last_snapshot`，模拟惰性未发布状态叠加 `facts_changed` 清空前瞻快照，
    // 验证按需派生仅依赖与 `scene` 成对的 `committed_snapshot`（不受宿主机全局 UIA 监听态干扰）。
    with_main(&mut host, |_host, window| {
        window.uia_active = false;
        window.accessibility.clear();
        *window.a11y_published_meta.borrow_mut() = None;
        window.last_snapshot = None;
        Ok(())
    });
    assert!(host.windows[MAIN].accessibility.tree().is_none());
    let materialized = host
        .accessibility_tree(MAIN)
        .expect("lazy accessibility_tree must materialize from committed_snapshot");
    assert!(
        materialized.root().name().contains("Todo") || !materialized.root().name().is_empty(),
        "materialized root should have valid title"
    );

    // 验证 WM_GETOBJECT 路径在 last_snapshot 为 None 时同样能成功激活并交付 provider。
    let hwnd = host.windows[MAIN].hwnd();
    with_main(&mut host, |_host, window| {
        window.uia_active = false;
        window.accessibility.clear();
        *window.a11y_published_meta.borrow_mut() = None;
        window.last_snapshot = None;
        Ok(())
    });
    assert!(
        host.accessibility_provider(hwnd).is_some(),
        "WM_GETOBJECT must activate UIA and return provider even when last_snapshot is None"
    );
    assert!(host.windows[MAIN].uia_active);

    // 验证模态缩放期间延后发布，且退出/WM_CANCELMODE 时即便 `last_snapshot` 为 None 也由 `committed_snapshot` 补发。
    host.set_in_size_move(hwnd, true);
    with_main(&mut host, |_host, window| {
        window.accessibility.clear();
        *window.a11y_published_meta.borrow_mut() = None;
        window.paint_requested = true;
        Ok(())
    });
    host.render().expect("render during size-move");
    assert!(
        host.windows[MAIN].accessibility.tree().is_none(),
        "in_size_move must defer accessibility publication during modal resize"
    );
    with_main(&mut host, |_host, window| {
        window.last_snapshot = None;
        Ok(())
    });
    host.set_in_size_move(hwnd, false);
    assert!(!host.windows[MAIN].in_size_move);
    assert!(
        host.windows[MAIN].accessibility.tree().is_some(),
        "exiting size-move (including WM_CANCELMODE) must flush deferred accessibility tree"
    );
}

#[test]
fn ensure_scene_zero_size_suppresses_lazy_uia_resurrection() {
    use windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE;

    let mut host = open_host();
    host.render().expect("initial render");
    assert!(
        host.accessibility_tree(MAIN).is_some(),
        "initial render publishes accessibility tree"
    );

    // 将原生 HWND 最小化使真实 `client_size` 变为 0×0，直接走 `ensure_scene` 0×0 撤回分支：
    // 验证 `ensure_scene` 返回 `Ok(None)` 并同步设置 `a11y_suppressed = true`、清空
    // `a11y_published_meta`，防止后续惰性查询从 `committed_snapshot` 复活旧树。
    let hwnd = host.windows[MAIN].hwnd();
    unsafe {
        let _ = ShowWindow(hwnd, SW_MINIMIZE);
    }
    assert_eq!(
        client_size(hwnd).expect("minimized client size"),
        (0, 0),
        "minimized HWND must report 0x0 client rect"
    );
    let ensured = with_main(&mut host, |host, window| {
        window.scene = None;
        host.ensure_scene(window).map(|s| s.is_some())
    });
    assert!(!ensured, "ensure_scene must return None on 0x0 client rect");
    assert!(
        host.windows[MAIN].a11y_suppressed,
        "ensure_scene 0x0 branch must set a11y_suppressed"
    );
    assert!(
        host.windows[MAIN].a11y_published_meta.borrow().is_none(),
        "ensure_scene 0x0 branch must clear a11y_published_meta"
    );
    assert!(
        host.accessibility_tree(MAIN).is_none(),
        "suppressed zero-size window must not lazily resurrect stale accessibility tree"
    );
    assert!(
        host.accessibility_provider(hwnd).is_none(),
        "WM_GETOBJECT must refuse provider delivery while a11y_suppressed is true"
    );
    assert!(
        host.windows[MAIN].accessibility.tree().is_none(),
        "WM_GETOBJECT must not resurrect accessibility tree while a11y_suppressed is true"
    );
}

#[test]
fn geometry_sync_retries_after_uncommitted_build_scene() {
    let mut runtime = Runtime::new();
    let observed_width = Rc::new(Cell::new(0.0f32));
    let observed_width_cb = Rc::clone(&observed_width);
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(300, 200), move |_| {
                let observed = Rc::clone(&observed_width_cb);
                view! {
                    <view class="p-[8px] bg-[#ffffff]">
                        <view
                            aria:label="HoverCard"
                            class="w-[100px] h-[40px] hover:w-[200px] bg-[#224488]"
                            on:resize={move |ev: &mut zenui_runtime::ResizeEvent| {
                                observed.set(ev.width());
                            }}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("declare geometry window");

    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open geometry host");
    host.render().expect("frame 1");
    assert!(
        (observed_width.get() - 100.0).abs() < 1.0,
        "initial resize should report 100px, got {}",
        observed_width.get()
    );

    // 模拟悬停触发 `build_scene` 更新了 RetainedLayout（nodes_recomputed > 0），但本帧呈现因
    // `Timeout` / `Occluded` 提前返回未提交 `sync_scene_geometries`；
    // 下一帧重试时 `nodes_recomputed == 0`，仍必须将新几何（width=200）回写并派发 `on:resize`。
    let card_id = host
        .runtime
        .presentation_of(host.windows[MAIN].ctx)
        .expect("snapshot")
        .find_label("HoverCard")
        .expect("HoverCard")
        .id();
    with_main(&mut host, |host, window| {
        window.hovered = Some(card_id);
        let snapshot = host
            .runtime
            .presentation_of(window.ctx)
            .expect("presentation snapshot");
        let (w, h) = client_size(window.hwnd())?;
        let _uncommitted = host.build_scene(window, &snapshot, None, w, h, false)?;
        assert!(
            window.last_geom_sync.is_none(),
            "build_scene with recomputed layout must invalidate last_geom_sync"
        );
        window.paint_requested = true;
        Ok(())
    });
    host.render().expect("retry commit frame");
    assert!(
        (observed_width.get() - 200.0).abs() < 1.0,
        "retried commit after uncommitted build_scene must deliver on:resize width 200, got {}",
        observed_width.get()
    );
}
