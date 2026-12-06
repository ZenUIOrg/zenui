---
status: superseded-in-part
date: 2026-12-06
supersedes: [0045]
superseded_by: [0069, 0073, 0076]
---

# 有界关系条件与皮肤即数据

## 背景

ADR-0045 把样式词表固定为 token 映射加状态条件，并约定组件的 variant 与 size 映射到内置的静态 class 组合。shadcn 的 nova 皮肤需要更宽的条件面和可组合的配方。

- 部件用 `data-*` 属性发布变体与结构信息（slot、variant、size、orientation…），配方要按这些属性分支。
- 皮肤里有祖先（group）、兄弟（peer）、后代与子条件、`not-last`、`supports-*` 等关系条件，`bg-accent/50` 这类 alpha 修饰，以及 `[--card-spacing:--spacing(3)]` 这类任意值。
- 皮肤要作为数据交付：换一套皮肤不改组件代码，配方与调用方 class 在运行时组合。

条件面变宽之后最大的风险是退化成通用 CSS。任意选择器、运行时 class 字符串与插件系统会让词表失去可检查性，场景也无法在构建期一次求值。

## 决策

样式词表扩展为有界关系条件，皮肤是数据；不做通用 CSS 引擎。

**匹配器与有界性**

- 条件、data 键、关系目标与任意值的类型都取自封闭词表：条件名是登记的固定写法，关系目标（具名 group 名、peer、后代与子）取自登记表，任意值解析成类型化值而不是原始 CSS 文本。
- 没有任意选择器入口：不存在 selector 解析器、运行时 class 字符串与插件系统。未登记的条件、键与值是解析错误，在宏展开期报告。
- 多个条件叠加时每一层同样取自封闭词表，叠加不引入新的匹配器种类。

**data 属性条件**

- `DataKey` 是 `data-*` 属性键的独立封闭词表，canonical 名称是完整属性名（`data-slot`）；它不进 `AttrKey`。`AttrKey` 登记语义属性键，`DataKey` 登记部件发布的变体与结构信息，两者不同类。
- 分工是部件写、class 条件读：部件经 `view::data_attr(DataKey, value)` 写属性，class 条件按同一名称读取，三种写法是 `data-<键>`、`data-[<键>]` 与 `data-[<键>=<值>]`。
- 已由类型化状态表达的状态（open、checked、selected、disabled…）不在 `DataKey` 登记。条件直接读已提交的类型化语义，例如 `Condition::Closed` 与 `Condition::Unchecked`；部件不再写一份属性，这类键带值也是错误。
- `Condition::Attr { key, value }` 在场景构建期按已提交属性求值：属性存在即命中，`value` 给出时还要求属性文本相等。它描述组件变体而不是交互瞬态，因此和尺寸条件一样可以设置布局属性。

**alpha 修饰与 rank 链**

- `bg-accent/50` 产生 `Color::TokenAlpha(token, percent)`：主题先解析出 RGBA，alpha 通道再按 0–100 的整数百分比缩放并四舍五入。修饰只作用于颜色声明，没有颜色声明的 token 带修饰是错误。
- 同一属性被多条活动声明设置时按 `Condition::rank` 决胜，数值大者胜出，相同数值由更晚的源码顺序决胜。顺序是：环境（`dark`）最低；尺寸条件其次，按断点档位递增，同一档位下 container 高于视口；数据属性条件再次；指针与键盘瞬态（`hover`、`focus`、`focus-visible`、`active`、`drag-over`）再次；`disabled` 高于瞬态；切换与选择语义（`checked`、`aria-pressed`、`selected`、`open`、`closed`、`highlighted`）再次；输入状态（`placeholder`、`read-only`、`indeterminate`、`unchecked`、`invalid`）最高，其中 `invalid` 胜出。`open` 与 `closed`、`indeterminate` 与 `unchecked` 各自同 rank。
- `is_state_variant` 决定一条声明能否设置布局属性：状态变体只允许绘制属性，`Base`、尺寸条件与数据属性条件不是状态变体；`dark` 是环境条件，但外观切换同样不允许改变几何。

**皮肤即数据**

- 配方是 class 字面量加类型化变体枚举。`parse_class_literal` 要求 `&'static str`：条件值直接借用字面量，声明保持 `Copy` 并能进入 `&'static` 配方表；需要动态拼接时解析已登记的片段再组合。解析返回字面量里的全部坏 token。
- `ClassList` 是 `Cow<'static, [StyleDeclaration]>`：静态配方零拷贝借用，配方与调用方 class 合并时才拥有。`StyleList` 在 arena 与快照之间共享同一份列表：静态配方是 `&'static` 切片，组合结果是 `Arc` 切片，表示不超过两个指针加一个标签，按内容比较相等，快照复用不因表示不同而重建。
- 覆盖语义是同属性同条件后来者胜：配方在前、调用方 class 在后，调用方覆盖配方；inline 声明仍高于 class。

**词表扩展**

- 词表增加祖先（group）、兄弟（peer）、后代与子条件、`not-last`、`supports-*` 条件，以及 alpha 修饰与类型化任意值。每一族的目标与取值都来自登记表。

ADR-0045 的 token 类别、主题取值、状态条件与「不解析运行时 class 字符串」继续有效；被取代的是「条件面只有状态条件」与「variant 与 size 映射到组件内置的静态 class 组合」。

## 后果

- 条件在场景构建期一次求值：数据属性读已提交属性，关系条件读已提交结构，尺寸条件读环境尺寸，不需要逐帧全树扫描，也没有运行时选择器匹配。
- 声明保持 `Copy` 并能进入静态配方表；组合要么不分配，要么在 arena 与快照之间共享一份。
- 缺口可审计：解析错误按诊断分类，可以逐条统计未登记的 token，而不是等到运行时才发现。
- 皮肤更换不改组件代码，变体枚举与配方一起替换。
- 词表扩展是破坏性的：条件族进入解析器之前，对应写法仍然是解析错误，不做静默忽略；进入时同步宏、场景与文档。

## 考虑过的选项

- **通用 CSS 引擎或运行时 class 字符串**：与封闭词汇、可检查性和构建期求值冲突，场景要维护第二套匹配语义。
- **把 data 键并入 `AttrKey`**：data 键是部件发布的变体信息，与语义属性不同类；独立词表让属性写入与条件读取共用一份登记。
- **条件值用 `String`**：声明失去 `Copy`，无法进入静态配方表，配方与调用方 class 的合并要逐条分配。
- **tailwind-merge 式去重**：无法去重配方类；同属性同条件后来者胜更强，也不需要解析相邻声明。
