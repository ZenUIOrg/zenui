---
status: accepted
date: 2026-12-01
---

# 方向、RTL 与 locale 约定

## 背景

当前布局、对齐、锚点、滚动条、文本与图标路径都默认 LTR；DatePicker/NumberInput 也没有 locale/format 契约。若组件层各自处理方向与格式，Tabs、Slider、Select、Tooltip 与日期组件会出现不一致的镜像与格式化行为。

## 决策

- `Direction`（LTR/RTL）进入布局环境：row 方向、start/end 对齐、anchor placement、滚动条侧、文本对齐与图标镜像使用同一份方向输入。
- 方向默认来自窗口/应用环境；组件通过语义与样式消费方向，不自行翻转布局。需要独立呈现或 roving/放置顺序的组件可以显式接受 `direction` 选项，调用方负责让它与环境一致；未声明时使用组件默认方向。
- 文本 bidi 由 Parley 处理；UI 镜像由场景负责。`start`/`end` 是布局词汇，`left`/`right` 只用于需要物理方向的显式场景。
- 日期、数字与相对时间使用 locale/format provider：DatePicker、Calendar、NumberInput 通过同一 provider 获取格式与解析；默认行为有明确回退，不静默使用错误区域格式。
- 方向与 locale 都有 headless 断言：布局矩形、锚点 side、滚动条侧、文本对齐与格式化输出。

## 后果

- RTL 不需要组件各自实现；新增组件默认获得方向支持。
- 布局与锚点算法增加方向参数；样式词表增加 start/end 对齐。
- DatePicker/NumberInput 依赖 locale provider；组件测试覆盖至少一个 RTL 与一个非中文 locale。
- 图标镜像只对方向性图标生效（chevron、arrow），不是全部图标。

## 考虑过的选项

- **LTR-only**：与“完整桌面 UI 层”的目标不符，后续补 RTL 需要改所有组件。
- **每个组件自行处理 RTL**：镜像规则会分叉，锚点与滚动条最容易错。
- **把方向做成每个组件的 prop**：调用方需要逐组件传参，环境级方向更符合窗口语义。
