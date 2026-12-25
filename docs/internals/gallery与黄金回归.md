# Gallery 与可见验证

本页是 `zenui-gallery` 可见交互验证工作台的 canonical home。实现位于 `crates/gallery/`；测试层预算与执行规则见[测试架构](测试架构.md)，主题与 token 语义见[设计 token 与主题](token与主题.md)。

`zenui-gallery` 不属于公共 SDK 面，也不发布。旧版 14 页与离线 `.golden` 绘制记录矩阵已移除：新 gallery 以全语义 shadcn token、Tailwind 4.3.5 与真实 Windows 可见 GPU 窗口从零重写，外壳与各组件页直接 dogfood `zenui::shadcn`（全部 16 个已交付组件家族）并内置无外部资产依赖的程序化 `gallery_icons()` / `gallery_images()` 注册表，随组件迁移逐页扩展。

## 运行可见窗口

```sh,ignore
cargo run -p zenui-gallery --locked --bin zenui-gallery
cargo run -p zenui-gallery --locked --bin zenui-gallery -- --page=avatar
cargo run -p zenui-gallery --locked --bin zenui-gallery -- --dark --rtl --page=button-group
cargo run -p zenui-gallery --locked --bin zenui-gallery -- --high-contrast
```

- 默认启动浅色 LTR 可见窗口（初始 `icons` 页），顶栏内置三项全局实时开关：
  - **Light / Dark**：绑定 `WindowCtx::appearance()` 实时切换浅色与深色主题；
  - **LTR / RTL**：响应式切换根元素 `dir="ltr"|"rtl"`，实时驱动 `:dir(rtl)`、逻辑边距与方向性图标镜像；
  - **Text Scale（100% / 125% / 150%）**：响应式切换根 `--font-size-root`（`16px` / `20px` / `24px`），实时缩放全部 `rem` 排版与组件尺寸。
- `--dark`、`--rtl` 与 `--high-contrast` 分别通过 `HostConfig` 以深色外观、原生 RTL 方向或系统高对比度启动；`--page=<icons|alert|aspect-ratio|avatar|badge|button|button-group|card|empty|item|kbd|label|marker|progress|separator|skeleton|spinner>` 指定初始页面。

## 当前页面

| 分组 | 页面 | 覆盖 |
| --- | --- | --- |
| Foundations | `icons` | 全部 113 个钉住官方 `lucide@0.474.0` 矢量图标与自定义 `IconRegistry` SVG 路径（`app-mark`）；提供实时搜索、全量 / shadcn Core 17 / 方向性 16 分类筛选、16/20/24/32px 尺寸与 1.5/2.0/2.5 描边切换、全局 `:dir(rtl)` 联动镜像，以及右侧检查器内的实时 **"In shadcn::Button"** 联动预览 |
| Components | `alert` | `zenui::shadcn::Alert`（Default / Destructive 切换、前导图标双列自动网格、`AlertAction` 尾侧留白与 `role="alert"` 实时区域） |
| Components | `aspect-ratio` | `zenui::shadcn::AspectRatio`（`16/9`、`4/3`、`1/1`、`21/9` 实时切换、`--ratio` 驱动 `aspect-(--ratio)` 几何与静态网格对比） |
| Components | `avatar` | `zenui::shadcn::Avatar` 6 部件家族（`Sm`/`Default`/`Lg` 切换、`Idle`/`Loading`/`Loaded`/`Error` 响应式四态、`AvatarBadge` 与 `AvatarGroup`/`AvatarGroupCount`） |
| Components | `badge` | `zenui::shadcn::Badge`（6 变体实时 Playground、`aria:invalid` 环、逻辑光学图标留白、多态 `role="link"` 与 `badge_variants_part`） |
| Components | `button` | `zenui::shadcn::Button` 完整交互工作台：实时 Playground + Rust `view!` 代码生成与激活计数、6 变体 × 状态矩阵（常规 / `aria:invalid` / `disabled` / `focusable_when_disabled` / `pending`）、8 尺寸与 `button-group` 圆角覆写、图标光学留白与 RTL 镜像、原生 `<form>` 提交/重置与多态 `render` / `button_variants_part` |
| Components | `button-group` | `zenui::shadcn::ButtonGroup` 3 部件家族（水平/垂直拼接、逻辑边去双边框、嵌套分组、`ButtonGroupText`、`ButtonGroupSeparator` 与 `ButtonSize::Xs` 圆角统一） |
| Components | `card` | `zenui::shadcn::Card` 7 部件组合：`Default`/`Sm` `--card-spacing` 切换、`CardAction` 双列网格、`CardFooter` 底部归零与 `[.border-b]` 标题分割线 |
| Components | `empty` | `zenui::shadcn::Empty` 6 部件空状态容器（`EmptyMediaVariant::{Icon, Default}`、虚线边框切换与操作区布局） |
| Components | `item` | `zenui::shadcn::Item` 10 部件家族（3 变体 × 3 尺寸组合、`ItemGroup` `role="list"`、`ItemMediaVariant::{Default, Icon, Image}`、`ItemHeader`/`ItemFooter`、`ItemSeparator` 与多态 `role="link"` 行） |
| Components | `kbd` | `zenui::shadcn::Kbd` / `KbdGroup`：单键、组合键、图标键、按钮内嵌快捷键与 `data-slot="tooltip-content"` 反色适配 |
| Components | `label` | `zenui::shadcn::Label`：`labelled-by` 无障碍输入绑定、`group-data-[disabled=true]` 与 `peer-disabled` 联动态 |
| Components | `marker` | `zenui::shadcn::Marker` 3 部件家族（`Default` / `Separator` `::before`+`::after` 细线 / `Border` 章节分割与内联链接） |
| Components | `progress` | `zenui::shadcn::Progress` 5 部件家族（0%/25%/65%/100% 确定值与不确定态切换、`ProgressLabel`/`ProgressValue` 联动与 `custom_track={true}` 定制轨道） |
| Components | `separator` | `zenui::shadcn::Separator`（水平/垂直 1px 分隔线、装饰 `role="spacer"` 切换、内联工具栏与调用方工具类覆写） |
| Components | `skeleton` | `zenui::shadcn::Skeleton`：脉冲/静止切换（`animate-none`）、头像+文本组合骨架、卡片骨架与无障碍跳过 |
| Components | `spinner` | `zenui::shadcn::Spinner`：Lucide `loader-2` 旋转、尺寸与语义色覆盖、自定义 `render` 图标及按钮/徽标内嵌装饰态 |

## 验证

```sh,run
cargo test -p zenui-gallery --locked
```

`crates/gallery/src/app.rs` 的单元测试在 headless `Runtime` 中覆盖全部 17 个页面的导航、交互状态联动、全局 Dark/RTL/Text Scale 切换，以及带自定义 `IconRegistry` 与 `ImageRegistry` 的完整 Light / Dark RTL `Scene` 构建；视觉与抗锯齿体验以 Windows 可见 GPU 窗口实跑为准。`gallery` 测试层预算为 3 个顶层目标，当前占用 0 个（登记在 `xtask/src/budgets.rs`）。
