//! 菜单适配器：行为宿主、弹层栈、受控值与焦点落地的唯一组合点。
//!
//! 菜单行为拥有每层导航、子菜单路径、typeahead 与勾选状态；弹层栈拥有根
//! overlay 的 dismiss 顺序与关闭还焦点。适配器只做三件事：把视图事件翻译成
//! 行为事件，把行为/弹层命令落到元素引用与业务回调，以及在事件边界收敛
//! 受控值。它不渲染、不读取几何，也不合成第二套关闭路径。

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeOptions, ChangeReason, ChangeSource, Command,
    Controller, ControllerDiagnostic, ControllerSubscription, RuntimeClock, resolve_source,
};
use zenui_behavior::menu::{
    MenuBehavior, MenuConfig, MenuEvent, MenuItem as BehaviorMenuItem, MenuOwnership, MenuState,
    RadioGroup,
};
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_behavior::roving::RovingDirection;
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, FocusEvent, Key, KeyEvent, MountError, OpenObservation,
    PointerEvent, Read, Signal, element_ref, mount_cx, signal,
};

use super::entry::{MenuEntry, MenuGroup};
use super::options::{DropdownMenuOptions, MenuActivate, MenuChecked, MenuCheckedChange};
use super::options::{MenuDismiss, MenuOpen, MenuOpenChange, MenuOptions, MenuSelection};

/// 行为命令里的项身份；等于项在 `slots` 中的下标。
pub(crate) type MenuId = usize;

/// 根菜单 overlay 的命令目标；不命中任何项。
pub(crate) const ROOT: MenuId = usize::MAX;

/// 一个导航项的类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotKind {
    Action,
    Checkbox,
    Radio { group: u32 },
    Submenu,
}

/// 一个导航项的静态描述与元素引用。
pub(crate) struct Slot {
    pub(crate) path: Vec<usize>,
    pub(crate) index: usize,
    pub(crate) label: String,
    pub(crate) key: String,
    pub(crate) kind: SlotKind,
    pub(crate) disabled: bool,
    pub(crate) initial_checked: bool,
    pub(crate) shortcut: Option<String>,
    pub(crate) icon: Option<&'static str>,
    pub(crate) access_key: Option<char>,
    pub(crate) element: ElementRef,
    pub(crate) children: Vec<RenderEntry>,
    pub(crate) child_items: Vec<BehaviorMenuItem<MenuId>>,
}

impl Slot {
    pub(crate) fn is_checkable(&self) -> bool {
        matches!(self.kind, SlotKind::Checkbox | SlotKind::Radio { .. })
    }

    pub(crate) fn is_submenu(&self) -> bool {
        matches!(self.kind, SlotKind::Submenu)
    }

    pub(crate) fn parent_path(&self) -> &[usize] {
        &self.path[..self.path.len() - 1]
    }
}

/// 一层的渲染树。
pub(crate) enum RenderEntry {
    Item(usize),
    Separator,
    Group {
        label: String,
        entries: Vec<RenderEntry>,
    },
}

/// 渲染读取的轻量视图；只在小字段上建立响应式依赖。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MenuView {
    pub(crate) open: bool,
    pub(crate) path: Vec<usize>,
    pub(crate) active: Option<usize>,
    pub(crate) checked: Vec<bool>,
}

impl MenuView {
    fn capture(state: &MenuState<MenuId>, slots: &[Slot]) -> Self {
        Self {
            open: state.is_open(),
            path: state.path().to_vec(),
            active: state.active(),
            checked: slots
                .iter()
                .map(|slot| slot.is_checkable() && state.is_checked(&slot.path))
                .collect(),
        }
    }
}

/// 一次构建的中间结果。
pub(crate) struct Level {
    pub(crate) items: Vec<BehaviorMenuItem<MenuId>>,
    pub(crate) render: Vec<RenderEntry>,
}

struct Builder {
    slots: Vec<Slot>,
    keys: HashSet<String>,
    groups: HashMap<String, u32>,
}

