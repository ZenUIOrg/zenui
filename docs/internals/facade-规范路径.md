# facade 规范路径

`zenui`（`crates/zenui`）是只做 re-export 的薄 facade：没有实现逻辑，不链接 render、host 或 windows，保持 `#![forbid(unsafe_code)]`。应用依赖 `zenui` 时，公开路径由本页的规范路径定义；实现 crate 的模块布局变化不影响这些路径。crate 依赖图、模块归属与不变量见 [ARCHITECTURE.md](../../ARCHITECTURE.md)。

## 模块入口

facade 只有十类入口。除 `prelude` 是便利汇总外，每个公开类型只属于其中一个入口。

| 入口 | 内容 | 定义 crate |
|---|---|---|
| `zenui`（根） | runtime 发布的常用类型、宏函数（`view!`、`component`、`css!`、`recipe!`、`icon_svg!`、`icon_file!`），以及它与契约共享的词汇 | `zenui-runtime`、`zenui-view`、`zenui-core`、`zenui-macro` |
| `zenui::asset` | 零引擎图标/图像/字体/窗口图标资产词表与版本化注册表 | `zenui-asset` |
| `zenui::icons` | 官方 Lucide 零未用链接开销 `pub const IconGlyph` 常量集 | `zenui-icons-lucide` |
| `zenui::model` | 行模型、字段与过滤身份、事务词汇、行集 | `zenui-core` |
| `zenui::style` | CSS 级联引擎、设计 token、主题、动态样式值与类型化词汇登记 | `zenui-style` |
| `zenui::view` | 输入契约：挂载计划、事件载荷、`Read`、handler 与挂载错误 | `zenui-view` |
| `zenui::presentation` | 呈现输出契约：节点身份、快照、增量、文本编辑状态与语义关系 | `zenui-presentation` |
| `zenui::ui` | 组件层（由 `ui-*` / `ui-all` 按需启用）；行为层经 `zenui::ui::behavior`（`ui-behavior` / `ui-all`）暴露 | `zenui-ui`、`zenui-behavior` |
| `zenui::shadcn` | 皮肤层（由 `shadcn-*` / `shadcn-all` 按需启用）：配方数据与部件皮肤 | `zenui-shadcn` |
| `zenui::prelude` | 高频稳定类型与宏的便利子集 | facade 汇总 |

`zenui::ui` 与 `zenui::shadcn` 遵循 [ADR-0105](../adr/0105-vertical-component-isolation-and-single-source-shadcn-registry.md) 的 1:1 垂直组件隔离：`zenui` 默认 `default = []` 不拉入 `zenui-ui`、`zenui-shadcn` 与 `zenui-behavior`；应用可按组件粒度启用 `ui-<comp>` / `shadcn-<comp>`（例如 `shadcn-card` 零 `zenui-ui` / 零 `zenui-behavior`，`shadcn-button` 零 `zenui-behavior`），启用 `ui-all` / `shadcn-all` / `sdk-all` 获取全套组件，或运行宿主机 CLI `zenui add <comp> --style <preset>` 将所需皮肤源码拷贝到应用目录并只开启最小 `ui-*` 特性（彻底不依赖 `zenui-shadcn`）。

`zenui::ui` 转发内部 crate `zenui-ui` 的 crate 根；组件与行为 crate 自身是 `publish = false`、crate 级 `doc(hidden)` 的实现细节，不直接定义公共路径。`zenui::ui::behavior` 转发 `zenui-behavior`。

`zenui::shadcn` 转发内部 crate `zenui-shadcn` 的 crate 根（[ADR-0068](../adr/0068-shadcn-skin-crate-and-second-public-path.md)、[ADR-0105](../adr/0105-vertical-component-isolation-and-single-source-shadcn-registry.md)）。它是 facade 的第二条公共路径：组件与行为经 `zenui::ui`，皮肤经 `zenui::shadcn`。皮肤部件是组件，`view!` 的组件标签直接解析到 `zenui::shadcn` 的部件；皮肤类型不进入 `prelude`。

