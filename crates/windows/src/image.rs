//! Windows WIC 图像解码：把常见容器单遍直解为平台中立的预乘 [`ImageAsset`]。
//!
//! 解码在平台/资源边界完成：WIC 直接把任意受支持容器转换为 `32bppPRGBA`（预乘 RGBA8），
//! [`ImageAsset`] 仅执行单遍只读 alpha 扫描与不变量校验，避免二次分配与二次预乘。
//! 渲染器只看到 [`ImageAsset`]，不接触 WIC 或 COM 类型。
//!
//! 图像尺寸上限是 [`MAX_IMAGE_DIMENSION`]：超过上限的文件在分配像素缓冲前即返回显式错误。
//! WIC 不做颜色管理：嵌入的非 sRGB ICC 描述不会转换，像素按 sRGB 解释；需要其它颜色空间的
//! 应用必须先自行转换再构造资产。
//!
//! 线程与 COM 生命周期契约：无状态入口 [`decode_image`] / [`decode_image_file`] 每次调用
//! 独立进入并退出内部 STA 套间守卫（`ComApartment`），绝不缓存线程局部 `IWICImagingFactory`（避免析构时序错位
//! 或跨套间 UB）；批量解码请在同一线程显式持有 `!Send + !Sync` 的 RAII [`WicImageDecoder`]。

use std::error::Error;
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;
use std::rc::Rc;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPRGBA, IWICBitmapDecoder,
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

/// 显式作用域、非线程安全（`!Send + !Sync`）的 Windows WIC 批量图像解码器。
///
/// 在单线程内复用同一个 `IWICImagingFactory` 避免逐图 `CoCreateInstance` 开销；
/// `factory` 字段严格声明在 `_apartment` 之前，确保 Rust 析构时先释放全部 COM 接口引用，
/// 再调用配对的 `CoUninitialize()`，杜绝线程局部缓存带来的退出期 COM UB。
pub struct WicImageDecoder {
    // 字段声明顺序是安全不变量：`factory` 必须严格先于 `_apartment` 析构。
    factory: IWICImagingFactory,
    _apartment: ComApartment,
    _not_send_sync: PhantomData<Rc<()>>,
}

impl WicImageDecoder {
    /// 在当前线程进入 COM 套间并创建 WIC 工厂实例。
    ///
    /// # Errors
    ///
    /// COM 套间初始化或 `CLSID_WICImagingFactory` 创建失败时返回 [`ImageDecodeError::Com`]。
    pub fn new() -> Result<Self, ImageDecodeError> {
        let apartment = ComApartment::enter()?;
        // SAFETY: 当前线程已处于有效 COM 套间，按标准进程内服务器方式创建 `IWICImagingFactory`。
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .map_err(com_error)?;
        Ok(Self {
            factory,
            _apartment: apartment,
            _not_send_sync: PhantomData,
        })
    }

    /// 复用当前 WIC 工厂把内存中的图像字节单遍解码为预乘 RGBA8 [`ImageAsset`]。
    ///
    /// # Errors
    ///
    /// 空输入、WIC 解码失败、尺寸超过 [`MAX_IMAGE_DIMENSION`] 或像素违反
    /// [`ImageInfo`] 约定时返回 [`ImageDecodeError`]。
    pub fn decode(&self, bytes: &[u8]) -> Result<ImageAsset, ImageDecodeError> {
        decode_with_factory(&self.factory, bytes)
    }

    /// 读取磁盘文件并复用当前 WIC 工厂解码。
    ///
    /// # Errors
    ///
    /// 文件不可读时返回 [`ImageDecodeError::Io`]；其余错误同 [`Self::decode`]。
    pub fn decode_file(&self, path: impl AsRef<Path>) -> Result<ImageAsset, ImageDecodeError> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|error| ImageDecodeError::Io {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        self.decode(&bytes)
    }
}

