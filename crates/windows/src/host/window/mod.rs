//! 窗口生命周期、消息循环与原生 HWND 同步。
//!
//! 负责窗口创建、显示/隐藏/关闭转换、消息派发与窗口目录同步。运行时拥有
//! close epoch（ADR-0007）：窗口过程、托盘恢复与排队请求都交回运行时结算，
//! epoch 解除后由这里重驱动被挂起的交付。共享类型与 GPU/输入/无障碍实现仍在
//! 父模块。

use super::*;
use zenui_gpu::RenderDevice;

use crate::host::clipboard::NativeClipboard;
use crate::host::gpu::{
    CompositorOffloadHost, DCompWindowState, DeviceLossSignal, LossPhase, SurfaceInitError,
    create_window_surfaces, install_loss_callback, resolve_window_surface_config,
    schedule_motion_frame, spawn_dx12_device_init, sync_backdrop_surface, target_config,
};
use crate::host::ime::{focused_caret_blinkable, focused_composition};
use crate::host::input::host_key;
use crate::host::menu_tray::context_menu::NativeContextMenuPresenter;
use crate::host::menu_tray::{build_window_menu, complete_window_menu};
use crate::host::preferences::{
    NativeSystemPreferencesProvider, note_preference_change, sample_system_preferences,
    system_caret_blink_ms, system_caret_width_px, system_direction, system_double_click_settings,
    system_wheel_lines,
};
use crate::host::scroll::WheelScroll;

pub(in crate::host) mod caret;
mod class;
mod proc;
mod visibility;

#[cfg(test)]
pub(super) use caret::blinked;
pub(in crate::host) use caret::{CARET_BLINK_MS, DEADLINE_TIMER, MOTION_TIMER};
pub(in crate::host) use class::host_window_ex_style;
use class::{module_handle, register_class};
#[cfg(test)]
pub(super) use proc::{DeferredVBlankGuard, take_def_wndproc_messages, try_coalesce_message};
use proc::{pump_loop, run_loop};
pub(in crate::host) use visibility::trace_startup;

impl Host {
    /// 从一个已声明窗口目录的 Runtime 创建宿主；primary 未打开时由宿主首次显示。
    ///
    /// 每个存活窗口创建一个 HWND 与 DX12 surface；device、queue 与 renderer
    /// 在窗口之间共享。优先硬件适配器，失败时回退 WARP。
    ///
    /// `StayResident` 会话必须同时声明托盘，否则返回
    /// [`HostError::Session`] 的 [`SessionError::TrayRequired`]；托盘命令缺少
    /// 应用级处理器时返回 [`HostError::Tray`]。
    pub fn open(mut runtime: Runtime, config: HostConfig) -> Result<Self, HostError> {
        visibility::trace_startup("open:start");
        // 安全：进程级 DPI 设置；重复设置失败时保持已有策略。
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        // 鼠标、笔与触控统一走 WM_POINTER；失败的环境保留鼠标消息回退路径。
        // 安全：只设置进程级指针转换选项，不引用窗口句柄。
        let _ = unsafe { EnableMouseInPointer(true) };
        let primary = runtime
            .primary_key()
            .ok_or_else(|| HostError::Window(String::from("the window catalog is not declared")))?;
        if runtime.session_policy() == SessionPolicy::StayResident && runtime.tray().is_none() {
            return Err(HostError::Session(SessionError::TrayRequired));
        }
        if let Some(id) = runtime.missing_tray_handler() {
            return Err(HostError::Tray(format!(
                "tray command {id} has no application-level handler"
            )));
        }
        runtime
            .set_appearance(config.appearance)
            .map_err(HostError::Runtime)?;
        // 宿主接管前的挂载与声明不属于任何宿主 turn；先排空并保留，避免
        // 它们被错误地关联到 primary 或稍后的窗口 turn。
        let startup_diagnostics = runtime.take_diagnostics();
        // 可见宿主在启动时采样真实偏好；隐藏宿主只接受注入值，避免测试
        // 依赖或改动运行机器的辅助功能设置。
        let system_preferences = config.system_preferences.unwrap_or_else(|| {
            if config.visible {
                sample_system_preferences()
            } else {
                SystemPreferences::default()
            }
        });
        // 方向是窗口/应用环境：可见宿主按用户 UI 语言给出系统默认；隐藏宿主
        // 不读取真实系统，保持确定性的 LTR，除非调用方显式注入。
        let direction = config.direction.unwrap_or_else(|| {
            if config.visible {
                system_direction()
            } else {
                Direction::Ltr
            }
        });
        // 资产在创建任何原生窗口与 GPU 设备之前注册并校验；坏资产快速返回类型化启动错误，
        // 不白白触发后台 DX12 初始化。
        let text_assets = config.text_assets;
        let validated_asset_cache = match &text_assets {
            Some(assets) => Some(
                SceneCache::with_text_assets_and_provider(
                    assets.clone(),
                    fonts::windows_system_font_provider(),
                )
                .map_err(HostError::TextAssets)?,
            ),
            None => None,
        };
        visibility::trace_startup("open:text_assets_validated");
        // 在资产校验通过后立刻于独立 MTA 线程启动 DX12 适配器与管线库初始化，
        // 使主线程的应用挂载、原生窗口创建、默认场景缓存、主题、光标与合成器时钟探测全程与其并发重叠。
        let dx12_init = spawn_dx12_device_init();
        // primary 由宿主实现首次打开；已打开时只聚焦。
        runtime.show(primary).map_err(HostError::Open)?;
        // primary 的首次挂载属于它自己的 turn。
        let primary_diagnostics = runtime.take_diagnostics();
        let hinstance = module_handle()?;
        register_class(hinstance)?;
        let infos = runtime.windows();
        let primary_info = infos
            .iter()
            .find(|info| info.spec.key() == primary)
            .cloned()
            .ok_or_else(|| {
                HostError::Window(String::from("the primary window is not live after show"))
            })?;

        let menu = build_window_menu(&runtime, primary_info.window)?;
        let (window, menu) = NativeWindow::new(&primary_info.spec, hinstance, menu)?;
        let menu = complete_window_menu(menu)?;
        let hwnd = window.hwnd;
        // 闪烁定时器按需在聚焦可编辑输入时启动，无聚焦输入时零定时唤醒。
        let blink_timer = None;
        visibility::trace_startup("open:native_window");

        // 将默认场景缓存（延迟注册表缺席扫描）、主题、光标与合成器时钟探测放在 DX12 汇合前，最大化并发重叠。
        let primary_scene_cache = validated_asset_cache.unwrap_or_else(|| {
            SceneCache::with_windows_font_support_lazy_absent(
                visibility::verified_absent_mono_prefixes,
                fonts::windows_system_font_provider(),
            )
        });
        let theme_light = zenui_style::theme::Theme::light();
        let theme_dark = zenui_style::theme::Theme::dark();
        let cursors = CursorResources::load();
        let clock_mode = CompositorClock::probe_mode();
        visibility::trace_startup("open:theme_init");

        let device = dx12_init.join()?;
        visibility::trace_startup("open:request_backend");
        let adapter_is_warp = device.adapter_info().fallback;
        // 回调在配置与渲染器创建之前安装：staging 期间的丢失也必须进入信号，
        // 而不是在第一次取纹理时被当成 API misuse。
        let loss = Arc::new(DeviceLossSignal::new());
        install_loss_callback(&device, &loss, 1);
        let (init_w, init_h) = client_size(hwnd)?;
        let dcomp = DCompWindowState::new(hwnd, init_w, init_h)?;
        visibility::trace_startup("open:dcomp_init");
        let prefer_flip_sequential = config.visible && !adapter_is_warp;
        let initial_surface_cfg = resolve_window_surface_config(
            &device,
            hwnd,
            config.color_track,
            init_w,
            init_h,
            SurfaceAlphaMode::Opaque,
        );
        let (backdrop_surface, backdrop_config, surface, surface_config) =
            create_window_surfaces(&device, &dcomp, initial_surface_cfg, prefer_flip_sequential)
                .map_err(SurfaceInitError::into_host_error)?;
        visibility::trace_startup("open:swapchain_created");
        let format = surface_config.working_target_format();
        let target = target_config(format, surface_config.width, surface_config.height)?;
        let renderer = GpuRenderer::from_backend_device(device.clone(), target);
        visibility::trace_startup("open:surfaces_configured");

        // worker 只向当前存在的一个 HWND 投递一条合并后的消息；runtime 访问留在
        // UI 线程，关闭标志阻止宿主析构后的迟到投递。
        let wake = Arc::new(WakeState::new());
        // 宿主的第一个窗口已经创建；先给出投递目标，setup 期间完成的 worker
        // 也不会因为 target 为空而丢掉唯一一次唤醒。
        wake.set_target(Some(hwnd));
        {
            let wake = Arc::clone(&wake);
            runtime.set_wake_callback(move || {
                if wake.is_closed() || !wake.claim() {
                    return;
                }
                let Some(target) = wake.target() else {
                    wake.observed();
                    return;
                };
                // 安全：PostMessageW 是线程安全的；关闭标志尽量阻止窗口销毁后
                // 的新投递，竞态下已销毁窗口的句柄值只让调用返回错误，不会解引用。
                if unsafe { PostMessageW(Some(target), host_message::WAKE, WPARAM(0), LPARAM(0)) }
                    .is_err()
                {
                    // 投递失败说明窗口已不能接收唤醒；释放合并标志，
                    // 避免之后的唤醒被永久吞掉。
                    wake.observed();
                }
            });
        }
        {
            // 调度修订号变化只唤醒宿主重新核对唯一截止计划；它与 worker
            // 就绪唤醒分开，不消费 `WakeState` 的合并标志。
            let wake = Arc::clone(&wake);
            runtime.set_schedule_wake_callback(move || {
                if wake.is_closed() {
                    return;
                }
                let Some(target) = wake.target() else {
                    return;
                };
                // 安全：PostMessageW 线程安全；目标由宿主维护，销毁后的
                // 句柄值只会让投递返回错误。
                let _ = unsafe {
                    PostMessageW(Some(target), host_message::SCHEDULE, WPARAM(0), LPARAM(0))
                };
            });
        }

        // 可见宿主按实时 DPI 与系统设置初始化双击容差、闪烁周期与光标宽度；
        // 隐藏宿主保持调用方注入或确定性默认值（ADR-0022），避免宿主机配置污染测试与无头行为。
        let (caret_blink_ms, caret_width_px) = if config.visible {
            runtime.set_pointer_settings(system_double_click_settings(hwnd));
            (system_caret_blink_ms(), system_caret_width_px())
        } else {
            (Some(CARET_BLINK_MS), 1)
        };
        let mut host = Self {
            runtime,
            windows: BTreeMap::new(),
            renderer,
            renderer_target: target,
            adapter_is_warp,
            last_warp_frame_fence: 0,
            clock_mode,
            device,
            theme_light,
            theme_dark,
            text_assets,
            format,
            color_track: config.color_track,
            hinstance,
            wake,
            deadline_target: None,
            deadline_revision: 0,
            deadline_force_sync: false,
            hwnds: BTreeMap::new(),
            revision: 0,
            show_windows: config.visible,
            system_preferences,
            caret_blink_ms,
            caret_width_px,
            direction,
            icons: Arc::new(config.icons),
            images: Arc::new(config.images),
            cursors,
            preferences_provider: Box::new(NativeSystemPreferencesProvider),
            #[cfg(test)]
            settings_sample: None,
            dispatching: None,
            in_message_batch: false,
            vblank: VBlankPacer::new(),
            scroll_requests_pending: false,
            recovering: false,
            loss,
            loss_phase: LossPhase::Clear,
            device_generation: 1,
            next_device_generation: 1,
            loss_epoch: 0,
            presented_since_rebuild: false,
            recovery_attempts: 0,
            attempt_adapter: None,
            latched_loss: None,
            #[cfg(test)]
            forced_surface_statuses: std::collections::VecDeque::new(),
            #[cfg(test)]
            forced_present_outcomes: std::collections::VecDeque::new(),
            #[cfg(test)]
            counters: RenderCounters::default(),
            #[cfg(test)]
            injected_rebuild_failures: 0,
            #[cfg(test)]
            injected_surface_init_losses: 0,
            deferred_error: None,
            diagnostics: Vec::new(),
            focus_after_sync: false,
            redrive_after_input: false,
            redriving_deliveries: false,
            file_dialog_presenter: None,
            file_dialog_active: false,
            context_menu_presenter: config
                .visible
                .then(|| Box::new(NativeContextMenuPresenter) as Box<dyn ContextMenuPresenter>),
            context_menu_active: false,
            tray: None,
            tray_presenter: None,
            taskbar_created: 0,
            clipboard: config
                .visible
                .then(|| Box::new(NativeClipboard) as Box<dyn ClipboardProvider>),
            ole_error: None,
            ole: None,
        };
        let scene_cache = primary_scene_cache;
        let initial_dark = config.appearance == Appearance::Dark;
        crate::host::preferences::apply_window_dark_title_bar(hwnd, initial_dark);
        let mut primary_window = WindowHost::new(
            window,
            menu,
            primary_info.window,
            primary_info.spec.title().to_owned(),
            dcomp,
            backdrop_surface,
            backdrop_config,
            surface,
            surface_config,
            blink_timer,
            scene_cache,
        );
        primary_window.last_dark_title_bar = Some(initial_dark);
        // 可见宿主在 `pre_render_pending_shows` 阶段随首帧一并同步底衬，避免启动期额外呈现空白底衬帧。
        if !config.visible {
            let initial_theme = if host.system_preferences.high_contrast() {
                zenui_style::theme::Theme::high_contrast(high_contrast_colors())
            } else {
                match config.appearance {
                    Appearance::Light => host.theme_light.clone(),
                    Appearance::Dark => host.theme_dark.clone(),
                }
            };
            if let Ok(pal) = zenui_render::RenderPalette::from_theme(&initial_theme) {
                let _ = sync_backdrop_surface(&host.device, &mut primary_window, pal.background);
            }
        }
        host.insert_window(primary_window);
        for diagnostic in startup_diagnostics {
            host.push_diagnostic(HostDiagnostic::runtime_diagnostic(None, diagnostic));
        }
        for diagnostic in primary_diagnostics {
            host.push_diagnostic(HostDiagnostic::runtime_diagnostic(
                Some(primary),
                diagnostic,
            ));
        }
        let mut deferred = false;
        for info in &infos {
            if info.spec.key() != primary && host.add_window(info)? == WindowAdd::Deferred {
                deferred = true;
                break;
            }
        }
        if !deferred {
            host.revision = host.runtime.window_revision();
        }
        host.update_wake_target();
        host.install_tray()?;
        // 启动时的挂载/任务登记可能已经产生截止；在进入消息循环前布置
        // 唯一唤醒。失败让 Host::open 显式失败，不静默退化成空闲。
        host.sync_deadline_timer()?;
        visibility::trace_startup("open:end");
        Ok(host)
    }