impl Builder {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            keys: HashSet::new(),
            groups: HashMap::new(),
        }
    }

    fn unique_key(&mut self, key: &str) -> Result<(), MountError> {
        let key = key.trim();
        if key.is_empty() {
            return Err(MountError::Setup("a menu item key must not be empty"));
        }
        if !self.keys.insert(key.to_owned()) {
            return Err(MountError::Setup("menu item keys must be unique"));
        }
        Ok(())
    }

    fn group_id(&mut self, group: &str) -> u32 {
        let next = self.groups.len() as u32;
        *self.groups.entry(group.trim().to_owned()).or_insert(next)
    }

    fn require_label(label: &str) -> Result<(), MountError> {
        if label.trim().is_empty() {
            Err(MountError::Component("Menu"))
        } else {
            Ok(())
        }
    }

    fn require_icon(icon: Option<&'static str>) -> Result<(), MountError> {
        match icon {
            Some(name) if name.trim().is_empty() => Err(MountError::Component("Menu")),
            _ => Ok(()),
        }
    }

    fn require_access_key(key: Option<char>) -> Result<(), MountError> {
        match key {
            Some(key) if key.is_whitespace() => Err(MountError::Component("Menu")),
            _ => Ok(()),
        }
    }

    /// 构建一层：先收集槽位与渲染树，再按最终勾选值构造行为项。
    ///
    /// 单选项的初始勾选在同层同组内按声明顺序收敛，后声明的勾选项胜出，
    /// 与运行期 `SetChecked` 的应用顺序一致。
    fn level(&mut self, entries: &[MenuEntry], prefix: &[usize]) -> Result<Level, MountError> {
        let mut render = Vec::new();
        let mut nav = Vec::new();
        let mut radios = HashMap::new();
        self.collect(entries, prefix, &mut nav, &mut render, &mut radios)?;
        let items = nav.iter().map(|id| self.item(*id)).collect();
        Ok(Level { items, render })
    }

    fn collect(
        &mut self,
        entries: &[MenuEntry],
        prefix: &[usize],
        nav: &mut Vec<usize>,
        render: &mut Vec<RenderEntry>,
        radios: &mut HashMap<u32, usize>,
    ) -> Result<(), MountError> {
        for entry in entries {
            match entry {
                MenuEntry::Separator => render.push(RenderEntry::Separator),
                MenuEntry::Group(group) => {
                    let inner = self.group(group, prefix, nav, radios)?;
                    render.push(RenderEntry::Group {
                        label: group.label().to_owned(),
                        entries: inner,
                    });
                }
                MenuEntry::Action(item) => {
                    Self::require_label(item.label())?;
                    Self::require_icon(item.icon_name())?;
                    Self::require_access_key(item.access_key_char())?;
                    self.unique_key(item.key())?;
                    let index = nav.len();
                    let mut path = prefix.to_vec();
                    path.push(index);
                    let id = self.push(Slot {
                        path,
                        index,
                        label: item.label().to_owned(),
                        key: item.key().trim().to_owned(),
                        kind: SlotKind::Action,
                        disabled: item.is_disabled(),
                        initial_checked: false,
                        shortcut: item.shortcut_text().map(str::to_owned),
                        icon: item.icon_name(),
                        access_key: item.access_key_char(),
                        element: element_ref(),
                        children: Vec::new(),
                        child_items: Vec::new(),
                    });
                    nav.push(id);
                    render.push(RenderEntry::Item(id));
                }
                MenuEntry::Checkbox(item) => {
                    Self::require_label(item.label())?;
                    Self::require_icon(item.icon_name())?;
                    Self::require_access_key(item.access_key_char())?;
                    self.unique_key(item.key())?;
                    let index = nav.len();
                    let mut path = prefix.to_vec();
                    path.push(index);
                    let id = self.push(Slot {
                        path,
                        index,
                        label: item.label().to_owned(),
                        key: item.key().trim().to_owned(),
                        kind: SlotKind::Checkbox,
                        disabled: item.is_disabled(),
                        initial_checked: item.checked(),
                        shortcut: item.shortcut_text().map(str::to_owned),
                        icon: item.icon_name(),
                        access_key: item.access_key_char(),
                        element: element_ref(),
                        children: Vec::new(),
                        child_items: Vec::new(),
                    });
                    nav.push(id);
                    render.push(RenderEntry::Item(id));
                }
                MenuEntry::Radio(item) => {
                    Self::require_label(item.label())?;
                    Self::require_icon(item.icon_name())?;
                    Self::require_access_key(item.access_key_char())?;
                    self.unique_key(item.key())?;
                    let group = self.group_id(item.group());
                    let index = nav.len();
                    let mut path = prefix.to_vec();
                    path.push(index);
                    let checked = item.checked();
                    if checked && let Some(previous) = radios.insert(group, self.slots.len()) {
                        self.slots[previous].initial_checked = false;
                    }
                    let id = self.push(Slot {
                        path,
                        index,
                        label: item.label().to_owned(),
                        key: item.key().trim().to_owned(),
                        kind: SlotKind::Radio { group },
                        disabled: item.is_disabled(),
                        initial_checked: checked,
                        shortcut: item.shortcut_text().map(str::to_owned),
                        icon: item.icon_name(),
                        access_key: item.access_key_char(),
                        element: element_ref(),
                        children: Vec::new(),
                        child_items: Vec::new(),
                    });
                    nav.push(id);
                    render.push(RenderEntry::Item(id));
                }
                MenuEntry::Submenu(item) => {
                    Self::require_label(item.label())?;
                    Self::require_icon(item.icon_name())?;
                    Self::require_access_key(item.access_key_char())?;
                    self.unique_key(item.key())?;
                    let index = nav.len();
                    let mut path = prefix.to_vec();
                    path.push(index);
                    let id = self.push(Slot {
                        path: path.clone(),
                        index,
                        label: item.label().to_owned(),
                        key: item.key().trim().to_owned(),
                        kind: SlotKind::Submenu,
                        disabled: item.is_disabled(),
                        initial_checked: false,
                        shortcut: None,
                        icon: item.icon_name(),
                        access_key: item.access_key_char(),
                        element: element_ref(),
                        children: Vec::new(),
                        child_items: Vec::new(),
                    });
                    let child = self.level(item.entries(), &path)?;
                    self.slots[id].children = child.render;
                    self.slots[id].child_items = child.items;
                    nav.push(id);
                    render.push(RenderEntry::Item(id));
                }
            }
        }
        Ok(())
    }

    fn group(
        &mut self,
        group: &MenuGroup,
        prefix: &[usize],
        nav: &mut Vec<usize>,
        radios: &mut HashMap<u32, usize>,
    ) -> Result<Vec<RenderEntry>, MountError> {
        if group.label().trim().is_empty() {
            return Err(MountError::Component("Menu"));
        }
        let mut render = Vec::new();
        self.collect(group.entries(), prefix, nav, &mut render, radios)?;
        Ok(render)
    }

    fn push(&mut self, slot: Slot) -> usize {
        let id = self.slots.len();
        self.slots.push(slot);
        id
    }

    fn item(&mut self, id: MenuId) -> BehaviorMenuItem<MenuId> {
        let checked = self.slots[id].initial_checked;
        let disabled = self.slots[id].disabled;
        let label = self.slots[id].label.clone();
        let item = match self.slots[id].kind {
            SlotKind::Action => BehaviorMenuItem::action(id, label),
            SlotKind::Checkbox => BehaviorMenuItem::checkbox(id, label, checked),
            SlotKind::Radio { group } => {
                BehaviorMenuItem::radio(id, label, RadioGroup::new(group), checked)
            }
            SlotKind::Submenu => {
                let children = std::mem::take(&mut self.slots[id].child_items);
                BehaviorMenuItem::submenu(id, id, label, children)
            }
        };
        item.with_disabled(disabled)
    }
}

/// 弹层栈与根 overlay 标识；独立 `Menu` 没有这一层。
pub(crate) struct PopupWiring {
    stack: RefCell<PopupStack<ElementRef>>,
    id: PopupId,
}

