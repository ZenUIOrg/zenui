//! `Alert`：带变体、可选图标与可选关闭动作的实时区域。
//!
//! 组件是展示单元加一次可选动作：信息、成功、警告与错误四个变体决定
//! 强调色与实时区域礼貌级别，标题与描述是内容，图标是装饰叶。关闭按钮
//! 只在应用提供回调时挂载，走动作组件同一个可按下路径；组件没有自动
//! 消失、计时器或自己的打开状态，应用在回调里卸载或替换数据。
//!
//! 只有内容容器是实时区域，关闭按钮是它的兄弟：UIA 的实时文本只收集
//! 子树文本，关闭按钮因此不会把“Dismiss”拼进播报内容。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{Read, element_ref};
use zenui_style::vocabulary::Role;
use zenui_style::{Color, StyleDeclaration, token::ColorToken};
use zenui_view::{PlanNode, semantic_role, style_background, style_color, styled_element};

use crate::action::{
    ActivateHandler, ButtonSize, ButtonVariant, IconButtonOptions, icon_button_node,
};

use super::{parsed_classes, require_icon, require_label};

/// 警报的语义变体。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AlertVariant {
    /// 信息：主强调色的实时区域，礼貌播报。
    #[default]
    Info,
    /// 成功：成功色的实时区域，礼貌播报。
    Success,
    /// 警告：警告色的实时区域，礼貌播报。
    Warning,
    /// 错误：破坏性色的实时区域，立即播报。
    Error,
}

impl AlertVariant {
    /// 实时区域角色：错误立即播报，其余礼貌播报。
    const fn role(self) -> Role {
        match self {
            Self::Error => Role::Alert,
            Self::Info | Self::Success | Self::Warning => Role::Status,
        }
    }

    /// 强调色与图标颜色来自的主题 token。
    const fn token(self) -> ColorToken {
        match self {
            Self::Info => ColorToken::Info,
            Self::Success => ColorToken::Success,
            Self::Warning => ColorToken::Warning,
            Self::Error => ColorToken::Destructive,
        }
    }
}

/// `Alert` 的变体、图标与关闭动作。
#[derive(Clone, Debug)]
pub struct AlertOptions {
    variant: AlertVariant,
    icon: Option<&'static str>,
    on_dismiss: Option<ActivateHandler>,
    dismiss_label: String,
}

impl Default for AlertOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl AlertOptions {
    /// 信息变体、没有图标、不可关闭。
    pub fn new() -> Self {
        Self {
            variant: AlertVariant::Info,
            icon: None,
            on_dismiss: None,
            dismiss_label: String::from("Dismiss alert"),
        }
    }

    /// 设置语义变体；同时决定实时区域礼貌级别与强调色。
    #[must_use]
    pub fn variant(mut self, variant: AlertVariant) -> Self {
        self.variant = variant;
        self
    }

    /// 在标题前放置一个装饰图标；图标不进入辅助功能树。
    #[must_use]
    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 挂载关闭按钮；组件只调用一次回调，不自行隐藏。
    #[must_use]
    pub fn on_dismiss(mut self, handler: impl Into<ActivateHandler>) -> Self {
        self.on_dismiss = Some(handler.into());
        self
    }

    /// 关闭按钮的辅助技术名称；默认 `Dismiss alert`。
    #[must_use]
    pub fn dismiss_label(mut self, label: impl Into<String>) -> Self {
        self.dismiss_label = label.into();
        self
    }
}

/// 一条带实时区域语义的警报。
///
/// `title` 必填且不能为空白；`description` 为空时不挂载描述文本。信息、
/// 成功与警告发布 `status` 角色（礼貌播报），错误发布 `alert` 角色
/// （立即播报）；实时区域的名称来自内容文本。可选的关闭按钮是实时区域
/// 的兄弟，不参与播报文本。
#[component(root = ::zenui_runtime)]
pub fn Alert(
    title: impl Into<String>,
    description: impl Into<String>,
    options: AlertOptions,
) -> MountResult<MountPlan> {
    let title = title.into();
    let description = description.into();
    require_label(&title, "Alert")?;
    require_label(&options.dismiss_label, "Alert")?;
    if let Some(icon) = options.icon {
        require_icon(icon, "Alert")?;
    }
    let variant = options.variant;
    let color = Color::Token(variant.token());
    let mut children = vec![styled_element(
        "view",
        Vec::new(),
        ACCENT_STYLES.as_slice(),
        vec![style_background(Read::Static(color))],
        Vec::new(),
    )];
    if let Some(icon) = options.icon {
        children.push(styled_element(
            "icon",
            vec![zenui_view::attr("name", icon)],
            ICON_STYLES.as_slice(),
            vec![style_color(Read::Static(color))],
            Vec::new(),
        ));
    }
    let mut content = vec![styled_element(
        "text",
        Vec::new(),
        title_styles(),
        Vec::new(),
        vec![PlanNode::Text(Read::Static(title))],
    )];
    if !description.is_empty() {
        content.push(styled_element(
            "text",
            Vec::new(),
            description_styles(),
            Vec::new(),
            vec![PlanNode::Text(Read::Static(description))],
        ));
    }
    children.push(styled_element(
        "view",
        vec![semantic_role(variant.role())],
        CONTENT_STYLES.as_slice(),
        Vec::new(),
        content,
    ));
    if let Some(on_dismiss) = options.on_dismiss {
        children.push(icon_button_node(
            element_ref(),
            options.dismiss_label,
            "x",
            on_dismiss,
            IconButtonOptions::new()
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small),
            Vec::new(),
            None,
        )?);
    }
    Ok(MountPlan::new(vec![styled_element(
        "view",
        Vec::new(),
        ROOT_STYLES.as_slice(),
        Vec::new(),
        children,
    )]))
}

fn title_styles() -> &'static [StyleDeclaration] {
    TITLE_STYLES.as_slice()
}

fn description_styles() -> &'static [StyleDeclaration] {
    DESCRIPTION_STYLES.as_slice()
}

const ROOT_CLASSES: &str = "flex flex-row gap-3 p-3 bg-surface border rounded-md";
const CONTENT_CLASSES: &str = "flex flex-col gap-1 flex-1";
const TITLE_CLASSES: &str = "text-sm font-semibold text-default";
const DESCRIPTION_CLASSES: &str = "text-sm text-muted";
const ICON_CLASSES: &str = "w-4 h-4";
const ACCENT_CLASSES: &str = "w-1 self-stretch rounded-full";

static ROOT_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> =
    std::sync::LazyLock::new(|| parsed_classes(ROOT_CLASSES));
static CONTENT_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> =
    std::sync::LazyLock::new(|| parsed_classes(CONTENT_CLASSES));
static TITLE_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> =
    std::sync::LazyLock::new(|| parsed_classes(TITLE_CLASSES));
static DESCRIPTION_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> =
    std::sync::LazyLock::new(|| parsed_classes(DESCRIPTION_CLASSES));
static ICON_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> =
    std::sync::LazyLock::new(|| parsed_classes(ICON_CLASSES));
static ACCENT_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> =
    std::sync::LazyLock::new(|| parsed_classes(ACCENT_CLASSES));
