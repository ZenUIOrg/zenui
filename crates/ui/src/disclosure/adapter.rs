//! 展开/折叠组件的行为适配、状态投影与挂载计划装配。
//!
//! 行为拥有展开值、单开/多开策略与禁用门；组件只把输入翻译成
//! [`DisclosureEvent`] 并把命令落到内容挂载与业务回调。
//!
//! 受控模式的手势流程是“先对齐、再切换、最后只回调一次”：
//!
//! 1. 把手势前的父级权威值逐项 `SetExpanded` 给行为，清掉上一次尚未确认的
//!    请求；
//! 2. 派发 `Toggle`，收集行为产生的 Open/Close 命令；
//! 3. 从父级值出发按命令顺序推导提案集合，与手势前的值比较一次；不同才
//!    调用 `on_change`。
//!
//! 对齐阶段可能因单开策略产生关闭兄弟项的命令，但那是权威值的收敛，不是
//! 用户手势，因此不回调。非受控模式直接用行为已提交的展开集合作回调。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::disclosure::{
    DisclosureBehavior, DisclosureConfig, DisclosureEvent, DisclosureItem, DisclosureOwnership,
    DisclosurePolicy,
};
use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, RuntimeClock};
use zenui_runtime::{
    ElementRef, Memo, MountError, MountPlan, MountResult, Signal, element_ref, memo, mount_cx,
    signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    ChangeEvent, ChangeSubject, ChildrenFactory, ClickEvent, FocusEvent, Key, KeyEvent, Modifiers,
    PlanNode, Read, keyed_attr, on_change, on_click, on_focus, on_keydown, semantic_label,
    semantic_relation, semantic_role, semantic_state, semantic_text, show,
};

use super::styles::{header_styles, icon_styles, panel_styles, root_styles};
use super::{AccordionExpansion, AccordionItem, AccordionPolicy, CollapsibleOpen};
use crate::props::BoolSource;

/// 展开集合的变化回调；组件层只经这一个入口通知父级。
pub(crate) type ChangeCallback = Rc<dyn Fn(&[usize])>;

/// 组件内部的展开成员。
pub(crate) struct DisclosureEntry {
    pub(crate) label: String,
    pub(crate) disabled: bool,
    pub(crate) access_key: Option<char>,
    pub(crate) content: Option<ChildrenFactory>,
}

impl From<AccordionItem> for DisclosureEntry {
    fn from(item: AccordionItem) -> Self {
        Self {
            label: item.label,
            disabled: item.disabled,
            access_key: item.access_key,
            content: item.content,
        }
    }
}

/// 展开值来源。
pub(crate) enum ExpansionSource {
    Uncontrolled(Vec<usize>),
    Controlled(Signal<Vec<usize>>),
    ControlledMemo(Memo<Vec<usize>>),
}

impl From<AccordionExpansion> for ExpansionSource {
    fn from(value: AccordionExpansion) -> Self {
        match value {
            AccordionExpansion::Uncontrolled(indices) => Self::Uncontrolled(indices),
            AccordionExpansion::Controlled(signal) => Self::Controlled(signal),
            AccordionExpansion::ControlledMemo(memo) => Self::ControlledMemo(memo),
        }
    }
}

impl From<CollapsibleOpen> for ExpansionSource {
    fn from(value: CollapsibleOpen) -> Self {
        match value {
            CollapsibleOpen::Uncontrolled(false) => Self::Uncontrolled(Vec::new()),
            CollapsibleOpen::Uncontrolled(true) => Self::Uncontrolled(vec![0]),
            // 单成员布尔值是集合模型的特例；桥接派生而不是另建一份可写
            // 状态，父级值仍是唯一权威。
            CollapsibleOpen::Controlled(signal) => {
                Self::ControlledMemo(memo(move || boolean_set(signal.get())))
            }
            CollapsibleOpen::ControlledMemo(source) => {
                Self::ControlledMemo(memo(move || boolean_set(source.get())))
            }
        }
    }
}

fn boolean_set(open: bool) -> Vec<usize> {
    if open { vec![0] } else { Vec::new() }
}

impl ExpansionSource {
    fn is_controlled(&self) -> bool {
        !matches!(self, Self::Uncontrolled(_))
    }

