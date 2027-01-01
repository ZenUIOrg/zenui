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
        host.scrollbar_pressed(window, bar, grab_point, 1)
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
        host.scrollbar_pressed(window, bar, track_point, 1)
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
        host.scrollbar_pressed(window, bar, track_point, 1)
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
        host.scrollbar_pressed(window, bar, grab, 1)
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

/// 内外两层垂直滚动容器：内层位于外层内容顶部 48，两者内容都溢出。
///
/// “Bottom”按钮在内层底部之下、外层视口底部之外，一次显露必须同时移动
/// 内层与外层；“Top”按钮用于反向显露。
#[component]
fn RevealScrollHost() -> MountResult<MountPlan> {
    view! {
        <view>
            <view
                aria:label="reveal-outer"
                class="absolute left-0 top-0 overflow-y-auto"
                style:width={once(px(200.0))}
                style:height={once(px(120.0))}
            >
                <view
                    aria:label="reveal-outer-filler"
                    class="absolute left-0 top-0"
                    style:width={once(px(100.0))}
                    style:height={once(px(500.0))}
                />
                <view
                    aria:label="reveal-inner"
                    class="absolute left-0 top-12 overflow-y-auto"
                    style:width={once(px(160.0))}
                    style:height={once(px(100.0))}
                >
                    <view
                        aria:label="reveal-inner-filler"
                        class="absolute left-0 top-0"
                        style:width={once(px(100.0))}
                        style:height={once(px(300.0))}
                    />
                    <button
                        aria:label="reveal-top"
                        class="absolute left-0 top-0"
                        on:click={move || {}}
                    >"Top"</button>
                    <button
                        aria:label="reveal-bottom"
                        class="absolute left-0 top-24"
                        on:click={move || {}}
                    >"Bottom"</button>
                </view>
            </view>
        </view>
    }
}

fn reveal_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <RevealScrollHost /> }
            })?;
            Ok(())
        })
        .expect("declare the reveal window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the reveal host");
    host.render().expect("render the reveal scene");
    host
}

/// 聚焦并请求一次显露；返回应用后的场景。
fn focus_and_reveal(host: &mut Host, node: NodeId) {
    host.runtime
        .focus_node(node)
        .expect("focus the reveal target");
    host.render().expect("render the focused snapshot");
    with_main(host, |_, window| {
        window.reveal_requested = true;
        Ok(())
    });
    host.render().expect("render the revealed scene");
}

#[test]
fn focus_reveal_scrolls_the_nested_chain_from_inside_out() {
    let mut host = reveal_host();
    let inner = labelled(&host, "reveal-inner");
    let outer = labelled(&host, "reveal-outer");
    let bottom = labelled(&host, "reveal-bottom");
    focus_and_reveal(&mut host, bottom);

    assert!(
        container_offset(&host, inner).y() > 0,
        "the nearest container reveals the button first"
    );
    assert!(
        container_offset(&host, outer).y() > 0,
        "the outer container then reveals the inner viewport"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset, 0,
        "the page root behind the containers never moves"
    );
    let scene = host.scene(MAIN).expect("scene");
    let rect = scene.node(bottom).expect("the focused button").rect();
    for target in [Some(inner), Some(outer)] {
        let padding = scene
            .scroll_container(target)
            .expect("container metrics")
            .padding_box();
        assert!(
            rect.y >= padding.y && rect.bottom() <= padding.bottom(),
            "the button is fully visible inside {target:?}: {rect:?} in {padding:?}"
        );
    }
    assert_eq!(
        host.runtime.presentation().expect("snapshot").focus(),
        Some(bottom),
        "the reveal keeps the focus target"
    );

    // 反向：把内层滚到按钮上方，显露回到零。
    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(inner, ScrollOffset::new(0, 200));
        window.container_offsets.insert(outer, ScrollOffset::ZERO);
        Ok(())
    });
    host.render().expect("render the reseeded containers");
    let top = labelled(&host, "reveal-top");
    focus_and_reveal(&mut host, top);
    assert_eq!(
        container_offset(&host, inner),
        ScrollOffset::ZERO,
        "a target above the container aligns the container top"
    );
    assert_eq!(container_offset(&host, outer), ScrollOffset::ZERO);
}

