//! `Meter`：已知范围内的标量测量与阈值语义色。
//!
//! 与 `Progress` 的区别是语义而不是外观：进度表达“任务完成了多少”，
//! 终点是 100%；测量表达“当前读数落在已知区间的哪里”，区间由 `min` /
//! `max` 给出，可选的低/高/最优阈值把区间分成三段并决定读数的告警级别。
//! 组件没有输入动作，UIA 的 RangeValue 因此只读；阈值本身不发布为 UIA
//! 属性，只影响 token 化的填充色与文档化语义。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{MountError, Read, memo};
use zenui_style::cascade::Sheet;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_style::{Color, Length, token::ColorToken};
use zenui_view::{PlanNode, keyed_attr, semantic_label, semantic_role, semantic_text, style_css};

use super::{NumberProp, require_label};

/// 测量条的高度档位。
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

fn number_text(value: f64) -> String {
    format!("{value}")
}

fn track_styles(size: ProgressSize) -> [&'static Sheet; 2] {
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

fn container_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-col gap-1 w-full")
}

fn value_text_styles() -> &'static Sheet {
    crate::ui_recipe!("text-xs text-muted-foreground text-end")
}

fn fill_common_styles() -> &'static Sheet {
    crate::ui_recipe!("h-full rounded-full")
}

/// 可选阈值的三个边界；三个值必须同时提供。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MeterThresholds {
    low: f64,
    high: f64,
    optimum: f64,
}

/// 一个读数相对阈值区间的位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MeterZone {
    /// 读数落在包含最优值的那一段。
    Optimum,
    /// 读数落在中间段，或最优值在中间段而读数在两侧。
    Suboptimal,
    /// 读数与最优值分处两侧端点段，是离最优最远的一段。
    Poor,
    /// 没有声明阈值，使用中性的强调色。
    Neutral,
}

impl MeterZone {
    /// 区段对应的主题颜色；阈值未声明时使用主强调色。
    pub(super) const fn color(self) -> ColorToken {
        match self {
            Self::Optimum => ColorToken::Success,
            Self::Suboptimal => ColorToken::Warning,
            Self::Poor => ColorToken::Destructive,
            Self::Neutral => ColorToken::Primary,
        }
    }
}

/// 读数在阈值三段中的分类。
///
/// 边界属于端点段：`value <= low` 是低段，`value >= high` 是高段，其余
/// 是中间段。最优值所在段是最优段；最优值在中间段时两个端点段同等次优；
/// 最优值在某一端点段时，另一端点是离最优最远的一段。
pub(super) fn classify(value: f64, thresholds: Option<MeterThresholds>) -> MeterZone {
    let Some(thresholds) = thresholds else {
        return MeterZone::Neutral;
    };
    let MeterThresholds { low, high, optimum } = thresholds;
    let value_band = band(value, low, high);
    let optimum_band = band(optimum, low, high);
    if value_band == optimum_band {
        MeterZone::Optimum
    } else if value_band == Band::Middle || optimum_band == Band::Middle {
        MeterZone::Suboptimal
    } else {
        MeterZone::Poor
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Band {
    Low,
    Middle,
    High,
}

const fn band(value: f64, low: f64, high: f64) -> Band {
    if value <= low {
        Band::Low
    } else if value >= high {
        Band::High
    } else {
        Band::Middle
    }
}

/// `Meter` 的区间、阈值、数值文本与高度选项。
#[derive(Clone, Debug)]
pub struct MeterOptions {
    min: f64,
    max: f64,
    thresholds: Option<MeterThresholds>,
    show_value: bool,
    size: ProgressSize,
}

impl Default for MeterOptions {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: 100.0,
            thresholds: None,
            show_value: false,
            size: ProgressSize::Medium,
        }
    }
}

impl MeterOptions {
    /// 全部使用默认值的选项：区间 `0..=100`，没有阈值与数值文本。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置区间下界；必须与上界一起构成有限且非空区间。
    #[must_use]
    pub fn min(mut self, min: f64) -> Self {
        self.min = min;
        self
    }

    /// 设置区间上界。
    #[must_use]
    pub fn max(mut self, max: f64) -> Self {
        self.max = max;
        self
    }

    /// 设置低、高与最优阈值；三者必须同时落在区间内且 `low < high`。
    #[must_use]
    pub fn thresholds(mut self, low: f64, high: f64, optimum: f64) -> Self {
        self.thresholds = Some(MeterThresholds { low, high, optimum });
        self
    }

    /// 在条后显示夹取后的读数文本。
    #[must_use]
    pub fn show_value(mut self, show: bool) -> Self {
        self.show_value = show;
        self
    }

    /// 设置轨道高度档位（`Small` 4px / `Medium` 8px / `Large` 12px）。
    #[must_use]
    pub fn size(mut self, size: ProgressSize) -> Self {
        self.size = size;
        self
    }

