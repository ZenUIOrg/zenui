---
status: superseded-in-part
date: 2026-12-31
supersedes: [0020, 0076]
superseded_by: [0103, 0104]
---

# 默认关闭按需重型特性、分级发布 Profile 与 D3D12 阴影 LUT 默认化

## 背景

在最小桌面应用（`templates/minimal-app`）的发布产物剖析中，三类默认开启的能力贡献了超过半数静态体积，却在多数纯静态或标准桌面应用中从未命中：

1. **Parley 内置复杂脚本词典（`complex-scripts`）**：约 3.65 MiB 的 ICU4X CJK 与东南亚脚本词典表（含通过根 `Cargo.toml` 中 `parley_engine` 特性强制传入的数据）。ADR-0020 已确立应用可通过 `DictionaryProvider` 注入外部词典，但默认开启 `complex-scripts` 使所有应用无条件背负这批静态数据。
2. **运行期 Tailwind 字符串编译器（`dynamic-class`）**：ADR-0076 确立了 `class={expr}` 运行期字符串入口，但静态 `class="..."`、`recipe!` 与响应式 `Signal<SheetRef>` / `Memo<SheetRef>` 切换在编译期已下沉为二进制样式块（`ZCS1`）；默认开启 `dynamic-class` 使纯静态应用仍链接完整运行期 `zenui-tailwind` 编译器与词汇表。
3. **Windows D3D12 纯 GL10 模糊阴影回退着色器（`SDF_SHADOW_BLUR_GL10`）**：约 173 KiB 的 `.dxil` 字节码。ADR-0095 规定 Windows 硬件与 WARP 均须满足 D3D12 Tier-2 + SM 6.0，硬件规范保证支持 `R16Float` 3D 线性采样与 Spandrel 3D LUT，纯 GL10 回退在 Windows 生产路径上永不触发。

同时，工作区此前仅提供一个 `[profile.release]`（`thin` LTO + `strip = "debuginfo"`），缺少面向最终分发的 `fat` LTO 去符号档、兼顾热路径 SIMD 性能的体积优化档，以及裁剪 unwind 表的 `panic = "abort"` 档。

## 决策

1. **默认关闭 `dynamic-class`（部分修订 ADR-0076）**：
   - `zenui` 与 `zenui-runtime` 的 `default = []`，`dynamic-class` 改为显式 opt-in 特性。
   - 关闭 `dynamic-class` 时，编译期 `class="..."`、`recipe!`、作用域 `css!` hook 及响应式 `Signal<SheetRef>` / `Memo<SheetRef>` 完全可用；运行期传入未注册的动态 Tailwind 字符串返回显式 `StyleMountError::Capability { target: "dynamic-class", .. }`。
2. **默认关闭 `complex-scripts`（部分修订 ADR-0020）**：
   - `zenui-render` 的 `default = ["system-fonts"]`，`zenui-windows` 的 `default = []`，根工作区 `parley_engine` 移除强制 `complex-scripts` 特性。
   - 未开启 `complex-scripts` 且未注入外部 `DictionaryProvider` 时，拉丁文本维持完整词边界，CJK/复杂脚本退化为 Parley WB999 逐字边界；需要内置词典的应用显式启用 `zenui-windows/complex-scripts` 或 `zenui-render/complex-scripts`，或经 ADR-0020 的 `DictionaryProvider` 注入自带语料。
3. **Windows 默认关闭 `shadow-blur-gl10`**：
   - `zenui-render` 与 `zenui-windows` 新增默认关闭的 `shadow-blur-gl10` 特性；`shader_catalog.json` 与 `xtask --features shaders` 生成的 `aot_shaders.rs` 通过 `#[cfg(any(not(target_os = "windows"), feature = "shadow-blur-gl10"))]` 仅在非 Windows 或显式开启该特性时嵌入 `SDF_SHADOW_BLUR_GL10`。
   - Windows 默认路径使用 `SDF_SHADOW_BLUR_LUT`（D3D12 Tier-2 / WARP 保证支持 `R16Float` 3D LUT）；CI 的 Windows 宿主分片显式开启 `--features complex-scripts,shadow-blur-gl10` 持续验证词典分词与 LUT↔GL10 1-LSB 等价性。
