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

/// 唤醒窗口的 UI 线程，drain OLE drop target 排队的路径。
pub(crate) fn post_drop_drain(hwnd: HWND) -> bool {
    // 安全：HWND 由窗口条目持有；消息只排队，不跨线程解引用。
    unsafe { PostMessageW(Some(hwnd), host_message::DROP, WPARAM(0), LPARAM(0)).is_ok() }
}

/// `SPI_GETWHEELSCROLLLINES` 的哨兵值：一个 notch 滚动一页。
const WHEEL_PAGESCROLL: u32 = u32::MAX;
/// 查询失败时的缺省行数；与 Windows 的常用缺省一致。
const DEFAULT_WHEEL_LINES: u32 = 3;
/// 一个 notch 的滚轮单位。
const WHEEL_NOTCH_UNITS: i64 = 120;
/// ADR-0010 的一行逻辑像素高度。
const WHEEL_LINE_HEIGHT: i64 = 24;

/// 一个宿主回合里最多交付的轮数。轮与轮之间结算请求；就绪状态由结算或
/// continuation 新登记产生。达到上限时剩余 step 走私有重驱动消息，消息循环
/// 先处理输入与唤醒，不会被无界的任务链饿死。
const MAX_DELIVERY_ROUNDS: usize = 8;

/// 当前系统设置的滚轮行数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WheelLines {
    /// 系统设置关闭了滚轮滚动。
    Disabled,
    /// 一个 notch 滚动固定行数。
    Lines(u32),
    /// 一个 notch 滚动一页；页高在应用偏移时传入。
    Page,
}

impl WheelLines {
    /// 一个 notch 的逻辑像素；`page` 只由 `Page` 使用。
    fn notch_pixels(self, page: i32) -> i64 {
        match self {
            Self::Disabled | Self::Lines(0) => 0,
            Self::Lines(lines) => i64::from(lines) * WHEEL_LINE_HEIGHT,
            Self::Page => i64::from(page.max(1)),
        }
    }
}

/// 一个 activation 的滚轮累积器与锚点。
///
/// 单位是 1/120 notch 的逻辑像素；正值表示向前滚动（内容向上）。
#[derive(Clone, Copy, Debug)]
struct WheelScroll {
    lines: WheelLines,
    accumulator: i64,
    anchor: i64,
}

impl WheelScroll {
    fn from_system() -> Self {
        Self {
            lines: system_wheel_lines(),
            accumulator: 0,
            anchor: 0,
        }
    }

    fn reset(&mut self) {
        self.accumulator = 0;
        self.anchor = 0;
    }

    /// 行数设置变化时丢弃未应用的 residue。
    fn set_lines(&mut self, lines: WheelLines) {
        if lines != self.lines {
            self.lines = lines;
            self.reset();
        }
    }

    /// 返回本事件应移动的逻辑像素；正向 notch 使 offset 减小。
    ///
    /// `page` 是 `WheelLines::Page` 使用的逻辑页高。
    fn step(&mut self, delta: i32, page: i32) -> i32 {
        if matches!(self.lines, WheelLines::Disabled | WheelLines::Lines(0)) {
            self.reset();
            return 0;
        }
        let notch = self.lines.notch_pixels(page);
        self.accumulator = self
            .accumulator
            .saturating_add(i64::from(delta).saturating_mul(notch));
        let pixels = self.accumulator / WHEEL_NOTCH_UNITS;
        let step = pixels.saturating_sub(self.anchor);
        self.anchor = pixels;
        step.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }

    /// UIA 小步长的行像素；与一个滚轮 notch 使用同一系统设置。
    fn line_step(&self, page: i32) -> i32 {
        i32::try_from(self.lines.notch_pixels(page)).unwrap_or(i32::MAX)
    }
}

fn system_wheel_lines() -> WheelLines {
    let mut lines = DEFAULT_WHEEL_LINES;
    // 安全：pvParam 指向本地 u32；SPI_GETWHEELSCROLLLINES 只写入该值。
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&raw mut lines).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if result.is_err() {
        return WheelLines::Lines(DEFAULT_WHEEL_LINES);
    }
    wheel_lines_from(lines)
}

/// 把 `SPI_GETWHEELSCROLLLINES` 的原始值映射为滚动单位。
fn wheel_lines_from(lines: u32) -> WheelLines {
    match lines {
        0 => WheelLines::Disabled,
        WHEEL_PAGESCROLL => WheelLines::Page,
        lines => WheelLines::Lines(lines),
    }
}

/// caret 闪烁定时器；OS 原生编辑控件的缺省周期约为 530ms。
const CARET_BLINK_TIMER: usize = 1;
const CARET_BLINK_MS: u32 = 530;

/// 采样当前 Windows 偏好；读取失败或值缺失时使用默认值。
fn sample_system_preferences() -> SystemPreferences {
    SystemPreferences::new(high_contrast_enabled(), text_scale_percent())
}

/// Windows 原生的系统偏好采样；宿主默认安装它。
pub(crate) struct NativeSystemPreferencesProvider;

impl SystemPreferencesProvider for NativeSystemPreferencesProvider {
    fn sample(&mut self) -> SystemPreferences {
        sample_system_preferences()
    }
}

