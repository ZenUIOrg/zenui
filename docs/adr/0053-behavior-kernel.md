---
status: accepted
date: 2026-12-01
---

# 行为内核：显式状态机与命令

## 背景

组件交互如果直接写成散落的 click/keydown 闭包，焦点、selection、popup、typeahead 与拖拽逻辑会在每个组件里重复，难以组合、难以测试，也无法保证 headless 与原生宿主行为一致。vercel-labs/ui 之类 headless 行为库证明了“状态机 + 渲染适配器”的可行性，但 ZenUI 需要 Rust 的挂载一次模型与显式生命周期。

## 决策

- 每个行为是显式状态机：输入事件 → 新状态 + 一组命令；命令是类型化的（Focus、Open、Close、Select、ScrollIntoView、CapturePointer、SetTimer 等）。
- 行为不依赖 renderer、host 或平台类型；只依赖 vocabulary、ElementRef 与 clock。
- 行为通过初始化上下文获得本地 signal、owner 与 clock；卸载时 owner 统一清理订阅与定时器。
- 行为可组合：pressable、roving focus、typeahead、selection、popup/dismiss、focus trap、slider drag、field 可以组合成组件，而不互相读取内部状态。
- 时间作为事件注入：测试使用假时钟，原生宿主使用宿主时钟；行为不直接 sleep 或轮询。
- 每个行为拥有表驱动测试：状态 × 事件 → 状态/命令的显式矩阵，覆盖 disabled、边界、取消与 stale 输入。

## 后果

- 组件层是薄适配器：把命令落到 runtime 能力，把 view 事件喂给状态机。
- 行为可以 headless 重放与组合测试，不依赖窗口或 GPU。
- 新增交互先落行为，再落组件；避免在组件里写一次性逻辑。
- 状态机与命令类型是公共契约的一部分，需要文档、版本与迁移策略。

## 考虑过的选项

- **组件内闭包钩子**：实现快，但重复、不可组合、测试只能通过完整组件。
- **每组件自建状态机**：形状不一致，跨组件复用困难。
- **直接采用外部状态机库**：可以评估，但 ZenUI 需要控制事件、命令与 owner 生命周期契约，内核仍应由本仓库定义。
