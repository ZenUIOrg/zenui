//! `ScrollView` 挂载计划的单元测试：轴、滚动条、焦点与尺寸选项。

#![allow(unused_braces)]

use zenui_macro::view;
use zenui_runtime::{MountPlan, Read, Runtime, element_ref};
use zenui_style::token::{ScrollbarWidthToken, TokenId};
use zenui_style::vocabulary::Role;
use zenui_style::{Length, Property, StyleValue};
use zenui_view::{
    Attr, Children, ElementPlan, Event, PlanNode, SemanticsValue, StyleSlot, text_static,
};

use super::ScrollView;
use super::mount::mount_scroll_view;
use super::props::{ScrollViewAxes, ScrollViewOptions, ScrollViewScrollbar};

fn children() -> Children {
    Children::from(|| Ok(MountPlan::new(vec![text_static("content")])))
}

fn element(options: ScrollViewOptions) -> ElementPlan {
    let mut nodes = mount_scroll_view("Scroller".into(), options, children())
        .expect("mount plan")
        .into_nodes();
    assert_eq!(nodes.len(), 1, "a ScrollView mounts one container");
    match nodes.pop() {
        Some(PlanNode::Element(element)) => element,
        _ => panic!("a ScrollView mounts an intrinsic element"),
    }
}

fn role(element: &ElementPlan) -> Option<Role> {
    element.attrs.iter().find_map(|attr| match attr {
        Attr::Semantics {
            key: zenui_style::vocabulary::AttrKey::Role,
            value: SemanticsValue::Role(read),
        } => read.clone().read_once().ok(),
        _ => None,
    })
}

fn label(element: &ElementPlan) -> Option<String> {
    element.attrs.iter().find_map(|attr| match attr {
        Attr::Semantics {
            key: zenui_style::vocabulary::AttrKey::Label,
            value: SemanticsValue::Text(read),
        } => read.clone().read_once().ok(),
        _ => None,
    })
}

fn has_kind(element: &ElementPlan, focus: bool) -> bool {
    element.attrs.iter().any(|attr| {
        matches!(
            (attr, focus),
            (Attr::Event(Event::Focus(_)), true) | (Attr::Event(Event::Blur(_)), false)
        )
    })
}

fn flow(element: &ElementPlan, property: Property) -> Option<StyleValue> {
    element
        .class_styles
        .iter()
        .find(|declaration| declaration.property() == property)
        .map(|declaration| declaration.value())
}

fn inline_length(element: &ElementPlan, property: Property) -> Option<Length> {
    element.inline_styles.iter().find_map(|style| {
        if style.property != property {
            return None;
        }
        match &style.slot {
            StyleSlot::Length(Read::Static(length)) => Some(*length),
            _ => None,
        }
    })
}

#[test]
fn the_container_is_a_named_scroll_view() {
    let element = element(ScrollViewOptions::default());
    assert_eq!(role(&element), Some(Role::ScrollView));
    assert_eq!(label(&element).as_deref(), Some("Scroller"));
    assert_eq!(
        flow(&element, Property::Position),
        Some(StyleValue::Position(zenui_style::Position::Relative))
    );
    assert_eq!(
        element.children.len(),
        1,
        "the content layer is the only child"
    );
    let PlanNode::Element(content) = &element.children[0] else {
        panic!("the content layer is an intrinsic element");
    };
    assert!(
        content.class_styles.iter().any(|declaration| {
            declaration.property() == Property::FlexShrink
                && declaration.value() == StyleValue::Shrink
        }),
        "the content layer keeps its declared extent"
    );
    assert!(
        matches!(content.children.as_slice(), [PlanNode::Children(_)]),
        "the children prop mounts inside the content layer"
    );
}

#[test]
fn the_default_options_make_a_focusable_vertical_viewport() {
    let element = element(ScrollViewOptions::default());
    assert!(
        has_kind(&element, true),
        "focus is wired for keyboard paging"
    );
    assert!(has_kind(&element, false), "blur is wired with focus");
    assert_eq!(
        flow(&element, Property::OverflowY),
        Some(StyleValue::Overflow(zenui_style::Overflow::Auto))
    );
}

#[test]
fn an_unfocusable_viewport_has_no_focus_handlers() {
    let element = element(ScrollViewOptions::default().focusable(false));
    assert!(!has_kind(&element, true));
    assert!(!has_kind(&element, false));
}

