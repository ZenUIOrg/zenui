//! listbox 适配器：共享列表引擎（[`ListEngine`]）与视图事件的唯一组合点。
//!
//! 选择值、active、anchor、已知标签缓存与注入时钟 typeahead 均由行为层
//! [`ListEngine`] 拥有；适配器把指针、键盘与辅助技术输入翻译成列表引擎过渡，
//! 把焦点、显露与业务回调落到元素引用，并在事件边界收敛受控值。它不渲染，
//! 也不读取几何。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::{
    ChangeDetails, ChangeReason, ChangeSource, RuntimeClock, resolve_source,
};
use zenui_behavior::roving::CollectionStep;
use zenui_behavior::selection::{
    ListEngine, ListEngineConfig, ListEngineItem, SelectionEvent, SelectionMode, SelectionModel,
    SelectionMove, SelectionOutcome, SelectionOwnership, SelectionUpdate,
};
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, Key, KeyEvent, MountError, Read, Signal, element_ref,
    mount_cx, signal,
};
use zenui_view::Modifiers;

use super::entry::{ListEntry, ListOption};
use super::options::{ListSelection, ListSelectionChange, ListboxOptions};

/// 一个可选项的静态描述；下标是扁平化后的逻辑顺序，也是 roving 目标。
#[derive(Clone, Debug)]
pub(crate) struct OptionSlot {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) disabled: bool,
    pub(crate) access_key: Option<char>,
}

/// 列表中一条呈现项；分组标签与选项同层渲染，因此列表始终是唯一的
/// 选择容器，选中项是它的直接子级。
#[derive(Clone, Debug)]
pub(crate) enum RenderEntry {
    /// 扁平选项下标。
    Option(usize),
    /// 组标签文本。
    GroupLabel(String),
    /// 分隔线。
    Separator,
}

/// 渲染读取的轻量视图；只在小字段上建立响应式依赖。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ListboxView {
    pub(crate) active: Option<usize>,
    pub(crate) tab_stop: Option<usize>,
    pub(crate) selected_keys: Vec<String>,
    pub(crate) selected: Vec<bool>,
}

impl ListboxView {
    pub(crate) fn is_selected(&self, index: usize) -> bool {
        self.selected.get(index).copied().unwrap_or(false)
    }
}

/// Select 拥有的打开/关闭/焦点钩子；独立 Listbox 不设置。
#[derive(Default)]
pub(crate) struct Hooks {
    /// 一次已经提交或已提案的选择激活之后调用，携带路由输入来源。
    pub(crate) activate: Option<Rc<dyn Fn(Option<ChangeSource>)>>,
    /// Escape 在有所有者时调用，携带键盘来源；抽屉关闭由所有者决定。
    pub(crate) escape: Option<Rc<dyn Fn(Option<ChangeSource>)>>,
    /// Tab 让焦点离开列表时调用，携带键盘来源；不消费按键。
    pub(crate) focus_move: Option<Rc<dyn Fn(Option<ChangeSource>)>>,
}

/// 共享列表引擎的归属与组件组合根。
pub(crate) struct ListboxInner {
    pub(crate) view: Signal<ListboxView>,
    snapshot: RefCell<ListboxView>,
    engine: RefCell<ListEngine<String>>,
    clock: RuntimeClock,
    pub(crate) options: Vec<OptionSlot>,
    pub(crate) render: Vec<RenderEntry>,
    key_index: HashMap<String, usize>,
    pub(crate) refs: Vec<ElementRef>,
    pub(crate) panel: ElementRef,
    pub(crate) label: Read<String>,
    pub(crate) empty_text: Read<String>,
    pub(crate) max_height: Option<zenui_style::Length>,
    selected_source: ListSelection,
    on_change: ListSelectionChange,
    pub(crate) multiple: bool,
    wrap: bool,
    disabled: crate::control::BoolProp,
    read_only: crate::control::BoolProp,
    page_size: usize,
    hooks: RefCell<Hooks>,
}

