//! overlay 生命周期事实：锚点订阅、场景读数去重、窗口隐藏/关闭交付。
//!
//! 事实通道只输送“已经发生”的状态：宿主从一份成功提交的场景取样锚点
//! 可见性；runtime 在 hide/最终关闭时拥有窗口事实。两者都不进入普通输入
//! 路由，不经过 hidden/disabled/inert 门，也没有 `consume`/`prevent_default`。
//! 每个批次是独立的 Event turn：安装接收者 owner、在 State 借用之外运行槽、
//! 一次 flush，并把失败收集为报告而不是回滚已经生效的事实。

use super::input::{FactInvocation, FactPayload, invoke_fact_event};
use super::*;
use zenui_style::vocabulary::Intrinsic;

/// 一条事实接收槽的失败记录。
///
/// `receiver` 是实际运行的接收元素；flush 失败等没有单一接收者的错误为
/// `None`。事实动作本身已经生效，其他独立接收者继续收到同一事实。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FactFailure {
    receiver: Option<NodeId>,
    error: TurnError,
}

impl FactFailure {
    pub(crate) const fn new(receiver: Option<NodeId>, error: TurnError) -> Self {
        Self { receiver, error }
    }

    /// 失败所属的接收元素；没有单一接收者时为 `None`。
    pub const fn receiver(&self) -> Option<NodeId> {
        self.receiver
    }

    /// 原始 turn 错误。
    pub const fn error(&self) -> &TurnError {
        &self.error
    }
}

impl fmt::Display for FactFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.receiver {
            Some(receiver) => write!(f, "overlay fact receiver {receiver:?}: {}", self.error),
            None => write!(f, "overlay fact batch: {}", self.error),
        }
    }
}

impl std::error::Error for FactFailure {}

/// 受控打开来源观察回调；与登记表共享同一份闭包。
type ObservationCallback = Rc<RefCell<dyn FnMut(bool)>>;
/// 只读阶段冻结的一次观察候选。
type ObservationCandidate = (
    TreeSlot,
    u64,
    Read<bool>,
    Option<bool>,
    bool,
    ObservationCallback,
);
/// 一次已确认存活的观察交付。
type ObservationDelivery = (TreeSlot, u64, ObservationCallback, bool);

/// 一个已登记锚点接收根的只读订阅描述。
///
/// 宿主按它枚举“接收根 + 已提交关系”，用自己的场景查询锚点后，把读数经
/// [`Runtime::dispatch_anchor_facts`] 交回 runtime。`anchor` 为 `None` 表示
/// 首次尚未绑定或关系已经失效；`relation_revision` 是事实身份的一部分。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AnchorFactSubscription {
    tree: FactTree,
    receiver: NodeId,
    anchor: Option<NodeId>,
    relation_revision: u64,
}

impl AnchorFactSubscription {
    /// 订阅所属的已提交树。
    pub const fn tree(self) -> FactTree {
        self.tree
    }

    /// 接收事实的元素。
    pub const fn receiver(self) -> NodeId {
        self.receiver
    }

    /// 当前已解析的锚点；关系失效或尚未绑定时为 `None`。
    pub const fn anchor(self) -> Option<NodeId> {
        self.anchor
    }

    /// 关系修订；与事实载荷中的值必须一致才会被接纳。
    pub const fn relation_revision(self) -> u64 {
        self.relation_revision
    }
}

/// 宿主交回的一次锚点可见性读数。
///
/// 读数来自一份成功提交的场景；`scene_sequence` 是 `Scene::sequence()`。
/// runtime 重验接收者、关系修订与场景序号后交付，旧场景或旧关系被丢弃。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AnchorFact {
    receiver: NodeId,
    anchor: NodeId,
    relation_revision: u64,
    scene_sequence: u64,
    visible: bool,
}

impl AnchorFact {
    /// 构造一条读数；宿主只提交最新成功场景的结果。
    pub const fn new(
        receiver: NodeId,
        anchor: NodeId,
        relation_revision: u64,
        scene_sequence: u64,
        visible: bool,
    ) -> Self {
        Self {
            receiver,
            anchor,
            relation_revision,
            scene_sequence,
            visible,
        }
    }

    /// 接收事实的元素。
    pub const fn receiver(self) -> NodeId {
        self.receiver
    }

    /// 实际查询的锚点。
    pub const fn anchor(self) -> NodeId {
        self.anchor
    }

    /// 读数对应的关系修订。
    pub const fn relation_revision(self) -> u64 {
        self.relation_revision
    }

    /// 读数来自的场景发布序号。
    pub const fn scene_sequence(self) -> u64 {
        self.scene_sequence
    }

    /// 锚点是否可见。
    pub const fn visible(self) -> bool {
        self.visible
    }
}

/// 受控打开来源的提交观察登记句柄。
///
/// 句柄只标识一次登记；owner 释放、树卸载或窗口关闭后，请求变成无操作。
/// [`OpenObservation::request`] 让下一次观察结算即使值相等也交付一次，供
/// 显式打开意图与控制器 `sync()` 使用，不直接改写状态机。
pub struct OpenObservation {
    runtime: u32,
    tree: TreeSlot,
    id: u64,
    state: Rc<RefCell<State>>,
}

impl OpenObservation {
    pub(crate) const fn new(
        runtime: u32,
        tree: TreeSlot,
        id: u64,
        state: Rc<RefCell<State>>,
    ) -> Self {
        Self {
            runtime,
            tree,
            id,
            state,
        }
    }

    /// 所属 runtime；其他 runtime 的句柄不命中本登记。
    pub const fn runtime_id(&self) -> u32 {
        self.runtime
    }

    /// 登记是否仍存活。
    pub fn is_live(&self) -> bool {
        self.state
            .try_borrow()
            .is_ok_and(|state| state.observation_is_live(self.tree, self.id))
    }

    /// 请求一次重新观察；即使来源值没变，下一次结算也交付一次。
    pub fn request(&self) -> bool {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return false;
        };
        state.request_observation(self.tree, self.id)
    }
}

impl fmt::Debug for OpenObservation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenObservation")
            .field("runtime", &self.runtime)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// 一次锚点事实派发。
