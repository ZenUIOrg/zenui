//! 嵌套滚动容器的宿主行为：偏移持久、滚轮链、键盘目标、滚动条拖动与 UIA。
//!
//! 用例使用隐藏窗口上的真实场景、动作队列和滚动条几何；GPU 绘制不参与
//! 这些断言，偏移与 UIA 边界读取同一份已提交场景。

use super::support::*;
use super::*;

/// 外层 240×200、内层 160×120 的嵌套滚动容器；内容都高于各自视口。
#[component]
fn NestedScrollHost() -> MountResult<MountPlan> {
    view! {
        <view>
            <view
                aria:label="outer"
                class="absolute left-0 top-0 overflow-y-auto scrollbar-thin"
                style:width={once(px(240.0))}
                style:height={once(px(200.0))}
            >
                <view
                    aria:label="outer-filler"
                    class="absolute left-0 top-0"
                    style:width={once(px(200.0))}
                    style:height={once(px(600.0))}
                />
                <view
                    aria:label="inner"
                    class="absolute left-0 top-0 overflow-y-auto"
                    style:width={once(px(160.0))}
                    style:height={once(px(120.0))}
                >
                    <button
                        aria:label="inner-button"
                        class="absolute left-0 top-1"
                        on:click={move || {}}
                    >"Focus"</button>
                    <view
                        aria:label="inner-content"
                        class="absolute left-0 top-24"
                        style:width={once(px(120.0))}
                        style:height={once(px(400.0))}
                    />
                </view>
            </view>
        </view>
    }
}

fn nested_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <NestedScrollHost /> }
            })?;
            Ok(())
        })
        .expect("declare the nested scroll window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the nested host");
    host.render().expect("render the nested scene");
    host
}

fn labelled(host: &Host, label: &str) -> NodeId {
    host.runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .id()
}

fn container_offset(host: &Host, node: NodeId) -> ScrollOffset {
    host.windows[MAIN]
        .container_offsets
        .get(&node)
        .copied()
        .unwrap_or(ScrollOffset::ZERO)
}

#[test]
fn wheel_chains_from_the_inner_container_to_the_outer_one() {
    let mut host = nested_host();
    let outer = labelled(&host, "outer");
    let inner = labelled(&host, "inner");
    let point = Point::new(20.0, 18.0);

    with_main(&mut host, |host, window| {
        window.wheel = wheel(WheelLines::Lines(3));
        host.apply_wheel_delta(window, point, -120)
    });
    host.render().expect("render the inner scroll");
    assert_eq!(container_offset(&host, inner), ScrollOffset::new(0, 72));
    assert_eq!(container_offset(&host, outer), ScrollOffset::ZERO);
    assert_eq!(host.windows[MAIN].scroll_offset, 0);
    let scene = host.scene(MAIN).expect("scene");
    assert_eq!(
        scene
            .scroll_container(Some(inner))
            .expect("inner metrics")
            .offset(),
        ScrollOffset::new(0, 72)
    );

    // 把内层放到边界前 30 像素；一个 notch 的剩余距离交给外层。
    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(inner, ScrollOffset::new(0, 330));
        Ok(())
    });
    host.render().expect("render the near-boundary offset");
    with_main(&mut host, |host, window| {
        host.apply_wheel_delta(window, point, -120)
    });
    host.render().expect("render the chained scroll");
    assert_eq!(
        container_offset(&host, inner),
        ScrollOffset::new(0, 376),
        "the inner container stops at its maximum"
    );
    assert_eq!(
        container_offset(&host, outer),
        ScrollOffset::new(0, 26),
        "the unapplied distance continues in the outer container"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset, 0,
        "the page behind the containers never moves"
    );
}

#[test]
fn wheel_outside_the_inner_box_targets_the_outer_container() {
    let mut host = nested_host();
    let outer = labelled(&host, "outer");
    let inner = labelled(&host, "inner");
    with_main(&mut host, |host, window| {
        window.wheel = wheel(WheelLines::Lines(3));
        host.apply_wheel_delta(window, Point::new(200.0, 150.0), -120)
    });
    assert_eq!(container_offset(&host, inner), ScrollOffset::ZERO);
    assert_eq!(container_offset(&host, outer), ScrollOffset::new(0, 72));
    host.render().expect("render");
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .scroll_container(Some(outer))
            .expect("outer metrics")
            .offset(),
        ScrollOffset::new(0, 72)
    );
}

#[test]
fn keyboard_paging_targets_the_focused_elements_scroll_container() {
    let mut host = nested_host();
    let inner = labelled(&host, "inner");
    let button = labelled(&host, "inner-button");
    host.runtime
        .focus_node(button)
        .expect("focus the inner button");
    host.render().expect("render the focused scene");

    let report = with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_NEXT, false, false)
    });
    assert!(
        !key_default_blocked(&report),
        "the button does not consume page down"
    );
    host.render().expect("render the paged scene");
    assert_eq!(
        container_offset(&host, inner),
        ScrollOffset::new(0, 96),
        "PageDown scrolls the focused element's nearest container by one page"
    );

    host.runtime.focus_node(button).expect("refocus");
    host.render().expect("render");
    let _ = with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_END, false, false)
    });
    host.render().expect("render");
    assert_eq!(
        container_offset(&host, inner),
        ScrollOffset::new(
            0,
            host.scene(MAIN)
                .expect("scene")
                .scroll_container(Some(inner))
                .expect("metrics")
                .max_offset()
                .y()
        ),
        "End goes to the focused container's maximum"
    );
}

