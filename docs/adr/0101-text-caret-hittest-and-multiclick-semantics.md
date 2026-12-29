---
status: accepted
date: 2026-12-30
supersedes: [0051]
---

# 文本光标指标、垂直优先命中与多击选段契约

## 背景

[ADR-0051](0051-text-editor-model.md) 确立了统一的多行文本编辑器内核、视觉行导航与指针交互基础，其中将三击定义为“三击选行”，并沿用了抬起合成点击时的多击应用方式、按 2D 欧氏距离查找最近 caret stop 以及仅在闪烁/组合期间门控的通用光标可见性。

在真实桌面编辑与高分屏验证中，这三处实现与主流桌面浏览器（Chrome/Blink）及 Windows 原生编辑器体验存在明显割裂：

1. **光标几何、样式与生命周期失真**：光标矩形直接使用整行 CSS line-box 高度（含上下 half-leading），在 `line-height: 1.5` 等默认排版下显得过长；缺乏跨后端物理像素对齐与右边界夹取；只读、非空选区或失焦后台窗口仍可能显示残留光标或全饱和度选区底色；鼠标移动会重置闪烁节律且未遵循系统 `GetCaretBlinkTime()`（含 `INFINITE` 禁用闪烁）与 `SPI_GETCARETWIDTH`。
2. **多行命中按 2D 欧氏距离跨行误跳**：点击较短末行下方空白或右侧空白时，2D 欧氏距离会跳向更长上方行的字符；负行距（tight `line-height`）或 `\r\n` 换行下容易出现行归属与段落归属错位；截断多行文本的末行下方点击会落入隐藏后缀。
3. **多击节律与反馈延迟**：抬起时才应用双击/三击选区导致无法“双击按住拖选整词”或“三击按住拖选整段”；软换行多行文本框中三击仅选单个视觉行而非整段，且第 4 击无法循环回单点光标；高 DPI 下固定物理双击容差过窄且抬起→按下的计时模型与系统 `Down → Down` 语义不符。

## 决策

本决策仅精化 [ADR-0051](0051-text-editor-model.md) 中的光标绘制/生命周期、指针命中与多击选区条款，其余统一编辑器内核、内部滚动、视觉行键盘导航、`password`/`read-only`/`max-length` 与值权威契约继续有效：

1. **双轨光标几何与 Chrome 对齐的可见性生命周期**：
   - `Scene` 严格分离 `logical_caret`（供 UIA `TextPattern`、IME 候选锚定与滚动显露使用）与 `paint_caret`（仅在 `focused && window_active && !disabled && !read_only && preedit.is_none() && collapsed_selection` 时生成）。
   - 光标绘制高度紧贴字体内容盒（`ascent + descent`），垂直命中测试使用严格不重叠的 CSS line-box 行带（`block_min_coord..block_max_coord`），两者解耦互不干扰。
   - Tier-0 SDF 与 Vello 回退共享同一物理像素对齐函数 `snap_axis_aligned_caret`（`1e-5` 轴对齐容差 + 内容区右缘夹取）与 `SceneEnv::caret_width()`。
   - 选区绘制采用三态 `SelectionPaintMode`：未聚焦控件隐藏视觉选区高亮（保留内部选区与 UIA）；聚焦但所属窗口非激活时降为低对比度中性灰（`[128, 128, 128, 56]`）；聚焦且窗口激活时使用 `::selection` 主题色（`shadcn::{Input, Textarea}` 默认 `selection:bg-primary selection:text-primary-foreground` 与 `forced-colors` 系统 `Highlight`/`HighlightText`）。
   - Windows 宿主遵循 `GetCaretBlinkTime()`（`INFINITE` 映射为 `None` 保持 0 Hz 常亮）、`SPI_GETCARETWIDTH`、`WM_SETTINGCHANGE` 与 `WM_DPICHANGED`，按原生前台窗口与启停/隐藏/销毁生命周期统一对账 `window_focused`，且仅在真实键盘编辑/导航与主键按下时重置闪烁相位（`WM_MOUSEMOVE` / `WM_POINTERUPDATE` 绝不唤醒或重置闪烁）。
