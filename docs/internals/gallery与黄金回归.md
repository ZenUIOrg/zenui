# Gallery 与黄金回归

本页是 `zenui-gallery` 验证应用、确定性离屏绘制记录矩阵、黄金更新策略与证据边界的 canonical home。页面与绘制记录的实现位于 `crates/gallery/`；测试层预算与执行规则见[测试架构](测试架构.md)，主题与 token 语义见[设计 token 与主题](token与主题.md)。

`zenui-gallery` 不属于公共 SDK 面，也不发布。它把组件、主题、方向、文本缩放与状态组合成十四个页面，离屏与可见 gallery 挂载同一份实现。

## 页面

| 页面 | 覆盖 |
| --- | --- |
| actions | `Button` 的 primary/secondary/ghost/destructive 变体与三档尺寸、`IconButton`、`ToggleButton`、`Link`、access key、禁用/loading 与表单提交 |
| forms | `SearchInput`、`TextField`、`PasswordInput`、`NumberInput`、`Field` 组合、required/invalid/禁用/只读、`Checkbox` 三态、`Switch`、`RadioGroup`、`Textarea` 与提交；`Form` 字段登记、`FilePicker` 静态度量（无宿主 presenter）与 `DropZone` 静态度量（未绑定窗口） |
| overlays | 顶部翻转的无箭头 tooltip、四向带箭头的锚定 tooltip、交互 `HoverCard`、禁用触发器、初始打开的 `Dialog` 与从对话框内打开的 `AlertDialog`；tooltip 与 hover card 初始关闭，悬停或聚焦后按延迟打开；模态背景 inert、Tab 陷阱与确认/取消在页面单元测试与组件测试中验证 |
| panels | 打开的模态 `Sheet`、左侧非模态 `Drawer` 与 sheet 内打开的 `Popconfirm`；边缘锚定、滑入起始帧、焦点与页面交互在组件与公共测试宿主中验证 |
| navigation | `Breadcrumb` 的完整与折叠路径、`Tabs`、`Accordion`、`Collapsible`、`DropdownMenu` 与默认打开的 `Popover` |
| feedback | status/alert 实时区域、四种 `Alert` 变体、`Meter` 阈值测量、`Kbd` 与 `VisuallyHidden`、`ToastHost` 队列（页内按钮入队成功与危险 toast）、确定/不确定 `Progress`、`Spinner`、`Separator`、`Badge`、`Avatar`、`Skeleton` 与空状态 |
| display | 排版阶梯、阴影/圆角卡片、9 个内建图标、`Image` 的 fit/圆角/加载/失败行与 `Avatar` 的首字母/图像/加载/失败行、边框/焦点环、绘制变换与组件层 `Label` |
| data | 基础表格（吸顶表头、窗口化正文行、斑马纹、选中与禁用行）、table/row/cell 角色、数据列表、截断、组件层 `Badge`；`ScrollView` 固定高度视口、覆盖式滚动条与裁剪 |
| states | disabled、read-only、loading、invalid 与选中/按下状态的静态矩阵；`DataGrid` 的禁用/只读/加载行、Select 与单选/多选/禁用 listbox、`SegmentedControl`、`Toolbar`、`Pagination`、`Slider`/`RangeSlider`、Calendar/DatePicker、单选与可勾选多选 `Tree`、`RangeCalendar`、`DateRangePicker`/`TimePicker`、组合框与建议列表、`Textarea` 的无效/只读行，以及 `ResizableSplit`/`DragReorder` 的静态行；loading 是禁用动作与进度的组合，SDK 没有独立 loading 语义 |
| themes | 全部 24 个颜色角色的色带与名称清单、文本角色 |
| rtl | 逻辑对齐、行序、`mirror-rtl` 方向性图标、`Button` 图标位置与 `Tabs` 标签条；矩阵同时渲染 LTR 与 RTL |
| text-scale | `px` 与 `em` 的差异、`TextField` 与 `Checkbox`；矩阵同时渲染 100% 与 150% 文本缩放 |
| high-contrast | 边框、焦点环与对比样本，以及 `Button`/`Checkbox`/`TextField` 的高对比度取值；高对比度单元使用固定样例系统配色 |
| commands | 打开的命令面板、分组标签、快捷键列、禁用行与最近命令高亮 |

可见 gallery 初始停在 `Actions` 页，并提供页面导航与 light/dark 外观切换；页面内的按钮、输入、复选框与浮层都可交互。长页面在可见外壳中放进一个 `ScrollView`，全部行都能滚动到达；离屏矩阵直接挂载页面组件，不受外壳滚动影响。可见窗口只用于人工检查，不进入自动门禁。

```sh,ignore
cargo run -p zenui-gallery --locked --bin zenui-gallery
```

## 离屏管线

每个矩阵单元在 headless `Runtime` 中挂载页面，读取已提交的 `PresentationSnapshot`，再用固定视口构建 `Scene`：

- 字体只来自随 crate 分发的 Tuffy 字节，系统回退关闭；不同机器的系统字体集合不影响字形或换行。
- 图像来自固定像素缓冲的棋盘资产；不读取文件、网络或图像解码器。
- 高对比度使用固定 `HighContrastColors` 样例；真实宿主采样系统颜色，离屏矩阵不依赖当前系统设置。
- 场景环境固定减少动态、环境代际与空的交互路径；矩阵不推进帧时钟，也不读取系统时间。
- 页面通过公开 facade 挂载；场景构建只经 `zenui-render` 的公共类型，不初始化 GPU、不创建原生窗口。

