use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::c_void;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_BTNFACE, COLOR_BTNHIGHLIGHT, COLOR_BTNSHADOW, COLOR_GRAYTEXT,
    COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWFRAME,
    COLOR_WINDOWTEXT, ClientToScreen, EndPaint, GetSysColor, InvalidateRect, PAINTSTRUCT,
    SYS_COLOR_INDEX, ScreenToClient, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Accessibility::{
    HCF_HIGHCONTRASTON, HIGHCONTRASTW, UiaClientsAreListening, UiaReturnRawElementProvider,
    UiaRootObjectId,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM, CPS_CANCEL, GCS_COMPSTR,
    GCS_RESULTSTR, IME_COMPOSITION_STRING, ImmGetCompositionStringW, ImmGetContext, ImmNotifyIME,
    ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow, NI_COMPOSITIONSTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetCapture, GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture,
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_ADD, VK_BACK, VK_CONTROL,
    VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LBUTTON, VK_LEFT,
    VK_LWIN, VK_MBUTTON, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_NUMPAD0, VK_NUMPAD9, VK_OEM_1, VK_OEM_2,
    VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
    VK_OEM_PLUS, VK_PRIOR, VK_PROCESSKEY, VK_RBUTTON, VK_RETURN, VK_RIGHT, VK_RWIN, VK_SHIFT,
    VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Input::Pointer::{
    EnableMouseInPointer, GetPointerInfo, GetPointerPenInfo, GetPointerTouchInfo,
    POINTER_CHANGE_FIFTHBUTTON_DOWN, POINTER_CHANGE_FIFTHBUTTON_UP,
    POINTER_CHANGE_FIRSTBUTTON_DOWN, POINTER_CHANGE_FIRSTBUTTON_UP,
    POINTER_CHANGE_FOURTHBUTTON_DOWN, POINTER_CHANGE_FOURTHBUTTON_UP,
    POINTER_CHANGE_SECONDBUTTON_DOWN, POINTER_CHANGE_SECONDBUTTON_UP,
    POINTER_CHANGE_THIRDBUTTON_DOWN, POINTER_CHANGE_THIRDBUTTON_UP, POINTER_FLAG_CANCELED,
    POINTER_FLAG_FIRSTBUTTON, POINTER_FLAG_INCONTACT, POINTER_FLAG_PRIMARY,
    POINTER_FLAG_SECONDBUTTON, POINTER_FLAG_THIRDBUTTON, POINTER_INFO, POINTER_PEN_INFO,
    POINTER_TOUCH_INFO,
};
use windows::Win32::UI::Shell::NIN_SELECT;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CW_USEDEFAULT, CheckMenuItem, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, EnableMenuItem, GWLP_USERDATA, GetCaretBlinkTime, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetMenu, GetMenuItemCount, GetMenuItemID, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, HACCEL, HCURSOR, HICON, HMENU, HTCLIENT, IDC_APPSTARTING,
    IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_HELP, IDC_IBEAM, IDC_NO, IDC_SIZEALL, IDC_SIZENESW,
    IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_WAIT, IDI_APPLICATION, IsIconic, IsZoomed, KillTimer,
    LoadCursorW, LoadIconW, MF_BYCOMMAND, MF_CHECKED, MF_ENABLED, MF_GRAYED, MF_UNCHECKED, MSG,
    NCCALCSIZE_PARAMS, PM_NOREMOVE, PM_QS_INPUT, PM_REMOVE, PT_PEN, PT_TOUCH, PeekMessageW,
    PostMessageW, RegisterClassExW, RegisterWindowMessageW, SC_CLOSE, SM_CXDOUBLECLK,
    SM_CYDOUBLECLK, SPI_GETCARETWIDTH, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
    SPI_GETWHEELSCROLLLINES, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNA, SWP_NOACTIVATE,
    SWP_NOCOPYBITS, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, TranslateAcceleratorW, TranslateMessage, WINDOW_EX_STYLE, WINDOWPOS,
    WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENTERMENULOOP, WM_ENTERSIZEMOVE, WM_ERASEBKGND,
    WM_EXITSIZEMOVE, WM_GETDPISCALEDSIZE, WM_GETOBJECT, WM_IME_CHAR, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_INITMENU, WM_INITMENUPOPUP, WM_KEYDOWN,
    WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NULL, WM_PAINT,
    WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERENTER, WM_POINTERHWHEEL, WM_POINTERLEAVE,
    WM_POINTERUP, WM_POINTERUPDATE, WM_POINTERWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SETFOCUS, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOLORCHANGE, WM_SYSCOMMAND, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WM_THEMECHANGED, WM_TIMER, WM_WINDOWPOSCHANGED, WM_WINDOWPOSCHANGING, WNDCLASSEXW,
    WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW, WS_POPUP,
};

use windows::core::{HSTRING, PCWSTR, w};
use zenui_host::{
    ClipboardProvider, ContextMenuPresenter, ContextMenuRequest, FileDialogPresenter, HostWindowId,
    ProviderError, SystemPreferences, SystemPreferencesProvider, TrayIcon, TrayIconRequest,
    TrayMenuRequest, TrayPresenter, TrayTooltipRequest,
};
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::prelude::*;

