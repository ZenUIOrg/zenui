# 方向与 RTL

本页是方向、RTL 镜像与锚点逻辑侧的 canonical 页面。布局词汇、包含块与尺寸约束见[布局参考](布局参考.md)；方向如何进入场景构建与保留布局见[渲染与平台](../internals/渲染与平台.md)。本页只描述当前行为。

## 环境输入

`Direction` 定义在 `zenui::style`，取值 `Ltr`（默认）与 `Rtl`。窗口/应用级环境方向作为根元素的初始方向进入级联，同时驱动布局、对齐、滚动条侧、文本对齐、锚点逻辑侧与方向性图形镜像，组件不自行翻转布局；在此基础上，任意元素还可通过 CSS `direction: ltr | rtl`（继承属性）在局部子树内覆写有效方向（见下文“元素级 CSS `direction`”）。把逻辑值映射到物理轨道的组件在选项里接收同一方向，调用方负责与环境保持一致（见下文“滑块方向”）。

| 入口 | 行为 |
| --- | --- |
| `SceneEnv::with_direction` / `SceneEnv::direction`（`zenui-render`） | 场景构建的窗口环境 |
| `HostConfig::with_direction`（`zenui-windows`） | 启动时显式指定方向；可见宿主未指定时按用户默认 UI 语言采样，隐藏宿主默认 LTR |
| `Host::set_direction` / `Host::direction`（`zenui-windows`） | 运行中切换方向；推进每个窗口的环境代际并请求重绘 |
| `TestHost::set_direction` / `TestHost::direction`（`zenui-test`） | 公共测试宿主注入方向 |

系统默认方向按用户默认 UI 语言的主语言 ID 判断：阿拉伯语、希伯来语、波斯语、乌尔都语、普什图语、信德语、维吾尔语、意第绪语、迪维希语、叙利亚语、克什米尔语、达里语与中库尔德语为 RTL，其余（含未知与中性语言）为 LTR。

```rust,ignore
use zenui::style::Direction;

// 场景环境（自定义渲染器或测试）。
let env = zenui_render::SceneEnv::default().with_direction(Direction::Rtl);

// Windows 宿主启动与运行时切换。
let config = zenui_windows::HostConfig::visible().with_direction(Direction::Rtl);
host.set_direction(Direction::Rtl);
```

窗口环境方向是整树布局输入：切换环境方向会丢弃场景缓存中的保留布局并全量重建，不改变快照 revision、Node ID、应用模型或滚动偏移。`Scene::direction()` 报告本次构建采用的环境方向。

### 元素级 CSS `direction`

任意元素可通过级联规则或 `style="direction: rtl"` / `style="direction: ltr"` 在局部子树内覆写方向；未声明时沿祖先链继承，根元素回退到 `SceneEnv::direction()`。元素级有效方向驱动该元素及其子树的布局流向、逻辑属性（`margin`/`padding`/`border`/`inset` 的行内起止边，以及按父级有效方向解析的 `float`/`clear`）、`text-start`/`text-end`、`object-start`/`object-end`、`rtl:-scale-x-100` 与 `slide-from`；`position: fixed` 的视口初始包含块仍保持窗口环境方向。元素级 `direction` 变化走保留级联的增量失效与局部重排，不触发整树全量重建。

### 滑块方向

把逻辑值映射到物理轨道的组件（[滑块组件](滑块组件.md)）需要一个显式方向选项：组件层没有窗口环境查询，选项决定键盘左右键的增减与指针位置到值的映射，而可见行顺序仍由布局方向自动镜像。应用必须让选项与环境方向一致；不一致时布局镜像与值映射会互相矛盾。

## 布局

- flex 行的主轴随方向反转：`flex-row` 的第一个子项在 LTR 落在左边，在 RTL 落在右边；列容器的交叉轴同样按行内方向对齐。
- `self-start`、`self-end` 是交叉轴逻辑边。列容器中，RTL 的 `self-start` 是右缘、`self-end` 是左缘。
- `items-center`、`justify-between` 等对称对齐不受方向影响；只改方向的 `flex-row` 不改变内建间距。
- 显式物理边不翻转：`left`/`right` 的 inset 在两种方向下指向同一侧。

## 文本对齐

图像 class 的 `object-start`/`object-end` 同样按元素有效方向解析水平放置，`object-left`/`object-right` 保持物理边；fit 与垂直放置不随方向改变（[图像](图像.md)）。

文本 class 提供 `text-start`、`text-left`、`text-center`、`text-right`、`text-end`。`text-start`/`text-end` 按元素有效方向（窗口环境方向或继承的 CSS `direction`）解析：LTR 中分别是左/右，RTL 中分别是右/左；`text-left`/`text-right` 始终是物理边。未声明时的默认对齐等于 `text-start`。

