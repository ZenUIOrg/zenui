use zenui_style::{Direction, ImageAlignX, ImageAlignY, ObjectFit};

use super::*;

fn premultiplied(width: u32, height: u32, pixels: Vec<u8>) -> ImageAsset {
    let info = ImageInfo::new(width, height)
        .expect("valid dimensions")
        .with_alpha(ImageAlphaMode::Premultiplied);
    ImageAsset::from_pixels(info, pixels).expect("valid premultiplied pixels")
}

fn rgba_asset(pixels: [u8; 4]) -> ImageAsset {
    premultiplied(1, 1, pixels.to_vec())
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::new(x, y, width, height)
}

fn placed(image: &ImageAsset, content: Rect, fit: ObjectFit) -> Rect {
    place(
        image.width(),
        image.height(),
        content,
        fit,
        ImageAlignX::Center,
        ImageAlignY::Center,
        Direction::Ltr,
    )
}

#[test]
fn zero_and_oversized_dimensions_are_explicit_errors() {
    assert_eq!(
        ImageInfo::new(0, 10),
        Err(ImageError::ZeroDimension {
            width: 0,
            height: 10
        })
    );
    assert_eq!(
        ImageInfo::new(10, 0),
        Err(ImageError::ZeroDimension {
            width: 10,
            height: 0
        })
    );
    assert_eq!(
        ImageInfo::new(MAX_IMAGE_DIMENSION + 1, 1),
        Err(ImageError::Oversized {
            width: MAX_IMAGE_DIMENSION + 1,
            height: 1
        })
    );
    assert_eq!(
        ImageInfo::new(MAX_IMAGE_DIMENSION, MAX_IMAGE_DIMENSION)
            .expect("the largest legal image")
            .width(),
        MAX_IMAGE_DIMENSION
    );
}

#[test]
fn formats_without_alpha_and_foreign_color_spaces_are_rejected() {
    let rgb = ImageInfo::new(2, 2)
        .expect("valid dimensions")
        .with_format(ImageFormat::Rgb8);
    assert_eq!(
        ImageAsset::from_pixels(rgb, vec![0; 12]),
        Err(ImageError::UnsupportedFormat {
            format: ImageFormat::Rgb8
        })
    );
    let p3 = ImageInfo::new(1, 1)
        .expect("valid dimensions")
        .with_color_space(ImageColorSpace::DisplayP3);
    assert_eq!(
        ImageAsset::from_pixels(p3, vec![0, 0, 0, 0]),
        Err(ImageError::UnsupportedColorSpace {
            color_space: ImageColorSpace::DisplayP3
        })
    );
    let linear = ImageInfo::new(1, 1)
        .expect("valid dimensions")
        .with_color_space(ImageColorSpace::LinearSrgb);
    assert_eq!(
        ImageAsset::from_pixels(linear, vec![0, 0, 0, 0]),
        Err(ImageError::UnsupportedColorSpace {
            color_space: ImageColorSpace::LinearSrgb
        })
    );
}

#[test]
fn the_pixel_buffer_must_match_the_declared_size() {
    let info = ImageInfo::new(2, 2).expect("valid dimensions");
    assert_eq!(
        ImageAsset::from_pixels(info, vec![0; 15]),
        Err(ImageError::PixelBufferSize {
            expected: 16,
            actual: 15
        })
    );
}

#[test]
fn straight_alpha_is_premultiplied_and_channels_are_swizzled() {
    let info = ImageInfo::new(1, 1)
        .expect("valid dimensions")
        .with_format(ImageFormat::Bgra8);
    let asset = ImageAsset::from_pixels(info, vec![30, 20, 10, 128]).expect("convert");
    // BGRA (10, 20, 30) -> RGBA (10, 20, 30)，预乘 128/255。
    assert_eq!(asset.pixels(), &[5, 10, 15, 128]);
    assert_eq!(asset.handle().format(), ImageFormat::Rgba8);
    assert_eq!(asset.handle().alpha(), ImageAlphaMode::Premultiplied);
    assert_eq!(asset.handle().color_space(), ImageColorSpace::Srgb);
    assert!(asset.has_transparency());
}

#[test]
fn premultiplied_pixels_are_validated() {
    let info = ImageInfo::new(1, 1)
        .expect("valid dimensions")
        .with_alpha(ImageAlphaMode::Premultiplied);
    assert_eq!(
        ImageAsset::from_pixels(info, vec![10, 20, 30, 20]),
        Err(ImageError::InvalidPremultipliedAlpha { pixel: 0 })
    );
    let asset = ImageAsset::from_pixels(info, vec![10, 20, 30, 30]).expect("valid premultiplied");
    assert_eq!(asset.pixels(), &[10, 20, 30, 30]);
    assert!(!premultiplied(2, 1, vec![0, 0, 0, 255, 9, 9, 9, 255]).has_transparency());
}

#[test]
fn asset_identity_is_stable_across_clones_and_registry_replacement_is_visible() {
    let first = rgba_asset([255, 0, 0, 255]);
    let clone = first.clone();
    assert_eq!(first, clone);
    assert_eq!(first.handle().id(), clone.handle().id());
    let second = rgba_asset([0, 255, 0, 255]);
    assert_ne!(first.handle().id(), second.handle().id());

    let mut registry = ImageRegistry::new().with("logo", first.clone());
    assert_eq!(registry.get("logo"), Some(&first));
    assert_eq!(registry.len(), 1);
    registry.register("logo", second.clone());
    assert_eq!(registry.get("logo"), Some(&second), "same name is replaced");
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.names().collect::<Vec<_>>(), ["logo"]);
    assert!(registry.get("missing").is_none());
}

