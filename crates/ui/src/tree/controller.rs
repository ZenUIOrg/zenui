//! `Tree` 的行为适配、可见行派生与输入翻译。
//!
//! 可见行完全从“静态前序槽位 + 展开键集合”派生：组件不保存第二份扁平
//! 列表。展开值属于 C08 的 `DisclosureBehavior`，焦点与 typeahead 属于
//! C03 的 `RovingBehavior`，选择属于 C04 的 `SelectionModel`；适配器只把
//! 指针、键盘、焦点与辅助技术写入翻译成这三类事件，并把命令落到元素引用、
//! 显露与业务回调。
//!
//! 选择与勾选是两条独立的状态轴：
//!
//! - 选择值按稳定键保存；单选树至多一个键，多选树可以同时选中多个。
//!   指针按修饰键折叠成替换/切换/范围，键盘 Space/Enter 走同一选择模型。
//! - 勾选只作用于 `TreeNode::checkable` 节点。父节点的显示状态由可勾选
//!   子树派生：全部选中为选中、部分选中为部分选中、没有选中为未选中；
//!   提交值只包含“完整选中”的节点，按前序排列。勾选与选择互不移动。
//!
//! 受控展开、选择与勾选都以父级读源为唯一权威：手势前先按父级值对齐
//! 行为，手势只产生一次回调提案，父级同步回写后在同一手势内收敛。可见
//! 行与行属性直接读父级读源，因此父级在其它 turn 的写入也会更新展开语义
//! 与行可见性；行为的焦点顺序在下一个输入边界收敛。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use zenui_behavior::disclosure::{
    DisclosureBehavior, DisclosureConfig, DisclosureEvent, DisclosureItem, DisclosureOwnership,
};
use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeReason, ChangeSource, Command, RuntimeClock,
    resolve_source,
};
use zenui_behavior::roving::{
    RovingAxis, RovingBehavior, RovingConfig, RovingDirection, RovingEvent, RovingItem,
};
use zenui_behavior::selection::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionMove, SelectionUpdate,
};
use zenui_runtime::{
    BitsetSelector, BlurEvent, ChangeEvent, ClickEvent, ElementRef, FocusEvent, Key, KeyEvent,
    KeySelector, Memo, MountError, Read, SetSelector, Signal, bitset_selector, hash_set_selector,
    key_selector, memo, mount_cx, set_selector, signal,
};
use zenui_style::Length;
use zenui_view::{ChangeSubject, Modifiers};

use super::node::{TreeChildren, TreeNode};
use super::options::{
    TreeCheckHandler, TreeCheckedRead, TreeExpandHandler, TreeExpansion, TreeExpansionRead,
    TreeOptions, TreeSelectHandler, TreeSelection, TreeSelectionRead,
};

/// 前序展开后的一个静态槽位。
///
/// `disabled` 是沿祖先链合成的有效禁用：禁用一个节点同时禁用它的子树，
/// 与运行时对祖先禁用元素的激活门保持同一结果。`level` 是一基层级，
/// 作为显式层级语义发布给辅助功能树。`status` 是延迟节点的加载/错误行，
/// 不是业务节点：它不可选择、不可勾选、不参与 typeahead。
pub(crate) struct NodeSlot {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) icon: Option<zenui_asset::IconGlyph>,
    pub(crate) level: u16,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Vec<usize>,
    pub(crate) disabled: bool,
    pub(crate) checkable: bool,
    pub(crate) status: Option<StatusKind>,
}

/// 延迟节点的状态行种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusKind {
    /// 子节点正在加载。
    Loading,
    /// 子节点加载失败。
    Failed,
}

impl NodeSlot {
    pub(crate) const fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    pub(crate) const fn is_status(&self) -> bool {
        self.status.is_some()
    }
}

/// 稠密位图形式的可见行成员集，支持 O(1) 查询与 64 位字异或差量扇出。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VisibleBitset {
    words: Vec<u64>,
}

impl VisibleBitset {
    fn new(len: usize) -> Self {
        Self {
            words: vec![0u64; len.div_ceil(64)],
        }
    }

    #[inline]
    fn insert(&mut self, index: usize) -> bool {
        let word = index / 64;
        let mask = 1u64 << (index % 64);
        let was_set = (self.words[word] & mask) != 0;
        self.words[word] |= mask;
        !was_set
    }

    #[inline]
    pub(crate) fn contains(&self, index: &usize) -> bool {
        let idx = *index;
        self.words
            .get(idx / 64)
            .is_some_and(|w| (*w & (1u64 << (idx % 64))) != 0)
    }

    #[inline]
    pub(crate) fn words(&self) -> &[u64] {
        &self.words
    }
}

/// 一次派生得到的可见行集合与前序顺序。
///
/// `order` 是前序（逻辑）顺序，`set` 是同一集合的稠密位图索引。两者总是一起
/// 构造、一起比较，不存在只有其中一个过期的状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VisibleRows {
    pub(crate) order: Vec<usize>,
    pub(crate) set: VisibleBitset,
}

