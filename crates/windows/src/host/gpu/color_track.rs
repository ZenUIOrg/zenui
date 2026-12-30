//! 每窗口双轨宽色域/HDR/EDR/PQ 色彩空间协商、动态显示器热切换与输出 Pass 呈现辅助。
//!
//! 严格落实 ADR-0097 与 ADR-0098：
//! - 默认 [`WindowColorTrack::LegacySrgb8`] 走零额外系统调用与 `CopyTextureRegion` 直拷呈现；
//! - [`WindowColorTrack::LinearExtendedFp16`] 按窗口所在显示器实时探测 `WindowsColorMode` 与
//!   `sdr_white_level_nits`（区分 `Sdr`、`WideColorGamutSdr` 与 `Hdr`），通过 `OutputPassPipeline`
//!   在单 Pass `LoadOp::Load` + 逐块 `R_cur` 剪裁下输出至 `LinearScRgb` / `PqBt2020` / `Bgra8Unorm`；
//! - 收到 `WM_DISPLAYCHANGE` 或 `WM_DPICHANGED` 时重新探测显示器色彩态并在变更时重建交换链，
//!   同时自动清空 `FLIP_SEQUENTIAL` 伤害环并作废 `PersistentTarget`。

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use zenui_dx12::{DisplayColorInfo, Dx12Device, probe_display_color_info_for_origin};
use zenui_gpu::{
    ColorSpace, CommandRecorder, Extent3d, GpuError, Origin3d, RectU32, RenderDevice,
    RenderSurface, SubpixelLayout, SurfaceAlphaMode, SurfaceConfig, TextureCopyOrigin,
    TextureFormat, TextureId, TextureViewId, WindowColorTrack,
};
use zenui_render::OutputPassParams;

use crate::host::gpu::request_repaint;
use crate::host::{Host, HostError, WindowHost};

#[cfg(test)]
thread_local! {
    static TEST_DISPLAY_COLOR_OVERRIDE: std::cell::Cell<Option<DisplayColorInfo>> =
        const { std::cell::Cell::new(None) };
}

