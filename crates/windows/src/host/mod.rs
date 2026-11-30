use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::c_void;
use std::fmt;
use std::mem::size_of;
use std::num::NonZeroIsize;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_BTNFACE, COLOR_BTNHIGHLIGHT, COLOR_BTNSHADOW, COLOR_GRAYTEXT,
    COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWFRAME, COLOR_WINDOWTEXT,
    ClientToScreen, EndPaint, GetSysColor, PAINTSTRUCT, SYS_COLOR_INDEX, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{
    HCF_HIGHCONTRASTON, HIGHCONTRASTW, IRawElementProviderSimple, UiaReturnRawElementProvider,
    UiaRootObjectId,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, CPS_CANCEL, GCS_COMPSTR,
    GCS_RESULTSTR, IME_COMPOSITION_STRING, ImmGetCompositionStringW, ImmGetContext, ImmNotifyIME,
    ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow, NI_COMPOSITIONSTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetCapture, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE,
    VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_PROCESSKEY, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::NIN_SELECT;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CheckMenuItem, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, EnableMenuItem, GWLP_USERDATA, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetMenu, GetMenuItemCount, GetMenuItemID, GetMessageW,
    GetWindowLongPtrW, HACCEL, HICON, HMENU, IDC_ARROW, IDI_APPLICATION, IsIconic, IsZoomed,
    KillTimer, LoadCursorW, LoadIconW, MF_BYCOMMAND, MF_CHECKED, MF_ENABLED, MF_GRAYED,
    MF_UNCHECKED, MSG, PM_REMOVE, PeekMessageW, PostMessageW, RegisterClassExW,
    RegisterWindowMessageW, SC_CLOSE, SPI_GETHIGHCONTRAST, SPI_GETWHEELSCROLLLINES, SW_HIDE,
    SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateAcceleratorW, TranslateMessage,
    WINDOW_EX_STYLE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY,
    WM_DPICHANGED, WM_ENTERMENULOOP, WM_GETDPISCALEDSIZE, WM_GETOBJECT, WM_IME_CHAR,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_INITMENU,
    WM_INITMENUPOPUP, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_PAINT, WM_SETTINGCHANGE, WM_SIZE,
    WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_POPUP,
};

use windows::core::{HSTRING, w};
use zenui_host::{
    ClipboardProvider, ContextMenuPresenter, ContextMenuRequest, FileDialogPresenter, HostWindowId,
    ProviderError, SystemPreferences, SystemPreferencesProvider, TrayIcon, TrayIconRequest,
    TrayMenuRequest, TrayPresenter, TrayTooltipRequest,
};
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::prelude::*;

use crate::accessibility::{
    self, AccessibilityIds, AccessibilityTree, ProviderAction, ScrollCommand, UiAction,
    UiActionRequest, WindowAccessibility,
};
use crate::clipboard::{NativeClipboard, single_line_text};
use crate::context_menu::NativeContextMenuPresenter;
use crate::drag_drop::{DragDropError, DropRegistration, should_register};
use crate::file_dialog::NativeFileDialog;
use crate::host_id::to_anchor;
use crate::menus::{MenuError, NativeAccelerator, NativeMenu};
use crate::ole::{OleApartment, OleError};
use crate::shortcuts::{EditorAction, accelerator_is_shadowed, editor_shortcut};
use crate::tray::NativeTrayPresenter;
use zenui_render::{
    GpuRenderer, HighContrastColors, InteractionPaths, Point, Rect, RenderPalette,
    RenderTargetConfig, Scene, SceneCache, SceneEnv, SceneRowBand, Scrollbar, TextAssets, Viewport,
    Visual, wgpu,
};

mod dialog;
mod gpu;
mod input;
mod preferences;
mod scroll;
mod window;

use crate::host::preferences::{
    bump_env_generation, high_contrast_colors, palette_for, scene_env, system_wheel_lines,
};

#[cfg(test)]
use crate::host::dialog::file_dialog_ole_error;
use crate::host::gpu::{DeviceLossSignal, LossPhase};
pub use crate::host::gpu::{DeviceLostError, GpuAdapterInfo};
#[cfg(test)]
use crate::host::gpu::{MAX_RECOVERY_ATTEMPTS, viewport_scale_changed};
use crate::host::input::CharSuppression;
use crate::host::input::ignore_expected_dispatch;
pub(crate) use crate::host::input::post_drop_drain;
#[cfg(test)]
use crate::host::input::{ImeRequest, ime_candidate_point, ime_request, pointer_point};
#[cfg(test)]
use crate::host::preferences::{WHEEL_PAGESCROLL, sample_system_preferences, wheel_lines_from};
use crate::host::scroll::{WheelLines, WheelScroll};
#[cfg(test)]
use crate::host::scroll::{
    page_step, percent_offset, reveal_offset, scroll_target, scrollbar_drag_offset,
};
#[cfg(test)]
use crate::host::window::blinked;

/// 宿主私有的窗口消息注册表；其他模块不得自行定义 `WM_APP + N`。
mod host_message {
    use windows::Win32::UI::WindowsAndMessaging::WM_APP;

    /// worker 唤醒；任一存活窗口收到后交付全部 worker 结果。
    pub(super) const WAKE: u32 = WM_APP + 1;
    /// 设备丢失恢复请求；回调与失败尝试的重试都投递它。
    pub(super) const DEVICE_LOSS: u32 = WM_APP + 2;
    /// 辅助技术动作请求，保留给 UIA 工单。
    pub(super) const UIA_ACTION: u32 = WM_APP + 3;
    /// 托盘回调；托盘 HWND 在窗口过程里使用自己的路由分支。
    pub(super) const TRAY_CALLBACK: u32 = WM_APP + 4;
    /// OLE drop target 已把文件路径排入窗口队列。
    pub(super) const DROP: u32 = WM_APP + 5;
    /// 交付重驱动；一轮交付达到上限后把剩余就绪 step 交回消息循环。
    pub(super) const REDRIVE: u32 = WM_APP + 6;

    /// 注册表全集；窗口过程与 `handle_message` 显式认领它们，保留值不会落入
    /// 窗口输入路由。
    pub(super) const ALL: [u32; 6] = [WAKE, DEVICE_LOSS, UIA_ACTION, TRAY_CALLBACK, DROP, REDRIVE];
}

/// `NIN_KEYSELECT`；windows crate 只生成了相邻的 `NIN_SELECT`。
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;

/// 唤醒窗口的 UI 线程以执行排队的辅助技术动作。
///
/// provider 线程只入队；投递失败时入队方撤回动作并向 UIA 报告不可用。
pub(crate) fn post_uia_action(hwnd: HWND) -> bool {
    // 安全：HWND 由窗口条目持有；消息只排队，不跨线程解引用。
    unsafe { PostMessageW(Some(hwnd), host_message::UIA_ACTION, WPARAM(0), LPARAM(0)).is_ok() }
}

/// 一个宿主回合里最多交付的轮数。轮与轮之间结算请求；就绪状态由结算或
/// continuation 新登记产生。达到上限时剩余 step 走私有重驱动消息，消息循环
/// 先处理输入与唤醒，不会被无界的任务链饿死。
const MAX_DELIVERY_ROUNDS: usize = 8;

/// 宿主公开的一条可恢复诊断。
///
/// 宿主自身的说明与运行时开发诊断共用这条队列；运行时诊断在产生它的窗口
/// turn 或生命周期动作结束时排入，`window` 记录产生时的目录键。任务交付、
/// 宿主接管前的挂载与没有单一窗口的宿主说明为 `None`；窗口请求结算里的
/// `Show`/`Hide`/`Close` 由运行时带上目标或来源窗口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostDiagnostic {
    window: Option<&'static str>,
    kind: HostDiagnosticKind,
}

impl HostDiagnostic {
    /// 记录诊断时关联的窗口目录键；诊断不属于任何单一窗口时为 `None`
    /// （任务交付、宿主接管前的挂载等）。
    pub const fn window(&self) -> Option<&'static str> {
        self.window
    }

    /// 诊断类别与载荷。
    pub const fn kind(&self) -> &HostDiagnosticKind {
        &self.kind
    }

    /// 宿主说明文本；运行时诊断返回 `None`。
    pub fn note(&self) -> Option<&str> {
        self.kind.note()
    }

    /// 运行时诊断载荷；宿主说明返回 `None`。
    pub fn runtime(&self) -> Option<&RuntimeDiagnostic> {
        self.kind.runtime()
    }

    fn note_diagnostic(window: Option<&'static str>, message: String) -> Self {
        Self {
            window,
            kind: HostDiagnosticKind::Note(message),
        }
    }

    fn runtime_diagnostic(window: Option<&'static str>, diagnostic: RuntimeDiagnostic) -> Self {
        Self {
            window,
            kind: HostDiagnosticKind::Runtime(diagnostic),
        }
    }
}

/// [`HostDiagnostic`] 的类别。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostDiagnosticKind {
    /// 宿主自身的可恢复诊断；文本自包含，窗口键另见 [`HostDiagnostic::window`]。
    Note(String),
    /// 运行时开发诊断：`NonWindowedFor`、`StaleSource`、`CleanupPanicked`、
    /// `MemoValueBinding`（后者的 `suggestion()` 给出 Signal 写法），以及
    /// 排队窗口/会话请求的 `WindowRequestFailed` 与
    /// `CloseConfirmationNotShown`。
    ///
    /// `RuntimeDiagnostic` 实现 `Display`，输出自包含的英文开发者消息；
    /// `MemoValueBinding` 的修复建议附在消息末尾，与 `suggestion()` 同源。
    Runtime(RuntimeDiagnostic),
}