enum AnchorDelivery {
    Visible {
        tree: FactTree,
        receiver: NodeId,
        anchor: NodeId,
        revision: u64,
        sequence: u64,
        visible: bool,
    },
    Lost {
        tree: FactTree,
        receiver: NodeId,
        anchor: NodeId,
        revision: u64,
    },
}

/// 一次成功派发后要写回的去重游标；预算推迟的条目保留原游标，下一次
/// 宿主结算可以重试。
enum AnchorLedgerUpdate {
    Lost,
    Visible {
        revision: u64,
        sequence: u64,
        visible: bool,
    },
}

/// 窗口生命周期事实种类。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WindowFactKind {
    Hidden,
    Closed,
}

impl WindowFactKind {
    const fn event_kind(self) -> EventKind {
        match self {
            Self::Hidden => EventKind::WindowHidden,
            Self::Closed => EventKind::WindowClosed,
        }
    }

    fn payload(self, tree: FactTree, receiver: NodeId) -> FactPayload {
        match self {
            Self::Hidden => FactPayload::WindowHidden(WindowHiddenEvent::new(tree, receiver)),
            Self::Closed => FactPayload::WindowClosed(WindowClosedEvent::new(tree, receiver)),
        }
    }
}

/// 锚点事实槽名；没有登记这两个槽时返回 `None`。
pub(super) fn anchor_fact_slot(event_kinds: &[EventKind]) -> Option<&'static str> {
    event_kinds.iter().find_map(|kind| match kind {
        EventKind::AnchorVisibility => Some("anchorvisibility"),
        EventKind::AnchorLost => Some("anchorlost"),
        _ => None,
    })
}

/// 元素计划声明的 anchor 关系目标；没有关系时返回 `None`。
pub(super) fn anchor_relation_ref(plan: &zenui_view::ElementPlan) -> Option<ElementRefId> {
    plan.attrs.iter().find_map(|attr| match attr {
        Attr::Semantics {
            key: AttrKey::Anchor,
            value: SemanticsValue::Relations(references),
        } => references.first().copied(),
        _ => None,
    })
}

/// 锚点事实槽的位置错误；合法位置返回 `None`。
///
/// 窗口框架、虚拟锚点与普通元素都不静默忽略，也不在挂载后再失败。
pub(super) fn anchor_fact_slot_reason(
    plan: &zenui_view::ElementPlan,
    slot: &'static str,
) -> Option<(&'static str, &'static str)> {
    let reason = if plan.intrinsic != Some(Intrinsic::Overlay) {
        Some("anchor facts require an `overlay` element")
    } else if plan_has_window_frame(plan) {
        Some("a window-framed overlay has no anchor facts")
    } else if plan_has_virtual_anchor(plan) {
        Some("a virtual anchor point has no anchor facts")
    } else if !plan_has_anchor_relation(plan) {
        Some("the overlay root must declare an element `anchor` relation")
    } else {
        None
    };
    reason.map(|reason| (slot, reason))
}

fn plan_has_window_frame(plan: &zenui_view::ElementPlan) -> bool {
    plan.attrs
        .iter()
        .any(|attr| matches!(attr, Attr::Value { name: "frame", .. }))
}

fn plan_has_virtual_anchor(plan: &zenui_view::ElementPlan) -> bool {
    plan.attrs.iter().any(|attr| {
        matches!(
            attr,
            Attr::Value {
                name: "anchor-x" | "anchor-y",
                ..
            }
        )
    })
}

fn plan_has_anchor_relation(plan: &zenui_view::ElementPlan) -> bool {
    plan.attrs.iter().any(|attr| {
        matches!(
            attr,
            Attr::Semantics {
                key: AttrKey::Anchor,
                value: SemanticsValue::Relations(references),
            } if !references.is_empty()
        )
    })
}

/// 锚定 overlay 必须同时声明锚点可见性与锚点丢失事实槽。
///
/// 返回缺失的槽名与固定原因；窗口框架、虚拟锚点与普通元素没有这项要求。
/// `anchor-facts="none"` 是显式 opt-out，只接受静态文本 `none`；动态值或
/// 其它值在挂载时拒绝，避免“看起来 opt-out、实际仍要求槽位”的歧义。
pub(super) fn missing_anchor_fact_slots(
    plan: &zenui_view::ElementPlan,
    has_visibility: bool,
    has_lost: bool,
) -> Option<(&'static str, &'static str)> {
    if plan.intrinsic != Some(Intrinsic::Overlay)
        || plan_has_window_frame(plan)
        || plan_has_virtual_anchor(plan)
        || !plan_has_anchor_relation(plan)
    {
        return None;
    }
    match anchor_facts_opt_out(plan) {
        Ok(true) => None,
        Ok(false) if !has_visibility => Some((
            "anchorvisibility",
            "an anchored overlay must declare both anchor fact slots; add `on:anchorvisibility` and `on:anchorlost`, or opt out with `anchor-facts=\"none\"`",
        )),
        Ok(false) if !has_lost => Some((
            "anchorlost",
            "an anchored overlay must declare both anchor fact slots; add `on:anchorvisibility` and `on:anchorlost`, or opt out with `anchor-facts=\"none\"`",
        )),
        Ok(false) => None,
        Err((slot, reason)) => Some((slot, reason)),
    }
}

/// 挂载期的全部元素事实槽校验。
///
/// 位置错误优先于漏接：非法位置报告 `FactSlot`，锚定 overlay 缺少必需槽
/// 报告 `MissingFactSlots`；`on:enterfinished` / `on:exitfinished` 允许挂接在任意
/// Presence 或 `overlay` 元素上。
pub(super) fn validate_fact_slots(
    plan: &zenui_view::ElementPlan,
    event_kinds: &[EventKind],
) -> Result<(), MountError> {
    if let Some((slot, reason)) =
        anchor_fact_slot(event_kinds).and_then(|slot| anchor_fact_slot_reason(plan, slot))
    {
        return Err(MountError::FactSlot { slot, reason });
    }
    let has_visibility = event_kinds.contains(&EventKind::AnchorVisibility);
    let has_lost = event_kinds.contains(&EventKind::AnchorLost);
    if let Some((slot, reason)) = missing_anchor_fact_slots(plan, has_visibility, has_lost) {
        return Err(MountError::MissingFactSlots { slot, reason });
    }
    Ok(())
}

