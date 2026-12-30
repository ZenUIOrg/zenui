# ZenUI 架构

本页描述当前 workspace 的分层、crate 依赖、模块归属、跨 crate 不变量与公共 API 稳定性。目标技术模型见[技术架构](docs/internals/技术架构.md)；规范路径与宏契约见 [facade 规范路径](docs/internals/facade-规范路径.md)；成员继承、MSRV 与 profile 见[工作区治理](docs/internals/工作区治理.md)。

crate 边以 `cargo metadata --format-version 1 --no-deps --locked` 的输出为准。`cargo run -p xtask --locked -- check-architecture` 按本页的允许表检查依赖边、unsafe 边界、文件与分层测试目标预算，并编译一个只依赖公共 facade 的最小 consumer；CI 的 `architecture` job 运行同一命令。测试金字塔、层分配与证据边界见[测试架构](docs/internals/测试架构.md)；文末列出完整验证命令。

## 分层

根 `Cargo.toml` 是虚拟 workspace，不含 `[package]` 与根 `src/`；`zenui` facade 与其它成员一样位于 `crates/` 下（`crates/zenui`），见 [ADR-0028](docs/adr/0028-virtual-workspace-and-facade.md)。crate 按职责分为六层，依赖只允许指向同层或更低层；精确边见下一节。

```text
验证与应用（不属于公共 SDK 面）
  zenui-conformance   zenui-demo   zenui-perf   zenui-app   zenui-gallery
  zenui-test-support
  zenui-platform-tests（Windows 公共 API E2E）

公共测试
  zenui-test（headless 驱动器，Tier 2）

公共入口与平台
  zenui（facade）                                  zenui-windows（Win32/DX12）   zenui-dx12（原生 DX12）

UI 实现层（内部 Tier 3，经 facade 导出）
  zenui-ui   zenui-behavior

皮肤层（内部 Tier 3，经 facade 导出）
  zenui-shadcn

引擎
  zenui-runtime   zenui-render   zenui-host

契约
  zenui-view      zenui-presentation   zenui-macro   zenui-gpu

词汇层
  zenui-core   zenui-style   zenui-css   zenui-tailwind
```

- 词汇层 `zenui-core`、`zenui-css` 不依赖任何其它 workspace crate；同层的 `zenui-style` 依赖 `zenui-css`，`zenui-tailwind` 作为 Tailwind 前端依赖 `zenui-css` 与 `zenui-style`（不进入引擎核心）。core 定义行模型、响应式图、owner 与事务；css 定义 CSS 词法、值语法、受限选择器、at-rule 与 `css!` 块扫描；style 定义唯一 CSS 级联引擎、设计 token、主题、动态样式值与类型化词汇登记；tailwind 持有钉住的 Tailwind 4.3.5 顺序表、主题表、参考语料、Rust 比较器与候选/工具前端。
- 契约层 `zenui-presentation`、`zenui-view`、`zenui-macro`、`zenui-gpu` 描述跨越实现边界的形状：呈现输出、挂载输入、宏展开路径与平台无关的 GPU 后端契约。四者都不执行挂载或呈现，其中 `zenui-gpu` 保持零 workspace 依赖与 `#![forbid(unsafe_code)]`。
- 引擎层 `zenui-runtime`、`zenui-render`、`zenui-host` 分别负责执行与状态、布局与绘制、宿主能力 seam；三者互不包含对方的职责。
- UI 实现层 `zenui-ui`、`zenui-behavior`：组件与行为是内部实现 crate，只依赖引擎与契约 crate，不链接 renderer、host 或平台 crate；它们的公共规范路径只有 facade 的 `zenui::ui`。
- 皮肤层 `zenui-shadcn`：shadcn 皮肤与组合是内部实现 crate，只依赖 `zenui-ui`、`zenui-runtime`、`zenui-style`、`zenui-view` 与 `zenui-macro`；它不放行为，公共规范路径只有 facade 的 `zenui::shadcn`。
- 入口与平台层 `zenui`、`zenui-windows`、`zenui-dx12`：facade 只做 re-export、prelude 与规范路径模块，不链接 renderer、host 或平台 crate；它把组件层 re-export 为 `zenui::ui`，把皮肤层 re-export 为 `zenui::shadcn`。`zenui-windows` 实现 Win32/DX12 宿主，`zenui-dx12` 实现最小依赖的独立原生 Direct3D 12 图形后端（仅依赖 `zenui-gpu` 与白名单 Win32 D3D12/DXGI 子集），二者共同构成 [ADR-0095](docs/adr/0095-acyclic-gpu-crate-dag-and-backend-boundary.md) 的平台 unsafe 审计白名单。
- 验证层 crate 不属于公共 SDK 面：`zenui-app`、`zenui-conformance`、`zenui-demo`、`zenui-gallery`、`zenui-perf`、`zenui-test-support`、`zenui-platform-tests` 只服务仓库内测试、示例与门禁。`zenui-gallery` 是可见交互验证工作台，依赖公共 facade、`zenui-render` 与（在 Windows 上）`zenui-windows`。

Tier 是稳定性与发布承诺，分层是依赖方向；二者不一一对应（例如 `zenui-style` 属于词汇层，同时是 Tier 1）。

## crate 依赖图

下表列出 `cargo metadata` 报告的全部 workspace normal dependencies。外部依赖只列影响架构边界的组；完整版本由根 `[workspace.dependencies]` 固定。

