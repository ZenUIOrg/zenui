//! `SegmentedControl` 的挂载与适配：roving、选择模型与可按下行为的唯一
//! 组合点。
//!
//! 组件不维护第二套导航、按压或选择状态：焦点移动交给 roving，激活交给
//! 每个分段的 `Pressable`，选择值与 active 由 `SelectionModel` 保存。适配器
//! 只翻译输入、在受控边界同步父级值，并把两条投影（tab stop 与 selected）
//! 写回属性绑定。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeReason, ChangeSource, Command, RuntimeClock,
    resolve_source,
};
use zenui_behavior::roving::{RovingAxis, RovingBehavior, RovingConfig, RovingItem};
use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionOutcome,
};
use zenui_runtime::{
    ChangeEvent, ElementRef, Key, KeyEvent, MountError, MountPlan, MountResult, Read, RovingMemory,
    Signal, element_ref, memo, mount_cx, signal,
};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    ChangeSubject, FocusEvent, keyed_attr, on_change, on_focus, semantic_label, semantic_role,
    semantic_state, semantic_text,
};

use super::styles::{root_styles, segment_styles};
use super::{SegmentEntry, SegmentedChange, SegmentedOptions, SegmentedSelection};
use crate::action::{
    ActionIconPosition, ActionKeyHook, BaseOptions, action_children, mount_action_element,
};
use crate::props::BoolSource;

/// 分段组的可观察投影：每个分段的选中标志与唯一 tab stop。
struct SegmentedAdapter {
    host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
    key: BehaviorKey<RovingBehavior<ElementRef>>,
    model: SelectionModel<String>,
    keys: Vec<String>,
    tab_stops: Vec<Signal<bool>>,
    selected: Vec<BoolSource>,
    controlled: Option<Signal<Vec<String>>>,
    multiple: bool,
    on_change: SegmentedChange,
}

impl SegmentedAdapter {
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

    /// 把 roving tab stop 与选择模型镜像到属性绑定。
    fn project(&mut self) {
        if let Some(state) = self.host.state(&self.key) {
            let tab_stop = state.tab_stop();
            for (index, signal) in self.tab_stops.iter().enumerate() {
                let value = tab_stop == Some(index);
                if signal.get() != value {
                    signal.set(value);
                }
            }
        }
        for (index, source) in self.selected.iter().enumerate() {
            source.set(self.model.is_selected(&self.keys[index]));
        }
    }

    /// 受控模式：把父级权威值同步给选择模型。
    fn sync_controlled(&mut self) {
        if let Some(signal) = self.controlled {
            let _ = self.model.set_selected(signal.get());
        }
    }

    /// 一次激活：单选替换、多选切换；先回调并检查取消，再提交非受控值。
    fn activate(&mut self, index: usize, source: Option<ChangeSource>, reason: ChangeReason) {
        if self
            .model
            .items()
            .get(index)
            .is_none_or(|item| item.is_disabled())
        {
            return;
        }
        self.sync_controlled();
        let key = self.keys[index].clone();
        let event = if self.multiple {
            SelectionEvent::Toggle(key)
        } else {
            SelectionEvent::Replace(key)
        };
        let mut next = self.model.clone();
        let update = next.apply(event);
        if update.selection_changed() {
            let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
            self.on_change
                .call(update.selection().to_vec(), details.clone());
            if details.is_canceled() {
                if self.controlled.is_some() {
                    self.sync_controlled();
                }
                return;
            }
        }
        self.model = next;
        if self.controlled.is_some() {
            self.sync_controlled();
        }
        self.project();
    }

    fn focus(&mut self, index: usize) {
        self.dispatch(zenui_behavior::roving::RovingEvent::Focus(index));
        self.project();
    }

    /// 导航键与 typeahead；返回是否消费该键。Enter/Space 留给可按下行为。
    ///
    /// 活动成员只由焦点事件与导航本身推进，不从“事件被派发到哪个节点”
    /// 推断：合成输入可以把 keydown 送到非焦点节点。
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

