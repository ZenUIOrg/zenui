//! Gallery 页面清单。
//!
//! 随新能力与 `zenui-shadcn` 组件交付逐页扩展，按 `Foundations` / `Components` 分组组织。

mod button;
mod icons;

pub(crate) use button::ButtonPage;
pub(crate) use icons::IconsPage;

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
    /// `zenui::shadcn::Button`（6 变体 × 8 尺寸、状态矩阵、光学图标留白、表单与多态 `render`）。
    Button,
}

impl Page {
    /// 当前全部页面。
    pub const ALL: [Self; 2] = [Self::Icons, Self::Button];

    /// 按 CLI / 稳定键解析页面；忽略大小写。
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "icons" => Some(Self::Icons),
            "button" => Some(Self::Button),
            _ => None,
        }
    }

    /// 所属侧栏分组。
    pub const fn section(self) -> PageSection {
        match self {
            Self::Icons => PageSection::Foundations,
            Self::Button => PageSection::Components,
        }
    }

    /// 稳定页面键。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Icons => "icons",
            Self::Button => "button",
        }
    }

    /// 导航与顶栏标题。
    pub const fn title(self) -> &'static str {
        match self {
            Self::Icons => "Icons",
            Self::Button => "Button",
        }
    }

    /// 侧栏图标名称（内建 Lucide）。
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Icons => "star",
            Self::Button => "sliders-horizontal",
        }
    }

    /// 顶栏简要说明。
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Icons => "113 pinned Lucide 0.474.0 vector icons + custom SVG paths",
            Self::Button => {
                "6 shadcn nova variants, 8 sizes, aria-disabled/pending, form types & polymorphic render"
            }
        }
    }
}