/// 扁平化后的列表描述；listbox 与 combobox 共用同一套校验与顺序。
pub(crate) struct Built {
    pub(crate) options: Vec<OptionSlot>,
    pub(crate) render: Vec<RenderEntry>,
    pub(crate) keys: HashMap<String, usize>,
}

/// 把项描述扁平化为稳定键、选项槽与呈现项。
pub(crate) fn build(entries: &[ListEntry]) -> Result<Built, MountError> {
    let mut built = Built {
        options: Vec::new(),
        render: Vec::new(),
        keys: HashMap::new(),
    };
    for entry in entries {
        match entry {
            ListEntry::Separator => built.render.push(RenderEntry::Separator),
            ListEntry::Group(group) => {
                if group.label().trim().is_empty() {
                    return Err(MountError::Setup("a listbox group label must not be empty"));
                }
                built
                    .render
                    .push(RenderEntry::GroupLabel(group.label().to_owned()));
                for option in group.options() {
                    push_option(&mut built, option)?;
                }
            }
            ListEntry::Option(option) => push_option(&mut built, option)?,
        }
    }
    Ok(built)
}

fn push_option(built: &mut Built, option: &ListOption) -> Result<(), MountError> {
    let key = option.key().trim();
    if key.is_empty() {
        return Err(MountError::Setup("a listbox option key must not be empty"));
    }
    if option.label().trim().is_empty() {
        return Err(MountError::Setup(
            "a listbox option label must not be empty",
        ));
    }
    if option
        .access_key_char()
        .is_some_and(|character| character.is_whitespace())
    {
        return Err(MountError::Setup(
            "a listbox access key must not be whitespace",
        ));
    }
    if built.keys.contains_key(key) {
        return Err(MountError::Setup("listbox option keys must be unique"));
    }
    let index = built.options.len();
    built.keys.insert(key.to_owned(), index);
    built.options.push(OptionSlot {
        key: key.to_owned(),
        label: option.label().to_owned(),
        disabled: option.is_disabled(),
        access_key: option.access_key_char(),
    });
    built.render.push(RenderEntry::Option(index));
    Ok(())
}

/// 构建列表；受控初值以父级 signal 为准，单选模式拒绝多个不同键。
pub(crate) fn mount(
    entries: Vec<ListEntry>,
    selected: ListSelection,
    label: Read<String>,
    options: ListboxOptions,
    on_change: ListSelectionChange,
) -> Result<Rc<ListboxInner>, MountError> {
    let built = build(&entries)?;
    let initial = dedupe(selected.initial());
    if !options.multiple && initial.len() > 1 {
        return Err(MountError::Setup(
            "a single-select listbox accepts at most one selected key",
        ));
    }
    let active = initial
        .iter()
        .find_map(|key| {
            built
                .keys
                .get(key)
                .copied()
                .filter(|index| !built.options[*index].disabled)
        })
        .or_else(|| built.options.iter().position(|slot| !slot.disabled));
    let cx = mount_cx()?;
    let clock = cx.clock()?;
    let mode = if options.multiple {
        SelectionMode::Multiple
    } else {
        SelectionMode::Single
    };
    let ownership = if selected.controlled().is_some() {
        SelectionOwnership::Controlled
    } else {
        SelectionOwnership::Uncontrolled
    };
    let config = ListEngineConfig::default()
        .mode(mode)
        .ownership(ownership)
        .loop_navigation(options.wrap)
        .typeahead_timeout(options.typeahead_timeout);
    let items = built.options.iter().map(|slot| {
        ListEngineItem::new(slot.key.clone(), slot.label.clone()).disabled(slot.disabled)
    });
    let mut engine = ListEngine::new(config, items);
    let update = engine.sync_selected(initial);
    if update.outcome() == SelectionOutcome::Unsupported {
        return Err(MountError::Setup(
            "a single-select listbox accepts at most one selected key",
        ));
    }
    if let Some(index) = active {
        engine.set_active(&built.options[index].key);
    }
    let captured = ListboxView {
        active,
        tab_stop: active,
        selected_keys: engine.selected().to_vec(),
        selected: selection_flags(engine.selection(), &built.options),
    };
    let view = signal(captured.clone());
    let refs = built.options.iter().map(|_| element_ref()).collect();
    Ok(Rc::new(ListboxInner {
        view,
        snapshot: RefCell::new(captured),
        engine: RefCell::new(engine),
        clock,
        options: built.options,
        render: built.render,
        key_index: built.keys,
        refs,
        panel: element_ref(),
        label,
        empty_text: options.empty_text.clone(),
        max_height: options.max_height,
        selected_source: selected,
        on_change,
        multiple: options.multiple,
        wrap: options.wrap,
        disabled: options.disabled,
        read_only: options.read_only,
        page_size: options.page_size.max(1),
        hooks: RefCell::new(Hooks::default()),
    }))
}

