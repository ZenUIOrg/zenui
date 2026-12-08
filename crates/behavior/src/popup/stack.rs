//! overlay 栈：注册、阶段转换、dismiss 顺序与命令输出。

use crate::kernel::{ChangeReason, Command};

use super::config::{
    DismissPolicy, DismissRefusal, FocusRestore, LayerOrder, PopupConfig, PopupId, PopupOwnership,
};
use super::event::{
    PopupChange, PopupEvent, close_is_lifecycle, close_priority, close_restores_focus,
};
use super::layer::{LayerBinding, LayerOptions, PersistentLayerBinding};

/// 一个 popup 项的打开阶段。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PopupPhase {
    /// 未打开；不参与层叠、外点、Escape 与焦点判定。
    Closed,
    /// 已打开并处于进入动画；逻辑上已打开，可被 dismiss。
    Opening,
    /// 完全打开。
    Open,
    /// 已关闭并处于退出动画；逻辑上已关闭，不再接收 dismiss。
    Closing,
}

impl PopupPhase {
    /// 项逻辑上是否打开：`Opening` 与 `Open` 为真。
    ///
    /// 适配器用它决定 overlay 的 `open` 属性、指针命中与可交互性。
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Opening | Self::Open)
    }

    /// 是否完全关闭。
    pub const fn is_closed(self) -> bool {
        matches!(self, Self::Closed)
    }

    /// 是否处于进入或退出动画。
    pub const fn is_animating(self) -> bool {
        matches!(self, Self::Opening | Self::Closing)
    }
}

/// 一次事件派发的结果。
#[derive(Clone, Debug, PartialEq)]
pub struct PopupUpdate<T> {
    commands: Vec<Command<T>>,
    changes: Vec<PopupChange>,
}

impl<T> PopupUpdate<T> {
    /// 适配器要执行的命令，按产生顺序。
    ///
    /// 关闭级联时子项命令先于父项；一次打开或关闭最多产生一条对应的
    /// `Open`/`Close` 命令。焦点命令位于 `Open` 之后、`Close` 之后。
    pub fn commands(&self) -> &[Command<T>] {
        &self.commands
    }

    /// 状态变化回调，按发生顺序。
    pub fn changes(&self) -> &[PopupChange] {
        &self.changes
    }

    /// 取走命令。
    pub fn into_commands(self) -> Vec<Command<T>> {
        self.commands
    }

    /// 拆出命令与变化。
    pub fn into_parts(self) -> (Vec<Command<T>>, Vec<PopupChange>) {
        (self.commands, self.changes)
    }

    /// 本次派发是否没有命令也没有变化。
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty() && self.changes.is_empty()
    }
}

/// popup 注册或标识空间失败。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopupError {
    /// 标识空间耗尽；不回绕到已经使用过的标识。
    Exhausted,
    /// 配置的父项没有注册；子项必须先注册父项。
    UnknownParent(PopupId),
    /// `bind_layer` 指定的父层尚未打开。
    ParentClosed(PopupId),
}

impl std::fmt::Display for PopupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exhausted => f.write_str("the popup id space is exhausted"),
            Self::UnknownParent(id) => write!(f, "popup parent {} is not registered", id.value()),
            Self::ParentClosed(id) => write!(f, "popup parent {} is not open", id.value()),
        }
    }
}

impl std::error::Error for PopupError {}

#[derive(Clone, Debug, PartialEq)]
struct Entry<T> {
    id: PopupId,
    config: PopupConfig<T>,
    phase: PopupPhase,
    trigger: Option<T>,
    pending_open: bool,
    /// 受控打开提案的原因；父级同步最终值时沿用它。
    ///
    /// 父级回写不是一次新的变化，因此同步提交时的原因仍然是提出这次
    /// 打开的那次输入；没有提案时才是父级自己的写入。
    pending_open_reason: Option<ChangeReason>,
    /// 受控关闭提案的原因；父级同步最终值时沿用它。
    pending_close_reason: Option<ChangeReason>,
    /// 最新交付的锚点可见性；`None` 表示还没有事实。
    ///
    /// `Some(false)` 阻止新的打开意图，直到取得可见事实与新的显式意图。
    anchor_visible: Option<bool>,
    /// 生命周期强制关闭后“旧打开期望已失效”。
    ///
    /// 受控父级保持旧 `true`、等值写入或同值 Memo 重算都不解除；只有交付过
    /// 的 `false` 之后观察到 `true`，或新的显式打开意图可以重开。这是模型
    /// 内的唯一失效记忆，适配器不再各自维护第二份。
    invalidated: bool,
    /// 失效之后已经交付过 `false`；下一次 `SyncOpen(true)` 是新意图。
    observed_false: bool,
    /// 失效之后收到过显式打开意图；父级同步的最终值据此被接受。
    reopen_intent: bool,
    /// 本次打开分得的单调层序；未打开或持久层为 `None`。
    open_order: Option<u64>,
}