#[test]
fn scrollbar_thumb_drag_and_track_paging_move_the_container() {
    let mut host = nested_host();
    let inner = labelled(&host, "inner");
    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(inner, ScrollOffset::new(0, 100));
        Ok(())
    });
    host.render().expect("render the seeded offset");
    let scene = host.scene(MAIN).expect("scene");
    let bar = *scene
        .scrollbars()
        .iter()
        .find(|bar| bar.container() == Some(inner) && bar.axis() == ScrollAxis::Vertical)
        .expect("the inner container has a vertical bar");
    let thumb = bar.thumb();
    let grab_point = Point::new(thumb.x + thumb.width / 2.0, thumb.y + thumb.height / 2.0);

    with_main(&mut host, |host, window| {
        host.scrollbar_pressed(window, bar, grab_point)
    });
    assert!(
        host.windows[MAIN].scrollbar_drag.is_some(),
        "the press starts a thumb drag"
    );
    with_main(&mut host, |host, window| {
        host.drag_scrollbar(
            window,
            Point::new(grab_point.x, grab_point.y + thumb.height),
        )
    });
    host.render().expect("render the dragged offset");
    assert!(
        container_offset(&host, inner).y() > 100,
        "dragging the thumb down increases the offset"
    );
    with_main(&mut host, |host, window| {
        host.end_scrollbar_drag(window);
        Ok(())
    });

    // 轨道翻页：点击 thumb 上方一页。
    let scene = host.scene(MAIN).expect("scene");
    let bar = *scene
        .scrollbars()
        .iter()
        .find(|bar| bar.container() == Some(inner) && bar.axis() == ScrollAxis::Vertical)
        .expect("bar");
    let before = scene
        .scroll_container(Some(inner))
        .expect("metrics")
        .offset()
        .y();
    let track_point = Point::new(bar.track().x + 2.0, bar.track().y + 2.0);
    with_main(&mut host, |host, window| {
        host.scrollbar_pressed(window, bar, track_point)
    });
    host.render().expect("render the track page");
    let after = container_offset(&host, inner).y();
    assert_eq!(
        after,
        (before - 96).max(0),
        "clicking above the thumb pages the container up"
    );
}

#[test]
fn uia_scroll_pattern_targets_the_container_not_the_window_root() {
    let mut host = nested_host();
    let inner = labelled(&host, "inner");
    let root = root_fragment(&mut host);
    let simple: IRawElementProviderSimple = root.cast().expect("simple root");
    assert!(
        unsafe { simple.GetPatternProvider(UIA_ScrollPatternId) }.is_err(),
        "the window root only exposes ScrollPattern when it scrolls"
    );
    let node = provider_named(&root, "inner");
    with_main(&mut host, |_, window| {
        window.wheel = wheel(WheelLines::Lines(3));
        Ok(())
    });
    let scroll: IScrollProvider = pattern(&node, UIA_ScrollPatternId);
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
    unsafe { scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0) }.expect("queue end");
    host.pump().expect("drain the container scroll");
    let scene = host.scene(MAIN).expect("scene");
    let max = scene
        .scroll_container(Some(inner))
        .expect("inner metrics")
        .max_offset()
        .y();
    assert_eq!(
        scene
            .scroll_container(Some(inner))
            .expect("metrics")
            .offset(),
        ScrollOffset::new(0, max)
    );
    assert_eq!(container_offset(&host, inner), ScrollOffset::new(0, max));
    assert_eq!(host.windows[MAIN].scroll_offset, 0);

    unsafe { scroll.Scroll(ScrollAmount_NoAmount, ScrollAmount_SmallDecrement) }
        .expect("queue a line step");
    host.pump().expect("drain the line step");
    assert_eq!(
        container_offset(&host, inner).y(),
        max - 72,
        "the line step uses the wheel line setting on the target container"
    );
}

#[test]
fn uia_scroll_item_reveals_into_the_nearest_container() {
    let mut host = nested_host();
    let inner = labelled(&host, "inner");
    let root = root_fragment(&mut host);
    let item = provider_named(&root, "inner-content");
    let scroll_item: IScrollItemProvider = pattern(&item, UIA_ScrollItemPatternId);
    unsafe { scroll_item.ScrollIntoView() }.expect("queue the reveal");
    host.pump().expect("drain the reveal");
    let offset = container_offset(&host, inner);
    assert_eq!(
        offset,
        ScrollOffset::new(0, 376),
        "the item is revealed inside its nearest scroll container"
    );
    assert_eq!(host.windows[MAIN].scroll_offset, 0);
}