    /// 辅助技术 SelectionItem 写动作；与指针/键盘共用同一份选择过渡。
    fn change(&mut self, index: usize, event: &mut ChangeEvent) {
        if event.subject() != ChangeSubject::Selected {
            return;
        }
        self.sync_controlled();
        let Some(item) = self.model.items().get(index) else {
            return;
        };
        if item.is_disabled() {
            return;
        }
        let key = self.keys[index].clone();
        let selected = self.model.is_selected(&key);
        if event.proposed() == selected {
            return;
        }
        if !event.proposed() && !self.multiple {
            return;
        }
        let mut next = self.model.clone();
        let update = next.apply(SelectionEvent::Toggle(key));
        if update.selection_changed() {
            let source = Some(ChangeSource::of_input(event.source(), None));
            let reason = ChangeReason::ItemPress;
            let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
            self.on_change
                .call(update.selection().to_vec(), details.clone());
            if details.is_canceled() {
                if self.controlled.is_some() {
                    self.sync_controlled();
                }
                return;
            }
        }
        self.model = next;
        if self.controlled.is_some() {
            self.sync_controlled();
        }
        self.project();
    }
}

fn focus_handler(slot: Rc<RefCell<SegmentedAdapter>>, index: usize) -> impl FnMut(&mut FocusEvent) {
    move |_event| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.focus(index);
        }
    }
}

fn key_handler(slot: Rc<RefCell<SegmentedAdapter>>) -> ActionKeyHook {
    Rc::new(RefCell::new(move |event: &mut KeyEvent| {
        match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.key(event),
            Err(_) => false,
        }
    }))
}

fn change_handler(
    slot: Rc<RefCell<SegmentedAdapter>>,
    index: usize,
) -> impl FnMut(&mut ChangeEvent) {
    move |event: &mut ChangeEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.change(index, event);
        }
    }
}

fn dedupe(keys: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    keys.into_iter()
        .filter(|key| seen.insert(key.clone()))
        .collect()
}