/// 一个组件拥有的 overlay 栈。
///
/// 注册给出稳定 [`PopupId`]；打开顺序就是栈顺序，最上层是最新打开且仍
/// 逻辑打开的项。父项关系决定级联关闭：父项关闭时先关闭仍在打开的子项。
/// 模型不持有全局状态，每个组件、每次挂载各有一个栈。
///
/// # 示例
///
/// ```rust,ignore
/// let mut stack = PopupStack::new();
/// let panel = stack.register(
///     PopupConfig::new(panel_ref)
///         .with_trigger(trigger_ref)
///         .with_focus_restore(FocusRestore::Trigger),
/// )?;
/// let update = stack.apply(PopupEvent::RequestOpen {
///     id: panel,
///     reason: ChangeReason::TriggerPress,
/// });
/// for command in update.commands() {
///     // 适配器把 Open/Close 落到 overlay 的 open 信号，把 Focus 交给元素引用。
/// }
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct PopupStack<T> {
    entries: Vec<Entry<T>>,
    /// 逻辑打开的非持久项，自底向上；只含 `Opening` 与 `Open`。
    order: Vec<PopupId>,
    next_id: u64,
    next_order: u64,
}

impl<T: Clone> PopupStack<T> {
    /// 创建空栈。
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            order: Vec::new(),
            next_id: 1,
            next_order: 1,
        }
    }

    /// 注册一个 popup，返回稳定标识。
    ///
    /// 父项必须已经注册；父项可以处于关闭状态，但子项只在父项打开时才能
    /// 打开。注册本身不产生命令。
    ///
    /// # Errors
    ///
    /// 父项未知返回 [`PopupError::UnknownParent`]；标识空间耗尽返回
    /// [`PopupError::Exhausted`]。
    pub fn register(&mut self, config: PopupConfig<T>) -> Result<PopupId, PopupError> {
        if let Some(parent) = config.parent
            && self.index_of(parent).is_none()
        {
            return Err(PopupError::UnknownParent(parent));
        }
        let value = self.next_id;
        self.next_id = value.checked_add(1).ok_or(PopupError::Exhausted)?;
        let id = PopupId::new(value);
        let trigger = config.trigger.clone();
        self.entries.push(Entry {
            id,
            config,
            phase: PopupPhase::Closed,
            trigger,
            pending_open: false,
            pending_open_reason: None,
            pending_close_reason: None,
            anchor_visible: None,
            invalidated: false,
            observed_false: false,
            reopen_intent: false,
            open_order: None,
        });
        Ok(id)
    }

    /// 让任意元素作为一层立即加入共享弹层栈。
    ///
    /// 返回的 [`LayerBinding`] 携带该层的稳定标识与层序；元素离开时调用
    /// [`unbind_layer`](Self::unbind_layer) 将其移除。
    ///
    /// # Errors
    ///
    /// 父层未注册返回 [`PopupError::UnknownParent`]；父层未打开返回
    /// [`PopupError::ParentClosed`]；标识空间耗尽返回 [`PopupError::Exhausted`]。
    pub fn bind_layer(&mut self, options: LayerOptions<T>) -> Result<LayerBinding, PopupError> {
        let config = options.into_popup_config();
        if let Some(parent) = config.parent {
            if self.index_of(parent).is_none() {
                return Err(PopupError::UnknownParent(parent));
            }
            if !self.is_open(parent) {
                return Err(PopupError::ParentClosed(parent));
            }
        }
        let id = self.register(config)?;
        let order = self.allocate_order();
        if let Some(index) = self.index_of(id) {
            self.entries[index].phase = PopupPhase::Open;
            self.entries[index].open_order = Some(order);
        }
        self.order.push(id);
        Ok(LayerBinding::new(id, LayerOrder::Layer(order)))
    }

    /// 解除经 [`bind_layer`](Self::bind_layer) 绑定的层；重复调用幂等返回 `false`。
    pub fn unbind_layer(&mut self, binding: LayerBinding) -> bool {
        self.unregister(binding.id())
    }

    /// 登记一个持久层（如 toast 区域），立即生效直到解除绑定。
    ///
    /// 持久层不进入可关闭的层叠顺序，始终位于所有模态与阻塞层之上；其中的
    /// 外点按压不会关闭任何层。
    ///
    /// # Errors
    ///
    /// 标识空间耗尽返回 [`PopupError::Exhausted`]。
    pub fn bind_persistent_layer(
        &mut self,
        target: T,
    ) -> Result<PersistentLayerBinding, PopupError> {
        let id = self.register(PopupConfig::new(target).with_persistent(true))?;
        if let Some(index) = self.index_of(id) {
            self.entries[index].phase = PopupPhase::Open;
        }
        Ok(PersistentLayerBinding::new(id))
    }

    /// 解除经 [`bind_persistent_layer`](Self::bind_persistent_layer) 绑定的持久层；
    /// 重复调用幂等返回 `false`。
    pub fn unbind_persistent_layer(&mut self, binding: PersistentLayerBinding) -> bool {
        self.unregister(binding.id())
    }

    /// 注销一个 popup。
    ///
    /// 注销是卸载路径：不产生 `Close` 命令，直接移除项并从栈顺序中删除。
    /// 它的子项保留并把父项清空，之后按根项处理。返回 `false` 表示标识
    /// 未知或已经注销；旧标识之后一直是 stale。
    pub fn unregister(&mut self, id: PopupId) -> bool {
        let Some(index) = self.index_of(id) else {
            return false;
        };
        self.entries.remove(index);
        self.order.retain(|open| *open != id);
        for entry in &mut self.entries {
            if entry.config.parent == Some(id) {
                entry.config.parent = None;
            }
        }
        true
    }

    /// 一个 popup 的阶段；未注册或已注销返回 `None`。
    pub fn state(&self, id: PopupId) -> Option<PopupPhase> {
        self.entry(id).map(|entry| entry.phase)
    }

    /// 是否已注册。
    pub fn is_registered(&self, id: PopupId) -> bool {
        self.index_of(id).is_some()
    }

    /// 项是否逻辑打开；未注册或已注销返回 `false`。
    pub fn is_open(&self, id: PopupId) -> bool {
        self.state(id).is_some_and(PopupPhase::is_open)
    }

    /// 逻辑打开的项，自底向上。迭代器返回的是副本，可以边遍历边派发事件。
    pub fn open_ids(&self) -> impl Iterator<Item = PopupId> + '_ {
        self.order.iter().copied()
    }

    /// 最上层逻辑打开的项。
    pub fn topmost(&self) -> Option<PopupId> {
        self.order.last().copied()
    }

    /// 最上层打开的模态项；用于把外点与 Escape 语义对齐 B07 的顶层作用域。
    pub fn topmost_modal(&self) -> Option<PopupId> {
        self.order
            .iter()
            .rev()
            .copied()
            .find(|id| self.entry(*id).is_some_and(|entry| entry.config.modal))
    }

    /// 是否存在打开的模态项。
    pub fn has_modal(&self) -> bool {
        self.topmost_modal().is_some()
    }

    /// 最上层打开的阻塞层；阻塞层暂停层序低于它的快捷键。
    pub fn topmost_blocking(&self) -> Option<PopupId> {
        self.order.iter().rev().copied().find(|id| {
            self.entry(*id)
                .is_some_and(|entry| entry.config.is_blocking())
        })
    }

    /// 最上层阻塞层的层序；没有阻塞层打开时返回 `None`。
    pub fn topmost_blocking_order(&self) -> Option<LayerOrder> {
        self.topmost_blocking().and_then(|id| self.layer_order(id))
    }

    /// 给定项当前的层序位置；已关闭或未注册返回 `None`。
    ///
    /// 持久层返回 [`LayerOrder::Persistent`]；打开的普通层返回单调递增的
    /// [`LayerOrder::Layer`]。
    pub fn layer_order(&self, id: PopupId) -> Option<LayerOrder> {
        let entry = self.entry(id)?;
        if !entry.phase.is_open() {
            return None;
        }
        if entry.config.persistent {
            return Some(LayerOrder::Persistent);
        }
        entry.open_order.map(LayerOrder::Layer)
    }

    /// 处于 `order` 位置的快捷键在当前阻塞状态下是否允许运行。
    ///
    /// 阻塞层自身、它之上打开的层以及持久层都允许运行；页面根层与阻塞层之下的
    /// 层被暂停。
    pub fn is_layer_allowed(&self, order: LayerOrder) -> bool {
        self.topmost_blocking_order()
            .is_none_or(|blocking| order >= blocking)
    }

    /// 是否有打开的层在 `order` 之后压入栈。
    pub fn opened_since(&self, order: LayerOrder) -> bool {
        self.order
            .iter()
            .copied()
            .filter_map(|id| self.layer_order(id))
            .any(|layer| layer > order)
    }

    /// `order` 之上是否存在会接管 Escape 的最上层打开项。
    ///
    /// 快捷键注册表用它让 Escape 优先交由更高层处理；若最上层项对 Escape 采取
    /// 静默拒绝（不消费 Escape），则返回 `false` 让下层快捷键继续生效。
    pub fn topmost_takes_escape_above(&self, order: LayerOrder) -> bool {
        let Some(top) = self.topmost() else {
            return false;
        };
        let Some(top_order) = self.layer_order(top) else {
            return false;
        };
        if top_order <= order {
            return false;
        }
        let Some(top_index) = self.index_of(top) else {
            return false;
        };
        self.decide_dismissal(top_index, ChangeReason::EscapeKey) != Some(DismissRefusal::Silent)
    }

    /// 项是否是当前生效的持久层。
    pub fn is_persistent(&self, id: PopupId) -> bool {
        self.entry(id)
            .is_some_and(|entry| entry.config.persistent && entry.phase.is_open())
    }

    /// 项本身或它的任一祖先是否是当前生效的持久层。
    pub fn is_in_persistent_layer(&self, id: PopupId) -> bool {
        let mut current = Some(id);
        while let Some(cursor) = current {
            if self.is_persistent(cursor) {
                return true;
            }
            current = self.parent(cursor);
        }
        false
    }

    /// 当前生效的持久层标识，按注册顺序。
    pub fn persistent_ids(&self) -> impl Iterator<Item = PopupId> + '_ {
        self.entries
            .iter()
            .filter(|entry| entry.config.persistent && entry.phase.is_open())
            .map(|entry| entry.id)
    }

    /// `ancestor` 是否是 `id` 本身或 `id` 的祖先。
    ///
    /// 适配器用它把已提交场景的命中或焦点目标映射到最内层打开项之后判断
    /// 归属；未知标识或断开的父链返回 `false`。
    pub fn contains(&self, ancestor: PopupId, id: PopupId) -> bool {
        if self.index_of(id).is_none() {
            return false;
        }
        let mut current = Some(id);
        while let Some(cursor) = current {
            if cursor == ancestor {
                return true;
            }
            current = self.parent(cursor);
        }
        false
    }

    /// 父项；未注册或根项返回 `None`。
    pub fn parent(&self, id: PopupId) -> Option<PopupId> {
        self.entry(id).and_then(|entry| entry.config.parent)
    }

    /// 注册配置。
    pub fn config(&self, id: PopupId) -> Option<&PopupConfig<T>> {
        self.entry(id).map(|entry| &entry.config)
    }

    /// 当前保存的 trigger 身份。
    ///
    /// `TriggerUnmounted` 之后返回 `None`，即使注册配置里曾声明 trigger；
    /// 适配器据此避免把焦点恢复交给失效目标。
    pub fn trigger(&self, id: PopupId) -> Option<&T> {
        self.entry(id).and_then(|entry| entry.trigger.as_ref())
    }

    /// 已注册项数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否没有注册项。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 派发一个事件并返回命令与变化。
    ///
    /// stale 标识、非法阶段转换与没有适用项的全局事件都返回空结果。
    pub fn apply(&mut self, event: PopupEvent) -> PopupUpdate<T> {
        let mut update = UpdateBuilder::new();
        match event {
            PopupEvent::RequestOpen { id, reason } => {
                if let Some(index) = self.index_of(id) {
                    self.request_intent_at(index, reason, &mut update);
                }
            }
            PopupEvent::RequestClose { id, reason } => {
                if let Some(index) = self.index_of(id)
                    && !self.entries[index].config.persistent
                {
                    self.dismiss_at(index, reason, false, &mut update);
                }
            }
            PopupEvent::RequestDismiss { id, reason } => {
                if let Some(index) = self.index_of(id)
                    && !self.entries[index].config.persistent
                    && self.entries[index].phase.is_open()
                {
                    if reason.is_dismissal() {
                        self.attempt_dismiss_at(index, reason, &mut update);
                    } else {
                        self.dismiss_at(index, reason, false, &mut update);
                    }
                }
            }
            PopupEvent::SetOpen { id, open, reason } => {
                if let Some(index) = self.index_of(id) {
                    self.sync_open_at(index, open, true, reason, &mut update);
                }
            }
            PopupEvent::NoteOpenIntent { id } => {
                if let Some(index) = self.index_of(id) {
                    self.entries[index].reopen_intent = true;
                }
            }
            PopupEvent::SyncOpen { id, open, reason } => {
                if let Some(index) = self.index_of(id) {
                    self.sync_open_at(index, open, false, reason, &mut update);
                }
            }
            PopupEvent::SetDisabled { id, disabled } => {
                if let Some(entry) = self.entry_mut(id) {
                    entry.config.disabled = disabled;
                }
            }
            PopupEvent::SetModal { id, modal } => {
                if let Some(entry) = self.entry_mut(id) {
                    entry.config.modal = modal;
                }
            }
            PopupEvent::SetDismissible { id, dismissible } => {
                if let Some(entry) = self.entry_mut(id) {
                    entry.config.dismissible = dismissible;
                }
            }
            PopupEvent::SetBlocking { id, blocking } => {
                if let Some(entry) = self.entry_mut(id) {
                    entry.config.blocking = blocking;
                }
            }
            PopupEvent::Escape => {
                if let Some(top) = self.topmost()
                    && let Some(index) = self.index_of(top)
                {
                    // 只有最上层响应；策略拒绝时事件被消费，不向下穿透。
                    self.attempt_dismiss_at(index, ChangeReason::EscapeKey, &mut update);
                }
            }
            PopupEvent::Back => {
                if let Some(top) = self.topmost()
                    && let Some(index) = self.index_of(top)
                {
                    self.attempt_dismiss_at(index, ChangeReason::Back, &mut update);
                }
            }
            PopupEvent::Swipe { id } => {
                if let Some(index) = self.index_of(id)
                    && !self.entries[index].config.persistent
                    && self.entries[index].phase.is_open()
                {
                    self.attempt_dismiss_at(index, ChangeReason::Swipe, &mut update);
                }
            }
            PopupEvent::OutsidePress { hit } => self.outside_press(hit, &mut update),
            PopupEvent::FocusChanged { to } => self.focus_changed(to, &mut update),
            PopupEvent::WindowBlur => self.window_blur(&mut update),
            PopupEvent::AnchorVisibility { id, visible } => {
                if let Some(index) = self.index_of(id) {
                    // 最新事实同时是重新打开的前置条件；`true` 本身不重开。
                    // 不可见事实在关闭态撤销未落地的受控打开提案与重开意图，
                    // 在打开态按 `dismiss_on_anchor_hidden` 决定是否强制关闭；
                    // 保持打开时保留在途的 `pending_close_reason`。
                    self.entries[index].anchor_visible = Some(visible);
                    if !visible {
                        if self.entries[index].phase.is_open() {
                            if self.entries[index].config.dismiss_on_anchor_hidden {
                                self.dismiss_at(
                                    index,
                                    ChangeReason::AnchorHidden,
                                    true,
                                    &mut update,
                                );
                            }
                        } else {
                            let entry = &mut self.entries[index];
                            entry.pending_open = false;
                            entry.pending_open_reason = None;
                            entry.pending_close_reason = None;
                            entry.reopen_intent = false;
                            self.clear_closed_descendant_proposals(id);
                        }
                    }
                }
            }
            PopupEvent::ParentClose { id } => {
                if let Some(index) = self.index_of(id) {
                    self.entries[index].pending_open = false;
                    self.entries[index].pending_open_reason = None;
                    self.entries[index].reopen_intent = false;
                    if !self.entries[index].phase.is_open() {
                        self.entries[index].pending_close_reason = None;
                    }
                    self.clear_closed_descendant_proposals(id);
                    self.dismiss_at(index, ChangeReason::ParentClose, true, &mut update);
                }
            }
            PopupEvent::AnchorLost { id } => {
                if let Some(index) = self.index_of(id) {
                    // 关系失效不是“几何不可见”，但同样不能作为重开依据；
                    // 新关系必须重新交付可见性事实，并撤销此前未落地的受控打开提案。
                    let entry = &mut self.entries[index];
                    entry.anchor_visible = Some(false);
                    entry.pending_open = false;
                    entry.pending_open_reason = None;
                    entry.reopen_intent = false;
                    if !entry.phase.is_open() {
                        entry.pending_close_reason = None;
                    }
                    self.clear_closed_descendant_proposals(id);
                    self.dismiss_at(index, ChangeReason::AnchorLost, true, &mut update);
                }
            }
            PopupEvent::TriggerUnmounted { id } => {
                if let Some(index) = self.index_of(id) {
                    self.entries[index].trigger = None;
                    if self.entries[index].config.close_on_trigger_unmount {
                        let entry = &mut self.entries[index];
                        entry.pending_open = false;
                        entry.pending_open_reason = None;
                        entry.reopen_intent = false;
                        if !entry.phase.is_open() {
                            entry.pending_close_reason = None;
                        }
                        self.clear_closed_descendant_proposals(id);
                        self.dismiss_at(index, ChangeReason::TriggerUnmounted, true, &mut update);
                    }
                }
            }
            PopupEvent::EnterFinished { id } => {
                if let Some(entry) = self.entry_mut(id)
                    && entry.phase == PopupPhase::Opening
                {
                    entry.phase = PopupPhase::Open;
                }
            }
            PopupEvent::ExitFinished { id } => {
                if let Some(entry) = self.entry_mut(id)
                    && entry.phase == PopupPhase::Closing
                {
                    entry.phase = PopupPhase::Closed;
                }
            }
            PopupEvent::WindowHidden => {
                let mut targets: Vec<usize> = self
                    .order
                    .iter()
                    .rev()
                    .filter_map(|id| self.index_of(*id))
                    .filter(|index| self.entries[*index].config.close_on_window_hide)
                    .collect();
                // 持久层不在 `order` 中，同样遵守 `close_on_window_hide` 生命周期策略。
                for (index, entry) in self.entries.iter().enumerate() {
                    if entry.config.persistent
                        && entry.phase.is_open()
                        && entry.config.close_on_window_hide
                    {
                        targets.push(index);
                    }
                }
                for index in targets {
                    self.dismiss_at(index, ChangeReason::WindowHidden, true, &mut update);
                }
                // 隐藏窗口不再调度帧，退出动画没有完成事件；逻辑关闭已经
                // 提交，阶段直接收尾，同时清除隐藏前未落地的受控提案，避免
                // 重新显示后重复去重或消费过期的打开原因。
                for entry in &mut self.entries {
                    if entry.phase == PopupPhase::Closing {
                        entry.phase = PopupPhase::Closed;
                    }
                    // 只有未保持打开的项清除受控提案与重开意图；`close_on_window_hide == false`
                    // 且继续打开的项必须保留在途的 `pending_close_reason`。
                    if !entry.phase.is_open() {
                        entry.pending_open = false;
                        entry.pending_open_reason = None;
                        entry.pending_close_reason = None;
                        entry.reopen_intent = false;
                    }
                }
            }
            PopupEvent::WindowClosed => self.window_closed(&mut update),
        }
        update.finish()
    }

    /// 显式打开意图：受控模式只提案，记录失效后的新意图。
    ///
    /// 锚点已被最新事实判为不可见、父项未打开或项被禁用时拒绝，不产生
    /// 提案。受控项即使已经打开也会为这次显式意图发出一次 `OpenRequested`，
    /// 父级据此重新观察最终值。
    fn request_intent_at(
        &mut self,
        index: usize,
        reason: ChangeReason,
        update: &mut UpdateBuilder<T>,
    ) {
        let id = self.entries[index].id;
        if self.entries[index].anchor_visible == Some(false) {
            return;
        }
        let controlled = self.entries[index].config.ownership == PopupOwnership::Controlled;
        if controlled {
            let parent_open = self.entries[index]
                .config
                .parent
                .is_none_or(|parent| self.is_open(parent));
            if !parent_open || self.entries[index].config.disabled {
                return;
            }
            self.entries[index].reopen_intent = true;
            self.entries[index].pending_open_reason = Some(reason);
            if self.entries[index].phase.is_open() {
                update.changes.push(PopupChange::OpenRequested { id });
            } else if !self.entries[index].pending_open {
                self.entries[index].pending_open = true;
                update.changes.push(PopupChange::OpenRequested { id });
            }
            return;
        }
        if self.entries[index].phase.is_open() {
            return;
        }
        let parent_open = self.entries[index]
            .config
            .parent
            .is_none_or(|parent| self.is_open(parent));
        if !parent_open || self.entries[index].config.disabled {
            return;
        }
        self.entries[index].invalidated = false;
        self.entries[index].observed_false = false;
        self.request_open_at(index, false, reason, update);
    }

    /// 同步受控来源的观察值或显式权威值。
    ///
    /// 被动同步（`explicit == false`）在生命周期强制关闭之后只接受两种
    /// 重开依据：先交付过 `false` 再观察到 `true`，或先有显式打开意图。
    /// 父级保持旧 `true`、等值写入与同值 Memo 重算因此不会复活旧期望。
    fn sync_open_at(
        &mut self,
        index: usize,
        open: bool,
        explicit: bool,
        reason: ChangeReason,
        update: &mut UpdateBuilder<T>,
    ) {
        if open {
            let entry = &self.entries[index];
            if !explicit && entry.invalidated && !(entry.observed_false || entry.reopen_intent) {
                return;
            }
            if entry.anchor_visible == Some(false) {
                return;
            }
            if entry.phase.is_open() {
                self.entries[index].invalidated = false;
                self.entries[index].observed_false = false;
                self.entries[index].reopen_intent = false;
                self.entries[index].pending_close_reason = None;
                self.entries[index].pending_open = false;
                self.entries[index].pending_open_reason = None;
                return;
            }
            let parent_open = entry
                .config
                .parent
                .is_none_or(|parent| self.is_open(parent));
            if !parent_open {
                return;
            }
            // 所有前置条件均已满足（显式权威同步或满足重开依据、锚点可见且父项已打开）：
            // 解除失效记忆并消费待定打开原因后提交打开。
            self.entries[index].invalidated = false;
            self.entries[index].observed_false = false;
            self.entries[index].reopen_intent = false;
            // 父级回写不是一次新的变化：有提案时沿用提出它的那次输入的
            // 原因，没有提案时才是父级自己的写入。
            let reason = self.entries[index]
                .pending_open_reason
                .take()
                .unwrap_or(reason);
            self.request_open_at(index, true, reason, update);
            return;
        }
        self.entries[index].reopen_intent = false;
        if self.entries[index].invalidated {
            // 交付过的 `false` 是规则 1 的唯一来源；未观察到它之前，
            // 之后的 `true` 只是父级仍持有旧值。
            self.entries[index].observed_false = true;
        }
        // 有受控关闭提案时沿用提出它的那次输入的原因；没有提案时这次关闭
        // 来自父级自己的写入，用同步事件带来的原因。
        let change = self.entries[index]
            .pending_close_reason
            .take()
            .unwrap_or(reason);
        if self.entries[index].phase.is_open() {
            self.commit_close_at(index, change, true, update);
        } else {
            self.entries[index].pending_open = false;
            self.entries[index].pending_open_reason = None;
        }
    }

    /// 打开或幂等保持：`commit` 为真表示权威提交。
    fn request_open_at(
        &mut self,
        index: usize,
        commit: bool,
        reason: ChangeReason,
        update: &mut UpdateBuilder<T>,
    ) {
        let id = self.entries[index].id;
        // 锚点最新事实为不可见时，显式意图也不能打开；窗口框架没有锚点
        // 事实（`None`），因此不受这条前置条件影响。
        if self.entries[index].anchor_visible == Some(false) {
            return;
        }
        if self.entries[index].phase.is_open() {
            if commit {
                // 父级明确要求保持打开时撤销尚未同步的关闭提案。
                self.entries[index].pending_close_reason = None;
                self.entries[index].pending_open = false;
            }
            return;
        }
        let parent_open = self.entries[index]
            .config
            .parent
            .is_none_or(|parent| self.is_open(parent));
        if !parent_open {
            return;
        }
        if self.entries[index].config.disabled && !commit {
            return;
        }
        if self.entries[index].config.ownership == PopupOwnership::Controlled && !commit {
            if !self.entries[index].pending_open {
                self.entries[index].pending_open = true;
                update.changes.push(PopupChange::OpenRequested { id });
            }
            return;
        }
        let phase = if self.entries[index].config.enter_motion {
            PopupPhase::Opening
        } else {
            PopupPhase::Open
        };
        let target = self.entries[index].config.target.clone();
        let initial_focus = self.entries[index].config.initial_focus.clone();
        let persistent = self.entries[index].config.persistent;
        self.entries[index].phase = phase;
        self.entries[index].pending_open = false;
        if !persistent {
            let order = self.allocate_order();
            self.entries[index].open_order = Some(order);
            self.order.push(id);
        }
        update.commands.push(Command::Open { target, reason });
        if let Some(focus) = initial_focus {
            update.commands.push(Command::Focus(focus));
        }
        update.changes.push(PopupChange::Opened { id });
    }

    /// 关闭意图：受控模式下提案，否则提交。
    fn dismiss_at(
        &mut self,
        index: usize,
        change: ChangeReason,
        force: bool,
        update: &mut UpdateBuilder<T>,
    ) {
        if !self.entries[index].phase.is_open() {
            return;
        }
        if !force && self.entries[index].config.ownership == PopupOwnership::Controlled {
            self.propose_at(index, change, update);
            return;
        }
        self.commit_close_at(index, change, true, update);
    }

    /// 记录受控关闭提案；只保留最强原因，避免重复回调。
    fn propose_at(&mut self, index: usize, change: ChangeReason, update: &mut UpdateBuilder<T>) {
        if let Some(previous) = self.entries[index].pending_close_reason
            && close_priority(previous) >= close_priority(change)
        {
            return;
        }
        let id = self.entries[index].id;
        self.entries[index].pending_close_reason = Some(change);
        update
            .changes
            .push(PopupChange::DismissRequested { id, reason: change });
    }

    /// 提交关闭：先关闭仍在打开的子项，再关闭自身。
    fn commit_close_at(
        &mut self,
        index: usize,
        change: ChangeReason,
        restore: bool,
        update: &mut UpdateBuilder<T>,
    ) {
        if !self.entries[index].phase.is_open() {
            return;
        }
        let id = self.entries[index].id;
        let descendants: Vec<PopupId> = self
            .order
            .iter()
            .rev()
            .copied()
            .filter(|other| *other != id && self.contains(id, *other))
            .collect();
        for descendant in descendants {
            if let Some(index) = self.index_of(descendant) {
                // 级联关闭不恢复子项焦点：父项关闭会接管最终焦点。子项
                // 的原因是「父层关闭」，不是父项那次输入的原因。
                self.commit_close_at(index, ChangeReason::ParentClose, false, update);
            }
        }
        self.clear_closed_descendant_proposals(id);
        if !self.entries[index].phase.is_open() {
            return;
        }
        let target = self.entries[index].config.target.clone();
        let exit_motion = self.entries[index].config.exit_motion;
        let restores = restore
            && self.entries[index].config.focus_restore == FocusRestore::Trigger
            && close_restores_focus(change);
        let trigger = self.entries[index].trigger.clone();
        // 生命周期强制关闭让旧打开期望失效；受控父级保持旧 `true` 也不会
        // 在下一次被动同步时复活面板。显式关闭不是失效原因。
        if close_is_lifecycle(change) {
            // 两种所有权都记录失效：受控父级的旧 `true` 与适配器的本地
            // signal 都不能把被生命周期关闭的项直接复活；下一次显式意图
            // 或交付过的 false→true 才是重开依据。
            self.entries[index].invalidated = true;
            self.entries[index].observed_false = false;
            self.entries[index].reopen_intent = false;
        }
        self.entries[index].phase = if exit_motion {
            PopupPhase::Closing
        } else {
            PopupPhase::Closed
        };
        self.entries[index].pending_open = false;
        self.entries[index].pending_open_reason = None;
        self.entries[index].pending_close_reason = None;
        self.entries[index].open_order = None;
        self.order.retain(|open| *open != id);
        update.commands.push(Command::Close {
            target,
            reason: change,
        });
        if restores && let Some(trigger) = trigger {
            update.commands.push(Command::Focus(trigger));
        }
        update
            .changes
            .push(PopupChange::Closed { id, reason: change });
    }

    /// 按逐项策略与 `dismissible` 总门评估关闭意图；返回 `None` 表示允许。
    fn decide_dismissal(&self, index: usize, reason: ChangeReason) -> Option<DismissRefusal> {
        let config = &self.entries[index].config;
        let policy = match reason {
            ChangeReason::EscapeKey => config.dismiss_on_escape,
            ChangeReason::OutsidePress => config.dismiss_on_outside_press,
            ChangeReason::Back => config.dismiss_on_back,
            ChangeReason::Swipe => config.dismiss_on_swipe,
            ChangeReason::FocusOut => {
                return (!config.dismiss_on_focus_loss || !config.dismissible)
                    .then_some(DismissRefusal::Silent);
            }
            ChangeReason::WindowBlur => {
                return (!config.dismiss_on_window_blur || !config.dismissible)
                    .then_some(DismissRefusal::Silent);
            }
            _ => DismissPolicy::Allow,
        };
        if let Some(refusal) = policy.refusal() {
            return Some(refusal);
        }
        if reason.is_dismissal() && !config.dismissible {
            return Some(DismissRefusal::Attempt);
        }
        None
    }

    fn emit_dismiss_refusal(
        &self,
        id: PopupId,
        reason: ChangeReason,
        refusal: DismissRefusal,
        update: &mut UpdateBuilder<T>,
    ) {
        if refusal == DismissRefusal::Attempt && reason.is_dismiss_attempt() {
            update
                .changes
                .push(PopupChange::DismissAttempted { id, reason });
        }
    }

    fn attempt_dismiss_at(
        &mut self,
        index: usize,
        reason: ChangeReason,
        update: &mut UpdateBuilder<T>,
    ) {
        let id = self.entries[index].id;
        match self.decide_dismissal(index, reason) {
            None => self.dismiss_at(index, reason, false, update),
            Some(refusal) => self.emit_dismiss_refusal(id, reason, refusal, update),
        }
    }

    /// 外点：持久层内按压不关闭任何层；否则最上层向下处理，命中子树停止，
    /// 模态项形成屏障。
    fn outside_press(&mut self, hit: Option<PopupId>, update: &mut UpdateBuilder<T>) {
        if hit.is_some_and(|id| self.is_in_persistent_layer(id)) {
            return;
        }
        let hit = hit.filter(|id| self.is_open(*id));
        enum OutsideAction {
            Dismiss(usize),
            Attempt(PopupId),
        }
        let mut actions = Vec::new();
        for id in self.order.iter().rev().copied() {
            if hit.is_some_and(|target| self.contains(id, target)) {
                break;
            }
            let Some(index) = self.index_of(id) else {
                continue;
            };
            match self.decide_dismissal(index, ChangeReason::OutsidePress) {
                None => actions.push(OutsideAction::Dismiss(index)),
                Some(DismissRefusal::Attempt) => actions.push(OutsideAction::Attempt(id)),
                Some(DismissRefusal::Silent) => {}
            }
            if self.entries[index].config.modal {
                // 模态项无论是否允许外点关闭都是屏障。
                break;
            }
        }
        for action in actions {
            match action {
                OutsideAction::Dismiss(index) => {
                    self.dismiss_at(index, ChangeReason::OutsidePress, false, update);
                }
                OutsideAction::Attempt(id) => {
                    self.emit_dismiss_refusal(
                        id,
                        ChangeReason::OutsidePress,
                        DismissRefusal::Attempt,
                        update,
                    );
                }
            }
        }
    }

    /// 焦点移动：不在项子树内的打开项按策略关闭；被拒绝时始终静默。
    fn focus_changed(&mut self, to: Option<PopupId>, update: &mut UpdateBuilder<T>) {
        let to = to.filter(|id| self.is_open(*id));
        let mut targets = Vec::new();
        for id in self.order.iter().rev().copied() {
            let inside = to.is_some_and(|to| self.contains(id, to));
            if inside {
                continue;
            }
            let Some(index) = self.index_of(id) else {
                continue;
            };
            if self
                .decide_dismissal(index, ChangeReason::FocusOut)
                .is_none()
            {
                targets.push(index);
            }
        }
        for index in targets {
            self.dismiss_at(index, ChangeReason::FocusOut, false, update);
        }
    }

    /// 窗口失焦：自顶向下按逐项策略关闭；被拒绝时始终静默。
    fn window_blur(&mut self, update: &mut UpdateBuilder<T>) {
        let mut targets = Vec::new();
        for id in self.order.iter().rev().copied() {
            let Some(index) = self.index_of(id) else {
                continue;
            };
            if self
                .decide_dismissal(index, ChangeReason::WindowBlur)
                .is_none()
            {
                targets.push(index);
            }
        }
        for index in targets {
            self.dismiss_at(index, ChangeReason::WindowBlur, false, update);
        }
    }

    fn clear_closed_descendant_proposals(&mut self, parent: PopupId) {
        let closed_descendants: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.id != parent && !entry.phase.is_open() && self.contains(parent, entry.id)
            })
            .map(|(index, _)| index)
            .collect();
        for index in closed_descendants {
            let entry = &mut self.entries[index];
            entry.pending_open = false;
            entry.pending_open_reason = None;
            entry.pending_close_reason = None;
            entry.reopen_intent = false;
        }
    }

    fn allocate_order(&mut self) -> u64 {
        let order = self.next_order;
        self.next_order = order.saturating_add(1);
        order
    }

    /// 窗口关闭：关闭全部（含持久层），结束仍在退出的阶段。
    fn window_closed(&mut self, update: &mut UpdateBuilder<T>) {
        let mut targets: Vec<usize> = self
            .order
            .iter()
            .rev()
            .filter_map(|id| self.index_of(*id))
            .collect();
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.config.persistent && entry.phase.is_open() {
                targets.push(index);
            }
        }
        for index in targets {
            self.dismiss_at(index, ChangeReason::WindowClosed, true, update);
        }
        for entry in &mut self.entries {
            if entry.phase == PopupPhase::Closing {
                entry.phase = PopupPhase::Closed;
            }
            entry.pending_open = false;
            entry.pending_open_reason = None;
            entry.pending_close_reason = None;
            entry.reopen_intent = false;
        }
    }

    fn entry(&self, id: PopupId) -> Option<&Entry<T>> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    fn entry_mut(&mut self, id: PopupId) -> Option<&mut Entry<T>> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    fn index_of(&self, id: PopupId) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }
}

impl<T: Clone> Default for PopupStack<T> {
    fn default() -> Self {
        Self::new()
    }
}

struct UpdateBuilder<T> {
    commands: Vec<Command<T>>,
    changes: Vec<PopupChange>,
}

impl<T> UpdateBuilder<T> {
    fn new() -> Self {
        Self {
            commands: Vec::new(),
            changes: Vec::new(),
        }
    }

    fn finish(self) -> PopupUpdate<T> {
        PopupUpdate {
            commands: self.commands,
            changes: self.changes,
        }
    }
}
