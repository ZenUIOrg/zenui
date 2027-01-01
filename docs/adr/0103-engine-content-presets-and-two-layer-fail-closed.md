---
status: superseded-in-part
date: 2027-01-01
supersedes: [0102]
superseded_by: [0106]
---

# 引擎内容分级预设、原子能力门控与双层闭默认握手

## 背景

在完成默认关闭 `dynamic-class` / `complex-scripts` / `shadow-blur-gl10` 与 `ZCT1` 类型化静态 IR 收敛后，最小桌面应用（`templates/minimal-app`）的剩余静态体积主要来自 `zenui-render` 与 `zenui-style` 中无条件编入的 11 个可选渲染/样式子系统：CSS Grid（`taffy/grid`）、渐变背景、虚线/点线/双线边框着色器、计算值动效与 Presence（`motion_engine`/`motion_pass`/`motion_presence` 及 `zenui-style::cascade::animate`）、内外圆角阴影着色器与 Spandrel LUT、滤镜/背景滤镜/混合模式/蒙版/裁剪路径 Render-Graph、CSS Values 5 `attr()` 求值器、光学材质着色器、Slug GPU 矢量文本管线、PNG 位图字形解码栈（`png` 与底层 DEFLATE 解压依赖）以及 1,500+ 内建 Lucide 图标表。

同时，仅做 Cargo feature 条件裁剪存在静默降级风险：如果应用在开启 `minimal` 预设后仍然编写 `class="grid"`、`class="shadow-md"`、`style="filter: blur(4px)"` 或经 `var(--*)` / 主题自定义变量间接求值这些能力，静默跳过绘制或退回默认样式会造成难以定位的运行时视觉偏差。

## 决策

1. **三档引擎内容预设与 11 项原子内容特性（部分修订 ADR-0102）**：
   - 在 `zenui-render` 与 `zenui-windows` 上统一提供三档内容预设：
     - `minimal`：仅保留核心 Flex/Block 布局、纯色背景与实线边框、圆角与普通不透明度隔离层、单色/LCD/COLR 文本、Tier-1 矢量回退与自定义 `IconRegistry`；关闭全部可选着色器族、Grid、渐变、虚线边框、动效、阴影、滤镜/蒙版、光学材质、Slug 文本、PNG 位图字形、`attr()` 求值器与内建 Lucide 图标表；
     - `standard`：开启日常桌面 UI 所需的 10 项原子能力（`css-grid`、`gradients`、`dashed-borders`、`motion`、`shadows`、`effects`、`css-attr`、`slug-text`、`bitmap-glyphs`、`builtin-icons`），不含 `optical-material` 与约 3.65 MiB 的 `complex-scripts`；
     - `full`：`standard` 叠加 `optical-material` 与 `complex-scripts`。
   - 保持既有默认行为向后兼容：`zenui-render` 的 `default = ["standard", "optical-material", "system-fonts"]`，`zenui-windows` 的 `default = ["standard", "optical-material"]`；`templates/minimal-app` 默认启用 `standard` 并提供显式 `minimal` / `standard` / `full` 特性入口。
   - 原子依赖闭合：`css-grid` 激活 `taffy/grid`（根 `Cargo.toml` 中 `taffy` 设为 `default-features = false`）；`effects` 蕴含 `gradients`；`shadow-blur-gl10` 蕴含 `shadows`；`bitmap-glyphs` 门控可选 `png` 与 `glifo/png`；`filter_blur` 与 `filter_scale` 两份 AOT 着色器由 `any(feature = "effects", feature = "shadows")` 共享门控，其余 12 份可选着色器按各自能力精确条件嵌入。
   - 非 CSS 渲染能力按既有明确契约退化或报显式错误：关闭 `slug-text` 后轴对齐文本经 `SdfMaskAtlas`、旋转文本经 Tier-1 `SparseStrips` 光栅化；关闭 `bitmap-glyphs` 后 PNG 位图字形映射为 `Unsupported` 退回轮廓/替换标记，COLRv0/COLRv1 彩色字形不受影响；关闭 `builtin-icons` 后未在 `IconRegistry` 登记的名称返回 `SceneError::UnknownIcon`。

