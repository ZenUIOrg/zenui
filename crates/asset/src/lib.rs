//! ZenUI 零引擎资产词表（纯 `std`、`#![forbid(unsafe_code)]`、零 workspace 依赖）。
//!
//! 本 crate 位于工作区最底层（Rank 0），为宏、视图计划、呈现快照、运行时、渲染器与各原生宿主
//! 提供跨层共享的轻量值类型与版本化登记表：
//! - 矢量图标：[`IconGlyph`]（8 B `Copy`，`Option<IconGlyph> == 8 B`）、[`IconGlyphData`]（56 B）、
//!   [`IconFlags`]、Q8.8 字节码编解码器（[`icon_bytecode`]）、[`OwnedIconGlyph`]、
//!   [`ResolvedIconGlyph`] 与版本化 [`IconRegistry`]；
//! - 2D 图像：[`ImageHandle`]（16 B `Copy`）、[`ImageHandleFlags`]、[`ImageInfo`]、
//!   [`ImageFormat`]、[`ImageColorSpace`]、[`ImageAlphaMode`]、[`ImageAsset`]、
//!   [`ImageError`] 与版本化 [`ImageRegistry`]；
//! - 文本与断词资产：[`FontAsset`]（`Arc<[u8]>`）与 [`HyphenationProvider`]；
//! - 窗口与托盘图标：[`IconBitmap`]、[`WindowIcon`] 与 [`TrayIconAsset`]。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod font;
pub mod icon;
pub mod icon_bytecode;
pub mod image;
pub mod window_icon;

pub use font::{FontAsset, HyphenationProvider};
pub use icon::{
    ICON_DESIGN_SIZE, IconFlags, IconGlyph, IconGlyphData, IconRegistry, OwnedIconGlyph,
    Q256_SCALE, ResolvedIconGlyph, compute_icon_content_hash,
};
pub use icon_bytecode::{
    ByteCursor, DecodedIconOp, IconBytecodeEncoder, IconBytecodeError, IconCap, IconJoin,
    IconLayerPaint, MAX_MITER_LIMIT, MAX_MITER_LIMIT_Q256, OP_BEGIN_LAYER, OP_CLOSE, OP_CUBIC_TO,
    OP_END_LAYER, OP_HLINE_TO, OP_LINE_TO, OP_MOVE_TO, OP_QUAD_TO, OP_SET_FILL_RGBA,
    OP_SET_MITER_LIMIT, OP_SET_OPACITY, OP_SET_STROKE_RGBA, OP_SET_STROKE_STYLE,
    OP_SET_STROKE_WIDTH, OP_VLINE_TO, compute_bounds_q256, decode_q256_i16, decode_q256_u16,
    encode_q256_i16, encode_q256_u16,
};
pub use image::{
    ImageAlphaMode, ImageAsset, ImageColorSpace, ImageError, ImageFormat, ImageHandle,
    ImageHandleFlags, ImageInfo, ImageRegistry, MAX_IMAGE_DIMENSION,
};
pub use window_icon::{IconBitmap, TrayIconAsset, WindowIcon};
