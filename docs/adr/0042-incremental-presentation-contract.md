---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0078, 0094]
---

# 增量呈现契约：快照结构共享、保留布局与 damage

## 背景

[ADR-0026](0026-published-presentation-updates-and-deltas.md) 固定了 `PresentationUpdate`、`PresentationDelta` 与 renderer `applied_revision` 的发布/应用协议，并把持久化快照、增量布局与 damage 留作同一决策的后续。当前实现仍然：

- 每次发布都从已提交树整树收集快照节点，重新分配元素与文本的子序列；
- 每次场景构建都新建 Taffy 树并重排整棵树；
- 每帧绘制都重新编码所有可见元素的背景、边框、文本与装饰。

[响应式与呈现](../internals/响应式与呈现.md)与[性能门禁](../internals/性能门禁.md)记录了这一现状，但没有固定目标契约、失效规则与计数口径。本 ADR 补齐这部分，使后续实现不需要重新决定架构。

本 ADR 是目标契约；`accepted` 不表示增量行为已经落地。实现完成前，当前行为仍是全量重建，当前页与门禁不得据此宣称增量成本。

## 决策

### 1. 快照跨 revision 结构共享

**共享单位是不可变子树。** `SnapshotRoot` 仍是每树一个 `Arc` 数据根；元素载荷、文本载荷与子节点序列都经 `Arc` 句柄共享。元素节点的子节点改为不可变持久序列：替换一个子节点只复制该子节点所在的块与从最近共享块到根的路径，不复制未变化的兄弟子树，也不复制整段兄弟列表。块大小与分支因子是实现细节，不进入契约。

- **节点载荷按节点整体替换。** attrs、styles、edit、semantics 任一变化都产生该元素的新载荷；文本节点以 `Arc<str>` 共享内容，文本变化只替换该文本节点与祖先路径。路径复制只复制小节点头与 `Arc` 句柄，不深拷贝未变化节点的内容。
- **身份。** `PresentationKey` 是跨 revision 的缓存键，由 `NodeRef` 的槽位与 generation 派生；`NodeId` 仍是元素公开身份。结构节点在快照中透明，不产生 key。槽位复用推进 generation，旧 key 不会命中新节点；构建不得重新编号存活节点。
- **公共读取面。** 元素的有序子节点仍是可观察契约，但不再承诺连续切片：`SnapshotElement` 提供子节点数量与按序迭代，`SnapshotText::text()` 仍返回 `&str`。全部消费方在同一实现改动内迁移，不保留第二套访问器。`SnapshotNode` 的公开枚举形状、节点查询与相等语义不变。
- **构建输入。** 路径复制消费 flush 的已提交变更集：本 turn 应用的绑定 part（文本、属性、样式）、本地编辑与复选状态、结构挂载/卸载/重排、焦点、外观与行带。结构节点的变化归属于最近的快照父元素；根级结构变化标记根序列。构建器不重新求值绑定、不执行用户闭包、不遍历整棵树寻找变化。
- **基线与断档。** 每树保留 last built root 作为路径复制基线；`published` 是上次成功发布的根。隐藏窗口不构建快照；show 后的首次构建是完整根；revision 未变时重复读取复用同一 `Arc`。变更集缺失、不完整，或与上次构建的 revision 无法对应时，构建完整根，并发布 `delta: None`。
- **delta 由构建直接产出。** 路径复制过程记录 changed、inserted、removed、removed_subtrees 与 layout_roots，不再在构建后对两棵根做全树比较。公共语义仍按 ADR-0026：`from_revision` 是上次成功发布的 revision，`to_revision` 与新快照一致，`changed` 含祖先路径；根 key 序列变化或无法安全累计时发布完整根。renderer 的 `applied_revision` 与断档回退规则不变。
- **相等性与回收。** `PresentationSnapshot` 的相等性保持 `Arc::ptr_eq` → revision → 内容回退；共享不改变相等语义。旧根在最后一个引用释放后回收；runtime 侧每树只保留构建基线与发布基线，不保留 revision 历史。

