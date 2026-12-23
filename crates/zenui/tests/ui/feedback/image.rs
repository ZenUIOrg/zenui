//! `Image` 的内容来源、fit/对齐/圆角、尺寸、占位/失败与替代文本。

use zenui::prelude::*;
use zenui::style::cascade::{CascadeDirection, LengthPercentage, ObjectFitVal};
use zenui::style::{ImageAlignX, ImageAlignY, ObjectFit};
use zenui::ui::{Image, ImageOptions, ImageRadius, ImageSource};

use super::support::{height, radius_px, resolved, snapshot, width};

fn image_element(presenting: &PresentationSnapshot) -> &SnapshotElement {
    presenting
        .elements()
        .find(|element| element.tag() == "image")
        .expect("image leaf")
}

#[test]
fn a_named_image_publishes_one_leaf_with_alt_and_intrinsic_size() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Image source="logo" alt="Company logo" options={ImageOptions::default()} />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let image = image_element(&presenting);
    assert_eq!(
        image.attr("name").and_then(|attr| attr.as_text()),
        Some("logo")
    );
    assert_eq!(
        image.attr("alt").and_then(|attr| attr.as_text()),
        Some("Company logo"),
        "alt is the accessible name source and stays a data attribute"
    );
    assert_eq!(
        image.label(),
        None,
        "the component publishes alt, not label"
    );
    assert!(
        image.children().count() == 0,
        "image is a leaf with no children"
    );
    let r = resolved(image);
    assert_eq!(r.paint.object_fit, ObjectFitVal::Contain);
    assert_eq!(
        r.paint.object_position_val.x,
        LengthPercentage::Percent(zenui::style::cascade::FixedPercent::from_raw(500_000))
    );
    assert_eq!(
        r.paint.object_position_val.y,
        LengthPercentage::Percent(zenui::style::cascade::FixedPercent::from_raw(500_000))
    );
    assert_eq!(
        width(image),
        None,
        "without a declared size the leaf uses the intrinsic pixels"
    );
    assert_eq!(image.semantics().state(SnapshotState::Invalid), Some(false));
}

