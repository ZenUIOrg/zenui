---
status: accepted
date: 2026-12-15
---

# 样式引擎 CSS 兼容性边界、参考验证档与收敛策略

## 背景

[ADR-0073](0073-style-engine-is-a-css-cascade.md)–[ADR-0076](0076-authoring-surfaces-and-css-text.md) 确立了 ZenUI 样式引擎的四阶段分离架构（parse / compose / resolve / animate）、钉死版本的 Tailwind CSS 4.3.5 级联顺序与受限生产作者面（`CapabilityMatrix::CURRENT`）。为核对仓库内的 Tailwind 4.3.5 参考语料（614 条 `corpus.json` + 29 条 `raw-css.json` + 3,755 条工具向量），引擎同时提供了参考档位 `CapabilityMatrix::FULL_CASCADE`。

在 S01 PR 2（级联、resolve 与 Tailwind 下沉）的持续收敛过程中，未对 `FULL_CASCADE` 书面封口引发了三类可测量的工程漂移：

1. **目标边界漂移为无界浏览器差分**：把原本用于语料核对的 `FULL_CASCADE` 当作通用 Chrome/Blink 浏览器兼容层，持续引入在 643 条语料与全部 Tailwind 4.3.5 工具表中均为零命中的浏览器长尾特性（如 CSS Values 5 `calc-size()`/`interpolate-size`、Appendix A 23 个废弃系统色、`-webkit-link`/`-webkit-activelink`、PWA/折叠屏/电视/印刷 `@media` 扩展、XML 命名空间选择器、BCP 47 `:lang()`、以及已被设计方案排除的 3D 变换属性），单 PR 代码膨胀至近十万行净增。
2. **规范与 Blink 私有怪癖缺少裁决规则**：在多处出现反复来回修改（例如词法溢出饱和 `f64::MAX` vs `f32::MAX`、OKLCH 消色阈值 W3C `4e-6` vs Blink `0.02`、`forced-colors` 非背景槽位 alpha、`:root` 暗色 `color: inherit`、`content: inherit`）。
3. **黑盒差分不可收敛与内部结构重复放大**：开放式浏览器黑盒探测在数学上对无限乘积空间（W3C 规范 × Blink 怪癖 × CSSOM 序列化 × AST 组合）具有非零常驻命中率；同时属性元数据与值文法分散在多张手工表与多轨解析器中，使得每次扩展 `FULL_CASCADE` 都同时放大 `CURRENT` 门禁绕过风险与维护成本。

另一方面，面向原生桌面框架与开源 Rust CSS 生态的技术调研也给出了清晰结论：

- 原生桌面框架遵循严格的边界二分：要么执行封闭、可判定的样式子集（GPUI、Slint、Flutter、Iced、NativeWind/Yoga、GTK4 CSS、Qt QSS），要么直接嵌入完整浏览器引擎（如同样使用 Taffy + Parley + Vello 的 Blitz 复用 Firefox 的 Stylo）。
- 成熟开源 Rust CSS crate 均不能直接替代 ZenUI 现有级联核心：`stylo` 属于 Gecko（不含 Blink 专有草案特性）、采用 MPL-2.0、引入近百依赖与 `TNode`/`TElement` DOM 适配层并破坏 `#![forbid(unsafe_code)]` / `Sheet: Copy` / `CapabilityMatrix::CURRENT` 编译期诊断；`lightningcss` 是构建期转译器，不含运行时级联与求值且凡含 `var(...)`（Tailwind v4 核心机制）即退化为 `Property::Unparsed`；`cssparser` + `selectors` 仅覆盖约 5% 的词法/选择器体量却引入 MPL-2.0 与 `!Send` `CowRcStr`。唯一值得在后续阶段定向评估复用的是已在 `Cargo.lock` 锁定且符合 `MIT OR Apache-2.0` + `#![forbid(unsafe_code)]` 的 Linebender `color`（用于 S06 动效 Oklab 插值与色域映射）。

## 决策

补充 [ADR-0073](0073-style-engine-is-a-css-cascade.md)、[ADR-0074](0074-cascade-order-follows-tailwind.md)、[ADR-0075](0075-box-model-and-css-defaults.md) 与 [ADR-0076](0076-authoring-surfaces-and-css-text.md)，正式确立 ZenUI 样式引擎的三层可判定兼容性契约、规范冲突裁决原则与长期收敛路线：

### 1. 三层可判定兼容性契约

