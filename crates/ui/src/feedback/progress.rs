//! `Progress`：确定值与不确定值的进度显示。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{MountError, Read, memo};
use zenui_style::Length;
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    PlanNode, keyed_attr, semantic_label, semantic_role, semantic_state, semantic_text, style_css,
};

use super::{NumberProp, require_label};

/// 不确定进度条的填充比例：一段短条随脉冲呼吸，不假装具体进度。
const INDETERMINATE_PERCENT: f32 = 35.0;

/// 进度的取值：具体数值或不确定。
#[derive(Clone, Debug)]
pub enum ProgressValue {
    /// 确定值；组件夹到 `[0, max]`，非有限值按 0 处理。
    Determinate(NumberProp),
    /// 不确定：不发布数值与 RangeValue，只表达“正在进行”。
    Indeterminate,
}

impl ProgressValue {
    /// 不确定进度。
    pub const fn indeterminate() -> Self {
        Self::Indeterminate
    }
}

impl From<f64> for ProgressValue {
    fn from(value: f64) -> Self {
        Self::Determinate(NumberProp::from(value))
    }
}

impl From<zenui_runtime::Signal<f64>> for ProgressValue {
    fn from(value: zenui_runtime::Signal<f64>) -> Self {
        Self::Determinate(NumberProp::from(value))
    }
}

impl From<zenui_runtime::Memo<f64>> for ProgressValue {
    fn from(value: zenui_runtime::Memo<f64>) -> Self {
        Self::Determinate(NumberProp::from(value))
    }
}

impl From<Read<f64>> for ProgressValue {
    fn from(value: Read<f64>) -> Self {
        Self::Determinate(NumberProp::from(value))
    }
}

/// 进度条的高度档位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProgressSize {
    /// 小号：4 逻辑点。
    Small,
    /// 中号：8 逻辑点，默认。
    #[default]
    Medium,
    /// 大号：12 逻辑点。
    Large,
}

/// 填充色来自哪组主题颜色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProgressTone {
    /// 主强调色，默认。
    #[default]
    Accent,
    /// 破坏性颜色。
    Danger,
    /// 中性控件底色。
    Neutral,
}

/// `Progress` 的上限、尺寸、色调与数值文本选项。
#[derive(Clone, Debug)]
pub struct ProgressOptions {
    max: f64,
    show_value: bool,
    size: ProgressSize,
    tone: ProgressTone,
}

impl Default for ProgressOptions {
    fn default() -> Self {
        Self {
            max: 100.0,
            show_value: false,
            size: ProgressSize::Medium,
            tone: ProgressTone::Accent,
        }
    }
}

impl ProgressOptions {
    /// 全部使用默认值的选项。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置上限；必须是有限正数，否则挂载被拒绝。
    #[must_use]
    pub fn max(mut self, max: f64) -> Self {
        self.max = max;
        self
    }

    /// 在进度条之后显示取整后的百分比文本。
    #[must_use]
    pub fn show_value(mut self, show: bool) -> Self {
        self.show_value = show;
        self
    }

    /// 设置高度档位。
    #[must_use]
    pub fn size(mut self, size: ProgressSize) -> Self {
        self.size = size;
        self
    }

    /// 设置填充色调。
    #[must_use]
    pub fn tone(mut self, tone: ProgressTone) -> Self {
        self.tone = tone;
        self
    }
}

