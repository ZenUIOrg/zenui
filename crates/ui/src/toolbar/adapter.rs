//! `Toolbar` 的 roving 适配器与挂载装配。
//!
//! 工具栏自己只拥有导航状态：成员顺序、组内唯一 tab stop、方向/Home/End、
//! 循环、禁用跳过由跨原语 [`RovingScope`](zenui_behavior::roving::RovingScope) 协调，
//! 每个成员只订阅与自身键相关的 tab stop 变更通知（`follow`），配合注入时钟的
//! [`Typeahead`] 完成字符查找。`ToolbarButton`/`ToolbarIconButton` 的按下瞬态与
//! 激活属于 [`Pressable`](zenui_behavior::pressable)，`ToolbarToggleButton` 使用原生
//! `<button>` 切换路径；适配器只把方向/字符键接到 `RovingScope`，并把焦点落到成员引用。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::roving::{
    RovingAxis, RovingDirection, RovingMember, RovingMemberGuard, RovingScope,
    RovingScopeSubscription,
};
use zenui_runtime::{
    ElementRef, Key, KeyEvent, MountError, MountPlan, MountResult, Read, RuntimeClock, Signal,
    Typeahead, TypeaheadItem, element_ref, mount_cx, signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Attr, FocusEvent, PlanNode, keyed_attr, on_focus, semantic_label, semantic_role, semantic_text,
};

use super::styles::{group_styles, root_styles, separator_styles};
use super::{PreparedItem, PreparedKind, ToolbarFocus, ToolbarGroup, ToolbarOptions};

/// 已挂载的适配槽与每个成员的 tab stop 镜像。
type MountedAdapter = (Rc<RefCell<ToolbarAdapter>>, Vec<Signal<bool>>);
use crate::action::{
    ActionKeyHook, action_button_node, action_button_styles, action_children,
    action_icon_button_node, require_access_key, require_icon, require_label,
};
use crate::toggle::toolbar_toggle_element;

/// 工具栏 roving 组的共享适配槽。
pub(crate) struct ToolbarAdapter {
    scope: RovingScope,
    keys: Vec<String>,
    labels: Vec<String>,
    disabled: Vec<bool>,
    refs: Vec<ElementRef>,
    clock: RuntimeClock,
    typeahead: Typeahead,
    subscriptions: Vec<RovingScopeSubscription>,
    guards: Vec<RovingMemberGuard>,
}

impl ToolbarAdapter {
    /// 创建跨原语 [`RovingScope`]、成员注册守卫与选择性 `follow` 订阅。
    fn mount(
        direction: RovingDirection,
        wrap: bool,
        typeahead_timeout: Duration,
        items: &[(ElementRef, String, bool)],
    ) -> Result<MountedAdapter, MountError> {
        let mut cx = mount_cx()?;
        let clock = cx.clock()?;
        let scope = RovingScope::new(RovingAxis::Horizontal, direction, wrap);
        let mut keys = Vec::with_capacity(items.len());
        let mut labels = Vec::with_capacity(items.len());
        let mut disabled = Vec::with_capacity(items.len());
        let mut refs = Vec::with_capacity(items.len());
        let mut guards = Vec::with_capacity(items.len());
        for (index, (target, label, is_disabled)) in items.iter().enumerate() {
            let key = index.to_string();
            let member = RovingMember::new(key.clone())
                .disabled(*is_disabled)
                .focusable(!*is_disabled);
            guards.push(scope.register(member));
            keys.push(key);
            labels.push(label.clone());
            disabled.push(*is_disabled);
            refs.push(*target);
        }
        let initial_stop = scope.stop();
        let mut tab_stops = Vec::with_capacity(items.len());
        let mut subscriptions = Vec::with_capacity(items.len());
        for key in &keys {
            let stop_signal = signal(initial_stop.as_deref() == Some(key.as_str()));
            let follow_scope = scope.clone();
            let follow_key = key.clone();
            let follow_signal = stop_signal;
            subscriptions.push(scope.follow(key.clone(), move || {
                let is_stop = follow_scope.stop().as_deref() == Some(follow_key.as_str());
                if follow_signal.get() != is_stop {
                    follow_signal.set(is_stop);
                }
            }));
            tab_stops.push(stop_signal);
        }
        let adapter = Rc::new(RefCell::new(Self {
            scope,
            keys,
            labels,
            disabled,
            refs,
            clock,
            typeahead: Typeahead::new(typeahead_timeout),
            subscriptions,
            guards,
        }));
        let cleanup_adapter = Rc::downgrade(&adapter);
        cx.on_cleanup(move || {
            if let Some(adapter) = cleanup_adapter.upgrade()
                && let Ok(mut adapter) = adapter.try_borrow_mut()
            {
                // 先撤销订阅再释放成员守卫，避免卸载期间触发信号写入。
                adapter.subscriptions.clear();
                adapter.guards.clear();
            }
        })?;
        Ok((adapter, tab_stops))
    }