| 层级 | 标识 | 契约边界 | 门禁性质 |
| --- | --- | --- | --- |
| **Tier-A：生产作者面** | `CapabilityMatrix::CURRENT`（随 S01–S10 渐进演进） | 封闭且可渲染：凡被 `CURRENT` 接受的属性、值、选择器与 at-rule，必须在当前阶段被布局/渲染器忠实消费；未到阶段的返回 `Deferred { step }`，永久排除的返回 `Unsupported` 与替代建议；严禁静默丢弃、运行期 `unimplemented!()` 或经 `FULL_CASCADE` 解析升级绕过 `CURRENT` 门禁。 | **硬阻断门禁** |
| **Tier-B：有界参考验证档** | `CapabilityMatrix::FULL_CASCADE` | 严格限定为三个封闭集合：（1）钉死版本 **Tailwind CSS 4.3.5** 的全部 1,201 工具键、88 个注册变体、127 个 `--tw-*` `@property`、`base.css` 及离线提取的静态/工具/变体参考向量；（2）仓库钉住的 614 条 `corpus.json` 与 29 条 `raw-css.json` 端到端级联语料；（3）S01–S10 路线图规划属性以及核心级联、DoS/栈安全、确定性 `Eq` 与零 panic 不变量。**不是通用浏览器 CSS 兼容契约。** | **硬阻断门禁** |
| **Tier-C：永久非目标（Out-of-Scope / N/A）** | 显式排除清单（见第 2 节） | 浏览器/文档/Web 专属能力或非桌面特性；不承诺兼容，不在 `CURRENT` 放行，不得以对标实时 Chrome 差异为由扩张 `FULL_CASCADE`。 | **非阻断（直接归档 N/A）** |

### 2. Tier-C 永久非目标清单

以下类别明确列为原生桌面非目标（与 [愿景](../product/愿景.md) 和 [样式引擎-方案](../design/样式引擎-方案.md) 保持一致）：

- **3D 变换与透视**：`perspective`、`perspective-origin`、`transform-style`、`backface-visibility` 在 `CURRENT` 下均为 `Unsupported`（不是 `Deferred`）；仅 2D 变换（含 `transform-box`）按 S03/S04 路线规划。
- **HTML 文档格式化与行内上下文**：`display: inline*` / IFC、CSS 表格格式化、多栏分页（`columns`/`break-*`）、HTML 列表标记与 Counter Styles 3 `symbols()`。
- **遗留/私有浏览器色**：CSS Color 4 Appendix A 23 个已弃用系统色（`ActiveBorder`、`ThreeDFace` 等）、`-webkit-link`、`-webkit-activelink` 及非标准供应商颜色关键词。
- **非桌面 `@media` / `@supports` 扩展**：PWA/折叠屏/电视/印刷媒体特征（`display-mode`、`device-posture`、`scan`、`monochrome`、`color-index`、`overflow-inline`/`overflow-block`、`speech`、`-webkit-device-pixel-ratio`）与 `@supports font-tech()`/`font-format()`（字体能力由 [ADR-0021](0021-text-assets-contract.md) `TextAssets` 显式校验）。
- **XML / HTML 文档选择器**：XML 命名空间选择器（`*|div`、`|div`、`[*|attr]`、`@namespace`）、BCP 47 `:lang()`、Shadow DOM（`:host`/`::slotted`）、浏览器历史/导航/自动填充/顶层伪类（`:visited`/`:link`/`:any-link`/`:target`/`:autofill`/`:popover-open`/`:modal`/`:fullscreen`/`:defined`）。
- **实验性或浏览器专用 CSSOM**：CSS Values 5 `calc-size()`、`interpolate-size`、非标准 `zoom`、滚动驱动时间线、用户自定义 `@layer`（作者面），以及仅服务 `getComputedStyle()` 文本逐字节保真的平行字符串存储。

### 3. 规范冲突裁决原则与审查停止规则

1. **W3C 规范优先于 Blink 私有怪癖**：在 Tier-A / Tier-B 范围内，遇到 W3C 规范与 Chrome/Blink 实现不一致时，默认遵循 W3C 规范与标准 IEEE-754 `f64` 精度（例如 OKLCH 消色阈值采用 W3C CSS Color 4 的 `4e-6` 而非 Blink 为 `f32` 噪声放宽的 `0.02`；`content: inherit` 遵循 W3C Cascading 4 而非 Blink `ApplyInheritContent` 缺陷；不输出非法 `rgb(NaN, NaN, NaN)`）。禁止复刻单浏览器 bug 或平台特定 1-ULP 舍入偏差。
2. **可执行的 PR 审查停止规则**：对样式引擎的任何复核发现，仅当同时满足以下任一条件时才构成阻断缺陷：
   - 破坏 Tier-A（`CapabilityMatrix::CURRENT` 正确性、诊断准确度或门禁隔离）；
   - 破坏 Tier-B（钉死版本 Tailwind 4.3.5 静态/工具/变体向量、614 条 `corpus.json`、29 条 `raw-css.json` 或 S01–S10 规划属性）；
   - 破坏级联主干、安全、DoS/栈深/驻留池上界、确定性 `Eq` 或零 panic 不变量；
   - 属于 Tier-A / Tier-B 范围内特性的明确 W3C 规范违背（非 Blink 私有怪癖）。
   超出上述范围的开放式实时 Chrome 差分探测一律记为 `Out-of-Scope (ADR-0086)`，不再触发新修复轮次。