/// 菜单实例的组合根。
pub(crate) struct MenuInner {
    controller: Controller<MenuInner>,
    pub(crate) view: Signal<MenuView>,
    /// 事件阶段之外的查询镜像；信号只能在安装 runtime 时读取。
    snapshot: RefCell<MenuView>,
    host: RefCell<BehaviorHost<Command<MenuId>, RuntimeClock>>,
    key: BehaviorKey<MenuBehavior<MenuId>>,
    pub(crate) slots: Vec<Slot>,
    pub(crate) roots: Vec<RenderEntry>,
    pub(crate) label: Option<Read<String>>,
    pub(crate) direction: RovingDirection,
    pub(crate) panel: ElementRef,
    trigger: Option<ElementRef>,
    open: MenuOpen,
    checked: MenuChecked,
    on_select: MenuActivate,
    on_checked: Option<MenuCheckedChange>,
    on_open_change: Option<MenuOpenChange>,
    on_dismiss: Option<MenuDismiss>,
    popup: Option<PopupWiring>,
    observation: RefCell<Option<OpenObservation>>,
    open_gate: crate::overlay_shell::OpenChangeGate,
    /// 关闭态由 `ArrowUp` 触发打开：在受控同步或异步打开提交时把活动项落到末项。
    pending_open_end: Cell<bool>,
    /// 受控关闭提案后父级尚未同步写回 `false`：保留弹层栈待消费关闭原因直到延迟写回或新操作到来。
    pending_async_close: Cell<bool>,
}

/// 菜单句柄：把宿主拥有的 dismiss 路由与查询接到已挂载实例。
///
/// `DropdownMenu` 把弹层栈的 dismiss 决策交给外层：只有拥有已提交场景与
/// 焦点位置的适配器知道按下或焦点落在菜单之外。句柄由行为内核 [`Controller`]
/// 驱动，在挂载时绑定实例、卸载时按代际令牌解绑，未挂载/已卸载时的写入无副作用
/// 并记录诊断，只读查询不告警。
///
/// `is_open`、`checked_keys` 与 `active_key` 读取最近一次提交的镜像，可在
/// 事件之外调用。打开/关闭、dismiss 路由与 `anchor_visibility` 读取受控
/// signal 或派发行为事件，必须像 `ElementRef` 能力一样在事件或任务交付
/// 处理器中调用；挂载、绑定求值与 cleanup 阶段会被拒绝。
#[derive(Clone)]
pub struct MenuHandle {
    controller: Controller<MenuInner>,
}

impl Default for MenuHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl MenuHandle {
    /// 创建未绑定句柄；组件挂载时绑定。
    pub fn new() -> Self {
        Self {
            controller: Controller::new("MenuHandle"),
        }
    }

    fn wire(&self, inner: &Rc<MenuInner>) -> Result<(), MountError> {
        let token = self.controller.attach(inner);
        let controller = self.controller.clone();
        let mut cx = mount_cx()?;
        cx.on_cleanup(move || {
            controller.detach(token);
        })?;
        Ok(())
    }

    /// 当前是否绑定到存活的组件实例。
    pub fn is_attached(&self) -> bool {
        self.controller.is_attached()
    }

    /// 取走未挂载、已卸载或目标失效时记录的控制器诊断。
    pub fn take_diagnostics(&self) -> Vec<ControllerDiagnostic> {
        self.controller.take_diagnostics()
    }

    /// 订阅句柄的绑定与状态通知；监听器随句柄跨重挂载存活。
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> ControllerSubscription {
        self.controller.subscribe(listener)
    }

    /// 程序化打开；受控打开值仍以父级 signal 为准。
    pub fn open(&self) {
        self.open_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源打开；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn open_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("open", |inner| {
            inner.request_open(true, reason, Some(source));
        });
    }

    /// 程序化关闭；受控打开值仍以父级 signal 为准。
    pub fn close(&self) {
        self.close_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源关闭；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn close_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("close", |inner| {
            inner.request_open(false, reason, Some(source));
        });
    }

    /// 根菜单是否已提交为打开。
    pub fn is_open(&self) -> bool {
        self.controller.read(MenuInner::is_open).unwrap_or(false)
    }

    /// 指针按下落在所有菜单表面之外。
    pub fn outside_press(&self) {
        self.controller.write("outside_press", |inner| {
            inner.dismiss_with_source(PopupEvent::OutsidePress { hit: None }, None);
        });
    }

    /// 指针按下落在所有菜单表面之外并携带输入来源。
    pub fn outside_press_with_source(&self, source: ChangeSource) {
        self.controller.write("outside_press", |inner| {
            inner.dismiss_with_source(PopupEvent::OutsidePress { hit: None }, Some(source));
        });
    }

    /// 焦点移动到菜单子树之外。
    pub fn focus_left(&self) {
        self.controller.write("focus_left", |inner| {
            inner.dismiss_with_source(PopupEvent::FocusChanged { to: None }, None);
        });
    }

    /// 焦点移动到菜单子树之外并携带焦点移动来源。
    pub fn focus_left_with_source(&self, source: ChangeSource) {
        self.controller.write("focus_left", |inner| {
            inner.dismiss_with_source(PopupEvent::FocusChanged { to: None }, Some(source));
        });
    }

    /// 锚点在已提交场景里的可见性；`false` 按锚点隐藏关闭。
    pub fn anchor_visibility(&self, visible: bool) {
        self.controller.write("anchor_visibility", |inner| {
            inner.anchor_visibility(visible);
        });
    }

    /// 窗口隐藏：生命周期原因强制关闭，受控值不会把它重新打开。
    pub fn window_hidden(&self) {
        self.controller.write("window_hidden", |inner| {
            inner.dismiss_with_source(PopupEvent::WindowHidden, None);
        });
    }

    /// 窗口关闭：生命周期原因强制关闭。
    pub fn window_closed(&self) {
        self.controller.write("window_closed", |inner| {
            inner.dismiss_with_source(PopupEvent::WindowClosed, None);
        });
    }

    /// 已提交的勾选键集合，按项声明顺序。
    pub fn checked_keys(&self) -> Vec<String> {
        self.controller
            .read(MenuInner::checked_keys)
            .unwrap_or_default()
    }

    /// 当前活动项（最深打开层）的稳定键。
    pub fn active_key(&self) -> Option<String> {
        self.controller
            .read(|inner| {
                let state = inner.state()?;
                let active = state.active()?;
                let slots = inner.slots_at_level(state.path())?;
                slots.get(active).map(|slot| slot.key.clone())
            })
            .flatten()
    }
}

