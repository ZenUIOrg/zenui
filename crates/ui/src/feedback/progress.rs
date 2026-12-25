//! 无样式部件化 `Progress` 原语（对齐 `@ui-sdk/core/progress`）：提供 `Progress`、`ProgressTrack`、
//! `ProgressIndicator`、`ProgressLabel`、`ProgressValue` 与显式 [`ProgressContext`]，零内建视觉样式。
//!
//! - 确定值发布 `role="progressbar"`、夹取后的 `value`、`value-min`、`value-max`、`--progress-value`
//!   与 `data-progressing` / `data-complete`；UIA 从同一份语义派生只读 `RangeValue`；
//! - 不确定值发布 `indeterminate` 状态与 `data-indeterminate`，省略 `value`/`value-min`/`value-max`；
//! - `ProgressIndicator` 通过内联 `width` 百分比驱动填充长度，在 RTL 下自然从行内起点延伸；
//! - `ProgressValue` 默认携带 `aria-hidden="true"`（避免读屏在 `RangeValue` 之外重复朗读百分比文本），
//!   并支持调用方 `children` 覆盖格式化输出。

use zenui_macro::{component, view};
use zenui_runtime::{Memo, MountError, Read, Signal, memo};
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_style::Length;
use zenui_style::vocabulary::{AttrKey, Role};
use zenui_view::{
    Children, PartContext, PartRenderer, PlanNode, attr, keyed_attr, semantic_role, semantic_state,
    semantic_text,
};

use super::NumberProp;

/// 不确定进度条的填充比例（35% 占位条，由皮肤层配合 `data-[indeterminate=]:animate-pulse`）。
const INDETERMINATE_PERCENT: f32 = 35.0;

/// 进度的三态语义（镜像 `@ui-sdk/core/progress` 的 `ProgressStatus`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProgressStatus {
    /// 未知进度（无确定数值）。
    #[default]
    Indeterminate,
    /// 进行中（`value < max`）。
    Progressing,
    /// 已完成（`value >= max`）。
    Complete,
}

impl ProgressStatus {
    /// 规范状态文本。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Indeterminate => "indeterminate",
            Self::Progressing => "progressing",
            Self::Complete => "complete",
        }
    }
}

/// 进度的读源：确定数值、不确定或可动态切换确定/不确定的 `Option<f64>`。
#[derive(Clone, Debug, Default)]
pub enum ProgressReading {
    /// 确定值；展示前夹到 `[min, max]`，非有限值按 `min` 处理。
    Determinate(NumberProp),
    /// 静态不确定进度。
    #[default]
    Indeterminate,
    /// 响应式可选值：`None` 为不确定，`Some(v)` 为确定值。
    DynamicOption(Read<Option<f64>>),
    /// 响应式可选 signal。
    SignalOption(Signal<Option<f64>>),
    /// 响应式可选 memo。
    MemoOption(Memo<Option<f64>>),
}

impl ProgressReading {
    /// 静态不确定进度。
    pub const fn indeterminate() -> Self {
        Self::Indeterminate
    }

    fn current_raw(&self) -> Option<f64> {
        match self {
            Self::Determinate(prop) => Some(prop.get()),
            Self::Indeterminate => None,
            Self::DynamicOption(read) => read.clone().read_tracked().ok().flatten(),
            Self::SignalOption(signal) => signal.try_get().ok().flatten(),
            Self::MemoOption(memo) => memo.try_get().ok().flatten(),
        }
    }

    fn is_static(&self) -> bool {
        matches!(
            self,
            Self::Indeterminate | Self::Determinate(NumberProp::Static(_))
        )
    }
}

impl From<f64> for ProgressReading {
    fn from(value: f64) -> Self {
        Self::Determinate(NumberProp::from(value))
    }
}

impl From<Option<f64>> for ProgressReading {
    fn from(value: Option<f64>) -> Self {
        match value {
            Some(v) => Self::Determinate(NumberProp::Static(v)),
            None => Self::Indeterminate,
        }
    }
}

impl From<NumberProp> for ProgressReading {
    fn from(value: NumberProp) -> Self {
        Self::Determinate(value)
    }
}

impl From<Signal<f64>> for ProgressReading {
    fn from(value: Signal<f64>) -> Self {
        Self::Determinate(NumberProp::Signal(value))
    }
}

impl From<Memo<f64>> for ProgressReading {
    fn from(value: Memo<f64>) -> Self {
        Self::Determinate(NumberProp::Memo(value))
    }
}

impl From<Read<f64>> for ProgressReading {
    fn from(value: Read<f64>) -> Self {
        Self::Determinate(NumberProp::Read(value))
    }
}

