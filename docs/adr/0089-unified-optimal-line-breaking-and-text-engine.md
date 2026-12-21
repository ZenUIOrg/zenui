---
status: accepted
date: 2026-12-21
---

# 统一最优断行引擎与 S08 文本排版扩展

## 背景

在 S01–S07 完成后，`CapabilityMatrix::CURRENT` 仍对 12 项文本排版属性与若干扩展值维持 `Deferred("S08")` 门禁：

- `text-wrap-style`（`balance`、`pretty`、`stable`）、`text-align: justify`、`text-overflow: "<string>"`；
- `white-space-collapse` 与 `white-space` 完整折叠/换行组合（`pre`、`pre-line`、`pre-wrap`、`break-spaces`）、`tab-size`、`text-indent`（含 `hanging` / `each-line`）、`word-spacing`；
- `text-transform`（`uppercase`、`lowercase`、`capitalize`、`full-width`、`full-size-kana`）、`hyphens`（`none` / `manual` / `auto`）；
- `font` 简写（含系统字体关键字）、`font-variant-caps`、`font-feature-settings`、`font-variation-settings` 与 `-webkit-font-smoothing`。

同时，文本扩展面临三类结构性约束：

1. **最优断行不能以多次 HarfRust 重整形或破坏对齐/编辑语义为代价**：朴素宽度二分搜索对每次试探重跑完整布局，无法直接表达 `pretty` 的孤儿末行与连字符阶梯惩罚，且容易造成 `center`/`right`/`justify` 盒宽漂移或 `measure()` 与 `emit()` 的宽度失配。
2. **显示文本变换不能破坏编辑与无障碍源偏移空间**：空白折叠、1-to-N 大小写映射（如 `"ß" -> "SS"`）、制表位列对齐、断行连字符注入与自定义截断串都会使送入 Parley 的显示文本与原始源文本长度不同；若缺乏统一双向映射，caret、selection、词区间与 UIA UTF-16 偏移会产生错位或幻影停靠点。
3. **固定内存与兼容性边界**：`ComputedStyle` 必须维持 `<= 1,024 B` 尺寸预算；`zenui-tailwind` 对 `-webkit-hyphens` 与 `-moz-osx-font-smoothing` 的处理必须遵循 [ADR-0086](0086-css-compatibility-boundary-and-verification-profile.md) 边界，仅允许 Tailwind 官方工具与标准属性成对发出的伴生前缀，不向用户开放独立未支持前缀属性。

## 决策

在严格遵守 [ADR-0075](0075-box-model-and-css-defaults.md) 与 [ADR-0086](0086-css-compatibility-boundary-and-verification-profile.md) 的前提下，确立以下四项实现架构决策：

### 1. 统一最优断行引擎（单次整形 + 机会图 + 有界 Knuth-Plass DP）

- **零重整形机会图**：对每个段落只执行一次 HarfRust 整形；常规贪心路径（`auto`/`stable`）零额外成本。仅当 `text-wrap-style` 为 `balance` 或 `pretty` 且贪心产生多行（无紧急词内断裂、无尾悬空换行）时，以 `break_all_lines(Some(0.0))` 零重整形提取合法常规/显式断点单元（并将 `BreakReason::Emergency` 碎片合并回所属词），构造前缀和表实现 `O(1)` 区间行宽查询。
- **统一有界 DP**：
  - `balance`：在 `2 <= N <= 10`（对齐浏览器 10 行上限）且单元数 `M <= 256` 内执行固定行数 `N` 的方差最小化 DP，逐行计入 `text-indent`（含 `hanging`/`each-line`），对平局施加微弱上宽下窄偏置；超过上限优雅回退贪心。
  - `pretty`：`M <= 512` 执行全段有界 Knuth-Plass DP，`M > 512` 固定前段贪心行仅优化尾窗 6 行；联合惩罚行尾参差、相邻行宽锯齿、孤儿/短尾末行与行尾连字符及连续连字符阶梯，硬保证最终行数不超过贪心基准。
  - `stable`：沿用前缀稳定贪心断行，保证编辑期间前序行零回溯抖动。
- **无损提交与宽度不变式**：DP 选定的逐行字符数经 `BreakLines::break_next_with_length` 与 `set_prior_line_width(container_width)` 直接提交回原生 `parley::Layout<()>`，原生保留 `center`/`right`/`justify`、bidi、caret、selection 与装饰线；提交前后校验行数、总字符数与宽度边界，异常时安全回退贪心。`TextShaper::measure()` 遵循 CSS Text 4 宽度不变式，`balance`/`pretty` 多行盒不回缩内在测量宽度，消除 `measure()` 与 `emit()` 的宽度漂移。

### 2. 单源预处理管线与双向 `SourceMap`

- **模块化拆分**：`crates/render/src/text/` 按职责拆分为 `transform`（空白折叠、大小写/全角/假名变换、合成小型大写与 `SourceMap`）、`opentype`（OpenType 特性/变体轴合并与 `skrifa` GSUB `smcp`/`c2sc`/`pcap`/`c2pc` 探测）、`hyphen`（公开 `HyphenationProvider` trait、零 `unsafe` 纯 Rust 内置英文 Knuth-Liang 引擎与断行尾连字符注入）、`line_break`（机会图与统一 DP）、`shaped`（`ShapedText`、行几何与 glyph run 发射）和 `color`（彩色字形分类）。
- **源坐标不变式**：`SourceMap` 为无变换快路径提供零分配 `Identity` 变体，为折叠/1-to-N 变换/连字符注入提供单调映射表；caret、selection、词区间与 UIA 文本范围全部通过同一 `SourceMap` 折回源字符偏移，截断后缀、行尾插入连字符与制表位 `InlineBox` 绝不产生幻影偏移。
- **制表位与连字符**：保留态 `\t` 转为 `U+FFFC` 并绑定列对齐 `parley::InlineBox`（每 `\t` 对应 1 个原子 caret 停靠位且零幽灵字形），默认 `:root { tab-size: 4; white-space-collapse: collapse; }` 落入 `Origin::Base` preflight，`text-input { white-space-collapse: preserve; }` 落入 `Origin::Components`；`hyphens: auto` 优先使用 `TextAssets::with_hyphenation_provider` 注入的提供器，未配置时英文走内置纯 Rust Liang 引擎，未覆盖脚本按规范降级为 `manual`。

