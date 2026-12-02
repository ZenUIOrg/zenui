//! Windows WIC 图像解码：把常见容器解成平台中立的 [`ImageAsset`]。
//!
//! 解码在平台/资源边界完成：WIC 把任意受支持容器转换成 32bpp RGBA，然后由
//! [`ImageAsset`] 校验尺寸、颜色空间与 alpha 并规范化为 RGBA8、sRGB、预乘
//! alpha。渲染器只看到 [`ImageAsset`]，不接触 WIC 或 COM 类型。
//!
//! 图像尺寸上限是 [`MAX_IMAGE_DIMENSION`]：
//! 它同时是 vello 外部纹理绑定的 `u16` 尺寸。超过上限的文件在分配像素缓冲
//! 之前就返回显式错误。WIC 不做颜色管理：嵌入的非 sRGB ICC 描述不会转换，
//! 像素按 sRGB 解释；需要其它颜色空间的应用必须先自行转换再构造资产。

use std::error::Error;
use std::fmt;
use std::path::Path;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapDecoder,
    IWICBitmapFrameDecode, IWICFormatConverter, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};

use zenui_render::{
    ImageAlphaMode, ImageAsset, ImageError, ImageFormat, ImageInfo, MAX_IMAGE_DIMENSION,
};

/// 解码一份内存中的图像字节。
///
/// 容器与编码由 WIC 的已注册解码器决定；支持的像素格式统一转换为 RGBA8，
/// 不透明与带 alpha 的图像都能读取。空输入与无法识别的容器是显式错误。
///
/// # Errors
///
/// 空输入、WIC 解码失败、尺寸超过 [`MAX_IMAGE_DIMENSION`] 或像素违反
/// [`ImageInfo`] 的约定时返回 [`ImageDecodeError`]。
pub fn decode_image(bytes: &[u8]) -> Result<ImageAsset, ImageDecodeError> {
    if bytes.is_empty() {
        return Err(ImageDecodeError::Empty);
    }
    // WIC 的内存流长度是 `u32`；超过它的输入不是 UI 图像，显式拒绝而不是
    // 让绑定层截断长度。
    if bytes.len() > u32::MAX as usize {
        return Err(ImageDecodeError::Decode {
            message: String::from("the image input exceeds the 4 GiB WIC memory-stream limit"),
        });
    }
    let _apartment = ComApartment::enter()?;
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.map_err(
            |error| ImageDecodeError::Com {
                message: error.message(),
            },
        )?;
    let stream = unsafe { factory.CreateStream() }.map_err(com_error)?;
    // 安全：字节只在本次解码期间被 WIC 读取，stream 的生命周期覆盖 converter。
    unsafe { stream.InitializeFromMemory(bytes) }.map_err(decode_error)?;
    // 安全：stream 已初始化，vendor 留给 WIC 自动探测。
    let decoder: IWICBitmapDecoder = unsafe {
        factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
    }
    .map_err(decode_error)?;
    let frame: IWICBitmapFrameDecode = unsafe { decoder.GetFrame(0) }.map_err(decode_error)?;
    let converter: IWICFormatConverter =
        unsafe { factory.CreateFormatConverter() }.map_err(com_error)?;
    // 安全：源帧有效；输出固定为直通 RGBA8，alpha 由 ImageAsset 预乘并校验。
    unsafe {
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|error| ImageDecodeError::Unsupported {
        message: error.message(),
    })?;
    let format = unsafe { converter.GetPixelFormat() }.map_err(com_error)?;
    if format != GUID_WICPixelFormat32bppRGBA {
        return Err(ImageDecodeError::Unsupported {
            message: String::from("the decoder did not produce 32bpp RGBA pixels"),
        });
    }
    let (mut width, mut height) = (0_u32, 0_u32);
    // 安全：puiwidth/puiheight 指向本地整数。
    unsafe { converter.GetSize(&mut width, &mut height) }.map_err(decode_error)?;
    if width == 0 || height == 0 {
        return Err(ImageDecodeError::Image(ImageError::ZeroDimension {
            width,
            height,
        }));
    }
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(ImageDecodeError::Oversized { width, height });
    }
    let stride = width
        .checked_mul(4)
        .ok_or(ImageDecodeError::Oversized { width, height })?;
    let length = (stride as usize)
        .checked_mul(height as usize)
        .ok_or(ImageDecodeError::Oversized { width, height })?;
    let mut pixels = vec![0_u8; length];
    // 安全：缓冲区按 stride × height 分配；null 矩形表示整帧。
    unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut pixels) }.map_err(decode_error)?;
    let info = ImageInfo::new(width, height)
        .map_err(ImageDecodeError::Image)?
        .with_format(ImageFormat::Rgba8)
        .with_alpha(ImageAlphaMode::Straight);
    ImageAsset::from_pixels(info, pixels).map_err(ImageDecodeError::Image)
}

