---
status: superseded-in-part
date: 2026-12-06
superseded_by: [0072, 0073, 0105]
---

# shadcn 语义颜色角色、oklch 转换与对比度契约

## 背景

shadcn 的主题是一组 CSS 变量：`:root` 给出 40 个颜色与 `--radius`，`.dark` 给出同名 40 个颜色，`@theme inline` 给出 radius 档位、`3xl`/`4xl` 断点与三个字体变量。ZenUI 的 token 登记有 24 个颜色角色、6 个圆角档位与 4 个断点，浅色与深色主题的取值来自迁移前的调色板。

- 皮肤配方按语义角色取色（card、popover、sidebar、chart、code、selection 等），这些角色在登记里不存在。
- shadcn 的值是 oklch，ZenUI 的主题值是 RGBA 字节；转换必须确定、可复现，不能依赖宿主或平台数学库的末位差异。
- 高对比度主题从宿主系统颜色取值，新增角色同样要有取值，并且正文在三种主题下都要可读。

## 决策

**角色与取值**

- 颜色角色扩到 52 个：shadcn 的 40 个颜色变量各对应一个同名 token；没有 shadcn 变量的角色（primary-hover、primary-pressed、destructive-hover、disabled-foreground、ring-border、muted-hover、muted-pressed、overlay、shadow、success、warning、info）保留，按固定规则派生或保持原值。
- 浅色主题取 `:root` 的值，深色主题取 `.dark` 的值，既有角色的取值随之改变。`var(--x)` 引用取目标角色的源值，chart 系列取 Tailwind 蓝色档位的源值。
- 高对比度主题里，新增表面取窗口或按钮底色，写在它们上面的正文取窗口文本；强调与选中表面（accent、selection、sidebar-primary）取高亮色，正文取高亮文本；图表系列取高亮色。

**oklch 转换**

- `Oklch` 是 `zenui-style` 的公开类型，`to_rgba` 是纯函数：OKLab → 线性 sRGB，超出色域时保持亮度与色相把色度二分 16 次，通道裁剪，sRGB 编码，四舍五入到字节。转换不读环境、主题或平台状态。

**圆角、断点与字体**

- `--radius: 0.625rem` 按 1rem = 16 逻辑点换算；`radius` 档位扩到 sm/md/lg/xl/2xl/3xl/4xl，`radius.none` 与 `radius.full` 不变。
- 断点扩到 `3xl`（1600）与 `4xl`（2000）。尺寸条件的 rank 区间随之加宽：状态层的 rank 整体后移，单层之间的相对顺序不变。
- `--font-sans`、`--font-heading`、`--font-mono` 记为不适用：它们是应用字体加载器给出的家族名，ZenUI 的字体由 `TextAssets` 登记，不在 token 登记里。

**对比度**

- 契约是「每个 `*-foreground` 角色与它的表面，加上 `foreground` on `background` 与 `muted-foreground` on `background`，在浅色、深色与高对比度下达到 WCAG AA」。测试对这 13 组断言 4.5:1。
- shadcn 自身的取值有三组低于 AA；取值不调整，读数固定在测试里，皮肤不得依赖这三组。
- `Color::TokenAlpha` 对新增角色同样先按主题解析再缩放 alpha。

## 后果

- 默认浅色与深色主题的取值变成 shadcn 的中性配色；应用要保留原外观需要覆盖 token。
- 颜色 token 数量从 24 增到 52，主题容量与登记测试同步；圆角与断点档位增加。
- oklch 源值与 RGBA 字节的对应关系由测试逐个固定；换源值时测试读数同步更新。
- 字体家族没有 token；皮肤要换字体只能通过 `TextAssets`。

## 考虑过的选项

- **保留既有角色的原取值，只新增角色**：新角色与既有角色会来自两套配色（例如 card 是白而 primary 是蓝），同一主题内不协调。
- **在库里存 oklch，绘制时转换**：主题值要保持字节且可比较，绘制路径也不应承担色彩空间转换。
- **用宿主或浏览器实现转换**：结果依赖平台，主题取值无法在测试里固定。
- **调整 shadcn 取值让三组低于 AA 的组合达标**：偏离参考皮肤；皮肤对齐要求取值一致。
- **为字体家族新增 token 类别**：字体由 `TextAssets` 按家族名登记字节，token 登记里没有家族名；新增类别只会与它并列。
