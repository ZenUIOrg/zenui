//! select 适配器：listbox 组合、弹层栈与 trigger 交互的唯一组合点。
//!
//! 选择语义仍属于 listbox 的 C04 模型，导航与 typeahead 仍属于 C03；
//! 打开/关闭阶段、dismiss 原因与焦点恢复属于 C05 的 `PopupStack`。适配器
//! 只把 trigger 与列表事件翻译成弹层事件，把 `Focus` 命令落到 trigger，
//! 并在事件边界收敛受控打开值与受控选择值。

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use zenui_behavior::kernel::Command;
use zenui_behavior::popup::{
    DismissReason, FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership,
    PopupStack, PopupUpdate,
};
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, Key, KeyEvent, MountError, Read, Signal, element_ref,
    signal,
};
use zenui_view::Modifiers;

use super::options::{SelectOpen, SelectOpenChange, SelectOptions};
use crate::listbox::{Hooks, ListboxInner};
use crate::listbox::{ListEntry, ListSelection, ListSelectionChange, ListboxOptions};

/// 弹层栈里的两个命令目标；控制器把它们映射到元素引用。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SelectZone {
    /// trigger；关闭时的焦点恢复目标。
    Trigger,
    /// 弹层列表。
    Panel,
}

/// select 实例的组合根。
pub(crate) struct SelectInner {
    pub(crate) list: Rc<ListboxInner>,
    trigger: ElementRef,
    pub(crate) panel: ElementRef,
    stack: RefCell<PopupStack<SelectZone>>,
    id: PopupId,
    open_source: SelectOpen,
    pub(crate) open: Signal<bool>,
    open_snapshot: Cell<bool>,
    suppress_reopen: Cell<bool>,
    on_open_change: Option<SelectOpenChange>,
    close_on_select: bool,
    pub(crate) clearable: bool,
    pub(crate) direction: zenui_behavior::roving::RovingDirection,
    pub(crate) access_key: Option<char>,
    pub(crate) max_height: zenui_style::Length,
}

/// select 句柄：把宿主拥有的 dismiss 路由与查询接到已挂载实例。
///
/// 和菜单句柄一样，只有拥有已提交场景与焦点位置的适配器知道按下或焦点
/// 落在弹层之外；句柄在挂载时绑定实例，卸载后所有方法静默无操作。
#[derive(Clone, Default)]
pub struct SelectHandle {
    inner: Rc<RefCell<Option<Weak<SelectInner>>>>,
}

impl SelectHandle {
    /// 创建未绑定句柄；组件挂载时绑定。
    pub fn new() -> Self {
        Self::default()
    }

    fn wire(&self, inner: &Rc<SelectInner>) {
        *self.inner.borrow_mut() = Some(Rc::downgrade(inner));
    }

    fn with<R>(&self, run: impl FnOnce(&SelectInner) -> R) -> Option<R> {
        let inner = self.inner.borrow().as_ref().and_then(Weak::upgrade)?;
        Some(run(&inner))
    }

    /// 程序化打开；受控打开值仍以父级 signal 为准。
    pub fn open(&self) {
        self.with(|inner| inner.request_open(true));
    }

    /// 程序化关闭；受控打开值仍以父级 signal 为准。
    pub fn close(&self) {
        self.with(|inner| inner.request_open(false));
    }

    /// 弹层是否已提交为打开。
    pub fn is_open(&self) -> bool {
        self.with(SelectInner::is_open).unwrap_or(false)
    }

    /// 指针按下落在 trigger 与弹层之外。
    pub fn outside_press(&self) {
        self.with(|inner| inner.dispatch(PopupEvent::OutsidePress { hit: None }, true));
    }

    /// 焦点移动到 trigger 与弹层之外。
    pub fn focus_left(&self) {
        self.with(|inner| inner.dispatch(PopupEvent::FocusChanged { to: None }, true));
    }

    /// 锚点在已提交场景里的可见性；`false` 按锚点隐藏关闭。
    pub fn anchor_visibility(&self, visible: bool) {
        self.with(|inner| {
            let id = inner.id;
            inner.dispatch(PopupEvent::AnchorVisibility { id, visible }, true);
        });
    }

    /// 窗口隐藏：生命周期原因强制关闭，受控值不会把它重新打开。
    pub fn window_hidden(&self) {
        self.with(|inner| inner.dispatch(PopupEvent::WindowHidden, true));
    }

    /// 窗口关闭：生命周期原因强制关闭。
    pub fn window_closed(&self) {
        self.with(|inner| inner.dispatch(PopupEvent::WindowClosed, true));
    }