#[test]
fn a_hidden_window_withdraws_per_container_scroll_patterns() {
    let mut host = nested_host();
    let root = root_fragment(&mut host);
    let node = provider_named(&root, "inner");
    let scroll: IScrollProvider = pattern(&node, UIA_ScrollPatternId);
    host.hide(MAIN).expect("hide the window");
    let error = unsafe { scroll.VerticallyScrollable() }.expect_err("hidden tree");
    assert_eq!(error.code(), HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32));
    host.show(MAIN).expect("show the window");
    host.render().expect("render the restored window");
    assert!(
        unsafe { scroll.VerticallyScrollable() }
            .expect("the provider resolves the new publication")
            .as_bool(),
        "showing the window republishes the container geometry"
    );
}

#[test]
fn container_offsets_survive_hide_and_reopen() {
    let mut host = nested_host();
    let inner = labelled(&host, "inner");
    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(inner, ScrollOffset::new(0, 120));
        Ok(())
    });
    host.render().expect("render the offset");
    host.hide(MAIN).expect("hide the window");
    host.show(MAIN).expect("show the window");
    host.render().expect("render after reopening");
    assert_eq!(
        container_offset(&host, inner),
        ScrollOffset::new(0, 120),
        "hide preserves the per-container offset"
    );
    assert_eq!(
        host.scene(MAIN)
            .expect("scene")
            .scroll_container(Some(inner))
            .expect("metrics")
            .offset(),
        ScrollOffset::new(0, 120)
    );
}

fn provider_name(simple: &IRawElementProviderSimple) -> String {
    let variant = unsafe { simple.GetPropertyValue(UIA_NamePropertyId) }.expect("element name");
    // 安全：provider 返回的 VT_BSTR 由这个 VARIANT 持有。
    unsafe { &variant.Anonymous.Anonymous.Anonymous.bstrVal }.to_string()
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
    walk(root, name).unwrap_or_else(|| panic!("no provider named {name:?}"))
}

/// 只水平溢出的容器；用于 RTL 滚动条方向。
#[component]
fn HorizontalScrollHost() -> MountResult<MountPlan> {
    view! {
        <view>
            <view
                aria:label="hbox"
                class="absolute left-0 top-0 overflow-x-auto"
                style:width={once(px(200.0))}
                style:height={once(px(100.0))}
            >
                <view
                    aria:label="hcontent"
                    class="absolute left-0 top-0"
                    style:width={once(px(600.0))}
                    style:height={once(px(80.0))}
                />
            </view>
        </view>
    }
}

fn horizontal_host(direction: Direction) -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <HorizontalScrollHost /> }
            })?;
            Ok(())
        })
        .expect("declare the horizontal scroll window");
    let mut host = Host::open(runtime, HostConfig::hidden().with_direction(direction))
        .expect("open the horizontal host");
    host.render().expect("render the horizontal scene");
    host
}

#[test]
fn rtl_horizontal_track_paging_and_drag_follow_the_mirrored_thumb() {
    let mut host = horizontal_host(Direction::Rtl);
    let container = labelled(&host, "hbox");
    let scene = host.scene(MAIN).expect("scene");
    let bar = *scene
        .scrollbars()
        .iter()
        .find(|bar| bar.container() == Some(container) && bar.axis() == ScrollAxis::Horizontal)
        .expect("a horizontal bar");
    assert_eq!(
        bar.thumb().right(),
        196.0,
        "RTL offset zero sits at the right"
    );
    let track_point = Point::new(bar.track().x + 2.0, bar.track().y + 2.0);
    with_main(&mut host, |host, window| {
        host.scrollbar_pressed(window, bar, track_point)
    });
    host.render().expect("render the paged offset");
    let paged = container_offset(&host, container);
    assert_eq!(
        paged,
        ScrollOffset::new(176, 0),
        "clicking left of an RTL thumb pages forward"
    );

    let scene = host.scene(MAIN).expect("scene");
    let bar = *scene
        .scrollbars()
        .iter()
        .find(|bar| bar.container() == Some(container) && bar.axis() == ScrollAxis::Horizontal)
        .expect("bar");
    let thumb = bar.thumb();
    let grab = Point::new(thumb.x + thumb.width / 2.0, thumb.y + thumb.height / 2.0);
    with_main(&mut host, |host, window| {
        host.scrollbar_pressed(window, bar, grab)
    });
    with_main(&mut host, |host, window| {
        host.drag_scrollbar(window, Point::new(grab.x - 40.0, grab.y))
    });
    let dragged = container_offset(&host, container);
    assert!(
        dragged.x() > paged.x(),
        "dragging an RTL thumb left increases the offset"
    );
}

/// `TurnReport` 是否被控件默认动作消费；与宿主的滚动门共用同一规则。
fn key_default_blocked(report: &TurnReport) -> bool {
    report.outcome().consumed() || report.outcome().prevent_default()
}
