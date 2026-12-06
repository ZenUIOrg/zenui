---
status: draft
date: 2026-12-05
---

# shadcn ui-sdk 对齐：无样式原语、部件模型与 nova 皮肤

> 样式方案以 [样式引擎-方案](样式引擎-方案.md) 与 ADR [0073](../adr/0073-style-engine-is-a-css-cascade.md)–[0079](../adr/0079-motion-on-computed-values.md) 为准；本页的样式相关描述已按其更新。

## 目标

- `zenui-ui` 收敛为「无样式行为原语 + 部件」层，即我们自己的 UI SDK；`zenui-shadcn` 提供 shadcn `--base ui-sdk` 的 60 个组件与 nova 皮肤。
- 行为、键盘、焦点、可访问性与 UI SDK 对齐；视觉与 shadcn nova 对齐。
- `crates/gallery` 全部用 `zenui-shadcn` 重写，保留离屏黄金矩阵。

## 非目标

- 不做 chart（recharts 级图表引擎）与 code-block（语法高亮）；两者另立子系统票。
- 不做 DOM/VDOM 引擎与浏览器级完整 CSS；样式层是 [样式引擎-方案](样式引擎-方案.md) 描述的 CSS 级联引擎加 Tailwind 前端。
- 不移植 UI SDK 的可选默认皮肤 `web.css`；不保留 v1 内建样式与兼容层。
- 不做另外 7 套 style；皮肤是数据，后续换 style 不改组件代码。

## 参考基线

| 参考 | commit | 用途 |
| --- | --- | --- |
| `vercel-labs/ui`（`@ui-sdk/core` + adapters） | `ae79760a20968c829485f14c938ff1e5659af02f` | 行为、部件、kernel 语义、测试面 |
| `shadcn-ui/ui`（`bases/ui-sdk/ui`、`styles/style-nova.css`、`app/globals.css`） | `f171c8ffcd10316e1133fc176d5c67cbe862c03c` | 组件集合、部件命名、变体、皮肤配方、主题变量 |

两个仓库克隆在仓库外（`E:/code/mine/refs/`），不进 git。

## 架构

| 层 | crate | 职责 |
| --- | --- | --- |
| 行为 | `zenui-behavior` | kernel + UI SDK 的全部 foundation job |
| 原语 | `zenui-ui` | 无样式原语、部件、data 属性、UIA；不含任何视觉样式 |
| 皮肤 | `zenui-shadcn`（新） | 60 个组件 + nova 配方 |

`zenui-ui` 就地重写，按组件原子迁移：一个 PR 同时交付「原语去样式化/部件化 + 它的 shadcn 皮肤 + gallery 页」，main 始终一致。不新建第二个原语 crate，不留 v1 兼容层。

## 部件模型（已交付）

root 部件创建显式类型化上下文，部件组件把上下文作为参数接收；不引入隐式 context、泛型组件或属性 spread。

- `PartContext` 收集部件的属性、class 与引用，`apply_to(plan_node)` 合并进调用方渲染的元素。
- `PartRenderer` 是部件组件接收的渲染入口。
- 合并规则：部件属性是默认值（调用方同名声明优先）；class 部件配方在 components 原点、调用方 class 在 utilities 原点，按原点覆盖（ADR 0074）；两侧引用绑定到同一个元素；同种事件经 `chain_events` 链式合并，调用方处理器先运行，失败时停止。
- 元素可以绑定多个引用：`ElementPlan.element_refs` 是列表，挂载逐个校验与绑定，卸载逐个解除。
- 存在性由 root 用 children 或 `Show` 表达；退出动画属于 renderer 的 presence，不在部件上下文里。

## 皮肤（部分已交付）

