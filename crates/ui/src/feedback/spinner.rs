//! `Spinner`：进行中的旋转指示器。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::Read;
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::Role;
use zenui_view::{attr, semantic_label, semantic_role};

use super::require_label;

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
/// 采样，组件不启动计时器；系统减少动态（`reduced_motion`）下场景直接呈现静止图标（与高对比度正交）。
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
    let element = crate::ui_element(
        "icon",
        attrs,
        spinner_styles(options.size, options.tone),
        Vec::new(),
        Vec::new(),
    );
    Ok(MountPlan::new(vec![element]))
}

fn spinner_styles(size: SpinnerSize, tone: SpinnerTone) -> [&'static Sheet; 2] {
    let specific = match (tone, size) {
        (SpinnerTone::Default, SpinnerSize::Small) => {
            crate::ui_recipe!("w-4 h-4 text-foreground")
        }
        (SpinnerTone::Default, SpinnerSize::Medium) => {
            crate::ui_recipe!("w-6 h-6 text-foreground")
        }
        (SpinnerTone::Default, SpinnerSize::Large) => {
            crate::ui_recipe!("w-8 h-8 text-foreground")
        }
        (SpinnerTone::Muted, SpinnerSize::Small) => {
            crate::ui_recipe!("w-4 h-4 text-muted-foreground")
        }
        (SpinnerTone::Muted, SpinnerSize::Medium) => {
            crate::ui_recipe!("w-6 h-6 text-muted-foreground")
        }
        (SpinnerTone::Muted, SpinnerSize::Large) => {
            crate::ui_recipe!("w-8 h-8 text-muted-foreground")
        }
        (SpinnerTone::Inverse, SpinnerSize::Small) => {
            crate::ui_recipe!("w-4 h-4 text-primary-foreground")
        }
        (SpinnerTone::Inverse, SpinnerSize::Medium) => {
            crate::ui_recipe!("w-6 h-6 text-primary-foreground")
        }
        (SpinnerTone::Inverse, SpinnerSize::Large) => {
            crate::ui_recipe!("w-8 h-8 text-primary-foreground")
        }
    };
    [specific, crate::ui_recipe!("animate-spin")]
}
