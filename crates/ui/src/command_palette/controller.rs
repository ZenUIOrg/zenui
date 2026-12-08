//! 命令面板的控制器与组合根：C05 弹层栈、纯过滤视图与 C03/C04 的适配。
//!
//! 打开/关闭阶段、dismiss 原因与焦点恢复属于 C05 的 `PopupStack`；命令移动
//! 与禁用跳过属于 C03 的 roving；已执行命令的选择值属于 C04 的选择模型。
//! 适配器只把输入、行与弹层事件翻译成这些行为事件，并在事件边界读取同一
//! 份已提交状态；过滤与活动命令是查询、外部结果与最近命令的纯函数，不在
//! 异步写入后再补一次状态机。

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeOptions, ChangeReason, ChangeSource, Command,
    Controller, ControllerDiagnostic, ControllerSubscription, RuntimeClock, resolve_source,
};
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_behavior::roving::{RovingAxis, RovingBehavior, RovingConfig, RovingEvent, RovingItem};
use zenui_behavior::selection::{SelectionItem, SelectionMode, SelectionModel};
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, ElementRefError, InputEvent, Key, KeyEvent, Memo,
    MountError, MountResult, OpenObservation, Read, Signal, Typeahead, element_ref, memo, mount_cx,
    signal,
};

use super::options::{
    CommandEntry, CommandFilter, CommandMatches, CommandPaletteOpen, CommandPaletteOptions,
    CommandPaletteQueryChange,
};
use crate::field::mount::require_label;

/// 弹层栈里的命令目标；面板只渲染一个窗口框架。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PaletteZone {
    /// 窗口框架；`Open`/`Close` 命令只用于诊断与顺序。
    Frame,
}

/// 一个命令的扁平化描述；下标是呈现顺序里的稳定位置。
#[derive(Clone, Debug)]
pub(crate) struct CommandSlot {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) shortcut: Option<String>,
    pub(crate) disabled: bool,
    /// 小写后的标签、分组名与关键词；快捷键不参与匹配。
    terms: Vec<String>,
    /// 显示分组；用于决定组标签的位置。
    group: Option<String>,
}

/// 列表中一条呈现项；组标签与命令行同层，列表始终是唯一的选择容器。
#[derive(Clone, Debug)]
pub(crate) enum CommandRenderEntry {
    /// 扁平命令下标。
    Command(usize),
    /// 组标签文本。
    GroupLabel(String),
}

/// 扁平化后的命令目录。
pub(crate) struct Built {
    pub(crate) slots: Vec<CommandSlot>,
    pub(crate) render: Vec<CommandRenderEntry>,
}

/// 把命令描述扁平化为选项槽与呈现项。
///
/// 隐藏命令不进入任何结构，但仍校验键、标签与唯一性；隐藏命令因此不能
/// 经面板执行，也不会在辅助功能树里留下节点。
pub(crate) fn build(entries: &[CommandEntry]) -> Result<Built, MountError> {
    let mut built = Built {
        slots: Vec::new(),
        render: Vec::new(),
    };
    let mut seen = HashSet::new();
    for entry in entries {
        let key = entry.id().trim();
        if key.is_empty() {
            return Err(MountError::Setup("a command key must not be empty"));
        }
        if !seen.insert(key.to_owned()) {
            return Err(MountError::Setup("command keys must be unique"));
        }
        if entry.label().trim().is_empty() {
            return Err(MountError::Setup("a command label must not be empty"));
        }
        let group = match entry.group_name() {
            Some(group) if group.trim().is_empty() => {
                return Err(MountError::Setup("a command group must not be empty"));
            }
            Some(group) => Some(group.trim().to_owned()),
            None => None,
        };
        if entry.is_hidden() {
            continue;
        }
        let mut terms = vec![entry.label().to_lowercase()];
        if let Some(group) = &group {
            terms.push(group.to_lowercase());
        }
        for keyword in entry.keyword_texts() {
            let keyword = keyword.trim();
            if !keyword.is_empty() {
                terms.push(keyword.to_lowercase());
            }
        }
        let previous_group = built
            .slots
            .last()
            .and_then(|slot: &CommandSlot| slot.group.clone());
        if let Some(group) = &group
            && previous_group.as_ref() != Some(group)
        {
            built
                .render
                .push(CommandRenderEntry::GroupLabel(group.clone()));
        }
        let index = built.slots.len();
        built.slots.push(CommandSlot {
            key: key.to_owned(),
            label: entry.label().to_owned(),
            shortcut: entry.shortcut_text().map(str::to_owned),
            disabled: entry.is_disabled(),
            terms,
            group,
        });
        built.render.push(CommandRenderEntry::Command(index));
    }
    Ok(built)
}

/// 过滤后的可见项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Visible {
    /// 可见命令的扁平下标，按目录顺序。
    pub(crate) options: Vec<usize>,
    /// 与 [`CommandRenderEntry`] 对齐的呈现可见性；空分组标签被隐藏。
    pub(crate) entries: Vec<bool>,
    /// 外部过滤正在等待当前查询的结果；此时没有可见命令。
    pub(crate) pending: bool,
}

impl Visible {
    pub(crate) fn is_empty(&self) -> bool {
        self.options.is_empty()
    }
}

