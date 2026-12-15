# Tailwind 顺序表与主题表

本目录是 `zenui-tailwind` 的构建输入，随仓库入库，`crates/tailwind/src/tables.rs` 在首次使用时解析它们。数据对应 Tailwind CSS 4.3.5（`tailwindlabs/tailwindcss` commit `30cfc528020405fb69c28d3904758c3cb0e4fd96`）。

- 十一张 TSV 由 `extract_tables.py` 从钉住的源码提取：源文件通过 `git show <commit>:<path>` 读取，工作区的改动不影响结果。
- `reference-vectors.tsv` 由 `extract_vectors.mjs` 用安装的 `tailwindcss@4.3.5` 运行时生成。
- `static-utilities.tsv` 与 `utility-parity-vectors.tsv` 由 `extract_utility_vectors.mjs` 从安装的 `tailwindcss@4.3.5` 运行时提取与求值生成。
- `variant-parity-vectors.tsv` 由 `extract_variant_vectors.mjs` 从安装的 `tailwindcss@4.3.5` 运行时提取，覆盖全部 88 个注册变体与复合/任意变体矩阵。

## 表

| 文件 | 内容 | 来源 |
|---|---|---|
| `property-order.tsv` | 全局属性顺序：序号、属性、源码行 | `src/property-order.ts` |
| `variant-order.tsv` | 变体注册顺序：order、种类、名字、源码行、组与主题命名空间 | `src/variants.ts`、`theme.css` |
| `variant-compare.tsv` | `Variants.compare` 与 `compareBreakpointVariants` 的判定表 | `src/variants.ts` |
| `variant-rank.tsv` | `getVariantOrder` 的判定表 | `src/design-system.ts` |
| `rule-sort.tsv` | 变体位掩码、规则排序、属性排序键的判定表 | `src/compile.ts` |
| `natural-compare.tsv` | 类名自然比较的判定表 | `src/utils/compare.ts` |
| `breakpoint-compare.tsv` | `compareBreakpoints` 的判定表 | `src/utils/compare-breakpoints.ts` |
| `natural-compare-vectors.tsv` | `compare.test.ts` 的成对向量与排序向量 | `src/utils/compare.test.ts` |
| `class-order-vectors.tsv` | `sort.test.ts` 的 `getClassOrder` 期望顺序 | `src/sort.test.ts` |
| `reference-vectors.tsv` | 判定表每一行的运行时参考向量 | 安装的 `tailwindcss` 运行时 |
| `theme.tsv` | 主题变量：块、名字、值、源码行 | `theme.css` |
| `preflight.tsv` | preflight 声明与是否被采用为 base 原点 | `preflight.css` |
| `static-utilities.tsv` | 全部 889 个主题无关纯静态工具的 CSS AST（顶层声明、`AtRoot` `@property`、嵌套规则与 `@media`） | 安装的 `tailwindcss` 运行时 |
| `utility-parity-vectors.tsv` | 全部 890 静态工具、245 正功能根 + 70 负功能根、`--default-*` 主题覆写、`--tw-sort` 与多发射交错序列的离线差分向量 | 安装的 `tailwindcss` 运行时 |
| `variant-parity-vectors.tsv` | 全部 88 个注册变体（71 静态 + 12 功能 + 5 复合）与复合/任意变体下沉离线差分向量 | 安装的 `tailwindcss` 运行时 |

每张表的表头记录 `table`、`source`、`commit`、`version`、`sha256`（来源文件的摘要）、可选的 `note` 与 `columns`；行按制表符分隔，单元格里的换行写成 `\n`。`tables.rs` 的测试钉住每张表的来源文件、来源摘要与内容摘要。来源是 `packages/tailwindcss/…` 时指钉住 commit 里的 git blob；`reference-vectors.tsv`、`static-utilities.tsv` 与 `utility-parity-vectors.tsv` 的来源是 npm 包的构建产物 `npm:tailwindcss@4.3.5/dist/lib.mjs`，它们的 `sha256` 是产物文件的摘要，不是 git blob 的出处。

## 判定表怎么读

`variant-compare.tsv`、`variant-rank.tsv`、`rule-sort.tsv`、`natural-compare.tsv`、`breakpoint-compare.tsv` 是完整的判定过程，不是源码索引。每个 `scope` 的行按 `(step, arm)` 升序求值，从第一行开始：

