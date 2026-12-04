//! `Toolbar` 的 roving 适配器与挂载装配。
//!
//! 工具栏自己只拥有导航状态：成员顺序、组内唯一 tab stop、方向/Home/End、
//! 循环、禁用跳过与 typeahead 都来自 C03 的
//! [`RovingBehavior`](zenui_behavior::roving::RovingBehavior)。每个成员的
//! 按下瞬态与激活属于动作组件的 [`Pressable`](zenui_behavior::pressable)；
//! 适配器只把方向/字符键接到 roving，并把焦点命令落到成员引用。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, RuntimeClock};
use zenui_behavior::roving::{RovingAxis, RovingBehavior, RovingConfig, RovingItem};
use zenui_runtime::{
    ElementRef, Key, KeyEvent, MountError, MountPlan, MountResult, Read, RovingMemory, Signal,
    element_ref, mount_cx, signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Attr, FocusEvent, PlanNode, keyed_attr, on_focus, semantic_label, semantic_role, semantic_text,
    styled_element,
};

use super::styles::{group_styles, root_styles, separator_styles};
use super::{PreparedItem, PreparedKind, ToolbarFocus, ToolbarGroup, ToolbarOptions};

/// 已挂载的适配槽与每个成员的 tab stop 镜像。
type MountedAdapter = (Rc<RefCell<ToolbarAdapter>>, Vec<Signal<bool>>);
use crate::action::{
    ActionKeyHook, button_node, icon_button_node, require_access_key, require_icon, require_label,
    toggle_button_node,
};

/// 工具栏 roving 组的共享适配槽。
pub(crate) struct ToolbarAdapter {
    host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
    key: BehaviorKey<RovingBehavior<ElementRef>>,
    tab_stops: Vec<Signal<bool>>,
}

impl ToolbarAdapter {
    /// 创建行为宿主与 tab stop 镜像；成员目标就是成员元素引用。
    fn mount(
        config: RovingConfig,
        items: Vec<RovingItem<ElementRef>>,
    ) -> Result<MountedAdapter, MountError> {
        let mut cx = mount_cx()?;
        let clock = cx.clock()?;
        let mut host = BehaviorHost::mount(&mut cx, clock)?;
        let key = host
            .start(RovingBehavior::new(config, items))
            .map_err(|_| MountError::Setup("toolbar behavior host is stopped or exhausted"))?;
        let (len, tab_stop) = match host.state(&key) {
            Some(state) => (state.len(), state.tab_stop()),
            None => (0, None),
        };
        let tab_stops: Vec<Signal<bool>> = (0..len)
            .map(|index| signal(tab_stop == Some(index)))
            .collect();
        let adapter = Rc::new(RefCell::new(Self {
            host,
            key,
            tab_stops: tab_stops.clone(),
        }));
        Ok((adapter, tab_stops))
    }

    fn dispatch(
        &mut self,
        event: zenui_behavior::roving::RovingEvent<ElementRef>,
    ) -> Vec<Command<ElementRef>> {
        self.host.dispatch(&self.key, event).into_commands()
    }

    fn apply(&mut self, commands: Vec<Command<ElementRef>>) {
        for command in commands {
            match command {
                Command::Focus(target) => {
                    let _ = target.focus();
                }
                other => {
                    let _ = other.apply();
                }
            }
        }
    }

    fn project(&mut self) {
        let Some(state) = self.host.state(&self.key) else {
            return;
        };
        let tab_stop = state.tab_stop();
        for (index, signal) in self.tab_stops.iter().enumerate() {
            let value = tab_stop == Some(index);
            if signal.get() != value {
                signal.set(value);
            }
        }
    }

    /// 焦点落到成员：记住位置并重算 tab stop。
    fn focus(&mut self, index: usize) {
        self.dispatch(zenui_behavior::roving::RovingEvent::Focus(index));
        self.project();
    }

    /// 导航键与 typeahead；返回是否消费该键。
    ///
    /// Enter/Space 不在这里处理：它们留在可按下行为里，一次按键只有一条
    /// 激活路径。Ctrl/Alt/Meta 组合不是导航输入，同样交还给运行时。
    /// 活动成员只由焦点事件与导航本身推进，不从“事件被派发到哪个节点”
    /// 推断：合成输入可以把 keydown 送到非焦点节点，行为仍按 roving 状态
    /// 移动。
    fn key(&mut self, event: &mut KeyEvent) -> bool {
        let modifiers = event.modifiers();
        if modifiers.control() || modifiers.alt() || modifiers.meta() {
            return false;
        }
        match event.key() {
            Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End => {
                let commands = self.dispatch(zenui_behavior::roving::RovingEvent::Key(event.key()));
                self.apply(commands);
                self.project();
                true
            }
            Key::Character(character) if !character.is_control() => {
                let now = self.host.now();
                let commands = self.dispatch(zenui_behavior::roving::RovingEvent::Text {
                    text: character.to_string(),
                    now,
                });
                self.apply(commands);
                self.project();
                true
            }
            _ => false,
        }
    }
}

