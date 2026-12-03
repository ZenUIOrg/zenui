//! 基础展示与搜索组件在公共测试宿主上的辅助功能投影。
//!
//! 用例只经 facade 挂载组件；无障碍树由测试宿主从已提交快照与场景派生，
//! 与 Windows provider 读取的是同一份中性树。RangeValue、实时区域与裁切
//! 几何在这里固定组件语义，provider 的 COM 表面由宿主测试覆盖。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::ui::{
    Alert, AlertOptions, AlertVariant, Breadcrumb, BreadcrumbItem, BreadcrumbOptions, Kbd, Meter,
    MeterOptions, SearchInput, SearchInputOptions, TextFieldValue, VisuallyHidden,
};
use zenui_test::{AccessibleNode, ControlType, TestApp};

#[component]
fn PrimitivesProbe() -> MountResult<MountPlan> {
    view! {
        <view>
            <Meter
                label="Storage"
                value={82.0}
                options={MeterOptions::new()
                    .max(100.0)
                    .thresholds(30.0, 70.0, 50.0)
                    .show_value(true)}
            />
            <Alert
                title="Sync failed"
                description="Retry when online."
                options={AlertOptions::new()
                    .variant(AlertVariant::Error)
                    .on_dismiss(|| {})}
            />
            <Breadcrumb
                label="Breadcrumb"
                items={vec![
                    BreadcrumbItem::link("Home", || {}),
                    BreadcrumbItem::current("Gallery"),
                ]}
                options={BreadcrumbOptions::default()}
            />
            <VisuallyHidden text="Hidden hint" />
            <Kbd keys="Ctrl+P" />
            <SearchInput
                label="Search"
                value={TextFieldValue::Uncontrolled(String::from("query"))}
                on_input={|_next: String| {}}
                options={SearchInputOptions::new()}
            />
        </view>
    }
}

fn app() -> TestApp {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <PrimitivesProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    app
}

fn find<'a>(tree: &'a zenui_test::AccessibilitySnapshot, name: &str) -> &'a AccessibleNode {
    tree.iter()
        .find(|node| node.name() == name)
        .unwrap_or_else(|| panic!("node named `{name}`"))
}

#[test]
fn meter_alert_breadcrumb_and_utilities_publish_their_contracts() {
    let mut app = app();
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");

    let meter = find(tree, "Storage");
    assert_eq!(meter.control_type(), ControlType::ProgressBar);
    let range = meter.range_value().expect("meter range");
    assert_eq!(range.value(), 82.0);
    assert_eq!(range.min(), 0.0);
    assert_eq!(range.max(), 100.0);
    assert!(range.read_only(), "a meter never accepts a value write");
    assert_eq!(meter.live_region(), None);

    let alert = find(tree, "Sync failed Retry when online.");
    assert_eq!(
        format!("{:?}", alert.live_region()),
        "Some(Assertive)",
        "the error alert is an assertive live region"
    );
    assert_eq!(alert.live_text(), Some("Sync failed Retry when online."));
    let dismiss = find(tree, "Dismiss alert");
    assert_eq!(dismiss.control_type(), ControlType::Button);
    assert_eq!(
        dismiss.live_region(),
        None,
        "the dismiss action is outside the live region"
    );

    let group = find(tree, "Breadcrumb");
    assert_eq!(group.control_type(), ControlType::Group);
    assert_eq!(find(tree, "Home").control_type(), ControlType::Hyperlink);
    assert_eq!(find(tree, "Gallery").control_type(), ControlType::Text);
    assert_eq!(find(tree, "Gallery").selected(), None);

    let hidden = find(tree, "Hidden hint");
    assert_eq!(hidden.control_type(), ControlType::Text);
    assert!(
        hidden.rect().width <= 4.0 && hidden.rect().height <= 4.0,
        "the hidden text is clipped to a tiny box: {:?}",
        hidden.rect()
    );
    assert!(!hidden.focusable());

    assert_eq!(find(tree, "Ctrl").control_type(), ControlType::Text);
    assert_eq!(find(tree, "P").control_type(), ControlType::Text);

    let search = tree
        .iter()
        .find(|node| node.name() == "Search" && node.control_type() == ControlType::Edit)
        .expect("the search input");
    assert_eq!(search.value(), Some("query"));
}