impl HostDiagnosticKind {
    /// 宿主说明文本；运行时诊断返回 `None`。
    pub fn note(&self) -> Option<&str> {
        match self {
            Self::Note(message) => Some(message),
            Self::Runtime(_) => None,
        }
    }

    /// 运行时诊断载荷；宿主说明返回 `None`。
    pub fn runtime(&self) -> Option<&RuntimeDiagnostic> {
        match self {
            Self::Runtime(diagnostic) => Some(diagnostic),
            Self::Note(_) => None,
        }
    }
}

/// 打开宿主的进程级选项；每个窗口的标题与尺寸来自窗口目录。
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// 是否在 `run` 时显示已打开的窗口；隐藏模式供 CI smoke 使用。
    pub visible: bool,
    /// 应用的初始外观。
    pub appearance: Appearance,
    /// 固定字体与分词语料；`None` 沿用系统字体集合。
    pub text_assets: Option<TextAssets>,
    /// 初始系统偏好；`None` 时可见宿主采样当前系统，隐藏宿主使用默认值。
    pub system_preferences: Option<SystemPreferences>,
}

impl HostConfig {
    /// 显示所有已打开的窗口。
    pub const fn visible() -> Self {
        Self {
            visible: true,
            appearance: Appearance::Light,
            text_assets: None,
            system_preferences: None,
        }
    }

    /// 创建窗口与 surface，但不调用 `ShowWindow`；供隐藏 smoke 使用。
    pub const fn hidden() -> Self {
        Self {
            visible: false,
            appearance: Appearance::Light,
            text_assets: None,
            system_preferences: None,
        }
    }

    /// 设置初始应用外观。
    pub const fn with_appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = appearance;
        self
    }

    /// 使用应用提供的字体与分词语料；无效资产让 [`Host::open`] 在创建窗口前失败。
    #[must_use]
    pub fn with_text_assets(mut self, assets: TextAssets) -> Self {
        self.text_assets = Some(assets);
        self
    }

    /// 使用指定的系统偏好，而不是在可见宿主启动时采样。
    ///
    /// 隐藏宿主默认使用 [`SystemPreferences::default`]，不读取真实系统设置。
    pub const fn with_system_preferences(mut self, preferences: SystemPreferences) -> Self {
        self.system_preferences = Some(preferences);
        self
    }
}

/// 一帧 BGRA8 像素；行已紧凑排列。
#[derive(Clone, Debug)]
pub struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Frame {
    /// 物理像素宽度。
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// 物理像素高度。
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// 紧凑的 BGRA 字节。
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// 读取一个 BGRA 像素。
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels
            .get(index..index + 4)
            .and_then(|pixel| pixel.try_into().ok())
    }
}

/// worker 与 UI 线程共享的唤醒状态。
///
/// 至多一条消息在途：第一个唤醒登记 `pending` 并向当前 `target` 投递，其余
/// 唤醒合并；关闭后不再投递。runtime 只有一个唤醒回调，所以合并标志与投递
/// 目标属于宿主，而不是某个窗口；窗口增删时宿主更新 `target`。
struct WakeState {
    pending: AtomicBool,
    closed: AtomicBool,
    /// 当前接收 `WM_APP + 1` 的 HWND 值；零表示没有可投递的窗口。
    target: AtomicIsize,
}

impl WakeState {
    fn new() -> Self {
        Self {
            pending: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            target: AtomicIsize::new(0),
        }
    }

    /// 若没有在途唤醒则登记并返回 `true`；否则本次唤醒合并进已有消息。
    fn claim(&self) -> bool {
        !self.pending.swap(true, Ordering::SeqCst)
    }

    /// 宿主已处理或放弃这条唤醒，下一次唤醒需要重新投递。
    fn observed(&self) {
        self.pending.store(false, Ordering::SeqCst);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    /// 更新唤醒目标；返回目标是否真的改变。
    fn set_target(&self, hwnd: Option<HWND>) -> bool {
        let previous = self
            .target
            .swap(hwnd.map_or(0, |hwnd| hwnd.0 as isize), Ordering::SeqCst);
        previous != self.target.load(Ordering::SeqCst)
    }

    fn is_pending(&self) -> bool {
        self.pending.load(Ordering::SeqCst)
    }

    fn target(&self) -> Option<HWND> {
        let value = self.target.load(Ordering::SeqCst);
        (value != 0).then_some(HWND(value as *mut core::ffi::c_void))
    }
}

/// `add_window` 的结果；设备在重建期间又丢失时把请求留到下一次同步。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowAdd {
    Added,
    Deferred,
}

/// 一个窗口的原生菜单栏与同一代快捷键表。
///
/// 两者共享命令 id 映射与 activation 生命周期：窗口关闭时一起释放，重新打开
/// 必须从新的目录声明重建。
struct WindowMenu {
    menu: NativeMenu,
    accelerator: Option<NativeAccelerator>,
}

impl WindowMenu {
    fn build(menu: NativeMenu) -> Result<Self, MenuError> {
        let accelerator = NativeAccelerator::build(&menu)?;
        Ok(Self { menu, accelerator })
    }

    fn command(&self, id: u16) -> Option<&MenuCommand> {
        self.menu.command(id)
    }

    fn accelerator(&self) -> Option<&NativeAccelerator> {
        self.accelerator.as_ref()
    }
}

/// 一个窗口的全部宿主状态；`Host` 为每个存活窗口持有一个条目。
struct WindowHost {
    // 字段顺序是安全约束：surface 必须先于 HWND 释放，因为它的安全契约
    // 要求创建 surface 的 HWND 在 surface 存活期间保持有效。
    surface: Option<wgpu::Surface<'static>>,
    surface_config: wgpu::SurfaceConfiguration,
    /// 可见且有 `on_drop` 的窗口的 OLE drop target；在 HWND 销毁前撤销。
    drop_target: Option<DropRegistration>,
    native: NativeWindow,
    /// 命令 id 映射、菜单句柄与同一代快捷键表；随着窗口条目一起释放。
    menu: Option<WindowMenu>,
    ctx: WindowCtx,
    scene: Option<Scene>,
    pointer: Option<Point>,
    /// 本次按压的点击计数；双击消息置 2，松开激活读取后复位。
    click_count: u8,
    /// 本次按压的原始命中节点；capture/bubble 从它开始。
    pressed_hit: Option<NodeId>,
    hovered: Option<NodeId>,
    pressed: Option<NodeId>,
    /// 本次按压解析到的 dblclick 目标；与 `pressed` 分开保存，单击路径不受影响。
    ///
    /// 只有 `on:dblclick` 的元素没有普通 click 目标，松开时由它兜底；它不参与
    /// hover/按压视觉与交互路径，避免改变普通元素的单击外观。
    pressed_dblclick: Option<NodeId>,
    release_capture: bool,
    tracking_leave: bool,
    keyboard_modality: bool,
    pending_high_surrogate: Option<u16>,
    /// 被用户 keydown 消费/跳过默认后，等待丢弃的同一次按键的 WM_CHAR。
    char_suppression: Option<CharSuppression>,
    caret_visible: bool,
    blink_timer: Option<usize>,
    close_requested: bool,
    /// 原生 HWND 是否启用；待决关闭的父窗口保持禁用，直到 Deny。
    enabled: bool,
    /// 当前 activation 采用的逻辑像素滚动偏移；关闭后随 activation 释放。
    scroll_offset: i32,
    /// 滚轮累积器与锚点；行数设置在 activation 内缓存。
    wheel: WheelScroll,
    /// 最近一次构建的逻辑 viewport；resize/DPI 变化时丢弃滚轮 residue。
    last_viewport: Option<Viewport>,
    /// 每个窗口独立的呈现环境代际；系统偏好、DPI、滚动与焦点 modality
    /// 变化时递增。它不是树 revision，也不进入快照。
    env_generation: u64,
    /// 最近一次场景构建使用的交互路径；路径变化时推进 generation。
    interaction: InteractionPaths,
    /// 滚动触发的本次帧（首遍与行窗口第二遍）只更新 hover，不清除
    /// capture-based 的按压目标；在场景提交后复位。
    preserve_press_on_next_rebuild: bool,
    /// 滚动条 thumb 拖动中指针相对 thumb 顶部的逻辑偏移；捕获与它同生共死。
    scrollbar_drag: Option<f32>,
    /// 下一次构建前把聚焦元素或 caret 显露到视口内；显式滚动会清除它。
    reveal_requested: bool,
    /// 环境偏好驱动的重绘跳过行窗口同步，直到滚动、尺寸或行带结构变化。
    ///
    /// 文本缩放与 DPI 改变 `em` 行高，重新计算窗口会卸载窗口外行并丢失本地
    /// 编辑状态；ADR-0022 要求这些偏好不推进树 revision。绘制与输入路径都
    /// 比较行带元数据来判断结构变化，焦点与编辑值变化不会提前重算窗口。
    defer_row_window_sync: bool,
    /// 指针、按压、模态或 caret 等瞬时状态变化需要重绘；它们不进入快照。
    ///
    /// 只有成功呈现才清除；`Timeout` / `Occluded` / `Lost` 与零尺寸保留它，
    /// 下一次绘制重试同一份 damage。
    paint_requested: bool,
    /// 最近一次构建的呈现快照；未变化的窗口跳过重绘。
    ///
    /// 场景构建发生在获取 surface 图像之前，所以跳过的帧可能让这里比屏幕上
    /// 的帧更新；只有成功呈现才提交 `scene`。
    last_snapshot: Option<PresentationSnapshot>,
    /// `last_snapshot` 对应的运行时呈现版本；只在同步快照缓存时前进。
    snapshot_revision: u64,
    /// 目录标题；UIA 根节点的名称。
    title: String,
    /// 当前发布的可访问性树；provider 通过弱引用解析，随窗口条目一起释放。
    accessibility: Arc<WindowAccessibility>,
    /// UIA 运行时 ID 分配器；与发布树一起更新。
    accessibility_ids: AccessibilityIds,
    /// 测试注入的 OS 组合状态；真实宿主读取 HIMC 的组合串长度。
    #[cfg(test)]
    os_composition: Option<bool>,
    /// 测试期计入的 `ImmNotifyIME` 取消次数；真实宿主只调用系统 API。
    #[cfg(test)]
    ime_cancel_notifications: usize,
    /// 测试期代替 `GetForegroundWindow`；隐藏窗口无法成为前台窗口。
    #[cfg(test)]
    foreground: Option<bool>,
}