| crate | 职责 | workspace normal dependencies |
|---|---|---|
| `zenui-core` | 行模型、响应式图、owner、事务、行集查询与 panic containment | 无 |
| `zenui-style` | 唯一 CSS 级联与求值引擎、阶段/原点契约、属性登记、紧凑声明、能力矩阵、编译期 `ZCS1`/`ZCI1` 零解析二进制水合（编码器受非默认 `blob-encode` feature 门控，仅供 `zenui-macro` 编译期启用）、设计 token、主题、动态样式值与类型化词汇登记 | `zenui-css` |
| `zenui-css` | CSS 词法、值语法、受限选择器与特异性、受支持 at-rule（含 `FullCascade` 下的 `@layer`）、inline `style` 与 `css!` 解析及块结构扫描 | 无 |
| `zenui-tailwind` | 钉住的 Tailwind v4.3.5 顺序表、主题表、preflight、参考语料、Rust 比较器、候选/变体/工具前端与级联下沉桥接 | `zenui-css`、`zenui-style` |
| `zenui-presentation` | runtime→renderer 的呈现输出契约：节点身份、快照、delta/update、文本编辑状态、语义与行带 | `zenui-style` |
| `zenui-view` | 应用/宏→runtime 的输入契约：`MountPlan`、属性、事件、`For`/`Show`、`Read`、`HandlerOutcome`、挂载错误 | `zenui-core`、`zenui-style`、`zenui-presentation` |
| `zenui-macro` | `view!`、`component`、`css!` 与 `recipe!` 的过程宏实现 | `zenui-style`、`zenui-css`、`zenui-tailwind` |
| `zenui-gpu` | 平台与后端无关的安全 GPU 抽象契约（`RenderBackend`/`RenderDevice`/`RenderSurface`/`CommandRecorder`、10 项完整契约、`#![forbid(unsafe_code)]`） | 无 |
| `zenui-dx12` | 独立最小原生 Direct3D 12 图形后端（双重硬件门禁 + 一等 WARP、`FLIP_SEQUENTIAL` 精确 `R_cur` 状态机、三类互斥 Placed-Heap、2048 槽非比较采样器堆、`ID3D12PipelineLibrary1` 磁盘缓存与动态 Win11 合成器时钟） | `zenui-gpu`；`cfg(windows)` 下仅最小 D3D12/DXGI `windows` features（白名单强制） |
| `zenui-runtime` | headless 引擎：状态、挂载、turn、输入、焦点、文本、窗口、会话、菜单、托盘、任务、观察与诊断 | `zenui-core`、`zenui-style`、`zenui-tailwind`（受默认开启的 `dynamic-class` feature 门控）、`zenui-presentation`、`zenui-view` |
| `zenui-render` | 平台无关布局、文本、场景、后端无关绘制汇聚（`PaintSink`）与原生 GPU 渲染器（Tier-0 SDF + Tier-1 `SparseStrips`/隔离层 + 单提交 Render-Graph v3）；Taffy/Parley/glifo/skrifa/png/vello_common 在这里接入，Windows 直连 `zenui-dx12`（零 `wgpu`/`naga`/`pollster`），非 Windows 过渡期经 `WgpuBackend` 接入 `wgpu` | `zenui-gpu`、`zenui-dx12`（`cfg(windows)`）、`zenui-presentation`、`zenui-style`；Taffy、Parley（复杂脚本由默认开启的 `complex-scripts` feature 控制，Windows 默认系统字体扫描由 `system-fonts` feature 控制并支持宿主经 `SystemFontProvider` 动态按需注入）、glifo、skrifa、png、vello_common；非 Windows 过渡期再加 `wgpu`、`pollster` |
| `zenui-host` | 宿主能力契约：剪贴板、文件对话框、托盘、上下文菜单、系统偏好；不含 Win32 | `zenui-runtime` |
| `zenui-windows` | Win32/原生 DX12 宿主；与 `zenui-dx12` 同属平台 unsafe 审计白名单（Windows 零 `wgpu`/`naga`/`vello_gpu`/`pollster`） | `zenui-gpu`、`zenui-dx12`（`cfg(windows)`）、`zenui-runtime`、`zenui-render`、`zenui-host`、`zenui-presentation`、`zenui-style`；`windows`、`windows-core` |
| `zenui-behavior` | 行为层：状态机、类型化命令、注入时钟与 locale/格式化契约 | `zenui-core`、`zenui-style`、`zenui-presentation`、`zenui-view`、`zenui-runtime` |
| `zenui-ui` | 组件层：平台无关的挂载单元与组件 API | `zenui-behavior`、`zenui-core`、`zenui-style`、`zenui-presentation`、`zenui-view`、`zenui-runtime`、`zenui-macro` |
| `zenui-shadcn` | 皮肤层：shadcn 配方数据与部件皮肤组合；不含行为 | `zenui-macro`、`zenui-runtime`、`zenui-style`、`zenui-ui`、`zenui-view` |
| `zenui` | 薄 facade、prelude 与规范路径模块 | `zenui-core`、`zenui-style`、`zenui-presentation`、`zenui-view`、`zenui-runtime`、`zenui-macro`、`zenui-ui`、`zenui-shadcn` |
| `zenui-test` | 公共 headless 测试宿主：输入注入、结构投影与宿主 fake；不依赖 Windows | `zenui`、`zenui-render`、`zenui-host` |
| `zenui-app` | 确定性 headless Todo 场景与 reconcile 输入 | `zenui-core` |
| `zenui-conformance` | 只依赖公共 SDK 的 conformance 消费者 | `zenui`；Windows 原生用例再加 `zenui-windows`；测试宿主上的用例再加 dev 依赖 `zenui-test` |
| `zenui-demo` | headless 示例与 Windows 宿主共享的最小 Todo 组件树 | `zenui-macro`、`zenui-runtime` |
| `zenui-gallery` | 可见交互验证 gallery（随组件重写逐页扩展，以 `zenui` `default-features = false` 纯静态样式路径运行，零运行期 Tailwind 编译器） | `zenui`、`zenui-render`；Windows 可见宿主的 `zenui-windows` 只在 `cfg(windows)` 下启用 |
| `zenui-perf` | 固定负载与性能/内存门禁 | `zenui-macro`、`zenui-render`、`zenui-runtime`、`zenui-ui`；serde、serde_json |
| `zenui-test-support` | 差分 oracle、trace 重放与共享夹具；dev-only | `zenui-core`、`zenui-macro`、`zenui-presentation`、`zenui-runtime`（`test-support` feature） |
| `zenui-platform-tests` | 真实 Windows 宿主的公共 API E2E harness | `zenui`、`zenui-demo`、`zenui-windows`（`cfg(windows)`） |
| `xtask` | workspace 维护命令：`gate`（`--fast` / `--pr` / `--ci-mirror`，统一特征单次编译 + 双泳道并发本地门禁）、`check-architecture`（依赖边、unsafe、文件与分层测试目标预算、最小 consumer）、`check-docs`、`size-report`（行数热点与分层测试目标占用）与离线多后端 AOT 着色器管线 `build-shaders` / `check-shaders [--verify-dxc]`（`--features shaders`） | `zenui-gpu`；`serde`、`serde_json`；可选 `naga`（仅 `shaders` feature 离线编译期） |

补充事实：

- `zenui-windows` 的 `zenui-render` 依赖跨平台存在，用于转发文本资产类型；`zenui-gpu`、`zenui-dx12`、`zenui-runtime`、`zenui-host`、`zenui-presentation`、`zenui-style` 与 Win32/DX12 依赖只在 `cfg(windows)` 下启用。
- dev-dependencies 不定义分层：`zenui-render` dev-depend `zenui` 与 `zenui-demo`，`zenui-runtime` 与 `zenui-behavior` dev-depend `zenui-macro`，`zenui-windows` dev-depend `zenui-behavior`/`zenui-demo`/`zenui-macro`，facade dev-depend `zenui-demo`。这些边只服务测试与示例。
- `zenui-test-support` 只允许出现在 dev-dependencies；生产 crate 不依赖它。
- `zenui-ui` 与 `zenui-behavior` 是 Tier 3 内部实现 crate：`publish = false`、crate 级 `doc(hidden)`，不直接定义公共规范路径；facade 只 re-export `zenui::ui`，组件与行为实现留在内部 crate。
- `zenui-shadcn` 同样是 Tier 3 内部实现 crate：配方与部件皮肤留在内部 crate，facade 只 re-export `zenui::shadcn`（[ADR-0068](docs/adr/0068-shadcn-skin-crate-and-second-public-path.md)）。
- 验证 crate 的边不属于公共 SDK 分层，但同受 `check-architecture` 的允许表约束；`zenui-demo`、`zenui-perf`、`zenui-test-support` 对 `zenui-macro` 的依赖与 `zenui-demo` 对 `zenui-runtime` 的直接依赖都登记在该表中。
- [ADR-0095](docs/adr/0095-acyclic-gpu-crate-dag-and-backend-boundary.md) 确立的无环对称 GPU 后端治理边界由 `xtask/src/edges.rs`、`xtask/src/unsafe_scan.rs`、`xtask/src/consumer.rs` 与 `xtask/src/metadata.rs` 强制校验：`zenui-gpu` 保持零 workspace 依赖、零 Win32/具体后端依赖且 `#![forbid(unsafe_code)]`；独立最小特性 `zenui-dx12` 只依赖 `zenui-gpu` 作为 workspace 依赖，并以 `cfg(windows)` 限定最小 D3D12/DXGI `windows` features（禁止引入 UI/UIA/IME/OLE/DirectWrite/`wgpu*`/`naga*`/`vello*` 等特性或后端 crate），纳入与 `zenui-windows` 同级的生产 `SAFETY` 审计白名单；任意成员对 `zenui-dx12` 的依赖均须以 `cfg(windows)` 限定；facade `zenui` 与最小 headless consumer 均禁止链接 `zenui-gpu`/`zenui-dx12`。

## 模块地图

