//! `Tree` 的行为适配、可见行派生与输入翻译。
//!
//! 可见行完全从“静态前序槽位 + 展开键集合”派生：组件不保存第二份扁平
//! 列表。展开值属于 C08 的 `DisclosureBehavior`，焦点与 typeahead 属于
//! C03 的 `RovingBehavior`，选择属于 C04 的 `SelectionModel`；适配器只把
//! 指针、键盘、焦点与辅助技术写入翻译成这三类事件，并把命令落到元素引用、
//! 显露与业务回调。
//!
//! 受控展开与受控选择都以父级读源为唯一权威：手势前先按父级值对齐行为，
//! 手势只产生一次回调提案，父级同步回写后在同一手势内收敛。可见行与行
//! 属性直接读父级读源，因此父级在其它 turn 的写入也会更新展开语义与行
//! 可见性；行为的焦点顺序在下一个输入边界收敛。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use zenui_behavior::disclosure::{
    DisclosureBehavior, DisclosureConfig, DisclosureEvent, DisclosureItem, DisclosureOwnership,
};
use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, HostClock};
use zenui_behavior::roving::{RovingAxis, RovingBehavior, RovingConfig, RovingEvent, RovingItem};
use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionMove, SelectionUpdate,
};
use zenui_runtime::{
    BlurEvent, ChangeEvent, ClickEvent, ElementRef, FocusEvent, Key, KeyEvent, Memo, MountError,
    Read, Signal, memo, mount_cx, signal,
};
use zenui_style::Length;
use zenui_view::{ChangeSubject, Modifiers};

use super::node::TreeNode;
use super::options::{
    TreeExpandHandler, TreeExpansion, TreeExpansionRead, TreeOptions, TreeSelectHandler,
    TreeSelection, TreeSelectionRead,
};

/// 前序展开后的一个静态槽位。
///
/// `disabled` 是沿祖先链合成的有效禁用：禁用一个节点同时禁用它的子树，
/// 与运行时对祖先禁用元素的激活门保持同一结果。`level` 是一基层级，
/// 作为显式层级语义发布给辅助功能树。
pub(crate) struct NodeSlot {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) icon: Option<String>,
    pub(crate) level: u16,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Vec<usize>,
    pub(crate) disabled: bool,
}

impl NodeSlot {
    pub(crate) const fn has_children(&self) -> bool {
        !self.children.is_empty()
    }
}

/// 一次派生得到的可见行集合与前序顺序。
///
/// `order` 是前序（逻辑）顺序，`set` 是同一集合的成员索引。两者总是一起
/// 构造、一起比较，不存在只有其中一个过期的状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VisibleRows {
    pub(crate) order: Vec<usize>,
    pub(crate) set: BTreeSet<usize>,
}

impl VisibleRows {
    /// 从静态槽位与展开键集合派生可见行；迭代实现，深度不受调用栈限制。
    pub(crate) fn derive(slots: &[NodeSlot], expanded: &BTreeSet<String>) -> Self {
        let mut order = Vec::new();
        let mut set = BTreeSet::new();
        let mut stack: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| slot.parent.is_none().then_some(index))
            .rev()
            .collect();
        while let Some(index) = stack.pop() {
            if set.insert(index) {
                order.push(index);
            }
            if expanded.contains(&slots[index].key) {
                for child in slots[index].children.iter().rev() {
                    stack.push(*child);
                }
            }
        }
        Self { order, set }
    }
}

/// 把挂载输入展开成前序静态槽位。
///
/// 迭代实现：深链不会递归。空键、空标签与重复键在挂载任何行之前拒绝，
/// 错误信息指向具体约束，而不是留下半挂载的树。
pub(crate) fn build(
    nodes: Vec<TreeNode>,
) -> Result<(Vec<NodeSlot>, HashMap<String, usize>), MountError> {
    struct Pending {
        node: TreeNode,
        parent: Option<usize>,
        level: u16,
    }

    let mut slots: Vec<NodeSlot> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut stack: Vec<Pending> = Vec::new();
    for node in nodes.into_iter().rev() {
        stack.push(Pending {
            node,
            parent: None,
            level: 1,
        });
    }
    while let Some(Pending {
        node,
        parent,
        level,
    }) = stack.pop()
    {
        let key = node.key.trim();
        if key.is_empty() {
            return Err(MountError::Setup("a tree node key must not be empty"));
        }
        if node.label.trim().is_empty() {
            return Err(MountError::Setup("a tree node label must not be empty"));
        }
        if index.contains_key(key) {
            return Err(MountError::Setup("tree node keys must be unique"));
        }
        let slot_index = slots.len();
        let disabled = node.disabled || parent.is_some_and(|parent| slots[parent].disabled);
        index.insert(key.to_owned(), slot_index);
        if let Some(parent) = parent {
            slots[parent].children.push(slot_index);
        }
        slots.push(NodeSlot {
            key: key.to_owned(),
            label: node.label,
            icon: node.icon,
            level,
            parent,
            children: Vec::new(),
            disabled,
        });
        for child in node.children.into_iter().rev() {
            stack.push(Pending {
                node: child,
                parent: Some(slot_index),
                level: level.saturating_add(1),
            });
        }
    }
    Ok((slots, index))
}

