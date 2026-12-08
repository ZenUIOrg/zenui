//! `Tabs` 的行为适配、状态投影与挂载计划装配。
//!
//! 适配器只做四件事：把指针/键盘/焦点/辅助技术输入翻译成
//! [`TabsEvent`](zenui_behavior::tabs::TabsEvent)，执行行为命令（焦点与选择
//! 提案），把非受控状态镜像到属性绑定，以及在受控模式下让行为与父级权威
//! 值对齐。tab stop、选中值与禁用门始终由行为拥有，组件不复制第二套导航
//! 或选择状态。
//!
//! 受控对齐只在显式选择手势前发生（点击、Enter/Space、辅助技术选择与外部
//! 焦点），不在纯导航前发生：`SetSelected` 会把 roving 记忆移到选中项，若
//! 在方向键前调用，手动激活模式下的焦点位置会被选中值拉回。导航事件本身
//! 已经由行为记住新位置，因此不需要额外同步。
//!
//! 组件自己发出的 `Command::Focus` 会在行为里留下与新位置一致的状态；随后
//! 落地的焦点事件不再重复派发 `TabsEvent::Focus`，否则自动激活会把同一次
//! 手势变成两次选择提案。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeSource, Command, RuntimeClock, resolve_source,
};
use zenui_behavior::roving::RovingItem;
use zenui_behavior::selection::SelectionOwnership;
use zenui_behavior::tabs::{TabsBehavior, TabsConfig, TabsEvent};
use zenui_runtime::{
    ElementRef, Memo, MountError, MountPlan, MountResult, Signal, element_ref, memo, mount_cx,
    signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Attr, BlurEvent, ChangeEvent, ChangeSubject, ChildrenFactory, ClickEvent, FocusEvent, Key,
    KeyEvent, Modifiers, PlanNode, Read, keyed_attr, on_blur, on_change, on_click, on_focus,
    on_keydown, semantic_label, semantic_relation, semantic_role, semantic_state, semantic_text,
    show, styled_element, styled_element_with_ref,
};

use super::styles::{panel_styles, root_styles, tab_styles, tablist_styles};
use super::{TabEntry, TabsHandler, TabsOptions, TabsSelection};
use crate::props::BoolSource;

/// 父级持有的选中值。
#[derive(Clone, Copy)]
enum ExternalSelection {
    Signal(Signal<Option<usize>>),
    Memo(Memo<Option<usize>>),
}

impl ExternalSelection {
    fn current(self) -> Option<usize> {
        match self {
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
        }
    }
}

/// 一个 tablist 实例的事件适配槽。
struct TabsAdapter {
    host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
    key: BehaviorKey<TabsBehavior<ElementRef>>,
    targets: Vec<ElementRef>,
    tab_stops: Vec<Signal<bool>>,
    selected: Vec<BoolSource>,
    external: Option<ExternalSelection>,
    on_change: TabsHandler,
    /// 组件自己发起的焦点目标；对应的焦点事件不再重复派发。
    ///
    /// 点击与方向键已经让行为记住了目标位置，并（自动激活时）在同一次派发
    /// 里提交或提案了选择。焦点落地事件若再次派发 `TabsEvent::Focus`，受控
    /// 父级忽略提案时会把同一次手势变成第二次提案。
    suppressed_focus: Option<usize>,
    /// 已观察到的 tab 焦点；用于跳过对已聚焦 tab 的重复 `focus()` 调用。
    focused: Option<usize>,
}

impl TabsAdapter {
    /// 受控模式：把父级权威值同步给行为，并清掉尚未确认的提案。
    ///
    /// 该同步不移动真实焦点；`SetSelected` 只更新 tab stop 记忆，随后到来的
    /// 手势（显式选择或外部焦点）会按自己的目标覆盖它。
    fn sync_controlled(&mut self) {
        if let Some(external) = self.external {
            let selected = external.current();
            let _ = self
                .host
                .dispatch(&self.key, TabsEvent::SetSelected(selected));
        }
    }