fn anchor_facts_opt_out(
    plan: &zenui_view::ElementPlan,
) -> Result<bool, (&'static str, &'static str)> {
    for attr in &plan.attrs {
        let Attr::Value {
            name: "anchor-facts",
            value,
            ..
        } = attr
        else {
            continue;
        };
        let AttrValue::Text(zenui_view::Read::Static(value)) = value else {
            return Err((
                "anchor-facts",
                "`anchor-facts` must be the static text `none`",
            ));
        };
        if value == "none" {
            return Ok(true);
        }
        return Err(("anchor-facts", "`anchor-facts` only accepts `none`"));
    }
    Ok(false)
}

impl State {
    /// 可见且没有待决关闭的窗口才接收输入；终止阶段也不再接受输入。
    pub(crate) fn window_accepts_input(&self, key: &'static str) -> bool {
        self.window_is_visible(key)
            && !self.close_epochs.contains_key(key)
            && !self.terminating_windows.contains(key)
    }

    /// 为一次成功挂载登记锚点接收根。
    pub(super) fn register_anchor_receiver(
        &mut self,
        tree: TreeSlot,
        element: NodeRef,
        anchor_ref: ElementRefId,
    ) {
        self.anchor_receivers
            .entry(tree)
            .or_default()
            .push(AnchorReceiver {
                element,
                anchor_ref,
                anchor: None,
                revision: 0,
                ever_bound: false,
                lost: false,
                lost_delivered: false,
                last_delivered: None,
                last_scene: 0,
            });
    }

    /// 为一次成功挂载登记窗口事实接收者。
    ///
    /// 登记身份是节点而非槽位：不同树的槽位编号会复用，只有节点代际
    /// 能保证一次卸载不会影响另一棵树上的同号元素。
    pub(super) fn register_window_receiver(&mut self, tree: TreeSlot, element: NodeRef) {
        let entries = self.window_receivers.entry(tree).or_default();
        if !entries.contains(&element) {
            entries.push(element);
        }
    }

    /// 元素卸载时移除它的全部事实登记；槽位复用不会继承旧订阅。
    pub(super) fn remove_fact_receivers(&mut self, element: NodeRef) {
        for receivers in self.anchor_receivers.values_mut() {
            receivers.retain(|receiver| receiver.element != element);
        }
        self.anchor_receivers
            .retain(|_, receivers| !receivers.is_empty());
        for receivers in self.window_receivers.values_mut() {
            receivers.retain(|registered| *registered != element);
        }
        self.window_receivers
            .retain(|_, receivers| !receivers.is_empty());
    }

    /// 重新解析全部锚点关系并推进修订。
    ///
    /// 只在已提交关系建立、解绑或改向时推进；同一目标的重复场景不改变
    /// 修订，也不会重置去重游标。调用发生在场景事实查询的读阶段。
    pub(super) fn refresh_anchor_relations(&mut self) {
        let tree_slots: Vec<TreeSlot> = self.anchor_receivers.keys().copied().collect();
        for tree in tree_slots {
            let Some(mut receivers) = self.anchor_receivers.remove(&tree) else {
                continue;
            };
            for receiver in &mut receivers {
                let Some(element) = self.element_slot_for_node(receiver.element) else {
                    continue;
                };
                let current = self
                    .relation_target_in_tree(receiver.anchor_ref, element)
                    .map(NodeId::node);
                match (receiver.anchor, current) {
                    (None, None) => {}
                    (None, Some(target)) => {
                        receiver.anchor = Some(target);
                        receiver.ever_bound = true;
                        receiver.revision = self.next_relation_revision;
                        self.next_relation_revision = self.next_relation_revision.saturating_add(1);
                        receiver.last_delivered = None;
                        receiver.last_scene = 0;
                        receiver.lost = false;
                        receiver.lost_delivered = false;
                    }
                    (Some(previous), Some(target)) if previous == target => {}
                    (Some(_), Some(target)) => {
                        receiver.anchor = Some(target);
                        receiver.ever_bound = true;
                        receiver.revision = self.next_relation_revision;
                        self.next_relation_revision = self.next_relation_revision.saturating_add(1);
                        receiver.last_delivered = None;
                        receiver.last_scene = 0;
                        receiver.lost = false;
                        receiver.lost_delivered = false;
                    }
                    (Some(_), None) => {
                        // 丢失只在进入失效的那一刻换修订并重新开放一次性
                        // 通知；之后每次刷新都仍是“已丢失”，不能再次交付。
                        if !receiver.lost {
                            receiver.lost = true;
                            receiver.revision = self.next_relation_revision;
                            self.next_relation_revision =
                                self.next_relation_revision.saturating_add(1);
                            receiver.lost_delivered = false;
                        }
                    }
                }
            }
            self.anchor_receivers.insert(tree, receivers);
        }
    }

    /// 元素 NodeRef 对应的元素槽位；身份不匹配（槽位复用）返回 `None`。
    pub(super) fn element_slot_for_node(&self, node: NodeRef) -> Option<usize> {
        let id = NodeId::mint(self.id, node);
        self.element_for_node(id).ok()
    }

    /// 登记一个受控打开来源的观察；只在挂载树上下文内允许。
    pub(crate) fn register_open_observation(
        &mut self,
        owner: u32,
        read: Read<bool>,
        callback: Rc<RefCell<dyn FnMut(bool)>>,
    ) -> Result<(TreeSlot, u64), CreationError> {
        if !self
            .owners
            .get(&owner)
            .is_some_and(|record| !record.disposed)
        {
            return Err(CreationError::StaleOwner);
        }
        // 根 factory 在树上下文建立之前运行；组件 setup 里的登记仍属于即将
        // 挂载的根树。窗口 factory 已由树上下文给出具体 activation。
        let tree = self.building_tree.unwrap_or(TreeSlot::Root);
        let id = self.next_observation;
        self.next_observation = id.saturating_add(1);
        self.observations
            .entry(tree)
            .or_default()
            .push(OpenObservationEntry {
                id,
                owner,
                read,
                last: None,
                fault: None,
                dirty: true,
                callback,
            });
        if let Some(record) = self.owners.get_mut(&owner) {
            record.resources.push(Resource::Observation(tree, id));
        }
        Ok((tree, id))
    }