    fn validate(&self, component: &'static str) -> Result<(), MountError> {
        if !self.min.is_finite() || !self.max.is_finite() || self.min >= self.max {
            return Err(MountError::Component(component));
        }
        let Some(thresholds) = self.thresholds else {
            return Ok(());
        };
        if !thresholds.low.is_finite()
            || !thresholds.high.is_finite()
            || !thresholds.optimum.is_finite()
            || thresholds.low < self.min
            || thresholds.high > self.max
            || thresholds.low >= thresholds.high
            || thresholds.optimum < self.min
            || thresholds.optimum > self.max
        {
            return Err(MountError::Component(component));
        }
        Ok(())
    }
}

/// 已知范围内的标量测量条。
///
/// 读数来自 `value` 读源，展示前夹到 `[min, max]`；非有限值按区间下界
/// 处理。快照发布 `meter` 角色、夹取后的 `value`、`value-min` 与
/// `value-max`，UIA 从同一份语义派生只读 RangeValue。填充宽度是读数在
/// 区间中的百分比；填充色按阈值区段引用成功、警告、危险或主强调色
/// token，阈值未声明时保持中性强调色。
///
/// 阈值不进入 UIA：读取数值范围的客户端同样能读到区间，而“最优/次优”
/// 是展示语义，朗读文本由应用的可访问名称承载。
#[component(root = ::zenui_runtime)]
pub fn Meter(
    label: impl Into<String>,
    value: impl Into<NumberProp>,
    options: MeterOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "Meter")?;
    options.validate("Meter")?;
    let min = options.min;
    let max = options.max;
    let thresholds = options.thresholds;
    let value = value.into();
    let value_source = value.clone();
    let shown = memo(move || number_text(clamp_meter(value_source.get(), min, max)));
    let fill_width = {
        let value = value.clone();
        memo(move || Length::percent(meter_percent(value.get(), min, max) as f32))
    };
    let fill_color = memo(move || {
        Color::Token(classify(clamp_meter(value.get(), min, max), thresholds).color())
    });
    let track_attrs = vec![
        semantic_role(Role::Meter),
        semantic_label(Read::Static(label)),
        keyed_attr("value", AttrKey::Value, Read::from(shown)),
        semantic_text(AttrKey::ValueMin, Read::Static(number_text(min))),
        semantic_text(AttrKey::ValueMax, Read::Static(number_text(max))),
    ];
    let fill = crate::ui_element(
        "view",
        Vec::new(),
        fill_common_styles(),
        vec![
            style_css("width", fill_width),
            style_css("background-color", fill_color),
        ],
        Vec::new(),
    );
    let track = crate::ui_element(
        "view",
        track_attrs,
        track_styles(options.size),
        Vec::new(),
        vec![fill],
    );
    if !options.show_value {
        return Ok(MountPlan::new(vec![track]));
    }
    let text = crate::ui_element(
        "text",
        Vec::new(),
        value_text_styles(),
        Vec::new(),
        vec![PlanNode::Text(Read::from(shown))],
    );
    Ok(MountPlan::new(vec![crate::ui_element(
        "view",
        Vec::new(),
        container_styles(),
        Vec::new(),
        vec![track, text],
    )]))
}

/// 夹取到 `[min, max]`；非有限值按区间下界处理。
pub(super) fn clamp_meter(value: f64, min: f64, max: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    }
}

/// 夹取后的读数占区间的百分比（0–100）。
pub(super) fn meter_percent(value: f64, min: f64, max: f64) -> f64 {
    (clamp_meter(value, min, max) - min) / (max - min) * 100.0
}

#[cfg(test)]
mod tests {
    use super::{MeterThresholds, MeterZone, classify};

    const THRESHOLDS: MeterThresholds = MeterThresholds {
        low: 30.0,
        high: 70.0,
        optimum: 50.0,
    };

    #[test]
    fn thresholds_classify_into_three_bands() {
        assert_eq!(classify(10.0, Some(THRESHOLDS)), MeterZone::Suboptimal);
        assert_eq!(classify(30.0, Some(THRESHOLDS)), MeterZone::Suboptimal);
        assert_eq!(classify(50.0, Some(THRESHOLDS)), MeterZone::Optimum);
        assert_eq!(classify(70.0, Some(THRESHOLDS)), MeterZone::Suboptimal);
        assert_eq!(classify(90.0, Some(THRESHOLDS)), MeterZone::Suboptimal);
    }

    #[test]
    fn an_endpoint_optimum_makes_the_opposite_endpoint_the_worst() {
        let low_optimum = MeterThresholds {
            low: 30.0,
            high: 70.0,
            optimum: 10.0,
        };
        assert_eq!(classify(10.0, Some(low_optimum)), MeterZone::Optimum);
        assert_eq!(classify(50.0, Some(low_optimum)), MeterZone::Suboptimal);
        assert_eq!(classify(90.0, Some(low_optimum)), MeterZone::Poor);

        let high_optimum = MeterThresholds {
            low: 30.0,
            high: 70.0,
            optimum: 90.0,
        };
        assert_eq!(classify(90.0, Some(high_optimum)), MeterZone::Optimum);
        assert_eq!(classify(50.0, Some(high_optimum)), MeterZone::Suboptimal);
        assert_eq!(classify(10.0, Some(high_optimum)), MeterZone::Poor);
    }

    #[test]
    fn without_thresholds_the_meter_stays_neutral() {
        assert_eq!(classify(10.0, None), MeterZone::Neutral);
    }
}
