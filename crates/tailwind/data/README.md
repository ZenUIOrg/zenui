# Tailwind 顺序表与主题表

本目录是 `zenui-tailwind` 的构建输入：十张 TSV 由 `extract_tables.py` 从钉住的 Tailwind CSS 4.3.5 源码（`tailwindlabs/tailwindcss` commit `30cfc528020405fb69c28d3904758c3cb0e4fd96`）提取，随仓库入库。`crates/tailwind/src/tables.rs` 在首次使用时解析它们。

## 表

| 文件 | 内容 | 来源 |
|---|---|---|
| `property-order.tsv` | 全局属性顺序：序号、属性、源码行 | `src/property-order.ts` |
| `variant-order.tsv` | 变体注册顺序：`Variants.set`/`group`/`nextOrder` 的 order、种类、名字、源码行、组与主题命名空间 | `src/variants.ts` |
| `variant-compare.tsv` | `Variants.compare` 的判定步骤 | `src/variants.ts` |
| `rule-sort.tsv` | 规则排序键：变体位掩码、属性顺序、声明条数、类名自然比较，以及 `--tw-sort` 的属性序号 | `src/design-system.ts`、`src/compile.ts` |
| `natural-compare.tsv` | 类名自然比较的判定步骤 | `src/utils/compare.ts` |
| `breakpoint-compare.tsv` | 断点与容器组内比较的判定步骤 | `src/utils/compare-breakpoints.ts` |
| `natural-compare-vectors.tsv` | `compare.test.ts` 的成对向量与排序向量 | `src/utils/compare.test.ts` |
| `class-order-vectors.tsv` | `sort.test.ts` 的 `getClassOrder` 期望顺序 | `src/sort.test.ts` |
| `theme.tsv` | 主题变量：块、名字、值、源码行 | `theme.css` |
| `preflight.tsv` | preflight 声明与是否被采用为 base 原点 | `preflight.css` |

每张表的表头记录 `table`、`source`、`commit`、`version`、`sha256`（来源文件的摘要）、可选的 `note` 与 `columns`；行按制表符分隔，单元格里的换行写成 `\n`。

## 重新生成

```sh
python -I crates/tailwind/data/extract_tables.py --ref <tailwindcss 克隆> --out crates/tailwind/data
python -I crates/tailwind/data/extract_tables.py --ref <tailwindcss 克隆> --out crates/tailwind/data --check
```

脚本先核对克隆的 HEAD 等于钉住的 commit；`--check` 只比对、不写文件，任何差异以非零状态退出并打印第一处不同的行。脚本不是测试：测试只断言表自身的内部不变量（来源行号递增、序号连续、向量与步骤齐全、表头一致），由 `crates/tailwind/src/tables.rs` 的测试模块执行。

## 许可

表的内容取自 Tailwind CSS（MIT），许可全文见 `../LICENSE-tailwindcss`。