    pub(super) fn observation_is_live(&self, tree: TreeSlot, id: u64) -> bool {
        self.observations
            .get(&tree)
            .is_some_and(|entries| entries.iter().any(|entry| entry.id == id))
    }

    /// 在调用观察回调前消费待交付标记。
    ///
    /// 先清 `dirty` 再由回调执行；回调内再次 `request()` 会把标记重新
    /// 置真，下一次结算仍交付。
    pub(super) fn prepare_observation_delivery(&mut self, tree: TreeSlot, id: u64) -> bool {
        let Some(entry) = self
            .observations
            .get_mut(&tree)
            .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
        else {
            return false;
        };
        entry.dirty = false;
        true
    }

    /// 回调已经运行（即使 panic）后推进值游标；`dirty` 保持回调内的结果。
    pub(super) fn commit_observation_delivery(&mut self, tree: TreeSlot, id: u64, value: bool) {
        if let Some(entry) = self
            .observations
            .get_mut(&tree)
            .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
        {
            entry.last = Some(value);
        }
    }

    /// 预算推迟一次观察交付：保留值游标并保证下一轮重新收集。
    pub(super) fn defer_observation_delivery(&mut self, tree: TreeSlot, id: u64) {
        if let Some(entry) = self
            .observations
            .get_mut(&tree)
            .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
        {
            entry.dirty = true;
        }
    }

    pub(super) fn request_observation(&mut self, tree: TreeSlot, id: u64) -> bool {
        let Some(entries) = self.observations.get_mut(&tree) else {
            return false;
        };
        let Some(entry) = entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        entry.dirty = true;
        true
    }

    /// 移除一个 owner 的全部观察登记；owner 释放与 cleanup 时调用。
    pub(super) fn remove_owner_observations(&mut self, owner: u32) {
        for entries in self.observations.values_mut() {
            entries.retain(|entry| entry.owner != owner);
        }
        self.observations.retain(|_, entries| !entries.is_empty());
    }
}

/// 一棵树的事实身份；根树携带挂载代际。
fn fact_tree(state: &State, tree: TreeSlot) -> FactTree {
    match tree {
        TreeSlot::Root => FactTree::Root {
            runtime: state.id,
            generation: state.root_generation,
        },
        TreeSlot::Window(key) => {
            let window = state
                .window_ctx(key)
                .expect("a live fact tree has a window activation");
            FactTree::Window(WindowTarget::new(state.id, window.activation_id()))
        }
    }
}

/// 解析宿主给出的树目标：窗口 activation 必须仍存活，根树必须已挂载。
fn resolve_fact_tree(state: &State, window: Option<WindowCtx>) -> Result<TreeSlot, WindowError> {
    match window {
        Some(window) => {
            if window.runtime_id() != state.id {
                return Err(WindowError::WrongRuntime);
            }
            if !state.window_live_in_tree(window) {
                return Err(WindowError::Stale);
            }
            Ok(TreeSlot::Window(window.key()))
        }
        None => {
            if state.trees.contains_key(&TreeSlot::Root) {
                Ok(TreeSlot::Root)
            } else {
                Err(WindowError::State("no committed headless root is mounted"))
            }
        }
    }
}

/// 按逻辑子树后序收集窗口事实接收者；子组件先于祖先收尾。
fn collect_window_receivers(
    state: &State,
    nodes: &[MountedNode],
    registered: &BTreeSet<NodeRef>,
    kind: EventKind,
    out: &mut Vec<(usize, NodeId)>,
) {
    for node in nodes {
        match node {
            MountedNode::Element(slot) => {
                collect_window_receivers(
                    state,
                    &state.elements[*slot].children,
                    registered,
                    kind,
                    out,
                );
                if registered.contains(&state.elements[*slot].id.node())
                    && state.has_event(*slot, kind)
                {
                    out.push((*slot, state.elements[*slot].id));
                }
            }
            MountedNode::Component(id) => {
                collect_window_receivers(
                    state,
                    &state.components[*id].children,
                    registered,
                    kind,
                    out,
                );
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_window_receivers(state, &branch.children, registered, kind, out);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for id in &for_node.order {
                    if let Some(item) = for_node.items.get(id) {
                        collect_window_receivers(state, &item.children, registered, kind, out);
                    }
                }
            }
            MountedNode::Text(_) => {}
        }
    }
}

impl Runtime {
    /// headless 根树当前是否挂载。
    ///
    /// 目录窗口树不满足这个条件；宿主与嵌入方用它决定是否需要为根树构建
    /// 场景或交付根事实。
    pub fn root_mounted(&self) -> bool {
        self.state.borrow().trees.contains_key(&TreeSlot::Root)
    }

    /// 当前已提交的窗口树或 headless 根树的已提交事实接收者。
    ///
    /// 返回的锚点关系已经按最新已提交绑定解析；`anchor == None` 表示尚未
    /// 绑定或已失效，宿主不需要为它查询场景。窗口关闭或 activation 过期
    /// 返回 [`WindowError::Stale`]，外部 runtime 返回
    /// [`WindowError::WrongRuntime`]。
    ///
    /// # Errors
    ///
    /// 窗口目标失效或没有已提交根树时返回窗口入口错误。
    pub fn anchor_fact_subscriptions(
        &mut self,
        window: Option<WindowCtx>,
    ) -> Result<Vec<AnchorFactSubscription>, WindowError> {
        let state = self.state.clone();
        context::install(&state, || {
            let tree = resolve_fact_tree(&state.borrow(), window)?;
            with_state(State::refresh_anchor_relations);
            let borrowed = state.borrow();
            let tree_id = fact_tree(&borrowed, tree);
            let receivers = borrowed
                .anchor_receivers
                .get(&tree)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            Ok(receivers
                .iter()
                .filter_map(|receiver| {
                    borrowed.element_slot_for_node(receiver.element)?;
                    let receiver_id = NodeId::mint(borrowed.id, receiver.element);
                    let anchor = if receiver.lost {
                        None
                    } else {
                        receiver
                            .anchor
                            .map(|anchor| NodeId::mint(borrowed.id, anchor))
                    };
                    Some(AnchorFactSubscription {
                        tree: tree_id,
                        receiver: receiver_id,
                        anchor,
                        relation_revision: receiver.revision,
                    })
                })
                .collect())
        })
    }

