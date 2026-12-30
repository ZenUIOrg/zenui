//! 系统光标映射与宿主光标刷新。
//!
//! 光标值来自场景的纯投影：`Scene::cursor_at`/`Scene::cursor_for` 读取已提交
//! 的命中路径、语义与样式，以及指针按键和捕获这两个输入瞬态。本模块只把
//! 解析值映射到 Win32 标准光标并缓存 `LoadCursorW` 句柄；宿主不保存第二套
//! 光标语义或额外的输入源。

use super::*;

use zenui_render::Cursor;

/// 宿主使用的标准系统光标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SystemCursor {
    Arrow,
    IBeam,
    Hand,
    SizeAll,
    SizeWe,
    SizeNs,
    SizeNesw,
    SizeNwse,
    Cross,
    Wait,
    AppStarting,
    Help,
    None,
    No,
}

impl SystemCursor {
    /// 语义光标到 Win32 标准光标的映射。
    ///
    /// `Grab` 与 `Grabbing` 共用四向箭头：Win32 没有可区分的标准抓取/抓取中
    /// 光标，自定义光标位图不在本切片内。
    pub(super) const fn for_cursor(cursor: Cursor) -> Self {
        match cursor {
            Cursor::Default => Self::Arrow,
            Cursor::Text => Self::IBeam,
            Cursor::Pointer => Self::Hand,
            Cursor::Grab | Cursor::Grabbing | Cursor::Move => Self::SizeAll,
            Cursor::ResizeHorizontal => Self::SizeWe,
            Cursor::ResizeVertical => Self::SizeNs,
            Cursor::ResizeNesw => Self::SizeNesw,
            Cursor::ResizeNwse => Self::SizeNwse,
            Cursor::Crosshair => Self::Cross,
            Cursor::Wait => Self::Wait,
            Cursor::Progress => Self::AppStarting,
            Cursor::Help => Self::Help,
            Cursor::None => Self::None,
            Cursor::NotAllowed => Self::No,
        }
    }

    const fn resource(self) -> Option<PCWSTR> {
        match self {
            Self::Arrow => Some(IDC_ARROW),
            Self::IBeam => Some(IDC_IBEAM),
            Self::Hand => Some(IDC_HAND),
            Self::SizeAll => Some(IDC_SIZEALL),
            Self::SizeWe => Some(IDC_SIZEWE),
            Self::SizeNs => Some(IDC_SIZENS),
            Self::SizeNesw => Some(IDC_SIZENESW),
            Self::SizeNwse => Some(IDC_SIZENWSE),
            Self::Cross => Some(IDC_CROSS),
            Self::Wait => Some(IDC_WAIT),
            Self::AppStarting => Some(IDC_APPSTARTING),
            Self::Help => Some(IDC_HELP),
            Self::None => None,
            Self::No => Some(IDC_NO),
        }
    }
}

/// 系统标准光标句柄缓存；与宿主同生共死。
pub(super) struct CursorResources {
    arrow: HCURSOR,
    ibeam: HCURSOR,
    hand: HCURSOR,
    size_all: HCURSOR,
    size_we: HCURSOR,
    size_ns: HCURSOR,
    size_nesw: HCURSOR,
    size_nwse: HCURSOR,
    cross: HCURSOR,
    wait: HCURSOR,
    app_starting: HCURSOR,
    help: HCURSOR,
    no: HCURSOR,
}

impl CursorResources {
    /// 加载全部标准光标；单个资源失败时退回箭头，避免窗口隐藏光标。
    pub(super) fn load() -> Self {
        // 安全：只加载进程无关的系统标准光标，不引用窗口或应用状态。
        let arrow = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let load = |system: SystemCursor| {
            let Some(res) = system.resource() else {
                return HCURSOR::default();
            };
            // 安全：与箭头相同的系统标准资源查询。
            let cursor = unsafe { LoadCursorW(None, res) }.unwrap_or_default();
            if cursor.0.is_null() { arrow } else { cursor }
        };
        Self {
            arrow,
            ibeam: load(SystemCursor::IBeam),
            hand: load(SystemCursor::Hand),
            size_all: load(SystemCursor::SizeAll),
            size_we: load(SystemCursor::SizeWe),
            size_ns: load(SystemCursor::SizeNs),
            size_nesw: load(SystemCursor::SizeNesw),
            size_nwse: load(SystemCursor::SizeNwse),
            cross: load(SystemCursor::Cross),
            wait: load(SystemCursor::Wait),
            app_starting: load(SystemCursor::AppStarting),
            help: load(SystemCursor::Help),
            no: load(SystemCursor::No),
        }
    }

