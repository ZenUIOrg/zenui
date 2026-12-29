---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0101]
---

# 文本编辑器模型：多行、内部滚动与输入变体

## 背景

当前 `text-input` 是单行编辑器：Enter 提交最近的 form，没有内部滚动，也没有 placeholder、password、readonly 或 max-length。Textarea、密码框与搜索框若在组件层用字符串包装，会破坏 selection、IME、撤销与 UIA TextPattern 的一致性。

## 决策

- 统一编辑器内核，`text-input` 增加 `multiline` 与 `rows`；多行模式 Enter 插入换行，表单提交改为显式按钮或组件声明的组合键。
- 多行编辑器拥有内部滚动容器：caret/selection reveal、滚轮、滚动条与 UIA `TextPattern` + `ScrollPattern` 使用与其它滚动容器相同的几何与偏移模型。
- 行感知导航：Up/Down 保持视觉 x，Home/End 行首尾，Ctrl+Home/End 文档首尾，PageUp/Down；跨行 selection 与 IME 候选锚定正常。
- 词级与指针编辑交互：Ctrl+Left/Right 词级移动，Ctrl+Shift 词级选择，Ctrl+Backspace/Delete 词级删除；双击选词、三击选行、Shift+click 扩展、拖选与拖选 auto-scroll；文本右键菜单复用原生或 in-window menu。
- placeholder、read-only、max-length 与 password 掩码进入编辑器，不在组件层做字符串替换；密码模式对 UIA 隐藏明文，但保留 selection/caret 语义。
- 编辑血统、撤销/重做、剪贴板与组合行为继续遵守 ADR-0019；本 ADR 扩展编辑几何与输入变体，不改变值权威。
- Textarea、PasswordInput、SearchInput 等是组件层封装，底层共享同一编辑器契约。

## 后果

- 单行与多行不再有两套编辑语义；Textarea 不是“自动增高的单行框”。
- 多行编辑引入行度量、内部滚动与跨行选择，需要扩展文本几何、caret 移动与 UIA TextPattern。
- 表单提交语义改变：多行输入中的 Enter 不再隐式提交。
- password/placeholder/max-length 成为编辑器一等属性，组件与测试不重复实现。

## 考虑过的选项

- **自动增高 textarea**：长文本会撑破布局，且没有内部滚动、UIA Scroll 与 caret reveal。
- **原生 EDIT 控件**：与自绘、统一焦点/UIA/DPI 模型冲突。
- **单行与多行两套编辑器**：选择、IME、撤销和 UIA 会分叉。
