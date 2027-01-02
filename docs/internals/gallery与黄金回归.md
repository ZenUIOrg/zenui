# Gallery 与可见验证

本页是 `zenui-gallery` 可见交互验证工作台的 canonical home。实现位于 `crates/gallery/`；测试层预算与执行规则见[测试架构](测试架构.md)，主题与 token 语义见[设计 token 与主题](token与主题.md)。

`zenui-gallery` 不属于公共 SDK 面，也不发布。旧版 14 页与离线 `.golden` 绘制记录矩阵已移除：新 gallery 以全语义 shadcn token、Tailwind 4.3.5 与真实 Windows 可见 GPU 窗口从零重写，外壳与各组件页直接 dogfood `zenui::shadcn`（全部 27 个已交付组件家族）并内置无外部资产依赖的程序化 `gallery_icons()` / `gallery_images()` 注册表，随组件迁移逐页扩展。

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
- `--dark`、`--rtl` 与 `--high-contrast` 分别通过 `HostConfig` 以深色外观、原生 RTL 方向或系统高对比度启动；`--page=<icons|alert|aspect-ratio|avatar|badge|button|button-group|card|checkbox|empty|field|input|input-group|item|kbd|label|marker|native-select|progress|radio-group|separator|skeleton|slider|spinner|switch|textarea|toggle|toggle-group>` 指定初始页面。
- 侧栏导航与全部 27 个可滚动组件页均采用外层独立滚动视口（`overflow-y-auto`）+ 内层四周留白（`p-1 pe-4 pb-8` / `pb-4`），保证 1px 卡片边框、`focus-visible:ring-3` 外环与 12px 覆盖式滚动条互不裁切重叠，并在 LTR / RTL 与 100% / 125% / 150% 缩放下自动镜像与滚动。

## 当前页面

