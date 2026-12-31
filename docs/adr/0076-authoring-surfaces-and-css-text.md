---
status: superseded-in-part
date: 2026-12-06
supersedes: [0067]
superseded_by: [0102]
---

# 作者面：运行时 class、开放属性、CSS 文本与作用域样式表

## 背景

`class` 只接受字面量与 `ClassList`，字符串不是入口；`data-*` 走封闭词表 `DataKey`，`aria:*` 除 `aria-pressed` 外是编译错误；没有原始 CSS 声明的入口，也没有带选择器的样式表。目标写法要求像写 HTML/CSS：工具类、任意值、`style` 文本与选择器。

## 决策

- `class` 接受字面量、`ClassList`、`&str`/`String` 与返回它们的闭包。运行时字符串在挂载与变化时解析一次并驻留；未知工具类在字面量是编译错误，在运行时是挂载错误并列出全部坏 token。
- `group`、`peer` 与 `group/<name>`、`peer/<name>` 是内置变体标记，不是 hook。
- `data:*` 是开放命名空间的属性。语义状态仍走类型化属性，并投影成对应的伪类事实与 `data-state` 属性事实；部件不写状态属性。`DataKey` 封闭词表退役。
- `style="…"` 是 inline 原点的原始 CSS 声明，字面量在宏展开期解析；与 `style:*` 互斥。类型化 `style:*` 的键由属性表生成。
- `css!` 是作用域样式表：宏展开期解析，放在 components 层，只作用于本组件创建的元素。作用域由 `#[component]` 重写函数体实现：收集函数体里的 `css!` 块，编译成一个 `static` sheet，给函数体里每个 `view!` 注入这个作用域；`view!` 为非工具类 token 生成 const 断言，对照 sheet 的 hook 列表。`css!` 出现在 `#[component]` 之外是编译错误。
- 主题 token 名在编译期用 `theme!` 块声明，运行时只能改值；未声明的 token 名在 class 字面量里是编译错误。
- 不支持的属性、选择器、值在解析期拒绝并给替代建议。
- 原始 CSS 的垂直切片（inline `style` 文本与一个 `css!` 块：class、属性、后代选择器）随引擎核心一起落地，不排到最后。

## 后果

- 宏展开期的 class 校验要能读到同一组件的 `css!` hook；跨组件传入的 sheet 退到挂载期校验。
- `docs/reference/视图语法参考.md` 的 class 与 `style:*` 规则、词汇登记的属性边界要重写。
- 样式表引入结构匹配器与依赖列表；复合选择器的驻留 id 有上限。
- 取代 0067 的 `DataKey` 封闭词表条款。

## 考虑过的选项

- **只支持工具类**：与"选择器、样式"的目标不符。
- **全局样式表**：选择器泄漏到整棵树，特异性战争不可控。
- **运行时解析 CSS 文本的样式表**：解析进入帧路径，无法在编译期校验。
- **让独立的 `css!` 宏自己注册作用域**：函数式过程宏只看到自己的 token，无法影响后面的 `view!`。
- **主题 token 全部留到挂载期校验**：`bg-brand` 拼错要到运行时才发现。
