---
status: accepted
date: 2026-12-27
supersedes: [0036, 0037]
---

# 响应式内核 2.0：6 态 Push-Pull、Tarjan 原子 SCC 与安全 SoA 存储

## 背景

ZenUI 1.0 的响应式图以每节点 `dirty` 布尔标志、`dirty_memos` 队列、`BTreeMap<DepKey, BTreeSet<u32>>` 反向边表与 `MemoCell(48 B)` + `Rc<dyn Any>` 装箱缓存实现。随着批量组件与动态图场景进入验证，旧实现暴露出结构性瓶颈与正确性天花板：

1. **正确性边界在环路、非追踪读取与毒化恢复下耦合爆炸**：允许环内节点经 `try_get` 捕获 `GraphCycle` 并提交兜底值破坏求值顺序无关性（输出依赖槽位 ID 与队列弹出序），进而引发跨波次乒乓、无环图在 panic-before-read 后的误报 `GraphCycle`，以及 `RefMut<State>` 借用内同步执行用户 `PartialEq::eq` 与 `Drop` 的重入风险。
2. **热路径时间与空间复杂度失控**：`DepKey` 因 `FieldKey` 膨胀至 40 B；干净 `Memo::get` 每次执行上游 DFS，读取 $N$ 层链退化为 $\Theta(N^2)$；`settle_memos` 的 `next_dirty_live_memo_fast` 扫描队列并反向 DFS，在存在 quarantine 时退化为全树扫描；10k 行共享信号挂载、卸载与等值写入均存在 $O(N^2)$ / $O(N)$ 扫描与数万次堆分配；每次 memo 重算产生多次 `Rc`/`Box`/`Vec` 堆分配。
3. **公共读 API 存在语义分裂**：`Memo::try_get` 与 `Read::read_tracked` 在毒化且保留旧值时静默回退旧缓存，迫使安全门控引入临时过渡方法；`Read::try_get` 别名静默走非追踪 `read_once()` 形成误用陷阱；`Signal::with` 底层仍克隆值，`Memo` 缺少零拷贝 `with`，`Read<T>` 按值消费导致下游大量 `.clone()`。

## 决策

部分取代 [ADR-0036](0036-user-closure-panic-containment.md)（将 `Memo::try_get` 统一为严格 Outcome-as-a-Value 语义，保留 `last_good` 仅服务 `Memo::get` 回退、绑定旧值保留与差分 oracle 合同）并部分取代 [ADR-0037](0037-data-positions-read-sources-and-once.md)（移除 `Read::try_get` 非追踪别名，将 `Read<T>` 读取方法改为 `&self` 借用读并明确追踪与 `once` 语义），在 `zenui-runtime`（保持 `#![forbid(unsafe_code)]`，零新增第三方 crate 依赖）落地响应式内核 2.0：

### 1. 五条全局不变量

设 $\mathcal{S}$ 为非 Memo 源集合（`Signal`、`Field`、`Rows`、`Appearance`、`SubtreeStructure`、`Projection`），$\mathcal{M}$ 为 Memo 槽位集合。每个 Memo 具有 6 个运行时状态：静默态 `{Clean, Check, Dirty}` 与执行态 `{Verifying, Evaluating, SccPending}`；并与结果类别 `MemoOutcome ∈ {Uninit, Value, Panicked, Cycle}`、保留值 `last_good: ValueSlot` 及双 64-bit 版本 `(outcome_rev, value_rev)` 正交分离：

- **`I-STATE`（脏态单调性，零例外）**：任意静默点，对每条活跃依赖边 $(d, r) \in \text{deps}(u)$（$d \in \mathcal{M}$）：
  1. `state(d) ∈ {Check, Dirty} => state(u) ∈ {Check, Dirty}`；
  2. `state(d) ∈ {Check, Dirty} ∧ outcome(u) == Cycle => state(u) == Dirty`；
  3. 逆否：`state(u) == Clean => ∀(d, r) ∈ deps(u)` 均存活、若为 Memo 则为 `Clean`，且 `dep_ver(d) == r`。
