---
status: proposed
date: 2026-12-01
---

# 焦点作用域、模态语义与 roving focus

## 背景

当前焦点遍历是全局前序：Tab 从整棵树取下一个可聚焦元素。Dialog 无法把 Tab 限制在模态内，Tabs/RadioGroup 无法只保留一个 tab stop，Combobox 无法在不移动焦点的情况下维护 active descendant，关闭 dialog 也无法稳定回到触发元素。

## 决策

- runtime 维护 focus scope 栈。模态 scope 打开后，Tab/Shift+Tab 与方向遍历只在 topmost scope 内工作；背景子树进入 inert：不可聚焦、不接收指针事件、不响应 UIA 动作。
- 打开模态时保存当前焦点与触发元素；关闭、取消或点击 backdrop 时恢复。恢复目标是失效引用时返回显式错误，不回退到相邻节点。
- 提供 roving focus 能力：组内只有一个 tab stop，方向键在组内移动，Home/End、循环与跳过 disabled 由行为层控制；tab stop 的记忆策略由组件选择。
- 提供 typeahead 能力：可打印字符累积、超时重置、重复字符循环。
- 提供 active descendant：Combobox、Command palette 等把焦点留在输入框，用语义字段暴露当前活动项；UIA 与读屏读取同一字段。
- scope 由类型化语义声明（例如 dialog/alertdialog + modal），不从标签字符串推断。
- 焦点遍历支持显式 tab 顺序/跳过与 access key；Alt 助记符在按住 Alt 时显示并可激活，冲突由 scope 内注册顺序与语义显式决定。

## 后果

- Dialog、Select、Tabs、RadioGroup、Menu 共享同一套焦点模型。
- runtime 焦点遍历、UIA 动作队列与指针 inert 判断需要同时更新；隐藏/关闭窗口仍直接丢弃焦点。
- 组件测试可以在 headless 注入 Tab 与方向键，断言 scope、恢复目标与 UIA 焦点状态。
- roving focus 与 active descendant 是行为层能力，组件不直接操作全局焦点顺序。

## 考虑过的选项

- **保持全局遍历**：每个模态组件都要拦截 Tab 并自行判断边界，边界与恢复容易分叉。
- **组件层拦截 Tab 并调用 focus_next**：无法阻止焦点逃逸到背景，也无法统一 inert。
- **每个 dialog 用独立 HWND 获得系统模态**：破坏单窗口权威，并与 in-window overlay 冲突。
