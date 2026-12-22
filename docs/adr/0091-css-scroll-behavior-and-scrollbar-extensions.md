---
status: accepted
date: 2026-12-22
supersedes: [0088]
---

# CSS 滚动扩展与滚动条样式：单源场景求解与宿主共享平滑状态机

## 背景

[ADR-0010](0010-scroll-is-presentation-state.md) 与 [ADR-0048](0048-nested-scroll-containers.md) 确立了窗口根与嵌套元素滚动容器的呈现状态所有权模型，[ADR-0088](0088-unified-computed-value-motion-presence-and-target-layout.md) 在落地统一计算值动效引擎时将 33 项非动效滚动属性（`scroll-snap-*`、`scroll-margin-*`、`scroll-padding-*`、`scrollbar-gutter`、`scrollbar-color`、`overscroll-behavior-*` 与 `scroll-behavior`）暂留为 `Deferred("S06")`。

随着布局、绘制、增量发射与动效主干收口，桌面界面组件（分页卡片、侧栏列表、吸顶滚动区、自定义滚动条皮肤与无抖动滚动条槽位）需要原生支持完整 CSS 滚动扩展词汇且不破坏「偏移归宿主所有、场景单向投影、零双份状态」的不变量。

## 决策

部分取代 [ADR-0088](0088-unified-computed-value-motion-presence-and-target-layout.md) 中关于「非动效 `scroll-*` 属性在 `CapabilityMatrix::CURRENT` 中保留 `Deferred { step: "S06" }` 门禁」的条款（保留其单一前置 `Animate` 引擎、Presence、L2 目标布局与悬停振荡锁的全部其余条款），确立以下四项实现决策：

1. **类型化紧凑 IR 与零静默丢弃门禁（`zenui-style` / `zenui-tailwind`）**：
   - 在 `CapabilityMatrix::CURRENT` 中完整放行全部 33 项 CSS 滚动扩展属性及 3 项 Tailwind 槽位（`--tw-scroll-snap-strictness`、`--tw-scrollbar-thumb`、`--tw-scrollbar-track`），通过单源闭默认解析器校验值语法、`var()` 嵌套回退与任意值数据类型提示（`scroll-margin*` 仅 `<length>`，`scroll-padding*` 支持 `<length>` 与 `<percentage>`）。
   - `ComputedStyle::props` 使用紧凑 `Copy` 枚举/定点结构体承载计算值（保持 `ComputedStyle <= 1,024 B` 预算），支持物理/逻辑方向映射、显式 `inherit`/`reset`、`forced-colors` 下 `scrollbar-color -> auto`、`currentColor` 重同步，以及 `Animate` 阶段的连续插值（`scroll-margin-*`、`scroll-padding-*`、`scrollbar-color`）与 50% 离散过渡。
2. **场景单源几何与 `scrollbar-gutter` 布局/裁剪分离（`zenui-render`）**：
   - 稀疏装箱的 `ScrollStyle` 仅在非默认时挂载，零常驻开销。
   - `scrollbar-gutter: stable [both-edges]` 仅在块轴滚动容器（`overflow-y: auto | scroll | hidden`）且 `scrollbar-width > 0` 时预留 `scrollbar_width + 2 × INSET` 固定槽宽，通过 `CalcArena::Offset` 单源同步到 Taffy 内边距（`box-sizing: content-box` 下同步扣减显式 `width`/`min-width`/`max-width`，对 `auto` 与固有尺寸关键字保持原样），并记录 `PreGutterBox` 供 `motion_pass` 还原后单次重算，杜绝动效帧重复叠加；子内容按扣除槽宽后的 `padding_box` 裁剪，垂直滚动条绘于保留槽内。
   - `Scene` 暴露单源 `ScrollContainer::snapport()`、`scroll_snap_targets()`、`snap_offset_for(..., SnapScrollKind)` 与 `scroll_chain_at_axis()`；`SnapScrollKind::Directional` 与 `SnapScrollKind::Endpoint` 区分方向性滚动（滚轮、翻页、`scrollBy`、UIA 步进，遵守 `scroll-snap-stop: always` 与前进过滤）与终点跳转（`scrollTo`、`Home`/`End`、拖动松手、显露、UIA 百分比）；`overscroll-behavior-{x,y}` 按轴在任一 `auto | scroll | hidden` 滚动容器处阻断传播（`visible | clip` 不阻断）。
3. **宿主共享的确定性平滑滚动状态机（`SmoothScrollTracker`）**：
   - `zenui-render` 提供不含系统时钟调用的 `SmoothScrollTracker`（由外部注入 `Duration` 增量驱动三次缓出曲线，`reduced_motion == true` 时瞬时落位，内容收缩时以当前偏移重锚剩余时长保持严格单调），由 `zenui-windows`（复用 `MOTION_TIMER`）与 `zenui-test`（复用 `TestApp::advance_motion`）共享同一状态机。
   - `scroll-behavior: smooth` 作用于 `scroll_to`/`scroll_by`/`scroll_into_view`、键盘翻页、滚动条轨道点击与拖动松手吸附；滚轮、直接按下/拖动 thumb、UIA 动作与编辑器 caret 显露保持即时落位并立即取消目标容器在途平滑过渡。
4. **范围边界**：
   - 窗口根水平滚动、RTL 负侧常规流溢出与滚动锚定（`overflow-anchor`）仍不在当前契约内；`will-change`/`contain`/`all` 另行独立规划。

## 后果

- 33 项 CSS 滚动属性与 Tailwind `scroll-*`/`snap-*`/`overscroll-*`/`scrollbar-*` 工具类在级联、布局、裁剪、GPU 绘制、Win32 宿主与 `zenui-test` 之间端到端单源闭环，零 `Deferred("S06")` 残留。
- `scrollbar-gutter` 的 `PreGutterBox` 快照机制保证任意动画与离散过渡期间布局零抖动，且 `CalcArena` 去重使纯绘制过渡维持 `layout_diff == false`。
- 平滑滚动与动效时钟共享同一确定性推进接口，离线场景、GPU 像素与 Windows 宿主测试均可 100% 确定性验证。

## 考虑过的选项

- **在 `zenui-windows` 与 `zenui-test` 各自实现一套平滑滚动插值**：会产生双份缓动曲线与收缩重锚分叉，拒绝；改为在 `zenui-render` 提供纯确定性 `SmoothScrollTracker` 由双宿主复用。
- **把 `scrollbar-gutter` 直接写死进 `target_style` 而不记录 `PreGutterBox`**：会在任何 CSS 动画/过渡叠加时重复累加槽宽或无法在 `auto <-> stable` 离散过渡中撤销目标槽宽，拒绝。