#[test]
fn fit_modes_place_content_box_exactly() {
    let image = premultiplied(4, 2, vec![0; 32]);
    let content = rect(10.0, 20.0, 100.0, 50.0);
    assert_eq!(
        placed(&image, content, ObjectFit::Contain),
        rect(10.0, 20.0, 100.0, 50.0),
        "a 2:1 image in a 2:1 box fills it"
    );
    let tall = premultiplied(1, 1, vec![0, 0, 0, 255]);
    assert_eq!(
        placed(&tall, content, ObjectFit::Contain),
        rect(35.0, 20.0, 50.0, 50.0),
        "contain centers the shorter axis"
    );
    assert_eq!(
        placed(&tall, content, ObjectFit::Fill),
        content,
        "fill stretches to the content box"
    );
    assert_eq!(
        placed(&tall, content, ObjectFit::Cover),
        rect(10.0, -5.0, 100.0, 100.0),
        "cover overflows the shorter axis"
    );
    assert_eq!(
        placed(&tall, content, ObjectFit::None),
        rect(59.5, 44.5, 1.0, 1.0),
        "none keeps natural size"
    );
    let large = premultiplied(1000, 500, vec![0; 2_000_000]);
    assert_eq!(
        placed(&large, content, ObjectFit::ScaleDown),
        rect(10.0, 20.0, 100.0, 50.0),
        "scale-down shrinks to contain but never enlarges"
    );
    assert_eq!(
        placed(&tall, content, ObjectFit::ScaleDown),
        rect(59.5, 44.5, 1.0, 1.0),
        "scale-down keeps small images at natural size"
    );
}

#[test]
fn alignment_is_logical_for_start_end_and_physical_for_left_right() {
    let content = rect(10.0, 20.0, 100.0, 40.0);
    let at = |align_x, align_y, direction| {
        place(
            2,
            2,
            content,
            ObjectFit::Contain,
            align_x,
            align_y,
            direction,
        )
    };
    assert_eq!(
        at(ImageAlignX::Center, ImageAlignY::Center, Direction::Ltr),
        rect(40.0, 20.0, 40.0, 40.0)
    );
    assert_eq!(
        at(ImageAlignX::Start, ImageAlignY::Start, Direction::Ltr),
        rect(10.0, 20.0, 40.0, 40.0)
    );
    assert_eq!(
        at(ImageAlignX::End, ImageAlignY::End, Direction::Ltr),
        rect(70.0, 20.0, 40.0, 40.0)
    );
    assert_eq!(
        at(ImageAlignX::Start, ImageAlignY::Center, Direction::Rtl),
        rect(70.0, 20.0, 40.0, 40.0),
        "start follows the inline direction"
    );
    assert_eq!(
        at(ImageAlignX::End, ImageAlignY::Center, Direction::Rtl),
        rect(10.0, 20.0, 40.0, 40.0)
    );
    assert_eq!(
        at(ImageAlignX::Left, ImageAlignY::Center, Direction::Rtl),
        rect(10.0, 20.0, 40.0, 40.0),
        "left stays physical in RTL"
    );
    assert_eq!(
        at(ImageAlignX::Right, ImageAlignY::Center, Direction::Ltr),
        rect(70.0, 20.0, 40.0, 40.0)
    );
}

#[test]
fn resolved_images_distinguish_ready_and_placeholder_sizes() {
    let asset = premultiplied(64, 32, vec![0; 64 * 32 * 4]);
    let ready = ResolvedImage::ready(asset.clone());
    let placeholder = ResolvedImage::placeholder(Some(asset));
    assert_eq!(ready.size(), Some((64, 32)));
    assert_eq!(placeholder.size(), Some((64, 32)));
    assert!(ResolvedImage::placeholder(None).size().is_none());
    let content = rect(0.0, 0.0, 100.0, 100.0);
    let element = ImageElement::new(
        &ready,
        content,
        ObjectFit::Contain,
        ImageAlignX::Center,
        ImageAlignY::Center,
        Direction::Ltr,
    );
    assert!(!element.is_placeholder());
    assert_eq!(element.rect(), rect(0.0, 25.0, 100.0, 50.0));
    let element = ImageElement::new(
        &ResolvedImage::placeholder(None),
        content,
        ObjectFit::Cover,
        ImageAlignX::Right,
        ImageAlignY::End,
        Direction::Ltr,
    );
    assert!(element.is_placeholder());
    assert_eq!(element.rect(), content, "placeholders fill the content box");
}

#[test]
fn handle_lookup_tracks_content_identity_and_replaced_entries() {
    let first = rgba_asset([255, 0, 0, 255]);
    let second = rgba_asset([0, 255, 0, 255]);
    let mut registry = ImageRegistry::new().with("logo", first.clone());
    assert_eq!(
        registry.get_by_handle_id(first.handle().id()),
        Some(&first),
        "an app that only holds the Copy handle can find its pixels"
    );
    assert_eq!(registry.get_by_handle_id(0), None);
    registry.register("logo", second.clone());
    assert_eq!(
        registry.get_by_handle_id(first.handle().id()),
        None,
        "a replaced entry no longer answers to the old content identity"
    );
    assert_eq!(
        registry.get_by_handle_id(second.handle().id()),
        Some(&second)
    );
}
