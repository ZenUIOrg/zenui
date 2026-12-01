---
kind: record
status: historical
date: 2026-12-01
baseline: 5d367c61
---

# Stage-three 节点级上下文菜单验收（实机）

> 状态：历史验收记录（2026-12-01，基线 `5d367c61`）。本页描述当时的运行结果，不是当前能力；当前能力见 [status](../status.md)。

本页记录 #504：节点级上下文菜单在真实 Windows 窗口中的可见行为。运行时契约与宿主集成见 [ADR-0043](../adr/0043-node-level-context-menu-runtime.md)；可见示例为 `crates/windows/examples/menu_host.rs` 的 Row A / Row B 行菜单（PR #520）。

**状态：维护者现场人工操作确认通过；100% 与 150% 各一轮。本轮未留存截图或录屏，证据为现场操作确认。**

**证据等级：** A 级可见操作，但没有留存截图路径；隐藏宿主测试 `crates/windows/src/host/tests/node_context_menu.rs` 只是部分证据，不能替代可见运行。菜单打开期间删除目标行的可见变体本轮未执行。

## 环境

| 项目 | 值 |
| --- | --- |
| 日期 | 2026-12-01 |
| 检查者 | 维护者 |
| Windows | Windows 11 Pro 10.0.26300 |
| CPU | Intel Core i7-14650HX |
| 显示适配器 | GameViewer Virtual Display Adapter（虚拟显示） |
| 显示缩放 | 100%（96 DPI）与 150%（144 DPI），两次运行 |
| 构建 | `cargo run -p zenui-windows --example menu_host --locked`（debug，`5d367c61`） |
| 示例 | `menu_host.rs`：Row A / Row B 节点菜单 + 窗口级回退菜单 |

## 结果

| 场景 | 100% | 150% | 记录 |
| --- | --- | --- | --- |
| 右键 Row A / Row B 打开节点菜单 | 通过 | 通过 | 菜单在右键位置打开；最近行处理器生效 |
| 选择 `Mark row`，状态显示行与 `event.target()` | 通过 | 通过 | Row A / Row B 显示对应行，target 与命中行一致 |
| 空白处右键打开窗口级回退菜单 | 通过 | 通过 | Copy / Paste / Clear note 可见并可选择 |
| Tab 聚焦行后 Shift+F10 | 通过 | 通过 | 菜单在聚焦行附近打开，不在客户区中心 |
| Apps 键打开焦点行菜单 | 通过 | 通过 | 与 Shift+F10 相同的节点目标 |
| 菜单打开期间关闭窗口 | 通过 | 通过 | 无命令执行、无崩溃 |
| 菜单打开期间删除目标行 | 未执行 | 未执行 | 示例未内建该场景；隐藏测试覆盖目标生命周期，仅作部分证据 |
| 命令只作用于原目标，不重定向 | 通过 | 通过 | Row A / Row B 的状态与 target 读数互不串行 |

## 方法与边界

- 每次右键由示例在 `on:contextmenu` 处理器中构建新的 `MenuSpec`，并调用 `WindowCtx::show_context_menu(event.target(), ...)`。动态命令 id 不在目录声明中，按 ADR-0043 由 `Runtime::on_app_command` 的应用级处理器承接。
- 宿主在 `WM_CONTEXTMENU` 中命中当前场景的最上层节点，派发事件，结算窗口请求并取走节点菜单请求；节点菜单优先于目录声明的窗口级回退。选择命令以 `CommandSource::ContextMenu` 与目标 `NodeId` 派发一次。
- 两轮运行分别在 100% 与 150% 显示缩放下进行；窗口与菜单由真实鼠标右键、Tab、Shift+F10 与 Apps 键驱动。
- 本轮没有留存截图或录屏，验收页不伪造证据路径。菜单打开期间删除目标行的可见变体仍未执行；该场景的隐藏测试只证明路由与目标生命周期，不证明原生菜单仍在打开时的视觉行为。
- 虚拟显示适配器上运行，不代表真实 GPU、混合 DPI 或多显示器结论。

## 结论

节点级上下文菜单的鼠标打开、行目标与命令 target、窗口级回退、键盘锚点（Shift+F10 / Apps）以及菜单打开时关闭窗口的丢弃行为，在 100% 与 150% 下由维护者现场确认通过。菜单打开期间删除目标行的可见变体保留为后续补测项；隐藏测试不作为可见证据。
