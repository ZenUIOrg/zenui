//! CoreAnimation `CAMetalLayer` 原生呈现表面与 RAII 帧句柄（`#[cfg(target_os = "macos")]`）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use dispatch2::DispatchData;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedLinearSRGB, kCGColorSpaceSRGB};
use objc2_foundation::{NSString, NSURL};
use objc2_metal::{
    MTLBinaryArchive, MTLBinaryArchiveDescriptor, MTLCompileOptions, MTLDevice, MTLDrawable,
    MTLLanguageVersion, MTLLibrary,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use zenui_gpu::{
    AcquireOutcome, ColorSpace, Extent3d, GpuError, PresentParams, PsoCacheKey, PsoCachePolicy,
    RenderDevice, RenderSurface, ShaderSourcePayload, SurfaceConfig, TextureId, TextureViewId,
};

use crate::abi::{validate_metallib_container, validate_msl_source};
use crate::archive::{decode_archive_file, persist_archive_atomic, should_use_disk_archive};
use crate::color::{CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB, resolve_metal_layer_color_config};
use crate::native::MetalDevice;
use crate::native_conv::to_mtl_pixel_format;
use crate::present_state::MetalSurfacePresentTracker;

static NEXT_ARCHIVE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) fn compile_metal_library(
    device: &ProtocolObject<dyn MTLDevice>,
    source: ShaderSourcePayload<'_>,
) -> Result<Retained<ProtocolObject<dyn MTLLibrary>>, GpuError> {
    match source {
        ShaderSourcePayload::Msl(src) => compile_msl_str(device, src),
        ShaderSourcePayload::Metallib(bytes) => {
            validate_metallib_container(bytes)?;
            let data = DispatchData::from_bytes(bytes);
            device
                .newLibraryWithData_error(&data)
                .map_err(|e| GpuError::ShaderBundleInvalid {
                    message: format!("Metal newLibraryWithData failed: {e}"),
                })
        }
        ShaderSourcePayload::Aot(aot) => {
            let Some(msl) = aot.msl else {
                return Err(GpuError::ShaderBundleInvalid {
                    message: format!("AOT shader `{}` missing MSL payload", aot.name),
                });
            };
            compile_msl_str(device, msl)
        }
        _ => Err(GpuError::ShaderBundleInvalid {
            message: String::from("Metal backend requires MSL, Metallib, or Aot payload"),
        }),
    }
}

fn compile_msl_str(
    device: &ProtocolObject<dyn MTLDevice>,
    src: &str,
) -> Result<Retained<ProtocolObject<dyn MTLLibrary>>, GpuError> {
    validate_msl_source(src)?;
    let opts = MTLCompileOptions::new();
    opts.setLanguageVersion(MTLLanguageVersion::Version2_3);
    let ns = NSString::from_str(src);
    device
        .newLibraryWithSource_options_error(&ns, Some(&opts))
        .map_err(|e| GpuError::ShaderBundleInvalid {
            message: format!("Metal MSL compilation failed: {e}"),
        })
}

pub(crate) fn load_or_create_binary_archive(
    device: &ProtocolObject<dyn MTLDevice>,
    archive_path: Option<&PathBuf>,
    policy: PsoCachePolicy,
    is_fallback: bool,
    key: &PsoCacheKey,
) -> (
    Option<Retained<ProtocolObject<dyn MTLBinaryArchive>>>,
    Option<PathBuf>,
) {
    let Some(path) = archive_path else {
        return (None, None);
    };
    if !should_use_disk_archive(policy, is_fallback) {
        return (None, None);
    }
    let loaded = if let Ok(raw_file) = std::fs::read(path)
        && let Ok((_, payload)) = decode_archive_file(&raw_file, key)
        && !payload.is_empty()
    {
        let seq = NEXT_ARCHIVE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("mtlarchive.load.{}.{seq}", std::process::id()));
        let arch = if std::fs::write(&tmp, payload).is_ok()
            && let Some(tmp_str) = tmp.to_str()
        {
            let desc = MTLBinaryArchiveDescriptor::new();
            let url = NSURL::fileURLWithPath(&NSString::from_str(tmp_str));
            desc.setUrl(Some(&url));
            device.newBinaryArchiveWithDescriptor_error(&desc).ok()
        } else {
            None
        };
        let _ = std::fs::remove_file(&tmp);
        arch
    } else {
        None
    };
    let arch = loaded.or_else(|| {
        let desc = MTLBinaryArchiveDescriptor::new();
        device.newBinaryArchiveWithDescriptor_error(&desc).ok()
    });
    (arch, Some(path.clone()))
}

pub(crate) fn persist_binary_archive(
    arch: &ProtocolObject<dyn MTLBinaryArchive>,
    path: &Path,
    key: &PsoCacheKey,
) {
    let seq = NEXT_ARCHIVE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("mtlarchive.tmp.{}.{seq}", std::process::id()));
    if let Some(parent) = tmp.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Some(tmp_str) = tmp.to_str() {
        let url = NSURL::fileURLWithPath(&NSString::from_str(tmp_str));
        if arch.serializeToURL_error(&url).is_ok()
            && let Ok(raw) = std::fs::read(&tmp)
        {
            let _ = persist_archive_atomic(path, key, &raw);
        }
    }
    let _ = std::fs::remove_file(&tmp);
}