    /// 已提交的选择键，按选择顺序。
    pub fn selected_keys(&self) -> Vec<String> {
        self.with(|inner| inner.list.selected_keys())
            .unwrap_or_default()
    }
}

/// 构建 select：先建列表组合，再注册根弹层并绑定 trigger。
pub(crate) fn mount(
    entries: Vec<ListEntry>,
    selected: ListSelection,
    label: Read<String>,
    on_change: ListSelectionChange,
    options: SelectOptions,
    handle: &SelectHandle,
) -> Result<Rc<SelectInner>, MountError> {
    let list_label = options.list_label.clone().unwrap_or_else(|| {
        let trigger = label
            .clone()
            .read_once()
            .unwrap_or_else(|_| String::from("Options"));
        Read::Static(format!("{trigger} options"))
    });
    let list_options = ListboxOptions::new()
        .multiple(options.multiple)
        .wrap(options.wrap)
        .typeahead_timeout(options.typeahead_timeout)
        .page_size(options.page_size)
        .empty_text(options.empty_text.clone())
        .disabled(options.disabled.clone())
        .read_only(options.read_only.clone());
    let list =
        crate::listbox::controller::mount(entries, selected, list_label, list_options, on_change)?;
    let trigger = element_ref();
    let panel = element_ref();
    let mut stack = PopupStack::new();
    let ownership = if options.open.controlled().is_some() {
        PopupOwnership::Controlled
    } else {
        PopupOwnership::Uncontrolled
    };
    let id = stack
        .register(
            PopupConfig::new(SelectZone::Panel)
                .with_trigger(SelectZone::Trigger)
                .with_ownership(ownership)
                .with_focus_restore(FocusRestore::Trigger),
        )
        .map_err(|_| MountError::Setup("the select popup registration is exhausted"))?;
    let initial_open = options.open.initial();
    let open = signal(initial_open);
    // 初始打开在挂载期同步弹层栈；快照与视图信号先取初值，Setup 阶段不写
    // 信号。栈的 `SetOpen` 只发布命令与 `Opened` 变化，不重复写 signal。
    let open_snapshot = Cell::new(initial_open);
    let close_on_select = options.close_on_select.unwrap_or(!options.multiple);
    let inner = Rc::new(SelectInner {
        list,
        trigger,
        panel,
        stack: RefCell::new(stack),
        id,
        open_source: options.open,
        open,
        open_snapshot,
        suppress_reopen: Cell::new(false),
        on_open_change: options.on_open_change,
        close_on_select,
        clearable: options.clearable,
        direction: options.direction,
        access_key: options.access_key,
        max_height: options.max_height,
    });
    handle.wire(&inner);
    SelectInner::install_hooks(&inner);
    if initial_open {
        inner.dispatch_set_open(true);
    }
    Ok(inner)
}

/// 支撑身份或几何已经失效的关闭原因；它们强制关闭且不等待父级同步。
fn lifecycle_close(reason: DismissReason) -> bool {
    matches!(
        reason,
        DismissReason::TriggerUnmounted
            | DismissReason::WindowClosed
            | DismissReason::WindowHidden
            | DismissReason::AnchorLost
            | DismissReason::AnchorHidden
    )
}

