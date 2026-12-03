//! Gallery 页面清单。
//!
//! 每个页面都是普通组件，离屏矩阵与可见 gallery 挂载同一份实现；页面内的
//! 交互只使用公开 SDK 能力，不按“测试模式”分叉。页面键决定黄金文件名，
//! 改名会让旧文件成为孤儿并被检查拒绝。

mod actions;
mod commands;
mod data;
mod display;
mod feedback;
mod forms;
mod high_contrast;
mod navigation;
mod overlays;
mod panels;
mod rtl;
mod states;
mod text_scale;
mod themes;

use zenui::prelude::*;

pub(crate) use actions::ActionsPage;
pub(crate) use commands::CommandsPage;
pub(crate) use data::{DataPage, DataPageHost, prepare_demo_store, sample_table_store};
pub(crate) use display::DisplayPage;
pub(crate) use feedback::FeedbackPage;
pub(crate) use forms::FormsPage;
pub(crate) use high_contrast::HighContrastPage;
pub(crate) use navigation::NavigationPage;
pub(crate) use overlays::OverlaysPage;
pub(crate) use panels::PanelsPage;
pub(crate) use rtl::RtlPage;
pub(crate) use states::StatesPage;
pub(crate) use text_scale::TextScalePage;
pub(crate) use themes::ThemesPage;

/// 一个 gallery 页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    /// 按钮、图标按钮、提交与选中状态。
    Actions,
    /// 文本输入、多行输入、复选框、字段状态与表单提交。
    Forms,
    /// 锚点浮层、提示与模态对话框。
    Overlays,
    /// 模态 Sheet 与非模态 Drawer 的边缘面板。
    Panels,
    /// 标签条、面包屑、列表侧栏、菜单与工具栏。
    Navigation,
    /// 状态区、警报、toast 视觉、进度与空状态。
    Feedback,
    /// 排版、颜色、卡片、图标、图像、边框、阴影与绘制变换。
    Display,
    /// 表格、数据列表、截断、数值与徽标。
    Data,
    /// disabled、read-only、loading 与 invalid 的静态矩阵。
    States,
    /// light/dark/高对比度都会改变的 token 样本。
    Themes,
    /// 逻辑对齐、行序与方向性图标；矩阵同时渲染 LTR 与 RTL。
    Rtl,
    /// px 与 em 在 100%/150% 文本缩放下的差异。
    TextScale,
    /// 高对比度主题下的边框、焦点环与对比样本。
    HighContrast,
    /// 打开的命令面板：分组、快捷键与禁用行。
    Commands,
}

impl Page {
    /// 全部页面，按黄金文件的固定顺序。
    pub const ALL: [Self; 14] = [
        Self::Actions,
        Self::Forms,
        Self::Overlays,
        Self::Panels,
        Self::Navigation,
        Self::Feedback,
        Self::Display,
        Self::Data,
        Self::States,
        Self::Themes,
        Self::Rtl,
        Self::TextScale,
        Self::HighContrast,
        Self::Commands,
    ];

    /// 稳定页面键；用于黄金文件与报告。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Actions => "actions",
            Self::Forms => "forms",
            Self::Overlays => "overlays",
            Self::Panels => "panels",
            Self::Navigation => "navigation",
            Self::Feedback => "feedback",
            Self::Display => "display",
            Self::Data => "data",
            Self::States => "states",
            Self::Themes => "themes",
            Self::Rtl => "rtl",
            Self::TextScale => "text-scale",
            Self::HighContrast => "high-contrast",
            Self::Commands => "commands",
        }
    }

    /// 可见 gallery 导航与页面标题使用的英文名。
    pub const fn title(self) -> &'static str {
        match self {
            Self::Actions => "Actions",
            Self::Forms => "Forms",
            Self::Overlays => "Overlays",
            Self::Panels => "Panels",
            Self::Navigation => "Navigation",
            Self::Feedback => "Feedback",
            Self::Display => "Display",
            Self::Data => "Data",
            Self::States => "States",
            Self::Themes => "Themes",
            Self::Rtl => "RTL",
            Self::TextScale => "Text scale",
            Self::HighContrast => "High contrast",
            Self::Commands => "Commands",
        }
    }

    /// 挂载页面并返回待提交的界面计划。
    pub fn mount(self) -> MountResult<MountPlan> {
        match self {
            Self::Actions => view! { <ActionsPage /> },
            Self::Forms => view! { <FormsPage /> },
            Self::Overlays => view! { <OverlaysPage /> },
            Self::Panels => view! { <PanelsPage /> },
            Self::Navigation => view! { <NavigationPage /> },
            Self::Feedback => view! { <FeedbackPage /> },
            Self::Display => view! { <DisplayPage /> },
            Self::Data => {
                let store = sample_table_store();
                view! { <DataPage store={store} /> }
            }
            Self::States => view! { <StatesPage /> },
            Self::Themes => view! { <ThemesPage /> },
            Self::Rtl => view! { <RtlPage /> },
            Self::TextScale => view! { <TextScalePage /> },
            Self::HighContrast => view! { <HighContrastPage /> },
            Self::Commands => view! { <CommandsPage /> },
        }
    }
}