    fn dispatch(&mut self, event: TabsEvent<ElementRef>) -> Vec<Command<ElementRef>> {
        self.host.dispatch(&self.key, event).into_commands()
    }

    fn apply(
        &mut self,
        commands: Vec<Command<ElementRef>>,
        previous_selected: Option<usize>,
        source: Option<ChangeSource>,
    ) -> bool {
        let mut canceled = false;
        for command in &commands {
            if let Command::Select { index, reason, .. } = *command {
                let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
                self.on_change.call(index, details.clone());
                if details.is_canceled() {
                    canceled = true;
                    if self.external.is_some() {
                        self.sync_controlled();
                    } else {
                        let _ = self
                            .host
                            .dispatch(&self.key, TabsEvent::SetSelected(previous_selected));
                    }
                    // `SetSelected` 会把 roving tab stop 移回旧选择项；若真实焦点已落在其他 tab
                    // （例如手动激活指针点击取消），须把 tab stop 同步回真实焦点所在 tab 保持二者一致。
                    if let Some(focused) = self.focused {
                        let _ = self.host.dispatch(&self.key, TabsEvent::SyncFocus(focused));
                    }
                }
            }
        }
        if canceled {
            return false;
        }
        for command in commands {
            match command {
                Command::Focus(target) => {
                    // 焦点落地失败（引用失效、窗口隐藏）不是用户手势错误；
                    // 状态仍然是行为已提交的导航结果。只有真正排队的焦点
                    // 命令才登记抑制，否则后续一次外部焦点会被误吞。
                    if target.focus().is_ok()
                        && let Some(index) = self
                            .targets
                            .iter()
                            .position(|candidate| *candidate == target)
                    {
                        self.suppressed_focus = Some(index);
                    }
                }
                Command::Select { .. } => {}
                other => {
                    // 导航/选择行为只产生 Focus 与 Select；其余命令没有
                    // 平台中立能力，显式忽略而不是静默改变业务状态。
                    let _ = other.apply();
                }
            }
        }
        true
    }

    /// 把行为的非受控状态镜像到属性绑定。
    fn project(&mut self) {
        let Some(state) = self.host.state(&self.key) else {
            return;
        };
        let tab_stop = state.tab_stop();
        for (index, signal) in self.tab_stops.iter().enumerate() {
            if signal.get() != (tab_stop == Some(index)) {
                signal.set(tab_stop == Some(index));
            }
        }
        let selected: Vec<bool> = (0..self.selected.len())
            .map(|index| state.is_selected(index))
            .collect();
        for (source, value) in self.selected.iter().zip(selected) {
            source.set(value);
        }
    }

    fn current_selected(&self) -> Option<usize> {
        self.host
            .state(&self.key)
            .and_then(|state| state.selected())
    }

    /// 显式选择手势：先对齐受控值，再让行为提交或提案。
    fn select(&mut self, index: usize, source: Option<ChangeSource>) -> bool {
        self.sync_controlled();
        let previous = self.current_selected();
        let commands = self.dispatch(TabsEvent::Select(index));
        let committed = self.apply(commands, previous, source);
        self.project();
        committed
    }

    /// 纯导航：方向键、Home/End 与 typeahead。受控对齐会移动 roving 记忆，
    /// 因此这里不调用它。
    fn navigate(&mut self, event: TabsEvent<ElementRef>, source: Option<ChangeSource>) {
        let previous = self.current_selected();
        let commands = self.dispatch(event);
        self.apply(commands, previous, source);
        self.project();
    }

    fn focus(&mut self, index: usize, origin: zenui_view::FocusOrigin) {
        self.focused = Some(index);
        if self.suppressed_focus.take() == Some(index) {
            return;
        }
        if matches!(origin, zenui_view::FocusOrigin::Pointer(_)) {
            // 宿主指针按下会在合成 click 之前先把焦点移到 tab：这里只把
            // roving tab stop 同步到真实焦点，不提前触发自动激活，避免同一次
            // 点击在取消或受控忽略时先后发出 `FocusIn` 与 `ItemPress` 两次 `on_change`。
            let _ = self.dispatch(TabsEvent::SyncFocus(index));
            self.project();
            return;
        }
        let source = Some(ChangeSource::of_focus_origin(origin));
        self.sync_controlled();
        let previous = self.current_selected();
        let commands = self.dispatch(TabsEvent::Focus(index));
        self.apply(commands, previous, source);
        self.project();
    }