/// 挂载一个分段组。
pub(crate) fn mount_segmented(
    segments: Vec<SegmentEntry>,
    selection: SegmentedSelection,
    label: Read<String>,
    change: SegmentedChange,
    options: SegmentedOptions,
) -> MountResult<MountPlan> {
    if label
        .clone()
        .read_once()
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err(MountError::Component("SegmentedControl"));
    }
    let mut keys = Vec::with_capacity(segments.len());
    let mut seen = HashSet::with_capacity(segments.len());
    for segment in &segments {
        let key = segment.key.trim();
        if key.is_empty() || segment.label.trim().is_empty() {
            return Err(MountError::Component("SegmentedControl"));
        }
        if segment.icon.is_some_and(|icon| icon.trim().is_empty()) {
            return Err(MountError::Component("SegmentedControl"));
        }
        if segment
            .access_key
            .is_some_and(|character| character.is_whitespace())
        {
            return Err(MountError::Component("SegmentedControl"));
        }
        if !seen.insert(key.to_owned()) {
            return Err(MountError::Setup("segmented control keys must be unique"));
        }
        keys.push(key.to_owned());
    }
    let initial = dedupe(selection.initial());
    if !options.multiple && initial.len() > 1 {
        return Err(MountError::Setup(
            "a single-select segmented control accepts at most one selected key",
        ));
    }
    let controlled = selection.controlled();
    let mode = if options.multiple {
        SelectionMode::Multiple
    } else {
        SelectionMode::Single
    };
    let mut model = match controlled {
        Some(_) => SelectionModel::controlled(mode),
        None => SelectionModel::new(mode),
    };
    model.set_items(segments.iter().map(|segment| {
        SelectionItem::with_disabled(segment.key.trim().to_owned(), segment.disabled)
    }));
    if model.set_selected(initial.clone()).outcome() == SelectionOutcome::Unsupported {
        return Err(MountError::Setup(
            "a single-select segmented control accepts at most one selected key",
        ));
    }
    let key_index: HashMap<&str, usize> = keys
        .iter()
        .enumerate()
        .map(|(index, key)| (key.as_str(), index))
        .collect();
    let preferred = initial
        .iter()
        .filter_map(|key| key_index.get(key.as_str()).copied())
        .find(|index| !segments[*index].disabled);

    let refs: Vec<ElementRef> = (0..segments.len()).map(|_| element_ref()).collect();
    let config = RovingConfig {
        axis: RovingAxis::Horizontal,
        direction: options.direction,
        wrap: options.wrap,
        memory: RovingMemory::Remembered,
        preferred,
        typeahead_timeout: options.typeahead_timeout,
    };
    let items: Vec<RovingItem<ElementRef>> = segments
        .iter()
        .enumerate()
        .map(|(index, segment)| {
            RovingItem::with_disabled(refs[index], segment.label.clone(), segment.disabled)
        })
        .collect();
    let mut cx = mount_cx()?;
    let clock = cx.clock()?;
    let mut host = BehaviorHost::mount(&mut cx, clock)?;
    let key = host
        .start(RovingBehavior::new(config, items))
        .map_err(|_| {
            MountError::Setup("segmented control behavior host is stopped or exhausted")
        })?;
    let (tab_stop, len) = match host.state(&key) {
        Some(state) => (state.tab_stop(), state.len()),
        None => (None, 0),
    };
    let tab_stops: Vec<Signal<bool>> = (0..len)
        .map(|index| signal(tab_stop == Some(index)))
        .collect();
    let selected: Vec<BoolSource> = match controlled {
        Some(signal) => {
            let known: Rc<Vec<String>> = Rc::new(keys.clone());
            let multiple = options.multiple;
            keys.iter()
                .map(|key| {
                    let key = key.clone();
                    let known = Rc::clone(&known);
                    // 单选模式的受控值仍是权威，但显示只取第一个能映射到
                    // 分段的键：单选容器不能同时呈现两个 SelectionItem。
                    BoolSource::memo(memo(move || {
                        let external = signal.get();
                        if multiple {
                            external.iter().any(|value| value == &key)
                        } else {
                            external
                                .iter()
                                .find(|value| known.iter().any(|known| known == *value))
                                .is_some_and(|value| value == &key)
                        }
                    }))
                })
                .collect()
        }
        None => keys
            .iter()
            .enumerate()
            .map(|(index, _)| BoolSource::signal(signal(model.is_selected(&keys[index]))))
            .collect(),
    };
    let adapter = Rc::new(RefCell::new(SegmentedAdapter {
        host,
        key,
        model,
        keys,
        tab_stops: tab_stops.clone(),
        selected: selected.clone(),
        controlled,
        multiple: options.multiple,
        on_change: change,
    }));

    let mut children = Vec::with_capacity(segments.len());
    for (index, segment) in segments.iter().enumerate() {
        let activate = {
            let slot = Rc::clone(&adapter);
            Rc::new(move |source: Option<ChangeSource>, reason: ChangeReason| {
                if let Ok(mut adapter) = slot.try_borrow_mut() {
                    adapter.activate(index, source, reason);
                }
            })
        };
        let attrs = vec![
            semantic_label(Read::Static(segment.label.clone())),
            semantic_state(AttrKey::Selected, selected[index].read()),
            keyed_attr("tab-index", AttrKey::TabIndex, Read::from(tab_stops[index])),
            on_focus(focus_handler(Rc::clone(&adapter), index)),
            on_change(change_handler(Rc::clone(&adapter), index)),
        ];
        let base = BaseOptions::static_state(segment.disabled, segment.access_key);
        let children_nodes = action_children(
            segment.label.clone(),
            segment.icon,
            ActionIconPosition::Leading,
        );
        let node = mount_action_element(
            refs[index],
            &base,
            activate,
            ChangeReason::ItemPress,
            "button",
            segment_styles(),
            Vec::new(),
            attrs,
            children_nodes,
            Some(key_handler(Rc::clone(&adapter))),
        )?;
        children.push(node);
    }
    let attrs = vec![
        semantic_role(Role::Group),
        semantic_label(label),
        semantic_text(AttrKey::Orientation, "horizontal"),
        semantic_state(
            AttrKey::MultiSelectable,
            Read::<bool>::Static(options.multiple),
        ),
    ];
    Ok(MountPlan::new(vec![crate::ui_element(
        "view",
        attrs,
        root_styles(),
        Vec::new(),
        children,
    )]))
}