/// 在挂载期把受控勾选值播种进初始状态。
///
/// 初始打开的菜单没有后续事件可供边界收敛，必须在创建响应式视图之前把
/// `SetChecked` 直接送进行为宿主；此时只改状态，不触发信号写入。
fn seed_checked(
    host: &mut BehaviorHost<Command<MenuId>, RuntimeClock>,
    key: &BehaviorKey<MenuBehavior<MenuId>>,
    slots: &[Slot],
    checked: &MenuChecked,
) {
    let Some(signal) = checked.controlled() else {
        return;
    };
    let keys = signal.get();
    for slot in slots {
        if !slot.is_checkable() {
            continue;
        }
        let current = host
            .state(key)
            .is_some_and(|state| state.is_checked(&slot.path));
        let desired = keys.iter().any(|key| key == &slot.key);
        if current != desired {
            host.dispatch(
                key,
                MenuEvent::SetChecked {
                    path: slot.path.clone(),
                    checked: desired,
                },
            );
        }
    }
}

/// 构建菜单并返回组合根。
pub(crate) fn mount_menu(
    entries: &[MenuEntry],
    on_select: MenuActivate,
    options: &MenuOptions,
    handle: &MenuHandle,
) -> Result<Rc<MenuInner>, MountError> {
    let mut builder = Builder::new();
    let level = builder.level(entries, &[])?;
    let behavior = MenuBehavior::new(ROOT, level.items).with_config(
        MenuConfig::new()
            .direction(options.direction)
            .wrap(options.wrap)
            .typeahead_timeout(options.typeahead_timeout)
            .ownership(MenuOwnership::Controlled)
            .focus_return(false)
            .close_on_activate(false)
            .initially_open(true),
    );
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let key = host
        .start(behavior)
        .map_err(|_| MountError::Setup("menu behavior host is stopped or exhausted"))?;
    seed_checked(&mut host, &key, &builder.slots, &options.checked);
    let state = host
        .state(&key)
        .ok_or(MountError::Setup("menu behavior state is missing"))?;
    let captured = MenuView::capture(state, &builder.slots);
    let view = signal(captured.clone());
    let inner = Rc::new(MenuInner {
        controller: handle.controller.clone(),
        view,
        snapshot: RefCell::new(captured),
        host: RefCell::new(host),
        key,
        slots: builder.slots,
        roots: level.render,
        label: options.label.clone(),
        direction: options.direction,
        panel: element_ref(),
        trigger: None,
        open: MenuOpen::Uncontrolled(true),
        checked: options.checked.clone(),
        on_select,
        on_checked: options.on_checked.clone(),
        on_open_change: None,
        on_dismiss: options.on_dismiss.clone(),
        popup: None,
        observation: RefCell::new(None),
        open_gate: crate::overlay_shell::OpenChangeGate::new(),
        pending_open_end: Cell::new(false),
        pending_async_close: Cell::new(false),
    });
    handle.wire(&inner)?;
    Ok(inner)
}

/// 构建下拉菜单：trigger、根 overlay 与同一份菜单组合。
pub(crate) fn mount_dropdown(
    entries: &[MenuEntry],
    on_select: MenuActivate,
    options: &DropdownMenuOptions,
    handle: &MenuHandle,
) -> Result<Rc<MenuInner>, MountError> {
    let menu = &options.menu;
    let initial_open = options.open.initial();
    let mut builder = Builder::new();
    let level = builder.level(entries, &[])?;
    let behavior = MenuBehavior::new(ROOT, level.items).with_config(
        MenuConfig::new()
            .direction(menu.direction)
            .wrap(menu.wrap)
            .typeahead_timeout(menu.typeahead_timeout)
            .ownership(MenuOwnership::Controlled)
            .focus_return(false)
            .close_on_activate(options.close_on_activate)
            .initially_open(initial_open),
    );
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let key = host
        .start(behavior)
        .map_err(|_| MountError::Setup("menu behavior host is stopped or exhausted"))?;
    if initial_open {
        seed_checked(&mut host, &key, &builder.slots, &menu.checked);
    }
    let state = host
        .state(&key)
        .ok_or(MountError::Setup("menu behavior state is missing"))?;
    let captured = MenuView::capture(state, &builder.slots);
    let view = signal(captured.clone());
    let trigger = element_ref();
    let panel = element_ref();
    let ownership = if options.open.controlled().is_some() {
        PopupOwnership::Controlled
    } else {
        PopupOwnership::Uncontrolled
    };
    let mut stack = PopupStack::new();
    let id = stack
        .register(
            PopupConfig::new(panel)
                .with_trigger(trigger)
                .with_ownership(ownership)
                .with_focus_restore(FocusRestore::Trigger),
        )
        .map_err(|_| MountError::Setup("the dropdown popup registration is exhausted"))?;
    let inner = Rc::new(MenuInner {
        controller: handle.controller.clone(),
        view,
        snapshot: RefCell::new(captured),
        host: RefCell::new(host),
        key,
        slots: builder.slots,
        roots: level.render,
        label: menu.label.clone(),
        direction: menu.direction,
        panel,
        trigger: Some(trigger),
        open: options.open.clone(),
        checked: menu.checked.clone(),
        on_select,
        on_checked: menu.on_checked.clone(),
        on_open_change: options.on_open_change.clone(),
        on_dismiss: None,
        popup: Some(PopupWiring {
            stack: RefCell::new(stack),
            id,
        }),
        observation: RefCell::new(None),
        open_gate: crate::overlay_shell::OpenChangeGate::new(),
        pending_open_end: Cell::new(false),
        pending_async_close: Cell::new(false),
    });
    handle.wire(&inner)?;
    if initial_open {
        // 初始打开是挂载声明而不是用户意图；受控弹层在初始状态没有失效
        // 记忆，一次同步即可建立根层。
        inner.sync_menu_open(true, ChangeReason::Imperative);
    }
    if let Some(signal) = inner.open.controlled() {
        let weak = Rc::downgrade(&inner);
        let observation = cx.observe_open(Read::from(signal), move |open| {
            if let Some(inner) = weak.upgrade() {
                inner.observed_source(open);
            }
        })?;
        *inner.observation.borrow_mut() = Some(observation);
    }
    Ok(inner)
}

impl MenuInner {
    pub(crate) fn trigger(&self) -> Option<ElementRef> {
        self.trigger
    }