/// 单帧获取到的 CoreAnimation `CAMetalDrawable` 句柄。
///
/// 未经 [`MetalSurface::present`] 消费而被提前丢弃时自动归还设备句柄表中的帧纹理与视图，杜绝泄漏。
pub struct MetalFrameHandle {
    device: MetalDevice,
    drawable: Retained<ProtocolObject<dyn CAMetalDrawable>>,
    texture_id: TextureId,
    view_id: TextureViewId,
    consumed: bool,
}

impl Drop for MetalFrameHandle {
    fn drop(&mut self) {
        if !self.consumed {
            self.device.destroy_texture_view(self.view_id);
            self.device.destroy_texture(self.texture_id);
        }
    }
}

/// 绑定至 `CAMetalLayer` 的原生 macOS 呈现表面。
pub struct MetalSurface {
    device: MetalDevice,
    layer: Retained<CAMetalLayer>,
    config: SurfaceConfig,
    tracker: MetalSurfacePresentTracker,
}

impl MetalSurface {
    /// 接管已创建的 `CAMetalLayer` 并按 [`SurfaceConfig`] 配置色彩空间与 EDR 属性。
    pub fn from_layer(
        device: &MetalDevice,
        layer: Retained<CAMetalLayer>,
        config: SurfaceConfig,
    ) -> Result<Self, GpuError> {
        let mut surface = Self {
            device: device.clone(),
            layer,
            config,
            tracker: MetalSurfacePresentTracker::new(config.width, config.height, 3),
        };
        surface.configure(device, config)?;
        Ok(surface)
    }
}

impl RenderSurface<MetalDevice> for MetalSurface {
    type Frame = MetalFrameHandle;

    fn config(&self) -> &SurfaceConfig {
        &self.config
    }

    fn configure(&mut self, device: &MetalDevice, config: SurfaceConfig) -> Result<(), GpuError> {
        self.device = device.clone();
        let resolved = resolve_metal_layer_color_config(&config);
        self.layer.setDevice(Some(device.raw_device()));
        self.layer
            .setPixelFormat(to_mtl_pixel_format(resolved.format));
        self.layer.setDrawableSize(CGSize {
            width: f64::from(config.width.max(1)),
            height: f64::from(config.height.max(1)),
        });
        self.layer
            .setWantsExtendedDynamicRangeContent(resolved.wants_edr);
        // SAFETY: CoreGraphics 全局色彩空间名常量为静态只读符号，创建后立即交由 `CAMetalLayer` 持有。
        let cg_name = unsafe {
            if resolved.cg_color_space_name == CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB {
                kCGColorSpaceExtendedLinearSRGB
            } else {
                kCGColorSpaceSRGB
            }
        };
        if let Some(cs) = CGColorSpace::with_name(Some(cg_name)) {
            self.layer.setColorspace(Some(&cs));
        }
        self.config = config;
        self.tracker
            .reset_on_reconfigure(config.width, config.height);
        Ok(())
    }

    fn acquire_next_frame(&mut self) -> AcquireOutcome<Self::Frame> {
        let Some(drawable) = self.layer.nextDrawable() else {
            return AcquireOutcome::Timeout;
        };
        let tex = drawable.texture();
        let resolved = resolve_metal_layer_color_config(&self.config);
        let (texture_id, view_id) = self.device.register_surface_frame_texture(
            tex,
            Extent3d::d2(self.config.width.max(1), self.config.height.max(1)),
            resolved.format,
        );
        AcquireOutcome::Ok(MetalFrameHandle {
            device: self.device.clone(),
            drawable,
            texture_id,
            view_id,
            consumed: false,
        })
    }

    fn frame_handles(&self, frame: &Self::Frame) -> (TextureId, TextureViewId) {
        (frame.texture_id, frame.view_id)
    }

    fn present(
        &mut self,
        mut frame: Self::Frame,
        _params: PresentParams<'_>,
    ) -> Result<(), GpuError> {
        let cb = self.device.raw_queue().commandBuffer();
        frame.consumed = true;
        let Some(cb) = cb else {
            self.device.destroy_texture_view(frame.view_id);
            self.device.destroy_texture(frame.texture_id);
            return Err(GpuError::Validation {
                message: String::from("Metal present commandBuffer nil"),
            });
        };
        let base_drawable: &ProtocolObject<dyn MTLDrawable> =
            ProtocolObject::from_ref(&*frame.drawable);
        cb.presentDrawable(base_drawable);
        cb.commit();
        self.device.destroy_texture_view(frame.view_id);
        self.device.destroy_texture(frame.texture_id);
        self.tracker.commit_presented(true);
        Ok(())
    }

    fn supports_color_space(&self, color_space: ColorSpace) -> bool {
        matches!(color_space, ColorSpace::LegacySrgb8 | ColorSpace::LinearEdr)
    }
}