impl VisibleRows {
    /// 从静态槽位与展开键集合派生可见行；迭代实现，深度不受调用栈限制。
    pub(crate) fn derive(slots: &[NodeSlot], expanded: &BTreeSet<String>) -> Self {
        let mut order = Vec::with_capacity(slots.len().min(64));
        let mut set = VisibleBitset::new(slots.len());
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
/// 错误信息指向具体约束，而不是留下半挂载的树。延迟节点在加载中/失败时
/// 追加一行禁用的状态槽位；它没有业务键，不进入键索引。
pub(crate) fn build(
    nodes: Vec<TreeNode>,
    loading_text: &str,
    error_text: &str,
) -> Result<(Vec<NodeSlot>, HashMap<String, usize>), MountError> {
    struct Pending {
        node: TreeNode,
        parent: Option<usize>,
        level: u16,
    }

    let loading_label = fallback_text(loading_text, "Loading…");
    let error_fallback = fallback_text(error_text, "Could not load children.");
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
            checkable: node.checkable,
            status: None,
        });
        for child in node.children.into_iter().rev() {
            stack.push(Pending {
                node: child,
                parent: Some(slot_index),
                level: level.saturating_add(1),
            });
        }
        match node.lazy {
            Some(TreeChildren::Loading) => {
                let status_index = slots.len();
                slots[slot_index].children.push(status_index);
                slots.push(NodeSlot {
                    key: String::new(),
                    label: loading_label.to_owned(),
                    icon: Some(zenui_icons_lucide::LOADER),
                    level: level.saturating_add(1),
                    parent: Some(slot_index),
                    children: Vec::new(),
                    disabled: true,
                    checkable: false,
                    status: Some(StatusKind::Loading),
                });
            }
            Some(TreeChildren::Failed(message)) => {
                let label = fallback_text(&message, error_fallback).to_owned();
                let status_index = slots.len();
                slots[slot_index].children.push(status_index);
                slots.push(NodeSlot {
                    key: String::new(),
                    label,
                    icon: Some(zenui_icons_lucide::X),
                    level: level.saturating_add(1),
                    parent: Some(slot_index),
                    children: Vec::new(),
                    disabled: true,
                    checkable: false,
                    status: Some(StatusKind::Failed),
                });
            }
            Some(TreeChildren::Ready(_)) | None => {}
        }
    }
    Ok((slots, index))
}

/// 空白文本的回退值。
fn fallback_text<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.trim().is_empty() {
        fallback
    } else {
        text
    }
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

/// 可勾选节点之间的父子关系与子树成员。
///
/// `nodes` 是按前序排列的可勾选槽位；`children` 是每个可勾选节点的最近
/// 可勾选后代（隔过非可勾选节点）；`subtree` 是包含自身的全部可勾选后代。
pub(crate) struct CheckPlan {
    pub(crate) nodes: Vec<usize>,
    children: Vec<Vec<usize>>,
    subtree: Vec<Vec<usize>>,
}

impl CheckPlan {
    /// 从槽位派生可勾选关系；没有可勾选节点时全部为空。
    pub(crate) fn derive(slots: &[NodeSlot]) -> Self {
        let nodes: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| (slot.checkable && !slot.is_status()).then_some(index))
            .collect();
        let mut children = vec![Vec::new(); slots.len()];
        let mut subtree = vec![Vec::new(); slots.len()];
        for &node in &nodes {
            // 沿父链找最近的可勾选祖先，并把这枚节点登记进沿途每个可勾选
            // 祖先的子树；深度由树结构决定，和可见行派生一样不递归。
            let mut ancestor = slots[node].parent;
            let mut nearest = true;
            while let Some(current) = ancestor {
                if slots[current].checkable && !slots[current].is_status() {
                    subtree[current].push(node);
                    if nearest {
                        children[current].push(node);
                        nearest = false;
                    }
                }
                ancestor = slots[current].parent;
            }
        }
        Self {
            nodes,
            children,
            subtree,
        }
    }

    /// 可勾选节点的子树成员，包含自身。
    fn subtree_of(&self, node: usize) -> &[usize] {
        &self.subtree[node]
    }
}

/// 一次派生得到的勾选状态。
///
/// `checked_order` 与 `checked` 是同一集合的两种投影：前者按前序排列，
/// 供回调与比较；后者供行级成员查询。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CheckState {
    pub(crate) checked: BTreeSet<String>,
    pub(crate) checked_order: Vec<String>,
    pub(crate) indeterminate: BTreeSet<String>,
}

/// 从原始勾选键派生完整、部分选中集合。
///
/// 原始值的父键沿子树向下生效；可勾选父节点的显示状态由“最近可勾选
/// 后代”自底向上派生。输出只包含完整选中的节点，按前序排列。
pub(crate) fn derive_checked(slots: &[NodeSlot], plan: &CheckPlan, raw: &[String]) -> CheckState {
    let checkable_keys: HashSet<&str> = plan
        .nodes
        .iter()
        .map(|node| slots[*node].key.as_str())
        .collect();
    let raw: HashSet<&str> = raw
        .iter()
        .map(String::as_str)
        .filter(|key| checkable_keys.contains(key))
        .collect();
    let mut inherited = vec![false; slots.len()];
    for (index, slot) in slots.iter().enumerate() {
        let parent = slot.parent.is_some_and(|parent| inherited[parent]);
        inherited[index] =
            parent || (slot.checkable && !slot.is_status() && raw.contains(slot.key.as_str()));
    }
    let mut checked = vec![false; slots.len()];
    let mut indeterminate = vec![false; slots.len()];
    for &node in plan.nodes.iter().rev() {
        if plan.children[node].is_empty() {
            checked[node] = inherited[node];
            continue;
        }
        let all = plan.children[node].iter().all(|child| checked[*child]);
        let any = plan.children[node]
            .iter()
            .any(|child| checked[*child] || indeterminate[*child]);
        checked[node] = all;
        indeterminate[node] = !all && any;
    }
    let mut state = CheckState::default();
    for &node in &plan.nodes {
        let key = slots[node].key.clone();
        if checked[node] {
            state.checked.insert(key.clone());
            state.checked_order.push(key);
        } else if indeterminate[node] {
            state.indeterminate.insert(key);
        }
    }
    state
}

