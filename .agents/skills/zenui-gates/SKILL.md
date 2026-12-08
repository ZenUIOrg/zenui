---
name: zenui-gates
description: >-
  Run ZenUI's full pre-push local verification gate suite (fmt, clippy, workspace tests,
  serialized zenui-windows tests, architecture/docs checks, rustdoc warnings, typos)
  with real exit-code checks and prepare honest observation-layer PR evidence. Use before
  pushing a branch, opening or updating a PR, or running final verification in ZenUI.
---

# ZenUI 本地全量门禁与 PR 证据清单

在推送最终树或更新 PR 前，按顺序单进程跑完 8 项本地门禁，确保一次过 CI。仓库层测试串行原则见 [测试架构](../../../docs/internals/测试架构.md)，基础必做项见 [CONTRIBUTING.md](../../../CONTRIBUTING.md)。

## 8 步门禁清单

每次只运行一个 `cargo` 进程，按顺序执行：

1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets --locked -- -D warnings`
3. `cargo test --workspace --locked --exclude zenui-windows`
4. `cargo test -p zenui-windows --locked -- --test-threads=4`（若本批触及 GPU/UIA/隐藏宿主或出现显示资源竞争，改跑 `cargo test -p zenui-windows -p zenui-render -p zenui-conformance -p zenui-platform-tests --locked -- --test-threads=1`）
5. `cargo run -p xtask --locked -- check-architecture`
6. `cargo run -p xtask --locked -- check-docs`
7. `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`（修改任意公共 API 或 rustdoc 时必跑）
8. `typos`（若本机已安装，提前截获短标识符/测试字符串拼写误报）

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
