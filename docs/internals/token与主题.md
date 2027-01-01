# 设计 token 与主题

`zenui-style` 的 `token` 模块登记设计 token，`theme` 模块定义平台中立的 `Theme` 契约。Tailwind 4.3.5 工具类与 `css!` / `recipe!` 样式表通过 `var(--*)` 引用主题变量，尺寸条件在下沉期直接展开为字面 `@media` / `@container` 规则；场景构建时通过 `Theme::to_cascade_theme_vars` 把 `SceneEnv` 携带的 `Theme` 注入唯一 CSS 级联引擎，同时由 `RenderPalette::from_theme` 派生 intrinsic 视觉与宿主焦点环/选区使用的绘制调色板。决策见 [ADR-0073](../adr/0073-style-engine-is-a-css-cascade.md)（取代 [ADR-0045](../adr/0045-design-tokens-and-theming.md)、[ADR-0067](../adr/0067-bounded-relation-conditions-and-skin-as-data.md) 与 [ADR-0070](../adr/0070-shadcn-theme-roles-and-oklch.md)）。

## Token 登记

每个 token 是封闭类别枚举里的一个值，并在 `token::TOKENS` 中恰有一条登记：canonical 名称、类别与一个基础值。`TokenId::from_name` 是跨类别入口，类别枚举的 `from_name` 只接受本类别名称；名称区分大小写，未知名称返回 `UnknownToken`，不回退到默认 token 或默认值。

| 类别 | 枚举 | 名称前缀 | 数量 | 值表示 |
| --- | --- | --- | --- | --- |
| 颜色 | `ColorToken` | `color.` | 52 | RGBA 字节 |
| 间距 | `SpacingToken` | `space.` | 12 | 逻辑点，步长 × 4 |
| 圆角 | `RadiusToken` | `radius.` | 9 | 固定逻辑点或胶囊 |
| 字号 | `FontSizeToken` | `font.size.` | 6 | 逻辑点 |
| 字重 | `FontWeightToken` | `font.weight.` | 4 | 整数 |
| 行高 | `LineHeightToken` | `font.line-height.` | 4 | 1/64 定点倍数 |
| 字距 | `LetterSpacingToken` | `font.letter-spacing.` | 3 | 1/64 em 定点值 |
| 边框宽度 | `BorderWidthToken` | `border-width.` | 3 | 逻辑点 |
| 阴影 | `ShadowToken` | `shadow.` | 4 | 偏移、模糊、扩散与颜色来源 |
| 动效时长 | `MotionDurationToken` | `motion.duration.` | 4 | 毫秒 |
| 动效曲线 | `MotionEasingToken` | `motion.easing.` | 3 | 千分比三次贝塞尔控制点 |
| z 层级 | `ZLayerToken` | `z.` | 7 | 相对层级整数 |
| 滚动条宽度 | `ScrollbarWidthToken` | `scrollbar.width.` | 3 | 逻辑点；`0` 隐藏滚动条 |
| 尺寸断点 | `BreakpointToken` | `breakpoint.` | 6 | 逻辑点；最小尺寸阈值 |
| 不透明度 | `OpacityToken` | `opacity.` | 4 | 百分比整数（0–100） |
| 绘制变换 | `TransformToken` | `transform.` | 10 | 平移 1/64 逻辑点、缩放千分比、旋转 1/64 度 |

值不含 `f32`：长度用逻辑点，行高用 1/64 定点倍数，字距用 1/64 em 定点值，曲线控制点用千分比整数，阴影几何用逻辑点并引用颜色 token。登记表的顺序是主题固定容量存储的下标，测试固定了每类别顺序与名称。

### 刻度

- 间距：`space.0`、`space.1`、`space.2`、`space.3`、`space.4`、`space.6`、`space.8`、`space.10`、`space.12`、`space.16`、`space.20`、`space.24`，对应 0、4、8、12、16、24、32、40、48、64、80、96 逻辑点。
- 圆角：`radius.none`、`radius.sm`、`radius.md`、`radius.lg`、`radius.xl`、`radius.2xl`、`radius.3xl`、`radius.4xl`、`radius.full`，对应 0、6、8、10、14、18、22、26 逻辑点与胶囊。
- 字号：`font.size.xs`、`font.size.sm`、`font.size.base`、`font.size.lg`、`font.size.xl`、`font.size.2xl`，对应 11、12、14、16、20、24 逻辑点。
- 字重：`font.weight.normal`、`font.weight.medium`、`font.weight.semibold`、`font.weight.bold`，对应 400、500、600、700。
- 行高：`font.line-height.tight`、`font.line-height.normal`、`font.line-height.relaxed`、`font.line-height.loose`，对应 1.25、1.5、1.75、2.0。
- 字距：`font.letter-spacing.tight`、`font.letter-spacing.normal`、`font.letter-spacing.wide`，对应 -2/64、0、2/64 em；消费方按最终字号换算成逻辑点。
- 边框宽度：`border-width.none`、`border-width.thin`、`border-width.thick`，对应 0、1、2 逻辑点。
- 阴影：`shadow.none`、`shadow.sm`、`shadow.md`、`shadow.lg`；颜色来源固定为 `color.shadow`。
- 动效：`motion.duration.instant`、`fast`、`normal`、`slow` 对应 0、100、200、300 毫秒；`motion.easing.standard`、`decelerate`、`accelerate` 是三条内建曲线。
- z 层级：`z.base`、`z.raised`、`z.sticky`、`z.overlay`、`z.modal`、`z.toast`、`z.tooltip` 对应 0、10、20、30、40、50、60。
- 滚动条宽度：`scrollbar.width.none`、`scrollbar.width.thin`、`scrollbar.width.default` 对应 0、4、8 逻辑点；`none` 只隐藏覆盖层，滚动仍可用。`scrollbar-none`、`scrollbar-thin`、`scrollbar-auto` 分别引用这三项。
- 尺寸断点：`breakpoint.sm`、`breakpoint.md`、`breakpoint.lg`、`breakpoint.xl`、`breakpoint.3xl`、`breakpoint.4xl` 对应 640、768、1024、1280、1600、2000 逻辑点；CSS 级联与 Tailwind 4.3.5 使用钉住的 `--breakpoint-*`（`sm`…`2xl`）与 `--container-*`（`@3xs`…`@7xl`）刻度并在下沉期展开为字面长度查询（自定义阈值可用任意变体或 `css!`）。
- 不透明度：`opacity.25`、`opacity.50`、`opacity.75`、`opacity.100` 对应 25、50、75、100 百分比；`opacity-25/50/75/100` 分别引用这四项。
- 绘制变换：`transform.translate-x.1/2`、`transform.translate-y.1/2`、`transform.scale.95/100/105`、`transform.rotate.90/180/270` 以定点分量存储对应的平移、缩放与旋转；class 的 `translate-*`、`scale-*`、`rotate-*` 分别引用这些 token。