    /// 交付一批宿主取样得到的锚点可见性读数。
    ///
    /// 这是宿主驱动的独立 Event turn：读数先按接收者、关系修订与场景序号
    /// 重验；旧树、旧 activation、失效节点、已变化关系与旧场景被丢弃，
    /// 同一关系同一值的重复读数只更新接纳序号，不重复调用处理器。一次
    /// 读数变化同时覆盖该接收者的最后一个未交付值。
    ///
    /// 关系失效（曾经绑定、现在解析不到锚点）在这里合成 `AnchorLost`，
    /// 每个失效关系恰好一次；它不是几何不可见。
    ///
    /// # Errors
    ///
    /// 窗口目标失效或没有已提交根树时返回窗口入口错误。单条读数被拒绝
    /// 不是入口错误，处理器与 flush 失败进入返回的报告。
    pub fn dispatch_anchor_facts(
        &mut self,
        window: Option<WindowCtx>,
        facts: &[AnchorFact],
    ) -> Result<TurnReport, WindowError> {
        let state = self.state.clone();
        context::install(&state, || {
            let tree = resolve_fact_tree(&state.borrow(), window)?;
            with_state(State::refresh_anchor_relations);
            let mut deliveries = Vec::new();
            let mut ledger = Vec::new();
            {
                let mut borrowed = state.borrow_mut();
                let Some(mut receivers) = borrowed.anchor_receivers.remove(&tree) else {
                    return Ok(TurnReport::default());
                };
                let runtime_id = borrowed.id;
                let tree_id = fact_tree(&borrowed, tree);
                let mut by_receiver: BTreeMap<NodeRef, AnchorFact> = BTreeMap::new();
                for fact in facts {
                    by_receiver.insert(fact.receiver.node(), *fact);
                }
                for receiver in receivers.iter_mut() {
                    let node = receiver.element;
                    if borrowed.element_slot_for_node(node).is_none() {
                        continue;
                    }
                    if receiver.lost && !receiver.lost_delivered {
                        if let Some(anchor) = receiver.anchor {
                            deliveries.push(AnchorDelivery::Lost {
                                tree: tree_id,
                                receiver: NodeId::mint(runtime_id, node),
                                anchor: NodeId::mint(runtime_id, anchor),
                                revision: receiver.revision,
                            });
                            ledger.push((node, AnchorLedgerUpdate::Lost));
                        } else {
                            receiver.lost_delivered = true;
                            receiver.last_delivered = None;
                        }
                        continue;
                    }
                    let Some(fact) = by_receiver.get(&node).copied() else {
                        continue;
                    };
                    let Some(current) = receiver.anchor.filter(|_| !receiver.lost) else {
                        continue;
                    };
                    if fact.anchor.node() != current || fact.relation_revision != receiver.revision
                    {
                        continue;
                    }
                    if fact.scene_sequence < receiver.last_scene {
                        continue;
                    }
                    receiver.last_scene = fact.scene_sequence;
                    if receiver.last_delivered == Some((receiver.revision, fact.visible)) {
                        continue;
                    }
                    deliveries.push(AnchorDelivery::Visible {
                        tree: tree_id,
                        receiver: NodeId::mint(runtime_id, node),
                        anchor: NodeId::mint(runtime_id, current),
                        revision: receiver.revision,
                        sequence: fact.scene_sequence,
                        visible: fact.visible,
                    });
                    ledger.push((
                        node,
                        AnchorLedgerUpdate::Visible {
                            revision: receiver.revision,
                            sequence: fact.scene_sequence,
                            visible: fact.visible,
                        },
                    ));
                }
                borrowed.anchor_receivers.insert(tree, receivers);
            }
            if deliveries.is_empty() {
                return Ok(TurnReport::default());
            }
            let (report, deferred) = self.run_anchor_fact_turn(tree, deliveries);
            // 只有真正进入处理器的条目才推进去重游标；预算推迟的条目保留
            // 原值，下一次宿主结算用同一读数重试。
            let mut borrowed = state.borrow_mut();
            if let Some(receivers) = borrowed.anchor_receivers.get_mut(&tree) {
                for (node, update) in ledger {
                    if deferred.contains(&node) {
                        continue;
                    }
                    let Some(receiver) = receivers.iter_mut().find(|entry| entry.element == node)
                    else {
                        continue;
                    };
                    match update {
                        AnchorLedgerUpdate::Lost => {
                            receiver.lost_delivered = true;
                            receiver.last_delivered = None;
                        }
                        AnchorLedgerUpdate::Visible {
                            revision,
                            sequence,
                            visible,
                        } => {
                            receiver.last_scene = sequence;
                            receiver.last_delivered = Some((revision, visible));
                        }
                    }
                }
            }
            Ok(report)
        })
    }

    /// 结算受控打开来源的提交观察，返回独立观察 turn 的合并报告。
    ///
    /// 每个登记在只读阶段取一次值；成功值变化或显式请求才进入 Event turn
    /// 调用适配器。读取失败保留上一个成功值并记入报告，不把失败当 `false`。
    /// 处理器预算耗尽的交付保留为待交付，下一轮重试；轮数有界（最多 8
    /// 轮），超过上限停止本轮、报告 [`TurnError::BudgetExceeded`]，并保留
    /// 待交付状态供下一次结算继续。
    ///
    /// # Errors
    ///
    /// 观察回调和 flush 的错误进入返回的报告；入口只在没有安装 runtime
    /// 上下文时返回错误。
    pub fn settle_observations(&mut self) -> Result<TurnReport, MountError> {
        let state = self.state.clone();
        let mut report = TurnReport::default();
        context::install(&state, || {
            const MAX_ROUNDS: usize = 8;
            for _ in 0..MAX_ROUNDS {
                let deliveries = self.collect_observation_deliveries(&mut report);
                if deliveries.is_empty() {
                    return Ok(report);
                }
                self.run_observation_batch(deliveries, &mut report);
            }
            report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
            Ok(report)
        })
    }