### 2. 保留布局与脏子树重排

**所有权。** runtime 不持有几何；`zenui-render` 提供按树保留的布局状态，宿主为每个窗口树持有一份，随窗口树建立和释放。文本 shaping 缓存已经存在并保持现状，本契约不重新定义它的键与淘汰策略。

- **键与布局输入。** 保留树按 `PresentationKey` 索引，保存解析后的布局样式、子序与上次布局。viewport 尺寸、窗口 scale、text scale 与字体资产代际是布局输入，不是节点键的一部分。
- **delta 映射。** `layout_roots` 是脏集合的最上层；`changed` 中改变布局输入的节点、`inserted` 子树根与 `removed_subtrees` 与之合并。每个 `layout_roots` 的 key 直接定位保留 Taffy 节点并标记其子树为脏；`removed_subtrees` 先从保留树移除，再让父节点重排。renderer 不得从 `changed` 另造一套祖先前缀规则。节点变脏当且仅当：解析后的布局样式变化（属性、class/inline 声明、条件、外观）、显示文本变化、直接子序变化、后代变脏（祖先路径）、布局输入变化。
- **重排范围。** 对每个脏子树根重排；父容器与因 flex 规则位移的兄弟按实际成本重算；未脏子树复用上次布局。不宣称单节点 O(1)。
- **不使布局失效的输入。** 滚动偏移只改变应用偏移与发射几何，布局使用未平移内容坐标（[ADR-0010](0010-scroll-is-presentation-state.md)）；hover/press/focus 路径只重新解析受影响节点的样式，布局输入不变则不弄脏 Taffy 节点；外观/主题只弄脏实际改变布局输入的节点，只改颜色的外观切换必须零重排；delta 的焦点/外观/行带标志本身不重排，行带变化经 spacer 与行节点进入脏集合；设备丢失与恢复不清除 CPU 布局，恢复后按 [ADR-0017](0017-device-loss-recovery.md) 以最新快照重建场景，布局只在输入变化时重排。`SceneKey`/`env_generation` 或交互代际的变化本身不是布局失效条件；保留布局按上述实际布局输入比较。
- **全量重建。** 下列情况丢弃保留布局并全量重建，且必须计入 `layout_full_rebuilds`：
  1. 该树没有保留状态（首帧、重新显示）；
  2. 更新没有 delta、delta 与快照不同代，或与已应用 revision 断档；
  3. 根 key 序列变化，或任一 delta key 无法在保留树与快照之间映射；
  4. viewport 尺寸或窗口 scale 变化；
  5. text scale 或字体资产代际变化；
  6. 应用 delta 时出现内部不一致的防御性回退。
- **场景发射不变。** `Scene` 仍发射全部已提交元素的几何，作为命中、caret、UIA 边界与显露的单一几何。保留布局减少重排，不缩短 `SceneElement` 列表；绘制工作量由绘制记录与 damage 计量。

### 3. damage 与绘制记录

damage 在三个层次上分工：场景构建**计算**它，绘制记录构建**消费**它，宿主重绘调度**使用**它。

- **场景构建计算 damage。** 比较本次发射的几何与视觉状态和已应用的上一份场景，产出逻辑像素矩形集合。矩形取变化元素旧矩形与新矩形的并集，并包含被推挤的兄弟、caret/selection/preedit、滚动条，以及消失元素需要清除的区域。
- **绘制记录构建消费 damage。** 绘制记录按元素（含装饰与滚动条）保留；只重建与 damage 相交的记录，未相交记录复用。滚动不重写记录坐标：记录使用未平移内容坐标，绘制时应用一个偏移（ADR-0010）。
- **宿主使用 damage 调度重绘。** 宿主据此决定是否重绘与重绘区域（例如 `InvalidateRect`），不实现像素合成，也不把 damage 传给 GPU present。
- **flip-model swapchain 每次呈现仍是完整帧。** 本契约不承诺局部 GPU 呈现、back buffer 内容保留、DWM dirty rect 或跨帧像素复用；damage 只界定 CPU 场景发射、绘制记录重建与宿主重绘调度的工作范围。完整帧始终从保留记录重建，画面正确性不依赖上一帧内容。
- **整帧回退。** 首帧、窗口尺寸或 scale 变化、外观/高对比度调色板变化、设备创建或恢复、damage 不完整或无法用矩形完整表达、内部不一致时，按整个客户区重绘。回退必须保守，不得留下旧像素。
- **damage 不是公共契约。** 它不进入快照或 `PresentationDelta`，UIA 与测试不消费它。renderer 可以按后端能力忽略部分 damage 直接整帧编码，但最终画面必须相同。
- **正确性要求。** damage 必须覆盖所有像素变化（保守超集）；过大的 damage 只损失性能，不损失正确性。