/// 归一展开键：去重、丢弃没有子节点的键；结果是成员集合。
pub(crate) fn normalize_expanded(
    keys: Vec<String>,
    expandable: &BTreeSet<String>,
) -> BTreeSet<String> {
    keys.into_iter()
        .filter(|key| expandable.contains(key))
        .collect()
}

/// 树实例的共享状态；行 factory 与事件处理器都经同一份状态读写。
pub(crate) struct TreeInner {
    pub(crate) slots: Rc<Vec<NodeSlot>>,
    key_index: HashMap<String, usize>,
    expandable: Vec<usize>,
    expandable_keys: Arc<BTreeSet<String>>,
    disclosure_of: Vec<Option<usize>>,
    pub(crate) visible_flags: Vec<Memo<bool>>,
    visible_set: Memo<Arc<VisibleRows>>,
    expanded_set: Memo<Arc<BTreeSet<String>>>,
    expansion: TreeExpansionRead,
    expansion_projection: Signal<Vec<String>>,
    selection: TreeSelectionRead,
    selected_projection: Signal<Option<String>>,
    pub(crate) tab_stop: Signal<Option<usize>>,
    model: RefCell<SelectionModel<String>>,
    host: RefCell<BehaviorHost<Command<usize>, HostClock>>,
    roving: BehaviorKey<RovingBehavior<usize>>,
    disclosure: BehaviorKey<DisclosureBehavior<usize>>,
    pub(crate) refs: RefCell<Vec<Option<ElementRef>>>,
    focused: Cell<Option<usize>>,
    last_visible: RefCell<Option<Arc<VisibleRows>>>,
    on_expand: TreeExpandHandler,
    on_select: TreeSelectHandler,
    pub(crate) label: Read<String>,
    pub(crate) row_height: Length,
    pub(crate) max_height: Length,
}

impl TreeInner {
    /// 构建槽位、启动行为并派生初始可见行。
    pub(crate) fn mount(
        nodes: Vec<TreeNode>,
        expansion: TreeExpansion,
        selection: TreeSelection,
        label: Read<String>,
        options: TreeOptions,
        on_expand: TreeExpandHandler,
        on_select: TreeSelectHandler,
    ) -> Result<Rc<Self>, MountError> {
        let (slots, key_index) = build(nodes)?;
        let slots = Rc::new(slots);
        let expandable: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| slot.has_children().then_some(index))
            .collect();
        let expandable_keys: Arc<BTreeSet<String>> = Arc::new(
            expandable
                .iter()
                .map(|node| slots[*node].key.clone())
                .collect(),
        );
        let mut disclosure_of = vec![None; slots.len()];
        for (disclosure_index, node) in expandable.iter().enumerate() {
            disclosure_of[*node] = Some(disclosure_index);
        }

        let initial_expanded = normalize_expanded(expansion.initial(), &expandable_keys);
        let initial_selected = selection.initial();
        let initial_visible = VisibleRows::derive(&slots, &initial_expanded);

        let mut cx = mount_cx()?;
        let mut host = BehaviorHost::mount(&mut cx, HostClock::new())?;

