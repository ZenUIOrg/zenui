//! 离屏回归与可见 gallery 共用的确定性资产。
//!
//! 文本只使用随 crate 分发的 Tuffy 字体，系统回退保持关闭：不同机器上的
//! 字体集合不会改变字形、字宽或换行。图像由固定像素缓冲生成，不读取文件、
//! 网络或系统资源。高对比度颜色是一份固定样例；真实宿主采样系统颜色，
//! gallery 用它让离屏结果可复现。

use zenui::style::theme::HighContrastColors;
use zenui_render::{
    FontAsset, ImageAlphaMode, ImageAsset, ImageColorSpace, ImageFormat, ImageInfo, ImageRegistry,
    TextAssets,
};

/// 随 gallery 分发的字体家族名。
pub const FONT_FAMILY: &str = "Tuffy";

/// Tuffy 字体字节；公有领域，来源见同目录 `Tuffy-LICENSE.txt`。
pub const FONT_BYTES: &[u8] = include_bytes!("../assets/Tuffy.ttf");

/// 离屏高对比度单元使用的固定系统颜色样例。
///
/// 取值是常见 Windows 高对比度“黑底黄亮”配色；宿主在真实运行中采样系统值，
/// 这里固定一份以避免机器差异进入黄金文件。
pub const HIGH_CONTRAST: HighContrastColors = HighContrastColors {
    window: [0, 0, 0, 255],
    window_text: [255, 255, 255, 255],
    button_face: [0, 0, 0, 255],
    button_highlight: [30, 30, 30, 255],
    button_shadow: [60, 60, 60, 255],
    gray_text: [160, 160, 160, 255],
    highlight: [255, 255, 0, 255],
    highlight_text: [0, 0, 0, 255],
    window_frame: [255, 255, 255, 255],
};

/// 构造只含 Tuffy、没有系统回退的文本资产。
pub fn text_assets() -> TextAssets {
    TextAssets::new(FONT_FAMILY).with_font(FontAsset::new(FONT_BYTES))
}

/// gallery 页面引用的图像登记表。
///
/// `checker` 是 8×8 的 RGBA 棋盘，用来覆盖图像的 fit、对齐与裁剪；像素固定，
/// 内容身份不依赖解码器或文件系统。
pub fn gallery_images() -> ImageRegistry {
    ImageRegistry::new().with("checker", checker())
}

/// 生成棋盘图像；两个灰度按 2 像素方格交替，四周有 1 像素深色边框。
fn checker() -> ImageAsset {
    const SIZE: u32 = 8;
    let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let edge = x == 0 || y == 0 || x == SIZE - 1 || y == SIZE - 1;
            let dark = ((x / 2) + (y / 2)) % 2 == 0;
            let value = if edge {
                32
            } else if dark {
                64
            } else {
                208
            };
            pixels.extend_from_slice(&[value, value, value, 255]);
        }
    }
    let info = ImageInfo::new(SIZE, SIZE)
        .expect("the built-in checker size is valid")
        .with_format(ImageFormat::Rgba8)
        .with_color_space(ImageColorSpace::Srgb)
        .with_alpha(ImageAlphaMode::Straight);
    ImageAsset::from_pixels(info, pixels).expect("the built-in checker pixels are valid")
}