/// 单轴水平容器：左右两个按钮都超出视口。
#[component]
fn HorizontalRevealHost() -> MountResult<MountPlan> {
    view! {
        <view>
            <view
                aria:label="hbox-scroll"
                class="absolute left-0 top-0 overflow-x-auto"
                style:width={once(px(150.0))}
                style:height={once(px(100.0))}
            >
                <view
                    aria:label="hbox-filler"
                    class="absolute left-0 top-0"
                    style:width={once(px(400.0))}
                    style:height={once(px(80.0))}
                />
                <button
                    aria:label="hbox-left"
                    class="absolute left-0 top-0"
                    on:click={move || {}}
                >"Left"</button>
                <button
                    aria:label="hbox-right"
                    class="absolute left-24 top-0"
                    style:width={once(px(200.0))}
                    on:click={move || {}}
                >"Right"</button>
            </view>
        </view>
    }
}

fn horizontal_reveal_host(direction: Direction) -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <HorizontalRevealHost /> }
            })?;
            Ok(())
        })
        .expect("declare the horizontal reveal window");
    let mut host = Host::open(runtime, HostConfig::hidden().with_direction(direction))
        .expect("open the horizontal reveal host");
    host.render().expect("render the horizontal scene");
    host
}

#[test]
fn focus_reveal_moves_horizontal_containers_in_both_directions() {
    for direction in [Direction::Ltr, Direction::Rtl] {
        let mut host = horizontal_reveal_host(direction);
        let container = labelled(&host, "hbox-scroll");
        let right = labelled(&host, "hbox-right");
        focus_and_reveal(&mut host, right);
        let offset = container_offset(&host, container);
        assert!(
            offset.x() > 0,
            "a target beyond the inline end scrolls the container forward ({direction:?})"
        );
        assert_eq!(offset.y(), 0);
        assert_eq!(host.windows[MAIN].scroll_offset, 0);

        let left = labelled(&host, "hbox-left");
        focus_and_reveal(&mut host, left);
        assert_eq!(
            container_offset(&host, container),
            ScrollOffset::ZERO,
            "a target beyond the inline start scrolls back to zero ({direction:?})"
        );
    }
}

/// 带内边距的文本输入：caret 在容器视口下方，但元素盒顶部可见。
#[component]
fn CaretRevealHost() -> MountResult<MountPlan> {
    let value = signal(String::from("abcdefghij"));
    view! {
        <view>
            <view
                aria:label="caret-box"
                class="absolute left-0 top-0 overflow-y-auto"
                style:width={once(px(200.0))}
                style:height={once(px(96.0))}
            >
                <text-input
                    aria:label="caret-editor"
                    value={value}
                    class="absolute left-0 top-0 pt-24"
                    style:width={once(px(180.0))}
                    style:height={once(px(160.0))}
                />
            </view>
        </view>
    }
}

fn caret_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <CaretRevealHost /> }
            })?;
            Ok(())
        })
        .expect("declare the caret window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the caret host");
    host.render().expect("render the caret scene");
    host
}

/// caret 的显露落点：容器 padding box 底部到 caret 底部的向上取整，夹到最大偏移。
fn expected_caret_offset(scene: &Scene, box_node: NodeId, caret: Rect) -> i32 {
    let container = scene
        .scroll_container(Some(box_node))
        .expect("the caret box scrolls");
    ((caret.bottom() - container.padding_box().bottom()).ceil() as i32)
        .clamp(0, container.max_offset().y())
}