    fn initial(&self, len: usize, policy: AccordionPolicy) -> Vec<usize> {
        match self {
            Self::Uncontrolled(indices) => normalize(indices.clone(), len, policy),
            Self::Controlled(signal) => normalize(signal.get(), len, policy),
            Self::ControlledMemo(memo) => normalize(memo.get(), len, policy),
        }
    }

    fn handle(&self) -> Option<ExpansionHandle> {
        match self {
            Self::Uncontrolled(_) => None,
            Self::Controlled(signal) => Some(ExpansionHandle::Signal(*signal)),
            Self::ControlledMemo(memo) => Some(ExpansionHandle::Memo(*memo)),
        }
    }
}

/// 父级持有的展开集合。
#[derive(Clone, Copy)]
enum ExpansionHandle {
    Signal(Signal<Vec<usize>>),
    Memo(Memo<Vec<usize>>),
}

impl ExpansionHandle {
    fn current(self, len: usize, policy: AccordionPolicy) -> Vec<usize> {
        let raw = match self {
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
        };
        normalize(raw, len, policy)
    }
}

fn normalize(mut indices: Vec<usize>, len: usize, policy: AccordionPolicy) -> Vec<usize> {
    indices.retain(|index| *index < len);
    indices.sort_unstable();
    indices.dedup();
    if policy.is_single() {
        indices.truncate(1);
    }
    indices
}

/// 一个展开组实例的事件适配槽。
struct DisclosureAdapter {
    host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
    key: BehaviorKey<DisclosureBehavior<ElementRef>>,
    targets: Vec<ElementRef>,
    expanded: Vec<BoolSource>,
    external: Option<ExpansionHandle>,
    policy: AccordionPolicy,
    on_change: ChangeCallback,
}

impl DisclosureAdapter {
    /// 受控对齐：把父级权威值逐项同步给行为，并清掉未确认的请求。
    fn sync_controlled(&mut self) {
        let Some(external) = self.external else {
            return;
        };
        let set = external.current(self.targets.len(), self.policy);
        for index in 0..self.targets.len() {
            let _ = self.host.dispatch(
                &self.key,
                DisclosureEvent::SetExpanded {
                    index,
                    expanded: set.contains(&index),
                },
            );
        }
    }

    fn state_open(&self) -> Vec<usize> {
        self.host
            .state(&self.key)
            .map(|state| state.open_indices().collect())
            .unwrap_or_default()
    }

    /// 手势前的权威集合：受控模式读父级，非受控模式读行为。
    fn before(&self) -> Vec<usize> {
        match self.external {
            Some(external) => external.current(self.targets.len(), self.policy),
            None => self.state_open(),
        }
    }

    fn index_of(&self, target: &ElementRef) -> Option<usize> {
        self.targets
            .iter()
            .position(|candidate| candidate == target)
    }

    /// 从手势前的集合出发按命令顺序推导提案。
    fn proposed(&self, before: &[usize], commands: &[Command<ElementRef>]) -> Vec<usize> {
        let mut proposed = before.to_vec();
        for command in commands {
            match command {
                Command::Open { target, .. } => {
                    if let Some(index) = self.index_of(target)
                        && !proposed.contains(&index)
                    {
                        proposed.push(index);
                    }
                }
                Command::Close { target, .. } => {
                    if let Some(index) = self.index_of(target) {
                        proposed.retain(|candidate| *candidate != index);
                    }
                }
                _ => {}
            }
        }
        normalize(proposed, self.targets.len(), self.policy)
    }

    /// 把非受控展开状态镜像到属性绑定。
    fn project(&mut self) {
        let Some(state) = self.host.state(&self.key) else {
            return;
        };
        for (index, source) in self.expanded.iter().enumerate() {
            source.set(state.is_open(index));
        }
    }

    fn toggle(&mut self, index: usize) {
        self.sync_controlled();
        let before = self.before();
        let commands = self
            .host
            .dispatch(&self.key, DisclosureEvent::Toggle(index))
            .into_commands();
        if self.external.is_some() {
            let proposed = self.proposed(&before, &commands);
            if proposed != before {
                self.on_change.as_ref()(&proposed);
            }
        } else {
            self.project();
            let after = self.state_open();
            if after != before {
                self.on_change.as_ref()(&after);
            }
        }
    }