fn high_contrast_enabled() -> bool {
    let mut high_contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // 安全：cbSize 与缓冲区一致，API 只写入这个结构。
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            high_contrast.cbSize,
            Some((&mut high_contrast as *mut HIGHCONTRASTW).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
    };
    result.is_ok() && high_contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

fn text_scale_percent() -> u16 {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // 安全：键名与值名是静态字符串，输出缓冲区与长度匹配。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Accessibility"),
            w!("TextScaleFactor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS && size == size_of::<u32>() as u32 {
        u16::try_from(value).unwrap_or(100)
    } else {
        100
    }
}

fn high_contrast_colors() -> HighContrastColors {
    HighContrastColors {
        window: system_color(COLOR_WINDOW),
        window_text: system_color(COLOR_WINDOWTEXT),
        button_face: system_color(COLOR_BTNFACE),
        button_highlight: system_color(COLOR_BTNHIGHLIGHT),
        button_shadow: system_color(COLOR_BTNSHADOW),
        gray_text: system_color(COLOR_GRAYTEXT),
        highlight: system_color(COLOR_HIGHLIGHT),
        highlight_text: system_color(COLOR_HIGHLIGHTTEXT),
        window_frame: system_color(COLOR_WINDOWFRAME),
    }
}

fn system_color(index: SYS_COLOR_INDEX) -> [u8; 4] {
    // 安全：GetSysColor 只读取当前主题的缓存颜色，没有指针参数。
    let value = unsafe { GetSysColor(index) };
    [
        (value & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        ((value >> 16) & 0xFF) as u8,
        255,
    ]
}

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

/// 当前设备代的丢失状态；代际、丢失位与丢失序号必须一起读写。
struct DeviceLossState {
    generation: u64,
    lost: bool,
    /// 每次新的丢失递增；恢复只在序号未变时清除信号。
    epoch: u64,
}

/// 当前设备代的丢失信号。
///
/// wgpu 的设备丢失回调在任意线程运行，只允许置位并投递一条合并消息；
/// 回调不接触 Host、Runtime、surface 或 scene。代际号让旧设备的迟到回调
/// 无法触发新设备的恢复。
struct DeviceLossSignal {
    state: Mutex<DeviceLossState>,
    pending: AtomicBool,
    /// 当前接收 `DEVICE_LOSS` 的 HWND 值；零表示没有可投递的窗口。
    target: AtomicIsize,
}

impl DeviceLossSignal {
    fn new() -> Self {
        Self {
            state: Mutex::new(DeviceLossState {
                generation: 0,
                lost: false,
                epoch: 0,
            }),
            pending: AtomicBool::new(false),
            target: AtomicIsize::new(0),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DeviceLossState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_generation(&self, generation: u64) {
        self.lock().generation = generation;
        // 上一代的在途消息不再代表新设备；新回调会重新投递。
        self.pending.store(false, Ordering::SeqCst);
    }

    fn raise(&self, generation: u64) {
        let accepted = {
            let mut state = self.lock();
            if state.generation != generation {
                false
            } else {
                state.lost = true;
                state.epoch = state.epoch.wrapping_add(1);
                true
            }
        };
        if accepted {
            self.post(generation);
        }
    }

    fn mark_lost(&self) {
        let mut state = self.lock();
        state.lost = true;
        state.epoch = state.epoch.wrapping_add(1);
    }

    fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// 回调驱动的投递；旧代设备的迟到回调被信号代际淘汰。
    fn post(&self, generation: u64) {
        if self.lock().generation != generation {
            return;
        }
        self.post_from_host(generation);
    }

    /// 宿主驱动的投递；没有存活目标时保留信号，等目标出现。
    ///
    /// 失败的 staging 会先把信号代际推进到未发布的设备，因此这里不按信号
    /// 代际过滤；`generation` 是宿主已发布的代际，派发端用它淘汰重建完成后
    /// 的迟到消息。
    fn post_from_host(&self, generation: u64) {
        if self.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(target) = self.target() else {
            self.pending.store(false, Ordering::SeqCst);
            return;
        };
        // 安全：PostMessageW 是线程安全的；失败只释放合并标志，信号仍在。
        if unsafe {
            PostMessageW(
                Some(target),
                host_message::DEVICE_LOSS,
                WPARAM(generation as usize),
                LPARAM(0),
            )
        }
        .is_err()
        {
            self.pending.store(false, Ordering::SeqCst);
        }
    }

    fn observed(&self) {
        self.pending.store(false, Ordering::SeqCst);
    }

    /// 只有丢失序号仍等于 `epoch` 时清除；恢复期间的新丢失不会被吞掉。
    fn clear_if(&self, epoch: u64) -> bool {
        let mut state = self.lock();
        if state.epoch != epoch {
            return false;
        }
        state.lost = false;
        self.observed();
        true
    }

    fn is_lost(&self) -> bool {
        self.lock().lost
    }

    fn set_target(&self, hwnd: Option<HWND>) -> bool {
        let previous = self
            .target
            .swap(hwnd.map_or(0, |hwnd| hwnd.0 as isize), Ordering::SeqCst);
        previous != self.target.load(Ordering::SeqCst)
    }

    fn target(&self) -> Option<HWND> {
        let value = self.target.load(Ordering::SeqCst);
        (value != 0).then_some(HWND(value as *mut core::ffi::c_void))
    }
}

/// 为新 device 安装丢失回调，并让信号接受这一代。
///
/// 调用发生在 surface 配置与渲染器创建之前：staging 期间的丢失也必须进入
/// 信号。每次尝试安装自己的代际；staging 失败时丢弃设备的迟到回调不会与
/// 之后发布的设备代际重合。
fn install_loss_callback(device: &wgpu::Device, loss: &Arc<DeviceLossSignal>, generation: u64) {
    loss.set_generation(generation);
    let loss = Arc::clone(loss);
    device.set_device_lost_callback(move |_reason, _message| loss.raise(generation));
}

/// 设备丢失后的宿主阶段；丢失信号跨重建保留，阶段决定是否还欠一次呈现。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LossPhase {
    /// 没有未处理的丢失。
    Clear,
    /// 信号已置位，等待下一次重建。
    Pending,
    /// 已重建但还没有成功呈现；此时不重复创建设备。
    AwaitingPresent,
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

/// 从 Host 取出的一次弹窗工作；presenter 在调用期间不持有 Host 引用。
struct FileDialogWork {
    presenter: Box<dyn FileDialogPresenter>,
    /// presenter 来自 Host 的注入槽，调用后需要放回。
    restore: bool,
    anchor: HostWindowId,
    options: FileDialogOptions,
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
    /// 从一个已声明窗口目录的 Runtime 创建宿主；primary 未打开时由宿主首次显示。
    ///
    /// 每个存活窗口创建一个 HWND 与 DX12 surface；device、queue 与 renderer
    /// 在窗口之间共享。优先硬件适配器，失败时回退 WARP。
    ///
    /// `StayResident` 会话必须同时声明托盘，否则返回
    /// [`HostError::Session`] 的 [`SessionError::TrayRequired`]；托盘命令缺少
    /// 应用级处理器时返回 [`HostError::Tray`]。
    pub fn open(mut runtime: Runtime, config: HostConfig) -> Result<Self, HostError> {
        // 安全：进程级 DPI 设置；重复设置失败时保持已有策略。
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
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
        // 资产在创建任何原生窗口之前注册并校验；坏资产是启动错误，不是绘制错误。
        let scene_cache = match config.text_assets {
            Some(assets) => SceneCache::with_text_assets(assets).map_err(HostError::TextAssets)?,
            None => SceneCache::new(),
        };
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
            .copied()
            .ok_or_else(|| {
                HostError::Window(String::from("the primary window is not live after show"))
            })?;

        let menu = build_window_menu(&runtime, primary_info.window)?;
        let (window, menu) = NativeWindow::new(primary_info.spec, hinstance, menu)?;
        let menu = complete_window_menu(menu)?;
        let hwnd = window.hwnd;
        // 安全：HWND 在窗口条目析构前有效；定时器随窗口销毁。
        let blink_timer = unsafe { SetTimer(Some(hwnd), CARET_BLINK_TIMER, CARET_BLINK_MS, None) };
        let blink_timer = (blink_timer != 0).then_some(blink_timer);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            // DirectComposition 视觉承载交换链：DWM 合成视觉内容而不是缩放
            // 上一帧，窗口缩放（尤其快速拖动）时文字不会先拉伸再回弹。
            // 代价是 RenderDoc 无法抓取这类交换链。
            backend_options: wgpu::BackendOptions {
                dx12: wgpu::Dx12BackendOptions {
                    presentation_system: wgpu::Dx12SwapchainKind::DxgiFromVisual,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = create_surface(&instance, hwnd, hinstance)?;
        let (adapter, device, queue) = request_backend(&instance, &surface)?;
        // 回调在配置与渲染器创建之前安装：staging 期间的丢失也必须进入信号，
        // 而不是在第一次取纹理时被当成 API misuse。
        let loss = Arc::new(DeviceLossSignal::new());
        install_loss_callback(&device, &loss, 1);
        let surface_config = surface_configuration(&adapter, &surface, hwnd)?;
        surface.configure(&device, &surface_config);
        let format = surface_config.format;
        let target = target_config(format, surface_config.width, surface_config.height)?;
        let renderer = GpuRenderer::from_parts(&device, &queue, target, RenderPalette::default());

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

        let mut host = Self {
            runtime,
            _instance: instance,
            adapter,
            device,
            queue,
            renderer,
            renderer_target: target,
            scene_cache,
            format,
            hinstance,
            wake,
            windows: BTreeMap::new(),
            hwnds: BTreeMap::new(),
            revision: 0,
            show_windows: config.visible,
            system_preferences,
            preferences_provider: Box::new(NativeSystemPreferencesProvider),
            #[cfg(test)]
            settings_sample: None,
            dispatching: None,
            routing_suppressed: false,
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
            counters: RenderCounters::default(),
            #[cfg(test)]
            injected_rebuild_failures: 0,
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
        host.insert_window(WindowHost::new(
            window,
            menu,
            primary_info.window,
            primary_info.spec.title().to_owned(),
            surface,
            surface_config,
            blink_timer,
        ));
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

    /// 当前 device 使用的适配器；用于日志、验收记录与设备丢失诊断。
    ///
    /// `fallback` 表示软件回退（WARP），由 `device_type` 为 `Cpu` 判定。该信息
    /// 不参与渲染能力协商。
    pub fn adapter_info(&self) -> GpuAdapterInfo {
        adapter_info_of(&self.adapter)
    }

    /// 宿主当前采用的系统偏好。
    ///
    /// 可见宿主在启动与 `WM_SETTINGCHANGE` 时采样；隐藏宿主默认不读取系统设置。
    pub const fn system_preferences(&self) -> SystemPreferences {
        self.system_preferences
    }

    /// 替换宿主的系统偏好；变化让所有存活窗口在下一帧重绘。
    ///
    /// 偏好属于宿主输入，不修改应用模型、不触发 `on:input`，也不改变呈现版本。
    pub fn set_system_preferences(&mut self, preferences: SystemPreferences) {
        self.refresh_system_preferences(preferences);
    }

    /// 替换系统偏好采样 provider；下一次系统设置广播时生效。
    ///
    /// 隐藏宿主与测试可以注入自己的实现，避免读取真实系统设置；默认实现读取
    /// Windows 无障碍设置。
    pub fn set_system_preferences_provider(
        &mut self,
        provider: impl SystemPreferencesProvider + 'static,
    ) {
        self.preferences_provider = Box::new(provider);
    }

    fn refresh_system_preferences(&mut self, preferences: SystemPreferences) -> bool {
        if self.system_preferences == preferences {
            return false;
        }
        self.system_preferences = preferences;
        for window in self.windows.values_mut() {
            note_preference_change(window);
        }
        true
    }

    fn current_system_preferences(&mut self) -> SystemPreferences {
        #[cfg(test)]
        {
            if let Some(preferences) = self.settings_sample {
                return preferences;
            }
        }
        self.preferences_provider.sample()
    }

    /// 指定窗口当前已提交的呈现描述；嵌入方与测试可据此按 Node ID 或标签定位。
    ///
    /// 场景几何与 `scene(key)` 使用同一份快照；隐藏窗口和已关闭窗口返回错误。
    pub fn presentation(&self, key: &str) -> Result<PresentationSnapshot, HostError> {
        let ctx = self.window_ctx(key)?;
        self.runtime
            .presentation_of(ctx)
            .map_err(HostError::Snapshot)
    }

    fn window_ctx(&self, key: &str) -> Result<WindowCtx, HostError> {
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

    /// 安装测试或嵌入方的文件选择器；未安装时可见宿主使用原生对话框。
    ///
    /// 注入的 presenter 会收到打开、保存与选择文件夹请求；它必须按
    /// [`FileDialogOptions::kind`] 返回合法路径数量。原生弹窗期间拒绝替换。
    /// 隐藏宿主没有注入 presenter 时，请求以 `Unsupported` 完成，不会打开
    /// 真实对话框。
    ///
    /// # Errors
    ///
    /// 弹窗进行中时返回 [`HostError::Window`]。
    pub fn set_file_dialog_presenter(
        &mut self,
        presenter: impl FileDialogPresenter + 'static,
    ) -> Result<(), HostError> {
        if self.file_dialog_active {
            return Err(HostError::Window(String::from(
                "cannot replace the file dialog presenter while a dialog is active",
            )));
        }
        self.file_dialog_presenter = Some(Box::new(presenter));
        Ok(())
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
        if !self.runtime.windows().is_empty() {
            self.render()?;
        }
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

    /// 处理一条已经派发到窗口过程的消息。
    ///
    /// 输入处理放在窗口过程而不是消息循环里，因为系统的模态拖动/缩放循环会
    /// 直接调用窗口过程，消息循环在此期间收不到任何消息。注册表消息是宿主级
    /// 的：任一 HWND 收到唤醒都交付全部 worker 结果，再逐窗口比较快照重绘；
    /// 尚未实现的保留消息被显式忽略，不会落入窗口输入路由。
    fn handle_message(&mut self, hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) {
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
        if let Err(error) = self.repaint_changed_windows() {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 处理设备丢失消息；代际不匹配或信号已被呈现清除时忽略该消息，
    /// 但仍在等待重建时补发一条已发布代际的恢复消息。
    fn handle_device_loss(&mut self, wparam: WPARAM) {
        self.loss.observed();
        let generation = wparam.0 as u64;
        if generation != self.device_generation {
            // 丢弃的 staging 设备或旧设备的迟到消息可能先占住合并标志，把失败
            // 尝试的重试挡掉；仍在等待重建时补发一条已发布代际的消息。
            if self.loss_phase == LossPhase::Pending && self.loss.is_lost() {
                self.loss.post_from_host(self.device_generation);
            }
            return;
        }
        if !self.loss.is_lost() {
            return;
        }
        self.loss_phase = LossPhase::Pending;
        // 可重试的失败已经排入恢复消息；只有锁存的终止错误进入消息循环。
        if let Err(error) = self.recover_device()
            && self.latched_loss.is_some()
        {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 结算运行时队列里的窗口与会话请求；有动作生效时重定向前台。
    ///
    /// 窗口请求先于会话动作结算；`StayResident` 的零窗口会话可以继续接收
    /// 托盘与 worker 消息。隐藏模式从不显示原生窗口，不抢前台；系统前台策略
    /// 拒绝时忽略错误，运行时焦点与输入路由不受影响。
    fn settle_requests(&mut self) -> Result<(), HostError> {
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
    fn session_running(&self) -> bool {
        self.runtime.session_alive()
            && (self.runtime.session_policy() == SessionPolicy::StayResident
                || !self.runtime.windows().is_empty())
    }

    /// 第一次需要 OLE 时初始化 UI 线程的 STA；失败原因被缓存。
    ///
    /// 文件对话框与后续剪贴板/拖放共用这一个套间；注入 presenter 的隐藏
    /// 宿主不会走到这里。
    fn ensure_ole(&mut self) -> Result<(), OleError> {
        if self.ole.is_some() {
            return Ok(());
        }
        if let Some(error) = &self.ole_error {
            return Err(error.clone());
        }
        match OleApartment::initialize() {
            Ok(ole) => {
                self.ole = Some(ole);
                Ok(())
            }
            Err(error) => {
                self.ole_error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// 校验锚点并取出 presenter；失败时不改变 Host 的 presenter 槽。
    fn file_dialog_work(
        &mut self,
        request: &FileDialogRequest,
    ) -> Result<FileDialogWork, FileDialogError> {
        let anchor = request.anchor();
        let Some(window) = self.windows.get(anchor.key()) else {
            return Err(FileDialogError::AnchorClosed);
        };
        if window.ctx != anchor || !self.runtime.window_accepts_input(anchor) {
            return Err(FileDialogError::AnchorClosed);
        }
        let anchor = to_anchor(window.hwnd());
        let options = request.options().clone();
        let (presenter, restore) = match self.file_dialog_presenter.take() {
            Some(presenter) => (presenter, true),
            None if self.show_windows => {
                self.ensure_ole().map_err(file_dialog_ole_error)?;
                (
                    Box::new(NativeFileDialog) as Box<dyn FileDialogPresenter>,
                    false,
                )
            }
            None => return Err(FileDialogError::Unsupported),
        };
        self.file_dialog_active = true;
        Ok(FileDialogWork {
            presenter,
            restore,
            anchor,
            options,
        })
    }

    /// 保存宿主结果并结算它引起的交付、窗口与重绘变化。
    fn finish_file_dialog(
        &mut self,
        request: FileDialogRequest,
        outcome: FileDialogOutcome,
        presenter: Option<Box<dyn FileDialogPresenter>>,
    ) -> Result<(), HostError> {
        if let Some(presenter) = presenter {
            self.file_dialog_presenter = Some(presenter);
        }
        self.file_dialog_active = false;
        let anchor = request.anchor().key();
        let outcome = validated_file_dialog_outcome(request.options(), outcome);
        match self.runtime.complete_file_dialog_request(request, outcome) {
            Ok(()) | Err(FileDialogRequestError::Stale) => {}
            Err(error) => {
                self.drain_runtime_diagnostics(Some(anchor));
                return Err(HostError::FileDialog(error));
            }
        }
        self.drain_runtime_diagnostics(Some(anchor));
        // 宿主任务完成后的 continuation 同样可能排队关闭/隐藏；结算解除
        // epoch 时用同一条重驱动路径。
        self.drive_and_settle()?;
        self.sync_windows()?;
        if std::mem::take(&mut self.focus_after_sync) {
            self.focus_native_focused_window()?;
        }
        self.repaint_changed_windows()?;
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        Ok(())
    }

    /// 把运行时焦点窗口置前；只在应用已经持有前台时重定向，绝不从其它进程抢焦点。
    ///
    /// 隐藏模式或目标窗口已关闭时什么也不做。`SetForegroundWindow` 会同步派发
    /// 焦点消息；调用期间禁止路由，避免重入正被借出的宿主。被抑制的
    /// `WM_KILLFOCUS` 由这里显式结算，否则旧窗口的按下瞬态与 IME 组合会残留。
    fn focus_native_focused_window(&mut self) -> Result<(), HostError> {
        // 安全：只读取前台窗口句柄用于比较。
        let previous = unsafe { GetForegroundWindow() };
        if self.key_for(previous).is_none() {
            return Ok(());
        }
        let Some(key) = self.runtime.focused_window().map(|window| window.key()) else {
            return Ok(());
        };
        let Some(window) = self.windows.get(key) else {
            return Ok(());
        };
        if !window.native.shown || window.close_requested || !window.enabled {
            return Ok(());
        }
        let hwnd = window.hwnd();
        self.without_routing(None, |_| unsafe {
            let _ = SetForegroundWindow(hwnd);
        });
        if previous == hwnd {
            return Ok(());
        }
        let Some(previous_key) = self.key_for(previous) else {
            return Ok(());
        };
        let losing = self
            .windows
            .get(previous_key)
            .map(|window| (window.ctx, window.close_requested));
        if losing.is_none_or(|(ctx, closing)| closing || !self.runtime.window_visible(ctx)) {
            return Ok(());
        }
        self.with_window(previous_key, |host, window| host.focus_lost(window))
    }

    /// 一条指向某个窗口的消息；调用方已按 HWND 路由。
    fn handle_window_message(
        &mut self,
        window: &mut WindowHost,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        if message == WM_SETTINGCHANGE {
            // 滚轮行数按 activation 缓存；系统广播设置变化时重新读取，
            // 值变化会丢弃未应用的 residue。
            window.wheel.set_lines(system_wheel_lines());
            // 高对比度与文本缩放也随广播变化；当前窗口已从 map 取出，批量
            // 刷新只覆盖其余窗口。接收窗口在这里补上同一组副作用：标记重绘、
            // 推进环境代际，并保持偏好重绘前的行窗口，否则紧随其后的重绘会
            // 按新行高重算窗口并卸载行（ADR-0022）。
            let preferences = self.current_system_preferences();
            if self.refresh_system_preferences(preferences) {
                note_preference_change(window);
            }
            return Ok(());
        }
        if window.close_requested || !self.runtime.window_accepts_input(window.ctx) {
            // 关闭、隐藏或等待关闭确认的窗口不接受输入；迟到的唤醒由宿主的
            // 窗口级路径丢弃结果。
            return Ok(());
        }
        // 任何输入都让 caret 立即可见，之后由闪烁定时器继续。
        if matches!(
            message,
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_MOUSEMOVE | WM_CHAR | WM_KEYDOWN
        ) && !window.caret_visible
        {
            window.caret_visible = true;
            window.paint_requested = true;
        }
        if matches!(message, WM_CHAR | WM_KEYDOWN) {
            if !window.keyboard_modality {
                window.keyboard_modality = true;
                window.paint_requested = true;
                bump_env_generation(window);
            }
        } else if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) && window.keyboard_modality {
            window.keyboard_modality = false;
            window.paint_requested = true;
            bump_env_generation(window);
        }
        if matches!(
            message,
            WM_LBUTTONDOWN
                | WM_LBUTTONDBLCLK
                | WM_LBUTTONUP
                | WM_MOUSEMOVE
                | WM_MOUSEWHEEL
                | WM_KEYDOWN
        ) {
            // 输入必须命中当前滚动偏移的场景；surface 被遮挡时渲染可能没有
            // 更新 `window.scene`，这里先补一次只重建、不呈现的同步。
            self.refresh_input_scene(window)?;
        }
        if message == WM_LBUTTONDOWN {
            self.pointer_pressed(window, lparam)
        } else if message == WM_LBUTTONDBLCLK {
            self.pointer_pressed_count(window, lparam, 2)
        } else if message == WM_LBUTTONUP {
            self.pointer_released(window, lparam)
        } else if message == WM_MOUSEMOVE {
            self.pointer_moved(window, lparam)
        } else if message == WM_MOUSEWHEEL {
            self.wheel_scrolled(window, wparam)
        } else if message == WM_MOUSEHWHEEL {
            Ok(())
        } else if message == WM_MOUSELEAVE {
            self.pointer_left(window)
        } else if message == WM_CAPTURECHANGED {
            self.capture_lost(window)
        } else if message == WM_CHAR {
            self.char_typed(window, wparam, lparam)
        } else if message == WM_KEYDOWN {
            self.key_down(window, wparam, lparam)
        } else if message == WM_IME_STARTCOMPOSITION {
            self.ime_start(window)
        } else if message == WM_IME_COMPOSITION {
            self.ime_composition(window, lparam)
        } else if message == WM_IME_ENDCOMPOSITION {
            window.pressed = None;
            window.pressed_dblclick = None;
            self.ime_cancel(window)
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
        } else {
            Ok(())
        }
    }

    /// `WM_PAINT` 的宿主处理；错误留给消息循环返回。
    fn paint(&mut self, hwnd: HWND) {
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
    fn close_from_window(&mut self, hwnd: HWND, source: CloseSource) {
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

    /// 闪烁 caret；只有聚焦输入、非组合且窗口在前台时才翻转。
    fn blink_caret(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let (focused, composing) = self.with_presentation(window, |snapshot| {
            (
                focused_input(snapshot).is_some(),
                focused_composition(snapshot),
            )
        })?;
        // 隐藏窗口无法成为前台窗口；测试可以注入前台状态覆盖真实查询。
        #[cfg(test)]
        let foreground = window
            .foreground
            .unwrap_or_else(|| unsafe { GetForegroundWindow() } == window.hwnd());
        // 安全：只读取前台窗口句柄用于比较。
        #[cfg(not(test))]
        let foreground = unsafe { GetForegroundWindow() } == window.hwnd();
        let visible = blinked(window.caret_visible, focused, composing, foreground);
        if visible == window.caret_visible {
            return Ok(());
        }
        window.caret_visible = visible;
        window.paint_requested = true;
        Ok(())
    }

    /// 按逻辑尺寸调整指定窗口的客户区并立即重绘；供嵌入方与测试使用。
    ///
    /// 与 `WM_SIZE` 一样结束环境偏好留下的行窗口 defer：视口高度已经变化，
    /// 随后的重绘按新几何重新挂载窗口化 `For` 的行。`SetWindowPos` 在禁止
    /// 路由的作用域内执行，嵌套的 `WM_SIZE` 不会到达窗口过程，因此这里显式
    /// 记录几何变化。客户区没有实际变化的同尺寸调用不算几何变化：defer 与
    /// 已挂载行窗口保持，直到真正的滚动、尺寸或结构变化。
    ///
    /// # Errors
    ///
    /// 窗口尺寸调整失败时返回 [`HostError::Window`]；随后的重绘可能返回
    /// surface 或渲染错误。
    pub fn resize(
        &mut self,
        key: &str,
        logical_width: u32,
        logical_height: u32,
    ) -> Result<(), HostError> {
        let hwnd = self
            .hwnd(key)
            .ok_or_else(|| HostError::UnknownWindow(key.to_owned()))?;
        let key = self
            .key_for(hwnd)
            .expect("the HWND belongs to a live window");
        // 调整前的客户区；只有实际变化才结束偏好 defer。
        let previous_client = client_size(hwnd)?;
        // 安全：HWND 在窗口条目析构前有效。
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let dpi = dpi.max(96);
        let scale = dpi as f32 / 96.0;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: (logical_width as f32 * scale) as i32,
            bottom: (logical_height as f32 * scale) as i32,
        };
        // 菜单栏属于非客户区；与 WM_GETDPISCALEDSIZE 使用同一个原生查询。
        // 安全：hwnd 属于本窗口条目。
        let has_menu = !unsafe { GetMenu(hwnd) }.is_invalid();
        // 安全：rect 由本地值初始化；按窗口 DPI 计算含菜单栏的非客户区。
        unsafe {
            AdjustWindowRectExForDpi(
                &mut rect,
                WS_OVERLAPPEDWINDOW,
                has_menu,
                WINDOW_EX_STYLE::default(),
                dpi,
            )
        }
        .map_err(|error| HostError::Window(error.to_string()))?;
        let physical_width = rect.right - rect.left;
        let physical_height = rect.bottom - rect.top;
        // 只调整窗口尺寸，位置与 Z 序不变。WM_SIZE 会同步进入窗口过程；
        // 调整期间禁止路由，避免重入正在借出的宿主。
        self.without_routing(None, |_| unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                physical_width,
                physical_height,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        })
        .map_err(|error| HostError::Window(error.to_string()))?;
        // 消息路由被抑制，`SetWindowPos` 同步送出的 `WM_SIZE` 没有经过
        // 窗口过程；与窗口过程里的尺寸处理一致，客户区确实变化时显式结束
        // 偏好 defer，下面的重绘就会按新视口高度重算挂载窗口。同尺寸调用
        // 保持 defer 与已挂载行，避免一次空调整卸载行并丢弃本地编辑状态。
        if client_size(hwnd)? != previous_client {
            self.note_window_geometry_changed(hwnd);
        }
        self.render_key(key)
    }

    /// 呈现所有可见窗口；每个窗口构建自己的场景，共享 device/queue/renderer。
    ///
    /// # Errors
    ///
    /// 任一窗口的 surface、场景或绘制失败时返回对应错误。
    pub fn render(&mut self) -> Result<(), HostError> {
        self.reject_latched_loss()?;
        for key in self.windows.keys().copied().collect::<Vec<_>>() {
            self.render_key(key)?;
        }
        Ok(())
    }

    /// 窗口尺寸或 DPI 改变后行窗口重新参与同步；与偏好驱动的重绘不同，
    /// 视口高度已经变化，必须按新几何重新挂载。
    fn note_window_geometry_changed(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        if let Some(window) = self.windows.get_mut(key) {
            window.defer_row_window_sync = false;
        }
    }

    fn render_key(&mut self, key: &'static str) -> Result<(), HostError> {
        self.with_window(key, |host, window| {
            if window.close_requested {
                return Ok(());
            }
            host.render_fresh(window)
        })
    }

    /// 用该窗口最新的呈现快照重绘；隐藏或已关闭的窗口什么也不做。
    fn render_fresh(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let snapshot = match self.runtime.presentation_of(window.ctx) {
            Ok(snapshot) => snapshot,
            Err(WindowError::Hidden) => return Ok(()),
            Err(error) => return Err(HostError::Snapshot(error)),
        };
        self.render_window(window, snapshot)
    }

    /// 重绘当前窗口：运行时呈现未变时复用缓存快照，否则重建快照。
    fn render_current(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        if window.last_snapshot.is_some() && window.snapshot_revision == revision {
            return self.render_cached(window);
        }
        self.render_fresh(window)
    }

    /// 读取当前呈现快照：版本未变时借用缓存（取出再放回），否则重建一次。
    fn with_presentation<T>(
        &mut self,
        window: &mut WindowHost,
        read: impl FnOnce(&PresentationSnapshot) -> T,
    ) -> Result<T, HostError> {
        let revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        if window.last_snapshot.is_some() && window.snapshot_revision == revision {
            let Some(snapshot) = window.last_snapshot.take() else {
                unreachable!("the cache check guarantees a snapshot");
            };
            let value = read(&snapshot);
            window.last_snapshot = Some(snapshot);
            return Ok(value);
        }
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        Ok(read(&snapshot))
    }

    /// 输入前确保内存场景使用当前快照、环境与滚动偏移。
    ///
    /// `render_window` 在 surface `Timeout`/`Occluded` 时不会更新 `window.scene`；
    /// 指针与键盘输入必须命中最新偏移的场景，因此这里只重建，不呈现。
    ///
    /// 这是纯构建：不运行行 factory，也不调用 `set_row_windows`。第一遍
    /// 场景连同行窗口目标一起返回，由 [`Host::refresh_input_scene`] 在场景
    /// 构建的调用栈之外完成结构 turn（ADR：结构变化不能藏在构建里）。
    fn ensure_scene(&mut self, window: &mut WindowHost) -> Result<Option<PendingScene>, HostError> {
        // 运行时版本已经前进时缓存快照不再可信；行窗口更新、输入 turn 与
        // 环境代际也会改变版本。
        let revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        // 输入前用最近一次构建的场景重命中指针；悬停变了说明这份场景已经
        // 不能表达当前瞬态，必须重建。
        let hover_changed = self.rehit_hover(window);
        let fresh = !hover_changed
            && window.scene.as_ref().is_some_and(|scene| {
                let key = scene.cache_key();
                scene.scroll_offset() == window.scroll_offset
                    && key.snapshot_revision() == revision
                    && key.env_generation() == window.env_generation
                    && !window.reveal_requested
            });
        if fresh {
            return Ok(None);
        }
        // 偏好驱动的重绘保持已挂载行窗口（ADR-0022）：输入路径与绘制路径
        // 使用同一判据。只有需要换快照时才记下上一份快照的行带元数据：
        // 焦点、文本编辑与外观变化不改变它；行带身份、挂载起点、行高声明
        // 或总行数变化才重算窗口。
        let stale = window.snapshot_revision != revision || window.last_snapshot.is_none();
        let deferred_bands = if stale && window.defer_row_window_sync {
            window
                .last_snapshot
                .as_ref()
                .map(|snapshot| snapshot.row_bands().to_vec())
        } else {
            None
        };
        if stale {
            match self.runtime.presentation_of(window.ctx) {
                Ok(snapshot) => {
                    window.last_snapshot = Some(snapshot);
                    window.snapshot_revision = revision;
                }
                Err(WindowError::Hidden) => return Ok(None),
                Err(error) => return Err(HostError::Snapshot(error)),
            }
        }
        // 快照先取出再放回：输入前同步场景不复制 snapshot。
        let Some(snapshot) = window.last_snapshot.take() else {
            return Ok(None);
        };
        let result = (|| {
            let (width, height) = client_size(window.hwnd())?;
            if width == 0 || height == 0 {
                window.accessibility.clear();
                return Ok(None);
            }
            let scene = self.build_scene_with_reveal(window, &snapshot, width, height, false)?;
            // 快照没变时行带必然相同；显露可能已经改变滚动偏移并清除
            // defer，此时按新几何同步窗口。
            let deferred = window.defer_row_window_sync
                && (!stale || deferred_bands.as_deref() == Some(snapshot.row_bands()));
            let row_windows = if deferred {
                PendingRowWindows::default()
            } else {
                window.defer_row_window_sync = false;
                pending_row_windows(&scene)
            };
            Ok(Some(PendingScene { scene, row_windows }))
        })();
        window.last_snapshot = Some(snapshot);
        window.snapshot_revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        result
    }

    /// 输入前把场景推进到最终状态：纯构建之后，在构建调用栈之外应用行窗口。
    fn refresh_input_scene(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let Some(pending) = self.ensure_scene(window)? else {
            return Ok(());
        };
        self.settle_input_scene(window, pending)
    }

    /// 结算 [`Host::ensure_scene`] 返回的第一遍场景：应用行窗口并提交最终场景。
    fn settle_input_scene(
        &mut self,
        window: &mut WindowHost,
        pending: PendingScene,
    ) -> Result<(), HostError> {
        let Some(mut snapshot) = window.last_snapshot.take() else {
            return Ok(());
        };
        let result = self.apply_row_windows(window, &mut snapshot, pending);
        match result {
            Ok(scene) => {
                window.snapshot_revision = self
                    .runtime
                    .presentation_revision_of(window.ctx)
                    .unwrap_or(window.snapshot_revision);
                commit_scene(self, window, &snapshot, scene);
                window.preserve_press_on_next_rebuild = false;
                window.last_snapshot = Some(snapshot);
                Ok(())
            }
            Err(error) => {
                // 失败的批量 turn 可能已经推进过 revision（提交后再回滚）：
                // 不把缓存标记成最新，下一次绘制会重新读取快照。
                window.last_snapshot = Some(snapshot);
                Err(error)
            }
        }
    }

    /// 在第一遍场景之后应用批量行窗口，返回最终要呈现的场景。
    ///
    /// 行带目标与运行时当前请求相同（或没有窗口化 `For`）时直接复用第一遍
    /// 场景，不刷新、不建第二遍。任一 band 变化时用运行时的新快照重建第二遍；
    /// 批次被拒绝时保留第一遍场景并把错误报告给调用方。
    ///
    /// 聚焦行超过一行 grace 要离开窗口时，先用仍存活的旧结构完成 blur 并
    /// 取消组合（ADR-0011），已卸载节点不再派发事件。blur 处理器是用户代码，
    /// 可能已经改写树或行带几何；第一遍批次因此失效时用新快照重建并只重试
    /// 一次，而不是把一次正常滚动变成宿主错误。
    fn apply_row_windows(
        &mut self,
        window: &mut WindowHost,
        snapshot: &mut PresentationSnapshot,
        pending: PendingScene,
    ) -> Result<Scene, HostError> {
        let PendingScene {
            mut scene,
            row_windows,
        } = pending;
        if row_windows.is_empty() {
            return Ok(scene);
        }
        let focus_leaves = {
            let offset = scene.scroll_offset() as f32;
            snapshot.focus().is_some_and(|focused| {
                let Some(element) = scene.node(focused) else {
                    return false;
                };
                let content_y = element.rect().y + offset;
                row_windows.bands.iter().any(|(key, request)| {
                    let Some(band) = scene.row_bands().iter().find(|band| band.key() == *key)
                    else {
                        return false;
                    };
                    row_containing(*band, content_y).is_some_and(|row| {
                        row + 1 < request.first() || row > request.first() + request.count()
                    })
                })
            })
        };
        let mut blurred = false;
        if focus_leaves {
            match self.runtime.blur_in(window.ctx) {
                // blur 的处理器与 flush/刷新错误都在报告里，转成可恢复诊断；
                // 只有重入、WrongRuntime 与 Stale 这类调用级拒绝仍升级成
                // 宿主错误。
                Ok(report) => self.surface_report(Some(window.ctx.key()), &report),
                Err(error) => {
                    // 窗口在消息派发中被关闭：没有可 blur 的树，条目马上移除。
                    if matches!(error, WindowError::Stale) && !self.runtime.window_alive(window.ctx)
                    {
                        return Ok(scene);
                    }
                    return Err(HostError::WindowState(error));
                }
            }
            self.cancel_compositions(window)?;
            blurred = true;
        }
        let mut refreshed = false;
        let report = match self.runtime.set_row_windows(window.ctx, &row_windows.bands) {
            Ok(report) => report,
            // activation 已经结束：`settle_requests` 关闭窗口树之后，原生
            // 条目要到下一次 `sync_windows` 才移除。这一帧保留场景，不再
            // 为死窗口跑结构 turn，直到宿主销毁 HWND。
            Err(WindowError::Stale) if !self.runtime.window_alive(window.ctx) => return Ok(scene),
            // blur 改变了树：第一遍场景与批次都可能失效，焦点已经清除，
            // 不再 blur；用新快照重建第一遍并重试一次。
            Err(WindowError::Stale) if blurred => {
                *snapshot = self
                    .runtime
                    .presentation_of(window.ctx)
                    .map_err(HostError::Snapshot)?;
                let (width, height) = client_size(window.hwnd())?;
                if width == 0 || height == 0 {
                    return Ok(scene);
                }
                scene = self.build_scene_with_reveal(window, snapshot, width, height, false)?;
                refreshed = true;
                let retry = pending_row_windows(&scene);
                if retry.is_empty() {
                    return Ok(scene);
                }
                match self.runtime.set_row_windows(window.ctx, &retry.bands) {
                    Ok(report) => report,
                    Err(error @ (WindowError::WrongRuntime | WindowError::DuplicateRowBand)) => {
                        return Err(HostError::WindowState(error));
                    }
                    // 运行时已经回滚请求；宿主保留旧窗口并继续运行。
                    Err(error) => {
                        return self.recover_row_window_failure(window, snapshot, scene, error);
                    }
                }
            }
            // 运行时已经回滚请求；行工厂拒绝新窗口不是致命会话错误。
            Err(error @ (WindowError::WrongRuntime | WindowError::DuplicateRowBand)) => {
                return Err(HostError::WindowState(error));
            }
            Err(error) => {
                return self.recover_row_window_failure(window, snapshot, scene, error);
            }
        };
        // 结构 turn 的 typed fault（绑定读取失败、cleanup panic、被拒绝的
        // staging 写入）属于报告；宿主记录为可恢复诊断，不升级成会话错误。
        self.surface_report(Some(window.ctx.key()), &report);
        if !report.changed() && (!blurred || refreshed) {
            // 未变化的批次复用第一遍；重试路径的第一遍已经来自 blur 后的
            // 新快照，不需要再为焦点清除建一遍。
            return Ok(scene);
        }
        // 结构 turn 已经提交新窗口；快照与第二遍场景都来自新版本。
        *snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let (width, height) = client_size(window.hwnd())?;
        if width == 0 || height == 0 {
            // 零尺寸没有可呈现的几何；保留第一遍场景直到尺寸恢复。
            return Ok(scene);
        }
        self.build_scene_with_reveal(window, snapshot, width, height, false)
    }

    /// 行窗口批次可恢复地失败：保留已提交场景并记录诊断。
    ///
    /// 运行时已经把请求回滚到旧窗口；宿主不把用户 factory 的失败升级成
    /// 会话错误。blur 或处理器写入可能已经改变树，第一遍场景用的快照过期
    /// 时用新快照重建第一遍，保证场景、快照与可访问性树来自同一版本。
    fn recover_row_window_failure(
        &mut self,
        window: &mut WindowHost,
        snapshot: &mut PresentationSnapshot,
        scene: Scene,
        error: WindowError,
    ) -> Result<Scene, HostError> {
        self.note_window_diagnostic(
            window.ctx.key(),
            format!("row window sync failed for {}: {error}", window.ctx.key()),
        );
        let fresh = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        if fresh == *snapshot {
            return Ok(scene);
        }
        *snapshot = fresh;
        let (width, height) = client_size(window.hwnd())?;
        if width == 0 || height == 0 {
            return Ok(scene);
        }
        self.build_scene_with_reveal(window, snapshot, width, height, false)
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

    /// 把一个窗口的新快照渲染到它自己的 surface；共享 renderer 按目标尺寸切换。
    fn render_window(
        &mut self,
        window: &mut WindowHost,
        mut snapshot: PresentationSnapshot,
    ) -> Result<(), HostError> {
        let snapshot_changed = window.last_snapshot.as_ref() != Some(&snapshot);
        if self.render_snapshot(window, &mut snapshot, snapshot_changed)? {
            window.last_snapshot = Some(snapshot);
            window.snapshot_revision = self
                .runtime
                .presentation_revision_of(window.ctx)
                .unwrap_or(window.snapshot_revision);
        }
        Ok(())
    }

    /// 用缓存的快照重绘；滚动、悬停与 pressed 都是宿主瞬态，不需要重建运行时快照。
    ///
    /// 快照先取出再放回，整个路径不复制 snapshot。窗口化 `For` 在此发现需要
    /// 更换挂载窗口时，会用运行时的新快照替换缓存并更新版本。
    fn render_cached(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let Some(mut snapshot) = window.last_snapshot.take() else {
            return Ok(());
        };
        let result = self.render_snapshot(window, &mut snapshot, false);
        window.last_snapshot = Some(snapshot);
        if result? {
            window.snapshot_revision = self
                .runtime
                .presentation_revision_of(window.ctx)
                .unwrap_or(window.snapshot_revision);
        }
        Ok(())
    }

    /// 构建场景并呈现；返回本次是否成功呈现。
    ///
    /// 只有成功呈现才提交场景并返回 `Ok(true)`；`Timeout` / `Occluded` /
    /// `Lost` 与零尺寸保留 `paint_requested` 并返回 `Ok(false)`，下一次
    /// 绘制重试同一份 damage，屏幕上继续显示上一帧。
    ///
    /// 窗口化 `For` 的第一遍场景提供行带几何；需要更换挂载窗口时，宿主先按
    /// 焦点策略结束焦点，再应用窗口并用新快照重建一次。一帧最多两遍场景。
    fn render_snapshot(
        &mut self,
        window: &mut WindowHost,
        snapshot: &mut PresentationSnapshot,
        snapshot_changed: bool,
    ) -> Result<bool, HostError> {
        self.reject_latched_loss()?;
        // 丢失回调先置位信号、再投递消息；消息处理前阶段仍是 `Clear`，
        // `AwaitingPresent` 也可能因重建设备再次丢失而落后于丢失序号。
        // 两种情况下这一帧都不能创建 surface，也不能呈现。
        let stale_proving =
            self.loss_phase == LossPhase::AwaitingPresent && self.loss.epoch() != self.loss_epoch;
        if (self.loss_phase == LossPhase::Clear && self.loss.is_lost()) || stale_proving {
            self.loss_phase = LossPhase::Pending;
            return Ok(false);
        }
        if self.loss_phase == LossPhase::Pending && !self.recovering {
            // 上一次尝试已失败并排入重试，surface 为空；这一帧留给重试之后。
            window.paint_requested = true;
            return Ok(false);
        }
        self.ensure_surface(window)?;
        let (width, height) = client_size(window.hwnd())?;
        if width == 0 || height == 0 {
            // 零尺寸没有可呈现的帧；保留 damage，尺寸恢复后再画。
            window.paint_requested = true;
            window.accessibility.clear();
            return Ok(false);
        }
        let scene =
            self.build_scene_with_reveal(window, snapshot, width, height, snapshot_changed)?;
        // 行带几何来自第一遍；行窗口结构 turn 在场景构建之外应用，只有真的
        // 变化时才用运行时的新快照建第二遍。行带顶端锚定在内容起点，两遍
        // 场景的偏移一致且精确。
        //
        // 环境偏好只改变行高与几何：只要行带元数据没有变化就保持已挂载
        // 窗口，避免卸载窗口外行并推进树 revision。焦点、编辑值与外观变化
        // 只改变快照内容，不进入行带元数据；行带身份、挂载起点、行高声明
        // 或总行数变化才是需要重算窗口的结构变化（ADR-0022）。
        let row_bands_changed = snapshot_changed
            && window
                .last_snapshot
                .as_ref()
                .is_none_or(|previous| previous.row_bands() != snapshot.row_bands());
        let row_windows = if window.defer_row_window_sync && !row_bands_changed {
            PendingRowWindows::default()
        } else {
            window.defer_row_window_sync = false;
            pending_row_windows(&scene)
        };
        let scene =
            self.apply_row_windows(window, snapshot, PendingScene { scene, row_windows })?;
        let target = target_config(self.format, width, height)?;
        if self.renderer_target != target {
            self.renderer.resize(target);
            self.renderer_target = target;
        }
        self.renderer.set_palette(palette_for(
            snapshot.appearance(),
            self.system_preferences,
            high_contrast_colors,
        ));
        let mut reconfigured = false;
        loop {
            let status = self.next_surface_status(window)?;
            let frame = match status {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    // 没有拿到可呈现的帧：保留 damage，下一次绘制重试。
                    window.paint_requested = true;
                    return Ok(false);
                }
                wgpu::CurrentSurfaceTexture::Outdated => {
                    if reconfigured {
                        return Err(HostError::Surface(String::from(
                            "the surface stayed outdated after reconfiguration",
                        )));
                    }
                    self.current_surface(window)?
                        .configure(&self.device, &window.surface_config);
                    reconfigured = true;
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Lost => {
                    window.paint_requested = true;
                    self.surface_lost()?;
                    return Ok(false);
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    window.paint_requested = true;
                    self.validation_status()?;
                    return Ok(false);
                }
            };
            let view = frame.texture.create_view(&Default::default());
            let mut encoder = self.device.create_command_encoder(&Default::default());
            if let Err(error) = self.renderer.render(&scene, &view, &mut encoder) {
                if reconfigured {
                    return Err(HostError::Render(error));
                }
                self.surface_lost()?;
                return Ok(false);
            }
            self.queue.submit([encoder.finish()]);
            self.queue.present(frame);
            #[cfg(test)]
            {
                self.counters.presents += 1;
            }
            self.presented_since_rebuild = true;
            if self.loss_phase == LossPhase::AwaitingPresent && self.loss.clear_if(self.loss_epoch)
            {
                self.loss_phase = LossPhase::Clear;
                self.loss_epoch = 0;
                // 第一次成功呈现补上了缺失的证明性呈现，本轮尝试到此结束。
                self.recovery_attempts = 0;
                self.attempt_adapter = None;
            }
            commit_scene(self, window, snapshot, scene);
            // 本帧的全部场景构建（首遍与行窗口第二遍）都已完成；按压保留
            // 只覆盖这一次滚动帧，不延续到之后的无关重建。
            window.preserve_press_on_next_rebuild = false;
            window.paint_requested = false;
            self.position_ime(window, snapshot);
            return Ok(true);
        }
    }

    /// 取下一帧的 surface 状态；测试可注入一次状态而不经过真实交换链。
    fn next_surface_status(
        &mut self,
        window: &WindowHost,
    ) -> Result<wgpu::CurrentSurfaceTexture, HostError> {
        #[cfg(test)]
        if let Some(status) = self.forced_surface_statuses.pop_front() {
            return Ok(status);
        }
        Ok(self.current_surface(window)?.get_current_texture())
    }

    /// 信号已置位时，`Validation` 是设备移除的级联错误；否则是 API misuse。
    fn validation_status(&mut self) -> Result<(), HostError> {
        if self.loss.is_lost() {
            self.surface_lost()?;
            return Ok(());
        }
        Err(HostError::Surface(String::from(
            "the surface failed validation; rebuilding would mask an API misuse",
        )))
    }

    /// 标记设备丢失；消息处理结束后由 [`Host::recover_device`] 统一重建。
    fn surface_lost(&mut self) -> Result<(), HostError> {
        if self.recovering {
            return Err(HostError::Surface(String::from(
                "the surface stayed lost after rebuilding",
            )));
        }
        self.loss.mark_lost();
        self.loss_phase = LossPhase::Pending;
        Ok(())
    }

    /// 在尝试上限内重建 device/queue/renderer 与全部 surface，然后重绘。
    ///
    /// 丢失信号跨重建保留；只有新设备成功呈现至少一帧且恢复期间没有新的
    /// 丢失/渲染失败时才清除。没有可见窗口时停在 `AwaitingPresent`，不会
    /// 因为重复消息反复创建设备。失败的尝试排入一条恢复消息并回到消息循环；
    /// 达到上限后锁存一个 [`HostError::DeviceLost`]，之后的调用不再创建设备。
    fn recover_device(&mut self) -> Result<(), HostError> {
        if self.recovering {
            return Ok(());
        }
        if let Some(error) = &self.latched_loss {
            return Err(HostError::DeviceLost(Box::new(error.clone())));
        }
        if self.loss_phase != LossPhase::Pending {
            return Ok(());
        }
        if self.recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
            // 重建成功的设备在证明性呈现之前又丢了：本轮尝试已经用尽。
            return Err(self.latch_device_lost(String::from(
                "the device was lost again before a proving present",
            )));
        }
        self.recovery_attempts += 1;
        self.attempt_adapter = None;
        let epoch = self.loss.epoch();
        self.recovering = true;
        self.presented_since_rebuild = false;
        let result = self.rebuild_presentations().and_then(|()| self.render());
        self.recovering = false;
        match result {
            Ok(()) => {
                if self.loss.epoch() != epoch {
                    self.loss_phase = LossPhase::Pending;
                } else if self.presented_since_rebuild {
                    if self.loss.clear_if(epoch) {
                        self.loss_phase = LossPhase::Clear;
                        self.loss_epoch = 0;
                        self.recovery_attempts = 0;
                        self.attempt_adapter = None;
                    } else {
                        self.loss_phase = LossPhase::AwaitingPresent;
                        self.loss_epoch = epoch;
                    }
                } else {
                    self.loss_phase = LossPhase::AwaitingPresent;
                    self.loss_epoch = epoch;
                }
                Ok(())
            }
            Err(error) => {
                let message = error.to_string();
                if self.recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
                    Err(self.latch_device_lost(message))
                } else {
                    // 信号保持置位；下一条消息在上限内重试，不阻塞 UI 线程。
                    self.loss.post_from_host(self.device_generation);
                    Err(error)
                }
            }
        }
    }

    /// 本轮丢失事件达到上限后的终止错误；之后的调用直接返回它。
    fn reject_latched_loss(&self) -> Result<(), HostError> {
        match &self.latched_loss {
            Some(error) => Err(HostError::DeviceLost(Box::new(error.clone()))),
            None => Ok(()),
        }
    }

    /// 锁存终止错误；之后不再创建设备，也不清除丢失信号。
    fn latch_device_lost(&mut self, message: String) -> HostError {
        let error = DeviceLostError {
            attempts: self.recovery_attempts,
            adapter: self
                .attempt_adapter
                .clone()
                .unwrap_or_else(|| self.adapter_info()),
            message,
        };
        self.latched_loss = Some(error.clone());
        HostError::DeviceLost(Box::new(error))
    }

    /// 当前 device 代是否可以创建 surface。
    ///
    /// 丢失回调先置位信号、再投递消息；消息处理前阶段仍是 `Clear`，但那时
    /// 的 device 已经失效。`AwaitingPresent` 只欠一次呈现，新窗口可以在已
    /// 重建的 device 上建 surface；丢失序号前进后（重建后的设备又丢了）
    /// 才再次禁止。
    fn can_create_surface(&self) -> bool {
        if self.latched_loss.is_some() {
            return false;
        }
        match self.loss_phase {
            LossPhase::Clear => !self.loss.is_lost(),
            LossPhase::Pending => false,
            LossPhase::AwaitingPresent => self.loss.epoch() == self.loss_epoch,
        }
    }

    /// 一次左键按下：文本输入在按下时聚焦并放置 caret；按钮与复选框只记录
    /// 按住目标并捕获指针，激活发生在同一节点上松开时。
    ///
    /// `lparam` 是客户区物理像素坐标；场景几何是逻辑像素，按最近一次呈现的 scale 换算。
    fn pointer_pressed(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        self.pointer_pressed_count(window, lparam, 1)
    }

    fn pointer_pressed_count(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
        click_count: u8,
    ) -> Result<(), HostError> {
        window.click_count = click_count;
        window.pressed_hit = None;
        // 一次按下只保留本次解析的目标；提前返回的分支也需要清掉上一次
        // 双击目标，否则松开时会把它当作本次按压的目标。
        window.pressed_dblclick = None;
        // 一次指针按下只属于一个窗口；其它窗口的按压瞬态立即结束。
        self.clear_pressed_except(window.ctx.key());
        window.char_suppression = None;
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = pointer_point(lparam, scale);
        window.pointer = Some(point);
        window.paint_requested = true;

        // 覆盖层滚动条先于内容获得命中：拖动 thumb 或点击轨道只滚动，
        // 不移动焦点、不取消 IME 组合（ADR-0010：滚动永不提交或取消组合）。
        if let Some(bar) = window.scene.as_ref().and_then(Scene::scrollbar)
            && bar.hit(point)
        {
            window.hovered = None;
            window.pressed = None;
            return self.scrollbar_pressed(window, bar, point);
        }

        // 指针操作会移动焦点或 caret；先结束任何组合，避免 preedit 跟随到别处。
        self.cancel_compositions(window)?;
        let Some((node, visual, caret)) = window.scene.as_ref().and_then(|scene| {
            let node = scene.hit_test(point)?;
            let element = scene.node(node)?;
            Some((node, element.visual(), element.caret_index(point)))
        }) else {
            window.hovered = None;
            window.pressed = None;
            let report = self
                .runtime
                .blur_in(window.ctx)
                .map_err(HostError::WindowState)?;
            self.surface_report(Some(window.ctx.key()), &report);
            return Ok(());
        };

        // 禁用状态按整个元素路径判定；子元素不能因为自身没写 disabled 就激活。
        if self.runtime.node_effectively_disabled(node).unwrap_or(true) {
            window.hovered = None;
            window.pressed = None;
            return Ok(());
        }
        window.hovered = Some(node);
        window.pressed_hit = Some(node);

        // 按下与 headless 共用 Press Intent：最近可聚焦祖先获得焦点，text-input
        // 使用场景算出的字符偏移放置 caret；禁用目标不会走到这里。
        let press = self.runtime.dispatch_intent(Intent::press(node, caret));
        let reveal = press
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &press);
        ignore_expected_dispatch(press)?;

        if visual == Visual::TextInput {
            // 可见切片内的点击通常不需要移动；caret 落在视口外时由同一
            // 显露规则拉回。焦点与 caret 都没变时不做显露。
            window.reveal_requested |= reveal;
        }
        // 按压目标是路由后的最近 click 元素，而不是命中的内层子节点；
        // 松开时在同一目标上才激活。双击目标单独解析：只有 on:dblclick
        // 的普通元素没有 click 目标，但仍需要在松开时接收双击意图。
        window.pressed = self.runtime.click_target(node).ok().flatten();
        window.pressed_dblclick = self.runtime.dblclick_target(node).ok().flatten();
        if window.pressed.is_some() || window.pressed_dblclick.is_some() {
            // 捕获转移会同步向旧捕获窗口送出 WM_CAPTURECHANGED；
            // 在禁止重入的窗口里调用 SetCapture。
            // 安全：捕获指针，拖动离开后的松开仍回到本窗口，但不再激活。
            self.without_routing(Some(window.hwnd()), |_| unsafe {
                SetCapture(window.hwnd());
            });
        }
        Ok(())
    }

    /// 滚动条按下：thumb 开始拖动并捕获指针，轨道点击向指针一侧翻一页。
    fn scrollbar_pressed(
        &mut self,
        window: &mut WindowHost,
        bar: Scrollbar,
        point: Point,
    ) -> Result<(), HostError> {
        // 上一次拖动只会在捕获丢失后留下；按下总是重新开始一次手势。
        window.scrollbar_drag = None;
        let thumb = bar.thumb();
        if thumb.contains(point) {
            // 捕获指针：拖动离开轨道后松开仍回到本窗口。
            // 安全：捕获转移会同步向旧捕获窗口送出 WM_CAPTURECHANGED；
            // 在禁止重入的窗口里调用 SetCapture。
            self.without_routing(Some(window.hwnd()), |_| unsafe {
                SetCapture(window.hwnd());
            });
            window.scrollbar_drag = Some(point.y - thumb.y);
            return Ok(());
        }
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let max = scene.max_scroll_offset();
        if max == 0 {
            return Ok(());
        }
        let step = page_step(Some(scene));
        let target = if point.y < thumb.y {
            window.scroll_offset.saturating_sub(step)
        } else {
            window.scroll_offset.saturating_add(step)
        }
        .clamp(0, max);
        self.explicit_scroll(window, target);
        Ok(())
    }

    /// thumb 拖动：按指针位置换算夹取后的偏移，不重新评估元素按压。
    fn drag_scrollbar(&mut self, window: &mut WindowHost, point: Point) -> Result<(), HostError> {
        let Some(grab) = window.scrollbar_drag else {
            return Ok(());
        };
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let Some(bar) = scene.scrollbar() else {
            self.end_scrollbar_drag(window);
            return Ok(());
        };
        let max = scene.max_scroll_offset();
        if max == 0 {
            self.end_scrollbar_drag(window);
            return Ok(());
        }
        let Some(offset) = scrollbar_drag_offset(bar.track(), bar.thumb(), grab, point.y, max)
        else {
            return Ok(());
        };
        window.hovered = None;
        if window.scroll_offset != offset {
            self.explicit_scroll(window, offset);
        }
        Ok(())
    }

    /// 结束 thumb 拖动并安排释放捕获；没有拖动时是空操作。
    fn end_scrollbar_drag(&mut self, window: &mut WindowHost) -> bool {
        if window.scrollbar_drag.take().is_none() {
            return false;
        }
        window.release_capture = true;
        window.paint_requested = true;
        true
    }

    /// 显式滚动落点：丢弃待决显露与滚轮 residue，保留 capture-based 按压目标。
    fn explicit_scroll(&mut self, window: &mut WindowHost, offset: i32) {
        let max = window.scene.as_ref().map_or(0, Scene::max_scroll_offset);
        window.reveal_requested = false;
        window.wheel.reset();
        set_scroll_offset(window, offset.clamp(0, max));
        window.preserve_press_on_next_rebuild = true;
        window.paint_requested = true;
    }

    /// 指针移动：更新悬停目标；按住时离开原目标会清除按住状态。
    fn pointer_moved(&mut self, window: &mut WindowHost, lparam: LPARAM) -> Result<(), HostError> {
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = pointer_point(lparam, scale);
        window.pointer = Some(point);
        self.arm_leave_tracking(window);
        if window.scrollbar_drag.is_some() {
            return self.drag_scrollbar(window, point);
        }

        let hovered = window
            .scene
            .as_ref()
            .and_then(|scene| hover_at(scene, point))
            .filter(|node| {
                !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
            });
        let mut changed = hovered != window.hovered;
        window.hovered = hovered;
        // 按压目标是路由后的祖先；指针仍在同一目标的子树内时保持按住。
        if window.pressed.is_some()
            && hovered.and_then(|hit| self.runtime.click_target(hit).ok().flatten())
                != window.pressed
        {
            window.pressed = None;
            changed = true;
        }
        // 双击目标按同一规则结束：拖离后松开不能跨目标触发 on:dblclick。
        if window.pressed_dblclick.is_some()
            && hovered.and_then(|hit| self.runtime.dblclick_target(hit).ok().flatten())
                != window.pressed_dblclick
        {
            window.pressed_dblclick = None;
            changed = true;
        }
        if changed {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 指针离开客户区：清除悬停；按住目标由松开或捕获丢失结束。
    fn pointer_left(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        window.tracking_leave = false;
        window.pointer = None;
        if window.hovered.take().is_some() {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 宿主当前是否接受这个窗口的指针、键盘或 UIA 输入。
    fn window_accepts_host_input(&self, window: &WindowHost) -> bool {
        !window.close_requested && window.enabled && self.runtime.window_accepts_input(window.ctx)
    }

    /// 一次滚轮事件：按 ADR-0010 累积、取整、夹取；正向 notch 减小 offset。
    fn wheel_scrolled(&mut self, window: &mut WindowHost, wparam: WPARAM) -> Result<(), HostError> {
        if !self.window_accepts_host_input(window) {
            return Ok(());
        }
        let delta = ((wparam.0 >> 16) as u16) as i16;
        if delta == 0 {
            return Ok(());
        }
        let page = page_step(window.scene.as_ref());
        let step = window.wheel.step(i32::from(delta), page);
        if step == 0 {
            return Ok(());
        }
        // 与内容范围对齐后再记录偏移；越界部分丢弃滚轮 residue，避免下一次
        // 反向滚动先补掉未应用的距离。
        let max = window.scene.as_ref().map_or(0, Scene::max_scroll_offset);
        let requested = window.scroll_offset.saturating_sub(step);
        let target = requested.clamp(0, max);
        if target != requested {
            window.wheel.reset();
        }
        // 显式滚动优先：丢弃尚未应用的显露请求。
        window.reveal_requested = false;
        set_scroll_offset(window, target);
        window.preserve_press_on_next_rebuild = true;
        window.paint_requested = true;
        Ok(())
    }

    /// PageUp/PageDown/Home/End 的滚动步；键盘滚动重置滚轮 residue。
    fn scroll_by_key(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
    ) -> Result<(), HostError> {
        self.refresh_input_scene(window)?;
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let max = scene.max_scroll_offset();
        if max == 0 {
            // ADR：最大偏移为零时不消费滚动键；这里不改变任何状态。
            return Ok(());
        }
        // 显式滚动优先：丢弃尚未应用的显露请求。
        let step = page_step(Some(scene));
        let target = match key {
            VK_PRIOR => window.scroll_offset.saturating_sub(step),
            VK_NEXT => window.scroll_offset.saturating_add(step),
            VK_HOME => 0,
            VK_END => max,
            _ => return Ok(()),
        };
        self.explicit_scroll(window, target);
        Ok(())
    }

    /// 左键松开：只有仍命中同一个启用节点时才激活按钮或复选框。
    fn pointer_released(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = pointer_point(lparam, scale);
        window.pointer = Some(point);
        if window.scrollbar_drag.take().is_some() {
            // 松开只结束拖动：不激活指针下的元素，也不改焦点。
            window.release_capture = true;
            window.hovered = window
                .scene
                .as_ref()
                .and_then(|scene| hover_at(scene, point));
            window.paint_requested = true;
            return Ok(());
        }
        // 先取走目标：松开后的捕获释放会同步送出 WM_CAPTURECHANGED，
        // 那条消息不能把这次松开要激活的目标一起清掉。
        let target = window.pressed.take();
        let dblclick_target = window.pressed_dblclick.take();
        let hit = window.pressed_hit.take();
        // 捕获释放在窗口过程借出宿主之后进行：`ReleaseCapture` 会同步送达
        // `WM_CAPTURECHANGED`，嵌套的 `with_host` 不能与外层 `&mut Host` 重叠。
        window.release_capture = true;
        window.paint_requested = true;
        let activated = target.is_some_and(|pressed| {
            !self
                .runtime
                .node_effectively_disabled(pressed)
                .unwrap_or(true)
                && window.scene.as_ref().is_some_and(|scene| {
                    scene.hit_test(point).is_some_and(|hit| {
                        self.runtime.click_target(hit).ok().flatten() == Some(pressed)
                    })
                })
        });
        if activated && let Some(node) = target {
            let hit = hit.unwrap_or(node);
            self.dispatch_click_release(window, hit, point)?;
        } else if target.is_none()
            && window.click_count >= 2
            && let Some(pressed) = dblclick_target
            && !self
                .runtime
                .node_effectively_disabled(pressed)
                .unwrap_or(true)
            && window.scene.as_ref().is_some_and(|scene| {
                scene.hit_test(point).is_some_and(|hit| {
                    self.runtime.dblclick_target(hit).ok().flatten() == Some(pressed)
                })
            })
        {
            // 只有 on:dblclick 的元素没有普通 click 目标：第二次按下的
            // 双击目标在这里接管同一条 count-2 意图，单击仍不派发。
            let hit = hit.unwrap_or(pressed);
            self.dispatch_click_release(window, hit, point)?;
        }

        window.hovered = window
            .scene
            .as_ref()
            .and_then(|scene| hover_at(scene, point))
            .filter(|node| {
                !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
            });
        Ok(())
    }

    /// 松开后的 click 派发：普通目标与双击兜底共用一条 count 意图。
    ///
    /// `hit` 保留原始命中节点，capture/bubble 仍沿完整路径运行；runtime 在
    /// turn 内按 `click_count` 决定是否追加 `on:dblclick`。
    fn dispatch_click_release(
        &mut self,
        window: &mut WindowHost,
        hit: NodeId,
        point: Point,
    ) -> Result<(), HostError> {
        let report = self.runtime.dispatch_intent(Intent::click_detailed(
            hit,
            Some(zenui_runtime::Point::new(point.x, point.y)),
            Some(MouseButton::Primary),
            window.click_count,
            pointer_modifiers(),
        ));
        // 激活处理器可能卸载当前焦点并结算到新的可见目标；runtime 在
        // 这个 turn 里报告了焦点变化，宿主必须像其它输入一样申请显露。
        window.reveal_requested |= report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.click_count = 1;
        Ok(())
    }

    /// 捕获丢失（例如系统抢走指针）：按住状态与 thumb 拖动都不能残留。
    fn capture_lost(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let drag = window.scrollbar_drag.take().is_some();
        let pressed = window.pressed.take().is_some();
        window.pressed_dblclick = None;
        if pressed || drag {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 焦点丢失：清除按住瞬态、thumb 拖动与组合，并让下一帧不再绘制按下状态。
    fn focus_lost(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        window.char_suppression = None;
        let was_dragging = window.scrollbar_drag.take().is_some();
        let was_pressed = window.pressed.take().is_some();
        let was_dblclick = window.pressed_dblclick.take().is_some();
        if was_pressed || was_dblclick || was_dragging {
            window.release_capture = true;
        }
        let cancelled = self.cancel_compositions(window)?;
        if cancelled || was_pressed || was_dragging {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 目标消息窗口的快捷键表，以及本次按键是否必须让给编辑器或 IME。
    fn accelerator_for(&self, message: &MSG) -> Option<(HACCEL, bool)> {
        let window = self
            .windows
            .values()
            .find(|window| window.hwnd() == message.hwnd)?;
        let accelerator = window.menu.as_ref()?.accelerator()?;
        Some((
            accelerator.handle(),
            self.accelerator_shadowed(window, message),
        ))
    }

    /// 进行中的 IME 组合、或聚焦输入的编辑保留键先于菜单快捷键。
    ///
    /// 组合可能比焦点活得更久，因此扫描全部文本输入；编辑保留键只在焦点仍是
    /// 文本输入时生效。
    fn accelerator_shadowed(&self, window: &WindowHost, message: &MSG) -> bool {
        if message.message != WM_KEYDOWN && message.message != WM_SYSKEYDOWN {
            return false;
        }
        let Ok(snapshot) = self.runtime.presentation_of(window.ctx) else {
            return false;
        };
        let composing = any_composition(&snapshot);
        if !composing && focused_input(&snapshot).is_none() {
            return false;
        }
        // 安全：GetKeyState 只查询本线程最近一条键盘消息的修饰键状态。
        let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
        accelerator_is_shadowed(VIRTUAL_KEY(message.wParam.0 as u16), control, composing)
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

    /// 只在第一次进入客户区时请求一次 `WM_MOUSELEAVE`。
    fn arm_leave_tracking(&mut self, window: &mut WindowHost) {
        // 原生隐藏的窗口没有真实光标；注册跟踪会让系统立即投递 leave。
        if window.tracking_leave || !window.native.shown {
            return;
        }
        let mut event = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: window.hwnd(),
            dwHoverTime: 0,
        };
        // 安全：结构由本地值初始化；失败时下一次移动会重试。
        if unsafe { TrackMouseEvent(&mut event) }.is_ok() {
            window.tracking_leave = true;
        }
    }

    /// 用指定窗口自己的场景渲染到离屏纹理并读回 BGRA 像素；隐藏 CI smoke 使用。
    ///
    /// 设备丢失期间返回 [`HostError::Surface`]；读回不会在旧设备上继续。
    pub fn read_frame(&mut self, key: &str) -> Result<Frame, HostError> {
        self.reject_latched_loss()?;
        let stale_proving =
            self.loss_phase == LossPhase::AwaitingPresent && self.loss.epoch() != self.loss_epoch;
        if self.loss_phase == LossPhase::Pending
            || (self.loss_phase == LossPhase::Clear && self.loss.is_lost())
            || stale_proving
        {
            return Err(HostError::Surface(String::from(
                "the device is lost; readback needs the rebuilt device",
            )));
        }
        let hwnd = self
            .hwnd(key)
            .ok_or_else(|| HostError::UnknownWindow(key.to_owned()))?;
        let key = self
            .key_for(hwnd)
            .expect("the HWND belongs to a live window");
        self.with_window(key, |host, window| host.read_frame_inner(window))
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

    /// 在窗口对应的 UI 线程上逐条执行 provider 排队的动作，并在每条之后结算请求。
    ///
    /// 每个动作都是独立 turn：处理器排队的窗口/会话请求先结算，下一条动作
    /// 才能看到隐藏、关闭或新内容。动作失败保留为宿主错误，但已应答的动作
    /// 不会被丢弃；报告内的 turn 错误转成可恢复诊断。
    fn run_queued_accessibility_actions(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        while let Some(action) = self
            .windows
            .get_mut(key)
            .and_then(|window| window.accessibility.take_next_action())
        {
            let result = self.with_window(key, |host, window| {
                host.run_accessibility_action(window, action)
            });
            if let Err(error) = result {
                self.deferred_error.get_or_insert(error);
                break;
            }
            if let Err(error) = self.settle_requests() {
                self.deferred_error.get_or_insert(error);
                break;
            }
        }
        if let Err(error) = self.repaint_changed_windows() {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 测试入口：按 FIFO 执行窗口队列，不结算窗口请求。
    #[cfg(test)]
    fn run_accessibility_actions(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        while let Some(action) = window.accessibility.take_next_action() {
            self.run_accessibility_action(window, action)?;
        }
        Ok(())
    }

    /// 执行一条辅助技术动作；Node 动作重验最新树，Scroll 先刷新输入场景。
    ///
    /// provider 已按调用时的树过滤过一次；这里重新读取运行时快照，覆盖排队期间
    /// 的卸载、禁用、隐藏与组合状态变化。被拒绝的动作是正常的竞态结果，不产生
    /// 宿主错误；Runtime 的命令路径还会再验证 Node ID 与窗口状态。
    fn run_accessibility_action(
        &mut self,
        window: &mut WindowHost,
        action: ProviderAction,
    ) -> Result<(), HostError> {
        match action {
            ProviderAction::Scroll(request) => {
                if request.runtime != window.ctx.runtime_id()
                    || request.activation != window.ctx.activation_id()
                {
                    return Ok(());
                }
                // 前一条动作可能已经提交了行或尺寸变化；先按最新快照与
                // 行窗口重建输入场景，滚动才会使用新的内容范围。
                self.refresh_input_scene(window)?;
                self.apply_accessibility_scroll(window, request.command);
            }
            ProviderAction::Node(request) => {
                if !Self::action_is_current(window, &request) {
                    return Ok(());
                }
                // 隐藏、等待关闭确认或原生禁用的窗口拒绝所有写动作。
                if !self.window_accepts_host_input(window) {
                    return Ok(());
                }
                let node = request.action.node();
                // NodeId 必须来自本 runtime；旧窗口或其它 runtime 的目标按竞态丢弃。
                if node.runtime_id() != window.ctx.runtime_id() {
                    return Ok(());
                }
                let Ok(snapshot) = self.runtime.presentation_of(window.ctx) else {
                    return Ok(());
                };
                let Some(element) = snapshot.node(node) else {
                    return Ok(());
                };
                if element.disabled() {
                    return Ok(());
                }
                let dispatched = match request.action {
                    UiAction::Invoke { .. } => {
                        if !element.semantics().has_action(SnapshotAction::Click) {
                            return Ok(());
                        }
                        self.runtime.click_node(node)
                    }
                    UiAction::Toggle { .. } => {
                        let Some(checked) = element.toggle_state() else {
                            return Ok(());
                        };
                        if !element.semantics().has_action(SnapshotAction::Change) {
                            return Ok(());
                        }
                        self.runtime.change_node(node, !checked)
                    }
                    UiAction::ReplaceValue { text, .. } => {
                        // 组合中的输入可读但拒绝整体替换，也不取消组合。
                        let editable = element.semantics().has_action(SnapshotAction::Input)
                            && element
                                .edit()
                                .is_some_and(|edit| edit.composition().is_none());
                        if !editable {
                            return Ok(());
                        }
                        self.runtime.replace_text_node(node, &text)
                    }
                    UiAction::SetSelection { anchor, focus, .. } => {
                        let editable = element.semantics().has_action(SnapshotAction::Input)
                            && element
                                .edit()
                                .is_some_and(|edit| edit.composition().is_none());
                        if !editable {
                            return Ok(());
                        }
                        self.runtime.set_selection_node(node, anchor, focus)
                    }
                    UiAction::SetFocus { .. } => {
                        if !element.semantics().focusable()
                            || !accessibility::window_is_foreground(window.hwnd())
                        {
                            return Ok(());
                        }
                        self.runtime.focus_node(node)
                    }
                };
                match dispatched {
                    Ok(report) => {
                        // 无障碍动作也是用户输入：处理器结算的焦点或 caret 与服务端点击
                        // 同样需要显露。
                        window.reveal_requested |= report.reveal().needs_reveal();
                        for error in report.errors() {
                            self.note_window_diagnostic(
                                window.ctx.key(),
                                format!("accessibility action failed: {error}"),
                            );
                        }
                    }
                    Err(error) => ignore_expected_dispatch::<()>(Err(error))?,
                }
            }
        }
        Ok(())
    }

    /// 队列动作必须属于当前窗口 activation；旧窗口遗留的请求直接丢弃。
    fn action_is_current(window: &WindowHost, request: &UiActionRequest) -> bool {
        let (runtime, activation) = window.accessibility.identity();
        request.runtime == runtime && request.activation == activation
    }

    /// UIA 滚动动作的 UI 线程落点：只改宿主呈现偏移，不刷新 runtime。
    ///
    /// provider 已按发布树过滤；这里按当前场景重验窗口与最大偏移，并在两端
    /// 夹取。被拒绝的动作不读取运行时快照，也不触发 reveal。
    fn apply_accessibility_scroll(&mut self, window: &mut WindowHost, command: ScrollCommand) {
        if !self.window_accepts_host_input(window) {
            return;
        }
        let Some(scene) = window.scene.as_ref() else {
            return;
        };
        let max = scene.max_scroll_offset();
        if max == 0 {
            return;
        }
        let page = page_step(Some(scene));
        let line = window.wheel.line_step(page);
        let Some(target) = scroll_target(window.scroll_offset, max, command, page, line) else {
            return;
        };
        self.explicit_scroll(window, target);
    }

    /// `WM_GETOBJECT` 的 provider 交付；只有已发布树的窗口应答根对象。
    fn accessibility_provider(&mut self, hwnd: HWND) -> Option<IRawElementProviderSimple> {
        self.ensure_ole().ok()?;
        let key = self.key_for(hwnd)?;
        let window = self.windows.get(key)?;
        window.accessibility.tree()?;
        Some(accessibility::fragment_root(&window.accessibility))
    }

    fn read_frame_inner(&mut self, window: &mut WindowHost) -> Result<Frame, HostError> {
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        self.ensure_surface(window)?;
        let (width, height) = client_size(window.hwnd())?;
        if width == 0 || height == 0 {
            return Err(HostError::Readback(String::from(
                "cannot read a frame from an empty client area",
            )));
        }
        let snapshot_changed = window.last_snapshot.as_ref() != Some(&snapshot);
        let scene = self.build_scene(window, &snapshot, width, height, snapshot_changed)?;
        let target = target_config(self.format, width, height)?;
        if self.renderer_target != target {
            self.renderer.resize(target);
            self.renderer_target = target;
        }
        self.renderer.set_palette(palette_for(
            snapshot.appearance(),
            self.system_preferences,
            high_contrast_colors,
        ));
        let format = self.format;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("zenui host readback"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.renderer
            .render(&scene, &view, &mut encoder)
            .map_err(HostError::Render)?;

        let row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("zenui host readback buffer"),
            size: u64::from(row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |_result| {});
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| HostError::Readback(error.to_string()))?;
        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|error| HostError::Readback(error.to_string()))?;
        let width_px = width as usize;
        let row = row as usize;
        let mut pixels = Vec::with_capacity(width_px * height as usize * 4);
        for y in 0..height as usize {
            let start = y * row;
            let end = start + width_px * 4;
            pixels.extend_from_slice(&mapped[start..end]);
        }
        drop(mapped);
        buffer.unmap();
        // 读回会提交快照、版本与缓存。若文本缩放等偏好留下的 defer 仍然
        // 生效，这次提交不能顺带吞掉行带结构变化：先与读回前的快照比较
        // 行带（身份、顶端 spacer、行高声明、挂载起点与总行数）。行带变化
        // 或还没有基线时结束 defer，下一次绘制或输入按新几何重算窗口；
        // 读回本身不挂载行。
        let row_bands_changed = window.defer_row_window_sync
            && window
                .last_snapshot
                .as_ref()
                .is_none_or(|previous| previous.row_bands() != snapshot.row_bands());
        // 离屏读回不是呈现：不清除 damage，屏幕上仍是上一帧。场景与缓存
        // 同步供输入与后续绘制使用，避免下一次呈现把同一快照当成新快照
        // 并再次清空滚轮 residue。
        commit_scene(self, window, &snapshot, scene);
        window.snapshot_revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        window.last_snapshot = Some(snapshot);
        if row_bands_changed {
            window.defer_row_window_sync = false;
        }
        Ok(Frame {
            width,
            height,
            pixels,
        })
    }

    /// 一次 `WM_CHAR`：把可打印字符插入当前聚焦的文本输入；控制字符忽略。
    ///
    /// Windows 用两条 UTF-16 代理项消息发送非 BMP 字符；宿主缓存高代理项并在
    /// 低代理项到达时组合。
    fn char_typed(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let unit = wparam.0 as u16;
        let character = match unit {
            0xD800..=0xDBFF => {
                window.pending_high_surrogate = Some(unit);
                return Ok(());
            }
            0xDC00..=0xDFFF => {
                let Some(high) = window.pending_high_surrogate.take() else {
                    return Ok(());
                };
                char::decode_utf16([high, unit]).next().and_then(Result::ok)
            }
            _ => {
                window.pending_high_surrogate = None;
                char::from_u32(u32::from(unit))
            }
        };
        // 高代理项已经提前返回并保留令牌；其余任何 WM_CHAR 都消费令牌，
        // 未匹配时按规范清除，避免迟到字符被旧按键误伤。
        let suppression = window.char_suppression.take();
        let Some(character) = character else {
            return Ok(());
        };
        if character.is_control() {
            return Ok(());
        }
        let scan_code = scan_code(lparam);
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        if let Some(suppression) = suppression
            && suppression.scan_code == scan_code
            && suppression.at.elapsed() <= CHAR_SUPPRESSION_WINDOW
            && focused_input(&snapshot) == Some(suppression.target)
        {
            return Ok(());
        }
        let Some(focused) = focused_input(&snapshot) else {
            return Ok(());
        };
        let mut buffer = [0_u8; 4];
        let text = character.encode_utf8(&mut buffer);
        // 部分 IME 把候选确认作为 WM_CHAR 送达，而不是 GCS_RESULTSTR；
        // 组合中的字符必须走 commit，否则普通编辑会被 reducer 拒绝。
        let report = if is_composing(&snapshot, focused) {
            self.runtime.compose_commit_node(focused, text)
        } else {
            // 可打印字符是宿主 L5 默认，但插入本身在 Event turn 内完成：
            // 一次 `on:input`、一个 `TurnReport`，不形成 Input intent。
            self.runtime.type_text_node(focused, text)
        };
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        window.paint_requested = true;
        Ok(())
    }

    /// 一次 `WM_KEYDOWN`：从线程消息队列读取修饰键后进入映射本体。
    fn key_down(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        // 任何新的 keydown 都让上一条抑制令牌失效；只有本次 turn 消费了按键
        // 才在结算后重新安装。
        window.char_suppression = None;
        let key = VIRTUAL_KEY(wparam.0 as u16);
        if key == VK_PROCESSKEY {
            // IME 已消费该键。部分 IME 在 Escape 结束组合时不发送
            // WM_IME_ENDCOMPOSITION；本地仍在组合而 OS 已无组合串时补一次取消。
            if self.local_composition_active(window)?
                && !self.os_composition_active(window)
                && self.cancel_compositions(window)?
            {
                window.paint_requested = true;
            }
            return Ok(());
        }
        // 安全：GetKeyState 只查询本线程最近一条键盘消息的修饰键状态。
        let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
        let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
        // AltGr 在 Windows 上表现为 Ctrl+Alt；不能把它当成编辑快捷键，
        // 否则使用 AltGr 布局的字符会被剪切/粘贴吞掉。
        let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
        if alt {
            // Alt 组合留给系统菜单与加速键预译；AltGr 的字符仍由 WM_CHAR 输入。
            return Ok(());
        }
        let repeat = lparam.0 & (1 << 30) != 0;
        let report = self.key_down_full(window, key, shift, control, repeat)?;
        if (report.outcome().consumed() || report.outcome().prevent_default())
            && let Ok(snapshot) = self.runtime.presentation_of(window.ctx)
            && let Some(focused) = focused_input(&snapshot)
        {
            // WM_CHAR 只按 scan code 匹配，不按字符；dead key/IME 组合字符
            // 由同一次 keydown 的消费状态决定是否抑制。
            window.char_suppression = Some(CharSuppression {
                target: focused,
                scan_code: scan_code(lparam),
                at: Instant::now(),
            });
        }
        Ok(())
    }

    /// 键盘映射本体：runtime keydown turn 之前的宿主层（组合/IME、编辑快捷键）
    /// 与之后仅存的滚动/绘制；控件默认动作全部由 runtime 结算。
    #[cfg(test)]
    fn key_down_with(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
    ) -> Result<TurnReport, HostError> {
        self.key_down_full(window, key, shift, control, false)
    }

    fn key_down_full(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
        repeat: bool,
    ) -> Result<TurnReport, HostError> {
        let modifiers = Modifiers::new(shift, control, false, false);
        let code = host_code(key);
        if key == VK_TAB {
            self.cancel_compositions(window)?;
            let report = self.dispatch_key_intent(window, Key::Tab, code, repeat, modifiers)?;
            window.reveal_requested |= report.reveal().needs_reveal();
            window.paint_requested = true;
            return Ok(report);
        }
        if key == VK_ESCAPE
            && self
                .runtime
                .confirmation_request(window.ctx)
                .is_ok_and(|request| request.is_some())
        {
            // 组合中的 Escape 只取消组合；否则确认窗口的 Escape 等价于 Deny。
            if self.cancel_compositions(window)? {
                window.paint_requested = true;
                return Ok(TurnReport::default());
            }
            if let Err(error) = self.runtime.request_close(window.ctx) {
                // 与 WM_CLOSE 相同：契约失败已经由运行时记录为诊断，父窗口
                // 保持打开；只有目标级失败才结束消息循环。
                if !contained_request_error(&error) {
                    return Err(HostError::Close(error));
                }
            }
            // 这里同步结算了 Deny，没有经过窗口请求队列；派发结束、窗口重新
            // 入表后必须重驱动被挂起的窗口所有权交付。
            self.redrive_after_input = true;
            self.focus_after_sync = true;
            window.paint_requested = true;
            return Ok(TurnReport::default());
        }

        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        if matches!(key, VK_PRIOR | VK_NEXT) {
            let report =
                self.dispatch_key_intent(window, host_key(key), code, repeat, modifiers)?;
            if focused_input(&snapshot).is_some_and(|node| is_composing(&snapshot, node))
                || key_default_blocked(&report)
            {
                // 组合期间翻页键归 IME；被 handler 消费的翻页键也不滚动。
                // 这两个提前返回没有显式滚动，turn 里结算的焦点需要显露。
                window.reveal_requested |= report.reveal().needs_reveal();
                return Ok(report);
            }
            // 显式滚动优先：丢弃本 turn 的显露请求与更早的 pending 显露，
            // 翻页从用户当前偏移开始；若先置位，scroll_by_key 的输入场景刷新
            // 会先应用显露，再在这个已改变的偏移上翻页。
            window.reveal_requested = false;
            self.scroll_by_key(window, key)?;
            return Ok(report);
        }
        let Some(focused) = focused_input(&snapshot) else {
            // 没有文本输入焦点时仍把 keydown 交给 runtime：焦点控件、窗口
            // fallback handler 与 Tab/Enter/Space 默认都在那里结算。
            let report =
                self.dispatch_key_intent(window, host_key(key), code, repeat, modifiers)?;
            if matches!(key, VK_HOME | VK_END) && !key_default_blocked(&report) {
                // 显式滚动优先：丢弃本 turn 的显露请求与更早的 pending 显露。
                window.reveal_requested = false;
                self.scroll_by_key(window, key)?;
            } else {
                window.reveal_requested |= report.reveal().needs_reveal();
            }
            return Ok(report);
        };
        let composing = is_composing(&snapshot, focused);
        if key == VK_ESCAPE {
            // L0：组合中的第一个 Escape 只取消组合（连同 OS IME）；组合结束后
            // Escape 才作为用户 keydown 进入 runtime。
            if composing && self.cancel_compositions(window)? {
                window.paint_requested = true;
                return Ok(TurnReport::default());
            }
            let report = self.dispatch_key_intent(window, Key::Escape, code, repeat, modifiers)?;
            window.reveal_requested |= report.reveal().needs_reveal();
            window.paint_requested = true;
            return Ok(report);
        }
        // 组合期间编辑键归 IME：未被 IME 消费而送到宿主的箭头、Home/End、
        // Backspace/Delete 与选择键在这里丢弃，不编辑也不触发显露。
        if composing {
            return Ok(TurnReport::default());
        }
        if let Some(action) = editor_shortcut(key, control, true, composing) {
            match action {
                EditorAction::SelectAll => {
                    let report = self.runtime.select_all_node(focused);
                    window.reveal_requested |= report
                        .as_ref()
                        .is_ok_and(|report| report.reveal().needs_reveal());
                    self.surface_turn_report(Some(window.ctx.key()), &report);
                    ignore_expected_dispatch(report)?;
                    window.paint_requested = true;
                }
                EditorAction::Undo => {
                    let report = self.runtime.undo_node(focused);
                    window.reveal_requested |= report
                        .as_ref()
                        .is_ok_and(|report| report.reveal().needs_reveal());
                    self.surface_turn_report(Some(window.ctx.key()), &report);
                    ignore_expected_dispatch(report)?;
                    window.paint_requested = true;
                }
                EditorAction::Redo => {
                    let report = self.runtime.redo_node(focused);
                    window.reveal_requested |= report
                        .as_ref()
                        .is_ok_and(|report| report.reveal().needs_reveal());
                    self.surface_turn_report(Some(window.ctx.key()), &report);
                    ignore_expected_dispatch(report)?;
                    window.paint_requested = true;
                }
                EditorAction::Copy => self.copy_selection(&snapshot, focused),
                EditorAction::Paste => self.paste_text(window, focused)?,
                EditorAction::Cut => self.cut_selection(window, &snapshot, focused)?,
            }
            return Ok(TurnReport::default());
        }
        // L3 用户 keydown → L4 控件默认全部在 runtime 内完成；宿主只保留
        // L1 快捷键、IME 与 L5 滚动/绘制。
        let report = self.dispatch_key_intent(window, host_key(key), code, repeat, modifiers)?;
        window.reveal_requested |= report.reveal().needs_reveal();
        window.paint_requested = true;
        Ok(report)
    }

    fn dispatch_key_intent(
        &mut self,
        window: &WindowHost,
        key: Key,
        code: Code,
        repeat: bool,
        modifiers: Modifiers,
    ) -> Result<TurnReport, HostError> {
        match self.runtime.dispatch_intent(Intent::keydown_window_with(
            window.ctx, key, code, modifiers, repeat,
        )) {
            Ok(report) => {
                self.surface_report(Some(window.ctx.key()), &report);
                Ok(report)
            }
            Err(
                DispatchError::WrongKind { .. }
                | DispatchError::Rejected { .. }
                | DispatchError::Suspended(_)
                | DispatchError::StaleNode(_)
                | DispatchError::TargetClosed,
            ) => Ok(TurnReport::default()),
            Err(error) => Err(HostError::Input(error)),
        }
    }

    /// 把聚焦输入的已提交选区写入剪贴板；不派发 `on:input`。
    fn copy_selection(&mut self, snapshot: &PresentationSnapshot, focused: NodeId) {
        let _ = self.write_selection(snapshot, focused);
    }

    /// 写入聚焦输入的已提交选区；provider 确认成功时返回 `true`。
    ///
    /// 折叠 selection、没有 provider、provider 失败或 panic 都返回 `false`，
    /// 且不派发 `on:input`。
    fn write_selection(&mut self, snapshot: &PresentationSnapshot, focused: NodeId) -> bool {
        let Some(element) = snapshot.node(focused) else {
            return false;
        };
        let Some((start, end)) = element.edit().and_then(|edit| edit.selection()) else {
            return false;
        };
        if start >= end {
            return false;
        }
        let Some(value) = element.text_value() else {
            return false;
        };
        let selected: String = value.chars().skip(start).take(end - start).collect();
        if selected.is_empty() {
            return false;
        }
        let Some(provider) = self.clipboard.as_mut() else {
            return false;
        };
        // provider 属于嵌入方；panic 与失败一样按无操作处理。
        matches!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                provider.write_text(&selected)
            })),
            Ok(Ok(()))
        )
    }

    /// 先写入选区，成功后再用 Backspace 语义删除它；写入失败不改模型。
    ///
    /// 删除只在 provider 确认后发生，因此剪贴板失败不会丢失文本。成功时
    /// 恰好一次 `on:input`，caret 落在原选区的起点。
    fn cut_selection(
        &mut self,
        window: &mut WindowHost,
        snapshot: &PresentationSnapshot,
        focused: NodeId,
    ) -> Result<(), HostError> {
        if !self.write_selection(snapshot, focused) {
            return Ok(());
        }
        let report = self.runtime.backspace_node(focused);
        window.reveal_requested |= report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.paint_requested = true;
        Ok(())
    }

    /// 读取剪贴板文本，过滤单行输入不接受的控制字符后插入聚焦输入。
    ///
    /// 空文本、非文本、读取失败或 provider panic 都不改模型；成功时只调用一次
    /// `type_text_node`，因此恰好一次 `on:input`。
    fn paste_text(&mut self, window: &mut WindowHost, focused: NodeId) -> Result<(), HostError> {
        let Some(provider) = self.clipboard.as_mut() else {
            return Ok(());
        };
        let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| provider.read_text()))
            .ok()
            .and_then(Result::ok)
            .flatten();
        let Some(text) = text else {
            return Ok(());
        };
        let filtered = single_line_text(&text);
        if filtered.is_empty() {
            return Ok(());
        }
        let report = self.runtime.type_text_node(focused, &filtered);
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        window.paint_requested = true;
        Ok(())
    }

    /// `WM_IME_STARTCOMPOSITION`：在当前聚焦输入上开始组合。
    fn ime_start(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let Some(node) = focused_input(&snapshot) else {
            return Ok(());
        };
        if !is_composing(&snapshot, node) {
            let started = self.runtime.compose_start_node(node);
            let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
            window.reveal_requested |= reveal;
        }
        window.reveal_requested = true;
        window.paint_requested = true;
        Ok(())
    }

    /// `WM_IME_COMPOSITION`：结果串提交，组合串更新 preedit。
    fn ime_composition(&mut self, window: &mut WindowHost, flags: LPARAM) -> Result<(), HostError> {
        let request = ime_request(flags.0 as u32);
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let Some(node) = focused_input(&snapshot) else {
            return Ok(());
        };
        let commit = if request.commit {
            self.composition_string(window, GCS_RESULTSTR)?
        } else {
            None
        };
        let update = if request.update {
            self.composition_string(window, GCS_COMPSTR)?
        } else {
            None
        };
        self.apply_ime_composition(window, node, request, commit, update)?;
        window.reveal_requested = true;
        window.paint_requested = true;
        Ok(())
    }

    /// 把已取出的 IME 字符串应用到运行时；与 Win32 消息解耦以便测试。
    fn apply_ime_composition(
        &mut self,
        window: &mut WindowHost,
        node: NodeId,
        request: ImeRequest,
        commit: Option<String>,
        update: Option<String>,
    ) -> Result<(), HostError> {
        let mut composing = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?
            .node(node)
            .and_then(SnapshotElement::edit)
            .is_some_and(|edit| edit.composition().is_some());

        if request.commit {
            match commit {
                Some(text) => {
                    if !composing {
                        let started = self.runtime.compose_start_node(node);
                        let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
                        window.reveal_requested |= reveal;
                    }
                    let committed = self.runtime.compose_commit_node(node, &text);
                    let reveal = self.dispatch_report(Some(window.ctx.key()), committed)?;
                    window.reveal_requested |= reveal;
                }
                None if composing => {
                    let cancelled = self.runtime.compose_cancel_node(node);
                    let reveal = self.dispatch_report(Some(window.ctx.key()), cancelled)?;
                    window.reveal_requested |= reveal;
                }
                None => {}
            }
            composing = false;
        }
        if request.update {
            let text = update.unwrap_or_default();
            if !composing {
                let started = self.runtime.compose_start_node(node);
                let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
                window.reveal_requested |= reveal;
            }
            let updated = self.runtime.compose_update_node(node, &text);
            let reveal = self.dispatch_report(Some(window.ctx.key()), updated)?;
            window.reveal_requested |= reveal;
        }
        Ok(())
    }

    /// 取消未提交的组合；焦点丢失与 `WM_IME_ENDCOMPOSITION` 共用。
    fn ime_cancel(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        if self.cancel_compositions(window)? {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 取消所有仍在组合的输入并通知 OS IME；返回是否取消了组合。
    ///
    /// 扫描该窗口全部输入而不是只看焦点，焦点已在宿主内移走或输入被禁用时也能清理。
    fn cancel_compositions(&mut self, window: &mut WindowHost) -> Result<bool, HostError> {
        let composing = self.with_presentation(window, composing_nodes)?;
        let mut cancelled = false;
        for node in composing {
            match self.runtime.compose_cancel_node(node) {
                Ok(report) => {
                    self.surface_report(Some(window.ctx.key()), &report);
                    cancelled = true;
                }
                Err(error) => ignore_expected_dispatch::<()>(Err(error))?,
            }
        }
        if cancelled {
            self.notify_ime_cancel(window);
            window.reveal_requested = true;
        }
        Ok(cancelled)
    }

    /// 运行时已无聚焦组合、OS IME 组合串仍在时丢弃 OS 组合串。
    ///
    /// 外部 reset（共享 Signal、worker 交付、文件对话框结果等）只在运行时取消
    /// preedit；OS IME 不知道这次取消，会继续接收按键，下一次 `COMPSTR` 把
    /// preedit 重新带回编辑器，候选确认时提交已取消的内容。正常组合路径里
    /// 两者同进同退，不会触碰 IME。
    fn reconcile_ime_composition(&mut self, window: &mut WindowHost, runtime_composing: bool) {
        if !runtime_composing && self.os_composition_active(window) {
            self.notify_ime_cancel(window);
        }
    }

    fn notify_ime_cancel(&mut self, window: &mut WindowHost) {
        #[cfg(test)]
        {
            window.ime_cancel_notifications += 1;
        }
        // 安全：HIMC 由 ImmGetContext 获取并与 HWND 配对释放。
        unsafe {
            let himc = ImmGetContext(window.hwnd());
            if !himc.0.is_null() {
                let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
                let _ = ImmReleaseContext(window.hwnd(), himc);
            }
        }
    }

    /// 运行时里是否有聚焦输入仍在组合。
    fn local_composition_active(&self, window: &WindowHost) -> Result<bool, HostError> {
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        Ok(focused_composition(&snapshot))
    }

    /// OS IME 当前是否仍有组合串；Escape 取消后部分 IME 直接清空它。
    fn os_composition_active(&self, window: &WindowHost) -> bool {
        #[cfg(test)]
        if let Some(active) = window.os_composition {
            return active;
        }
        // 安全：himc 与 HWND 配对；只查询组合串长度，不读取缓冲。
        let himc = unsafe { ImmGetContext(window.hwnd()) };
        if himc.0.is_null() {
            return false;
        }
        let bytes = unsafe { ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0) };
        unsafe {
            let _ = ImmReleaseContext(window.hwnd(), himc);
        }
        bytes > 0
    }

    fn composition_string(
        &self,
        window: &WindowHost,
        kind: IME_COMPOSITION_STRING,
    ) -> Result<Option<String>, HostError> {
        // 安全：himc 由 ImmGetContext 返回，读取的缓冲在调用期间有效。
        let himc = unsafe { ImmGetContext(window.hwnd()) };
        if himc.0.is_null() {
            return Ok(None);
        }
        let result: Result<Option<String>, HostError> = (|| {
            let bytes = unsafe { ImmGetCompositionStringW(himc, kind, None, 0) };
            if bytes <= 0 {
                return Ok(None);
            }
            let mut buffer = vec![0_u16; bytes as usize / 2];
            let written = unsafe {
                ImmGetCompositionStringW(himc, kind, Some(buffer.as_mut_ptr().cast()), bytes as u32)
            };
            if written <= 0 {
                return Ok(None);
            }
            buffer.truncate(written as usize / 2);
            String::from_utf16(&buffer).map(Some).map_err(|_| {
                HostError::Window(String::from("IME composition was not valid UTF-16"))
            })
        })();
        // 安全：himc 与获取它的 HWND 配对释放。
        unsafe {
            let _ = ImmReleaseContext(window.hwnd(), himc);
        }
        result
    }

    /// 把组合位置告诉 IME，并用 preedit 起点定位候选窗口。
    ///
    /// 系统组合窗口本身被 `WM_IME_STARTCOMPOSITION` 的窗口过程分支抑制；这里的
    /// `COMPOSITIONFORM` 仍参与候选窗定位。两个结构的坐标相对窗口左上角，不是屏幕坐标。
    /// 组合起点 caret 离开视口时把两个窗口移出工作区，隐藏候选窗。
    fn position_ime(&self, window: &WindowHost, snapshot: &PresentationSnapshot) {
        let Some(node) = focused_input(snapshot) else {
            return;
        };
        if !is_composing(snapshot, node) {
            return;
        }
        let Some(scene) = &window.scene else {
            return;
        };
        // 候选窗锚在 preedit 起点，而不是 caret（preedit 末尾）。
        let composition_start = snapshot
            .node(node)
            .and_then(SnapshotElement::edit)
            .and_then(|edit| edit.composition())
            .map(|(start, _)| start);
        let caret = composition_start
            .and_then(|start| {
                scene
                    .node(node)
                    .and_then(|element| element.caret_at_value(start))
            })
            .or_else(|| scene.caret(node));
        let point = caret
            .and_then(|caret| ime_candidate_point(scene.viewport(), caret))
            .unwrap_or(HIDDEN_IME_POINT);
        // 安全：HIMC 由 ImmGetContext 获取；两个结构都是本地值。
        unsafe {
            let himc = ImmGetContext(window.hwnd());
            if himc.0.is_null() {
                return;
            }
            let composition = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: point,
                rcArea: RECT::default(),
            };
            let candidate = CANDIDATEFORM {
                dwIndex: 0,
                dwStyle: CFS_CANDIDATEPOS,
                ptCurrentPos: point,
                rcArea: RECT::default(),
            };
            let _ = ImmSetCompositionWindow(himc, &composition);
            let _ = ImmSetCandidateWindow(himc, &candidate);
            let _ = ImmReleaseContext(window.hwnd(), himc);
        }
    }

    fn current_surface<'a>(
        &self,
        window: &'a WindowHost,
    ) -> Result<&'a wgpu::Surface<'static>, HostError> {
        window
            .surface
            .as_ref()
            .ok_or_else(|| HostError::Surface(String::from("the surface is not available")))
    }

    /// 为新 device 分配代际并安装丢失回调；每次尝试都消耗一个代际。
    fn install_device_callback(&mut self, device: &wgpu::Device) -> u64 {
        let generation = self.next_device_generation.wrapping_add(1).max(1);
        self.next_device_generation = generation;
        install_loss_callback(device, &self.loss, generation);
        generation
    }

    /// 测试注入一次重建失败；只存在于测试构建。
    #[cfg(test)]
    fn inject_rebuild_failure(&mut self) -> Result<(), HostError> {
        if self.injected_rebuild_failures == 0 {
            return Ok(());
        }
        self.injected_rebuild_failures -= 1;
        Err(HostError::Device(String::from("injected rebuild failure")))
    }

    /// 设备丢失后重建 device/queue/renderer 与每个窗口的 surface。
    ///
    /// 先释放所有旧交换链；用第一个窗口的 surface 请求新 device，再让其余
    /// 窗口共享同一 adapter/device/format。失败时保持 surface 为空，由
    /// [`Host::recover_device`] 在尝试上限内重试；达到上限后锁存终止错误。
    fn rebuild_presentations(&mut self) -> Result<(), HostError> {
        let Some(first_key) = self.windows.keys().next().copied() else {
            // 零窗口的常驻宿主没有 surface 可绑定；仍换掉丢失的 device，
            // 保持旧格式与 1×1 目标，窗口重开时再建 surface。
            #[cfg(test)]
            self.inject_rebuild_failure()?;
            let (adapter, device, queue) = request_backend_without_surface(&self._instance)?;
            self.attempt_adapter = Some(adapter_info_of(&adapter));
            let generation = self.install_device_callback(&device);
            let format = self.format;
            let target = target_config(format, 1, 1)?;
            let renderer =
                GpuRenderer::from_parts(&device, &queue, target, RenderPalette::default());
            self.adapter = adapter;
            self.device = device;
            self.queue = queue;
            self.renderer = renderer;
            self.renderer_target = target;
            self.device_generation = generation;
            return Ok(());
        };
        // 旧 surface 属于丢失的 device；先释放，允许同一 HWND 重建交换链。
        for window in self.windows.values_mut() {
            window.surface = None;
        }
        // 注入点在释放之后：测试覆盖的是真实失败留下的空 surface，而不是早退。
        #[cfg(test)]
        self.inject_rebuild_failure()?;
        let first_hwnd = self.windows[&first_key].hwnd();
        let first_surface = create_surface(&self._instance, first_hwnd, self.hinstance)?;
        let (adapter, device, queue) = request_backend(&self._instance, &first_surface)?;
        self.attempt_adapter = Some(adapter_info_of(&adapter));
        let generation = self.install_device_callback(&device);
        let first_config = surface_configuration(&adapter, &first_surface, first_hwnd)?;
        first_surface.configure(&device, &first_config);
        let format = first_config.format;
        let target = target_config(format, first_config.width, first_config.height)?;
        let renderer = GpuRenderer::from_parts(&device, &queue, target, RenderPalette::default());
        let mut staged = Vec::with_capacity(self.windows.len());
        staged.push((first_key, first_surface, first_config));
        for key in self.windows.keys().copied().collect::<Vec<_>>() {
            if key == first_key {
                continue;
            }
            let hwnd = self.windows[&key].hwnd();
            let surface = create_surface(&self._instance, hwnd, self.hinstance)?;
            let config = surface_configuration(&adapter, &surface, hwnd)?;
            surface.configure(&device, &config);
            staged.push((key, surface, config));
        }
        // 全部窗口的 surface 都建好后才替换字段；失败时旧 device 仍在，但
        // 丢失信号会阻止任何旧 surface 的创建或呈现。
        self.adapter = adapter;
        self.device = device;
        self.queue = queue;
        self.format = format;
        self.renderer = renderer;
        self.renderer_target = target;
        for (key, surface, config) in staged {
            let window = self.windows.get_mut(key).expect("the window stays live");
            window.surface = Some(surface);
            window.surface_config = config;
        }
        self.device_generation = generation;
        Ok(())
    }

    fn ensure_surface(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let (width, height) = client_size(window.hwnd())?;
        if width == 0 || height == 0 {
            return Ok(());
        }
        if window.surface.is_none() {
            self.reject_latched_loss()?;
            if !self.can_create_surface() {
                return Err(HostError::Surface(String::from(
                    "the device is lost; a surface cannot be created on it",
                )));
            }
            let surface = create_surface(&self._instance, window.hwnd(), self.hinstance)?;
            let config = surface_configuration(&self.adapter, &surface, window.hwnd())?;
            surface.configure(&self.device, &config);
            window.surface = Some(surface);
            window.surface_config = config;
            return Ok(());
        }
        if window.surface_config.width == width && window.surface_config.height == height {
            return Ok(());
        }
        window.surface_config.width = width;
        window.surface_config.height = height;
        self.current_surface(window)?
            .configure(&self.device, &window.surface_config);
        Ok(())
    }

    fn build_scene(
        &mut self,
        window: &mut WindowHost,
        snapshot: &PresentationSnapshot,
        width: u32,
        height: u32,
        snapshot_changed: bool,
    ) -> Result<Scene, HostError> {
        #[cfg(test)]
        {
            self.counters.scene_builds += 1;
        }
        // 安全：HWND 在窗口条目析构前有效。
        let dpi = unsafe { GetDpiForWindow(window.hwnd()) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let viewport = Viewport::new(width as f32 / scale, height as f32 / scale, scale)
            .map_err(HostError::Scene)?;
        if window.last_viewport != Some(viewport) {
            let scale_changed = viewport_scale_changed(window.last_viewport, viewport);
            window.last_viewport = Some(viewport);
            window.wheel.reset();
            if scale_changed {
                bump_env_generation(window);
            }
        }
        // 快照变化（增删、过滤、重排）也丢弃未应用的滚轮 residue。
        if snapshot_changed {
            window.wheel.reset();
        }
        // 构建前用上一份场景重命中最后指针位置：场景变化后，悬停路径必须
        // 从当前可命中的节点重新开始，而不是沿用旧目标。
        self.rehit_hover(window);
        refresh_interaction_paths(snapshot, window);
        let requested = window.scroll_offset;
        let preserve_press = window.preserve_press_on_next_rebuild;
        let mut scene = Scene::build_cached(
            snapshot,
            viewport,
            &scene_env(window, self.system_preferences),
            &window.interaction,
            &mut self.scene_cache,
        )
        .map_err(HostError::Scene)?;
        adopt_scroll_offset(window, &scene, requested);
        // 新场景可能已经移走或卸载了指针下的节点；失效目标不能继续高亮。
        // 滚动触发的重建保留 capture-based 的按压目标。
        if self.revalidate_pointer(window, &scene, !preserve_press) {
            #[cfg(test)]
            {
                self.counters.scene_builds += 1;
            }
            refresh_interaction_paths(snapshot, window);
            scene = Scene::build_cached(
                snapshot,
                viewport,
                &scene_env(window, self.system_preferences),
                &window.interaction,
                &mut self.scene_cache,
            )
            .map_err(HostError::Scene)?;
            let requested = window.scroll_offset;
            adopt_scroll_offset(window, &scene, requested);
        }
        // 组合期间不绘制 caret，草稿由 preedit 下划线标识；闪烁只在非组合状态生效。
        let composing = focused_composition(snapshot);
        scene.set_caret_visible(window.caret_visible && !composing);
        Ok(scene)
    }

    /// 构建场景，并在需要时按 ADR-0010 把聚焦元素或 caret 显露到视口内。
    ///
    /// 先在当前偏移构建一次；需要移动时重建一次，只有第一遍用了元素边框且
    /// 重建后出现 caret 几何时才做第二遍。显露本身最多两次重建。
    fn build_scene_with_reveal(
        &mut self,
        window: &mut WindowHost,
        snapshot: &PresentationSnapshot,
        width: u32,
        height: u32,
        snapshot_changed: bool,
    ) -> Result<Scene, HostError> {
        let mut scene = self.build_scene(window, snapshot, width, height, snapshot_changed)?;
        if !window.reveal_requested {
            return Ok(scene);
        }
        window.reveal_requested = false;
        let Some(focused) = snapshot.focus() else {
            return Ok(scene);
        };
        let before = window.scroll_offset;
        let used_caret = scene.caret(focused).is_some();
        if let Some(target) = reveal_target(&scene, focused) {
            set_scroll_offset(window, target);
            scene = self.build_scene(window, snapshot, width, height, false)?;
            if !used_caret
                && scene.caret(focused).is_some()
                && let Some(target) = reveal_target(&scene, focused)
            {
                set_scroll_offset(window, target);
                scene = self.build_scene(window, snapshot, width, height, false)?;
            }
        }
        // 显露不是滚轮输入：它改变偏移时丢弃尚未应用的滚轮距离，
        // 与键盘滚动和内容重新夹取遵循同一条 ADR-0010 规则。
        if window.scroll_offset != before {
            window.wheel.reset();
        }
        Ok(scene)
    }

    /// 用已构建的场景重新命中最后的指针位置；只刷新 hover。
    ///
    /// 场景构建前与输入派发前调用。按压目标是 capture-based 的，不在这里
    /// 重新评估；目标失效由构建后的 [`Host::revalidate_pointer`] 清除。
    fn rehit_hover(&self, window: &mut WindowHost) -> bool {
        let Some(point) = window.pointer else {
            return false;
        };
        let Some(scene) = window.scene.as_ref() else {
            return false;
        };
        let hit = (!scene.scrollbar().is_some_and(|bar| bar.hit(point)))
            .then(|| scene.hit_test(point))
            .flatten();
        let enabled = hit.filter(|node| {
            scene.node(*node).is_some_and(|element| !element.disabled())
                && !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
        });
        if enabled == window.hovered {
            return false;
        }
        window.hovered = enabled;
        true
    }

    /// 用新场景重新命中最后的指针位置；返回是否需要按新瞬态重建。
    ///
    /// `clear_press` 为 false 时保留 capture-based 的按压目标，用于滚动触发
    /// 的重建：滚动不按新的 hover 重新评估按压，松开时仍按命中结果决定激活。
    /// 但目标在最新场景中已经不存在、被禁用或已卸载时，按压必须立即清除，
    /// 与是否由滚动触发无关。
    fn revalidate_pointer(
        &mut self,
        window: &mut WindowHost,
        scene: &Scene,
        clear_press: bool,
    ) -> bool {
        let Some(point) = window.pointer else {
            return false;
        };
        // 覆盖层滚动条优先：指针在它上面时没有元素 hover，按压也不保留。
        let hit = (!scene.scrollbar().is_some_and(|bar| bar.hit(point)))
            .then(|| scene.hit_test(point))
            .flatten();
        let enabled = hit.filter(|node| {
            scene.node(*node).is_some_and(|e| !e.disabled())
                && !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
        });
        let hover_changed = enabled != window.hovered;
        let press_stale = window.pressed.is_some_and(|pressed| {
            scene.node(pressed).is_none_or(|element| element.disabled())
                || self
                    .runtime
                    .node_effectively_disabled(pressed)
                    .unwrap_or(true)
        });
        let dblclick_stale = window.pressed_dblclick.is_some_and(|pressed| {
            scene.node(pressed).is_none_or(|element| element.disabled())
                || self
                    .runtime
                    .node_effectively_disabled(pressed)
                    .unwrap_or(true)
        });
        let press_cleared = press_stale
            || (clear_press
                && window.pressed.is_some_and(|pressed| {
                    hit.and_then(|hit| self.runtime.click_target(hit).ok().flatten())
                        != Some(pressed)
                }));
        let dblclick_cleared = dblclick_stale
            || (clear_press
                && window.pressed_dblclick.is_some_and(|pressed| {
                    hit.and_then(|hit| self.runtime.dblclick_target(hit).ok().flatten())
                        != Some(pressed)
                }));
        if !hover_changed && !press_cleared && !dblclick_cleared {
            return false;
        }
        window.hovered = enabled;
        if press_cleared {
            window.pressed = None;
        }
        if dblclick_cleared {
            window.pressed_dblclick = None;
        }
        true
    }

    /// 把一个窗口从映射中取出执行动作，再放回；设备丢失在放回后统一恢复。
    ///
    /// 动作同时需要该窗口与宿主的共享资源（runtime、device、renderer）。取出
    /// 条目让借用检查器看到两者互不重叠。动作期间的窗口过程一律不路由：
    /// IMM 等 Win32 调用可能在动作内同步派发消息，再次借出宿主会在动作仍
    /// 持有 `&mut Host` 时产生第二个可变引用，并把取出的窗口当成已关闭。
    fn with_window<R>(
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

    /// 在会同步派发窗口消息的 Win32 调用期间清除所有窗口过程的宿主地址。
    ///
    /// `extra` 用于 `with_window` 已从映射取出的当前窗口。`remove_window`
    /// 销毁窗口时使用自己的清除/恢复路径，不经过这里。可以嵌套：内层动作
    /// 不提前恢复路由，否则外层动作仍持有 `&mut Host` 时会重新开放重入。
    fn without_routing<R>(
        &mut self,
        extra: Option<HWND>,
        action: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let pointer = self.dispatching.filter(|_| !self.routing_suppressed);
        let Some(pointer) = pointer else {
            return action(self);
        };
        self.routing_suppressed = true;
        for hwnd in self.routing_hwnds(extra) {
            // 安全：只清除窗口过程的宿主地址槽。
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
        }
        let result = action(self);
        // `extra` 是已从映射取出的当前窗口；调用方保证它在动作后仍存活
        // （销毁窗口走 `remove_window` 的专用路径）。
        for hwnd in self.routing_hwnds(extra) {
            // 安全：恢复派发期间的宿主地址。
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
            }
        }
        self.routing_suppressed = false;
        result
    }

    fn routing_hwnds(&self, extra: Option<HWND>) -> Vec<HWND> {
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

    fn mark_all_windows_dirty(&mut self) {
        for window in self.windows.values_mut() {
            window.paint_requested = true;
        }
    }

    fn clear_pressed_except(&mut self, key: &'static str) {
        for (other_key, other) in &mut self.windows {
            if *other_key == key {
                continue;
            }
            let pressed = other.pressed.take().is_some();
            let dblclick = other.pressed_dblclick.take().is_some();
            let drag = other.scrollbar_drag.take().is_some();
            if pressed || dblclick || drag {
                other.paint_requested = true;
            }
        }
    }

    fn key_for(&self, hwnd: HWND) -> Option<&'static str> {
        self.hwnds.get(&(hwnd.0 as isize)).copied()
    }

    fn take_release_capture(&mut self, hwnd: HWND) -> bool {
        let Some(key) = self.key_for(hwnd) else {
            return false;
        };
        self.windows
            .get_mut(key)
            .is_some_and(|window| std::mem::take(&mut window.release_capture))
    }

    fn insert_window(&mut self, window: WindowHost) {
        let key = window.ctx.key();
        let hwnd = window.hwnd();
        if let Some(pointer) = self.dispatching.filter(|_| !self.routing_suppressed) {
            // 安全：窗口过程只在派发期间读取这个槽。
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
            }
        }
        self.hwnds.insert(hwnd.0 as isize, key);
        self.windows.insert(key, window);
    }

    fn add_window(&mut self, info: &WindowInfo) -> Result<WindowAdd, HostError> {
        self.reject_latched_loss()?;
        if !self.can_create_surface() {
            // 丢失信号可能先于 `DEVICE_LOSS` 消息置位，消息也可能随旧目标
            // 丢弃；`AwaitingPresent` 后重建设备再次丢失时同样没有消息推动。
            // 新窗口必须在有效设备上创建 surface，先补一次重建。
            self.loss_phase = LossPhase::Pending;
            if let Err(error) = self.recover_device() {
                if self.latched_loss.is_some() {
                    return Err(error);
                }
                // 重建失败已排入恢复消息；请求留到下一次同步重试。
                return Ok(WindowAdd::Deferred);
            }
            if !self.can_create_surface() {
                // 重建期间又发生丢失：信号保持置位，请求留到下一次同步重试。
                return Ok(WindowAdd::Deferred);
            }
        }
        let menu = build_window_menu(&self.runtime, info.window)?;
        let (window, menu) = NativeWindow::new(info.spec, self.hinstance, menu)?;
        let menu = complete_window_menu(menu)?;
        let hwnd = window.hwnd;
        // 安全：HWND 在窗口条目析构前有效；定时器随窗口销毁。
        let blink_timer = unsafe { SetTimer(Some(hwnd), CARET_BLINK_TIMER, CARET_BLINK_MS, None) };
        let blink_timer = (blink_timer != 0).then_some(blink_timer);
        let surface = create_surface(&self._instance, hwnd, self.hinstance)?;
        let config = surface_configuration(&self.adapter, &surface, hwnd)?;
        if config.format != self.format {
            // 零窗口恢复时用旧格式建了过渡 renderer；窗口的 surface 格式可能
            // 不同，必须在第一次绘制前换到新格式。
            self.format = config.format;
            let target = target_config(self.format, config.width, config.height)?;
            self.renderer = GpuRenderer::from_parts(
                &self.device,
                &self.queue,
                target,
                RenderPalette::default(),
            );
            self.renderer_target = target;
        }
        surface.configure(&self.device, &config);
        self.insert_window(WindowHost::new(
            window,
            menu,
            info.window,
            info.spec.title().to_owned(),
            surface,
            config,
            blink_timer,
        ));
        Ok(WindowAdd::Added)
    }

    fn remove_window(&mut self, key: &'static str) {
        let Some(window) = self.windows.remove(key) else {
            return;
        };
        self.hwnds.remove(&(window.hwnd().0 as isize));
        // DestroyWindow 会同步派发 WM_DESTROY 并可能激活其它窗口；整个销毁
        // 期间清除所有窗口过程的宿主地址。外层已抑制路由时不要提前恢复。
        let pointer = self.dispatching.filter(|_| !self.routing_suppressed);
        if pointer.is_some() {
            for hwnd in self.routing_hwnds(Some(window.hwnd())) {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
            }
        }
        // 关闭窗口即清空它的 action 队列；已经克隆发布单元的 provider 也
        // 不能看到关闭前排队、关闭后执行的动作。
        window.accessibility.clear();
        window.kill_timer();
        self.update_wake_target();
        drop(window);
        if let Some(pointer) = pointer {
            for hwnd in self.routing_hwnds(None) {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                }
            }
        }
        // 销毁期间的激活/重绘消息被跳过；让存活窗口在下一帧重绘。
        self.mark_all_windows_dirty();
    }

    /// 按 runtime 的窗口修订号增删窗口条目，并同步原生可见性。
    fn sync_windows(&mut self) -> Result<(), HostError> {
        let revision = self.runtime.window_revision();
        if revision != self.revision {
            let infos = self.runtime.windows();
            let live: BTreeMap<&'static str, WindowInfo> =
                infos.iter().map(|info| (info.spec.key(), *info)).collect();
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
        self.sync_visibility();
        self.sync_enabled()?;
        self.sync_drop_targets()?;
        self.sync_accessibility();
        self.update_wake_target();
        self.sync_tray()?;
        Ok(())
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

    /// 运行时可见性与 native `ShowWindow` 状态对齐；隐藏模式从不显示窗口。
    fn sync_visibility(&mut self) {
        for (key, show) in self.desired_visibility() {
            self.set_native_visible(key, show);
        }
    }

    /// 每个原生窗口应有的可见性；隐藏的运行时窗口与 CI 隐藏模式都是 false。
    fn desired_visibility(&self) -> Vec<(&'static str, bool)> {
        let visible: BTreeMap<&'static str, bool> = self
            .runtime
            .windows()
            .into_iter()
            .map(|info| (info.spec.key(), info.visible))
            .collect();
        self.windows
            .keys()
            .map(|key| {
                (
                    *key,
                    self.show_windows && visible.get(key).copied().unwrap_or(false),
                )
            })
            .collect()
    }

    /// 切换一个窗口的原生可见性；刷新期间清空 USERDATA，避免 ShowWindow
    /// 同步派发的焦点/尺寸消息重入正被借出的宿主。
    fn set_native_visible(&mut self, key: &'static str, show: bool) {
        let Some(window) = self.windows.get(key) else {
            return;
        };
        if window.native.shown == show {
            return;
        }
        let hwnd = window.hwnd();
        // ShowWindow 会同步派发激活/焦点消息给同进程的其它窗口；整个调用期间
        // 清除所有窗口过程的宿主地址，避免重入正在借出的 Host。
        self.without_routing(None, |_| {
            // 安全：HWND 由窗口条目持有。
            unsafe {
                let _ = ShowWindow(hwnd, if show { SW_SHOW } else { SW_HIDE });
                if !show && GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
            }
        });
        let Some(window) = self.windows.get_mut(key) else {
            return;
        };
        window.native.shown = show;
        window.wheel.reset();
        // 隐藏保留焦点与偏移；显示按 ADR 不触发显露，因此丢弃待处理请求。
        window.reveal_requested = false;
        window.paint_requested = true;
        if !show {
            window.clear_pointer_transients();
        }
        // 路由关闭期间其它窗口可能收到但跳过了重绘消息；统一标记后重绘。
        self.mark_all_windows_dirty();
    }

    /// 把原生启用状态对齐到运行时输入仲裁；待决关闭的父窗口被禁用。
    fn sync_enabled(&mut self) -> Result<(), HostError> {
        let states: Vec<(&'static str, bool)> = self
            .windows
            .iter()
            .map(|(key, window)| (*key, self.runtime.window_accepts_input(window.ctx)))
            .collect();
        for (key, enabled) in states {
            self.set_native_enabled(key, enabled)?;
        }
        Ok(())
    }

    /// 只给可见且注册了 `on_drop` 的窗口安装 OLE drop target。
    ///
    /// 隐藏宿主从不初始化 OLE，也不注册 target；窗口隐藏、关闭或失去处理器时
    /// 撤销注册。重新显示或重开会创建新的 target 与空队列。启用状态由 COM
    /// 回调在每次拖动时检查，窗口重新启用不必重建 target。
    fn sync_drop_targets(&mut self) -> Result<(), HostError> {
        if !self.show_windows {
            for window in self.windows.values_mut() {
                window.drop_target = None;
            }
            return Ok(());
        }
        let states: Vec<(&'static str, bool, HWND)> = self
            .windows
            .iter()
            .map(|(key, window)| {
                (
                    *key,
                    should_register(
                        self.show_windows,
                        self.runtime.window_visible(window.ctx),
                        self.runtime.window_has_drop_handler(window.ctx),
                    ),
                    window.hwnd(),
                )
            })
            .collect();
        for (key, should, hwnd) in states {
            if !should {
                if let Some(window) = self.windows.get_mut(key) {
                    window.drop_target = None;
                }
                continue;
            }
            if self
                .windows
                .get(key)
                .is_some_and(|window| window.drop_target.is_some())
            {
                continue;
            }
            self.ensure_ole()
                .map_err(|error| HostError::DragDrop(DragDropError::from_ole(error)))?;
            let target = DropRegistration::register(hwnd).map_err(HostError::DragDrop)?;
            if let Some(window) = self.windows.get_mut(key) {
                window.drop_target = Some(target);
            }
        }
        Ok(())
    }

    /// 派发一条 `DROP`：执行本窗口排队的交付，再结算处理器产生的请求与重绘。
    fn drain_drop_message(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let result = self.with_window(key, |host, window| host.drain_drop(window));
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
        if let Err(error) = self.settle_requests() {
            self.deferred_error.get_or_insert(error);
        }
        if let Err(error) = self.repaint_changed_windows() {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 取走 OLE target 排队的路径并交给运行时；一次 drop 只运行一次处理器。
    fn drain_drop(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let paths = window
            .drop_target
            .as_ref()
            .and_then(DropRegistration::take_pending);
        let Some(paths) = paths else {
            return Ok(());
        };
        // OLE 接受与这条消息的派发之间，窗口可能被隐藏、挂起或关闭；
        // 运行时拒绝这些已经无效的投递是正常的竞态结果，不是宿主失败。
        match self.runtime.drop_files(window.ctx, paths) {
            Ok(report) => {
                self.surface_report(Some(window.ctx.key()), &report);
                window.reveal_requested |= report.reveal().needs_reveal();
            }
            Err(
                DropError::Stale
                | DropError::Hidden
                | DropError::Suspended
                | DropError::Empty
                | DropError::NoHandler,
            ) => {}
            Err(error) => return Err(HostError::Drop(error)),
        }
        window.paint_requested = true;
        Ok(())
    }

    /// 切换一个窗口的原生启用状态；禁用前取消 IME 组合并清除指针瞬态。
    fn set_native_enabled(&mut self, key: &'static str, enabled: bool) -> Result<(), HostError> {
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
            window.clear_pointer_transients();
        }
        self.mark_all_windows_dirty();
        Ok(())
    }

    fn update_wake_target(&self) {
        let target = self
            .windows
            .values()
            .next()
            .map(WindowHost::hwnd)
            // 常驻会话在零窗口时仍要交付应用任务；托盘 HWND 是唯一的消息入口。
            .or_else(|| self.tray.as_ref().map(|tray| tray.window.hwnd));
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

    /// 逐窗口比较最新快照与瞬时重绘请求；只重绘确有变化的窗口。
    ///
    /// 运行时呈现版本没有变化时复用缓存快照：滚动、hover、pressed 与 caret
    /// 闪烁都是宿主瞬态，不重建运行时快照，也不复制它。
    fn repaint_changed_windows(&mut self) -> Result<(), HostError> {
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
            self.with_window(key, |host, window| {
                // 快照已在上面提交外部 reset；先让 OS IME 与运行时组合状态一致，
                // 再呈现这一帧。
                host.reconcile_ime_composition(window, composing);
                host.render_window(window, snapshot)
            })?;
        }
        Ok(())
    }
}

impl WindowHost {
    fn new(
        native: NativeWindow,
        menu: Option<WindowMenu>,
        ctx: WindowCtx,
        title: String,
        surface: wgpu::Surface<'static>,
        surface_config: wgpu::SurfaceConfiguration,
        blink_timer: Option<usize>,
    ) -> Self {
        let accessibility = Arc::new(WindowAccessibility::new(
            native.hwnd,
            ctx.runtime_id(),
            ctx.activation_id(),
        ));
        Self {
            surface: Some(surface),
            surface_config,
            drop_target: None,
            native,
            menu,
            ctx,
            scene: None,
            pointer: None,
            click_count: 1,
            pressed_hit: None,
            hovered: None,
            pressed: None,
            pressed_dblclick: None,
            release_capture: false,
            tracking_leave: false,
            keyboard_modality: false,
            pending_high_surrogate: None,
            char_suppression: None,
            caret_visible: true,
            blink_timer,
            close_requested: false,
            enabled: true,
            scroll_offset: 0,
            wheel: WheelScroll::from_system(),
            last_viewport: None,
            env_generation: 0,
            interaction: InteractionPaths::default(),
            preserve_press_on_next_rebuild: false,
            scrollbar_drag: None,
            reveal_requested: false,
            defer_row_window_sync: false,
            paint_requested: true,
            last_snapshot: None,
            snapshot_revision: 0,
            title,
            accessibility,
            accessibility_ids: AccessibilityIds::new(),
            #[cfg(test)]
            os_composition: None,
            #[cfg(test)]
            ime_cancel_notifications: 0,
            #[cfg(test)]
            foreground: None,
        }
    }

    fn kill_timer(&self) {
        if let Some(timer) = self.blink_timer {
            // 安全：定时器属于本窗口；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), timer);
            }
        }
    }

    /// 指针瞬态在隐藏、禁用或销毁后不能残留。
    fn clear_pointer_transients(&mut self) {
        self.pointer = None;
        self.click_count = 1;
        self.pressed_hit = None;
        self.hovered = None;
        self.pressed = None;
        self.pressed_dblclick = None;
        self.scrollbar_drag = None;
        self.release_capture = false;
        self.tracking_leave = false;
    }
}

/// 文件对话框把宿主 OLE 失败映射为它的公开错误。
fn file_dialog_ole_error(error: OleError) -> FileDialogError {
    match error {
        OleError::ChangedMode => FileDialogError::Unsupported,
        OleError::Failed(message) => FileDialogError::DialogFailed(message),
    }
}

/// 聚焦元素的显露目标：优先 caret 几何，否则用元素边框。
///
/// 返回新的偏移；`None` 表示不需要移动。几何已经是场景坐标（已按当前偏移
/// 平移）。
fn reveal_target(scene: &Scene, focused: NodeId) -> Option<i32> {
    let element = scene.node(focused)?;
    let rect = scene.caret(focused).unwrap_or_else(|| element.rect());
    reveal_offset(
        scene.viewport().height(),
        rect,
        scene.scroll_offset(),
        scene.max_scroll_offset(),
    )
}

/// ADR-0010 的显露规则：顶部优先，只做垂直移动，夹到 `[0, max]`。
fn reveal_offset(viewport_height: f32, rect: Rect, applied: i32, max: i32) -> Option<i32> {
    let delta = if rect.y < 0.0 {
        rect.y.floor() as i32
    } else if rect.bottom() > viewport_height {
        (rect.bottom() - viewport_height).ceil() as i32
    } else {
        return None;
    };
    let target = applied.saturating_add(delta).clamp(0, max);
    (target != applied).then_some(target)
}

/// 新 viewport 是否改变了 Window scale。
///
/// 纯尺寸变化（resize）只重建逻辑视口；只有 scale 变化才推进环境代际，
/// 因为那意味着同一逻辑尺寸对应了不同的物理像素。
fn viewport_scale_changed(previous: Option<Viewport>, next: Viewport) -> bool {
    previous.is_none_or(|last| last.scale() != next.scale())
}

/// ADR-0010 的翻页步长：保留 24 逻辑像素重叠，至少 1 像素。
fn page_step(scene: Option<&Scene>) -> i32 {
    scene.map_or(1, |scene| {
        ((scene.viewport().height() - 24.0).floor() as i32).max(1)
    })
}

/// 一次 UIA 滚动请求的夹取落点；返回 `None` 表示无需改变偏移。
fn scroll_target(
    current: i32,
    max: i32,
    request: ScrollCommand,
    page: i32,
    line: i32,
) -> Option<i32> {
    let target = match request {
        ScrollCommand::PageUp => current.saturating_sub(page),
        ScrollCommand::PageDown => current.saturating_add(page),
        ScrollCommand::LineUp => current.saturating_sub(line),
        ScrollCommand::LineDown => current.saturating_add(line),
        ScrollCommand::Percent(percent) => {
            if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
                return None;
            }
            percent_offset(percent, max)
        }
    };
    let target = target.clamp(0, max);
    (target != current).then_some(target)
}

/// 0..=100 映射到 `[0, max]`，按最近整数逻辑像素四舍五入，半值远离零。
fn percent_offset(percent: f64, max: i32) -> i32 {
    (f64::from(max) * (percent / 100.0)).round() as i32
}

/// 指针下的悬停目标；覆盖层滚动条优先，落在它上面时没有元素 hover。
fn hover_at(scene: &Scene, point: Point) -> Option<NodeId> {
    if scene.scrollbar().is_some_and(|bar| bar.hit(point)) {
        return None;
    }
    let node = scene.hit_test(point)?;
    (!scene.node(node)?.disabled()).then_some(node)
}

/// thumb 拖动落点：指针位置与抓取偏移换算为 `[0, max]` 内的滚动偏移。
///
/// 没有行程（thumb 填满轨道）或内容不可滚动时返回 `None`，拖动保持原偏移。
fn scrollbar_drag_offset(
    track: Rect,
    thumb: Rect,
    grab: f32,
    pointer_y: f32,
    max: i32,
) -> Option<i32> {
    let travel = track.height - thumb.height;
    if travel <= 0.0 || max <= 0 {
        return None;
    }
    let fraction = ((pointer_y - grab - track.y) / travel).clamp(0.0, 1.0);
    Some((fraction * max as f32).round() as i32)
}

/// 采用场景夹取后的偏移；被夹取时丢弃滚轮 residue。
fn adopt_scroll_offset(window: &mut WindowHost, scene: &Scene, requested: i32) {
    let applied = scene.scroll_offset();
    if applied != requested {
        set_scroll_offset(window, applied);
        window.wheel.reset();
    }
}

/// 更新已应用的滚动偏移；变化推进环境代际，让场景键跟随平移。
///
/// 显式滚动在输入处理时就按当前内容范围夹取，因此场景构建拿到的是最终
/// 偏移与已推进的代际；这里的夹取分支只处理内容范围本身变化后的修正。
fn set_scroll_offset(window: &mut WindowHost, offset: i32) {
    if window.scroll_offset != offset {
        window.scroll_offset = offset;
        window.defer_row_window_sync = false;
        bump_env_generation(window);
    }
}

fn scene_env(window: &WindowHost, preferences: SystemPreferences) -> SceneEnv {
    SceneEnv::default()
        .with_hovered(window.hovered)
        .with_pressed(window.pressed)
        .with_focus_visible(window.keyboard_modality)
        .with_scroll_offset(window.scroll_offset)
        .with_text_scale_percent(preferences.text_scale_percent())
        .with_high_contrast(preferences.high_contrast())
        .with_env_generation(window.env_generation)
}

fn bump_env_generation(window: &mut WindowHost) {
    window.env_generation = window.env_generation.wrapping_add(1);
}

/// 环境偏好变化的窗口副作用：请求重绘、推进环境代际并保留已挂载行窗口。
///
/// 文本缩放与高对比度不进入快照；环境代际推进让场景、布局与无障碍几何在
/// revision 不变时也能失效。行高变化不重算挂载窗口，否则会卸载窗口外行并
/// 推进树 revision（ADR-0022）。`WM_SETTINGCHANGE` 的接收窗口已从映射取出，
/// 批量刷新覆盖不到它，必须单独调用这里，两条路径才不会分叉。
fn note_preference_change(window: &mut WindowHost) {
    window.paint_requested = true;
    window.defer_row_window_sync = true;
    bump_env_generation(window);
}

/// 快照中从根到目标节点的路径；目标不在快照中时返回空。
fn node_path(snapshot: &PresentationSnapshot, target: Option<NodeId>) -> Vec<NodeId> {
    fn find(nodes: &[SnapshotNode], target: NodeId, path: &mut Vec<NodeId>) -> bool {
        for node in nodes {
            if let SnapshotNode::Element(element) = node {
                path.push(element.id());
                if element.id() == target || find(element.children(), target, path) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }

    let Some(target) = target else {
        return Vec::new();
    };
    let mut path = Vec::new();
    if find(snapshot.roots(), target, &mut path) {
        path.reverse();
        path
    } else {
        Vec::new()
    }
}

/// 用当前快照与宿主瞬态刷新交互路径；路径内容变化时推进 generation。
fn refresh_interaction_paths(snapshot: &PresentationSnapshot, window: &mut WindowHost) {
    let hover = node_path(snapshot, window.hovered);
    let press = node_path(snapshot, window.pressed);
    let focus = node_path(snapshot, snapshot.focus());
    if window.interaction.hover_path() == hover.as_slice()
        && window.interaction.press_path() == press.as_slice()
        && window.interaction.focus_path() == focus.as_slice()
    {
        return;
    }
    let generation = window.interaction.generation().wrapping_add(1);
    window.interaction = InteractionPaths::new(hover, press, focus, generation);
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

/// 当前 device 使用的适配器诊断信息。
///
/// 用于日志、验收记录与 [`DeviceLostError`]；不参与渲染能力协商。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuAdapterInfo {
    /// 适配器名称。
    pub name: String,
    /// 后端（`Dx12`、`Vulkan` 等）。
    pub backend: String,
    /// 设备类型（`DiscreteGpu`、`IntegratedGpu`、`Cpu` 等）。
    pub device_type: String,
    /// 驱动名称。
    pub driver: String,
    /// 驱动版本或附加信息。
    pub driver_info: String,
    /// 是否是软件回退适配器（WARP）；`device_type` 为 `Cpu`。
    pub fallback: bool,
}

/// 三次恢复尝试后设备仍不可用时的终止错误。
#[derive(Clone, Debug)]
pub struct DeviceLostError {
    /// 本轮丢失事件消耗的恢复尝试次数。
    pub attempts: u32,
    /// 最后一次尝试使用的适配器；没有拿到适配器时是当前 device 的适配器。
    pub adapter: GpuAdapterInfo,
    /// 最后一次尝试的错误描述。
    pub message: String,
}

impl fmt::Display for DeviceLostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "device lost after {} attempts on {} ({}): {}",
            self.attempts, self.adapter.name, self.adapter.backend, self.message
        )
    }
}

impl Error for DeviceLostError {}

/// 一次丢失事件允许的恢复尝试次数。
const MAX_RECOVERY_ATTEMPTS: u32 = 3;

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

impl NativeWindow {
    fn new(
        spec: WindowSpec,
        hinstance: HINSTANCE,
        mut menu: Option<NativeMenu>,
    ) -> Result<(Self, Option<NativeMenu>), HostError> {
        let title: HSTRING = spec.title().into();
        let style = WS_OVERLAPPEDWINDOW;
        let (width, height) = spec.size();
        // 目录尺寸是逻辑像素；按系统 DPI 换算成初始物理客户区。
        // 安全：进程 DPI awareness 已在 Host::open 设置。
        let dpi = unsafe { GetDpiForSystem() };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: (width as f32 * scale) as i32,
            bottom: (height as f32 * scale) as i32,
        };
        // 安全：rect 与 style 来自本地值；菜单栏计入非客户区。
        unsafe {
            AdjustWindowRectExForDpi(
                &mut rect,
                style,
                menu.is_some(),
                WINDOW_EX_STYLE::default(),
                dpi.max(96),
            )
        }
        .map_err(|error| HostError::Window(error.to_string()))?;
        // 安全：类名已在 register_class 注册；标题、菜单与实例句柄在调用期间有效。
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("ZenUIHostWindow"),
                &title,
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                menu.as_ref().map(NativeMenu::handle),
                Some(hinstance),
                None,
            )
        }
        .map_err(|error| HostError::Window(error.to_string()))?;
        // 窗口创建成功后菜单归 Win32 所有；创建失败时菜单仍由局部值注销。
        if let Some(menu) = menu.as_mut() {
            menu.assigned_to_window();
        }
        Ok((Self { hwnd, shown: false }, menu))
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        // 安全：HWND 由本结构独占；重复销毁只返回错误。
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn module_handle() -> Result<HINSTANCE, HostError> {
    // 安全：请求当前进程的可执行模块句柄。
    unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .map_err(|error| HostError::Window(error.to_string()))
}

fn register_class(hinstance: HINSTANCE) -> Result<(), HostError> {
    // 安全：加载系统光标；失败时退回默认光标。
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        // CS_DBLCLKS 让系统把同一位置的第二次按下送成 WM_LBUTTONDBLCLK；
        // 缺少它时双击只会得到两条 WM_LBUTTONDOWN，click_count 永远是 1。
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance,
        hCursor: cursor,
        lpszClassName: w!("ZenUIHostWindow"),
        ..Default::default()
    };
    // 安全：class 在调用期间有效。
    let atom = unsafe { RegisterClassExW(&class) };
    if atom == 0 {
        let error = unsafe { GetLastError() };
        if error != ERROR_CLASS_ALREADY_EXISTS {
            return Err(HostError::Window(format!(
                "RegisterClassExW failed: {error:?}"
            )));
        }
    }
    Ok(())
}

fn raw_window_handle(
    hwnd: HWND,
    hinstance: HINSTANCE,
) -> Result<wgpu::rwh::RawWindowHandle, HostError> {
    let hwnd = NonZeroIsize::new(hwnd.0 as isize)
        .ok_or_else(|| HostError::Window(String::from("the window handle is null")))?;
    let mut handle = wgpu::rwh::Win32WindowHandle::new(hwnd);
    handle.hinstance = NonZeroIsize::new(hinstance.0 as isize);
    Ok(wgpu::rwh::RawWindowHandle::Win32(handle))
}

fn raw_display_handle() -> wgpu::rwh::RawDisplayHandle {
    wgpu::rwh::RawDisplayHandle::Windows(wgpu::rwh::WindowsDisplayHandle::new())
}

/// 先请求硬件适配器；适配器或设备创建失败时整体回退 WARP。
fn request_backend(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), HostError> {
    request_backend_inner(instance, Some(surface))
}

/// 零窗口恢复没有 surface 可兼容；仍要换掉已丢失的 device，等窗口重开再建
/// surface。适配器选择与有 surface 时相同。
fn request_backend_without_surface(
    instance: &wgpu::Instance,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), HostError> {
    request_backend_inner(instance, None)
}

fn request_backend_inner(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), HostError> {
    let mut options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: surface,
        force_fallback_adapter: false,
        ..Default::default()
    };
    let mut device_error = None;
    for force_fallback_adapter in [false, true] {
        options.force_fallback_adapter = force_fallback_adapter;
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&options)) else {
            continue;
        };
        match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())) {
            Ok((device, queue)) => return Ok((adapter, device, queue)),
            Err(error) => device_error = Some(error.to_string()),
        }
    }
    Err(match device_error {
        Some(message) => HostError::Device(message),
        None => HostError::NoAdapter,
    })
}

/// 读取适配器的诊断信息；`Cpu` 设备类型表示软件回退（WARP）。
fn adapter_info_of(adapter: &wgpu::Adapter) -> GpuAdapterInfo {
    let info = adapter.get_info();
    GpuAdapterInfo {
        name: info.name,
        backend: format!("{:?}", info.backend),
        device_type: format!("{:?}", info.device_type),
        driver: info.driver,
        driver_info: info.driver_info,
        fallback: info.device_type == wgpu::DeviceType::Cpu,
    }
}

/// Presenter 可能返回与请求 kind 不匹配的路径数量；宿主不能把无效的
/// `Picked` 交给应用。单路径 kind 必须恰好一个，打开多个至少一个。
fn validated_file_dialog_outcome(
    options: &FileDialogOptions,
    outcome: FileDialogOutcome,
) -> FileDialogOutcome {
    if let FileDialogOutcome::Picked(paths) = &outcome {
        let valid = if options.allows_multiple() {
            !paths.is_empty()
        } else {
            paths.len() == 1
        };
        if !valid {
            let expected = if options.allows_multiple() {
                "at least one path"
            } else {
                "exactly one path"
            };
            return FileDialogOutcome::Failed(FileDialogError::DialogFailed(format!(
                "the file dialog returned {} paths; {expected} is required for {:?}",
                paths.len(),
                options.kind()
            )));
        }
    }
    outcome
}

/// 命中元素可以没有对应 handler（例如静态按钮）、处于不可聚焦、挂起或已卸载
/// 状态，或在派发过程中被 handler 重挂载而失效；这些拒绝是正常交互结果，
/// 不是宿主失败。指针、键盘与 UIA 动作共用这一个判定。
fn ignore_expected_dispatch<T>(result: Result<T, DispatchError>) -> Result<(), HostError> {
    match result {
        Ok(_)
        | Err(
            DispatchError::WrongKind { .. }
            | DispatchError::Rejected { .. }
            | DispatchError::Suspended(_)
            | DispatchError::StaleNode(_),
        ) => Ok(()),
        Err(error) => Err(HostError::Input(error)),
    }
}

/// 指针激活时的修饰键快照；与 keydown 使用同一份 `GetKeyState` 语义。
fn pointer_modifiers() -> Modifiers {
    // 安全：GetKeyState 只查询本线程最近一条消息的修饰键状态。
    let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
    let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
    let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
    Modifiers::new(shift, control, alt, false)
}

fn pointer_point(lparam: LPARAM, scale: f32) -> Point {
    let x = (lparam.0 & 0xffff) as u16 as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as f32;
    Point::new(x / scale, y / scale)
}

/// 一次被消费的 keydown；下一条同 target/scan code 的 WM_CHAR 必须丢弃。
#[derive(Clone, Copy)]
struct CharSuppression {
    target: NodeId,
    scan_code: u32,
    at: Instant,
}

const CHAR_SUPPRESSION_WINDOW: Duration = Duration::from_millis(50);

/// 扫描码来自键盘消息的 LPARAM 16..23 位；测试消息通常为 0。
const fn scan_code(lparam: LPARAM) -> u32 {
    ((lparam.0 >> 16) & 0xff) as u32
}

/// 一条 `WM_IME_COMPOSITION` 同时可能带结果串与新组合串。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ImeRequest {
    commit: bool,
    update: bool,
}

fn ime_request(flags: u32) -> ImeRequest {
    ImeRequest {
        commit: flags & GCS_RESULTSTR.0 != 0,
        update: flags & GCS_COMPSTR.0 != 0,
    }
}

/// 把已应用的滚动偏移与视口高度换算成行窗口（ADR-0011）。
///
/// `first` 是视口顶端所在行，`count` 覆盖视口内的完整/部分行；行带完整地
/// 在视口外时仍挂载一行，给焦点与显露保留锚点。行带总范围不受窗口影响。
fn row_window_for(band: SceneRowBand, offset: f32, viewport_height: f32) -> Option<(usize, usize)> {
    let row_height = band.row_height();
    let total = band.total_rows();
    if !row_height.is_finite() || row_height <= 0.0 || total == 0 {
        return None;
    }
    let local_top = offset - band.top();
    let visible_end = local_top + viewport_height.max(0.0);
    let total_f = total as f32;
    let first = (local_top / row_height).floor().clamp(0.0, total_f) as usize;
    let end = (visible_end / row_height).ceil().clamp(0.0, total_f) as usize;
    Some(if end > first {
        (first, end - first)
    } else if first >= total {
        (total - 1, 1)
    } else {
        (first, 1)
    })
}

/// `content_y` 在行带里所属的行；行带外或退化行高返回 `None`。
fn row_containing(band: SceneRowBand, content_y: f32) -> Option<usize> {
    let row_height = band.row_height();
    if !row_height.is_finite() || row_height <= 0.0 {
        return None;
    }
    let row = (content_y - band.top()) / row_height;
    (row >= 0.0 && row < band.total_rows() as f32).then_some(row.floor() as usize)
}

/// 第一遍场景之后、在场景构建调用栈之外应用的行窗口集合。
///
/// pending 是**按 band 的集合**而不是单个 `Option<RowWindow>`：同一屏可以
/// 有多个窗口化 `For`，其中还可以有嵌套行带。
#[derive(Default)]
struct PendingRowWindows {
    bands: Vec<(u64, RowWindow)>,
}

impl PendingRowWindows {
    fn is_empty(&self) -> bool {
        self.bands.is_empty()
    }
}

/// 第一遍场景与需要随后结算的行窗口目标。
struct PendingScene {
    scene: Scene,
    row_windows: PendingRowWindows,
}

/// 从第一遍场景的行带几何计算每个窗口化 `For` 的目标挂载窗口。
///
/// 纯计算：不触碰 runtime，也不运行任何用户 factory。目标与当前请求相同
/// 时由 `set_row_windows` 的快速路径吸收，不会触发刷新。
fn pending_row_windows(scene: &Scene) -> PendingRowWindows {
    let offset = scene.scroll_offset() as f32;
    let height = scene.viewport().height();
    let bands = scene
        .row_bands()
        .iter()
        .filter_map(|band| {
            row_window_for(*band, offset, height)
                .map(|(first, count)| (band.key(), RowWindow::new(first, count)))
        })
        .collect();
    PendingRowWindows { bands }
}

fn focused_input(snapshot: &PresentationSnapshot) -> Option<NodeId> {
    snapshot
        .focus()
        .and_then(|node| snapshot.node(node))
        .filter(|element| element.tag() == "text-input" && !element.disabled())
        .map(SnapshotElement::id)
}

fn is_composing(snapshot: &PresentationSnapshot, node: NodeId) -> bool {
    snapshot
        .node(node)
        .and_then(SnapshotElement::edit)
        .is_some_and(|edit| edit.composition().is_some())
}

/// 聚焦输入是否仍在组合；没有聚焦输入时视为未组合。
fn focused_composition(snapshot: &PresentationSnapshot) -> bool {
    focused_input(snapshot).is_some_and(|node| is_composing(snapshot, node))
}

/// 任意文本输入是否仍在组合；焦点移动不会结束组合。
fn any_composition(snapshot: &PresentationSnapshot) -> bool {
    snapshot.elements().any(|element| {
        element.tag() == "text-input"
            && element
                .edit()
                .is_some_and(|edit| edit.composition().is_some())
    })
}

/// 快照里所有仍在组合的文本输入。
fn composing_nodes(snapshot: &PresentationSnapshot) -> Vec<NodeId> {
    snapshot
        .elements()
        .filter(|element| element.tag() == "text-input")
        .filter(|element| {
            element
                .edit()
                .is_some_and(|edit| edit.composition().is_some())
        })
        .map(SnapshotElement::id)
        .collect()
}

/// 隐藏候选窗的锚点：远离所有显示器工作区。
const HIDDEN_IME_POINT: POINT = POINT {
    x: -32_000,
    y: -32_000,
};

/// 组合窗与候选窗的客户区物理锚点；`None` 表示组合起点 caret 已完全离开视口。
///
/// 锚点取 caret 左上角并 clamp 进客户区：部分越界的 caret 仍把候选窗留在窗口内，
/// 完全离开视口时调用方隐藏候选窗，而不是沿用上一次场景的锚点（ADR-0010）。
fn ime_candidate_point(viewport: Viewport, caret: Rect) -> Option<POINT> {
    if caret.right() <= 0.0
        || caret.bottom() <= 0.0
        || caret.x >= viewport.width()
        || caret.y >= viewport.height()
    {
        return None;
    }
    let scale = viewport.scale();
    Some(POINT {
        x: (caret.x * scale)
            .round()
            .clamp(0.0, viewport.width() * scale) as i32,
        y: (caret.y * scale)
            .round()
            .clamp(0.0, viewport.height() * scale) as i32,
    })
}

/// 一次闪烁后的 caret 可见性：只有聚焦输入、非组合且窗口在前台时才翻转；
/// 其他情况保持可见，避免 caret 停在该隐藏的状态。
const fn blinked(current: bool, focused: bool, composing: bool, foreground: bool) -> bool {
    if focused && !composing && foreground {
        !current
    } else {
        true
    }
}

/// 宿主虚拟键到 runtime `Key` 的映射；未建模的键交给用户 handler 作为
/// `Key::Other`，宿主自身不再为它们提供默认动作。
const fn host_key(key: VIRTUAL_KEY) -> Key {
    match key.0 {
        k if k == VK_ESCAPE.0 => Key::Escape,
        k if k == VK_RETURN.0 => Key::Enter,
        k if k == VK_TAB.0 => Key::Tab,
        k if k == VK_SPACE.0 => Key::Space,
        k if k == VK_BACK.0 => Key::Backspace,
        k if k == VK_DELETE.0 => Key::Delete,
        k if k == VK_LEFT.0 => Key::ArrowLeft,
        k if k == VK_RIGHT.0 => Key::ArrowRight,
        k if k == VK_UP.0 => Key::ArrowUp,
        k if k == VK_DOWN.0 => Key::ArrowDown,
        k if k == VK_HOME.0 => Key::Home,
        k if k == VK_END.0 => Key::End,
        k if k == VK_PRIOR.0 => Key::PageUp,
        k if k == VK_NEXT.0 => Key::PageDown,
        0x2D => Key::Insert,
        0x30..=0x39 => Key::Character((b'0' + (key.0 - 0x30) as u8) as char),
        0x41..=0x5A => Key::Character((key.0 as u8 as char).to_ascii_lowercase()),
        0x70..=0x87 => Key::Function((key.0 - 0x6F) as u8),
        _ => Key::Other,
    }
}

/// 宿主虚拟键到物理 `Code` 的映射；其它键保留虚拟键值。
const fn host_code(key: VIRTUAL_KEY) -> Code {
    match key.0 {
        k if k == VK_ESCAPE.0 => Code::Escape,
        k if k == VK_RETURN.0 => Code::Enter,
        k if k == VK_TAB.0 => Code::Tab,
        k if k == VK_SPACE.0 => Code::Space,
        k if k == VK_BACK.0 => Code::Backspace,
        k if k == VK_DELETE.0 => Code::Delete,
        k if k == VK_LEFT.0 => Code::ArrowLeft,
        k if k == VK_RIGHT.0 => Code::ArrowRight,
        k if k == VK_UP.0 => Code::ArrowUp,
        k if k == VK_DOWN.0 => Code::ArrowDown,
        k if k == VK_HOME.0 => Code::Home,
        k if k == VK_END.0 => Code::End,
        k if k == VK_PRIOR.0 => Code::PageUp,
        k if k == VK_NEXT.0 => Code::PageDown,
        0x2D => Code::Insert,
        0x30..=0x39 => Code::Digit((key.0 - 0x30) as u8),
        0x41..=0x5A => Code::Key((key.0 as u8 as char).to_ascii_lowercase()),
        0x70..=0x87 => Code::Function((key.0 - 0x6F) as u8),
        other => Code::Other(other as u32),
    }
}

/// runtime 结算后，宿主是否仍应执行自己的原生默认动作（滚动等）。
fn key_default_blocked(report: &TurnReport) -> bool {
    !report.is_ok() || report.outcome().consumed() || report.outcome().prevent_default()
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

/// 从 HWND 创建 DX12 surface；重建时先换掉旧 surface 再配置。
fn create_surface(
    instance: &wgpu::Instance,
    hwnd: HWND,
    hinstance: HINSTANCE,
) -> Result<wgpu::Surface<'static>, HostError> {
    let raw_window = raw_window_handle(hwnd, hinstance)?;
    // 安全：HWND 由 WindowHost 的 NativeWindow 持有，销毁推迟到
    // NativeWindow::drop；WindowHost 的 surface 字段先于 native 声明，
    // 因此 surface 先于 HWND 释放。
    unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(raw_display_handle()),
            raw_window_handle: raw_window,
        })
    }
    .map_err(|error| HostError::Surface(error.to_string()))
}

/// 一次 surface 配置产生的 GPU 资源；首次打开与丢失恢复共用。
/// 为一个已存在的 surface 选择非 sRGB BGRA 交换链配置。
///
/// RenderPalette 的字节是 sRGB 编码值；只有非 sRGB 视图能原样保存它们。
/// sRGB 视图会再做一次编码，因此这里明确拒绝而不是静默产出错误颜色。
fn surface_configuration(
    adapter: &wgpu::Adapter,
    surface: &wgpu::Surface<'_>,
    hwnd: HWND,
) -> Result<wgpu::SurfaceConfiguration, HostError> {
    let (width, height) = client_size(hwnd)?;
    let capabilities = surface.get_capabilities(adapter);
    if !capabilities
        .formats
        .contains(&wgpu::TextureFormat::Bgra8Unorm)
    {
        return Err(HostError::Surface(String::from(
            "the DX12 surface offers no non-sRGB BGRA format; an sRGB-only surface needs an explicit conversion",
        )));
    }
    let mut config = surface
        .get_default_config(adapter, width.max(1), height.max(1))
        .ok_or_else(|| {
            HostError::Surface(String::from("the surface has no default configuration"))
        })?;
    config.format = wgpu::TextureFormat::Bgra8Unorm;
    config.present_mode = wgpu::PresentMode::Fifo;
    Ok(config)
}

fn palette_for(
    appearance: Appearance,
    preferences: SystemPreferences,
    colors: impl FnOnce() -> HighContrastColors,
) -> RenderPalette {
    if preferences.high_contrast() {
        return RenderPalette::high_contrast(colors());
    }
    match appearance {
        Appearance::Light => RenderPalette::light(),
        Appearance::Dark => RenderPalette::dark(),
    }
}

fn target_config(
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> Result<RenderTargetConfig, HostError> {
    let width = u16::try_from(width)
        .map_err(|_| HostError::Surface(String::from("the surface is wider than 65535 pixels")))?;
    let height = u16::try_from(height)
        .map_err(|_| HostError::Surface(String::from("the surface is taller than 65535 pixels")))?;
    RenderTargetConfig::new(format, width, height).map_err(HostError::Render)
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

/// 在窗口过程里取回宿主并执行一次动作；未安装指针时什么也不做。
///
/// # Safety
///
/// 动作执行期间不得通过其他引用访问宿主。`run`/`pump` 满足这一点：它们在
/// 派发消息时只持有裸指针，派发返回后才重新借出宿主。
unsafe fn with_host(hwnd: HWND, action: impl FnOnce(&mut Host)) {
    // 安全：指针有效；调用方不在动作执行期间访问宿主。
    if let Some(pointer) = unsafe { host_pointer(hwnd) } {
        let host = unsafe { &mut *pointer };
        action(host);
    }
}

/// 取走窗口过程的延迟捕获释放请求；调用时不得持有宿主引用。
///
/// # Safety
///
/// 调用方必须在窗口过程借出宿主结束后调用，期间不得有其它引用指向宿主。
unsafe fn take_capture_release(hwnd: HWND) -> bool {
    // 安全：指针有效；调用方不持有宿主引用。
    match unsafe { host_pointer(hwnd) } {
        Some(pointer) => unsafe { (&mut *pointer).take_release_capture(hwnd) },
        None => false,
    }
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

/// 翻译并派发一条消息；快捷键先于字符翻译与窗口过程。
///
/// # Safety
///
/// `host` 指向在消息循环期间不会移动的 `Host`；调用时不持有它的引用。
unsafe fn dispatch_message(host: *mut Host, message: &MSG) {
    if unsafe { translate_accelerator(host, message) } {
        return;
    }
    // 安全：消息来自本线程队列，窗口由 Host 持有。
    unsafe {
        let _ = TranslateMessage(message);
        DispatchMessageW(message);
    }
}

/// 把一条键盘消息交给窗口的 `HACCEL`；匹配时 `TranslateAcceleratorW` 已经同步
/// 派发过 `WM_COMMAND`，调用方不得再翻译或派发这条消息。
///
/// 组合中的聚焦输入与编辑保留键先于快捷键：这些键继续走正常输入路径。
///
/// # Safety
///
/// `host` 指向在消息循环期间不会移动的 `Host`；调用时不持有它的引用。
unsafe fn translate_accelerator(host: *mut Host, message: &MSG) -> bool {
    let Some((haccel, shadowed)) = unsafe { &*host }.accelerator_for(message) else {
        return false;
    };
    if shadowed {
        return false;
    }
    // 安全：haccel 属于这条消息的目标窗口；TranslateAcceleratorW 同步派发
    // WM_COMMAND，窗口过程可以安全地重入宿主。
    unsafe { TranslateAcceleratorW(message.hwnd, haccel, message) != 0 }
}

/// 在顶层消息回合之外服务文件选择请求。
///
/// 一次只弹一个对话框，调用 presenter 期间不持有任何 `&mut Host`；shell 的
/// 模态循环可以正常把消息派发回窗口过程。每个结果随后走任务交付、窗口同步
/// 与重绘，continuation 新排队的请求在同一循环里继续处理。
///
/// # Safety
///
/// `host` 指向在循环期间不会移动的 `Host`；调用方不持有它的引用。
unsafe fn service_file_dialogs(host: *mut Host) -> Result<bool, HostError> {
    let mut serviced = false;
    loop {
        let requests = unsafe { (&mut *host).runtime.take_file_dialog_requests() };
        if requests.is_empty() {
            return Ok(serviced);
        }
        serviced = true;
        for request in requests {
            let work = unsafe { (&mut *host).file_dialog_work(&request) };
            let (outcome, presenter) = match work {
                Ok(work) => {
                    let FileDialogWork {
                        mut presenter,
                        restore,
                        anchor,
                        options,
                    } = work;
                    let outcome =
                        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            presenter.present(anchor, &options)
                        })) {
                            Ok(outcome) => outcome,
                            Err(_) => FileDialogOutcome::Failed(FileDialogError::DialogFailed(
                                String::from("the file dialog presenter panicked"),
                            )),
                        };
                    (outcome, restore.then_some(presenter))
                }
                Err(error) => (FileDialogOutcome::Failed(error), None),
            };
            unsafe { (&mut *host).finish_file_dialog(request, outcome, presenter)? };
        }
    }
}

/// 派发一条消息后的统一结算；返回宿主会话是否已结束。
///
/// 同步窗口、恢复前台焦点、重绘变化窗口、取出延迟错误、结算文件对话框；
/// `run_loop` 与 `pump_loop` 共用这一条路径。
///
/// # Safety
///
/// `host` 指向在循环期间不会移动的 `Host`；派发已返回，不持有它的引用。
unsafe fn after_dispatch(host: *mut Host) -> Result<bool, HostError> {
    {
        // 安全：派发已返回，重新借出宿主同步窗口并读取处理结果。
        let host = unsafe { &mut *host };
        host.sync_windows()?;
        if std::mem::take(&mut host.focus_after_sync) {
            host.focus_native_focused_window()?;
        }
        host.repaint_changed_windows()?;
        if let Some(error) = host.deferred_error.take() {
            return Err(error);
        }
        if !host.session_running() {
            return Ok(true);
        }
    }
    unsafe { service_file_dialogs(host)? };
    Ok(!unsafe { &*host }.session_running())
}

/// 没有消息可派发时的结算；返回宿主会话是否已结束。
///
/// # Safety
///
/// 与 [`run_loop`] 相同。
unsafe fn settle_idle(host: *mut Host) -> Result<bool, HostError> {
    if !unsafe { &*host }.session_running() {
        // 确保关闭时排队的请求不会留下 Running 任务。
        let _ = unsafe { &mut *host }.runtime.take_file_dialog_requests();
        return Ok(true);
    }
    unsafe { service_file_dialogs(host)? };
    Ok(!unsafe { &*host }.session_running())
}

/// `run` 的消息循环；返回关闭或处理错误。
///
/// # Safety
///
/// `host` 指向在循环期间不会移动的 `Host`；循环在派发消息时不持有它的引用。
unsafe fn run_loop(host: *mut Host) -> Result<(), HostError> {
    loop {
        let mut message = MSG::default();
        // 安全：标准 Win32 消息循环；窗口由 Host 持有。
        let result = unsafe { GetMessageW(&mut message, None, 0, 0).0 };
        if result == -1 {
            return Err(HostError::MessageLoop);
        }
        if result == 0 {
            return Ok(());
        }
        unsafe { dispatch_message(host, &message) };
        if unsafe { after_dispatch(host)? } {
            return Ok(());
        }
    }
}

/// `pump` 的消息循环；返回宿主会话是否已结束。
///
/// # Safety
///
/// 与 [`run_loop`] 相同。
unsafe fn pump_loop(host: *mut Host) -> Result<bool, HostError> {
    loop {
        if unsafe { settle_idle(host)? } {
            return Ok(true);
        }
        let mut message = MSG::default();
        // 安全：只取本线程队列里的消息；窗口由 Host 持有。
        let result = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) };
        if result.0 == 0 {
            return Ok(false);
        }
        unsafe { dispatch_message(host, &message) };
        if unsafe { after_dispatch(host)? } {
            return Ok(true);
        }
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == host_message::TRAY_CALLBACK {
        // 托盘菜单自己的模态循环在窗口过程内运行；展示期间不持有宿主引用，
        // 与上下文菜单走同一条重入安全路径。
        unsafe { handle_tray_callback(hwnd, wparam, lparam) };
        // shell 可能用 SendMessage 投递托盘回调，外层消息循环因此收不到一次
        // 可结算的消息。排队的空消息保证恢复/退出后的窗口同步与重绘发生。
        // 安全：hwnd 是宿主自己的托盘窗口，消息只排队。
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        }
        return LRESULT(0);
    }
    match message {
        // 提交已经由 WM_IME_COMPOSITION 的 GCS_RESULTSTR 或 WM_CHAR 处理；
        // WM_IME_CHAR 若再交给默认窗口过程会产生重复字符。
        WM_IME_CHAR => LRESULT(0),
        WM_IME_STARTCOMPOSITION => {
            // 应用自己在输入框里绘制 preedit；把开始消息交给默认过程会让微软
            // 拼音再画一份组合窗口，与 preedit 叠成两层。这里只通知运行时。
            // 安全：派发期间不持有宿主引用，窗口过程借出一次。
            unsafe {
                with_host(hwnd, |host| {
                    host.handle_message(hwnd, message, wparam, lparam)
                })
            };
            LRESULT(0)
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // 安全：hwnd 来自系统回调；paint 是有效的输出缓冲。
            unsafe {
                let _ = BeginPaint(hwnd, &mut paint);
            }
            // 尺寸变化已同步呈现并清除区域；空的更新区域不再重复绘制。
            let region = paint.rcPaint;
            if region.right > region.left && region.bottom > region.top {
                // 安全：派发期间不持有宿主引用，窗口过程可以借出一次。
                unsafe { with_host(hwnd, |host| host.paint(hwnd)) };
            }
            // 安全：与 BeginPaint 配对。
            unsafe {
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            // 拖动边框时系统进入自己的模态循环，只派发消息不返回消息循环。
            // 先让默认过程完成尺寸变化与类样式失效，再同步按新客户区重排并呈现；
            // 这样 DWM 在窗口缩放后拿到的是新帧，而不是被拉伸的上一帧。
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            // 安全：派发期间不持有宿主引用，窗口过程可以借出一次。
            unsafe {
                with_host(hwnd, |host| {
                    host.note_window_geometry_changed(hwnd);
                    host.paint(hwnd);
                })
            };
            // 帧已按当前尺寸呈现；清除同一尺寸的重复重绘区域。
            // 安全：只清除本窗口的更新区域。
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            result
        }
        WM_SYSCOMMAND if (wparam.0 & 0xFFF0) == SC_CLOSE as usize => {
            // Alt+F4 与系统菜单都走 SC_CLOSE；Alt 仍按下时归类为 Alt+F4。
            // 安全：GetKeyState 只查询本线程最近一条输入消息的修饰键状态。
            let source = if unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0 {
                CloseSource::AltF4
            } else {
                CloseSource::SystemMenu
            };
            unsafe { with_host(hwnd, |host| host.close_from_window(hwnd, source)) };
            LRESULT(0)
        }
        WM_CLOSE => {
            // 安全：派发期间不持有宿主引用；结束该窗口的 activation。
            // HWND 由消息循环在派发返回后同步销毁，最后一个窗口关闭时循环退出。
            unsafe {
                with_host(hwnd, |host| {
                    host.close_from_window(hwnd, CloseSource::Programmatic);
                })
            };
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            // 菜单自己的模态循环在窗口过程内运行，不会再回到消息循环。presenter
            // 打开菜单期间不持有宿主借用，因此到达的唤醒和其它窗口消息照常重入。
            let Some(pointer) = (unsafe { host_pointer(hwnd) }) else {
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            };
            // 安全：派发期间不持有宿主引用，窗口过程借出一次。
            let work = unsafe { (&mut *pointer).begin_context_menu(hwnd, lparam) };
            if let Some((mut presenter, request)) = work {
                let window = request.window();
                // 安全：菜单打开期间不持有宿主引用，presenter 可以重入窗口过程。
                let result = context_menu_presenter_call(|| presenter.show(request));
                // 安全：菜单已关闭且没有其它引用；重新借出宿主结算这次打开。
                let host = unsafe { &mut *pointer };
                let mut error = host.finish_context_menu(presenter, window, result).err();
                // 上下文菜单命令是普通窗口 turn：命令 handler 在 refresh 中
                // 卸载行产生的诊断属于这个窗口。先于请求结算排空，避免下面
                // 的应用级排空把它们记成 `None`。
                host.drain_runtime_diagnostics(Some(window.key()));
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
            LRESULT(0)
        }
        WM_DESTROY => {
            // 销毁由宿主在同步阶段发起；循环以“没有存活窗口”判断退出，
            // 这里不投递 WM_QUIT，避免关闭一个附属窗口时结束其他窗口的消息循环。
            LRESULT(0)
        }
        WM_GETOBJECT => {
            // UIA 把根对象标识放在 lParam；其它对象标识仍由默认过程决定。
            // Provider 在宿主借用结束后才交回 UIA，回调期间不再持有 Host 引用。
            if lparam.0 as i32 != UiaRootObjectId {
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            }
            let mut provider = None;
            // 安全：派发期间不持有宿主引用，窗口过程借出一次。
            unsafe {
                with_host(hwnd, |host| provider = host.accessibility_provider(hwnd));
            }
            match provider {
                // 安全：窗口仍由宿主持有；provider 的生命周期转交 UIA。
                Some(provider) => unsafe {
                    UiaReturnRawElementProvider(hwnd, wparam, lparam, &provider)
                },
                None => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            }
        }
        WM_GETDPISCALEDSIZE => {
            // 系统默认按 DPI 比例线性缩放外框，非客户区取整会让客户区的逻辑
            // 尺寸漂移一两像素。这里按当前物理客户区的比例算出目标客户区，
            // 再按新 DPI 加上非客户区，把外框作为候选尺寸交给 WM_DPICHANGED。
            let size = lparam.0 as *mut SIZE;
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            // 最大化/最小化时由系统按工作区调整；无效参数同样交回默认过程。
            // 安全：hwnd 来自系统回调。
            let special = unsafe { IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() };
            if size.is_null() || new_dpi == 0 || special {
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            }
            let mut client = RECT::default();
            // 安全：client 是有效的输出缓冲；hwnd 来自系统回调。
            let current_dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
            // 安全：client 是有效的输出缓冲。
            if unsafe { GetClientRect(hwnd, &mut client) }.is_err() {
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            }
            let (width, height) = scaled_client_size(
                client.right - client.left,
                client.bottom - client.top,
                current_dpi,
                new_dpi,
            );
            let mut outer = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            // 菜单栏属于非客户区；直接查询 HWND 的菜单，避免在 DPI 计算里借出宿主。
            // 安全：hwnd 来自系统回调。
            let has_menu = !unsafe { GetMenu(hwnd) }.is_invalid();
            // 安全：outer 是本地值；样式与窗口创建时一致。
            if unsafe {
                AdjustWindowRectExForDpi(
                    &mut outer,
                    WS_OVERLAPPEDWINDOW,
                    has_menu,
                    WINDOW_EX_STYLE::default(),
                    new_dpi,
                )
            }
            .is_err()
            {
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            }
            // 安全：lParam 是系统的 in/out SIZE；上面已检查非空。
            unsafe {
                (*size).cx = outer.right - outer.left;
                (*size).cy = outer.bottom - outer.top;
            }
            LRESULT(1)
        }
        WM_DPICHANGED => {
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                // 安全：WM_DPICHANGED 的 lParam 指向系统提供的 RECT。
                let suggested = unsafe { *suggested };
                // 安全：按系统建议调整窗口位置与大小。
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            // WM_GETDPISCALEDSIZE 不保证送达（常见于交互拖动），所以这里仍以
            // 系统建议矩形为准。DPI 改变可能不改变窗口尺寸，因而没有 WM_SIZE；
            // 这里同步按新 scale 重绘。
            // 安全：派发期间不持有宿主引用，窗口过程可以借出一次。
            unsafe {
                with_host(hwnd, |host| {
                    host.note_window_geometry_changed(hwnd);
                    host.paint(hwnd);
                })
            };
            // 安全：只清除本窗口的更新区域。
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        _ => {
            // 安全：默认窗口过程。
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            // 安全：默认过程已返回；窗口过程借出宿主处理这条消息。
            unsafe {
                with_host(hwnd, |host| {
                    host.handle_message(hwnd, message, wparam, lparam)
                })
            };
            // 捕获释放在借出结束后进行；`ReleaseCapture` 同步送出
            // `WM_CAPTURECHANGED`，嵌套的 `with_host` 不能与外层引用重叠。
            if unsafe { take_capture_release(hwnd) } {
                // 安全：释放本窗口的指针捕获；没有捕获时同样安全。
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            result
        }
    }
}

#[cfg(test)]
mod tests;