- 配方是 Tailwind 4.3.5 工具类与任意值写成的 components 原点 sheet（`recipe!` 在展开期解析、校验、整体排序）+ 类型化变体枚举（镜像 cva）；`ClassList` 让配方与调用方 class 在运行时组合。
- 覆盖语义按原点：调用方 class 在 utilities 原点，覆盖配方里同 longhand 的声明；不做"后来者胜"合并（ADR 0074 取代 0066 与 0068 的 class 合并规则）。
- data 属性是开放命名空间（`data:*`），`DataKey` 封闭词表退役；类型化状态投影成伪类事实与 `data-state` 属性事实，部件不写状态属性（ADR 0076）。
- 样式条件用 Tailwind 变体或 `css!` 选择器；`Condition` 的 `Layer` 列表、`rank` 与 `parse_class_literal` 的封闭词表退役（ADR 0073）。

## 引擎能力批次

| 批次 | 能力 | 证据 | 状态 |
| --- | --- | --- | --- |
| 1a | owned 样式声明、组件 `class` 属性、`#[optional]` 参数、data 键词表与 self 条件、alpha 修饰、部件/上下文、事件链式合并、多引用绑定 | A01 #725、A02 #726、A03 #727 | 已交付 |
| 1b | 祖先与兄弟条件（`group-*`、具名 group、`in-*`、`peer-*`） | 35 个具名 group 名、`group-*` 218、`in-*` 17、`peer-*` 14 | A04 #728（已关闭）→ 样式引擎步骤 1 |
| 1c | 后代与子条件（`has-*`、`*:`/`**:`、`focus-within`、`not-*`、`supports-*`）与有界内部选择器语法 | `has-[` 59、`*:` 106、`**:` 36、`&_x`/`&>x` 85、`focus-within` 6、`not-*` 14 | A05 #729（已关闭）→ 样式引擎步骤 1 |
| 1d | keyframes、presence、backdrop blur、`motion-reduce:` | `animate-in/out` 60、fade 54、zoom 48、slide 92、`backdrop-blur` 7、`motion-reduce` 1 | A06 #730（已关闭）→ 步骤 6（keyframes、presence、`motion-reduce:`）与步骤 9（backdrop blur） |
| 1e | 类型化任意值、CSS 变量简写、具名容器查询、`text-balance`/`text-pretty` | 任意值 82、变量简写 31、`text-balance/pretty` 4 | A07 #731（已关闭）→ 步骤 1（任意值、变量简写、容器查询）与步骤 8（`text-balance`/`text-pretty`） |
| 1f | class 词表与刻度补齐（shadcn 命名、spacing/size/radius/border 刻度、分数、逻辑边距、负值、`!` 修饰） | 解析器审计：`unknown class token` 423、`unknown spacing step` 114、`unknown border width step` 2 | A12 #746（已关闭）→ 步骤 0 与 1（Tailwind 生成表 + 语料） |
| 1g | 伪元素与位置伪类（`after`、`before`、`selection`、`file`、`first`/`last`、`nth-*`） | `after` 62、`before` 15、`selection` 2、`file` 7、`first` 7、`last` 9、`nth-*` 1 | A13 #747（已关闭）→ 步骤 2（位置伪类）与步骤 3（伪元素盒） |
| 1h | 语义属性条件与方向变体（`aria-*`、`rtl:`/`ltr:`） | `aria-*` 32 个 token、nova 配方 `aria-` 84 次；`rtl` 2、`ltr` 1 | A14 #748（已关闭）→ 步骤 1（`aria-*`）与步骤 2（逻辑属性） |
| 1i | data 键补齐与 `data-state` 策略（含 `^=`/`$=` 值匹配） | `unknown data attribute key` 22、类型化状态拒绝 12（11 + 1） | A15 #749（已关闭）→ 步骤 1（开放 data 命名空间与 `data-state` 投影） |
| 1j | 状态变体的属性边界（`cursor`、presence 期间的 `overflow`） | `state variants may only set paint properties` 4 | A16 #750（已关闭）→ 步骤 2（任何条件可设任何属性） |
| 1k | 条件叠加与组合表示（多条件按顺序求值） | `compound class conditions` 332，其中真正叠加 251、括号内冒号误判 81 | A17 #751（已交付；rank 规则在步骤 1 退役） |
| 主题 | 颜色角色、radius 档位、断点、字体 | light 41 / dark 40 个变量 | A08 #732（已交付；高对比度取值表由 ADR 0073 的 forced-colors 取代） |
| 图标 | lucide 覆盖 | 62 组件用到 17 个名字 | A09 #733 |
| 行为 | kernel 与 foundation job 对齐 | UI SDK 语义清单 | A10 #734 |
| 验收 | APG pattern 校验与 framework-free mount | UI SDK `testing/` | A11 #735 |