impl WindowHost {
    const fn hwnd(&self) -> HWND {
        self.native.hwnd
    }
}

/// 提交场景并整体替换窗口的可访问性树。
///
/// 树与场景来自同一份快照，因此名称、状态和边界始终对应屏幕上这一帧。
/// 所有呈现路径都经这里提交，避免新增路径只更新其中一个发布物。
fn commit_scene(
    host: &Host,
    window: &mut WindowHost,
    snapshot: &PresentationSnapshot,
    scene: Scene,
) {
    // 隐藏或已请求关闭的窗口不发布可访问性树。守卫放在所有提交路径共用的
    // 这里，缓存重绘等路径不会在清除之后重新发布。
    if window.close_requested || !host.runtime.window_visible(window.ctx) {
        window.accessibility.clear();
    } else {
        let tree = accessibility::build_tree(
            snapshot,
            &scene,
            &window.title,
            window.enabled,
            &mut window.accessibility_ids,
        );
        window.accessibility.publish(tree, snapshot.revision());
    }
    window.scene = Some(scene);
}

/// 测试期渲染计数；空闲窗口不应重建场景或呈现（caret 闪烁只呈现缓存场景）。
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RenderCounters {
    scene_builds: usize,
    presents: usize,
}

/// 可恢复诊断的保留上限；最旧的先丢弃。
const DIAGNOSTIC_LIMIT: usize = 32;

/// Win32 宿主：一个 Runtime、一个消息循环，每个存活窗口一个 HWND/Surface/Scene。
pub struct Host {
    runtime: Runtime,
    _instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: GpuRenderer,
    renderer_target: RenderTargetConfig,
    /// 消息循环重复构建场景时复用未变化的文本 layout。
    scene_cache: SceneCache,
    format: wgpu::TextureFormat,
    hinstance: HINSTANCE,
    /// runtime 只安装一个唤醒回调；合并标志与当前投递目标都属于整条交付通道。
    wake: Arc<WakeState>,
    windows: BTreeMap<&'static str, WindowHost>,
    /// HWND 值到目录键的路由表；窗口销毁时同步移除。
    hwnds: BTreeMap<isize, &'static str>,
    /// 最近一次同步看到的窗口修订号。
    revision: u64,
    /// 隐藏模式只创建 native 窗口，不调用 `ShowWindow`。
    show_windows: bool,
    /// 宿主当前采用的 Windows 系统偏好；可见宿主在启动与设置变化时采样。
    system_preferences: SystemPreferences,
    /// 系统偏好采样 seam；默认是原生实现，测试与嵌入方可以替换。
    preferences_provider: Box<dyn SystemPreferencesProvider>,
    /// 测试注入的设置变化采样；真实宿主直接读取系统。
    #[cfg(test)]
    settings_sample: Option<SystemPreferences>,
    /// 仅在 `run`/`pump` 派发期间指向 self；窗口过程通过 GWLP_USERDATA 取回宿主。
    dispatching: Option<*mut Host>,
    /// 宿主正在执行借出动作；此时的同步窗口消息不得再次进入窗口过程。
    routing_suppressed: bool,
    /// 设备丢失后的一次恢复正在进行，避免递归重建。
    recovering: bool,
    /// 当前设备代的丢失信号；wgpu 回调与宿主之间只通过它通信。
    loss: Arc<DeviceLossSignal>,
    /// 丢失信号的处理阶段；重建后仍需第一次成功呈现。
    loss_phase: LossPhase,
    /// 设备代际；每次新 device 递增，旧回调按它淘汰。
    device_generation: u64,
    /// 下一个待安装的设备代际；每次安装回调时前进，失败的 staging 也消耗一个，
    /// 避免被丢弃设备的迟到回调命中后来发布的设备。
    next_device_generation: u64,
    /// `AwaitingPresent` 对应的丢失序号；呈现只清除同一序号的信号。
    loss_epoch: u64,
    /// 本次恢复开始后是否已经成功呈现过一帧。
    presented_since_rebuild: bool,
    /// 本轮丢失事件已经消耗的恢复尝试次数；完整证明性呈现后归零。
    recovery_attempts: u32,
    /// 最近一次重建尝试拿到的适配器；失败时用于终止错误。
    attempt_adapter: Option<GpuAdapterInfo>,
    /// 达到尝试上限后的终止错误；存在时不再创建设备。
    latched_loss: Option<DeviceLostError>,
    /// 测试注入的 surface 状态队列；只存在于测试构建。
    #[cfg(test)]
    forced_surface_statuses: std::collections::VecDeque<wgpu::CurrentSurfaceTexture>,
    /// 测试期场景构建与呈现次数；真实宿主不需要这组计数。
    #[cfg(test)]
    counters: RenderCounters,
    /// 测试注入的重建失败次数；只存在于测试构建。
    #[cfg(test)]
    injected_rebuild_failures: usize,
    /// 窗口过程不能返回错误；消息循环在派发后取走并返回。
    deferred_error: Option<HostError>,
    /// 可恢复的宿主诊断与运行时开发诊断；致命错误仍走 `deferred_error`。
    diagnostics: Vec<HostDiagnostic>,
    /// 关闭协议改变了焦点/启用状态，消息循环在下次同步后重定向前台。
    focus_after_sync: bool,
    /// 输入路径同步结算了 close epoch（确认窗口的 Escape），派发结束后要重驱动
    /// 被挂起的交付。结算不在请求队列里，`settle_requests` 看不到它。
    redrive_after_input: bool,
    /// 重驱动正在执行；嵌套的请求结算不得再次进入。
    redriving_deliveries: bool,
    /// 测试或嵌入方注入的文件选择器；`None` 时使用原生对话框或 Unsupported。
    file_dialog_presenter: Option<Box<dyn FileDialogPresenter>>,
    /// 原生弹窗期间拒绝替换 presenter；只在 UI 线程读写。
    file_dialog_active: bool,
    /// 窗口级上下文菜单 presenter；隐藏模式默认没有，避免 CI 打开原生弹窗。
    context_menu_presenter: Option<Box<dyn ContextMenuPresenter>>,
    /// 上下文菜单弹窗正在展示；期间的菜单初始化不属于窗口菜单栏。
    context_menu_active: bool,
    /// 应用托盘；隐藏模式也保留自己的顶层 HWND 以接住回调广播。
    tray: Option<TrayHost>,
    /// 可见宿主默认安装原生 presenter；隐藏模式由测试注入。
    tray_presenter: Option<Box<dyn TrayPresenter>>,
    /// Explorer 重建通知区域时广播的注册消息；0 表示没有声明托盘。
    taskbar_created: u32,
    /// 宿主剪贴板 seam；可见宿主安装原生 provider，隐藏宿主默认没有。
    clipboard: Option<Box<dyn ClipboardProvider>>,
    /// OLE 初始化失败的稳定原因；避免每次请求重试并保留显式错误。
    ole_error: Option<OleError>,
    /// 必须最后声明：最后一个字段最后释放，OLE 生命周期覆盖 presenter。
    ole: Option<OleApartment>,
}

impl Host {
    /// 指定窗口当前已提交的呈现描述；嵌入方与测试可据此按 Node ID 或标签定位。
    ///
    /// 场景几何与 `scene(key)` 使用同一份快照；隐藏窗口和已关闭窗口返回错误。
    pub fn presentation(&self, key: &str) -> Result<PresentationSnapshot, HostError> {
        let ctx = self.window_ctx(key)?;
        self.runtime
            .presentation_of(ctx)
            .map_err(HostError::Snapshot)
    }

    /// 安装或替换剪贴板 provider。
    ///
    /// 可见宿主默认安装原生 `CF_UNICODETEXT` provider；隐藏宿主默认没有，
    /// 因此 CI 不触碰系统剪贴板。读失败、写失败与 provider panic 都被宿主
    /// 当作静默无操作，不产生 [`HostError`]。
    pub fn set_clipboard_provider(&mut self, provider: impl ClipboardProvider + 'static) {
        self.clipboard = Some(Box::new(provider));
    }

