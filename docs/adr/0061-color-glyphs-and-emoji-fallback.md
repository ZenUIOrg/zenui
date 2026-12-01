---
status: proposed
date: 2026-12-01
---

# 彩色字形与 Emoji 回退

## 背景

ZenUI 的文本栈由 Parley 整形、glifo 提取字形轮廓、vello 绘制；应用交付字体资产，默认不做系统字体回退。若输入 emoji 或彩色字形（COLR/CPAL、CBDT/CBLC、sbix），只提取轮廓会得到单色或空白 tofu。基础文本与编辑器必须对彩色字形有明确行为，而不是静默显示错误。

## 决策

- 文本栈识别彩色字形表：COLR/CPAL 与 CBDT/CBLC 优先，sbix 视为可选能力；glifo/vello 路径必须支持对应绘制，或显式降级为单色轮廓。
- 应用继续交付字体资产；emoji 字体、彩色字体与回退链由应用声明。系统字体回退仍按 ADR-0021 保持 opt-in，不静默改变字体来源。
- 无法绘制彩色字形的格式返回显式能力结果，并在文本位置使用声明的回退字形或替换字符；不 panic，不静默空白。
- 彩色字形进入 shaping/绘制缓存身份；字号、variation、颜色格式与设备代际参与缓存键。
- UIA TextPattern 仍按 Unicode 文本发布，彩色字形不改变字符偏移、selection 或 caret 几何。
- 富文本、任意内嵌图片与 SVG-in-text 不属于本 ADR。

## 后果

- 文本输入、Textarea、标签与按钮可以显示 emoji，不出现 tofu 或单色意外。
- glifo/vello 绘制路径与字形缓存增加彩色层；damage 与像素回归需要覆盖彩色字形。
- 缺少彩色字形或 emoji 字体时，行为可预测且有显式回退。
- 真实 Windows 字体组合与 emoji 渲染需要可见验收。

## 考虑过的选项

- **忽略彩色字形**：emoji 显示为空白或单色，基础文本不完整。
- **强制系统 emoji 字体**：违反应用交付字体的既有契约与可复现性。
- **只支持一种彩色格式**：不同字体格式会静默失败；至少 COLR 与 CBDT 需要覆盖。