    /// 是否有根 popup；裸 Menu 只渲染宿主 overlay 内的面板。
    pub(crate) const fn has_root_popup(&self) -> bool {
        self.popup.is_some()
    }

    fn state(&self) -> Option<MenuState<MenuId>> {
        self.host.borrow().state(&self.key).cloned()
    }

    fn current_view(&self) -> MenuView {
        self.snapshot.borrow().clone()
    }

    pub(crate) fn is_open(&self) -> bool {
        self.snapshot.borrow().open
    }

    fn depth(&self) -> usize {
        self.snapshot.borrow().path.len()
    }

    fn now(&self) -> std::time::Duration {
        self.host.borrow().now()
    }

    fn refresh_view(&self) {
        let Some(state) = self.state() else {
            return;
        };
        let view = MenuView::capture(&state, &self.slots);
        let changed = {
            let mut snapshot = self.snapshot.borrow_mut();
            let changed = *snapshot != view;
            *snapshot = view.clone();
            changed
        };
        self.view.set(view);
        if changed {
            self.controller.notify();
        }
    }

    /// 派发一个行为事件，并按需收敛受控值。
    fn dispatch(&self, event: MenuEvent<MenuId>) {
        self.dispatch_with_source(event, None);
    }

    fn dispatch_with_source(&self, event: MenuEvent<MenuId>, source: Option<ChangeSource>) {
        if !self.sync_open_unless_preempted() {
            return;
        }
        self.sync_checked();
        self.dispatch_raw_with_source(event, source);
    }

    fn dispatch_raw(&self, event: MenuEvent<MenuId>) {
        self.dispatch_raw_with_source(event, None);
    }

    fn dispatch_raw_with_source(&self, event: MenuEvent<MenuId>, source: Option<ChangeSource>) {
        let before = {
            let view = self.snapshot.borrow();
            (view.path.clone(), view.active)
        };
        let (changed, commands) = {
            let mut host = self.host.borrow_mut();
            let report = host.dispatch(&self.key, event);
            (report.state_changed(), report.into_commands())
        };
        if changed {
            self.refresh_view();
        }
        self.apply_commands(commands, source);
        if changed {
            self.focus_active_if_moved(before);
        }
    }

    /// 活动项随状态移动时把焦点落到它上面。
    ///
    /// roving 自身的移动已经发出 `Focus`；这里补齐关闭子菜单后回到父项、
    /// 以及受控同步改变活动项这类没有显式焦点命令的边沿。菜单关闭时不动
    /// 焦点，关闭后的归属由弹层栈或面板所有者决定。
    fn focus_active_if_moved(&self, before: (Vec<usize>, Option<usize>)) {
        let view = self.current_view();
        if !view.open || (view.path.clone(), view.active) == before {
            return;
        }
        let Some(active) = view.active else {
            return;
        };
        if let Some(slots) = self.slots_at_level(&view.path)
            && let Some(slot) = slots.get(active)
        {
            let _ = slot.element.focus();
        }
    }

    fn apply_commands(&self, commands: Vec<Command<MenuId>>, source: Option<ChangeSource>) {
        for command in commands {
            match command {
                Command::Focus(target) => {
                    if let Some(slot) = self.slots.get(target) {
                        let _ = slot.element.focus();
                    }
                }
                Command::Activate { target, reason } => self.activated(target, reason, source),
                // 根关闭命令带着引起它的那次输入的原因（项激活、Escape、
                // 父层关闭）与来源；这里不能把它换成程序化原因。
                Command::Close { target, reason } if target == ROOT => {
                    self.request_open(false, reason, source)
                }
                // 子菜单 overlay 的开关由已提交的路径驱动；根 Open 意图由
                // request_open 直接提交，二者都不需要第二套命令处理。
                Command::Open { .. } | Command::Close { .. } => {}
                _ => {}
            }
        }
    }

    fn sync_open(&self) {
        let Some(signal) = self.open.controlled() else {
            return;
        };
        let desired = signal.get();
        self.sync_menu_open(desired, ChangeReason::Imperative);
    }

    fn observed_source(&self, open: bool) {
        if open
            && self.pending_async_close.get()
            && self
                .popup
                .as_ref()
                .is_some_and(|popup| popup.stack.borrow().is_open(popup.id))
        {
            return;
        }
        self.pending_async_close.set(false);
        if !open {
            self.pending_open_end.set(false);
        }
        self.sync_menu_open(open, ChangeReason::Imperative);
    }

    fn request_observation(&self) {
        if let Ok(slot) = self.observation.try_borrow()
            && let Some(observation) = slot.as_ref()
        {
            observation.request();
        }
    }

    /// 用根弹层的有效状态收敛菜单行为；返回最终打开值。
    fn sync_menu_open(&self, desired: bool, reason: ChangeReason) -> bool {
        let effective = self.sync_popup(desired, reason);
        if effective != self.is_open() {
            self.apply_menu_open(effective);
        }
        effective
    }

    fn sync_checked(&self) {
        let Some(signal) = self.checked.controlled() else {
            return;
        };
        if !self.is_open() {
            return;
        }
        let keys = signal.get();
        self.apply_checked_keys(&keys);
    }

    fn preserve_pending_async_close(&self) -> bool {
        self.pending_async_close.get()
            && self
                .popup
                .as_ref()
                .is_some_and(|popup| popup.stack.borrow().is_open(popup.id))
            && self.open.controlled().is_some_and(Signal::get)
    }

    fn sync_open_unless_preempted(&self) -> bool {
        if self.open.controlled().is_none() {
            return true;
        }
        self.pending_async_close.set(false);
        let gate_before = self.open_gate.generation();
        self.sync_open();
        if !self.is_open() {
            self.pending_open_end.set(false);
        }
        self.open_gate.generation() == gate_before
    }

    /// 提交或提案一次打开值；回调先于提交运行，`cancel()` 在非受控下阻止提交，
    /// 在受控下撤回本次提案。
    pub(crate) fn request_open(
        &self,
        open: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) {
        self.request_open_with_end(open, reason, source, false);
    }