impl From<Signal<Option<f64>>> for ProgressReading {
    fn from(value: Signal<Option<f64>>) -> Self {
        Self::SignalOption(value)
    }
}

impl From<Memo<Option<f64>>> for ProgressReading {
    fn from(value: Memo<Option<f64>>) -> Self {
        Self::MemoOption(value)
    }
}

impl From<Read<Option<f64>>> for ProgressReading {
    fn from(value: Read<Option<f64>>) -> Self {
        Self::DynamicOption(value)
    }
}

/// 显式类型化进度上下文（遵循 ADR-0066）：封装范围 `[min, max]` 与读源，
/// 供 `Progress`、`ProgressTrack`、`ProgressIndicator`、`ProgressLabel` 与 `ProgressValue` 共享。
#[derive(Clone, Debug)]
pub struct ProgressContext {
    reading: ProgressReading,
    min: f64,
    max: f64,
}

impl Default for ProgressContext {
    fn default() -> Self {
        Self {
            reading: ProgressReading::Indeterminate,
            min: 0.0,
            max: 100.0,
        }
    }
}

impl ProgressContext {
    /// 以默认 `[0, 100]` 范围构造进度上下文。
    pub fn new(value: impl Into<ProgressReading>) -> Self {
        Self {
            reading: value.into(),
            min: 0.0,
            max: 100.0,
        }
    }

    /// 构造静态不确定进度上下文。
    pub fn indeterminate() -> Self {
        Self::default()
    }

    /// 设置下限（默认 `0.0`）。
    #[must_use]
    pub fn min(mut self, min: f64) -> Self {
        self.min = min;
        self
    }

    /// 设置上限（默认 `100.0`）。
    #[must_use]
    pub fn max(mut self, max: f64) -> Self {
        self.max = max;
        self
    }

    /// 当前配置的下限。
    pub const fn range_min(&self) -> f64 {
        self.min
    }

    /// 当前配置的上限。
    pub const fn range_max(&self) -> f64 {
        self.max
    }

    fn validate(&self, component: &'static str) -> Result<(), MountError> {
        if !self.min.is_finite()
            || !self.max.is_finite()
            || self.min >= self.max
            || !(self.max - self.min).is_finite()
        {
            return Err(MountError::Component(component));
        }
        Ok(())
    }

    fn is_indeterminate_read(&self) -> Read<bool> {
        if self.reading.is_static() {
            Read::Static(self.reading.current_raw().is_none())
        } else {
            let reading = self.reading.clone();
            Read::from(memo(move || reading.current_raw().is_none()))
        }
    }

    fn is_progressing_read(&self) -> Read<bool> {
        let min = self.min;
        let max = self.max;
        if self.reading.is_static() {
            Read::Static(
                status_of(self.reading.current_raw(), min, max) == ProgressStatus::Progressing,
            )
        } else {
            let reading = self.reading.clone();
            Read::from(memo(move || {
                status_of(reading.current_raw(), min, max) == ProgressStatus::Progressing
            }))
        }
    }

    fn is_complete_read(&self) -> Read<bool> {
        let min = self.min;
        let max = self.max;
        if self.reading.is_static() {
            Read::Static(
                status_of(self.reading.current_raw(), min, max) == ProgressStatus::Complete,
            )
        } else {
            let reading = self.reading.clone();
            Read::from(memo(move || {
                status_of(reading.current_raw(), min, max) == ProgressStatus::Complete
            }))
        }
    }

    fn indicator_width_read(&self) -> Read<Length> {
        let min = self.min;
        let max = self.max;
        if self.reading.is_static() {
            let pct = match self.reading.current_raw() {
                Some(v) => percent_in_range(v, min, max) as f32,
                None => INDETERMINATE_PERCENT,
            };
            Read::Static(Length::percent(pct))
        } else {
            let reading = self.reading.clone();
            Read::from(memo(move || {
                let pct = match reading.current_raw() {
                    Some(v) => percent_in_range(v, min, max) as f32,
                    None => INDETERMINATE_PERCENT,
                };
                Length::percent(pct)
            }))
        }
    }

    fn formatted_percent_read(&self) -> Read<String> {
        let min = self.min;
        let max = self.max;
        if self.reading.is_static() {
            let text = match self.reading.current_raw() {
                Some(v) => format!("{}%", percent_in_range(v, min, max).round() as i64),
                None => String::new(),
            };
            Read::Static(text)
        } else {
            let reading = self.reading.clone();
            Read::from(memo(move || match reading.current_raw() {
                Some(v) => format!("{}%", percent_in_range(v, min, max).round() as i64),
                None => String::new(),
            }))
        }
    }

