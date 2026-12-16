---
name: zenui-gates
description: >-
  Run ZenUI's full pre-push local verification gate suite (fmt, clippy, workspace tests,
  2x default-parallel core crate tests, serialized zenui-windows tests, architecture/docs
  checks, rustdoc warnings, typos, and PR/size hygiene) with real exit-code checks and
  prepare honest observation-layer PR evidence. Use before pushing a branch, opening or
  updating a PR, or running final verification in ZenUI.
---

# ZenUI 本地全量门禁与 PR 证据清单

在推送最终树或更新 PR 前，按顺序单进程跑完本地门禁，确保一次过 CI。仓库层测试串行原则见 [测试架构](../../../docs/internals/测试架构.md)，基础必做项见 [CONTRIBUTING.md](../../../CONTRIBUTING.md)。

## 门禁清单

每次只运行一个 `cargo` 进程，按顺序执行：

1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets --locked -- -D warnings`
3. `cargo test --workspace --locked --exclude zenui-windows`
4. **核心无头 crate 默认并行复跑（连跑 2 次）**：触及 `zenui-css` / `zenui-style` / `zenui-tailwind` 等含进程全局驻留池或缓存的 crate 时，额外连跑 2 次不带 `--test-threads=1` 的 `cargo test -p zenui-css -p zenui-style -p zenui-tailwind --lib --locked`，在推送前截获多线程测试竞态（CI 的 macOS/Linux 作业默认并行运行）。
5. `cargo test -p zenui-windows --locked -- --test-threads=4`（若本批触及 GPU/UIA/隐藏宿主或出现显示资源竞争，改跑 `cargo test -p zenui-windows -p zenui-render -p zenui-conformance -p zenui-platform-tests --locked -- --test-threads=1`）
6. `cargo run -p xtask --locked -- check-architecture`
7. `cargo run -p xtask --locked -- check-docs`
8. `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`（修改任意公共 API 或 rustdoc 时必跑）
9. `typos`（若本机已安装，提前截获短标识符/测试字符串拼写误报）
10. **PR 卫生与尺寸基线**：
    - `git diff --check <base>` 零空白或行尾错误；
    - 本批新增/修改的 `.rs` 文件全部 `<= 1,500` 行；
    - 新增 Rust 注释不含禁用外部引用标记（`§`、`docs/`、`#NNN`、`Round-N`、`RC-N`）；
    - 触及 `crates/tailwind` 时确认 `crates/tailwind/corpus/` 零非预期改动，且按 [crates/tailwind/data/README.md](../../../crates/tailwind/data/README.md) 运行 3 个 `extract_*vectors.mjs --check` 离线向量校验通过；
    - 若增删 SDK 生产文件或显著变动行数，运行 `cargo run -p xtask --locked -- size-report` 并同步 [ARCHITECTURE.md](../../../ARCHITECTURE.md) 与 [工作区治理](../../../docs/internals/工作区治理.md) 中的基线数字。

仅改文档时，至少运行 `check-docs` 与 `typos`。

## 长门禁脚本模式（Windows PowerShell）

完整门禁通常超过 10 分钟前台上限：将其写入对话 scratch 目录的 `.ps1` 文件后异步运行，设 `NotificationTimeoutSeconds: 600`，每步显式校验 `$LASTEXITCODE`：

```powershell
$ErrorActionPreference = 'Stop'
$env:CARGO_BUILD_JOBS = '4'
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = 'E:/code/zenui-targets/work' }

function Run-Gate([string]$Name, [scriptblock]$Cmd) {
    Write-Output "=== GATE: $Name ==="
    & $Cmd
    if ($LASTEXITCODE -ne 0) {
        throw "Gate failed ($Name) with exit code $LASTEXITCODE"
    }
}
```

- 任一步返回非零即停止并定位根因。
- 如遇 `0xc0000142`（`STATUS_DLL_INIT_FAILED`），待本机空闲后单独重试确认是否为瞬态故障。

## PR 证据与正文检查

- 在 PR 正文写明 `Verified by:` 命令、head SHA 与各项门禁退出码。
- 涉及行为或回调验收时，证据表逐行标明**观察层级**：公开回调、适配器，还是 `cfg(test)` 缝；不把内部缝覆盖描述成公开边界可断言。
- 涉及行为、API 或命令变更时，确认对应 canonical 文档已同 PR 更新且 `check-docs` 零错误。
- **独立更新 PR 正文并字节保留机器脚注**：更新 PR 正文单独放在一个工具回合执行，优先用 `pull_request_update`；若原正文含 `<!-- codesmith:footer -->` 等带签名机器区块，用脚本按标记原样拼接并做字节比对，绝不手抄长签名串。
- **CI 失败先读 `ci_logs` 区分回归与瞬态超时**：遇 CI 标红先读取 `ci_logs` 尾日志；确认为与本 PR 无关的 runner 偶发超时（如 Windows UIA 30s 投递超时）时直接 `ci_rerun` 验证，不盲目改代码。