#[test]
fn caret_reveal_moves_only_the_distance_the_caret_needs() {
    let mut host = caret_host();
    let box_node = labelled(&host, "caret-box");
    let editor = labelled(&host, "caret-editor");
    host.runtime
        .set_caret_node(editor, 5)
        .expect("place the caret");
    host.runtime.focus_node(editor).expect("focus the editor");
    host.render().expect("render the focused editor");
    let expected = {
        let scene = host.scene(MAIN).expect("scene");
        let caret = scene.caret(editor).expect("the focused caret is shaped");
        expected_caret_offset(scene, box_node, caret)
    };
    assert!(
        expected > 0,
        "the caret starts below the container viewport"
    );
    with_main(&mut host, |_, window| {
        window.reveal_requested = true;
        Ok(())
    });
    host.render().expect("render the caret reveal");
    assert_eq!(
        container_offset(&host, box_node),
        ScrollOffset::new(0, expected),
        "the container reveals exactly the caret"
    );
    let scene = host.scene(MAIN).expect("scene");
    let padding = scene
        .scroll_container(Some(box_node))
        .expect("metrics")
        .padding_box();
    let revealed = scene.caret(editor).expect("the caret survives the reveal");
    assert!(
        revealed.bottom() <= padding.bottom() + 1.0,
        "the caret is visible after the reveal"
    );
    assert_eq!(host.windows[MAIN].scroll_offset, 0);
}

#[test]
fn selection_without_a_caret_reveals_the_selection_union() {
    let mut host = caret_host();
    let box_node = labelled(&host, "caret-box");
    let editor = labelled(&host, "caret-editor");
    host.runtime
        .set_selection_node(editor, 6, 2)
        .expect("select a range on the unfocused input");
    host.render().expect("render the selection");
    let expected = {
        let scene = host.scene(MAIN).expect("scene");
        assert!(scene.caret(editor).is_none(), "the input is not focused");
        let mut selection: Option<Rect> = None;
        for decoration in scene.decorations().iter().filter(|decoration| {
            decoration.node() == editor && decoration.kind() == DecorationKind::Selection
        }) {
            let rect = decoration.rect();
            selection = Some(match selection {
                None => rect,
                Some(previous) => Rect::new(
                    previous.x.min(rect.x),
                    previous.y.min(rect.y),
                    previous.right().max(rect.right()) - previous.x.min(rect.x),
                    previous.bottom().max(rect.bottom()) - previous.y.min(rect.y),
                ),
            });
        }
        let selection = selection.expect("the selection decorations exist");
        expected_caret_offset(scene, box_node, selection)
    };
    assert!(expected > 0, "the selection starts below the viewport");
    with_main(&mut host, |host, window| {
        host.scroll_item_into_view(window, editor);
        Ok(())
    });
    host.render().expect("render the selection reveal");
    assert_eq!(
        container_offset(&host, box_node),
        ScrollOffset::new(0, expected),
        "an unfocused selection reveals its union"
    );
}

/// 页面滚动容器内有一个非 overlay 的模态 dialog；dialog 自己也是滚动容器。
///
/// dialog 位于页面视口下缘之外；显露 dialog 内部目标时，有模态作用域则
/// 页面容器保持不动，没有作用域才继续滚动页面。
#[component]
fn ModalRevealHost() -> MountResult<MountPlan> {
    let open = signal(true);
    view! {
        <view>
            <view
                aria:label="modal-page"
                class="absolute left-0 top-0 overflow-y-auto"
                style:width={once(px(300.0))}
                style:height={once(px(96.0))}
            >
                <view
                    aria:label="modal-page-filler"
                    class="absolute left-0 top-0"
                    style:width={once(px(100.0))}
                    style:height={once(px(500.0))}
                />
                <view
                    role="dialog"
                    modal={open}
                    aria:label="modal-dialog"
                    class="absolute left-0 top-24 overflow-y-auto"
                    style:width={once(px(250.0))}
                    style:height={once(px(50.0))}
                >
                    <button
                        aria:label="close-modal"
                        class="absolute left-0 top-0"
                        on:click={move || open.set(false)}
                    >"Close"</button>
                    <view
                        aria:label="modal-dialog-filler"
                        class="absolute left-0 top-0"
                        style:width={once(px(100.0))}
                        style:height={once(px(400.0))}
                    />
                    <button
                        aria:label="modal-target"
                        class="absolute left-0 top-24"
                        on:click={move || {}}
                    >"Target"</button>
                </view>
            </view>
        </view>
    }
}

fn modal_reveal_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <ModalRevealHost /> }
            })?;
            Ok(())
        })
        .expect("declare the modal reveal window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the modal host");
    host.render().expect("render the modal scene");
    host
}

