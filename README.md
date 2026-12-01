# ZenUI

ZenUI 是用 Rust 编写原生桌面界面的框架。界面树保留节点身份和本地状态，数据变化只更新相关节点，不重建整棵界面，也不嵌入浏览器。

![ZenUI Todo 示例](docs/assets/zenui-todo.png)

> **状态：pre-1.0。** Windows 10/11 x64（DX12）是当前唯一有原生宿主的平台；Linux/macOS 只有 headless 部分。facade 与模板未发布 crates.io，API 会变。当前能力与已知缺口见 [docs/status.md](docs/status.md)。

## 30 秒跑起来

从仓库根运行最小应用模板：

```sh,ignore
cargo run --manifest-path templates/minimal-app/Cargo.toml --locked
```

窗口标题为 `ZenUI Starter`，`Increment` 按钮增加 `Count`，关闭窗口退出。模板是独立 workspace，也支持复制到仓库外、改用 git 依赖；见[从空目录开始](docs/guide/从空目录开始.md)。

## 它解决什么问题

- **普通 Rust 写逻辑，`view!` 写结构。** 组件、属性、事件都有 Rust 类型，不引入第二套语言或前端工程。
- **组件只挂载一次。** 字段变化只更新相关节点和绑定；列表按业务键重排，保留焦点、光标和选择。
- **原生平台能力。** 直接使用 Windows 的窗口、输入法、焦点、DPI、菜单、对话框、托盘和 UI Automation。
- **明确的生命周期。** 业务模型、界面状态、宿主服务和渲染资源各有归属；旧异步结果不会写回新窗口。

```rust,ignore
let remaining = signal(3);
let remaining_txt = memo(move || format!("{} remaining", remaining.get()));

view! {
    <text class="text-sm text-muted">{remaining_txt}</text>
}
```

## 现在能做什么

Windows 原生 Todo 已覆盖：

- 多窗口、关闭确认、应用会话与显式退出；
- 原生打开/保存/文件夹对话框、文件拖放、后台任务；
- 整页滚动、焦点显露、覆盖层滚动条、10,000 行窗口化 `For`；
- 原生菜单栏、快捷键、窗口级上下文菜单、应用托盘；
- 中文 IME、剪贴板、撤销/重做、外部替换；
- UIA 树、Invoke/Toggle/Value/SetFocus、焦点/状态/结构事件、TextPattern、ScrollPattern。

节点级上下文菜单、跨平台、混合 DPI 和设备丢失仍是开放项。完整的“能力 → 测试/验收 → 缺口”表见 [docs/status.md](docs/status.md)。

## 继续读

| 你想… | 去… |
| --- | --- |
| 写一个应用 | [docs/guide/](docs/guide/) · [快速开始](docs/guide/快速开始.md) |
| 看当前能力与缺口 | [docs/status.md](docs/status.md) |
| 改内部实现 | [ARCHITECTURE.md](ARCHITECTURE.md) · [docs/internals/](docs/internals/) |
| 看为什么这样设计 | [ADR 索引](docs/adr/README.md) |
| 看验收记录 | [验收索引](docs/acceptance/README.md) |
| 参与开发 | [CONTRIBUTING.md](CONTRIBUTING.md) |
| 文档地图 | [docs/README.md](docs/README.md) |

## 帮助

问题与讨论：[GitHub Issues](https://github.com/ZenUIOrg/zenui/issues)。报告行为差异时附上 commit、Windows 版本与 DPI。

## 仓库结构

`crates/` 是按词汇、契约、引擎、UI 实现、入口与平台分层的 workspace；`templates/minimal-app` 是新应用的起点；`xtask` 是仓库维护命令。完整分层、依赖图与公共 API 分层见 [ARCHITECTURE.md](ARCHITECTURE.md)。

## 开发

```sh,ignore
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run -p xtask --locked -- check-architecture
cargo run -p xtask --locked -- check-docs
```

工作区的 `rust-version` 是实测 MSRV（1.90.0）；成员继承、release profile 与尺寸基线见[工作区治理](docs/internals/工作区治理.md)。

## 许可证

ZenUI 自身编写的代码与文档以 `MIT OR Apache-2.0` 双重许可发布，你可以任选其一使用。第三方内容与资源保留各自许可，例如模板中的 Noto Sans SC。全文见 [LICENSE-MIT](LICENSE-MIT) 与 [LICENSE-APACHE](LICENSE-APACHE)。
