---
status: superseded-in-part
date: 2026-12-06
supersedes: [0070]
superseded_by: [0073]
---

# 高对比度下悬停与按下底色不反色

## 背景

ADR-0070 把次要控件的悬停与按下底色（`color.muted-hover`、`color.muted-pressed`）在高对比度下映射到宿主的 `button_highlight` 与 `button_shadow`。这两个颜色是按钮的边缘色：在两套系统高对比度主题里 `button_highlight` 与 `button_face` 互为反色，`window_text` 写在它上面时对比度是 1.00，写在 `button_shadow` 上是 3.95。渲染器的 intrinsic 控件（`button`、`text-input`、checkbox）与组件的次要控件都用这两个角色作悬停与按下填充，正文仍取 `color.foreground`，所以高对比度下指针移到按钮或输入框上时文字消失（#816）。

## 决策

- 高对比度下 `muted-hover` 与 `muted-pressed` 都取 `button_face`，与 `muted` 相同；写在上面的 `window_text` 回到 21:1。
- 高对比度下的悬停与按下状态不由填充表达；边框与外轮廓的反馈留待后续，本 ADR 不引入新的颜色角色。
- 主题的 AA 契约增加 `foreground` on `muted-hover` 与 `foreground` on `muted-pressed`，共 15 组。
- shadcn 自身取值里低于 AA 的三组（`muted-foreground` on `muted`、`destructive-foreground` on `destructive`、`code-number` on `code`）保持参考取值：它们是参考皮肤的设计，偏离会破坏皮肤对齐（#817）。

## 后果

- 高对比度下悬停与按下的次要控件与静止态同色；状态反馈要靠后续的边框与外轮廓工作。
- `HighContrastColors` 的 `button_highlight` 与 `button_shadow` 仍由宿主采样，当前没有颜色角色取它们。
- gallery 的 themes 页在高对比度下的 `muted-hover` 与 `muted-pressed` 色块随之改变。

## 考虑过的选项

- **保留反色填充并新增 hover/pressed 前景角色**：要加两个颜色角色、class utility、渲染调色板字段，并改每一处状态样式；反色悬停对高对比度用户也是很强的视觉变化。
- **把悬停与按下映射到高亮色**：正文要跟着换成高亮文本，改动面相同。
- **记为已知限制**：高对比度下按钮与输入框的文字在悬停时消失，不是可接受的限制。