/// 由查询、过滤模式与外部结果计算可见命令。
///
/// 本地匹配忽略查询首尾空白；每个命令的标签、分组名与关键词分别参与
/// 匹配。空查询显示全部命令。外部模式要求结果携带的查询与原始查询文本
/// 逐字相等，迟到结果不会覆盖当前查询；没有就绪结果时进入等待状态。
pub(crate) fn compute_visible(
    query: &str,
    filter: &CommandFilter,
    slots: &[CommandSlot],
    render: &[CommandRenderEntry],
    matches: Option<&CommandMatches>,
) -> Visible {
    let trimmed = query.trim();
    let mut matched = vec![false; slots.len()];
    let mut pending = false;
    if trimmed.is_empty() {
        matched.fill(true);
    } else {
        match filter {
            CommandFilter::Prefix | CommandFilter::Contains => {
                let needle = trimmed.to_lowercase();
                let prefix = matches!(filter, CommandFilter::Prefix);
                for (index, slot) in slots.iter().enumerate() {
                    matched[index] = slot.terms.iter().any(|term| {
                        if prefix {
                            term.starts_with(&needle)
                        } else {
                            term.contains(&needle)
                        }
                    });
                }
            }
            CommandFilter::None => matched.fill(true),
            CommandFilter::External(_) => match matches {
                Some(matches) if matches.query() == query => {
                    let keys: HashSet<&str> = matches.keys().iter().map(String::as_str).collect();
                    for (index, slot) in slots.iter().enumerate() {
                        matched[index] = keys.contains(slot.key.as_str());
                    }
                }
                // 结果未就绪或属于旧查询：把当前查询视为等待中，迟到的
                // 结果不会覆盖新查询。
                _ => pending = true,
            },
        }
    }
    let options: Vec<usize> = matched
        .iter()
        .enumerate()
        .filter_map(|(index, visible)| visible.then_some(index))
        .collect();
    let mut entries = vec![false; render.len()];
    for (position, entry) in render.iter().enumerate() {
        match entry {
            CommandRenderEntry::Command(index) => entries[position] = matched[*index],
            CommandRenderEntry::GroupLabel(_) => {
                // 组标签只在组内至少有一个可见命令时出现；组内命令连续，
                // 遇到下一个组标签即结束。
                let mut any = false;
                for entry in &render[position + 1..] {
                    match entry {
                        CommandRenderEntry::Command(index) => any |= matched[*index],
                        CommandRenderEntry::GroupLabel(_) => break,
                    }
                }
                entries[position] = any;
            }
        }
    }
    Visible {
        options,
        entries,
        pending,
    }
}

fn visible_enabled(slots: &[CommandSlot], visible: &Visible, key: &str) -> Option<usize> {
    visible.options.iter().copied().find(|index| {
        let slot = &slots[*index];
        slot.key == key && !slot.disabled
    })
}

/// 活动命令的纯决议。
///
/// 优先级：当前键盘位置（仍可见且启用）→ 查询为空时的最近命令 → 上次执行
/// 的已选择命令 → 第一个可见启用命令。禁用命令从不成为活动结果。
pub(crate) fn resolve_active(
    slots: &[CommandSlot],
    visible: &Visible,
    preferred: Option<&str>,
    selected: Option<&str>,
    recents: &[String],
    query_empty: bool,
) -> Option<usize> {
    if let Some(index) = preferred.and_then(|key| visible_enabled(slots, visible, key)) {
        return Some(index);
    }
    if query_empty {
        for key in recents {
            if let Some(index) = visible_enabled(slots, visible, key) {
                return Some(index);
            }
        }
    }
    if let Some(index) = selected.and_then(|key| visible_enabled(slots, visible, key)) {
        return Some(index);
    }
    visible
        .options
        .iter()
        .copied()
        .find(|index| !slots[*index].disabled)
}

/// 一个 CommandPalette 实例的共享控制器。
///
/// `Clone` 共享同一份状态与弹层栈；事件处理器与组件持有同一个控制器。
/// 打开/关闭、受控收敛与查询提案都经过这里；命令目录属于组件，不进入
/// 控制器。绑定生命周期由行为内核 [`Controller`] 管理：owner 卸载时自动
/// 解绑，卸载后的写入调用无副作用并记录诊断，只读查询不告警。
pub struct CommandPaletteController {
    controller: Controller<RefCell<PaletteCore>>,
    /// 查询 signal 在控制器构造后不变；放在借用之外，回调里读取不会与
    /// 弹层状态的可变借用冲突。
    query_signal: Signal<String>,
}

struct PaletteCore {
    stack: PopupStack<PaletteZone>,
    id: PopupId,
    options: CommandPaletteOptions,
    /// 非受控模式的本地打开信号；受控模式为 `None`。
    open_signal: Option<Signal<bool>>,
    /// 视图绑定使用的唯一有效打开投影。
    view_open: Signal<bool>,
    /// 受控来源的原始读源。
    source_read: Read<bool>,
    observation: Option<OpenObservation>,
    /// 查询文本的权威 signal；受控模式是父级 signal。
    query_signal: Signal<String>,
    query_controlled: bool,
    /// 挂载期初始打开：弹层栈需要同步阶段，但信号写入只在 Setup 之外允许。
    initializing: bool,
    open_gate: crate::overlay_shell::OpenChangeGate,
    /// 受控关闭提案后父级尚未同步写回 `false`：保留弹层栈待消费关闭原因直到延迟写回或新操作到来。
    pending_async_close: bool,
}

impl CommandPaletteController {
    /// 创建控制器；必须在挂载期（组件 setup 或窗口 factory）调用。
    ///
    /// # Errors
    ///
    /// 当前没有挂载上下文或创建本地 signal 被拒绝时返回挂载错误。
    pub fn new(options: CommandPaletteOptions) -> MountResult<Self> {
        let mut cx = mount_cx()?;
        let (open_signal, source_read) = match &options.open {
            CommandPaletteOpen::Uncontrolled(initial) => {
                let signal = cx.signal(*initial)?;
                (Some(signal), Read::from(signal))
            }
            CommandPaletteOpen::Controlled(signal) => (None, Read::from(*signal)),
            CommandPaletteOpen::Computed(memo) => (None, Read::from(*memo)),
        };
        let view_open = match open_signal {
            Some(signal) => signal,
            None => cx.signal(source_read.clone().read_once().unwrap_or(false))?,
        };
        let (query_signal, query_controlled) = match &options.query {
            super::options::CommandPaletteQuery::Uncontrolled(initial) => {
                (cx.signal(initial.clone())?, false)
            }
            super::options::CommandPaletteQuery::Controlled(signal) => (*signal, true),
        };
        let ownership = if matches!(options.open, CommandPaletteOpen::Uncontrolled(_)) {
            PopupOwnership::Uncontrolled
        } else {
            PopupOwnership::Controlled
        };
        let config = PopupConfig::new(PaletteZone::Frame)
            .with_ownership(ownership)
            .with_modal(true)
            // 模态作用域自己保存并恢复焦点；模型不再排入第二次恢复。
            .with_focus_restore(FocusRestore::Runtime)
            .with_enter_motion(options.has_enter_motion())
            .with_exit_motion(options.has_exit_motion())
            // 焦点被 B07 锁在作用域内，焦点离开不是关闭原因。
            .with_focus_loss_dismiss(false)
            .with_anchor_hidden_dismiss(false)
            .with_trigger_unmount_close(false)
            .with_outside_press_dismiss(options.dismisses_on_outside_press())
            .with_escape_dismiss(options.dismisses_on_escape());
        let mut stack = PopupStack::new();
        let id = stack
            .register(config)
            .map_err(|_| MountError::Component("CommandPalette"))?;
        let controlled = ownership == PopupOwnership::Controlled;
        let mut core = PaletteCore {
            stack,
            id,
            options,
            open_signal,
            view_open,
            source_read,
            observation: None,
            query_signal,
            query_controlled,
            initializing: true,
            open_gate: crate::overlay_shell::OpenChangeGate::new(),
            pending_async_close: false,
        };
        core.commit_initial_open();
        core.initializing = false;
        let core = Rc::new(RefCell::new(core));
        let controller = Controller::new("CommandPaletteController");
        let token = controller.attach(&core);
        if controlled {
            let weak = Rc::downgrade(&core);
            let read = core.borrow().source_read.clone();
            let notify_ctrl = controller.clone();
            let observation = cx.observe_open(read, move |open| {
                let Some(core_rc) = weak.upgrade() else {
                    return;
                };
                let (changed, query_callback) = {
                    let Ok(mut core) = core_rc.try_borrow_mut() else {
                        return;
                    };
                    if open && core.pending_async_close && core.stack.is_open(core.id) {
                        (false, None)
                    } else {
                        core.pending_async_close = false;
                        let id = core.id;
                        let mut ignored = Vec::new();
                        core.apply_event(
                            PopupEvent::SyncOpen {
                                id,
                                open,
                                reason: ChangeReason::Imperative,
                            },
                            &mut ignored,
                        )
                    }
                };
                if let Some((handler, text)) = query_callback {
                    handler.call(text);
                }
                if changed {
                    notify_ctrl.notify();
                }
            })?;
            core.borrow_mut().observation = Some(observation);
        }
        let detach_ctrl = controller.clone();
        let keep_core = Rc::clone(&core);
        cx.on_cleanup(move || {
            detach_ctrl.detach(token);
            drop(keep_core);
        })?;
        Ok(Self {
            controller,
            query_signal,
        })
    }