方向只决定文本行在文本盒内的对齐边；文本自身的 bidi 顺序、字形整形与断行仍由 Parley 处理，阿拉伯文/希伯来文与混排文本不会因为界面方向被重新排序。`ResolvedStyle::text_align()` 报告场景解析后的物理对齐。截断与行数限制在两种方向下使用同一份行几何：省略号跟随最后一条可见行的视觉末端，caret 与 UIA 偏移仍按源文本字符计算；完整映射见[文本排版参考](文本排版参考.md)。

## 滚动条

根滚动条覆盖在视口的行内末端：LTR 在右缘，RTL 在左缘。轨道宽度、thumb 最小高度、滚动偏移的夹取与拖动命中几何在两种方向下相同；`Scene::scrollbar()` 返回同一份供绘制与宿主命中使用的几何。

## 锚点 side 与对齐

overlay 的锚点放置使用逻辑词汇（`zenui_render`）：

| 类型 | 取值 | 解析 |
| --- | --- | --- |
| `AnchorSide` | `Top`、`Right`、`Bottom`、`Left`、`Start`、`End` | `resolve(Direction)` 返回 `PhysicalSide`；`Start`/`End` 在 LTR 是左/右，在 RTL 是右/左，物理边原样返回 |
| `AnchorAlign` | `Start`、`Center`、`End` | `resolve(side, Direction)` 返回 `PhysicalAlign`；顶部/底部 side 沿水平轴对齐，`Start`/`End` 随方向翻转；左侧/右侧 side 沿垂直轴对齐，`Start` 是上方 |

```rust,ignore
use zenui_render::{AnchorAlign, AnchorSide, PhysicalAlign, PhysicalSide};
use zenui::style::Direction;

assert_eq!(AnchorSide::Start.resolve(Direction::Rtl), PhysicalSide::Right);
assert_eq!(
    AnchorAlign::Start.resolve(AnchorSide::Bottom, Direction::Rtl),
    PhysicalAlign::Right,
);
```

翻转、交叉轴 shift、视口 clamp 与最终 `ResolvedPlacement` 属于 overlay 放置本身；本页只定义逻辑 side/align 到物理边的映射。

边缘面板的 `Start`/`End` 使用同一套逻辑边语义，但由框架内的行布局解析，而不是锚点放置：`End` 在 LTR 靠右、在 RTL 靠左，`slide-from="end"` 也从对应的物理侧滑入。`Left`/`Right`/`Top`/`Bottom` 是物理边，两种方向下指向同一侧。

## 组件方向契约

组件层没有窗口环境查询，需要方向的组件把方向作为显式选项；应用必须让它与 `SceneEnv`/宿主的窗口方向一致。布局镜像仍由环境完成，选项只影响输入映射与物理边选择。

| 组件 | 方向来源 | RTL 下的行为 |
| --- | --- | --- |
| `Slider` | `SliderContextBuilder::direction` / `shadcn::Slider::direction` | 左右键增减、指针位置到值的映射与百分比 `inset-inline-start` 镜像；`Direction::Rtl` 时根容器同步发布 `dir="rtl"` |
| `ResizableSplit` | `SplitOptions::direction` | 水平分栏的键盘步进方向交换；指针比例由已提交矩形计算 |
| `RadioGroup` / `ToggleGroup` | `RadioGroupContextBuilder::direction` / `ToggleGroupContextBuilder::direction` | 左右方向键交换；Home/End 与上下键保持逻辑顺序 |
| `Tabs`/`SegmentedControl`/`Toolbar` | `TabsOptions`/`SegmentedOptions`/`ToolbarOptions` 的方向 | 左右方向键交换，成员声明顺序不变 |
| `Menu`/`DropdownMenu` | `MenuOptions`/`DropdownMenuOptions::direction` | 左右键打开/关闭子菜单的方向交换；子菜单贴物理行尾，方向性箭头镜像 |
| `Tree` | `TreeOptions::direction` | `ArrowRight` 与 `ArrowLeft` 的展开/收起语义交换；行缩进是逻辑首子元素，方向性箭头镜像 |
| `Calendar`/`DatePicker` | `CalendarOptions`/`DatePickerOptions::direction` | 左右键按天移动的方向交换；周/月布局由 locale 与布局方向决定 |
| `Popover`/`Popconfirm` | 无方向选项；`side` 支持物理边与逻辑边（`start`/`end`/`inline-start`/`inline-end`），`align` 是逻辑对齐 | 物理 side 固定在声明物理侧，物理左右箭头用物理 inset 且不镜像；逻辑 side 与竖直边的 `align`（`start`/`end`）随环境方向翻转，逻辑行内边箭头用 `self-start`/`self-end` 与 `rtl:-scale-x-100` 自动翻转靠边侧与箭头朝向 |
| `ToastHost` | `ToastOptions::direction` | 角位名是物理方向；选项把左/右角映射到逻辑 `start`/`end`，RTL 下物理角不变 |
| `Pagination` | 无方向选项 | 首/上一页/下一页/末页的方向性图标带 `IconFlags::RTL_MIRROR`，RTL 下经 `should_auto_mirror_icon` 自动指向阅读方向 |
| `Table` | 无方向选项 | 列的 `Start`/`End` 对齐随环境翻转；显式 `Left`/`Right` 保持物理边 |
| `DataGrid` | `DataGridOptions::direction` | `Start`/`End` 对齐随环境翻转；方向键、列宽调整、固定列重排与水平列窗口推进在 RTL 下镜像 |