        let preferred = initial_selected
            .as_ref()
            .and_then(|key| key_index.get(key).copied())
            .filter(|node| !slots[*node].disabled)
            .and_then(|node| {
                initial_visible
                    .order
                    .iter()
                    .position(|candidate| *candidate == node)
            });
        let roving = host
            .start(RovingBehavior::new(
                RovingConfig {
                    axis: RovingAxis::Vertical,
                    wrap: false,
                    preferred,
                    typeahead_timeout: options.typeahead_timeout,
                    ..RovingConfig::vertical()
                },
                initial_visible.order.iter().map(|node| {
                    let slot = &slots[*node];
                    RovingItem::with_disabled(*node, slot.label.clone(), slot.disabled)
                }),
            ))
            .map_err(|_| MountError::Setup("tree roving host is stopped or exhausted"))?;

        let ownership = if expansion.is_controlled() {
            DisclosureOwnership::Controlled
        } else {
            DisclosureOwnership::Uncontrolled
        };
        let disclosure = host
            .start(DisclosureBehavior::new(
                DisclosureConfig::multiple().ownership(ownership),
                expandable
                    .iter()
                    .map(|node| DisclosureItem::with_disabled(*node, slots[*node].disabled)),
            ))
            .map_err(|_| MountError::Setup("tree disclosure host is stopped or exhausted"))?;
        for (disclosure_index, node) in expandable.iter().enumerate() {
            let open = initial_expanded.contains(&slots[*node].key);
            let _ = host.dispatch(
                &disclosure,
                DisclosureEvent::SetExpanded {
                    index: disclosure_index,
                    expanded: open,
                },
            );
        }

        let expansion_projection = signal(
            expandable
                .iter()
                .filter_map(|node| {
                    let key = &slots[*node].key;
                    initial_expanded.contains(key).then(|| key.clone())
                })
                .collect::<Vec<String>>(),
        );
        let selection_projection = signal(initial_selected.clone());
        let expansion_read = expansion.read(expansion_projection);
        let selection_read = selection.read(selection_projection);
        let expanded_set = {
            let expandable_keys = Arc::clone(&expandable_keys);
            memo(move || {
                Arc::new(normalize_expanded(
                    expansion_read.current(),
                    &expandable_keys,
                ))
            })
        };
        let visible_set = {
            let slots = Rc::clone(&slots);
            memo(move || Arc::new(VisibleRows::derive(&slots, &expanded_set.get())))
        };
        let initial_visible = visible_set.get();

        let mut model = if selection_read.is_controlled() {
            SelectionModel::controlled(SelectionMode::Single)
        } else {
            SelectionModel::new(SelectionMode::Single)
        };
        model.set_items(initial_visible.order.iter().map(|node| {
            let slot = &slots[*node];
            SelectionItem::with_disabled(slot.key.clone(), slot.disabled)
        }));
        let _ = model.set_selected(initial_selected.clone());

        let fallback = {
            let state = host.state(&roving);
            state
                .and_then(|state| state.tab_stop())
                .and_then(|position| initial_visible.order.get(position).copied())
        };
        let initial_active = initial_selected
            .as_ref()
            .and_then(|key| key_index.get(key).copied())
            .filter(|node| initial_visible.set.contains(node) && !slots[*node].disabled)
            .or(fallback)
            .or_else(|| {
                initial_visible
                    .order
                    .iter()
                    .copied()
                    .find(|node| !slots[*node].disabled)
            });
        if let Some(node) = initial_active {
            model.set_active(slots[node].key.clone());
            if let Some(position) = initial_visible
                .order
                .iter()
                .position(|candidate| *candidate == node)
            {
                let _ = host.dispatch(&roving, RovingEvent::Focus(position));
            }
        }
        let tab_stop_node = {
            let state = host.state(&roving);
            state
                .and_then(|state| state.tab_stop())
                .and_then(|position| initial_visible.order.get(position).copied())
        };
        let tab_stop = signal(tab_stop_node);

        let mut visible_flags = Vec::with_capacity(slots.len());
        for index in 0..slots.len() {
            visible_flags.push(memo(move || visible_set.get().set.contains(&index)));
        }