    /// 替换窗口级上下文菜单 presenter。
    ///
    /// 隐藏宿主默认没有 presenter，因此 CI 不会打开原生弹窗；测试或嵌入方可以
    /// 注入 fake 来记录请求并返回命令。presenter 在菜单关闭后归还宿主。弹窗由
    /// 本线程的模态循环持有，调用方无法在展示期间取得 `&mut Host`，因此不需要
    /// 运行时拒绝替换。
    pub fn set_context_menu_presenter(&mut self, presenter: impl ContextMenuPresenter + 'static) {
        self.context_menu_presenter = Some(Box::new(presenter));
    }

    /// 替换托盘 presenter；隐藏宿主不会自动安装原生通知区域。
    ///
    /// 已声明的托盘在安装时立即收到一次图标添加与 tooltip 更新；替换已有
    /// presenter 时先移除旧图标。隐藏测试可以用 fake 记录这些调用，CI 不会
    /// 触碰真实通知区域。没有托盘声明时只保存 presenter，不产生 shell 调用。
    ///
    /// # Errors
    ///
    /// presenter 的添加、tooltip 或移除失败都映射为 [`HostError::TrayPresenter`]；
    /// 旧 presenter 的移除失败按尽力而为忽略，新 presenter 仍会添加一次。
    /// presenter panic 也映射为 [`HostError::TrayPresenter`]。
    pub fn set_tray_presenter(
        &mut self,
        presenter: impl TrayPresenter + 'static,
    ) -> Result<(), HostError> {
        let presenter: Box<dyn TrayPresenter> = Box::new(presenter);
        let mut previous = self.tray_presenter.replace(presenter);
        let added_hwnd = self
            .tray
            .as_mut()
            .and_then(|tray| std::mem::take(&mut tray.added).then_some(tray.window.hwnd));
        if let (Some(previous), Some(hwnd)) = (previous.as_mut(), added_hwnd) {
            // 旧 presenter 的移除是尽力而为；新 presenter 仍要添加一次。
            let _ = tray_presenter_call(|| previous.remove(to_anchor(hwnd)));
        }
        self.sync_tray()
    }