- `zenui-core`：公开 `graph`、`handle`、`metrics`、`model`（`change`/`id`/`row`/`rows`/`store`）、`owner`、`runtime`、`store`、`txn`、`view`；`arena`、`layout`、`panic`、`query` 是私有实现模块。
- `zenui-style`：唯一样式求解引擎与词汇层。根路径导出 `Color`、`Length`（逻辑点、`em` 与百分比单位）、`Opacity`、`ObjectFit`、`ImageAlignX`/`ImageAlignY`、`Overflow`、`Cursor`、`PaintTransform`、`Direction` 与布局/文本枚举；`vocabulary` 登记 intrinsic、53 个 WAI-ARIA `Role`、70 个 `AttrKey`、67 个 `EventKey` 与 overlay 放置值（`PlacementSide`/`PlacementAlign`/`CollisionPolicy`）；`token` 与 `theme` 定义 52 个 shadcn/语义颜色角色及间距/圆角/字号/字重/行高/字距/阴影/动效/断点/z 层级与 light/dark/高对比度/自定义主题契约（oklch → sRGB，全部经 `Theme::to_cascade_theme_vars` 注入级联变量）；`cascade` 提供阶段与原点契约（`Origin`/`Importance`、`Sheet`/`CompiledSheet`/`SheetBuilder`/`SheetRef`/`StyleLayers`/`ComposeInput`/`StyleSet`/`StyleSetParts`/`InlineDecl`）、`PropertyId` + 自定义属性驻留、紧凑 `Copy + Eq` `Value`/`Decl`、`CapabilityMatrix::CURRENT` / `FULL_CASCADE`、8 轴静态依赖与 256-bit 关系位集、视口/DPR 依赖追踪（`ViewportUseFlags`/`EvaluatedViewportMedia`）、窗口化逻辑兄弟位、定点 `Eq` `ComputedStyle` 与 7 阶段依赖拓扑求值器 `Resolve`（涵盖 `@layer`、`revert`/`revert-layer`、Kleene 三值 `@media`/`@container`、`@supports`、Selectors 4、`@property`/`var()`/`attr()`、`calc()`、CSS Color 4/5 与 `color-mix()`、`border-style` 归零、多级 `forced-colors` 映射与元素级 `color-scheme`）。旧封闭词表与 `StyleList` 已退役（S10）。
- `zenui-css`：公开 `syntax`（`css!` 块结构扫描与 class hook 收集）、`lexer`（CSS 词法分析、反转义与 `MacroToken`/`tokens_to_css` 空白保留词法流重建）、`selector`（`Restricted`/`FullCascade` 选择器 AST 与 W3C 特异性计算）、`value`（符号保留的值语法：`var()`、`calc()` 及 CSS Values 4 `round()`/`mod()`/`rem()`/`sin()` 等数学函数、`url()`、`oklch()`、`color-mix()`、`currentColor` 与系统色）、`at_rule`（`@media`/`@container`/`@supports`/`@starting-style`/`@keyframes`/`@property` 解析与 `@supports` 静态求值）与 `parser`（统一 `parse_inline_style`/`parse_stylesheet`/`parse_css_tokens` 解析入口，含 `FullCascade` 下的 `@layer` 与嵌套规则展开）。
- `zenui-tailwind`：公开 `tables`（钉住的 Tailwind 4.3.5 `property_order`、`variant_order`、`decisions`、`theme`、`preflight`、`vectors`）、`order`（八套判定表的 Rust 比较器与排序键）、`candidate`（Tailwind 4 候选与变体解析器）、`properties`（全部 127 条 `--tw-*` `@property` 登记表）、`utility`（`DesignSystem`、覆盖全部 1,201 个 Tailwind 4.3.5 工具键的 1:N 工具展开、`get_class_order`/`get_variant_order` 与 `CapabilityMatrix` 校验）与 `lower`（Tailwind 候选到 `zenui-style::cascade::CompiledSheet` 的变体下沉、`AtRoot` `@property` 提升与同变体类冲突告警 `ClassConflictWarning`）；`corpus`、`frontend_tests` 与 `cascade_corpus_tests` 只在测试里编译，核对 135 条参考向量、3,747 条离线工具对标向量、全部 614 条 Tailwind 语料（含端到端特异性/计算值/胜者/IACVT/置换不变性）与 29 条 Chrome 实测原始 `style`/`css!` 语料；`data/` 与 `corpus/` 是生成脚本与入库数据。
- `zenui-presentation`：数据契约在 crate 根与私有子模块（`semantics` 承载 `SnapshotSemantics`/`SnapshotRichSemantics`/`SnapshotRelations`/`SnapshotModalMode`/`TextEditState`/`SnapshotAttr`/`SnapshotValue`，`editor` 承载文本输入编辑器配置访问器，`children` 承载持久子节点序列，`identity` 承载 `NodeId`/`NodeRef`/`PresentationKey`，单元测试独立成 `tests` 模块），公开 `NodeId`、`PresentationKey`、`PresentationSnapshot`、`PresentationDelta`、`PresentationUpdate`、`TextEditState`、`Appearance`、完整 WAI-ARIA 语义/多目标关系/拆分模态与行带类型（关系目标是已提交 `NodeId`）；`NodeRef` 是 doc-hidden 的共享身份编码；`SnapshotElement` 携带挂载时合成的 `StyleSet` 句柄（含按原点分层的已编译/token sheet 列表与静态 inline 声明 `StyleSetParts`），并通过可选装箱的 `SnapshotElementExtras` 在 64–96 B 槽头预算内共享持有 `TextEditState` 与动态 `style:*` 的类型化 `InlineDecl` 切片。
- `zenui-view`：私有模块 `class`、`error`、`event`（`mod`/`dom`/`handlers`）、`focus_event`、`gesture`、`handler`、`part`、`plan`、`pointer`、`read`，在 crate 根 re-export 挂载计划（含统一静态/动态/配方 class 入口 `ClassInput`/`IntoClass`、开放 `data-*` 属性构造、`PartContext`/`PartRenderer`（支持 `merge`/`apply_to_plan` 与 `Sheet` 配方层）与事件链式合并 `chain_events`）、完整 DOM 事件载荷（含 `KeyEvent` 键上/下、`ResetEvent`、`BeforeInputEvent`、`ClipboardEvent`、`SelectionChangeEvent`、`ScrollEvent`、`ResizeEvent`、统一指针 `PointerEvent`/`WheelEvent`/`GestureEvent`、`HitPath` 与输入描述）、handler 结果、读源、元素引用绑定（`ElementRefId`/`IntoElementRef`/`IntoRelationTarget`）与 `MountError`/`StyleMountError`/`MountResult`。元素计划只走唯一 CSS 级联管线的 compose 输入（作用域表、配方表、调用方 class 表与原始/类型化 inline 声明）及可选动态 class 读源；`PlanNode::in_scope` 与 `with_caller_sheet` 把表传给子组件与结构节点产出的顶层节点。
- `zenui-macro`：过程宏 crate，`lib.rs` 负责标签、事件、组件与 `recipe!` 宏的降级，`attr.rs` 负责属性路由、开放 `data:*`、全套 `aria:*` 与多目标关系属性，`style.rs` 负责静态/动态 `class` 与 `style:*` 全部下沉至唯一 Tailwind/CSS 级联路径，`inline_style.rs` 负责原始 `style="..."` 与静态 `class="..."`/`recipe!` 编译期校验并编码为确定性 `ZCI1`/`ZCS1` 二进制载荷，`css_block.rs` 负责经 `zenui-css::lexer::tokens_to_css` 重建原文、由 `CompiledSheet::parse_css` 按 `CapabilityMatrix::CURRENT` 校验并编码为 `ZCS1` 二进制载荷，`scope.rs` 负责 `css!` 作用域表（`Sheet::scope_compiled_blob`）的合成与 `view!`/`recipe!` 的作用域/宏根注入；全部生成可配置宏根下的路径（默认 facade），语法与能力矩阵错误经 `syn::Error` 变成编译错误。
- `zenui-gpu`：平台与后端无关的安全 GPU 抽象层（`#![forbid(unsafe_code)]`、`#![deny(missing_docs)]`、零 workspace 依赖），拆分为 `adapter`（`GpuAdapterInfo`、`DeviceRequest`、`BackendCapabilities`、`ResourceBindingTier`/`ShaderModel` 双重硬件门禁与 `AcquireStatus`/`DeviceEpoch`）、`format`（完整 2D/3D 纹理格式与颜色空间、`SurfaceConfig`、`WindowsColorMode`、`SubpixelLayout`、`BlendMode::DualSourceLcd` 与 `TargetOpacityClass`）、`handle`（不透明代际资源句柄与 `ExternalTextureHandle`）、`pipeline`（静态槽位绑定布局、2048 槽非比较采样器堆表、HLSL/MSL/SPIR-V AOT 绑定映射与渲染/计算管线描述）、`shader_bundle`（AOT 着色器包清单、DXBC 零售校验和与哨兵拒收校验及磁盘 PSO 缓存策略）、`transient`（D3D12 Heap Tier 1 三类互斥堆分类、`TransientResourceRole`、禁止 `Load` 的 `TransientFirstUseOp` 与显式资源/别名屏障）、`external`（平台隔离 `ExternalTextureDesc` 与 `SurfaceLease`）、`command`（完整 `CommandRecorder` 命令集、通道描述与 `PresentParams`）和 `backend`（`RenderBackend`/`RenderDevice`/`RenderSurface` trait、`LiveResourceCounts` 与读回载荷）。
- `zenui-dx12`：独立最小原生 Direct3D 12 图形后端（仅依赖 `zenui-gpu` 与 `cfg(windows)` 白名单最小 `windows` D3D12/DXGI/DisplayConfig/DComp/DWM 特性），拆分为跨平台 `present_state`（ADR-0098 `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL` 精确 `R_cur` 局部呈现状态机，含 `present_seq`、`committed_damage_ring` 仅存 `effective_damage`、`uncommitted_dirty` 遮挡累积与 `SyncInterval == 0` 共享重置）与 `pso_cache`（带全字段 `PsoCacheKey` + 主体 SHA-256 校验与原子落盘的 `ID3D12PipelineLibrary1` 磁盘缓存封装，默认绕过 WARP），以及 `cfg(windows)` 下的 `conv`、`adapter`（低功耗主显优先、`ResourceBindingTier >= Tier2` + `HighestShaderModel >= SM 6.0` 双重门禁、一等 WARP 回退与 DisplayConfig 高级色彩/SDR 白点探测）、`clock`（`LoadLibraryExW("dcomp.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)` + `GetProcAddress` 动态解析 Win11 合成器时钟与 Win10 后台线程 `DwmFlush` 回退）、`heaps`（合并式 CBV/SRV/UAV/RTV/DSV 描述符堆、预填充 2048 槽 `nagaSamplerHeap` + `space8` 恒等索引结构化缓冲、持久映射上传环与严格三类互斥 `D3D12_RESOURCE_HEAP_TIER_1` Placed-Heap 瞬态池）、`root_sig`（对齐 Naga 30.0.2 HLSL SM 6.0 ABI 的确定性根签名缓存，含动态 Root CBV 与 RAW SRV）、`device`（`Dx12Backend`/`Dx12Device`、零售 DXBC 校验门禁、批量 `PendingUploads` 与围栏延迟回收）、`recorder`（`Dx12CommandRecorder`/`Dx12CommandBuffer`、延迟状态刷出、RTV/SRV 读写冲突拦截、别名首次使用守卫与前置修补提交）和 `surface`（`Dx12Surface`/`Dx12SurfaceFrame` `IDXGISwapChain3` 局部呈现与色彩空间探测）。
- `zenui-ui`：组件层；crate 根导出无样式部件化原语 `Checkbox`/`CheckboxIndicator`、`Switch`/`SwitchThumb`、`RadioGroup`/`Radio`/`RadioIndicator`、`Toggle`/`ToggleGroup`（含显式上下文、弱引用控制器与 `CheckedState`/`CheckboxValue`/`SwitchValue`/`RadioValue`/`RadioOrientation`/`ToggleValue`/`ToggleGroupValue`/`ToggleGroupOrientation`/`BoolProp`/`BoolChange`/`StringChange`/`StringsChange`，旧版 `ToggleControlConfig`/`RadioGroupConfig`/`RadioItem`/`RadioSelection`/`IndexChange`/`ToggleButton`/`TogglePressed`/`ToggleHandler` 已彻底退役）、`slider` 子模块的统一多 thumb 无样式 6 部件家族 `Slider`/`SliderControl`/`SliderTrack`/`SliderIndicator`/`SliderThumb`/`SliderValue`（含 `SliderContext`/`SliderContextBuilder`/`SliderController`/`SliderValues`/`SliderRange`/`SliderOrientation`/`SliderThumbAlignment`/`SliderChange`/`SliderCommit`/`SliderFormat`，旧版 `RangeSlider`/`SliderOptions`/`track_length` 已彻底退役）、`scroll_view` 子模块的 `ScrollView` 与轴/滚动条/视口尺寸选项（`ScrollViewOptions`/`ScrollViewAxes`/`ScrollViewScrollbar`）、`tabs` 子模块的 `Tabs`、`segmented` 子模块的 `SegmentedControl`、`toolbar` 子模块的 `Toolbar` 与成员/分组/选项、`pagination` 子模块的 `Pagination` 与页面值/选项、`disclosure` 子模块的 `Accordion`/`Collapsible`、`menu` 子模块的 `Menu`/`DropdownMenu`、`listbox` 子模块的 `Listbox` 及 `select` 子模块的 `Select`/`SelectHandle`（含选择/打开值类型与回调）、`combobox` 子模块的 `Combobox`（输入与已提交选择分离、外部过滤、弹层）与 `autocomplete` 子模块的 `Autocomplete` 及各自的句柄/过滤器/匹配源类型、`dialog` 子模块的 `Dialog`/`AlertDialog`/`DialogController`、`command_palette` 子模块的 `CommandPalette`/`CommandPaletteController` 与命令目录/过滤/匹配/最近命令类型、`sheet` 子模块的 `Sheet`/`Drawer`/`SheetController` 与贴边/打开值类型、`action` 子模块的全新无样式 `@ui-sdk` `Button` 原语（含 `ButtonType`、`disabled`/`focusable_when_disabled`、`pending` 1 秒 `AnnouncerHost` 播报、多态 `render`，零内置视觉样式）及未迁移的 `Link` 与 `Toolbar` 成员动作选项（`ActionVariant`/`ActionSize`/`ActionIconPosition`/`ActionOptions`/`IconActionOptions`）/回调类型（旧版带内联样式 `IconButton`/`ButtonOptions`/`ButtonVariant`/`ButtonSize`/`IconPosition` 已退役）、`breadcrumb` 子模块的 `Breadcrumb`/`BreadcrumbItem`/`BreadcrumbOptions`、`text_field` 子模块的 `TextField`/`PasswordInput`、`search_input` 子模块的 `SearchInput`/`SearchInputOptions`、`textarea` 子模块的 `Textarea`、`number_input` 子模块的 `NumberInput`、`field` 子模块的 `Field`、`calendar` 子模块的 `Calendar`/`CalendarOptions`/`CalendarValue`/`RangeCalendar`/`RangeCalendarOptions`/`DateRangeValue`/`DateRangeHandler`、`date_picker` 子模块的 `DatePicker` 与值/打开选项、`date_range` 子模块的 `DateRangePicker`/`DateRangePickerOptions`、`time_picker` 子模块的 `TimePicker`/`TimePickerOptions`/`TimePickerValue`/`TimePickerHandler` 与 `table` 子模块的基础表格 `Table`/`TableColumn`/`TableRow`/`TableOptions`（稳定行键选择、窗口化行与 UIA Table/Grid）、`tree` 子模块的 `Tree`/`TreeNode`/`TreeChildren`/`TreeOptions`/`TreeExpansion`/`TreeSelection`/`TreeChecked` 及回调类型，以及 `popover`/`toast`/`tooltip`/`overlay_host` 子模块的组件入口（`Popover`/`Popconfirm`/`PopoverController`/`ToastHost`/`ToastQueue`/`Tooltip`/`HoverCard`/`TooltipController`/`TooltipOptions`/`OverlayHost`/`OverlayRegistry`/`ConfirmRequest`/`ConfirmAnswer`/`ConfirmOutcome`/`ToastRequest`）、`feedback` 子模块的无样式部件化原语 `Separator`、`Avatar`（`Avatar`/`AvatarImage`/`AvatarFallback` + `AvatarContext`/`AvatarLoadingStatus`/`AvatarStatus`/`avatar_initials`）与 `Progress`（`Progress`/`ProgressTrack`/`ProgressIndicator`/`ProgressLabel`/`ProgressValue` + `ProgressContext`/`ProgressReading`/`ProgressStatus`），以及未迁移的 `Meter`、`Image` 与 `visually_hidden` 子模块的 `VisuallyHidden`（旧版 `Alert`/`Badge`/`Kbd`/`Label`/`Skeleton`/`Spinner` 与 `SeparatorOptions`/`AvatarOptions`/`AvatarFit`/`AvatarImageState`/`ProgressOptions`/`ProgressTone` 已彻底退役），并以 `behavior` 转发行为 crate。`slider` 以零分配类型化 `Length::percent` 驱动响应式单值/范围/多 thumb 几何、`HitLevel::scene_to_local` 逆变换拖拽与邻居有界 UIA `RangeValue`；`scroll_view` 把逐轴溢出、视口尺寸与覆盖式滚动条声明投影到一个 intrinsic 视口，内容放在不可收缩内容层里，偏移、夹取、显露与 UIA 百分比由宿主与场景派生；导航与折叠组件经 `props` 的共享布尔读源把行为状态投影到属性与条件挂载；`menu` 的项描述、选项、行为适配器与面板渲染只从同一份已提交菜单状态派生属性、overlay 与辅助功能语义；popover 与 toast 适配器分别把 C05 弹层栈和 C09 队列/计时落到打开信号、dismiss 层、lane 与实时区域；`overlay_host` 在 `OverlayRegistry` 上把代码打开的串行 `confirm`（经 `AlertDialog` 双槽交替）与懒挂载 `ToastHost` 落到宿主组件，并支持同 `Runtime` 多宿主主备交接与无头宿主守卫；`tooltip` 适配器把悬停提示的延迟与宽限落到 runtime 截止来源、始终挂载的锚定根与 `role="tooltip"` 面板，声明箭头时在面板内绘制请求边 chevron 并用 `clamp` 保持解析边；`feedback` 共享数值读源 `NumberProp` 与名称校验（未迁移 `Meter` 仍保留既有 token 样式），展示组件不派发事件，动画只声明 renderer 的封闭 `animate-*` class；`breadcrumb` 复用 `Link` 的按下适配器并只把当前页发布为文本；`search_input` 在 `text-input` 之上追加搜索角色、清除动作与字段表单提交，值仍只有编辑器一份权威；`visually_hidden` 只发布辅助功能文本；`listbox` 把 C04 选择模型、C03 roving/typeahead 与 B05 显露组合成内联列表，选项行是列表元素的直接子级以保持唯一 Selection 容器；`select` 在它之上组合 C05 弹层栈、B03 锚定放置与 trigger 交互，打开/关闭、dismiss 原因与焦点恢复只由弹层栈拥有；`combobox` 把运行时 `text-input` 编辑器、C04 选择、C03 roving/typeahead、C05 弹层栈与 B03 锚定放置组合成可编辑组合框，输入文本与已提交选择分开，过滤只改可见项，外部过滤按查询文本丢弃迟到结果；`autocomplete` 复用同一弹层，采纳建议只写自由文本、不发布选项选中；`action::Button` 与 `toggle::Toggle` 作为无样式原语直接复用原生 `<button>` / 语义角色激活链（含 `aria-disabled` 阻断与 Space `keyup`）与 `AnnouncerHost` 1 秒加载播报，未迁移的 `Link` 与 `Toolbar` 成员仍共用可按下行为适配与动作选项；`segmented` 以动作元素承载每个分段的可按下激活，并组合 C03 roving 与 C04 单选/多选；`toolbar` 组合动作组件与分组结构，把 roving 或顺序焦点策略投影到成员引用；`pagination` 用纯页面窗口函数生成固定槽位，把当前页投影为 SelectionItem；`dialog` 把 C05 弹层栈落到窗口框架、模态背板与受控打开，焦点陷阱与恢复交给 B07；`command_palette` 把 C05 弹层栈、运行时 `text-input` 编辑器、C04 已执行选择与 C03 roving 组合成模态命令面板，命令目录在挂载期固定，过滤对标签/分组/关键词是纯函数，外部结果按查询文本丢弃迟到结果，活动结果与已执行选择分离；`sheet` 在同一窗口框架上贴边布局，模态变体复用 B07 作用域，非模态变体用 `hit-transparent` 保持页面可交互，`slide-from` 交给 B09 进出场；文本字段族复用运行时的 `text-input` 编辑器与字段行为的派生状态，多行变体只增加 `multiline`/`rows` 属性并沿用同一份内部滚动与 UIA Scroll，字段组合把关系目标与状态读源交给任意控件的挂载闭包；`table` 把 Store 行模型、C04 选择、C03 roving/typeahead 与窗口化 `For` 组合成列式表格，表头在正文滚动视口之外（吸顶），行/单元格作为内容视口的直接子级发布行/单元格语义；`tree` 把 C08 展开、C03 roving/typeahead 与 C04 单选/多选组合成前序可见行，可勾选节点的父级三态由可勾选子树派生，延迟节点以 Loading/Failed/Ready 快照挂载禁用状态行，行可见性与展开/选中/勾选语义直接读受控读源，收起子树不挂载行元素，行缩进是行的逻辑首个子元素；`calendar` 的 `RangeCalendar` 在同一六周网格上做单月范围选择（两次提交、预览高亮与 min/max 裁剪），`date_range` 把两个严格日期输入接到同一范围日历弹层，`time_picker` 用 locale 时间模式做严格解析与有界步进；`data_grid` 在基础表格之上增加稳定多列排序、列宽/列序调整、固定列与离散水平列窗口、二维焦点与单元格编辑，排序结果写回 Store 顺序，固定列是边缘覆盖层，窗口外的未固定列与窗口外的行一样不挂载；组件按域拆分为子模块，只使用 runtime、view、presentation 与 style 契约。
- `zenui-behavior`：行为层入口；`kernel` 提供显式状态机（`Behavior`/`Transition`）、类型化实例宿主与 stale key、标准命令词表与执行 seam、注入时钟与一次性计时器、owner 作用域的 `BehaviorCx`，以及 `action`、`change`、`controlled`、`controller` 与 `live` 子模块；`announce` 提供按实例维护 polite/assertive 一对实时区域的播报器；`shortcuts` 提供应用内分层快捷键注册表；`pressable`、`field`、`selection`（含 `list_engine`）、`roving`（含 `collection`/`scope`）、`popup`、`drag`、`disclosure`、`tabs`、`menu`、`toast`、`tooltip`、`toggle`、`radio`、`locale` 外，还提供 `carousel`、`drawer`、`menubar`、`navigation_menu`、`otp_input` 与 `toggle_group` 六个共享行为状态机，供后续 `zenui-shadcn` 组件直接复用。
- `zenui-runtime`：顶层 `clock`、`context`、`dispatch`、`element_ref`、`file_dialog`、`menu`、`node`、`owner`、`reactive`（100% Safe Rust 响应式内核 2.0：`compact_dep`/`consumer_arena`/`engine`/`graph`/`link_arena`/`panic_lift`/`value_slot`）、`roving`、`runtime`、`session`、`signal`（与私有 `signal_view`）、`store`、`task`、`text_edit`、`tray`、`window`；`clock` 提供注入时钟 `RuntimeClock`/`FakeClock`；`roving` 提供 `RovingFocus`/`Typeahead` 的确定性模型；`runtime/` 子模块按 state/disposal/mount（bindings/refresh）/mount_attr/style_mount/turn/turn_report/intent/input/input_events/pointer/gesture/context_menu/focus/focus_scope/access_key/text/text_nav/text_pointer/window/session/menu/tray/task/observe/facts/schedule/row_window/snapshot/diagnostics/element_ref/element_query/spacers 拆分（含 `focus_visible`、`inert`/拆分模态/常驻层、完整 DOM 交互事件、`ElementRef` 几何同步与 `sync_element_geometries`），测试在 `runtime/tests/` 与 `reactive/tests/` 按域分组；`test_support` 只在 `test-support` feature 下编译，且 doc-hidden。
- `zenui-render`：私有模块 `assets`、`icon`、`image`、`layout`（含无 `unsafe` 的 `calc_tree` 承载真实 `calc()`/`min()`/`max()`/`clamp()` 布局求值、CSS `order`、变换祖先/`contain: layout | paint`/`will-change` 的 `position: fixed` 包含块，以及 `contain: size | inline-size` 尺寸隔离与 `layout` 基线抑制）、`paint`（`blend`/`border`/`clip_stack`/`gradient*`/`mask`/`partial`/`records`/`scale`/`scrollbar`/`shadow`/`shape`/`sink`/`text_effects`；全套绘制模块面向后端无关的 `PaintSink` 编码，`sink.rs` 定义契约与单元测试用纯 CPU `RecordingPaintSink`）、`scene`（`build`/`caret`/`cascade_bands`/`cascade_bridge`/`cascade_bridge_conv`/`cascade_invalidation`/`cascade_tree`/`cascade_viewport`/`clip_path`/`conditions`/`damage`/`defaults`/`element`/`error`/`hover_stability`/`incremental`/`incremental_eq`/`interaction`/`layout`/`layout_overlay`/`motion`/`motion_engine`/`motion_pass`/`motion_presence`/`motion_transform`/`overlay`/`paint_record`/`paint_visuals`/`placement`/`property_tree`/`pseudo`/`retained`/`scroll`/`scroll_snap`/`spatial_grid`/`stacking`/`style`/`style_interp`/`text_decoration`/`view`）、`text`（`color`/`hyphen`/`line_break`/`opentype`/`shaped`/`system_fonts`/`transform`/`win_boot_fonts`；Windows 默认启动子集零 `dwrite.dll` 扫描并经 `SystemFontProvider` 支持宿主按需动态加载系统字体）；`accessibility`（含 `builder`/`structure` 子模块）与 `gpu`（经平台别名 `PlatformBackend`/`PlatformDevice`/`PlatformCommandRecorder` 执行 `zenui-gpu` 10 项契约：Windows 直接绑定原生 `zenui-dx12` 并消费离线零售签名 `.dxil` 字节码，二进制零嵌入 WGSL 源码且零 `wgpu`/`naga`/`pollster` 依赖；非 Windows 过渡期经 `WgpuBackend`/`WgpuDevice`/`WgpuCommandRecorder` 消费源 WGSL；全部 23 份生产着色器统一经 `aot_shaders` 静态表按目标平台条件嵌入离线多后端 AOT 制品——Windows 仅嵌入 `.dxil`、macOS 嵌入 `.msl`、Linux 嵌入 `.spv`；并承接全部原生 Tier-0 SDF（含平滑梯度时域稳定 IGN TPDF 8-bit 抖动）、`spandrel_lut` 卷积分解内外圆角阴影（`96×96×32 R16Float` 3D LUT + `GL10` 回退）、`sdf_culling`（512 B CMDC 不透明支配剔除、阴影环脏区谓词与全影响域 CDBR 合批调度）、`atlas_pool` 格式分离多页 Shelf-LRU 图集（`MaskR8`/`LcdRgba8`/`ColorRgba8`，零永久 CPU 镜像，支持帧内钉页、LRU 驱逐与分块清零）、`color_glyph`/`colr_painter` 原生彩色字形管线（`COLRv0`/`COLRv1` 与 `CBDT`/`CBLC`/`sbix` PNG + `FontEmbolden` + 替换标记）、分轨能量守恒双源 LCD 文本管线 `sdf_lcd_text`（`LegacySrgb8` / `LinearExtendedFP16` 极性感知 Stem Darkening LUT）、`slug_text` 公有领域 GPU 二次贝塞尔直接矢量文本管线（CFF/CFF2 三次细分、字号/旋转无关分带缓存与 240Hz 动态流控预算）、`sdf_image` 原生 2D 图像与 `ExternalTextureHandle`/`SurfaceLease` 外部纹理合成管线、原生 Tier-1 内联 `sparse_strips`（24 B `GpuStrip`、只读存储缓冲与 1D FP16 梯度 LUT）、`clip_mask`（共享 80 B 视口 ABI、每槽硬件 scissor 与多页 `R8Unorm` 裁剪掩码货架图集，整数轴对齐矩形裁剪直通零图集占用）、`isolation_layer`（任意深度离屏隔离图层池、全部 16 种 W3C `<blend-mode>`、`SrcIn`、UNORM/FP16 显式分流 `Compose::Plus`/`PlusLighter` 与槽位安全分离高斯模糊）、`native_paint_sink`/`native_vector_engine`/`native_dispatch`（零重复直接实现 `PaintSink` 并统一承接主通道及离屏滤镜/蒙版/背景滤镜子图光栅化）、单提交 Render-Graph v3（`filter_graph`/`filter_pipeline`/`filter_resources`/`mask_pipeline`/`backdrop_graph`：槽位安全硬件双线性滤镜、`R8Unorm` 蒙版累积池与帧级单调自动溢块退役动态 Uniform 竞技场）与零 `scratch` 事务性 `PersistentTarget`）是公开子模块，其余公共类型在 crate 根 re-export。旧封闭词表路径（`cascade_legacy_project`、`motion_legacy` 与旧 `StyleList` 求值器）已彻底移除：全管线只经 `RetainedCascadeTree` 与 `cascade_bridge` 从唯一 `ComputedStyle`（经 `SceneElement::computed_style()` 暴露）驱动布局、动效（`MotionEngine` 仅受 `!reduced_motion` 门控、支持 `tw-animate-css` 工具类与多帧级联回馈变量 `--anchor-width`/`--anchor-height`/`--available-width`/`--available-height`/`--transform-origin`/`--arrow-offset`）、绘制、命中、光标、图标（纯 `rtl:-scale-x-100` 镜像与 24×24 Lucide 描边缩放）与无障碍树；intrinsic 控件（`<button>`/`<text-input>`/`<checkbox>`/`<icon>`）严格遵循 ADR-0075 保持无内置皮肤色/边框/圆角。
- `zenui-host`：私有模块 `clipboard`、`context_menu`、`dialog`、`error`、`icon`、`preferences`、`tray`、`window`；根 re-export 只包含 trait 与宿主中立数据。
- `zenui-windows`：根级 `drag_drop`、`file_dialog`、`host_id`、`ole`、`shortcuts`、`startup`；`host` 下按系统分 `accessibility`（`bridge`/`events`（含 `planner`）/`grid`/`overlays`/`patterns`/`provider`/`scroll`/`text`/`tree`；支持 `aria-disabled` 焦点与 `active_descendant` 事件）、`clipboard`、`cursor`、`dialog`、`fonts`（经 `LoadLibraryExW("dwrite.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)` 按需动态加载 DirectWrite 实现 `SystemFontProvider`，彻底消除 PE 静态 `dwrite.dll` 导入）、`gpu`（含 `loss` 原生 DX12 设备引导、PSO 磁盘缓存与零轮询异步设备移除监听信号，`dcomp` 宿主 DirectComposition 视觉树、原生 `Dx12Surface` 512px 分桶交换链、0×0 离载图集锚点与两阶段 resize 同步，`offload` 零 D3D11 共享 `Dx12Surface` 图集离载引擎，以及稳态硬件 `FLIP_SEQUENTIAL` 精确 `R_cur` 局部呈现与动态 Win11/Win10 `CompositorClock` 帧节拍）、`ime`、`input`（`mod`/`keyboard`：统一指针核心、`WM_KEYUP`/`WM_SYSKEYDOWN`/Alt+方向/OEM/小键盘/重做、`WM_POINTER*`/鼠标回退与手势）、`menu_tray`、`preferences`（含 `forced-colors` 实时 `GetSysColor` 调色板与 DWM 深色标题栏）、`scroll`、`window`（`class`/`proc`），并在 crate 根 re-export `accessibility`、`clipboard`、`menus` 与 `menu_tray` 的 presenter 类型；宿主测试在 `host/tests/` 分组。
- `zenui-shadcn`：皮肤层；按组件分模块（`alert`、`aspect_ratio`、`avatar`、`badge`、`button`、`button_group`、`card`、`checkbox`、`empty`、`item`、`kbd`、`label`、`marker`、`progress`、`radio_group`、`separator`、`skeleton`、`slider`、`spinner`、`switch`、`toggle`、`toggle_group`），用 `recipe!` 宏把 `style-nova` 配方保持为 `CompiledSheet`（`components` 原点）；`button`、`checkbox`、`switch`、`radio_group`、`toggle`、`toggle_group`、`slider`、`separator`、`avatar`、`progress` 委托无样式 `zenui-ui` 原语并叠加皮肤与扩展部件；其余展示与结构原语提供部件皮肤、类型化变体/配方表与多态 `PartRenderer`（其中 `Alert`、`Kbd`、`Skeleton`、`Spinner`、`ItemGroup`、`ButtonGroup` 直接发布静态 WAI-ARIA 角色、默认标签或装饰隐藏属性）；配方在 `components` 原点、调用方 `class` 在 `utilities` 原点；交互行为、键盘与焦点状态机全部保留在 `zenui-ui` 与 `zenui-runtime`。
- `zenui`：`presentation`、`view`、`ui` 与 `shadcn` 是转发模块；根路径只承载 runtime 发布的类型、宏（`view!`、`component`、`css!`、`recipe!`）与冻结的挂载计划别名；其余类型经 `model`、`style`、`view`、`presentation`、`ui`、`shadcn` 模块导出；`prelude` 是便利子集；测试在 `crates/zenui/tests/app_flow/`、`crates/zenui/tests/sdk.rs` 与 `crates/zenui/tests/compile_fail.rs`。
- `zenui-test`：`app`、`apg`（23 个 WAI-ARIA APG pattern 扫描校验）、`error`、`host`、`tree`、`window`；`TestApp` 拥有 `Runtime` 并在场景提交时同步 `ElementRef` 几何、真实追踪 `focus_visible` 与 `forced_colors` 环境，`TestWindow` 是借用视图，`TestTree` 是去身份的结构投影；测试在 `tests/test_host/`。
- `zenui-app`：`TodoApp`、`UiState`、`Snapshot` 与确定性场景；只依赖 `zenui-core`。
- `zenui-conformance`：只承载 `tests/public_sdk/main.rs` 一个领域 harness，不实现库逻辑；全工作区唯一的并行 `rustc` 编译失败套件在 `crates/zenui/tests/compile_fail.rs`。
- `zenui-demo`：共享 Todo 组件树与 `seed`；宏的 `::zenui::…` 绝对路径由 `extern crate zenui_runtime as zenui` 满足，不引入 facade。
- `zenui-gallery`：可见交互工作台，包含 `app`（全语义 shadcn token、分组侧栏与顶栏 Light/Dark、LTR/RTL、Text Scale 100%/125%/150% 实时开关外壳，以及程序化 `gallery_icons()`/`gallery_images()` 注册表）与 `pages`（当前含 `Foundations: Icons` 与 `Components: Alert、AspectRatio、Avatar、Badge、Button、ButtonGroup、Card、Checkbox、Empty、Item、Kbd、Label、Marker、Progress、RadioGroup、Separator、Skeleton、Slider、Spinner、Switch、Toggle、ToggleGroup` 共 23 页，随后续组件重写逐页扩展）；可见宿主入口在 `src/bin/zenui-gallery.rs`。
- `zenui-perf`：二进制入口与 `alloc`/`baseline`/`fingerprint`/`harness`/`reactive_workloads`/`workloads`。
- `zenui-test-support`：`oracle` 与差分重放夹具。
- `zenui-platform-tests`：只有 `tests/windows_e2e/` 一个领域 harness；`src/lib.rs` 只承载 crate 边界与 unsafe 禁止声明。
- `xtask`：`main.rs` 的命令分派与 `check-architecture` 汇总；`gate`（`impact`/`runner`）负责基于 `git diff` 反向闭包的本地高速门禁编排（统一特征单次编译 + 无头并发 ∥ GPU/UIA 串行双泳道调度）；`edges`、`unsafe_scan`、`budgets`、`files`、`metadata`、`size_report`、`consumer`、`docs` 以及按 `shaders` 可选 feature 门控的 `shaders` 与 `shaders_compile` 分别负责依赖边、unsafe 边界、文件与分层测试预算、文件读取、workspace 元数据、尺寸报告、最小 consumer、全仓文档校验以及离线多后端 AOT 着色器编译与只读一致性校验（`--features shaders` 下运行 `build-shaders` / `check-shaders [--verify-dxc]`）。`budgets` 的 `TEST_LAYERS` 与 `TEST_TARGETS` 是层上限与目标归属的唯一登记处；`evaluate_test_plan` 可用合成清单独立验证超预算行为。

