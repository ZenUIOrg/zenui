//! 托盘图标的宿主 seam。

use zenui_runtime::MenuSpec;

use crate::{HostWindowId, ProviderError, TrayIcon};

/// 添加图标时宿主提供的锚点、共享图标与回调消息。
pub struct TrayIconRequest {
    anchor: HostWindowId,
    icon: TrayIcon,
    callback_message: u32,
}

impl TrayIconRequest {
    /// 组装一次图标添加请求。
    pub fn new(anchor: HostWindowId, icon: TrayIcon, callback_message: u32) -> Self {
        Self {
            anchor,
            icon,
            callback_message,
        }
    }

    /// 接收托盘回调的宿主窗口。
    pub const fn anchor(&self) -> HostWindowId {
        self.anchor
    }

    /// 共享图标负载；presenter 不得销毁平台图标。
    pub const fn icon(&self) -> &TrayIcon {
        &self.icon
    }

    /// 与 worker 唤醒不同的托盘回调消息。
    pub const fn callback_message(&self) -> u32 {
        self.callback_message
    }
}

/// tooltip 更新请求。
pub struct TrayTooltipRequest<'a> {
    anchor: HostWindowId,
    tooltip: &'a str,
}

impl<'a> TrayTooltipRequest<'a> {
    /// 组装一次 tooltip 更新请求。
    pub const fn new(anchor: HostWindowId, tooltip: &'a str) -> Self {
        Self { anchor, tooltip }
    }

    /// 接收托盘回调的宿主窗口。
    pub const fn anchor(&self) -> HostWindowId {
        self.anchor
    }

    /// 已通过声明校验的 tooltip。
    pub const fn tooltip(&self) -> &'a str {
        self.tooltip
    }
}

/// 右键菜单请求。
pub struct TrayMenuRequest<'a> {
    anchor: HostWindowId,
    point: (i32, i32),
    menu: &'a MenuSpec,
}

impl<'a> TrayMenuRequest<'a> {
    /// 组装一次托盘右键菜单请求。
    pub const fn new(anchor: HostWindowId, point: (i32, i32), menu: &'a MenuSpec) -> Self {
        Self {
            anchor,
            point,
            menu,
        }
    }

    /// 菜单 owner 托盘窗口。
    pub const fn anchor(&self) -> HostWindowId {
        self.anchor
    }

    /// 打开菜单的屏幕物理坐标。
    pub const fn point(&self) -> (i32, i32) {
        self.point
    }

    /// 本次展示的声明。
    pub const fn menu(&self) -> &'a MenuSpec {
        self.menu
    }
}

/// 原生通知区域的展示 seam。
///
/// `show_menu` 在自己的模态循环里运行；返回的 id 必须是请求菜单声明过的稳定
/// 命令，返回 `None` 表示用户取消。宿主在展示期间不持有 presenter 槽，实现
/// 不得依赖宿主再次进入；panic 由宿主 contain 为宿主错误。失败以
/// [`ProviderError`] 上报，由具体宿主映射到自己的错误类型。
pub trait TrayPresenter {
    /// 添加图标并设置回调版本。
    fn add(&mut self, request: TrayIconRequest) -> Result<(), ProviderError>;

    /// 更新 tooltip。
    fn update(&mut self, request: TrayTooltipRequest<'_>) -> Result<(), ProviderError>;

    /// 移除图标；重复移除必须安全。
    fn remove(&mut self, anchor: HostWindowId) -> Result<(), ProviderError>;

    /// 展示右键菜单并返回选中的稳定命令 id。
    fn show_menu(
        &mut self,
        request: TrayMenuRequest<'_>,
    ) -> Result<Option<&'static str>, ProviderError>;
}
