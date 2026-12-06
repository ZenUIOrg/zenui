---
status: accepted
date: 2026-12-06
supersedes: [0022, 0045, 0060, 0067, 0069, 0070, 0072]
---

# 样式引擎按 CSS 级联建模，Tailwind 是前端

## 背景

样式层用封闭词表加自造级联：class token 解析成 `Property` + `StyleValue` 声明，条件是 `Condition` 的有序 `Layer` 列表，胜者由 `rank = max * MAX_LAYERS + len - 1` 与源码顺序选出；关系条件、叠加、列表值属性、继承与 `currentColor` 都不在模型里，声明直接进快照。目标写法（Tailwind 工具类、任意值、原始 CSS 声明与选择器）无法在这个模型里表达。

## 决策

- 阶段分离：parse 把字符串解析成 `Sheet`，不读主题与环境，值保留 `var()`、`currentColor` 与颜色函数；compose 把部件配方、调用方 class、作用域表与 inline 声明按原点分层组成 `StyleSet`，不做合并；resolve 读主题与环境，产出 `ComputedStyle`；animate 按确定性时钟在相邻两个 `ComputedStyle` 之间插值。
- 规则是"选择器 + 声明列表"。Tailwind 工具类、类型化 `style:*`、原始 `style` 文本与 `css!` 作用域表都降成同一种 `Rule`。
- 级联键是（原点、重要性、层、特异性、Tailwind 源码顺序键），在 parse 阶段算好并排序；resolve 一次线性遍历、按槽位后写覆盖，不分配每节点的映射。
- `ComputedStyle` 定点、`Eq`；颜色在 resolve 阶段落成 RGBA8，主题代数是 resolve 的输入。`Decl` 整体 `Copy + Eq`：标量内联，列表与字符串是驻留 id。
- 快照只带 `StyleSet` 句柄与类型化 inline 值；`StyleSet` 是按原点分层的有序 sheet id 列表加 inline 声明，规范化驻留。
- 关系事实由 `zenui-render` 维护：单复合选择器的关系用位事实，组合符链与嵌套的 `:is()`、`:where()`、`:not()`、`:has()` 用结构匹配器加依赖列表；失效沿依赖边传播，依赖边包含继承边。
- 一个解析器：宏展开期、运行时与皮肤配方共用。
- 新增 `zenui-css`（值语法、选择器、at-rule）；`zenui-style` 持有规则、级联、主题、计算样式与已注册自定义属性的类型化槽位；Tailwind 前端 crate 提供候选解析、工具表、主题表与 `--tw-*` 注册，不进引擎。
- 高对比度按 CSS Color Adjust 的 forced-colors used-value 规则实现，`forced-color-adjust` 是继承属性；不再维护第三套高对比度主题表。

## 后果

- `Property` 的封闭变体、`Condition` 的 `Layer` 列表、`rank` 与 `MAX_LAYERS` 退役；`PropertyId` 改为长写与简写的属性登记表。退役按 crate 迁移，不一次切换。
- 取代 0045 的词表部分、0060 的"不引入 CSS selector、任意字符串、媒体查询解析器或运行时样式解释器"与 rank 顺序条款、0067、0069、0022 的字面色条款、0070 的高对比度取值表与 0072 的高对比度取值机制；两边已登记 `supersedes` 与 `superseded_by`。
- 新增 crate 要同时更新 `ARCHITECTURE.md` 的 crate 表与 `xtask` 的依赖规则表。
- 设计见 [样式引擎-方案](../design/样式引擎-方案.md)。

## 考虑过的选项

- **移植 nsh 的 `Style` 子系统**：带来 React Native 的长写优先规则、`overflow_hidden: bool` 与自我绕过的节点缓存，与 ZenUI 的逐轴 overflow、保留布局冲突。
- **在现有 `Property`/`ResolvedStyle` 上扩展**：单值槽位表达不了阴影列表、渐变、滤镜列表与变换合成。
- **纯类型化 builder，运行时字符串一律拒绝**：写不出目标写法，动态 class 也没有入口。
- **颜色留到编码期由调色板解析**：主题切换省一次重解析，但引入第二套颜色语义、主题代数错位风险与 forced-colors 的第二条路径。
- **保留第三套高对比度主题表**：与 forced-colors 并存时同一元素有两套颜色权威。