/// 挂载一个工具栏：校验成员、建立 roving 宿主并装配分组结构。
pub(crate) fn mount_toolbar(
    groups: Vec<ToolbarGroup>,
    label: Read<String>,
    options: ToolbarOptions,
) -> MountResult<MountPlan> {
    if label
        .clone()
        .read_once()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err(MountError::Component("Toolbar"));
    }
    let mut prepared: Vec<PreparedItem> = Vec::new();
    for group in &groups {
        if let Some(label) = &group.label
            && label.trim().is_empty()
        {
            return Err(MountError::Component("Toolbar"));
        }
        for item in &group.items {
            prepared.push(prepare_item(item));
        }
    }
    for item in &prepared {
        require_label(&item.label, "Toolbar")?;
        if let PreparedKind::IconButton { icon, .. } = &item.kind {
            require_icon(icon, "Toolbar")?;
        }
        require_access_key(item.access_key(), "Toolbar")?;
    }

    let refs: Vec<ElementRef> = (0..prepared.len()).map(|_| element_ref()).collect();
    let mut tab_stops: Vec<Signal<bool>> = Vec::new();
    let mut slot = None;
    if options.focus == ToolbarFocus::Roving {
        let items: Vec<RovingItem<ElementRef>> = prepared
            .iter()
            .enumerate()
            .map(|(index, item)| {
                RovingItem::with_disabled(refs[index], item.label.clone(), item.disabled)
            })
            .collect();
        let config = RovingConfig {
            axis: RovingAxis::Horizontal,
            direction: options.direction,
            wrap: options.wrap,
            memory: RovingMemory::Remembered,
            preferred: None,
            typeahead_timeout: options.typeahead_timeout,
        };
        let (adapter, stops) = ToolbarAdapter::mount(config, items)?;
        slot = Some(adapter);
        tab_stops = stops;
    }

    let mut children = Vec::new();
    let mut flat = prepared.into_iter();
    let mut index = 0;
    for group in groups {
        if group.items.is_empty() {
            continue;
        }
        if !children.is_empty() {
            children.push(separator_node());
        }
        let group_label = group.label;
        let mut members = Vec::with_capacity(group.items.len());
        for _ in &group.items {
            let item = flat
                .next()
                .ok_or(MountError::Setup("toolbar preparation lost a member"))?;
            let (attrs, key_hook) = match &slot {
                Some(slot) => (
                    vec![
                        keyed_attr("tab-index", AttrKey::TabIndex, Read::from(tab_stops[index])),
                        on_focus(focus_handler(Rc::clone(slot), index)),
                    ],
                    Some(key_handler(Rc::clone(slot))),
                ),
                None => (Vec::new(), None),
            };
            members.push(member_node(item, refs[index], attrs, key_hook)?);
            index += 1;
        }
        let attrs = match &group_label {
            Some(label) => vec![
                semantic_role(Role::Group),
                semantic_label(Read::Static(label.clone())),
            ],
            None => Vec::new(),
        };
        children.push(styled_element(
            "view",
            attrs,
            group_styles(),
            Vec::new(),
            members,
        ));
    }

    let attrs = vec![
        semantic_role(Role::Toolbar),
        semantic_text(AttrKey::Orientation, "horizontal"),
        semantic_label(label),
    ];
    Ok(MountPlan::new(vec![styled_element(
        "view",
        attrs,
        root_styles(),
        Vec::new(),
        children,
    )]))
}

fn prepare_item(item: &super::ToolbarItem) -> PreparedItem {
    match item {
        super::ToolbarItem::Button(item) => {
            let disabled = item.options.static_disabled(item.disabled);
            PreparedItem {
                label: item.label.clone(),
                disabled,
                kind: PreparedKind::Button {
                    on_click: item.on_click.clone(),
                    options: item.options.clone().into_static_item(item.disabled),
                },
            }
        }
        super::ToolbarItem::IconButton(item) => {
            let disabled = item.options.static_disabled(item.disabled);
            PreparedItem {
                label: item.label.clone(),
                disabled,
                kind: PreparedKind::IconButton {
                    icon: item.icon,
                    on_click: item.on_click.clone(),
                    options: item.options.clone().into_static_item(item.disabled),
                },
            }
        }
        super::ToolbarItem::ToggleButton(item) => {
            let disabled = item.options.static_disabled(item.disabled);
            PreparedItem {
                label: item.label.clone(),
                disabled,
                kind: PreparedKind::ToggleButton {
                    pressed: item.pressed.clone(),
                    on_change: item.on_change.clone(),
                    options: item.options.clone().into_static_item(item.disabled),
                },
            }
        }
    }
}

impl PreparedItem {
    fn access_key(&self) -> Option<char> {
        match &self.kind {
            PreparedKind::Button { options, .. } | PreparedKind::ToggleButton { options, .. } => {
                options.access_key_value()
            }
            PreparedKind::IconButton { options, .. } => options.access_key_value(),
        }
    }
}

fn separator_node() -> PlanNode {
    styled_element(
        "view",
        vec![
            semantic_role(Role::Separator),
            semantic_text(AttrKey::Orientation, "vertical"),
        ],
        separator_styles(),
        Vec::new(),
        Vec::new(),
    )
}

fn focus_handler(
    slot: Rc<RefCell<ToolbarAdapter>>,
    index: usize,
) -> impl FnMut(&mut FocusEvent) + 'static {
    move |_event| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.focus(index);
        }
    }
}

fn key_handler(slot: Rc<RefCell<ToolbarAdapter>>) -> ActionKeyHook {
    Rc::new(RefCell::new(move |event: &mut KeyEvent| {
        match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.key(event),
            Err(_) => false,
        }
    }))
}

fn member_node(
    item: PreparedItem,
    target: ElementRef,
    attrs: Vec<Attr>,
    key_hook: Option<ActionKeyHook>,
) -> MountResult<PlanNode> {
    match item.kind {
        PreparedKind::Button { on_click, options } => {
            button_node(target, item.label, on_click, options, attrs, key_hook)
        }
        PreparedKind::IconButton {
            icon,
            on_click,
            options,
        } => icon_button_node(target, item.label, icon, on_click, options, attrs, key_hook),
        PreparedKind::ToggleButton {
            pressed,
            on_change,
            options,
        } => toggle_button_node(
            target, item.label, pressed, on_change, options, attrs, key_hook,
        ),
    }
}