## 不变量

1. **unsafe 边界**（[ADR-0001](docs/adr/0001-windows-host-raw-win32.md)、[ADR-0095](docs/adr/0095-acyclic-gpu-crate-dag-and-backend-boundary.md)）：平台 unsafe 审计白名单覆盖 `zenui-windows` 与独立 DX12 后端 `zenui-dx12`，白名单内每个生产 `unsafe` 块都须有安全说明；后端无关抽象 crate `zenui-gpu` 严格维持 `#![forbid(unsafe_code)]`。`zenui-perf` 的计数分配器需要 `GlobalAlloc` 的 unsafe 实现，是验证工具中的唯一例外，只有 `crates/perf/src/alloc.rs` 在 allowlist 中。除白名单平台 crate 与 perf 外，其余 crate 的源码不含 unsafe，且都在 crate 根声明 `#![forbid(unsafe_code)]`；`check-architecture` 校验该声明、平台 crate 的安全注释与 perf 的 allowlist。
2. **单向呈现管线**（[ADR-0002](docs/adr/0002-presentation-pipeline.md)、[ADR-0026](docs/adr/0026-published-presentation-updates-and-deltas.md)）：runtime 发布 `PresentationSnapshot`/`PresentationUpdate`，renderer 从快照构建 `Scene`，host 把场景呈现到 surface；没有第二棵用于 diff 的保留树。UIA 不消费 delta，而是从快照与同一份场景派生整树（[ADR-0012](docs/adr/0012-uia-derived-tree-and-action-queue.md)）。
3. **渲染栈可替换**（[ADR-0003](docs/adr/0003-native-renderer-stack.md)、[ADR-0095](docs/adr/0095-acyclic-gpu-crate-dag-and-backend-boundary.md)、[ADR-0096](docs/adr/0096-zero-vello-parity-gate-inline-sparse-strips-and-external-textures.md)、[ADR-0097](docs/adr/0097-dual-track-color-pipeline-visual-slices-and-render-graph-v3.md)、[ADR-0098](docs/adr/0098-dxgi-flip-sequential-dirty-rects-and-low-latency-frame-pacing.md)）：当前渲染栈中 Taffy、Parley、glifo、skrifa 与 `vello_common` 只在 `zenui-render` 接入（工作区已彻底移除 `vello_gpu` 依赖），全部绘制模块已收口到后端无关 `PaintSink`，GPU 资源与命令录制经 `zenui-gpu` 10 项契约执行——Windows 产品二进制（`zenui-render` / `zenui-windows`）直连原生 `zenui-dx12` 与离线 AOT `.dxil`（零 `wgpu`/`naga`/`pollster`/`d3dcompiler_47.dll`/`d3d11.dll` 及零嵌入 WGSL 源码），非 Windows 过渡期经 `WgpuBackend` 适配器完成，runtime 不出现 renderer 或 GPU 类型；`scene`、`PaintSink` 与 `zenui-gpu` 共同构成替换渲染后端的 seam，对应的依赖与 unsafe 边界由 `xtask` 强制校验。
4. **窗口与关闭协议**（[ADR-0007](docs/adr/0007-window-catalog-and-close-epoch.md)）：runtime 拥有窗口目录、activation、树、焦点、caret/selection 与 close epoch；host 只驱动原生消息与 surface，不保留第二份关闭决定或编辑状态。
5. **UIA 派生**（[ADR-0012](docs/adr/0012-uia-derived-tree-and-action-queue.md)）：每个 HWND 的 UIA 树从当前 snapshot 与 scene 派生；写操作进入该窗口唯一的 typed action queue，由 UI 线程重验；没有进程级 UIA 树，也没有 provider 线程的 runtime 写入。
6. **响应式生命周期**（[ADR-0027](docs/adr/0027-reactive-slot-recycling-and-cleanup.md)）：槽位复用推进 generation，旧句柄不会命中新节点；owner cleanup 决定资源释放顺序；没有全局注册表或跨 runtime 的槽位复用。
7. **契约方向**（[ADR-0028](docs/adr/0028-virtual-workspace-and-facade.md)、[ADR-0029](docs/adr/0029-presentation-contract.md)、[ADR-0030](docs/adr/0030-view-contract.md)、[ADR-0031](docs/adr/0031-host-contract.md)、[ADR-0081](docs/adr/0081-presentation-carries-the-interned-style-set-handle.md)、[ADR-0095](docs/adr/0095-acyclic-gpu-crate-dag-and-backend-boundary.md)）：presentation 是纯数据，不含几何、闭包或运行时状态，快照携带的 `StyleSet` 是 `zenui-style` 驻留表里的句柄、注册表不在 presentation；view 不依赖 runtime，也不携带 runtime 句柄；host 与 `zenui-gpu` 不含 Win32 类型、不调用 OS；`zenui-dx12` 只依赖 `zenui-gpu` 与最小 D3D12/DXGI 特性、不依赖 UI/runtime/host；facade 不依赖 gpu、dx12、render、host 或 windows；runtime 不依赖 renderer、host 或平台 crate。
8. **唯一公共路径**（[ADR-0032](docs/adr/0032-public-api-tiers.md)、[ADR-0055](docs/adr/0055-ui-crate-and-facade.md)、[ADR-0068](docs/adr/0068-shadcn-skin-crate-and-second-public-path.md)、[facade 规范路径](docs/internals/facade-规范路径.md)）：每个公共类型只有一个 canonical path；`zenui::model`、`zenui::style`、`zenui::view`、`zenui::presentation`、`zenui::ui`、`zenui::shadcn`、`zenui::prelude` 是模块入口；宏默认生成 `::zenui::view::*`、`::zenui::style::*` 与 facade 根类型/函数，内部 crate 用显式宏根把同一组路径指向 `::zenui_runtime`；`zenui::ui` 是内部组件/行为 crate 的唯一公共路径，`zenui::shadcn` 是内部皮肤 crate 的唯一公共路径。根上的 `MountPlan`/`MountError`/`MountResult` 是宏输出冻结的别名，不对应第二个规范路径。
9. **稳定性与发布**（[ADR-0032](docs/adr/0032-public-api-tiers.md)）：Tier 1/2/3 按 crate 划分；公共报告/诊断类型优先 `#[non_exhaustive]`；sealed trait 只用于明确不允许下游实现的内部扩展点；`doc(hidden)` 不是可见性或 semver 边界；1.0 前全部 crate `publish = false`。
10. **测试与尺寸预算**：生产文件目标区间 500–1,500 行；SDK 生产文件硬上限 2,000 行，D13 引擎例外上限 3,000 行（当前 2 个：`crates/runtime/src/runtime/state.rs` 2,863、`crates/core/src/txn.rs` 2,621）。顶层集成测试目标按层分配：behavior 11、scene 5、property 1、ui 4、sdk 6、uia 2、windows 5、gallery 3、perf 2、engine 10，合计上限 49（当前 36 个）；每个目标必须在 `xtask` 的 `TEST_TARGETS` 登记所属层，未登记目标、失效登记项与超过层上限都让 `check-architecture` 失败。GPU、UIA 与 hidden smoke 在同一串行批次执行（`--test-threads=1`，不并行共享显示与合成资源）；`zenui-test-support` 只允许出现在 dev-dependencies。`size-report` 报告行数热点、每层目标占用与上限；`check-architecture` 同时编译只依赖公共 facade 的最小 consumer。当前 SDK 生产文件 919 个、593,376 行，39 个超过 1,500 行。