    /// 当前是否绑定到存活的组件/挂载 owner。
    pub fn is_attached(&self) -> bool {
        self.controller.is_attached()
    }

    /// 取走未挂载、已卸载或目标失效时记录的控制器诊断。
    pub fn take_diagnostics(&self) -> Vec<ControllerDiagnostic> {
        self.controller.take_diagnostics()
    }

    /// 订阅控制器的绑定与状态通知；监听器随句柄存活。
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> ControllerSubscription {
        self.controller.subscribe(listener)
    }

    /// 当前已提交的有效打开状态（受控模式经弹层栈同步后的有效值）。
    pub fn is_open(&self) -> bool {
        self.controller
            .read(|core| core.try_borrow().is_ok_and(|core| core.is_open()))
            .unwrap_or(false)
    }

    /// 打开；受控模式只产生提案。
    pub fn open(&self) {
        self.open_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源打开；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn open_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("open", |core_rc| {
            let event = {
                let Ok(core) = core_rc.try_borrow() else {
                    return;
                };
                if core.open_signal.is_some() && core.stack.is_open(core.id) {
                    core.open_gate.note_noop_target(true);
                    return;
                }
                PopupEvent::RequestOpen {
                    id: core.id,
                    reason,
                }
            };
            self.dispatch_change(event, Some(source), true);
        });
    }

    /// 程序化关闭；受控模式只产生提案。
    pub fn close(&self) {
        self.close_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源关闭；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn close_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("close", |_| {
            self.close_with_source(reason, Some(source));
        });
    }

    /// 命令项被执行后关闭；受控模式只产生提案。
    pub fn close_item(&self) {
        self.close_item_with_source(None);
    }

    pub(crate) fn close_item_with_source(&self, source: Option<ChangeSource>) {
        self.controller.write("close_item", |_| {
            self.close_with_source(ChangeReason::ItemPress, source);
        });
    }