use self::accessibility::{AccessibilityIds, WindowAccessibility};
use self::menu_tray::menus::MenuError;
use self::menu_tray::{TrayHost, WindowMenu};
use crate::drag_drop::{DragDropError, DropRegistration, should_register};
use crate::file_dialog::NativeFileDialog;
use crate::ole::{OleApartment, OleError};
use crate::shortcuts::{EditorAction, accelerator_is_shadowed, editor_shortcut};
use zenui_dx12::{ClockWaitOutcome, CompositorClock, CompositorClockMode, Dx12Device, Dx12Surface};
use zenui_gpu::{SurfaceAlphaMode, SurfaceConfig, TextureFormat, WindowColorTrack};
use zenui_render::{
    Cursor, Direction, GpuRenderer, HighContrastColors, HoverConvergence, HoverConvergenceKey,
    HoverOscillationDiagnostic, IconRegistry, ImageRegistry, InteractionPaths, PaintCache,
    PaintStats, PersistentTarget, Point, Rect, RenderTargetConfig, Scene, SceneCache, SceneEnv,
    SceneRowBand, ScrollAxis, ScrollBehaviorVal, ScrollContainer, ScrollOffset, Scrollbar,
    SmoothScrollTracker, SnapScrollKind, TextAssets, Viewport, Visual,
};

pub mod accessibility;
pub mod clipboard;
mod cursor;
mod dialog;
mod fonts;
mod gpu;
mod ime;
mod input;
pub mod menu_tray;
mod preferences;
mod scroll;
mod window;

use crate::host::preferences::{
    bump_env_generation, high_contrast_colors, scene_env, system_wheel_lines,
};

use self::cursor::CursorResources;
#[cfg(test)]
use crate::host::dialog::file_dialog_ole_error;
use crate::host::gpu::{
    CompositorOffloadHost, DCompWindowState, DeviceLossSignal, LossPhase, StagedResizeFrame,
};
pub use crate::host::gpu::{DeviceLostError, GpuAdapterInfo};
#[cfg(test)]
use crate::host::gpu::{MAX_RECOVERY_ATTEMPTS, viewport_scale_changed};
#[cfg(test)]
use crate::host::ime::{ImeRequest, ime_candidate_point, ime_request};
use crate::host::input::CharSuppression;
use crate::host::input::ignore_expected_dispatch;
#[cfg(test)]
use crate::host::input::pointer_point;
pub(crate) use crate::host::input::post_drop_drain;
#[cfg(test)]
use crate::host::preferences::{WHEEL_PAGESCROLL, sample_system_preferences, wheel_lines_from};
use crate::host::scroll::{PendingScrollEvent, ScrollbarDrag, WheelLines, WheelScroll};
#[cfg(test)]
use crate::host::scroll::{percent_offset, scrollbar_drag_offset};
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
    /// 调度修订号变化；宿主重新核对唯一截止唤醒并重设定时器。
    pub(super) const SCHEDULE: u32 = WM_APP + 7;
    /// DWM VBlank 节拍唤醒；可见窗口存在活动动画或平滑滚动时按真实刷新率驱动帧推进。
    pub(super) const VBLANK: u32 = WM_APP + 8;

    /// 注册表全集；窗口过程与 `handle_message` 显式认领它们，保留值不会落入
    /// 窗口输入路由。
    pub(super) const ALL: [u32; 8] = [
        WAKE,
        DEVICE_LOSS,
        UIA_ACTION,
        TRAY_CALLBACK,
        DROP,
        REDRIVE,
        SCHEDULE,
        VBLANK,
    ];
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

    /// 悬停改变布局发生静止指针振荡时的诊断载荷；其余类型返回 `None`。
    pub fn hover_oscillation(&self) -> Option<&HoverOscillationDiagnostic> {
        self.kind.hover_oscillation()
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

    fn hover_oscillation_diagnostic(
        window: Option<&'static str>,
        diagnostic: HoverOscillationDiagnostic,
    ) -> Self {
        Self {
            window,
            kind: HostDiagnosticKind::HoverOscillation(diagnostic),
        }
    }
}

/// [`HostDiagnostic`] 的类别。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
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
    /// 静止指针下 `:hover` 改变布局导致两遍未收敛，已锁定悬停目标并停止振荡。
    HoverOscillation(HoverOscillationDiagnostic),
}

impl HostDiagnosticKind {
    /// 宿主说明文本；非宿主说明返回 `None`。
    pub fn note(&self) -> Option<&str> {
        match self {
            Self::Note(message) => Some(message),
            Self::Runtime(_) | Self::HoverOscillation(_) => None,
        }
    }

    /// 运行时诊断载荷；非运行时诊断返回 `None`。
    pub fn runtime(&self) -> Option<&RuntimeDiagnostic> {
        match self {
            Self::Runtime(diagnostic) => Some(diagnostic),
            Self::Note(_) | Self::HoverOscillation(_) => None,
        }
    }