可见交互 gallery 可通过 `cargo run -p zenui-gallery --locked --bin zenui-gallery -- --rtl` 以原生 RTL 方向启动图标工作台（配合页内方向预览）；其余组件的方向键盘矩阵与场景/像素验证由组件入口测试、scene/GPU 用例与 test host 用例覆盖（见下方验证列表）。

## 方向性图标

方向性图标由元数据标记 `IconFlags::RTL_MIRROR`（涵盖 `zenui::icons::*` 中全部方向性箭头、翻页、外链、登录/登出、侧栏等字形，以及 `icon_svg!`/`icon_file!` 显式声明 `rtl_mirror = true` 的自定义图标）。场景与渲染管线共享单源判定 `should_auto_mirror_icon`：在元素有效方向为 `Direction::Rtl`、世界变换行列式 `world_matrix_det > 0.0`、自身局部变换为单位阵或 `transform-origin` 为默认中心且未设置 `mirror={false}` 时自动沿元素水平中心镜像，不改变布局、测量或文本 run；需要保持物理朝向的图标（如固定物理侧浮层箭头）声明 `mirror={false}` 即可显式关闭。图标集、自定义注册与辅助功能语义见[图标](图标.md)。

## 验收

- `crates/render/tests/scene/layout.rs`：LTR/RTL 行顺序、`self-start`/`self-end`、文本 start/end 与物理 left/right、滚动条侧、方向切换的全量重排、锚点六种 side 与对齐。
- `crates/render/tests/scene/icons.rs` 与 `crates/render/tests/gpu.rs`：方向性图标（`chevron-left`、`chevron-right`、`arrow-right`、`panel-left`）的 `IconFlags::RTL_MIRROR` 自动镜像、`mirror={false}` 显式关闭、叠加 `rtl:-scale-x-100` 单次翻转（不双重抵消）及未标记图标不镜像的几何与像素回归。
- `crates/render/tests/scene/images.rs`：`object-start`/`object-end` 在 LTR/RTL 中落到相反物理边，`object-left`/`object-right` 不翻转。
- `crates/render/src/scene/placement.rs`：逻辑 side/align 的单元测试。
- `crates/sdk-tests/tests/test_host/scene.rs`：测试宿主切换方向后场景与滚动条镜像。
- `crates/sdk-tests/tests/test_host/sheet.rs` 与 `crates/render/tests/scene/motion.rs`：Sheet/Drawer 的逻辑边贴靠与 `slide-from` 滑动方向在 LTR/RTL 下解析到相反物理侧。
- `crates/sdk-tests/tests/test_host/popover_toast.rs`：右侧 popover 的箭头在 RTL 下仍贴物理左缘；`BottomRight` toast 在 RTL 下仍落在物理右下角。
- `crates/zenui/tests/ui/tree.rs`：`TreeOptions::direction(Rtl)` 交换左右键的展开/收起语义。
- `crates/zenui/tests/ui/navigation/`、`selection_controls.rs` 与 `slider.rs`：tabs/segmented/toolbar/menu/radio/slider 的方向键矩阵与管理顺序。
- `crates/windows/src/host/tests/preferences.rs`：语言 ID 到方向的映射，注入方向的隐藏宿主场景与运行时切换。
- `crates/render/examples/rtl_gallery.rs` 打印同一 gallery 的 LTR/RTL 几何；`crates/render/examples/icon_gallery.rs` 打印代表性 Lucide 图标与自定义 `app-mark` 在两种方向下的放置与 `rtl_mirror` 镜像状态；`crates/windows/examples/rtl_todo.rs` 在真实宿主以 RTL 运行共享 Todo 组件树。

```sh,run
cargo test -p zenui-render --test scene --locked
cargo test -p zenui-sdk-tests --test test_host --locked
cargo run -p zenui-render --example rtl_gallery --locked
cargo run -p zenui-render --example icon_gallery --locked
```