    /// 以指定原因与来源关闭；受控模式只产生提案。
    pub fn close_with_source(&self, reason: ChangeReason, source: Option<ChangeSource>) {
        let Some(core_rc) = self.controller.target() else {
            self.controller.write("close", |_| {});
            return;
        };
        let (changed, query_callback, gate, gate_before) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            core.pending_async_close = false;
            let gate = core.open_gate.clone();
            let gate_before = gate.generation();
            let (changed, cb) = core.sync_from_source();
            (changed, cb, gate, gate_before)
        };
        if let Some((handler, text)) = query_callback {
            handler.call(text);
        }
        if changed {
            self.controller.notify();
        }
        if gate.generation() != gate_before {
            return;
        }
        let event = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            if !core.stack.is_open(core.id) {
                core.open_gate.note_noop_target(false);
                if core.open_signal.is_none() {
                    core.request_observation();
                }
                None
            } else {
                Some(PopupEvent::RequestClose {
                    id: core.id,
                    reason,
                })
            }
        };
        if let Some(event) = event {
            self.dispatch_change(event, source, false);
        }
    }

    /// 请求重新观察受控来源；不直接用未提交读数覆写状态机。
    pub fn sync(&self) {
        self.controller.write("sync", |core| {
            if let Ok(mut core) = core.try_borrow_mut() {
                core.pending_async_close = false;
                core.request_observation();
            }
        });
    }

    /// 背板按下；`outside_press_dismiss(false)` 时是静默无操作。
    pub fn outside_press(&self) {
        self.outside_press_with_source(None);
    }

    /// 背板按下并携带指针来源；`outside_press_dismiss(false)` 时是静默无操作。
    pub fn outside_press_with_source(&self, source: Option<ChangeSource>) {
        self.controller.write("outside_press", |core_rc| {
            let allowed = core_rc
                .try_borrow()
                .is_ok_and(|core| core.options.dismisses_on_outside_press());
            if !allowed {
                return;
            }
            self.dispatch_change(PopupEvent::OutsidePress { hit: None }, source, true);
        });
    }

    /// Escape；只有逻辑打开时消费。返回是否消费这次按键。
    pub fn escape(&self) -> bool {
        self.escape_with_source(None)
    }

    /// Escape 并携带键盘输入来源；只有逻辑打开时消费。返回是否消费这次按键。
    pub fn escape_with_source(&self, source: Option<ChangeSource>) -> bool {
        let Some(core_rc) = self.controller.target() else {
            self.controller.write("escape", |_| {});
            return false;
        };
        let preserve_async_close = core_rc.try_borrow().is_ok_and(|core| {
            !core.options.dismisses_on_escape()
                && core.pending_async_close
                && core.stack.is_open(core.id)
                && core.source_read.clone().read_once() == Ok(true)
        });
        if preserve_async_close {
            return true;
        }
        let (changed, query_callback, gate, gate_before) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return false;
            };
            core.pending_async_close = false;
            let gate = core.open_gate.clone();
            let gate_before = gate.generation();
            let (changed, cb) = core.sync_from_source();
            (changed, cb, gate, gate_before)
        };
        if let Some((handler, text)) = query_callback {
            handler.call(text);
        }
        if changed {
            self.controller.notify();
        }
        if gate.generation() != gate_before {
            return false;
        }
        let Some((is_open, dismisses_escape)) = core_rc.try_borrow().ok().map(|core| {
            (
                core.stack.is_open(core.id),
                core.options.dismisses_on_escape(),
            )
        }) else {
            return false;
        };
        if !is_open {
            gate.note_noop_target(false);
            return false;
        }
        if !dismisses_escape {
            return true;
        }
        self.dispatch_change(PopupEvent::Escape, source, false);
        true
    }

    /// 窗口隐藏；宿主在窗口失去可见性时调用。
    pub fn window_hidden(&self) {
        self.controller.write("window_hidden", |_| {
            self.dispatch_lifecycle(PopupEvent::WindowHidden);
        });
    }

    /// 已提交场景完成 overlay 进入动画；适配器从 `on:enterfinished` 送入。
    pub fn enter_finished(&self) {
        self.controller.write("enter_finished", |core_rc| {
            let (changed, query_callback) = {
                let Ok(mut core) = core_rc.try_borrow_mut() else {
                    return;
                };
                let preserve_async_close = core.pending_async_close
                    && core.stack.is_open(core.id)
                    && core.source_read.clone().read_once() == Ok(true);
                let (mut changed, mut cb) = if preserve_async_close {
                    (false, None)
                } else {
                    core.pending_async_close = false;
                    core.sync_from_source()
                };
                let id = core.id;
                let mut ignored = Vec::new();
                let (c2, cb2) = core.apply_event(PopupEvent::EnterFinished { id }, &mut ignored);
                changed |= c2;
                if cb2.is_some() {
                    cb = cb2;
                }
                (changed, cb)
            };
            if let Some((handler, text)) = query_callback {
                handler.call(text);
            }
            if changed {
                self.controller.notify();
            }
        });
    }

    /// 已提交场景完成 overlay 退出动画；适配器从 `on:exitfinished` 送入。
    pub fn exit_finished(&self) {
        self.controller.write("exit_finished", |core_rc| {
            let (changed, query_callback) = {
                let Ok(mut core) = core_rc.try_borrow_mut() else {
                    return;
                };
                let preserve_async_close = core.pending_async_close
                    && core.stack.is_open(core.id)
                    && core.source_read.clone().read_once() == Ok(true);
                let (mut changed, mut cb) = if preserve_async_close {
                    (false, None)
                } else {
                    core.pending_async_close = false;
                    core.sync_from_source()
                };
                let id = core.id;
                let mut ignored = Vec::new();
                let (c2, cb2) = core.apply_event(PopupEvent::ExitFinished { id }, &mut ignored);
                changed |= c2;
                if cb2.is_some() {
                    cb = cb2;
                }
                (changed, cb)
            };
            if let Some((handler, text)) = query_callback {
                handler.call(text);
            }
            if changed {
                self.controller.notify();
            }
        });
    }

    /// 窗口关闭；宿主在窗口关闭时调用，关闭打开项。
    pub fn window_closed(&self) {
        self.controller.write("window_closed", |_| {
            self.dispatch_lifecycle(PopupEvent::WindowClosed);
        });
    }

    /// 在提交或记录提案之前调用 `on_open_change`；`details.cancel()` 阻止提交
    /// 或撤回本次提案，同时不持有核心借用。
    fn dispatch_change(&self, event: PopupEvent, source: Option<ChangeSource>, sync_before: bool) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        if sync_before {
            let (pre_changed, pre_query_cb, gate, gate_before) = {
                let Ok(mut core) = core_rc.try_borrow_mut() else {
                    return;
                };
                core.pending_async_close = false;
                let gate = core.open_gate.clone();
                let gate_before = gate.generation();
                let (pre_changed, pre_query_cb) = core.sync_from_source();
                (pre_changed, pre_query_cb, gate, gate_before)
            };
            if let Some((handler, text)) = pre_query_cb {
                handler.call(text);
            }
            if pre_changed {
                self.controller.notify();
            }
            // 同步通知或查询回调期间若重入了更新的开合请求，外层事件已过期，立即放弃。
            if gate.generation() != gate_before {
                return;
            }
        }
        let (preview, controlled, on_open_change, gate) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let preview = core.preview_change(event);
            let controlled = core.open_signal.is_none();
            if preview.is_none() {
                core.open_gate.note_noop_event(event);
                if controlled {
                    core.request_observation();
                }
            }
            (
                preview,
                controlled,
                core.options.on_open_change.clone(),
                core.open_gate.clone(),
            )
        };
        let Some((target_open, reason)) = preview else {
            return;
        };
        let Some(scope) = gate.enter(target_open) else {
            return;
        };
        let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
        let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
        if let Some(handler) = on_open_change {
            handler.call(target_open, details.clone());
        }
        let superseded = scope.is_superseded();
        drop(scope);
        if superseded {
            return;
        }
        if details.is_canceled() {
            if controlled {
                let (changed, query_cb) = {
                    let Ok(mut core) = core_rc.try_borrow_mut() else {
                        return;
                    };
                    core.pending_async_close = false;
                    let res = core.sync_from_source();
                    core.request_observation();
                    res
                };
                if let Some((handler, text)) = query_cb {
                    handler.call(text);
                }
                if changed {
                    self.controller.notify();
                }
            }
            return;
        }
        let (changed, query_cb) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let mut ignored = Vec::new();
            let (mut changed, mut query_cb) = core.apply_event(event, &mut ignored);
            if controlled {
                let awaiting_async_close = !target_open
                    && core.stack.is_open(core.id)
                    && core.source_read.clone().read_once() == Ok(true);
                if awaiting_async_close {
                    core.pending_async_close = true;
                } else {
                    core.pending_async_close = false;
                    let (c2, cb2) = core.sync_from_source();
                    changed |= c2;
                    if cb2.is_some() {
                        query_cb = cb2;
                    }
                }
                core.request_observation();
            }
            (changed, query_cb)
        };
        if let Some((handler, text)) = query_cb {
            handler.call(text);
        }
        if changed {
            self.controller.notify();
        }
    }

    /// 生命周期强制关闭：先提交关闭，再向 `on_open_change` 交付不可取消通知。
    fn dispatch_lifecycle(&self, event: PopupEvent) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let (changed, query_cb, on_open_change, closes) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let mut closes = Vec::new();
            let (changed, query_cb) = core.apply_event(event, &mut closes);
            if !closes.is_empty() || !core.stack.is_open(core.id) {
                core.pending_async_close = false;
            }
            (
                changed,
                query_cb,
                core.options.on_open_change.clone(),
                closes,
            )
        };
        if let Some((handler, text)) = query_cb {
            handler.call(text);
        }
        if changed {
            self.controller.notify();
        }
        if let Some(handler) = on_open_change {
            for reason in closes {
                let details = ChangeDetails::new(reason, resolve_source(reason, None, None));
                handler.call(false, details);
            }
        }
    }

    /// 当前已提交的查询文本。
    pub fn query(&self) -> String {
        self.query_signal.get()
    }

    /// 提议一段查询文本；受控模式只通知父级。
    pub fn set_query(&self, query: impl Into<String>) {
        let query = query.into();
        let outcome = self.controller.write("set_query", |core| {
            core.try_borrow_mut().ok().map(|mut core| {
                let before = Read::from(core.query_signal).read_once().ok();
                let (changed, query_cb) = core.propose_query(query);
                (before, changed, query_cb)
            })
        });
        if let Some(Some((before, changed, query_cb))) = outcome {
            if let Some((handler, text)) = query_cb {
                handler.call(text);
            }
            let query_changed = changed
                || before.is_some_and(|before| {
                    Read::from(self.query_signal)
                        .read_once()
                        .is_ok_and(|after| after != before)
                });
            if self.controller.is_attached() && query_changed {
                self.controller.notify();
            }
        }
    }

    /// 组件与适配器共享的选项。
    pub fn options(&self) -> CommandPaletteOptions {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| core.options.clone())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    pub(crate) fn open_read(&self) -> Read<bool> {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| Read::from(core.view_open))
                    .unwrap_or(Read::Static(false))
            })
            .unwrap_or(Read::Static(false))
    }

    pub(crate) fn view_open_signal(&self) -> Option<Signal<bool>> {
        self.controller
            .read(|core| core.try_borrow().ok().map(|core| core.view_open))
            .flatten()
    }

    pub(crate) fn query_signal(&self) -> Signal<String> {
        self.query_signal
    }

    pub(crate) fn query_read(&self) -> Read<String> {
        Read::from(self.query_signal)
    }

    pub(crate) fn propose_query(&self, query: String) -> bool {
        let outcome = self.controller.read(|core| {
            core.try_borrow_mut().ok().map(|mut core| {
                let before = Read::from(core.query_signal).read_once().ok();
                let (changed, query_cb) = core.propose_query(query);
                (before, changed, query_cb)
            })
        });
        if let Some(Some((before, changed, query_cb))) = outcome {
            if let Some((handler, text)) = query_cb {
                handler.call(text);
            }
            let query_changed = changed
                || before.is_some_and(|before| {
                    Read::from(self.query_signal)
                        .read_once()
                        .is_ok_and(|after| after != before)
                });
            if self.controller.is_attached() && query_changed {
                self.controller.notify();
                return true;
            }
        }
        false
    }

    /// 通知一次命令执行请求；回调恰好调用一次，可取消。
    pub(crate) fn notify_select(&self, key: String, details: ChangeDetails) {
        let handler = self
            .controller
            .read(|core| {
                core.try_borrow()
                    .ok()
                    .and_then(|core| core.options.on_select.clone())
            })
            .flatten();
        if let Some(handler) = handler {
            handler.call(key, details);
        }
    }
}