    /// 指定窗口的 HWND；窗口当前没有原生实例时返回 `None`。
    pub fn hwnd(&self, key: &str) -> Option<HWND> {
        self.windows.get(key).map(WindowHost::hwnd)
    }

    /// 指定窗口最近一次呈现的场景；指针命中与几何查询使用。
    pub fn scene(&self, key: &str) -> Option<&Scene> {
        self.windows.get(key)?.scene.as_ref()
    }

    pub(super) fn window_ctx(&self, key: &str) -> Result<WindowCtx, HostError> {
        self.windows
            .get(key)
            .map(|window| window.ctx)
            .ok_or_else(|| HostError::UnknownWindow(key.to_owned()))
    }

    /// 显示目录窗口：未打开时挂载并创建 HWND；已打开时聚焦或从隐藏恢复。
    ///
    /// 这是调用方直接发起的窗口请求。窗口打开失败时错误原样以
    /// [`HostError::Open`] 返回，包括 factory/首帧刷新记录的创建拒绝
    /// （`WindowError::Mount(MountError::Creation(_))`）：窗口没有打开，
    /// 调用方需要知道原因。排队窗口请求、会话动作与 quit 由运行时在结算时
    /// 记录 [`RuntimeDiagnostic::WindowRequestFailed`]，不经过
    /// `cleanup_channel_error`；只有显式 [`Host::close`] 与托盘恢复仍用它
    /// 把 cleanup 通道的契约错误降级为窗口诊断。
    ///
    /// 失败的挂载也可能在释放 owner 时产生诊断（例如 cleanup panic）；
    /// 排空发生在错误返回之前，诊断不会跨 turn 残留。
    pub fn show(&mut self, key: &'static str) -> Result<WindowCtx, HostError> {
        let window = self.runtime.show(key).map_err(HostError::Open);
        self.drain_runtime_diagnostics(Some(key));
        let window = window?;
        self.sync_windows()?;
        self.restore_hidden_window_focus(key);
        self.focus_native_focused_window()?;
        self.repaint_changed_windows()?;
        Ok(window)
    }

    /// 隐藏窗口：保留 activation 与本地状态，只隐藏原生窗口并停止输入/呈现。
    ///
    /// 隐藏待决关闭的父窗口或其确认窗口按 Deny 结算，因此随后重驱动被延迟的
    /// 窗口所有权交付。
    pub fn hide(&mut self, key: &str) -> Result<(), HostError> {
        let ctx = self.window_ctx(key)?;
        let result = self.runtime.hide(ctx).map_err(HostError::Close);
        // 失败路径同样排空：诊断在错误交给调用方之前进入公开队列。
        self.drain_runtime_diagnostics(Some(ctx.key()));
        result?;
        // 隐藏后不再有动画帧唤醒：丢弃退出/保留记录，并丢掉快照基线。
        // 已提交场景仍可读（隐藏诊断与滚动读数），但显示后的第一帧必须
        // 从当前快照重建，不能复用隐藏前的退出记录或旧树。
        let hide_hwnd = self.windows.get(ctx.key()).map(WindowHost::hwnd);
        if let Some(window) = self.windows.get_mut(ctx.key()) {
            window.staged_resize_frame = None;
            window.offload.clear(window.dcomp.as_ref());
            caret::deactivate_window_focus_state(window);
            window.clear_pointer_transients();
            if let Some(timer) = window.motion_timer.take() {
                // 安全：定时器属于本窗口；重复销毁安全。
                unsafe {
                    let _ = KillTimer(Some(window.hwnd()), timer);
                }
            }
            window.motion_clock = None;
            window.last_presented_geom = None;
            window.scene_cache.clear_overlay_animations();
            window.smooth_scroll.clear();
            window.pending_scroll_events.clear();
            window.vblank_active = false;
            window.last_snapshot = None;
            window.last_geom_sync = None;
            window.last_interaction_key = None;
            window.paint_requested = true;
        }
        if let Some(hwnd) = hide_hwnd {
            // 隐藏模式下不经过 `ShowWindow(SW_HIDE)`；若该窗口仍持有 OS 捕获，此处显式释放以保持与 `active_pointer` 对称。
            // 安全：仅当本窗口仍持有线程捕获时释放，且在禁止重入区间执行。
            self.without_routing(None, |_| unsafe {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
            });
        }
        self.sync_vblank_state();
        self.redrive_deferred_deliveries()?;
        self.sync_windows()?;
        self.focus_native_focused_window()?;
        self.repaint_changed_windows()
    }