根路径按用途分三组：

- runtime 引擎类型：`Runtime`、`Signal`、`Memo`、`Once`、`Field`、`RowField`、`RowStoreField`、`RowStoreQuery`、`Owner`、`MountCx`、`ElementRef`、`ElementRefError`、`ElementAnchor`、`ScrollRequest`、`ScrollRequestKind`、`KeySelector`、`SetSelector`、`BitsetSelector`、窗口/会话/菜单/托盘/任务/文件对话框词汇，以及 `memo`、`once`、`signal`、`signal_in`、`key_selector`、`set_selector`、`hash_set_selector`、`bitset_selector`、`element_ref`、`element_ref_in`、`mount_cx`、`on_cleanup` 函数。
- runtime 与输入契约共享的词汇：`ActivationId`、`EventSource`、`EventTarget`、`Modifiers`、`WindowTarget`、`Phase`、`CreationError`、`FieldError`、`WriteError`。它们定义在 `zenui-view`，但由 runtime 的公开 API 直接返回或接收，因此在根固定。
- 核心词汇：`PanicInfo`。

`zenui::model` 转发 `zenui-core` 的 `model` 模块；`zenui::style` 转发整个 `zenui-style` crate。两者不增加或裁减成员。通用行 Store 的规范路径是 `zenui::model::Store`；prelude 中的 `RowStore` 是它的别名（原 Todo 专用 `Store`/`TodoId`/`TodoRow`/`Transaction`/`WriteOp`/`Filter` 已按 [ADR-0104](../adr/0104-generic-reactive-row-store-and-extract-todo-domain.md) 迁出运行时与 facade）。

## 宏契约

`view!`、`component`、`css!`、`recipe!`、`icon_svg!` 与 `icon_file!` 默认只生成 facade 路径：

- `::zenui::asset::*`：`icon_svg!` 与 `icon_file!` 在编译期解析 SVG 矢量图标为 Q8.8 字节码与右值提升的 `IconGlyph` 常量（支持以分号分隔的 `root = <path>;`、`name = "...";`、`rtl_mirror = true;` 选项前缀），宿主机 XML/SVG 解析依赖绝不进入目标二进制。

- `::zenui::view::*`：元素与属性构造函数、事件载荷、`ClassInput`、`IntoClass`、`PartContext`、`PartRenderer`、`MountPlan`、`MountError`、`StyleMountError`；`class` 属性按静态字面量下沉或动态表达式分别经 `PlanNode::with_caller_sheet` / `in_scope` 或 `PlanNode::with_class_input` 挂到节点；原始 `style="..."` 字面量、前置字面量 `style:<prop>="..."`（生成确定性 `StaticInlineDecls` 类型化静态 IR）与类型化/响应式 `style:*` 均进入 `StyleSet` 的 inline 原点；开放 `data:*` 属性降为 `attr("data-<suffix>", ...)`。intrinsic 上的 `ref={handle}` 降为 `intrinsic_element_with_ref`（直接构造用 `element_with_ref`），PascalCase 组件调用点上的 `ref={handle}`、`aria:*`、`data:*`、`on:*`、`style`/`style:*`、`tab-index`、`access-key` 与连字符 ARIA 关系经 `PartContext::apply_overrides_to` 透传到根元素；关系属性降为 `semantic_relation`，均不生成普通数据属性。
- `::zenui::style::*`：动态样式值（`Color`、`Length`、`Opacity`）、`token`/`theme` 与 `cascade` 下的 `Sheet`（含 `Sheet::interned_static_sheet`、`Sheet::scope_static_sheet` 及 `runtime-css` 下的 `Sheet::interned_compiled_blob`、`Sheet::scope_compiled_blob`、`Sheet::scope_css`、`Sheet::interned_lowered_class`）、`SheetRef`、`InlineDecl::from_static_decls_cached`、`InlineDecl::parse_css_cached`（及 `runtime-css` 下的 `InlineDecl::from_compiled_blob_cached`）与 `StyleSet`。
- 根函数 `::zenui::memo`、`::zenui::once`。
- 根类型 `::zenui::MountError`、`::zenui::MountResult`、`::zenui::MountPlan`。

