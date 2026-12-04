---
status: accepted
date: 2026-12-04
supersedes: [0046]
---

# ElementRef 能力面收口：移除 dismiss 与 set_timer

## 背景

ADR-0046 把 `dismiss` 与 `set_timer` 列为经公共 API 暴露的组件能力。两者在元素引用层一直只是占位：实现先校验引用是否存活，然后无条件返回 `ElementRefError::Unsupported`，没有任何调用方。

- 关闭 overlay 的语义由行为层的 popup 栈拥有：栈给出 dismiss 原因、关闭顺序与焦点恢复，组件适配器把 `Close` 命令落到自己的 `open` 信号。运行时没有第二套 overlay 打开状态，元素引用层再开一条关闭路径只会与之分叉。
- 定时器与假时钟属于行为内核的 clock 契约；内核已经有注入时钟与一次性计时器。元素引用层再暴露一个 timer 入口就是第二套计时机制。

`ElementRefError::Unsupported` 也只为这两个占位而存在，移除后没有任何产生者。

## 决策

- 从 `ElementRef` 的公共面移除 `dismiss()` 与 `set_timer()`，并移除随之失去产生者的 `ElementRefError::Unsupported`。
- `Command::Dismiss` 保留在行为内核的命令词表里，目标不支持时由 `CommandTarget` 的默认实现报告 `CommandError::Unsupported(CommandKind::Dismiss)`；元素引用不再提供这条命令的实现。
- 需要 dismiss 语义的组件消费 popup 栈；需要计时器的组件消费行为内核的 clock。元素引用只提供元素身份与焦点、滚动、指针捕获、关系与窗口关闭能力。

## 后果

- 元素引用层不再有“看起来可用、调用必然失败”的能力；公共面与实际实现一致。
- 依赖 `Unsupported` 变体的调用方需要迁移；pre-1.0 内完成。
- 行为层与组件层的能力边界更清楚：overlay 生命周期归 popup 栈，计时归内核时钟。

## 不在本 ADR 的范围

应用层（不是行为组件）目前没有定时器入口：tooltip 延迟、toast 自动消失这类由行为内核的注入时钟覆盖，但应用自己的「N 毫秒后做这件事」需要应用手动推进时钟。是否补一个应用级调度能力、它与内核时钟如何共用同一个宿主时钟来源，是独立的设计问题，本 ADR 不决定。

## 考虑过的选项

- **接线到运行时**：让元素引用把 dismiss 路由到 popup 栈、让运行时提供平台中立定时器。前者需要运行时知道“哪个 popup 拥有这个元素”，那是组件适配器的映射；后者与内核时钟重复。两处都要新增第二套机制。
- **保留占位并继续返回 `Unsupported`**：公共面继续声明不存在的能力，调用方无法从类型上区分可用与不可用。