    fn request_open_with_end(
        &self,
        open: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
        open_at_end: bool,
    ) {
        let controlled = self.open.controlled().is_some();
        if controlled && !self.sync_open_unless_preempted() {
            return;
        }
        if !open && !self.is_open() {
            self.pending_open_end.set(false);
            self.open_gate.note_noop_target(false);
            if controlled {
                self.request_observation();
            }
            return;
        }
        if !controlled && open == self.is_open() {
            self.pending_open_end.set(false);
            self.open_gate.note_noop_target(open);
            return;
        }
        // 与其余锚定弹层保持一致：锚点不可见等前置条件阻止打开时不提前触发 `on_open_change(true)`。
        if open && let Some(popup) = &self.popup {
            let mut dry = popup.stack.borrow().clone();
            let id = popup.id;
            dry.apply(PopupEvent::NoteOpenIntent { id });
            dry.apply(PopupEvent::SyncOpen {
                id,
                open: true,
                reason,
            });
            if !dry.is_open(id) {
                self.pending_open_end.set(false);
                self.open_gate.note_noop_target(true);
                if controlled {
                    self.request_observation();
                }
                return;
            }
        }
        let Some(scope) = self.open_gate.enter(open) else {
            return;
        };
        self.pending_open_end
            .set(open && open_at_end && !self.is_open());
        let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
        let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
        if let Some(handler) = &self.on_open_change {
            handler.call(open, details.clone());
        }
        let superseded = scope.is_superseded();
        drop(scope);
        if superseded {
            return;
        }
        if details.is_canceled() {
            self.pending_open_end.set(false);
            self.pending_async_close.set(false);
            // 清除行为层的 `pending_open`，避免下一次相同请求被去重吞掉。
            self.dispatch_raw(MenuEvent::SetOpen(self.is_open()));
            if controlled {
                self.sync_open();
                self.request_observation();
            }
            return;
        }
        if open && let Some(popup) = &self.popup {
            // 记录失效后的新意图；最终值仍由受控 signal 或本地值决定。
            let id = popup.id;
            popup
                .stack
                .borrow_mut()
                .apply(PopupEvent::NoteOpenIntent { id });
        }
        let desired = match self.open.controlled() {
            Some(signal) => signal.get(),
            None => open,
        };
        if controlled && !open && desired {
            if let Some(popup) = &self.popup
                && popup.stack.borrow().is_open(popup.id)
            {
                let update = popup.stack.borrow_mut().apply(PopupEvent::RequestClose {
                    id: popup.id,
                    reason,
                });
                self.apply_popup_commands(update);
                self.pending_async_close.set(true);
            }
            // 父级尚未同步关闭时清掉行为层的 `pending_open`，保持打开期间菜单仍可交互。
            self.dispatch_raw(MenuEvent::SetOpen(self.is_open()));
            self.request_observation();
            return;
        }
        self.pending_async_close.set(false);
        self.sync_menu_open(desired, reason);
        if !controlled && !self.is_open() {
            self.pending_open_end.set(false);
        }
        if controlled {
            self.request_observation();
        }
    }

    /// 只更新菜单行为状态；根弹层的开合与失效记忆由 `sync_menu_open` 管理。
    fn apply_menu_open(&self, open: bool) {
        if open != self.is_open() {
            self.dispatch_raw(MenuEvent::SetOpen(open));
            if open {
                self.sync_checked();
                if self.pending_open_end.replace(false) {
                    self.dispatch_raw(MenuEvent::Key(Key::End));
                }
            } else {
                self.pending_open_end.set(false);
            }
        }
    }

    /// 同步根弹层并返回它的有效打开值；窗口框架/裸菜单没有弹层时直接取
    /// 期望值。
    fn sync_popup(&self, open: bool, reason: ChangeReason) -> bool {
        let Some(popup) = &self.popup else {
            return open;
        };
        let update = popup.stack.borrow_mut().apply(PopupEvent::SyncOpen {
            id: popup.id,
            open,
            reason,
        });
        self.apply_popup_commands(update);
        popup.stack.borrow().is_open(popup.id)
    }

    fn dismiss_with_source(&self, event: PopupEvent, source: Option<ChangeSource>) {
        let Some(popup) = &self.popup else {
            return;
        };
        let is_lifecycle_event = matches!(
            event,
            PopupEvent::WindowHidden
                | PopupEvent::WindowClosed
                | PopupEvent::AnchorLost { .. }
                | PopupEvent::AnchorVisibility { .. }
        );
        if !is_lifecycle_event && !self.sync_open_unless_preempted() {
            return;
        }
        let preview_reason = {
            let mut dry = popup.stack.borrow().clone();
            let (_, changes) = dry.apply(event).into_parts();
            changes.into_iter().find_map(|change| match change {
                PopupChange::Closed { reason, .. }
                | PopupChange::DismissRequested { reason, .. } => Some(reason),
                _ => None,
            })
        };
        let Some(reason) = preview_reason else {
            if !self.is_open()
                && matches!(
                    event,
                    PopupEvent::WindowHidden
                        | PopupEvent::WindowClosed
                        | PopupEvent::AnchorLost { .. }
                        | PopupEvent::AnchorVisibility { visible: false, .. }
                )
            {
                self.pending_open_end.set(false);
                self.pending_async_close.set(false);
            }
            self.open_gate.note_noop_event(event);
            let update = popup.stack.borrow_mut().apply(event);
            self.apply_popup_commands(update);
            return;
        };
        if reason == ChangeReason::Imperative {
            let update = popup.stack.borrow_mut().apply(event);
            self.apply_popup_commands(update);
            return;
        }
        let lifecycle = matches!(
            reason,
            ChangeReason::TriggerUnmounted
                | ChangeReason::WindowClosed
                | ChangeReason::WindowHidden
                | ChangeReason::AnchorLost
                | ChangeReason::AnchorHidden
        );
        if lifecycle {
            self.pending_open_end.set(false);
            self.pending_async_close.set(false);
            let update = popup.stack.borrow_mut().apply(event);
            self.apply_popup_commands(update);
            // 先提交菜单关闭态再通知生命周期回调，确保回调内 `is_open()` 已反映关闭且重入打开不会被旧状态覆盖。
            self.apply_menu_open(false);
            let details = ChangeDetails::new(reason, resolve_source(reason, None, None));
            if let Some(handler) = &self.on_open_change {
                handler.call(false, details);
            }
            return;
        }
        let controlled = self.open.controlled().is_some();
        let Some(scope) = self.open_gate.enter(false) else {
            return;
        };
        let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
        let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
        if let Some(handler) = &self.on_open_change {
            handler.call(false, details.clone());
        }
        let superseded = scope.is_superseded();
        drop(scope);
        if superseded {
            return;
        }
        if details.is_canceled() {
            self.pending_async_close.set(false);
            if controlled {
                self.sync_open();
                self.request_observation();
            }
            return;
        }
        let update = popup.stack.borrow_mut().apply(event);
        self.apply_popup_commands(update);
        if let Some(signal) = self.open.controlled() {
            // 受控弹层只记录了关闭提案，尚未关闭也未归还焦点；父级立即写 `false`
            // 时立刻提交关闭与焦点恢复，保持 `true` 时保留待消费原因等待延迟写回。
            let desired = signal.get();
            if desired && popup.stack.borrow().is_open(popup.id) {
                self.pending_async_close.set(true);
            } else {
                self.pending_async_close.set(false);
                self.sync_menu_open(desired, reason);
            }
            self.request_observation();
        } else {
            self.apply_menu_open(false);
        }
    }