/// 聚焦并请求显露；目标位于模态 dialog 内，返回 dialog 元素。
fn focus_modal_target(host: &mut Host) -> NodeId {
    let dialog = labelled(host, "modal-dialog");
    let target = labelled(host, "modal-target");
    focus_and_reveal(host, target);
    dialog
}

#[test]
fn reveal_stops_at_the_topmost_modal_scope_and_ignores_the_background() {
    let mut host = modal_reveal_host();
    let page = labelled(&host, "modal-page");
    let dialog = focus_modal_target(&mut host);

    assert!(
        container_offset(&host, dialog).y() > 0,
        "the dialog's own container reveals the focused target"
    );
    assert_eq!(
        container_offset(&host, page),
        ScrollOffset::ZERO,
        "the background page container is inert and never scrolls"
    );
    assert_eq!(
        host.windows[MAIN].scroll_offset, 0,
        "the window root behind the modal never moves"
    );

    // 背景目标的显式滚动请求同样被忽略。
    let page_filler = labelled(&host, "modal-page-filler");
    with_main(&mut host, |host, window| {
        host.scroll_item_into_view(window, page_filler);
        Ok(())
    });
    host.render().expect("render after the inert request");
    assert_eq!(container_offset(&host, page), ScrollOffset::ZERO);

    // 关闭模态后，同一背景请求恢复正常滚动。
    let close = labelled(&host, "close-modal");
    host.runtime
        .click_node(close)
        .expect("close the modal scope");
    host.render().expect("render without the modal scope");
    assert!(
        !host
            .runtime
            .has_modal_scope_in(host.windows[MAIN].ctx)
            .expect("scope query")
    );
    with_main(&mut host, |host, window| {
        host.scroll_item_into_view(window, page_filler);
        Ok(())
    });
    host.render().expect("render the background reveal");
    assert!(
        container_offset(&host, page).y() > 0,
        "without a modal scope the background container scrolls again"
    );
    assert!(
        container_offset(&host, dialog).y() > 0,
        "the dialog container keeps the offset the modal reveal applied"
    );
}

#[test]
fn a_hidden_window_defers_reveal_until_it_is_shown_again() {
    let mut host = nested_host();
    let inner = labelled(&host, "inner");
    let content = labelled(&host, "inner-content");
    host.hide(MAIN).expect("hide the window");
    with_main(&mut host, |host, window| {
        host.scroll_item_into_view(window, content);
        Ok(())
    });
    assert_eq!(
        container_offset(&host, inner),
        ScrollOffset::ZERO,
        "a hidden window ignores reveal requests"
    );
    host.show(MAIN).expect("show the window");
    host.render().expect("render the restored window");
    with_main(&mut host, |host, window| {
        host.scroll_item_into_view(window, content);
        Ok(())
    });
    host.render().expect("render the reveal");
    assert_eq!(
        container_offset(&host, inner),
        ScrollOffset::new(0, 376),
        "showing the window re-enables the shared reveal path"
    );
}

#[test]
fn reveal_restores_a_focused_row_at_the_mounted_window_edge() {
    let mut host = open_host();
    for index in 0..100 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the windowed list");
    host.runtime
        .focus("Edit Task 0")
        .expect("focus the first row input");
    host.render().expect("render the focused row");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Edit Task 0")
        .expect("row input")
        .id();
    let away = {
        let scene = host.scene(MAIN).expect("scene");
        let band = scene.row_bands()[0];
        let content_y =
            scene.node(node).expect("row input geometry").rect().y + scene.scroll_offset() as f32;
        (content_y + band.row_height() + 10.0) as i32
    };
    with_main(&mut host, |_, window| {
        window.scroll_offset = away;
        window.reveal_requested = true;
        Ok(())
    });
    host.render().expect("render the reveal");
    assert_eq!(
        host.runtime.presentation().expect("snapshot").focus(),
        Some(node),
        "the focused row keeps its identity across the reveal"
    );
    let scene = host.scene(MAIN).expect("scene");
    let rect = scene.node(node).expect("the focused row is mounted").rect();
    assert!(
        rect.y >= 0.0 && rect.bottom() <= scene.viewport().height(),
        "the reveal brings the focused window edge row back into view"
    );
    assert!(
        scene.scroll_offset() < away,
        "the reveal moves the window root instead of unmounting the row"
    );
}

