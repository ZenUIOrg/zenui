//! Gallery 页面清单。
//!
//! 随新能力与 `zenui-shadcn` 组件交付逐页扩展，按 `Foundations` / `Components` 分组组织。

mod alert;
mod aspect_ratio;
mod avatar;
mod badge;
mod button;
mod button_group;
mod card;
mod checkbox;
mod empty;
mod field;
mod icons;
mod input;
mod input_group;
mod item;
mod kbd;
mod label;
mod marker;
mod native_select;
mod progress;
mod radio_group;
mod separator;
mod skeleton;
mod slider;
mod spinner;
mod switch;
mod textarea;
mod toggle;
mod toggle_group;

pub(crate) use alert::AlertPage;
pub(crate) use aspect_ratio::AspectRatioPage;
pub(crate) use avatar::AvatarPage;
pub(crate) use badge::BadgePage;
pub(crate) use button::ButtonPage;
pub(crate) use button_group::ButtonGroupPage;
pub(crate) use card::CardPage;
pub(crate) use checkbox::CheckboxPage;
pub(crate) use empty::EmptyPage;
pub(crate) use field::FieldPage;
pub(crate) use icons::{IconCatalogStore, IconFilter, IconsPage, new_icon_catalog_store};
pub(crate) use input::InputPage;
pub(crate) use input_group::InputGroupPage;
pub(crate) use item::ItemPage;
pub(crate) use kbd::KbdPage;
pub(crate) use label::LabelPage;
pub(crate) use marker::MarkerPage;
pub(crate) use native_select::NativeSelectPage;
pub(crate) use progress::ProgressPage;
pub(crate) use radio_group::RadioGroupPage;
pub(crate) use separator::SeparatorPage;
pub(crate) use skeleton::SkeletonPage;
pub(crate) use slider::SliderPage;
pub(crate) use spinner::SpinnerPage;
pub(crate) use switch::SwitchPage;
pub(crate) use textarea::TextareaPage;
pub(crate) use toggle::TogglePage;
pub(crate) use toggle_group::ToggleGroupPage;

/// 统一组件工作台滚动壳层：外层独立承担 `overflow-y-auto`（避免定高 `flex-col`
/// 压扁内部 `overflow-hidden` 卡片），内层提供四周安全留白（`p-1` 保护 `focus-visible:ring-3`
/// 等外描边、`pe-4` 留足 16px 避开 12px 覆盖式滚动条并在 RTL 自动镜像、`pb-8` 留出底部呼吸空间）。
#[zenui::prelude::component]
pub(crate) fn GalleryPageScroll(
    children: zenui::prelude::Children,
) -> zenui::prelude::MountResult<zenui::prelude::MountPlan> {
    zenui::prelude::view! {
        <view class="w-full h-full overflow-y-auto bg-transparent">
            <view class="flex flex-col gap-6 p-1 pe-4 pb-8 bg-transparent">
                {children}
            </view>
        </view>
    }
}

/// 侧栏导航分组。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageSection {
    /// 设计基础能力（图标、排版、色板等）。
    Foundations,
    /// `zenui::shadcn` 组件工作台。
    Components,
}

impl PageSection {
    /// 侧栏分组显示标题。
    pub const fn title(self) -> &'static str {
        match self {
            Self::Foundations => "Foundations",
            Self::Components => "Components",
        }
    }
}

