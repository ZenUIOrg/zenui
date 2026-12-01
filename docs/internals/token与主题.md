# 设计 token 与主题

`zenui-style` 的 `token` 模块登记设计 token，`theme` 模块定义平台中立的 `Theme` 契约。class 词表把间距、圆角、字号、字重、行高、边框宽度与颜色声明发射为 token 引用；场景构建时按 `SceneEnv` 携带的 `Theme` 解析成具体值。渲染调色板与 intrinsic 内建视觉仍使用 `RenderPalette`，尚未迁移到主题；迁移顺序见 [ADR-0045](../adr/0045-design-tokens-and-theming.md)。

## Token 登记

每个 token 是封闭类别枚举里的一个值，并在 `token::TOKENS` 中恰有一条登记：canonical 名称、类别与一个基础值。`TokenId::from_name` 是跨类别入口，类别枚举的 `from_name` 只接受本类别名称；名称区分大小写，未知名称返回 `UnknownToken`，不回退到默认 token 或默认值。

| 类别 | 枚举 | 名称前缀 | 数量 | 值表示 |
| --- | --- | --- | --- | --- |
| 颜色 | `ColorToken` | `color.` | 24 | RGBA 字节 |
| 间距 | `SpacingToken` | `space.` | 12 | 逻辑点，步长 × 4 |
| 圆角 | `RadiusToken` | `radius.` | 6 | 固定逻辑点或胶囊 |
| 字号 | `FontSizeToken` | `font.size.` | 6 | 逻辑点 |
| 字重 | `FontWeightToken` | `font.weight.` | 4 | 整数 |
| 行高 | `LineHeightToken` | `font.line-height.` | 4 | 1/64 定点倍数 |
| 边框宽度 | `BorderWidthToken` | `border-width.` | 3 | 逻辑点 |
| 阴影 | `ShadowToken` | `shadow.` | 4 | 偏移、模糊、扩散与颜色来源 |
| 动效时长 | `MotionDurationToken` | `motion.duration.` | 4 | 毫秒 |
| 动效曲线 | `MotionEasingToken` | `motion.easing.` | 3 | 千分比三次贝塞尔控制点 |
| z 层级 | `ZLayerToken` | `z.` | 7 | 相对层级整数 |

值不含 `f32`：长度用逻辑点，行高用 1/64 定点倍数，曲线控制点用千分比整数，阴影几何用逻辑点并引用颜色 token。登记表的顺序是主题固定容量存储的下标，测试固定了每类别顺序与名称。

### 刻度

- 间距：`space.0`、`space.1`、`space.2`、`space.3`、`space.4`、`space.6`、`space.8`、`space.10`、`space.12`、`space.16`、`space.20`、`space.24`，对应 0、4、8、12、16、24、32、40、48、64、80、96 逻辑点。
- 圆角：`radius.none`、`radius.sm`、`radius.md`、`radius.lg`、`radius.xl`、`radius.full`，对应 0、4、6、10、14 逻辑点与胶囊。
- 字号：`font.size.xs`、`font.size.sm`、`font.size.base`、`font.size.lg`、`font.size.xl`、`font.size.2xl`，对应 11、12、14、16、20、24 逻辑点。
- 字重：`font.weight.normal`、`font.weight.medium`、`font.weight.semibold`、`font.weight.bold`，对应 400、500、600、700。
- 行高：`font.line-height.tight`、`font.line-height.normal`、`font.line-height.relaxed`、`font.line-height.loose`，对应 1.25、1.5、1.75、2.0。
- 边框宽度：`border-width.none`、`border-width.thin`、`border-width.thick`，对应 0、1、2 逻辑点。
- 阴影：`shadow.none`、`shadow.sm`、`shadow.md`、`shadow.lg`；颜色来源固定为 `color.shadow`。
- 动效：`motion.duration.instant`、`fast`、`normal`、`slow` 对应 0、100、200、300 毫秒；`motion.easing.standard`、`decelerate`、`accelerate` 是三条内建曲线。
- z 层级：`z.base`、`z.raised`、`z.sticky`、`z.overlay`、`z.modal`、`z.toast`、`z.tooltip` 对应 0、10、20、30、40、50、60。

### 颜色角色

| 角色 | 用途 | 高对比度来源 |
| --- | --- | --- |
| `color.background` | 页面与窗口底色 | 窗口 |
| `color.surface` | 卡片、表单与浮层的表面底色 | 窗口 |
| `color.foreground` | 默认正文 | 窗口文本 |
| `color.muted` | 次要区域与控件底色 | 按钮底色 |
| `color.muted-hover` | 次要控件的悬停底色 | 按钮悬停底纹 |
| `color.muted-pressed` | 次要控件的按下底色 | 按钮按下底纹 |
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

系统高对比度没有独立的破坏性、成功、警告与信息颜色，因此这些角色及其 hover 变体与 `primary` 共用高亮色；`overlay` 保留半透明合成。

## 主题

`Theme` 把每个 `TokenId` 映射到 `TokenValue`：

- `Theme::light()` 使用登记的基础值，颜色是浅色外观。
- `Theme::dark()` 复用非颜色 token，替换全部颜色。
- `Theme::high_contrast(HighContrastColors)` 用宿主采样的系统颜色替换全部颜色。
- `Theme::empty()` 返回没有任何值的自定义主题。

前三种主题覆盖全部 77 个 token；`empty` 需要应用逐项填入。`get` 与类型化访问器在缺失时返回 `MissingToken`，不会回退默认值；`set` 校验值形状，类别不匹配返回 `TokenValueMismatch` 且不改写主题。应用覆盖从内建主题出发改写个别 token，`mode` 保持不变；从 `empty` 开始填满则得到 `ThemeMode::Custom`。