- 行的 `guard` 成立即命中。`-` 恒成立（`arm` 为 0，这一步只有这一行）；`else` 表示同一步里前面的行都没有命中；其余是源码里的条件原文。
- 命中后按 `kind` 处理：
  - `return`：函数返回 `result`。
  - `next`：不改状态，继续到 `exit`。
  - `set`：执行 `result`，继续到 `exit`。
  - `continue`：执行 `result`（没有则 `-`），回到最近的前面 `loop` 行。
  - `loop`：循环头。`guard` 成立就进入下一步（循环体），循环体结束后回到本行；不成立就继续到 `exit`。`for…of` 没有条件，`guard` 记整个循环头。
  - `value`：`||` 链的一个操作数，链值被赋值。`result` 为真时链结束，继续到 `exit`；为假时继续到下一步（链的下一个操作数）。
  - `yield`：同 `value`，但链值是函数的返回值。
- 没有命中任何行时接着看同一步的下一行；这一步的行用完时，继续到最后一行记的 `exit`。
- `exit` 是 step 编号、`back`（回到最近的前面 `loop` 行）或 `-`（函数结束）。

条件里的 `&&` / `||` 与结果里的 `??` 属于表达式本身，按原文保留；三元表达式拆成两行。`guard`、`result` 与 `source` 都是源码原文（`source` 换行写成 `\n`）。提取器核对每一行的 `source` 在钉住的源码里唯一出现、`guard` 与 `result` 在 `source` 里，并核对 scope 的区域内每一行含控制流关键字（`if` / `else` / `return` / `continue` / `while` / `for` / `?` / `||` / `&&`）的源码行都被某一行覆盖，所以表不会漏掉分支。

## 参考向量

`reference-vectors.tsv` 的每行是安装的运行时对一对输入的一次求值，`scope` / `key` / `arm` 指向判定表的一行；每条向量各自在全新的设计系统上求值。生成器核对判定表的每一行至少有一条向量、每条向量都指向存在的行，并核对 `variant-order.tsv` 与运行时的变体注册表逐行一致。输入与 `expected` 的编码：

| scope | `a` / `z` | `expected` |
|---|---|---|
| `compare`、`breakpoint-compare` | 变体描述 | `Variants.compare` 的符号 |
| `breakpoint-variants` | 变体描述 | 注册表里该组比较函数的符号 |
| `natural-compare`、`rule-sort` | 类名 | `getClassOrder` 的先后符号 |
| `variant-mask` | 类名；单类向量 `z` 为 `-` | 先后符号；单类向量是名次或 `null` |
| `property-sort` | 类名，`z` 为 `-` | `compileAstNodes` 的 `order=…;count=…` |
| `variant-rank` | 逗号分隔的候选；`z` 为 `@again` 表示不解析新候选再调用一次 | `getVariantOrder` 的名次（解析不出变体的记 `-`）；`@again` 时是 `same` |

变体描述：`null`、`@same`（与 `a` 同一个对象）、`fnull(root)`（值为 null 的功能变体）、`fnamed(root,value)`（两个内容相同的不同对象），其余按 `parseVariant` 的变体原文解析。为了到达核心类名到不了的分支，每个设计系统额外注册两个与 `hover` 同序的自定义变体（`zz-alpha`、`zz-beta`）和几个自定义工具（`probe-*`）；求值全部由安装的运行时完成。

`natural-compare` 与 `rule-sort` 的向量在求值前核对隔离条件：前者的两个类名没有变体、属性顺序与声明条数相同；后者按 key 核对变体名次集合、属性顺序数组与声明条数，只有被测的那一键不同。

## 重新生成

```sh
python -I crates/tailwind/data/extract_tables.py --ref <tailwindcss 克隆> --out crates/tailwind/data
python -I crates/tailwind/data/extract_tables.py --ref <tailwindcss 克隆> --out crates/tailwind/data --check
cd <tools> && node <repo>/crates/tailwind/data/extract_vectors.mjs --tools <tools> --out <repo>/crates/tailwind/data [--check]
node crates/tailwind/data/extract_utility_vectors.mjs --tools <tools> --out crates/tailwind/data [--check]
node crates/tailwind/data/extract_variant_vectors.mjs --tools <tools> --out crates/tailwind/data [--check]
```

`<tools>` 是仓库与参考克隆之外、装有 `tailwindcss@4.3.5` 的目录。`--check` 只比对、不写文件，任何差异以非零状态退出并打印第一处不同的行。脚本不是测试：测试只断言表自身的内部不变量（摘要、序号连续、判定表结构、向量覆盖），由 `crates/tailwind/src/tables.rs` 的测试模块执行。

## 许可

表的内容取自 Tailwind CSS（MIT），许可全文见 `../LICENSE-tailwindcss`。