    /// 关闭窗口并释放它的 activation；其他窗口不受影响。
    ///
    /// 直接关闭待决父窗口会连同确认窗口一起释放，被延迟的窗口所有权交付随
    /// 窗口取消而丢弃；这里立即重驱动，让任务状态在同一回合内结算。
    ///
    /// cleanup 里被拒绝的 Signal/Memo 创建与 Context/Write 错误记入诊断：
    /// 窗口**已经关闭**，错误只描述 cleanup 契约违反，宿主仍需同步原生
    /// 状态。这与消息循环里排队窗口请求、会话请求与 quit 的降级策略一致；
    /// 显式 [`Host::show`] 是调用方的直接请求，其窗口错误仍原样返回。
    pub fn close(&mut self, key: &str) -> Result<(), HostError> {
        let ctx = self.window_ctx(key)?;
        let result = self.runtime.close_window(ctx);
        // 关闭释放 activation 的 owner；cleanup panic 属于这个窗口的 turn。
        // 失败路径也先排空，错误返回前诊断已经进入公开队列。
        self.drain_runtime_diagnostics(Some(ctx.key()));
        match result {
            Ok(()) => {}
            Err(WindowError::Creation(error)) => {
                self.note_window_diagnostic(
                    ctx.key(),
                    format!("reactive creation rejected: {error}"),
                );
            }
            Err(WindowError::Mount(error)) if cleanup_channel_error(&error) => {
                self.note_window_diagnostic(
                    ctx.key(),
                    format!("owner cleanup failed after close: {error}"),
                );
            }
            Err(error) => return Err(HostError::Close(error)),
        }
        self.redrive_deferred_deliveries()?;
        self.sync_windows()?;
        self.focus_native_focused_window()?;
        self.repaint_changed_windows()
    }

    /// 投递一条 `WM_CLOSE`；消息循环在派发后同步原生窗口。
    pub fn request_close(&self, key: &str) -> Result<(), HostError> {
        let hwnd = self
            .hwnd(key)
            .ok_or_else(|| HostError::UnknownWindow(key.to_owned()))?;
        // 安全：HWND 由窗口条目持有；消息只排队，不跨线程解引用。
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
            .map_err(|error| HostError::Window(error.to_string()))
    }

    /// 显示所有打开的窗口（若配置为可见）并进入消息循环。
    ///
    /// 默认策略在最后一个窗口关闭后返回；`StayResident` 在零窗口时继续接收
    /// 托盘与 worker 消息，直到应用显式退出。没有声明托盘的常驻会话在
    /// [`Host::open`] 被拒绝。
    pub fn run(&mut self) -> Result<(), HostError> {
        self.reject_latched_loss()?;
        self.sync_windows()?;
        if !self.session_running() {
            return Ok(());
        }
        // 可见宿主在 `sync_windows()` 阶段已于隐藏态预渲染并提交全部待显示窗口的首帧；
        // 仅在存在未呈现窗口（如隐藏模式或外部尺寸变更重标脏）时补绘，避免重复构建首帧。
        let needs_initial_render = self.windows.values().any(|window| {
            !window.close_requested
                && self.runtime.window_visible(window.ctx)
                && (window.surface_needs_present
                    || window.paint_requested
                    || window.last_presented_geom.is_none())
        });
        if needs_initial_render {
            visibility::trace_startup("run:needs_initial_render");
            self.render()?;
        }
        visibility::trace_startup("run:enter_loop");
        // 窗口过程要能在系统自己的拖动/缩放循环里重绘；指针只在循环期间安装。
        let host = self as *mut Self;
        let _pointer = HostPointer::install(host);
        // 安全：`host` 指向 `self`，地址在借用的 `run` 期间稳定；循环只通过
        // 裸指针访问宿主，派发消息时不持有引用。
        unsafe { run_loop(host) }
    }

    /// 处理所有已排队的窗口消息后立即返回；返回宿主会话是否已结束。
    ///
    /// 默认策略下会话在最后一个窗口关闭后结束；`StayResident` 的零窗口会话
    /// 返回 `false`，直到显式退出。把宿主嵌进别的消息循环，或在测试里驱动
    /// 一次输入而不阻塞时使用。
    pub fn pump(&mut self) -> Result<bool, HostError> {
        self.reject_latched_loss()?;
        self.sync_windows()?;
        let host = self as *mut Self;
        let _pointer = HostPointer::install(host);
        // 安全：与 `run` 相同。
        unsafe { pump_loop(host) }
    }

