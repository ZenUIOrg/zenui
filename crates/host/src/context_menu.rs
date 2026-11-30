//! 窗口级上下文菜单的展示 seam。

use zenui_runtime::{MenuSpec, WindowCtx};

use crate::{HostWindowId, ProviderError};

/// 一次上下文菜单打开请求。
pub struct ContextMenuRequest {
    window: WindowCtx,
    anchor: HostWindowId,
    point: (i32, i32),
    menu: MenuSpec,
}

impl ContextMenuRequest {
    /// 组装一次窗口级菜单请求。
    pub fn new(window: WindowCtx, anchor: HostWindowId, point: (i32, i32), menu: MenuSpec) -> Self {
        Self {
            window,
            anchor,
            point,
            menu,
        }
    }

    /// 打开菜单的 activation。
    pub const fn window(&self) -> WindowCtx {
        self.window
    }

    /// 菜单 owner 窗口的中立身份；fake presenter 不需要使用它。
    pub const fn anchor(&self) -> HostWindowId {
        self.anchor
    }

    /// 屏幕物理像素坐标；键盘打开时是客户区中心。
    pub const fn point(&self) -> (i32, i32) {
        self.point
    }

    /// 本次要展示的声明。
    pub const fn menu(&self) -> &MenuSpec {
        &self.menu
    }
}

/// 展示上下文菜单并从原生选择中返回一个稳定命令 id。
///
/// 返回 `None` 表示用户取消。实现不得在调用期间访问宿主；本 trait 在宿主
/// 借用之外运行，正是为了允许菜单自己的模态循环重入窗口过程。失败以
/// [`ProviderError`] 上报，由具体宿主映射到自己的错误类型。
pub trait ContextMenuPresenter {
    /// 打开菜单；错误交给宿主的消息循环。
    fn show(&mut self, request: ContextMenuRequest) -> Result<Option<&'static str>, ProviderError>;
}