    fn focus_lost(&mut self, source: Option<ChangeSource>) {
        // blur 与组件自己发起的 focus 是同一次焦点移动的两个事件：这里
        // 不能清掉 `suppressed_focus`，否则紧随其后的焦点事件会把同一次
        // 手势变成第二次选择提案。
        self.focused = None;
        let previous = self.current_selected();
        let commands = self.dispatch(TabsEvent::FocusLost);
        self.apply(commands, previous, source);
        self.project();
    }

    fn click(&mut self, index: usize, event: &ClickEvent) {
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        if !self.select(index, source) {
            return;
        }
        if self.focused == Some(index) {
            return;
        }
        let Some(target) = self.targets.get(index).copied() else {
            return;
        };
        if target.focus().is_ok() {
            self.suppressed_focus = Some(index);
        }
    }

    /// 键盘输入；返回是否消费该键。
    fn key(&mut self, index: usize, key: Key, modifiers: Modifiers) -> bool {
        let plain = !modifiers.control() && !modifiers.alt() && !modifiers.meta();
        if !plain {
            return false;
        }
        let source = Some(ChangeSource::Keyboard);
        match key {
            Key::Enter | Key::Space => {
                self.select(index, source);
                true
            }
            Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End => {
                self.navigate(TabsEvent::Key(key), source);
                true
            }
            Key::Character(character) if !character.is_control() => {
                let now = self.host.now();
                self.navigate(
                    TabsEvent::Text {
                        text: character.to_string(),
                        now,
                    },
                    source,
                );
                true
            }
            _ => false,
        }
    }

    /// 辅助技术 SelectionItem 写动作。
    fn change(&mut self, index: usize, event: &ChangeEvent) {
        if event.subject() == ChangeSubject::Selected && event.proposed() {
            let source = Some(ChangeSource::of_input(event.source(), None));
            self.select(index, source);
        }
    }
}

fn focus_handler(
    slot: &Rc<RefCell<TabsAdapter>>,
    index: usize,
) -> impl FnMut(&mut FocusEvent) + 'static {
    let slot = Rc::clone(slot);
    move |event: &mut FocusEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.focus(index, event.origin());
        }
    }
}

fn blur_handler(slot: &Rc<RefCell<TabsAdapter>>) -> impl FnMut(&mut BlurEvent) + 'static {
    let slot = Rc::clone(slot);
    move |event: &mut BlurEvent| {
        let source = Some(ChangeSource::of_focus_origin(event.origin()));
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.focus_lost(source);
        }
    }
}

fn key_handler(
    slot: &Rc<RefCell<TabsAdapter>>,
    index: usize,
) -> impl FnMut(&mut KeyEvent) + 'static {
    let slot = Rc::clone(slot);
    move |event: &mut KeyEvent| {
        let handled = match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.key(index, event.key(), event.modifiers()),
            Err(_) => false,
        };
        if handled {
            event.consume();
        }
    }
}

fn click_handler(
    slot: &Rc<RefCell<TabsAdapter>>,
    index: usize,
) -> impl FnMut(&mut ClickEvent) + 'static {
    let slot = Rc::clone(slot);
    move |event: &mut ClickEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.click(index, event);
        }
    }
}

fn change_handler(
    slot: &Rc<RefCell<TabsAdapter>>,
    index: usize,
) -> impl FnMut(&mut ChangeEvent) + 'static {
    let slot = Rc::clone(slot);
    move |event: &mut ChangeEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.change(index, event);
        }
    }
}