### 颜色角色

| 角色 | 用途 | 高对比度来源 |
| --- | --- | --- |
| `color.background` | 页面与窗口底色 | 窗口 |
| `color.surface` | 卡片、表单与浮层的表面底色 | 窗口 |
| `color.foreground` | 默认正文 | 窗口文本 |
| `color.muted` | 次要区域与控件底色 | 按钮底色 |
| `color.muted-hover` | 次要控件的悬停底色 | 按钮底色 |
| `color.muted-pressed` | 次要控件的按下底色 | 按钮底色 |
| `color.muted-foreground` | 次要区域正文 | 次要文本 |
| `color.disabled-foreground` | 禁用状态正文 | 次要文本 |
| `color.border` | 默认边框 | 窗口边框 |
| `color.input` | 输入控件底色 | 窗口 |
| `color.primary` | 主强调色与主要操作底色 | 高亮 |
| `color.primary-hover` | 主强调色的悬停取值 | 高亮 |
| `color.primary-pressed` | 主强调色的按下取值 | 高亮 |
| `color.primary-foreground` | 主强调色上的正文 | 高亮文本 |
| `color.destructive` | 破坏性操作底色 | 高亮 |
| `color.destructive-hover` | 破坏性操作的悬停取值 | 高亮 |
| `color.destructive-foreground` | 破坏性底色上的正文 | 高亮文本 |
| `color.ring` | 焦点环 | 高亮 |
| `color.ring-border` | 焦点环外沿 | 高亮 |
| `color.overlay` | 模态遮罩 | 窗口文本，alpha 80 |
| `color.shadow` | 阴影颜色 | 窗口边框 |
| `color.success` | 成功状态 | 高亮 |
| `color.warning` | 警告状态 | 高亮 |
| `color.info` | 信息状态 | 高亮 |
| `color.card` | 卡片表面 | 窗口 |
| `color.card-foreground` | 卡片上的正文 | 窗口文本 |
| `color.popover` | 浮层表面 | 窗口 |
| `color.popover-foreground` | 浮层上的正文 | 窗口文本 |
| `color.secondary` | 次要操作底色 | 按钮底色 |
| `color.secondary-foreground` | 次要操作上的正文 | 窗口文本 |
| `color.accent` | 菜单项与选项的悬停、选中底色 | 高亮 |
| `color.accent-foreground` | 强调底色上的正文 | 高亮文本 |
| `color.chart-1` … `color.chart-5` | 图表系列色 | 高亮 |
| `color.sidebar` | 侧栏底色 | 窗口 |
| `color.sidebar-foreground` | 侧栏正文 | 窗口文本 |
| `color.sidebar-primary` | 侧栏主强调底色 | 高亮 |
| `color.sidebar-primary-foreground` | 侧栏主强调上的正文 | 高亮文本 |
| `color.sidebar-accent` | 侧栏悬停、选中底色 | 按钮底色 |
| `color.sidebar-accent-foreground` | 侧栏强调底色上的正文 | 窗口文本 |
| `color.sidebar-border` | 侧栏边框 | 窗口边框 |
| `color.sidebar-ring` | 侧栏焦点环 | 高亮 |
| `color.surface-foreground` | 表面上的次要正文 | 窗口文本 |
| `color.code` | 代码块底色 | 窗口 |
| `color.code-foreground` | 代码块正文 | 窗口文本 |
| `color.code-highlight` | 代码块高亮行底色 | 按钮底色 |
| `color.code-number` | 代码块行号 | 次要文本 |
| `color.selection` | 文本选区底色 | 高亮 |
| `color.selection-foreground` | 文本选区上的正文 | 高亮文本 |