impl Clone for CommandPaletteController {
    fn clone(&self) -> Self {
        Self {
            controller: self.controller.clone(),
            query_signal: self.query_signal,
        }
    }
}

impl std::fmt::Debug for CommandPaletteController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandPaletteController")
            .finish_non_exhaustive()
    }
}

impl PaletteCore {
    fn is_open(&self) -> bool {
        self.stack.is_open(self.id)
    }

    fn request_observation(&mut self) {
        if let Some(observation) = &self.observation {
            observation.request();
        }
    }

    /// 预演一次事件在弹层栈上是否会打开、关闭或产生受控提案，不修改状态。
    fn preview_change(&self, event: PopupEvent) -> Option<(bool, ChangeReason)> {
        let mut dry = self.stack.clone();
        let (_, changes) = dry.apply(event).into_parts();
        let open_reason = match event {
            PopupEvent::RequestOpen { reason, .. }
            | PopupEvent::SetOpen { reason, .. }
            | PopupEvent::SyncOpen { reason, .. } => reason,
            _ => ChangeReason::Imperative,
        };
        for change in changes {
            match change {
                PopupChange::Opened { .. } | PopupChange::OpenRequested { .. } => {
                    return Some((true, open_reason));
                }
                PopupChange::Closed { reason, .. }
                | PopupChange::DismissRequested { reason, .. } => return Some((false, reason)),
                _ => {}
            }
        }
        None
    }

    /// 首帧打开状态与弹层栈对齐：声明初始打开的控制器先提交一次
    /// `SetOpen(true)`，Escape、背板与焦点作用域因此从第一帧起就有效。
    fn commit_initial_open(&mut self) {
        let Ok(desired) = self.source_read.clone().read_once() else {
            return;
        };
        if !desired || self.stack.is_open(self.id) {
            return;
        }
        let id = self.id;
        let mut ignored = Vec::new();
        self.apply_event(
            PopupEvent::SetOpen {
                id,
                open: true,
                reason: ChangeReason::Imperative,
            },
            &mut ignored,
        );
    }

    fn sync_from_source(&mut self) -> (bool, Option<(CommandPaletteQueryChange, String)>) {
        if self.open_signal.is_some() {
            return (false, None);
        }
        let Ok(desired) = self.source_read.clone().read_once() else {
            // 读源失效时保留弹层栈的已提交状态，不把故障当作关闭意图。
            return (false, None);
        };
        let id = self.id;
        let mut ignored = Vec::new();
        self.apply_event(
            PopupEvent::SyncOpen {
                id,
                open: desired,
                reason: ChangeReason::Imperative,
            },
            &mut ignored,
        )
    }