    /// 窗口隐藏/关闭：有根弹层时交给弹层栈关闭根菜单；裸 Menu 只收束
    /// 自身子菜单与瞬态，不改变宿主容器决定的内联可见性。
    pub(crate) fn window_hidden(&self) {
        if self.popup.is_some() {
            self.dismiss_with_source(PopupEvent::WindowHidden, None);
        } else {
            self.collapse_submenus(ChangeReason::WindowHidden);
        }
    }

    pub(crate) fn window_closed(&self) {
        if self.popup.is_some() {
            self.dismiss_with_source(PopupEvent::WindowClosed, None);
        } else {
            self.collapse_submenus(ChangeReason::WindowClosed);
        }
    }

    fn collapse_submenus(&self, reason: ChangeReason) {
        if !self.snapshot.borrow().path.is_empty() {
            self.dispatch_raw(MenuEvent::CloseSubmenuPath {
                path: Vec::new(),
                reason,
            });
        }
    }

    pub(crate) fn handle_anchor_visibility(&self, visible: bool) {
        self.anchor_visibility(visible);
    }

    pub(crate) fn handle_anchor_lost(&self) {
        if let Some(popup) = &self.popup {
            let id = popup.id;
            self.dismiss_with_source(PopupEvent::AnchorLost { id }, None);
        }
    }

    /// 子菜单锚点不可见：关闭该层及后代，保持父层。
    pub(crate) fn submenu_anchor_visibility(&self, id: MenuId, visible: bool) {
        if visible {
            return;
        }
        let path = self.slots.get(id).map(|slot| slot.path.clone());
        if let Some(path) = path {
            self.dispatch_raw(MenuEvent::CloseSubmenuPath {
                path,
                reason: ChangeReason::AnchorHidden,
            });
        }
    }

    pub(crate) fn submenu_anchor_lost(&self, id: MenuId) {
        let path = self.slots.get(id).map(|slot| slot.path.clone());
        if let Some(path) = path {
            self.dispatch_raw(MenuEvent::CloseSubmenuPath {
                path,
                reason: ChangeReason::AnchorLost,
            });
        }
    }

    fn anchor_visibility(&self, visible: bool) {
        if let Some(popup) = &self.popup {
            let id = popup.id;
            self.dismiss_with_source(PopupEvent::AnchorVisibility { id, visible }, None);
        }
    }

    fn apply_popup_commands(&self, update: PopupUpdate<ElementRef>) {
        #[cfg(test)]
        crate::test_seam::record(&update);
        let (commands, _) = update.into_parts();
        for command in commands {
            if let Command::Focus(target) = command {
                let _ = target.focus();
            }
        }
    }

    pub(crate) fn toggle(&self, reason: ChangeReason, source: Option<ChangeSource>) {
        if !self.sync_open_unless_preempted() {
            return;
        }
        self.request_open(!self.is_open(), reason, source);
    }

    fn escape_root(&self, source: Option<ChangeSource>) {
        if self.popup.is_some() {
            self.dismiss_with_source(PopupEvent::Escape, source);
        } else if let Some(handler) = &self.on_dismiss {
            handler.call();
        }
    }

    fn close_for_focus_move(&self, source: Option<ChangeSource>) {
        if self.popup.is_some() {
            self.dismiss_with_source(PopupEvent::FocusChanged { to: None }, source);
            return;
        }
        while self.depth() > 0 {
            let before = self.depth();
            self.dispatch_raw(MenuEvent::Key(Key::Escape));
            if self.depth() >= before {
                break;
            }
        }
    }

    pub(crate) fn item_key(&self, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        if modifiers.control() || modifiers.alt() || modifiers.meta() {
            return;
        }
        match event.key() {
            Key::Escape => {
                if self.depth() > 0 || self.popup.is_some() || self.on_dismiss.is_some() {
                    event.consume();
                }
                if self.depth() > 0 {
                    self.dispatch(MenuEvent::Key(Key::Escape));
                } else {
                    self.escape_root(Some(ChangeSource::Keyboard));
                }
            }
            Key::Enter | Key::Space => {
                event.consume();
                if !event.repeat() {
                    self.dispatch_with_source(
                        MenuEvent::Key(event.key()),
                        Some(ChangeSource::Keyboard),
                    );
                }
            }
            Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End => {
                event.consume();
                self.dispatch(MenuEvent::Key(event.key()));
            }
            Key::Tab => self.close_for_focus_move(Some(ChangeSource::Keyboard)),
            Key::Character(character) if !character.is_whitespace() => {
                event.consume();
                let now = self.now();
                self.dispatch(MenuEvent::Text {
                    text: character.to_string(),
                    now,
                });
            }
            _ => {}
        }
    }

    pub(crate) fn trigger_key(&self, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        if modifiers.control() || modifiers.alt() || modifiers.meta() {
            return;
        }
        match event.key() {
            Key::Enter | Key::Space | Key::ArrowDown | Key::ArrowUp => {
                event.consume();
                if event.repeat() {
                    return;
                }
                let arrow_up = event.key() == Key::ArrowUp;
                self.request_open_with_end(
                    true,
                    ChangeReason::TriggerPress,
                    Some(ChangeSource::Keyboard),
                    arrow_up,
                );
            }
            _ => {}
        }
    }

