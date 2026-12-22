# Gallery 与可见验证

本页是 `zenui-gallery` 可见交互验证工作台的 canonical home。实现位于 `crates/gallery/`；测试层预算与执行规则见[测试架构](测试架构.md)，主题与 token 语义见[设计 token 与主题](token与主题.md)。

`zenui-gallery` 不属于公共 SDK 面，也不发布。旧版 14 页与离线 `.golden` 绘制记录矩阵已移除：新 gallery 以 Tailwind 4.3.5 与真实 Windows 可见 GPU 窗口从零重写，遵循“做到哪写到哪”的原则——每交付一项基础能力或一个 `zenui-shadcn` 组件，直接加入对应可见交互页并实机运行点测，不再以过时的离线快照作为基准。

## 运行可见窗口

```sh,ignore
cargo run -p zenui-gallery --locked --bin zenui-gallery
cargo run -p zenui-gallery --locked --bin zenui-gallery -- --dark
cargo run -p zenui-gallery --locked --bin zenui-gallery -- --rtl
```

- 默认启动浅色 LTR 可见窗口，顶栏提供全局浅色/深色外观切换（绑定 `WindowCtx::appearance()`）。
- `--dark` 通过 `HostConfig::with_appearance(Appearance::Dark)` 以深色外观启动。
- `--rtl` 通过 `HostConfig::with_direction(Direction::Rtl)` 以原生 RTL 方向启动，用于实机验证 `:dir(rtl)` 布局镜像与方向性图标的 `rtl:-scale-x-100`。

## 当前页面

| 页面 | 覆盖 |
| --- | --- |
| icons | 全部 113 个钉住官方 `lucide@0.474.0` 矢量图标与自定义 `IconRegistry` SVG 路径（`app-mark`）；提供实时搜索过滤、全量 / shadcn Core 17 / 方向性 16 分类筛选、16/20/24/32px 尺寸切换、1.5/2.0/2.5 描边切换、RTL 镜像预览开关、描边圆点与 `stroke-0` 检查行，以及右侧实时图标检查器 |

后续每个重写后的 `zenui-shadcn` 组件（如 `Button` 等）按交付顺序逐页接入侧栏与主工作区。

## 验证

```sh,run
cargo test -p zenui-gallery --locked
```

`crates/gallery/src/app.rs` 的单元测试在 headless `Runtime` 中验证页面挂载、筛选、点击选卡更新检查器、深浅色外观切换，以及带自定义 `IconRegistry` 的整页 `Scene` 构建；视觉、排版、抗锯齿与交互体验以 Windows 可见 GPU 窗口实跑检查为准。`gallery` 测试层预算为 3 个顶层目标，当前占用 0 个（登记在 `xtask/src/budgets.rs`）。