#[test]
fn closing_and_reopening_starts_container_offsets_at_zero() {
    let mut host = nested_host();
    let inner = labelled(&host, "inner");
    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(inner, ScrollOffset::new(0, 120));
        Ok(())
    });
    host.render().expect("render the seeded offset");
    assert_eq!(container_offset(&host, inner), ScrollOffset::new(0, 120));
    host.close(MAIN).expect("close the window");
    host.show(MAIN).expect("reopen the catalog window");
    host.render().expect("render the reopened window");
    let reopened = labelled(&host, "inner");
    assert_eq!(
        container_offset(&host, reopened),
        ScrollOffset::ZERO,
        "close releases the activation and its container offsets"
    );
}

/// 嵌套滚动容器里的 10k 行窗口化列表：每行一个固定 24 点高的按钮。
///
/// 滚动容器固定 320 点高，`gap-0` 内容视图保持 spacer 的声明高度；滚动
/// 只改变容器偏移，行夹具与业务行集不变。
#[component]
fn VirtualizedNestedRows(store: TodoStore) -> MountResult<MountPlan> {
    let visible = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let reverse_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..10_000).map(|index| format!("row {index:05}")))?;
                Ok(())
            }}>"Seed"</button>
            <button aria:label="reverse" on:click={move || {
                let ids: Vec<TodoId> = reverse_store.keys(TodoFilter::All);
                let reversed: Vec<TodoId> = ids.into_iter().rev().collect();
                let _ = reverse_store.reorder(&reversed);
            }}>"Reverse"</button>
            <view
                aria:label="list"
                class="overflow-y-auto"
                style:height={once(px(320.0))}
            >
                <view class="gap-0">
                    <For
                        each={visible}
                        store={store}
                        key={|row: &TodoRow| row.id}
                        row-height={px(24.0)}
                    >
                        {move |row: RowView<TodoRow>| {
                            let title = row_store.title(row.id()).read_once()?;
                            view! {
                                <button
                                    aria:label={once(format!("row {title}"))}
                                    style:height={once(px(24.0))}
                                >"row"</button>
                            }
                        }}
                    </For>
                </view>
            </view>
        </view>
    }
}

fn nested_virtual_host() -> Host {
    let mut runtime = Runtime::new();
    let store = runtime.setup(TodoStore::new).expect("the row store");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(480, 360), move |_| {
                let store = store.clone();
                view! { <VirtualizedNestedRows store={store} /> }
            })?;
            Ok(())
        })
        .expect("declare the virtualized window");
    runtime.show(MAIN).expect("show the window");
    runtime.click_label("seed").expect("seed ten thousand rows");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the nested host");
    host.render().expect("render the virtualized list");
    host
}

#[test]
fn scrolling_a_nested_container_advances_the_row_window() {
    let mut host = nested_virtual_host();
    let list = labelled(&host, "list");
    let initial = host.presentation(MAIN).expect("snapshot");
    let band = initial.row_bands()[0];
    assert_eq!(
        band.container(),
        Some(list),
        "the list is the band viewport"
    );
    assert_eq!(band.total_rows(), 10_000);
    assert_eq!(band.first_row(), 0);
    assert!(
        initial.elements().count() < 300,
        "only the mounted window is committed"
    );
    let first_row = initial
        .find_label("row row 00000")
        .expect("the first row")
        .id();

    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(list, ScrollOffset::new(0, 240));
        Ok(())
    });
    host.render().expect("render the scrolled container");

    let scene = host.scene(MAIN).expect("scene");
    assert_eq!(
        scene.row_bands()[0].first_row(),
        10,
        "240 points of 24-point rows advance ten rows"
    );
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let band = snapshot.row_bands()[0];
    assert_eq!(band.first_row(), 10);
    assert_eq!(band.total_rows(), 10_000, "the declared extent stays whole");
    assert!(
        snapshot.find_label("row row 00000").is_none(),
        "the row above the window is unmounted"
    );
    assert!(
        snapshot.find_label("row row 00010").is_some(),
        "the first row of the new window is mounted"
    );
    assert!(
        snapshot.elements().count() < 300,
        "the scrolled window stays bounded"
    );
    assert_eq!(
        host.runtime.node_status(first_row),
        NodeStatus::Stale,
        "the unmounted row's Node ID is stale"
    );

    with_main(&mut host, |_, window| {
        window.container_offsets.insert(list, ScrollOffset::ZERO);
        Ok(())
    });
    host.render().expect("render the restored top");
    let restored = host.presentation(MAIN).expect("snapshot");
    let remounted = restored
        .find_label("row row 00000")
        .expect("the first row is mounted again")
        .id();
    assert_ne!(
        remounted, first_row,
        "a re-entering row mounts with a fresh Node ID"
    );
}