## 刻意不存在

- 没有全局 runtime 单例、进程级 UIA 树或第二份编辑状态；应用级状态属于应用 owner 或具体 activation。
- 没有第二棵用于 diff 的保留树；呈现是已提交快照的单向投影，滚动等呈现环境值不进入快照。
- 没有 `utils`/`common` 这类无领域归属的模块；新模块必须属于既有词汇、契约、引擎或平台层。
- 没有为所有平台预先抽象；`zenui-host` 只定义已存在的宿主能力，新平台实现同一组 trait。
- 不在 runtime 中暴露 renderer 或平台类型；不在 facade 中保留实现逻辑、状态机或 renderer/host 依赖。
- 1.0 前不发布任何 crate。除 `zenui-runtime` 的非默认 `test-support` feature（只由 dev-only 的 `zenui-test-support` 启用）、`zenui-style` 的非默认 `blob-encode` feature（仅供 `zenui-macro` 编译期编码 `ZCS1`/`ZCI1` 载荷，不进入纯静态运行期二进制），以及供纯静态/拉丁/零静态 `dwrite.dll` 应用裁剪二进制的默认开启 feature（`zenui` 拥有并转发 `dynamic-class`，`zenui-windows` / `zenui-render` 拥有并转发 `complex-scripts`，`zenui-render` 拥有 `system-fonts` 并由 Windows 宿主关闭以改走动态 `SystemFontProvider`）外，内部 crate 不额外引入 feature flag。
- 不把 `doc(hidden)` 当作公共面裁剪或 semver 边界；隐藏项仍可被依赖，稳定性承诺只来自 Tier 与规范路径。

