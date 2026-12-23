# Gallery 与可见验证

本页是 `zenui-gallery` 可见交互验证工作台的 canonical home。实现位于 `crates/gallery/`；测试层预算与执行规则见[测试架构](测试架构.md)，主题与 token 语义见[设计 token 与主题](token与主题.md)。

`zenui-gallery` 不属于公共 SDK 面，也不发布。旧版 14 页与离线 `.golden` 绘制记录矩阵已移除：新 gallery 以全语义 shadcn token、Tailwind 4.3.5 与真实 Windows 可见 GPU 窗口从零重写，外壳导航、顶栏开关、筛选条与交互控件直接 dogfood `zenui::shadcn::Button` 与 `zenui::shadcn::Separator`（图标网格卡片保持自定义 `<button>` 瓦片），并随组件迁移逐页扩展。

## 运行可见窗口

```sh,ignore
cargo run -p zenui-gallery --locked --bin zenui-gallery
cargo run -p zenui-gallery --locked --bin zenui-gallery -- --page=button
cargo run -p zenui-gallery --locked --bin zenui-gallery -- --dark --rtl --page=button
cargo run -p zenui-gallery --locked --bin zenui-gallery -- --high-contrast
```

- 默认启动浅色 LTR 可见窗口（初始 `icons` 页），顶栏内置三项全局实时开关：
  - **Light / Dark**：绑定 `WindowCtx::appearance()` 实时切换浅色与深色主题；
  - **LTR / RTL**：响应式切换根元素 `dir="ltr"|"rtl"`，实时驱动 `:dir(rtl)`、逻辑边距与方向性图标镜像；
  - **Text Scale（100% / 125% / 150%）**：响应式切换根 `--font-size-root`（`16px` / `20px` / `24px`），实时缩放全部 `rem` 排版与按钮尺寸。
- `--dark`、`--rtl` 与 `--high-contrast` 分别通过 `HostConfig` 以深色外观、原生 RTL 方向或系统高对比度启动；`--page=<icons|button>` 指定初始页面。

## 当前页面

| 分组 | 页面 | 覆盖 |
| --- | --- | --- |
| Foundations | `icons` | 全部 113 个钉住官方 `lucide@0.474.0` 矢量图标与自定义 `IconRegistry` SVG 路径（`app-mark`）；提供实时搜索、全量 / shadcn Core 17 / 方向性 16 分类筛选、16/20/24/32px 尺寸与 1.5/2.0/2.5 描边切换、全局 `:dir(rtl)` 联动镜像，以及右侧检查器内的实时 **"In shadcn::Button"** 联动预览 |
| Components | `button` | `zenui::shadcn::Button` 完整交互工作台：实时 Playground + Rust `view!` 代码生成与激活计数、6 变体 × 状态矩阵（常规 / `aria:invalid` / `disabled` / `focusable_when_disabled` / `pending`）、8 尺寸与 `button-group` 圆角覆写、图标光学留白与 RTL 镜像、原生 `<form>` 提交/重置与多态 `render` / `button_variants_part` |

## 验证

```sh,run
cargo test -p zenui-gallery --locked
```

`crates/gallery/src/app.rs` 的单元测试在 headless `Runtime` 中覆盖 `icons` 与 `button` 两页的切换、筛选、Playground 状态联动、表单提交/重置、多态链接激活、全局 Dark/RTL/Text Scale 切换，以及带自定义 `IconRegistry` 的完整 Light / Dark RTL `Scene` 构建；视觉与抗锯齿体验以 Windows 可见 GPU 窗口实跑为准。`gallery` 测试层预算为 3 个顶层目标，当前占用 0 个（登记在 `xtask/src/budgets.rs`）。
