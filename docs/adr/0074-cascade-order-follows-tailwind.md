---
status: accepted
date: 2026-12-06
supersedes: [0066, 0068]
---

# 级联顺序取自 Tailwind v4.3.5

## 背景

现有级联把 `dark:hover:`(85) 排在 `focus:`(88) 之下，同级冲突按 class 字符串里的后者胜；部件配方与调用方 class 的覆盖也依赖"调用方在后"。Tailwind v4.3.5 的生成样式表先按特异性、再按源码顺序决胜，而源码顺序由变体位置、声明属性、声明条数与类名决定，class 属性的顺序不参与。nsh 的"同级按字符串后者胜"、按工具注册顺序排序、按长写优先都不是 Tailwind 的规则；只按 Tailwind 的排序键而缺特异性也不是。

## 决策

- 原点与层：normal 是 base < components < utilities < inline；important 反转层序：utilities < components < base < inline，inline 的 important 最高。
- 特异性 (a, b, c) 由降级后的选择器算出：工具类的基础是类选择器 (0,1,0)；伪类与属性变体各加 (0,1,0)；`:is()`、`:not()`、`:has()` 取参数中最具体者；`:where()` 加 0；媒体与容器变体加 0；伪元素加 (0,0,1)。
- 源码顺序键按 Tailwind CSS 4.3.5（`tailwindlabs/tailwindcss` commit `30cfc52`）：
  1. 变体位置：一组候选里解析出的变体实例按 `Variants.compare` 排序后的名次；compound 变体按根变体的注册顺序排序，内层变体只在同根之内排序；断点与容器组内按解析后的宽度排序（`min-*` 升序、`max-*` 降序）；任意变体排最后。规则的位置是它所有变体位置组成的位集，按数值比较。
  2. 属性顺序：声明属性在全局属性顺序表里的序号，首个不同处小者在前；规则带 `--tw-sort: <属性>` 且该属性在表里时只用这一个序号。
  3. 声明条数多者在前。
  4. 类名的自然字典序。
- 变体位置依赖主题里的断点与容器阈值；主题代数变化时重排 sheet。
- 部件配方是 components 原点的 sheet，规则整体排序；调用方 class 在 utilities 原点按原点覆盖配方，不做合并。
- 同一 class 属性里两条规则在相同变体实例集合下写同一 longhand 时，展开期警告并指出胜者。
- `p-4!` 与 `!p-4` 都接受；只把普通声明标成 `!important`，`@property` 与 `@keyframes` 的内容不标。
- 语料由 `getClassOrder` 与一起编译的生成 CSS 加参考级联生成；计算样式必须与语料等价。

## 后果

- `rank`、`MAX_LAYERS` 与"同级后者胜"退役。`dark:p-2` 输给 `hover:p-4`（特异性），`dark:p-2` 胜 `p-4`（源码顺序），`dark:hover:p-4` 胜 `focus:p-4`，`hover:bg-b` 胜 `group-focus:bg-a`，`text-lg text-sm` 与 `text-sm text-lg` 都是 `text-sm` 胜。
- 配方覆盖靠原点而不是顺序；取代 0066 与 0068 的"配方在前、调用方在后，同属性同条件后来者胜"。
- 属性顺序表、变体顺序与自然比较随 Tailwind 版本钉住；升级 Tailwind 时重新生成并跑语料。

## 考虑过的选项

- **保留"同级按字符串后者胜"**：与 Tailwind 在 `px-2 p-4` 这类写法上结果相反。
- **按工具注册顺序排序**：Tailwind 的键是声明的 CSS 属性与 `Variants.compare` 的名次，不是注册顺序。
- **简写在解析期展开、长写总胜**：逻辑属性到物理属性的映射依赖方向，只能在按序应用时展开。
- **只按 Tailwind 的排序键、不算特异性**：与生成 CSS 不等价，`dark:p-2` 会错误地胜 `hover:p-4`。
- **在合成时合并配方与调用方 class**：合并规则要重复级联的变体、重要性与方向判断；按原点分层后不需要。