    fn apply_status_attrs(&self, part: PartContext) -> PartContext {
        part.attr(attr("data-indeterminate", self.is_indeterminate_read()))
            .attr(attr("data-progressing", self.is_progressing_read()))
            .attr(attr("data-complete", self.is_complete_read()))
    }
}

impl From<f64> for ProgressContext {
    fn from(value: f64) -> Self {
        Self::new(value)
    }
}

impl From<Option<f64>> for ProgressContext {
    fn from(value: Option<f64>) -> Self {
        Self::new(value)
    }
}

impl From<ProgressReading> for ProgressContext {
    fn from(value: ProgressReading) -> Self {
        Self::new(value)
    }
}

impl From<Signal<f64>> for ProgressContext {
    fn from(value: Signal<f64>) -> Self {
        Self::new(value)
    }
}

impl From<Memo<f64>> for ProgressContext {
    fn from(value: Memo<f64>) -> Self {
        Self::new(value)
    }
}

impl From<Read<f64>> for ProgressContext {
    fn from(value: Read<f64>) -> Self {
        Self::new(value)
    }
}

impl From<Signal<Option<f64>>> for ProgressContext {
    fn from(value: Signal<Option<f64>>) -> Self {
        Self::new(value)
    }
}

impl From<Memo<Option<f64>>> for ProgressContext {
    fn from(value: Memo<Option<f64>>) -> Self {
        Self::new(value)
    }
}

impl From<Read<Option<f64>>> for ProgressContext {
    fn from(value: Read<Option<f64>>) -> Self {
        Self::new(value)
    }
}

impl From<&ProgressContext> for ProgressContext {
    fn from(value: &ProgressContext) -> Self {
        value.clone()
    }
}

/// 夹取到 `[min, max]`；非有限值按 `min` 处理，并把 `-0.0` 归一为 `0.0`。
pub(super) fn clamp_in_range(value: f64, min: f64, max: f64) -> f64 {
    let clamped = if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    };
    if clamped == 0.0 { 0.0 } else { clamped }
}

/// 夹取到 `[0, max]`；非有限值按 `0.0` 处理。
#[cfg(test)]
pub(super) fn clamp_progress(value: f64, max: f64) -> f64 {
    clamp_in_range(value, 0.0, max)
}

/// 夹取后的值在 `[min, max]` 中占的百分比（`0.0..=100.0`），并把 `-0.0` 归一为 `0.0`。
pub(super) fn percent_in_range(value: f64, min: f64, max: f64) -> f64 {
    let span = max - min;
    if !min.is_finite() || !max.is_finite() || max <= min || !span.is_finite() {
        return 0.0;
    }
    let pct = (clamp_in_range(value, min, max) - min) / span * 100.0;
    if pct == 0.0 { 0.0 } else { pct }
}

/// 夹取后的值占 `[0, max]` 的百分比（`0.0..=100.0`）。
#[cfg(test)]
pub(super) fn percent_of(value: f64, max: f64) -> f64 {
    percent_in_range(value, 0.0, max)
}

/// 推导进度的三态语义。
pub(super) fn status_of(raw: Option<f64>, min: f64, max: f64) -> ProgressStatus {
    let Some(value) = raw else {
        return ProgressStatus::Indeterminate;
    };
    if clamp_in_range(value, min, max) >= max {
        ProgressStatus::Complete
    } else {
        ProgressStatus::Progressing
    }
}

fn format_number(value: f64) -> String {
    let normalized = if value == 0.0 { 0.0 } else { value };
    format!("{normalized}")
}

fn format_css_percent(pct: f64) -> String {
    let rounded = (pct * 1e4).round() / 1e4;
    let normalized = if rounded == 0.0 { 0.0 } else { rounded };
    format!("{normalized}%")
}

fn resolve_context(
    context: Option<ProgressContext>,
    min: Option<f64>,
    max: Option<f64>,
) -> ProgressContext {
    let mut ctx = context.unwrap_or_default();
    if let Some(min) = min {
        ctx.min = min;
    }
    if let Some(max) = max {
        ctx.max = max;
    }
    ctx
}

