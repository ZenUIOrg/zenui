---
status: superseded-in-part
date: 2026-12-01
superseded_by: [0063, 0064, 0065]
---

# ElementRef 与组件能力

## 背景

组件无法引用自己声明的元素。焦点遍历是全局的，popup 只能靠结构猜锚点，dialog 无法保存/恢复触发元素，combobox 无法维护 active descendant。若把这些能力留给组件层用标签或结构绕过，每个复合组件都会发明一套不稳定协议。

## 决策

- 引入 `ElementRef`：Copy handle，在组件 setup 创建，经 `ref={handle}` 绑定到元素；挂载绑定，更新稳定，卸载失效，失效操作返回显式错误。
- 组件能力经公共 API 暴露：focus、blur、scroll_into_view、capture_pointer、anchor、dismiss、set_timer、request_close。
- 语义关系直接接受 `ElementRef`：labelled_by、described_by、controls、anchor。
- 组件只能通过公共能力实现行为；缺少能力时补 SDK，不在组件内使用内部路径。
- 引用按挂载代际校验，不把失效句柄重定向到相邻节点或复用槽位。

## 后果

- roving focus、popup 锚点、dialog 焦点回还、combobox active descendant 都有稳定身份。
- 公共 view/runtime 契约发生破坏性变更；pre-1.0 内完成。
- 行为层可以只依赖 vocabulary 与公共能力，不需要 renderer 或平台类型。
- 组件测试可以用同一套引用与 headless 注入验证焦点、锚点和滚动。

## 考虑过的选项

- **公开 NodeId 给组件**：把内部身份与槽位代际泄漏给应用，鼓励按 id 猜测结构。
- **按 label 查找**：label 不是身份，重排和重复文本会误命中。
- **结构锚点（父容器）**：只能覆盖简单 popup，无法表达跨树锚点、dialog 触发者或 active descendant。