### 4. 计数与门禁

计数与时间分开：

- **计数**是确定性的、机器无关的整数。写入 `bench/baselines/<bench>.json` 的 `limits` 后，在任何 runner 上都强制；超过上限即失败，计数失败不重试。
- **时间**只在固定 `perf-windows` runner、相同 fingerprint 与 release profile 上强制，沿用现有 10% 警告、15% 失败与时钟归一化；其他 runner 只报告趋势。本 ADR 不承诺任何绝对时间数字。

新增计数：

| 计数 | 语义 |
|---|---|
| `snapshot_nodes_copied` | 本次发布路径复制新分配的元素与文本节点数；发布完整根时记全部节点。 |
| `snapshot_subtrees_reused` | 本次构建以共享引用挂接、未复制的子树数；用于趋势与 soak，不作为上限。 |
| `layout_nodes_recomputed` | 本次场景构建实际重算几何的保留布局节点数；全量重建时记全部节点。 |
| `layout_full_rebuilds` | 本次场景构建丢弃保留布局、全量重建的次数，0 或 1。 |
| `paint_elements_rebuilt` | 本帧重建绘制记录的元素数（含装饰与滚动条所属元素）。 |
| `damage_elements` | 与 damage 矩形相交的已发射元素数。 |
| `damage_area` | damage 矩形并集的面积，单位逻辑 px²，饱和 `u64`。 |

现有计数语义不变：`snapshot_roots_built`、`snapshot_nodes_rebuilt`、`scene_builds`、`scene_elements`、`layout_roots`、`delta_full_roots`。`snapshot_nodes_rebuilt` 仍表示 delta 范围（changed + inserted），不等于路径复制成本；成本由 `snapshot_nodes_copied` 计量。

实现落地时，下列负载把新计数写入基线并作为硬上限：

| 负载 | 新计数上限（语义） |
|---|---|
| `intent_noop`、`signal_equal_write` | 七项全部为 0。 |
| `toggle_row_10k` | copied ≤ 该行子树 + 祖先路径；recomputed ≤ 该行子树 + 祖先；full rebuilds 为 0；paint rebuilt ≤ 该行与祖先；damage 覆盖该行与被推挤的兄弟。 |
| `typing_10k` | copied ≤ 编辑器 + 祖先路径；recomputed ≤ 编辑器子树 + 祖先；full rebuilds 为 0；paint rebuilt ≤ 编辑器与祖先；damage 覆盖编辑器。 |
| `scroll_10k_within_row` | runtime turn 为 0；copied、recomputed、full rebuilds 为 0；damage ≤ viewport；paint rebuilt 不超过可见元素。 |
| `scroll_10k_cross_row` | copied ≤ 变更行与 spacer + 祖先路径；recomputed ≤ For 子树 + 祖先；full rebuilds 为 0；damage ≤ viewport。 |
| `theme_switch` | copied 为 0（外观是根字段）；recomputed 与 full rebuilds 为 0；paint rebuilt 为可见元素；damage ≤ viewport。 |
| `multi_window_3` | 未变化窗口的全部新计数为 0。 |
| `memory_soak` | 继续使用 storage 高水位；快照共享由对象生命周期测试断言旧根可回收、root 数量不随 churn 增长。 |