/// 树实例的共享状态；行 factory 与事件处理器都经同一份状态读写。
pub(crate) struct TreeInner {
    pub(crate) slots: Rc<Vec<NodeSlot>>,
    key_index: HashMap<String, usize>,
    expandable: Vec<usize>,
    expandable_keys: Arc<BTreeSet<String>>,
    disclosure_of: Vec<Option<usize>>,
    pub(crate) visible_selector: BitsetSelector,
    visible_set: Memo<Arc<VisibleRows>>,
    expanded_set: Memo<Arc<BTreeSet<String>>>,
    expanded_selector: SetSelector<String>,
    expansion: TreeExpansionRead,
    expansion_projection: Signal<Vec<String>>,
    selection: TreeSelectionRead,
    selected_projection: Signal<Vec<String>>,
    selected_selector: SetSelector<String>,
    checked: TreeCheckedRead,
    checked_projection: Signal<Vec<String>>,
    check_plan: CheckPlan,
    checked_state: Memo<Arc<CheckState>>,
    checked_selector: Option<SetSelector<String>>,
    indeterminate_selector: Option<SetSelector<String>>,
    pub(crate) tab_stop: Signal<Option<usize>>,
    tab_stop_selector: KeySelector<usize>,
    model: RefCell<SelectionModel<String>>,
    host: RefCell<BehaviorHost<Command<usize>, RuntimeClock>>,
    roving: BehaviorKey<RovingBehavior<usize>>,
    disclosure: BehaviorKey<DisclosureBehavior<usize>>,
    pub(crate) refs: RefCell<Vec<Option<ElementRef>>>,
    focused: Cell<Option<usize>>,
    last_visible: RefCell<Option<Arc<VisibleRows>>>,
    on_expand: TreeExpandHandler,
    on_select: TreeSelectHandler,
    on_check: TreeCheckHandler,
    pub(crate) label: Read<String>,
    pub(crate) row_height: Length,
    pub(crate) max_height: Length,
    pub(crate) multiple: bool,
    direction: RovingDirection,
}