/// 进度条：确定值发布 ProgressBar + RangeValue，不确定值只发布 ProgressBar。
///
/// 值是只读的：组件没有输入动作，不派发事件；数值在展示前夹到 `[0, max]`，
/// 非有限值按 0 处理。确定值在快照里发布夹取后的 `value`、`value-min="0"`
/// 与 `value-max`，UIA 从同一份已提交语义派生 RangeValue。不确定值发布
/// `indeterminate` 状态并省略数值，因此没有可写的 RangeValue。
///
/// 填充宽度用百分比 inline 样式表达，相对轨道宽度解析；轨道是 flex 列，
/// 因此 RTL 中填充从行内起点（右侧）开始，不需要物理左右分支。数值文本是
/// 相对上限取整后的百分比，只用于展示，不参与辅助技术名称。
#[component(root = ::zenui_runtime)]
pub fn Progress(
    label: impl Into<String>,
    value: impl Into<ProgressValue>,
    options: ProgressOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "Progress")?;
    let max = options.max;
    if !max.is_finite() || max <= 0.0 {
        return Err(MountError::Component("Progress"));
    }
    let mut track_attrs = vec![
        semantic_role(Role::ProgressBar),
        semantic_label(Read::Static(label)),
    ];
    let (fill_width, animation, value_text) = match value.into() {
        ProgressValue::Determinate(prop) => {
            let text_source = prop.clone();
            let value_source = prop.clone();
            let shown = memo(move || number_text(clamp_progress(value_source.get(), max)));
            let fill = memo(move || Length::percent(percent_of(text_source.get(), max) as f32));
            track_attrs.push(keyed_attr("value", AttrKey::Value, Read::from(shown)));
            track_attrs.push(semantic_text(
                AttrKey::ValueMin,
                Read::Static("0".to_owned()),
            ));
            track_attrs.push(semantic_text(
                AttrKey::ValueMax,
                Read::Static(number_text(max)),
            ));
            let text = options.show_value.then(|| {
                let source = prop;
                let shown =
                    memo(move || format!("{}%", percent_of(source.get(), max).round() as i64));
                crate::ui_element(
                    "text",
                    Vec::new(),
                    value_text_styles(),
                    Vec::new(),
                    vec![PlanNode::Text(Read::from(shown))],
                )
            });
            (Read::from(fill), 0, text)
        }
        ProgressValue::Indeterminate => {
            track_attrs.push(semantic_state(AttrKey::Indeterminate, Read::Static(true)));
            (
                Read::Static(Length::percent(INDETERMINATE_PERCENT)),
                1,
                None,
            )
        }
    };
    let fill = crate::ui_element(
        "view",
        Vec::new(),
        fill_styles(options.tone, animation),
        vec![style_css("width", fill_width)],
        Vec::new(),
    );
    let track = crate::ui_element(
        "view",
        track_attrs,
        track_styles(options.size),
        Vec::new(),
        vec![fill],
    );
    // 没有数值文本时轨道本身就是组件根：不额外发布一个无名称的分组节点。
    let Some(text) = value_text else {
        return Ok(MountPlan::new(vec![track]));
    };
    let container = crate::ui_element(
        "view",
        Vec::new(),
        container_styles(),
        Vec::new(),
        vec![track, text],
    );
    Ok(MountPlan::new(vec![container]))
}

/// 夹取到 `[0, max]`；非有限值按 0 处理。
pub(super) fn clamp_progress(value: f64, max: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, max)
    } else {
        0.0
    }
}

/// 夹取后的值占上限的百分比（0–100）。
pub(super) fn percent_of(value: f64, max: f64) -> f64 {
    clamp_progress(value, max) / max * 100.0
}

pub(super) fn number_text(value: f64) -> String {
    format!("{value}")
}

pub(super) fn track_styles(size: ProgressSize) -> [&'static Sheet; 2] {
    let specific = match size {
        ProgressSize::Small => crate::ui_recipe!("h-1"),
        ProgressSize::Medium => crate::ui_recipe!("h-2"),
        ProgressSize::Large => crate::ui_recipe!("h-3"),
    };
    [
        specific,
        crate::ui_recipe!("w-full overflow-hidden rounded-full bg-muted"),
    ]
}

pub(super) fn container_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-col gap-1 w-full")
}

pub(super) fn value_text_styles() -> &'static Sheet {
    crate::ui_recipe!("text-xs text-muted-foreground text-end")
}

pub(super) fn fill_common_styles() -> &'static Sheet {
    crate::ui_recipe!("h-full rounded-full")
}

fn fill_styles(tone: ProgressTone, animation: usize) -> [&'static Sheet; 2] {
    let specific = match (tone, animation) {
        (ProgressTone::Accent, 0) => crate::ui_recipe!("bg-primary animate-none"),
        (ProgressTone::Accent, _) => crate::ui_recipe!("bg-primary animate-pulse"),
        (ProgressTone::Danger, 0) => crate::ui_recipe!("bg-destructive animate-none"),
        (ProgressTone::Danger, _) => crate::ui_recipe!("bg-destructive animate-pulse"),
        (ProgressTone::Neutral, 0) => crate::ui_recipe!("bg-muted-pressed animate-none"),
        (ProgressTone::Neutral, _) => crate::ui_recipe!("bg-muted-pressed animate-pulse"),
    };
    [specific, fill_common_styles()]
}
