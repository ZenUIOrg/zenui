//! 窗口过程与消息循环的派发骨架。
//!
//! 宿主指针由父模块的 [`HostPointer`] 安装在 `GWLP_USERDATA`；派发期间不持有
//! `&mut Host`，窗口过程通过裸指针重入。`WM_PAINT`、DPI 与关闭消息在这里同步
//! 窗口状态，其余消息交给 [`Host::handle_message`]。

use super::*;

use super::super::dialog::service_file_dialogs;
use crate::host::menu_tray::{ContextMenuWork, context_menu_presenter_call, handle_tray_callback};

/// 统一转发 `DefWindowProcW`；测试构建同步记录转发的消息编号，生产构建零开销直通。
///
/// # Safety
///
/// 调用方必须提供来自窗口过程的有效 `hwnd` 与消息参数。
#[inline]
unsafe fn call_def_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    record_def_wndproc_message(message);
    // 安全：由调用方保证参数来自当前窗口过程回调。
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 在窗口过程里取回宿主并执行一次动作；未安装指针时什么也不做。
///
/// # Safety
///
/// 动作执行期间不得通过其他引用访问宿主。`run`/`pump` 满足这一点：它们在
/// 派发消息时只持有裸指针，派发返回后才重新借出宿主。
pub(super) unsafe fn with_host(hwnd: HWND, action: impl FnOnce(&mut Host)) {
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
pub(super) unsafe fn take_capture_release(hwnd: HWND) -> bool {
    // 安全：指针有效；调用方不持有宿主引用。
    match unsafe { host_pointer(hwnd) } {
        Some(pointer) => unsafe { (&mut *pointer).take_release_capture(hwnd) },
        None => false,
    }
}

/// 翻译并派发一条消息；快捷键先于字符翻译与窗口过程。
///
/// # Safety
///
/// `host` 指向在消息循环期间不会移动的 `Host`；调用时不持有它的引用。
pub(super) unsafe fn dispatch_message(host: *mut Host, message: &MSG) {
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
pub(super) unsafe fn translate_accelerator(host: *mut Host, message: &MSG) -> bool {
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

/// 派发一条消息后的统一结算；返回宿主会话是否已结束。
///
/// 同步窗口、恢复前台焦点、重绘变化窗口、取出延迟错误、结算文件对话框；
/// `run_loop` 与 `pump_loop` 共用这一条路径。
///
/// # Safety
///
/// `host` 指向在循环期间不会移动的 `Host`；派发已返回，不持有它的引用。
pub(super) unsafe fn after_dispatch(host: *mut Host) -> Result<bool, HostError> {
    {
        // 安全：派发已返回，重新借出宿主同步窗口并读取处理结果。
        let host = unsafe { &mut *host };
        host.sync_windows()?;
        // 每条消息派发后同步唯一截止唤醒；计划未变时不会重置 OS 定时器。
        host.sync_deadline_timer()?;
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
pub(super) unsafe fn settle_idle(host: *mut Host) -> Result<bool, HostError> {
    if !unsafe { &*host }.session_running() {
        // 确保关闭时排队的请求不会留下 Running 任务。
        let _ = unsafe { &mut *host }.runtime.take_file_dialog_requests();
        return Ok(true);
    }
    unsafe { service_file_dialogs(host)? };
    Ok(!unsafe { &*host }.session_running())
}

/// 单次派发前最多连续合并的同类型相邻流式消息数（纯数值合并，每条约数十纳秒）。
const MAX_COALESCE_PER_DISPATCH: usize = 256;

/// 单轮批处理最多连续派发的流式消息次数，防止交替流式输入无限推迟呈现。
const MAX_STREAM_DISPATCHES_PER_BATCH: usize = 8;

/// 单轮批处理墙钟预算：超过即刻结束批次交由 `after_dispatch` 上屏，确保高刷下持续出帧。
const MAX_MESSAGE_BATCH_DURATION: Duration = Duration::from_millis(2);

/// 异常安全的批处理标志守卫：在 `run_loop` 排空一批输入消息期间抑制每条消息内的
/// 同步呈现，统一在批次结束由 `after_dispatch` 呈现一次。
struct MessageBatchGuard {
    host: *mut Host,
}

impl MessageBatchGuard {
    /// 进入批处理重绘抑制区间，退出作用域自动复位 `in_message_batch`。
    ///
    /// # Safety
    ///
    /// `host` 必须指向本线程在守卫存活期间不移动的 `Host`，且调用前后不存在并发的 `&mut Host` 借用。
    unsafe fn enter(host: *mut Host) -> Self {
        // 安全：调用方在派发消息前短暂写入标志，此时没有其它宿主引用。
        unsafe {
            (*host).in_message_batch = true;
        }
        Self { host }
    }
}

impl Drop for MessageBatchGuard {
    fn drop(&mut self) {
        // 安全：退出批次时复原标志，此时没有其它宿主引用。
        unsafe {
            (*self.host).in_message_batch = false;
        }
    }
}

/// 仅相邻高频指针移动/滚轮消息支持在派发前合并；键盘、点击与系统消息严禁预取越序。
const fn is_coalescable_message(message: u32) -> bool {
    matches!(
        message,
        WM_MOUSEMOVE
            | WM_POINTERUPDATE
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_POINTERWHEEL
            | WM_POINTERHWHEEL
    )
}

/// 仅连续高频指针/滚轮流参与批处理排空；键盘、点击、菜单、缩放与定时器保持逐条结算，
/// 杜绝 `WM_KEYDOWN`/`WM_CHAR` 乱序、文件对话框延迟或模态循环内误抑重绘。
const fn is_batchable_stream_message(message: u32) -> bool {
    matches!(
        message,
        WM_MOUSEMOVE
            | WM_POINTERUPDATE
            | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL
            | WM_POINTERWHEEL
            | WM_POINTERHWHEEL
    )
}

/// 判断相邻两条消息是否可合并为一条（保留最新坐标或累加滚轮增量）。
pub(crate) fn try_coalesce_message(pending: &mut MSG, incoming: &MSG) -> bool {
    if pending.hwnd != incoming.hwnd || pending.message != incoming.message {
        return false;
    }
    match pending.message {
        WM_MOUSEMOVE => {
            *pending = *incoming;
            true
        }
        WM_POINTERUPDATE => {
            // `WM_POINTERUPDATE` 的 `HIWORD(wParam)` 携带 `POINTER_MESSAGE_FLAG_CANCELED`（0x8000）及
            // 接触/按键位变化：必须要求完整 `wParam` 一致且未置位 CANCELED，严禁吞掉取消或按键跃迁。
            const POINTER_MSG_FLAG_CANCELED: usize = 0x8000 << 16;
            if pending.wParam == incoming.wParam
                && (pending.wParam.0 & POINTER_MSG_FLAG_CANCELED) == 0
            {
                *pending = *incoming;
                true
            } else {
                false
            }
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_POINTERWHEEL | WM_POINTERHWHEEL => {
            let pending_low = pending.wParam.0 & 0xFFFF;
            let incoming_low = incoming.wParam.0 & 0xFFFF;
            if pending_low != incoming_low || pending.lParam != incoming.lParam {
                return false;
            }
            let d1 = ((pending.wParam.0 >> 16) as u16) as i16;
            let d2 = ((incoming.wParam.0 >> 16) as u16) as i16;
            if (d1 >= 0) != (d2 >= 0) {
                return false;
            }
            let Some(sum) = d1.checked_add(d2) else {
                return false;
            };
            pending.wParam = WPARAM((usize::from(sum as u16) << 16) | pending_low);
            pending.time = incoming.time;
            pending.pt = incoming.pt;
            true
        }
        _ => false,
    }
}

/// 异常与早退安全的延迟 `VBLANK` 守卫：当 `run_loop` 因 `PM_QS_INPUT` 优先派发硬件输入而暂存
/// 已取出的 `host_message::VBLANK` 时，若 `after_dispatch` 早退（例如返回 `Err` 或会话结束）或 panic，
/// 析构阶段自动补调 `vblank.observed()` 释放 `pending` 合并位，绝不让后台 `VBlankPacer` 永久挂死。
pub(crate) struct DeferredVBlankGuard {
    host: *mut Host,
    pending: Option<MSG>,
}

impl DeferredVBlankGuard {
    pub(crate) const fn new(host: *mut Host) -> Self {
        Self {
            host,
            pending: None,
        }
    }

    pub(crate) fn take(&mut self) -> Option<MSG> {
        self.pending.take()
    }

    pub(crate) fn park(&mut self, msg: MSG) {
        self.pending = Some(msg);
    }
}

impl Drop for DeferredVBlankGuard {
    fn drop(&mut self) {
        if self.pending.take().is_some() {
            // 安全：守卫生命周期严格短于 `run_loop` 的 `host` 有效区间，析构时不在任何
            // `&mut Host` 借用内；`vblank.observed()` 仅经内部 `Mutex` 清除 `pending` 并唤醒条件变量。
            unsafe {
                (*self.host).vblank.observed();
            }
        }
    }
}

/// `run` 的消息循环；返回关闭或处理错误。
///
/// 采用“阻塞等待首条消息 + `PeekMessageW` 批量排空 + 相邻高频输入合并 + 每帧统一呈现一次”的
/// 现代合成器调度模型：1000Hz 鼠标移动与连续滚轮不再每条消息触发一次 VSync 阻塞重绘。
///
/// # Safety
///
/// `host` 指向在循环期间不会移动的 `Host`；循环在派发消息时不持有它的引用。
pub(super) unsafe fn run_loop(host: *mut Host) -> Result<(), HostError> {
    let mut deferred_vblank = DeferredVBlankGuard::new(host);
    loop {
        let mut current = MSG::default();
        if let Some(vblank_msg) = deferred_vblank.take() {
            current = vblank_msg;
        } else {
            // 安全：标准 Win32 消息循环；窗口由 Host 持有。
            let result = unsafe { GetMessageW(&mut current, None, 0, 0).0 };
            if result == -1 {
                return Err(HostError::MessageLoop);
            }
            if result == 0 {
                return Ok(());
            }
            // Win32 `GetMessageW` 中投递消息（`PostMessageW(VBLANK)`）优先级高于硬件输入；
            // 若此刻队列已有待处理硬件输入，先派发该输入（流式消息走合并批），下一轮立刻执行 `VBLANK`，
            // 既防止持续动画饿死鼠标/键盘输入，又确保本帧呈现立即反映最新输入。
            if current.message == host_message::VBLANK {
                let mut input = MSG::default();
                // 安全：仅取出本线程队列中的硬件输入消息，窗口由 Host 持有。
                if unsafe { PeekMessageW(&mut input, None, 0, 0, PM_REMOVE | PM_QS_INPUT).0 != 0 } {
                    deferred_vblank.park(current);
                    current = input;
                }
            }
        }
        if !is_batchable_stream_message(current.message) {
            // 安全：host 在消息循环期间不移动，且此时不持有它的引用。
            unsafe { dispatch_message(host, &current) };
            // 安全：派发已返回，统一结算窗口与重绘。
            if unsafe { after_dispatch(host)? } {
                return Ok(());
            }
            continue;
        }
        {
            // 安全：仅包裹高频流式输入批处理，守卫析构时复位标志。
            let _batch = unsafe { MessageBatchGuard::enter(host) };
            let batch_start = Instant::now();
            let mut dispatched = 0usize;
            loop {
                let mut deferred_next: Option<MSG> = None;
                if is_coalescable_message(current.message) {
                    let mut coalesced = 0usize;
                    while coalesced < MAX_COALESCE_PER_DISPATCH {
                        let mut peek = MSG::default();
                        // 安全：PM_NOREMOVE 仅预览本线程队列首条消息，不越序移除其它消息。
                        if unsafe { PeekMessageW(&mut peek, None, 0, 0, PM_NOREMOVE).0 == 0 } {
                            break;
                        }
                        let mut merged = current;
                        if !try_coalesce_message(&mut merged, &peek) {
                            break;
                        }
                        let mut removed = MSG::default();
                        // 安全：按精确 `(hwnd, message)` 移除刚预览的同类型队首消息。
                        if unsafe {
                            PeekMessageW(
                                &mut removed,
                                Some(peek.hwnd),
                                peek.message,
                                peek.message,
                                PM_REMOVE,
                            )
                            .0 == 0
                        } {
                            break;
                        }
                        if !try_coalesce_message(&mut current, &removed) {
                            if current.message == WM_POINTERUPDATE
                                && removed.message == WM_POINTERUPDATE
                                && (current.wParam.0 & 0xFFFF) == (removed.wParam.0 & 0xFFFF)
                            {
                                // `PM_REMOVE` 已把该 `pointer_id` 的线程指针帧推进到 `removed`：
                                // 直接以最新帧覆盖 `current`，避免先派发陈旧消息时误读新帧并重复触发跃迁。
                                current = removed;
                            } else {
                                // 其余消息所有载荷均在 `(wParam, lParam)` 内，保序派发不丢弃。
                                deferred_next = Some(removed);
                            }
                            break;
                        }
                        coalesced += 1;
                    }
                }
                // 安全：host 在消息循环期间不移动且不持有引用。
                unsafe { dispatch_message(host, &current) };
                dispatched += 1;
                if let Some(next_msg) = deferred_next {
                    // 安全：host 在消息循环期间不移动且不持有引用；刚取出的消息必须保序派发不丢弃。
                    unsafe { dispatch_message(host, &next_msg) };
                    dispatched += 1;
                }
                // 安全：dispatch_message 已返回，短暂只读宿主状态决定是否继续排空同批流式输入。
                // 滚动条拖动已在内层合并完当前队列全部最新位置，一旦产生新偏移立即结束批次上屏；
                // 其余流式输入受派发上限与 2ms 墙钟预算双约束，杜绝高频输入饿死呈现。
                let can_continue = dispatched < MAX_STREAM_DISPATCHES_PER_BATCH
                    && batch_start.elapsed() < MAX_MESSAGE_BATCH_DURATION
                    && unsafe {
                        let h = &*host;
                        h.in_message_batch
                            && h.deferred_error.is_none()
                            && h.session_running()
                            && !h.focus_after_sync
                            && h.runtime.window_revision() == h.revision
                            && !h.has_dirty_scrollbar_drag()
                    };
                if !can_continue {
                    break;
                }
                let mut peek = MSG::default();
                // 安全：PM_NOREMOVE 仅预览下一条队首消息，遇非流式输入或 WM_QUIT 立即停批。
                if unsafe { PeekMessageW(&mut peek, None, 0, 0, PM_NOREMOVE).0 == 0 }
                    || !is_batchable_stream_message(peek.message)
                {
                    break;
                }
                // 安全：按精确 `(hwnd, message)` 取出下一条队首流式输入消息。
                if unsafe {
                    PeekMessageW(
                        &mut current,
                        Some(peek.hwnd),
                        peek.message,
                        peek.message,
                        PM_REMOVE,
                    )
                    .0 == 0
                } {
                    break;
                }
            }
        }
        // 安全：批次已结束，统一结算窗口同步与单次重绘。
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
pub(super) unsafe fn pump_loop(host: *mut Host) -> Result<bool, HostError> {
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

pub(super) unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == host_message::TRAY_CALLBACK {
        // 进入托盘模态菜单前先解除批处理重绘抑制，确保菜单期间到达的重绘照常呈现。
        // 安全：派发期间不持有宿主引用，窗口过程借出一次。
        unsafe {
            with_host(hwnd, |host| host.in_message_batch = false);
        }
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
        // 禁用 GDI 背景擦除：DirectComposition 交换链全帧覆盖客户区，擦背景只会引起闪烁。
        WM_ERASEBKGND => LRESULT(1),
        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0 {
                // 安全：Win32 保证 `WM_WINDOWPOSCHANGING` 的 `lParam` 指向有效可写 `WINDOWPOS`。
                let wp = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
                if !wp.flags.contains(SWP_NOSIZE) {
                    // 禁止 GDI 在缩放时做陈旧客户区位块搬移（杜绝 HMENU 与标题栏交界拉伸重影）。
                    wp.flags |= SWP_NOCOPYBITS;
                }
            }
            // 安全：默认窗口过程继续校验窗口位置变化。
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_NCCALCSIZE => {
            // 先让默认过程算出含原生标题栏、边框、DPI 与 HMENU 换行后的精确新客户区 `rgrc[0]`。
            // 安全：标准 Win32 非客户区尺寸计算。
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            if wparam.0 != 0 && lparam.0 != 0 {
                // 安全：`wParam != 0` 时 `lParam` 指向有效 `NCCALCSIZE_PARAMS`，`rgrc[0]` 为新客户区。
                let new_client = unsafe { (*(lparam.0 as *const NCCALCSIZE_PARAMS)).rgrc[0] };
                let new_w = (new_client.right - new_client.left).max(0) as u32;
                let new_h = (new_client.bottom - new_client.top).max(0) as u32;
                // 安全：派发期间不持有宿主引用，Phase 1 在 win32k 提交新标题栏前预渲染新客户区。
                unsafe {
                    with_host(hwnd, |host| host.pre_render_resize(hwnd, new_w, new_h));
                }
            }
            result
        }
        WM_WINDOWPOSCHANGED => {
            // win32k 刚原子提交新外框与原生标题栏；在调用 `DefWindowProcW` 前约 20–50µs 内
            // 立即 Present Phase 1 已就绪后备缓冲并提交 DComp Clip，消除标题栏与客户区宽度断层。
            // 安全：派发期间不持有宿主引用，窗口过程借出一次。
            unsafe {
                with_host(hwnd, |host| host.commit_staged_resize(hwnd));
            }
            // 安全：交由默认过程正常派发 `WM_MOVE` 与 `WM_SIZE`。
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_ENTERSIZEMOVE => {
            // 安全：派发期间不持有宿主引用，标记进入模态缩放并解除批处理重绘抑制。
            unsafe {
                with_host(hwnd, |host| host.set_in_size_move(hwnd, true));
            }
            // 安全：默认窗口过程管理原生缩放/拖动模态循环。
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_EXITSIZEMOVE => {
            // 安全：派发期间不持有宿主引用，先核对跨显示器色彩轨（覆盖同 DPI 的 SDR/HDR 跨屏拖动）
            // 再退出模态缩放收缩 512px 分桶并补发无障碍树，避免跨屏合并拖拽二次重绘。
            unsafe {
                with_host(hwnd, |host| {
                    host.refresh_window_color_track(hwnd);
                    host.set_in_size_move(hwnd, false);
                });
            }
            // 安全：默认窗口过程完成模式退出。
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_CANCELMODE => {
            // 安全：派发期间不持有宿主引用，系统取消模式时一并退出模态缩放与滚动条拖动并补发无障碍树。
            unsafe {
                with_host(hwnd, |host| host.cancel_mode(hwnd));
            }
            // 安全：默认窗口过程完成模式取消并释放捕获。
            let result = unsafe { call_def_window_proc(hwnd, message, wparam, lparam) };
            // 若当前并未持有 OS 捕获（例如触控拖动或系统已提前收回捕获），`DefWindowProcW`
            // 不会补发 `WM_CAPTURECHANGED`；必须在这里排空延迟捕获释放标志，杜绝泄漏到下一次按下。
            if unsafe { take_capture_release(hwnd) && GetCapture() == hwnd } {
                // 安全：仅当本窗口仍持有线程捕获时释放，防止跨窗延迟标志误杀另一窗口的活动捕获。
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            result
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
            // 若 Phase 2 已在 `WM_WINDOWPOSCHANGED` 呈现过同一 `(w, h, dpi)`，直接去重跳过；
            // 否则（如隐藏/WARP/零尺寸恢复或钩子改写尺寸）走常规同步呈现。
            // 安全：先让默认过程完成尺寸变化与类样式失效。
            let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            // 安全：派发期间不持有宿主引用，窗口过程可以借出一次。
            unsafe {
                with_host(hwnd, |host| host.handle_wm_size(hwnd));
            };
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
            // 安全：派发期间不持有宿主引用，窗口过程借出一次；进入上下文菜单模态循环前解除批处理抑制。
            let work = unsafe {
                let host = &mut *pointer;
                host.in_message_batch = false;
                host.begin_context_menu(hwnd, lparam)
            };
            match work {
                Ok(Some(ContextMenuWork {
                    mut presenter,
                    request,
                })) => {
                    let window = request.window();
                    let target = request.target();
                    // 安全：菜单打开期间不持有宿主引用，presenter 可以重入窗口过程。
                    let result = context_menu_presenter_call(|| presenter.show(request));
                    // 安全：菜单已关闭且没有其它引用；重新借出宿主结算这次打开。
                    let host = unsafe { &mut *pointer };
                    let mut error = host
                        .finish_context_menu(presenter, window, target, result)
                        .err();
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
                // 场景刷新或派发失败时节点事件可能已经排队窗口请求；结算一次，
                // 首个错误（派发失败）仍交给消息循环。
                Ok(None) => {}
                Err(error) => {
                    // 安全：派发已返回，重新借出宿主结算并记录错误。
                    let host = unsafe { &mut *pointer };
                    let _ = host.settle_requests();
                    let _ = host.repaint_changed_windows();
                    host.deferred_error.get_or_insert(error);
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
                    super::class::host_window_ex_style(has_menu),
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
        WM_SETCURSOR => {
            // 客户区光标由场景投影决定；非客户区（边框、标题栏）保留系统
            // 默认的缩放/移动光标。认领时必须返回 TRUE，否则默认过程会覆盖。
            let hit = (lparam.0 as usize & 0xFFFF) as u32;
            if hit != HTCLIENT {
                return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
            }
            let mut claimed = false;
            // 安全：派发期间不持有宿主引用，窗口过程借出一次。
            unsafe {
                with_host(hwnd, |host| claimed = host.set_cursor_for_hwnd(hwnd));
            }
            if claimed {
                LRESULT(1)
            } else {
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
        WM_DISPLAYCHANGE => {
            // 系统切换 HDR / WCG-SDR / SDR 白点亮度或显示器拓扑变化时，刷新双轨色彩空间配置并重绘。
            // 安全：派发期间不持有宿主引用，窗口过程借出一次。
            unsafe {
                with_host(hwnd, |host| {
                    host.refresh_all_window_color_tracks();
                });
            }
            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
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
            // 系统建议矩形为准。若上面的 `SetWindowPos` 已在 `WM_WINDOWPOSCHANGED` 完成
            // 新 `(w, h, dpi)` 呈现则直接去重；否则（物理尺寸未变仅 DPI 变更）按新 scale 重绘。
            // 安全：派发期间不持有宿主引用，窗口过程可以借出一次。
            unsafe {
                with_host(hwnd, |host| {
                    host.refresh_window_color_track(hwnd);
                    host.refresh_dpi_and_caret_settings_for_hwnd(hwnd);
                    host.handle_wm_size(hwnd);
                });
            };
            LRESULT(0)
        }
        WM_SYSKEYDOWN | WM_SYSKEYUP => {
            // 无原生菜单时 Alt 与可打印 Alt 组合属于窗口内助记符；认领的
            // 消息跳过默认过程，避免 Alt 单击/组合进入系统菜单模式。
            let mut claimed = false;
            // 安全：派发期间不持有宿主引用，先只读判定归属。
            unsafe {
                with_host(hwnd, |host| {
                    claimed = host.claims_system_key(hwnd, message, wparam);
                });
            }
            if !claimed {
                // 安全：默认窗口过程处理未认领的系统键（Alt+F4、系统菜单等）。
                unsafe {
                    let _ = DefWindowProcW(hwnd, message, wparam, lparam);
                }
            }
            // 安全：默认过程已返回；窗口过程借出宿主处理这条消息。
            unsafe {
                with_host(hwnd, |host| {
                    host.handle_message(hwnd, message, wparam, lparam);
                });
            }
            if unsafe { take_capture_release(hwnd) && GetCapture() == hwnd } {
                // 安全：仅当本窗口仍持有线程捕获时释放，防止跨窗延迟标志误杀另一窗口的活动捕获。
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_POINTERDOWN
        | WM_POINTERUPDATE
        | WM_POINTERUP
        | WM_POINTERENTER
        | WM_POINTERLEAVE
        | WM_POINTERCAPTURECHANGED
        | WM_POINTERWHEEL
        | WM_POINTERHWHEEL => {
            // 客户区统一指针消息由宿主完整消费并返回 0（不转发 `DefWindowProcW`）：
            // 在 `EnableMouseInPointer(true)` 下跳过默认过程可防止系统把指针消息升格为传统
            // `WM_LBUTTON*` / `WM_MOUSEMOVE` / `WM_MOUSEWHEEL` 造成重复派发与批处理合并失灵，
            // 同时保证 `GetPointerInfo` 在当前指针帧有效期内读取；非客户区 `WM_NCPOINTER*`
            // 与激活仲裁 `WM_POINTERACTIVATE` 仍落入默认分支由系统处理。
            // 安全：派发期间不持有宿主引用，窗口过程借出一次。
            unsafe {
                with_host(hwnd, |host| {
                    host.handle_message(hwnd, message, wparam, lparam)
                })
            };
            // 捕获释放在借出结束后进行；`ReleaseCapture` 同步送出 `WM_CAPTURECHANGED`。
            if unsafe { take_capture_release(hwnd) && GetCapture() == hwnd } {
                // 安全：仅当本窗口仍持有线程捕获时释放，防止跨窗延迟标志误杀另一窗口的活动捕获。
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        _ => {
            // 安全：默认窗口过程。
            let result = unsafe { call_def_window_proc(hwnd, message, wparam, lparam) };
            // 安全：默认过程已返回；窗口过程借出宿主处理这条消息。
            unsafe {
                with_host(hwnd, |host| {
                    host.handle_message(hwnd, message, wparam, lparam)
                })
            };
            // 捕获释放在借出结束后进行；`ReleaseCapture` 同步送出
            // `WM_CAPTURECHANGED`，嵌套的 `with_host` 不能与外层引用重叠。
            if unsafe { take_capture_release(hwnd) && GetCapture() == hwnd } {
                // 安全：仅当本窗口仍持有线程捕获时释放，防止跨窗延迟标志误杀另一窗口的活动捕获。
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            result
        }
    }
}

#[cfg(not(test))]
#[inline]
fn record_def_wndproc_message(_message: u32) {}

#[cfg(test)]
thread_local! {
    /// 测试期记录转发到 `DefWindowProcW` 的消息编号，供回归测试直接验证客户区 `WM_POINTER*`
    /// 未落入默认窗口过程，而 `WM_POINTERACTIVATE` / `WM_NCPOINTER*` 仍交由系统处理。
    static DEF_WNDPROC_MESSAGES: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
#[inline]
fn record_def_wndproc_message(message: u32) {
    DEF_WNDPROC_MESSAGES.with(|log| log.borrow_mut().push(message));
}

#[cfg(test)]
pub(crate) fn take_def_wndproc_messages() -> Vec<u32> {
    DEF_WNDPROC_MESSAGES.with(|log| std::mem::take(&mut *log.borrow_mut()))
}