/// 一个可见 gallery 页面。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Page {
    /// 全部 113 个钉住版本官方 Lucide 24×24 图标、尺寸/描边/RTL 镜像与自定义 SVG 注册。
    #[default]
    Icons,
    /// `zenui::shadcn::Alert`（Default/Destructive、自动图标双列网格与 AlertAction）。
    Alert,
    /// `zenui::shadcn::AspectRatio`（`--ratio` 自定义属性驱动 `aspect-(--ratio)` 比例容器）。
    AspectRatio,
    /// `zenui::shadcn::Avatar`（Sm/Default/Lg、4 态加载切换、AvatarBadge 与 AvatarGroup）。
    Avatar,
    /// `zenui::shadcn::Badge`（6 变体、逻辑光学图标留白、aria-invalid 与多态链接）。
    Badge,
    /// `zenui::shadcn::Button`（6 变体 × 8 尺寸、状态矩阵、光学图标留白、表单与多态 `render`）。
    Button,
    /// `zenui::shadcn::ButtonGroup`（水平/垂直拼接、逻辑边去双边框、嵌套分组与分隔线）。
    ButtonGroup,
    /// `zenui::shadcn::Card`（Default/Sm 间距变量、7 部件组合与页眉动作网格）。
    Card,
    /// `zenui::shadcn::Checkbox`（三态勾选、全选父子联动与 peer-disabled 标签）。
    Checkbox,
    /// `zenui::shadcn::Empty`（6 部件空状态容器、Icon/Default 媒体槽与操作区）。
    Empty,
    /// `zenui::shadcn::Field`（10 部件表单结构、`@container/field-group` 响应式排版、整卡选择与动态去重 `FieldError`）。
    Field,
    /// `zenui::shadcn::Input`（单行受控输入、响应式密码掩码、字符上限与状态矩阵）。
    Input,
    /// `zenui::shadcn::InputGroup`（6 部件组合输入、行内/块级附着槽、`Kbd` 与内嵌按钮）。
    InputGroup,
    /// `zenui::shadcn::Item`（10 部件列表项、3 变体 × 3 尺寸、3 媒体槽与多态链接）。
    Item,
    /// `zenui::shadcn::Kbd` / `KbdGroup`（按键帽、组合与 tooltip 浮层反色）。
    Kbd,
    /// `zenui::shadcn::Label`（无障碍 `labelled-by`、布尔 `group-data-[disabled]` 与 `peer-disabled`）。
    Label,
    /// `zenui::shadcn::Marker`（Default / Separator 伪元素分割线 / Border 章节标题）。
    Marker,
    /// `zenui::shadcn::NativeSelect`（Default/Sm 下拉选择、OptGroup 分组、APG 键盘与首字键入）。
    NativeSelect,
    /// `zenui::shadcn::Progress`（确定值/不确定态、ProgressLabel/Value 与自定义轨道）。
    Progress,
    /// `zenui::shadcn::RadioGroup`（字符串键单选、方向键自动选择与禁用跳过）。
    RadioGroup,
    /// `zenui::shadcn::Separator`（水平/垂直 1px 分隔线、装饰模式与工具类覆写）。
    Separator,
    /// `zenui::shadcn::Skeleton`（脉冲占位、圆角/尺寸覆写与无障碍跳过）。
    Skeleton,
    /// `zenui::shadcn::Slider`（单值、多 thumb 范围最小间距、垂直轨道与百分比布局）。
    Slider,
    /// `zenui::shadcn::Spinner`（`loader-2` 旋转指示器、尺寸/色彩覆写与自定义 `render`）。
    Spinner,
    /// `zenui::shadcn::Switch`（Default/Sm 尺寸、LTR/RTL GPU 滑块平移动效与错误/禁用态）。
    Switch,
    /// `zenui::shadcn::Textarea`（多行文本域、`rows` 自动撑高、快捷键提交与状态矩阵）。
    Textarea,
    /// `zenui::shadcn::Toggle`（Default/Outline 变体 × Sm/Default/Lg 尺寸与软禁用）。
    Toggle,
    /// `zenui::shadcn::ToggleGroup`（单选拼接/多选文档序归整、垂直与 roving 焦点）。
    ToggleGroup,
}

impl Page {
    /// 当前全部页面。
    pub const ALL: [Self; 28] = [
        Self::Icons,
        Self::Alert,
        Self::AspectRatio,
        Self::Avatar,
        Self::Badge,
        Self::Button,
        Self::ButtonGroup,
        Self::Card,
        Self::Checkbox,
        Self::Empty,
        Self::Field,
        Self::Input,
        Self::InputGroup,
        Self::Item,
        Self::Kbd,
        Self::Label,
        Self::Marker,
        Self::NativeSelect,
        Self::Progress,
        Self::RadioGroup,
        Self::Separator,
        Self::Skeleton,
        Self::Slider,
        Self::Spinner,
        Self::Switch,
        Self::Textarea,
        Self::Toggle,
        Self::ToggleGroup,
    ];