系统高对比度没有独立的破坏性、成功、警告、信息与图表颜色，因此这些角色及其 hover 变体与 `primary`、`accent`、`selection`、`sidebar-primary` 共用高亮色，写在它们上面的正文取高亮文本；`overlay` 保留半透明合成。次要控件的悬停与按下底色与静止底色相同：`button_highlight` 与 `button_shadow` 是按钮的边缘色，在两套系统高对比度主题里前者与 `button_face` 互为反色，铺在 `window_text` 正文下面时对比度是 1.00 与 3.95。高对比度下的悬停与按下状态因此不由填充表达。

### shadcn 变量映射

shadcn 的 `:root` 给出 40 个颜色变量与 `--radius`，`.dark` 给出同名的 40 个颜色变量，`@theme inline` 给出 radius 档位、`3xl`/`4xl` 断点与三个字体变量。每个变量对应一个 token，或在这里显式记为不适用：

| shadcn 变量 | token |
| --- | --- |
| `--background`、`--foreground` | `color.background`、`color.foreground` |
| `--card`、`--card-foreground` | `color.card`、`color.card-foreground` |
| `--popover`、`--popover-foreground` | `color.popover`、`color.popover-foreground` |
| `--primary`、`--primary-foreground` | `color.primary`、`color.primary-foreground` |
| `--secondary`、`--secondary-foreground` | `color.secondary`、`color.secondary-foreground` |
| `--muted`、`--muted-foreground` | `color.muted`、`color.muted-foreground` |
| `--accent`、`--accent-foreground` | `color.accent`、`color.accent-foreground` |
| `--destructive`、`--destructive-foreground` | `color.destructive`、`color.destructive-foreground` |
| `--border`、`--input`、`--ring` | `color.border`、`color.input`、`color.ring` |
| `--chart-1` … `--chart-5` | `color.chart-1` … `color.chart-5` |
| `--sidebar`、`--sidebar-foreground`、`--sidebar-primary`、`--sidebar-primary-foreground`、`--sidebar-accent`、`--sidebar-accent-foreground`、`--sidebar-border`、`--sidebar-ring` | 同名的 `color.sidebar*` |
| `--surface`、`--surface-foreground` | `color.surface`、`color.surface-foreground` |
| `--code`、`--code-foreground`、`--code-highlight`、`--code-number` | `color.code`、`color.code-foreground`、`color.code-highlight`、`color.code-number` |
| `--selection`、`--selection-foreground` | `color.selection`、`color.selection-foreground` |
| `--radius` | `radius.lg` |
| `--radius-sm`、`--radius-md`、`--radius-lg`、`--radius-xl`、`--radius-2xl`、`--radius-3xl`、`--radius-4xl` | `radius.sm`、`radius.md`、`radius.lg`、`radius.xl`、`radius.2xl`、`radius.3xl`、`radius.4xl` |
| `--breakpoint-3xl`、`--breakpoint-4xl` | `breakpoint.3xl`、`breakpoint.4xl` |
| `--font-sans`、`--font-heading`、`--font-mono` | 不适用 |

