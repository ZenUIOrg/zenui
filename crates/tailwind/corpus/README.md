# 样式引擎参考语料

本目录是样式引擎的语义契约：每条语料是「一组类名 + 变体状态 → Tailwind 4.3.5 把它们一起编译生成的 CSS → `getClassOrder` 顺序 → 参考级联算出的每个 longhand 的胜者」。ZenUI 的计算样式必须与语料等价。

参考级联是独立的真实 CSS 引擎：无头 Chrome 的 `getComputedStyle`，命中判定用 DevTools 协议的 `CSS.getMatchedStylesForNode`。语料不经过 ZenUI 的任何代码，也没有第二套手写级联。

## 文件

| 文件 | 内容 |
|---|---|
| `spec.mjs` | 语料条目：id、说明、类名、夹具与状态（模式、方向、视口、媒体、伪类、伪元素） |
| `generate.mjs` | 生成器：执行 Tailwind、驱动浏览器、归因胜者、写出三个入库文件 |
| `corpus.json` | 全部 Tailwind utilities 语料条目（614 条） |
| `base.css` | preflight 层；各条目共享 |
| `manifest.json` | 工具链与 Tailwind 语料入库文件的摘要：Tailwind 版本、commit、包的 integrity、浏览器与 Node 版本、命令模板、条目数与 sha256 |
| `raw-css-spec.mjs` | 原始 `style="…"` 文本与 `css!` 作用域规则语料规范（四原点 `!important` 反转、父子作用域平局、组合符、`@container`/`@media`/`@supports`/`@property`、IACVT、`oklch`/`color-mix`） |
| `generate-raw-css.mjs` | 原始 CSS 语料生成器：驱动无头 Chrome 写出 `raw-css.json` 与 `raw-css-manifest.json`，支持 `--check` 逐字节复现核对 |
| `raw-css.json` | Chrome 实测的原始 `style` 与 `css!` 规则语料（29 条） |
| `raw-css-manifest.json` | 原始 CSS 语料的 Chrome/Node 版本、条目数与 sha256 摘要 |

每条记录带 `id`、`note`、`classes`、`fixture`、`state`（模式、方向、视口、媒体类型、媒体特性、强制伪类、伪元素）、`class_order`（`getClassOrder` 的名次，hook 为 `null`）、`specificity`（命中的规则里每个类名最高的特异性）、`preamble`、`theme`、`css`（utilities 层）、`properties`（`@property` 登记）与 `winners`；`winners` 的每个属性记录 `value`、`winner`（胜出的类）、`matched`（当前状态下规则命中的写入者）与 `affects`，胜出的声明在计算值阶段无效时还有 `invalid_at_computed_value_time`。

## 归因方法

- **写入者**：规则声明了这个 longhand 的类。简写按浏览器 CSSOM 展开后的 longhand 判断，逻辑属性按浏览器报告的方向映射到物理槽位。样式规则里的嵌套节点（`CSSNestedDeclarations`，包括嵌套 at-rule 里的）归外层样式规则所有，按源码顺序入列。
- **命中**：DevTools 协议把这条规则列为命中，且它经过的 `@media` 与 `@supports` 条件都生效。嵌套在样式规则里的条件规则与外层规则同名，条件不生效时不算命中。
- **完整性**：候选类名命中的每条规则（规则与声明文本取自 DevTools 协议的响应，不经过 CSSOM 遍历）声明的每个 longhand 都必须有记录，否则生成失败。
- **胜者**：命中当前状态的写入者里，去掉它会改变最终值的那一个；多个都改变时并列胜出（多个类名共同组成一个值）。去掉任何一个都不改变最终值时（等值并列，或最终值被别的属性改写），观测分不出胜者，按级联顺序取语法上的胜者：重要性、浏览器给出的特异性、CSSOM 的源码顺序。
- **胜者守卫**：记录为胜者的写入者必须改变探针上这个 longhand 的计算值，或者与基线等值（它声明的值就是无类时的值）。后一种情形把胜出规则的声明内联到探针上复核：内联声明不经过级联，也不受 `:visited` 的隐私限制，内联后的计算值必须与级联下一致，否则 Chrome 在级联里忽略了这个声明，生成器报错。
- **`invalid_at_computed_value_time`**：胜出的声明引用了探针上没有计算值、也没有回退的自定义属性，声明在计算值阶段无效，参考值是回退值。
- **`affects`**：不写这个 longhand、但去掉后会改变最终值的类，例如 `border-style: none` 把边框宽度归零。没有直接写入者时也计算，例如 `currentColor` 取同一元素上别的类写的 `color`。
- **被屏蔽的值**：写入者各自单独的值都等于无类时的值、且没有哪个写入者声明的就是这个值时，最终值被 UA 屏蔽（例如 checkbox 的 padding），谁胜出不可观测，生成器直接报错。夹具改用中性元素上的强制伪类，或改读不被屏蔽的属性。
- **置换不变性**：类名反序与按种子打乱后重算，所有属性值必须不变。
- **伪元素**：DevTools 协议不列出 `::placeholder` 之类的伪元素规则，这些条目用 rendered 模式并按值判断规则是否生效。
- **媒体状态**：`pointer`、`any-pointer`、`hover`、`any-hover` 由触摸仿真驱动（`Emulation.setEmulatedMedia` 不影响它们），其余特性走 `Emulation.setEmulatedMedia`。条目声明的每个媒体特性与媒体类型在记录前用 `matchMedia` 确认生效；浏览器仿真不了的状态不能进语料。

## 重新生成

需要仓库之外的工具目录（安装 `tailwindcss@4.3.5` 与 `@tailwindcss/cli@4.3.5`）与本机 Chrome：

```sh
cd <tools>
node <repo>/crates/tailwind/corpus/generate.mjs --tools <tools> --work <tools>/work/corpus \
     --browser <chrome.exe> --out <repo>/crates/tailwind/corpus
node <repo>/crates/tailwind/corpus/generate.mjs --tools <tools> --work <tools>/work/corpus \
     --browser <chrome.exe> --out <repo>/crates/tailwind/corpus --check
```

`--work` 必须在 `--tools` 之内：CLI 按输入文件位置解析 `tailwindcss`。`--check` 重新执行 Tailwind 与浏览器并逐字节比对入库文件，任何差异以非零状态退出。

原始 `style="…"` 与 `css!` 语料只需本机 Chrome：

```sh
node crates/tailwind/corpus/generate-raw-css.mjs --work <work> --browser <chrome.exe> --out crates/tailwind/corpus
node crates/tailwind/corpus/generate-raw-css.mjs --work <work> --browser <chrome.exe> --out crates/tailwind/corpus --check
```

`manifest.json`（614 条 Tailwind utilities 语料）与 `raw-css-manifest.json`（29 条原始 CSS 语料）各自独立钉住生成时的 Chrome 构建号与 sha256，执行 `--check` 时需匹配对应清单记录的浏览器版本。

可重现性测试 `corpus_reproduces_under_the_pinned_toolchain` 默认忽略；设置 `ZENUI_TAILWIND_TOOLS`、`ZENUI_TAILWIND_WORK`、`ZENUI_TAILWIND_BROWSER` 后运行。其余测试只检查入库文件的形状、内部一致性与证伪用例（特异性反例、源码顺序键、盒模型与继承、设计示例），不需要工具目录。

## 许可

语料里的 CSS 由 Tailwind CSS 生成（MIT）。入库的 CSS 片段不含 Tailwind 的 banner，banner 记录在 `manifest.json` 的 `banner` 字段里；许可全文见 `../LICENSE-tailwindcss`。