解析器审计方法（历史）：把 60 个组件的 `className`/`cn`/`cva` 字面量、它们引用的 `cn-*` 规则与自己的 nova `@apply` 全部抽出并去重（1559 个唯一 class token，排除 `cn-*` 配方名、图标名与 CSS 变量名），用真实 `parse_class_literal` 逐条解析，1352 个无法解析的 token 按诊断分类。这些 token 现在是样式引擎的 Tailwind 特性需求，由 [样式引擎-方案](样式引擎-方案.md) 的落地步骤吸收。

## 组件矩阵

缺口类型：**新组件**（纯结构 + 皮肤）、**新原语**（行为 + 部件）、**部件化**（现有原语去样式化并拆部件）。

| 组件 | UI SDK 原语 | 现状 | 缺口 |
| --- | --- | --- | --- |
| accordion | accordion | `Accordion` | 部件化 |
| alert | — | `Alert` | 部件化 |
| alert-dialog | alert-dialog | `AlertDialog` | 部件化 |
| aspect-ratio | — | 布局支持 aspect-ratio | 新组件 |
| attachment | 仅多态助手 | 无 | 新组件 |
| avatar | avatar | `Avatar` | 部件化 |
| badge | 仅多态助手 | `Badge` | 部件化 |
| breadcrumb | 仅多态助手 | `Breadcrumb` | 部件化 |
| bubble | 仅多态助手 | 无 | 新组件 |
| button | button | `Button` / `IconButton` / `ToggleButton` / `Link` | 部件化 + 变体对齐 |
| button-group | 仅多态助手 | 无 | 新组件 |
| calendar | calendar | `Calendar` / `RangeCalendar` | 部件化 + data 属性 |
| card | — | 无 | 新组件 |
| carousel | carousel | 无 | 新原语 |
| checkbox | checkbox | `Checkbox` | 部件化 |
| collapsible | collapsible | `Collapsible` | 部件化 |
| combobox | combobox | `Combobox` / `Autocomplete` | 部件化 |
| command | command | `CommandPalette` | 部件化 |
| context-menu | menu | 节点级上下文菜单（ADR-0043） | 部件化 |
| dialog | dialog | `Dialog` | 部件化 |
| drawer | drawer | `Sheet`（不同原语） | 新原语 |
| dropdown-menu | menu | `Menu` / `DropdownMenu` | 部件化 |
| empty | — | 无 | 新组件 |
| field | — | `Field` | 部件化 |
| hover-card | hover-card | `HoverCard` | 部件化 |
| input | input | `TextField` | 部件化 |
| input-group | — | 无 | 新组件 |
| input-otp | otp-input | 无 | 新原语 |
| item | 仅多态助手 | 无 | 新组件 |
| kbd | — | `Kbd` | 部件化 |
| label | — | `Label` | 部件化 |
| marker | 仅多态助手 | 无 | 新组件 |
| menubar | menu + menubar | 无 | 新原语 |
| message | — | 无 | 新组件 |
| message-scroller | `@shadcn/react` | 无 | 新组件 |
| native-select | — | 无 | 新组件 |
| navigation-menu | navigation-menu | 无 | 新原语 |
| pagination | — | `Pagination` | 部件化 |
| popover | popover | `Popover` / `Popconfirm` | 部件化 |
| progress | progress | `Progress` | 部件化 |
| questionnaire | `@shadcn/react` | 无 | 新组件 |
| radio-group | radio | `RadioGroup` | 部件化 |
| resizable | resizable | `ResizableSplit` | 部件化 |
| scroll-area | scroll-area | `ScrollView` | 部件化 |
| select | select | `Select` | 部件化 |
| separator | separator | `Separator` | 部件化 |
| sheet | dialog | `Sheet` | 部件化 |
| sidebar | 仅多态助手 | 无 | 新组件 |
| skeleton | — | `Skeleton` | 部件化 |
| slider | slider | `Slider` / `RangeSlider` | 部件化 |
| spinner | — | `Spinner` | 部件化 |
| switch | switch | `Switch` | 部件化 |
| table | — | `Table` / `DataGrid` | 部件化 |
| tabs | tabs | `Tabs` | 部件化 |
| textarea | — | `Textarea` | 部件化 |
| toast | toast | `ToastHost` | 部件化 + swipe |
| toggle | toggle | `ToggleButton` | 部件化 |
| toggle-group | toggle | `SegmentedControl`（不同原语） | 新原语 |
| tooltip | tooltip | `Tooltip` | 部件化 |
| trace | — | 无 | 新组件 |

