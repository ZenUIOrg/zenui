---
status: accepted
date: 2026-12-22
---

# CSS `will-change`、`contain` 与 `all` 简写支持

## 背景

在 S01–S09 与 CSS 滚动扩展落地后（[ADR-0086](0086-css-compatibility-boundary-and-verification-profile.md)、[ADR-0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md)、[ADR-0091](0091-css-scroll-behavior-and-scrollbar-extensions.md)），`CapabilityMatrix::CURRENT` 中仅剩最后三项 `Deferred("S07")` 属性：`will-change`、`contain` 与 `all` 简写，以及四项 Tailwind 4 内部槽位（`--tw-contain-{size,layout,paint,style}`）。

桌面界面在卡片列表虚拟化、动效预合成、独立组件样式复位与响应式尺寸容器之外的隔离场景中需要原生的 `contain`、`will-change` 与 `all` 语义，同时必须遵守零静默丢弃、`ComputedStyle` 内存预算、以及与现有 Render-Graph / Tier 1B 增量发射的一致性不变量。

## 决策

在 `CapabilityMatrix::CURRENT` 中完整放行 `will-change`、`contain` 与 `all`（全部标准属性的剩余 `Deferred` 条目归零），确立以下四项实现决策：

1. **单字节紧凑位集 IR 与闭默认能力校验（`zenui-style` / `zenui-tailwind`）**：
   - 新增 `ContainFlags(u8)`（存于 `NodeProps::contain`，与 `container_type` 共用对齐填充字节，零内联尺寸增长）与 `WillChangeFlags(u8)`（存于稀疏 `Effects::will_change_flags`），保持 `ComputedStyle <= 1,024 B`。
   - `contain` 支持 `none | strict | content | [size || inline-size || layout || style || paint]` 及含 `var()` 的空格组合列表（单源对接 Tailwind 4.3.5 `contain-*` 与 `--tw-contain-{size,layout,paint,style}` 槽位），拒绝冲突/重复关键字；`will-change` 与 `contain` 按规范记为不可动画属性（`@keyframes` 中合法解析并忽略）。
   - `will-change` 在 `CURRENT` 下仅接受 `auto`、`scroll-position`、`contents` 及受支持的标准 CSS 属性名列表（上限 64 项，拒绝排除关键字、未知或未支持属性），并派生层叠上下文、固定定位包含块、Backdrop Root 与增量合成提示位。
2. **精确的 `will-change` 副作用与 Tier 1B 跨 `1.0` 增量优化（`zenui-render`）**：
   - 严格对齐 W3C CSS Will Change 1 与 Filter Effects 2：`transform`/`translate`/`scale`/`rotate`/`filter`/`backdrop-filter`/`contain` 建立 `position: fixed`/`absolute` 包含块；`position` 仅建立 `position: absolute` 包含块与层叠上下文（放行 `position: fixed`）；`opacity`/`filter`/`backdrop-filter`/`mask`/`mask-image`/`clip-path`/`mix-blend-mode` 建立 Backdrop Root 与层叠上下文；`isolation`/`z-index`/`container-type`/`container` 仅建立层叠上下文；`scroll-position`/`contents`/纯绘制属性无额外层叠副作用。
   - 声明创建 Backdrop Root 的 `will-change`（如 `will-change: opacity`）已在 `opacity == 1.0` 时预分配稳定 `EffectNode`（`is_backdrop_root = true`、`isolation = true`），因此在 `incremental.rs` 中允许其在 `(0, 1]` 区间内跨 `1.0` 直接走 Tier 1B 原地 `EffectNode.opacity` 更新与持久目标局部编码（跨越 `0.0` 仍回退全量发射），且像素与全量渲染逐像素一致。