/// 读取文件并解码；文件读取与解码错误都保留可诊断的上下文。
///
/// # Errors
///
/// 文件不可读时返回 [`ImageDecodeError::Io`]；其余错误同 [`decode_image`]。
pub fn decode_image_file(path: impl AsRef<Path>) -> Result<ImageAsset, ImageDecodeError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|error| ImageDecodeError::Io {
        path: path.display().to_string(),
        message: error.to_string(),
    })?;
    decode_image(&bytes)
}

/// WIC 解码的显式失败。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageDecodeError {
    /// 输入没有字节。
    Empty,
    /// 文件读取失败。
    Io {
        /// 读取的路径。
        path: String,
        /// 底层错误描述。
        message: String,
    },
    /// WIC 工厂或解码器无法创建。
    Com {
        /// 底层错误描述。
        message: String,
    },
    /// 容器或编码无法解码。
    Decode {
        /// 底层错误描述。
        message: String,
    },
    /// 像素格式转换不受支持。
    Unsupported {
        /// 底层错误描述。
        message: String,
    },
    /// 尺寸超出 [`MAX_IMAGE_DIMENSION`]。
    Oversized {
        /// 解码出的宽度。
        width: u32,
        /// 解码出的高度。
        height: u32,
    },
    /// 像素不满足 [`ImageError`] 的约定。
    Image(ImageError),
}

impl fmt::Display for ImageDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the image input is empty"),
            Self::Io { path, message } => {
                write!(f, "reading image {path} failed: {message}")
            }
            Self::Com { message } => write!(f, "WIC initialization failed: {message}"),
            Self::Decode { message } => write!(f, "image decoding failed: {message}"),
            Self::Unsupported { message } => {
                write!(f, "image pixel format conversion failed: {message}")
            }
            Self::Oversized { width, height } => write!(
                f,
                "decoded image {width}x{height} exceeds the maximum {MAX_IMAGE_DIMENSION}"
            ),
            Self::Image(error) => write!(f, "decoded pixels are invalid: {error}"),
        }
    }
}

impl Error for ImageDecodeError {}

fn com_error(error: windows::core::Error) -> ImageDecodeError {
    ImageDecodeError::Com {
        message: error.message(),
    }
}

fn decode_error(error: windows::core::Error) -> ImageDecodeError {
    ImageDecodeError::Decode {
        message: error.message(),
    }
}

/// 一次解码的 COM 套间；只在线程尚未初始化 COM 时负责配对的 Uninitialize。
struct ComApartment {
    initialized: bool,
}

impl ComApartment {
    fn enter() -> Result<Self, ImageDecodeError> {
        // 安全：没有保留参数；单元测试线程可能已由别的路径初始化 COM。
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_ok() {
            return Ok(Self { initialized: true });
        }
        if result == RPC_E_CHANGED_MODE {
            // 线程已在别的套间里初始化：WIC 仍可在该套间使用，不配对的
            // CoUninitialize 会破坏调用方的 COM 生命周期，因此不初始化。
            return Ok(Self { initialized: false });
        }
        Err(ImageDecodeError::Com {
            message: result.message(),
        })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialized {
            // 安全：只与上面成功的 CoInitializeEx 配对。
            unsafe { CoUninitialize() };
        }
    }
}