#[test]
fn a_nested_row_window_keeps_a_focused_row_within_one_row_of_grace() {
    let mut host = nested_virtual_host();
    let list = labelled(&host, "list");
    host.runtime
        .focus("row row 00000")
        .expect("focus the first row");
    host.render().expect("render the focused row");
    let focused = host
        .presentation(MAIN)
        .expect("snapshot")
        .find_label("row row 00000")
        .expect("the focused row")
        .id();

    // 前移一行：请求窗口从第 1 行开始，聚焦行在窗口外恰好一行。
    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(list, ScrollOffset::new(0, 24));
        Ok(())
    });
    host.render().expect("render the grace frame");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the runtime expands the window by one row to keep the focus mounted"
    );
    assert_eq!(
        snapshot.focus(),
        Some(focused),
        "one row of grace keeps the focused row mounted"
    );

    // 再前移一行：聚焦行离开两行，宿主先 blur，再应用窗口。
    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(list, ScrollOffset::new(0, 48));
        Ok(())
    });
    host.render().expect("render the blurring frame");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        2,
        "the requested window applies once the focus leaves"
    );
    assert_eq!(
        snapshot.focus(),
        None,
        "a row outside the grace window is dropped instead of reassigned"
    );
    assert_eq!(
        host.runtime.node_status(focused),
        NodeStatus::Stale,
        "the blurred row unmounts with the old window"
    );
}

#[test]
fn reordering_after_a_nested_scroll_rewindows_without_duplicate_keys() {
    let mut host = nested_virtual_host();
    let list = labelled(&host, "list");
    with_main(&mut host, |_, window| {
        window
            .container_offsets
            .insert(list, ScrollOffset::new(0, 240));
        Ok(())
    });
    host.render().expect("render the scrolled container");
    let before = host.presentation(MAIN).expect("snapshot");
    assert_eq!(before.row_bands()[0].first_row(), 10);

    host.runtime
        .click_label("reverse")
        .expect("reverse the rows");
    host.render().expect("render the reversed list");
    let snapshot = host.presentation(MAIN).expect("snapshot");
    let band = snapshot.row_bands()[0];
    assert_eq!(band.total_rows(), 10_000, "reordering keeps the row set");
    assert_eq!(
        band.first_row(),
        10,
        "the mounted row window survives a keyed reorder"
    );
    assert!(
        snapshot.find_label("row row 00010").is_none(),
        "the old tenth row moved to the tail"
    );
    assert!(
        snapshot.find_label("row row 09989").is_some(),
        "the reversed tenth row is mounted"
    );
    assert!(
        snapshot.elements().count() < 300,
        "the reordered window stays bounded"
    );
}

/// 引用滚动命令的目标视口；内容 400 点高，视口 100 点高。
#[component]
fn RefScrollHost() -> MountResult<MountPlan> {
    let viewport = element_ref();
    view! {
        <view>
            <view
                ref={viewport}
                aria:label="viewport"
                class="absolute left-0 top-0 overflow-y-auto"
                style:width={once(px(200.0))}
                style:height={once(px(100.0))}
            >
                <view
                    class="absolute left-0 top-0"
                    style:width={once(px(100.0))}
                    style:height={once(px(400.0))}
                />
            </view>
            <button
                aria:label="to"
                style="position: absolute; left: 0; top: 110px"
                on:click={move || {
                    let _ = viewport.scroll_to(0, 10_000);
                }}
            >"To"</button>
            <button
                aria:label="by"
                style="position: absolute; left: 0; top: 150px"
                on:click={move || {
                    let _ = viewport.scroll_by(0, -40);
                }}
            >"By"</button>
            <button
                aria:label="negative"
                style="position: absolute; left: 0; top: 190px"
                on:click={move || {
                    let _ = viewport.scroll_to(0, -50);
                }}
            >"Negative"</button>
        </view>
    }
}