### 3. 紧凑计算值与 OpenType / 字体平滑链路

- **`ComputedStyle <= 1,024 B`**：自定义 `text-overflow` 串、`font-feature-settings` 与 `font-variation-settings` 均采用 `u16` 驻留句柄（`TextOverflowStringId`、`FontFeatureSettingsId`、`FontVariationSettingsId`），由驻留表持有规范化字符串与静态解析切片，移除 `NodeProps` / `Inherited` 上冗余的 `Option<Arc<str>>` 副本，使 `ComputedStyle` 维持在 1,000 B（低于 1,024 B 预算）。
- **OpenType 优先级与合成回退**：`font-variant-numeric` → `font-variant-caps` → `font-feature-settings` 按 CSS Fonts 4 顺序合并后送入 Parley `FontFeatures`；当字体 GSUB 表缺少原生 `smcp`/`c2sc`/`pcap`/`c2pc` 且作者未以 `"smcp" 0` 等显式关闭时，自动启用 `0.8×` 大写合成小型大写回退。
- **`-webkit-font-smoothing`**：`TextRun` 携带 `FontSmoothingVal` 并参与 `PartialEq` 与增量发射结构比较；绘制期 `auto` 启用 `glifo` 垂直 hinting + 灰阶抗锯齿，`antialiased` 关闭 hinting 保留灰阶抗锯齿，`none` 关闭 hinting 并对本次 `fill_glyphs` 临时设置 `vello_gpu::Scene::set_aliasing_threshold(Some(128))` 后立即复位为 `None`。
- **离屏负缩进与增量安全**：`expand_for_text_overflow_effects` 计入负 `text-indent` 外探量，保证边框盒离屏但首行负缩进探入视口的文本不被预整形剔除；`incremental_eq::text_style_layout_eq` 穷举解构全部 29 个 `TextStyle` 字段，确保任意 S08 属性变更都能精确触发重排/重绘。

### 4. Tailwind 伴生厂商前缀收敛规则

- `-webkit-hyphens` 与 `-moz-osx-font-smoothing` 在 `CapabilityMatrix::CURRENT` 中归类为 `Unsupported`，独立书写（如 `[-webkit-hyphens:auto]`、`[-moz-osx-font-smoothing:grayscale]` 或原始 CSS 声明）在编译与求值期均被显式拒绝。
- `zenui-tailwind` 仅在单条 Tailwind 4.3.5 工具产出的同一声明块内，当 `-webkit-hyphens` 与同值同 `!important` 的 `hyphens` 成对出现、或 `-moz-osx-font-smoothing` 与对应 `-webkit-font-smoothing`（`grayscale <-> antialiased`、`auto <-> auto`、同 `!important`）成对出现时，在 `CURRENT` 模式下剥离伴生前缀保留标准声明，从而让 `hyphens-*`、`antialiased` 与 `subpixel-antialiased` 全部零修改通过官方 Tailwind 4.3.5 语料。

## 后果

- **全部 `Deferred("S08")` 项清零**：S08 规划的 12 项文本排版属性与全部扩展值在 `CapabilityMatrix::CURRENT`、Tailwind 4.3.5 前端、级联求值、Parley 整形、Vello GPU 绘制、S07 增量发射与 UIA 投影上端到端闭合。
- **零外部重依赖与零 `unsafe`**：断词连字符与最优断行均为纯 Rust 实现，不引入额外 C/重词典依赖，不增加任何 `unsafe` 代码，同时保留 `TextAssets::with_hyphenation_provider` 扩展点供应用接入多语言词典。
- **性能与内存受控**：常规单行与 `auto`/`stable` 段落零 DP 开销；`balance` / `pretty` 单次整形且严格有界；`ComputedStyle` 体积净降 24 B 至 1,000 B。

## 考虑过的选项

- **用重复 `break_all_lines(Some(mid))` 宽度二分实现 `text-wrap: balance`**：每次试探重跑布局，无法支持 `pretty` 的孤儿与连字符阶梯联合代价，且会破坏 `center`/`justify` 行宽基线，拒绝。
- **引入外部全语言连字符词典 crate**：显著膨胀二进制体积并引入额外构建/数据依赖；采用内置纯 Rust 英文 Liang 引擎 + 公开 `HyphenationProvider` trait 兼顾开箱即用、零体积膨胀与多语言可扩展性。
- **在 `CapabilityMatrix::CURRENT` 中直接放行 `-webkit-hyphens` / `-moz-osx-font-smoothing`**：会违反 [ADR-0086](0086-css-compatibility-boundary-and-verification-profile.md) 对非标准旧前缀的收敛边界并引入双源属性同步问题；在 Tailwind 前端按成对同值原则剥离伴生前缀，保持引擎核内单一标准属性真源。