    fn click(&mut self, index: usize) {
        self.toggle(index);
        if let Some(target) = self.targets.get(index).copied() {
            let _ = target.focus();
        }
    }

    fn key(&mut self, index: usize, key: Key, modifiers: Modifiers) -> bool {
        if modifiers.control() || modifiers.alt() || modifiers.meta() {
            return false;
        }
        match key {
            Key::Enter | Key::Space => {
                self.toggle(index);
                true
            }
            _ => false,
        }
    }

    /// 当前呈现的展开值；受控模式读父级，非受控模式读行为。
    fn is_open(&self, index: usize) -> bool {
        match self.external {
            Some(external) => external
                .current(self.targets.len(), self.policy)
                .contains(&index),
            None => self
                .host
                .state(&self.key)
                .is_some_and(|state| state.is_open(index)),
        }
    }

    /// 辅助技术 ExpandCollapse 写动作。
    fn change(&mut self, index: usize, event: &ChangeEvent) {
        if event.subject() == ChangeSubject::Selected {
            return;
        }
        if event.proposed() != self.is_open(index) {
            self.toggle(index);
        }
    }
}

fn focus_handler(slot: &Rc<RefCell<DisclosureAdapter>>) -> impl FnMut(&mut FocusEvent) + 'static {
    let slot = Rc::clone(slot);
    move |_event| {
        // 处理器本身让标题进入焦点顺序；展开状态不随焦点改变。
        let _ = slot.try_borrow_mut();
    }
}

fn key_handler(
    slot: &Rc<RefCell<DisclosureAdapter>>,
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
    slot: &Rc<RefCell<DisclosureAdapter>>,
    index: usize,
) -> impl FnMut(&mut ClickEvent) + 'static {
    let slot = Rc::clone(slot);
    move |_event| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.click(index);
        }
    }
}

fn change_handler(
    slot: &Rc<RefCell<DisclosureAdapter>>,
    index: usize,
) -> impl FnMut(&mut ChangeEvent) + 'static {
    let slot = Rc::clone(slot);
    move |event: &mut ChangeEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.change(index, event);
        }
    }
}

/// 挂载一个展开组。
pub(crate) fn mount_disclosure(
    entries: Vec<DisclosureEntry>,
    expansion: ExpansionSource,
    policy: AccordionPolicy,
    on_change: ChangeCallback,
    component: &'static str,
    heading_level: Option<u8>,
) -> MountResult<MountPlan> {
    for entry in &entries {
        validate_label(&entry.label, component)?;
        validate_access_key(entry.access_key, component)?;
    }
    let len = entries.len();
    let header_refs: Vec<ElementRef> = (0..len).map(|_| element_ref()).collect();
    let panel_refs: Vec<ElementRef> = (0..len).map(|_| element_ref()).collect();
    let ownership = if expansion.is_controlled() {
        DisclosureOwnership::Controlled
    } else {
        DisclosureOwnership::Uncontrolled
    };
    let disclosure_policy = if policy.is_single() {
        DisclosurePolicy::Single
    } else {
        DisclosurePolicy::Multiple
    };
    let config = DisclosureConfig {
        policy: disclosure_policy,
        ownership,
    };
    let items: Vec<DisclosureItem<ElementRef>> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| DisclosureItem::with_disabled(header_refs[index], entry.disabled))
        .collect();
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let key = host
        .start(DisclosureBehavior::new(config, items))
        .map_err(|_| MountError::Setup("disclosure behavior host is stopped or exhausted"))?;
    let initial = expansion.initial(len, policy);
    for index in 0..len {
        let _ = host.dispatch(
            &key,
            DisclosureEvent::SetExpanded {
                index,
                expanded: initial.contains(&index),
            },
        );
    }
    let open_flags: Vec<bool> = {
        let state = host.state(&key).ok_or(MountError::Setup(
            "disclosure behavior state is unavailable",
        ))?;
        (0..len).map(|index| state.is_open(index)).collect()
    };
    let expanded: Vec<BoolSource> = match &expansion {
        ExpansionSource::Uncontrolled(_) => open_flags
            .iter()
            .map(|open| BoolSource::signal(signal(*open)))
            .collect(),
        ExpansionSource::Controlled(signal) => {
            let handle = ExpansionHandle::Signal(*signal);
            (0..len)
                .map(|index| {
                    BoolSource::memo(memo(move || handle.current(len, policy).contains(&index)))
                })
                .collect()
        }
        ExpansionSource::ControlledMemo(source) => {
            let handle = ExpansionHandle::Memo(*source);
            (0..len)
                .map(|index| {
                    BoolSource::memo(memo(move || handle.current(len, policy).contains(&index)))
                })
                .collect()
        }
    };
    let slot = Rc::new(RefCell::new(DisclosureAdapter {
        host,
        key,
        targets: header_refs.clone(),
        expanded: expanded.clone(),
        external: expansion.handle(),
        policy,
        on_change,
    }));
    let mut root_children = Vec::with_capacity(len * 2);
    for (index, entry) in entries.into_iter().enumerate() {
        root_children.push(header_node(
            &entry,
            index,
            header_refs[index],
            panel_refs[index],
            expanded[index],
            &slot,
            heading_level,
        ));
        root_children.push(panel_show(
            entry.content,
            header_refs[index],
            panel_refs[index],
            expanded[index].read(),
        ));
    }
    Ok(MountPlan::new(vec![crate::ui_element(
        "view",
        Vec::new(),
        root_styles(),
        Vec::new(),
        root_children,
    )]))
}