    /// 悬停布局振荡诊断载荷；其余类别返回 `None`。
    pub fn hover_oscillation(&self) -> Option<&HoverOscillationDiagnostic> {
        match self {
            Self::HoverOscillation(diagnostic) => Some(diagnostic),
            Self::Note(_) | Self::Runtime(_) => None,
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
    /// 界面方向；`None` 时可见宿主按用户默认 UI 语言采样，隐藏宿主使用 LTR。
    pub direction: Option<Direction>,
    /// `icon` 名称解析使用的自定义图标；内建字形始终可以解析。
    pub icons: IconRegistry,
    /// `image` 名称解析使用的图像；默认没有。
    pub images: ImageRegistry,
    /// 窗口色彩轨配置；默认 [`WindowColorTrack::LegacySrgb8`]，可选 [`WindowColorTrack::LinearExtendedFp16`] 开启双轨宽色域/HDR/PQ 输出。
    pub color_track: WindowColorTrack,
}

impl HostConfig {
    /// 显示所有已打开的窗口。
    pub const fn visible() -> Self {
        Self {
            visible: true,
            appearance: Appearance::Light,
            text_assets: None,
            system_preferences: None,
            direction: None,
            icons: IconRegistry::new(),
            images: ImageRegistry::new(),
            color_track: WindowColorTrack::LegacySrgb8,
        }
    }

    /// 创建窗口与 surface，但不调用 `ShowWindow`；供隐藏 smoke 使用。
    pub const fn hidden() -> Self {
        Self {
            visible: false,
            appearance: Appearance::Light,
            text_assets: None,
            system_preferences: None,
            direction: None,
            icons: IconRegistry::new(),
            images: ImageRegistry::new(),
            color_track: WindowColorTrack::LegacySrgb8,
        }
    }

    /// 指定每窗口双轨色彩空间策略（默认 `LegacySrgb8`）。
    pub const fn with_color_track(mut self, color_track: WindowColorTrack) -> Self {
        self.color_track = color_track;
        self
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

    /// 显式指定窗口界面方向，而不是在可见宿主启动时按系统 UI 语言采样。
    pub const fn with_direction(mut self, direction: Direction) -> Self {
        self.direction = Some(direction);
        self
    }

    /// 提供 `icon` 使用的自定义覆盖图标；同名条目（匹配 `name` 或 `glyph.name()`）替换既有字形。
    ///
    /// 登记表在宿主打开时复制到共享场景环境，所有窗口看到同一份解析；
    /// `zenui::icons::*` 常量字形不需要预先登记。
    #[must_use]
    pub fn with_icons(mut self, icons: IconRegistry) -> Self {
        self.icons = icons;
        self
    }

    /// 提供 `image` 使用的已解码图像；同名条目整体替换。
    ///
    /// 登记表在宿主打开时复制到共享场景环境，所有窗口看到同一份名称解析。
    /// 像素解码发生在应用侧（Windows 可用 `decode_image`），宿主只消费
    /// 平台无关的 [`ImageRegistry`]。
    #[must_use]
    pub fn with_images(mut self, images: ImageRegistry) -> Self {
        self.images = images;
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

/// 面向 60–360Hz 高刷显示器的懒启动 DWM VBlank 节拍器。
///
/// 仅在可见宿主存在活动动画或平滑滚动时唤醒后台线程调用 `DwmFlush()` 并向主消息循环
/// 投递合并后的 [`host_message::VBLANK`]；空闲时线程完全睡眠在条件变量上（0% CPU），
/// 隐藏测试宿主（`show_windows == false`）永不拉起后台线程。
struct VBlankShared {
    state: Mutex<VBlankState>,
    condvar: Condvar,
}

struct VBlankState {
    active: bool,
    closed: bool,
    pending: bool,
    target: isize,
}

struct VBlankPacer {
    shared: Arc<VBlankShared>,
    thread: Option<JoinHandle<()>>,
}

impl VBlankPacer {
    fn new() -> Self {
        Self {
            shared: Arc::new(VBlankShared {
                state: Mutex::new(VBlankState {
                    active: false,
                    closed: false,
                    pending: false,
                    target: 0,
                }),
                condvar: Condvar::new(),
            }),
            thread: None,
        }
    }

    fn ensure_started(&mut self) -> bool {
        if self.thread.is_some() {
            return true;
        }
        let shared = Arc::clone(&self.shared);
        if let Ok(handle) = std::thread::Builder::new()
            .name(String::from("zenui-dwm-vblank"))
            .spawn(move || {
                // Win11 动态解析 `DCompositionWaitForCompositorClock`；Win10 已位于独立后台线程
                // `zenui-dwm-vblank` 中，直接调用 `DwmFlush`，不再额外嵌套第二个 DWM 后台线程。
                let win11_clock = (CompositorClock::probe_mode()
                    == CompositorClockMode::Win11CompositorClock)
                    .then(CompositorClock::new);
                let mut fast_returns: u8 = 0;
                loop {
                    {
                        let mut guard = shared
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        while !guard.closed && (!guard.active || guard.pending || guard.target == 0)
                        {
                            guard = shared
                                .condvar
                                .wait(guard)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                        }
                        if guard.closed {
                            return;
                        }
                    }
                    // 无合成器环境（如远程/锁屏/容器）返回失败或连续瞬时返回（< 500µs）时退回 4ms 休眠，
                    // 既不拖慢高刷合法同步，也防止空转。
                    let started = Instant::now();
                    let ok = if let Some(clock) = win11_clock.as_ref() {
                        clock.wait(100) == ClockWaitOutcome::CompositorTick
                    } else {
                        // SAFETY: 在独立后台线程调用 `DwmFlush` 同步 VBlank，绝不阻塞 UI 主线程。
                        unsafe { DwmFlush() }.is_ok()
                    };
                    let elapsed = started.elapsed();
                    if ok && elapsed >= Duration::from_micros(500) {
                        fast_returns = 0;
                    } else if ok {
                        fast_returns = fast_returns.saturating_add(1);
                    }
                    if !ok || fast_returns >= 2 {
                        let remain = Duration::from_millis(4).saturating_sub(elapsed);
                        if !remain.is_zero() {
                            std::thread::sleep(remain);
                        }
                    }
                    let post_hwnd = {
                        let mut guard = shared
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if guard.closed {
                            return;
                        }
                        if guard.active && !guard.pending && guard.target != 0 {
                            guard.pending = true;
                            Some(HWND(guard.target as *mut c_void))
                        } else {
                            None
                        }
                    };
                    if let Some(hwnd) = post_hwnd
                        // 安全：HWND 由主线程宿主条目持有且在关闭前经 `stop()` 排空，仅异步排队通知。
                        && unsafe {
                            PostMessageW(Some(hwnd), host_message::VBLANK, WPARAM(0), LPARAM(0))
                        }
                        .is_err()
                    {
                        let mut guard = shared
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.pending = false;
                    }
                }
            })
        {
            self.thread = Some(handle);
        }
        self.thread.is_some()
    }

    fn set_target(&self, hwnd: Option<HWND>) {
        let raw = hwnd.map_or(0, |h| h.0 as isize);
        let mut guard = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.target != raw {
            guard.target = raw;
            guard.pending = false;
            if guard.active && raw != 0 {
                self.shared.condvar.notify_one();
            }
        }
    }

    /// 启停 VBlank 节拍器；请求启用但后台线程创建失败时返回 `false`，由调用方回退 `WM_TIMER`。
    fn set_active(&mut self, active: bool) -> bool {
        if active && !self.ensure_started() {
            return false;
        }
        let mut guard = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.active != active {
            guard.active = active;
            if active {
                self.shared.condvar.notify_one();
            }
        }
        !active || self.thread.is_some()
    }

    fn observed(&self) {
        let mut guard = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.pending {
            guard.pending = false;
            if guard.active && guard.target != 0 {
                self.shared.condvar.notify_one();
            }
        }
    }

    #[cfg(test)]
    fn set_pending_for_test(&self, pending: bool) {
        let mut guard = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.pending = pending;
    }

    #[cfg(test)]
    fn is_pending_for_test(&self) -> bool {
        let guard = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.pending
    }

    fn stop(&mut self) {
        {
            let mut guard = self
                .shared
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.closed = true;
            guard.active = false;
            self.shared.condvar.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VBlankPacer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `add_window` 的结果；设备在重建期间又丢失时把请求留到下一次同步。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowAdd {
    Added,
    Deferred,
}

/// 交互路径缓存键：快照版本与悬停/按压/焦点输入未变时跳过 O(depth) 路径构建。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct InteractionKey {
    pub(super) revision: u64,
    pub(super) hovered: Option<NodeId>,
    pub(super) pressed: Option<NodeId>,
    pub(super) focus: Option<NodeId>,
}

/// 一个窗口的全部宿主状态；`Host` 为每个存活窗口持有一个条目。
struct WindowHost {
    // 字段顺序是严格安全约束（Rust 按声明顺序自上而下析构）：
    // 1. `staged_resize_frame` 先释放已借出的交换链后备缓冲；
    // 2. `offload` 先解除并释放离载视觉与共享图集交换链；
    // 3. `surface` 与 `backdrop_surface` 先于 `dcomp` 释放；
    // 4. `dcomp` 释放 `IDCompositionTarget` 与视觉节点，必须先于 `native`（`DestroyWindow(hwnd)`）释放。
    staged_resize_frame: Option<StagedResizeFrame>,
    offload: CompositorOffloadHost,
    surface: Option<Dx12Surface>,
    backdrop_surface: Option<Dx12Surface>,
    dcomp: Option<DCompWindowState>,
    surface_config: SurfaceConfig,
    backdrop_config: SurfaceConfig,
    /// 最近一次同步到 4×4 DComp 底衬表面的背景色；变化时才清屏提交。
    backdrop_color: Option<[u8; 4]>,
    /// 最近一次成功呈现的 `(物理宽, 物理高, DPI, 快照版本, 环境代际, 交互代际)`，
    /// 用于 `WM_WINDOWPOSCHANGED` -> `WM_SIZE`/`WM_DPICHANGED` 精确去重。
    last_presented_geom: Option<(u32, u32, u32, u64, u64, u64)>,
    /// 主交换链自创建或 `surface.configure` 重配后尚未成功 `present` 过一帧；
    /// 为真时禁止 `render_snapshot` 走空帧跳过分支，确保新分配的后备缓冲必然被绘制并呈现。
    surface_needs_present: bool,
    /// 可见且有 `on_drop` 的窗口的 OLE drop target；在 HWND 销毁前撤销。
    drop_target: Option<DropRegistration>,
    native: NativeWindow,
    /// 命令 id 映射、菜单句柄与同一代快捷键表；随着窗口条目一起释放。
    menu: Option<WindowMenu>,
    ctx: WindowCtx,
    scene: Option<Scene>,
    /// 这个窗口树自己的文本与保留布局缓存；随窗口树一起释放。
    scene_cache: SceneCache,
    pointer: Option<Point>,
    /// 当前指针按键状态；只用于把抓取光标投影为抓取中。
    pointer_buttons: zenui_runtime::PointerButtons,
    /// 当前悬停指针的身份（`pointer_id` + `PointerType`）；离开/隐藏/进入菜单时清回 `None`。
    hover_pointer: Option<PointerIdentity>,
    /// 窗口当前活动按压/捕获会话的唯一归属者；与 `SetCapture` 生命周期严格一一对应。
    active_pointer: Option<ActivePointer>,
    hovered: Option<NodeId>,
    /// OLE 拖放悬停命中的元素；`drag-over:` 条件只对它与命中路径解析。
    drag_over: Option<NodeId>,
    pressed: Option<NodeId>,
    /// 正在拖选的文本输入及其发起指针身份；按下文本输入时建立，抬起/取消/失焦/失捕时清除。
    text_drag: Option<TextDrag>,
    /// 最近一次应用的光标；隐藏、关闭与瞬态清理时回到默认。
    cursor: Cursor,
    release_capture: bool,
    tracking_leave: bool,
    keyboard_modality: bool,
    /// 最近一次从 runtime 同步的 `focus_visible`；仅在运行时真值跃迁时驱动宿主模态，
    /// 既覆盖 UIA/编程焦点来源，又不破坏未派发到 runtime 的合成键盘消息。
    last_runtime_focus_visible: bool,
    /// Alt 按住时的助记符显示瞬态；与键盘 modality 一样只存在于宿主。
    access_keys_visible: bool,
    pending_high_surrogate: Option<u16>,
    /// 被用户 keydown 消费/跳过默认后，等待丢弃的同一次按键的 WM_CHAR。
    char_suppression: Option<CharSuppression>,
    /// 宿主 HWND 当前是否处于激活聚焦状态（`WM_SETFOCUS` / `WM_KILLFOCUS` 维护；隐藏测试窗默认 `true`）。
    window_focused: bool,
    caret_visible: bool,
    blink_timer: Option<usize>,
    /// 最近一次启用光标闪烁的聚焦节点；切换聚焦输入时重置闪烁相位使新光标立即可见。
    last_blink_node: Option<NodeId>,
    /// 下一动画帧的定时器；场景报告没有活动动画时为 `None`。
    motion_timer: Option<usize>,
    /// 本窗口是否正由宿主 DWM VBlank 节拍器按显示器原生刷新率驱动。
    vblank_active: bool,
    /// 窗口正处于系统 `WM_ENTERSIZEMOVE..WM_EXITSIZEMOVE` 模态缩放/拖动循环中。
    in_size_move: bool,
    /// 最近一次同步到系统 IME 的候选窗物理锚点；未变化时跳过 `ImmSet*Window`。
    last_ime_point: Option<POINT>,
    /// 最近一次同步交互路径的输入键 `(snapshot_rev, hovered, pressed, focus)`。
    last_interaction_key: Option<InteractionKey>,
    /// 最近一次成功回写元素几何时的场景状态 `(snapshot_rev, env_gen, interaction_gen, viewport, scroll_offset, container_hash)`。
    last_geom_sync: Option<(u64, u64, u64, Viewport, i32, u64)>,
    /// 上次同步场景动画时钟的时刻；空闲时为 `None`，避免空闲帧推进时钟。
    motion_clock: Option<Instant>,
    /// 最近一次同步到 Win32 标题栏的深色状态；变化时再调用 `DwmSetWindowAttribute`。
    last_dark_title_bar: Option<bool>,
    /// 本窗口是否在 `ShowWindow` 之前已在隐藏态完成首帧呈现与 DComp 提交（零白屏首帧协议）。
    pre_rendered_for_show: bool,
    close_requested: bool,
    /// 原生 HWND 是否启用；待决关闭的父窗口保持禁用，直到 Deny。
    enabled: bool,
    /// 当前 activation 采用的逻辑像素整页滚动偏移；关闭后随 activation 释放。
    scroll_offset: i32,
    /// 元素滚动容器的宿主偏移；按 NodeId 持久，快照变化时按存活容器裁剪。
    ///
    /// 偏移是呈现环境，不进入快照、不改变 Node ID；场景构建时夹到内容范围，
    /// 宿主采用场景报告的实际值。
    container_offsets: BTreeMap<NodeId, ScrollOffset>,
    /// `scroll-behavior: smooth` 的确定性平滑滚动状态机；与 `motion_timer` 共用帧时钟。
    smooth_scroll: SmoothScrollTracker,
    /// 滚轮累积器与锚点；行数设置在 activation 内缓存。
    wheel: WheelScroll,
    /// 最近一次构建的逻辑 viewport；resize/DPI 变化时丢弃滚轮 residue。
    last_viewport: Option<Viewport>,
    /// 每个窗口独立的呈现环境代际；系统偏好、DPI、滚动与焦点 modality
    /// 变化时递增。它不是树 revision，也不进入快照。
    env_generation: u64,
    /// 最近一次场景构建使用的交互路径；路径变化时推进 generation。
    interaction: InteractionPaths,
    /// 悬停改变布局的两遍收敛与静止指针振荡锁定器。
    hover_convergence: HoverConvergence,
    /// 滚动触发的本次帧（首遍与行窗口第二遍）只更新 hover，不清除
    /// capture-based 的按压目标；在场景提交后复位。
    preserve_press_on_next_rebuild: bool,
    /// 滚动条 thumb 拖动的目标容器与抓取位置；捕获与它同生共死。
    scrollbar_drag: Option<ScrollbarDrag>,
    /// 本帧待在 `commit_scene` 后派发给 runtime 的元素滚动事件（`on:scroll` / `on:scrollend`）。
    pending_scroll_events: Vec<PendingScrollEvent>,
    /// 下一次构建前把聚焦元素或 caret 显露到视口内；显式滚动会清除它。
    reveal_requested: bool,
    /// 组件能力请求的显式滚动目标；优先于焦点显露，显式滚动会清除它。
    reveal_node: Option<NodeId>,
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
    /// 每窗口保留的绘制记录；成功呈现才推进基线，damage 由它相对新场景产出。
    paint: PaintCache,
    /// 每窗口的持久渲染目标与提交事务状态（用于 damage-closed 局部编码）。
    persistent_target: PersistentTarget,
    /// 本窗口的系统更新区域是否由 damage 标记；成功呈现后清除。
    ///
    /// 跳过呈现时保留标记，OS 会重新投递 `WM_PAINT` 让重绘重试；已经标记
    /// 的窗口不重复调用 `InvalidateRect`，避免失败重试形成消息循环。
    paint_region: bool,
    /// 测试期最近一次交给 `InvalidateRect` 的物理矩形；隐藏窗口不跟踪
    /// 系统更新区域，测试改读这份记录验证调度范围。
    #[cfg(test)]
    last_paint_region: Option<RECT>,
    /// 最近一次构建的呈现快照；未变化的窗口跳过重绘。
    ///
    /// 场景构建发生在获取 surface 图像之前，所以跳过的帧可能让这里比屏幕上
    /// 的帧更新；只有成功呈现才提交 `scene`。
    last_snapshot: Option<PresentationSnapshot>,
    /// 与 `scene` 成对提交的不可变呈现快照（`Arc` 浅克隆），专供惰性 UIA 按需派生与
    /// `WM_EXITSIZEMOVE` 补发，避免 `last_snapshot` 清空或前瞻构建导致版本失配。
    committed_snapshot: Option<PresentationSnapshot>,
    /// `last_snapshot` 对应的运行时呈现版本；只在同步快照缓存时前进。
    snapshot_revision: u64,
    /// 目录标题；UIA 根节点的名称。
    title: String,
    /// 当前发布的可访问性树；provider 通过弱引用解析，随窗口条目一起释放。
    accessibility: Arc<WindowAccessibility>,
    /// 是否已有 UIA 客户端（经 `WM_GETOBJECT`）激活本窗口的无障碍树持续发布；
    /// 生产默认 `false`，无辅助技术监听时每帧提交零 UIA 构建与 COM 事件成本。
    uia_active: bool,
    /// 当前窗口因零尺寸（如最小化）显式撤回无障碍发布；下一次非零场景提交时复位。
    a11y_suppressed: bool,
    /// UIA 运行时 ID 分配器；与发布树一起更新（`RefCell` 供按需读取懒构建）。
    accessibility_ids: RefCell<AccessibilityIds>,
    /// 最近一次发布无障碍树时的 `(scene.build_id, generation, window.enabled, window.title)`；
    /// 全部一致且发布槽非空时直接跳过无障碍树重建与 UIA 发布。
    a11y_published_meta: RefCell<Option<(u64, u64, bool, String)>>,
    /// 测试注入的 OS 组合状态；真实宿主读取 HIMC 的组合串长度。
    #[cfg(test)]
    os_composition: Option<bool>,
    /// 测试期计入的 `ImmNotifyIME` 取消次数；真实宿主只调用系统 API。
    #[cfg(test)]
    ime_cancel_notifications: usize,
    /// 测试期代替 `GetForegroundWindow`；隐藏窗口无法成为前台窗口。
    #[cfg(test)]
    foreground: Option<bool>,
    /// 测试期代替 `GetPointerInfo`；合成指针消息没有真实设备状态。
    #[cfg(test)]
    test_pointer: Option<TestPointer>,
}

/// 指针设备身份（`pointer_id` 与 `PointerType`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PointerIdentity {
    pub(super) id: u32,
    pub(super) pointer_type: zenui_runtime::PointerType,
}

impl PointerIdentity {
    pub(super) const MOUSE: Self = Self {
        id: 1,
        pointer_type: zenui_runtime::PointerType::Mouse,
    };
}

/// 窗口当前活动按压/捕获会话的唯一归属者。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ActivePointer {
    pub(super) id: u32,
    pub(super) pointer_type: zenui_runtime::PointerType,
    /// 是否向 Runtime 派发过 `Down`（滚动条 thumb 拖动为 `false`，其余内容按压为 `true`）。
    pub(super) routed_to_runtime: bool,
}

/// 进行中的文本拖选会话：绑定目标 `<text-input>` 与发起指针 ID，防止异指针串扰。
#[derive(Clone, Copy)]
pub(super) struct TextDrag {
    pub(super) node: NodeId,
    pub(super) pointer_id: u32,
}

/// 测试注入的指针样本；消息类别仍由窗口消息决定。
#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) struct TestPointer {
    pub(crate) pointer_type: zenui_runtime::PointerType,
    pub(crate) primary: bool,
    pub(crate) physical_x: i32,
    pub(crate) physical_y: i32,
    pub(crate) buttons: zenui_runtime::PointerButtons,
    pub(crate) button: Option<zenui_runtime::MouseButton>,
    pub(crate) pressure: f32,
}

impl WindowHost {
    const fn hwnd(&self) -> HWND {
        self.native.hwnd
    }

    pub(super) const fn is_motion_scheduled(&self) -> bool {
        self.motion_timer.is_some() || self.vblank_active
    }
}

impl Drop for WindowHost {
    fn drop(&mut self) {
        // 严格按 D3D12/DComp 依赖顺序排空并解除挂接：先释放暂存帧 -> 在交换链仍挂接于 DComp 视觉树时
        // 排空 GPU 命令队列（防止无头 WARP 上在途合成翻转包因提前解绑被孤立）-> 清理离载层 ->
        // 解绑 DComp 视觉内容并提交 -> 释放主/底衬交换链、持久纹理、DComp 视觉树与原生 HWND。
        self.staged_resize_frame = None;
        if let Some(surface) = self.surface.as_ref() {
            surface.drain_gpu_queue(5_000);
        } else if let Some(backdrop) = self.backdrop_surface.as_ref() {
            backdrop.drain_gpu_queue(5_000);
        }
        self.offload.clear(self.dcomp.as_ref());
        if let Some(dcomp) = self.dcomp.as_ref() {
            let _ = dcomp.set_content_swap_chain(None);
            let _ = dcomp.set_backdrop_swap_chain(None);
            let _ = dcomp.set_offload_atlas_anchor(None);
            let _ = dcomp.commit();
        }
        self.surface = None;
        self.backdrop_surface = None;
        self.persistent_target.drop_texture();
        self.dcomp = None;
    }
}

/// 查询当前系统是否存在活跃的 UIA 客户端监听；无客户端时跳过无障碍树构建与 COM 事件风暴。
#[inline]
pub(in crate::host) fn uia_clients_listening() -> bool {
    // 安全：只查询系统 UIA 监听状态标志，不解引用外部指针。
    unsafe { UiaClientsAreListening().as_bool() }
}

/// 为悬停收敛锁计算窗口级确定性非指针环境签名（刻意排除 `window.hovered`）。
fn window_non_pointer_env_sig(
    window: &WindowHost,
    snapshot: &PresentationSnapshot,
    direction: Direction,
    preferences: SystemPreferences,
    kb_pressed: Option<NodeId>,
    icons_version: u64,
    images_version: u64,
) -> u64 {
    struct Fnv1a(u64);
    impl Hasher for Fnv1a {
        fn finish(&self) -> u64 {
            self.0
        }
        fn write(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.0 ^= u64::from(b);
                self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    let mut hasher = Fnv1a(0xcbf2_9ce4_8422_2325);
    window.env_generation.hash(&mut hasher);
    icons_version.hash(&mut hasher);
    images_version.hash(&mut hasher);
    window.scroll_offset.hash(&mut hasher);
    for (node, offset) in &window.container_offsets {
        node.hash(&mut hasher);
        offset.x().hash(&mut hasher);
        offset.y().hash(&mut hasher);
    }
    window.pressed.or(kb_pressed).hash(&mut hasher);
    window.drag_over.hash(&mut hasher);
    snapshot.focus().hash(&mut hasher);
    window.window_focused.hash(&mut hasher);
    (snapshot.appearance() == Appearance::Dark).hash(&mut hasher);
    (direction == Direction::Rtl).hash(&mut hasher);
    preferences.text_scale_percent().hash(&mut hasher);
    preferences.high_contrast().hash(&mut hasher);
    preferences.reduced_motion().hash(&mut hasher);
    hasher.finish()
}

/// 测试期渲染计数；空闲窗口不应重建场景或呈现（caret 闪烁只呈现缓存场景）。
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RenderCounters {
    scene_builds: usize,
    presents: usize,
    resize_reconfigures: usize,
    two_phase_commits: usize,
}

/// 可恢复诊断的保留上限；最旧的先丢弃。
const DIAGNOSTIC_LIMIT: usize = 32;

/// Win32 宿主：一个 Runtime、一个消息循环，每个存活窗口一个 HWND/Dx12Surface/Scene。
pub struct Host {
    runtime: Runtime,
    /// 字段顺序为严格 COM 释放约束：`windows`（含 `Dx12Surface` 与 `PersistentTarget`）先于 `renderer` 释放，
    /// `renderer` 先于 `device` 释放，保证 `Dx12DeviceInner::drop` 在零外部引用时排空并回收全部 D3D12 资源。
    windows: BTreeMap<&'static str, WindowHost>,
    renderer: GpuRenderer,
    renderer_target: RenderTargetConfig,
    /// 当前适配器是否为软件 WARP；WARP 与隐藏窗口走常规 `WM_SIZE` 路径不做 `WM_NCCALCSIZE` 围栏等待。
    adapter_is_warp: bool,
    /// WARP 软件适配器下最近一次主帧提交的命令队列 Fence 值；用于把在途队列深度约束在 ≤ 1 帧，
    /// 防止连续高速重绘在单线程软件光栅化队列中无限堆积。
    last_warp_frame_fence: u64,
    /// 宿主使用的合成器时钟模式（Win11 动态 `DCompositionWaitForCompositorClock` 或 Win10 后台 `DwmFlush`）。
    clock_mode: CompositorClockMode,
    device: Dx12Device,
    /// 缓存内建浅色与深色主题，避免每帧重复构造完整 token 表。
    theme_light: zenui_style::theme::Theme,
    theme_dark: zenui_style::theme::Theme,
    /// 建窗之前已校验的文本资产；每个窗口树据此构造自己的场景缓存。
    text_assets: Option<TextAssets>,
    format: TextureFormat,
    color_track: WindowColorTrack,
    hinstance: HINSTANCE,
    /// runtime 只安装一个唤醒回调；合并标志与当前投递目标都属于整条交付通道。
    wake: Arc<WakeState>,
    /// 承载唯一截止定时器的 HWND；窗口、隐藏窗口或常驻会话的托盘窗口。
    ///
    /// 定时器属于整个 runtime，不随单个窗口的输入门开关；承载窗口关闭时
    /// 迁移到仍然存活的消息目标。
    deadline_target: Option<HWND>,
    /// 最近一次布置截止计划时看到的调度修订号。
    deadline_revision: u64,
    /// OS 定时器已触发或目标迁移；下一次同步必须重新布置，即使修订号未变。
    deadline_force_sync: bool,
    /// HWND 值到目录键的路由表；窗口销毁时同步移除。
    hwnds: BTreeMap<isize, &'static str>,
    /// 最近一次同步看到的窗口修订号。
    revision: u64,
    /// 隐藏模式只创建 native 窗口，不调用 `ShowWindow`。
    show_windows: bool,
    /// 宿主当前采用的 Windows 系统偏好；可见宿主在启动与设置变化时采样。
    system_preferences: SystemPreferences,
    /// 系统光标闪烁周期（毫秒）；Windows 设置禁用闪烁（`INFINITE`）时为 `None`（常亮零唤醒）。
    caret_blink_ms: Option<u32>,
    /// 系统辅助功能光标宽度（96-DPI 基准逻辑像素，`SPI_GETCARETWIDTH`，1..=20）。
    caret_width_px: u32,
    /// 所有窗口共用的界面方向；窗口级环境输入，不进入应用状态或快照。
    direction: Direction,
    /// 所有窗口共用的自定义图标登记表；环境构造按引用共享。
    icons: Arc<IconRegistry>,
    /// 所有窗口共用的图像登记表；环境构造按引用共享。
    images: Arc<ImageRegistry>,
    /// 进程内标准光标句柄；所有窗口共用。
    cursors: CursorResources,
    /// 系统偏好采样 seam；默认是原生实现，测试与嵌入方可以替换。
    preferences_provider: Box<dyn SystemPreferencesProvider>,
    /// 测试注入的设置变化采样；真实宿主直接读取系统。
    #[cfg(test)]
    settings_sample: Option<SystemPreferences>,
    /// 仅在 `run`/`pump` 派发期间指向 self；窗口过程通过 GWLP_USERDATA 取回宿主。
    dispatching: Option<*mut Host>,
    /// 正在主消息循环的批处理排空期内：由 `after_dispatch` 在批次末尾统一呈现一次。
    in_message_batch: bool,
    /// 可见窗口活动动画 / 平滑滚动使用的 DWM VBlank 节拍器（空闲时零开销）。
    vblank: VBlankPacer,
    /// 有一次 turn 结算排队了元素引用的滚动请求，等待窗口回到映射后处理。
    scroll_requests_pending: bool,
    /// 设备丢失后的一次恢复正在进行，避免递归重建。
    recovering: bool,
    /// 当前设备代的丢失信号；DX12 异步设备移除监视器回调与宿主之间只通过它通信。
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
    /// 测试注入的 surface 获取状态队列；只存在于测试构建。
    #[cfg(test)]
    forced_surface_statuses: std::collections::VecDeque<zenui_gpu::AcquireStatus>,
    /// 测试注入的 `Present1` 结果队列；用于确定性验证 `PresentOutcome::Deferred` 事务回滚。
    #[cfg(test)]
    forced_present_outcomes: std::collections::VecDeque<zenui_dx12::PresentOutcome>,
    /// 测试期场景构建与呈现次数；真实宿主不需要这组计数。
    #[cfg(test)]
    counters: RenderCounters,
    /// 测试注入的重建失败次数；只存在于测试构建。
    #[cfg(test)]
    injected_rebuild_failures: usize,
    /// 测试注入的 `add_window` 表面创建 `DeviceLost` 次数；只存在于测试构建。
    #[cfg(test)]
    injected_surface_init_losses: usize,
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
            // 任务 continuation 也可以经元素引用排队滚动请求；按窗口取走，
            // 让之后的绘制使用新的显露目标。
            let keys: Vec<&'static str> = self.windows.keys().copied().collect();
            for key in keys {
                self.accept_scroll_requests(key);
            }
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

    /// 把运行时 `focus_visible` 跃迁同步到宿主模态，确保 UIA/编程聚焦即时驱动 `:focus-visible`。
    fn sync_runtime_focus_visible(runtime: &Runtime, window: &mut WindowHost) {
        let Ok(rt_fv) = runtime.focus_visible_in(window.ctx) else {
            return;
        };
        if rt_fv != window.last_runtime_focus_visible {
            window.last_runtime_focus_visible = rt_fv;
            if window.keyboard_modality != rt_fv {
                window.keyboard_modality = rt_fv;
                window.paint_requested = true;
                bump_env_generation(window);
            }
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
        // 组件能力的滚动请求在 turn 结算后交给宿主；命令可能指向另一个
        // 窗口的引用。当前窗口在 `with_window` 期间暂时借出映射，因此这里
        // 只记标记，等窗口回到映射后由 `drain_scroll_requests` 统一结算。
        self.scroll_requests_pending = true;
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
}

impl Drop for Host {
    fn drop(&mut self) {
        // Drop 不能返回错误；先停止 VBlank 后台线程并移除通知区域图标，再阻断 worker 唤醒并释放
        // 每个窗口的 activation。
        self.vblank.stop();
        self.remove_tray_icon();
        self.wake.close();
        self.stop_deadline_timer();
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

thread_local! {
    /// UI 线程本地的窗口过程重入抑制标志；替代每次 `with_window` 往返内核改写 `GWLP_USERDATA`。
    static ROUTING_SUPPRESSED: Cell<bool> = const { Cell::new(false) };
}

/// 异常安全的重入抑制守卫；析构时自动恢复进入前状态。
pub(super) struct RoutingSuppressGuard {
    previous: bool,
}

impl RoutingSuppressGuard {
    pub(super) fn enter() -> Self {
        let previous = ROUTING_SUPPRESSED.with(|flag| {
            let prev = flag.get();
            flag.set(true);
            prev
        });
        Self { previous }
    }
}

impl Drop for RoutingSuppressGuard {
    fn drop(&mut self) {
        ROUTING_SUPPRESSED.with(|flag| flag.set(self.previous));
    }
}

/// 取回窗口过程对应的宿主裸指针；未安装或处于重入抑制区间时返回 `None`。
///
/// # Safety
///
/// 指针由 `HostPointer` 安装在 `run`/`pump` 期间，指向不会移动的 `Host`；
/// 通过它访问宿主时必须保证同一时刻没有其它引用。
unsafe fn host_pointer(hwnd: HWND) -> Option<*mut Host> {
    if ROUTING_SUPPRESSED.with(Cell::get) {
        return None;
    }
    // 安全：读取窗口的 user data 槽；未安装时为零。
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Host;
    (!pointer.is_null()).then_some(pointer)
}

#[cfg(test)]
mod tests;
