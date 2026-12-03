//! `Progress`：确定值与不确定值的进度显示。

use std::sync::LazyLock;

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{MountError, Read, memo};
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Length, StyleDeclaration};
use zenui_view::{
    PlanNode, keyed_attr, semantic_label, semantic_role, semantic_state, semantic_text,
    style_width, styled_element,
};

use super::{NumberProp, parse_table, parsed_classes, require_label};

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

impl ProgressSize {
    const fn index(self) -> usize {
        match self {
            Self::Small => 0,
            Self::Medium => 1,
            Self::Large => 2,
        }
    }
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

impl ProgressTone {
    const fn index(self) -> usize {
        match self {
            Self::Accent => 0,
            Self::Danger => 1,
            Self::Neutral => 2,
        }
    }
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
                styled_element(
                    "text",
                    Vec::new(),
                    VALUE_TEXT.as_slice(),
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
    let fill = styled_element(
        "view",
        Vec::new(),
        fill_styles(options.tone, animation),
        vec![style_width(fill_width)],
        Vec::new(),
    );
    let track = styled_element(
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
    let container = styled_element(
        "view",
        Vec::new(),
        CONTAINER_STYLES.as_slice(),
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

pub(super) fn track_styles(size: ProgressSize) -> &'static [StyleDeclaration] {
    TRACK_STYLES[size.index()].as_slice()
}

pub(super) fn container_styles() -> &'static [StyleDeclaration] {
    CONTAINER_STYLES.as_slice()
}

pub(super) fn value_text_styles() -> &'static [StyleDeclaration] {
    VALUE_TEXT.as_slice()
}

fn fill_styles(tone: ProgressTone, animation: usize) -> &'static [StyleDeclaration] {
    FILL_STYLES[tone.index() * 2 + animation].as_slice()
}

const CONTAINER_CLASSES: &str = "flex flex-col gap-1 w-full";

const TRACK_COMMON: &str = "w-full overflow-hidden rounded-full bg-control";

/// 行按尺寸；列只是三项高度字面量，与 [`ProgressSize`] 顺序一致。
const TRACK_TABLE: [[&str; 3]; 1] = [["h-1", "h-2", "h-3"]];

pub(super) const FILL_COMMON: &str = "h-full rounded-full";

/// 行按 [`ProgressTone`]，列按确定值/不确定值；不确定值随脉冲呼吸。
const FILL_TABLE: [[&str; 2]; 3] = [
    ["bg-accent animate-none", "bg-accent animate-pulse"],
    ["bg-danger animate-none", "bg-danger animate-pulse"],
    [
        "bg-control-pressed animate-none",
        "bg-control-pressed animate-pulse",
    ],
];

const VALUE_TEXT_CLASSES: &str = "text-xs text-muted text-end";

static CONTAINER_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed_classes(CONTAINER_CLASSES));
static TRACK_STYLES: LazyLock<Vec<Vec<StyleDeclaration>>> =
    LazyLock::new(|| parse_table(&TRACK_TABLE, TRACK_COMMON));
static FILL_STYLES: LazyLock<Vec<Vec<StyleDeclaration>>> =
    LazyLock::new(|| parse_table(&FILL_TABLE, FILL_COMMON));
static VALUE_TEXT: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed_classes(VALUE_TEXT_CLASSES));