    /// 处理一条已经派发到窗口过程的消息。
    ///
    /// 输入处理放在窗口过程而不是消息循环里，因为系统的模态拖动/缩放循环会
    /// 直接调用窗口过程，消息循环在此期间收不到任何消息。注册表消息是宿主级
    /// 的：任一 HWND 收到唤醒都交付全部 worker 结果，再逐窗口比较快照重绘；
    /// 尚未实现的保留消息被显式忽略，不会落入窗口输入路由。
    pub(super) fn handle_message(
        &mut self,
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) {
        // 截止定时器属于整个 runtime，不经过窗口输入门：隐藏或关闭确认中的
        // 承载窗口同样要结算延迟任务与其它窗口的行为来源。
        if message == WM_TIMER && wparam.0 == DEADLINE_TIMER {
            self.deadline_timer_fired();
            return;
        }
        if self.taskbar_created != 0 && message == self.taskbar_created {
            // Explorer 向所有顶层窗口广播；只有托盘 HWND 重新添加，避免每个
            // 窗口各添加一次。其它窗口直接认领，不落入普通输入路由。
            if self.is_tray_window(hwnd)
                && let Err(error) = self.re_add_tray()
            {
                self.deferred_error.get_or_insert(error);
            }
            return;
        }
        if message == host_message::UIA_ACTION {
            self.run_queued_accessibility_actions(hwnd);
            return;
        }
        if host_message::ALL.contains(&message) {
            if message == host_message::DROP {
                self.drain_drop_message(hwnd);
            } else if message == host_message::DEVICE_LOSS {
                self.handle_device_loss(wparam);
            } else if message == host_message::WAKE
                && let Err(error) = self.deliver_tasks()
            {
                self.deferred_error.get_or_insert(error);
            } else if message == host_message::REDRIVE
                && let Err(error) = self.drive_and_settle()
            {
                // 重驱动不消费 worker 唤醒；剩余就绪 step 在这里继续交付。
                self.deferred_error.get_or_insert(error);
            } else if message == host_message::SCHEDULE
                && let Err(error) = self.sync_deadline_timer()
            {
                self.deferred_error.get_or_insert(error);
            } else if message == host_message::VBLANK {
                self.handle_vblank_tick();
            }
            return;
        }
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let result = self.with_window(key, |host, window| {
            host.handle_window_message(window, message, wparam, lparam)
        });
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
        if let Err(error) = self.settle_requests() {
            self.deferred_error.get_or_insert(error);
        }
        // 确认窗口的 Escape 在 key 处理里同步结算了 Deny，不产生请求队列动作；
        // 窗口已重新入表，这里补上输入路径的交付重驱动。
        if std::mem::take(&mut self.redrive_after_input)
            && let Err(error) = self.redrive_deferred_deliveries()
        {
            self.deferred_error.get_or_insert(error);
        }
        // 主消息循环批处理排空期间跳过单条消息的同步呈现，留给 `after_dispatch`
        // 在整批合并输入结束时统一呈现一帧；模态循环与直接 `SendMessageW` 仍即时重绘。
        if !self.in_message_batch
            && let Err(error) = self.repaint_changed_windows()
        {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 结算运行时队列里的窗口与会话请求；有动作生效时重定向前台。
    ///
    /// 窗口请求先于会话动作结算；`StayResident` 的零窗口会话可以继续接收
    /// 托盘与 worker 消息。隐藏模式从不显示原生窗口，不抢前台；系统前台策略
    /// 拒绝时忽略错误，运行时焦点与输入路由不受影响。
    pub(super) fn settle_requests(&mut self) -> Result<(), HostError> {
        let mut applied = 0;
        let mut first_error = None;
        // 没有请求的普通输入不会改变 close epoch，不必为每次鼠标移动扫描
        // 任务表。应用了请求或结算报错时才检查是否有 step 重新就绪。
        let mut check_ready;
        match self.runtime.apply_window_requests() {
            Ok(count) => {
                applied += count;
                check_ready = count > 0;
            }
            // 排队请求的应用契约违反不是宿主级故障：运行时已经把失败写成
            // 带窗口归属的诊断，窗口保持失败前状态，消息循环继续。降级的
            // 请求仍可能关闭了确认窗口并解除 close epoch，因此仍要重驱动
            // 被挂起的交付。目标级拒绝（`Stale`、`WrongRuntime`、`State`）
            // 没有诊断承载，仍是宿主级错误。
            Err(error) if contained_request_error(&error) => {
                check_ready = true;
            }
            Err(error) => {
                first_error.get_or_insert(HostError::WindowState(error));
                check_ready = true;
            }
        }
        match self.runtime.apply_session_requests() {
            Ok(count) => {
                applied += count;
                check_ready = check_ready || count > 0;
            }
            // 会话动作（Show 或 Quit）里的窗口契约违反与排队窗口请求走
            // 同一条包含路径：运行时记录诊断，宿主继续消息循环。
            Err(SessionError::Window(error)) if contained_request_error(&error) => {
                check_ready = true;
            }
            Err(error) => {
                first_error.get_or_insert(HostError::Session(error));
                check_ready = true;
            }
        }
        // 受控打开来源的提交观察在独立 Event turn 里收敛到外部值。
        // 观察回调只落入适配器的本地投影与弹层模型，不排队窗口请求；
        // 失败记录为宿主诊断，消息循环继续。下一次 `repaint_changed_windows`
        // 按新 revision 重建场景。
        if let Err(error) = self.runtime.settle_observations() {
            self.note_diagnostic(format!("controlled open observation failed: {error}"));
        }
        if applied > 0 {
            // 启用/禁用与焦点恢复要等消息循环同步 HWND 之后再执行。
            self.focus_after_sync = true;
        }
        // 结算可能以 Deny（或隐藏确认窗口）解除了 close epoch；被窗口关闭
        // 挂起而延迟的交付必须在同一 UI 回合内重驱动，不能等下一次 worker
        // 唤醒。同批次后面的请求报错时也要执行：解除 epoch 与错误可以发生在
        // 同一次结算里，错误在重驱动之后再交给调用方。
        let redrive_error = if check_ready {
            self.redrive_deferred_deliveries().err()
        } else {
            None
        };
        // 窗口/会话结算本身是应用级 turn；运行时已在 `Show`/`Hide`/`Close`
        // 与确认协议动作中记录产生诊断的窗口，这里按该归属排空。仍无归属的
        // 说明（例如交付重驱动失败）保持 `None`。
        self.drain_runtime_diagnostics(None);
        match first_error {
            Some(error) => {
                if let Some(redrive_error) = redrive_error {
                    self.note_diagnostic(format!("delivery redrive failed: {redrive_error}"));
                }
                Err(error)
            }
            None => match redrive_error {
                Some(error) => Err(error),
                None => Ok(()),
            },
        }
    }

    /// 宿主是否继续消息循环。
    ///
    /// 默认策略在最后一个窗口关闭后结束；`StayResident` 在零窗口时继续运行，
    /// 由显式退出或 [`Host::drop`] 结束。
    pub(super) fn session_running(&self) -> bool {
        self.runtime.session_alive()
            && (self.runtime.session_policy() == SessionPolicy::StayResident
                || !self.runtime.windows().is_empty())
    }

    /// 一条指向某个窗口的消息；调用方已按 HWND 路由。
    pub(super) fn handle_window_message(
        &mut self,
        window: &mut WindowHost,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        if matches!(
            message,
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE
        ) {
            // 滚轮行数按 activation 缓存；系统广播设置变化时重新读取，
            // 值变化会丢弃未应用的 residue。
            window.wheel.set_lines(system_wheel_lines());
            if self.show_windows {
                self.runtime
                    .set_pointer_settings(system_double_click_settings(window.hwnd()));
                let next_blink = system_caret_blink_ms();
                let next_width = system_caret_width_px();
                let caret_changed =
                    self.caret_blink_ms != next_blink || self.caret_width_px != next_width;
                self.caret_blink_ms = next_blink;
                self.caret_width_px = next_width;
                if caret_changed {
                    if let Some(timer) = window.blink_timer.take() {
                        // 安全：定时器属于本窗口；重设周期前先撤销旧定时器。
                        unsafe {
                            let _ = KillTimer(Some(window.hwnd()), timer);
                        }
                    }
                    window.caret_visible = window.window_focused;
                    note_preference_change(window);
                    for other in self.windows.values_mut() {
                        if let Some(timer) = other.blink_timer.take() {
                            unsafe {
                                let _ = KillTimer(Some(other.hwnd()), timer);
                            }
                        }
                        other.caret_visible = other.window_focused;
                        note_preference_change(other);
                    }
                }
            }
            // 高对比度、系统色板、深浅色与文本缩放随广播变化；当前窗口已从 map 取出，
            // 批量刷新只覆盖其余窗口。接收窗口在这里补上同一组副作用：标记重绘、
            // 推进环境代际，并保持偏好重绘前的行窗口（ADR-0022）。
            let preferences = self.current_system_preferences();
            if self.refresh_system_preferences(preferences) || message != WM_SETTINGCHANGE {
                note_preference_change(window);
            }
            return Ok(());
        }
        if window.close_requested || !self.runtime.window_accepts_input(window.ctx) {
            if message == WM_KILLFOCUS {
                // 即使窗口已被禁用、隐藏或正在关闭，`WM_KILLFOCUS` 仍必须清除激活态并撤销闪烁定时器。
                self.clear_window_focus_without_runtime(window);
                return Ok(());
            }
            // 禁用、隐藏或关闭中的窗口收到动画或光标定时器时必须主动撤销，避免 `WM_TIMER` 无限空转泄漏。
            if message == WM_TIMER
                && Some(wparam.0) == window.blink_timer
                && let Some(timer) = window.blink_timer.take()
            {
                // 安全：定时器属于本窗口；重复销毁安全。
                unsafe {
                    let _ = KillTimer(Some(window.hwnd()), timer);
                }
            }
            if message == WM_TIMER
                && Some(wparam.0) == window.motion_timer
                && let Some(timer) = window.motion_timer.take()
            {
                // 安全：定时器属于本窗口；重复销毁安全。
                unsafe {
                    let _ = KillTimer(Some(window.hwnd()), timer);
                }
                window.vblank_active = false;
                window.motion_clock = None;
            }
            if window.vblank_active {
                window.vblank_active = false;
                window.motion_clock = None;
                self.sync_vblank_state();
            }
            // 关闭、隐藏或等待关闭确认的窗口不接受输入；迟到的唤醒由宿主的
            // 窗口级路径丢弃结果。
            return Ok(());
        }
        // 仅真实键盘编辑/导航在此重置光标常亮并重设闪烁相位（鼠标与 `WM_POINTERDOWN` 统一在
        // `pointer_down` 按主指针/主键归属条件执行）；鼠标移动与松键绝不打断闪烁节律。
        if matches!(message, WM_CHAR | WM_KEYDOWN | WM_SYSKEYDOWN) && window.window_focused {
            self.reset_caret_blink(window);
        }
        if matches!(message, WM_CHAR | WM_KEYDOWN | WM_SYSKEYDOWN) && !window.keyboard_modality {
            window.keyboard_modality = true;
            window.paint_requested = true;
            bump_env_generation(window);
        }
        if matches!(
            message,
            WM_LBUTTONDOWN
                | WM_LBUTTONDBLCLK
                | WM_LBUTTONUP
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_MBUTTONDOWN
                | WM_MBUTTONUP
                | WM_MOUSEMOVE
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
                | WM_POINTERDOWN
                | WM_POINTERUPDATE
                | WM_POINTERUP
                | WM_POINTERENTER
                | WM_POINTERLEAVE
                | WM_POINTERWHEEL
                | WM_POINTERHWHEEL
                | WM_CHAR
                | WM_KEYDOWN
                | WM_SYSKEYDOWN
        ) {
            const POINTER_MSG_FLAG_CANCELED: usize = 0x8000 << 16;
            let skip_input_scene_refresh = matches!(message, WM_MOUSEMOVE | WM_POINTERUPDATE)
                && (message != WM_POINTERUPDATE || (wparam.0 & POINTER_MSG_FLAG_CANCELED) == 0)
                && window.scrollbar_drag.is_some_and(|drag| {
                    let rev = self
                        .runtime
                        .presentation_revision_of(window.ctx)
                        .unwrap_or(window.snapshot_revision);
                    window.scene.as_ref().is_some_and(|scene| {
                        let key = scene.cache_key();
                        key.snapshot_revision() == rev
                            && window.env_generation == drag.drag_env_generation
                            && key.icons_version() == self.icons.version()
                            && key.images_version() == self.images.version()
                            && !window.reveal_requested
                            && window.reveal_node.is_none()
                    })
                });
            if !skip_input_scene_refresh {
                // 输入必须命中当前滚动偏移的场景；surface 被遮挡时渲染可能没有
                // 更新 `window.scene`，这里先补一次只重建、不呈现的同步。
                self.refresh_input_scene(window)?;
            }
        }
        if matches!(
            message,
            WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERENTER | WM_POINTERLEAVE
        ) {
            self.pointer_message(window, message, wparam)
        } else if message == WM_POINTERCAPTURECHANGED {
            let pointer_id = (wparam.0 & 0xFFFF) as u32;
            self.pointer_capture_lost(window, pointer_id)
        } else if matches!(message, WM_POINTERWHEEL | WM_POINTERHWHEEL) {
            self.pointer_wheel(window, wparam, message)
        } else if message == WM_LBUTTONDOWN {
            self.pointer_pressed(window, lparam)
        } else if message == WM_LBUTTONDBLCLK {
            self.pointer_pressed_count(window, lparam, 2)
        } else if message == WM_LBUTTONUP {
            self.pointer_released(window, lparam)
        } else if message == WM_RBUTTONDOWN {
            self.pointer_button_pressed(window, lparam, zenui_runtime::MouseButton::Secondary)
        } else if message == WM_RBUTTONUP {
            self.pointer_button_released(window, lparam, zenui_runtime::MouseButton::Secondary)
        } else if message == WM_MBUTTONDOWN {
            self.pointer_button_pressed(window, lparam, zenui_runtime::MouseButton::Middle)
        } else if message == WM_MBUTTONUP {
            self.pointer_button_released(window, lparam, zenui_runtime::MouseButton::Middle)
        } else if message == WM_MOUSEMOVE {
            self.pointer_moved(window, wparam, lparam)
        } else if message == WM_MOUSEWHEEL {
            self.wheel_scrolled(window, wparam, lparam)
        } else if message == WM_MOUSEHWHEEL {
            self.horizontal_wheel_scrolled(window, wparam, lparam)
        } else if message == WM_MOUSELEAVE {
            self.pointer_left(window)
        } else if message == WM_CAPTURECHANGED {
            self.capture_lost(window)
        } else if message == WM_CHAR {
            self.char_typed(window, wparam, lparam)
        } else if message == WM_KEYDOWN {
            self.key_down(window, wparam, lparam)
        } else if message == WM_KEYUP {
            self.key_up(window, wparam, lparam)
        } else if message == WM_SYSKEYDOWN {
            self.system_key_down(window, wparam, lparam)
        } else if message == WM_SYSKEYUP {
            self.system_key_up(window, wparam, lparam)
        } else if message == WM_IME_STARTCOMPOSITION {
            self.ime_start(window)
        } else if message == WM_IME_COMPOSITION {
            self.ime_composition(window, lparam)
        } else if message == WM_IME_ENDCOMPOSITION {
            window.pressed = None;
            window.text_drag = None;
            self.ime_cancel(window)
        } else if message == WM_SETFOCUS {
            self.focus_gained(window)
        } else if message == WM_KILLFOCUS {
            self.focus_lost(window)
        } else if message == WM_INITMENU || message == WM_INITMENUPOPUP {
            // 上下文菜单弹窗拥有自己的 HMENU 与命令编号；窗口菜单栏的状态回调
            // 不能按数字 id 命中它，否则两个菜单的同号命令会互相改写状态。
            if self.context_menu_active {
                return Ok(());
            }
            if message == WM_INITMENU {
                self.apply_menu_state(window, HMENU(wparam.0 as *mut c_void), false)
            } else {
                let system_menu = (lparam.0 >> 16) & 0xFFFF != 0;
                self.apply_menu_state(window, HMENU(wparam.0 as *mut c_void), system_menu)
            }
        } else if message == WM_COMMAND {
            self.menu_command(window, wparam, lparam)
        } else if message == WM_ENTERMENULOOP {
            self.menu_loop_entered(window)
        } else if message == WM_TIMER && Some(wparam.0) == window.blink_timer {
            self.blink_caret(window)
        } else if message == WM_TIMER && Some(wparam.0) == window.motion_timer {
            self.motion_frame(window)
        } else {
            Ok(())
        }
    }

    /// 动画帧：撤销重复定时器后按当前快照重绘。
    ///
    /// 定时器是重复的，先撤销再重绘，由本次重绘按场景动画状态决定是否重新
    /// 安排；隐藏、关闭或呈现失败的窗口因此不会留下空转的定时器。
    pub(super) fn motion_frame(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        if let Some(timer) = window.motion_timer.take() {
            // 安全：定时器属于本窗口；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(window.hwnd()), timer);
            }
        }
        window.vblank_active = false;
        self.render_current(window)
    }

    /// 收到 DWM VBlank 节拍：推进所有处于 VBlank 驱动状态的可见且可接受输入的动画窗口。
    ///
    /// 先完成本轮所有活跃窗口的渲染与 `sync_vblank_state()`，最后才调用 `vblank.observed()` 释放
    /// 合并位，确保后台 `VBlankPacer` 绝不在本帧尚未返回前提前投递下一条 `host_message::VBLANK`
    /// 而压制 Win32 硬件输入队列。
    pub(super) fn handle_vblank_tick(&mut self) {
        let keys: Vec<&'static str> = self
            .windows
            .iter()
            .filter_map(|(key, window)| {
                (window.vblank_active && !window.in_size_move).then_some(*key)
            })
            .collect();
        for key in keys {
            let result = self.with_window(key, |host, window| {
                if window.in_size_move {
                    window.vblank_active = false;
                    return Ok(());
                }
                if window.close_requested
                    || !window.enabled
                    || !host.runtime.window_visible(window.ctx)
                    || !host.runtime.window_accepts_input(window.ctx)
                {
                    if let Some(timer) = window.motion_timer.take() {
                        // 安全：定时器属于本窗口；重复销毁安全。
                        unsafe {
                            let _ = KillTimer(Some(window.hwnd()), timer);
                        }
                    }
                    window.vblank_active = false;
                    window.motion_clock = None;
                    return Ok(());
                }
                host.motion_frame(window)
            });
            if let Err(error) = result {
                self.deferred_error.get_or_insert(error);
            }
        }
        self.sync_vblank_state();
        self.vblank.observed();
    }

    /// 按当前存活且可接受输入窗口的 VBlank 订阅汇总启停 DWM VBlank 节拍器。
    pub(super) fn sync_vblank_state(&mut self) {
        let active = self.show_windows
            && self.windows.values().any(|window| {
                window.vblank_active
                    && !window.in_size_move
                    && !window.close_requested
                    && window.enabled
                    && self.runtime.window_visible(window.ctx)
                    && self.runtime.window_accepts_input(window.ctx)
            });
        let _ = self.vblank.set_active(active);
    }

    /// 统一退出模态缩放清理（供 `WM_EXITSIZEMOVE`、`WM_CANCELMODE`、`WM_CAPTURECHANGED` 与 `WM_KILLFOCUS` 共用）：
    /// 释放残留暂存帧、补发延后无障碍树、将过分配的 512px 分桶交换链收缩回精确客户区并恢复动效节拍。
    pub(super) fn leave_size_move_window(
        &mut self,
        window: &mut WindowHost,
    ) -> Result<(), HostError> {
        let was_active = std::mem::replace(&mut window.in_size_move, false);
        window.staged_resize_frame = None;
        if was_active {
            crate::host::accessibility::flush_deferred_accessibility(&self.runtime, window);
        }
        let needs_shrink = client_size(window.hwnd()).ok().is_some_and(|(w, h)| {
            w > 0
                && h > 0
                && (window.surface_config.width != w || window.surface_config.height != h)
        });
        if needs_shrink && !window.close_requested {
            window.last_presented_geom = None;
            window.paint_requested = true;
            self.render_current(window)?;
        } else if was_active || window.scene.as_ref().is_some_and(Scene::is_animating) {
            schedule_motion_frame(self, window);
        }
        Ok(())
    }

    /// 切换窗口的 `WM_ENTERSIZEMOVE..WM_EXITSIZEMOVE` 模态缩放标志：
    /// - 进入模态循环时解除批处理重绘抑制、暂停独立 VBlank 节拍（保留 `motion_clock`）；
    /// - 退出模态循环或 `WM_CANCELMODE` 时调用 [`Self::leave_size_move_window`] 完成收缩与节拍恢复。
    pub(super) fn set_in_size_move(&mut self, hwnd: HWND, active: bool) {
        if active {
            self.in_message_batch = false;
        }
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        if active {
            if let Some(window) = self.windows.get_mut(key) {
                window.in_size_move = true;
                // 纯标题栏移动不触发 `WM_NCCALCSIZE`，保留 DComp 离载视觉随窗口一起平移避免闪烁；
                // 一旦发生实际尺寸变化，由 `stage_resize_frame` + `commit_staged_resize` 原子卸载。
                if let Some(timer) = window.motion_timer.take() {
                    // 安全：定时器属于本窗口；重复销毁安全。
                    unsafe {
                        let _ = KillTimer(Some(window.hwnd()), timer);
                    }
                }
                window.vblank_active = false;
            }
            self.sync_vblank_state();
            return;
        }
        let result = self.with_window(key, |host, window| host.leave_size_move_window(window));
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 响应系统 `WM_CANCELMODE`：一并退出模态缩放、滚动条拖动与文本拖选，补发延后的无障碍树并刷新光标。
    pub(super) fn cancel_mode(&mut self, hwnd: HWND) {
        self.set_in_size_move(hwnd, false);
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let result = self.with_window(key, |host, window| {
            let active = window.active_pointer.take();
            let scrollbar = host.abort_scrollbar_drag(window);
            let text_drag = window.text_drag.take();
            let pressed = window.pressed.take().is_some();
            if active.is_some() || scrollbar || text_drag.is_some() || pressed {
                window.release_capture = true;
                window.pointer_buttons = zenui_runtime::PointerButtons::NONE;
                // 先向 Runtime 派发 `Cancel`（触发 `on:pointercancel` / `on:pancancel` / `on:pinchcancel`），
                // 再释放捕获；后续 `DefWindowProcW(WM_CANCELMODE)` 补发 `WM_CAPTURECHANGED` 时不会重复取消。
                host.cancel_aborted_pointer(window, active, pressed, text_drag);
                let _ = host.runtime.release_pointer_capture_of(window.ctx);
                window.paint_requested = true;
                crate::host::gpu::request_repaint(window);
                host.refresh_cursor(window);
            }
            Ok(())
        });
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// `WM_PAINT` 的宿主处理；错误留给消息循环返回。
    pub(super) fn paint(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let result = self.with_window(key, |host, window| {
            if window.close_requested {
                return Ok(());
            }
            host.render_current(window)
        });
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// `WM_CLOSE` 的宿主处理：走目录关闭策略。
    ///
    /// Immediate 结束 activation，消息循环随后销毁 HWND；Confirm 建立 epoch
    /// 并显示确认窗口，父窗口保持存活但在下一轮同步中禁用。确认窗口自己的
    /// X 由运行时解释为 Deny。
    pub(super) fn close_from_window(&mut self, hwnd: HWND, source: CloseSource) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let Some(ctx) = self.windows.get(key).map(|window| window.ctx) else {
            return;
        };
        // 确认窗口自己的关闭/回复使用独立来源；父窗口 handler 的来源保持不变。
        let source = if self
            .runtime
            .confirmation_request(ctx)
            .is_ok_and(|request| request.is_some())
        {
            CloseSource::ConfirmationWindow
        } else {
            source
        };
        match self.runtime.request_close_from(ctx, source) {
            Ok(()) => {
                if !self.runtime.window_alive(ctx)
                    && let Some(window) = self.windows.get_mut(key)
                {
                    window.close_requested = true;
                    window.pending_scroll_events.clear();
                    caret::deactivate_window_focus_state(window);
                    window.clear_pointer_transients();
                }
                self.focus_after_sync = true;
            }
            // 关闭协议、handler/cleanup 与确认窗口 factory 的契约失败都由
            // `request_close_from` 记录为带窗口归属的诊断；父窗口保持打开
            // 且可交互。这里不再升级成 `HostError::Close`，消息循环继续。
            Err(error) if contained_request_error(&error) => {}
            Err(error) => {
                self.deferred_error.get_or_insert(HostError::Close(error));
            }
        }
        // 关闭 turn 的运行时诊断在这里排空：Immediate 关闭已经在
        // `request_close_from` 内同步释放 owner，Confirm 路径可能挂载确认
        // 窗口。最后一个窗口关闭后下一步就是退出循环，晚于这里的排空会让
        // close-time `CleanupPanicked` 永远留在私有队列里。
        self.drain_runtime_diagnostics(Some(key));
        // 确认窗口的 X/Escape 或直接关闭会在这里按 Deny/关闭结算 epoch；
        // 被窗口关闭挂起的交付不能等下一次 worker 唤醒。
        if let Err(error) = self.redrive_deferred_deliveries() {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 窗口尺寸或 DPI 改变后行窗口重新参与同步；与偏好驱动的重绘不同，
    /// 视口高度已经变化，必须按新几何重新挂载。
    pub(super) fn note_window_geometry_changed(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        if let Some(window) = self.windows.get_mut(key) {
            window.defer_row_window_sync = false;
        }
    }

    /// 把一个窗口从映射中取出执行动作，再放回；设备丢失在放回后统一恢复。
    ///
    /// 动作同时需要该窗口与宿主的共享资源（runtime、device、renderer）。取出
    /// 条目让借用检查器看到两者互不重叠。动作期间的窗口过程一律不路由：
    /// IMM 等 Win32 调用可能在动作内同步派发消息，再次借出宿主会在动作仍
    /// 持有 `&mut Host` 时产生第二个可变引用，并把取出的窗口当成已关闭。
    pub(super) fn with_window<R>(
        &mut self,
        key: &'static str,
        action: impl FnOnce(&mut Host, &mut WindowHost) -> Result<R, HostError>,
    ) -> Result<R, HostError> {
        let Some(mut window) = self.windows.remove(key) else {
            return Err(HostError::UnknownWindow(key.to_owned()));
        };
        let hwnd = window.hwnd();
        let result = self.without_routing(Some(hwnd), |host| action(host, &mut window));
        self.windows.insert(key, window);
        self.drain_scroll_requests();
        // 窗口 turn 结束：运行时在这个回合记录的开发诊断在窗口重新入表后
        // 排进公开 sink，并关联到产生它们的窗口。
        self.drain_runtime_diagnostics(Some(key));
        if result.is_ok() && self.loss_phase == LossPhase::Pending && !self.recovering {
            // 可重试的失败已经排入恢复消息；只有锁存的终止错误向上传播。
            if let Err(error) = self.recover_device()
                && self.latched_loss.is_some()
            {
                return Err(error);
            }
        }
        result
    }

    /// 在会同步派发窗口消息的 Win32 调用期间抑制所有窗口过程的宿主重入。
    ///
    /// 使用线程本地 RAII 守卫在 `host_pointer` 入口零分配、零系统调用地阻断重入，
    /// 支持任意嵌套与 panic 展开恢复，不再往返内核修改每个 HWND 的 `GWLP_USERDATA`。
    pub(super) fn without_routing<R>(
        &mut self,
        _extra: Option<HWND>,
        action: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let _guard = RoutingSuppressGuard::enter();
        action(self)
    }

    pub(super) fn routing_hwnds(&self, extra: Option<HWND>) -> Vec<HWND> {
        let mut hwnds: Vec<HWND> = self.windows.values().map(WindowHost::hwnd).collect();
        if let Some(tray) = &self.tray {
            hwnds.push(tray.window.hwnd);
        }
        if let Some(extra) = extra
            && !hwnds.contains(&extra)
        {
            hwnds.push(extra);
        }
        hwnds
    }

    pub(super) fn mark_all_windows_dirty(&mut self) {
        for window in self.windows.values_mut() {
            window.paint_requested = true;
        }
    }

    pub(super) fn has_dirty_scrollbar_drag(&self) -> bool {
        self.windows
            .values()
            .any(|window| window.scrollbar_drag.is_some() && window.paint_requested)
    }

    pub(super) fn clear_pressed_except(&mut self, key: &'static str) {
        let mut stale_peers = Vec::new();
        for (other_key, other) in &mut self.windows {
            if *other_key == key {
                continue;
            }
            let active = other.active_pointer.take();
            let pressed = other.pressed.take().is_some();
            let text_drag = other.text_drag.take();
            let drag = crate::host::scroll::abort_scrollbar_drag_with(&self.runtime, other);
            let has_rt_capture = self.runtime.pointer_capture_of(other.ctx).is_some();
            if active.is_some() || pressed || text_drag.is_some() || drag || has_rt_capture {
                other.pointer_buttons = zenui_runtime::PointerButtons::NONE;
                other.release_capture = false;
                other.paint_requested = true;
                stale_peers.push((*other_key, other.hwnd(), active, pressed, text_drag));
            }
        }
        for (other_key, other_hwnd, active, pressed, text_drag) in stale_peers {
            // 安全：在另一窗口即将接管捕获前，仅释放仍属于旧对端窗口的 OS 捕获，避免抑制 `WM_CAPTURECHANGED` 后留下僵尸状态。
            self.without_routing(None, |_| unsafe {
                if GetCapture() == other_hwnd {
                    let _ = ReleaseCapture();
                }
            });
            let _ = self.with_window(other_key, |host, other| {
                host.cancel_aborted_pointer(other, active, pressed, text_drag);
                let _ = host.runtime.release_pointer_capture_of(other.ctx);
                host.refresh_cursor(other);
                Ok(())
            });
        }
    }

    pub(super) fn key_for(&self, hwnd: HWND) -> Option<&'static str> {
        self.hwnds.get(&(hwnd.0 as isize)).copied()
    }

    /// 这条系统键消息是否属于窗口内 access key。
    ///
    /// 没有原生菜单时 Alt 本身与可打印的 Alt 组合由助记符拥有，窗口过程
    /// 因此跳过 `DefWindowProc`，避免 Alt 单击或 Alt+字母进入系统菜单模式。
    /// 有原生菜单的窗口、Alt+F4、Alt+Space 等非字符组合仍交给默认过程。
    pub(super) fn claims_system_key(&self, hwnd: HWND, message: u32, wparam: WPARAM) -> bool {
        let Some(window) = self.key_for(hwnd).and_then(|key| self.windows.get(key)) else {
            return false;
        };
        let key = VIRTUAL_KEY(wparam.0 as u16);
        let mapped = host_key(key);
        if matches!(
            mapped,
            Key::ArrowDown | Key::ArrowUp | Key::ArrowLeft | Key::ArrowRight
        ) {
            return true;
        }
        if window.menu.is_some() {
            return false;
        }
        key == VK_MENU || (message == WM_SYSKEYDOWN && matches!(mapped, Key::Character(_)))
    }

    pub(super) fn take_release_capture(&mut self, hwnd: HWND) -> bool {
        let Some(key) = self.key_for(hwnd) else {
            return false;
        };
        self.windows
            .get_mut(key)
            .is_some_and(|window| std::mem::take(&mut window.release_capture))
    }

    /// 为新的窗口树构造一份场景缓存；文本资产在 `open` 时已校验。
    fn new_scene_cache(&self) -> SceneCache {
        let provider = fonts::windows_system_font_provider();
        match self.text_assets.clone() {
            Some(assets) => SceneCache::with_text_assets_and_provider(assets, provider)
                .expect("text assets were validated before the first window"),
            None => SceneCache::with_windows_font_support_lazy_absent(
                visibility::verified_absent_mono_prefixes,
                provider,
            ),
        }
    }

    pub(super) fn insert_window(&mut self, window: WindowHost) {
        let key = window.ctx.key();
        let hwnd = window.hwnd();
        if let Some(pointer) = self.dispatching {
            // 安全：窗口过程只在派发期间读取这个槽；重入抑制由线程本地标志动态门控。
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
            }
        }
        self.hwnds.insert(hwnd.0 as isize, key);
        self.windows.insert(key, window);
    }

    pub(super) fn add_window(&mut self, info: &WindowInfo) -> Result<WindowAdd, HostError> {
        self.reject_latched_loss()?;
        let mut add_attempts = 0u32;
        if !self.can_create_surface() {
            // 丢失信号可能先于 `DEVICE_LOSS` 消息置位，消息也可能随旧目标
            // 丢弃；`AwaitingPresent` 后重建设备再次丢失时同样没有消息推动。
            // 新窗口必须在有效设备上创建 surface，先补一次重建。
            self.loss_phase = LossPhase::Pending;
            let attempts_before = self.recovery_attempts;
            if let Err(error) = self.recover_device() {
                if self.latched_loss.is_some() {
                    return Err(error);
                }
                // 重建失败已排入恢复消息；请求留到下一次同步重试。
                return Ok(WindowAdd::Deferred);
            }
            add_attempts = attempts_before.saturating_add(1);
            if !self.can_create_surface() {
                // 重建期间又发生丢失：信号保持置位，请求留到下一次同步重试。
                return Ok(WindowAdd::Deferred);
            }
        }
        let (window, menu, hwnd, dcomp, (backdrop_surface, backdrop_config, surface, config)) = loop {
            let menu = build_window_menu(&self.runtime, info.window)?;
            let (window, menu) = NativeWindow::new(&info.spec, self.hinstance, menu)?;
            let menu = complete_window_menu(menu)?;
            let hwnd = window.hwnd;
            let (init_w, init_h) = client_size(hwnd)?;
            let dcomp = DCompWindowState::new(hwnd, init_w, init_h)?;
            match self.create_surfaces_for_new_window(hwnd, &dcomp, init_w, init_h) {
                Ok(surfaces) => break (window, menu, hwnd, dcomp, surfaces),
                Err(SurfaceInitError::DeviceLost(_)) => {
                    // 先释放未入表的 DComp/菜单/HWND，再按 ADR-0017 立即驱动设备恢复；
                    // `add_attempts` 单调下界防止多窗口宿主已有窗口证明呈现归零 `recovery_attempts`
                    // 引发无限循环，最多重建 `MAX_RECOVERY_ATTEMPTS` 次即锁存终止错误。
                    drop(dcomp);
                    drop(menu);
                    drop(window);
                    self.surface_lost()?;
                    let attempts_before = self.recovery_attempts.max(add_attempts);
                    self.recovery_attempts = attempts_before;
                    if let Err(error) = self.recover_device() {
                        if self.latched_loss.is_some() {
                            return Err(error);
                        }
                        return Ok(WindowAdd::Deferred);
                    }
                    add_attempts = attempts_before.saturating_add(1);
                    if self.can_create_surface() {
                        continue;
                    }
                    self.loss.post_from_host(self.device_generation);
                    return Ok(WindowAdd::Deferred);
                }
                Err(SurfaceInitError::Other(err)) => return Err(err),
            }
        };
        let blink_timer = None;
        let working_fmt = config.working_target_format();
        if working_fmt != self.format {
            // 零窗口恢复时用旧格式建了过渡 renderer；窗口的 surface 工作格式可能
            // 不同，必须在第一次绘制前换到新格式。
            self.format = working_fmt;
            let target = target_config(self.format, config.width, config.height)?;
            self.renderer = GpuRenderer::from_backend_device(self.device.clone(), target);
            self.renderer_target = target;
        }
        let scene_cache = self.new_scene_cache();
        let initial_dark = self.runtime.appearance() == Appearance::Dark;
        crate::host::preferences::apply_window_dark_title_bar(hwnd, initial_dark);
        let mut new_window = WindowHost::new(
            window,
            menu,
            info.window,
            info.spec.title().to_owned(),
            dcomp,
            backdrop_surface,
            backdrop_config,
            surface,
            config,
            blink_timer,
            scene_cache,
        );
        new_window.window_focused = !self.show_windows
            || self
                .runtime
                .focused_window()
                .is_none_or(|w| w.key() == info.window.key());
        new_window.last_dark_title_bar = Some(initial_dark);
        let mut backdrop_lost = false;
        if !self.show_windows {
            let initial_theme = if self.system_preferences.high_contrast() {
                zenui_style::theme::Theme::high_contrast(high_contrast_colors())
            } else {
                match self.runtime.appearance() {
                    Appearance::Light => self.theme_light.clone(),
                    Appearance::Dark => self.theme_dark.clone(),
                }
            };
            if let Ok(pal) = zenui_render::RenderPalette::from_theme(&initial_theme)
                && sync_backdrop_surface(&self.device, &mut new_window, pal.background).is_err()
            {
                backdrop_lost = true;
            }
        }
        self.insert_window(new_window);
        if backdrop_lost {
            self.surface_lost()?;
            self.loss.post_from_host(self.device_generation);
        }
        Ok(WindowAdd::Added)
    }

    pub(super) fn remove_window(&mut self, key: &'static str) {
        let Some(mut window) = self.windows.remove(key) else {
            return;
        };
        window.offload.clear(window.dcomp.as_ref());
        self.hwnds.remove(&(window.hwnd().0 as isize));
        // DestroyWindow 会同步派发 WM_DESTROY 并可能激活其它窗口；整个销毁
        // 期间通过线程本地守卫抑制窗口过程重入，同时清零该窗口的槽位。
        let _guard = RoutingSuppressGuard::enter();
        if self.dispatching.is_some() {
            // 安全：窗口正在关闭且处于重入抑制期内，清零该 HWND 的宿主指针槽位。
            unsafe {
                SetWindowLongPtrW(window.hwnd(), GWLP_USERDATA, 0);
            }
        }
        // 关闭窗口即清空它的 action 队列；已经克隆发布单元的 provider 也
        // 不能看到关闭前排队、关闭后执行的动作。
        window.accessibility.clear();
        window.kill_timer();
        self.update_wake_target();
        drop(window);
        drop(_guard);
        self.sync_vblank_state();
        if self.show_windows {
            let _ = self.sync_native_window_focus();
        } else if let Some(focused) = self.runtime.focused_window().map(|w| w.key()) {
            self.restore_hidden_window_focus(focused);
        }
        // 销毁期间的激活/重绘消息被跳过；让存活窗口在下一帧重绘。
        self.mark_all_windows_dirty();
    }

    /// 按 runtime 的窗口修订号增删窗口条目，并同步原生可见性。
    pub(super) fn sync_windows(&mut self) -> Result<(), HostError> {
        let revision = self.runtime.window_revision();
        if revision != self.revision {
            let infos = self.runtime.windows();
            let live: BTreeMap<&'static str, WindowInfo> = infos
                .iter()
                .map(|info| (info.spec.key(), info.clone()))
                .collect();
            for key in self.windows.keys().copied().collect::<Vec<_>>() {
                let current = live
                    .get(key)
                    .is_some_and(|info| self.windows[key].ctx == info.window);
                if !current {
                    self.remove_window(key);
                }
            }
            let mut deferred = false;
            for info in &infos {
                if !self.windows.contains_key(info.spec.key())
                    && self.add_window(info)? == WindowAdd::Deferred
                {
                    deferred = true;
                    break;
                }
            }
            // 只有全部窗口都就绪才提交修订号；失败或推迟时下一次同步会重试。
            if !deferred {
                self.revision = revision;
            }
        }
        self.sync_enabled()?;
        self.sync_drop_targets()?;
        self.sync_accessibility();
        self.update_wake_target();
        self.sync_tray()?;
        self.sync_hidden_visibility();
        self.pre_render_pending_shows()?;
        self.sync_visibility();
        Ok(())
    }

    /// 把原生启用状态对齐到运行时输入仲裁；待决关闭的父窗口被禁用。
    ///
    /// 稳态无变化时直接原位检查，零堆分配。
    pub(super) fn sync_enabled(&mut self) -> Result<(), HostError> {
        let mut updates: Vec<(&'static str, bool)> = Vec::new();
        for (&key, window) in &self.windows {
            let enabled = self.runtime.window_accepts_input(window.ctx);
            if window.enabled != enabled {
                updates.push((key, enabled));
            }
        }
        for (key, enabled) in updates {
            self.set_native_enabled(key, enabled)?;
        }
        Ok(())
    }

    /// 切换一个窗口的原生启用状态；禁用前取消 IME 组合并清除指针瞬态。
    pub(super) fn set_native_enabled(
        &mut self,
        key: &'static str,
        enabled: bool,
    ) -> Result<(), HostError> {
        let Some(window) = self.windows.get(key) else {
            return Ok(());
        };
        if window.enabled == enabled {
            return Ok(());
        }
        if !enabled && self.runtime.window_visible(window.ctx) {
            self.with_window(key, |host, window| host.cancel_compositions(window))?;
        }
        let Some(hwnd) = self.windows.get(key).map(WindowHost::hwnd) else {
            return Ok(());
        };
        // EnableWindow 可能同步派发焦点/启用消息；调用期间禁止路由。
        self.without_routing(None, |_| unsafe {
            let _ = EnableWindow(hwnd, enabled);
        });
        let Some(window) = self.windows.get_mut(key) else {
            return Ok(());
        };
        window.enabled = enabled;
        if !enabled {
            let was_size_move = std::mem::replace(&mut window.in_size_move, false);
            let visible = !window.close_requested && self.runtime.window_visible(window.ctx);
            let was_scrollbar_drag = if visible {
                crate::host::scroll::abort_scrollbar_drag_with(&self.runtime, window)
            } else {
                window.scrollbar_drag = None;
                window.pending_scroll_events.clear();
                false
            };
            window.staged_resize_frame = None;
            caret::deactivate_window_focus_state(window);
            if let Some(timer) = window.motion_timer.take() {
                // 安全：定时器属于本窗口；重复销毁安全。
                unsafe {
                    let _ = KillTimer(Some(window.hwnd()), timer);
                }
            }
            let was_vblank = std::mem::replace(&mut window.vblank_active, false);
            let had_offload = !window.offload.realized_ids().is_empty();
            let ctx = window.ctx;
            window.motion_clock = None;
            window.clear_pointer_transients();
            let _ = self.runtime.release_pointer_capture_of(ctx);
            if visible && was_size_move && !was_scrollbar_drag {
                crate::host::accessibility::flush_deferred_accessibility(&self.runtime, window);
            }
            if had_offload {
                // 模态禁用窗口期间停止硬件离载旋转，交由紧随的重绘原子交回主交换链静帧，避免时钟漂移。
                crate::host::gpu::request_repaint(window);
            }
            if was_vblank {
                self.sync_vblank_state();
            }
        }
        if enabled {
            self.restore_hidden_window_focus(key);
        }
        let _ = self.sync_native_window_focus();
        self.mark_all_windows_dirty();
        Ok(())
    }

    pub(super) fn update_wake_target(&self) {
        let target = self
            .windows
            .values()
            .next()
            .map(WindowHost::hwnd)
            // 常驻会话在零窗口时仍要交付应用任务；托盘 HWND 是唯一的消息入口。
            .or_else(|| self.tray.as_ref().map(|tray| tray.window.hwnd));
        self.vblank.set_target(target);
        let changed = self.wake.set_target(target);
        // 有唤醒在途而目标被销毁时，把那条唤醒转投到仍存活的窗口；
        // 否则 pending 会永远为 true，后续完成不再投递。
        if changed
            && self.wake.is_pending()
            && let Some(target) = target
            && unsafe { PostMessageW(Some(target), host_message::WAKE, WPARAM(0), LPARAM(0)) }
                .is_err()
        {
            self.wake.observed();
        }
        // 丢失消息也跟随当前目标；旧目标上的在途消息可能随窗口销毁而丢失，
        // 因此换目标时释放合并标志，只在等待重建时向新目标重发。
        let loss_target_changed = self.loss.set_target(target);
        if loss_target_changed {
            self.loss.observed();
            // `AwaitingPresent` 若仍是同一丢失序号，只需要等首次呈现；
            // 新序号才代表重建后的设备又丢了。
            let needs_rebuild = self.loss_phase != LossPhase::AwaitingPresent
                || self.loss.epoch() != self.loss_epoch;
            if self.loss.is_lost() && needs_rebuild {
                self.loss.post_from_host(self.device_generation);
            }
        }
    }

    /// 一个仍可接收消息的宿主 HWND：存活窗口或常驻会话的托盘窗口。
    fn is_message_hwnd_live(&self, hwnd: HWND) -> bool {
        self.hwnds.contains_key(&(hwnd.0 as isize)) || self.is_tray_window(hwnd)
    }

    /// 唯一截止定时器的承载目标。
    ///
    /// 已布置的目标仍存活时保持不变，避免输入/窗口同步反复迁移；目标销毁
    /// 后迁移到任一存活窗口，常驻会话在零窗口时迁移到托盘消息窗口。隐藏或
    /// 等待关闭确认的窗口仍是有效消息目标，不能用输入门丢弃整个 runtime 的
    /// tick。
    fn deadline_target_hwnd(&self) -> Option<HWND> {
        if let Some(target) = self.deadline_target
            && self.is_message_hwnd_live(target)
        {
            return Some(target);
        }
        self.windows
            .values()
            .next()
            .map(WindowHost::hwnd)
            .or_else(|| self.tray.as_ref().map(|tray| tray.window.hwnd))
    }

    /// 撤销当前截止定时器；保留承载目标，后续计划可以复用。
    pub(super) fn stop_deadline_timer(&self) {
        if let Some(hwnd) = self.deadline_target {
            // 安全：定时器属于宿主目标；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(hwnd), DEADLINE_TIMER);
            }
        }
    }

    /// 按 runtime 的调度修订号布置唯一截止定时器。
    ///
    /// 计划未变时不动已有 OS 定时器（连续输入不会推迟它）；更早或更晚的
    /// 截止替换原计划，没有可执行截止时撤销。零延迟按 1ms 异步唤醒；其余
    /// 按毫秒向上取整。设置失败显式返回，不静默改成空闲。
    pub(super) fn sync_deadline_timer(&mut self) -> Result<(), HostError> {
        let revision = self.runtime.schedule_revision();
        let target = self.deadline_target_hwnd();
        let target_changed = target != self.deadline_target;
        if !self.deadline_force_sync && !target_changed && revision == self.deadline_revision {
            return Ok(());
        }
        self.deadline_force_sync = false;
        if target_changed {
            self.stop_deadline_timer();
            self.deadline_target = target;
        }
        let query = self.runtime.next_timeout();
        for fault in query.faults() {
            self.push_diagnostic(HostDiagnostic::runtime_diagnostic(
                None,
                RuntimeDiagnostic::DeadlineFault(fault.clone()),
            ));
        }
        let Some(remaining) = query.next_timeout() else {
            self.stop_deadline_timer();
            self.deadline_revision = revision;
            return Ok(());
        };
        let Some(hwnd) = target else {
            self.deadline_revision = revision;
            if self.session_running() {
                return Err(HostError::Window(String::from(
                    "no live message target for the runtime deadline timer",
                )));
            }
            return Ok(());
        };
        // 平台定时器粒度是毫秒；非零截止向上取整，零延迟也至少 1ms，
        // 让出当前消息后再唤醒。
        let millis =
            u32::try_from(remaining.as_nanos().div_ceil(1_000_000).max(1)).unwrap_or(u32::MAX);
        // 安全：定时器属于本窗口或托盘消息 HWND；重复设置只替换同一 id。
        let timer = unsafe { SetTimer(Some(hwnd), DEADLINE_TIMER, millis, None) };
        if timer == 0 {
            return Err(HostError::Window(String::from(
                "SetTimer failed for the runtime deadline timer",
            )));
        }
        self.deadline_revision = revision;
        Ok(())
    }

    /// 截止定时器到达：先撤销一次性定时器，再让 runtime 重新核对并结算。
    ///
    /// 迟到、重复或旧目标上的消息只触发重新核对，不执行旧闭包；即时长按
    /// 菜单在 tick 后交回现有 `WM_CONTEXTMENU` 路径。
    pub(super) fn deadline_timer_fired(&mut self) {
        self.stop_deadline_timer();
        self.deadline_force_sync = true;
        let result = self.runtime.dispatch_tick();
        self.surface_turn_report(None, &result);
        if let Err(error) = ignore_expected_dispatch(result) {
            self.deferred_error.get_or_insert(error);
        }
        let keys: Vec<&'static str> = self.windows.keys().copied().collect();
        for key in keys {
            let _ = self.with_window(key, |host, window| {
                host.forward_long_press_menu(window);
                Ok(())
            });
        }
    }

    /// 逐窗口比较最新快照与瞬时重绘请求；只重绘确有变化的窗口。
    ///
    /// 运行时呈现版本没有变化时复用缓存快照：滚动、hover、pressed 与 caret
    /// 闪烁都是宿主瞬态，不重建运行时快照，也不复制它。
    pub(super) fn repaint_changed_windows(&mut self) -> Result<(), HostError> {
        for key in self.windows.keys().copied().collect::<Vec<_>>() {
            let Some(window) = self.windows.get(&key) else {
                continue;
            };
            let revision = self
                .runtime
                .presentation_revision_of(window.ctx)
                .unwrap_or(window.snapshot_revision);
            if window.last_snapshot.is_some() && window.snapshot_revision == revision {
                if window.paint_requested {
                    self.with_window(key, |host, window| host.render_cached(window))?;
                }
                continue;
            }
            let ctx = window.ctx;
            let requested = window.paint_requested;
            let snapshot = match self.runtime.presentation_of(ctx) {
                Ok(snapshot) => snapshot,
                // 隐藏窗口不呈现；保留 paint_requested，显示后再绘制。
                Err(_) => continue,
            };
            let unchanged = !requested
                && self
                    .windows
                    .get(&key)
                    .and_then(|window| window.last_snapshot.as_ref())
                    == Some(&snapshot);
            if unchanged {
                continue;
            }
            let composing = focused_composition(&snapshot);
            // 已确认要重绘才取发布单位：跳过帧不消费 delta，保留布局仍与
            // 运行时基线对应。
            let update = self.runtime.presentation_update_of(ctx).ok();
            let delta = update.as_ref().and_then(|update| update.delta().cloned());
            self.with_window(key, |host, window| {
                // 快照已在上面提交外部 reset；先让 OS IME 与运行时组合状态一致，
                // 再呈现这一帧。
                host.reconcile_ime_composition(window, composing);
                host.render_window(window, snapshot, delta)
            })?;
        }
        Ok(())
    }
}

impl WindowHost {
    /// 参数按窗口创建顺序排列：原生窗口、菜单、身份、surface、定时器与缓存
    /// 分属不同生命周期，拆成结构只会增加一次性装配的间接层。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        native: NativeWindow,
        menu: Option<WindowMenu>,
        ctx: WindowCtx,
        title: String,
        dcomp: DCompWindowState,
        backdrop_surface: Dx12Surface,
        backdrop_config: SurfaceConfig,
        surface: Dx12Surface,
        surface_config: SurfaceConfig,
        blink_timer: Option<usize>,
        scene_cache: SceneCache,
    ) -> Self {
        let accessibility = Arc::new(WindowAccessibility::new(
            native.hwnd,
            ctx.runtime_id(),
            ctx.activation_id(),
        ));
        Self {
            staged_resize_frame: None,
            offload: CompositorOffloadHost::new(),
            surface: Some(surface),
            backdrop_surface: Some(backdrop_surface),
            dcomp: Some(dcomp),
            surface_config,
            backdrop_config,
            backdrop_color: None,
            last_presented_geom: None,
            surface_needs_present: true,
            drop_target: None,
            native,
            menu,
            ctx,
            scene: None,
            scene_cache,
            paint: PaintCache::new(),
            persistent_target: PersistentTarget::new(),
            paint_region: false,
            #[cfg(test)]
            last_paint_region: None,
            pointer: None,
            pointer_buttons: zenui_runtime::PointerButtons::NONE,
            hover_pointer: None,
            active_pointer: None,
            hovered: None,
            drag_over: None,
            pressed: None,
            text_drag: None,
            cursor: Cursor::Default,
            release_capture: false,
            tracking_leave: false,
            keyboard_modality: false,
            last_runtime_focus_visible: false,
            access_keys_visible: false,
            pending_high_surrogate: None,
            char_suppression: None,
            window_focused: true,
            caret_visible: true,
            blink_timer,
            last_blink_node: None,
            motion_timer: None,
            vblank_active: false,
            in_size_move: false,
            last_ime_point: None,
            last_interaction_key: None,
            last_geom_sync: None,
            motion_clock: None,
            last_dark_title_bar: None,
            pre_rendered_for_show: false,
            close_requested: false,
            enabled: true,
            scroll_offset: 0,
            container_offsets: BTreeMap::new(),
            smooth_scroll: SmoothScrollTracker::new(),
            wheel: WheelScroll::from_system(),
            last_viewport: None,
            env_generation: 0,
            interaction: InteractionPaths::default(),
            hover_convergence: HoverConvergence::new(),
            preserve_press_on_next_rebuild: false,
            scrollbar_drag: None,
            pending_scroll_events: Vec::new(),
            reveal_requested: false,
            reveal_node: None,
            defer_row_window_sync: false,
            paint_requested: true,
            last_snapshot: None,
            committed_snapshot: None,
            snapshot_revision: 0,
            title,
            accessibility,
            uia_active: cfg!(test),
            a11y_suppressed: false,
            accessibility_ids: RefCell::new(AccessibilityIds::new()),
            a11y_published_meta: RefCell::new(None),
            #[cfg(test)]
            os_composition: None,
            #[cfg(test)]
            ime_cancel_notifications: 0,
            #[cfg(test)]
            foreground: None,
            #[cfg(test)]
            test_pointer: None,
        }
    }

    pub(super) fn kill_timer(&self) {
        if let Some(timer) = self.blink_timer {
            // 安全：定时器属于本窗口；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), timer);
            }
        }
        if let Some(timer) = self.motion_timer {
            // 安全：定时器属于本窗口；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), timer);
            }
        }
    }