```rust,ignore
let mut theme = Theme::light();
theme.set(
    TokenId::Color(ColorToken::Primary),
    TokenValue::Color([37, 99, 235, 255]),
)?;
let accent = theme.color(ColorToken::Primary)?;
```

高对比度是宿主偏好，不是本 crate 的状态。宿主按 `HighContrastColors` 的九个字段采样系统窗口、文本、按钮底色、按钮悬停底纹、按钮按下底纹、次要文本、高亮、高亮文本与窗口边框颜色，再交给 `Theme::high_contrast`；`zenui-style` 不包含平台类型或 OS 调用。

## class 词表到 token

class 词表是封闭的 token 名表，不是数值表：每条声明携带 `StyleValue::Token(TokenId)`，由场景按属性类别解析。

| class 族 | token | 解析结果 |
| --- | --- | --- |
| `bg-surface` | `color.surface` | 底色 |
| `bg-control`、`bg-control-hover`、`bg-control-pressed` | `color.muted`、`color.muted-hover`、`color.muted-pressed` | 次要控件底色 |
| `bg-accent`、`bg-accent-hover`、`bg-accent-pressed` | `color.primary`、`color.primary-hover`、`color.primary-pressed` | 主强调色 |
| `bg-danger`、`bg-danger-hover` | `color.destructive`、`color.destructive-hover` | 破坏性底色 |
| `text-default`、`text-muted`、`text-inverse`、`text-disabled` | `color.foreground`、`color.muted-foreground`、`color.primary-foreground`、`color.disabled-foreground` | 文本色 |
| `border-default`、`border-accent` | `color.border`、`color.primary` | 边框色 |
| `border`、`border-0`、`border-2`、`border-t`、`border-t-2` 等 | `border-width.thin`、`border-width.none`、`border-width.thick` | 四边或单边宽度 |
| `rounded-none/sm/md/lg/xl/full` | `radius.*` | 圆角；`full` 取较短边的一半 |
| `text-xs/sm/base/lg/xl/2xl` | `font.size.*` | 字号 |
| `font-normal/medium/semibold/bold` | `font.weight.*` | 字重 |
| `leading-tight/normal/relaxed/loose` | `font.line-height.*` | 行高倍数 |
| `p-*`、`px-*`、`py-*`、`pt-*`、`pr-*`、`pb-*`、`pl-*`、`gap-*`、`min-w-*`、`min-h-*`、`max-w-*`、`max-h-*` | `space.*` | 内边距、间距与尺寸约束；步长取全部间距 token |

`border-solid`、`border-none`、`self-*` 与 `text-left/center/right` 使用字面枚举值，不是 token。`opacity-*` 保留百分比字面量：token 登记没有不透明度类别。边框宽度可以逐边设置，边框颜色仍是一条声明、四条边共用；渲染器只绘制实线。

解析规则：

- 属性与 token 类别必须匹配；把间距 token 写进背景色声明是场景错误，不做单位猜测。
- 颜色 token 解析成 `Color::Literal` 字节，几何与排版 token 解析成逻辑点、字重或倍数；`ResolvedStyle` 因此已经包含主题取值。
- 主题缺少被引用的 token 时场景返回 `MissingStyleToken`，不回退默认值。
- inline `style:*` 的 `Color::Role` 仍由渲染调色板解析；token 只来自 class 词表。

## 主题的来源

`SceneEnv` 携带 class token 解析使用的 `Theme`；`SceneEnv::default()` 是浅色主题。宿主在每帧选择主题并放进环境，和选择 `RenderPalette` 并列：Windows 宿主按应用外观与系统高对比度采样调用 light、dark 或 high-contrast 主题。主题不驱动 `dark:` 条件；该条件仍读取快照的 `Appearance`，所以宿主切换外观时需要同时切换两者。

## 并存边界

渲染调色板尚未迁移：

- intrinsic 内建视觉与滚动条仍使用 `RenderPalette`；light/dark/高对比度调色板仍由渲染层构造。
- inline `Color::Role` 仍按调色板解析；class 颜色不再经过调色板。
- `dark:` 条件仍由应用 `Appearance` 驱动，`ThemeMode` 不参与条件解析。
- 迁移按 expand–contract 推进：渲染调色板迁移下一阶段完成，之后删除硬编码值。

## 验证

单元测试固定了以下事实：每个 token 恰有一条登记并完成名称往返；登记名称唯一且按类别分组；未知、空与大小写不符的名称返回错误；各数值刻度单调递增；内建主题为每个 token 提供同类别值；缺失 token 与类别不匹配是显式错误；高对比度按上表映射系统颜色；每个既有 class utility 在浅色主题下解析成迁移前的默认值，深色主题只改变颜色 token。

场景测试固定了 token 解析的消费行为：同一快照在浅色与深色主题下得到不同的颜色但相同几何；自定义主题覆盖间距 token 会改变布局；空主题引用 class token 是 `MissingStyleToken`。

```sh,ignore
cargo test -p zenui-style --locked
```

## 相关文档

- [样式与输入](../guide/样式与输入.md)：当前 class、条件与 typed inline style 的实际行为。
- [类型化词汇登记](词汇登记.md)：intrinsic、Role、属性键与事件键的登记；token 是独立的样式词表。
- [架构总览](../../ARCHITECTURE.md)：分层、依赖图与模块地图。
- [ADR-0045](../adr/0045-design-tokens-and-theming.md)：设计 token、样式词表与主题的目标决策（当前状态 proposed）。