fn selection_sources(selection: &TabsSelection, len: usize) -> Vec<BoolSource> {
    match selection {
        TabsSelection::Uncontrolled(initial) => (0..len)
            .map(|index| {
                let selected = initial.is_some_and(|selected| selected == index && index < len);
                BoolSource::signal(signal(selected))
            })
            .collect(),
        TabsSelection::Controlled(signal) => {
            let external = ExternalSelection::Signal(*signal);
            (0..len)
                .map(|index| BoolSource::memo(memo(move || external.current() == Some(index))))
                .collect()
        }
        TabsSelection::ControlledMemo(source) => {
            let external = ExternalSelection::Memo(*source);
            (0..len)
                .map(|index| BoolSource::memo(memo(move || external.current() == Some(index))))
                .collect()
        }
    }
}

fn external_of(selection: &TabsSelection) -> Option<ExternalSelection> {
    match selection {
        TabsSelection::Uncontrolled(_) => None,
        TabsSelection::Controlled(signal) => Some(ExternalSelection::Signal(*signal)),
        TabsSelection::ControlledMemo(source) => Some(ExternalSelection::Memo(*source)),
    }
}

/// 挂载一个 tablist 实例。
pub(crate) fn mount_tabs(
    tabs: Vec<TabEntry>,
    selection: TabsSelection,
    on_change: TabsHandler,
    options: TabsOptions,
) -> MountResult<MountPlan> {
    for tab in &tabs {
        validate_label(&tab.label)?;
        validate_access_key(tab.access_key)?;
    }
    let len = tabs.len();
    let tab_refs: Vec<ElementRef> = (0..len).map(|_| element_ref()).collect();
    let panel_refs: Vec<ElementRef> = (0..len).map(|_| element_ref()).collect();
    let ownership = if external_of(&selection).is_some() {
        SelectionOwnership::Controlled
    } else {
        SelectionOwnership::Uncontrolled
    };
    let config = TabsConfig {
        activation: options.activation_value(),
        selection: ownership,
        direction: options.direction_value(),
        wrap: options.wrap_value(),
        typeahead_timeout: options.typeahead_timeout_value(),
    };
    let items: Vec<RovingItem<ElementRef>> = tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            RovingItem::with_disabled(tab_refs[index], tab.label.clone(), tab.disabled)
        })
        .collect();
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let key = host
        .start(TabsBehavior::new(config, items))
        .map_err(|_| MountError::Setup("tabs behavior host is stopped or exhausted"))?;
    let initial = match &selection {
        TabsSelection::Uncontrolled(initial) => initial.filter(|index| *index < len),
        TabsSelection::Controlled(signal) => signal.get().filter(|index| *index < len),
        TabsSelection::ControlledMemo(memo) => memo.get().filter(|index| *index < len),
    };
    let _ = host.dispatch(&key, TabsEvent::SetSelected(initial));
    let (tab_stop, selected_flags) = {
        let state = host
            .state(&key)
            .ok_or(MountError::Setup("tabs behavior state is unavailable"))?;
        let tab_stop = state.tab_stop();
        let selected: Vec<bool> = (0..len).map(|index| state.is_selected(index)).collect();
        (tab_stop, selected)
    };
    let tab_stops: Vec<Signal<bool>> = (0..len)
        .map(|index| signal(tab_stop == Some(index)))
        .collect();
    let selected = selection_sources(&selection, len);
    debug_assert_eq!(selected.len(), selected_flags.len());
    for (source, flag) in selected.iter().zip(selected_flags) {
        source.set(flag);
    }
    let external = external_of(&selection);
    let slot = Rc::new(RefCell::new(TabsAdapter {
        host,
        key,
        targets: tab_refs.clone(),
        tab_stops: tab_stops.clone(),
        selected: selected.clone(),
        external,
        on_change,
        suppressed_focus: None,
        focused: None,
    }));
    let mut root_children = Vec::with_capacity(len + 1);
    root_children.push(tablist_node(
        &tabs,
        &tab_refs,
        &panel_refs,
        &tab_stops,
        &selected,
        &slot,
    ));
    for (index, tab) in tabs.into_iter().enumerate() {
        root_children.push(panel_show(
            tab.content,
            tab_refs[index],
            panel_refs[index],
            selected[index].read(),
        ));
    }
    Ok(MountPlan::new(vec![styled_element(
        "view",
        Vec::new(),
        root_styles(),
        Vec::new(),
        root_children,
    )]))
}