    /// 按 CLI / 稳定键解析页面；忽略大小写。
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "icons" => Some(Self::Icons),
            "alert" => Some(Self::Alert),
            "aspect-ratio" | "aspect_ratio" => Some(Self::AspectRatio),
            "avatar" => Some(Self::Avatar),
            "badge" => Some(Self::Badge),
            "button" => Some(Self::Button),
            "button-group" | "button_group" => Some(Self::ButtonGroup),
            "card" => Some(Self::Card),
            "checkbox" => Some(Self::Checkbox),
            "empty" => Some(Self::Empty),
            "field" => Some(Self::Field),
            "input" => Some(Self::Input),
            "input-group" | "input_group" => Some(Self::InputGroup),
            "item" => Some(Self::Item),
            "kbd" => Some(Self::Kbd),
            "label" => Some(Self::Label),
            "marker" => Some(Self::Marker),
            "native-select" | "native_select" => Some(Self::NativeSelect),
            "progress" => Some(Self::Progress),
            "radio-group" | "radio_group" | "radio" => Some(Self::RadioGroup),
            "separator" => Some(Self::Separator),
            "skeleton" => Some(Self::Skeleton),
            "slider" => Some(Self::Slider),
            "spinner" => Some(Self::Spinner),
            "switch" => Some(Self::Switch),
            "textarea" => Some(Self::Textarea),
            "toggle" => Some(Self::Toggle),
            "toggle-group" | "toggle_group" => Some(Self::ToggleGroup),
            _ => None,
        }
    }

    /// 所属侧栏分组。
    pub const fn section(self) -> PageSection {
        match self {
            Self::Icons => PageSection::Foundations,
            Self::Alert
            | Self::AspectRatio
            | Self::Avatar
            | Self::Badge
            | Self::Button
            | Self::ButtonGroup
            | Self::Card
            | Self::Checkbox
            | Self::Empty
            | Self::Field
            | Self::Input
            | Self::InputGroup
            | Self::Item
            | Self::Kbd
            | Self::Label
            | Self::Marker
            | Self::NativeSelect
            | Self::Progress
            | Self::RadioGroup
            | Self::Separator
            | Self::Skeleton
            | Self::Slider
            | Self::Spinner
            | Self::Switch
            | Self::Textarea
            | Self::Toggle
            | Self::ToggleGroup => PageSection::Components,
        }
    }

    /// 稳定页面键。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Icons => "icons",
            Self::Alert => "alert",
            Self::AspectRatio => "aspect-ratio",
            Self::Avatar => "avatar",
            Self::Badge => "badge",
            Self::Button => "button",
            Self::ButtonGroup => "button-group",
            Self::Card => "card",
            Self::Checkbox => "checkbox",
            Self::Empty => "empty",
            Self::Field => "field",
            Self::Input => "input",
            Self::InputGroup => "input-group",
            Self::Item => "item",
            Self::Kbd => "kbd",
            Self::Label => "label",
            Self::Marker => "marker",
            Self::NativeSelect => "native-select",
            Self::Progress => "progress",
            Self::RadioGroup => "radio-group",
            Self::Separator => "separator",
            Self::Skeleton => "skeleton",
            Self::Slider => "slider",
            Self::Spinner => "spinner",
            Self::Switch => "switch",
            Self::Textarea => "textarea",
            Self::Toggle => "toggle",
            Self::ToggleGroup => "toggle-group",
        }
    }

    /// 导航与顶栏标题。
    pub const fn title(self) -> &'static str {
        match self {
            Self::Icons => "Icons",
            Self::Alert => "Alert",
            Self::AspectRatio => "Aspect Ratio",
            Self::Avatar => "Avatar",
            Self::Badge => "Badge",
            Self::Button => "Button",
            Self::ButtonGroup => "Button Group",
            Self::Card => "Card",
            Self::Checkbox => "Checkbox",
            Self::Empty => "Empty",
            Self::Field => "Field",
            Self::Input => "Input",
            Self::InputGroup => "Input Group",
            Self::Item => "Item",
            Self::Kbd => "Kbd",
            Self::Label => "Label",
            Self::Marker => "Marker",
            Self::NativeSelect => "Native Select",
            Self::Progress => "Progress",
            Self::RadioGroup => "Radio Group",
            Self::Separator => "Separator",
            Self::Skeleton => "Skeleton",
            Self::Slider => "Slider",
            Self::Spinner => "Spinner",
            Self::Switch => "Switch",
            Self::Textarea => "Textarea",
            Self::Toggle => "Toggle",
            Self::ToggleGroup => "Toggle Group",
        }
    }

    /// 侧栏编译期矢量图标句柄（官方 Lucide）。
    pub const fn icon(self) -> zenui::asset::IconGlyph {
        match self {
            Self::Icons => zenui::icons::STAR,
            Self::Alert => zenui::icons::TRIANGLE_ALERT,
            Self::AspectRatio => zenui::icons::IMAGE,
            Self::Avatar => zenui::icons::USER,
            Self::Badge => zenui::icons::SHIELD,
            Self::Button => zenui::icons::ZAP,
            Self::ButtonGroup => zenui::icons::CONTAINER,
            Self::Card => zenui::icons::CREDIT_CARD,
            Self::Checkbox => zenui::icons::CHECK,
            Self::Empty => zenui::icons::FOLDER,
            Self::Field => zenui::icons::CLIPBOARD_PASTE,
            Self::Input => zenui::icons::PENCIL,
            Self::InputGroup => zenui::icons::SEARCH,
            Self::Item => zenui::icons::MENU,
            Self::Kbd => zenui::icons::TERMINAL,
            Self::Label => zenui::icons::FILE_TEXT,
            Self::Marker => zenui::icons::TARGET,
            Self::NativeSelect => zenui::icons::CHEVRONS_UP_DOWN,
            Self::Progress => zenui::icons::GAUGE,
            Self::RadioGroup => zenui::icons::CIRCLE_CHECK,
            Self::Separator => zenui::icons::MINUS,
            Self::Skeleton => zenui::icons::PANELS_TOP_LEFT,
            Self::Slider => zenui::icons::SLIDERS_HORIZONTAL,
            Self::Spinner => zenui::icons::LOADER_2,
            Self::Switch => zenui::icons::SETTINGS,
            Self::Textarea => zenui::icons::MESSAGE_SQUARE,
            Self::Toggle => zenui::icons::BOLD,
            Self::ToggleGroup => zenui::icons::LAYOUT_DASHBOARD,
        }
    }

    /// 顶栏简要说明。
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Icons => {
                "1,594 Lucide 0.511.0 tree-shakeable vector icons + compile-time icon_svg!"
            }
            Self::Alert => {
                "Default & destructive alerts with icon auto-grid, AlertAction & role=\"alert\""
            }
            Self::AspectRatio => {
                "CSS --ratio driven aspect-(--ratio) containers for widescreen, classic, and square media"
            }
            Self::Avatar => {
                "Unstyled-core AvatarImage/Fallback loading lifecycle, Sm/Default/Lg, AvatarBadge & AvatarGroup"
            }
            Self::Badge => {
                "6 shadcn nova variants, optical icon padding, aria-invalid & polymorphic links"
            }
            Self::Button => {
                "6 shadcn nova variants, 8 sizes, aria-disabled/pending, form types & polymorphic render"
            }
            Self::ButtonGroup => {
                "Horizontal & vertical grouped actions with logical seam flattening, text prefix & separators"
            }
            Self::Card => {
                "7-part Card layout with --card-spacing (default/sm), @container header & footer"
            }
            Self::Checkbox => {
                "Tri-state Checkbox (unchecked / checked / indeterminate), parent sync & peer-disabled labels"
            }
            Self::Empty => {
                "6-part empty state container with Icon/Default media slots, borders & action layout"
            }
            Self::Field => {
                "10-part semantic Field layout with @container/field-group responsiveness, selectable cards & deduped FieldError"
            }
            Self::Input => {
                "Single-line Input with controlled editing, reactive password toggle, max-length & Enter submission"
            }
            Self::InputGroup => {
                "6-part InputGroup with inline/block addons, Kbd hints, compact buttons & single outer focus ring"
            }
            Self::Item => {
                "10-part Item & ItemGroup list rows across 3 variants × 3 sizes, 3 media styles & polymorphic links"
            }
            Self::Kbd => {
                "Keycaps & KbdGroup with role=\"kbd\" and tooltip-content adaptive surface"
            }
            Self::Label => {
                "Accessible field labels with group-data-[disabled] & peer-disabled states"
            }
            Self::Marker => {
                "Default, ::before/::after Separator & Border section markers with MarkerIcon and MarkerContent"
            }
            Self::NativeSelect => {
                "APG select-only NativeSelect across Default/Sm with OptGroups, roving options, typeahead & RTL chevron"
            }
            Self::Progress => {
                "Determinate & indeterminate Progress with ProgressLabel, ProgressValue, Track & Indicator"
            }
            Self::RadioGroup => {
                "String-keyed RadioGroup with roving focus, arrow auto-select, disabled skipping & read-only mode"
            }
            Self::Separator => {
                "Horizontal & vertical 1px separators with semantic role=\"separator\" and decorative spacer mode"
            }
            Self::Skeleton => {
                "Pulse loading placeholders skipped by assistive tech with utility overrides"
            }
            Self::Slider => {
                "Responsive single/range/multi-thumb Sliders with min thumb gap, vertical rail & UIA RangeValue"
            }
            Self::Spinner => {
                "Lucide loader-2 spinner with role=\"status\", size/color utilities & custom render"
            }
            Self::Switch => {
                "Default & Sm Switches with mirrored LTR/RTL GPU thumb translation & forced-colors support"
            }
            Self::Textarea => {
                "Multiline Textarea with min-h-16, rows-driven height, Mod+Enter submit shortcut & state matrix"
            }
            Self::Toggle => {
                "Native <button> Toggles across Default/Outline × Sm/Default/Lg with aria-pressed & soft disable"
            }
            Self::ToggleGroup => {
                "Single/multiple ToggleGroups with roving focus, spacing=0 logical seam flattening & vertical mode"
            }
        }
    }
}
