//! 确定性图像 gallery 探针：五种 fit 与方向对齐按 LTR/RTL 布局并打印放置。
//!
//! Run with `cargo run -p zenui-render --example image_gallery --locked`.
//! 输出用于检查 `image` 叶节点的内容盒、fit/对齐与圆角裁剪输入；它不打开
//! 窗口，也不做像素断言。

use zenui::prelude::*;
use zenui_render::{
    ImageAlphaMode, ImageAsset, ImageInfo, ImageRegistry, InteractionPaths, Scene, SceneEnv,
    Viewport,
};

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-2">
            <image name="photo" class="w-20 h-10 object-contain" alt="Contain" />
            <image name="photo" class="w-20 h-10 object-cover" alt="Cover" />
            <image name="photo" class="w-20 h-10 object-fill" alt="Fill" />
            <image name="photo" class="w-20 h-10 object-none" alt="None" />
            <image name="photo" class="w-20 h-10 object-scale-down" alt="Scale down" />
            <image name="photo" class="w-20 h-10 object-contain ltr:object-left rtl:object-right" alt="Start" />
            <image name="photo" class="w-20 h-10 object-contain ltr:object-right rtl:object-left" alt="End" />
            <image name="photo" class="w-10 h-10 object-fill rounded-full" alt="Avatar" />
            <image class="w-10 h-10" alt="Placeholder" />
        </view>
    }
}

fn photo() -> ImageAsset {
    // 4×2 的横向渐变：左红右蓝，用来观察 cover/none 的裁剪方向。
    let mut pixels = Vec::with_capacity(4 * 2 * 4);
    for _ in 0..2 {
        for x in 0..4 {
            let blue = if x < 2 { 0 } else { 255 };
            pixels.extend_from_slice(&[255 - blue, 0, blue, 255]);
        }
    }
    let info = ImageInfo::new(4, 2)
        .expect("valid dimensions")
        .with_alpha(ImageAlphaMode::Premultiplied);
    ImageAsset::from_pixels(info, pixels).expect("valid pixels")
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| gallery(None))
        .expect("mount the image gallery");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(240.0, 520.0, 1.0).expect("viewport");
    let images = ImageRegistry::new().with("photo", photo());
    let labels = [
        "contain",
        "cover",
        "fill",
        "none",
        "scale-down",
        "contain start",
        "contain end",
        "avatar",
        "placeholder",
    ];
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default()
                .with_direction(direction)
                .with_images(images.clone()),
            &InteractionPaths::default(),
        )
        .expect("image scene");
        println!("direction={direction:?}");
        for (index, element) in scene
            .elements()
            .iter()
            .filter(|element| element.tag() == "image")
            .enumerate()
        {
            let image = element.image().expect("image placement");
            let content = image.content_rect();
            let rect = image.rect();
            println!(
                "  {}: content={}x{} dest=({}, {}) {}x{} fit={:?} align=({:?}, {:?}) placeholder={}",
                labels.get(index).copied().unwrap_or("extra"),
                content.width,
                content.height,
                rect.x - content.x,
                rect.y - content.y,
                rect.width,
                rect.height,
                image.fit(),
                image.align_x(),
                image.align_y(),
                image.is_placeholder(),
            );
        }
    }
}
