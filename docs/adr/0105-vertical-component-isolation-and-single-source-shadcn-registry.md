---
status: accepted
date: 2027-01-01
supersedes: [0055, 0068, 0070]
---

# 全纵向逐组件隔离、单源 `shadcn` 注册表与双模式分发

## 背景

[ADR-0055](0055-ui-crate-and-facade.md) 建立了 `zenui -> zenui-ui -> zenui-behavior` 的公共组件路径，[ADR-0068](0068-shadcn-skin-crate-and-second-public-path.md) 引入了 `zenui::shadcn` 皮肤层，[ADR-0070](0070-shadcn-theme-roles-and-oklch.md) 确立了 shadcn 语义颜色与主题变量契约。但旧结构将全部行为状态机、52 个无样式原语与 27 个皮肤部件无条件打包进 `zenui` 默认依赖树：

- 只引入单个 `Button` 或纯结构 `Card` 的应用，仍需在编译期展开全部 323 个组件/行为源码文件（~117k 总行 / ~107k 非测试源码行、440 次 `recipe!`/`ui_recipe!` 宏与 462 个外层冗余同步静态量），并且无法避免把无关行为模块与同步包装引入构建图；
- `zenui-behavior` 存在 `announce <-> kernel` 循环、`zenui-ui` 存在 `field <-> form` 循环，且 `action::Button` 与旧 `Pressable` 基础设施、`control.rs` 与 `zenui-behavior/kernel` 耦合在同一模块内；
- 多套视觉风格（`nova`/`vega`/`maia`/`lyra`/`mira`）除了运行期变量驱动的 ~90% 外观差异外，仍有 ~7–10% 纯结构性尺寸/圆角/密度差异；把 5 套完整皮肤同时塞进运行期二进制会造成 5× 体积膨胀与多皮肤优先级陷阱。

## 决策

**1. 自底向上 1:1 全纵向逐组件隔离（`default = []`）**

- **解除内部环与单体耦合**：
  - `zenui-behavior` 将 `kernel/clock.rs`（`kernel-clock`）、`kernel/change.rs`（`kernel-change`）、`kernel/controller.rs`（`kernel-controller`）与 `kernel/action.rs`（`kernel-action`）解耦，打破 `announce <-> kernel` 循环，提供 27 个按需 feature（`default = []`，另含聚合特性 `all`）；
  - `zenui-ui` 抽离零 `zenui-behavior` 依赖的 `prop.rs`（`_prop`）、`announce_sink.rs`（行为无关运行期礼貌播报回调槽）与 `form_bridge.rs`（`_form-bridge`）打破 `field <-> form` 循环；将纯无样式 `action::Button`、无样式 `feedback::{Separator, Avatar, Progress}` 与旧版 `action/legacy`、`feedback/{image,meter}` 拆离；移除 `ui_recipe!` 内外冗余 `OnceLock`/`LazyLock` 包装（消除 462 个多余同步静态量：180 处 `LazyLock::new`、1 处 `OnceLock::new` 与 281 处 `ui_recipe!` 外层 `OnceLock`）；将 `zenui-behavior` 设为可选依赖，提供 52 个公开 1:1 组件 feature（另含 `behavior`、`all` 及 7 个内部 `_*` 接缝特性，共 61 项非默认 feature，`default = []`）；
  - `zenui-shadcn` 清理拷贝接缝（改用公开 `zenui_view::{Read, ClickEvent, MountError, MountPlan::append, PlanNode::Children}`、`button.rs` 默认 `render: None` 零 `PartRenderer` 装箱直通 + `#[inline]` 变体折叠），将 `zenui-ui` 设为可选依赖，提供 27 个 1:1 垂直 feature（`default = []`），其中 10 个纯结构组件（`alert`/`aspect-ratio`/`badge`/`card`/`empty`/`kbd`/`label`/`marker`/`skeleton`/`spinner`）零 `zenui-ui` 且零 `zenui-behavior` 依赖；
  - `zenui` facade 改为 `default = []`，将 `zenui-ui` 与 `zenui-shadcn` 设为可选依赖，按 1:1 转发 `ui-*`、`shadcn-*`、`ui-behavior`、`ui-prop` 及便捷组合 `ui-all`/`shadcn-all`/`sdk-all`（总特性数保持远低于 crates.io 300 特性上限；永不引入逐图标/逐变体/多皮肤笛卡尔特性）。

**2. 共享组件与视图契约瘦身**

- `zenui-view` 补齐公开 `MountPlan::push`/`append`、内部非泛型 `map_root_element_dyn` 壳实现、统一 `PartContext::apply_inner` 与基于 `FlowEvent` trait 的 `chain_events` 合并，降低多组件单态化代码膨胀；`zenui-macro` 对生成的 `#[component]` builder 与 `mount` 方法标记 `#[inline]` 以配合常量变体死代码消除。