## 公共 API 分层

| Tier | crate | 承诺 |
|---|---|---|
| 1（稳定） | `zenui`、`zenui-windows`、`zenui-macro`、`zenui-style` | SDK 公共面：semver、文档、prelude 与规范路径 |
| 2（进阶契约） | `zenui-gpu`、`zenui-dx12`、`zenui-render`、`zenui-host`、`zenui-presentation`、`zenui-test` | GPU 后端、自定义渲染器、宿主与测试宿主的契约：semver，但演进快于 Tier 1；公开类型优先 `#[non_exhaustive]` |
| 3（实现细节） | `zenui-core`、`zenui-view`、`zenui-runtime`、`zenui-behavior`、`zenui-ui`、`zenui-shadcn`、`zenui-css`、`zenui-tailwind` | 通过 facade 使用；直接依赖不承诺路径或模块稳定 |

验证 crate（`zenui-app`、`zenui-conformance`、`zenui-demo`、`zenui-gallery`、`zenui-perf`、`zenui-test-support`、`zenui-platform-tests`）与 `xtask` 不属于 Tier 1–3，也不发布；它们的依赖只服务仓库内验证。

### 规范路径

| 入口 | 内容 | 定义 crate |
|---|---|---|
| `zenui`（根） | runtime 发布的常用类型、宏函数（`view!`、`component`、`css!`、`recipe!`），以及它与契约共享的词汇 | `zenui-runtime`、`zenui-view`、`zenui-core`、`zenui-macro` |
| `zenui::model` | 行模型、字段与过滤身份、事务词汇、行集 | `zenui-core` |
| `zenui::style` | 唯一 CSS 级联与求值引擎、基础值类型（颜色、长度、不透明度、变换与布局/文本枚举）、`vocabulary` 词汇登记、`token` 与 `theme` 契约，以及 `cascade` 阶段与原点契约 | `zenui-style` |
| `zenui::view` | 输入契约：挂载计划、事件载荷、`Read`、handler 与挂载错误 | `zenui-view` |
| `zenui::presentation` | 呈现输出契约：节点身份、快照、增量与文本编辑状态 | `zenui-presentation` |
| `zenui::ui` | 组件与行为层：组件入口，行为经 `zenui::ui::behavior` 暴露 | `zenui-ui`、`zenui-behavior` |
| `zenui::shadcn` | 皮肤层：配方数据与部件皮肤 | `zenui-shadcn` |
| `zenui::prelude` | 高频稳定类型与宏的便利子集 | facade 汇总 |