默认配置下，前三组路径就是规范路径。`MountError`、`MountResult`、`MountPlan` 的规范路径在 `zenui::view`，根上的同名项是宏输出冻结的别名；宏仍同时生成 `::zenui::view::MountPlan`，两处指向同一类型。这三个根别名是当前唯一的重复路径，删除它们需要同时修改宏展开与全部编译失败快照。

`css!` 只允许作为 `#[component]` 函数体里的语句：`#[component]` 收集函数体里的 `css!` 块，经 `zenui-css::lexer::tokens_to_css` 重建 CSS 原文并由 `CompiledSheet::parse_css` 按 `CapabilityMatrix::CURRENT` 校验后生成确定性 `StaticSheet`（`ZCT1`）静态 IR 常量，合成 `::zenui::style::cascade::Sheet::scope_static_sheet`（携带 hooks、`&'static StaticSheet` 与 `&'static OnceLock<CompiledSheet>`，运行期零样式表解析器，在首次水合时执行 Phase 1 结构与 `CapabilityMatrix::CURRENT` 单源门禁核验后再原子提交至全局驻留池）的组件级 `static`，并给函数体语句与表达式里的每个 `view!` 注入 `scope = <static>;` 前缀（嵌在其它宏 token 树与属性 token 树里的也算）；`css!` 出现在其它位置时展开成编译错误，语句上带属性、或被带属性的语句或表达式包住，也是编译错误。嵌套 item（`fn`、`impl`、`const`、`static`、`mod` …）与 `macro_rules!` 定义体里的 `view!` 拿不到组件的作用域表，等同于写在组件之外的 `view!`；嵌在其它宏 token 树里、能交给 syn 的 item 解析器识别成 item 的 token 段也是这样，token 树里的 item 由 syn 的 item 解析器识别。注入是文本级的：item 位置的宏调用（`item! { … }`）在 token 层看不出它展开成什么，它捕获的 token 里的 `view!` 照样拿到作用域表，把捕获的 token 展开成嵌套 item 的宏因此会让其中的 `view!` 带着组件的作用域表；属性宏在 `#[component]` 之后才展开，它捕获的 token 里的 `view!` 同样拿到作用域表。`#[component]` 只重写它看得见的 token：包裹宏要把 `view!` 调用本身留在输入 token 里（`$($tokens:tt)*`），自己拼出 `view!` 调用的包裹宏展开出来的 `view!` 拿不到作用域表。藏在函数体里任何宏调用 token 树里的 `css!` 与属性自己的 token 树里的 `css!` 是编译错误，后者报位置诊断；语法树上的嵌套 item 不查，它自带作用域，嵌套的 `#[component]` 各自收集自己的块；token 树里的 item 不跳过，由宏在函数体里拼出带 `css!` 的嵌套 `#[component]` 也会被拒绝；`#[component]` 展开之后才由别的宏拼出来的 `css!` 语句也看不到，它展开时由 `css!` 自己报编译错误。带属性的外层报属性诊断：语法树上带属性的语句、表达式与 match 分支，以及 token 树里 `#[…]` 之后的第一个括号组，到 `;` 为止。`r#css!` 与 `css!`、`r#view!` 与 `view!` 各是同一个宏，按同样的规则处理。作用域表只作用于本组件创建的元素与子组件的根元素；子组件根元素上两张作用域表都在 components 原点，子组件自己的在前、父组件的在后，级联键的其余部分相同时父作用域胜出。