- **`I-CONSUMER`（消费根闭性）**：任意静默点，对任意 `state(w) != Clean` 的 Memo，`w` 的全部已挂载 UI 绑定都在 `dirty_{value,structure}_nodes` 中，全部存活选择器都在持久化去重队列 `State::dirty_selectors` 中。
- **`I-TARJAN`（严格 Tarjan-Verify 分离）**：`Verifying` 帧永不入 `scc_stack` 且无 `dfs_index`/`lowlink`；`Evaluating` 帧同时入 `Stack` 与 `scc_stack` 并分配严格单调 `dfs_index`；`lowlink` 仅在从命中锚点到栈顶全部为连续追踪 `Evaluating` 帧时更新；每个 `SccPending` 项满足 `lowlink < dfs_index` 且存在全追踪路径通向活跃祖先。
- **`I-REV`（版本单射性）**：`outcome_rev` 在任何可观测结果跃迁（`Uninit -> *`、值改变、`Value <-> Panicked <-> Cycle`）时严格递增，驱动 `Check` 校验、`ReadSlot::change_epoch` 与严格读恢复；`value_rev` 严格仅在 `Value` 真实值变化时递增，驱动编辑器谱系观测、选择器同步游标与 `visible_writes`。非 Memo 源版本号来自单调 `u64` 分配器，永不归零。
- **`I-LINK`（零 ABA 链接回收）**：
  - `L1`：重算或中止仅在 `M` 退出 `Evaluating` 时摘除 `L.sub == M` 的 `Link32`，永不修改外层 `Verifying` 帧正在遍历的依赖游标。
  - `L2`：`pending_disposals` 与 `pending_value_drops` 仅在 `Stack.is_empty()` 时在 `disposing += 1` 保护下于借用之外排空。

### 2. 核心转移协议与原子 SCC 语义

1. **`PushInvalidate(key, exclude)`**：直接订阅者由 `Clean` 转 `Dirty`（`Check -> Dirty` 立即截断），多跳下游由 `Clean` 转 `Check`（若 `outcome == Cycle` 则转 `Dirty`），遇非 `Clean` 立即截断；同步标脏直接 UI 消费者与存活选择器。
2. **迭代 `Verify` 与显式 `base_depth`**：单次解析记录 `base_depth = Stack.len()`，在显式栈循环内按 `Link32` 首次读取序逐边校验 `(d, seen_ver)`，任意深度无环 `Check` 链消耗 $O(1)$ Rust 栈帧；全部匹配直接翻回 `Clean`（零重算），任一失配升级为 `Evaluating`。
3. **统一 4 级活跃栈命中规则**（退出优先级严格偏序 `transient > abort_to > escalate_to_eval`）：
   - Priority 1（跨非追踪 `try_get_once()` 边界或命中已污染祖先）：标 `Stack[b0..=top]` 为 `transient`，退出时原子执行 `scc_stack.drain(scc_pos..)` 并恢复各自 `pre_state`，零提交、零毒化；
   - Priority 2（叶子 `!track` 窥视）：不记依赖、不改 `lowlink`、不污染外层，直接返回 `Err(GraphCycle)`；
   - Priority 3（活跃区间含 `Verifying` 帧）：取最外层 `v_first` 置 `escalate_to_eval`，区间内层设 `abort_to = min(cur, v_first)` 并原子回滚至 `v_first` 升级重算；
   - Priority 4（纯连续追踪 `Evaluating` 区间）：更新 `lowlink`、记录依赖或 `self_cycle`，返回 `Err(GraphCycle)`。