绘制记录由 `zenui_render::Scene` 的公共输出投影而成：可见元素的绘制顺序、物理矩形/裁剪、解析样式、字形 run、图标与图像身份、装饰、滚动容器与滚动条，加上场景派生的调色板。投影不包含 `NodeId`、字体句柄内部 id、指针地址或任何时钟读数；结构位置使用快照路径。

不在 gallery 里再维护一份 CPU 光栅器：产品绘制编码的目标是 GPU strip 场景，`vello_cpu` 不能直接重放这份编码；复制一套 CPU 编码器会让回归目标与产品编码器分叉。绘制记录直接比较产品编码的输入，跨机器稳定；光栅与抗锯齿的正确性仍由 `zenui-render` 的 CPU 探针与 GPU smoke 负责。

## 黄金矩阵

基础矩阵对每个页面渲染 light、dark、高对比度三种主题 × 100%、150% 两种窗口缩放，共 6 个单元。页面级扩展：

| 页面 | 额外单元 |
| --- | --- |
| rtl | 同样的 3×2 组合再以 RTL 渲染一次 |
| text-scale | 同样的 3×2 组合再以 150% 文本缩放渲染一次 |
| actions | light/100 下分别悬停次要按钮、按下主按钮各一个单元 |
| forms | light/100 下聚焦 `Email` 字段，覆盖 caret 与焦点几何 |
| overlays | light/100 下点击对话框内的 `Delete file`，覆盖嵌套 `AlertDialog` 的破坏性强调与堆叠模态层 |

因此矩阵共 100 个单元。方向、文本缩放与交互瞬态只扩展对应页面，不把全部组合相乘。交互单元按固定顺序应用：focus、click，再读取悬停/按下路径。

## 量化与容忍策略

黄金比较是精确文本比较；容忍只存在于投影的量化：

- 物理几何（矩形、裁剪、字形位置与前进、圆角、边框/轮廓/阴影/图标几何）按 1/4 逻辑像素取整。
- 比例（不透明度、缩放倍数、旋转）按 1/1000 取整。
- 颜色是 RGBA 字节；文本、图标名称与角色使用稳定名称；图像使用像素缓冲的 FNV-1a 哈希，图标使用路径命令的 FNV-1a 哈希。
- 字体身份由字节长度、集合索引与整份字体字节的 FNV-1a 哈希组成，不包含运行期句柄 id。

量化吸收平台数学库与浮点求和的末位差异；任何超出 0.125 逻辑像素或 0.001 比例的变化都必须显式更新黄金。黄金不使用模糊匹配，也不接受“差不多”的行。

## 更新与失败产物

测试只读仓库黄金；更新是显式命令：

```sh,run
cargo test -p zenui-gallery --locked
cargo run -p zenui-gallery --locked --bin update-goldens
```

更新命令重写全部页面黄金，并删除不再对应任何页面的孤儿文件。检查在以下情况失败：内容不同、黄金缺失、存在孤儿文件，或体积超预算。

失配时检查把失败产物写到 `target/gallery-artifacts/`（尊重 `CARGO_TARGET_DIR`）：

- `<page>.actual.golden`：本次生成的完整记录；
- `<page>.diff.txt`：首个差异行、前后各两行上下文与总行数。

预算：全部黄金不超过 4 MiB，单个文件不超过 1 MiB；当前约 4.0 MiB。黄金文件不进入 `docs/acceptance/evidence/`；它们是可重新生成的门禁输入，不是冻结的验收截图。

## 证据边界

绘制记录证明场景输出的稳定输入：布局几何、解析后的样式与颜色、文本整形结果（字体身份、字号、字形 id 与位置）、图标/图像身份、装饰、滚动几何与主题调色板在主题、DPI、方向与文本缩放组合下不漂移。每个单元记录的是 960×720 逻辑视口内可见的绘制记录；页面在视口之外的行仍由可见 gallery 的滚动外壳承载，不在该单元的黄金里，也不影响元素身份或布局测试。

它不证明：

- GPU 光栅化、抗锯齿、着色器与设备差异；这些由 `zenui-render` 的 CPU 探针、GPU 测试与 Windows 隐藏宿主 smoke 覆盖。
- 真实窗口、系统字体回退、第三方输入法、Narrator/Inspect 或可见 DPI 矩阵；这些仍按人工验收执行。
- 编码器自身的像素正确性（例如路径填充、描边与抗锯齿）。绘制记录只比较编码输入；编码器行为由 render 的场景与 GPU 测试负责。
- 未通过公共 API 暴露的逐边边框宽度等内部解析字段。gallery 页面使用统一的边框宽度，记录中以 `border-width=auto` 表示“沿用 intrinsic 或逐边声明”；逐边行为由 render 场景测试覆盖。

## CI 与预算

`cargo test --workspace --locked` 在 Linux 与 macOS 的 workspace leg 中包含 gallery 的 `goldens` 目标；Windows 的 `windows-lint` 编译全部目标，Windows 宿主串行批次不变。gallery 层预算为 3 个顶层目标，当前占用 1 个（`crates/gallery/tests/goldens.rs`），登记在 `xtask/src/budgets.rs` 的 `TEST_TARGETS`。

只改 gallery 页面或黄金时仍需运行 `cargo fmt`、`cargo clippy`、`cargo test -p zenui-gallery --locked`、`check-architecture` 与 `check-docs`；矩阵本身不启动 GPU，因此不加入串行 GPU/UIA 批次。