    /// 打开提交后重置查询：非受控写本地 signal，受控只提议空文本。
    ///
    /// 查询已经为空时不产生多余回调；父级可以拒绝提案并保留自己的值。
    /// 返回待在释放内部借用之后调用的回调，避免 `on_query_change` 重入借用冲突。
    fn reset_query_on_open(&mut self) -> Option<(CommandPaletteQueryChange, String)> {
        if !self.options.resets_query_on_open() {
            return None;
        }
        if self.query_signal.get().is_empty() {
            return None;
        }
        if self.query_controlled {
            return self
                .options
                .on_query_change
                .clone()
                .map(|handler| (handler, String::new()));
        }
        self.query_signal.set(String::new());
        self.options
            .on_query_change
            .clone()
            .map(|handler| (handler, String::new()))
    }

    fn propose_query(
        &mut self,
        query: String,
    ) -> (bool, Option<(CommandPaletteQueryChange, String)>) {
        let mut changed = false;
        if !self.query_controlled && self.query_signal.get() != query {
            self.query_signal.set(query.clone());
            changed = true;
        }
        let callback = self
            .options
            .on_query_change
            .clone()
            .map(|handler| (handler, query));
        (changed, callback)
    }

    fn apply_event(
        &mut self,
        event: PopupEvent,
        closes: &mut Vec<ChangeReason>,
    ) -> (bool, Option<(CommandPaletteQueryChange, String)>) {
        #[cfg(test)]
        crate::test_seam::record_dispatch(event);
        let update = self.stack.apply(event);
        self.after_update(update, closes)
    }

    fn after_update(
        &mut self,
        update: PopupUpdate<PaletteZone>,
        closes: &mut Vec<ChangeReason>,
    ) -> (bool, Option<(CommandPaletteQueryChange, String)>) {
        #[cfg(test)]
        crate::test_seam::record(&update);
        if update.is_empty() {
            return (false, None);
        }
        let (_, changes) = update.into_parts();
        let open = self.stack.is_open(self.id);
        let mut changed = false;
        if self.view_open.get() != open {
            self.view_open.set(open);
            changed = true;
        }
        let mut query_callback = None;
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    changed = true;
                    if !self.initializing {
                        query_callback = self.reset_query_on_open();
                    }
                }
                PopupChange::Closed { reason, .. } => {
                    changed = true;
                    closes.push(reason);
                }
                _ => {}
            }
        }
        (changed, query_callback)
    }
}

/// 一个已挂载面板的组合根；句柄与事件处理器共享。
pub(crate) struct PaletteInner {
    pub(crate) controller: CommandPaletteController,
    pub(crate) slots: Vec<CommandSlot>,
    pub(crate) render: Vec<CommandRenderEntry>,
    pub(crate) refs: Vec<ElementRef>,
    pub(crate) shortcut_refs: Vec<Option<ElementRef>>,
    pub(crate) input: ElementRef,
    pub(crate) list: ElementRef,
    pub(crate) visible: Memo<Visible>,
    pub(crate) active: Memo<Option<usize>>,
    selected: Signal<Option<String>>,
    preferred: Signal<Option<String>>,
    model: RefCell<SelectionModel<String>>,
    host: RefCell<BehaviorHost<Command<usize>, RuntimeClock>>,
    key: BehaviorKey<RovingBehavior<usize>>,
    roving_items: RefCell<Vec<usize>>,
    executing: Cell<bool>,
    was_open: Cell<bool>,
    active_observation: RefCell<Option<OpenObservation>>,
    in_active_observation: Cell<bool>,
    pub(crate) empty_text: Read<String>,
    pub(crate) loading_text: Read<String>,
    loading: crate::control::BoolProp,
    pub(crate) max_height: zenui_style::Length,
    pub(crate) input_label: Read<String>,
    pub(crate) list_label: Read<String>,
    page_size: usize,
}

fn roving_items(visible: &Visible, slots: &[CommandSlot]) -> Vec<RovingItem<usize>> {
    visible
        .options
        .iter()
        .map(|index| {
            let slot = &slots[*index];
            RovingItem::with_disabled(*index, slot.label.clone(), slot.disabled)
        })
        .collect()
}