/// 无样式 `Progress` 根部件（发布 `role="progressbar"`、只读 `RangeValue` 与三态 `data-*`）。
#[component(root = ::zenui_runtime)]
pub fn Progress(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let ctx = resolve_context(value, min, max);
    ctx.validate("Progress")?;
    let range_min = ctx.min;
    let range_max = ctx.max;

    let mut part =
        ctx.apply_status_attrs(PartContext::new().attr(semantic_role(Role::ProgressBar)));

    if ctx.reading.is_static() {
        match ctx.reading.current_raw() {
            Some(raw) => {
                let clamped = clamp_in_range(raw, range_min, range_max);
                let pct = percent_in_range(raw, range_min, range_max);
                part = part
                    .attr(keyed_attr(
                        "value",
                        AttrKey::Value,
                        Read::Static(format_number(clamped)),
                    ))
                    .attr(semantic_text(
                        AttrKey::ValueMin,
                        Read::Static(format_number(range_min)),
                    ))
                    .attr(semantic_text(
                        AttrKey::ValueMax,
                        Read::Static(format_number(range_max)),
                    ))
                    .css_style("--progress-value", format_css_percent(pct));
            }
            None => {
                part = part.attr(semantic_state(AttrKey::Indeterminate, Read::Static(true)));
            }
        }
    } else {
        let reading_val = ctx.reading.clone();
        let shown_val = memo(move || {
            reading_val
                .current_raw()
                .map(|raw| format_number(clamp_in_range(raw, range_min, range_max)))
        });
        let reading_min = ctx.reading.clone();
        let shown_min = memo(move || match reading_min.current_raw() {
            Some(_) => format_number(range_min),
            None => String::new(),
        });
        let reading_max = ctx.reading.clone();
        let shown_max = memo(move || match reading_max.current_raw() {
            Some(_) => format_number(range_max),
            None => String::new(),
        });
        let reading_css = ctx.reading.clone();
        let css_pct = memo(move || match reading_css.current_raw() {
            Some(raw) => format_css_percent(percent_in_range(raw, range_min, range_max)),
            None => String::from("initial"),
        });

        part = part
            .attr(keyed_attr("value", AttrKey::Value, Read::from(shown_val)))
            .attr(semantic_text(AttrKey::ValueMin, Read::from(shown_min)))
            .attr(semantic_text(AttrKey::ValueMax, Read::from(shown_max)))
            .attr(semantic_state(
                AttrKey::Indeterminate,
                ctx.is_indeterminate_read(),
            ))
            .css_style("--progress-value", Read::from(css_pct));
    }

    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 无样式 `ProgressTrack` 部件：承载指示器轨道并同步三态 `data-*`。
#[component(root = ::zenui_runtime)]
pub fn ProgressTrack(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let ctx = resolve_context(value, min, max);
    ctx.validate("ProgressTrack")?;
    let mut part = ctx.apply_status_attrs(PartContext::new());
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 无样式 `ProgressIndicator` 部件：通过内联 `width` 百分比驱动填充进度条并同步三态 `data-*`。
#[component(root = ::zenui_runtime)]
pub fn ProgressIndicator(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let ctx = resolve_context(value, min, max);
    ctx.validate("ProgressIndicator")?;
    let mut part = ctx
        .apply_status_attrs(PartContext::new())
        .css_style("width", ctx.indicator_width_read());
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 无样式 `ProgressLabel` 部件：承载进度条名称标签并同步三态 `data-*`（配合 `ref` 与根的 `labelled-by`）。
#[component(root = ::zenui_runtime)]
pub fn ProgressLabel(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let ctx = resolve_context(value, min, max);
    ctx.validate("ProgressLabel")?;
    let mut part = ctx.apply_status_attrs(PartContext::new());
    if let Some(children) = children {
        part = part.children(children);
    }
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <view part={part} /> }
}

/// 无样式 `ProgressValue` 部件：展示格式化百分比文本（或自定义 `children`），
/// 默认 `aria-hidden="true"` 避免与 `ProgressBar` 的 `RangeValue` 重复朗读。
#[component(root = ::zenui_runtime)]
pub fn ProgressValue(
    #[optional] value: Option<ProgressContext>,
    #[optional] min: Option<f64>,
    #[optional] max: Option<f64>,
    #[optional] render: Option<PartRenderer>,
    #[optional] children: Option<Children>,
) -> MountResult<MountPlan> {
    let ctx = resolve_context(value, min, max);
    ctx.validate("ProgressValue")?;
    let mut part = ctx
        .apply_status_attrs(PartContext::new())
        .attr(semantic_state(AttrKey::AriaHidden, Read::Static(true)));
    let resolved_children = children.unwrap_or_else(|| {
        let formatted = ctx.formatted_percent_read();
        Children::from(move || Ok(MountPlan::new(vec![PlanNode::Text(formatted)])))
    });
    part = part.children(resolved_children);
    if let Some(render) = render {
        return render.render(part);
    }
    view! { root = ::zenui_runtime; <text part={part} /> }
}