新原语 6 个：carousel、drawer、menubar、navigation-menu、otp-input、toggle-group。新组件 15 个：aspect-ratio、attachment、bubble、button-group、card、empty、input-group、item、marker、message、message-scroller、native-select、questionnaire、sidebar、trace。

## 迁移顺序

1. 引擎能力由 [样式引擎-方案](样式引擎-方案.md) 的落地顺序交付：步骤 0–3 首先落地（语料与顺序表、引擎核心、布局词表与默认值、绘制原语与伪元素盒），步骤 4–10 按落地顺序继续；批次 1b–1j 的 ticket 已按落地步骤关闭，1k 的 rank 规则在步骤 1 退役。主题与 APG 票已交付；图标与行为票可并行。
2. 纯结构组件先行（card、badge、alert、kbd、label、skeleton、spinner、table、textarea、empty、item、marker、aspect-ratio），验证皮肤通路。
3. 叶子原语部件化（button、input、checkbox、switch、radio-group、toggle、separator、avatar、progress、slider）。
4. 选择与浮层（select、combobox、command、menu 家族、dialog 家族、popover、tooltip、hover-card、toast、sheet、drawer）。
5. 数据与复杂组件（calendar、table、data grid、resizable、scroll-area、carousel、navigation-menu、menubar、otp-input、toggle-group、sidebar、message 家族、questionnaire、trace、attachment）。

## 验收

- 离屏黄金矩阵（页面 × 主题 × 缩放 × 方向 × 文本缩放 × 交互瞬态）逐组件重建。
- 行为验收对齐 UI SDK 的测试面：framework-free mount、浏览器级输入序列、`settled` / `announced`，以及 **APG pattern 校验**（当前仓库没有）。
- 可见窗口验收用 `E:/zenui-693` 的 C# driver（UIA、SendInput、截图、DPI 与高对比度控制）。

## 风险与可证伪点

- 后代与链式条件由样式引擎步骤 1 的位事实与结构匹配器交付，按 [样式引擎-方案](样式引擎-方案.md) 的风险表用 1000 节点基准表面的悬停计数器证伪；关系事实无法保持有界时退回「部件拥有子节点 + 显式 icon 部件」，代价是 shadcn API 局部偏离，另记 ADR。
- keyframes 与 presence 在样式引擎步骤 6 落地，ADR 0079 已取代 0052 的 paint-only 范围；宿主帧调度（历史上不推进动效时钟，导致进出场 overlay 不可见）仍是前置条件。
- 主题 oklch 转换沿用 ADR 0070；高对比度由 ADR 0073 决定为 forced-colors 的 used-value 规则，不再维护第三套高对比度主题表。
- 伪元素绘制盒在样式引擎步骤 3 落地，ADR 0077 已定 `::before`/`::after` 不参与命中与 UIA；若实现中影响命中或辅助功能边界，退回「部件显式提供装饰元素」，并把差异记进 ADR。