### 4. 长期确定性收敛架构（S01 PR 3/4 与 S02+）

取代人工多轮黑盒差分，后续演进采用四项确定性收敛机制：

1. **Tailwind 4.3.5 机械闭环**：在既有静态表（889）、工具对标向量（3,755）与参考向量（135）之外，补齐离线变体下沉向量提取（覆盖 88/88 注册变体与任意变体模板），由 `cargo test` 离线机械验证零差异。
2. **单点属性元数据与单轨值解析 IR**：在 S02+ 将分散于十余个文件的手工属性表与三套平行值解析器（`capability*` / `decl_validate*` / `resolve_apply*`）逐步收敛为单点声明式元数据与单轨 `parse_property_value` IR；`zenui-tailwind` 冲突检测直接消费 `zenui-style` 真源，能力校验直接作用于下沉规范化结果。
3. **机读规范对账与离线 WPT 棘轮门禁**：当 S02–S09 扩展受支持 CSS 特性时，使用 W3C `@webref/css`（替代已弃用的 `mdn/data`）+ `@mdn/browser-compat-data`（Baseline 过滤）+ Chromium Blink JSON5 元数据表（`css_properties.json5`、`media_feature_names.json5`）执行一次性白盒对账；并以钉死版本的离线 WPT 非布局 `testharness` 样式/计算值向量配 `wpt_expectations.toml`（禁止 `PASS -> FAIL` 回归与陈旧 `XFAIL -> PASS`）作为有限可判定门禁。
4. **渲染热路径解耦与定向依赖复用**：S01 PR 3/4 将 `ComputedStyle` 接入 `zenui-render` 时，把紧凑定点渲染字段与仅服务语料比对的 CSSOM 文本格式化/旁路覆盖字段分离；S06 动效 Oklab 插值与色域映射定向评估复用已在 `Cargo.lock` 锁定的 Linebender `color`。

## 后果

- **立即终结无界差分发散**：PR #884 及后续样式 PR 获得清晰、可机械判定的退出条件，审查注意力回到 `CURRENT` 生产作者面、Tailwind 4.3.5 闭包、安全/DoS 与渲染集成。
- **不破坏既有回归资产**：已在 `FULL_CASCADE` 落地并通过测试的既有代码不在合入前做高风险大规模回滚；仅立即修正违背本 ADR 的显性分类错误（3D 属性 `Unsupported`）与安全门禁绕过（`CURRENT` 嵌套选择器解析不再升级为 `FullCascade`），将 `FULL_CASCADE` 旁路瘦身安排在 PR 3/4 渲染实测之后有序推进。
- **明确排除通用浏览器定位**：若未来 ZenUI 需要承载任意 HTML/Web 页面渲染，应另立独立方案评估嵌入外部浏览器样式引擎，而不在 `zenui-style` 核心中继续手写 Blink 长尾兼容。

## 考虑过的选项

- **继续无限轮次实时 Chrome 158 黑盒差分**：数学上对开放乘积空间永不收敛，近期 16 轮已有 >90% 投入消耗在零语料命中的浏览器长尾与 Spec-vs-Blink 来回震荡，直接拖慢 S01 PR 3/4 渲染主线。
- **立即全量替换为 `stylo`**：与 `MIT OR Apache-2.0`、`#![forbid(unsafe_code)]`、`Sheet: Copy`、`CapabilityMatrix::CURRENT` 编译期诊断和 Windows 编译速度严重冲突，且 Stylo 属 Gecko 而非 Blink，本身不支持 `calc-size()` 与类型化 `attr()`，无法消除 Chrome 差分。
- **用 `lightningcss` 或 `cssparser` + `selectors` 替换解析层**：`lightningcss` 在 Tailwind v4 普遍使用 `var()` 时退化为 `Property::Unparsed`，仍需自研第二套解析与全部运行时级联；`cssparser` + `selectors` 仅替换约 5% 生产代码却引入 MPL-2.0 与 `!Send` 摩擦，ROI 极低。
- **在 PR #884 合入前立即大规模删除已通过测试的 `FULL_CASCADE` 历史模块**：会制造新一轮数万行大 diff 与回归风险，不如先以本 ADR 锁死边界并干净落地 PR #884，待 PR 3/4 接通 `zenui-render` 获取真实内存与性能画像后再做定向隔离与瘦身。