    /// 在只读阶段收集下一次观察交付；返回值已经确认登记与 owner 存活。
    ///
    /// 这里只决定“本轮应交付什么”，不推进 `last`/`dirty`；游标由真正
    /// 运行回调的批次提交，预算推迟时条目仍可被下一轮重新收集。
    fn collect_observation_deliveries(
        &mut self,
        report: &mut TurnReport,
    ) -> Vec<ObservationDelivery> {
        let state = self.state.clone();
        // 先只取引用与游标，避免读取 memo 时仍持有 State 的可变借用。
        let candidates: Vec<ObservationCandidate> = {
            let borrowed = state.borrow();
            let mut candidates = Vec::new();
            for (tree, entries) in &borrowed.observations {
                if !borrowed.trees.contains_key(tree) {
                    continue;
                }
                for entry in entries {
                    if !borrowed
                        .owners
                        .get(&entry.owner)
                        .is_some_and(|record| !record.disposed)
                    {
                        continue;
                    }
                    candidates.push((
                        *tree,
                        entry.id,
                        entry.read.clone(),
                        entry.last,
                        entry.dirty,
                        Rc::clone(&entry.callback),
                    ));
                }
            }
            candidates
        };
        let mut deliveries = Vec::new();
        for (tree, id, read, last, dirty, callback) in candidates {
            with_state(|state| state.phase = Phase::Memo);
            let value = read.read_once();
            with_state(|state| state.phase = Phase::Idle);
            match value {
                Ok(value) => {
                    let mut borrowed = state.borrow_mut();
                    if !borrowed.trees.contains_key(&tree) {
                        continue;
                    }
                    let Some(entry) = borrowed
                        .observations
                        .get_mut(&tree)
                        .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
                    else {
                        continue;
                    };
                    entry.fault = None;
                    let changed = last != Some(value);
                    if changed || dirty {
                        // 游标只在回调真正运行后推进；预算推迟或回调借用
                        // 失败时保留旧值，下一轮仍会重新收集。
                        deliveries.push((tree, id, Rc::clone(&callback), value));
                    }
                }
                Err(fault) => {
                    let mut borrowed = state.borrow_mut();
                    if !borrowed.trees.contains_key(&tree) {
                        continue;
                    }
                    let Some(entry) = borrowed
                        .observations
                        .get_mut(&tree)
                        .and_then(|entries| entries.iter_mut().find(|entry| entry.id == id))
                    else {
                        continue;
                    };
                    let reported = entry.fault.as_ref() != Some(&fault);
                    entry.fault = Some(fault.clone());
                    drop(borrowed);
                    if reported {
                        report.push_error(TurnError::FieldFault(fault));
                    }
                }
            }
        }
        deliveries
    }

    fn run_observation_batch(
        &mut self,
        deliveries: Vec<ObservationDelivery>,
        report: &mut TurnReport,
    ) {
        let state = self.state.clone();
        with_state(State::begin_turn);
        let _turn = TurnScopeGuard::adopt(Rc::clone(&state));
        let _phase = self.enter_event_phase();
        let mut budget_deferred = false;
        let mut pending = deliveries.into_iter();
        while let Some((tree, id, callback, value)) = pending.next() {
            let live = with_state(|state| state.observation_is_live(tree, id));
            if !live {
                continue;
            }
            if self.charge_handler() {
                // 预算耗尽：当前条目和本批剩余条目都还没有运行。保留
                // 旧值并标脏，下一轮用同一交付值重试。
                budget_deferred = true;
                with_state(|state| state.defer_observation_delivery(tree, id));
                for (tree, id, _, _) in pending.by_ref() {
                    with_state(|state| state.defer_observation_delivery(tree, id));
                }
                break;
            }
            if !with_state(|state| state.prepare_observation_delivery(tree, id)) {
                continue;
            }
            let outcome = catch_panic(|| match callback.try_borrow_mut() {
                Ok(mut callback) => {
                    callback(value);
                    true
                }
                Err(_) => false,
            });
            match outcome {
                Ok(true) => {
                    with_state(|state| state.commit_observation_delivery(tree, id, value));
                }
                Ok(false) => {
                    // 回调被自己占用时没有运行；保留游标并留给下一轮。
                    with_state(|state| state.defer_observation_delivery(tree, id));
                    break;
                }
                Err(panic) => {
                    // 回调已经进入并 panic；值游标照常推进，避免下一次
                    // 结算重复触发同一个 panic。
                    with_state(|state| state.commit_observation_delivery(tree, id, value));
                    report.push_error(TurnError::HandlerPanicked(panic));
                    break;
                }
            }
        }
        with_state(|state| {
            state.phase = Phase::Idle;
            if budget_deferred {
                // 推迟不是最终超限：只有轮数耗尽才向调用方报告。
                state.turn.budget_exceeded = false;
            }
        });
        let committed = self.finish_turn_committed(report);
        if committed {
            report.mark_changed();
        }
    }

    /// 把生命周期事实失败登记为带窗口归属的诊断。
    pub(super) fn record_fact_failures(&mut self, failures: Vec<FactFailure>) {
        for failure in failures {
            with_state(|state| {
                state.push_diagnostic(RuntimeDiagnostic::FactDeliveryFailed(failure));
            });
        }
    }

