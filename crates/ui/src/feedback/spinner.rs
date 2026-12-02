//! `Spinner`：进行中的旋转指示器。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::Read;
use zenui_style::StyleDeclaration;
use zenui_style::vocabulary::Role;
use zenui_view::{attr, semantic_label, semantic_role, styled_element};

use super::{parse_table, require_label};

/// 指示器的尺寸档位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpinnerSize {
    /// 16×16 逻辑点。
    Small,
    /// 24×24 逻辑点，默认。
    #[default]
    Medium,
    /// 32×32 逻辑点。
    Large,
}

impl SpinnerSize {
    const fn index(self) -> usize {
        match self {
            Self::Small => 0,
            Self::Medium => 1,
            Self::Large => 2,
        }
    }
}

/// 指示器的颜色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpinnerTone {
    /// 正文颜色，默认。
    #[default]
    Default,
    /// 次要文字颜色。
    Muted,
    /// 强调底色上的反色。
    Inverse,
}

impl SpinnerTone {
    const fn index(self) -> usize {
        match self {
            Self::Default => 0,
            Self::Muted => 1,
            Self::Inverse => 2,
        }
    }
}

/// `Spinner` 的尺寸、色调与装饰模式。
///
/// 默认是非装饰模式：`label` 必须是非空名称，指示器发布为只能读取的
/// `ProgressBar`（没有数值范围）。装饰模式跳过名称与角色，图标叶因此不进入
/// 辅助功能树，适合按钮内部的加载反馈。
#[derive(Clone, Debug, Default)]
pub struct SpinnerOptions {
    size: SpinnerSize,
    tone: SpinnerTone,
    decorative: bool,
}

impl SpinnerOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置尺寸。
    #[must_use]
    pub fn size(mut self, size: SpinnerSize) -> Self {
        self.size = size;
        self
    }

    /// 设置颜色。
    #[must_use]
    pub fn tone(mut self, tone: SpinnerTone) -> Self {
        self.tone = tone;
        self
    }

    /// 装饰模式：不发布可访问名称与角色，`label` 被忽略。
    #[must_use]
    pub fn decorative(mut self) -> Self {
        self.decorative = true;
        self
    }
}

/// 进行中的旋转指示器。
///
/// 视觉是内建 `loader` 图标加 `animate-spin`：旋转由 renderer 的注入时钟
/// 采样，组件不启动计时器；系统减少动态或高对比度下场景直接呈现静止图标。
/// 非装饰模式要求非空 `label`，并用 `progressbar` 角色发布名称；装饰模式
/// 不建立可访问节点。
#[component(root = ::zenui_runtime)]
pub fn Spinner(label: impl Into<String>, options: SpinnerOptions) -> MountResult<MountPlan> {
    let label = label.into();
    if !options.decorative {
        require_label(&label, "Spinner")?;
    }
    let mut attrs = vec![attr("name", "loader")];
    if !options.decorative {
        attrs.push(semantic_role(Role::ProgressBar));
        attrs.push(semantic_label(Read::Static(label)));
    }
    let element = styled_element(
        "icon",
        attrs,
        spinner_styles(options.size, options.tone),
        Vec::new(),
        Vec::new(),
    );
    Ok(MountPlan::new(vec![element]))
}

fn spinner_styles(size: SpinnerSize, tone: SpinnerTone) -> &'static [StyleDeclaration] {
    SPINNER_STYLES[tone.index() * 3 + size.index()].as_slice()
}

const SPINNER_COMMON: &str = "animate-spin";

/// 行按 [`SpinnerTone`]，列按 [`SpinnerSize`]；`animate-spin` 对所有变体生效。
const SPINNER_TABLE: [[&str; 3]; 3] = [
    [
        "w-4 h-4 text-default",
        "w-6 h-6 text-default",
        "w-8 h-8 text-default",
    ],
    [
        "w-4 h-4 text-muted",
        "w-6 h-6 text-muted",
        "w-8 h-8 text-muted",
    ],
    [
        "w-4 h-4 text-inverse",
        "w-6 h-6 text-inverse",
        "w-8 h-8 text-inverse",
    ],
];

static SPINNER_STYLES: LazyLock<Vec<Vec<StyleDeclaration>>> =
    LazyLock::new(|| parse_table(&SPINNER_TABLE, SPINNER_COMMON));