    /// 窗口是否存在活动按压、捕获或拖动会话。
    pub(super) fn has_active_pointer(&self) -> bool {
        self.active_pointer.is_some()
            || self.scrollbar_drag.is_some()
            || self.text_drag.is_some()
            || self.pressed.is_some()
    }

    /// 窗口当前活动按压/拖动会话的归属 `pointer_id`；空闲时返回 `None`。
    pub(super) fn active_pointer_id(&self) -> Option<u32> {
        self.active_pointer
            .map(|active| active.id)
            .or_else(|| self.scrollbar_drag.map(|drag| drag.pointer_id))
            .or_else(|| self.text_drag.map(|drag| drag.pointer_id))
            .or_else(|| self.pressed.map(|_| PointerIdentity::MOUSE.id))
    }

    /// 指针瞬态在隐藏、禁用或销毁后不能残留。
    pub(super) fn clear_pointer_transients(&mut self) {
        self.pointer = None;
        self.pointer_buttons = zenui_runtime::PointerButtons::NONE;
        self.hover_pointer = None;
        self.active_pointer = None;
        self.hovered = None;
        self.pressed = None;
        self.text_drag = None;
        self.cursor = Cursor::Default;
        self.scrollbar_drag = None;
        self.release_capture = false;
        self.tracking_leave = false;
        self.hover_convergence.reset();
    }
}