`prelude` 不定义规范路径，也不承诺完整导出；新类型先进入规范路径，稳定且高频后才加入。完整路径表、宏契约与已移除的转发见 [facade 规范路径](docs/internals/facade-规范路径.md)。

## 验证

当前可执行的核对命令：

```sh,ignore
cargo metadata --format-version 1 --no-deps --locked   # crate 列表与 normal 边
cargo tree -p zenui --edges normal                     # facade 只出现十一个 workspace 依赖
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
cargo test --workspace --doc --locked
cargo test -p zenui-gallery --locked                     # gallery 交互单元测试
cargo run -p xtask --locked -- gate --pr                 # 统一特征单次编译 + 双泳道并发全量门禁
cargo run -p xtask --locked -- check-architecture        # 边、unsafe、分层预算与最小 consumer
cargo run -p xtask --locked -- size-report               # 行数热点与分层测试目标占用
cargo run -p xtask --features shaders --locked -- check-shaders # 离线 AOT 着色器一致性校验
```

`cargo tree -p zenui --edges normal` 的 workspace crate 只应出现 `zenui-core`、`zenui-style`、`zenui-css`、`zenui-tailwind`、`zenui-presentation`、`zenui-view`、`zenui-runtime`、`zenui-macro`、`zenui-behavior`、`zenui-ui` 与 `zenui-shadcn` 十一个；`zenui-gpu`、`zenui-dx12`、`zenui-render`、`zenui-host` 与 `zenui-windows` 不应出现（第三方依赖照常出现在树中）。`check-architecture` 执行同一核对，并额外检查 unsafe 边界、文件与分层测试目标预算、最小公共 consumer。