#[test]
fn horizontal_content_lays_out_as_a_row() {
    let element = element(ScrollViewOptions::default().axes(ScrollViewAxes::Horizontal));
    let PlanNode::Element(content) = &element.children[0] else {
        panic!("the content layer is an intrinsic element");
    };
    assert!(
        content.class_styles.iter().any(|declaration| {
            declaration.property() == Property::FlexDirection
                && declaration.value() == StyleValue::Row
        }),
        "horizontal content flows along the row axis"
    );
}

#[test]
fn size_options_become_inline_lengths() {
    let element = element(
        ScrollViewOptions::default()
            .height(Length::px(120.0))
            .max_height(Length::px(240.0))
            .width(Length::px(80.0))
            .max_width(Length::px(160.0)),
    );
    assert_eq!(
        inline_length(&element, Property::Height),
        Some(Length::px(120.0))
    );
    assert_eq!(
        inline_length(&element, Property::MaxHeight),
        Some(Length::px(240.0))
    );
    assert_eq!(
        inline_length(&element, Property::Width),
        Some(Length::px(80.0))
    );
    assert_eq!(
        inline_length(&element, Property::MaxWidth),
        Some(Length::px(160.0))
    );
}

#[test]
fn the_control_option_binds_the_container_reference() {
    let mut runtime = Runtime::new();
    let bound = std::rc::Rc::new(std::cell::Cell::new(false));
    let flag = std::rc::Rc::clone(&bound);
    runtime
        .mount(move || {
            let control = element_ref();
            flag.set(true);
            view! {
                root = ::zenui_runtime;
                <ScrollView
                    label="Scroller"
                    options={ScrollViewOptions::default().control(control)}
                >
                    <view />
                </ScrollView>
            }
        })
        .expect("mount");
    assert!(bound.get());
    let snapshot = runtime.presentation().expect("snapshot");
    let scroller = snapshot.find_label("Scroller").expect("scroller");
    assert_eq!(scroller.semantics().role(), Some(Role::ScrollView));
    assert!(scroller.semantics().focusable());
}

#[test]
fn an_empty_label_is_rejected_in_setup() {
    let mut runtime = Runtime::new();
    let result = runtime.mount(|| {
        view! {
            root = ::zenui_runtime;
            <ScrollView label="   " options={ScrollViewOptions::default()}>
                <view />
            </ScrollView>
        }
    });
    assert!(result.is_err(), "whitespace is not an accessible name");
}

#[test]
fn negative_sizes_are_rejected_in_setup() {
    let mut runtime = Runtime::new();
    let result = runtime.mount(|| {
        view! {
            root = ::zenui_runtime;
            <ScrollView
                label="Scroller"
                options={ScrollViewOptions::default().max_width(Length::px(-4.0))}
            >
                <view />
            </ScrollView>
        }
    });
    assert!(result.is_err());
}

#[test]
fn a_component_builder_requires_every_prop() {
    // 组件的 builder 没有隐式默认值：`options` 与 `children` 遗漏会在挂载期
    // 报缺失 prop，而不是静默使用另一套语义。
    let missing_options = ScrollView::builder().label("Scroller").mount();
    assert!(missing_options.is_err());

    let missing_children = ScrollView::builder()
        .label("Scroller")
        .options(ScrollViewOptions::default())
        .mount();
    assert!(missing_children.is_err());
}

#[test]
fn axis_and_scrollbar_options_do_not_leak_into_unrelated_declarations() {
    let element = element(
        ScrollViewOptions::default()
            .axes(ScrollViewAxes::Both)
            .scrollbar(ScrollViewScrollbar::Thin),
    );
    assert_eq!(
        flow(&element, Property::OverflowX),
        Some(StyleValue::Overflow(zenui_style::Overflow::Auto))
    );
    assert_eq!(
        flow(&element, Property::ScrollbarWidth),
        Some(StyleValue::Token(TokenId::ScrollbarWidth(
            ScrollbarWidthToken::Thin
        )))
    );
    // 声明顺序固定：同一属性的后声明不会覆盖前面的值。
    let duplicate = element
        .class_styles
        .iter()
        .filter(|entry| entry.property() == Property::ScrollbarWidth)
        .count();
    assert_eq!(duplicate, 1);
}