    /// 把一个成功提交场景的 overlay 动画完成读数交回 runtime。
    ///
    /// `entered` 与 `exited` 是 renderer 本帧报告完成进入/退出动画的 overlay
    /// 根。runtime 重验树/activation 与节点代际，只运行该根上的对应事实槽；
    /// 没有槽位的根跳过。事实不冒泡，不经过 hidden/disabled 输入门。
    ///
    /// # Errors
    ///
    /// 窗口目标失效或不属于本 runtime 时返回窗口入口错误。
    pub fn dispatch_overlay_motion(
        &mut self,
        window: Option<WindowCtx>,
        entered: &[NodeId],
        exited: &[NodeId],
    ) -> Result<TurnReport, WindowError> {
        let state = self.state.clone();
        context::install(&state, || {
            let tree = resolve_fact_tree(&state.borrow(), window)?;
            let mut deliveries = Vec::new();
            let mut parked_exits: Vec<(NodeId, Event)> = Vec::new();
            {
                let mut borrowed = state.borrow_mut();
                for (kind, nodes) in [
                    (EventKind::EnterFinished, entered),
                    (EventKind::ExitFinished, exited),
                ] {
                    for &node in nodes {
                        if node.runtime_id() != borrowed.id {
                            continue;
                        }
                        if let Some(slot) = borrowed.element_slot_for_node(node.node()) {
                            if borrowed.tree_for_element(slot) == Some(tree) {
                                deliveries.push((slot, node, kind));
                            }
                            continue;
                        }
                        if kind == EventKind::ExitFinished
                            && let Some(pos) = borrowed
                                .pending_exit_finished
                                .iter()
                                .position(|(id, entry)| *id == node && entry.tree == tree)
                            && let Some((_, parked)) = borrowed.pending_exit_finished.remove(pos)
                        {
                            parked_exits.push((node, parked.event));
                        }
                    }
                }
            }
            if deliveries.is_empty() && parked_exits.is_empty() {
                return Ok(TurnReport::default());
            }
            let tree_id = fact_tree(&state.borrow(), tree);
            let mut report = if deliveries.is_empty() {
                TurnReport::default()
            } else {
                self.run_overlay_motion_turn(tree_id, deliveries)
            };
            if !parked_exits.is_empty() {
                self.run_parked_exit_finished_turn(tree_id, parked_exits, &mut report);
            }
            Ok(report)
        })
    }