impl TreeInner {
    /// 构建槽位、启动行为并派生初始可见行。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn mount(
        nodes: Vec<TreeNode>,
        expansion: TreeExpansion,
        selection: TreeSelection,
        label: Read<String>,
        options: TreeOptions,
        on_expand: TreeExpandHandler,
        on_select: TreeSelectHandler,
    ) -> Result<Rc<Self>, MountError> {
        let TreeOptions {
            row_height,
            max_height,
            typeahead_timeout,
            direction,
            multiple,
            loading_text,
            error_text,
            checked,
            on_check,
        } = options;
        let (slots, key_index) = build(nodes, &loading_text, &error_text)?;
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
        let mut seen_selected = HashSet::new();
        let initial_selected: Vec<String> = selection
            .initial()
            .into_iter()
            .filter(|key| seen_selected.insert(key.clone()))
            .collect();
        if !multiple && initial_selected.len() > 1 {
            return Err(MountError::Setup(
                "a single-select tree accepts at most one selected key",
            ));
        }
        let initial_visible = VisibleRows::derive(&slots, &initial_expanded);
        let initial_interactive = interactive_rows(&slots, &initial_visible);

        let mut cx = mount_cx()?;
        let clock = cx.clock()?;
        let mut host = BehaviorHost::mount(&mut cx, clock)?;

        let selected_node = initial_selected
            .first()
            .and_then(|key| key_index.get(key).copied())
            .filter(|node| !slots[*node].disabled);
        let preferred = selected_node
            .filter(|node| initial_visible.set.contains(node))
            .and_then(|node| {
                initial_interactive
                    .iter()
                    .position(|candidate| *candidate == node)
            });
        let roving = host
            .start(RovingBehavior::new(
                RovingConfig {
                    axis: RovingAxis::Vertical,
                    wrap: false,
                    preferred,
                    typeahead_timeout,
                    ..RovingConfig::vertical()
                },
                initial_interactive.iter().map(|node| {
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
            memo(move || expanded_set.with(|set| Arc::new(VisibleRows::derive(&slots, set))))
        };
        let initial_visible = visible_set.get();

        let check_plan = CheckPlan::derive(&slots);
        let checked_controlled = checked.is_controlled();
        // 非受控初值在挂载期归一成派生结果（父键展开、部分选中移出），
        // 之后每次提交都保持同一形状；Setup 期写 signal 是被拒绝的，所以
        // 归一发生在建 signal 之前。
        let initial_checked = if checked_controlled {
            Vec::new()
        } else {
            derive_checked(&slots, &check_plan, &checked.initial()).checked_order
        };
        let checked_projection = signal(initial_checked);
        let checked_read = checked.read(checked_projection);
        let checked_state = {
            let slots = Rc::clone(&slots);
            let plan = CheckPlan::derive(&slots);
            memo(move || Arc::new(derive_checked(&slots, &plan, &checked_read.current())))
        };

        let mut model = if selection_read.is_controlled() {
            SelectionModel::controlled(if multiple {
                SelectionMode::Multiple
            } else {
                SelectionMode::Single
            })
        } else {
            SelectionModel::new(if multiple {
                SelectionMode::Multiple
            } else {
                SelectionMode::Single
            })
        };
        model.set_items(selection_items(&slots, &initial_visible));
        let _ = model.set_selected(initial_selected.clone());

        let fallback = {
            let state = host.state(&roving);
            state
                .and_then(|state| state.tab_stop())
                .and_then(|position| initial_interactive.get(position).copied())
        };
        let initial_active = selected_node
            .filter(|node| initial_visible.set.contains(node) && !slots[*node].disabled)
            .or(fallback)
            .or_else(|| first_enabled(&slots, &initial_visible));
        if let Some(node) = initial_active {
            model.set_active(slots[node].key.clone());
            if let Some(position) = initial_interactive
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
                .and_then(|position| initial_interactive.get(position).copied())
        };
        let tab_stop = signal(tab_stop_node);

        let visible_selector =
            bitset_selector(visible_set, slots.len(), |rows: &Arc<VisibleRows>| {
                rows.set.words()
            });
        let expanded_selector = set_selector(expanded_set);
        let selected_set = memo(move || {
            let keys: HashSet<String> = selection_read.current().into_iter().collect();
            Arc::new(keys)
        });
        let selected_selector = hash_set_selector(selected_set);
        let resolved_tab_stop = {
            let slots = Rc::clone(&slots);
            memo(move || {
                let visible = visible_set.get();
                let stored = tab_stop
                    .get()
                    .filter(|node| visible.set.contains(node) && !slots[*node].disabled);
                stored.or_else(|| first_enabled(&slots, &visible))
            })
        };
        let tab_stop_selector = key_selector(resolved_tab_stop);
        let (checked_selector, indeterminate_selector) = if check_plan.nodes.is_empty() {
            (None, None)
        } else {
            let checked_keys = memo(move || checked_state.with(|s| Arc::new(s.checked.clone())));
            let indet_keys =
                memo(move || checked_state.with(|s| Arc::new(s.indeterminate.clone())));
            (
                Some(set_selector(checked_keys)),
                Some(set_selector(indet_keys)),
            )
        };

        let refs = RefCell::new(vec![None; slots.len()]);
        Ok(Rc::new(Self {
            slots,
            key_index,
            expandable,
            expandable_keys,
            disclosure_of,
            visible_selector,
            visible_set,
            expanded_set,
            expanded_selector,
            expansion: expansion_read,
            expansion_projection,
            selection: selection_read,
            selected_projection: selection_projection,
            selected_selector,
            checked: checked_read,
            checked_projection,
            check_plan,
            checked_state,
            checked_selector,
            indeterminate_selector,
            tab_stop,
            tab_stop_selector,
            model: RefCell::new(model),
            host: RefCell::new(host),
            roving,
            disclosure,
            refs,
            focused: Cell::new(None),
            last_visible: RefCell::new(Some(initial_visible)),
            on_expand,
            on_select,
            on_check,
            label,
            row_height,
            max_height,
            multiple,
            direction,
        }))
    }

    pub(crate) fn node_count(&self) -> usize {
        self.slots.len()
    }

    /// 该行是否处于展开状态的 O(1) 扇出信号；只在有子节点的行上创建。
    pub(crate) fn expanded_bool(&self, key: String) -> Signal<bool> {
        self.expanded_selector.watch(key)
    }

    /// 该行是否被选中的 O(1) 扇出信号。
    pub(crate) fn selected_bool(&self, key: String) -> Signal<bool> {
        self.selected_selector.watch(key)
    }

    /// 该可勾选行是否完整选中的 O(1) 扇出信号。
    pub(crate) fn checked_bool(&self, key: String) -> Signal<bool> {
        self.checked_selector
            .as_ref()
            .expect("checkable tree builds checked selector")
            .watch(key)
    }

    /// 该可勾选行是否部分选中的 O(1) 扇出信号。
    pub(crate) fn indeterminate_bool(&self, key: String) -> Signal<bool> {
        self.indeterminate_selector
            .as_ref()
            .expect("checkable tree builds indeterminate selector")
            .watch(key)
    }

    /// 该行是否是组内唯一 tab stop 的 O(1) 扇出信号。
    pub(crate) fn tab_stop_bool(&self, index: usize) -> Signal<bool> {
        self.tab_stop_selector.watch(index)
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
        self.expanded_set
            .with(|set| set.contains(&self.slots[node].key))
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
    /// active 对齐位置，两个行为不会各自猜身份。加载状态行不是业务节点，
    /// 不进入选择模型与 roving 成员。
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
                model.set_items(selection_items(&self.slots, &visible));
            }
            self.sync_roving_items(&visible);
            self.sync_roving_focus(&visible);
            *self.last_visible.borrow_mut() = Some(Arc::clone(&visible));
        }
        visible
    }

    fn sync_roving_items(&self, visible: &VisibleRows) {
        let items: Vec<RovingItem<usize>> = interactive_rows(&self.slots, visible)
            .into_iter()
            .map(|node| {
                let slot = &self.slots[node];
                RovingItem::with_disabled(node, slot.label.clone(), slot.disabled)
            })
            .collect();
        let _ = self
            .host
            .borrow_mut()
            .dispatch(&self.roving, RovingEvent::ItemsChanged(items));
    }

    fn sync_roving_focus(&self, visible: &VisibleRows) {
        let interactive = interactive_rows(&self.slots, visible);
        let active = self.active_node();
        if let Some(position) =
            active.and_then(|node| interactive.iter().position(|candidate| *candidate == node))
        {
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
                .and_then(|position| interactive.get(position).copied())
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
    /// 先预计算提案并调用 `on_expand`：`details.cancel()` 阻止非受控提交或
    /// 撤回受控提案。
    fn set_expanded(
        &self,
        node: usize,
        expanded: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) {
        let Some(disclosure_index) = self.disclosure_of.get(node).copied().flatten() else {
            return;
        };
        if self.slots[node].disabled {
            return;
        }
        let before = self.expanded_set.get();
        self.sync_controlled_expansion();
        let mut proposal_set = (*before).clone();
        if expanded {
            proposal_set.insert(self.slots[node].key.clone());
        } else {
            proposal_set.remove(&self.slots[node].key);
        }
        let proposal = self.expanded_ordered(&proposal_set);
        let previous = self.expanded_ordered(&before);
        if proposal == previous {
            return;
        }
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        self.on_expand.call(&proposal, details.clone());
        if details.is_canceled() {
            if self.expansion.is_controlled() {
                self.sync_controlled_expansion();
                self.after_expansion_change(node, source);
            }
            return;
        }
        if self.expansion.is_controlled() {
            self.sync_controlled_expansion();
        } else {
            let event = if expanded {
                DisclosureEvent::Expand(disclosure_index)
            } else {
                DisclosureEvent::Collapse(disclosure_index)
            };
            let _ = self.host.borrow_mut().dispatch(&self.disclosure, event);
            self.project_disclosure();
        }
        self.after_expansion_change(node, source);
    }

    /// 展开集合提交或收敛之后：收敛可见行、剪掉被隐藏的选中键，并把被
    /// 隐藏的 active/焦点移到折叠节点。
    fn after_expansion_change(&self, anchor: usize, source: Option<ChangeSource>) {
        // 隐藏判定必须用手势前的 active：`refresh_visible` 会按新项列表
        // 重定位 active，之后再看只能看到重定位结果，永远“仍然可见”。
        let active_before = self.active_node();
        let visible = self.refresh_visible();
        let anchor_enabled = !self.slots[anchor].disabled && !self.slots[anchor].is_status();
        let active_hidden = active_before.is_some_and(|node| !visible.set.contains(&node));
        self.reconcile_selection_after_collapse(
            &visible,
            anchor,
            anchor_enabled,
            active_hidden,
            source,
        );
        let focused_hidden = self
            .focused
            .get()
            .is_some_and(|node| !visible.set.contains(&node));
        if active_hidden {
            let target = if anchor_enabled {
                Some(anchor)
            } else {
                first_enabled(&self.slots, &visible)
            };
            if let Some(node) = target {
                let _ = self
                    .model
                    .borrow_mut()
                    .set_active(self.slots[node].key.clone());
            }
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

    /// 收起子树后统一收敛选择状态（单次计算、至多一次 `on_select`）：
    ///
    /// - 存在被隐藏的选中键时，必须先剪掉隐藏键（单选与多选全部被隐藏且折叠
    ///   节点可用时落到折叠节点，多选有其余可见键时只保留可见键）；非受控模式
    ///   将其作为结构不变量直接提交再通知 `on_select`，避免 `details.cancel()` 把
    ///   已卸载的隐藏行留在已提交选择或 UIA 选择态中（需保留隐藏选中项时应在
    ///   `on_expand` 阶段取消折叠）。
    /// - 未选中任何隐藏键、仅单选树 active 被收起时，跟随焦点提出折叠节点选择
    ///   （可经 `details.cancel()` 保留原可见选择）。
    fn reconcile_selection_after_collapse(
        &self,
        visible: &VisibleRows,
        anchor: usize,
        anchor_enabled: bool,
        active_hidden: bool,
        source: Option<ChangeSource>,
    ) {
        self.sync_controlled_selection();
        let selected = self.model.borrow().selected().to_vec();
        let live: Vec<String> = selected
            .iter()
            .filter(|key| {
                self.key_index.get(*key).is_some_and(|node| {
                    visible.set.contains(node) && !self.slots[*node].is_status()
                })
            })
            .cloned()
            .collect();
        let had_hidden = live.len() < selected.len();
        let next = if !self.multiple && anchor_enabled && active_hidden {
            vec![self.slots[anchor].key.clone()]
        } else if had_hidden {
            let mut pruned = live;
            if pruned.is_empty() && anchor_enabled {
                pruned.push(self.slots[anchor].key.clone());
            }
            pruned
        } else {
            return;
        };
        let mut next_model = self.model.borrow().clone();
        let update = next_model.set_selected(next);
        if !update.selection_changed() {
            return;
        }
        if had_hidden && !self.selection.is_controlled() {
            // 折叠已提交且隐藏行已卸载：先提交无隐藏键的结构剪枝结果再通知回调。
            let proposal = update.selection().to_vec();
            *self.model.borrow_mut() = next_model;
            self.selected_projection.set(proposal.clone());
            self.sync_roving_focus(&self.current_visible());
            let details = ChangeDetails::new(
                ChangeReason::ListNavigation,
                resolve_source(ChangeReason::ListNavigation, source, None),
            );
            self.on_select.call(proposal, details);
        } else {
            self.commit_selection(next_model, &update, ChangeReason::ListNavigation, source);
        }
    }

    /// 手势前把受控选择值同步给模型；非受控模式没有外部权威。
    fn sync_controlled_selection(&self) {
        let Some(value) = self.selection.controlled_value() else {
            return;
        };
        let _ = self.model.borrow_mut().set_selected(value);
    }

    /// 预提交一次选择过渡：先运行回调并检查取消，再提交模型与投影。
    fn commit_selection(
        &self,
        next_model: SelectionModel<String>,
        update: &SelectionUpdate<String>,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        if update.selection_changed() {
            let proposal = update.selection().to_vec();
            let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
            self.on_select.call(proposal.clone(), details.clone());
            if details.is_canceled() {
                if self.selection.is_controlled() {
                    self.sync_controlled_selection();
                }
                return false;
            }
            *self.model.borrow_mut() = next_model;
            if self.selection.is_controlled() {
                self.sync_controlled_selection();
            } else {
                self.selected_projection.set(proposal);
            }
        } else {
            *self.model.borrow_mut() = next_model;
        }
        self.sync_roving_focus(&self.current_visible());
        true
    }

    fn apply_selection(
        &self,
        event: SelectionEvent<String>,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) -> bool {
        self.refresh_visible();
        self.sync_controlled_selection();
        let mut next_model = self.model.borrow().clone();
        let update = next_model.apply(event);
        self.commit_selection(next_model, &update, reason, source)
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

    fn move_active(&self, motion: SelectionMove, source: Option<ChangeSource>) {
        if self.apply_selection(
            SelectionEvent::MoveActive {
                motion,
                modifiers: Modifiers::default(),
            },
            ChangeReason::ListNavigation,
            source,
        ) && let Some(node) = self.active_node()
        {
            self.focus_node(node);
        }
    }

    /// 焦点移到父节点：多选只移动 active，单选让选择跟随。
    fn focus_parent(&self, node: usize, source: Option<ChangeSource>) {
        let committed = if self.multiple {
            self.apply_selection(
                SelectionEvent::SetActive(self.slots[node].key.clone()),
                ChangeReason::ListNavigation,
                source,
            )
        } else {
            self.apply_selection(
                SelectionEvent::Replace(self.slots[node].key.clone()),
                ChangeReason::ListNavigation,
                source,
            )
        };
        if committed {
            self.focus_node(node);
        }
    }

    fn activate(&self, index: usize, modifiers: Modifiers, source: Option<ChangeSource>) {
        if self.slots[index].disabled || self.slots[index].is_status() {
            return;
        }
        self.apply_selection(
            SelectionEvent::Keyboard {
                key: self.slots[index].key.clone(),
                modifiers,
            },
            ChangeReason::ItemPress,
            source,
        );
    }

    fn typeahead(&self, text: String, source: Option<ChangeSource>) {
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
        if self.slots.get(target).is_none_or(NodeSlot::is_status) {
            return;
        }
        let committed = if self.multiple {
            // 多选树里类型查找只移动 active；选择由 Space/Enter 或指针
            // 修饰键决定，避免打字意外清空已有选择。
            self.apply_selection(
                SelectionEvent::SetActive(self.slots[target].key.clone()),
                ChangeReason::ListNavigation,
                source,
            )
        } else {
            self.apply_selection(
                SelectionEvent::Replace(self.slots[target].key.clone()),
                ChangeReason::ListNavigation,
                source,
            )
        };
        if committed {
            self.focus_node(target);
        }
    }

    fn expand_from_key(&self, index: usize, source: Option<ChangeSource>) {
        if self.slots[index].disabled {
            return;
        }
        let has_children = self.slots[index].has_children();
        if !has_children {
            return;
        }
        if self.is_expanded(index) {
            self.move_active(SelectionMove::Next, source);
        } else {
            self.set_expanded(index, true, ChangeReason::ListNavigation, source);
        }
    }

    fn collapse_from_key(&self, index: usize, source: Option<ChangeSource>) {
        if self.slots[index].disabled {
            return;
        }
        let has_children = self.slots[index].has_children();
        if has_children && self.is_expanded(index) {
            self.set_expanded(index, false, ChangeReason::ListNavigation, source);
        } else if let Some(parent) = self.slots[index].parent {
            self.focus_parent(parent, source);
        }
    }

    /// 行的按键矩阵：方向键移动/展开/收起，Home/End 到首尾，Enter 选择，
    /// Space 在可勾选行上切换勾选、否则选择，Ctrl+A 在全选树里全选，
    /// 可打印字符参与可见行的 typeahead。
    pub(crate) fn handle_key(&self, event: &mut KeyEvent, index: usize) {
        let modifiers = event.modifiers();
        let source = Some(ChangeSource::Keyboard);
        match event.key() {
            Key::ArrowDown => {
                event.consume();
                self.move_active(SelectionMove::Next, source);
            }
            Key::ArrowUp => {
                event.consume();
                self.move_active(SelectionMove::Previous, source);
            }
            Key::Home => {
                event.consume();
                self.move_active(SelectionMove::First, source);
            }
            Key::End => {
                event.consume();
                self.move_active(SelectionMove::Last, source);
            }
            // 逻辑行尾方向展开、行首方向收起；物理左右键随方向环境交换。
            Key::ArrowRight => {
                event.consume();
                if self.direction == RovingDirection::Rtl {
                    self.collapse_from_key(index, source);
                } else {
                    self.expand_from_key(index, source);
                }
            }
            Key::ArrowLeft => {
                event.consume();
                if self.direction == RovingDirection::Rtl {
                    self.expand_from_key(index, source);
                } else {
                    self.collapse_from_key(index, source);
                }
            }
            Key::Space => {
                event.consume();
                if !event.repeat() {
                    if self.slots[index].checkable {
                        self.toggle_check(index, source);
                    } else {
                        self.activate(index, modifiers, source);
                    }
                }
            }
            Key::Enter => {
                event.consume();
                if !event.repeat() {
                    self.activate(index, modifiers, source);
                }
            }
            Key::Character(character) => {
                if modifiers.meta() || modifiers.alt() {
                    return;
                }
                if modifiers.control() {
                    if self.multiple && character.eq_ignore_ascii_case(&'a') {
                        event.consume();
                        self.apply_selection(
                            SelectionEvent::SelectAll,
                            ChangeReason::ItemPress,
                            source,
                        );
                    }
                    return;
                }
                event.consume();
                self.typeahead(character.to_string(), source);
            }
            _ => {}
        }
    }

    /// 指针按下-抬起合成的 click。单击按修饰键选择并把焦点落到行；双击
    /// （宿主提供的 click count ≥ 2）再切换展开，与键盘策略一致。
    pub(crate) fn handle_click(&self, event: &mut ClickEvent, index: usize) {
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        if slot.disabled || slot.is_status() {
            return;
        }
        let key = slot.key.clone();
        let modifiers = event.modifiers();
        let click_count = event.click_count();
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        if self.apply_selection(
            SelectionEvent::Pointer { key, modifiers },
            ChangeReason::ItemPress,
            source,
        ) {
            self.focus_node(index);
        }
        if click_count >= 2 && self.slots[index].has_children() {
            let expanded = self.is_expanded(index);
            self.set_expanded(index, !expanded, ChangeReason::ItemPress, source);
        }
    }

    /// 复选框的指针点击：只切换勾选，不移动选择。
    pub(crate) fn handle_check_click(&self, event: &mut ClickEvent, index: usize) {
        event.consume();
        if self.slots.get(index).is_none_or(|slot| slot.disabled) {
            return;
        }
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        self.toggle_check(index, source);
        self.focus_node(index);
    }

    /// 辅助技术写入：`Expanded` 显式设置展开值，`Selected` 选择/取消，
    /// `Toggle` 切换可勾选节点的勾选。
    pub(crate) fn handle_change(&self, event: &mut ChangeEvent, index: usize) {
        let source = Some(ChangeSource::of_input(event.source(), None));
        match event.subject() {
            ChangeSubject::Expanded => {
                event.consume();
                let expanded = event.proposed();
                self.set_expanded(index, expanded, ChangeReason::ItemPress, source);
            }
            ChangeSubject::Selected => {
                event.consume();
                if self
                    .slots
                    .get(index)
                    .is_none_or(|slot| slot.disabled || slot.is_status())
                {
                    return;
                }
                let key = self.slots[index].key.clone();
                if event.proposed() {
                    let committed = if self.multiple {
                        if !self.model.borrow().is_selected(&key) {
                            self.apply_selection(
                                SelectionEvent::Toggle(key),
                                ChangeReason::ItemPress,
                                source,
                            )
                        } else {
                            true
                        }
                    } else {
                        self.apply_selection(
                            SelectionEvent::Replace(key),
                            ChangeReason::ItemPress,
                            source,
                        )
                    };
                    if committed {
                        self.reveal_node(index);
                    }
                } else if self.model.borrow().is_selected(&key) {
                    if self.multiple {
                        self.apply_selection(
                            SelectionEvent::Toggle(key),
                            ChangeReason::ItemPress,
                            source,
                        );
                    } else {
                        self.apply_selection(
                            SelectionEvent::Clear,
                            ChangeReason::ItemPress,
                            source,
                        );
                    }
                }
            }
            ChangeSubject::Toggle => {
                event.consume();
                if self.slots.get(index).is_some_and(|slot| slot.checkable) {
                    self.set_check(index, event.proposed(), source);
                }
            }
        }
    }

    /// 行获得焦点：记住 roving 位置与选择模型的 active，不改变选择。
    pub(crate) fn handle_focus(&self, _event: &mut FocusEvent, index: usize) {
        if self
            .slots
            .get(index)
            .is_none_or(|slot| slot.disabled || slot.is_status())
        {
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

    /// 切换一个可勾选节点的完整状态。
    ///
    /// 选中/部分选中都变成取消，未选中变成选中；选中时子树全部选中，
    /// 取消时子树全部取消。输出重新按可勾选子树派生，因此祖先在部分
    /// 选中时自动移出已勾选值。
    fn toggle_check(&self, index: usize, source: Option<ChangeSource>) {
        if self
            .slots
            .get(index)
            .is_none_or(|slot| !slot.checkable || slot.disabled || slot.is_status())
        {
            return;
        }
        let state = self.checked_state.get();
        let desired = !state.checked.contains(&self.slots[index].key);
        self.set_check(index, desired, source);
    }

    /// 显式设置勾选值（复选框点击、Space 与辅助技术 Toggle）。
    fn set_check(&self, index: usize, checked: bool, source: Option<ChangeSource>) {
        if self
            .slots
            .get(index)
            .is_none_or(|slot| !slot.checkable || slot.disabled || slot.is_status())
        {
            return;
        }
        let before = self.checked_state.get();
        // 切换以“已勾选的叶子”为原始值：父键在派生里只表示“子树全选”，
        // 如果把它留在原始值里，取消任一子节点都会被父键重新级联选中。
        // 从叶子出发重新派生能得到与当前显示相同的状态，再施加这次切换。
        let mut raw: BTreeSet<String> = self
            .check_plan
            .nodes
            .iter()
            .filter(|node| {
                self.check_plan.children[**node].is_empty()
                    && before.checked.contains(&self.slots[**node].key)
            })
            .map(|node| self.slots[*node].key.clone())
            .collect();
        let keys: Vec<String> = std::iter::once(index)
            .chain(self.check_plan.subtree_of(index).iter().copied())
            .map(|node| self.slots[node].key.clone())
            .collect();
        for key in keys {
            if checked {
                raw.insert(key);
            } else {
                raw.remove(&key);
            }
        }
        let next = derive_checked(
            &self.slots,
            &self.check_plan,
            &raw.into_iter().collect::<Vec<_>>(),
        );
        let proposal = next.checked_order;
        if proposal == before.checked_order {
            return;
        }
        let reason = ChangeReason::ItemPress;
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        self.on_check.call(proposal.clone(), details.clone());
        if details.is_canceled() {
            return;
        }
        if !self.checked.is_controlled() {
            self.checked_projection.set(proposal);
        }
    }
}

/// 可见行中的业务行（去掉加载/错误状态行）。
///
/// roving 位置与选择模型下标都针对这份列表；渲染仍按完整可见行迭代。
fn interactive_rows(slots: &[NodeSlot], visible: &VisibleRows) -> Vec<usize> {
    visible
        .order
        .iter()
        .copied()
        .filter(|node| !slots[*node].is_status())
        .collect()
}

/// 选择模型项：只包含可见的业务行；加载状态行不可选。
fn selection_items(slots: &[NodeSlot], visible: &VisibleRows) -> Vec<SelectionItem<String>> {
    visible
        .order
        .iter()
        .filter(|node| !slots[**node].is_status())
        .map(|node| {
            let slot = &slots[*node];
            SelectionItem::with_disabled(slot.key.clone(), slot.disabled)
        })
        .collect()
}

/// 可见行中第一条启用的业务行。
fn first_enabled(slots: &[NodeSlot], visible: &VisibleRows) -> Option<usize> {
    visible
        .order
        .iter()
        .copied()
        .find(|node| !slots[*node].disabled && !slots[*node].is_status())
}

#[cfg(test)]
mod tests {
    use super::{CheckPlan, CheckState, VisibleRows, build, derive_checked, normalize_expanded};
    use crate::tree::node::{TreeChildren, TreeNode};
    use std::collections::BTreeSet;

    fn build_default(nodes: Vec<TreeNode>) -> Vec<super::NodeSlot> {
        build(nodes, "Loading…", "Failed").expect("valid tree").0
    }

    fn checked_keys(slots: &[super::NodeSlot], raw: &[&str]) -> CheckState {
        let plan = CheckPlan::derive(slots);
        let raw: Vec<String> = raw.iter().map(|key| (*key).to_owned()).collect();
        derive_checked(slots, &plan, &raw)
    }

    fn checkable_sample() -> Vec<TreeNode> {
        vec![TreeNode::new("root", "Root").checkable(true).children([
            TreeNode::new("a", "A").checkable(true),
            TreeNode::new("group", "Group").checkable(true).children([
                TreeNode::new("b", "B").checkable(true),
                TreeNode::new("c", "C").checkable(true),
            ]),
            TreeNode::new("plain", "Plain"),
        ])]
    }

    #[test]
    fn checking_a_parent_cascades_and_unchecking_a_child_makes_it_partial() {
        let slots = build_default(checkable_sample());
        let state = checked_keys(&slots, &["root"]);
        assert_eq!(
            state.checked_order,
            ["root", "a", "group", "b", "c"],
            "a parent key cascades down and derives fully checked ancestors"
        );
        assert!(state.indeterminate.is_empty());

        let state = checked_keys(&slots, &["a", "b"]);
        assert_eq!(
            state.checked_order,
            ["a", "b"],
            "the parent and group leave the checked set"
        );
        assert_eq!(
            state.indeterminate.iter().cloned().collect::<Vec<_>>(),
            ["group", "root"]
        );

        let state = checked_keys(&slots, &["b"]);
        assert_eq!(state.checked_order, ["b"]);
        assert_eq!(
            state.indeterminate.iter().cloned().collect::<Vec<_>>(),
            ["group", "root"]
        );
    }

    #[test]
    fn unchecked_leaves_and_non_checkable_nodes_do_not_participate() {
        let slots = build_default(checkable_sample());
        let state = checked_keys(&slots, &["plain", "missing"]);
        assert!(state.checked.is_empty());
        assert!(state.indeterminate.is_empty());
    }

    #[test]
    fn lazy_children_mount_loading_and_error_status_rows() {
        let nodes = vec![
            TreeNode::new("loading", "Loading").lazy(TreeChildren::Loading),
            TreeNode::new("failed", "Failed").lazy(TreeChildren::Failed(String::new())),
            TreeNode::new("ready", "Ready").lazy(vec![TreeNode::new("child", "Child")]),
        ];
        let (slots, index) = build(nodes, "Please wait", "Broken").expect("valid lazy tree");
        let loading = index["loading"];
        assert_eq!(slots[loading].children.len(), 1);
        let status = slots[loading].children[0];
        assert!(slots[status].is_status());
        assert_eq!(slots[status].label, "Please wait");
        assert!(slots[status].disabled);
        let failed = index["failed"];
        assert_eq!(slots[slots[failed].children[0]].label, "Broken");
        let ready = index["ready"];
        assert_eq!(slots[ready].children.len(), 1);
        assert!(!slots[slots[ready].children[0]].is_status());

        let expanded = BTreeSet::from([String::from("loading")]);
        let visible = VisibleRows::derive(&slots, &expanded);
        assert_eq!(
            visible.order.len(),
            4,
            "loading adds its status row to the three roots"
        );
        assert_eq!(
            slots[visible.order[1]].label, "Please wait",
            "the status row follows its owner in pre-order"
        );
    }

    #[test]
    fn deep_lazy_chains_build_without_recursion() {
        const DEPTH: usize = 2_000;
        let mut chain = TreeNode::new(format!("n{}", DEPTH - 1), format!("N{DEPTH}"));
        for index in (0..DEPTH - 1).rev() {
            chain = TreeNode::new(format!("n{index}"), format!("N{}", index + 1)).child(chain);
        }
        let (slots, _) = build(vec![chain], "Loading…", "Failed").expect("valid chain");
        assert_eq!(slots.len(), DEPTH);
    }

    #[test]
    fn expansion_normalization_drops_status_and_leaf_keys() {
        let slots = build_default(vec![
            TreeNode::new("a", "A").child(TreeNode::new("a1", "A1")),
            TreeNode::new("b", "B"),
        ]);
        let expandable: BTreeSet<String> = slots
            .iter()
            .filter(|slot| slot.has_children())
            .map(|slot| slot.key.clone())
            .collect();
        let normalized = normalize_expanded(
            vec![String::from("a"), String::from("a"), String::new()],
            &expandable,
        );
        assert_eq!(normalized, BTreeSet::from([String::from("a")]));
    }
}
