//! 原生菜单栏、托盘与上下文菜单的宿主集成。
//!
//! 负责窗口菜单命令 id 的路由、托盘 HWND 与 presenter 生命周期，以及
//! 上下文菜单的模态展示与命令派发。原生句柄构建在同目录的 `menus`、
//! `tray` 与 `context_menu`；命令最终回到运行时命令路径，宿主不保留
//! 第二份状态。

use super::*;

use crate::host_id::to_anchor;

use self::menus::{MenuError, NativeAccelerator, NativeMenu};
use self::tray::NativeTrayPresenter;

pub(crate) mod context_menu;
pub mod menus;
pub(crate) mod tray;

/// `NIN_KEYSELECT`；windows crate 只生成了相邻的 `NIN_SELECT`。
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;

/// 一个窗口的原生菜单栏与同一代快捷键表。
///
/// 两者共享命令 id 映射与 activation 生命周期：窗口关闭时一起释放，重新打开
/// 必须从新的目录声明重建。
pub(super) struct WindowMenu {
    menu: NativeMenu,
    accelerator: Option<NativeAccelerator>,
}

impl WindowMenu {
    pub(super) fn build(menu: NativeMenu) -> Result<Self, MenuError> {
        let accelerator = NativeAccelerator::build(&menu)?;
        Ok(Self { menu, accelerator })
    }

    pub(super) fn command(&self, id: u16) -> Option<&MenuCommand> {
        self.menu.command(id)
    }

    pub(super) fn accelerator(&self) -> Option<&NativeAccelerator> {
        self.accelerator.as_ref()
    }
}

impl Host {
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
    pub(super) fn install_tray(&mut self) -> Result<(), HostError> {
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
    pub(super) fn remove_tray_icon(&mut self) {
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
    pub(super) fn sync_tray(&mut self) -> Result<(), HostError> {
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
    pub(super) fn re_add_tray(&mut self) -> Result<(), HostError> {
        let Some(tray) = self.tray.as_mut() else {
            return Ok(());
        };
        tray.added = false;
        self.present_tray_add()
    }

    pub(super) fn is_tray_window(&self, hwnd: HWND) -> bool {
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

    /// 从窗口过程借出一次上下文菜单工作；presenter 与请求在菜单期间离开宿主。
    pub(super) fn begin_context_menu(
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
    pub(super) fn finish_context_menu(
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
    pub(super) fn dispatch_menu_command(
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
    pub(super) fn menu_command(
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
    pub(super) fn apply_menu_state(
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
    pub(super) fn menu_loop_entered(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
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
}

/// 从目录声明构建窗口菜单；空声明不创建原生菜单栏，也不占非客户区。
pub(super) fn build_window_menu(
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
pub(super) fn complete_window_menu(
    menu: Option<NativeMenu>,
) -> Result<Option<WindowMenu>, HostError> {
    menu.map(WindowMenu::build)
        .transpose()
        .map_err(HostError::Accelerator)
}

/// 应用托盘：自己的顶层 HWND、共享图标与声明。
///
/// 顶层 popup 让 Explorer 的 `TaskbarCreated` 广播与托盘回调都能到达；它从不
/// 显示，只承载通知区域句柄。`added` 记录 presenter 侧是否仍有图标，保证
/// 移除幂等。
pub(super) struct TrayHost {
    pub(super) window: TrayMessageWindow,
    spec: TraySpec,
    icon: HICON,
    pub(super) added: bool,
}

/// 托盘消息窗口；宿主在析构前先移除图标，再销毁这个 HWND。
pub(super) struct TrayMessageWindow {
    pub(super) hwnd: HWND,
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
pub(super) fn context_menu_presenter_call<T>(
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
pub(super) unsafe fn handle_tray_callback(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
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
