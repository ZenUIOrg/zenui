//! 窗口级与节点级上下文菜单的展示 seam。

use zenui_runtime::{MenuSpec, NodeId, WindowCtx};

use crate::{HostWindowId, ProviderError};

/// 一次上下文菜单打开请求。
///
/// 窗口级回退菜单来自 `WindowCatalog::context_menu`；节点菜单由元素的
/// `on:contextmenu` 处理器动态构建，并携带选择命令的目标节点。
pub struct ContextMenuRequest {
    window: WindowCtx,
    anchor: HostWindowId,
    point: (i32, i32),
    target: Option<NodeId>,
    menu: MenuSpec,
}

impl ContextMenuRequest {
    /// 组装一次窗口级菜单请求；没有目标节点。
    pub fn new(window: WindowCtx, anchor: HostWindowId, point: (i32, i32), menu: MenuSpec) -> Self {
        Self {
            window,
            anchor,
            point,
            target: None,
            menu,
        }
    }

    /// 组装一次节点菜单请求，并携带选择命令的目标节点。
    ///
    /// `target` 是处理器交给 `WindowCtx::show_context_menu` 的节点；宿主以
    /// `CommandSource::ContextMenu` 派发选中命令时把它作为命令目标。窗口级
    /// 回退菜单没有目标，使用 [`ContextMenuRequest::new`]。
    pub fn for_node(
        window: WindowCtx,
        anchor: HostWindowId,
        point: (i32, i32),
        menu: MenuSpec,
        target: NodeId,
    ) -> Self {
        Self {
            window,
            anchor,
            point,
            target: Some(target),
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

    /// 屏幕物理像素坐标；键盘打开时是宿主选择的锚点（窗口级回退为客户区中心）。
    pub const fn point(&self) -> (i32, i32) {
        self.point
    }

    /// 节点菜单的作用节点；窗口级回退菜单返回 `None`。
    pub const fn target(&self) -> Option<NodeId> {
        self.target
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
    ///
    /// 节点菜单的请求携带 [`ContextMenuRequest::target`]；选择命令由宿主以
    /// 该节点为目标派发一次，presenter 只返回命令 id。
    fn show(&mut self, request: ContextMenuRequest) -> Result<Option<&'static str>, ProviderError>;
}