等价性与正确性门禁在所有平台运行，不依赖固定 runner：

- **快照对拍。** 差分 oracle 对随机序列比较路径复制快照与全量构建快照：节点 key、文本、属性、样式、编辑状态、语义、子序、焦点、外观与行带一致；delta 与全量比较的结果一致。
- **场景对拍。** 增量场景与使用全新布局状态的全量构建比较：元素集合、矩形、视觉、解析样式、文本 run、装饰、行带与滚动条一致。
- **damage 覆盖。** 任一元素、装饰或滚动条的绘制状态或几何变化时，旧矩形与新矩形都进入 damage；整窗读回与全量重绘一致。
- 超过计数上限、delta 漏项或 damage 漏覆盖均为失败；完整回退允许，但必须计数，不能被测试当作通过。

## 非目标

- **UIA 不做增量。** UIA 继续从快照与场景派生整树，并比较相邻两次发布（[ADR-0012](0012-uia-derived-tree-and-action-queue.md)）；delta 不供 UIA，UIA 没有 `applied_revision`。
- **不做局部 GPU 呈现。** 不承诺 swapchain 内容保留、DWM dirty rect 或跨帧像素复用；damage 只覆盖 CPU 侧工作范围。
- **不重新定义文本 shaping 缓存。** 它已经是保留缓存；本契约只要求文本变化的叶子进入布局脏集合。
- **不新增第二棵可修改界面树。** 快照始终不可变、可丢弃；renderer 不做快照 diff。
- **不宣称每变化 O(1)。** 路径复制按变化节点、祖先路径与受影响的兄弟块计费；布局可能推动兄弟；damage 可能很大。
- **不承诺快照序列化或跨进程持久化。**

## 后果

- **内存。** 快照存活量 = 构建基线 + 发布基线 + 每个消费者已应用根 + 在途构建。未变化子树共享，per-turn 不保留历史。`Arc` 头与块指针是共享成本；路径复制按变化节点、祖先路径与受影响的兄弟块分配，不是按整树。
- **复杂度与失效模式。** 正确性取决于已提交变更集的完整性；漏标脏会产生过期画面。差分 oracle、delta 对拍与 damage 覆盖测试是防线。无法证明安全时允许全量重建，但必须计数并在门禁中可见。
- **renderer 状态。** 每窗口的保留布局与绘制记录属于宿主与 renderer，不属于 runtime；`zenui-presentation` 不携带几何或缓存。窗口关闭释放对应状态；设备丢失不改变所有权，ADR-0017 的重建规则不变。
- **公共 API。** 子节点访问从连续切片改为有序迭代是 Tier 2 变更，随实现同一改动迁移全部消费方；不新增第二套访问器。`PresentationSnapshot`、`PresentationDelta` 与 `PresentationUpdate` 的发布语义不变。
- **分阶段落地。** 快照路径复制、保留布局、damage 绘制各自携带自己的计数与等价性测试；未落地阶段的计数不得提前写入基线或宣称。实现完成前，当前页继续描述全量重建。

## 考虑过的选项

- **renderer 侧 diff 快照。** 会为每个消费者建立第二套变化解释与结构比较权威，违反 ADR-0026 与单向呈现管线。拒绝。
- **delta 携带旧值与父链。** 复制快照数据、放大 payload，并让消费者观察到根与 delta 的陈旧混合。拒绝。
- **只保留布局，不做快照共享。** 每次提交仍按整树重新分配快照，`snapshot_nodes_copied` 无法收敛，收益被构建成本抵消。拒绝。
- **每个元素用 `Arc<Vec<SnapshotNode>>` 复制子列表。** 实现简单，但宽父节点的每次子变化都复制整段兄弟列表，成本随 fanout 增长。拒绝，采用持久分块序列。
- **只以平均帧时间衡量增量。** 机器相关且掩盖最坏情况；计数优先，时间只在固定 runner 上作为回归信号。拒绝。