    /// 语义光标对应的系统句柄。
    pub(super) const fn handle(&self, cursor: Cursor) -> HCURSOR {
        match SystemCursor::for_cursor(cursor) {
            SystemCursor::Arrow => self.arrow,
            SystemCursor::IBeam => self.ibeam,
            SystemCursor::Hand => self.hand,
            SystemCursor::SizeAll => self.size_all,
            SystemCursor::SizeWe => self.size_we,
            SystemCursor::SizeNs => self.size_ns,
            SystemCursor::SizeNesw => self.size_nesw,
            SystemCursor::SizeNwse => self.size_nwse,
            SystemCursor::Cross => self.cross,
            SystemCursor::Wait => self.wait,
            SystemCursor::AppStarting => self.app_starting,
            SystemCursor::Help => self.help,
            SystemCursor::None => HCURSOR(std::ptr::null_mut()),
            SystemCursor::No => self.no,
        }
    }
}

/// 窗口当前应显示的光标。
///
/// 窗口隐藏、关闭、禁用或不再接受输入时回到默认箭头。捕获期间以捕获目标
/// 解析，指针离开目标矩形也保持同一语义；没有捕获时读取指针下的已提交
/// 场景。`pointer_down` 只把抓取光标投影为抓取中，不改变其它光标。
fn window_cursor(runtime: &Runtime, window: &WindowHost) -> Cursor {
    if window.close_requested || !window.enabled || !runtime.window_visible(window.ctx) {
        return Cursor::Default;
    }
    if window.scrollbar_drag.is_some() {
        return Cursor::Default;
    }
    let Some(scene) = window.scene.as_ref() else {
        return Cursor::Default;
    };
    let capture = runtime.pointer_capture_of(window.ctx);
    let pointer_down = window.pointer_buttons.primary() || capture.is_some();
    if let Some(node) = capture {
        return scene.cursor_for(node, pointer_down).unwrap_or_default();
    }
    let Some(point) = window.pointer else {
        return Cursor::Default;
    };
    scene.cursor_at(point, pointer_down)
}

/// 系统光标位置换算成窗口逻辑坐标；没有场景时无法换算。
fn system_pointer(window: &WindowHost) -> Option<Point> {
    let scale = window.scene.as_ref()?.viewport().scale();
    let mut point = POINT::default();
    // 安全：point 是本地输出缓冲，只读取系统光标位置。
    unsafe { GetCursorPos(&mut point) }.ok()?;
    // 安全：point 是本地输入输出缓冲；hwnd 由窗口条目持有。
    if !unsafe { ScreenToClient(window.hwnd(), &mut point) }.as_bool() {
        return None;
    }
    Some(Point::new(point.x as f32 / scale, point.y as f32 / scale))
}

impl Host {
    /// 用窗口当前的指针瞬态刷新并应用系统光标；光标未变化时跳过 `SetCursor` 系统调用。
    pub(super) fn refresh_cursor(&self, window: &mut WindowHost) {
        let cursor = window_cursor(&self.runtime, window);
        if cursor == window.cursor {
            return;
        }
        window.cursor = cursor;
        self.apply_cursor(window, cursor);
    }

    /// `WM_SETCURSOR` 的客户端命中路径；返回是否认领这条消息。
    ///
    /// 首次进入客户区时系统光标位置还没有经过指针消息，这里用 `GetCursorPos`
    /// 补一次逻辑坐标；之后沿用指针消息维护的位置。
    pub(super) fn set_cursor_for_hwnd(&mut self, hwnd: HWND) -> bool {
        let Some(key) = self.key_for(hwnd) else {
            return false;
        };
        let Some(window) = self.windows.get_mut(key) else {
            return false;
        };
        if window.pointer.is_none() {
            window.pointer = system_pointer(window);
            if let Some(point) = window.pointer {
                window.hover_pointer = Some(PointerIdentity::MOUSE);
                window.hover_convergence.unlock_if_point_differs(point);
            }
        }
        let cursor = window_cursor(&self.runtime, window);
        window.cursor = cursor;
        if window.native.shown {
            let handle = self.cursors.handle(cursor);
            // 安全：句柄由宿主启动时加载的标准光标缓存持有，生命周期覆盖调用。
            unsafe {
                let _ = SetCursor(Some(handle));
            }
        }
        true
    }

    fn apply_cursor(&self, window: &WindowHost, cursor: Cursor) {
        // 指针不在客户区时不抢系统光标：离开后的光标由指针下的其它窗口
        // 或非客户区默认过程决定。捕获期间指针更新仍会写回位置。
        if !window.native.shown || window.pointer.is_none() {
            return;
        }
        // 安全：句柄来自宿主的系统光标缓存，生命周期覆盖调用。
        unsafe {
            let _ = SetCursor(Some(self.cursors.handle(cursor)));
        }
    }
}
