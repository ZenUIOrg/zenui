---
status: accepted
date: 2026-12-28
supersedes: [0010]
---

# 滚动条 thumb 拖动输入快路径、客户区 `WM_POINTER*` 消费与流式批处理预算

## 背景

[ADR-0010](0010-scroll-is-presentation-state.md) 的“Rebuild and input ordering”要求每次环境代际或滚动偏移变化后，在下一条指针或键盘输入派发前重建并提交场景，保证内容命中与 caret 几何不读取旧偏移场景。

然而在 Windows 宿主上，当用户在包含大量可悬停元素（如 `zenui-gallery` 的数百张图标卡片）的长滚动页面上**快速拖动**垂直滚动条 thumb 且鼠标横向偏离 8px 细轨落到内容区时，四类宿主管线缺陷会叠加触发 200–350 ms 的零呈现卡顿与跳变（从顶部直接跳到底部）：

1. **客户区 `WM_POINTER*` 转发 `DefWindowProcW`**：`EnableMouseInPointer(true)` 下默认过程把每条 `WM_POINTER*` 升格为重复的传统 `WM_LBUTTON*`/`WM_MOUSEMOVE`/`WM_MOUSEWHEEL`，破坏相邻消息合并并使派发次数翻倍。
2. **批内每条拖动消息强制执行 `refresh_input_scene`**：在尚未上屏的流式批处理期间，滚动条自身偏移每推进一次都会触发一次被丢弃的整场景 CPU 构建与 UIA 树重建。
3. **拖动期间未隔离内容悬停、`HoverConvergence`、光标与 UIA 发布**：指针移出窄轨道落到卡片上后，每帧触发悬停重命中、二遍 `HoverConvergence` 重建、光标在箭头与手型间闪烁及每帧整树 UIA 发布。
4. **流式批处理缺少墙钟预算与脏拖动早退**：单轮最多连跑 64 条输入派发且未合并 `WM_POINTERWHEEL`/`WM_POINTERHWHEEL`，高频拖动下批处理持续自我续命而饿死呈现。

## 决策

本决策仅在活动滚动条 thumb 拖动期间精化 [ADR-0010](0010-scroll-is-presentation-state.md) 的“Rebuild and input ordering”条款，其余所有权、夹取、命中、滚轮、IME 与生命周期契约继续有效：

1. **滚动条 thumb 拖动期间的偏移不变快路径**：
   - `ScrollbarDrag` 记录发起指针 `pointer_id` 与最近一次与已提交场景对齐的 `drag_env_generation`。
   - 拖动自身容器的 thumb 仅读取该容器的轨道矩形、thumb 尺寸与最大偏移；这三项在容器自身偏移变化时严格不变，且拖动移动消息不执行内容命中测试、不派发内容指针事件、不查询 caret 几何。
   - 因此对于非取消状态的 `WM_MOUSEMOVE` / `WM_POINTERUPDATE`，若已提交 `window.scene` 的 `snapshot_revision` 与当前运行时呈现版本一致、`window.env_generation == drag.drag_env_generation` 且不存在待决显露请求（`!reveal_requested && reveal_node.is_none()`），宿主跳过 `refresh_input_scene`，直接换算并写入最新滚动偏移。
   - `drag.drag_env_generation` 只在场景真正提交到 `window.scene` 的单一边界（`commit_scene`，早于滚动/几何/锚点回调）以及 `drag_scrollbar` 仅由自身偏移推进且推进前 `drag_env_generation == prev_env` 时更新；未提交的遮挡/超时候选构建绝不推进该代际。任意外部环境变化（祖先滚动、缩放、DPI、系统偏好、快照版本变更或显露）均立即失效快路径并强制执行 `refresh_input_scene`。
   - 拖动结束（`WM_LBUTTONUP`、`WM_POINTERUP` 或鼠标组合按键下的主键抬起 `WM_POINTERUPDATE`）前必定刷新到最新场景，随后再计算指针下内容悬停与光标。
2. **拖动期间的交互、光标、多指针与 UIA 隔离**：
   - 活动 `scrollbar_drag` 期间固定 `hovered = None`、`cursor = Cursor::Default`、跳过 `HoverConvergence` 二遍收敛，忽略其它指针 ID、鼠标次键/中键及非取消 `WM_MOUSELEAVE`/`WM_POINTERLEAVE`；鼠标组合按键（按住次键/中键时松开主键）在 `WM_POINTERUPDATE` 上检测到 `!buttons.primary()` 立即结束拖动，所有 `WM_POINTERUP`（含笔侧键抬起）与带 `POINTER_MESSAGE_FLAG_CANCELED` 的 `WM_POINTERLEAVE` 对匹配 `pointer_id` 均立即收口拖动。
   - 覆盖层滚动条上收到次键/中键/侧键按下时不启动拖动，也不穿透到底下内容。
   - `commit_scene` 在活动 `scrollbar_drag` 期间与 `WM_ENTERSIZEMOVE..WM_EXITSIZEMOVE` 一样延后 UIA 树发布，并在正常松开、`WM_CANCELMODE`、失捕、失焦、进入菜单或窗口禁用时通过统一收口路径排入 `scrollend` 并补发无障碍树。
3. **客户区 `WM_POINTER*` 完整消费与流式批处理预算**：
   - 窗口过程直接消费 8 条客户区统一指针消息（`WM_POINTERDOWN`、`WM_POINTERUPDATE`、`WM_POINTERUP`、`WM_POINTERENTER`、`WM_POINTERLEAVE`、`WM_POINTERCAPTURECHANGED`、`WM_POINTERWHEEL`、`WM_POINTERHWHEEL`）并返回 `0`，不再转发 `DefWindowProcW`；非客户区 `WM_NCPOINTER*` 与激活仲裁 `WM_POINTERACTIVATE` 仍交由 `DefWindowProcW`。
   - 消息循环在派发前合并最多 256 条相邻同类型流式输入（含 `WM_POINTERWHEEL`/`WM_POINTERHWHEEL`，严禁吞掉 `POINTER_MESSAGE_FLAG_CANCELED` 或按键跃迁），外层流式批处理同时受 `MAX_STREAM_DISPATCHES_PER_BATCH = 8`、`2ms` 墙钟预算与 `!has_dirty_scrollbar_drag()` 约束，拖动产生新偏移后立即结束批次交由 `after_dispatch` 单遍呈现。

## 后果

- 快速拖动滚动条时批内丢弃式场景构建与 UIA 重建降为 0，每帧呈现稳定保持单遍 `build_scene`，消除 200+ ms 冻结与跳变。
- 内容命中测试与 caret 几何仍严格遵守 ADR-0010（绝不读取旧偏移场景），仅 thumb 拖动移动帧复用偏移不变的容器轨道几何。
- 若未来新增在拖动期间动态改变容器自身轨道或 `max_offset` 的机制，必须通过快照修订或 `env_generation` 推进自动令快路径失效。

## 考虑过的选项

- **保留每条移动消息的 `refresh_input_scene` 并仅在 `crates/render` 增加局部滚动发射**：无法消除批内 32–64 次丢弃式场景/UIA 构建、`WM_POINTER*` 升格重复派发以及 off-track 卡片 `HoverConvergence` 二遍重建与光标闪烁，拒绝。
- **在拖动期间完全忽略 `env_generation` 与 `snapshot_revision` 变化**：当拖动中途发生内容增删、祖先滚轮、DPI 或偏好变更时会导致轨道与 `max_offset` 失真，违反 ADR-0010 偏移夹取语义，拒绝。
