//! Gallery 页面清单。
//!
//! 随新能力与 `zenui-shadcn` 组件交付逐页扩展，按 `Foundations` / `Components` 分组组织。

mod alert;
mod badge;
mod button;
mod card;
mod icons;
mod kbd;
mod label;
mod skeleton;
mod spinner;

pub(crate) use alert::AlertPage;
pub(crate) use badge::BadgePage;
pub(crate) use button::ButtonPage;
pub(crate) use card::CardPage;
pub(crate) use icons::IconsPage;
pub(crate) use kbd::KbdPage;
pub(crate) use label::LabelPage;
pub(crate) use skeleton::SkeletonPage;
pub(crate) use spinner::SpinnerPage;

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
    /// `zenui::shadcn::Badge`（6 变体、逻辑光学图标留白、aria-invalid 与多态链接）。
    Badge,
    /// `zenui::shadcn::Button`（6 变体 × 8 尺寸、状态矩阵、光学图标留白、表单与多态 `render`）。
    Button,
    /// `zenui::shadcn::Card`（Default/Sm 间距变量、7 部件组合与页眉动作网格）。
    Card,
    /// `zenui::shadcn::Kbd` / `KbdGroup`（按键帽、组合与 tooltip 浮层反色）。
    Kbd,
    /// `zenui::shadcn::Label`（无障碍 `labelled-by`、`group-data-[disabled=true]` 与 `peer-disabled`）。
    Label,
    /// `zenui::shadcn::Skeleton`（脉冲占位、圆角/尺寸覆写与无障碍跳过）。
    Skeleton,
    /// `zenui::shadcn::Spinner`（`loader-2` 旋转指示器、尺寸/色彩覆写与自定义 `render`）。
    Spinner,
}

impl Page {
    /// 当前全部页面。
    pub const ALL: [Self; 9] = [
        Self::Icons,
        Self::Alert,
        Self::Badge,
        Self::Button,
        Self::Card,
        Self::Kbd,
        Self::Label,
        Self::Skeleton,
        Self::Spinner,
    ];

    /// 按 CLI / 稳定键解析页面；忽略大小写。
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "icons" => Some(Self::Icons),
            "alert" => Some(Self::Alert),
            "badge" => Some(Self::Badge),
            "button" => Some(Self::Button),
            "card" => Some(Self::Card),
            "kbd" => Some(Self::Kbd),
            "label" => Some(Self::Label),
            "skeleton" => Some(Self::Skeleton),
            "spinner" => Some(Self::Spinner),
            _ => None,
        }
    }

    /// 所属侧栏分组。
    pub const fn section(self) -> PageSection {
        match self {
            Self::Icons => PageSection::Foundations,
            Self::Alert
            | Self::Badge
            | Self::Button
            | Self::Card
            | Self::Kbd
            | Self::Label
            | Self::Skeleton
            | Self::Spinner => PageSection::Components,
        }
    }

    /// 稳定页面键。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Icons => "icons",
            Self::Alert => "alert",
            Self::Badge => "badge",
            Self::Button => "button",
            Self::Card => "card",
            Self::Kbd => "kbd",
            Self::Label => "label",
            Self::Skeleton => "skeleton",
            Self::Spinner => "spinner",
        }
    }

    /// 导航与顶栏标题。
    pub const fn title(self) -> &'static str {
        match self {
            Self::Icons => "Icons",
            Self::Alert => "Alert",
            Self::Badge => "Badge",
            Self::Button => "Button",
            Self::Card => "Card",
            Self::Kbd => "Kbd",
            Self::Label => "Label",
            Self::Skeleton => "Skeleton",
            Self::Spinner => "Spinner",
        }
    }

    /// 侧栏图标名称（内建 Lucide）。
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Icons => "star",
            Self::Alert => "triangle-alert",
            Self::Badge => "shield",
            Self::Button => "sliders-horizontal",
            Self::Card => "credit-card",
            Self::Kbd => "terminal",
            Self::Label => "file-text",
            Self::Skeleton => "panels-top-left",
            Self::Spinner => "loader-2",
        }
    }

    /// 顶栏简要说明。
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Icons => "113 pinned Lucide 0.474.0 vector icons + custom SVG paths",
            Self::Alert => {
                "Default & destructive alerts with icon auto-grid, AlertAction & role=\"alert\""
            }
            Self::Badge => {
                "6 shadcn nova variants, optical icon padding, aria-invalid & polymorphic links"
            }
            Self::Button => {
                "6 shadcn nova variants, 8 sizes, aria-disabled/pending, form types & polymorphic render"
            }
            Self::Card => {
                "7-part Card layout with --card-spacing (default/sm), @container header & footer"
            }
            Self::Kbd => {
                "Keycaps & KbdGroup with role=\"kbd\" and tooltip-content adaptive surface"
            }
            Self::Label => {
                "Accessible field labels with group-data-[disabled=true] & peer-disabled states"
            }
            Self::Skeleton => {
                "Pulse loading placeholders skipped by assistive tech with utility overrides"
            }
            Self::Spinner => {
                "Lucide loader-2 spinner with role=\"status\", size/color utilities & custom render"
            }
        }
    }
}