    fn current_index(&self) -> Option<usize> {
        let stop = self.scope.stop()?;
        self.keys.iter().position(|key| key == &stop)
    }

    /// 焦点落到成员：记住位置并经 `RovingScope` 仅通知旧/新 tab stop 成员。
    fn focus(&mut self, index: usize) {
        if let Some(key) = self.keys.get(index) {
            self.scope.focus(key);
        }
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
            Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End => {
                self.typeahead.reset();
                let from = self.scope.stop().unwrap_or_default();
                if let Some(next_key) = self.scope.handle_key(event.key(), &from)
                    && let Some(index) = self.keys.iter().position(|key| key == &next_key)
                {
                    let _ = self.refs[index].focus();
                }
                true
            }
            Key::ArrowUp | Key::ArrowDown => {
                self.typeahead.reset();
                true
            }
            Key::Character(character) if !character.is_control() => {
                let now = self.clock.now();
                let candidates: Vec<TypeaheadItem<'_>> = self
                    .labels
                    .iter()
                    .zip(self.disabled.iter())
                    .map(|(label, is_disabled)| TypeaheadItem::new(label, !*is_disabled))
                    .collect();
                let current = self.current_index();
                if let Some(index) =
                    self.typeahead
                        .select(&character.to_string(), now, &candidates, current)
                {
                    let key = self.keys[index].clone();
                    self.scope.focus(&key);
                    let _ = self.refs[index].focus();
                }
                true
            }
            _ => false,
        }
    }
}

/// 挂载一个工具栏：校验成员、建立 roving 作用域并装配分组结构。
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
        let items: Vec<(ElementRef, String, bool)> = prepared
            .iter()
            .enumerate()
            .map(|(index, item)| (refs[index], item.label.clone(), item.disabled))
            .collect();
        let (adapter, stops) = ToolbarAdapter::mount(
            options.direction,
            options.wrap,
            options.typeahead_timeout,
            &items,
        )?;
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
        children.push(crate::ui_element(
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
    Ok(MountPlan::new(vec![crate::ui_element(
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
    crate::ui_element(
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
            action_button_node(target, item.label, on_click, options, attrs, key_hook)
        }
        PreparedKind::IconButton {
            icon,
            on_click,
            options,
        } => action_icon_button_node(target, item.label, icon, on_click, options, attrs, key_hook),
        PreparedKind::ToggleButton {
            pressed,
            on_change,
            options,
        } => {
            require_label(&item.label, "ToolbarToggleButton")?;
            if let Some(icon) = options.icon {
                require_icon(icon, "ToolbarToggleButton")?;
            }
            require_access_key(options.access_key, "ToolbarToggleButton")?;
            let mut extra = attrs;
            if let Some(ch) = options.access_key_value() {
                extra.push(zenui_view::attr("access-key", Read::Static(ch.to_string())));
            }
            let children = action_children(item.label.clone(), options.icon, options.icon_position);
            Ok(toolbar_toggle_element(
                target,
                item.label,
                pressed,
                on_change,
                item.disabled,
                extra,
                key_hook,
                action_button_styles(options.variant, options.size),
                children,
            ))
        }
    }
}