| 分组 | 页面 | 覆盖 |
| --- | --- | --- |
| Foundations | `icons` | 默认展示 93 个精选高频图标，并经可选 `zenui-icons-lucide-catalog` 支持全部 1,594 个规范图标（空查询按分类筛选）与 209 个官方别名（非空关键词按规范名与别名实时搜索）`lucide-react@0.511.0` 矢量图标动态挂载（单次网格上限 120 项并在摘要精确报告已显示/总匹配数），附带编译期 `icon_svg!` 自定义字形（`app-mark`）；提供分类筛选、16/20/24/32px 尺寸与 1.5/2.0/2.5 描边切换、全局 `:dir(rtl)` 联动自动镜像，以及右侧检查器内的实时 **"In shadcn::Button"** 联动预览 |
| Components | `alert` | `zenui::shadcn::Alert`（Default / Destructive 切换、前导图标双列自动网格、`AlertAction` 尾侧留白与 `role="alert"` 实时区域） |
| Components | `aspect-ratio` | `zenui::shadcn::AspectRatio`（`16/9`、`4/3`、`1/1`、`21/9` 实时切换、`--ratio` 驱动 `aspect-(--ratio)` 几何与静态网格对比） |
| Components | `avatar` | `zenui::shadcn::Avatar` 6 部件家族（`Sm`/`Default`/`Lg` 切换、`Idle`/`Loading`/`Loaded`/`Error` 响应式四态、`AvatarBadge` 与 `AvatarGroup`/`AvatarGroupCount`） |
| Components | `badge` | `zenui::shadcn::Badge`（6 变体实时 Playground、`aria:invalid` 环、逻辑光学图标留白、多态 `role="link"` 与 `badge_variants_part`） |
| Components | `button` | `zenui::shadcn::Button` 完整交互工作台：实时 Playground + Rust `view!` 代码生成与激活计数、6 变体 × 状态矩阵（常规 / `aria:invalid` / `disabled` / `focusable_when_disabled` / `pending`）、8 尺寸与 `button-group` 圆角覆写、图标光学留白与 RTL 镜像、原生 `<form>` 提交/重置与多态 `render` / `button_variants_part` |
| Components | `button-group` | `zenui::shadcn::ButtonGroup` 3 部件家族（水平/垂直拼接、逻辑边去双边框、嵌套分组、`ButtonGroupText`、`ButtonGroupSeparator` 与 `ButtonSize::Xs` 圆角统一） |
| Components | `card` | `zenui::shadcn::Card` 7 部件组合：`Default`/`Sm` `--card-spacing` 切换、`border border-foreground/10` 1px 描边、`CardAction` 双列网格、`CardFooter` `mt-auto` 贴底与 `[.border-b]` 标题分割线 |
| Components | `checkbox` | `zenui::shadcn::Checkbox` 三态勾选（未选 / 选中 / 部分选中）、全选父子联动、`aria-invalid` / 禁用 / 只读与 `peer-disabled` 标签联动 |
| Components | `empty` | `zenui::shadcn::Empty` 6 部件空状态容器（`EmptyMediaVariant::{Icon, Default}`、虚线边框切换与操作区布局） |
| Components | `field` | `zenui::shadcn::Field` 10 部件家族（`FieldSet`/`FieldLegend`/`FieldGroup`/`FieldSeparator`、实时去重 `FieldError` 显隐与列表切换、`@container/field-group` 响应式 `Field` 及 `FieldLabel > Field` 整卡选择含禁用卡片） |
| Components | `input` | `zenui::shadcn::Input`：受控邮箱与 Enter 提交、响应式密码掩码切换、`max_length=16` 计数与 `InputController` 重置聚焦、以及错误/只读/禁用状态矩阵 |
| Components | `input-group` | `zenui::shadcn::InputGroup` 6 部件家族：行首/行尾图标、文本、`Kbd` 与密码切换 `InputGroupButton`、错误/禁用态，以及顶部/底部块级附着槽组合 `InputGroupTextarea` |
| Components | `item` | `zenui::shadcn::Item` 10 部件家族（3 变体 × 3 尺寸组合、`ItemGroup` `role="list"`、`ItemMediaVariant::{Default, Icon, Image}`、`ItemHeader`/`ItemFooter`、`ItemSeparator` 与多态 `role="link"` 行） |
| Components | `kbd` | `zenui::shadcn::Kbd` / `KbdGroup`：单键、组合键、图标键、按钮内嵌快捷键与 `data-slot="tooltip-content"` 反色适配 |
| Components | `label` | `zenui::shadcn::Label`：`labelled-by` 无障碍输入绑定、布尔 `group-data-[disabled]` 与 `peer-disabled` 联动态 |
| Components | `marker` | `zenui::shadcn::Marker` 3 部件家族（`Default` / `Separator` `::before`+`::after` 细线 / `Border` 章节分割与单行内联链接） |
| Components | `native-select` | `zenui::shadcn::NativeSelect`：`Default`/`Sm` 双尺寸、`NativeSelectOptGroup` 分组、禁用项、`NativeSelectController` 重置聚焦、LTR/RTL 逻辑尾部箭头及错误/只读/禁用态 |
| Components | `progress` | `zenui::shadcn::Progress` 5 部件家族（0%/25%/65%/100% 确定值与不确定态切换、`ProgressLabel`/`ProgressValue` 联动与 `custom_track={true}` 定制轨道） |
| Components | `radio-group` | `zenui::shadcn::RadioGroup` 字符串键单选、垂直方向键自动选择、只读水平聚焦与禁用跳过 |
| Components | `separator` | `zenui::shadcn::Separator`（水平/垂直 1px 分隔线、装饰 `role="spacer"` 切换、内联工具栏与调用方工具类覆写） |
| Components | `skeleton` | `zenui::shadcn::Skeleton`：脉冲/静止切换（`animate-none`）、头像+文本组合骨架、卡片骨架与无障碍跳过 |
| Components | `slider` | `zenui::shadcn::Slider`：单值、双端范围（最小间距约束）、水平与独立定高垂直轨道、禁用态 |
| Components | `spinner` | `zenui::shadcn::Spinner`：Lucide `loader-2` 旋转、尺寸与语义色覆盖、自定义 `render` 图标及按钮/徽标内嵌装饰态 |
| Components | `switch` | `zenui::shadcn::Switch`：`Default`/`Sm` 双尺寸、LTR/RTL 滑块镜像平移动效、`aria-invalid`/禁用/只读与高对比度可见性 |
| Components | `textarea` | `zenui::shadcn::Textarea`：受控多行文本域（`rows=4` 字符/行数统计）、`ModEnter`（Ctrl/Cmd+Enter）快捷提交，以及错误/只读/禁用态 |
| Components | `toggle` | `zenui::shadcn::Toggle`：`Default`/`Outline` 变体 × `Sm`/`Default`/`Lg` 尺寸、`aria-pressed` 与 `focusable_when_disabled` 软禁用 |
| Components | `toggle-group` | `zenui::shadcn::ToggleGroup`：单选 `spacing=0` 逻辑拼缝、多选文档序归整、垂直等宽拉伸与 roving 焦点 |

## 验证

```sh,run
cargo test -p zenui-gallery --locked -- --test-threads=1
```

`crates/gallery/src/app.rs` 与 `crates/gallery/src/tests/mod.rs` 的单元测试覆盖全部 28 个页面的导航、交互状态联动、全局 Dark/RTL/Text Scale 切换、6 组环境矩阵（Light LTR 100%/125%/150%、Dark RTL 100%/150%、High-Contrast LTR 100%）下的卡片边框/滚动留白/无压缩不变量审计，以及真实 GPU 上 27/28 非 `Avatar` 页面 100% Zero-Vello Pure SDF 渲染校验（`Avatar` 保留上游 `after:mix-blend-darken`/`dark:after:mix-blend-lighten` 内描边）；视觉与抗锯齿体验以 Windows 可见 GPU 窗口实跑为准。`gallery` 测试层预算为 3 个顶层目标，当前占用 0 个（登记在 `xtask/src/budgets.rs`）。