        let refs = RefCell::new(vec![None; slots.len()]);
        Ok(Rc::new(Self {
            slots,
            key_index,
            expandable,
            expandable_keys,
            disclosure_of,
            visible_flags,
            visible_set,
            expanded_set,
            expansion: expansion_read,
            expansion_projection,
            selection: selection_read,
            selected_projection: selection_projection,
            tab_stop,
            model: RefCell::new(model),
            host: RefCell::new(host),
            roving,
            disclosure,
            refs,
            focused: Cell::new(None),
            last_visible: RefCell::new(Some(initial_visible)),
            on_expand,
            on_select,
            label,
            row_height: options.row_height,
            max_height: options.max_height,
        }))
    }

    pub(crate) fn node_count(&self) -> usize {
        self.slots.len()
    }

    /// 该行是否处于展开状态的派生读源；只在有子节点的行上创建。
    pub(crate) fn expanded_bool(&self, key: String) -> Memo<bool> {
        let expanded_set = self.expanded_set;
        memo(move || expanded_set.get().contains(&key))
    }

    /// 该行是否被选中的派生读源。
    pub(crate) fn selected_bool(&self, key: String) -> Memo<bool> {
        let selection = self.selection;
        memo(move || selection.current().as_deref() == Some(key.as_str()))
    }

    /// 该行是否是组内唯一 tab stop 的派生读源。
    ///
    /// 存储的 tab stop 被外部受控值隐藏（例如父级在其它 turn 收起了祖先）
    /// 时退回第一条可见启用行，因此树不会因为焦点行被卸载而整体退出 Tab
    /// 顺序；下一个焦点事件会把选择模型与 roving 重新对齐。
    pub(crate) fn tab_stop_bool(&self, index: usize) -> Memo<bool> {
        let tab_stop = self.tab_stop;
        let visible_set = self.visible_set;
        let slots = Rc::clone(&self.slots);
        memo(move || {
            let visible = visible_set.get();
            let stored = tab_stop
                .get()
                .filter(|node| visible.set.contains(node) && !slots[*node].disabled);
            let resolved = stored.or_else(|| {
                visible
                    .order
                    .iter()
                    .copied()
                    .find(|node| !slots[*node].disabled)
            });
            resolved == Some(index)
        })
    }

    /// 登记行 factory 新建的元素引用；同一行重建时覆盖旧引用。
    pub(crate) fn register_ref(&self, index: usize, reference: ElementRef) {
        if let Some(slot) = self.refs.borrow_mut().get_mut(index) {
            *slot = Some(reference);
        }
    }

    fn current_visible(&self) -> Arc<VisibleRows> {
        self.visible_set.get()
    }

    fn active_node(&self) -> Option<usize> {
        let model = self.model.borrow();
        model
            .active()
            .and_then(|key| self.key_index.get(key).copied())
    }

    fn is_expanded(&self, node: usize) -> bool {
        self.expanded_set.get().contains(&self.slots[node].key)
    }

    fn expanded_ordered(&self, set: &BTreeSet<String>) -> Vec<String> {
        self.expandable
            .iter()
            .filter_map(|node| {
                let key = &self.slots[*node].key;
                set.contains(key).then(|| key.clone())
            })
            .collect()
    }

    /// 可见行变化时更新选择模型的项列表与 roving 成员。
    ///
    /// `Arc` 指针相同表示 memo 没有产生新值，跳过整批更新；重算只在展开
    /// 集合真实变化时发生。模型按稳定键重定位 active，roving 再按模型的
    /// active 对齐位置，两个行为不会各自猜身份。
    fn refresh_visible(&self) -> Arc<VisibleRows> {
        let visible = self.current_visible();
        let stale = self
            .last_visible
            .borrow()
            .as_ref()
            .is_none_or(|last| !Arc::ptr_eq(last, &visible));
        if stale {
            {
                let mut model = self.model.borrow_mut();
                model.set_items(visible.order.iter().map(|node| {
                    let slot = &self.slots[*node];
                    SelectionItem::with_disabled(slot.key.clone(), slot.disabled)
                }));
            }
            self.sync_roving_items(&visible);
            self.sync_roving_focus(&visible);
            *self.last_visible.borrow_mut() = Some(Arc::clone(&visible));
        }
        visible
    }

    fn sync_roving_items(&self, visible: &VisibleRows) {
        let items: Vec<RovingItem<usize>> = visible
            .order
            .iter()
            .map(|node| {
                let slot = &self.slots[*node];
                RovingItem::with_disabled(*node, slot.label.clone(), slot.disabled)
            })
            .collect();
        let _ = self
            .host
            .borrow_mut()
            .dispatch(&self.roving, RovingEvent::ItemsChanged(items));
    }

    fn sync_roving_focus(&self, visible: &VisibleRows) {
        let active = self.active_node();
        if let Some(position) = active.and_then(|node| {
            visible
                .order
                .iter()
                .position(|candidate| *candidate == node)
        }) {
            let _ = self
                .host
                .borrow_mut()
                .dispatch(&self.roving, RovingEvent::Focus(position));
        }
        // tab stop 由 roving 按记忆策略解析：active 可用时是 active，否则
        // 退回首选或首个启用成员。模型没有 active 时让 tab stop 成为 active，
        // 保证首次 Tab 进入的成员与后续方向移动从同一位置开始。
        let tab_stop_node = self.host.borrow().state(&self.roving).and_then(|state| {
            state
                .tab_stop()
                .and_then(|position| visible.order.get(position).copied())
        });
        if active.is_none()
            && let Some(node) = tab_stop_node
        {
            let _ = self
                .model
                .borrow_mut()
                .set_active(self.slots[node].key.clone());
        }
        self.tab_stop.set(tab_stop_node);
    }

    /// 非受控展开值提交后，把行为状态镜像到投影 signal。
    fn project_disclosure(&self) {
        if self.expansion.is_controlled() {
            return;
        }
        let keys = {
            let host = self.host.borrow();
            let Some(state) = host.state(&self.disclosure) else {
                return;
            };
            let mut set = BTreeSet::new();
            for disclosure_index in state.open_indices() {
                if let Some(node) = self.expandable.get(disclosure_index) {
                    set.insert(self.slots[*node].key.clone());
                }
            }
            set
        };
        self.expansion_projection.set(self.expanded_ordered(&keys));
    }

    /// 受控展开值的手势前对齐；父级是唯一权威。
    fn sync_controlled_expansion(&self) {
        if !self.expansion.is_controlled() {
            return;
        }
        let parent = normalize_expanded(self.expansion.current(), &self.expandable_keys);
        let mut host = self.host.borrow_mut();
        for (disclosure_index, node) in self.expandable.iter().enumerate() {
            let expanded = parent.contains(&self.slots[*node].key);
            let _ = host.dispatch(
                &self.disclosure,
                DisclosureEvent::SetExpanded {
                    index: disclosure_index,
                    expanded,
                },
            );
        }
    }

    /// 一次展开/收起手势或辅助技术写入。
    ///
    /// 受控模式只把命令序列换算成提案并回调一次；父级在同一手势内回写时
    /// 行为与可见性立即收敛，忽略提案时两者都保持父级值。
    fn set_expanded(&self, node: usize, expanded: bool) {
        let Some(disclosure_index) = self.disclosure_of.get(node).copied().flatten() else {
            return;
        };
        if self.slots[node].disabled {
            return;
        }
        let before = self.expanded_set.get();
        self.sync_controlled_expansion();
        let commands = {
            let event = if expanded {
                DisclosureEvent::Expand(disclosure_index)
            } else {
                DisclosureEvent::Collapse(disclosure_index)
            };
            self.host
                .borrow_mut()
                .dispatch(&self.disclosure, event)
                .into_commands()
        };
        if self.expansion.is_controlled() {
            let mut proposal = (*before).clone();
            for command in commands {
                match command {
                    Command::Open(target) => {
                        if let Some(slot) = self.slots.get(target) {
                            proposal.insert(slot.key.clone());
                        }
                    }
                    Command::Close(target) => {
                        if let Some(slot) = self.slots.get(target) {
                            proposal.remove(&slot.key);
                        }
                    }
                    _ => {}
                }
            }
            let proposal = self.expanded_ordered(&proposal);
            let previous = self.expanded_ordered(&before);
            if proposal != previous {
                self.on_expand.call(&proposal);
            }
            self.sync_controlled_expansion();
        } else {
            self.project_disclosure();
            let committed = self.expanded_ordered(&self.expanded_set.get());
            let previous = self.expanded_ordered(&before);
            if committed != previous {
                self.on_expand.call(&committed);
            }
        }
        self.after_expansion_change(node);
    }

    /// 展开集合提交或收敛之后：收敛可见行、把被隐藏的 active/选择移到
    /// 折叠节点，并把失去所属行的焦点交给该节点。
    fn after_expansion_change(&self, anchor: usize) {
        // 隐藏判定必须用手势前的 active/选择：`refresh_visible` 会按新项列表
        // 重定位 active，之后再看只能看到重定位结果，永远“仍然可见”。
        let selected_before = {
            let model = self.model.borrow();
            model
                .selected()
                .first()
                .and_then(|key| self.key_index.get(key).copied())
        };
        let active_before = self.active_node();
        let visible = self.refresh_visible();
        let anchor_enabled = !self.slots[anchor].disabled;
        let selection_hidden = selected_before.is_some_and(|node| !visible.set.contains(&node));
        let active_hidden = active_before.is_some_and(|node| !visible.set.contains(&node));
        let focused_hidden = self
            .focused
            .get()
            .is_some_and(|node| !visible.set.contains(&node));
        if anchor_enabled && (selection_hidden || active_hidden) {
            let update = {
                let mut model = self.model.borrow_mut();
                model.apply(SelectionEvent::Replace(self.slots[anchor].key.clone()))
            };
            self.publish_selection(&update);
        }
        let visible = self.current_visible();
        self.sync_roving_focus(&visible);
        if focused_hidden {
            let target = if anchor_enabled {
                Some(anchor)
            } else {
                self.active_node()
            };
            if let Some(node) = target {
                self.focus_node(node);
            }
        }
    }

    /// 手势前把受控选择值同步给模型；非受控模式没有外部权威。
    fn sync_controlled_selection(&self) {
        let Some(value) = self.selection.controlled_value() else {
            return;
        };
        let keys: Vec<String> = value.into_iter().collect();
        let _ = self.model.borrow_mut().set_selected(keys);
    }

    /// 发布一次选择过渡：对齐 roving、按所有权回调并投影。
    fn publish_selection(&self, update: &SelectionUpdate<String>) {
        self.sync_roving_focus(&self.current_visible());
        if !update.selection_changed() {
            return;
        }
        let proposal = update.selection().first().cloned();
        if self.selection.is_controlled() {
            self.on_select.call(proposal);
            self.sync_controlled_selection();
        } else {
            self.selected_projection.set(proposal.clone());
            self.on_select.call(proposal);
        }
    }

    fn apply_selection(&self, event: SelectionEvent<String>) {
        self.refresh_visible();
        self.sync_controlled_selection();
        let update = self.model.borrow_mut().apply(event);
        self.publish_selection(&update);
    }

    fn focus_node(&self, node: usize) {
        if self.slots.get(node).is_none_or(|slot| slot.disabled) {
            return;
        }
        let reference = self.refs.borrow().get(node).copied().flatten();
        if let Some(reference) = reference {
            if reference.focus().is_ok() {
                self.focused.set(Some(node));
            }
            let _ = reference.scroll_into_view();
        }
    }

    fn reveal_node(&self, node: usize) {
        let reference = self.refs.borrow().get(node).copied().flatten();
        if let Some(reference) = reference {
            let _ = reference.scroll_into_view();
        }
    }

    fn move_active(&self, motion: SelectionMove) {
        self.apply_selection(SelectionEvent::MoveActive {
            motion,
            modifiers: Modifiers::default(),
        });
        if let Some(node) = self.active_node() {
            self.focus_node(node);
        }
    }

    fn select_and_focus(&self, node: usize) {
        if self.slots[node].disabled {
            return;
        }
        self.apply_selection(SelectionEvent::Replace(self.slots[node].key.clone()));
        self.focus_node(node);
    }

    fn activate(&self, index: usize, modifiers: Modifiers) {
        if self.slots[index].disabled {
            return;
        }
        self.apply_selection(SelectionEvent::Keyboard {
            key: self.slots[index].key.clone(),
            modifiers,
        });
    }

    fn typeahead(&self, text: String) {
        let now = self.host.borrow().now();
        let commands = {
            let report = self
                .host
                .borrow_mut()
                .dispatch(&self.roving, RovingEvent::Text { text, now });
            report.into_commands()
        };
        let Some(target) = commands.into_iter().find_map(|command| match command {
            Command::Focus(node) => Some(node),
            _ => None,
        }) else {
            return;
        };
        if self.slots.get(target).is_none() {
            return;
        }
        self.refresh_visible();
        self.sync_controlled_selection();
        let update = {
            let mut model = self.model.borrow_mut();
            model.apply(SelectionEvent::Replace(self.slots[target].key.clone()))
        };
        self.publish_selection(&update);
        self.focus_node(target);
    }

    fn expand_from_key(&self, index: usize) {
        if self.slots[index].disabled {
            return;
        }
        let has_children = self.slots[index].has_children();
        if !has_children {
            return;
        }
        if self.is_expanded(index) {
            self.move_active(SelectionMove::Next);
        } else {
            self.set_expanded(index, true);
        }
    }

    fn collapse_from_key(&self, index: usize) {
        if self.slots[index].disabled {
            return;
        }
        let has_children = self.slots[index].has_children();
        if has_children && self.is_expanded(index) {
            self.set_expanded(index, false);
        } else if let Some(parent) = self.slots[index].parent {
            self.select_and_focus(parent);
        }
    }

    /// 行的按键矩阵：方向键移动/展开/收起，Home/End 到首尾，Enter/Space
    /// 激活，可打印字符参与可见行的 typeahead。
    pub(crate) fn handle_key(&self, event: &mut KeyEvent, index: usize) {
        let modifiers = event.modifiers();
        match event.key() {
            Key::ArrowDown => {
                event.consume();
                self.move_active(SelectionMove::Next);
            }
            Key::ArrowUp => {
                event.consume();
                self.move_active(SelectionMove::Previous);
            }
            Key::Home => {
                event.consume();
                self.move_active(SelectionMove::First);
            }
            Key::End => {
                event.consume();
                self.move_active(SelectionMove::Last);
            }
            Key::ArrowRight => {
                event.consume();
                self.expand_from_key(index);
            }
            Key::ArrowLeft => {
                event.consume();
                self.collapse_from_key(index);
            }
            Key::Space | Key::Enter => {
                event.consume();
                if !event.repeat() {
                    self.activate(index, modifiers);
                }
            }
            Key::Character(character) => {
                if modifiers.control() || modifiers.meta() || modifiers.alt() {
                    return;
                }
                event.consume();
                self.typeahead(character.to_string());
            }
            _ => {}
        }
    }

    /// 指针按下-抬起合成的 click。单击选择并把焦点落到行；双击（宿主提供
    /// 的 click count ≥ 2）再切换展开，与键盘策略一致。
    pub(crate) fn handle_click(&self, event: &mut ClickEvent, index: usize) {
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        if slot.disabled {
            return;
        }
        let key = slot.key.clone();
        let modifiers = event.modifiers();
        let click_count = event.click_count();
        self.apply_selection(SelectionEvent::Pointer { key, modifiers });
        self.focus_node(index);
        if click_count >= 2 && self.slots[index].has_children() {
            let expanded = self.is_expanded(index);
            self.set_expanded(index, !expanded);
        }
    }

    /// 辅助技术写入：`Expanded` 显式设置展开值，`Selected` 选择或清空。
    ///
    /// provider 的单选排他清理会对其它已选兄弟发送 `selected=false`，因此
    /// 这里必须响应取消选择；否则单选中会出现两个已选行。清空不移动焦点。
    pub(crate) fn handle_change(&self, event: &mut ChangeEvent, index: usize) {
        match event.subject() {
            ChangeSubject::Expanded => {
                event.consume();
                let expanded = event.proposed();
                self.set_expanded(index, expanded);
            }
            ChangeSubject::Selected => {
                event.consume();
                if event.proposed() {
                    if self.slots.get(index).is_none_or(|slot| slot.disabled) {
                        return;
                    }
                    self.apply_selection(SelectionEvent::Replace(self.slots[index].key.clone()));
                    self.reveal_node(index);
                } else {
                    let selected = self
                        .model
                        .borrow()
                        .selected()
                        .first()
                        .and_then(|key| self.key_index.get(key).copied());
                    if selected == Some(index) {
                        self.apply_selection(SelectionEvent::Clear);
                    }
                }
            }
            ChangeSubject::Toggle => {}
        }
    }

    /// 行获得焦点：记住 roving 位置与选择模型的 active，不改变选择。
    pub(crate) fn handle_focus(&self, _event: &mut FocusEvent, index: usize) {
        if self.slots.get(index).is_none_or(|slot| slot.disabled) {
            return;
        }
        self.focused.set(Some(index));
        let visible = self.refresh_visible();
        let _ = self
            .model
            .borrow_mut()
            .set_active(self.slots[index].key.clone());
        self.sync_roving_focus(&visible);
    }

    /// 行失去焦点；只有仍然是记录中的焦点行时才清除，避免焦点移动过程中的
    /// 旧行 blur 覆盖新行的记录。
    pub(crate) fn handle_blur(&self, _event: &mut BlurEvent, index: usize) {
        if self.focused.get() == Some(index) {
            self.focused.set(None);
        }
    }
}
