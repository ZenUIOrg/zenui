# 架构决策记录

本目录保存决策记录。ADR 是 append-only：接受后不改正文；状态、日期和取代关系可以更新。
新决策写新 ADR，并在两边登记 `supersedes` / `superseded_by`。当前行为以 [ARCHITECTURE.md](../../ARCHITECTURE.md)、[internals](../internals/) 与测试为准，ADR 只解释为什么。

| 编号 | 标题 | 状态 | 日期 | 取代关系 |
|---|---|---|---|---|
| [0001](0001-windows-host-raw-win32.md) | Windows host uses raw Win32 in a separate crate | superseded-in-part | 2026-11-20 | superseded by [0095](0095-acyclic-gpu-crate-dag-and-backend-boundary.md) |
| [0002](0002-presentation-pipeline.md) | Presentation is a one-way snapshot → scene → surface pipeline | accepted | 2026-11-20 | - |
| [0003](0003-native-renderer-stack.md) | First native renderer reuses the native_poc stack | superseded-in-part | 2026-11-20 | superseded by [0095](0095-acyclic-gpu-crate-dag-and-backend-boundary.md), [0096](0096-zero-vello-parity-gate-inline-sparse-strips-and-external-textures.md), [0097](0097-dual-track-color-pipeline-visual-slices-and-render-graph-v3.md) |
| [0004](0004-native-input-identity.md) | Native input dispatches by stable node ID and edits in the runtime | accepted | 2026-11-20 | - |
| [0005](0005-windows-acceptance-environment.md) | Windows acceptance combines a CI smoke test with real-machine checks | accepted | 2026-11-20 | - |
| [0006](0006-presentation-transients-and-style-resolution.md) | Host owns presentation transients; the scene resolves styles | accepted | 2026-11-22 | - |
| [0007](0007-window-catalog-and-close-epoch.md) | Window activations own UI state; the runtime owns close epochs | accepted | 2026-11-22 | - |
| [0008](0008-file-picker-host-tasks.md) | File pickers are host tasks with explicit job ownership | superseded-in-part | 2026-11-22 | superseded by [0009](0009-file-dialog-family.md), [0016](0016-ole-file-drop-target.md) |
| [0009](0009-file-dialog-family.md) | File dialogs are one host-task family with kind-specific fields | accepted | 2026-11-23 | supersedes [0008](0008-file-picker-host-tasks.md) |
| [0010](0010-scroll-is-presentation-state.md) | Scroll is host-owned presentation state over the full snapshot | superseded-in-part | 2026-11-22 | superseded by [0011](0011-windowed-for-mounting.md), [0048](0048-nested-scroll-containers.md), [0100](0100-scrollbar-drag-fast-path-and-pointer-consumption.md) |
| [0011](0011-windowed-for-mounting.md) | ADR-0011: Windowed `For` mounting over a declared row extent | accepted | 2026-11-23 | supersedes [0010](0010-scroll-is-presentation-state.md); superseded by [0048](0048-nested-scroll-containers.md) |
| [0012](0012-uia-derived-tree-and-action-queue.md) | ADR-0012: The UIA tree is derived per HWND and writes cross one action queue | accepted | 2026-11-24 | - |
| [0013](0013-menu-and-tray-host-services.md) | 菜单与托盘是运行时命令路径上的宿主服务 | superseded-in-part | 2026-11-24 | 节点级上下文菜单由 [0043](0043-node-level-context-menu-runtime.md) 取代 |
| [0014](0014-text-edit-history.md) | Text edit history is runtime-local and the model stays the value authority | superseded-in-part | 2026-11-22 | superseded by [0019](0019-text-edit-origin-and-revision.md) |
| [0015](0015-clipboard-host-capability.md) | Clipboard is a host capability over the committed selection and edit reducer | accepted | 2026-11-25 | - |
| [0016](0016-ole-file-drop-target.md) | File drops use one OLE IDropTarget per visible handled window | accepted | 2026-11-25 | supersedes [0008](0008-file-picker-host-tasks.md) |
| [0017](0017-device-loss-recovery.md) | Device loss is signal-classified and recovered with bounded attempts | superseded-in-part | 2026-11-25 | superseded by [0098](0098-dxgi-flip-sequential-dirty-rects-and-low-latency-frame-pacing.md) |
| [0018](0018-application-session-and-quit.md) | 应用会话按显式策略结束，不依赖最后一个窗口的隐式退出 | accepted | 2026-11-24 | - |
| [0019](0019-text-edit-origin-and-revision.md) | Text edit lineage classifies settlements, stale values and external resets | accepted | 2026-11-26 | supersedes [0014](0014-text-edit-history.md) |
| [0020](0020-application-segmentation-data.md) | Application segmentation data enters Parley through its dictionary provider | superseded-in-part | 2026-11-26 | superseded by [0102](0102-default-features-release-profiles-and-d3d12-shadow-lut.md) |
| [0021](0021-text-assets-contract.md) | Text assets are validated at cache construction and default to no system fallback | accepted | 2026-11-26 | - |
| [0022](0022-system-preferences.md) | System preferences are host inputs for high contrast and text scale | superseded-in-part | 2026-11-26 | superseded by [0073](0073-style-engine-is-a-css-cascade.md) |
| [0026](0026-published-presentation-updates-and-deltas.md) | ADR-0026: Published presentation updates and renderer-side delta application | accepted | 2026-11-27 | - |
| [0027](0027-reactive-slot-recycling-and-cleanup.md) | Signal/Memo 槽位回收、消费者索引与 owner cleanup 边界 | accepted | 2026-11-28 | - |
| [0028](0028-virtual-workspace-and-facade.md) | 虚拟 workspace 与 `crates/zenui` facade | superseded-in-part | 2026-12-01 | superseded by [0033](0033-external-renderer-composition.md) |
| [0029](0029-presentation-contract.md) | `zenui-presentation` 呈现输出契约 | superseded-in-part | 2026-12-01 | superseded by [0081](0081-presentation-carries-the-interned-style-set-handle.md) |
| [0030](0030-view-contract.md) | `zenui-view` 输入契约 | accepted | 2026-12-01 | - |
| [0031](0031-host-contract.md) | `zenui-host` 宿主能力契约 | accepted | 2026-12-01 | - |
| [0032](0032-public-api-tiers.md) | 公共 API 分层与发布策略 | superseded | 2026-12-01 | superseded by [0055](0055-ui-crate-and-facade.md) |
| [0033](0033-external-renderer-composition.md) | 外部渲染器叠加合成与原型退役 | superseded-in-part | 2026-12-01 | supersedes [0028](0028-virtual-workspace-and-facade.md); superseded by [0096](0096-zero-vello-parity-gate-inline-sparse-strips-and-external-textures.md) |
| [0034](0034-documentation-lifecycle.md) | 文档按生命周期分区，并让可判定的事实进入 check-docs | accepted | 2026-12-01 | - |
| [0035](0035-event-routing-turn-and-handler-outcomes.md) | 事件路由、turn 与处理器结果契约 | accepted | 2026-12-01 | - |
| [0036](0036-user-closure-panic-containment.md) | 用户闭包 panic containment 与恢复 | superseded-in-part | 2026-12-01 | superseded by [0099](0099-reactive-engine-v2-push-pull-tarjan-scc-and-soa-arenas.md) |
| [0037](0037-data-positions-read-sources-and-once.md) | 数据位置、读源与一次性快照 | superseded-in-part | 2026-12-01 | superseded by [0099](0099-reactive-engine-v2-push-pull-tarjan-scc-and-soa-arenas.md) |
| [0038](0038-reactive-commit-pipeline-and-structure-write-gate.md) | 响应式提交管线与结构写入门 | superseded-in-part | 2026-12-01 | superseded by [0104](0104-generic-reactive-row-store-and-extract-todo-domain.md) |
| [0039](0039-generic-row-identity-and-for-data-entry.md) | 通用行身份与 `For` 数据入口 | superseded-in-part | 2026-12-01 | superseded by [0104](0104-generic-reactive-row-store-and-extract-todo-domain.md) |
| [0040](0040-unified-ui-node-arena-and-presentation-identity.md) | 统一 UI 节点 arena 与呈现身份 | accepted | 2026-12-01 | - |
| [0041](0041-public-test-host.md) | 公共测试宿主 `zenui-test` | accepted | 2026-12-01 | - |
| [0042](0042-incremental-presentation-contract.md) | 增量呈现契约：快照结构共享、保留布局与 damage | superseded-in-part | 2026-12-01 | superseded by [0078](0078-incremental-emit-and-damage-closed-encode.md), [0094](0094-incremental-viewport-resize-and-native-dcomp-sync.md) |
| [0043](0043-node-level-context-menu-runtime.md) | 节点级上下文菜单的运行时契约 | accepted | 2026-12-01 | supersedes [0013](0013-menu-and-tray-host-services.md) |
| [0044](0044-typed-vocabulary-and-semantics.md) | 类型化词汇与语义：单一 registry、封闭 Role、快照 Semantics | accepted | 2026-12-01 | - |
| [0045](0045-design-tokens-and-theming.md) | 设计 token、样式词表与主题 | superseded-in-part | 2026-12-01 | superseded by [0067](0067-bounded-relation-conditions-and-skin-as-data.md), [0073](0073-style-engine-is-a-css-cascade.md) |
| [0046](0046-element-references-and-component-capabilities.md) | ElementRef 与组件能力 | superseded-in-part | 2026-12-01 | 计时能力由 [0063](0063-runtime-deadline-scheduling.md) 取代（已接受）；dismiss 与 set_timer 由 [0065](0065-element-ref-capability-surface.md) 移除（已接受）；dismiss 生命周期由 [0064](0064-overlay-facts-and-lifecycle.md) 取代（已接受） |
| [0047](0047-unified-pointer-input.md) | 统一指针、悬停、滚轮与笔/触控输入 | accepted | 2026-12-01 | - |
| [0048](0048-nested-scroll-containers.md) | 嵌套滚动容器与视口虚拟化 | accepted | 2026-12-01 | supersedes [0010](0010-scroll-is-presentation-state.md), [0011](0011-windowed-for-mounting.md) |
| [0049](0049-overlay-stacking-and-anchored-placement.md) | Overlay 层、层叠与锚点放置 | accepted | 2026-12-01 | - |
| [0050](0050-focus-scopes-and-roving-focus.md) | 焦点作用域、模态语义与 roving focus | accepted | 2026-12-01 | - |
| [0051](0051-text-editor-model.md) | 文本编辑器模型：多行、内部滚动与输入变体 | superseded-in-part | 2026-12-01 | superseded by [0101](0101-text-caret-hittest-and-multiclick-semantics.md) |
| [0052](0052-renderer-owned-motion-and-paint-effects.md) | Renderer 拥有的动效、阴影与变换 | superseded-in-part | 2026-12-01 | superseded by [0077](0077-paint-groups-and-transform-aware-hit-testing.md), [0079](0079-motion-on-computed-values.md) |
| [0053](0053-behavior-kernel.md) | 行为内核：显式状态机与命令 | accepted | 2026-12-01 | - |
| [0054](0054-uia-contract-matrix.md) | UIA 契约矩阵与真实性 | accepted | 2026-12-01 | - |
| [0055](0055-ui-crate-and-facade.md) | UI crate、facade 与宏根路径 | superseded-in-part | 2026-12-01 | supersedes [0032](0032-public-api-tiers.md); superseded by [0105](0105-vertical-component-isolation-and-single-source-shadcn-registry.md) |
| [0056](0056-component-api-conventions.md) | 组件 API 约定 | superseded-in-part | 2026-12-01 | superseded by [0066](0066-unstyled-primitives-and-part-model.md) |
| [0057](0057-test-architecture-and-budgets.md) | 测试架构、预算与确定性验证 | accepted | 2026-12-01 | - |
| [0058](0058-direction-rtl-and-locale.md) | 方向、RTL 与 locale 约定 | accepted | 2026-12-01 | - |
| [0059](0059-image-content-leaf.md) | 2D 图像内容叶与图像管线 | accepted | 2026-12-01 | - |
| [0060](0060-grid-and-size-conditions.md) | Grid 布局模式与尺寸条件 | superseded-in-part | 2026-12-01 | superseded by [0073](0073-style-engine-is-a-css-cascade.md) |
| [0061](0061-color-glyphs-and-emoji-fallback.md) | 彩色字形与 Emoji 回退 | accepted | 2026-12-01 | - |
| [0062](0062-window-framed-overlays.md) | 窗口框架 overlay 与模态层 | accepted | 2026-12-03 | - |
| [0063](0063-runtime-deadline-scheduling.md) | 运行时截止调度与注入时钟 | accepted | 2026-12-04 | supersedes [0046](0046-element-references-and-component-capabilities.md) |
| [0064](0064-overlay-facts-and-lifecycle.md) | Overlay 事实交付与生命周期关闭 | accepted | 2026-12-04 | supersedes [0046](0046-element-references-and-component-capabilities.md) |
| [0065](0065-element-ref-capability-surface.md) | ElementRef 能力面收口：移除 dismiss 与 set_timer | accepted | 2026-12-04 | supersedes [0046](0046-element-references-and-component-capabilities.md) |
| [0066](0066-unstyled-primitives-and-part-model.md) | 原语去样式化与部件模型 | superseded-in-part | 2026-12-06 | supersedes [0056](0056-component-api-conventions.md); superseded by [0074](0074-cascade-order-follows-tailwind.md) |
| [0067](0067-bounded-relation-conditions-and-skin-as-data.md) | 有界关系条件与皮肤即数据 | superseded-in-part | 2026-12-06 | supersedes [0045](0045-design-tokens-and-theming.md); superseded by [0069](0069-condition-stacking.md), [0073](0073-style-engine-is-a-css-cascade.md), [0076](0076-authoring-surfaces-and-css-text.md) |
| [0068](0068-shadcn-skin-crate-and-second-public-path.md) | zenui-shadcn 皮肤 crate 与第二条公共路径 | superseded-in-part | 2026-12-06 | superseded by [0074](0074-cascade-order-follows-tailwind.md), [0105](0105-vertical-component-isolation-and-single-source-shadcn-registry.md) |
| [0069](0069-condition-stacking.md) | 条件叠加表示与叠加 rank | superseded | 2026-12-06 | supersedes [0067](0067-bounded-relation-conditions-and-skin-as-data.md); superseded by [0073](0073-style-engine-is-a-css-cascade.md) |
| [0070](0070-shadcn-theme-roles-and-oklch.md) | shadcn 语义颜色角色、oklch 转换与对比度契约 | superseded-in-part | 2026-12-06 | superseded by [0072](0072-high-contrast-state-fills.md), [0073](0073-style-engine-is-a-css-cascade.md), [0105](0105-vertical-component-isolation-and-single-source-shadcn-registry.md) |
| [0071](0071-apg-pattern-validation.md) | APG pattern 校验的归属与扫描方式 | accepted | 2026-12-06 | - |
| [0072](0072-high-contrast-state-fills.md) | 高对比度下悬停与按下底色不反色 | superseded-in-part | 2026-12-06 | supersedes [0070](0070-shadcn-theme-roles-and-oklch.md); superseded by [0073](0073-style-engine-is-a-css-cascade.md) |
| [0073](0073-style-engine-is-a-css-cascade.md) | 样式引擎按 CSS 级联建模，Tailwind 是前端 | accepted | 2026-12-06 | supersedes [0022](0022-system-preferences.md), [0045](0045-design-tokens-and-theming.md), [0060](0060-grid-and-size-conditions.md), [0067](0067-bounded-relation-conditions-and-skin-as-data.md), [0069](0069-condition-stacking.md), [0070](0070-shadcn-theme-roles-and-oklch.md), [0072](0072-high-contrast-state-fills.md) |
| [0074](0074-cascade-order-follows-tailwind.md) | 级联顺序取自 Tailwind v4.3.5 | accepted | 2026-12-06 | supersedes [0066](0066-unstyled-primitives-and-part-model.md), [0068](0068-shadcn-skin-crate-and-second-public-path.md) |
| [0075](0075-box-model-and-css-defaults.md) | 盒模型与 CSS 默认值 | accepted | 2026-12-06 | - |
| [0076](0076-authoring-surfaces-and-css-text.md) | 作者面：运行时 class、开放属性、CSS 文本与作用域样式表 | superseded-in-part | 2026-12-06 | supersedes [0067](0067-bounded-relation-conditions-and-skin-as-data.md); superseded by [0102](0102-default-features-release-profiles-and-d3d12-shadow-lut.md) |
| [0077](0077-paint-groups-and-transform-aware-hit-testing.md) | 绘制组、变换后的几何消费者与层叠上下文 | superseded-in-part | 2026-12-06 | supersedes [0052](0052-renderer-owned-motion-and-paint-effects.md); superseded by [0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md) |
| [0078](0078-incremental-emit-and-damage-closed-encode.md) | 增量发射与损伤闭合编码 | accepted | 2026-12-06 | supersedes [0042](0042-incremental-presentation-contract.md) |
| [0079](0079-motion-on-computed-values.md) | 计算值上的动效与布局过渡 | accepted | 2026-12-06 | supersedes [0052](0052-renderer-owned-motion-and-paint-effects.md) |
| [0080](0080-change-reason-and-source.md) | change 的原因与来源词表 | superseded-in-part | 2026-12-06 | superseded by [0085](0085-change-reason-desktop-vocabulary.md) |
| [0081](0081-presentation-carries-the-interned-style-set-handle.md) | 呈现契约携带驻留的 StyleSet 句柄 | accepted | 2026-12-07 | supersedes [0029](0029-presentation-contract.md) |
| [0082](0082-unified-controller-kernel.md) | 统一控制器内核 | accepted | 2026-12-07 | - |
| [0083](0083-overlay-host-and-programmatic-overlays.md) | Overlay Host 与代码打开的 confirm / toast | accepted | 2026-12-07 | - |
| [0084](0084-shared-live-region-announcer.md) | 共享实时区域播报器 | accepted | 2026-12-07 | - |
| [0085](0085-change-reason-desktop-vocabulary.md) | 桌面组件 ChangeReason 词表补齐与 Web-only 边界 | accepted | 2026-12-08 | supersedes [0080](0080-change-reason-and-source.md) |
| [0086](0086-css-compatibility-boundary-and-verification-profile.md) | 样式引擎 CSS 兼容性边界、参考验证档与收敛策略 | accepted | 2026-12-15 | - |
| [0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md) | 统一 WGSL Render-Graph 滤镜与效果合成架构 | superseded-in-part | 2026-12-20 | supersedes [0077](0077-paint-groups-and-transform-aware-hit-testing.md); superseded by [0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md), [0096](0096-zero-vello-parity-gate-inline-sparse-strips-and-external-textures.md), [0097](0097-dual-track-color-pipeline-visual-slices-and-render-graph-v3.md) |
| [0088](0088-unified-computed-value-motion-presence-and-target-layout.md) | 统一计算值动效引擎、渲染器托管 Presence 与缓存目标布局 | superseded-in-part | 2026-12-20 | superseded by [0091](0091-css-scroll-behavior-and-scrollbar-extensions.md), [0093](0093-decouple-motion-from-high-contrast.md) |
| [0089](0089-unified-optimal-line-breaking-and-text-engine.md) | 统一最优断行引擎与 S08 文本排版扩展 | accepted | 2026-12-21 | - |
| [0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md) | 统一 WGSL Render-Graph v2：`mask-*` 与 `backdrop-filter` 合成架构 | superseded-in-part | 2026-12-22 | supersedes [0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md); superseded by [0096](0096-zero-vello-parity-gate-inline-sparse-strips-and-external-textures.md), [0097](0097-dual-track-color-pipeline-visual-slices-and-render-graph-v3.md) |
| [0091](0091-css-scroll-behavior-and-scrollbar-extensions.md) | CSS 滚动扩展与滚动条样式：单源场景求解与宿主共享平滑状态机 | accepted | 2026-12-22 | supersedes [0088](0088-unified-computed-value-motion-presence-and-target-layout.md) |
| [0092](0092-css-will-change-contain-and-all-shorthand.md) | CSS `will-change`、`contain` 与 `all` 简写支持 | accepted | 2026-12-22 | - |
| [0093](0093-decouple-motion-from-high-contrast.md) | 动效门控与系统高对比度正交解耦 | accepted | 2026-12-23 | supersedes [0088](0088-unified-computed-value-motion-presence-and-target-layout.md) |
| [0094](0094-incremental-viewport-resize-and-native-dcomp-sync.md) | 视口增量级联布局与原生标题栏 DirectComposition 同步缩放 | superseded-in-part | 2026-12-25 | supersedes [0042](0042-incremental-presentation-contract.md); superseded by [0098](0098-dxgi-flip-sequential-dirty-rects-and-low-latency-frame-pacing.md) |
| [0095](0095-acyclic-gpu-crate-dag-and-backend-boundary.md) | 无环对称 GPU Crate DAG、安全后端抽象与 `unsafe` 审计边界 | accepted | 2026-12-27 | supersedes [0001](0001-windows-host-raw-win32.md), [0003](0003-native-renderer-stack.md) |
| [0096](0096-zero-vello-parity-gate-inline-sparse-strips-and-external-textures.md) | `vello_gpu` 退休判据、内联 `SparseStrips` 与外部纹理句柄 | accepted | 2026-12-27 | supersedes [0003](0003-native-renderer-stack.md), [0033](0033-external-renderer-composition.md), [0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md), [0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md) |
| [0097](0097-dual-track-color-pipeline-visual-slices-and-render-graph-v3.md) | 每窗口双轨色彩契约、跨视觉切片与 Render-Graph v3 单队列多 Pass 调度 | accepted | 2026-12-27 | supersedes [0003](0003-native-renderer-stack.md), [0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md), [0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md) |
| [0098](0098-dxgi-flip-sequential-dirty-rects-and-low-latency-frame-pacing.md) | DXGI `FLIP_SEQUENTIAL` 零越界局部呈现状态机与低延迟帧调度 | accepted | 2026-12-27 | supersedes [0017](0017-device-loss-recovery.md), [0094](0094-incremental-viewport-resize-and-native-dcomp-sync.md) |
| [0099](0099-reactive-engine-v2-push-pull-tarjan-scc-and-soa-arenas.md) | 响应式内核 2.0：6 态 Push-Pull、Tarjan 原子 SCC 与安全 SoA 存储 | accepted | 2026-12-27 | supersedes [0036](0036-user-closure-panic-containment.md), [0037](0037-data-positions-read-sources-and-once.md) |
| [0100](0100-scrollbar-drag-fast-path-and-pointer-consumption.md) | 滚动条 thumb 拖动输入快路径、客户区 `WM_POINTER*` 消费与流式批处理预算 | accepted | 2026-12-28 | supersedes [0010](0010-scroll-is-presentation-state.md) |
| [0101](0101-text-caret-hittest-and-multiclick-semantics.md) | 文本光标指标、垂直优先命中与多击选段契约 | accepted | 2026-12-30 | supersedes [0051](0051-text-editor-model.md) |
| [0102](0102-default-features-release-profiles-and-d3d12-shadow-lut.md) | 默认关闭按需重型特性、分级发布 Profile 与 D3D12 阴影 LUT 默认化 | superseded-in-part | 2026-12-31 | supersedes [0020](0020-application-segmentation-data.md), [0076](0076-authoring-surfaces-and-css-text.md); superseded by [0103](0103-engine-content-presets-and-two-layer-fail-closed.md), [0104](0104-generic-reactive-row-store-and-extract-todo-domain.md) |
| [0103](0103-engine-content-presets-and-two-layer-fail-closed.md) | 引擎内容分级预设、原子能力门控与双层闭默认握手 | superseded-in-part | 2027-01-01 | supersedes [0102](0102-default-features-release-profiles-and-d3d12-shadow-lut.md); superseded by [0106](0106-render-gpu-split-zune-png-and-default-preset-trim.md) |
| [0104](0104-generic-reactive-row-store-and-extract-todo-domain.md) | 通用响应式行 Store、统一写入门与迁出 Todo 领域模型 | accepted | 2027-01-01 | supersedes [0038](0038-reactive-commit-pipeline-and-structure-write-gate.md), [0039](0039-generic-row-identity-and-for-data-entry.md), [0102](0102-default-features-release-profiles-and-d3d12-shadow-lut.md) |
| [0105](0105-vertical-component-isolation-and-single-source-shadcn-registry.md) | 全纵向逐组件隔离、单源 `shadcn` 注册表与双模式分发 | accepted | 2027-01-01 | supersedes [0055](0055-ui-crate-and-facade.md), [0068](0068-shadcn-skin-crate-and-second-public-path.md), [0070](0070-shadcn-theme-roles-and-oklch.md) |
| [0106](0106-render-gpu-split-zune-png-and-default-preset-trim.md) | 渲染器可选 GPU 拆分、单栈 PNG 解码、零 `build.rs` 与默认预设收敛 | accepted | 2027-01-02 | supersedes [0103](0103-engine-content-presets-and-two-layer-fail-closed.md) |
| 0023 | （未使用） | - | - | 编号保留，不复用 |
| 0024 | （未使用） | - | - | 编号保留，不复用 |
| 0025 | （未使用） | - | - | 编号保留，不复用 |

编号 0023–0025 没有对应文件；按“编号不复用”的约定保留，不补号。
