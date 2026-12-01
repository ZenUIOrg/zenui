---
status: proposed
date: 2026-12-01
---

# 统一指针、悬停、滚轮与笔/触控输入

## 背景

当前输入只有 click、dblclick、contextmenu、keydown、focus/blur 与组合事件；宿主只处理鼠标消息。slider、splitter、拖拽重排、hover tooltip、嵌套滚动和笔/触控都需要 pointer 事件、局部坐标与捕获，靠 click 拼装无法正确表达拖动过程和指针归属。

## 决策

- 新增 pointer 事件：down、move、up、cancel、enter、leave。payload 携带 window 逻辑坐标、target 局部坐标、target rect、hit path（含每级 clip 与滚动偏移）、button、modifiers、pointer type（mouse/pen/touch）、pointer id 与 pressure。
- 指针捕获由 runtime 持有：down 可建立捕获，捕获目标接收后续 move/up/cancel；窗口失焦、隐藏、关闭或显式释放时清理。
- hover enter/leave 由 hit path 变化派生；滚轮作为独立事件路由到指针下最深的可滚动祖先，再由该容器决定是否向父级链传递。
- Windows 宿主统一使用 `WM_POINTER`（启用 mouse-in-pointer），鼠标、笔与触控走同一语义；保留 click/dblclick 合成与现有 click 处理器兼容。
- 拖动阈值、双击/三击计数、context menu 的鼠标与键盘路径由输入层统一提供，不由各组件重复实现。
- 光标由命中的语义与样式派生（default、text、pointer、grab、resize、not-allowed），宿主设置系统光标；tap、long-press、pan、pinch 在 pointer 之上识别，long-press 可作为 context menu 触发，组件不直接读取平台原始消息。

## 后果

- slider、splitter、拖拽、重排、hover tooltip 与嵌套滚动拥有同一套输入基础。
- 宿主、view 与 runtime 契约发生破坏性变更；pre-1.0 内完成，并更新 headless 注入与隐藏 smoke。
- 事件 payload 携带瞬时几何，不形成第二棵保留树；组件只能在事件处理期间读取。
- 笔/触控无需单独组件路径；手势可在 pointer 之上构建。

## 考虑过的选项

- **继续只用 WM_MOUSE 消息**：无法统一笔/触控，捕获与局部坐标仍要各自拼装。
- **鼠标与触控两套事件**：组件需要重复处理两条路径，语义容易分叉。
- **引入 winit**：仍要回到原生消息处理 IME、UIA、菜单与 DPI，增加第二套事件源。
