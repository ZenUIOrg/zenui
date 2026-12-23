---
status: accepted
date: 2026-12-23
supersedes: [0088]
---

# 动效门控与系统高对比度正交解耦

## 背景

[ADR-0088](0088-unified-computed-value-motion-presence-and-target-layout.md) 确立了统一前置计算值动效引擎 `MotionEngine` 与渲染器托管 `MotionPresence`，但在其“减少动态与高对比度”条款中沿用了旧实现惯例，将系统高对比度（`high_contrast`）与减少动态（`reduced_motion`）合并为 `reduced_motion || high_contrast` 共同跳过全部过渡、Presence、无限循环与有限关键帧动画。

在单引擎收口过程中，把高对比度强行绑定为“关闭全部动画”与平台和标准模型存在两处冲突：

1. **Windows 辅助功能偏好本身相互独立**：Windows 系统将“视觉效果 → 动画效果”（映射为 `reduced_motion` / `prefers-reduced-motion: reduce`）与“对比度主题”（映射为 `high_contrast` / `forced-colors: active` / `prefers-contrast: more`）拆分为两个独立开关。启用高对比度但保留系统动画的用户不应被框架强制剥夺动效反馈。
2. **W3C CSS 规范与 `prefers-reduced-motion` 单源语义**：CSS Media Queries Level 5 与 CSS Color Adjustment Level 1（Forced Colors）分别独立建模 `prefers-reduced-motion` 与 `forced-colors` / `prefers-contrast`；高对比度只改变强制调色板与颜色回退，不隐式改写 `transition` / `animation` 时间线。

## 决策

本决策仅取代 [ADR-0088](0088-unified-computed-value-motion-presence-and-target-layout.md) 中“减少动态与高对比度”合并门控条款，其余架构决策继续有效：

1. **单一动效抑制门控（`!reduced_motion`）**：`MotionEngine` 与 `MotionPresence` 仅依据 `SceneEnv::reduced_motion()` 决定是否跳过过渡、Presence 进出场与无限循环并将有限 `@keyframes` 直接落至终态（报告 `Scene::is_animating() == false`）。
2. **与系统高对比度严格正交**：`SceneEnv::high_contrast()`（及 `forced-colors: active`、`prefers-contrast: more`）仅作用于主题与强制颜色解析，不再关闭过渡、Presence、`@keyframes` 或循环动画；若用户同时需要高对比度与静止界面，由操作系统或测试环境显式开启 `reduced_motion`。
3. **测试与宿主一致透传**：Windows 宿主（`SystemPreferences`）与 `zenui-test`（`set_preferences`）各自独立透传 `reduced_motion` 与 `high_contrast`，不再在渲染器内部隐式求并。

## 后果

- 渲染器动效门控与 `@media (prefers-reduced-motion: reduce)` / Tailwind `motion-reduce:`、`@media (forced-colors: active)` / Tailwind `forced-colors:` 语义完全一致，消除“媒体查询认为未降动态但时间线已被静默关闭”的分裂。
- 需要跳过动画的场景测试与宿主路径必须显式设置 `SceneEnv::with_reduced_motion(true)`，不再把 `with_high_contrast(true)` 当作隐式禁用动画的开关。

## 考虑过的选项

- **继续保持 `reduced_motion || high_contrast` 合并门控**：与 Windows 独立辅助功能开关及 W3C Forced Colors / Reduced Motion 正交规范冲突，且导致 `forced-colors: active` 下组件过渡测试与用户预期分叉，拒绝。
