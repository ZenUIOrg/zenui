---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0104]
---

# 响应式提交管线与结构写入门

## 背景

删除行、过滤迁移、结构 factory 失败、处理器写入与文本编辑器结算都发生在同一个 turn。若 flush 顺序或写入门错误，会出现幽灵行、旧值复活或半提交的树。ADR-0027 记录槽位代际、消费者索引与 cleanup 边界，但没有记录一次 turn 究竟提交什么、按什么顺序提交。

## 决策

- 每棵树有一个类型化 `BindingTable`；`BindingSlot.current` 是最后已提交值的唯一权威，`fault` 与其并列。
- flush 顺序固定：
  1. quarantine 本帧删除的行，保留边，等结构提交确认卸载；
  2. 全局 dirty memo worklist，只求值仍被 mounted 消费者可达的 memo；
  3. 每棵树的结构触发求值、结构预挂载与提交；失败释放拟议结构，保持旧结构；
  4. binding worklist；一个 part 一个 turn 最多应用一次；
  5. 有 pending edit 或 turn epoch 的文本输入执行 lineage observe；
  6. 有界焦点结算；
  7. cleanup：先退订事件/绑定/反向边，再释放值/槽位；
  8. effective change → 每棵树独立 revision。
- 结构 staging 覆盖 `Show`/`For` factory、`mount_plan` 展开与分支预刷新。staging 内 `Signal::set`、Todo `Transaction::finish`、通用 `RowStore` 的 insert/update/remove/reorder/transaction 被拒绝；整批拟议结构不发布，模型保持 pre-write 状态（`StructureWriteRejected`）。
- `PendingChanges` 累积自上次 flush 的所有 Store 提交；删除行先 quarantine，实际退订在结构提交确认卸载之后。
- 绑定读取失败保留最后值并进入 `TurnReport.errors`；多树 flush 的每棵失败树都进入报告。失败 flush 重试不重放已记录的等值写入。
- `changed` 按已提交帧差计算；失败收尾前的本地状态不置位。
- 错误优先级为 `StructureWriteRejected → Context → Write → Creation`；内部类型不必成为公共 API。

## 后果

- 模型与挂载树在结构 staging 期间保持不变；结构失败不需要回滚已提交模型。
- 多树 flush 的错误完整报告；宿主不会因为一棵树失败而丢失其它树的诊断。
- 内存布局与消费者索引的进一步优化（`MemoDepsArena`、`EdgeArena`）不能改变本 ADR 的提交顺序与写入门。

## 考虑过的选项

- **结构 staging 内允许写**：拟议结构失败后模型已经改变，无法回滚。拒绝。
- **删除行立即退订**：结构提交失败时仍挂载的行会丢订阅。拒绝。
- **每次重算都标脏下游**：10k 行相等写入会爆炸。拒绝。
- **每个绑定一个堆节点**：内存与缓存局部性不可接受。拒绝。