2. **双层闭默认能力握手（Layer-1 编译期 + Layer-2 场景构建期）**：
   - `zenui-style` 新增零默认开启的 `enforce-render-caps`（仅由 `zenui-render` 激活，纯无头 `zenui` 消费者与 `zenui-style` 单测不受影响，并由 `xtask check-architecture` 的最小 consumer 守卫强制禁止泄漏）与 7 个 `render-cap-{css-grid,gradients,dashed-borders,motion,shadows,effects,css-attr}` 特性，对外公开常量位图 `COMPILED_RENDER_CAPS` 与编译期断言入口 `assert_target_caps<const REQUIRED: u32>()`。
   - **Layer-1（编译期 `const` 断言）**：`zenui-macro` 在 `class="..."`、`recipe!`、`style="..."`、字面 `style:*="..."` 与 `#[component]` `css!` 五类应用侧展开处（跳过内部库根 `::zenui_runtime` 以免未挂载的库组件阻断 `minimal` 应用编译）发射 `const _: () = ::zenui::style::cascade::assert_target_caps::<REQUIRED>();`。当应用链接 `zenui-render` 且静态样式引用了未编入的能力位时，直接编译失败并准确指出缺失的 Cargo feature 名。
   - **Layer-2（场景构建期 O(1) 闭默认复核）**：
     - 级联前：`zenui-render` 在全部生产 `Resolve` 入口（主元素、`::before`/`::after`/`::placeholder`/`::selection` 伪元素、Presence 覆写与幽灵退出探测）通过原子缓存的 `StyleSet::try_required_caps()`、`InlineDecl::required_caps()`、祖先表 `required_caps()` 与 `ThemeVars::required_caps()` 执行 O(1) 位掩码核对；
     - 级联中/后：当 `css-attr` 关闭且未开启 `runtime-css` 时，`zenui-style` 改用零体积 `resolve_attr_stub` 并在触及 `attr()` 时返回 `ResolveError::UnsupportedRenderCapability`；同时 `verify_computed_style_capabilities` 复核最终 `ComputedStyle`（含单层与多层 `background-blend-mode`），封死经 `var(--*)` 或 `Theme::set_custom_var` 间接引入未编入能力的绕过路径；
     - 缺失任一能力一律返回显式 `SceneError::UnsupportedCapability { node, capability, feature }`，绝不静默丢弃或降级。

3. **独立按包 3 预设 CI 矩阵**：
   - 在 CI 中以独立按包命令分别验证 `zenui-render`、`zenui-windows` 与 `templates/minimal-app` 的 `minimal` / `standard` / `full` 三档编译与 `preset_fail_closed` 集成测试，严禁与 `--workspace` 合并执行以防 Cargo 特性联合掩盖裁剪回归。

## 后果

- 需要极致体积的静态应用仅需在 `Cargo.toml` 中选择 `minimal`（或 `minimal` + 所需单个原子 feature）即可在编译期和链接期整块移除未使用的着色器、Taffy Grid、PNG 解码栈、动效引擎、内建图标表与 `attr()` 求值器。
- 启用子集预设后误用未编入 CSS 能力会在编译期（静态应用写法）或首次构图（库组件 / `var(--*)` / 运行期动态样式）立刻暴露明确 feature 名，零静默视觉退化。
- 默认 `zenui-render` / `zenui-windows` 消费者的编译与运行行为完全保持向后兼容，仅修订 ADR-0102 中 `zenui-render` / `zenui-windows` 默认特性列表的组织方式（`complex-scripts` 与 `shadow-blur-gl10` 仍保持默认关闭）。

## 考虑过的选项

- **仅在运行期静默忽略未编入能力（降级绘制）**：会导致 `minimal` 与 `standard` 产出不同界面且无任何报错，违反 ZenUI 的显式失败契约。
- **在内部组件库 `zenui-shadcn`/`zenui-ui` 处也发射 Layer-1 `const` 断言**：在组件按需拆分落地前会导致依赖 `zenui` 但只挂载基础控件的 `minimal` 应用无法编译；跳过内部库根并由 Layer-2 在实际挂载构图时拦截兼顾零误伤与闭默认安全。
- **在根 `Cargo.toml` 保留 `taffy` 默认特征**：会使 `taffy/grid` 在 `minimal` 下无法裁剪，改为根表显式列出除 `grid` 外的全部非 Grid 特征并由 `css-grid` 转发 `taffy/grid`。