#[test]
fn fit_alignment_and_radius_map_to_the_typed_style_vocabulary() {
    let fits = [
        (ObjectFit::Contain, ObjectFitVal::Contain),
        (ObjectFit::Cover, ObjectFitVal::Cover),
        (ObjectFit::Fill, ObjectFitVal::Fill),
        (ObjectFit::None, ObjectFitVal::None),
        (ObjectFit::ScaleDown, ObjectFitVal::ScaleDown),
    ];
    let pct = |p: i32| {
        LengthPercentage::Percent(zenui::style::cascade::FixedPercent::from_raw(p * 10_000))
    };
    let aligns_x = [
        (ImageAlignX::Start, pct(0), pct(100)),
        (ImageAlignX::Center, pct(50), pct(50)),
        (ImageAlignX::End, pct(100), pct(0)),
        (ImageAlignX::Left, pct(0), pct(0)),
        (ImageAlignX::Right, pct(100), pct(100)),
    ];
    let aligns_y = [
        (ImageAlignY::Start, pct(0)),
        (ImageAlignY::Center, pct(50)),
        (ImageAlignY::End, pct(100)),
    ];
    let radii = [
        (ImageRadius::None, 0.0_f32),
        (ImageRadius::Small, 6.0),
        (ImageRadius::Medium, 8.0),
        (ImageRadius::Large, 10.0),
        (ImageRadius::Full, 9999.0),
    ];
    for (fit, expected_fit) in fits {
        for (align_x, expected_ltr_x, expected_rtl_x) in aligns_x {
            for (align_y, expected_y) in aligns_y {
                for (radius, expected_radius) in radii {
                    let mut runtime = Runtime::with_clock(FakeClock::new());
                    runtime
                        .mount(move || {
                            view! {
                                <Image
                                    source="logo"
                                    alt="Logo"
                                    options={ImageOptions::default()
                                        .fit(fit)
                                        .align_x(align_x)
                                        .align_y(align_y)
                                        .radius(radius)}
                                />
                            }
                        })
                        .expect("mount");
                    let presenting = snapshot(&runtime);
                    let image = image_element(&presenting);
                    let ltr = resolved(image);
                    let rtl = crate::cascade_probe::resolve_in_dir(image, CascadeDirection::Rtl);
                    assert_eq!(ltr.paint.object_fit, expected_fit);
                    assert_eq!(
                        ltr.paint.object_position_val.x, expected_ltr_x,
                        "LTR {fit:?}/{align_x:?}/{align_y:?}"
                    );
                    assert_eq!(
                        rtl.paint.object_position_val.x, expected_rtl_x,
                        "RTL {fit:?}/{align_x:?}/{align_y:?}"
                    );
                    assert_eq!(
                        ltr.paint.object_position_val.y, expected_y,
                        "{fit:?}/{align_x:?}/{align_y:?}"
                    );
                    if radius == ImageRadius::Full {
                        assert!(radius_px(image) >= 9999.0, "rounded-full is pill radius");
                    } else {
                        assert_eq!(radius_px(image), expected_radius, "{radius:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn declared_width_and_height_override_the_intrinsic_size() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Image
                    source="logo"
                    alt="Logo"
                    options={ImageOptions::default()
                        .width(px(96.0))
                        .height(px(64.0))}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let image = image_element(&presenting);
    assert_eq!(width(image), Some(px(96.0)));
    assert_eq!(height(image), Some(px(64.0)));
}

#[test]
fn decorative_images_publish_no_alt_and_reject_blank_alt_otherwise() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Image source="logo" alt="" options={ImageOptions::default().decorative()} />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let image = image_element(&presenting);
    assert_eq!(image.attr("alt"), None, "decorative images stay unnamed");
    assert_eq!(image.label(), None);
    assert_eq!(image.semantics().role(), None);

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Image source="logo" alt="Ignored" options={ImageOptions::default().decorative()} />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    assert_eq!(
        image_element(&presenting).attr("alt"),
        None,
        "decorative mode ignores alt rather than publishing it"
    );

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! { <Image source="logo" alt="  " options={ImageOptions::default()} /> }
        })
        .expect_err("a blank alt is not a name");
    assert!(matches!(error, MountError::Component("Image")), "{error:?}");
}

#[test]
fn a_decode_failure_marks_the_same_leaf_invalid_and_keeps_the_alt() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Image
                    source="logo"
                    alt="Company logo"
                    options={ImageOptions::default().failed(true)}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let image = image_element(&presenting);
    assert_eq!(
        image.semantics().state(SnapshotState::Invalid),
        Some(true),
        "the failed state reuses the leaf and its geometry"
    );
    assert_eq!(
        image.attr("alt").and_then(|attr| attr.as_text()),
        Some("Company logo"),
        "a loading or failed image keeps its accessible name"
    );
}

#[test]
fn an_empty_source_is_the_loading_placeholder_and_a_signal_fills_it() {
    /// 组件 setup 创建空的源 signal，用按钮在 turn 内填入名称。
    #[component]
    fn LiveImage() -> MountResult<MountPlan> {
        let source = signal(String::new());
        let load = source;
        view! {
            <view>
                <Image
                    source={source}
                    alt="Preview"
                    options={ImageOptions::default()
                        .width(px(40.0))
                        .height(px(40.0))}
                />
                <button aria:label="load" on:click={move || load.set(String::from("photo"))}>
                    "load"
                </button>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <LiveImage /> }).expect("mount");
    let presenting = snapshot(&runtime);
    let image = image_element(&presenting);
    assert_eq!(
        image.attr("name").and_then(|attr| attr.as_text()),
        Some(""),
        "an empty name is the scene's unloaded placeholder"
    );
    assert_eq!(
        width(image),
        Some(px(40.0)),
        "the declared box is reserved while loading"
    );
    runtime.click_label("load").expect("load the image");
    let presenting = snapshot(&runtime);
    let image = image_element(&presenting);
    assert_eq!(
        image.attr("name").and_then(|attr| attr.as_text()),
        Some("photo"),
        "the same leaf now resolves the registered content"
    );
    assert_eq!(width(image), Some(px(40.0)), "the box does not shift");
}

#[test]
fn a_dynamic_failed_flag_updates_the_invalid_state() {
    /// 组件 setup 创建失败 signal，按钮模拟一次解码失败。
    #[component]
    fn FailingImage() -> MountResult<MountPlan> {
        let failed = signal(false);
        let fail = failed;
        view! {
            <view>
                <Image
                    source="logo"
                    alt="Logo"
                    options={ImageOptions::default().failed(failed)}
                />
                <button aria:label="fail" on:click={move || fail.set(true)}>"fail"</button>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <FailingImage /> }).expect("mount");
    let presenting = snapshot(&runtime);
    assert_eq!(
        image_element(&presenting)
            .semantics()
            .state(SnapshotState::Invalid),
        Some(false)
    );
    runtime.click_label("fail").expect("mark the failure");
    let presenting = snapshot(&runtime);
    assert_eq!(
        image_element(&presenting)
            .semantics()
            .state(SnapshotState::Invalid),
        Some(true)
    );
}

#[test]
fn a_handle_source_publishes_the_copy_content_identity() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Image
                    source={ImageSource::handle(42)}
                    alt="Logo"
                    options={ImageOptions::default()}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let image = image_element(&presenting);
    assert_eq!(
        image.attr("handle").and_then(|attr| attr.as_text()),
        Some("42")
    );
    assert_eq!(
        image.attr("name"),
        None,
        "a handle source does not invent a registry name"
    );
}

#[test]
fn the_handle_attribute_is_a_registered_macro_data_key() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! { <image handle="42" alt="Decoded photo" class="w-8 h-8" /> }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let image = image_element(&presenting);
    assert_eq!(
        image.attr("handle").and_then(|attr| attr.as_text()),
        Some("42")
    );
    assert_eq!(
        image.attr("alt").and_then(|attr| attr.as_text()),
        Some("Decoded photo")
    );
}

#[test]
fn image_sources_accept_literals_and_reads() {
    let name = ImageSource::name("logo");
    assert!(matches!(name, ImageSource::Name(_)));
    let from_literal: ImageSource = "logo".into();
    assert!(matches!(from_literal, ImageSource::Name(_)));
    let read: Read<String> = Read::Static(String::from("logo"));
    let from_read: ImageSource = read.into();
    assert!(matches!(from_read, ImageSource::Name(_)));
    let from_once: ImageSource = once("logo").into();
    assert!(matches!(from_once, ImageSource::Name(_)));
    assert!(matches!(ImageSource::handle(7), ImageSource::Handle(7)));
}