fn header_node(
    entry: &DisclosureEntry,
    index: usize,
    header_ref: ElementRef,
    panel_ref: ElementRef,
    expanded: BoolSource,
    slot: &Rc<RefCell<DisclosureAdapter>>,
    heading_level: Option<u8>,
) -> PlanNode {
    let mut attrs = vec![
        semantic_role(Role::Button),
        semantic_label(Read::Static(entry.label.clone())),
        semantic_state(AttrKey::Expanded, expanded.read()),
        keyed_attr(
            "disabled",
            AttrKey::Disabled,
            Read::<bool>::Static(entry.disabled),
        ),
        semantic_relation(AttrKey::Controls, panel_ref),
        on_focus(focus_handler(slot)),
        on_keydown(key_handler(slot, index)),
        on_click(click_handler(slot, index)),
        on_change(change_handler(slot, index)),
    ];
    if let Some(key) = entry.access_key {
        attrs.push(keyed_attr(
            "access-key",
            AttrKey::AccessKey,
            Read::<String>::Static(key.to_string()),
        ));
    }
    let icon = crate::ui_element(
        "icon",
        vec![keyed_attr(
            "glyph",
            AttrKey::Glyph,
            expanded.icon_glyph(
                zenui_icons_lucide::CHEVRON_UP,
                zenui_icons_lucide::CHEVRON_DOWN,
            ),
        )],
        icon_styles(),
        Vec::new(),
        Vec::new(),
    );
    let button = crate::ui_element_with_ref(
        "view",
        header_ref,
        attrs,
        header_styles(),
        Vec::new(),
        vec![icon, PlanNode::Text(Read::Static(entry.label.clone()))],
    );
    match heading_level {
        // heading 里只有按钮：读屏按标题导航时直接落到可激活的按钮上。
        Some(level) => crate::ui_element(
            "view",
            vec![
                semantic_role(Role::Heading),
                semantic_text(AttrKey::Level, Read::<String>::Static(level.to_string())),
            ],
            &zenui_style::cascade::Sheet::EMPTY,
            Vec::new(),
            vec![button],
        ),
        None => button,
    }
}

/// 一个内容面板的条件挂载。
fn panel_show(
    content: Option<ChildrenFactory>,
    header_ref: ElementRef,
    panel_ref: ElementRef,
    when: Read<bool>,
) -> PlanNode {
    let content = content.map(Rc::new);
    show(
        when,
        move || {
            let attrs = vec![
                semantic_role(Role::Group),
                semantic_relation(AttrKey::LabelledBy, header_ref),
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
            Ok(MountPlan::new(vec![crate::ui_element_with_ref(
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

fn validate_label(label: &str, component: &'static str) -> MountResult<()> {
    if label.trim().is_empty() {
        Err(MountError::Component(component))
    } else {
        Ok(())
    }
}

fn validate_access_key(key: Option<char>, component: &'static str) -> MountResult<()> {
    match key {
        Some(key) if key.is_whitespace() => Err(MountError::Component(component)),
        _ => Ok(()),
    }
}
