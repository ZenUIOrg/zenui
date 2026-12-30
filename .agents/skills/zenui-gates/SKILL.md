---
name: zenui-gates
description: >-
  Run ZenUI's fast unified pre-push local verification gate suite (`cargo run -p xtask --locked -- gate`)
  with single-pass workspace compilation, dual-lane concurrent headless || serialized GPU/UIA test execution,
  clippy, architecture/docs checks, rustdoc warnings, typos, and PR/size hygiene, and prepare honest
  observation-layer PR evidence. Use before pushing a branch, opening or updating a PR, or running final
  verification in ZenUI.
---

# ZenUI 本地高速门禁与 PR 证据清单

在推送最终树或更新 PR 前，使用内置统一编排器 `cargo run -p xtask --locked -- gate` 单进程跑完本地门禁，避免手动分步调用不同 `-p` 子集触发特征撕裂重编与重复链接。仓库层测试串行原则见 [测试架构](../../../docs/internals/测试架构.md)，基础必做项见 [CONTRIBUTING.md](../../../CONTRIBUTING.md)。

## 首选一键门禁命令

同一时刻只运行一个 `cargo` / `xtask gate` 进程：

- **日常提交前快检（统一特征全仓增量编译与 clippy，仅执行 `git diff` 反向依赖闭包内的测试；热缓存且不触及宿主上游时约 20–60 秒）**：
  ```powershell
  $env:CARGO_TARGET_DIR = 'E:/code/zenui-targets/main'
  cargo run -p xtask --locked -- gate --fast
  ```
- **推 PR / 更新 PR 前全量门禁（单次统一编译 + 无头并发 ∥ GPU/UIA 串行，热缓存约 3–4 分钟）**：
  ```powershell
  $env:CARGO_TARGET_DIR = 'E:/code/zenui-targets/main'
  cargo run -p xtask --locked -- gate --pr
  ```
- **全量 CI 镜像（含独立模板 `minimal-app` 与 `--features shaders` 离线着色器校验）**：
  ```powershell
  $env:CARGO_TARGET_DIR = 'E:/code/zenui-targets/main'
  cargo run -p xtask --locked -- gate --ci-mirror
  ```

`xtask gate` 自动完成以下全部检查并在结尾打印逐阶段耗时与最慢测试排行榜：

1. `cargo fmt --all -- --check`、`typos`、`git diff --check`（工作树 + 分支提交）
2. 进程内零启动开销执行 `check-docs`（全模式）与 `check-architecture`（`--pr` / `--ci-mirror`，含依赖边、unsafe、预算与最小 consumer）
3. `cargo clippy --workspace --all-targets --locked -- -D warnings`（统一 `--workspace` 特征图）
4. 单次统一编译 `cargo test --workspace --locked --lib --bins --tests --no-run`（自动设 `CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0` 与按核心数夹紧至 `4..=12` 的 `CARGO_BUILD_JOBS` 缺省值，跳过无测试的 `examples/`；低内存本机可用 `--jobs 4` 显式收紧）
5. **双泳道并发执行已编译测试二进制**：
   - **无头泳道（Lane A）**：多二进制并发运行进程内 `libtest` 与零依赖并行 `compile_fail`（直接注入精确 `ZENUI_UI_TEST_RLIB`、`RUSTC` 与受控并发度 `ZENUI_UI_TEST_JOBS`）；触及 `zenui-css` / `zenui-style` / `zenui-tailwind` 时复用同一可执行文件自动追加 2 轮默认多线程竞态复跑（0 秒重编）；
   - **GPU/UIA 串行泳道（Lane B）**：严格单二进制 `--test-threads=1` 串行运行 `zenui-windows`、`zenui-dx12`、`zenui-render`（除纯 CPU `scene` 外的全部目标，fail-safe）、`zenui-gallery`、`zenui-conformance`、`zenui-platform-tests`，充分复用进程内共享 DX12 设备与 PSO 缓存。
6. `cargo test --workspace --doc --locked`（`--pr` / `--ci-mirror` 必跑）与按需 `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`（`--with-doc` 或 `--ci-mirror` 强制执行）
7. 触及 `templates/minimal-app`、根 `Cargo.toml` 或 `rust-toolchain.toml` 时自动运行模板 `fmt` / `clippy` / `test`（含 `workspace_drift`）；触及着色器源码（`crates/render/src/gpu/*.wgsl`、`crates/render/shaders/`、`crates/gpu/src/shader_bundle.rs`、`xtask/src/shaders*`）时自动在隔离目标目录运行 `xtask --features shaders` 的 `clippy`、`test` 与 `check-shaders`。

可选提速参数：本地纯开发内环可加 `--nightly-fast`（经 `rustup run nightly cargo` 启用多线程前端 `--jobs-frontend=8` + `-Z checksum-freshness`，产物隔离于 `<target>/nightly-fast`）；推 PR 最终验证固定使用默认锁定工具链 `1.99.1`。

仅改文档时，`xtask gate --pr` 会自动命中 docs-only 快速通道（仅跑 `check-docs`、`typos` 与 `git diff --check`）。

## 额外 PR 卫生与尺寸基线

- 本批新增/修改的 `.rs` 文件全部 `<= 1,500` 行；
- 新增 Rust 注释不含禁用外部引用标记（`§`、`docs/`、`#NNN`、`Round-N`、`RC-N`）；
- 触及 `crates/tailwind` 时确认 `crates/tailwind/corpus/` 零非预期改动，且按 [crates/tailwind/data/README.md](../../../crates/tailwind/data/README.md) 运行 3 个 `extract_*vectors.mjs --check` 离线向量校验通过；
- 若增删 SDK 生产文件或显著变动行数，运行 `cargo run -p xtask --locked -- size-report` 并同步 [ARCHITECTURE.md](../../../ARCHITECTURE.md) 与 [工作区治理](../../../docs/internals/工作区治理.md) 中的基线数字。

## 异步运行与退出码校验

```powershell
$ErrorActionPreference = 'Stop'
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = 'E:/code/zenui-targets/main' }
cargo run -p xtask --locked -- gate --pr
if ($LASTEXITCODE -ne 0) {
    throw "xtask gate failed with exit code $LASTEXITCODE"
}
```

- 任一阶段返回非零即立即停止并打印完整失败日志。
- 如遇 `0xc0000142`（`STATUS_DLL_INIT_FAILED`），待本机空闲后单独重试确认是否为瞬态故障。

## PR 证据与正文检查

- 在 PR 正文写明 `Verified by:` 命令、head SHA 与各项门禁退出码。
- 涉及行为或回调验收时，证据表逐行标明**观察层级**：公开回调、适配器，还是 `cfg(test)` 缝；不把内部缝覆盖描述成公开边界可断言。
- 涉及行为、API 或命令变更时，确认对应 canonical 文档已同 PR 更新且 `check-docs` 零错误。
- **独立更新 PR 正文并字节保留机器脚注**：更新 PR 正文单独放在一个工具回合执行，优先用 `pull_request_update`；若原正文含 `<!-- codesmith:footer -->` 等带签名机器区块，用脚本按标记原样拼接并做字节比对，绝不手抄长签名串。
- **CI 失败先读 `ci_logs` 区分回归与瞬态超时**：遇 CI 标红先读取 `ci_logs` 尾日志；确认为与本 PR 无关的 runner 偶发超时（如 Windows UIA 30s 投递超时）时直接 `ci_rerun` 验证，不盲目改代码。