    pub(crate) fn activate(&self, id: MenuId, source: Option<ChangeSource>) {
        self.dispatch_with_source(
            MenuEvent::ActivatePath {
                path: self.slots[id].path.clone(),
            },
            source,
        );
    }

    pub(crate) fn hover(&self, id: MenuId) {
        let event = MenuEvent::Hover {
            path: self.slots[id].path.clone(),
        };
        if self.preserve_pending_async_close() {
            // 受控关闭提案待异步写回期间，被动悬停只更新高亮，不以同值 `SyncOpen(true)` 清掉关闭原因。
            self.sync_checked();
            self.dispatch_raw_with_source(event, None);
        } else {
            self.dispatch(event);
        }
    }

    fn collapse_submenu(&self, id: MenuId) {
        let path = &self.slots[id].path;
        let keep = path.len();
        loop {
            let view = self.current_view();
            if !view.path.starts_with(path) || view.path.len() <= keep {
                return;
            }
            let before = view.path.len();
            self.dispatch(MenuEvent::Key(Key::Escape));
            if self.current_view().path.len() >= before {
                return;
            }
        }
    }

    pub(crate) fn submenu_changed(&self, id: MenuId, proposed: bool) {
        let expanded = self.current_view().path.starts_with(&self.slots[id].path);
        if proposed == expanded {
            return;
        }
        if proposed {
            self.dispatch(MenuEvent::ActivatePath {
                path: self.slots[id].path.clone(),
            });
        } else {
            self.collapse_submenu(id);
        }
    }

    pub(crate) fn checkable_changed(
        &self,
        id: MenuId,
        proposed: bool,
        source: Option<ChangeSource>,
    ) {
        if matches!(self.slots[id].kind, SlotKind::Radio { .. }) && !proposed {
            return;
        }
        self.dispatch_with_source(
            MenuEvent::ActivatePath {
                path: self.slots[id].path.clone(),
            },
            source,
        );
    }

    fn slots_at_level(&self, path: &[usize]) -> Option<Vec<&Slot>> {
        let mut level: Vec<&Slot> = self
            .slots
            .iter()
            .filter(|slot| slot.parent_path() == path)
            .collect();
        level.sort_by_key(|slot| slot.index);
        Some(level)
    }

    pub(crate) fn checked_keys(&self) -> Vec<String> {
        let view = self.current_view();
        self.slots
            .iter()
            .enumerate()
            .filter(|(id, slot)| slot.is_checkable() && view.checked.get(*id) == Some(&true))
            .map(|(_, slot)| slot.key.clone())
            .collect()
    }

    fn activated(&self, id: MenuId, reason: ChangeReason, source: Option<ChangeSource>) {
        let Some(slot) = self.slots.get(id) else {
            return;
        };
        self.on_select
            .call(MenuSelection::new(slot.key.clone(), slot.label.clone()));
        if !slot.is_checkable() {
            return;
        }
        let proposed = self.propose_checked(id);
        if proposed == self.checked_keys() {
            return;
        }
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        if let Some(handler) = &self.on_checked {
            handler.call(proposed.clone(), details.clone());
        }
        if details.is_canceled() {
            if self.checked.controlled().is_some() {
                self.sync_checked();
            }
            return;
        }
        match self.checked.controlled() {
            Some(_) => self.sync_checked(),
            None => self.apply_checked_keys(&proposed),
        }
    }

    /// 激活之后的勾选键集合：复选项翻转，单选项按同层同组互斥。
    fn propose_checked(&self, id: MenuId) -> Vec<String> {
        let target = &self.slots[id];
        let current = self.checked_keys();
        let mut proposed = Vec::new();
        for slot in &self.slots {
            if !slot.is_checkable() {
                continue;
            }
            let on = match target.kind {
                SlotKind::Checkbox => {
                    if slot.key == target.key {
                        !current.contains(&slot.key)
                    } else {
                        current.contains(&slot.key)
                    }
                }
                SlotKind::Radio { group } => {
                    if slot.parent_path() == target.parent_path()
                        && matches!(slot.kind, SlotKind::Radio { group: other } if other == group)
                    {
                        slot.key == target.key
                    } else {
                        current.contains(&slot.key)
                    }
                }
                _ => current.contains(&slot.key),
            };
            if on {
                proposed.push(slot.key.clone());
            }
        }
        proposed
    }

    fn apply_checked_keys(&self, keys: &[String]) {
        if !self.is_open() {
            return;
        }
        for (id, slot) in self.slots.iter().enumerate() {
            if !slot.is_checkable() {
                continue;
            }
            let desired = keys.iter().any(|key| key == &slot.key);
            let current = self
                .snapshot
                .borrow()
                .checked
                .get(id)
                .copied()
                .unwrap_or(false);
            if desired != current {
                self.dispatch_raw(MenuEvent::SetChecked {
                    path: slot.path.clone(),
                    checked: desired,
                });
            }
        }
    }
}

// 视图需要用到的路由入口。
impl MenuInner {
    pub(crate) fn on_item_click(&self, event: &mut ClickEvent, id: MenuId) {
        event.consume();
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        self.activate(id, source);
    }

    pub(crate) fn on_item_pointer_enter(&self, _event: &mut PointerEvent, id: MenuId) {
        self.hover(id);
    }

    pub(crate) fn on_item_focus(&self, _event: &mut FocusEvent) {}

    pub(crate) fn on_item_change(&self, event: &mut ChangeEvent, id: MenuId) {
        let proposed = event.proposed();
        let source = Some(ChangeSource::of_input(event.source(), None));
        event.consume();
        match self.slots[id].kind {
            SlotKind::Submenu => self.submenu_changed(id, proposed),
            SlotKind::Checkbox | SlotKind::Radio { .. } => {
                self.checkable_changed(id, proposed, source)
            }
            SlotKind::Action => {}
        }
    }

    pub(crate) fn on_trigger_click(&self, event: &mut ClickEvent) {
        event.consume();
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        self.toggle(ChangeReason::TriggerPress, source);
    }
}

impl crate::overlay_shell::AnchoredFacts for Rc<MenuInner> {
    fn anchor_visible(&self, visible: bool) {
        self.handle_anchor_visibility(visible);
    }

    fn anchor_lost(&self) {
        self.handle_anchor_lost();
    }
}