/// 构建一个面板实例。
pub(crate) fn mount(
    commands: Vec<CommandEntry>,
    label: String,
    controller: CommandPaletteController,
) -> MountResult<Rc<PaletteInner>> {
    require_label(&label, "CommandPalette")?;
    let Built { slots, render } = build(&commands)?;
    let options = controller.options();
    let query_signal = controller.query_signal();
    let filter = options.filter.clone();
    let visible_slots = slots.clone();
    let visible_render = render.clone();
    // 外部过滤的最近一次有效结果：迟到结果不覆盖它，新查询在结果就绪前
    // 保持等待状态。
    let accepted = RefCell::new(None::<CommandMatches>);
    let visible = memo(move || {
        let query = query_signal.get();
        let matches = match &filter {
            CommandFilter::External(external) => {
                let current = external.matches().current();
                match current {
                    Some(matches) => {
                        if matches.query() == query {
                            *accepted.borrow_mut() = Some(matches.clone());
                        }
                    }
                    None => *accepted.borrow_mut() = None,
                }
                accepted.borrow().clone()
            }
            _ => None,
        };
        compute_visible(
            &query,
            &filter,
            &visible_slots,
            &visible_render,
            matches.as_ref(),
        )
    });
    let selected = signal(None::<String>);
    let preferred = signal(None::<String>);
    let active_slots = slots.clone();
    let recents = options.recents.clone();
    let active = memo(move || {
        let visible = visible.get();
        let preferred = preferred.get();
        let selected = selected.get();
        let query = query_signal.get();
        let recents = recents.current();
        resolve_active(
            &active_slots,
            &visible,
            preferred.as_deref(),
            selected.as_deref(),
            &recents,
            query.trim().is_empty(),
        )
    });
    let initial_visible = visible.get();
    let initial_active = active.get();
    let initial_position = initial_active.and_then(|index| {
        initial_visible
            .options
            .iter()
            .position(|candidate| *candidate == index)
    });
    let behavior = RovingBehavior::new(
        RovingConfig {
            preferred: initial_position,
            wrap: options.wrap,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
            ..RovingConfig::with_axis(RovingAxis::Vertical)
        },
        roving_items(&initial_visible, &slots),
    );
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let key = host
        .start(behavior)
        .map_err(|_| MountError::Setup("command palette behavior host is stopped or exhausted"))?;
    if let Some(position) = initial_position {
        let _ = host.dispatch(&key, RovingEvent::Focus(position));
    }
    let mut model = SelectionModel::new(SelectionMode::Single);
    model.set_items(
        slots
            .iter()
            .map(|slot| SelectionItem::with_disabled(slot.key.clone(), slot.disabled)),
    );
    let refs = slots.iter().map(|_| element_ref()).collect();
    let shortcut_refs = slots
        .iter()
        .map(|slot| slot.shortcut.as_ref().map(|_| element_ref()))
        .collect();
    let input_label = options
        .input_label
        .clone()
        .unwrap_or_else(|| Read::Static(format!("{label} search")));
    let list_label = options
        .list_label
        .clone()
        .unwrap_or_else(|| Read::Static(format!("{label} results")));
    let initial_open = controller.is_open();
    let inner = Rc::new(PaletteInner {
        controller,
        slots,
        render,
        refs,
        shortcut_refs,
        input: element_ref(),
        list: element_ref(),
        visible,
        active,
        selected,
        preferred,
        model: RefCell::new(model),
        host: RefCell::new(host),
        key,
        roving_items: RefCell::new(initial_visible.options),
        executing: Cell::new(false),
        was_open: Cell::new(initial_open),
        active_observation: RefCell::new(None),
        in_active_observation: Cell::new(false),
        empty_text: options.empty_text,
        loading_text: options.loading_text,
        loading: options.loading,
        max_height: options.max_height,
        input_label,
        list_label,
        page_size: options.page_size.max(1),
    });
    // 控制器入口（`open`/`close`/`set_query` 与受控打开观察）更新打开或查询状态时，
    // 同步刷新活动后代，并在关闭时清除旧关系与重开前重置键盘位置。
    let weak = Rc::downgrade(&inner);
    let sync_sub = inner.controller.subscribe(move || {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        if !inner.controller.is_attached() {
            return;
        }
        if inner.is_open() {
            if !inner.was_open.replace(true) && inner.preferred.get().is_some() {
                inner.preferred.set(None);
            }
            inner.reveal_active();
        } else if inner.was_open.replace(false) {
            let _ = inner.input.clear_active_descendant();
        }
    });
    cx.on_cleanup(move || {
        drop(sync_sub);
    })?;
    // 观察 `(view_open, active)` 的脏变化：直接依赖 runtime memo 脏追踪（不做终点值去重），
    // 以覆盖初始 `open(true)`、过滤放宽后行重挂载、以及未间隔 `settle_observations` 的
    // 多步/往返直接 signal 写入；关闭态保持零副作用。
    if let Some(view_open) = inner.controller.view_open_signal() {
        let last_open = Cell::new(initial_open);
        let parity = Cell::new(false);
        let active_memo = inner.active;
        let active_tick = cx.memo(move || {
            let open = view_open.get();
            let _ = active_memo.get();
            if open || last_open.replace(false) {
                last_open.set(open);
                parity.set(!parity.get());
            }
            parity.get()
        })?;
        let weak_obs = Rc::downgrade(&inner);
        let active_observation = cx.observe_open(Read::from(active_tick), move |_| {
            let Some(inner) = weak_obs.upgrade() else {
                return;
            };
            if !inner.controller.is_attached() || inner.in_active_observation.replace(true) {
                return;
            }
            struct Reset<'a>(&'a Cell<bool>);
            impl Drop for Reset<'_> {
                fn drop(&mut self) {
                    self.0.set(false);
                }
            }
            let _reset = Reset(&inner.in_active_observation);
            if inner.is_open() {
                inner.reveal_active();
            } else if inner.was_open.replace(false) {
                let _ = inner.input.clear_active_descendant();
            }
        })?;
        *inner.active_observation.borrow_mut() = Some(active_observation);
    }
    // 初始打开的面板在第一帧就发布 active descendant；没有经过输入聚焦
    // 的面板（例如启动即打开的宿主）不能等第一次按键才建立关系。
    if initial_open {
        inner.reveal_active();
    }
    Ok(inner)
}

impl PaletteInner {
    pub(crate) fn is_open(&self) -> bool {
        self.controller.is_open()
    }

    pub(crate) fn row_visible(&self, entry: usize) -> Read<bool> {
        let visible = self.visible;
        Read::from(memo(move || {
            visible.get().entries.get(entry).copied().unwrap_or(false)
        }))
    }

    pub(crate) fn row_highlighted(&self, index: usize) -> Read<bool> {
        let active = self.active;
        Read::from(memo(move || active.get() == Some(index)))
    }

    pub(crate) fn row_selected(&self, index: usize) -> Read<bool> {
        let selected = self.selected;
        let key = self.slots[index].key.clone();
        Read::from(memo(move || {
            selected.get().as_deref() == Some(key.as_str())
        }))
    }

    pub(crate) fn loading_visible(&self) -> Read<bool> {
        let visible = self.visible;
        let loading = self.loading.clone();
        Read::from(memo(move || {
            let visible = visible.get();
            visible.is_empty() && (visible.pending || loading.current())
        }))
    }

    pub(crate) fn empty_visible(&self) -> Read<bool> {
        let visible = self.visible;
        let loading = self.loading.clone();
        Read::from(memo(move || {
            let visible = visible.get();
            visible.is_empty() && !visible.pending && !loading.current()
        }))
    }

    /// 输入框上的编辑；只把已提交文本写入查询，preedit 不进入过滤。
    pub(crate) fn handle_input(&self, event: &mut InputEvent) {
        let next = event.value().to_owned();
        if !self.controller.propose_query(next) {
            self.reveal_active();
        }
    }

    pub(crate) fn input_focus(&self, _event: &mut zenui_runtime::FocusEvent) {
        if !self.is_open() {
            return;
        }
        // 打开过渡时订阅者已重置 `preferred`；这里保留防线以覆盖未经过订阅通知的聚焦路径。
        if !self.was_open.replace(true) && self.preferred.get().is_some() {
            self.preferred.set(None);
        }
        self.reveal_active();
    }

    pub(crate) fn input_blur(&self, _event: &mut zenui_runtime::BlurEvent) {
        if !self.is_open() {
            self.was_open.set(false);
        }
        let _ = self.input.clear_active_descendant();
    }