#[test]
fn reference_scroll_commands_clamp_and_apply_on_the_host() {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <RefScrollHost /> }
            })?;
            Ok(())
        })
        .expect("declare the reference scroll window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first scene");
    let viewport = labelled(&host, "viewport");
    assert_eq!(container_offset(&host, viewport), ScrollOffset::ZERO);

    click_label_in(&mut host, MAIN, "to");
    host.render().expect("render after the To command");
    assert_eq!(
        container_offset(&host, viewport).y(),
        300,
        "an out-of-range destination clamps to the content range"
    );

    click_label_in(&mut host, MAIN, "by");
    host.render().expect("render after the By command");
    assert_eq!(
        container_offset(&host, viewport).y(),
        260,
        "the delta is applied on the host-owned offset"
    );

    click_label_in(&mut host, MAIN, "negative");
    host.render().expect("render after the negative command");
    assert_eq!(
        container_offset(&host, viewport).y(),
        0,
        "the host clamps the lower bound"
    );
}

/// 内容先不足视口、点击后增长到溢出；容器必须随之开始发布 ScrollPattern。
#[component]
fn GrowingScrollHost() -> MountResult<MountPlan> {
    let tall = signal(false);
    view! {
        <view>
            <button aria:label="Grow" on:click={move || tall.set(true)}>"Grow"</button>
            <view
                aria:label="viewport"
                class="absolute left-0 top-0 overflow-y-auto"
                style:width={once(px(160.0))}
                style:height={once(px(120.0))}
            >
                <view
                    aria:label="content"
                    class="absolute left-0 top-0"
                    style:width={once(px(120.0))}
                    style:height={memo(move || if tall.get() { px(400.0) } else { px(40.0) })}
                />
            </view>
        </view>
    }
}

fn growing_host() -> Host {
    let mut runtime = Runtime::new();
    runtime
        .declare_windows(|catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), |_| {
                view! { <GrowingScrollHost /> }
            })?;
            Ok(())
        })
        .expect("declare the growing scroll window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the growing host");
    host.render().expect("render the growing scene");
    host
}

#[test]
fn a_container_publishes_scroll_once_its_content_outgrows_the_viewport() {
    let mut host = growing_host();
    let root = root_fragment(&mut host);
    let viewport = provider_named(&root, "viewport");
    assert!(
        unsafe { viewport.GetPatternProvider(UIA_ScrollPatternId) }.is_err(),
        "content that fits the viewport exposes no scroll pattern"
    );

    click_label_in(&mut host, MAIN, "Grow");
    host.render().expect("render after the content grew");

    let root = root_fragment(&mut host);
    let viewport = provider_named(&root, "viewport");
    let scroll: IScrollProvider = pattern(&viewport, UIA_ScrollPatternId);
    assert!(
        unsafe { scroll.VerticallyScrollable() }
            .expect("vertical")
            .as_bool(),
        "the grown container reports vertical scrollability"
    );
}

#[test]
fn adopt_container_offsets_eviction_bumps_env_generation() {
    let mut host = growing_host();
    let scene = host.scene(MAIN).expect("rendered scene").clone();
    let stale_node = scene.elements()[0].id();
    let window = host.windows.get_mut(MAIN).expect("main window");
    window
        .container_offsets
        .insert(stale_node, ScrollOffset::new(0, 48));
    let gen_before = window.env_generation;

    super::super::scroll::adopt_container_offsets(window, &scene);
    assert!(
        window.container_offsets.is_empty(),
        "stale container entry not in scene.scroll_containers() must be evicted"
    );
    assert_eq!(
        window.env_generation,
        gen_before + 1,
        "evicting a stale container offset must bump env_generation"
    );

    // 再次调用无变化时不得虚增 env_generation。
    super::super::scroll::adopt_container_offsets(window, &scene);
    assert_eq!(window.env_generation, gen_before + 1);
}
