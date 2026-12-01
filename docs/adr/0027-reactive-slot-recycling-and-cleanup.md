---
status: accepted
date: 2026-11-28
---

# Signal/Memo 槽位回收、消费者索引与 owner cleanup 边界

Signal 与 Memo 的槽位在 owner 释放后必须可以复用，否则滚动、过滤和分支切换会让响应式 arena 随历史增长。本文记录 #386 落地的三项决策：槽位代际回收、来源到绑定/结构触发的消费者索引，以及把 cleanup 推迟到 `RefCell<State>` 借用之外的释放批次。

## 槽位代际与依赖键

`Signal<T>`/`Memo<T>` 句柄、`SourceRef`、`SignalCell`/`MemoCell` 都携带 32-bit generation。释放时槽位进入 free list，再次创建时 generation 递增并安装新值；generation 到 `u32::MAX` 的槽位直接退休，不回绕。读、写和 memo 就绪检查比较句柄代际：不一致按已释放拒绝，可失败读取返回 `ReadFault::Disposed`，同 owner 内的 `get` 契约 panic。旧代际命中复用槽位时记录 `RuntimeDiagnostic::StaleSource`，由下一次公开刷新的 `RefreshReport::diagnostics()` 交付。

`DepKey` 仍以槽位索引为键（`Signal(u32)`、`Memo(u32)`），不携带 generation。释放一个来源时同时完成三件事：

1. 从它作为消费者的反向表中移除自己；
2. 对每个依赖它的 memo 删除这条 `deps` 条目；
3. 对每个绑定/结构触发消费者删除其边并标脏，使下一次求值读到 `Disposed`。

这保证槽位复用时不存在仍指向旧代际的订阅边，写入新值不会失效无关 memo，旧绑定也不会读到新值。若只给 `DepKey` 加代际而不解绑，旧边仍会常驻并阻止错误命中，但会保留一份随释放历史增长的表；本实现选择强制解绑并保持键布局不变。

oracle 的独立 memo 缓存同样以 `(slot, generation)` 为键；绑定读取、坏源检查和字段写入代数都过滤代际不符的槽位。

## 消费者索引与脏节点

`State` 维护 `DepKey → Vec<ConsumerRef>` 的绑定消费者索引，以及按 `(TreeKey, NodeRef)` 的反向表。挂载文本、元素属性/样式、`Show::when`、`For` 的行集来源时登记消费者；节点随 owner 退休时删除对应边。消费边记录节点身份与种类（值绑定或结构触发），不跟随绑定槽的释放单独漂移。

来源写入、memo 失效、相等写入和字段写入尝试都会标脏对应节点：

- `dirty_value_nodes`：值阶段只对集合内节点调用 `refresh_element`/`refresh_text`，不再为每个挂载元素重建属性/样式计划；
- `dirty_structure_nodes`：结构阶段只重跑集合内的 `Show`/`For` 触发；未变脏的触发仍会下钻已挂载分支，保证独立变脏的嵌套触发被访问。

`For` 额外按 `StoreId` 登记 `DepKey::Projection`：通用 Store 的任一提交保守地重跑它的结构触发，`refresh_for` 用 `row_live` 剔除已删除行，并应用宿主行窗口。挂载编辑器与复选框即使只有静态值也标脏一次，使本地状态与绑定值完成首次对账。

值节点的 fault 会重新标脏以保持逐帧重试；结构触发的 fault/错误同样重新标脏。`memo_deps_unsettled` 使用 `State` 上的复用栈与 stamp 数组，不按调用分配集合。

