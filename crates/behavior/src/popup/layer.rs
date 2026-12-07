//! `bind_layer` 与持久层绑定：让任意元素加入共享弹层栈。
//!
//! 非内建 popup 形态（例如围绕指针的环形菜单、自定义浮动工具栏）经
//! [`PopupStack::bind_layer`](super::PopupStack::bind_layer) 进入同一条
//! Escape、外点、窗口失焦、阻塞与模态屏障链路；toast 区域等需要在模态层
//! 之上保持可交互的元素经
//! [`PopupStack::bind_persistent_layer`](super::PopupStack::bind_persistent_layer)
//! 登记为持久层。

use super::config::{
    DismissPolicy, FocusRestore, LayerOrder, PopupConfig, PopupId, PopupOwnership,
};

/// 让任意元素加入弹层栈的配置。
///
/// 默认非模态、不因焦点离开关闭、不因窗口失焦关闭、允许用户关闭。解除绑定
/// 时把返回的 [`LayerBinding`] 交回
/// [`PopupStack::unbind_layer`](super::PopupStack::unbind_layer)。
#[derive(Clone, Debug, PartialEq)]
pub struct LayerOptions<T> {
    target: T,
    parent: Option<PopupId>,
    ownership: PopupOwnership,
    modal: bool,
    blocking: Option<bool>,
    dismissible: bool,
    close_on_blur: bool,
    escape_policy: DismissPolicy,
    outside_press_policy: DismissPolicy,
    back_policy: DismissPolicy,
    swipe_policy: DismissPolicy,
}

impl<T> LayerOptions<T> {
    /// 以命令目标创建层配置。
    pub fn new(target: T) -> Self {
        Self {
            target,
            parent: None,
            ownership: PopupOwnership::Uncontrolled,
            modal: false,
            blocking: None,
            dismissible: true,
            close_on_blur: false,
            escape_policy: DismissPolicy::Allow,
            outside_press_policy: DismissPolicy::Allow,
            back_policy: DismissPolicy::Allow,
            swipe_policy: DismissPolicy::Allow,
        }
    }

    /// 设置父层；父层必须已经打开，父层关闭时先关闭该层。
    #[must_use]
    pub fn with_parent(mut self, parent: PopupId) -> Self {
        self.parent = Some(parent);
        self
    }

    /// 设置打开状态归属；默认非受控，关闭意图直接弹出层并产出 `Closed`。
    #[must_use]
    pub fn with_ownership(mut self, ownership: PopupOwnership) -> Self {
        self.ownership = ownership;
        self
    }

    /// 设置是否模态；模态层阻挡外点穿透并在未显式覆盖时暂停下层快捷键。
    #[must_use]
    pub fn with_modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// 显式设置是否暂停更低层序的快捷键；未调用时跟随 `modal`。
    #[must_use]
    pub fn with_blocking(mut self, blocking: bool) -> Self {
        self.blocking = Some(blocking);
        self
    }

    /// 设置用户关闭总门（`dismissible`）。
    #[must_use]
    pub fn with_dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    /// 设置窗口失焦时是否请求关闭该层；默认 `false`。
    #[must_use]
    pub fn with_close_on_blur(mut self, close_on_blur: bool) -> Self {
        self.close_on_blur = close_on_blur;
        self
    }

    /// 设置 Escape 关闭策略。
    #[must_use]
    pub fn with_escape_policy(mut self, policy: DismissPolicy) -> Self {
        self.escape_policy = policy;
        self
    }

    /// 设置外点关闭策略。
    #[must_use]
    pub fn with_outside_press_policy(mut self, policy: DismissPolicy) -> Self {
        self.outside_press_policy = policy;
        self
    }

    /// 设置系统返回关闭策略。
    #[must_use]
    pub fn with_back_policy(mut self, policy: DismissPolicy) -> Self {
        self.back_policy = policy;
        self
    }

    /// 设置滑动关闭策略。
    #[must_use]
    pub fn with_swipe_policy(mut self, policy: DismissPolicy) -> Self {
        self.swipe_policy = policy;
        self
    }

    pub(crate) fn into_popup_config(self) -> PopupConfig<T> {
        let mut config = PopupConfig::new(self.target)
            .with_ownership(self.ownership)
            .with_modal(self.modal)
            .with_dismissible(self.dismissible)
            .with_focus_restore(FocusRestore::None)
            .with_focus_loss_dismiss(false)
            .with_window_blur_dismiss(self.close_on_blur)
            .with_anchor_hidden_dismiss(false)
            .with_trigger_unmount_close(false)
            .with_escape_policy(self.escape_policy)
            .with_outside_press_policy(self.outside_press_policy)
            .with_back_policy(self.back_policy)
            .with_swipe_policy(self.swipe_policy);
        if let Some(parent) = self.parent {
            config = config.with_parent(parent);
        }
        if let Some(blocking) = self.blocking {
            config = config.with_blocking(blocking);
        }
        config
    }
}

/// [`PopupStack::bind_layer`](super::PopupStack::bind_layer) 返回的绑定令牌。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct LayerBinding {
    id: PopupId,
    order: LayerOrder,
}

impl LayerBinding {
    pub(crate) const fn new(id: PopupId, order: LayerOrder) -> Self {
        Self { id, order }
    }

    /// 层在弹层栈里的稳定标识。
    pub const fn id(self) -> PopupId {
        self.id
    }

    /// 层打开时分得的栈顺序位置。
    pub const fn order(self) -> LayerOrder {
        self.order
    }
}

/// [`PopupStack::bind_persistent_layer`](super::PopupStack::bind_persistent_layer)
/// 返回的持久层绑定令牌。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PersistentLayerBinding {
    id: PopupId,
}

impl PersistentLayerBinding {
    pub(crate) const fn new(id: PopupId) -> Self {
        Self { id }
    }

    /// 持久层在弹层栈里的稳定标识。
    pub const fn id(self) -> PopupId {
        self.id
    }

    /// 持久层永远位于所有普通层与模态层之上。
    pub const fn order(self) -> LayerOrder {
        LayerOrder::Persistent
    }
}