#[allow(
    clippy::too_many_arguments,
    reason = "the argument list mirrors the per-tab bindings; grouping them would only move the same fields"
)]
fn tablist_node(
    tabs: &[TabEntry],
    tab_refs: &[ElementRef],
    panel_refs: &[ElementRef],
    tab_stops: &[Signal<bool>],
    selected: &[BoolSource],
    slot: &Rc<RefCell<TabsAdapter>>,
) -> PlanNode {
    let mut children = Vec::with_capacity(tabs.len());
    for (index, tab) in tabs.iter().enumerate() {
        let mut attrs = vec![
            semantic_role(Role::Tab),
            semantic_label(Read::Static(tab.label.clone())),
            keyed_attr(
                "disabled",
                AttrKey::Disabled,
                Read::<bool>::Static(tab.disabled),
            ),
            semantic_state(AttrKey::Selected, selected[index].read()),
            keyed_attr("tab-index", AttrKey::TabIndex, Read::from(tab_stops[index])),
            semantic_relation(AttrKey::Controls, panel_refs[index]),
            on_focus(focus_handler(slot, index)),
            on_blur(blur_handler(slot)),
            on_keydown(key_handler(slot, index)),
            on_click(click_handler(slot, index)),
            on_change(change_handler(slot, index)),
        ];
        if let Some(key) = tab.access_key {
            attrs.push(keyed_attr(
                "access-key",
                AttrKey::AccessKey,
                Read::<String>::Static(key.to_string()),
            ));
        }
        children.push(styled_element_with_ref(
            "view",
            tab_refs[index],
            attrs,
            tab_styles(),
            Vec::new(),
            vec![PlanNode::Text(Read::Static(tab.label.clone()))],
        ));
    }
    let attrs: Vec<Attr> = vec![
        semantic_role(Role::TabList),
        semantic_text(AttrKey::Orientation, "horizontal"),
    ];
    styled_element("view", attrs, tablist_styles(), Vec::new(), children)
}

/// 一个 tabpanel 的条件挂载。
///
/// 未选中的面板不进入结构：UIA 树、命中与布局只看到当前面板，内容 factory
/// 也只在面板被选中时运行一次。面板重新出现时重新绑定同一个 `panel_ref`，
/// tab 的 `controls` 关系因此在选中期间解析为稳定节点身份。
fn panel_show(
    content: Option<ChildrenFactory>,
    tab_ref: ElementRef,
    panel_ref: ElementRef,
    when: Read<bool>,
) -> PlanNode {
    let content = content.map(Rc::new);
    show(
        when,
        move || {
            let attrs = vec![
                semantic_role(Role::TabPanel),
                semantic_relation(AttrKey::LabelledBy, tab_ref),
            ];
            let children = match &content {
                Some(content) => {
                    let content = Rc::clone(content);
                    vec![PlanNode::Factory(ChildrenFactory::from(move || {
                        content.mount()
                    }))]
                }
                None => Vec::new(),
            };
            Ok(MountPlan::new(vec![styled_element_with_ref(
                "view",
                panel_ref,
                attrs,
                panel_styles(),
                Vec::new(),
                children,
            )]))
        },
        None,
    )
}

/// 动作组件必须能导出可访问名称；空标签在挂载期拒绝。
fn validate_label(label: &str) -> MountResult<()> {
    if label.trim().is_empty() {
        Err(MountError::Component("Tabs"))
    } else {
        Ok(())
    }
}

/// 空白字符不是可激活的助记符。
fn validate_access_key(key: Option<char>) -> MountResult<()> {
    match key {
        Some(key) if key.is_whitespace() => Err(MountError::Component("Tabs")),
        _ => Ok(()),
    }
}
