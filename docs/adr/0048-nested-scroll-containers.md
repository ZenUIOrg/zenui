---
status: accepted
date: 2026-12-01
supersedes: [0010, 0011]
---

# 嵌套滚动容器与视口虚拟化

## 背景

当前滚动是整页偏移：宿主拥有一个滚动值，场景在构建时平移整棵树；窗口化 `For` 只把宿主窗口当作唯一视口。组件库需要 Select 的 listbox、Textarea、ScrollView、Table 与 Tree 各自滚动，单页模型无法表达嵌套容器、容器内裁剪、滚轮路由与每容器 UIA ScrollPattern。

## 决策

- 任意元素可以声明 `overflow-x` / `overflow-y`：hidden、scroll、auto。滚动容器是普通场景节点，不是第二棵树。
- 每个容器的 x/y 偏移是宿主拥有的 presentation 状态，按 NodeId 存在每窗口的映射中；不进入 presentation snapshot、不进入业务 Signal，也不改变 Node ID。
- 场景逐层应用偏移并裁剪到 padding box。hit test、damage、焦点显露、caret 显露与 UIA bounds 使用同一份已裁剪几何。
- 滚轮路由到指针下最深的可滚动祖先；滚动链策略显式：内层到边界后是否交给外层由策略决定，overlay 内默认不传给页面。
- 每个容器拥有覆盖式滚动条与自己的 UIA `ScrollPattern` / `ScrollItem`；窗口根不再是唯一可滚动节点。
- 窗口化 `For` 泛化为任意滚动容器视口：行带只描述容器内的行范围，mount/unmount 仍由 runtime 唯一决定。
- 焦点与 caret 的 reveal 自动滚动最近的祖先容器；键盘 PageUp/Down/Home/End 作用于聚焦容器。

## 后果

- Select、Combobox、Textarea、ScrollView、Table、Tree 共享一套滚动与裁剪语义。
- ADR-0010 与 ADR-0011 的“单一整页偏移/宿主窗口是唯一视口”由本 ADR 取代；行身份、spacer 与 mount 权威规则保留。
- 宿主、presentation 环境、场景、UIA 与输入路由都需要扩展；damage 与保留布局必须按裁剪后的几何工作。
- 嵌套滚动使长列表性能成为一等门禁：每容器视口都要支持虚拟化与稳定行身份。

## 考虑过的选项

- **保持单一整页滚动**：组件只能发明私有窗口化与裁剪，UIA 也无法暴露容器级滚动。
- **组件自绘滚动条但不建立引擎级容器**：命中、裁剪、reveal 与 UIA 仍不一致。
- **为滚动建立第二棵保留树**：违反单一界面权威，并与快照/场景管线冲突。