集成测试按行为所有者组织，共有 36 个顶层目标，按层登记在 `xtask/src/budgets.rs`。engine 的 10 个在 `crates/runtime/tests/<harness>/`（events、text、models、windows、turns、owners、schedule）、`crates/core/tests/model/`、`crates/app/tests/app/` 与 `crates/demo/tests/demo/`；sdk 的 5 个在 `crates/zenui/tests/app_flow/`、`crates/zenui/tests/sdk.rs`、`crates/zenui/tests/compile_fail.rs`、`crates/test/tests/test_host/` 与 `crates/conformance/tests/public_sdk/`；scene 的 3 个在 `crates/render/tests/{gpu.rs,renderer_probes.rs,scene/}`；windows 的 3 个在 `crates/windows/tests/{file_dialog,hidden_smoke}` 与 `crates/platform-tests/tests/windows_e2e/`；property 的 1 个在 `crates/test-support/tests/property/`；ui、uia 与 perf 各 1 个，分别在 `crates/zenui/tests/ui/`、`crates/windows/tests/uia_client/` 与 `crates/perf/tests/workloads/`；behavior 的 11 个在 `crates/behavior/tests/{kernel,locale,popup,roving,selection,drag,disclosure,tabs,menu,toast,tooltip}/`；gallery 层的 3 个额度保留给重写后的可见与交互验证目标。全工作区只有 `crates/zenui/tests/compile_fail.rs` 一个并行 `rustc` 编译失败套件。金字塔层级、命令与证据边界见[测试架构](docs/internals/测试架构.md)，可见 gallery 架构与页面清单见 [Gallery 与可见验证](docs/internals/gallery与黄金回归.md)。

## 相关文档

- [GLOSSARY.md](GLOSSARY.md)：共享领域词汇。
- [docs/adr](docs/adr/)：已接受的架构决策。
- [facade 规范路径](docs/internals/facade-规范路径.md)：公共入口、宏契约与 Tier 表。
- [词汇登记](docs/internals/词汇登记.md)：intrinsic、Role、属性键与事件键的类型化登记。
- [设计 token 与主题](docs/internals/token与主题.md)：token 类别、刻度、主题模式与高对比度契约。
- [技术架构](docs/internals/技术架构.md)：目标技术模型与身份、执行边界。
- [工作区治理](docs/internals/工作区治理.md)：成员继承、MSRV、lint 与尺寸基线。
- [测试架构](docs/internals/测试架构.md)：测试金字塔、按层 target 预算、串行规则与证据边界。
- [验证重点](docs/internals/验证重点.md)与[门禁覆盖](docs/internals/门禁覆盖.md)：行为证据到测试的映射。