相等写入不改变值代数，但文本输入的 `value` 绑定必须重新观察写入尝试以结算本地编辑。消费者因此区分普通值绑定与编辑器绑定：相等写入只标脏编辑器绑定，避免为一次相等写入把整张共享绑定表（例如 10k 行直接绑定同一 Signal）全部拉进值阶段。真实值变化仍标脏全部消费者。通用行 Store 的提交以 `Commit::updated` 报告事务开始前已存活、本次被更新过且没有在同事务内删除的行（相等写入没有净变化也算；同一事务内先插入的行只出现在 `inserted` 中）。尝试的粒度取决于来源：同一 turn 内、非 flush 的处理器写入按行记录——runtime 只为已有编辑器消费者的字段留下条目，同一行上任一字段的 `update` 都会推进该行全部已有编辑器消费者的字段尝试代数（通用行闭包不报告具体改了哪个字段，因此编辑同一行另一字段的编辑器即使字段未变也可能结算到该字段的已提交值）；过期 turn 或 flush 内提交的真实变化只按 `ChangeSet.fields` 的精确 `(RowId, FieldId)` 推进。没有编辑器消费者的字段不留条目。每份记录的 `Commit::updated` 尝试最多推进一次代数；保留到重试的 `ChangeSet.fields` 中，过期或 flush 内产生的真实变化会再次推进字段尝试代数，同一 turn、非 flush 的真实变化在重试时仍按本 turn 归属，只推进失效代数；删除行总是再次推进该行全部字段。真实值变化（`ChangeSet.fields`）不受 turn 归属限制：过期或在 flush 内产生的真实变化仍会按精确 `(RowId, FieldId)` 推进有编辑器消费者的字段尝试代数（本 turn、非 flush 的处理器写入仍按行粒度推进），已挂载编辑器因此重新观察并结算到已提交值，不会保留过期本地文本。等值写入（`Commit::updated` 中没有字段差异的行）是“处理器处理过这次编辑”的信号：同一 turn 的文本编辑派发之前先落实当时已经记录的尝试——一个 turn 至多派发一次文本编辑，处理器内再次派发的编辑排队进入新 turn——这与 Signal 在处理器内同步推进写入代数一致，`on:keydown` 在 Backspace/Delete 默认编辑之前更新同一行不会被当成这次编辑的结算；其余尝试只在记录它的 turn 的 flush step 0、且记录时不在 flush 内时推进。值阶段完成前失败的 flush 保留净变化供重试；`Commit::updated` 的等值尝试切片不重放。值阶段完成后的结构错误不保留日志：删除在该帧结算，已消费提交随即丢弃。step 0 之前结束的 turn（例如处理器 fault）、另一个 runtime 在 turn 之外观察到的提交、flush 内由 memo/工厂发起的写入、以及同 turn 更早一次 flush 遗留的等值尝试，都会在派发或下一个 step 0 直接丢弃而不推进代数，否则会越过后续编辑的派发快照，把本地文本结算回旧值。边界是 flush 先于下一个 turn：在 turn 之外直接写模型后，下一个 `begin_turn` 之前、不开启新 turn 的 `Runtime::refresh` 仍按当前 turn 应用这条尝试；外观（`set_appearance`）与窗口（`set_row_windows`）刷新会先开始新 turn，因此让这条尝试过期而不是应用它；只有留到下一个 turn 的条目才按过期处理。直接写在 turn 之外的等值尝试即使由 `Runtime::refresh` 落实，也不会结算上一 turn 遗留的本地编辑：结算信号只属于编辑所在的 turn。另一个 runtime 观察同一个 Store 时记录到自己的日志，规则相同。

## cleanup 与延迟释放

`on_cleanup(f)` 在挂载期把回调登记到当前 owner。cleanup 是用户代码，不能在 `State` 已被 `RefCell` 可变借用时执行：`Signal::get`、`Transaction::finish` 等公开入口会再次借用同一 State。因此 `dispose_owner` 只做摘除工作——标记 disposed、取走子 owner/资源/cleanup、清行带、回收元素与组件槽、从父链移除——并把 `(cleanups, resources)` 推入 `pending_disposals`。

`with_state`/`with_state_of` 在闭包返回并释放借用后调用 `drain_disposals`：

1. 批次按后序排列（子 owner 先于父 owner）；
2. `disposing` 计数加一，期间拒绝创建 Signal/Memo、写 Signal/Store；
3. 每个 owner 的回调按登记逆序执行，单条 panic 收敛为 `RuntimeDiagnostic::CleanupPanicked`，后续回调继续；
4. 全部 cleanup 结束后才释放资源（含 Signal/Memo 值与事件槽），因此回调仍能读取本 owner 与父 owner 的存活 Signal/Memo。

这一顺序也把用户 `Drop` 与 cleanup 移出了 State 借用窗口。资源释放只把用户值（Signal/Memo 值、memo 计算闭包、事件处理器、Show/For factory）从槽位取出，真正的析构在 `drain_disposals` 的同一借用之外逐个执行；单条 `Drop` panic 收敛为 `CleanupPanicked`，同批次其余值继续析构，槽位已经回到 free list。释放批次本身可以再触发新的 disposed owner（cleanup 不能写，但运行时收尾可能），drain 循环到队列为空。

