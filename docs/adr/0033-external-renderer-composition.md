---
status: superseded-in-part
date: 2026-12-01
supersedes: [0028]
superseded_by: [0096]
---

# 外部渲染器叠加合成与原型退役

## 背景

应用需要把 ZenUI 绘制叠加在外部渲染器（3D 场景、视频或自定义 GPU 管线）产生的颜色目标上。`zenui-render` 已经能把 `Scene` 画进任意 `TextureView`，但产品还没有外部纹理、叠加合成或 3D 内容叶的实现；[渲染与平台](../internals/渲染与平台.md)把“图像、外部纹理与 3D”列为目标能力。

仓库曾用 `examples/desktop_poc` 与 `examples/native_poc` 验证这些机制。两个原型各自是独立 workspace、独立锁文件，只由单独的 CI 矩阵构建；`desktop_poc` 的核心像素断言写在 `main()` 里，`cargo test` 只编译、不执行，CI 从未验证过合成结果。

## 决策

- 外部渲染器与 UI 共享一个颜色目标时，外部 pass 用 `LoadOp::Load` 保留已经写入的内容，不清屏。
- UI 在独立的 straight-alpha `Rgba8Unorm` 纹理中绘制，再由一个全屏 pass 做 source-over 合成，不启用硬件 blend：

  ```text
  alpha = top.a + bottom.a * (1 - top.a)
  rgb   = (top.rgb * top.a + bottom.rgb * bottom.a * (1 - top.a)) / max(alpha, 1e-6)
  ```

  采样得到的是 straight alpha，乘 alpha 发生在合成时，而不是写回时。
- 外部纹理通过 `vello_gpu` 的 `TextureId` 与 `ImageSource::external_texture` 绑定进 `Scene`。
- 外部纹理采样、2D 背景、CJK 字形与 GPU/`vello_cpu` 预乘一致由 [`crates/render/tests/renderer_probes.rs`](../../crates/render/tests/renderer_probes.rs) 自动覆盖；GPU 用例只在 Windows 上运行，没有 adapter 时跳过。
- 上面的双纹理合成公式来自已退役 `desktop_poc` 的手动探针（`LoadOp::Load` 保留底层、straight-alpha 全屏合成）。产品接入 3D 内容叶时，再针对宿主路径补自动测试。
- 退役 `examples/` 下的三个原型。它们验证的其余机制已经由主工作区覆盖：
  - 宏 lowering、样式词表与编译期诊断：`crates/macro`、`crates/style` 与 facade 的 trybuild 用例；
  - 信号、owner 与绑定刷新：`crates/core` 与 runtime 测试；
  - Taffy 布局、Parley 整形与 `vello_gpu` 绘制：`crates/render` 及其测试；
  - 复杂脚本分词、合成粗体/斜体与预乘 alpha 参考：`renderer_probes.rs`；
  - 外部纹理绑定：`renderer_probes.rs`。
- 本条取代 [ADR-0028](0028-virtual-workspace-and-facade.md) 中“模板与原型保持独立 workspace”的原型部分；模板仍然独立。[ADR-0003](0003-native-renderer-stack.md) 对 `native_poc` 选型来源的记录保持不变。

## 后果

- 仓库只保留一种示例形态：`crates/<crate>/examples/`，由主 workspace 的 fmt、Clippy、测试与锁文件覆盖。测试字体放在 `crates/test-support/assets/`。
- 删除 `prototypes` CI 矩阵；main 的分支保护需要同步移除 9 个 `prototypes (os / example)` required context。
- 外部纹理与 GPU/CPU alpha 探针只在 Windows 上自动运行；双纹理合成在接入 3D 内容叶时补针对宿主入口的测试，而不是恢复独立原型。
- 外部渲染器必须提供与 UI 纹理同尺寸的 straight-alpha 目标；sRGB 目标的处理沿用 [ADR-0003](0003-native-renderer-stack.md) 的结论。
- 原型目录不再作为依赖来源；主工作区的测试资产与依赖全部来自 `crates/`。

## 备选方案

- **保留三个独立原型**：锁文件、格式与 Clippy 覆盖都要并行维护，CI 还要保留 9 个必需检查；核心断言仍不会被执行。拒绝。
- **把合成能力直接做成产品 API**：3D 内容叶尚未进入产品范围，先固化机制与探针，等产品入口出现时再设计 API。拒绝当前实现，保留后续空间。
- **用文档记录合成公式但不留测试**：公式容易在后续改动中漂移，探针成本低且可在 CI 执行，保留为测试更可靠。