    pub(crate) fn input_change(&self, event: &mut ChangeEvent) {
        if event.subject() != zenui_view::ChangeSubject::Expanded {
            return;
        }
        event.consume();
        if !event.proposed() {
            let source = Some(ChangeSource::of_input(event.source(), None));
            self.controller
                .close_with_source(ChangeReason::ClosePress, source);
        }
    }

    pub(crate) fn input_key(&self, event: &mut KeyEvent) {
        if !self.is_open() {
            return;
        }
        let modifiers = event.modifiers();
        if modifiers.control() || modifiers.meta() || modifiers.alt() {
            return;
        }
        match event.key() {
            Key::ArrowDown => {
                event.consume();
                self.move_active(Key::ArrowDown, 1);
            }
            Key::ArrowUp => {
                event.consume();
                self.move_active(Key::ArrowUp, 1);
            }
            Key::Home | Key::End => {
                event.consume();
                if !event.repeat() {
                    self.move_active(event.key(), 1);
                }
            }
            Key::PageUp | Key::PageDown => {
                event.consume();
                if !event.repeat() {
                    let key = if event.key() == Key::PageUp {
                        Key::ArrowUp
                    } else {
                        Key::ArrowDown
                    };
                    self.move_active(key, self.page_size);
                }
            }
            Key::Enter => {
                event.consume();
                if !event.repeat() {
                    self.execute_active(Some(ChangeSource::Keyboard));
                }
            }
            _ => {}
        }
    }

    pub(crate) fn row_click(&self, event: &mut ClickEvent, index: usize) {
        event.consume();
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        self.execute_index(index, source);
    }

    pub(crate) fn row_change(&self, event: &mut ChangeEvent, index: usize) {
        if event.subject() != zenui_view::ChangeSubject::Selected {
            return;
        }
        event.consume();
        if event.proposed() {
            let source = Some(ChangeSource::of_input(event.source(), None));
            self.execute_index(index, source);
        }
    }

    fn request_active_observation(&self) {
        if let Ok(slot) = self.active_observation.try_borrow()
            && let Some(observation) = slot.as_ref()
        {
            observation.request();
        }
    }

    /// 把 active 行显露出来，并让输入框的 active descendant 指向它。
    fn reveal_active(&self) {
        if !self.is_open() {
            return;
        }
        match self.active.get().and_then(|index| self.refs.get(index)) {
            Some(reference) => {
                let _ = reference.scroll_into_view();
                // 新显露的命令行可能尚未在当前 turn 挂载；若绑定失败，清除旧
                // `active_descendant`，避免辅助功能继续指向未高亮的旧行。若失败原因是
                // 目标未绑定，预约下一次观察结算在行挂载后补齐关系。
                if let Err(error) = self.input.set_active_descendant(*reference) {
                    let _ = self.input.clear_active_descendant();
                    if matches!(error, ElementRefError::Unbound)
                        && !self.in_active_observation.get()
                    {
                        self.request_active_observation();
                    }
                }
            }
            None => {
                let _ = self.input.clear_active_descendant();
            }
        }
    }

    fn execute_active(&self, source: Option<ChangeSource>) {
        let Some(index) = self.active.get() else {
            return;
        };
        self.execute_index(index, source);
    }

    /// 执行一个命令；一次手势最多执行一次，禁用命令从不执行。
    fn execute_index(&self, index: usize, source: Option<ChangeSource>) {
        struct ExecutingGuard<'a>(&'a Cell<bool>);
        impl Drop for ExecutingGuard<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        if self.executing.replace(true) {
            return;
        }
        let _guard = ExecutingGuard(&self.executing);
        self.run_execute(index, source);
    }

    fn run_execute(&self, index: usize, source: Option<ChangeSource>) {
        if !self.is_open() {
            return;
        }
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        if slot.disabled {
            return;
        }
        let key = slot.key.clone();
        let reason = ChangeReason::ItemPress;
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        self.controller.notify_select(key.clone(), details.clone());
        if details.is_canceled() {
            if self.is_open() {
                self.reveal_active();
            }
            return;
        }
        let update = self.model.borrow_mut().replace(key);
        if update.selection_changed() {
            self.sync_selected();
        }
        // 执行一个命令项之后关闭：原因是被选中的那一项，沿用触发执行的输入来源。
        self.controller.close_item_with_source(source);
        // 若关闭被 `on_open_change` 取消或受控打开值仍保持为真，已执行选择变更可能改变
        // 活动命令；同步刷新 `active_descendant`，避免指向未高亮的旧行。
        if self.is_open() {
            self.reveal_active();
        }
    }

    fn sync_selected(&self) {
        let selected = self.model.borrow().selected().first().cloned();
        if self.selected.get() != selected {
            self.selected.set(selected);
        }
    }

    fn move_active(&self, key: Key, steps: usize) {
        let visible = self.visible.get();
        self.sync_roving(&visible);
        let Some(active) = self.active.get() else {
            self.reveal_active();
            return;
        };
        let Some(position) = visible
            .options
            .iter()
            .position(|candidate| *candidate == active)
        else {
            self.reveal_active();
            return;
        };
        let mut target = None;
        {
            let mut host = self.host.borrow_mut();
            let _ = host.dispatch(&self.key, RovingEvent::Focus(position));
            for _ in 0..steps.max(1) {
                let report = host.dispatch(&self.key, RovingEvent::Key(key));
                for command in report.into_commands() {
                    if let Command::Focus(index) = command {
                        target = Some(index);
                    }
                }
            }
        }
        let Some(index) = target else {
            self.reveal_active();
            return;
        };
        let Some(slot) = self.slots.get(index) else {
            self.reveal_active();
            return;
        };
        self.preferred.set(Some(slot.key.clone()));
        self.reveal_active();
    }

    fn sync_roving(&self, visible: &Visible) {
        let mut snapshot = self.roving_items.borrow_mut();
        if *snapshot == visible.options {
            return;
        }
        *snapshot = visible.options.clone();
        drop(snapshot);
        let items = roving_items(visible, &self.slots);
        let _ = self
            .host
            .borrow_mut()
            .dispatch(&self.key, RovingEvent::ItemsChanged(items));
    }
}

impl crate::overlay_shell::WindowFacts for CommandPaletteController {
    fn window_hidden(&self) {
        CommandPaletteController::window_hidden(self);
    }

    fn window_closed(&self) {
        CommandPaletteController::window_closed(self);
    }

    fn enter_finished(&self) {
        CommandPaletteController::enter_finished(self);
    }

    fn exit_finished(&self) {
        CommandPaletteController::exit_finished(self);
    }
}
