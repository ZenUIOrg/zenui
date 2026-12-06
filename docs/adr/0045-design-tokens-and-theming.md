---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0067, 0073]
---

# 设计 token、样式词表与主题

## 背景

当前样式词表是 18 个属性、15 个颜色角色与少量硬编码档位；圆角、间距、字号与颜色值直接写在 token 解析里。组件库需要 variant、size、状态与主题，如果继续在 class 组合里写死数值，每个组件都会复制一套视觉决定，light/dark/高对比度与自定义主题无法收敛。

## 决策

- 定义 token 类别：颜色（background、foreground、muted、border、input、primary、destructive、ring、overlay、shadow、success、warning、info）、间距、圆角、字号/字重/行高、阴影、动效时长/曲线与 z 层级。
- class 词表映射到 token，而不是写死数值；主题提供 token 值。light、dark、高对比度与自定义主题是同一套 token 的不同取值。
- 扩展类型化样式属性：min/max 宽高、position/inset、align-self、flex 增长/收缩（`flex-1` 使用零基期）、outline、shadow、transform、text-align、line-height、per-side border。
- 文本与绘制词汇补齐 truncate/ellipsis、line-clamp、text-decoration、letter-spacing、word-break 与 border style；grid 与尺寸条件由 ADR-0060 固定。
- 扩展状态条件：open、selected、highlighted、invalid、indeterminate、readonly、placeholder、drag-over。
- 组件 variant 与 size 是 Rust props，映射到 token 化的静态 class 组合；不解析运行时 class 字符串，不引入 CSS 引擎、selector 或插件系统。
- 迁移采用 expand–contract：先加 token 与主题，再迁移词表/调色板，最后删除硬编码值。

## 后果

- 组件与主题共享同一套词汇；新增组件不再复制颜色和尺寸常量。
- 公共样式 API 发生破坏性变更；pre-1.0 内完成，并更新编译失败快照、指南与主题文档。
- 高对比度与文本缩放继续由宿主输入驱动，但通过 token 解析，不在组件里分支。
- 动态值仍走 typed inline style；class 仍是编译期封闭词表。

## 考虑过的选项

- **继续硬编码 utility 值**：组件 variant 无法复用，主题只能靠替换调色板。
- **引入 CSS 引擎或运行时字符串**：与愿景的封闭词汇和可检查性冲突。
- **每个组件自带一套颜色常量**：无法保证 light/dark/高对比度一致。