    /// 交付 `<Show>` / `<For>` 卸载后暂存的 `on:exitfinished` 处理器。
    fn run_parked_exit_finished_turn(
        &mut self,
        tree: FactTree,
        parked: Vec<(NodeId, Event)>,
        report: &mut TurnReport,
    ) {
        let state = self.state.clone();
        with_state(State::begin_turn);
        let _turn = TurnScopeGuard::adopt(Rc::clone(&state));
        let _phase = self.enter_event_phase();
        let _owner_guard = OwnerGuard::enter(0);
        for (node, mut event) in parked {
            let mut payload = ExitFinishedEvent::new(tree, node);
            let result = catch_panic(|| match &mut event {
                Event::ExitFinished(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            });
            match result {
                Ok(HandlerOutcome::Ok) => {}
                Ok(HandlerOutcome::Err(error)) => {
                    report.push_error(TurnError::HandlerFailed(error));
                }
                Err(panic) => report.push_error(TurnError::HandlerPanicked(panic)),
            }
            // 在 State 借用之外释放闭合事件句柄。
            drop(event);
        }
        with_state(|state| state.phase = Phase::Idle);
        self.finish_turn_committed(report);
    }

    /// 在独立 Event turn 中运行 overlay 动画完成槽。
    ///
    /// 预算耗尽时保留未运行的条目并在新 turn 重试；条目数即最大轮数。
    fn run_overlay_motion_turn(
        &mut self,
        tree: FactTree,
        mut pending: Vec<(usize, NodeId, EventKind)>,
    ) -> TurnReport {
        let state = self.state.clone();
        let mut report = TurnReport::default();
        let max_turns = pending.len();
        for _ in 0..max_turns {
            if pending.is_empty() {
                break;
            }
            with_state(State::begin_turn);
            let _turn = TurnScopeGuard::adopt(Rc::clone(&state));
            let _phase = self.enter_event_phase();
            let mut deferred = false;
            while let Some(&(slot, node, kind)) = pending.first() {
                let live = with_state(|state| {
                    state
                        .elements
                        .get(slot)
                        .is_some_and(|element| element.id == node)
                });
                if !live {
                    pending.remove(0);
                    continue;
                }
                let owner = with_state(|state| state.element_data(slot).owner);
                let _owner_guard = OwnerGuard::enter(owner);
                let Some((event_id, event)) =
                    with_state(|state| state.take_element_event(slot, kind))
                else {
                    pending.remove(0);
                    continue;
                };
                let mut payload = match kind {
                    EventKind::EnterFinished => {
                        FactPayload::EnterFinished(EnterFinishedEvent::new(tree, node))
                    }
                    EventKind::ExitFinished => {
                        FactPayload::ExitFinished(ExitFinishedEvent::new(tree, node))
                    }
                    _ => unreachable!("only overlay motion kinds are queued"),
                };
                match catch_panic(|| invoke_fact_event(event_id, event, &mut payload)) {
                    Ok(Ok(FactInvocation::Ran(HandlerOutcome::Ok))) => {
                        pending.remove(0);
                    }
                    Ok(Ok(FactInvocation::Ran(HandlerOutcome::Err(error)))) => {
                        report.push_error(TurnError::HandlerFailed(error));
                        pending.remove(0);
                    }
                    Ok(Err(panic)) | Err(panic) => {
                        report.push_error(TurnError::HandlerPanicked(panic));
                        pending.remove(0);
                    }
                    Ok(Ok(FactInvocation::Deferred)) => {
                        deferred = true;
                        break;
                    }
                }
            }
            with_state(|state| state.phase = Phase::Idle);
            self.finish_turn_committed(&mut report);
            if !deferred {
                break;
            }
        }
        if !pending.is_empty() {
            report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
        }
        report
    }

    /// 交付一个窗口生命周期事实；节点与 owner 仍存活。
    ///
    /// 按逻辑子树后序（子先于祖先）交付；每个接收者执行前重验元素身份与
    /// 槽位。接收者失败不阻止其他独立接收者；失败以诊断形式归到该窗口，
    /// 动作本身不回滚。批次按固定大小切分，每批一次 flush；预算耗尽时
    /// 当前批未运行的接收者并入下一批，批数不超过冻结集合大小。
    pub(super) fn deliver_window_fact(
        &mut self,
        tree: TreeSlot,
        kind: WindowFactKind,
    ) -> Vec<FactFailure> {
        let state = self.state.clone();
        let mut failures = Vec::new();
        context::install(&state, || {
            let receivers = {
                let borrowed = state.borrow();
                let Some(tree_data) = borrowed.trees.get(&tree) else {
                    return;
                };
                let registered: BTreeSet<NodeRef> = borrowed
                    .window_receivers
                    .get(&tree)
                    .map(|nodes| nodes.iter().copied().collect())
                    .unwrap_or_default();
                let mut ordered = Vec::new();
                collect_window_receivers(
                    &borrowed,
                    &tree_data.nodes,
                    &registered,
                    kind.event_kind(),
                    &mut ordered,
                );
                ordered
            };
            if receivers.is_empty() {
                return;
            }
            let tree_id = fact_tree(&state.borrow(), tree);
            let max_turns = receivers.len();
            let mut pending = receivers;
            for _ in 0..max_turns {
                if pending.is_empty() {
                    break;
                }
                let take = pending.len().min(256);
                let chunk: Vec<_> = pending.drain(..take).collect();
                with_state(State::begin_turn);
                let _turn = TurnScopeGuard::adopt(Rc::clone(&state));
                let _phase = self.enter_event_phase();
                let mut batch_failures = Vec::new();
                let mut retry_from = None;
                for (index, (slot, node)) in chunk.iter().enumerate() {
                    let live = with_state(|state| {
                        state
                            .elements
                            .get(*slot)
                            .is_some_and(|element| element.id == *node)
                    });
                    if !live {
                        continue;
                    }
                    let owner = with_state(|state| state.element_data(*slot).owner);
                    let _owner_guard = OwnerGuard::enter(owner);
                    let Some((event_id, event)) =
                        with_state(|state| state.take_element_event(*slot, kind.event_kind()))
                    else {
                        continue;
                    };
                    let mut payload = kind.payload(tree_id, *node);
                    match catch_panic(|| invoke_fact_event(event_id, event, &mut payload)) {
                        Ok(Ok(FactInvocation::Ran(HandlerOutcome::Ok))) => {}
                        Ok(Ok(FactInvocation::Ran(HandlerOutcome::Err(error)))) => {
                            batch_failures.push(FactFailure::new(
                                Some(*node),
                                TurnError::HandlerFailed(error),
                            ));
                        }
                        Ok(Ok(FactInvocation::Deferred)) => {
                            retry_from = Some(index);
                            break;
                        }
                        Ok(Err(panic)) | Err(panic) => batch_failures.push(FactFailure::new(
                            Some(*node),
                            TurnError::HandlerPanicked(panic),
                        )),
                    }
                }
                with_state(|state| state.phase = Phase::Idle);
                let mut report = TurnReport::default();
                self.finish_turn_committed(&mut report);
                failures.extend(batch_failures);
                for error in report.into_errors() {
                    failures.push(FactFailure::new(None, error));
                }
                // 预算推迟的条目和它后面的同批条目都还没运行；下一批
                // 从它开始，保留后序且不重复已经运行的接收者。
                if let Some(index) = retry_from {
                    pending.splice(0..0, chunk[index..].iter().copied());
                }
            }
            if !pending.is_empty() {
                failures.push(FactFailure::new(
                    None,
                    TurnError::BudgetExceeded(TurnBudget::DEFAULT),
                ));
            }
        });
        failures
    }

    fn run_anchor_fact_turn(
        &mut self,
        tree: TreeSlot,
        deliveries: Vec<AnchorDelivery>,
    ) -> (TurnReport, BTreeSet<NodeRef>) {
        let state = self.state.clone();
        let mut report = TurnReport::default();
        let mut deferred = BTreeSet::new();
        let mut budget_exhausted = false;
        context::install(&state, || {
            with_state(State::begin_turn);
            let _turn = TurnScopeGuard::adopt(Rc::clone(&state));
            let _phase = self.enter_event_phase();
            for delivery in deliveries {
                let (receiver, event_kind, mut payload) = match delivery {
                    AnchorDelivery::Visible {
                        tree,
                        receiver,
                        anchor,
                        revision,
                        sequence,
                        visible,
                    } => (
                        receiver,
                        EventKind::AnchorVisibility,
                        FactPayload::AnchorVisibility(AnchorVisibilityEvent::new(
                            tree, receiver, anchor, revision, sequence, visible,
                        )),
                    ),
                    AnchorDelivery::Lost {
                        tree,
                        receiver,
                        anchor,
                        revision,
                    } => (
                        receiver,
                        EventKind::AnchorLost,
                        FactPayload::AnchorLost(AnchorLostEvent::new(
                            tree, receiver, anchor, revision,
                        )),
                    ),
                };
                let Some((slot, owner)) = with_state(|state| {
                    let slot = state.element_for_node(receiver).ok()?;
                    let registered = state.anchor_receivers.get(&tree).is_some_and(|entries| {
                        entries.iter().any(|entry| entry.element == receiver.node())
                    });
                    if !registered {
                        return None;
                    }
                    Some((slot, state.element_data(slot).owner))
                }) else {
                    continue;
                };
                if budget_exhausted {
                    deferred.insert(receiver.node());
                    continue;
                }
                let _owner_guard = OwnerGuard::enter(owner);
                let Some((event_id, event)) =
                    with_state(|state| state.take_element_event(slot, event_kind))
                else {
                    continue;
                };
                match catch_panic(|| invoke_fact_event(event_id, event, &mut payload)) {
                    Ok(Ok(FactInvocation::Ran(HandlerOutcome::Ok))) => {}
                    Ok(Ok(FactInvocation::Ran(HandlerOutcome::Err(error)))) => {
                        report.push_error(TurnError::HandlerFailed(error))
                    }
                    Ok(Ok(FactInvocation::Deferred)) => {
                        deferred.insert(receiver.node());
                        budget_exhausted = true;
                    }
                    Ok(Err(panic)) | Err(panic) => {
                        report.push_error(TurnError::HandlerPanicked(panic))
                    }
                }
            }
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            if committed {
                report.mark_changed();
            }
        });
        (report, deferred)
    }
}
