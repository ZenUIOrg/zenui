//! 基础展示与搜索组件在公共测试宿主上的辅助功能投影。
//!
//! 用例只经 facade 挂载组件；无障碍树由测试宿主从已提交快照与场景派生，
//! 与 Windows provider 读取的是同一份中性树。RangeValue、实时区域与裁切
//! 几何在这里固定组件语义，provider 的 COM 表面由宿主测试覆盖。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::shadcn::{
    Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, AspectRatio, Avatar,
    AvatarFallback, AvatarImage, Badge, BadgeVariant, Button, ButtonGroup, ButtonGroupSeparator,
    ButtonGroupText, Card, CardContent, CardHeader, CardTitle, Empty, EmptyDescription,
    EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle, Item, ItemContent, ItemGroup,
    ItemTitle, Kbd, KbdGroup, Label, Marker, MarkerContent, MarkerIcon, MarkerVariant, Progress,
    ProgressLabel, ProgressValue, Separator, Skeleton, Spinner,
};
use zenui::ui::{
    AvatarLoadingStatus, Breadcrumb, BreadcrumbItem, BreadcrumbOptions, Meter, MeterOptions,
    SearchInput, SearchInputOptions, SeparatorOrientation, TextFieldValue, VisuallyHidden,
};
use zenui_test::{AccessibleNode, ControlType, TestApp};

#[component]
fn PrimitivesProbe() -> MountResult<MountPlan> {
    let label_ref = element_ref();
    let progress_label_ref = element_ref();
    view! {
        <view class="flex flex-col gap-2">
            <Progress labelled-by={progress_label_ref} value={64.0}>
                <ProgressLabel ref={progress_label_ref} value={64.0}>"Bundle Sync"</ProgressLabel>
                <ProgressValue value={64.0} />
            </Progress>
            <Separator orientation={SeparatorOrientation::Horizontal} />
            <Separator decorative={true} />
            <Avatar status={AvatarLoadingStatus::Error}>
                <AvatarImage src="missing-key" alt="Hidden Portrait" status={AvatarLoadingStatus::Error} />
                <AvatarFallback status={AvatarLoadingStatus::Error}>"AL"</AvatarFallback>
            </Avatar>
            <ButtonGroup aria:label="Toolbar Actions">
                <ButtonGroupText>"Mode"</ButtonGroupText>
                <Button>"Run"</Button>
                <ButtonGroupSeparator decorative={true} />
                <Button>"Stop"</Button>
            </ButtonGroup>
            <ItemGroup aria:label="Recent Items">
                <Item>
                    <ItemContent>
                        <ItemTitle>"First Item"</ItemTitle>
                    </ItemContent>
                </Item>
            </ItemGroup>
            <Empty>
                <EmptyHeader>
                    <EmptyMedia variant={EmptyMediaVariant::Icon}><icon glyph={zenui::icons::FOLDER} /></EmptyMedia>
                    <EmptyTitle>"Empty State"</EmptyTitle>
                    <EmptyDescription>"Nothing here yet."</EmptyDescription>
                </EmptyHeader>
            </Empty>
            <Marker variant={MarkerVariant::Border}>
                <MarkerIcon aria:label="HiddenMarker"><icon glyph={zenui::icons::STAR} /></MarkerIcon>
                <MarkerContent>"Section Marker"</MarkerContent>
            </Marker>
            <AspectRatio ratio={16.0 / 9.0} class="w-40" />
            <Meter
                label="Storage"
                value={82.0}
                options={MeterOptions::new()
                    .max(100.0)
                    .thresholds(30.0, 70.0, 50.0)
                    .show_value(true)}
            />
            <Alert variant={AlertVariant::Destructive}>
                <AlertTitle>"Sync failed"</AlertTitle>
                <AlertDescription>"Retry when online."</AlertDescription>
                <AlertAction>
                    <Button aria:label="Dismiss alert">"Dismiss"</Button>
                </AlertAction>
            </Alert>
            <Card>
                <CardHeader>
                    <CardTitle>"Summary"</CardTitle>
                </CardHeader>
                <CardContent>
                    <Badge variant={BadgeVariant::Secondary}>"Beta"</Badge>
                </CardContent>
            </Card>
            <Breadcrumb
                label="Breadcrumb"
                items={vec![
                    BreadcrumbItem::link("Home", || {}),
                    BreadcrumbItem::current("Gallery"),
                ]}
                options={BreadcrumbOptions::default()}
            />
            <VisuallyHidden text="Hidden hint" />
            <KbdGroup>
                <Kbd>"Ctrl"</Kbd>
                <Kbd>"P"</Kbd>
            </KbdGroup>
            <Label ref={label_ref}>"Account"</Label>
            <text-input labelled-by={label_ref} />
            <Skeleton class="h-4 w-24" />
            <Spinner />
            <Spinner aria:label="HiddenSpinner" aria:hidden={true} />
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

    let alert = tree
        .iter()
        .find(|node| node.role() == Some(Role::Alert))
        .expect("shadcn Alert node");
    assert_eq!(
        format!("{:?}", alert.live_region()),
        "Some(Assertive)",
        "shadcn Alert is an assertive live region"
    );
    assert!(
        alert
            .live_text()
            .is_some_and(|t| t.contains("Sync failed") && t.contains("Retry when online."))
    );
    let dismiss = find(tree, "Dismiss alert");
    assert_eq!(dismiss.control_type(), ControlType::Button);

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

    let spinner = find(tree, "Loading");
    assert_eq!(spinner.control_type(), ControlType::StatusBar);
    assert_eq!(format!("{:?}", spinner.live_region()), "Some(Polite)");
    assert!(tree.iter().all(|n| n.name() != "HiddenSpinner"));
    assert!(tree.iter().all(|n| n.role() != Some(Role::Spacer)));

    let account_input = tree
        .iter()
        .find(|node| node.name() == "Account" && node.control_type() == ControlType::Edit)
        .expect("input labelled by shadcn Label");
    assert_eq!(account_input.name(), "Account");

    let search = tree
        .iter()
        .find(|node| node.name() == "Search" && node.control_type() == ControlType::Edit)
        .expect("the search input");
    assert_eq!(search.value(), Some("query"));

    // 结构与反馈原语：Progress、Separator、Avatar 回退、ButtonGroup、ItemGroup、Marker。
    let progress = find(tree, "Bundle Sync");
    assert_eq!(progress.control_type(), ControlType::ProgressBar);
    let pr = progress.range_value().expect("progress range");
    assert_eq!(pr.value(), 64.0);
    assert!(pr.read_only());
    assert!(
        tree.iter().all(|n| n.name() != "64%"),
        "ProgressValue aria-hidden prevents duplicate percentage reading"
    );

    let seps: Vec<_> = tree
        .iter()
        .filter(|n| n.control_type() == ControlType::Separator)
        .collect();
    assert_eq!(seps.len(), 1, "only semantic Separator enters a11y tree");

    assert!(tree.iter().all(|n| n.name() != "Hidden Portrait"));
    assert_eq!(find(tree, "AL").name(), "AL");
    assert_eq!(
        find(tree, "Toolbar Actions").control_type(),
        ControlType::Group
    );
    assert_eq!(find(tree, "Recent Items").control_type(), ControlType::List);
    assert!(tree.iter().all(|n| n.name() != "HiddenMarker"));
}
