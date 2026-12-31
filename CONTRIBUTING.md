# 参与开发

## 开发范围

ZenUI 使用固定 Rust 工具链。主工作区聚焦 headless Runtime、渲染器、平台契约与可重复执行的模型场景；可运行示例位于各自 crate 的 `examples/`。

新应用从 `templates/minimal-app` 开始；它是独立 workspace，拥有自己的 `Cargo.lock` 与 `rust-toolchain.toml`。workspace 根是虚拟清单，`crates/zenui` 的 facade 是库，不提供二进制入口；`crates/*/examples/` 与 `zenui-windows` 的 `todo_host` 是仓库内示例，不是新应用的起点。复制到仓库外、git 依赖与 release 构建见[从空目录开始](docs/guide/从空目录开始.md)。

工作区继承、实测 MSRV（1.90.0）、release profile 与尺寸基线见[工作区治理](docs/internals/工作区治理.md)。`cargo run -p xtask --locked -- check-architecture` 校验依赖边、unsafe 边界、文件与分层测试目标预算以及最小 consumer；`cargo run -p xtask --locked -- size-report` 输出生产文件与分层测试目标占用。层表与测试金字塔见[测试架构](docs/internals/测试架构.md)。

`crates/core` 保持标准库依赖，不加入 `unsafe`。修改它的身份、事务或释放语义时，同时更新相应单元测试和本地说明，不需要外部背景才能读懂行为。

## 必做检查

本地开发推荐使用内置高速门禁编排器（自动关闭本地门禁期全量 PDB、统一 `--workspace` 特征集单次编译、并发执行无头测试 ∥ 串行执行 GPU/UIA 测试）：

```sh,ignore
cargo run -p xtask --locked -- gate --fast       # 提交前快检（仅跑 git diff 反向依赖闭包）
cargo run -p xtask --locked -- gate --pr         # 推 PR 前全量门禁（fmt/typos/clippy/全量双泳道测试/architecture/docs）
cargo run -p xtask --locked -- gate --ci-mirror  # 全量 CI 镜像（含独立模板与 --features shaders 着色器校验）
```

常用分步命令（在 Windows 本机直接运行含 GPU/UIA 包的 `cargo test` 须追加 `-- --test-threads=1`，完整卫生项见 `xtask gate`）：

```sh,ignore
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo run -p xtask --locked -- check-architecture
cargo run -p xtask --locked -- check-docs
```

手动运行可见交互应用（如 `zenui-gallery` 或 `todo_host`）需要完整热路径优化时，使用专用交互 profile：

```sh,ignore
cargo run --profile dev-ui -p zenui-gallery --bin zenui-gallery
```

涉及离线着色器改动时额外运行：

```sh,ignore
cargo run -p xtask --features shaders --locked -- check-shaders
```

涉及示例与探针时运行对应命令（内置 CJK 词典分词探针需显式启用 `complex-scripts`）：

```sh,ignore
cargo test -p zenui-core --example syntax_model_shapes
cargo test -p zenui-render --test renderer_probes
cargo test -p zenui-render --features complex-scripts --test renderer_probes
```

量测最小模板在不同发布 profile 下的 PE 体积与节区占用：

```sh,ignore
cargo run -p xtask --locked -- binary-size --profile all
```

这些检查验证实际的格式、类型和单元行为；`check-docs` 校验文档链接、索引可达性、ADR/验收元数据、架构表、代码块标记与注释引用。它不引入编号台账，也不要求每个 PR 都有文档 diff。修改模板时，同时运行[模板说明](templates/minimal-app/README.md)中 `## 检查` 的命令。

## 改动原则

先在当前模块讲清楚不变式，再决定是否需要补充注释。命名能承担的信息不重复写成注释。不能用类型、断言或结构直接表达的部分，保留简短解释。

代码注释不以外部引用代替局部解释。先写清局部不变式，必要时再附一个精确的 ADR 短引用；不要用 `§`、`docs/…` 路径或 issue 编号替代解释。例如，释放 Owner 时说明何时拒绝再次挂载、子级释放和清理回调的顺序；事务中说明调用方可见的中间态和最终结果。这样阅读一份源文件即可理解该局部约定。

新功能应有针对实际行为的测试，包括常见输入、边界和失败路径。静态示例用于展示行为或类型形状，不能把不可运行的目标代码当成已经实现的 library。

对目标 SDK 的改动集中在同一份语法说明和最新示例中；不要把设计判断散落在各源文件的装饰性模板、责任人或历史评审术语里。

文档类型、真相来源与归档规则见[文档策略](docs/agents/doc-policy.md)。行为、API 或命令变化时，在同一 PR 更新对应 canonical 页；纯重构不制造文档 diff。验收记录冻结在 baseline commit，新运行新建记录。

## 分支和提交

按一个可独立审查的行为或文档范围组织提交。提交标题和正文使用英文，说明完成的内容与必要的原因。

在推送或创建 PR 前，确保上面的检查仍然通过。CI 做格式化、Clippy、三平台 workspace 测试与 `check-docs`；文档检查不依赖旧的编号系统。
