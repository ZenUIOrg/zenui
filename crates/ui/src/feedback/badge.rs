//! `Badge`：计数、短标签与状态点。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured runtime root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{MountError, Read, memo};
use zenui_style::StyleDeclaration;
use zenui_view::{PlanNode, semantic_label, styled_element};

use super::{CountProp, parse_table, require_label};

/// 徽标的展示内容。
#[derive(Clone, Debug)]
pub enum BadgeContent {
    /// 一段可见文本。
    Text(Read<String>),
    /// 计数；超过上限时发布 `"<上限>+"`。
    Count(CountProp),
    /// 纯状态点，没有可见文本。
    Dot,
}

impl BadgeContent {
    /// 静态或读源文本。
    pub fn text(value: impl Into<Read<String>>) -> Self {
        Self::Text(value.into())
    }

    /// 计数；超过上限时显示上限加号。
    pub fn count(value: impl Into<CountProp>) -> Self {
        Self::Count(value.into())
    }

    /// 纯状态点。
    pub const fn dot() -> Self {
        Self::Dot
    }
}

impl From<&'static str> for BadgeContent {
    fn from(value: &'static str) -> Self {
        Self::Text(Read::Static(value.to_owned()))
    }
}

/// 徽标的颜色来自主题的控件与语义颜色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BadgeTone {
    /// 主强调色，默认。
    #[default]
    Accent,
    /// 破坏性颜色。
    Danger,
    /// 中性控件底色。
    Neutral,
    /// 表面底色加边框。
    Subtle,
}

impl BadgeTone {
    const fn index(self) -> usize {
        match self {
            Self::Accent => 0,
            Self::Danger => 1,
            Self::Neutral => 2,
            Self::Subtle => 3,
        }
    }
}

/// `Badge` 的色调、可访问名称与计数上限。
#[derive(Clone, Debug)]
pub struct BadgeOptions {
    tone: BadgeTone,
    label: Option<String>,
    max: u32,
}

impl Default for BadgeOptions {
    fn default() -> Self {
        Self {
            tone: BadgeTone::Accent,
            label: None,
            max: 99,
        }
    }
}

impl BadgeOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置色调。
    #[must_use]
    pub fn tone(mut self, tone: BadgeTone) -> Self {
        self.tone = tone;
        self
    }

    /// 设置可访问名称；文本与计数内容的名称缺省来自可见文本。
    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// 计数上限；超过时显示 `"<上限>+"`，必须是正数。
    #[must_use]
    pub fn max(mut self, max: u32) -> Self {
        self.max = max;
        self
    }
}

/// 紧凑的计数、短标签或状态点。
///
/// 计数与文本内容在辅助功能树中的名称来自可见文本，调用方可用 `label`
/// 给出更完整的名称（例如“3 条未读消息”）。状态点没有可见文本，因此必须有
/// 非空名称，否则挂载被拒绝。计数超过上限时显示上限加号，例如 `99+`；
/// 上限必须是正数，`0` 会让溢出文本失去意义。
///
/// 徽标只用于展示：没有角色、动作或事件，尺寸与颜色来自主题 token。
#[component(root = ::zenui_runtime)]
pub fn Badge(content: impl Into<BadgeContent>, options: BadgeOptions) -> MountResult<MountPlan> {
    let content = content.into();
    if let Some(label) = &options.label {
        require_label(label, "Badge")?;
    }
    let count = matches!(&content, BadgeContent::Count(_));
    if count && options.max == 0 {
        return Err(MountError::Component("Badge"));
    }
    if matches!(&content, BadgeContent::Dot) && options.label.is_none() {
        return Err(MountError::Component("Badge"));
    }
    let mut attrs = Vec::new();
    if let Some(label) = options.label {
        attrs.push(semantic_label(Read::Static(label)));
    }
    // 可见文本直接挂在容器下，不再包一层 `text` 元素：徽标的名称与可见文本
    // 因此来自同一份子树文本，辅助功能树也不会多出一个重复的文本节点。
    let (shape, children) = match content {
        BadgeContent::Text(text) => (0, vec![PlanNode::Text(text)]),
        BadgeContent::Count(source) => {
            let max = options.max;
            let text = memo(move || count_text(source.get(), max));
            (0, vec![PlanNode::Text(Read::from(text))])
        }
        BadgeContent::Dot => (1, Vec::new()),
    };
    let element = styled_element(
        "view",
        attrs,
        badge_styles(options.tone, shape),
        Vec::new(),
        children,
    );
    Ok(MountPlan::new(vec![element]))
}

/// 计数文本：超过上限时改为 `<上限>+`。
pub(super) fn count_text(value: u32, max: u32) -> String {
    if value > max {
        format!("{max}+")
    } else {
        format!("{value}")
    }
}

fn badge_styles(tone: BadgeTone, shape: usize) -> &'static [StyleDeclaration] {
    BADGE_STYLES[tone.index() * 2 + shape].as_slice()
}

const BADGE_COMMON: &str = "flex items-center justify-center rounded-full font-semibold";

/// 行按 [`BadgeTone`]，列按内容形状：文本/计数（0）与状态点（1）。
const BADGE_TABLE: [[&str; 2]; 4] = [
    [
        "h-4 min-w-4 px-1 text-xs bg-accent text-inverse",
        "w-2 h-2 bg-accent",
    ],
    [
        "h-4 min-w-4 px-1 text-xs bg-danger text-inverse",
        "w-2 h-2 bg-danger",
    ],
    [
        "h-4 min-w-4 px-1 text-xs bg-control text-default",
        "w-2 h-2 bg-control",
    ],
    [
        "h-4 min-w-4 px-1 text-xs bg-surface text-default border border-default",
        "w-2 h-2 bg-surface border border-default",
    ],
];

static BADGE_STYLES: LazyLock<Vec<Vec<StyleDeclaration>>> =
    LazyLock::new(|| parse_table(&BADGE_TABLE, BADGE_COMMON));
