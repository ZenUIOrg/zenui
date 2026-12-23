//! `ScrollView` 挂载计划的单元测试：轴、滚动条、焦点与尺寸选项（单引擎 Cascade 验证）。

#![allow(unused_braces)]

use zenui_macro::view;
use zenui_runtime::{MountPlan, Read, Runtime, element_ref};
use zenui_style::Length;
use zenui_style::cascade::{
    Compose, ComputedStyle, Environment, Facts, FixedFactor, FixedPx, FlexDirectionVal, Inherited,
    LengthPercentage, NodeFacts, OverflowVal, PositionVal, Resolve, ResolveInput,
    ScrollbarWidthVal, SizeValue, ThemeGeneration,
};
use zenui_style::vocabulary::Role;
use zenui_view::{
    Attr, Children, CssStyleValue, ElementPlan, Event, PlanNode, SemanticsValue, text_static,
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

fn resolve_plan(element: &ElementPlan) -> ComputedStyle {
    let compose = element.compose.as_deref().cloned().unwrap_or_default();
    let set = Compose::run(compose).expect("compose");
    let facts = set.with_parts(|parts| {
        let mut f = NodeFacts::new(element.tag);
        for sheet in parts
            .base()
            .iter()
            .chain(parts.components())
            .chain(parts.utilities())
        {
            for &tok in sheet.sheet().tokens().unwrap_or(&[]) {
                f = f.with_class(tok);
            }
        }
        f
    });
    let facts = Facts::standalone(facts);
    let env = Environment::new();
    let inherited = Inherited::root(&env);
    Resolve::run_with_written(ResolveInput::new(
        set,
        &facts,
        &inherited,
        &env,
        ThemeGeneration::INITIAL,
    ))
    .expect("resolve")
    .style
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

fn inline_length(element: &ElementPlan, property: &str) -> Option<Length> {
    element.css_styles.as_deref()?.iter().find_map(|style| {
        if style.property != property {
            return None;
        }
        match &style.value {
            CssStyleValue::Length(Read::Static(length)) => Some(*length),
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
        resolve_plan(&element).layout.position,
        PositionVal::Relative
    );
    assert_eq!(
        element.children.len(),
        1,
        "the content layer is the only child"
    );
    let PlanNode::Element(content) = &element.children[0] else {
        panic!("the content layer is an intrinsic element");
    };
    assert_eq!(
        resolve_plan(content).layout.flex_shrink,
        FixedFactor::ZERO,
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
    assert_eq!(resolve_plan(&element).layout.overflow_y, OverflowVal::Auto);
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
    assert_eq!(
        resolve_plan(content).layout.flex_direction,
        FlexDirectionVal::Row,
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
    assert_eq!(inline_length(&element, "height"), Some(Length::px(120.0)));
    assert_eq!(
        inline_length(&element, "max-height"),
        Some(Length::px(240.0))
    );
    assert_eq!(inline_length(&element, "width"), Some(Length::px(80.0)));
    assert_eq!(
        inline_length(&element, "max-width"),
        Some(Length::px(160.0))
    );

    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            mount_scroll_view(
                "Scroller".into(),
                ScrollViewOptions::default()
                    .height(Length::px(120.0))
                    .width(Length::px(80.0)),
                children(),
            )
        })
        .expect("mount");
    let snap = runtime.presentation().expect("snapshot");
    let scroller = snap.find_label("Scroller").expect("scroller");
    let computed = crate::test_seam::resolve_snapshot_element(scroller);
    assert_eq!(
        computed.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(120)))
    );
    assert_eq!(
        computed.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(80)))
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
    let computed = resolve_plan(&element);
    assert_eq!(computed.layout.overflow_x, OverflowVal::Auto);
    assert_eq!(computed.layout.overflow_y, OverflowVal::Auto);
    assert_eq!(computed.props.scrollbar_width, ScrollbarWidthVal::Thin);
}
