//! combobox 适配器：可编辑输入、过滤视图与锚定 listbox 弹层的组合点。
//!
//! 文本编辑仍属于运行时的 `text-input` 编辑器；可见项、active 与已提交
//! 选择分别属于过滤视图、C03 roving 与 C04 选择模型；打开/关闭阶段、
//! dismiss 原因与焦点恢复属于 C05 的 `PopupStack`。适配器只把输入、行与
//! 弹层事件翻译成这些行为事件，并在事件边界收敛受控文本、受控选择与受控
//! 打开值。它不渲染，也不读取几何。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeOptions, ChangeReason, ChangeSource, Command,
    Controller, ControllerDiagnostic, ControllerSubscription, RuntimeClock, resolve_source,
};
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_behavior::roving::{
    RovingAxis, RovingBehavior, RovingConfig, RovingDirection, RovingEvent, RovingItem,
};
use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionMove, SelectionOutcome,
};
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, ElementRefError, InputEvent, Key, KeyEvent, Memo,
    MountError, OpenObservation, Read, Signal, Typeahead, element_ref, memo, mount_cx, signal,
};
use zenui_style::Length;
use zenui_view::{ChangeSubject, Modifiers};

use super::options::{
    ComboboxFilter, ComboboxInputHandler, ComboboxMatches, ComboboxOpen, ComboboxOpenChange,
    ComboboxOptions, ComboboxSelectHandler,
};
use crate::field::FieldContext;
use crate::listbox::controller::{Built, OptionSlot, RenderEntry, build};
use crate::listbox::{ListEntry, ListSelection};

/// 弹层栈里的两个命令目标。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Zone {
    /// 输入框；关闭时的焦点恢复目标。
    Input,
    /// 弹层列表。
    Panel,
}

/// 一次提交把文本当作自由值还是选项选择。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommitPolicy {
    /// 组合框：提交改变选择键，文本随已提交选择收敛。
    Selection,
    /// 自动完成：提交只把建议标签写回文本，不维护选择。
    Text,
}

/// 过滤后的可见项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Visible {
    /// 可见选项的原始下标，按项顺序排列。
    pub(crate) options: Vec<usize>,
    /// 与 [`RenderEntry`] 对齐的呈现可见性；空分组与孤立分隔线被隐藏。
    pub(crate) entries: Vec<bool>,
    /// 外部过滤正在等待当前查询的结果；此时没有可见项。
    pub(crate) pending: bool,
}

/// 渲染读取的轻量视图；只在小字段上建立响应式依赖。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ComboboxView {
    pub(crate) active: Option<usize>,
    pub(crate) selected: Vec<bool>,
}

impl ComboboxView {
    pub(crate) fn is_selected(&self, index: usize) -> bool {
        self.selected.get(index).copied().unwrap_or(false)
    }
}

/// 组合框实例的组合根。
pub(crate) struct ComboboxInner {
    controller: HandleSlot,
    pub(crate) input: ElementRef,
    pub(crate) panel: ElementRef,
    pub(crate) options: Vec<OptionSlot>,
    pub(crate) render: Vec<RenderEntry>,
    pub(crate) refs: Vec<ElementRef>,
    pub(crate) view: Signal<ComboboxView>,
    pub(crate) visible: Memo<Visible>,
    pub(crate) open: Signal<bool>,
    pub(crate) label: Read<String>,
    pub(crate) list_label: Read<String>,
    pub(crate) empty_text: Read<String>,
    pub(crate) loading_text: Read<String>,
    pub(crate) loading: crate::control::BoolProp,
    pub(crate) clearable: bool,
    pub(crate) direction: RovingDirection,
    pub(crate) access_key: Option<char>,
    pub(crate) policy: CommitPolicy,
    pub(crate) max_height: Length,
    snapshot: RefCell<ComboboxView>,
    visible_snapshot: RefCell<Visible>,
    model: RefCell<SelectionModel<String>>,
    host: RefCell<BehaviorHost<Command<usize>, RuntimeClock>>,
    key: BehaviorKey<RovingBehavior<usize>>,
    key_index: HashMap<String, usize>,
    pub(crate) text: Signal<String>,
    /// 用户输入形成的过滤查询；与显示文本分开，已提交标签不是查询。
    query: Signal<String>,
    text_controlled: bool,
    selection_source: ListSelection,
    on_input: ComboboxInputHandler,
    on_select: ComboboxSelectHandler,
    allow_custom: bool,
    min_length: usize,
    page_size: usize,
    stack: RefCell<PopupStack<Zone>>,
    id: PopupId,
    open_source: ComboboxOpen,
    open_snapshot: Cell<bool>,
    /// 挂载期初始打开：弹层栈需要同步阶段，但信号写入只在 Setup 之外允许。
    initializing: Cell<bool>,
    observation: RefCell<Option<OpenObservation>>,
    active_observation: RefCell<Option<OpenObservation>>,
    in_active_observation: Cell<bool>,
    on_open_change: Option<ComboboxOpenChange>,
    open_gate: crate::overlay_shell::OpenChangeGate,
    /// 最近一次项提交发起的关闭意图：跨受控延迟回写保留，防止回写关闭误触发 `cancel_pending()`。
    pending_item_commit: Cell<bool>,
    /// 关闭态由 `ArrowUp` 触发打开：在受控同步或异步打开提交时把活动项移到上一项或末项。
    pending_open_arrow_up: Cell<bool>,
    /// 受控关闭提案后父级尚未同步写回 `false`：保留弹层栈待消费关闭原因直到延迟写回或新操作到来。
    pending_async_close: Cell<bool>,
    disabled_read: Read<bool>,
    read_only_read: Read<bool>,
}

/// 句柄槽：由统一控制器内核驱动，卸载后写入无副作用并记录诊断。
pub(crate) type HandleSlot = Controller<ComboboxInner>;

/// 对已绑定实例运行一次只读操作；未挂载时不告警。
pub(crate) fn with_inner<R>(slot: &HandleSlot, run: impl FnOnce(&ComboboxInner) -> R) -> Option<R> {
    slot.read(run)
}

/// 外点关闭；自动完成句柄与组合框句柄共用同一条弹层路径。
pub(crate) fn handle_outside_press(slot: &HandleSlot, source: Option<ChangeSource>) {
    slot.write("outside_press", |inner| {
        if !inner.sync_open_unless_preempted() {
            return;
        }
        let _ = inner.dispatch_change(PopupEvent::OutsidePress { hit: None }, source);
    });
}

/// 焦点离开关闭。
pub(crate) fn handle_focus_left(slot: &HandleSlot, source: Option<ChangeSource>) {
    slot.write("focus_left", |inner| {
        if !inner.sync_open_unless_preempted() {
            return;
        }
        let _ = inner.dispatch_change(PopupEvent::FocusChanged { to: None }, source);
    });
}