2. **严格垂直优先（先行后列）命中与单源硬换行/可见前缀约束**：
   - 指针命中先仅凭 `y` 在不重叠行带中确定目标视觉行，再在该行内按 `x` 找最近停靠位：多行点击末行下方空白（`y >= last.bottom`）直接落到可见前缀末尾，向上拖出元素顶边且高于首行顶边（`y < 0 && y < first.top`）落到开头；单行输入始终按水平 `x` 解析。
   - 文本预处理（`SourceMap`）将 `\r\n` 内部偏移锚定至行尾硬换行起点而不拆裂 CRLF；逻辑段落区间由整形结果单源派生（与保留模式下的 `\n`/`\r\n`/`\r` 及 `white-space-collapse` 严格同源），且 `caret_stops`、`char_spans`、`word_ranges` 与 `paragraph_ranges` 一致夹紧至可见前缀（程序化 `caret_at_value(idx)` 在 `idx <= value_len` 仍回落到最近可见停靠位，越界返回 `None`）。
   - `Scene::word_range_at_point` 直接基于 Parley 视觉簇包围盒（O(N) 扫描）按实际物理覆盖字符定位词或同段连续空白，空行返回 `None` 绝不跨硬换行误选邻段。
3. **按下即生效的 3 档循环多击与粒度拖选**：
   - 多击计数器采用 `Down → Down` 时间窗口与按窗口实时 DPI 换算的容差盒（逻辑像素保底 `>= 4.0px`），以 3 档周期循环：`1 = 单点光标`、`2 = 选词`、`3 = 选逻辑段落`、`4 → 1`（`u32` 计数无 `u8` 饱和）。
   - 选区在 `PointerDown` 阶段立即应用并保存锚定区间与单点回退快照：按住拖动立即按对应粒度（字符 / 整词 / 整段）扩选（含 `Shift` + 多击扩展）；若抬起合成的 `on:click` / `on:dblclick` 消费事件且未发生拖选、处理器自身未改写内容或选区，则回滚至按下前锚点与单点落位（普通多击折叠回单点，Shift+多击保留既有锚点）。
   - 宿主与运行时共同按 `pointer_id` 与活动按键/接触态约束文本拖选生命周期：失焦、失捕、`WM_CANCELMODE`、进入菜单、取消型 `WM_POINTERLEAVE` 与无键悬停移动立即结束拖选，防止残留状态导致悬停扩选。

## 后果

- 文本输入的光标高度、像素清晰度、静默后台 0 Hz 定时预算、多行点击与双击/三击/四击手感和 Chrome/Blink 与 Windows 原生规范完全对齐。
- `Scene::line_range` 保留为显式视觉行查询 API（统一按行框纵向区间分组），三击与段粒度拖选统一消费 `Scene::paragraph_range` / `Scene::paragraph_range_at_point`。
- 依赖旧行为“三击仅选单个视觉行”或“未聚焦输入框仍显示彩色选区背景”的测试与文档已同步迁移至新契约。

## 考虑过的选项

- **保留三击选视觉行**：与 Chrome `<textarea>` 及 Windows 现代多行编辑习惯不符，在软换行段落中无法一次选中完整段落，且在窗口宽度变化时三击结果不稳定。
- **沿用抬起（`PointerUp`）再应用多击选区**：无法支持“双击按住拖选整词”和“三击按住拖选整段”，且视觉反馈比按下慢半拍。
- **在 `layout.rs` 独立扫描原始字符串的 `\n` 派生段落**：会与 `transform.rs` 的 `\r\n`/孤立 `\r`/`white-space-collapse` 和截断前缀漂移，因此改为由 `ShapedText::paragraph_ranges` 单源派生。