3. **单源 `contain` 布局、裁剪与尺寸隔离（`zenui-render`）**：
   - `contain: layout` 与 `contain: paint` 建立层叠上下文、`position: absolute`/`fixed` 包含块（经 `NodeStyleRef` 覆盖 `CoreStyle::is_containing_block` 对齐 Taffy Grid 静态定位）与独立块格式化上下文（同步写入 `taffy::Style::contain` 与块容器 `FlowRoot`），但不构成 Backdrop Root，后代 `backdrop-filter` 仍可透传采样外层背景。`contain: layout` 按 CSS Containment 2 将后代溢出视为墨水溢出（绘制与命中仍不裁剪，但不撑开祖先滚动容器与页面内容范围），且仅 `layout`（含 `content`/`strict`）抑制元素对外暴露基线。
   - `contain: paint` 经 `ResolvedStyle::effective_overflow_{x,y}` 将 `visible` 轴等价为 `Overflow::Clip`（内边距盒 + 内缩圆角裁剪绘制、命中与祖先可滚动溢出），不创建 `ScrollContainer` 或滚动条，且不改写 CSSOM `ComputedStyle.layout.overflow_{x,y}`（回写路径使用独立的 `paired_overflow_{x,y}`）。
   - `contain: size` 与 `contain: inline-size` 在 `CalcTaffyTree` 中通过临时隐藏子节点（`hide_children_of`）、零尺寸叶子探测及抑制 `<image>` / 多行 `<text-input>` 自然固有尺寸调用真实 Taffy 块/弹性/网格/叶子布局计算空盒尺寸，再固定 `known_dimensions`（保留父级 `available_space` 使自身百分比内边距仍按父级解析）执行真实子节点布局；纯 `size` / `inline-size` 按规范保留基线对齐。
4. **`all` 简写的 `CURRENT` 零静默降级契约（`zenui-style`）**：
   - `all` 在解析期仅接受 CSS-wide 关键字（`initial | inherit | unset | revert | revert-layer`）与 `var()`；在 `CURRENT` 展开阶段（`shorthand_targets_for`）严格限定于受支持标准物理长手，并按 CSS Cascade 5 排除 `direction` 与全部自定义属性 `--*`。
   - `eval_physical_slot` 将 `CssWideKeyword::Initial` 纳入 `check_resolved_s01_wide_outcome` 后验校验：若 `all: initial` / `unset` / `revert` / `revert-layer` 未被有效 `display` 或 `cursor` 声明覆盖且最终落入 S01 排除值（`display: inline` 或 `cursor: auto`），显式返回 `ResolveError::Capability`，杜绝静默降级。

## 后果

- `CapabilityMatrix::CURRENT` 中全部 `Deferred` 标准属性与 Tailwind 内部槽位彻底清零，作者面完整覆盖现代 CSS 隔离、合成提示与全属性复位原语。
- `will-change: opacity` 消除动画进出 `1.0` 边界时的整场景重发射，在持久目标下维持 O(K) 局部编码与零像素偏差。
- `CalcTaffyTree` 复用 Taffy 原生容器与叶子算法完成尺寸隔离，零平行布局公式，避免与 `aspect-ratio`、网格显式轨道和百分比内边距漂移。

## 考虑过的选项

- **在 `contain: paint` 中直接改写 `ComputedStyle.layout.overflow_{x,y}` 为 `Clip`**：会污染 CSSOM 计算值并使 `cascade_legacy_project` 行为分叉，拒绝；改为在 `ResolvedStyle` 区分 `paired_overflow_{x,y}` 与 `effective_overflow_{x,y}`。
- **在解析期直接拒绝 `all: initial` / `all: unset`**：会阻断标准的 `all: initial; display: block; cursor: default` 与 `all: unset; display: flex` 惯用复位写法，拒绝；改为在 resolve 落定后对未覆盖落入 `inline` / `auto` 的结果执行 fail-closed 校验。
- **为 `contain: size` 手写独立的简化盒尺寸公式**：难以与 Taffy 的 `box-sizing`、显式网格轨道、`aspect-ratio` 和 `calc()` 保持一致，拒绝；改为通过 `hide_children_of` 直接复用 Taffy 原生布局算法。