- **取值**：浅色主题的颜色是 `:root` 的 oklch 源值，深色主题的颜色是 `.dark` 的 oklch 源值，都经 [`Oklch::to_rgba`](#oklch-转换) 转换成 RGBA 字节。`var(--x)` 引用取目标角色的源值；`--chart-1`…`--chart-5` 引用 Tailwind 蓝色档位，按那五个档位的 oklch 源值转换。
- **圆角**：`--radius: 0.625rem` 按 1rem = 16 逻辑点换算是 10 逻辑点；未通过 `Theme::set` 单独覆写时，`--radius-lg` 直接跟随 `var(--radius)`，其余六档（`sm`/`md`/`xl`/`2xl`/`3xl`/`4xl`）统一按 `calc(var(--radius) * {0.6, 0.8, 1.4, 1.8, 2.2, 2.6})` 派生（默认基线仍解析为精确的 6/8/10/14/18/22/26 逻辑点），使 Rust `Theme::with_radius` 与作者 CSS `:root { --radius: ... }` 均可单旋钮联动全部 7 档圆角；控件专用 `--radius-control` 默认跟随 `var(--radius-lg)`（对应 Tailwind `rounded-control`），可独立设为胶囊（`RadiusValue::Full`）而不影响卡片表面 `rounded-xl`。全部 145 个内置主题变量槽位（默认主题按需无条件发射 125 个核心颜色/间距/圆角/焦点环/动效条目，另有 20 个排版/阴影槽位在显式覆写或自定义时发射）经 `Theme::to_cascade_theme_vars` 直接以类型化 `CssValue` 预归约条目写入，运行期零 CSS 字符串复解析，并在 `Theme::set_custom_var` 或 `:root` 覆写上游旋钮时自动重算派生变量。
- **间距密度与焦点环**：`SpacingUnit` 以 1/64 定点步进表示 `--spacing`（`rem` 或 `px`，保持 `Copy + Eq + Hash`、零 `f32`），驱动全部 Tailwind v4 `calc(var(--spacing) * N)` 工具类（`rem` 档位随系统 `text_scale` 等比缩放，`px` 档位保持固定逻辑像素）；`--focus-ring-width`（默认 `3px`）经 `--ring-width-focus` 驱动组件 `ring-focus` 焦点/非法环宽度，同时保持标准 Tailwind `ring-3 == 3px` 纯净语义。
- **字体**：`--font-sans`、`--font-heading`、`--font-mono` 在参考应用里由字体加载器给出家族名（Geist 与 Geist Mono），不是主题取值。ZenUI 的字体由 `TextAssets` 按家族名登记字体字节，token 登记里没有字体家族类别，因此这三个变量记为不适用。
- **专有角色**：`primary-hover`、`primary-pressed`、`destructive-hover`、`disabled-foreground`、`ring-border`、`muted-hover`、`muted-pressed` 没有 shadcn 变量，按规则派生：hover 是主色与背景按 80% 合成，pressed 是 70%；`disabled-foreground` 与 `ring-border` 是各自来源与背景按 50% 合成；`muted-hover` 与 `muted-pressed` 在浅色下是 oklch(0.94 0 0) 与 oklch(0.90 0 0)，在深色下是 `accent` 与 oklch(0.42 0 0)。`overlay`、`shadow`、`success`、`warning`、`info` 保持原有取值。

### 对比度

主题承诺 15 组正文角色与所在表面在浅色、深色与高对比度下达到 WCAG AA（4.5:1）：每个 `*-foreground` 角色与它的表面，加上 `foreground` on `background`、`muted-foreground` on `background` 与 `foreground` on `muted-hover`/`muted-pressed`。

shadcn 自身的取值有三组低于 AA，读数固定在测试里：

| 组合 | 浅色 | 深色 |
| --- | --- | --- |
| `muted-foreground` on `muted` | 4.35 | 5.86 |
| `destructive-foreground` on `destructive` | 4.47 | 1.66 |
| `code-number` on `code` | 4.40 | 7.26 |

这三组取值按参考保留，没有调整。nova 皮肤在 kbd、头像回退等少数配方里把 `muted-foreground` 写在 `muted` 上（浅色 4.35）；另外两组没有配方使用。

## 主题

`Theme` 把每个 `TokenId` 映射到 `TokenValue`：

- `Theme::light()` 使用登记的基础值，颜色是 shadcn `:root` 的取值（与 `Theme::nova()` 完全一致）。
- `Theme::dark()` 复用非颜色 token，替换全部颜色。
- `Theme::high_contrast(HighContrastColors)` 用宿主采样的系统颜色替换全部颜色。
- `Theme::empty()` 返回没有任何值的自定义主题。
- `Theme::nova()`、`Theme::vega()`、`Theme::maia()`、`Theme::lyra()`、`Theme::mira()` 与 `Theme::with_style_preset(StylePreset)` 提供五套纯数据风格预设（仅调整 `--radius`、`--radius-control`、`--spacing` 与 `--focus-ring-width` 全局变量，零额外样式表），可与亮色、深色、高对比度或自定义色板正交组合并在运行期实时切换。若应用还需要覆盖约 7–10% 的组件级结构尺寸/圆角/密度差异或完全拥有皮肤源码，可通过宿主机单源注册表 CLI `zenui add <comp> --style <nova|vega|maia|lyra|mira|custom.css>` 在构建前展开唯一 1 套离线风格表（详见 [ADR-0105](../adr/0105-vertical-component-isolation-and-single-source-shadcn-registry.md)），绝不向运行期二进制捆绑多套皮肤。

前三种主题覆盖全部 134 个 token；`empty` 需要应用逐项填入。`get` 与类型化访问器在缺失时返回 `MissingToken`，不会回退默认值；`set` 校验值形状，类别不匹配返回 `TokenValueMismatch` 且不改写主题。单旋钮与开放变量覆写入口包括 `set_radius`/`with_radius`、`set_control_radius`/`with_control_radius`、`set_focus_ring_width`/`with_focus_ring_width`、`set_spacing_unit`/`with_spacing_unit` 与 `set_custom_var`/`remove_custom_var`（`set_custom_var` 校验合法 `--*` 自定义属性名与长度上限，非法输入返回 `InvalidThemeVarError` 且不写入全局驻留池）。应用覆盖从内建主题出发改写个别 token 或全局变量，`mode` 保持不变；从 `empty` 开始填满则得到 `ThemeMode::Custom`。

```rust,ignore
let mut theme = Theme::light();
theme.set(
    TokenId::Color(ColorToken::Primary),
    TokenValue::Color([37, 99, 235, 255]),
)?;
let accent = theme.color(ColorToken::Primary)?;
```

高对比度是宿主偏好，不是本 crate 的状态。宿主按 `HighContrastColors` 的九个字段采样系统窗口、文本、按钮底色、按钮悬停底纹、按钮按下底纹、次要文本、高亮、高亮文本与窗口边框颜色，再交给 `Theme::high_contrast`；`zenui-style` 不包含平台类型或 OS 调用。`HighContrastColors` 只有这一个定义，渲染层 re-export 它，宿主不必维护第二份形状。

### oklch 转换

`zenui_style::theme::Oklch` 把 shadcn 主题里的 oklch 颜色转换成 sRGB 的 RGBA 字节。转换按 CSS Color 4 的 OKLab → 线性 sRGB 矩阵进行；超出 sRGB 色域时保持亮度与色相，把色度二分 16 次收敛到色域内；通道裁剪到 `[0, 1]`，按 sRGB 传递函数编码，乘以 255 后四舍五入，alpha 同样取整。转换是纯函数，不读环境、主题或平台状态，同样的输入得到同样的字节。

固定读数：`oklch(0.922 0 0)` 是 `[229, 229, 229, 255]`，`oklch(0.577 0.245 27.325)` 是 `[228, 0, 22, 255]`（超出 sRGB 色域），`oklch(0.623 0.214 259.815)` 是 `[50, 128, 255, 255]`，`oklch(1 0 0 / 10%)` 是 `[255, 255, 255, 26]`。

## 主题到绘制调色板

`RenderPalette` 是主题的派生视图，不是并列的取值来源。`RenderPalette::from_theme` 逐字段读取颜色 token：

| 调色板字段 | 颜色 token |
| --- | --- |
| `background` | `color.background` |
| `surface` | `color.surface` |
| `control`、`control_hover`、`control_pressed` | `color.muted`、`color.muted-hover`、`color.muted-pressed` |
| `text` | `color.foreground` |
| `text_muted` | `color.muted-foreground` |
| `text_inverse` | `color.primary-foreground` |
| `text_disabled` | `color.disabled-foreground` |
| `border` | `color.border` |
| `accent`、`accent_hover`、`accent_pressed` | `color.primary`、`color.primary-hover`、`color.primary-pressed` |
| `danger`、`danger_hover` | `color.destructive`、`color.destructive-hover` |
| `ring`、`ring_border` | `color.ring`、`color.ring-border` |
| `selection` | `color.primary` 的 RGB，alpha 80；内建主题下与 `color.selection` 取值相同 |
| `caret` | `color.foreground` |
| `scrollbar_track` | light 与自定义主题用 `color.foreground` 的 RGB、alpha 28；dark 用 alpha 32；高对比度用不透明的 `color.muted` |
| `scrollbar_thumb` | light、dark 与自定义主题用 `color.muted-foreground` 的 RGB、alpha 190；高对比度用不透明的 `color.border` |

调色板逐字段来自上表的 token；没有独立 token 的 selection、caret 与滚动条只由上表的 RGB 与 alpha 派生。主题缺少任一被映射的颜色 token 时，场景构建返回 `MissingThemeToken`，不回退默认值。

调色板在场景构建时从 `SceneEnv` 的主题派生一次，存入 `Scene`：`Scene::palette()` 是绘制记录缓存、GPU 编码与清屏色共用的唯一来源。`PaintCache::prepare` 与 `GpuRenderer` 不再接受独立调色板参数；主题变化经场景进入绘制，调色板变化仍会触发整客户区回退。`RenderPalette` 没有内建构造器或 `Default`：`from_theme` 是唯一入口，调色板始终从主题派生，不落回内建调色板。

## class 工具到主题变量

全部 `class`、`recipe!`、`css!` 与 `style` 声明统一经 Tailwind 4.3.5 + CSS 级联引擎下沉；主题通过 `Theme::to_cascade_theme_vars` 注入 `--color-*`、圆角、字号、字重、行高、字距、间距、阴影与动效 CSS 变量，由场景按 `SceneEnv` 的主题求值。

| class 族 | token | 解析结果 |
| --- | --- | --- |
| `bg-surface` | `color.surface` | 底色 |
| `bg-control`、`bg-control-hover`、`bg-control-pressed` | `color.muted`、`color.muted-hover`、`color.muted-pressed` | 次要控件底色 |
| `bg-accent`、`bg-accent-hover`、`bg-accent-pressed` | `color.primary`、`color.primary-hover`、`color.primary-pressed` | 主强调色 |
| `bg-danger`、`bg-danger-hover` | `color.destructive`、`color.destructive-hover` | 破坏性底色 |
| `text-default`、`text-muted`、`text-inverse`、`text-disabled` | `color.foreground`、`color.muted-foreground`、`color.primary-foreground`、`color.disabled-foreground` | 文本色 |
| `border-default`、`border-accent` | `color.border`、`color.primary` | 边框色 |
| `border`、`border-0`、`border-2`、`border-t`、`border-t-2` 等 | `border-width.thin`、`border-width.none`、`border-width.thick` | 四边或单边宽度 |
| `outline`、`outline-0`、`outline-2`、`ring`、`ring-0`、`ring-2` | `border-width.*` | 外轮廓/焦点环宽度；`ring` 同时设置环色 |
| `outline-default`、`outline-accent`、`outline-ring`、`outline-ring-border`、`ring-border` | `color.border`、`color.primary`、`color.ring`、`color.ring-border` | 外轮廓颜色；未声明时绘制回落到调色板 `ring` |
| `outline-offset-*`、`ring-offset-*` | `space.*` | 外轮廓与边框盒之间的间隙 |
| `rounded-none/sm/md/lg/xl/2xl/3xl/4xl/full` | `radius.*` | 圆角；`full` 取较短边的一半 |
| `text-xs/sm/base/lg/xl/2xl` | `font.size.*` | 字号 |
| `font-normal/medium/semibold/bold` | `font.weight.*` | 字重 |
| `leading-tight/normal/relaxed/loose` | `font.line-height.*` | 行高倍数 |
| `tracking-tight/normal/wide` | `font.letter-spacing.*` | 字距；相对字号的 1/64 em 定点值 |
| `opacity-25/50/75/100` | `opacity.*` | 元素及其层叠上下文子树的组级不透明度；主题可覆盖百分比 |
| `translate-x-1/2`、`translate-y-1/2`、`scale-95/100/105`、`rotate-90/180/270` | `transform.*` | 2D 绘制变换；平移、缩放与旋转按定点 token 解析，不触发重排，并同步作用于绘制、命中与几何查询 |
| `p-*`、`px-*`、`py-*`、`pt-*`、`pr-*`、`pb-*`、`pl-*`、`gap-*`、`gap-x-*`、`gap-y-*`、`w-*`、`h-*`、`min-w-*`、`min-h-*`、`max-w-*`、`max-h-*` | `space.*` | 内边距、间距、元素尺寸与尺寸约束；步长取全部间距 token |
| `grid-cols-fixed-*`、`grid-rows-fixed-*`、`auto-cols-*`、`auto-rows-*` | `space.*` | 固定网格轨道宽度/高度；`auto`、`min`、`max`、`fr` 与数字模板是字面值，不是 token |
| `inset-*`、`inset-x-*`、`inset-y-*`、`top-*`、`right-*`、`bottom-*`、`left-*` | `space.*` | inset 边距；步长取全部间距 token |
| `z-base`、`z-raised`、`z-sticky`、`z-overlay`、`z-modal`、`z-toast`、`z-tooltip` | `z.*` | 同级绘制顺序；主题可覆盖取值（包括负值），只影响绘制与命中 |
| `shadow-none`、`shadow-sm`、`shadow-md`、`shadow-lg` | `shadow.*` | 绘制阴影；颜色来源是 `color.shadow` |
| `transition-none`、`transition-fast`、`transition`、`transition-slow` | `motion.duration.instant/fast/normal/slow` + `motion.easing.standard` | paint 过渡时长与曲线；零时长表示直接使用最终值 |
| `stroke`、`stroke-0`、`stroke-2` | `border-width.*` | 图标描边宽度；单位是图标 24 单位设计坐标，随字形缩放 |

`static`、`relative`、`absolute`、`flex-*`、`shrink-0`、`grid`、`grid-cols-*`、`grid-rows-*`、`col-span-*`、`row-span-*`、`grid-flow-*`、`items-center`、`justify-between`、`justify-center`、`self-*`、`w-full`、`h-full`、`aspect-square`、`aspect-video`、`text-start/center/end/left/right`、`rtl:-scale-x-100`、`border-solid`、`border-none` 与 `animate-none`/`animate-spin`/`animate-ping`/`animate-pulse`/`animate-bounce`、`truncate`、`line-clamp-*`、`text-ellipsis`、`text-clip`、`underline`、`line-through`、`no-underline`、`whitespace-*`、`break-*` 均由 Tailwind 4.3.5 与 CSS 级联引擎直接解析；排版整形与几何规则见[文本排版参考](../reference/文本排版参考.md)。

外轮廓绘制在边框盒之外：环带内沿距边框盒 `outline-offset`，带宽 `outline-width`，圆角跟随元素圆角加间隙与半个带宽外扩。它不参与布局、命中测试或辅助功能边界，只受目标表面边界裁剪；`outline`/`ring` 系列可以出现在 `focus-visible:` 等状态变体里。`ring`、`ring-2` 一次给出宽度与 `color.ring`，是 `focus-visible:ring` 的焦点环写法；`ring-0` 只清宽度。高对比度下 `color.ring` 与 `color.ring-border` 都映射到宿主高亮色，`dark` 主题使用深色取值。边框宽度、样式与颜色均可逐边声明。布局词表、包含块与尺寸约束的当前行为见[布局参考](../reference/布局参考.md)；`z-*` 的同级排序、负值与 overlay 层行为见[渲染场景](../guide/渲染场景.md#层叠与-overlay-层)。`text-start`/`text-end`、`rtl:-scale-x-100` 的环境方向规则见[方向与 RTL](../reference/方向与RTL.md)。

解析规则：

- 属性与 token 类别必须匹配；把间距 token 写进背景色声明是场景错误，不做单位猜测。
- 颜色 token 解析成 `Color::Literal` 字节，几何与排版 token 解析成逻辑点、字重或倍数；`ResolvedStyle` 因此已经包含主题取值。`shadow.*` 解析成偏移、模糊、扩散与 `color.shadow` 的具体字节；`transition-*` 把时长与曲线 token 解析成毫秒与 `CubicBezier`。
- 主题缺少被引用的 token 时场景返回 `MissingStyleToken`，不回退默认值。调色板派生先于样式解析：缺少调色板颜色 token 的主题会先得到 `MissingThemeToken`。
- inline `style:*` 的颜色用 `Color::Token(ColorToken)` 引用同一套颜色 token，场景构建时解析成 `Color::Literal`；class 颜色与 inline token 走同一条主题解析，缺失值同样返回 `MissingStyleToken`。
- inline `Color::TokenAlpha(token, percent)` 先按主题解析成 RGBA，再把 alpha 通道乘以百分比并四舍五入；主题自带的 alpha 也参与缩放（深色主题的 `sidebar-border` 是 26，缩放 50% 后是 13）。

## 主题的来源

`SceneEnv` 携带 class token 与绘制调色板共同使用的 `Theme`；`SceneEnv::default()` 是浅色主题。宿主在每帧选择主题并放进环境：Windows 宿主按应用外观与系统高对比度采样调用 light、dark 或 high-contrast 主题，场景再从中派生调色板。高对比度覆盖只构造一份新的主题值，不修改应用外观或任何应用状态；应用重新选择 light/dark 时仍是内建主题。主题不驱动 `dark:` 条件；该条件仍读取快照的 `Appearance`，所以宿主切换外观时需要同时切换两者。

内建主题之外，应用可以从 `Theme::light()`/`dark()` 出发覆盖个别 token；覆盖后的主题只改变被改写的取值。`Theme::empty()` 或不完整的自定义主题在场景构建时报告缺失 token：class 或 inline `Color::Token` 引用缺失值返回 `MissingStyleToken`，绘制调色板缺失颜色 token 返回 `MissingThemeToken`。

## 组件消费与覆盖

组件层不保存颜色常量，全部样式经 Tailwind 4.3.5 + CSS 级联引擎通过 `Theme::to_cascade_theme_vars` 注入实时 `--color-*` 变量求值；需要按动态变体选择颜色的少量 inline 声明通过 `style:background` 传入 `Color::Token(...)` 走同一主题解析路径。高对比度与自定义主题因此自动生效。

| 组件族 | 主要 token 类别 | 说明 |
| --- | --- | --- |
| 动作组件（`zenui::shadcn::{Button, Toggle, ToggleGroup}` / `Link`） | 颜色、间距、圆角、字号、字重、焦点环 | `shadcn::{Button, Toggle, ToggleGroup}` 以 `recipe!` 编译的 `style-nova` 配方表读取语义色与 `ring` 变量（无样式 `zenui::ui::{Button, Toggle, ToggleGroup}` 不附带视觉样式）；`Link` 的默认/已访问/禁用色分别读取 foreground/primary/muted/disabled 角色 |
| 选择控件与列表（`Checkbox`/`Switch`/`RadioGroup`/`Listbox`/`Select`） | 颜色、间距、圆角、焦点环、z 层级 | 选中/部分选中只切换语义色变量，不写死指示器颜色 |
| 文本字段族 | 颜色、间距、圆角、字号、边框宽度 | 标签、描述与错误文本读取 foreground/muted/destructive；无效边框使用 destructive token |
| 导航与折叠（`Tabs`/`Accordion`/`Collapsible`/`SegmentedControl`/`Toolbar`/`Pagination`） | 颜色、间距、字号、动效 | 选中态与焦点环来自颜色 token；展开/切换声明 CSS 过渡 |
| 浮层与面板（`Popover`/`Popconfirm`/`ToastHost`/`Dialog`/`Sheet`/`Drawer`/`Menu`） | 颜色、间距、圆角、阴影、z 层级、动效 | 表面、边框与阴影全部来自主题变量；模态遮罩使用 `color.overlay`；进入/退出走同一 `MotionEngine` |
| 反馈、媒体与结构展示（`zenui::shadcn::{Separator, Avatar, Progress, Card, Badge, Alert, Kbd, Label, Skeleton, Spinner, Empty, Item, Marker, AspectRatio, ButtonGroup}` 与 `zenui::ui::{Meter, Image}`） | 颜色、间距、圆角、字号、边框、尺寸 | `zenui::shadcn` 部件通过 `recipe!` 读取 `card`/`muted`/`primary`/`secondary`/`destructive`/`border`/`input` 等语义变量（无样式 `zenui::ui::{Separator, Avatar, Progress}` 零视觉样式）；`Meter` 按值/阈值选择语义 token；循环动画声明 Tailwind `animate-*` |
| 表格、树与滑块 | 颜色、间距、圆角、字号、z 层级、动效 | 行状态（选中/禁用/斑马纹）来自 token；滑块轨道与 thumb 只使用控件/强调色 token |

Windows 高对比度同时映射为 `prefers-contrast: more` 与 `forced-colors: active`（携带实时 `GetSysColor` 系统调色板）；通用颜色由引擎统一重映射（含 `border border-transparent` 自动转为不透明系统边框），仅依靠无边框表面或阴影区分边界的纯展示部件（如 `Card`、`Kbd`、`Skeleton`、`Avatar`、`AvatarBadge`、`AvatarGroupCount`、`EmptyMediaVariant::Icon` 与 `ProgressTrack`）通过 `forced-colors:border forced-colors:border-border` 显式保留系统边框轮廓，1px 细线（`Separator`、`ButtonGroupSeparator`、`MarkerVariant::Separator`）通过 `forced-colors:bg-[ButtonBorder]` 保持可见，`ProgressIndicator` 通过 `forced-colors:bg-[Highlight]` 保证填充条对比度。

## 迁移边界

- `RenderPalette` 只由 `from_theme` 构造；没有内建 light/dark/高对比度构造，也没有 `Default`。`Scene::palette()` 是绘制路径唯一读取的那份，类型不提供任何独立于主题的取值来源。
- inline 颜色用 `Color::Token(ColorToken)` 引用主题 token，场景构建时解析成 `Color::Literal`；`ColorRole` 及其调色板分派已移除，原先的 `TextDefault`、`TextMuted`、`Accent` 等分别迁移到 `color.foreground`、`color.muted-foreground`、`color.primary` 等 token。
- 显式 `Color::Literal` 不经过主题或调色板，也不会被高对比度重映射。
- `dark:` 条件仍由应用 `Appearance` 驱动，`ThemeMode` 不参与条件解析。
- **CSS 级联 / Tailwind 4.3.5 主题桥接边界**：全部静态与动态 `class`、`recipe!`、`style:*`、原始 `style="..."` 与 `css!` 统一经唯一 CSS 级联引擎求值（旧 `ClassList`/`parse_class_literal` 已随 S10 退役）。全部 52 个 ZenUI 语义颜色令牌（`ZENUI_COLOR_TOKENS`，`--color-*`）始终只从运行期 `Theme`（或作者 CSS 覆写/`var(..., fallback)`）解析、不烘焙进编译样式表默认值，不完整自定义主题引用缺失语义色返回 `MissingStyleToken`（类型化 inline `Color::Token` 在缺失语义色时同样省略浅色回退并报错，仅完整主题或无主题直调保留 `light-dark(...)` 回退）。自定义或显式覆写的圆角、字号、字重、行高、字距、步进间距 `space.1`、标准过渡时长与缓动以及阴影（`--shadow-sm/md/lg`）同样投影进级联 `ThemeVars`。

旧的 `ColorRole` 与颜色 token 的对应关系：`Surface` → `color.surface`；`Control`、`ControlHover`、`ControlPressed` → `color.muted`、`color.muted-hover`、`color.muted-pressed`；`Accent`、`AccentHover`、`AccentPressed` → `color.primary`、`color.primary-hover`、`color.primary-pressed`；`Danger`、`DangerHover` → `color.destructive`、`color.destructive-hover`；`TextDefault`、`TextMuted`、`TextInverse`、`TextDisabled` → `color.foreground`、`color.muted-foreground`、`color.primary-foreground`、`color.disabled-foreground`；`BorderDefault`、`BorderAccent` → `color.border`、`color.primary`。

## 验证

单元测试固定了以下事实：每个 token 恰有一条登记并完成名称往返；登记名称唯一且按类别分组；未知、空与大小写不符的名称返回错误；各数值刻度单调递增，字距刻度关于 `normal` 对称；内建主题为每个 token 提供同类别值；缺失 token 与类别不匹配是显式错误；高对比度按上表映射系统颜色；内建 light/dark 主题派生的调色板与自定义主题按文档化的 alpha 派生 selection、caret 与滚动条；空主题缺少调色板颜色 token 是显式错误；CSS 级联路径消费不完整自定义主题缺失语义色（`bg-success`、`bg-success/50`、`var(--color-success)`、类型化 inline `Color::Token` 与继承的 `var(--shadow-*)`）返回 `MissingStyleToken`。

主题测试另外固定：oklch 转换的读数（白、黑、无彩色、四个调色板读数、alpha 取整与超色域收敛）；shadcn 的 40 个颜色源值在浅色与深色主题下逐个转换成登记值；专有角色按派生规则复算；没有 shadcn 变量的角色保持原值；15 组正文角色与表面在浅色、深色与高对比度样本下达到 AA，三组低于 AA 的读数保持不变。

场景与像素测试固定了主题的消费行为：同一快照在浅色与深色主题下得到不同的颜色但相同几何；自定义主题覆盖间距/圆角等变量会改变布局；调色板完整但不含引用语义色 token 的主题返回 `MissingStyleToken`；inline `Color::Token` 与 `Color::TokenAlpha` 走同一主题解析并在缺失时返回 `MissingStyleToken`；空主题缺少调色板颜色 token 返回 `MissingThemeToken`；高对比度主题同时映射 `prefers-contrast: more` 与 `forced-colors: active` 且不修改环境主题。外轮廓与焦点环走同一条级联路径，像素测试覆盖带宽、间隙、圆角与窗口 scale 以及 light/dark/高对比度取值；`focus-visible:ring` 只在键盘模态绘制，场景测试固定矩形、命中与 UIA 边界不变。

组件样式表的颜色、间距、圆角、阴影与动效声明都来自主题变量，组件代码不包含硬编码 RGBA 字面值；`cargo test -p zenui-ui --locked` 与各组件入口测试固定变体到主题变量的映射，可见交互 gallery 可通过 `--dark` 与实机窗口验证浅色/深色主题切换。

```sh,ignore
cargo test -p zenui-style --locked
cargo test -p zenui-gallery --locked
```

## 相关文档

- [样式与输入](../guide/样式与输入.md)：当前 class、条件与 typed inline style 的实际行为。
- [类型化词汇登记](词汇登记.md)：intrinsic、Role、属性键与事件键的登记；token 是独立的样式词表。
- [架构总览](../../ARCHITECTURE.md)：分层、依赖图与模块地图。
- [ADR-0045](../adr/0045-design-tokens-and-theming.md)：设计 token、样式词表与主题的最初决策；条件面与组件内置 class 组合已被取代。
- [ADR-0067](../adr/0067-bounded-relation-conditions-and-skin-as-data.md)：有界关系条件与皮肤即数据。
- [ADR-0069](../adr/0069-condition-stacking.md)：条件叠加表示与叠加 rank。
- [ADR-0070](../adr/0070-shadcn-theme-roles-and-oklch.md)：shadcn 语义颜色角色、oklch 转换与对比度契约。