4. **原子 `SettleSCC(S)`（ID 顺序无关）**：当 `Evaluating` 根满足 `lowlink == dfs_index` 且形成非平凡强连通分量（成员数 `> 1` 或 `self_cycle`）时，一次性弹出整个分量 `S`：Pass 1a 统一置 `Clean(Cycle)`、保留 `last_good`、仅对新入环成员递增 `outcome_rev`（永不递增 `value_rev`）；Pass 1b 从新 `outcome_rev` 同步写入全部 `Link32` 保持强连通性；Pass 2 仅对状态变化的成员执行 `PushInvalidate(Memo(u), exclude = S)`。环内成员在任意 ID 与求值顺序下均确定性收敛为 `Clean(Cycle)`；环外包装节点（例如安全门控 `BoolProp`）可合法捕获 `Err(GraphCycle)` 并提交干净兜底值，断环或源释放后同 turn 自动恢复。
5. **借用外 `PartialEq::eq` 与 `T::clone()`**：所有 `Boxed(Rc<dyn Any>)` 类型的等价比较在释放 `RefCell<State>` 后以 `in_eq` 与 `read_only` 守卫执行 `catch_panic`；`Signal::set` 与 `Memo` 读取均在借用外完成用户 `PartialEq::eq`、`T::clone()` 与 `PendingDrop` 析构；内联值类型走零分配、无重入快速路径。
6. **Panic-Before-Read 的 Clean-Frontier Lifting**：无环 `Eval` 在未捕获任何存活依赖前 panic 时，从旧 `Link32` 剔除自身、已释放、活跃栈与环边，并将 `Check | Dirty` 依赖沿前向边提升至非 Memo 源与 `Clean` Memo 前沿采样当前版本，结算为 `Clean(Panicked)`，维持 `I-STATE` 与 `I-CONSUMER` 零例外成立。
7. **3 阶段原子批释放**：在 `Stack.is_empty()` 且 `disposing += 1` 下，Pass 1 批量标 `disposed` 并退役节点；Pass 2 对所有已释放源执行 `PushInvalidate` 与 `detach_source_consumers`（确保破环 SCC 全部存活成员标 `Dirty`）；Pass 3 以 $O(\text{deg})$ 摘除链表并回收槽位与延迟析构对象。

### 3. Root-Driven Flush、真惰性字段驻留与 Zero-Take Phase 2

1. **彻底移除旧轮询与补丁模块**：删除 `signal_cycle.rs`、`dirty_memos` 队列、`next_dirty_live_memo_fast`、`memo_reaches_live_consumer`、`flush_inv_walk_consumers`、`wave_settled_memos`、`wave_cycle_roots`、`settle_post_quarantine_selectors` 与生产期 `live_memo_set` 全树扫描（仅保留 `#[cfg(feature = "test-support")]` 适配 `oracle.rs`）。
2. **Global $O(\text{dirty-roots})$ Step 1 + $O(\text{depth})$ `QuarantineCtx`**：Step 1 先运行持久化原地分区的 `State::dirty_selectors` 波次（`SelectorCell::last_synced_value_rev: Option<u64>`），再从非 quarantine 的 `dirty_structure_nodes` 与 `dirty_value_nodes` 根拉取结算，随后执行全局 `take_flush_faults()?`（保持 `StructureWriteRejected → Context → Write → Creation` 优先级与多树错误序）。`QuarantineCtx` 按 `for_row_owners` 与 `node_owners` 以 $O(\text{depth})$ 在消费根拦截，永不阻断外部共享 memo。
3. **Zero-Take 非破坏性 Phase 2**：消除 `refresh_value_nodes` 中的 `take_tree`、`ShowPayloadGuard` 与 `ForPayloadGuard` 破坏性移出，使 `ElementRef::compare_document_order` 在整个值阶段直接观测已提交挂载树。
4. **真惰性 `FieldDepEntry` 驻留**：`write_epochs` / `field_writes` 仅对已存在观察者（订阅边、绑定消费者或编辑器消费者）的 `CompactFieldKey` 驻留，未观察字段不分配条目；行删除在值阶段后按 `by_row` 归零并在无剩余引用时回收槽位。

### 4. 100% Safe Rust SoA 数据布局与公共 SDK 统一