/// 查询指定 `HWND` 所在显示器的高级色彩模式与 SDR 白点亮度。
pub(in crate::host) fn probe_window_display_color_info(hwnd: HWND) -> DisplayColorInfo {
    #[cfg(test)]
    if let Some(overridden) = TEST_DISPLAY_COLOR_OVERRIDE.with(std::cell::Cell::get) {
        return overridden;
    }
    // SAFETY: `hwnd` 为存活窗口句柄；`MONITOR_DEFAULTTONEAREST` 在无头/脱离桌面时返回有效或空句柄。
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return probe_display_color_info_for_origin(0, 0);
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` 精确匹配 `MONITORINFO` 结构尺寸。
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        probe_display_color_info_for_origin(info.rcMonitor.left, info.rcMonitor.top)
    } else {
        probe_display_color_info_for_origin(0, 0)
    }
}

/// 按窗口色彩轨、实时显示器色彩信息与设备色彩空间能力解析最终 [`SurfaceConfig`]。
pub(in crate::host) fn resolve_window_surface_config(
    device: &Dx12Device,
    hwnd: HWND,
    track: WindowColorTrack,
    width: u32,
    height: u32,
    alpha_mode: SurfaceAlphaMode,
) -> SurfaceConfig {
    let w = width.max(1);
    let h = height.max(1);
    if matches!(track, WindowColorTrack::LegacySrgb8) {
        return SurfaceConfig {
            alpha_mode,
            ..SurfaceConfig::legacy_srgb8(w, h)
        };
    }
    let info = probe_window_display_color_info(hwnd);
    let support = device.capabilities().color_space_support;
    SurfaceConfig::resolve_for_track(
        track,
        w,
        h,
        alpha_mode,
        info.color_mode,
        info.sdr_white_level_nits,
        1.0,
        SubpixelLayout::Unknown,
        3,
        support,
    )
}

/// 将 `PersistentTarget` 的有效区域（`dirty_rects` 或整帧）写入交换链后备缓冲：
/// - `LegacySrgb8` 恒等路径走零额外着色器开销的 `CopyTextureRegion`；
/// - `LinearExtendedFp16` / HDR / EDR / PQ 路径走单 Pass `LoadOp::Load` + 逐块 `R_cur` 输出 Pass。
#[allow(clippy::too_many_arguments)]
pub(in crate::host) fn transfer_persistent_to_swapchain<R: CommandRecorder>(
    renderer: &mut zenui_render::GpuRenderer,
    recorder: &mut R,
    persistent_tex: Option<TextureId>,
    persistent_view: Option<TextureViewId>,
    frame_tex: TextureId,
    frame_view: TextureViewId,
    surface_config: &SurfaceConfig,
    client_width: u32,
    client_height: u32,
    dirty_rects: Option<&[RectU32]>,
) {
    if surface_config.can_direct_copy_present() {
        let Some(src_tex) = persistent_tex else {
            return;
        };
        if let Some(rects) = dirty_rects {
            for rect in rects {
                recorder.copy_texture_region(
                    TextureCopyOrigin {
                        texture: src_tex,
                        mip_level: 0,
                        origin: Origin3d::d2(rect.x, rect.y),
                    },
                    TextureCopyOrigin {
                        texture: frame_tex,
                        mip_level: 0,
                        origin: Origin3d::d2(rect.x, rect.y),
                    },
                    Extent3d::d2(rect.width, rect.height),
                );
            }
        } else {
            recorder.copy_texture_region(
                TextureCopyOrigin {
                    texture: src_tex,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                TextureCopyOrigin {
                    texture: frame_tex,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                Extent3d::d2(client_width, client_height),
            );
        }
        return;
    }

    let Some(src_view) = persistent_view else {
        return;
    };
    let full_rect = [RectU32::new(0, 0, client_width, client_height)];
    let regions = dirty_rects.unwrap_or(&full_rect);
    let params = OutputPassParams::from_surface_config(surface_config);
    let is_opaque = surface_config.alpha_mode == SurfaceAlphaMode::Opaque;
    renderer.encode_output_pass(
        recorder,
        src_view,
        frame_view,
        surface_config.format,
        surface_config.width,
        surface_config.height,
        params,
        regions,
        is_opaque,
    );
}

/// 比较两份交换链配置是否在色彩轨/亮度相关字段上发生实质变化（决定是否需要重配交换链并重置伤害环）。
pub(in crate::host) fn color_track_config_changed(a: &SurfaceConfig, b: &SurfaceConfig) -> bool {
    a.format != b.format
        || a.color_space != b.color_space
        || a.windows_color_mode != b.windows_color_mode
        || (a.sdr_white_level_nits - b.sdr_white_level_nits).abs() > 0.25
}

impl Host {
    /// 当窗口迁移至不同显示器（`WM_DPICHANGED`）或系统切换 HDR/WCG-SDR/白点亮度（`WM_DISPLAYCHANGE`）时
    /// 重新协商指定窗口的交换链色彩配置；变化时重置 `FLIP_SEQUENTIAL` 伤害环并触发全帧重绘。
    pub(in crate::host) fn refresh_window_color_track(&mut self, hwnd: HWND) {
        if matches!(self.color_track, WindowColorTrack::LegacySrgb8) {
            return;
        }
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let result = self.with_window(key, |host, window| host.reconcile_window_color(window));
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 收到 `WM_DISPLAYCHANGE` 时对全部存活窗口执行色彩轨热重协商。
    pub(in crate::host) fn refresh_all_window_color_tracks(&mut self) {
        if matches!(self.color_track, WindowColorTrack::LegacySrgb8) {
            return;
        }
        let keys: Vec<&'static str> = self.windows.keys().copied().collect();
        for key in keys {
            let result = self.with_window(key, |host, window| host.reconcile_window_color(window));
            if let Err(error) = result {
                self.deferred_error.get_or_insert(error);
            }
        }
    }

    fn reconcile_window_color(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let cur = window.surface_config;
        let next = resolve_window_surface_config(
            &self.device,
            window.hwnd(),
            self.color_track,
            cur.width,
            cur.height,
            cur.alpha_mode,
        );
        if !color_track_config_changed(&cur, &next) {
            return Ok(());
        }
        window.staged_resize_frame = None;
        window.persistent_target.invalidate();
        window.last_presented_geom = None;
        window.surface_needs_present = true;
        window.paint_requested = true;
        let device = self.device.clone();
        if let Some(surface) = window.surface.as_mut() {
            let applied = match surface.configure(&device, next) {
                Ok(()) => next,
                Err(GpuError::DeviceLost { .. }) => {
                    self.surface_lost()?;
                    return Ok(());
                }
                Err(GpuError::UnsupportedFeature { .. })
                    if next.color_space == ColorSpace::PqBt2020 =>
                {
                    let fallback = SurfaceConfig {
                        format: TextureFormat::Rgba16Float,
                        color_space: ColorSpace::LinearScRgb,
                        ..next
                    };
                    if color_track_config_changed(&cur, &fallback) {
                        match surface.configure(&device, fallback) {
                            Ok(()) => {}
                            Err(GpuError::DeviceLost { .. }) => {
                                self.surface_lost()?;
                                return Ok(());
                            }
                            Err(error) => return Err(HostError::Surface(error.to_string())),
                        }
                    }
                    fallback
                }
                Err(error) => return Err(HostError::Surface(error.to_string())),
            };
            window.surface_config = applied;
            self.format = applied.working_target_format();
            if let Some(dcomp) = window.dcomp.as_ref() {
                dcomp.commit()?;
            }
        } else {
            window.surface_config = next;
            self.format = next.working_target_format();
        }
        request_repaint(window);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use zenui_gpu::{
        ColorSpace, ColorSpaceSupportFlags, OutputColorTransformMode, SubpixelLayout,
        SurfaceAlphaMode, SurfaceConfig, TextureFormat, WindowColorTrack, WindowsColorMode,
    };

    use super::color_track_config_changed;

    #[test]
    fn color_track_config_change_detects_mode_white_level_and_format_transitions() {
        let all = ColorSpaceSupportFlags::LEGACY_SRGB8
            | ColorSpaceSupportFlags::LINEAR_SC_RGB
            | ColorSpaceSupportFlags::PQ_BT2020;
        let wcg = SurfaceConfig::resolve_for_track(
            WindowColorTrack::LinearExtendedFp16 {
                prefer_pq_bt2020: false,
            },
            800,
            600,
            SurfaceAlphaMode::Opaque,
            WindowsColorMode::WideColorGamutSdr,
            240.0,
            1.0,
            SubpixelLayout::Unknown,
            3,
            all,
        );
        assert_eq!(wcg.working_target_format(), TextureFormat::Rgba16Float);
        assert_eq!(
            wcg.output_transform_mode(),
            OutputColorTransformMode::Identity
        );
        // WCG-SDR 下 `LinearScRgb` 与工作目标格式同为 `Rgba16Float` 且恒等输出，可直接零着色器拷贝呈现。
        assert!(wcg.can_direct_copy_present());

        let hdr = SurfaceConfig::resolve_for_track(
            WindowColorTrack::LinearExtendedFp16 {
                prefer_pq_bt2020: false,
            },
            800,
            600,
            SurfaceAlphaMode::Opaque,
            WindowsColorMode::Hdr,
            240.0,
            1.0,
            SubpixelLayout::Unknown,
            3,
            all,
        );
        assert_eq!(
            hdr.output_transform_mode(),
            OutputColorTransformMode::WindowsHdrScRgb
        );
        assert!(!hdr.can_direct_copy_present());
        assert!(color_track_config_changed(&wcg, &hdr));

        let hdr_brighter = SurfaceConfig {
            sdr_white_level_nits: 320.0,
            ..hdr
        };
        assert!(color_track_config_changed(&hdr, &hdr_brighter));

        let pq_transparent = SurfaceConfig::resolve_for_track(
            WindowColorTrack::LinearExtendedFp16 {
                prefer_pq_bt2020: true,
            },
            800,
            600,
            SurfaceAlphaMode::PreMultiplied,
            WindowsColorMode::Hdr,
            240.0,
            1.0,
            SubpixelLayout::Unknown,
            3,
            all,
        );
        assert_eq!(pq_transparent.format, TextureFormat::Rgba16Float);
        assert_eq!(pq_transparent.color_space, ColorSpace::LinearScRgb);

        let pq_opaque = SurfaceConfig::resolve_for_track(
            WindowColorTrack::LinearExtendedFp16 {
                prefer_pq_bt2020: true,
            },
            800,
            600,
            SurfaceAlphaMode::Opaque,
            WindowsColorMode::Hdr,
            240.0,
            1.0,
            SubpixelLayout::Unknown,
            3,
            all,
        );
        assert_eq!(pq_opaque.format, TextureFormat::Rgb10a2Unorm);
        assert_eq!(pq_opaque.color_space, ColorSpace::PqBt2020);
        assert_eq!(
            pq_opaque.working_target_format(),
            TextureFormat::Rgba16Float
        );
        assert_eq!(
            pq_opaque.output_transform_mode(),
            OutputColorTransformMode::WindowsPqBt2020
        );
    }

    fn f16_to_f32(bits: u16) -> f32 {
        let sign = ((bits >> 15) & 1) as u32;
        let exp = ((bits >> 10) & 0x1F) as i32;
        let mant = (bits & 0x03FF) as u32;
        let f_bits = if exp == 0 {
            if mant == 0 {
                sign << 31
            } else {
                let mut m = mant;
                let mut e = -14i32;
                while (m & 0x0400) == 0 {
                    m <<= 1;
                    e -= 1;
                }
                m &= 0x03FF;
                (sign << 31) | (((e + 127) as u32) << 23) | (m << 13)
            }
        } else if exp == 31 {
            (sign << 31) | (0xFF << 23) | (mant << 13)
        } else {
            (sign << 31) | (((exp - 15 + 127) as u32) << 23) | (mant << 13)
        };
        f32::from_bits(f_bits)
    }

    fn srgb_u8_to_linear(v: u8) -> f32 {
        let x = f32::from(v) / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }

    struct DisplayColorOverrideGuard(Option<zenui_dx12::DisplayColorInfo>);

    impl DisplayColorOverrideGuard {
        fn set(info: zenui_dx12::DisplayColorInfo) -> Self {
            let prev = super::TEST_DISPLAY_COLOR_OVERRIDE.with(|c| c.replace(Some(info)));
            Self(prev)
        }

        fn update(&self, info: zenui_dx12::DisplayColorInfo) {
            super::TEST_DISPLAY_COLOR_OVERRIDE.with(|c| c.set(Some(info)));
        }
    }

    impl Drop for DisplayColorOverrideGuard {
        fn drop(&mut self) {
            super::TEST_DISPLAY_COLOR_OVERRIDE.with(|c| c.set(self.0));
        }
    }

    fn readback_persistent_fp16_pixel(
        host: &crate::host::Host,
        key: &str,
        x: u32,
        y: u32,
    ) -> [f32; 4] {
        use zenui_gpu::{Extent3d, RenderDevice, TextureFormat};

        let win = host.windows.get(key).expect("window exists");
        assert!(win.persistent_target.is_valid(), "persistent target valid");
        assert_eq!(
            win.persistent_target.format(),
            Some(TextureFormat::Rgba16Float),
            "persistent target must be Rgba16Float on LinearExtendedFp16 track"
        );
        let tex = win
            .persistent_target
            .texture_id()
            .expect("persistent texture id");
        let w = win.surface_config.width;
        let h = win.surface_config.height;
        let rb = host
            .device
            .readback_texture(tex, Extent3d::d2(w, h), TextureFormat::Rgba16Float)
            .expect("readback persistent fp16 texture");
        let off = y as usize * rb.bytes_per_row as usize + x as usize * 8;
        let ch = |i: usize| {
            f16_to_f32(u16::from_le_bytes([
                rb.bytes[off + i * 2],
                rb.bytes[off + i * 2 + 1],
            ]))
        };
        [ch(0), ch(1), ch(2), ch(3)]
    }

    fn open_color_track_host(track: WindowColorTrack) -> crate::host::Host {
        use crate::host::{Host, HostConfig};
        use zenui_runtime::{Runtime, WindowSpec};

        let mut rt = Runtime::new();
        rt.declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .titled("FP16 Host Smoke")
                    .sized(240, 160),
                |_| {
                    zenui_macro::view! {
                        <view style="width: 240px; height: 160px; background-color: #204080" />
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare window");
        let cfg = HostConfig::hidden().with_color_track(track);
        Host::open(rt, cfg).expect("open fp16 host")
    }

    #[test]
    fn host_opens_renders_and_hot_switches_linear_extended_fp16_color_tracks() {
        use zenui_dx12::DisplayColorInfo;

        let guard = DisplayColorOverrideGuard::set(DisplayColorInfo {
            color_mode: WindowsColorMode::Sdr,
            sdr_white_level_nits: 80.0,
        });
        let mut host = open_color_track_host(WindowColorTrack::LinearExtendedFp16 {
            prefer_pq_bt2020: false,
        });
        assert_eq!(
            host.windows["main"].surface_config.color_space,
            ColorSpace::LinearScRgb
        );
        assert_eq!(
            host.windows["main"].surface_config.output_transform_mode(),
            OutputColorTransformMode::Identity
        );
        assert!(
            host.windows["main"]
                .surface_config
                .can_direct_copy_present(),
            "SDR LinearScRgb uses Identity transform and direct-copy present (no /80 scaling)"
        );
        host.render().expect("render SDR LinearScRgb frame");
        let px_sdr = readback_persistent_fp16_pixel(&host, "main", 120, 80);
        let exp = [
            srgb_u8_to_linear(0x20),
            srgb_u8_to_linear(0x40),
            srgb_u8_to_linear(0x80),
            1.0,
        ];
        for i in 0..4 {
            assert!(
                (px_sdr[i] - exp[i]).abs() <= 0.01,
                "FP16 persistent target channel {i} mismatch under SDR: got {}, expected {}",
                px_sdr[i],
                exp[i]
            );
        }
        // 热切至 HDR 240 nits：触发交换链重配、`PersistentTarget` 失效与 WindowsHdrScRgb OutputPass。
        let gen_before_hdr = host.windows["main"].persistent_target.generation();
        guard.update(DisplayColorInfo {
            color_mode: WindowsColorMode::Hdr,
            sdr_white_level_nits: 240.0,
        });
        host.refresh_all_window_color_tracks();
        assert!(
            host.deferred_error.is_none(),
            "SDR -> HDR hot-switch must not fail: {:?}",
            host.deferred_error
        );
        {
            let win = &host.windows["main"];
            assert_eq!(win.surface_config.format, TextureFormat::Rgba16Float);
            assert_eq!(win.surface_config.color_space, ColorSpace::LinearScRgb);
            assert_eq!(win.surface_config.windows_color_mode, WindowsColorMode::Hdr);
            assert_eq!(
                win.surface_config.output_transform_mode(),
                OutputColorTransformMode::WindowsHdrScRgb
            );
            assert!(!win.surface_config.can_direct_copy_present());
            assert!(
                win.persistent_target.generation() > gen_before_hdr
                    && !win.persistent_target.is_valid(),
                "display color mode switch must invalidate PersistentTarget"
            );
        }
        host.render()
            .expect("render HDR 240 nits frame via OutputPass");
        let px_hdr = readback_persistent_fp16_pixel(&host, "main", 120, 80);
        for i in 0..4 {
            assert!(
                (px_hdr[i] - exp[i]).abs() <= 0.01,
                "FP16 persistent target channel {i} mismatch under HDR: got {}, expected {}",
                px_hdr[i],
                exp[i]
            );
        }
        // 热切至 WCG-SDR（ACM）：输出恒等，可直拷呈现。
        let gen_before_wcg = host.windows["main"].persistent_target.generation();
        guard.update(DisplayColorInfo {
            color_mode: WindowsColorMode::WideColorGamutSdr,
            sdr_white_level_nits: 240.0,
        });
        host.refresh_all_window_color_tracks();
        assert!(host.deferred_error.is_none());
        {
            let win = &host.windows["main"];
            assert_eq!(
                win.surface_config.windows_color_mode,
                WindowsColorMode::WideColorGamutSdr
            );
            assert_eq!(
                win.surface_config.output_transform_mode(),
                OutputColorTransformMode::Identity
            );
            assert!(win.surface_config.can_direct_copy_present());
            assert!(win.persistent_target.generation() > gen_before_wcg);
        }
        host.render().expect("render WCG-SDR frame via direct copy");
        let px_wcg = readback_persistent_fp16_pixel(&host, "main", 120, 80);
        for i in 0..4 {
            assert!((px_wcg[i] - exp[i]).abs() <= 0.01);
        }
    }

    #[test]
    fn host_prefer_pq_bt2020_negotiates_or_falls_back_cleanly_to_linear_sc_rgb() {
        use zenui_dx12::DisplayColorInfo;

        let guard = DisplayColorOverrideGuard::set(DisplayColorInfo {
            color_mode: WindowsColorMode::Hdr,
            sdr_white_level_nits: 240.0,
        });
        let mut host = open_color_track_host(WindowColorTrack::LinearExtendedFp16 {
            prefer_pq_bt2020: true,
        });
        {
            let cfg = host.windows["main"].surface_config;
            assert_eq!(cfg.working_target_format(), TextureFormat::Rgba16Float);
            assert!(!cfg.can_direct_copy_present());
            assert!(
                (cfg.color_space == ColorSpace::PqBt2020
                    && cfg.format == TextureFormat::Rgb10a2Unorm)
                    || (cfg.color_space == ColorSpace::LinearScRgb
                        && cfg.format == TextureFormat::Rgba16Float),
                "unexpected negotiated PQ/fallback config: {cfg:?}"
            );
        }
        host.render().expect("render PQ or LinearScRgb HDR frame");
        let px = readback_persistent_fp16_pixel(&host, "main", 120, 80);
        assert!(px[2] > px[1] && px[1] > px[0] && (px[3] - 1.0).abs() <= 0.01);

        // 也验证从 SDR 热切到 HDR 时 `prefer_pq_bt2020` 走协商/自动回退而不产生 `deferred_error`。
        guard.update(DisplayColorInfo {
            color_mode: WindowsColorMode::Sdr,
            sdr_white_level_nits: 80.0,
        });
        host.refresh_all_window_color_tracks();
        assert!(host.deferred_error.is_none());
        guard.update(DisplayColorInfo {
            color_mode: WindowsColorMode::Hdr,
            sdr_white_level_nits: 240.0,
        });
        host.refresh_all_window_color_tracks();
        assert!(
            host.deferred_error.is_none(),
            "SDR -> HDR PQ hot-switch must fall back cleanly without error: {:?}",
            host.deferred_error
        );
        host.render()
            .expect("render after SDR -> HDR PQ/fallback hot-switch");
    }
}