fn dedupe(keys: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    keys.into_iter()
        .filter(|key| seen.insert(key.clone()))
        .collect()
}

fn selection_flags(model: &SelectionModel<String>, options: &[OptionSlot]) -> Vec<bool> {
    options
        .iter()
        .map(|slot| model.is_selected(&slot.key))
        .collect()
}

impl ListboxInner {
    pub(crate) fn set_hooks(&self, hooks: Hooks) {
        *self.hooks.borrow_mut() = hooks;
    }

    pub(crate) fn selected_keys(&self) -> Vec<String> {
        self.engine.borrow().selected().to_vec()
    }

    pub(crate) fn selected_labels(&self, view: &ListboxView) -> Vec<String> {
        let engine = self.engine.borrow();
        view.selected_keys
            .iter()
            .map(|key| {
                engine
                    .known_label(key)
                    .map_or_else(|| key.clone(), str::to_owned)
            })
            .collect()
    }

    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled.current()
    }

    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only.current()
    }

    pub(crate) fn disabled_read(&self) -> Read<bool> {
        self.disabled.as_read()
    }

    pub(crate) fn read_only_read(&self) -> Read<bool> {
        self.read_only.as_read()
    }

    fn refresh(&self) {
        let engine = self.engine.borrow();
        let active = engine
            .active()
            .and_then(|key| self.key_index.get(key).copied());
        let tab_stop = active.or_else(|| self.options.iter().position(|slot| !slot.disabled));
        let next = ListboxView {
            active,
            tab_stop,
            selected_keys: engine.selected().to_vec(),
            selected: selection_flags(engine.selection(), &self.options),
        };
        drop(engine);
        let mut snapshot = self.snapshot.borrow_mut();
        if *snapshot != next {
            *snapshot = next.clone();
            self.view.set(next);
        }
    }

    fn active_index(&self) -> Option<usize> {
        let engine = self.engine.borrow();
        engine
            .active()
            .and_then(|key| self.key_index.get(key).copied())
    }

    fn focus_index(&self, index: usize) {
        if let Some(reference) = self.refs.get(index) {
            let _ = reference.focus();
            let _ = reference.scroll_into_view();
        }
    }

    pub(crate) fn focus_active(&self) {
        if let Some(index) = self.active_index() {
            self.focus_index(index);
        }
    }

    fn now(&self) -> Duration {
        self.clock.now()
    }

    fn fire_activate(&self, source: Option<ChangeSource>) {
        let callback = self.hooks.borrow().activate.clone();
        if let Some(callback) = callback {
            callback(source);
        }
    }

    fn fire_escape(&self, source: Option<ChangeSource>) {
        let callback = self.hooks.borrow().escape.clone();
        if let Some(callback) = callback {
            callback(source);
        }
    }

    fn fire_focus_move(&self, source: Option<ChangeSource>) {
        let callback = self.hooks.borrow().focus_move.clone();
        if let Some(callback) = callback {
            callback(source);
        }
    }

    fn sync_controlled(&self) {
        let Some(signal) = self.selected_source.controlled() else {
            return;
        };
        let mut engine = self.engine.borrow_mut();
        let update = engine.sync_selected(signal.get());
        let changed = update.changed();
        drop(engine);
        if changed {
            self.refresh();
        }
    }

    /// 预提交一次选择变化：在提交之前运行 `on_change`，`details.cancel()`
    /// 阻止非受控提交或撤回受控提案。返回是否继续提交。
    fn commit_or_cancel(
        &self,
        next_model: SelectionModel<String>,
        selection_changed: bool,
        proposal: Vec<String>,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if selection_changed {
            let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
            let value = if self.selected_source.controlled().is_some() {
                proposal
            } else {
                next_model.selected().to_vec()
            };
            self.on_change.call(value, details.clone());
            if details.is_canceled() {
                if self.selected_source.controlled().is_some() {
                    self.sync_controlled();
                }
                return false;
            }
        }
        self.engine.borrow_mut().commit_selection(next_model);
        if selection_changed && self.selected_source.controlled().is_some() {
            self.sync_controlled();
        }
        true
    }

    /// 完成一次模型过渡：先运行回调并检查取消，再同步视图与移动焦点。
    ///
    /// `force_focus` 是显式激活的目标；即使 active 没有移动也要把焦点落到
    /// 它上面，指针点击因此不会被当成纯键盘移动。
    fn settle(
        &self,
        next_model: SelectionModel<String>,
        update: SelectionUpdate<String>,
        before_active: Option<usize>,
        force_focus: Option<usize>,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        let selection_changed = update.selection_changed();
        let proposal = update.selection().to_vec();
        if !self.commit_or_cancel(next_model, selection_changed, proposal, reason, source) {
            return false;
        }
        self.refresh();
        let focus = force_focus.or_else(|| {
            let after = self.active_index();
            (after != before_active).then_some(after).flatten()
        });
        if let Some(index) = focus {
            self.focus_index(index);
        }
        if force_focus.is_some() {
            self.fire_activate(source);
        }
        true
    }

    pub(crate) fn row_focus(&self, index: usize) {
        self.sync_controlled();
        let Some(slot) = self.options.get(index) else {
            return;
        };
        if slot.disabled || self.is_disabled() {
            return;
        }
        self.engine.borrow_mut().set_active(&slot.key);
        self.refresh();
    }

    fn navigate(&self, key: Key, modifiers: Modifiers, source: Option<ChangeSource>) {
        if self.is_disabled() {
            return;
        }
        let motion = match key {
            Key::ArrowUp | Key::PageUp => SelectionMove::Previous,
            Key::ArrowDown | Key::PageDown => SelectionMove::Next,
            Key::Home => SelectionMove::First,
            Key::End => SelectionMove::Last,
            _ => return,
        };
        let steps = match key {
            Key::PageUp | Key::PageDown => self.page_size,
            _ => 1,
        };
        self.move_active(motion, modifiers, steps, source);
    }

    /// 按导航动作移动 active，并在 shift 扩展时更新选择。
    ///
    /// `steps` 让 PageUp/PageDown 复用同一段过渡；一次手势只发出一次变化
    /// 通知，即使中间步骤各自产生了提案。
    pub(crate) fn move_active(
        &self,
        motion: SelectionMove,
        modifiers: Modifiers,
        steps: usize,
        source: Option<ChangeSource>,
    ) {
        if self.is_disabled() {
            return;
        }
        self.sync_controlled();
        if self.is_read_only() {
            self.move_read_only(motion, steps);
            return;
        }
        let before_active = self.active_index();
        let mut selection_changed = false;
        let mut proposal = Vec::new();
        let mut next_model = self.engine.borrow().clone_selection();
        for _ in 0..steps {
            let before = next_model.active().cloned();
            let update = next_model.apply(SelectionEvent::MoveActive { motion, modifiers });
            if update.selection_changed() {
                selection_changed = true;
                proposal = update.selection().to_vec();
            }
            // C04 的移动在边界停住；列表声明循环时补一次首尾跳转。
            // Shift 范围扩展不循环：回绕会让范围跨过 anchor 断开。
            if self.wrap
                && !modifiers.shift()
                && next_model.active().cloned() == before
                && let Some(edge) = match motion {
                    SelectionMove::Next => Some(SelectionMove::First),
                    SelectionMove::Previous => Some(SelectionMove::Last),
                    _ => None,
                }
            {
                let update = next_model.apply(SelectionEvent::MoveActive {
                    motion: edge,
                    modifiers,
                });
                if update.selection_changed() {
                    selection_changed = true;
                    proposal = update.selection().to_vec();
                }
            }
        }
        if !self.commit_or_cancel(
            next_model,
            selection_changed,
            proposal,
            ChangeReason::ListNavigation,
            source,
        ) {
            return;
        }
        self.engine.borrow_mut().clear_typeahead();
        self.refresh();
        let after = self.active_index();
        if after != before_active
            && let Some(index) = after
        {
            self.focus_index(index);
        }
    }

    /// 只读导航：移动 active 但不改变选择；共享 [`ListEngine`] 拥有移动与禁用跳过。
    fn move_read_only(&self, motion: SelectionMove, steps: usize) {
        let step = match motion {
            SelectionMove::First => CollectionStep::First,
            SelectionMove::Last => CollectionStep::Last,
            SelectionMove::Next => CollectionStep::Delta(1),
            SelectionMove::Previous => CollectionStep::Delta(-1),
            _ => return,
        };
        let before = self.active_index();
        {
            let mut engine = self.engine.borrow_mut();
            for _ in 0..steps {
                let _ = engine.move_active(step);
            }
        }
        let target = self.active_index();
        self.refresh();
        if let Some(index) = target
            && target != before
        {
            self.focus_index(index);
        }
    }

    fn activate_keyboard(&self, modifiers: Modifiers, source: Option<ChangeSource>) {
        if self.is_disabled() || self.is_read_only() {
            return;
        }
        self.sync_controlled();
        let Some(index) = self.active_index() else {
            return;
        };
        let key = self.options[index].key.clone();
        let before = self.active_index();
        let mut next_model = self.engine.borrow().clone_selection();
        let update = next_model.apply(SelectionEvent::Keyboard { key, modifiers });
        self.settle(
            next_model,
            update,
            before,
            Some(index),
            ChangeReason::ItemPress,
            source,
        );
    }

    fn select_all(&self, source: Option<ChangeSource>) {
        if !self.multiple || self.is_disabled() || self.is_read_only() {
            return;
        }
        self.sync_controlled();
        let before = self.active_index();
        let mut next_model = self.engine.borrow().clone_selection();
        let update = next_model.select_all();
        self.settle(
            next_model,
            update,
            before,
            None,
            ChangeReason::ListNavigation,
            source,
        );
    }

    /// 清空选择；Select 的 clear affordance 与 Delete/Backspace 使用。
    ///
    /// 内核词表尚未收录 UI SDK 的 `clear-press`，这里以 `Press` 报告并保留
    /// 真实输入来源，不把用户清空手势伪装成程序化原因。
    pub(crate) fn clear(&self, source: Option<ChangeSource>) {
        self.sync_controlled();
        if self.is_disabled() || self.is_read_only() {
            return;
        }
        let before = self.active_index();
        let mut next_model = self.engine.borrow().clone_selection();
        let update = next_model.apply(SelectionEvent::Clear);
        self.settle(
            next_model,
            update,
            before,
            None,
            ChangeReason::Press,
            source,
        );
    }

    fn typeahead(&self, text: String, now: Duration, source: Option<ChangeSource>) {
        if self.is_disabled() {
            return;
        }
        self.sync_controlled();
        let before = self.active_index();
        let before_key = self.engine.borrow().active().cloned();
        let matched_key = self.engine.borrow_mut().typeahead(&text, now).cloned();
        let Some(key) = matched_key else {
            return;
        };
        let Some(&index) = self.key_index.get(&key) else {
            return;
        };
        if self.multiple || self.is_read_only() {
            self.refresh();
            self.focus_index(index);
        } else {
            // 单选提交前先还原 engine 的活动键，避免 `on_change` 取消时留下未提交的高亮态。
            {
                let mut engine = self.engine.borrow_mut();
                match before_key {
                    Some(prev) => {
                        let _ = engine.set_active(&prev);
                    }
                    None => {
                        engine.clear_active();
                    }
                }
            }
            let mut next_model = self.engine.borrow().clone_selection();
            let update = next_model.replace(key);
            if self.settle(
                next_model,
                update,
                before,
                None,
                ChangeReason::ListNavigation,
                source,
            ) && before == Some(index)
            {
                self.focus_index(index);
            }
        }
    }

    pub(crate) fn row_key(&self, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        if modifiers.alt() {
            return;
        }
        let source = Some(ChangeSource::Keyboard);
        match event.key() {
            Key::Escape => {
                let has_owner = self.hooks.borrow().escape.is_some();
                if has_owner {
                    event.consume();
                    self.fire_escape(source);
                }
            }
            Key::Tab => {
                let has_owner = self.hooks.borrow().focus_move.is_some();
                if has_owner {
                    self.fire_focus_move(source);
                }
            }
            Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End | Key::PageUp | Key::PageDown => {
                event.consume();
                if modifiers.control() || modifiers.meta() {
                    return;
                }
                self.navigate(event.key(), modifiers, source);
            }
            Key::Space | Key::Enter => {
                event.consume();
                if !event.repeat() {
                    self.activate_keyboard(modifiers, source);
                }
            }
            Key::Character(character) => {
                if modifiers.control() || modifiers.meta() {
                    if character.eq_ignore_ascii_case(&'a') {
                        event.consume();
                        self.select_all(source);
                    }
                    return;
                }
                event.consume();
                let now = self.now();
                self.typeahead(character.to_string(), now, source);
            }
            _ => {}
        }
    }

    pub(crate) fn on_option_click(&self, event: &mut ClickEvent, index: usize) {
        event.consume();
        self.sync_controlled();
        let Some(slot) = self.options.get(index) else {
            return;
        };
        if slot.disabled || self.is_disabled() || self.is_read_only() {
            return;
        }
        let key = slot.key.clone();
        let before = self.active_index();
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        let mut next_model = self.engine.borrow().clone_selection();
        let update = next_model.apply(SelectionEvent::Pointer {
            key,
            modifiers: event.modifiers(),
        });
        self.settle(
            next_model,
            update,
            before,
            Some(index),
            ChangeReason::ItemPress,
            source,
        );
    }

    pub(crate) fn on_option_change(&self, event: &mut ChangeEvent, index: usize) {
        event.consume();
        self.sync_controlled();
        let Some(slot) = self.options.get(index) else {
            return;
        };
        if slot.disabled || self.is_disabled() || self.is_read_only() {
            return;
        }
        let proposed = event.proposed();
        let key = slot.key.clone();
        let selected = self.engine.borrow().selection().is_selected(&key);
        if proposed == selected {
            return;
        }
        if !proposed && !self.multiple {
            return;
        }
        let before = self.active_index();
        let source = Some(ChangeSource::of_input(event.source(), None));
        let mut next_model = self.engine.borrow().clone_selection();
        let update = next_model.apply(SelectionEvent::Toggle(key));
        self.settle(
            next_model,
            update,
            before,
            Some(index),
            ChangeReason::ItemPress,
            source,
        );
    }
}