fn decode_with_factory(
    factory: &IWICImagingFactory,
    bytes: &[u8],
) -> Result<ImageAsset, ImageDecodeError> {
    if bytes.is_empty() {
        return Err(ImageDecodeError::Empty);
    }
    // WIC 的内存流长度是 `u32`；超过它的输入不是 UI 图像，显式拒绝而不是截断长度。
    if bytes.len() > u32::MAX as usize {
        return Err(ImageDecodeError::Decode {
            message: String::from("the image input exceeds the 4 GiB WIC memory-stream limit"),
        });
    }
    // SAFETY: `factory` 在活跃 COM 套间内有效，创建内存流由 RAII COM 指针管理释放。
    let stream = unsafe { factory.CreateStream() }.map_err(com_error)?;
    // SAFETY: `bytes` 在本次同步解码期间全程存活，且 `stream` 生命周期覆盖 `decoder`/`frame`/`converter`。
    unsafe { stream.InitializeFromMemory(bytes) }.map_err(decode_error)?;
    // SAFETY: `stream` 已初始化，vendor 留空由 WIC 按容器头自动探测。
    let decoder: IWICBitmapDecoder = unsafe {
        factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
    }
    .map_err(decode_error)?;
    // SAFETY: `decoder` 有效，读取第 0 帧解码器接口。
    let frame: IWICBitmapFrameDecode = unsafe { decoder.GetFrame(0) }.map_err(decode_error)?;
    // SAFETY: 创建格式转换器直接输出预乘 `32bppPRGBA`，省去 CPU 二次预乘遍历。
    let converter: IWICFormatConverter =
        unsafe { factory.CreateFormatConverter() }.map_err(com_error)?;
    // SAFETY: 源帧有效；输出固定为预乘 RGBA8（`GUID_WICPixelFormat32bppPRGBA`）。
    unsafe {
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|error| ImageDecodeError::Unsupported {
        message: error.message(),
    })?;
    // SAFETY: `converter` 已初始化，核对实际输出像素格式严格等于 `32bppPRGBA`。
    let format = unsafe { converter.GetPixelFormat() }.map_err(com_error)?;
    if format != GUID_WICPixelFormat32bppPRGBA {
        return Err(ImageDecodeError::Unsupported {
            message: String::from("the decoder did not produce 32bpp PRGBA pixels"),
        });
    }
    let (mut width, mut height) = (0_u32, 0_u32);
    // SAFETY: `width` 与 `height` 指向当前栈上的可写局部整数。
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
    // SAFETY: 缓冲区按 `stride × height` 精确分配；null 矩形表示拷贝整帧像素。
    unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut pixels) }.map_err(decode_error)?;
    let info = ImageInfo::new(width, height)
        .map_err(ImageDecodeError::Image)?
        .with_format(ImageFormat::Rgba8)
        .with_alpha(ImageAlphaMode::Premultiplied);
    ImageAsset::from_pixels(info, pixels).map_err(ImageDecodeError::Image)
}

/// 解码一份内存中的图像字节（无状态入口，单次调用独立进出 COM 套间，零 TLS COM 缓存）。
///
/// 容器与编码由 WIC 的已注册解码器决定；支持的像素格式单遍转换为预乘 RGBA8（`32bppPRGBA`），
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
    if bytes.len() > u32::MAX as usize {
        return Err(ImageDecodeError::Decode {
            message: String::from("the image input exceeds the 4 GiB WIC memory-stream limit"),
        });
    }
    let decoder = WicImageDecoder::new()?;
    decoder.decode(bytes)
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
            // SAFETY: 只与上面成功的 `CoInitializeEx` 配对，且由 `WicImageDecoder` 字段顺序保证所有 COM 对象已先释放。
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_bmp(rgb: [u8; 3]) -> Vec<u8> {
        // 1×1 24bpp BI_RGB BMP（54B 头 + 4B 对齐像素行）
        let mut out = vec![0u8; 58];
        out[0..2].copy_from_slice(b"BM");
        out[2..6].copy_from_slice(&(58u32).to_le_bytes());
        out[10..14].copy_from_slice(&(54u32).to_le_bytes());
        out[14..18].copy_from_slice(&(40u32).to_le_bytes());
        out[18..22].copy_from_slice(&(1i32).to_le_bytes());
        out[22..26].copy_from_slice(&(1i32).to_le_bytes());
        out[26..28].copy_from_slice(&(1u16).to_le_bytes());
        out[28..30].copy_from_slice(&(24u16).to_le_bytes());
        out[34..38].copy_from_slice(&(4u32).to_le_bytes());
        out[54] = rgb[2];
        out[55] = rgb[1];
        out[56] = rgb[0];
        out
    }

    #[test]
    fn wic_image_decoder_reuses_factory_and_matches_stateless_decode() {
        let bmp_a = tiny_bmp([200, 100, 50]);
        let bmp_b = tiny_bmp([10, 20, 30]);
        let decoder = WicImageDecoder::new().expect("create WicImageDecoder");
        let a1 = decoder.decode(&bmp_a).expect("decode a");
        let b1 = decoder.decode(&bmp_b).expect("decode b");
        assert_eq!(a1.pixels(), &[200, 100, 50, 255]);
        assert_eq!(b1.pixels(), &[10, 20, 30, 255]);
        assert!(!a1.has_transparency());
        assert_eq!(decoder.decode(&[]), Err(ImageDecodeError::Empty));
        drop(decoder);

        let a2 = decode_image(&bmp_a).expect("stateless decode a");
        assert_eq!(a1.pixels(), a2.pixels());
    }
}