impl SelectInner {
    fn install_hooks(inner: &Rc<SelectInner>) {
        let weak = Rc::downgrade(inner);
        let escape = {
            let weak = weak.clone();
            Rc::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.dispatch(PopupEvent::Escape, true);
                }
            }) as Rc<dyn Fn()>
        };
        let focus_move = {
            let weak = weak.clone();
            Rc::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.dispatch(PopupEvent::FocusChanged { to: None }, true);
                }
            }) as Rc<dyn Fn()>
        };
        let activate = Rc::new(move || {
            if let Some(inner) = weak.upgrade()
                && inner.close_on_select
            {
                inner.request_open(false);
            }
        }) as Rc<dyn Fn()>;
        inner.list.set_hooks(Hooks {
            activate: Some(activate),
            escape: Some(escape),
            focus_move: Some(focus_move),
        });
    }

    pub(crate) fn trigger(&self) -> ElementRef {
        self.trigger
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open_snapshot.get()
    }

    fn notify_change(&self, open: bool) {
        if let Some(handler) = &self.on_open_change {
            handler.call(open);
        }
    }

    pub(crate) fn dispatch(&self, event: PopupEvent, notify: bool) {
        let update = self.stack.borrow_mut().apply(event);
        self.apply(update, notify);
    }

    fn dispatch_set_open(&self, open: bool) {
        let id = self.id;
        self.dispatch(PopupEvent::SetOpen { id, open }, false);
    }

    fn apply(&self, update: PopupUpdate<SelectZone>, notify: bool) {
        if update.is_empty() {
            return;
        }
        let (commands, changes) = update.into_parts();
        let open = self.stack.borrow().is_open(self.id);
        if self.open_snapshot.replace(open) != open {
            self.open.set(open);
        }
        for command in commands {
            if let Command::Focus(SelectZone::Trigger) = command {
                let _ = self.trigger.focus();
            }
        }
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    if notify && self.open_source.controlled().is_none() {
                        self.notify_change(true);
                    }
                    self.list.focus_active();
                }
                PopupChange::Closed { reason, .. } => {
                    let lifecycle = lifecycle_close(reason);
                    if lifecycle {
                        self.suppress_reopen.set(true);
                    }
                    if notify && (self.open_source.controlled().is_none() || lifecycle) {
                        self.notify_change(false);
                    }
                }
                PopupChange::OpenRequested { .. } => {
                    self.notify_change(true);
                    self.sync_open();
                }
                PopupChange::DismissRequested { .. } => {
                    self.notify_change(false);
                    self.sync_open();
                }
                _ => {}
            }
        }
    }

    /// 把受控打开来源收敛到弹层栈；生命周期关闭后直到父级写回 `false`
    /// 才允许再次打开。
    fn sync_open(&self) {
        let Some(signal) = self.open_source.controlled() else {
            return;
        };
        let desired = signal.get();
        if self.suppress_reopen.get() {
            if !desired {
                self.suppress_reopen.set(false);
            }
            return;
        }
        if desired != self.is_open() {
            self.dispatch_set_open(desired);
        }
    }

    pub(crate) fn request_open(&self, open: bool) {
        if open {
            self.suppress_reopen.set(false);
        }
        // 受控打开请求在收敛前先提案。若父级仍持有旧的 true，`sync_open`
        // 会直接以 SetOpen 重开；这条提案保证父级仍收到每一次显式请求。
        if open && !self.is_open() && self.open_source.controlled().is_some() {
            self.notify_change(true);
            self.sync_open();
            return;
        }
        self.sync_open();
        if open == self.is_open() {
            return;
        }
        let id = self.id;
        if open {
            self.dispatch(PopupEvent::RequestOpen { id }, true);
        } else {
            self.dispatch(PopupEvent::RequestClose { id }, true);
        }
    }

    fn toggle(&self) {
        self.request_open(!self.is_open());
    }

    pub(crate) fn clear_selection(&self) {
        self.list.clear();
    }

    pub(crate) fn trigger_click(&self, event: &mut ClickEvent) {
        event.consume();
        self.sync_open();
        if self.list.is_disabled() {
            return;
        }
        self.toggle();
    }

    pub(crate) fn trigger_change(&self, event: &mut ChangeEvent) {
        event.consume();
        self.sync_open();
        let proposed = event.proposed();
        if proposed != self.is_open() {
            self.request_open(proposed);
        }
    }

    pub(crate) fn trigger_focus(&self, _event: &mut zenui_runtime::FocusEvent) {}

    pub(crate) fn trigger_key(&self, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        if modifiers.alt() {
            return;
        }
        self.sync_open();
        if self.is_open() {
            match event.key() {
                Key::Escape => {
                    event.consume();
                    self.dispatch(PopupEvent::Escape, true);
                }
                Key::Tab => {
                    self.dispatch(PopupEvent::FocusChanged { to: None }, true);
                }
                Key::ArrowUp
                | Key::ArrowDown
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
                | Key::Space
                | Key::Enter
                | Key::Character(_) => self.list.row_key(event),
                _ => {}
            }
            return;
        }
        if modifiers.control() || modifiers.meta() {
            return;
        }
        match event.key() {
            Key::Enter | Key::Space | Key::ArrowDown => {
                event.consume();
                if event.repeat() || self.list.is_disabled() {
                    return;
                }
                self.request_open(true);
            }
            Key::ArrowUp => {
                event.consume();
                if event.repeat() || self.list.is_disabled() {
                    return;
                }
                self.request_open(true);
                if self.is_open() {
                    self.list.move_active(
                        zenui_behavior::selection::SelectionMove::Last,
                        Modifiers::new(false, false, false, false),
                        1,
                    );
                }
            }
            Key::Delete | Key::Backspace if self.clearable => {
                event.consume();
                self.clear_selection();
            }
            _ => {}
        }
    }
}