    /// 创建托盘 HWND、共享图标与注册消息，并在可见宿主安装原生 presenter。
    fn install_tray(&mut self) -> Result<(), HostError> {
        let Some(spec) = self.runtime.tray() else {
            return Ok(());
        };
        // 安全：只注册系统广播消息，不解引用指针。
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        if taskbar_created == 0 {
            return Err(HostError::Tray(String::from(
                "RegisterWindowMessageW(TaskbarCreated) failed",
            )));
        }
        let window = TrayMessageWindow::new(self.hinstance)?;
        // 安全：系统共享图标；presenter 与宿主都不销毁它。
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }
            .map_err(|error| HostError::Tray(error.to_string()))?;
        self.tray = Some(TrayHost {
            window,
            spec,
            icon,
            added: false,
        });
        self.taskbar_created = taskbar_created;
        if self.show_windows {
            self.tray_presenter = Some(Box::new(NativeTrayPresenter));
        }
        self.present_tray_add()
    }

    /// 让当前 presenter 添加图标并更新 tooltip；没有 presenter 时什么也不做。
    fn present_tray_add(&mut self) -> Result<(), HostError> {
        let (Some(tray), Some(presenter)) = (self.tray.as_mut(), self.tray_presenter.as_mut())
        else {
            return Ok(());
        };
        tray_presenter_call(|| {
            presenter.add(TrayIconRequest::new(
                to_anchor(tray.window.hwnd),
                TrayIcon::new(tray.icon),
                host_message::TRAY_CALLBACK,
            ))
        })?;
        tray.added = true;
        tray_presenter_call(|| {
            presenter.update(TrayTooltipRequest::new(
                to_anchor(tray.window.hwnd),
                tray.spec.tooltip(),
            ))
        })
    }

    /// 移除图标；移除成功后才清除 added，失败留给下一次同步或析构重试。
    fn remove_tray_icon(&mut self) {
        let Some(tray) = self.tray.as_ref() else {
            return;
        };
        if !tray.added {
            return;
        }
        let anchor = to_anchor(tray.window.hwnd);
        let removed = self
            .tray_presenter
            .as_mut()
            .is_none_or(|presenter| tray_presenter_call(|| presenter.remove(anchor)).is_ok());
        if removed && let Some(tray) = self.tray.as_mut() {
            tray.added = false;
        }
    }

    /// 会话结束时移除图标；常驻会话保留图标，并可在零窗口时恢复 primary。
    fn sync_tray(&mut self) -> Result<(), HostError> {
        if self.tray.is_none() {
            return Ok(());
        }
        if !self.session_running() {
            self.remove_tray_icon();
        } else if !self.tray.as_ref().is_some_and(|tray| tray.added) {
            self.present_tray_add()?;
        }
        Ok(())
    }

    /// Explorer 重建通知区域后重新添加图标；旧图标已随旧任务栏消失。
    fn re_add_tray(&mut self) -> Result<(), HostError> {
        let Some(tray) = self.tray.as_mut() else {
            return Ok(());
        };
        tray.added = false;
        self.present_tray_add()
    }

    fn is_tray_window(&self, hwnd: HWND) -> bool {
        self.tray
            .as_ref()
            .is_some_and(|tray| tray.window.hwnd == hwnd)
    }

    /// 托盘动作的窗口目标：可见焦点窗口优先，其次目录 primary，最后任一存活窗口。
    fn tray_target_window(&self) -> Option<WindowCtx> {
        let infos = self.runtime.windows();
        self.runtime
            .focused_window()
            .or_else(|| {
                let primary = self.runtime.primary_key()?;
                infos
                    .iter()
                    .find(|info| info.spec.key() == primary)
                    .map(|info| info.window)
            })
            .or_else(|| infos.first().map(|info| info.window))
    }

    /// 左键或键盘激活托盘：恢复焦点窗口；全部隐藏时恢复 primary。
    ///
    /// 只在 runtime 的窗口目录里选择目标，不重新打开已经关闭的窗口。原生显示
    /// 留给随后的同步阶段，避免在窗口过程里同步派发 `WM_SHOWWINDOW` 的重入；
    /// 已最小化的目标窗口是例外，恢复图标状态需要在同步前完成，且只在可见
    /// 宿主执行。
    fn restore_from_tray(&mut self) -> Result<(), HostError> {
        if !self.session_running() {
            return Ok(());
        }
        let key = self
            .tray_target_window()
            .map(|window| window.key())
            .or_else(|| {
                (self.runtime.session_policy() == SessionPolicy::StayResident)
                    .then(|| self.runtime.primary_key())
                    .flatten()
            });
        let Some(key) = key else {
            return Ok(());
        };
        // 托盘回调没有调用方可以接收错误；cleanup 通道的契约违反只记诊断，
        // 与排队窗口请求和会话动作的降级策略一致。其它打开失败仍是宿主错误。
        let result = self.runtime.show(key);
        // 恢复失败也先排空这次 show 产生的诊断，再返回错误。
        self.drain_runtime_diagnostics(Some(key));
        match result {
            Ok(_) => {}
            Err(WindowError::Creation(error)) => {
                self.note_window_diagnostic(key, format!("reactive creation rejected: {error}"));
                return Ok(());
            }
            Err(WindowError::Mount(error)) if cleanup_channel_error(&error) => {
                self.note_window_diagnostic(key, format!("tray restore failed: {error}"));
                return Ok(());
            }
            Err(error) => return Err(HostError::Open(error)),
        }
        // runtime 的 show 对已打开窗口只更新焦点；用户最小化的原生窗口要先
        // 恢复图标状态，否则点击托盘只会让一个仍最小化的窗口“获得焦点”。
        if self.show_windows
            && let Some(window) = self.windows.get(key)
        {
            let hwnd = window.hwnd();
            self.without_routing(None, |_| unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
            });
        }
        self.focus_after_sync = true;
        Ok(())
    }

    /// 从宿主取走一次右键菜单工作；菜单与 presenter 在展示期间离开宿主。
    fn begin_tray_menu(&mut self) -> Option<(Box<dyn TrayPresenter>, MenuSpec, Option<WindowCtx>)> {
        let menu = self.tray.as_ref()?.spec.menu().clone();
        let presenter = self.tray_presenter.take()?;
        Some((presenter, menu, self.tray_target_window()))
    }

    /// 菜单关闭后归还 presenter，并派发选中的托盘命令一次。
    ///
    /// presenter 只能返回托盘声明过的命令 id；未声明的 id 作为宿主错误上报。
    /// 菜单展示期间目标窗口关闭是正常竞态，不产生 stale 命令。
    fn finish_tray_menu(
        &mut self,
        presenter: Box<dyn TrayPresenter>,
        target: Option<WindowCtx>,
        result: Result<Option<&'static str>, HostError>,
    ) -> Result<(), HostError> {
        self.tray_presenter = Some(presenter);
        let Some(id) = result? else {
            return Ok(());
        };
        let result = self
            .runtime
            .dispatch_app_command(id, CommandSource::Tray, target);
        // 托盘命令是应用级命令；目标窗口存在时诊断仍关联到它。
        self.drain_runtime_diagnostics(target.map(|ctx| ctx.key()));
        match result {
            Ok(report) => {
                self.surface_report(target.map(|ctx| ctx.key()), &report);
                if report.reveal().needs_reveal()
                    && let Some(target) = target
                    && let Some(entry) = self.windows.get_mut(target.key())
                {
                    entry.reveal_requested = true;
                }
                Ok(())
            }
            Err(CommandError::Stale) => Ok(()),
            Err(error) => Err(HostError::Command(error)),
        }
    }

    /// 取走自上次调用以来的可恢复诊断；每次调用清空队列。致命错误仍通过
    /// [`Host::run`] / [`Host::pump`] 返回。
    ///
    /// 行工厂拒绝新的行窗口、行带失效等刷新失败记录在这里：宿主保留
    /// 已提交场景并继续运行（运行时已经把请求回滚到旧窗口）。运行时诊断
    /// （`NonWindowedFor`、`StaleSource`、`CleanupPanicked`、`MemoValueBinding`，
    /// 以及排队窗口/会话请求的 `WindowRequestFailed` 与
    /// `CloseConfirmationNotShown`）在产生它的 turn
    /// 或生命周期动作结束时追加：运行时只为生命周期动作记录归属（`show`
    /// 挂载、`hide`、关闭与确认协议）；输入/绘制、`WM_CLOSE`/`SC_CLOSE`、
    /// 托盘命令、上下文菜单命令与文件对话框结果等窗口 turn 内的刷新诊断
    /// 没有运行时归属，由宿主在排空时用该 turn 的窗口键补齐。任务交付、
    /// 宿主接管前的挂载与没有单一窗口的宿主说明为 `None`。失败的生命周期
    /// 调用（`show`/`hide`/`close`、托盘恢复）也在错误返回前排空，诊断不会
    /// 留给后续 turn。队列最多保留
    /// 32 条，最旧的先丢弃；丢弃是静默的，不经过错误通道。
    pub fn take_diagnostics(&mut self) -> Vec<HostDiagnostic> {
        std::mem::take(&mut self.diagnostics)
    }

    /// 交付已排队的 worker 结果，并只重绘快照确实变化的窗口。
    ///
    /// 每条唤醒消息都会交付全部已排队结果，因此多次完成只产生一次重绘；
    /// 应用级结果在最后一个窗口关闭后仍可驱动共享模型，但不再有任何重绘。
    fn deliver_tasks(&mut self) -> Result<(), HostError> {
        // 这条消息对应已经完成的结果；先释放合并标志，交付期间到达的完成
        // 会重新投递一条唤醒，不会被吞掉。重驱动路径不经过这里。
        self.wake.observed();
        self.drive_and_settle()
    }

    /// 交付已就绪的结果，并在请求结算解除关闭确认后重驱动被延迟的交付。
    ///
    /// 一次 Deny 可能让本批次没有机会运行的 step 重新可交付；它们已经有完成
    /// 值，不需要新的 worker 结果。刚登记的 continuation 也可能要等结算解除
    /// epoch 才能运行。结算后的就绪状态才是下一轮的依据：批次报告描述的是
    /// 结算前的队列，最后一轮解除 epoch 的 step 不在其中。
    ///
    /// 循环只在仍有就绪交付时继续。每个继续的轮次都会消费至少一个 step，
    /// 因此轮数受任务数约束；epoch 仍未解除时没有就绪 step，循环自然停在
    /// 这里，把剩余的延迟留给下一次输入或唤醒。
    fn drive_and_settle(&mut self) -> Result<(), HostError> {
        let previous = self.redriving_deliveries;
        self.redriving_deliveries = true;
        let result = self.drive_and_settle_inner();
        self.redriving_deliveries = previous;
        result
    }

    fn drive_and_settle_inner(&mut self) -> Result<(), HostError> {
        let mut delivered = 0;
        let mut failed = false;
        let mut settle_error = None;
        let mut rounds = 0;
        loop {
            let report = match self.runtime.drive_tasks() {
                Ok(report) => report,
                Err(error) => {
                    self.drain_runtime_diagnostics(None);
                    return Err(settle_error.unwrap_or(HostError::Runtime(error)));
                }
            };
            delivered += report.delivered;
            failed |= !report.is_ok();
            self.surface_delivery_errors(&report);
            // Delivery turn 是应用级批次，诊断不属于某一个窗口。
            self.drain_runtime_diagnostics(None);
            // 交付期的 continuation 也可以打开、隐藏或关闭窗口；结算可能以
            // Deny 解除关闭确认，让本批次延迟或刚登记的 step 重新可交付。
            // 结算报错也不能跳过已解除 epoch 的 step：先继续交付，循环结束
            // 后再把错误交给调用方。
            if let Err(error) = self.settle_requests() {
                settle_error.get_or_insert(error);
            }
            if failed {
                // 失败已停住本批次；未运行的 step 留给下一次交付批次，不在
                // 本轮重试，避免同一失败连续阻塞重驱动循环。
                break;
            }
            if !self.runtime.has_ready_delivery() {
                break;
            }
            rounds += 1;
            if rounds >= MAX_DELIVERY_ROUNDS {
                // 批次之后仍在产生就绪 step（例如 continuation 连续启动并
                // 已完成的 worker）。把剩余交付交回消息循环；重驱动消息
                // 不消费 worker 唤醒，交付不会丢失。
                self.post_delivery_redrive();
                break;
            }
        }
        if delivered == 0 && !failed {
            return match settle_error {
                Some(error) => Err(error),
                None => Ok(()),
            };
        }
        if let Err(error) = self.repaint_changed_windows() {
            settle_error.get_or_insert(error);
        }
        match settle_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// 投递一条私有交付重驱动消息；没有存活窗口时记录诊断。
    ///
    /// 消息只触发 [`Host::drive_and_settle`]，不经过 [`Host::deliver_tasks`]，
    /// 因此不会清除合并唤醒标志。
    fn post_delivery_redrive(&mut self) {
        let posted = self.wake.target().is_some_and(|target| {
            // 安全：PostMessageW 线程安全；目标 HWND 由宿主持有。
            unsafe {
                PostMessageW(Some(target), host_message::REDRIVE, WPARAM(0), LPARAM(0)).is_ok()
            }
        });
        if !posted {
            // 没有可投递的 HWND；剩余 step 留在队列里，等下一次宿主消息。
            self.note_diagnostic(String::from(
                "ready task deliveries remain queued until the next host message",
            ));
        }
    }

    /// 有就绪交付时驱动它们；不消费 worker 唤醒。
    ///
    /// close epoch 解除后（Deny、隐藏待决窗口、直接关闭或 quit），被挂起的
    /// step 会重新就绪，包括上一交付批次之后才登记的 continuation；它们没有
    /// 新的 worker 完成，不会产生唤醒，所以输入路径的结算必须主动驱动。判定
    /// 使用运行时的当前就绪状态，而不是上一批次的延迟计数，避免漏掉批次之后
    /// 的登记或取消。
    ///
    /// 只有 [`Host::deliver_tasks`] 处理唤醒消息；这里不经过唤醒路径，因此
    /// 合并唤醒仍属于尚未交付的 worker 结果，不会被提前吞掉。
    fn redrive_deferred_deliveries(&mut self) -> Result<(), HostError> {
        if self.redriving_deliveries || !self.runtime.has_ready_delivery() {
            return Ok(());
        }
        self.drive_and_settle()
    }

    /// 把 batch 内的 continuation 失败转成可恢复诊断；会话继续运行。
    fn surface_delivery_errors(&mut self, report: &DeliveryReport) {
        for error in report.errors() {
            self.note_diagnostic(format!("task delivery failed: {error}"));
        }
    }

    /// 记录宿主自身的可恢复诊断；调用方不知道窗口时 `window` 为 `None`。
    fn note_diagnostic(&mut self, message: String) {
        self.push_diagnostic(HostDiagnostic::note_diagnostic(None, message));
    }

    /// 记录与某个窗口 turn 关联的宿主诊断。
    fn note_window_diagnostic(&mut self, window: &'static str, message: String) {
        self.push_diagnostic(HostDiagnostic::note_diagnostic(Some(window), message));
    }

    fn push_diagnostic(&mut self, diagnostic: HostDiagnostic) {
        if self.diagnostics.len() >= DIAGNOSTIC_LIMIT {
            self.diagnostics.remove(0);
        }
        self.diagnostics.push(diagnostic);
    }

    /// 把运行时自上一个 turn 以来记录的开发诊断挂到正确的窗口上。
    ///
    /// 运行时在产生诊断的生命周期动作（`show`/`hide`/关闭/确认协议）里
    /// 记录窗口键，排空时优先使用它；窗口 turn 内的刷新与任务交付没有
    /// 运行时归属，退回调用方给出的 `window`。宿主接管前的目录窗口挂载
    /// 在运行时队列里仍带自己的目录键，但 `Host::open` 的启动排空会整体
    /// 取走它们并在公开队列里报告为无窗口，不经过这里。这样结算队列里的
    /// `Show`/`Close` 诊断不会因为结算本身是应用级 turn 而丢失窗口。
    fn drain_runtime_diagnostics(&mut self, window: Option<&'static str>) {
        for (attributed, diagnostic) in self.runtime.take_diagnostics_with_windows() {
            self.push_diagnostic(HostDiagnostic::runtime_diagnostic(
                attributed.or(window),
                diagnostic,
            ));
        }
    }

    /// 把 turn 报告里的用户错误转成可恢复诊断；DispatchError 仍由调用方分层。
    fn surface_turn_report(
        &mut self,
        window: Option<&'static str>,
        report: &Result<TurnReport, DispatchError>,
    ) {
        if let Ok(report) = report {
            self.surface_report(window, report);
        }
    }

    /// 命令与拖放没有 `DispatchError` 包装，直接读取报告。
    ///
    /// `window` 是产生该 turn 的窗口；应用级命令没有单一窗口时为 `None`。
    fn surface_report(&mut self, window: Option<&'static str>, report: &TurnReport) {
        for error in report.errors() {
            let message = format!("turn error: {error}");
            match window {
                Some(window) => self.note_window_diagnostic(window, message),
                None => self.note_diagnostic(message),
            }
        }
    }

    /// 运行一个直接原语并读取它的 turn 报告；target 级竞态按既有规则忽略。
    /// 返回报告是否请求显露。
    fn dispatch_report(
        &mut self,
        window: Option<&'static str>,
        result: Result<TurnReport, DispatchError>,
    ) -> Result<bool, HostError> {
        self.surface_turn_report(window, &result);
        let reveal = result
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        ignore_expected_dispatch(result)?;
        Ok(reveal)
    }

    /// 从窗口过程借出一次上下文菜单工作；presenter 与请求在菜单期间离开宿主。
    fn begin_context_menu(
        &mut self,
        hwnd: HWND,
        lparam: LPARAM,
    ) -> Option<(Box<dyn ContextMenuPresenter>, ContextMenuRequest)> {
        let key = self.key_for(hwnd)?;
        let (ctx, close_requested) = {
            let window = self.windows.get(key)?;
            (window.ctx, window.close_requested)
        };
        if close_requested || !self.runtime.window_accepts_input(ctx) {
            return None;
        }
        let presenter = self.context_menu_presenter.take()?;
        let Some(menu) = self.runtime.window_context_menu(ctx) else {
            self.context_menu_presenter = Some(presenter);
            return None;
        };
        self.context_menu_active = true;
        Some((
            presenter,
            ContextMenuRequest::new(ctx, to_anchor(hwnd), context_menu_point(hwnd, lparam), menu),
        ))
    }

    /// 菜单关闭后归还 presenter，并在窗口仍然接受输入时派发一次选择。
    ///
    /// 弹窗期间 owner 被关闭、隐藏或进入关闭确认时，返回值被丢弃，不产生 stale
    /// 命令。presenter 只能返回这个窗口声明过的命令 id；未声明的 id 是调用方
    /// 错误，作为宿主错误上报。
    fn finish_context_menu(
        &mut self,
        presenter: Box<dyn ContextMenuPresenter>,
        window: WindowCtx,
        result: Result<Option<&'static str>, HostError>,
    ) -> Result<(), HostError> {
        self.context_menu_active = false;
        self.context_menu_presenter = Some(presenter);
        let Some(id) = result? else {
            return Ok(());
        };
        if !self.runtime.window_accepts_input(window) {
            return Ok(());
        }
        self.dispatch_menu_command(window, id, CommandSource::ContextMenu)
    }

    /// 派发菜单命令；窗口状态的竞态是正常交互结果，其余错误交给消息循环。
    fn dispatch_menu_command(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        source: CommandSource,
    ) -> Result<(), HostError> {
        match self.runtime.dispatch_command(window, id, source) {
            Ok(report) => {
                self.surface_report(Some(window.key()), &report);
                if report.reveal().needs_reveal()
                    && let Some(entry) = self.windows.get_mut(window.key())
                {
                    entry.reveal_requested = true;
                }
                Ok(())
            }
            Err(CommandError::Stale | CommandError::Hidden | CommandError::Suspended) => Ok(()),
            Err(error) => Err(HostError::Command(error)),
        }
    }

    /// `WM_COMMAND` 的菜单或快捷键形式：HIWORD=0/1 且 lParam=0。
    ///
    /// 命令 id 必须是这个窗口菜单分配过的稳定项；隐藏、待决关闭与已关闭窗口已由
    /// `handle_window_message` 拒绝，运行时命令路径还会再验证一次。状态回调在
    /// 派发前再次求值，禁用项不运行 handler；窗口状态的竞态是正常交互结果，不
    /// 升级为宿主错误。
    fn menu_command(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        if lparam.0 != 0 {
            return Ok(());
        }
        let source = match (wparam.0 >> 16) & 0xFFFF {
            0 => CommandSource::MenuBar,
            1 => CommandSource::Accelerator,
            _ => return Ok(()),
        };
        let id = (wparam.0 & 0xFFFF) as u16;
        let Some(command) = window
            .menu
            .as_ref()
            .and_then(|menu| menu.command(id))
            .cloned()
        else {
            return Ok(());
        };
        let state = self.menu_state_or_default(window.ctx, &command)?;
        if !state.enabled() {
            return Ok(());
        }
        self.dispatch_menu_command(window.ctx, command.id(), source)
    }

    /// 求值一次菜单状态；回调 panic 或隐式创建拒绝用声明默认值继续。
    ///
    /// 菜单状态是只读查询：handler panic 与 `Creation` 都是应用契约违反，
    /// 不是宿主级故障。宿主记录诊断并保持声明状态，消息循环继续；其他
    /// 错误（例如只读作用域下的写入）仍作为 typed `HostError::MenuState`
    /// 交给调用方。
    fn menu_state_or_default(
        &mut self,
        window: WindowCtx,
        command: &MenuCommand,
    ) -> Result<MenuCommandState, HostError> {
        match self.runtime.menu_state(window, command) {
            Ok(Some(state)) => Ok(state),
            Ok(None) => Ok(command.default_state()),
            Err(MenuStateError::HandlerPanicked(panic)) => {
                self.note_window_diagnostic(
                    window.key(),
                    format!("menu state handler panicked: {panic}"),
                );
                Ok(command.default_state())
            }
            Err(MenuStateError::Creation(error)) => {
                self.note_window_diagnostic(
                    window.key(),
                    format!("menu state creation rejected: {error}"),
                );
                Ok(command.default_state())
            }
            Err(error) => Err(HostError::MenuState(error)),
        }
    }

    /// `WM_INITMENU`/`WM_INITMENUPOPUP`：按只读状态回调设置 enabled/checked。
    ///
    /// 先求值菜单中的全部命令，再统一应用；任一回调失败时菜单保持原状，错误交给
    /// 消息循环。系统菜单不属于应用声明，直接跳过。
    fn apply_menu_state(
        &mut self,
        window: &mut WindowHost,
        menu: HMENU,
        system_menu: bool,
    ) -> Result<(), HostError> {
        if system_menu || menu.is_invalid() {
            return Ok(());
        }
        let Some(native_menu) = window.menu.as_ref() else {
            return Ok(());
        };
        // 安全：menu 由宿主持有的 HWND 拥有。
        let count = unsafe { GetMenuItemCount(Some(menu)) };
        if count <= 0 {
            return Ok(());
        }
        let mut states = Vec::with_capacity(count as usize);
        for position in 0..count {
            // 安全：position 在菜单项范围内；分隔线返回 0，子菜单返回 u32::MAX。
            let id = unsafe { GetMenuItemID(menu, position) };
            if id == 0 || id == u32::MAX {
                continue;
            }
            let Ok(id) = u16::try_from(id) else {
                continue;
            };
            let Some(command) = native_menu.command(id) else {
                continue;
            };
            let state = self.menu_state_or_default(window.ctx, command)?;
            states.push((id, state));
        }
        for (id, state) in states {
            let enable = if state.enabled() {
                MF_ENABLED
            } else {
                MF_GRAYED
            };
            let check = if state.checked() {
                MF_CHECKED.0
            } else {
                MF_UNCHECKED.0
            };
            // 安全：菜单由窗口拥有；命令 id 来自它的原生项。
            unsafe {
                let _ = EnableMenuItem(menu, u32::from(id), MF_BYCOMMAND | enable);
                let _ = CheckMenuItem(menu, u32::from(id), MF_BYCOMMAND.0 | check);
            }
        }
        Ok(())
    }

    /// `WM_ENTERMENULOOP`：菜单接管鼠标与输入，取消组合并清除指针瞬态。
    ///
    /// 按住与 thumb 拖动持有的捕获在宿主借出结束后释放；菜单关闭后由下一次
    /// 指针移动重新建立 hover。
    fn menu_loop_entered(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let pressed = window.pressed.take().is_some();
        let dblclick = window.pressed_dblclick.take().is_some();
        let dragging = window.scrollbar_drag.take().is_some();
        let hovered = window.hovered.take().is_some();
        window.pointer = None;
        window.tracking_leave = false;
        if pressed || dblclick || dragging {
            window.release_capture = true;
        }
        let composing = self.cancel_compositions(window)?;
        if pressed || dragging || hovered || composing {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 返回窗口当前发布的只读辅助功能树。
    ///
    /// 隐藏窗口、关闭中的窗口以及尚未提交场景的窗口没有发布树，返回
    /// `None`。该入口供隐藏 smoke 与测试检查树形状；可见窗口的 UIA 结果以
    /// Inspect 为准。
    pub fn accessibility_tree(&self, key: &str) -> Option<Arc<AccessibilityTree>> {
        self.windows
            .get(key)
            .and_then(|window| window.accessibility.tree())
    }

    /// `WM_GETOBJECT` 的 provider 交付；只有已发布树的窗口应答根对象。
    fn accessibility_provider(&mut self, hwnd: HWND) -> Option<IRawElementProviderSimple> {
        self.ensure_ole().ok()?;
        let key = self.key_for(hwnd)?;
        let window = self.windows.get(key)?;
        window.accessibility.tree()?;
        Some(accessibility::fragment_root(&window.accessibility))
    }

    /// 隐藏与关闭中的窗口不发布可访问性树；缓存的 provider 解析失败。
    fn sync_accessibility(&mut self) {
        let states: Vec<(&'static str, bool)> = self
            .windows
            .iter()
            .map(|(key, window)| {
                (
                    *key,
                    !window.close_requested && self.runtime.window_visible(window.ctx),
                )
            })
            .collect();
        for (key, live) in states {
            if !live && let Some(window) = self.windows.get_mut(key) {
                window.accessibility.clear();
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // Drop 不能返回错误；先移除通知区域图标，再阻断 worker 唤醒并释放
        // 每个窗口的 activation。
        self.remove_tray_icon();
        self.wake.close();
        for window in self.windows.values() {
            window.kill_timer();
        }
        let contexts: Vec<WindowCtx> = self.windows.values().map(|window| window.ctx).collect();
        for ctx in contexts {
            let _ = self.runtime.close_window(ctx);
        }
    }
}

/// 宿主的一帧失败；没有 panics。
#[derive(Debug)]
pub enum HostError {
    /// 运行时 setup、挂载或快照失败。
    Runtime(MountError),
    /// 窗口类注册、创建或查询失败。
    Window(String),
    /// surface 创建、配置或呈现失败。
    Surface(String),
    /// 离屏读回失败（零尺寸、映射或轮询错误）。
    Readback(String),
    /// 没有可用的 DX12 适配器（包括 WARP 回退）。
    NoAdapter,
    /// 设备创建失败。
    Device(String),
    /// 设备在三次恢复尝试后仍然不可用；后续调用返回同一个错误。
    ///
    /// 载荷装箱：`HostError` 出现在每帧都返回的 `Result` 里，不能让诊断字段
    /// 撑大所有调用点的返回值。
    DeviceLost(Box<DeviceLostError>),
    /// 宿主没有这个目录键的原生窗口。
    UnknownWindow(String),
    /// 打开或显示窗口失败。
    ///
    /// 显式 [`Host::show`] 与启动时显示 primary 会把所有窗口错误原样返回；
    /// 消息循环内部路径只降级 cleanup 通道的契约错误为诊断（见
    /// [`Host::show`] 的说明）。
    Open(WindowError),
    /// 关闭窗口并释放 activation 失败。
    Close(WindowError),
    /// 读取窗口的呈现快照失败（隐藏或 stale）。
    Snapshot(WindowError),
    /// 窗口状态操作（焦点遍历、清除焦点）失败。
    WindowState(WindowError),
    /// 宿主完成文件选择请求失败；stale 结果已在内部忽略。
    FileDialog(FileDialogRequestError),
    /// 原生菜单构建失败。
    Menu(MenuError),
    /// 原生快捷键表构建失败。
    Accelerator(MenuError),
    /// 窗口级上下文菜单构建失败。
    ///
    /// presenter 路径的原生菜单错误统一映射为 [`HostError::ContextMenuPresenter`]。
    ContextMenu(MenuError),
    /// 上下文菜单 presenter 失败；panic 不能穿过窗口过程的系统边界。
    ContextMenuPresenter(String),
    /// 托盘窗口、广播注册或通知区域操作失败。
    Tray(String),
    /// 托盘右键菜单构建失败。
    ///
    /// presenter 路径的原生菜单错误统一映射为 [`HostError::TrayPresenter`]。
    TrayMenu(MenuError),
    /// 托盘 presenter 失败；panic 不能穿过窗口过程的系统边界。
    TrayPresenter(String),
    /// 应用会话策略、显式退出或会话动作失败。
    Session(SessionError),
    /// 菜单命令在运行时命令路径上失败；窗口状态竞态已在调用方过滤。
    Command(CommandError),
    /// 菜单状态回调失败；回调内的写入已被只读作用域拒绝。
    MenuState(MenuStateError),
    /// 文本资产在创建窗口之前校验失败。
    TextAssets(zenui_render::TextAssetError),
    /// 场景构建失败。
    Scene(zenui_render::SceneError),
    /// GPU 渲染失败。
    Render(zenui_render::RenderError),
    /// 指针命中后的运行时派发失败。
    Input(DispatchError),
    /// OLE drop target 注册失败。
    DragDrop(DragDropError),
    /// 拖放已交给运行时但处理器或刷新失败。
    Drop(DropError),
    /// 消息循环失败。
    MessageLoop,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Runtime(error) => write!(f, "runtime failed: {error}"),
            Self::Window(message) => write!(f, "window creation failed: {message}"),
            Self::Surface(message) => write!(f, "surface failed: {message}"),
            Self::Readback(message) => write!(f, "frame readback failed: {message}"),
            Self::NoAdapter => f.write_str("no usable DX12 adapter, including WARP"),
            Self::Device(message) => write!(f, "device creation failed: {message}"),
            Self::DeviceLost(error) => write!(f, "device lost: {error}"),
            Self::UnknownWindow(key) => write!(f, "window key {key} has no native window"),
            Self::Open(error) => write!(f, "opening the window failed: {error}"),
            Self::Close(error) => write!(f, "closing the window failed: {error}"),
            Self::Snapshot(error) => write!(f, "reading the window snapshot failed: {error}"),
            Self::WindowState(error) => write!(f, "window state change failed: {error}"),
            Self::FileDialog(error) => write!(f, "file dialog request failed: {error}"),
            Self::Menu(error) => write!(f, "menu creation failed: {error}"),
            Self::Accelerator(error) => write!(f, "accelerator table creation failed: {error}"),
            Self::ContextMenu(error) => write!(f, "context menu creation failed: {error}"),
            Self::ContextMenuPresenter(message) => {
                write!(f, "context menu presentation failed: {message}")
            }
            Self::Tray(message) => write!(f, "tray icon failed: {message}"),
            Self::TrayMenu(error) => write!(f, "tray menu creation failed: {error}"),
            Self::TrayPresenter(message) => {
                write!(f, "tray presentation failed: {message}")
            }
            Self::Session(error) => write!(f, "application session failed: {error}"),
            Self::Command(error) => write!(f, "menu command failed: {error}"),
            Self::MenuState(error) => write!(f, "menu state query failed: {error}"),
            Self::TextAssets(error) => write!(f, "text assets failed: {error}"),
            Self::Scene(error) => write!(f, "scene failed: {error}"),
            Self::Render(error) => write!(f, "render failed: {error}"),
            Self::Input(error) => write!(f, "pointer dispatch failed: {error}"),
            Self::DragDrop(error) => write!(f, "file drop target failed: {error}"),
            Self::Drop(error) => write!(f, "dropped files failed: {error}"),
            Self::MessageLoop => f.write_str("the Win32 message loop failed"),
        }
    }
}

impl Error for HostError {}

/// 窗口关闭、刷新或排队请求后 `cleanup`/创建通道里的契约错误。
///
/// `Creation` 是 cleanup/handler/factory 违反创建守卫，`Mount(Context/Write)`
/// 是同一结算里的只读或写入拒绝。错误发生时窗口状态**未必**已经提交：
/// 显式关闭与 cleanup 路径上窗口已经关闭，但排队请求的 `Show` 可能在
/// factory 或首帧刷新失败时保持关闭
/// （`a_queued_open_with_a_creation_rejection_is_a_diagnostic`）。两类都是
/// 应用契约违反而非宿主级故障；消息循环内的驱动路径（排队窗口请求、会话
/// 动作、显式 close、quit）把它们降级为诊断，避免一个应用 bug 结束整个
/// 会话。调用方直接发起的 [`Host::show`] 例外：窗口没有打开时，错误原样
/// 返回。
fn cleanup_channel_error(error: &MountError) -> bool {
    matches!(
        error,
        MountError::Creation(_) | MountError::Context { .. } | MountError::Write(_)
    )
}

/// 排队窗口/会话请求与关闭确认失败是否由运行时诊断承载。
///
/// 这些错误只描述应用代码违反窗口契约（factory/首帧刷新失败、关闭协议
/// 失败、cleanup 通道拒绝），失败后的窗口保持关闭或保持打开；运行时在
/// 结算时已经写入 [`RuntimeDiagnostic::WindowRequestFailed`] 或
/// [`RuntimeDiagnostic::CloseConfirmationNotShown`]，宿主不得再把它们升级
/// 为 `HostError::Close`/`HostError::WindowState`，否则一个应用 bug 会结束
/// 整个消息循环。目标级拒绝（`Stale`、`WrongRuntime`、`State` 等）不在此列。
///
/// 与运行时 `zenui` 的同名分类器必须保持同步：新增或移除受 containment
/// 的变体时两边一起改。
fn contained_request_error(error: &WindowError) -> bool {
    matches!(
        error,
        WindowError::Creation(_) | WindowError::Mount(_) | WindowError::Close(_)
    )
}

/// 从目录声明构建窗口菜单；空声明不创建原生菜单栏，也不占非客户区。
fn build_window_menu(
    runtime: &Runtime,
    window: WindowCtx,
) -> Result<Option<NativeMenu>, HostError> {
    runtime
        .window_menu(window)
        .filter(|menu| !menu.items().is_empty())
        .map(|menu| NativeMenu::build(&menu))
        .transpose()
        .map_err(HostError::Menu)
}

/// 为已挂接 HWND 的菜单补上同一代的快捷键表；没有菜单时为 `None`。
fn complete_window_menu(menu: Option<NativeMenu>) -> Result<Option<WindowMenu>, HostError> {
    menu.map(WindowMenu::build)
        .transpose()
        .map_err(HostError::Accelerator)
}

/// 应用托盘：自己的顶层 HWND、共享图标与声明。
///
/// 顶层 popup 让 Explorer 的 `TaskbarCreated` 广播与托盘回调都能到达；它从不
/// 显示，只承载通知区域句柄。`added` 记录 presenter 侧是否仍有图标，保证
/// 移除幂等。
struct TrayHost {
    window: TrayMessageWindow,
    spec: TraySpec,
    icon: HICON,
    added: bool,
}

/// 托盘消息窗口；宿主在析构前先移除图标，再销毁这个 HWND。
struct TrayMessageWindow {
    hwnd: HWND,
}

impl TrayMessageWindow {
    fn new(hinstance: HINSTANCE) -> Result<Self, HostError> {
        // 安全：类已注册；无父窗口的顶层 popup 接收 Explorer 广播，且保持隐藏。
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("ZenUIHostWindow"),
                w!("ZenUI Tray"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinstance),
                None,
            )
        }
        .map_err(|error| HostError::Tray(error.to_string()))?;
        Ok(Self { hwnd })
    }
}

impl Drop for TrayMessageWindow {
    fn drop(&mut self) {
        // 安全：HWND 由本结构独占；重复销毁只返回错误。
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

struct NativeWindow {
    hwnd: HWND,
    /// 原生窗口当前是否由 `ShowWindow(SW_SHOW)` 显示；隐藏模式始终为 false。
    shown: bool,
}

fn client_size(hwnd: HWND) -> Result<(u32, u32), HostError> {
    let mut rect = RECT::default();
    // 安全：rect 是有效的输出缓冲。
    unsafe { GetClientRect(hwnd, &mut rect) }
        .map_err(|error| HostError::Window(error.to_string()))?;
    Ok((
        (rect.right - rect.left).max(0) as u32,
        (rect.bottom - rect.top).max(0) as u32,
    ))
}

/// 按新旧 DPI 比例换算物理客户区，使 DPI 变化后的逻辑客户区保持不变。
fn scaled_client_size(width: i32, height: i32, current_dpi: u32, new_dpi: u32) -> (i32, i32) {
    let scale = new_dpi as f32 / current_dpi as f32;
    (
        (width as f32 * scale).round() as i32,
        (height as f32 * scale).round() as i32,
    )
}

/// 窗口过程可见的宿主指针；析构时清除所有窗口的槽位。
///
/// 只在 `run` 与 `pump` 期间安装：两者的循环在派发消息前不持有宿主引用，
/// 窗口过程因此可以在系统模态循环里安全地重入宿主。循环中新开的窗口由
/// [`Host::insert_window`] 补装；析构清除也覆盖 panic 展开与提前返回。
struct HostPointer {
    host: *mut Host,
}

impl HostPointer {
    fn install(host: *mut Host) -> Self {
        // 安全：槽位只保存地址，不拥有对象；调用方保证 host 在 guard 生命周期
        // 内有效，且此时没有其它引用正在访问它。
        unsafe {
            (*host).dispatching = Some(host);
            for hwnd in (*host).routing_hwnds(None) {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, host as isize);
            }
        }
        Self { host }
    }
}

impl Drop for HostPointer {
    fn drop(&mut self) {
        // 安全：循环已返回，重新通过裸指针访问宿主。
        unsafe {
            for hwnd in (*self.host).routing_hwnds(None) {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            (*self.host).dispatching = None;
        }
    }
}

/// 取回窗口过程对应的宿主裸指针；未安装时返回 `None`。
///
/// # Safety
///
/// 指针由 `HostPointer` 安装在 `run`/`pump` 期间，指向不会移动的 `Host`；
/// 通过它访问宿主时必须保证同一时刻没有其它引用。
unsafe fn host_pointer(hwnd: HWND) -> Option<*mut Host> {
    // 安全：读取窗口的 user data 槽；未安装时为零。
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Host;
    (!pointer.is_null()).then_some(pointer)
}

/// `WM_CONTEXTMENU` 的屏幕坐标；键盘调用（-1,-1）放在客户区中心。
fn context_menu_point(hwnd: HWND, lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16;
    if (x, y) != (-1, -1) {
        return (i32::from(x), i32::from(y));
    }
    let mut rect = RECT::default();
    // 安全：hwnd 由宿主持有；rect 是本地输出缓冲。
    if unsafe { GetClientRect(hwnd, &mut rect) }.is_err() {
        return (0, 0);
    }
    let mut point = POINT {
        x: (rect.right - rect.left) / 2,
        y: (rect.bottom - rect.top) / 2,
    };
    // 安全：同一 HWND 的客户区坐标转屏幕坐标；失败时退回原点。
    if !unsafe { ClientToScreen(hwnd, &mut point) }.as_bool() {
        return (0, 0);
    }
    (point.x, point.y)
}

/// 托盘回调的屏幕坐标；通知区域版本 4 把鼠标位置放进 `wParam`。
fn tray_menu_point(wparam: WPARAM) -> (i32, i32) {
    let x = (wparam.0 & 0xFFFF) as u16 as i16;
    let y = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
    if (x, y) != (0, 0) {
        return (i32::from(x), i32::from(y));
    }
    let mut point = POINT::default();
    // 安全：point 是本地输出缓冲。
    if unsafe { GetCursorPos(&mut point) }.is_ok() {
        return (point.x, point.y);
    }
    (0, 0)
}

/// 执行一次宿主能力调用；panic 转为提供者错误，不穿过消息循环或 Drop。
fn provider_call<T>(action: impl FnOnce() -> Result<T, ProviderError>) -> Result<T, ProviderError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(action))
        .unwrap_or_else(|_| Err(ProviderError::new("the presenter panicked")))
}

/// 托盘 presenter 调用；失败映射到 [`HostError::TrayPresenter`]。
fn tray_presenter_call<T>(
    action: impl FnOnce() -> Result<T, ProviderError>,
) -> Result<T, HostError> {
    provider_call(action).map_err(|error| HostError::TrayPresenter(error.message().to_owned()))
}

/// 上下文菜单 presenter 调用；失败映射到 [`HostError::ContextMenuPresenter`]。
fn context_menu_presenter_call<T>(
    action: impl FnOnce() -> Result<T, ProviderError>,
) -> Result<T, HostError> {
    provider_call(action)
        .map_err(|error| HostError::ContextMenuPresenter(error.message().to_owned()))
}

/// 托盘回调：左键/键盘恢复窗口，右键在宿主借用之外展示声明菜单。
///
/// # Safety
///
/// 调用时不持有宿主引用；presenter 的菜单循环可以重入窗口过程。
unsafe fn handle_tray_callback(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    // 安全：指针由 HostPointer 安装在重入安全的派发期间。
    let Some(pointer) = (unsafe { host_pointer(hwnd) }) else {
        return;
    };
    if !unsafe { &*pointer }.is_tray_window(hwnd) {
        return;
    }
    // 版本 4：事件在 `lParam` 低字，高字是图标 id；鼠标位置在 `wParam`。
    match (lparam.0 & 0xFFFF) as u32 {
        NIN_SELECT | NIN_KEYSELECT => {
            // 安全：回调期间不持有宿主引用；恢复只更新运行时目录。
            let host = unsafe { &mut *pointer };
            if let Err(error) = host.restore_from_tray() {
                host.deferred_error.get_or_insert(error);
            }
        }
        WM_CONTEXTMENU => {
            let point = tray_menu_point(wparam);
            // 安全：presenter 与菜单在展示期间离开宿主。
            let work = unsafe { (&mut *pointer).begin_tray_menu() };
            let Some((mut presenter, menu, target)) = work else {
                return;
            };
            // 安全：菜单打开期间不持有宿主引用，presenter 可以重入窗口过程。
            let result = tray_presenter_call(|| {
                presenter.show_menu(TrayMenuRequest::new(to_anchor(hwnd), point, &menu))
            });
            // 安全：菜单已关闭且没有其它引用；重新借出宿主结算这次打开。
            let host = unsafe { &mut *pointer };
            let mut error = host.finish_tray_menu(presenter, target, result).err();
            if let Err(failure) = host.settle_requests() {
                error.get_or_insert(failure);
            }
            if let Err(failure) = host.repaint_changed_windows() {
                error.get_or_insert(failure);
            }
            if let Some(failure) = error {
                host.deferred_error.get_or_insert(failure);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
