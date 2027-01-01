---
status: superseded-in-part
date: 2026-12-01
supersedes: [0032]
superseded_by: [0105]
---

# UI crate、facade 与宏根路径

## 背景

当前 facade 只依赖 core、style、presentation、view、runtime 与 macro；没有内置 UI 组件 crate。`view!` 宏硬编码 `::zenui::...` 路径，内部 crate 只能通过 `extern crate ... as zenui` 绕过。若组件库作为外部 crate 依赖 facade，用户需要同时添加多个依赖；若把组件放进 facade，facade 不再是薄 re-export。

## 决策

- 新增两个内部实现 crate：`zenui-behavior`（状态机与命令）与 `zenui-ui`（组件）。二者 `publish = false`、doc-hidden，不直接定义公共规范路径。
- facade 依赖 `zenui-ui`，并 re-export 为 `zenui::ui`；`zenui::ui::behavior` 暴露行为层。公共规范路径只有 facade 一处。
- `zenui-ui` 不依赖 renderer、host 或平台 crate；它只依赖 core、style、presentation、view 与 runtime。组件是平台无关的，渲染仍由 snapshot 驱动。
- `view!` 与 `component` 的宏根路径可配置：内部 crate 使用同一套宏，不再需要 `extern crate ... as zenui` 别名 hack；公共用户默认仍解析到 facade。
- 更新 ARCHITECTURE、Tier 表与 `check-architecture` 的允许边：`zenui -> zenui-ui -> zenui-behavior -> runtime/contracts`，facade 仍不依赖 render、host 或 windows。
- 组件集成测试放在 facade 层的测试目标中，避免 `ui -> zenui-test -> facade -> ui` 的 dev 依赖环；行为状态机测试留在 behavior crate 内。

## 后果

- 用户只需依赖 `zenui` 即可获得完整 SDK；组件、行为与核心类型共享同一套规范路径。
- facade 的依赖数量从六个增加到七个（core、style、presentation、view、runtime、macro、ui），但仍是纯 re-export。
- 组件层使用公共 SDK 能力；缺少能力时补 SDK，不绕过 facade。
- 宏根路径配置需要更新编译失败快照、模板与内部 crate 的构建。

## 考虑过的选项

- **组件作为独立用户依赖**：架构干净，但 DX 退化为多依赖，且组件无法随 SDK 一起测试。
- **把组件直接放进 facade**：违反薄 facade 与 re-export-only 的既有不变量。
- **保留六个依赖、组件走内部路径**：组件会成为特权层，无法证明公共 SDK 足够。
