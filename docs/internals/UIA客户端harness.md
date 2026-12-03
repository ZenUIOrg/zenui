# UIA client harness 与人工矩阵

本页是自动化 UIA 客户端验收的 canonical home：它说明 `zenui-windows:tests/uia_client` 在隐藏窗口上证明什么、如何运行、组件怎样补自己的行，以及自动化与人工 Narrator/Inspect 的分工。provider 契约本身见 [ADR-0012](../adr/0012-uia-derived-tree-and-action-queue.md)；测试层级与串行规则见[测试架构](测试架构.md)。

## 范围

`crates/windows/tests/uia_client/` 用系统 `IUIAutomation` 客户端驱动真实宿主：

- 通过 `ElementFromHandle` 解析窗口根，按 Name、AutomationId、ControlType 条件查找节点，并用 Raw View 导航父子与兄弟；
- 读取 ControlType、Name、AutomationId、ClassName、FrameworkId、BoundingRectangle、IsEnabled、IsKeyboardFocusable、IsOffscreen 与 pattern 属性；
- 取回 Invoke、Toggle、Value、Selection/SelectionItem、ExpandCollapse、Scroll/ScrollItem 与 Text 的客户端接口，调用写方法后等待新的发布；
- 订阅结构、属性、选择与全局聚焦事件，在超时内断言事件身份与值；
- 失败时输出客户端可见的树、宿主线程错误与目标名称。

它证明 provider 经 COM 客户端协议可发现、可读取、可操作、可观察；不证明像素、真实辅助技术、进程外客户端、原生输入或 IME。

## 命令

```sh,run
cargo test -p zenui-windows --test uia_client --locked -- --test-threads=1
cargo test -p zenui-windows -p zenui-render -p zenui-conformance -p zenui-platform-tests --locked -- --test-threads=1
```

第一条只跑 UIA 客户端矩阵；第二条是 CI `windows-host` job 的串行批次。测试目标内部用进程级锁兜底，即使调用方漏掉 `--test-threads=1` 也一次只运行一个宿主。本机多个 worktree 并行时，同一时刻只运行一个 GPU/UIA 测试进程，并遵守共享测试锁 `E:/zenui-test.lock`。

## Harness 结构

- **宿主线程**运行 `Host::run`，而不是反复 `pump()`。`WM_GETOBJECT` 是跨线程同步调用；只在 `pump()` 调用期间安装宿主指针会让间隙中的请求落到 `DefWindowProc`，UIA 随后只看到宿主原生子树。
- **客户端线程**用 `OleInitialize` 进入 STA；`wait`/`quiet` 泵套间消息，UIA 事件才能投递到回调。
- **每次查询重新解析根元素**。结构变化后，进程内 UIA 核心可能让更早的 HWND 根元素退回宿主原生子树；重新 `ElementFromHandle` 或沿片段元素读取可以拿到当前发布树。
- **结构相关用例使用片段内容锚点**：`content_root_of` 取已命名控件的父容器，之后的查找与事件订阅都在这个片段内进行；窗口级断言（根边界、根 ScrollPattern）在结构变化前读取。
- **事件回调只记录事件身份与值**，不在回调里读取 UIA 属性，避免在投递线程上重入 provider。聚焦订阅是全局的，按进程号过滤其它应用。
- **所有等待有上限**（当前 8 秒）；超时打印客户端可见树，便于区分 provider 没有发布与断言看错节点。

## 当前矩阵

| 用例 | 覆盖 | 边界 |
| --- | --- | --- |
| `a_uia_client_reads_the_published_root_element` | 根 ControlType/Name/ClassName/FrameworkId/进程/原生句柄、客户区边界、Name 与 ControlType 条件、Raw View 父子遍历 | 隐藏窗口、当前 DPI |
| `a_uia_client_reads_overlay_dialog_live_menu_and_tooltip_contracts` | Pane/IsDialog/IsModal/IsTopmost、Menu/MenuItem、ToolTip、LiveSetting、dialog 按钮的 Invoke | 只读属性；写动作由动作矩阵覆盖 |
| `a_uia_client_reads_access_key_and_accelerator_key` | `AccessKey` 与 `AcceleratorKey` 报告 `Alt+S` | 只验证静态元数据 |
| `a_uia_client_reads_grid_table_and_tree_structure_properties` | Grid/Table/Tree 的行列计数、Level、PositionInSet、SizeOfSet 与选择状态 | 结构属性读取 |
| `a_uia_client_invokes_toggles_values_and_selects_through_patterns` | Invoke 恰好一次、runtime ID 跨发布稳定、禁用目标返回不可用、Toggle、Value/TextPattern、SelectionItem 排他与单选约束、缺失 pattern | 动作经 provider 队列异步结算 |
| `a_uia_client_reads_a_multiline_document_and_scrolls_its_internal_viewport` | 多行 Edit 的 Name/HelpText/IsRequiredForForm/IsDataValidForForm、整段 TextPattern 文档（换行保留）、text-input 节点自身的 ScrollPattern 几何与百分比写入、滚动后文档不变、只读多行的 Value 只读面 | 隐藏窗口不显示像素；真实 IME 不覆盖 |
| `a_uia_client_scrolls_the_root_and_reveals_offscreen_items` | 根 ScrollPattern 几何/百分比、IsOffscreen 迁移、ScrollItem 显露、Large 增量、水平写入拒绝 | 隐藏窗口不显示像素 |
| `a_uia_client_observes_structure_property_and_selection_events` | ChildAdded/ChildRemoved、ToggleState/Value/IsSelected 属性事件、ElementSelected、前台/后台聚焦分支、移除节点不可用 | 见「证据边界」 |