可失败 API 的拒绝路径遵循同一规则：隐式/显式创建被拒绝的 Signal 值与 memo 计算闭包、`Signal::set` 被拒绝或等值写入时的传入值（等值分支还包括克隆出的当前值）、窗口处理器注册被拒绝的处理器闭包、以及 cleanup 登记被拒绝的回调，都只登记到 `pending_value_drops`；公开入口在借用结束后统一经 `drain_disposals` 的收尾析构它们。被拒绝的值因此不会在借用内运行用户 `Drop`，也不会因为 `Drop` 重入读取存活 Signal/Memo 而得到 `BorrowMutError`。

应用 owner（slot 0）不在窗口关闭时释放；`Runtime::quit` 结束会话时释放它，它的 cleanup 恰好运行一次。失败的 `setup`/根挂载把本次尝试登记的资源与 cleanup 一起交给释放批次，因此失败前登记的 cleanup 会运行并仍能读取本次尝试创建的状态。

## 备选方案

- **给 `DepKey` 加 generation**：可以检测旧边，但释放历史仍保留边与反向表，且 `DepKey` 变宽影响所有依赖表；强制解绑更小且能复用现有布局。拒绝。
- **cleanup 在 `dispose_owner` 内直接执行**：用户回调重入 runtime 会触发 `RefCell already borrowed`；除非所有 dispose 调用点都改成两阶段 API，风险高于集中到 `with_state` 边界。拒绝。
- **cleanup 在资源释放后执行**：实现简单，但回调无法读取本 owner 的存活状态，与“最后保存草稿”类用法冲突。拒绝。
- **只维护 memo 反向边，绑定继续全量扫描**：绑定计划构建是每帧主要成本之一；消费者索引不改变求值语义，却能让干净节点完全跳过。采纳。
- **结构阶段继续全量求值 `Show`/`For`**：脏集合只决定是否重跑触发，未变脏的触发仍下钻分支；这保留嵌套结构正确性，同时避免无关行集重算。采纳。

## 后果

- StorageReport 增加 free list 长度、消费者边/节点、字段写入与失效代数、owner 记录与待清理删除行（`pending_row_purges`）；`memory_soak` 与 `tests/memory.rs` 用这些计数约束 churn 后的高水位。`StorageReport` 是公开字段集合，新增 `pending_row_purges` 对按字段穷举构造或解构它的下游代码是源码级破坏；类型文档已注明，按字段读取或使用 `..Default::default()` 的代码不受影响。
- MemoryReport 增加 `signal_memo_bytes`（槽头、值估算与 memo 依赖容量）与 `owner_bytes`。值的堆字节是诊断估算：`String` 按容量、其他类型按 inline 大小，共享 `RowSet` 缓冲仍在 `rowset_bytes` 单列。
- 删除行先推进该行全部已注册字段的失效代数与写入尝试代数，再在本次 flush 的值阶段之后清除该业务键的 `field_writes` 与 `write_epochs` 条目。顺序不能颠倒：若历史在值阶段之前消失，代数回落到 0，绑定会按“没有变化”跳过求值，保留的最后值永远不会报告 `FieldMissing`。已结算的绑定与编辑器保留最后值并报告 `FieldMissing`；删除发生在编辑所在的 turn 时，该次编辑结算到最后已提交值；删除在编辑的 turn 之后才到达时，只要这次编辑仍是待结算编辑，有本地未提交编辑的编辑器就按 ADR-0019 投递滞后保留本地文本，直到卸载——删除后的永久 `MissingRow` 不是外部重置。派发记录自己所在的 turn：只有该 turn 的值阶段能把绑定代数差异当作处理器写入，编辑命令的收尾/flush 报告错误（值阶段之前或之后，包括值阶段完成后的结构错误）因此不放弃派发，之后的删除仍按投递滞后保留本地文本。处理器 panic（普通编辑路径或组合提交路径）放弃这次派发，未发布的组合提交随本地帧回滚一并放弃；处理器返回普通 `Err`（`HandlerFailed`）不放弃派发。放弃只作用于当前派发：投递滞后不再适用于它，更早的待结算编辑保留自己的投递滞后。放弃之后，删除把残留文本按外部替换处理并显示最后已提交值（该帧报告 `FieldMissing`），不会保留到卸载。
- 控件卸载、分支移除或窗口关闭移除某字段最后一个编辑器消费者时，同步回收该字段的尝试代数；该键不再有任何消费者边时也丢弃失效代数。Store 可能比控件活得久，尝试条目因此不能只靠行删除释放。
- 结构触发仍沿保留树遍历（`Show`/`For` 的已挂载分支必须下钻）；“不再重扫全部绑定”指值绑定阶段，而不是取消结构遍历。