- **零 `unsafe`、零新增外部依赖**：所有紧凑结构置于 `crates/runtime/src/reactive/`，使用内置确定性 FxHash 散列器与侵入式链表，全部尺寸与对齐由编译期 `const assert` 锁定：
  - `CompactDep(NonZeroU32)`（4 B，`Option<CompactDep>` 同为 4 B，29-bit 索引 + 3-bit tag，`REJECTED_SOURCE` 在入口拦截）；
  - `CompactFieldKey`（16 B）与 `FieldDepEntry`（32 B）；
  - `ValueSlot`（24 B，align 8，安全枚举内联基础原语、`Color`/`Length`/`Opacity`/`Role`/`SheetRef`/`Filter`/`RowSet`、`<= 15 B` UTF-8 `ShortStr`、高频 `Option` 变体与 `Boxed(Rc<dyn Any>)`）与 `PendingDrop`（24 B，消除双重装箱，仅 `strong_count == 1` 入队）；
  - `MemoHot16`（16 B，每 64 B 缓存行 4 个节点）+ `MemoValueSlot`（32 B）+ `memo_computes`（16 B）+ `memo_consumers_head`（4 B）；
  - `SignalHot16`（16 B）+ `SignalCold`（32 B）+ `signal_consumers_head`（4 B）；
  - `Link32`（32 B，事务游标原地 diff 零分配）与 `ConsumerLink`（32 B，节点侧链表去重 + 独立稀疏 `editor_consumers` 链 + 1-bit `has_editor_consumer`）。
- **公共 SDK 统一**：
  - `Memo::try_get`、`Memo::try_get_once`、`Read::read_tracked`、`Read::read_once` 全部默认返回诚实严格 `Result<T, ReadFault>`；删除 4 个 `#[doc(hidden)]` `*_strict` 过渡方法与非追踪陷阱 `Read::try_get`；`Read<T>` 读取改为 `&self` 并提供 `Read::is_static(&self)`；取消 Tier-1 误导出的 `MemoCompute`。
  - 提供真零拷贝 `Signal::with` / `try_with`、`Memo::with` / `try_with` 与 `Signal::update`。

## 后果

- **数学正确性闭环**：干净 `Memo::get` 降为 $O(1)$；深菱形相等截断仅 1 次重算、0 堆分配；环路输出与槽位 ID、求值顺序完全无关；差分 `oracle.rs` 零改动通过，并由 2,000+ 种子随机动态图模糊与双序合流测试持续守护。
- **数量级性能与内存收益**：120Hz 原语/样式拖拽热路径实现零响应式堆分配；10k 行共享信号等值写从 $O(N)$ 降至 $O(1)$，挂载与卸载从 $O(N^2)$ 降至 $O(N)$ 且卸载零堆分配；`memory_soak` 的 `write_epochs` 条目与 `PerRowResources` 堆分配显著下降。
- **架构体量治理**：删除 `signal_cycle.rs` 并大幅瘦身 `state.rs`、`turn.rs` 与 `signal.rs`，全部内核代码维持 `#![forbid(unsafe_code)]`。
- **破坏性语义边界**：环内通过 `try_get` 捕获 `GraphCycle` 的旧测试断言不再依赖槽位 ID 顺序，统一迁移至原子 SCC 的 `Err(GraphCycle)` 契约；断言未观察字段 epoch 的内部单测对齐真惰性驻留契约。

## 考虑过的选项

- **继续在 `signal_cycle.rs` 上修补启发式状态位**：在 14 轮交叉复核中已反复被证明无法兼顾无环 panic-before-read 恢复、嵌套 `try_get_once` 事务回滚与多跳捕获环防振荡，且无法改善 $O(N^2)$ 性能与 40 B `DepKey` 膨胀。拒绝。
- **使用 `unsafe` 原始指针实现侵入式链表或 `MaybeUninit` 值槽**：违背 `zenui-runtime` `#![forbid(unsafe_code)]` 宪法，且 32-bit 索引型 arena + 安全枚举 `ValueSlot(24 B)` 在 64 位平台反而比 64-bit 裸指针链表更省缓存带宽。拒绝。
- **允许环内成员捕获 `GraphCycle` 提交干净兜底值**：已形式化证明该语义必然导致求值结果依赖入口顺序与槽位 ID，并破坏早截断与波次终止性。拒绝。