4. **分级稳定版发布 Profile 与 `panic = "abort"` 守卫**：
   - 在根 `Cargo.toml` 与 `templates/minimal-app/Cargo.toml` 同步提供四级链式发布 profile（由 `workspace_drift.rs` 防漂移校验）：
     - `release`：`opt-level = 3`、`lto = "thin"`、`codegen-units = 1`、`strip = "debuginfo"` + 冷路径包 `opt-level = "s"`（默认发布档，保留崩溃符号）；
     - `release-dist`：继承 `release`，升级 `lto = "fat"`、`strip = "symbols"`（高性能分发档）；
     - `release-size`：继承 `release-dist`，根 `opt-level = "s"`，同时显式固定 6 个热循环数值/SIMD crate（`vello_common`、`fearless_simd`、`kurbo`、`taffy`、`harfrust`、`skrifa`）为 `opt-level = 3`；
     - `release-abort`：继承 `release-size` 并启用 `panic = "abort"`。`zenui-core::catch_panic` 与 `zenui-runtime` 延迟 panic 前沿复提使用 `#[cfg(panic = "unwind")]` 守卫；在 `panic = "abort"` 下用户闭包 panic 直接终止进程，不再生成 unwind 捕获或恢复路径代码。
5. **惰性初始化 `State::todo_store` 与可复现量测工具**：
   - `State::todo_store` 改为 `Option<Box<Store<TodoRow>>>`，仅在首次访问 `Store` 时惰性分配并登记读取器，非 Todo 应用零启动分配。
   - 新增 `xtask binary-size`（纯安全 Rust 解析 PE 节区 `.text`/`.rdata`/`.data`/`.pdata` 与总字节数）并补齐 `ZENUI_STARTUP_TRACE=1` 的 D3D12 设备与 PSO 细粒度子阶段计时。

## 后果

- 纯静态默认应用在无须修改代码的情况下自动剥离运行期 `zenui-tailwind`、3.65 MiB ICU4X 复杂脚本词典与 173 KiB GL10 DXIL。
- 依赖运行期动态 Tailwind 字符串或内置 CJK 词典的应用须在 `Cargo.toml` 中显式声明 `zenui = { ..., features = ["dynamic-class"] }` 或 `zenui-windows = { ..., features = ["complex-scripts"] }`。
- `release-abort` 仅适合选择 fail-fast 的分发构建，不提供 ADR-0036 的用户闭包 unwind 恢复语义；默认 `release` / `release-dist` / `release-size` 仍保持 `panic = "unwind"` 与完整 panic containment。
- 修订 ADR-0020 中默认启用 `complex-scripts` 的条款，修订 ADR-0076 中默认启用 `dynamic-class` 运行期字符串编译的条款；两者其余契约（`DictionaryProvider` 接缝、静态/作用域样式面与开放 `data:*`）保持不变。

## 考虑过的选项

- **继续全部默认开启、仅靠文档提示手动 `default-features = false`**：新应用从 `templates/minimal-app` 起步时默认仍携带超过 4 MiB 死数据，违背“只为用到的能力付费”的原则。
- **彻底删除 `SDF_SHADOW_BLUR_GL10`**：会丢失非 Windows 缺少 `R16Float` 3D 线性采样设备上的回退能力，并失去 1-LSB 硬件 LUT 数值回归基准；改为 Windows 可选 feature 兼顾零体积与持续验证。
- **将 `panic = "abort"` 设为默认 `[profile.release]`**：会破坏 ADR-0036 在默认发布构建中的用户闭包 panic 隔离语义；独立为显式 `release-abort` profile 由应用自主选择。
