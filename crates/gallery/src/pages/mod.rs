//! Gallery 页面清单。
//!
//! 随新能力与 `zenui-shadcn` 组件交付逐页扩展，不预置过时的旧页面。

mod icons;

pub(crate) use icons::IconsPage;

/// 一个可见 gallery 页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    /// 全部 113 个钉住版本官方 Lucide 24×24 图标、尺寸/描边/RTL 镜像与自定义 SVG 注册。
    Icons,
}

impl Page {
    /// 当前全部页面。
    pub const ALL: [Self; 1] = [Self::Icons];

    /// 稳定页面键。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Icons => "icons",
        }
    }

    /// 导航与顶栏标题。
    pub const fn title(self) -> &'static str {
        match self {
            Self::Icons => "Icons",
        }
    }

    /// 顶栏简要说明。
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Icons => "113 pinned Lucide 0.474.0 vector icons + custom SVG paths",
        }
    }
}
