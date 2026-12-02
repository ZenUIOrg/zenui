---
status: accepted
date: 2026-12-01
---

# 测试架构、预算与确定性验证

## 背景

ARCHITECTURE 不变量 10 把顶层集成测试 target 限制为 20 个（当前正好 20），并用文件行数预算约束生产代码。这个预算控制编译时间与目标爆炸，但组件库需要独立的行为、场景、UI、UIA 与视觉回归目标；把测试塞进旧 harness 会让职责与失败定位变差。

## 决策

- 测试按层分配目标：behavior 状态机、scene 几何/hit/placement、UI 公共组件 API、UIA 契约、Windows 宿主 smoke、gallery 可见验收、perf/memory。
- 更新 ARCHITECTURE 不变量 10：提高顶层 target 上限，并按层登记；文件行数预算保留，但组件文件按组件拆分，不把例外当常态。
- 验证金字塔：
  - 单元：状态机、解析器、几何；
  - property/differential：hit test 对暴力参考、focus 顺序对模型、overlay placement 对参考算法、scroll 裁剪对模型；
  - headless 集成：`zenui-test` 注入输入、结构/场景/UIA 断言；
  - 公共 API conformance：只依赖 facade 的消费者；
  - 确定性离屏回归：优先 CPU/reference 光栅化，覆盖 light/dark/高对比度/100%/150%；GPU 只做 smoke；
  - Windows 隐藏窗口 smoke 与自动化 UIA client；
  - 可见窗口、Narrator、真实 IME、DPI、高对比度人工矩阵；
  - 大列表/表格/树/overlay 的 perf 与内存门禁。
- fuzz/property harness：class 词表、语义属性、overlay placement、scroll 几何与 hit path；固定种子、最小化复现与 CI 预算。
- 旧验收记录作为基线证据保留；共享路径（输入、焦点、场景顺序、滚动、UIA）变更时做定向回归，不重跑整本人工清单。新组件各自拥有验收。
- 失败必须可定位到行为/场景/组件层；禁止用“整棵 UI snapshot 金文件”代替局部断言。

## 后果

- 测试目标增加，CI 时间上升；这是有意为之，用并行与分层抵消。
- 视觉回归有确定性基础，不依赖特定 GPU 驱动。
- 组件 Definition of Done 包含自动化与人工两部分，不能用 headless 结果冒充真实辅助技术。
- `check-architecture` 与文档需要同步新的 target 与预算。

## 考虑过的选项

- **保持 20 target 上限、复用旧 harness**：失败定位与职责混乱，测试会成为新的历史包袱。
- **只做 headless**：无法证明真实窗口、UIA COM、IME 与像素。
- **只用 GPU 金文件**：驱动/适配器差异导致不稳定，且无法在无 GPU 环境回归。