**3. 单源 `cn-*` 注册表与零漂移双模式分发（宿主机 0 字节开销）**

- 建立仓库根单一真值源 `registry/`：`registry/registry.json`（27 组件元数据与非单测 `shadcn_deps`/`ui_features`）、`registry/components/<module>.rs`（语义 `cn-*` 钩子模板）、`registry/styles/style-{nova,vega,maia,lyra,mira}.css`（5 套官方 `.cn-* { @apply ...; }` 风格表）与 `registry/styles/zenui-adapt.toml`（确定性桌面选择器与逻辑 RTL 适配规则）。
- 新增非 SDK 宿主机工具成员 `crates/cli`（`zenui-cli`，二进制 `zenui`，登记于 `xtask/src/edges.rs` 允许表且不进入 `SDK_CRATES`），其唯一风格映射与模板转换内核同时驱动两条零漂移分发通路：
  - **Mode A（1:1 托管 Cargo Feature）**：`xtask generate-shadcn` / `xtask check-shadcn-sync`（接入 `check-architecture`）从 `registry/` + `style-nova.css` 字节级同步全部 27 个组件模块 `crates/shadcn/src/<module>.rs`（`lib.rs` 与 `theme_presets_tests.rs` 手写），配合运行期纯数据 `Theme` / `StylePreset` 热切；
  - **Mode B（拷贝所有权模式 `zenui add <comp> --style <preset|custom.css>`）**：按拓扑序解析 `shadcn_deps`，通过 `DesignSystem::zenui()` + `CapabilityMatrix::CURRENT` 校验所选风格，仅展开选中的唯一 1 套风格为普通 `recipe!("...")` 并重写全部内部路径为公开 `zenui` facade 路径，落盘用户源码目录，仅需开启最小 `zenui` 无样式原语特性（`ui-*` 或纯结构零特性），`zenui-shadcn` 彻底不进入构建图。

**4. 三模式架构门禁与可持续验证**

- `xtask/src/consumer.rs` 升级为三模式隔离校验（Bare 裸 `zenui` / Mode A `shadcn-button` + `shadcn-label` / Mode B `zenui add button --style maia` + `ui-button`），在每次 `check-architecture` 中真实编译并断言依赖树隔离；
- 全部 5 套风格预设 × 151 个 `.cn-*` 钩子由 `zenui-cli` 无头测试在浅色、暗色与高对比度下执行 `CapabilityMatrix::CURRENT` + `Resolve::resolve_layers` 全量回归，避免 5 倍视觉画廊膨胀。

## 后果

- 裸 `zenui`（`default = []`）零 `zenui-ui` / `zenui-shadcn` / `zenui-behavior` 依赖；单引 `shadcn-card` 零 `zenui-ui` 与 `zenui-behavior`；单引 `shadcn-button` 零 `zenui-behavior` 且相比旧全量编译减少 >98% 组件源码与 >96% `recipe!` 宏展开；Mode B 拷贝模式彻底移除 `zenui-shadcn` 依赖同时赋予应用 100% 源码所有权。
- 工作区内全量消费端（`zenui-gallery`、`zenui-conformance`、`zenui-test`、测试用 `zenui-render`/`zenui-windows`/`zenui-perf`）显式声明 `sdk-all` 或 `all`；外部最小应用按需启用 `ui-*` / `shadcn-*` 或采用 `zenui add`。
- 本 ADR 局部修订 [ADR-0055](0055-ui-crate-and-facade.md)（`zenui -> zenui-ui -> zenui-behavior` 改为默认关闭的按需 1:1 可选特性图）、[ADR-0068](0068-shadcn-skin-crate-and-second-public-path.md)（`zenui-shadcn` 改为由 `registry/` 单源生成的按需 1:1 皮肤 crate 并增加 `zenui add` 拷贝模式）与 [ADR-0070](0070-shadcn-theme-roles-and-oklch.md)（在运行期主题变量契约之上明确 5 套离线 `style-*.css` 预设的结构差异边界，不往运行期打包多套皮肤）。

## 备选方案

- **在运行期捆绑全部 5 套皮肤表（否决）**：会导致 5× 静态表体积膨胀并破坏逐组件编译隔离与级联优先级简洁性。
- **通过环境变量控制过程宏切换皮肤（否决）**：破坏 Cargo 构建缓存可重现性，易引发跨特征静默缓存污染。
- **维持 `zenui` 默认 `sdk-all` 仅靠 LTO 裁剪（否决）**：无法消除编译期 323 个组件/行为源码文件与 440 次 `recipe!`/`ui_recipe!` 宏展开耗时，也无法向 `cargo tree` 与最小应用提供可证明的硬隔离边界。