## 组件如何新增自己的 UIA 行

1. 组件只通过公共 `view!` 语义声明角色、名称、状态与动作。provider 从已提交语义派生 ControlType、pattern 与属性；测试不构造第二棵树，也不伪造状态。
2. 在 `crates/windows/tests/uia_client/probes.rs` 增加使用公共 API 的探针组件；处理器次数、输入与选择记录在 `&'static` 状态里，供测试线程读取。
3. 在 `main.rs` 增加用例：启动 `UiaHarness`，按名称或 AutomationId 找节点，读属性，取 pattern 并调用写方法，用 `harness.wait` 等待新发布。事件用例在片段内容锚点上订阅，并用 `distinct_count` 断言。
4. 同一 PR 更新本页矩阵与 `docs/status.md` 的 UIA 行。uia 层预算为 2 个目标、当前占用 1；新增组件行并入现有目标，不新建并行目标。
5. 新的 pattern、属性或事件先由 provider 单元测试固定行为；客户端 harness 只断言已提交的 provider 表面。

## 人工 Narrator/Inspect 矩阵与边界

| 人工面 | 协议或记录 | 自动化 harness |
| --- | --- | --- |
| 可见窗口的 Inspect 树、属性、物理边界 | [辅助技术合同与朗读验收](../acceptance/stage-three-辅助技术总验收.md) | 属性与客户区边界覆盖；可见像素、DPI 换算与 Inspect 展示不覆盖 |
| Inspect 的 Invoke/Toggle/Value 与物理点击 | [辅助技术动作验收](../acceptance/stage-three-辅助技术动作-验收.md) | pattern 调用覆盖；原生输入、可见反馈与进程外客户端不覆盖 |
| 进程外 UIA 客户端的事件流 | [辅助技术事件验收](../acceptance/stage-three-辅助技术事件-验收.md) | 事件身份与值覆盖；跨进程投递与朗读顺序不覆盖 |
| Narrator 朗读文本与次数 | 总验收、事件验收与 overlay 协议 | 不覆盖 |
| overlay 的 Inspect/Narrator 现场 | [辅助技术 overlay 协议](../acceptance/stage-three-辅助技术-overlay-协议.md) | 属性与 Invoke 覆盖；朗读与现场操作不覆盖 |
| 真实 IME、100%/150% DPI、高对比度 | [Windows 手动检查清单](../acceptance/windows-手动检查清单.md) | 不覆盖 |

人工矩阵仍是这些面的权威证据；本 harness 的通过不能替代对应记录，也不能把隐藏窗口结果升级为可见验收。

## 证据边界

- **进程内事件重复**：Windows 对进程内的 UIA 事件监听器把每个事件投递两次（一次来自 `UIAutomationCore.dll`，一次来自 `RPCRT4.dll`）；进程外客户端只收到一次。provider 只投递一次由事件规划器单元测试与进程外验收记录固定；harness 用相邻折叠读取客户端可见序列。
- **聚焦取决于前台**：只有前台窗口投递聚焦事件。隐藏窗口在部分桌面上会成为前台；用例先读取实际前台句柄，再断言“前台有事件 / 后台无事件”的对应分支。
- **离屏边界**：客户端对完全离屏的元素返回空 `BoundingRectangle`；离屏断言使用 `IsOffscreen`，可见元素的边界才读取矩形。
- **根元素缓存**：结构变化后进程内客户端可能让旧 HWND 根元素只暴露宿主原生子树；用例改用片段内容锚点，窗口级读取在结构变化前完成。
- **不覆盖**：可见窗口、进程外客户端、MSAA/`IAccessible` 桥、原生输入、真实 IME、Narrator、多显示器与混合 DPI。这些面由[可见验收矩阵](../acceptance/stage-three-可见验收矩阵.md)与手动检查清单执行。