/// 锚点可见性同步。
pub(crate) fn handle_anchor_visibility(slot: &HandleSlot, visible: bool) {
    slot.write("anchor_visibility", |inner| {
        inner.handle_anchor_visibility(visible);
    });
}

/// 窗口隐藏。
pub(crate) fn handle_window_hidden(slot: &HandleSlot) {
    slot.write("window_hidden", |inner| {
        inner.dispatch_lifecycle(PopupEvent::WindowHidden);
    });
}

/// 窗口关闭。
pub(crate) fn handle_window_closed(slot: &HandleSlot) {
    slot.write("window_closed", |inner| {
        inner.dispatch_lifecycle(PopupEvent::WindowClosed);
    });
}

fn dedupe(keys: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    keys.into_iter()
        .filter(|key| seen.insert(key.clone()))
        .collect()
}

/// 由文本、过滤模式与外部结果计算可见项。
fn compute_visible(
    text: String,
    filter: &ComboboxFilter,
    min_length: usize,
    slots: &[OptionSlot],
    render: &[RenderEntry],
    matches: Option<&ComboboxMatches>,
) -> Visible {
    let eligible = text.chars().count() >= min_length;
    let query = if eligible { text.as_str() } else { "" };
    let mut matched = vec![false; slots.len()];
    let mut pending = false;
    if query.is_empty() {
        matched.fill(true);
    } else {
        match filter {
            ComboboxFilter::Prefix | ComboboxFilter::Contains => {
                let needle = query.to_lowercase();
                let prefix = matches!(filter, ComboboxFilter::Prefix);
                for (index, slot) in slots.iter().enumerate() {
                    let label = slot.label.to_lowercase();
                    matched[index] = if prefix {
                        label.starts_with(&needle)
                    } else {
                        label.contains(&needle)
                    };
                }
            }
            ComboboxFilter::None => matched.fill(true),
            ComboboxFilter::External(_) => match matches {
                Some(matches) if matches.query() == query => {
                    let selected: std::collections::HashSet<&str> =
                        matches.keys().iter().map(String::as_str).collect();
                    for (index, slot) in slots.iter().enumerate() {
                        matched[index] = selected.contains(slot.key.as_str());
                    }
                }
                // 结果未就绪或属于旧查询：把当前查询视为等待中，迟到的结果
                // 不会覆盖新查询。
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
            RenderEntry::Option(index) => entries[position] = matched[*index],
            RenderEntry::GroupLabel(_) => {
                // 组标签只在组内至少有一个可见选项时出现；组内选项连续，
                // 遇到下一个非选项条目即结束。
                let mut any = false;
                for entry in &render[position + 1..] {
                    match entry {
                        RenderEntry::Option(index) => any |= matched[*index],
                        RenderEntry::GroupLabel(_) | RenderEntry::Separator => break,
                    }
                }
                entries[position] = any;
            }
            RenderEntry::Separator => {
                let visible = |entry: &RenderEntry| matches!(entry, RenderEntry::Option(index) if matched[*index]);
                entries[position] = render[..position].iter().any(visible)
                    && render[position + 1..].iter().any(visible);
            }
        }
    }
    Visible {
        options,
        entries,
        pending,
    }
}

fn items_for(visible: &Visible, slots: &[OptionSlot]) -> Vec<SelectionItem<String>> {
    visible
        .options
        .iter()
        .map(|index| {
            let slot = &slots[*index];
            SelectionItem::with_disabled(slot.key.clone(), slot.disabled)
        })
        .collect()
}

fn roving_items(visible: &Visible, slots: &[OptionSlot]) -> Vec<RovingItem<usize>> {
    visible
        .options
        .iter()
        .map(|index| {
            let slot = &slots[*index];
            RovingItem::with_disabled(*index, slot.label.clone(), slot.disabled)
        })
        .collect()
}

fn selection_flags(model: &SelectionModel<String>, slots: &[OptionSlot]) -> Vec<bool> {
    slots
        .iter()
        .map(|slot| model.is_selected(&slot.key))
        .collect()
}

/// 首选 active：已提交选择仍可见时沿用它，否则取第一个启用可见项。
fn resolve_active(
    model: &SelectionModel<String>,
    visible: &Visible,
    slots: &[OptionSlot],
) -> Option<usize> {
    let selected = model.selected().first().and_then(|key| {
        visible
            .options
            .iter()
            .copied()
            .find(|index| &slots[*index].key == key && !slots[*index].disabled)
    });
    selected.or_else(|| {
        visible
            .options
            .iter()
            .copied()
            .find(|index| !slots[*index].disabled)
    })
}

/// 构建组合框实例。
#[allow(clippy::too_many_arguments)]
pub(crate) fn mount(
    entries: Vec<ListEntry>,
    text: Signal<String>,
    text_controlled: bool,
    selected: ListSelection,
    on_input: ComboboxInputHandler,
    on_select: ComboboxSelectHandler,
    options: ComboboxOptions,
    policy: CommitPolicy,
    label: Read<String>,
    context: &FieldContext,
    handle: &HandleSlot,
) -> Result<Rc<ComboboxInner>, MountError> {
    let Built {
        options: slots,
        render,
        keys,
    } = build(&entries)?;
    let initial = dedupe(selected.initial());
    if initial.len() > 1 {
        return Err(MountError::Setup(
            "a combobox accepts at most one selected key",
        ));
    }
    if options
        .access_key
        .is_some_and(|character| character.is_whitespace())
    {
        return Err(MountError::Setup(
            "a combobox access key must not be whitespace",
        ));
    }
    let list_label = options.list_label.clone().unwrap_or_else(|| {
        let trigger = label
            .clone()
            .read_once()
            .unwrap_or_else(|_| String::from("Options"));
        Read::Static(format!("{trigger} options"))
    });
    let filter = options.filter.clone();
    let min_length = options.min_length;
    let filter_slots = slots.clone();
    let filter_render = render.clone();
    // 查询从空开始：非受控组合框的初始文本可能是已提交标签，不应把列表
    // 过滤成只有它自己。自动完成的自由文本从挂载起就是查询。
    let initial_text = text.get();
    let initial_label = initial
        .first()
        .and_then(|key| keys.get(key))
        .map(|index| slots[*index].label.clone());
    let initial_query = if policy == CommitPolicy::Text {
        initial_text.clone()
    } else if initial_text.is_empty() || Some(&initial_text) == initial_label.as_ref() {
        String::new()
    } else {
        initial_text
    };
    let query = signal(initial_query);
    // 外部过滤的最近一次有效结果：迟到结果不覆盖它，新查询在结果就绪前
    // 保持等待状态。
    let accepted = RefCell::new(None::<ComboboxMatches>);
    let visible = memo(move || {
        let current_text = query.get();
        let matches = match &filter {
            ComboboxFilter::External(external) => {
                let current = external.matches().current();
                match current {
                    Some(matches) => {
                        if matches.query() == current_text {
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
            current_text,
            &filter,
            min_length,
            &filter_slots,
            &filter_render,
            matches.as_ref(),
        )
    });
    let initial_visible = visible.get();
    let mut model = if selected.controlled().is_some() {
        SelectionModel::controlled(SelectionMode::Single)
    } else {
        SelectionModel::new(SelectionMode::Single)
    };
    model.set_items(items_for(&initial_visible, &slots));
    let outcome = model.set_selected(initial);
    if outcome.outcome() == SelectionOutcome::Unsupported {
        return Err(MountError::Setup(
            "a combobox accepts at most one selected key",
        ));
    }
    let active = resolve_active(&model, &initial_visible, &slots);
    if let Some(index) = active {
        model.set_active(slots[index].key.clone());
    } else {
        model.clear_active();
    }
    let active_position = active.and_then(|index| {
        initial_visible
            .options
            .iter()
            .position(|candidate| *candidate == index)
    });
    let behavior = RovingBehavior::new(
        RovingConfig {
            preferred: active_position,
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
        .map_err(|_| MountError::Setup("combobox behavior host is stopped or exhausted"))?;
    if let Some(position) = active_position {
        let _ = host.dispatch(&key, RovingEvent::Focus(position));
    }
    let captured = ComboboxView {
        active,
        selected: selection_flags(&model, &slots),
    };
    let view = signal(captured.clone());
    let refs = slots.iter().map(|_| element_ref()).collect();
    let input = context.control();
    let panel = element_ref();
    let mut stack = PopupStack::new();
    let ownership = if options.open.controlled().is_some() {
        PopupOwnership::Controlled
    } else {
        PopupOwnership::Uncontrolled
    };
    let id = stack
        .register(
            PopupConfig::new(Zone::Panel)
                .with_trigger(Zone::Input)
                .with_ownership(ownership)
                .with_focus_restore(FocusRestore::Trigger),
        )
        .map_err(|_| MountError::Setup("the combobox popup registration is exhausted"))?;
    let initial_open = options.open.initial();
    let open = signal(initial_open);
    let inner = Rc::new(ComboboxInner {
        controller: handle.clone(),
        input,
        panel,
        options: slots,
        render,
        refs,
        view,
        visible,
        open,
        label: label.clone(),
        list_label,
        empty_text: options.empty_text.clone(),
        loading_text: options.loading_text.clone(),
        loading: options.loading.clone(),
        clearable: options.clearable,
        direction: options.direction,
        access_key: options.access_key,
        policy,
        max_height: options.max_height,
        snapshot: RefCell::new(captured),
        visible_snapshot: RefCell::new(initial_visible),
        model: RefCell::new(model),
        host: RefCell::new(host),
        key,
        key_index: keys,
        text,
        query,
        text_controlled,
        selection_source: selected,
        on_input,
        on_select,
        allow_custom: options.allow_custom_value,
        min_length,
        page_size: options.page_size.max(1),
        stack: RefCell::new(stack),
        id,
        open_source: options.open,
        open_snapshot: Cell::new(initial_open),
        initializing: Cell::new(true),
        observation: RefCell::new(None),
        active_observation: RefCell::new(None),
        in_active_observation: Cell::new(false),
        on_open_change: options.on_open_change,
        open_gate: crate::overlay_shell::OpenChangeGate::new(),
        pending_item_commit: Cell::new(false),
        pending_open_arrow_up: Cell::new(false),
        pending_async_close: Cell::new(false),
        disabled_read: context.disabled(),
        read_only_read: context.read_only(),
    });
    let token = handle.attach(&inner);
    let detach_handle = handle.clone();
    cx.on_cleanup(move || {
        detach_handle.detach(token);
    })?;
    if initial_open {
        inner.dispatch_set_open(true);
    }
    inner.initializing.set(false);
    if let Some(source) = inner.open_source.controlled() {
        let weak = Rc::downgrade(&inner);
        let read = Read::from(source);
        let observation = cx.observe_open(read, move |open| {
            if let Some(inner) = weak.upgrade() {
                inner.observed_source(open);
            }
        })?;
        *inner.observation.borrow_mut() = Some(observation);
    }
    // 观察 `(open, visible)` 的脏变化：直接依赖 runtime memo 脏追踪（不做终点值去重），
    // 以覆盖初始 `open(true)`、过滤放宽后行重挂载、以及未间隔 `settle_observations` 的
    // 外部匹配 signal 往返写入；关闭态保持零副作用。
    let obs_parity = Cell::new(false);
    let obs_open = inner.open;
    let obs_visible = inner.visible;
    let active_tick = cx.memo(move || {
        let open = obs_open.get();
        let _ = obs_visible.get();
        if open {
            obs_parity.set(!obs_parity.get());
        }
        obs_parity.get()
    })?;
    let weak_active = Rc::downgrade(&inner);
    let active_observation = cx.observe_open(Read::from(active_tick), move |_| {
        let Some(inner) = weak_active.upgrade() else {
            return;
        };
        if inner.in_active_observation.replace(true) {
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
            inner.sync_visible();
            inner.reveal_active();
        }
    })?;
    *inner.active_observation.borrow_mut() = Some(active_observation);
    Ok(inner)
}

impl ComboboxInner {
    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled_read.clone().read_once().unwrap_or(true)
    }

    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only_read.clone().read_once().unwrap_or(true)
    }

    pub(crate) fn read_only_read(&self) -> Read<bool> {
        self.read_only_read.clone()
    }

    pub(crate) fn disabled_read(&self) -> Read<bool> {
        self.disabled_read.clone()
    }

    pub(crate) fn text_value(&self) -> String {
        self.text.get()
    }

    pub(crate) fn selected_keys(&self) -> Vec<String> {
        self.model.borrow().selected().to_vec()
    }

    fn active_index(&self) -> Option<usize> {
        let model = self.model.borrow();
        model
            .active()
            .and_then(|key| self.key_index.get(key).copied())
    }

    fn selected_label(&self) -> Option<String> {
        let model = self.model.borrow();
        model.selected().first().and_then(|key| {
            self.key_index
                .get(key)
                .map(|index| self.options[*index].label.clone())
        })
    }

    fn refresh(&self) {
        let model = self.model.borrow();
        let next = ComboboxView {
            active: model
                .active()
                .and_then(|key| self.key_index.get(key).copied()),
            selected: selection_flags(&model, &self.options),
        };
        drop(model);
        let changed = {
            let mut snapshot = self.snapshot.borrow_mut();
            if *snapshot != next {
                *snapshot = next.clone();
                self.view.set(next);
                true
            } else {
                false
            }
        };
        if changed && !self.initializing.get() {
            self.controller.notify();
        }
    }

    /// 把模型、roving 与渲染视图同步到当前过滤结果；返回是否有变化。
    fn sync_visible(&self) -> bool {
        let next = self.visible.get();
        if *self.visible_snapshot.borrow() == next {
            return false;
        }
        {
            let mut model = self.model.borrow_mut();
            model.set_items(items_for(&next, &self.options));
            let desired = resolve_active(&model, &next, &self.options);
            match desired {
                Some(index) => {
                    model.set_active(self.options[index].key.clone());
                }
                None => model.clear_active(),
            }
        }
        let position = self.active_index().and_then(|index| {
            next.options
                .iter()
                .position(|candidate| *candidate == index)
        });
        {
            let mut host = self.host.borrow_mut();
            let items = roving_items(&next, &self.options);
            let _ = host.dispatch(&self.key, RovingEvent::ItemsChanged(items));
            if let Some(position) = position {
                let _ = host.dispatch(&self.key, RovingEvent::Focus(position));
            }
        }
        *self.visible_snapshot.borrow_mut() = next;
        self.refresh();
        true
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
        match self.active_index().and_then(|index| self.refs.get(index)) {
            Some(reference) => {
                let _ = reference.scroll_into_view();
                // 新显露的选项行可能尚未在当前 turn 挂载；若绑定失败，清除旧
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

    fn sync_roving_active(&self) {
        let visible = self.visible.get();
        if let Some(position) = self.active_index().and_then(|index| {
            visible
                .options
                .iter()
                .position(|candidate| *candidate == index)
        }) {
            let _ = self
                .host
                .borrow_mut()
                .dispatch(&self.key, RovingEvent::Focus(position));
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open_snapshot.get()
    }

    fn notify_change(&self, open: bool, details: ChangeDetails) {
        if let Some(handler) = &self.on_open_change {
            handler.call(open, details);
        }
    }

    /// 预演一次事件在弹层栈上是否会改变打开状态或产生受控提案，不修改状态。
    fn preview_change(&self, event: PopupEvent) -> Option<(bool, ChangeReason)> {
        let mut dry = self.stack.borrow().clone();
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

    /// 可取消的打开/关闭事件：在提交或记录提案前调用 `on_open_change`。
    ///
    /// 返回 `true` 表示事件未被取消并已进入状态机。
    fn dispatch_change(&self, event: PopupEvent, source: Option<ChangeSource>) -> bool {
        self.dispatch_change_with_intent(event, source, false)
    }

    fn dispatch_change_with_intent(
        &self,
        event: PopupEvent,
        source: Option<ChangeSource>,
        open_arrow_up: bool,
    ) -> bool {
        let preview = self.preview_change(event);
        let controlled = self.open_source.controlled().is_some();
        let Some((target_open, reason)) = preview else {
            self.pending_open_arrow_up.set(false);
            self.open_gate.note_noop_event(event);
            if controlled {
                self.request_observation();
            }
            return false;
        };
        let Some(scope) = self.open_gate.enter(target_open) else {
            return false;
        };
        self.pending_open_arrow_up
            .set(target_open && open_arrow_up && !self.is_open());
        let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
        let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
        self.notify_change(target_open, details.clone());
        let superseded = scope.is_superseded();
        drop(scope);
        if superseded {
            return false;
        }
        if details.is_canceled() {
            self.pending_open_arrow_up.set(false);
            self.pending_async_close.set(false);
            if controlled {
                self.sync_open();
                self.request_observation();
            }
            return false;
        }
        if !target_open && reason != ChangeReason::ItemPress {
            self.pending_item_commit.set(false);
        }
        self.dispatch_raw(event, false);
        if controlled {
            let awaiting_async_close = !target_open
                && self.stack.borrow().is_open(self.id)
                && self.open_source.controlled().is_some_and(Signal::get);
            if awaiting_async_close {
                self.pending_async_close.set(true);
            } else {
                self.pending_async_close.set(false);
                self.sync_open();
            }
            self.request_observation();
        } else if !self.is_open() {
            self.pending_open_arrow_up.set(false);
        }
        true
    }

    /// 生命周期强制关闭事件：先提交关闭，再向 `on_open_change` 交付不可取消通知。
    fn dispatch_lifecycle(&self, event: PopupEvent) {
        self.pending_item_commit.set(false);
        self.pending_open_arrow_up.set(false);
        self.pending_async_close.set(false);
        let closes = self.dispatch_raw(event, true);
        for reason in closes {
            let details = ChangeDetails::new(reason, resolve_source(reason, None, None));
            self.notify_change(false, details);
        }
    }

    fn dispatch_raw(&self, event: PopupEvent, collect_closes: bool) -> Vec<ChangeReason> {
        #[cfg(test)]
        crate::test_seam::record_dispatch(event);
        let update = self.stack.borrow_mut().apply(event);
        self.apply(update, collect_closes)
    }

    fn dispatch_set_open(&self, open: bool) {
        let id = self.id;
        let _ = self.dispatch_raw(
            PopupEvent::SetOpen {
                id,
                open,
                reason: ChangeReason::Imperative,
            },
            false,
        );
    }

    fn apply(&self, update: PopupUpdate<Zone>, collect_closes: bool) -> Vec<ChangeReason> {
        #[cfg(test)]
        crate::test_seam::record(&update);
        if update.is_empty() {
            return Vec::new();
        }
        let (commands, changes) = update.into_parts();
        let open = self.stack.borrow().is_open(self.id);
        let mut state_changed = false;
        if self.open_snapshot.replace(open) != open {
            self.open.set(open);
            state_changed = true;
        }
        for command in commands {
            if let Command::Focus(Zone::Input) = command {
                let _ = self.input.focus();
            }
        }
        let mut closes = Vec::new();
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    state_changed = true;
                    self.pending_item_commit.set(false);
                    if !self.initializing.get() {
                        // 初始查询在挂载期已由文本与选择派生；Setup 阶段不写
                        // 信号。
                        self.adopt_text_query();
                    }
                    self.sync_visible();
                    if self.pending_open_arrow_up.replace(false) {
                        // 关闭状态下 ArrowUp 打开弹层：有已提交选择时停在它
                        // 前面，否则从末尾开始浏览。
                        let had_selection = !self.model.borrow().selected().is_empty();
                        if had_selection {
                            self.move_active(SelectionMove::Previous, 1);
                        } else {
                            self.move_active(SelectionMove::Last, 1);
                        }
                    }
                    self.reveal_active();
                }
                PopupChange::Closed { reason, .. } => {
                    state_changed = true;
                    self.pending_open_arrow_up.set(false);
                    if collect_closes {
                        closes.push(reason);
                    }
                    let _ = self.input.clear_active_descendant();
                    let from_item_commit = self.pending_item_commit.replace(false);
                    // 在已提交关闭的唯一出口还原未提交草稿（含受控延迟写回关闭）；
                    // 仅项提交关闭（含受控延迟 `ItemPress` 回写）保留刚选中的文案。
                    if !self.initializing.get()
                        && reason != ChangeReason::ItemPress
                        && !from_item_commit
                    {
                        self.cancel_pending();
                    }
                }
                _ => {}
            }
        }
        if state_changed && !self.initializing.get() {
            self.controller.notify();
        }
        closes
    }

    fn sync_open(&self) {
        let Some(signal) = self.open_source.controlled() else {
            return;
        };
        let desired = signal.get();
        let id = self.id;
        let _ = self.dispatch_raw(
            PopupEvent::SyncOpen {
                id,
                open: desired,
                reason: ChangeReason::Imperative,
            },
            false,
        );
    }

    pub(crate) fn window_hidden(&self) {
        self.dispatch_lifecycle(PopupEvent::WindowHidden);
    }

    pub(crate) fn window_closed(&self) {
        self.dispatch_lifecycle(PopupEvent::WindowClosed);
    }

    pub(crate) fn handle_anchor_visibility(&self, visible: bool) {
        let id = self.id;
        if visible {
            // `visible == true` 不触发关闭，直接送入弹层栈以保留在途的异步受控开合与项提交状态。
            let _ = self.dispatch_raw(PopupEvent::AnchorVisibility { id, visible: true }, false);
        } else {
            self.dispatch_lifecycle(PopupEvent::AnchorVisibility { id, visible: false });
        }
    }

    pub(crate) fn handle_anchor_lost(&self) {
        let id = self.id;
        self.dispatch_lifecycle(PopupEvent::AnchorLost { id });
    }

    fn request_observation(&self) {
        if let Ok(slot) = self.observation.try_borrow()
            && let Some(observation) = slot.as_ref()
        {
            observation.request();
        }
    }

    fn observed_source(&self, open: bool) {
        if open && self.pending_async_close.get() && self.stack.borrow().is_open(self.id) {
            return;
        }
        self.pending_async_close.set(false);
        if !open {
            self.pending_open_arrow_up.set(false);
        }
        let id = self.id;
        let _ = self.dispatch_raw(
            PopupEvent::SyncOpen {
                id,
                open,
                reason: ChangeReason::Imperative,
            },
            false,
        );
    }

    fn sync_open_unless_preempted(&self) -> bool {
        if self.open_source.controlled().is_none() {
            return true;
        }
        self.pending_async_close.set(false);
        let gate_before = self.open_gate.generation();
        self.sync_open();
        if !self.is_open() {
            self.pending_open_arrow_up.set(false);
        }
        self.open_gate.generation() == gate_before
    }

    pub(crate) fn request_open(
        &self,
        open: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        self.request_open_with_arrow_up(open, reason, source, false)
    }

    fn request_open_with_arrow_up(
        &self,
        open: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
        open_arrow_up: bool,
    ) -> bool {
        // 禁用仅阻止打开；已打开的组合框在被禁用后仍必须允许关闭。
        if open && self.is_disabled() {
            return false;
        }
        let id = self.id;
        if self.open_source.controlled().is_some() {
            if !self.sync_open_unless_preempted() {
                return false;
            }
            if open {
                self.dispatch_change_with_intent(
                    PopupEvent::RequestOpen { id, reason },
                    source,
                    open_arrow_up,
                )
            } else if self.is_open() {
                self.dispatch_change_with_intent(
                    PopupEvent::RequestClose { id, reason },
                    source,
                    false,
                )
            } else {
                self.pending_open_arrow_up.set(false);
                self.open_gate.note_noop_target(false);
                self.request_observation();
                false
            }
        } else {
            if open == self.is_open() {
                self.pending_open_arrow_up.set(false);
                self.open_gate.note_noop_target(open);
                return false;
            }
            if open {
                self.dispatch_change_with_intent(
                    PopupEvent::RequestOpen { id, reason },
                    source,
                    open_arrow_up,
                )
            } else {
                self.dispatch_change_with_intent(
                    PopupEvent::RequestClose { id, reason },
                    source,
                    false,
                )
            }
        }
    }

    pub(crate) fn toggle(&self, source: Option<ChangeSource>) {
        if !self.sync_open_unless_preempted() {
            return;
        }
        if self.is_open() {
            let _ = self.request_open(false, ChangeReason::TriggerPress, source);
        } else {
            let _ = self.request_open(true, ChangeReason::TriggerPress, source);
        }
    }

    fn sync_controlled_selection(&self) {
        let Some(signal) = self.selection_source.controlled() else {
            return;
        };
        let update = self.model.borrow_mut().set_selected(signal.get());
        if update.changed() {
            self.refresh();
        }
    }

    /// 文本提案：非受控模式先写本地信号，受控模式只通知应用。
    fn propose_text(&self, next: String) {
        if !self.text_controlled {
            self.text.set(next.clone());
        }
        self.on_input.call(next);
    }

    fn propose_text_if_changed(&self, next: String) {
        if self.text.get() != next {
            self.propose_text(next);
        }
    }

    /// 打开时把程序化写入的自由文本当作查询；已提交标签仍从空查询开始。
    fn adopt_text_query(&self) {
        self.sync_controlled_selection();
        let text = self.text.get();
        if text.is_empty() {
            return;
        }
        let committed = self.selected_label();
        if self.policy == CommitPolicy::Text || committed.as_deref() != Some(text.as_str()) {
            self.query.set(text);
        }
    }

    /// 取消未提交文本：只影响不允许自定义值且不是自动完成的组合框。
    fn cancel_pending(&self) {
        if self.policy != CommitPolicy::Selection || self.allow_custom || self.is_read_only() {
            return;
        }
        self.sync_controlled_selection();
        let label = self.selected_label().unwrap_or_default();
        self.query.set(String::new());
        self.propose_text_if_changed(label);
    }

    /// 输入框上的本地编辑；过滤与自动打开都发生在编辑提交之后。
    pub(crate) fn handle_input(&self, event: &mut InputEvent) {
        self.pending_item_commit.set(false);
        if !self.sync_open_unless_preempted() {
            return;
        }
        let gate_before = self.open_gate.generation();
        let next = event.value().to_owned();
        if !self.text_controlled {
            self.text.set(next.clone());
        }
        self.on_input.call(next.clone());
        if self.is_disabled() || self.is_read_only() {
            return;
        }
        // 受控文本以应用写回的值为准；被拒绝的本地编辑不成为查询。
        let query = if self.text_controlled {
            self.text.get()
        } else {
            next
        };
        self.query.set(query.clone());
        self.sync_visible();
        if query.chars().count() < self.min_length {
            self.reveal_active();
            return;
        }
        // 若 `on_input` 回调已通过控制器显式驱动开合，尊重其决定不再补发自动打开。
        if self.open_gate.generation() != gate_before {
            self.reveal_active();
            return;
        }
        if !self.sync_open_unless_preempted() {
            self.reveal_active();
            return;
        }
        if !self.is_open() {
            let source = Some(ChangeSource::of_input(event.source(), None));
            let _ = self.request_open(true, ChangeReason::InputChange, source);
        } else {
            self.reveal_active();
        }
    }

    /// 预测被动 `SyncOpen` 后的打开状态，完整遵守失效记忆与锚点可见性规则且不修改任何状态。
    fn effective_open_on_sync(&self) -> bool {
        let Some(signal) = self.open_source.controlled() else {
            return self.is_open();
        };
        let desired = signal.get();
        if desired == self.is_open() {
            return desired;
        }
        let mut preview = self.stack.borrow().clone();
        let _ = preview.apply(PopupEvent::SyncOpen {
            id: self.id,
            open: desired,
            reason: ChangeReason::Imperative,
        });
        preview.is_open(self.id)
    }

    pub(crate) fn input_click(&self, event: &mut ClickEvent) {
        event.consume();
        if self.is_disabled() {
            return;
        }
        if self.effective_open_on_sync() {
            return;
        }
        if !self.sync_open_unless_preempted() {
            return;
        }
        if !self.is_open() {
            let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
            let _ = self.request_open(true, ChangeReason::TriggerPress, source);
        }
    }

    pub(crate) fn input_change(&self, event: &mut ChangeEvent) {
        if event.subject() != ChangeSubject::Expanded {
            return;
        }
        event.consume();
        let proposed = event.proposed();
        if proposed && self.is_disabled() {
            return;
        }
        if proposed == self.effective_open_on_sync() {
            return;
        }
        let source = Some(ChangeSource::of_input(event.source(), None));
        if !self.sync_open_unless_preempted() {
            return;
        }
        if proposed != self.is_open() {
            let _ = self.request_open(proposed, ChangeReason::TriggerPress, source);
        }
    }

    pub(crate) fn input_key(&self, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        let repeat = event.repeat();
        if modifiers.control() || modifiers.meta() {
            return;
        }
        let effective_open = self.effective_open_on_sync();
        let disabled = self.is_disabled();
        if disabled {
            if !effective_open {
                return;
            }
            if modifiers.alt() && event.key() == Key::ArrowUp {
                // 继续同步并走关闭路径。
            } else if !modifiers.alt() && event.key() == Key::Escape {
                if repeat {
                    event.consume();
                    return;
                }
            } else {
                return;
            }
        } else if modifiers.alt() {
            match event.key() {
                Key::ArrowDown if effective_open => {
                    event.consume();
                    return;
                }
                Key::ArrowUp if !effective_open => {
                    event.consume();
                    return;
                }
                Key::ArrowDown | Key::ArrowUp => {}
                _ => return,
            }
        } else {
            match event.key() {
                Key::ArrowDown | Key::ArrowUp => {}
                Key::Home | Key::End | Key::PageUp | Key::PageDown | Key::Enter | Key::Escape
                    if effective_open =>
                {
                    if repeat {
                        event.consume();
                        return;
                    }
                }
                Key::Tab if effective_open => {}
                _ => return,
            }
        }
        if !self.sync_open_unless_preempted() {
            return;
        }
        if self.is_disabled() {
            // 禁用后阻止打开与编辑，但已打开弹层仍接受 Escape 与 Alt+ArrowUp 关闭。
            if self.is_open() {
                if modifiers.alt() && event.key() == Key::ArrowUp {
                    event.consume();
                    let _ = self.request_open(
                        false,
                        ChangeReason::EscapeKey,
                        Some(ChangeSource::Keyboard),
                    );
                } else if !modifiers.alt() && event.key() == Key::Escape {
                    event.consume();
                    if !repeat {
                        let _ =
                            self.dispatch_change(PopupEvent::Escape, Some(ChangeSource::Keyboard));
                    }
                }
            }
            return;
        }
        if modifiers.alt() {
            match event.key() {
                Key::ArrowDown => {
                    event.consume();
                    if !self.is_open() {
                        let _ = self.request_open(
                            true,
                            ChangeReason::TriggerPress,
                            Some(ChangeSource::Keyboard),
                        );
                    }
                }
                // Alt+ArrowUp 是组合框的关闭键，与 Escape 同义。
                Key::ArrowUp => {
                    event.consume();
                    if self.is_open() {
                        let _ = self.request_open(
                            false,
                            ChangeReason::EscapeKey,
                            Some(ChangeSource::Keyboard),
                        );
                    }
                }
                _ => {}
            }
            return;
        }
        match event.key() {
            Key::ArrowDown => {
                event.consume();
                if self.is_open() {
                    self.move_active(SelectionMove::Next, 1);
                } else {
                    let _ = self.request_open(
                        true,
                        ChangeReason::TriggerPress,
                        Some(ChangeSource::Keyboard),
                    );
                }
            }
            Key::ArrowUp => {
                event.consume();
                if self.is_open() {
                    self.move_active(SelectionMove::Previous, 1);
                } else {
                    let _ = self.request_open_with_arrow_up(
                        true,
                        ChangeReason::TriggerPress,
                        Some(ChangeSource::Keyboard),
                        true,
                    );
                }
            }
            Key::Home | Key::End if self.is_open() => {
                event.consume();
                if !repeat {
                    let motion = if event.key() == Key::Home {
                        SelectionMove::First
                    } else {
                        SelectionMove::Last
                    };
                    self.move_active(motion, 1);
                }
            }
            Key::PageUp | Key::PageDown if self.is_open() => {
                event.consume();
                if !repeat {
                    let motion = if event.key() == Key::PageUp {
                        SelectionMove::Previous
                    } else {
                        SelectionMove::Next
                    };
                    self.move_active(motion, self.page_size);
                }
            }
            Key::Enter if self.is_open() => {
                event.consume();
                if !repeat {
                    self.commit_active(Some(ChangeSource::Keyboard));
                }
            }
            Key::Escape if self.is_open() => {
                event.consume();
                if !repeat {
                    let _ = self.dispatch_change(PopupEvent::Escape, Some(ChangeSource::Keyboard));
                }
            }
            Key::Tab if self.is_open() => {
                let _ = self.dispatch_change(
                    PopupEvent::FocusChanged { to: None },
                    Some(ChangeSource::Keyboard),
                );
            }
            _ => {}
        }
    }

    fn move_active(&self, motion: SelectionMove, steps: usize) {
        if self.is_disabled() {
            return;
        }
        self.sync_visible();
        let key = match motion {
            SelectionMove::Next => Key::ArrowDown,
            SelectionMove::Previous => Key::ArrowUp,
            SelectionMove::First => Key::Home,
            SelectionMove::Last => Key::End,
            _ => return,
        };
        let mut target = None;
        {
            let mut host = self.host.borrow_mut();
            for _ in 0..steps {
                let report = host.dispatch(&self.key, RovingEvent::Key(key));
                for command in report.into_commands() {
                    if let Command::Focus(index) = command {
                        target = Some(index);
                    }
                }
            }
        }
        let Some(index) = target else {
            // 边界导航即使不移动游标，也同步显露当前活动项，覆盖过滤放宽清空后或
            // 初始打开场景下的首次边界按键。
            self.reveal_active();
            return;
        };
        let Some(slot) = self.options.get(index) else {
            self.reveal_active();
            return;
        };
        self.model.borrow_mut().set_active(slot.key.clone());
        self.refresh();
        self.reveal_active();
    }

    pub(crate) fn row_focus(&self, index: usize) {
        let visible_changed = self.sync_visible();
        let visible = self.visible.get();
        if !visible.options.contains(&index) {
            if visible_changed {
                self.reveal_active();
            }
            return;
        }
        let Some(slot) = self.options.get(index) else {
            if visible_changed {
                self.reveal_active();
            }
            return;
        };
        if slot.disabled {
            if visible_changed {
                self.reveal_active();
            }
            return;
        }
        if let Some(position) = visible
            .options
            .iter()
            .position(|candidate| *candidate == index)
        {
            let _ = self
                .host
                .borrow_mut()
                .dispatch(&self.key, RovingEvent::Focus(position));
        }
        self.model.borrow_mut().set_active(slot.key.clone());
        self.refresh();
        self.reveal_active();
    }

    pub(crate) fn row_click(&self, event: &mut ClickEvent, index: usize) {
        event.consume();
        if self.is_disabled() || self.is_read_only() {
            return;
        }
        let visible_changed = self.sync_visible();
        if !self.visible.with(|v| v.options.contains(&index)) {
            if visible_changed {
                self.reveal_active();
            }
            return;
        }
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        self.commit_index(index, source);
    }

    pub(crate) fn row_change(&self, event: &mut ChangeEvent, index: usize) {
        event.consume();
        if self.is_disabled() || self.is_read_only() {
            return;
        }
        let source = Some(ChangeSource::of_input(event.source(), None));
        if event.proposed() {
            let visible_changed = self.sync_visible();
            if self.visible.with(|v| v.options.contains(&index)) {
                self.commit_index(index, source);
            } else if visible_changed {
                self.reveal_active();
            }
        } else {
            let visible_changed = self.sync_visible();
            let Some(slot) = self.options.get(index) else {
                if visible_changed && self.is_open() {
                    self.reveal_active();
                }
                return;
            };
            if slot.disabled {
                if visible_changed && self.is_open() {
                    self.reveal_active();
                }
                return;
            }
            self.sync_controlled_selection();
            if self.model.borrow().is_selected(&slot.key) {
                self.clear_selection(true, ChangeReason::ItemPress, source);
            }
            if visible_changed && self.is_open() {
                self.reveal_active();
            }
        }
    }

    fn commit_index(&self, index: usize, source: Option<ChangeSource>) {
        let Some(slot) = self.options.get(index) else {
            if self.is_open() {
                self.reveal_active();
            }
            return;
        };
        if slot.disabled {
            if self.is_open() {
                self.reveal_active();
            }
            return;
        }
        let reason = ChangeReason::ItemPress;
        match self.policy {
            CommitPolicy::Selection => {
                self.sync_controlled_selection();
                let key = slot.key.clone();
                let mut next_model = self.model.borrow().clone();
                let update = next_model.apply(SelectionEvent::Keyboard {
                    key: key.clone(),
                    modifiers: Modifiers::new(false, false, false, false),
                });
                if update.selection_changed() {
                    let cause =
                        (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
                    let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
                    self.on_select.call(Some(key), details.clone());
                    if details.is_canceled() {
                        if self.selection_source.controlled().is_some() {
                            self.sync_controlled_selection();
                        }
                        self.refresh();
                        if self.is_open() {
                            self.sync_roving_active();
                            self.reveal_active();
                        }
                        return;
                    }
                }
                *self.model.borrow_mut() = next_model;
                self.sync_controlled_selection();
                self.refresh();
                // 受控选择以父级同步后的已提交值为权威：父级未采纳新选择时保留原已提交标签，
                // 避免覆盖输入框文本；仅当尚无已提交选择时回落到本次点击项的标签。
                let label = self.selected_label().unwrap_or_else(|| slot.label.clone());
                self.query.set(String::new());
                self.propose_text_if_changed(label);
                self.pending_item_commit.set(true);
                if !self.request_open(false, ChangeReason::ItemPress, source) {
                    self.pending_item_commit.set(false);
                }
                // 关闭被取消或受控打开值仍为真时，查询清空与新选择可能改变可见集或高亮行；
                // 同步可见项、roving 游标与 `active_descendant`。
                if self.is_open() {
                    if !self.sync_visible() {
                        self.sync_roving_active();
                    }
                    self.reveal_active();
                }
            }
            CommitPolicy::Text => {
                let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
                let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
                self.on_select.call(Some(slot.key.clone()), details.clone());
                if details.is_canceled() {
                    if self.is_open() {
                        self.reveal_active();
                    }
                    return;
                }
                self.query.set(String::new());
                self.propose_text_if_changed(slot.label.clone());
                self.pending_item_commit.set(true);
                if !self.request_open(false, ChangeReason::ItemPress, source) {
                    self.pending_item_commit.set(false);
                }
                if self.is_open() {
                    self.sync_visible();
                    self.reveal_active();
                }
            }
        }
    }

    fn commit_active(&self, source: Option<ChangeSource>) {
        if self.is_disabled() || self.is_read_only() {
            return;
        }
        self.sync_visible();
        if let Some(index) = self.active_index() {
            self.commit_index(index, source);
            return;
        }
        match self.policy {
            CommitPolicy::Selection if self.allow_custom => {
                if self.clear_selection(true, ChangeReason::InputChange, source) {
                    let _ = self.request_open(false, ChangeReason::InputCommit, source);
                }
            }
            CommitPolicy::Selection => {
                let _ = self.request_open(false, ChangeReason::InputCommit, source);
            }
            CommitPolicy::Text => {
                let _ = self.request_open(false, ChangeReason::InputCommit, source);
            }
        }
        if self.is_open() {
            self.reveal_active();
        }
    }

    /// 清空选择；返回是否允许继续提交（已为空或未被取消时为 `true`）。
    ///
    /// 调用方按触发手势传入对应原因（清空按钮为 `ClearPress`、辅助技术取消
    /// 选项为 `ItemPress`、`allow_custom_value` 回车为 `InputChange`），并保留
    /// 真实输入来源。
    fn clear_selection(
        &self,
        notify: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if self.is_disabled() || self.is_read_only() {
            return false;
        }
        self.sync_controlled_selection();
        let had = !self.model.borrow().selected().is_empty();
        if !had {
            return true;
        }
        if notify {
            let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
            let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
            self.on_select.call(None, details.clone());
            if details.is_canceled() {
                if self.selection_source.controlled().is_some() {
                    self.sync_controlled_selection();
                }
                self.refresh();
                return false;
            }
        }
        self.model.borrow_mut().clear();
        self.sync_controlled_selection();
        self.refresh();
        true
    }

    /// 清空按钮：清空选择与文本，不改变打开值。
    pub(crate) fn clear(&self, source: Option<ChangeSource>) {
        if self.is_disabled() || self.is_read_only() {
            return;
        }
        if !self.clear_selection(true, ChangeReason::ClearPress, source) {
            return;
        }
        self.pending_item_commit.set(false);
        self.propose_text_if_changed(String::new());
        // 受控文本以应用写回的值为准；应用未清空文本时不把过滤查询置空，
        // 除非显示文本恰好仍是已提交选择标签（与打开时 `adopt_text_query` 约定一致）。
        let query = if self.text_controlled {
            self.sync_controlled_selection();
            let current = self.text.get();
            if self.selected_label().as_deref() == Some(current.as_str()) {
                String::new()
            } else {
                current
            }
        } else {
            String::new()
        };
        self.query.set(query);
        self.sync_visible();
        self.reveal_active();
        let _ = self.input.focus();
    }

    pub(crate) fn can_clear(&self) -> bool {
        self.clearable
            && !self.is_disabled()
            && !self.is_read_only()
            && (!self.text.with(String::is_empty)
                || self.view.with(|v| v.selected.iter().any(|flag| *flag)))
    }

    pub(crate) fn row_visibility(&self, entry: usize) -> Read<bool> {
        let visible = self.visible;
        Read::from(memo(move || {
            visible.with(|v| v.entries.get(entry).copied().unwrap_or(false))
        }))
    }
}

/// 组合框句柄：把宿主拥有的 dismiss 路由与查询接到已挂载实例。
#[derive(Clone)]
pub struct ComboboxHandle {
    slot: HandleSlot,
}

impl Default for ComboboxHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl ComboboxHandle {
    /// 创建未绑定句柄；组件挂载时绑定。
    pub fn new() -> Self {
        Self {
            slot: Controller::new("ComboboxHandle"),
        }
    }

    pub(crate) fn slot(&self) -> &HandleSlot {
        &self.slot
    }

    /// 当前是否绑定到存活的组件实例。
    pub fn is_attached(&self) -> bool {
        self.slot.is_attached()
    }

    /// 取走未挂载、已卸载或目标失效时记录的控制器诊断。
    pub fn take_diagnostics(&self) -> Vec<ControllerDiagnostic> {
        self.slot.take_diagnostics()
    }

    /// 订阅句柄的绑定与状态通知；监听器随句柄跨重挂载存活。
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> ControllerSubscription {
        self.slot.subscribe(listener)
    }

    /// 程序化打开；受控打开值仍以父级 signal 为准。
    pub fn open(&self) {
        self.open_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源打开；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn open_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.slot.write("open", |inner| {
            let _ = inner.request_open(true, reason, Some(source));
        });
    }

    /// 程序化关闭；受控打开值仍以父级 signal 为准。
    pub fn close(&self) {
        self.close_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源关闭；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn close_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.slot.write("close", |inner| {
            let _ = inner.request_open(false, reason, Some(source));
        });
    }

    /// 弹层是否已提交为打开。
    pub fn is_open(&self) -> bool {
        with_inner(&self.slot, ComboboxInner::is_open).unwrap_or(false)
    }

    /// 指针按下落在输入框与弹层之外。
    pub fn outside_press(&self) {
        handle_outside_press(&self.slot, None);
    }

    /// 指针按下落在输入框与弹层之外并携带输入来源。
    pub fn outside_press_with_source(&self, source: ChangeSource) {
        handle_outside_press(&self.slot, Some(source));
    }

    /// 焦点移动到输入框与弹层之外。
    pub fn focus_left(&self) {
        handle_focus_left(&self.slot, None);
    }

    /// 焦点移动到输入框与弹层之外并携带焦点移动来源。
    pub fn focus_left_with_source(&self, source: ChangeSource) {
        handle_focus_left(&self.slot, Some(source));
    }

    /// 锚点在已提交场景里的可见性；`false` 按锚点隐藏关闭。
    pub fn anchor_visibility(&self, visible: bool) {
        handle_anchor_visibility(&self.slot, visible);
    }

    /// 窗口隐藏：生命周期原因强制关闭，受控值不会把它重新打开。
    pub fn window_hidden(&self) {
        handle_window_hidden(&self.slot);
    }

    /// 窗口关闭：生命周期原因强制关闭。
    pub fn window_closed(&self) {
        handle_window_closed(&self.slot);
    }

    /// 已绑定锚点关系失效；由 runtime 事实交付。
    pub fn anchor_lost(&self) {
        self.slot.write("anchor_lost", |inner| {
            let id = inner.id;
            inner.dispatch_lifecycle(PopupEvent::AnchorLost { id });
        });
    }

    /// 已提交的选择键；组合框至多一个。
    pub fn selected_keys(&self) -> Vec<String> {
        with_inner(&self.slot, ComboboxInner::selected_keys).unwrap_or_default()
    }

    /// 当前输入文本。
    pub fn text(&self) -> String {
        with_inner(&self.slot, ComboboxInner::text_value).unwrap_or_default()
    }
}

impl std::fmt::Debug for ComboboxHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ComboboxHandle")
    }
}

impl crate::overlay_shell::AnchoredFacts for Rc<ComboboxInner> {
    fn anchor_visible(&self, visible: bool) {
        self.handle_anchor_visibility(visible);
    }

    fn anchor_lost(&self) {
        self.handle_anchor_lost();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listbox::{ListGroup, ListOption};

    fn built() -> Built {
        build(&[
            ListEntry::option(ListOption::new("alpha", "Alpha")),
            ListEntry::option(ListOption::new("beta", "Beta")),
            ListEntry::group(ListGroup::new("CJK", [ListOption::new("xin", "新建")])),
        ])
        .expect("build")
    }

    #[test]
    fn visible_matches_labels_and_keeps_entries_consistent() {
        let built = built();
        let all = compute_visible(
            String::new(),
            &ComboboxFilter::Prefix,
            1,
            &built.options,
            &built.render,
            None,
        );
        assert_eq!(all.options, vec![0, 1, 2]);
        assert!(all.entries.iter().all(|visible| *visible));
        let filtered = compute_visible(
            String::from("al"),
            &ComboboxFilter::Prefix,
            1,
            &built.options,
            &built.render,
            None,
        );
        assert_eq!(filtered.options, vec![0]);
    }
}