宏根可配置：`view!` 在模板前写 `root = <path>;`，`#[component]` 写 `#[component(root = <path>)]`；`r#root` 与 `root`、`r#scope` 与 `scope` 各是同一个名字，按同样的规则处理。`#[component]` 的参数可以标注 `#[optional]`，省略时取 `Default::default()`；参数上的其它属性是展开期错误。生成的 `view::*`、`style::*`、`memo`、`once`、`MountError`、`MountResult` 与 `MountPlan` 全部从该根出发；应用省略配置即可。内部 crate 不依赖 facade，使用 `root = ::zenui_runtime;`——runtime 的 crate 根 re-export 同一组契约类型（`view`、`style`、`memo`、`once` 与三个挂载类型），因此不需要 `extern crate … as zenui` 别名。根配置只接受路径；格式错误在展开期报错，快照在 `crates/zenui/tests/compile_fail/`。

## prelude

`zenui::prelude` 汇总常用类型（含 `IconGlyph`、`ImageHandle`、`WindowIcon`）、`component`/`css`/`icon_file`/`icon_svg`/`recipe`/`view` 宏与 `zenui::view` 模块，供 `use zenui::prelude::*;` 使用。它不承诺完整导出：新类型先进入规范路径，只有在高频且稳定后才加入 prelude。prelude 中的名字不定义规范路径，`RowStore` 是唯一改名导入。

## 已移除的转发

facade 不再转发 `zenui-runtime` 的实现模块：`dispatch`、`file_dialog`、`menu`、`owner`、`runtime`、`session`、`signal`、`store`、`task`、`tray`、`window`。这些模块属于 `zenui-runtime`（Tier 3），不是公共契约；它们的公开类型已按上表落在根或契约模块。`zenui::runtime::…`、`zenui::store::…` 等路径不再解析。

根上原有的重复转发也一并移除：`Appearance`/`NodeId`/`PresentationSnapshot` 等只保留 `zenui::presentation`，`Color`/`Length`/`em`/`px` 等只保留 `zenui::style`，`Row`/`RowId`/`RowSet` 等只保留 `zenui::model`，`Read`/`KeyEvent`/`MountPlan` 等只保留 `zenui::view`（`MountPlan`/`MountError`/`MountResult` 的根别名除外）。

## crate Tier

| Tier | crate | 定位 |
|---|---|---|
| 1（稳定） | `zenui`、`zenui-windows`、`zenui-macro`、`zenui-style`、`zenui-asset`、`zenui-icons-lucide` | SDK 公共面；提供 semver、文档与 prelude |
| 2（进阶入口） | `zenui-gpu`、`zenui-dx12`、`zenui-metal`、`zenui-vulkan`、`zenui-render`、`zenui-host`、`zenui-presentation`、`zenui-test`、`zenui-icons-lucide-catalog` | GPU 后端、自定义渲染器、宿主、公共测试宿主与可枚举图标目录的契约；semver，但演进更快 |
| 3（实现细节） | `zenui-core`、`zenui-view`、`zenui-runtime`、`zenui-behavior`、`zenui-ui`、`zenui-shadcn`、`zenui-css-ir`、`zenui-css-value-parse`、`zenui-css-parse`、`zenui-css`、`zenui-tailwind` | 通过 facade 使用；直接依赖不承诺路径稳定 |

Tier 2/3 的 crate 是 facade 的实现来源，不是 facade 的文档入口；`zenui-test` 是独立测试宿主，经 `zenui` facade 驱动同一个 `Runtime`，不加入 facade。1.0 之前全部 crate 保持 `publish = false`。

## 验证

facade 的依赖方向与规范路径由以下命令检查：

```text
cargo tree -p zenui --no-default-features --edges normal,no-proc-macro   # 裸目标侧零 ui/shadcn/behavior/css-parse/css/tailwind
cargo tree -p zenui --features shadcn-button --edges normal,no-proc-macro # 单引 Button 零 zenui-behavior
cargo doc -p zenui --no-default-features --no-deps
cargo doc -p zenui --features sdk-all --no-deps
cargo test -p zenui --test compile_fail
cargo test -p zenui-conformance
```
