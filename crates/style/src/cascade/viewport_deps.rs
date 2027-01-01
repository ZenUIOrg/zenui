//! 视口与设备像素比（DPR）依赖追踪（动态求值追踪 + 编译期 `@media` 断点提取）。
//!
//! 为增量视口重排提供数学完备的双源依赖契约：
//! - **动态追踪（[`ViewportUseFlags`] + [`ViewportUseScope`]）**：在单源长度求值咽喉
//!   [`super::calc_eval::eval_dimension`] 中记录本次 `Resolve` 或 `@keyframes` 预编译是否实际读取了
//!   视口宽高（`vw`/`vh`/`vi`/`vb`/`vmin`/`vmax`、`calc()`、自定义属性 `var()`、`@property` 初始值、
//!   无容器祖先回退视口的 `cqw`/`cqh`、`@container (width > 10vw)` 等）；
//! - **编译期静态提取（[`ViewportMediaDeps`] → [`EvaluatedViewportMedia`]）**：在样式表编译期从全部规则、
//!   `@property`、`@keyframes` 与 `@layer` 的 `@media` 条件中提取精确断点表达与动态/方向/纵横比标志，
//!   用于捕获初始求值为 `false` 但在视口跨越断点后翻转为 `true` 的规则。
//!
//! 对外仅暴露 [`ViewportUseFlags`] 与 [`EvaluatedViewportMedia`]（纯 Tier-1 数值类型，不泄露 `zenui-css` AST）。

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::{BitOr, BitOrAssign};
use std::sync::Arc;

use zenui_css_ir::at_rule::{MediaFeature, MediaQueryList};
use zenui_css_ir::parser::{LayerOrderDecl, RuleCondition};
use zenui_css_ir::value::{CalcExpr, CalcMathArg, CssColor, CssValue, Unit};

use super::facts::Environment;
use super::matcher_media_supports::{
    eval_media_number, eval_media_resolution_dppx, eval_query_length_px,
};
use super::sheet::{CompiledPropertyRule, CompiledRule};
use super::types::FixedPx;

/// 单次样式解析或关键帧编译实际读取的视口/DPR 轴位掩码。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ViewportUseFlags(u8);

impl ViewportUseFlags {
    /// 未读取任何视口尺寸或 DPR。
    pub const NONE: Self = Self(0);
    /// 读取了视口宽度（`vw`/`dvw`/`svw`/`lvw`/`vi`/`vmin`/`vmax` 或无容器回退的 `cqw`/`cqi`）。
    pub const WIDTH: Self = Self(1 << 0);
    /// 读取了视口高度（`vh`/`dvh`/`svh`/`lvh`/`vb`/`vmin`/`vmax` 或无容器回退的 `cqh`/`cqb`）。
    pub const HEIGHT: Self = Self(1 << 1);
    /// 读取了设备像素比（供调用方聚合与未来动态 DPR 表达式保留；静态 `@media (resolution)`
    /// 与 `-webkit-device-pixel-ratio` 由编译期 [`EvaluatedViewportMedia`] 完备覆盖）。
    pub const DPR: Self = Self(1 << 2);
    /// 读取了容器查询长度单位（`cqw`/`cqh`/`cqi`/`cqb`/`cqmin`/`cqmax`，无论是否命中容器测量或回退视口）。
    pub const CONTAINER_UNIT: Self = Self(1 << 3);

    /// 从原始位构造。
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & 0b1111)
    }

    /// 返回底层位掩码。
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// 是否未设置任何位。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 是否包含 `other` 的全部位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 是否与 `other` 有任意交集位。
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    /// 返回两个掩码的并集。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOr for ViewportUseFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for ViewportUseFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

thread_local! {
    static ACTIVE_VIEWPORT_USE: Cell<u8> = const { Cell::new(0) };
}

/// 在当前线程活动追踪作用域内登记一次视口轴读取。
#[inline]
pub(crate) fn record_viewport_use(flags: ViewportUseFlags) {
    if flags.is_empty() {
        return;
    }
    ACTIVE_VIEWPORT_USE.with(|cell| {
        cell.set(cell.get() | flags.bits());
    });
}

/// 异常安全（RAII）的线程局部视口读取追踪作用域；离开或 panic 展开时自动恢复外层保存值。
///
/// 本作用域执行严格**隔离**语义：进入时暂存外层累计位并清零当前位，离开时还原外层原值
/// （不向外层合并内层读取位），以隔离嵌套的独立求值（如编译期 `@media` 断点预求值）。
pub(crate) struct ViewportUseScope {
    saved: u8,
    active: bool,
}

impl ViewportUseScope {
    /// 进入独立追踪作用域并清零当前累计位。
    #[inline]
    pub(crate) fn enter() -> Self {
        let saved = ACTIVE_VIEWPORT_USE.with(|cell| cell.replace(0));
        Self {
            saved,
            active: true,
        }
    }

    /// 结束追踪作用域，恢复外层状态并返回本作用域内记录的 [`ViewportUseFlags`]。
    #[inline]
    pub(crate) fn finish(mut self) -> ViewportUseFlags {
        self.active = false;
        let used = ACTIVE_VIEWPORT_USE.with(|cell| cell.replace(self.saved));
        ViewportUseFlags::from_bits(used)
    }
}

impl Drop for ViewportUseScope {
    fn drop(&mut self) {
        if self.active {
            ACTIVE_VIEWPORT_USE.with(|cell| cell.set(self.saved));
        }
    }
}

/// `@media` 中与 DPR 相关的静态表达式种类（用于精确按 `eval_media_feature` 单源求值）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MediaDprExpr {
    Resolution(CssValue),
    DevicePixelRatio(CssValue),
}

/// 样式表编译期提取的 `@media` 视口/DPR 依赖摘要（保持 `ReadsNothing`，不读取环境）。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ViewportMediaDeps {
    pub(crate) width_exprs: Box<[CssValue]>,
    pub(crate) height_exprs: Box<[CssValue]>,
    pub(crate) dpr_exprs: Box<[MediaDprExpr]>,
    pub(crate) has_zero_width_bool: bool,
    pub(crate) has_zero_height_bool: bool,
    pub(crate) has_zero_dpr_bool: bool,
    pub(crate) has_dynamic_width_media: bool,
    pub(crate) has_dynamic_height_media: bool,
    pub(crate) has_dynamic_dpr_media: bool,
    pub(crate) has_orientation_media: bool,
    pub(crate) has_aspect_ratio_media: bool,
    pub(crate) affects_doc_rules: bool,
    pub(crate) affects_keyframes: bool,
}

impl ViewportMediaDeps {
    /// 是否完全不包含任何视口或 DPR 相关的 `@media` 依赖。
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.width_exprs.is_empty()
            && self.height_exprs.is_empty()
            && self.dpr_exprs.is_empty()
            && !self.has_zero_width_bool
            && !self.has_zero_height_bool
            && !self.has_zero_dpr_bool
            && !self.has_dynamic_width_media
            && !self.has_dynamic_height_media
            && !self.has_dynamic_dpr_media
            && !self.has_orientation_media
            && !self.has_aspect_ratio_media
    }

    /// 在给定初始根字号下将编译期 `@media` 表达式求值为排序去重的纯数值断点表。
    #[must_use]
    pub(crate) fn evaluate(&self, initial_root_font_size: FixedPx) -> EvaluatedViewportMedia {
        if self.is_empty() {
            return EvaluatedViewportMedia::default();
        }
        let _isolate = ViewportUseScope::enter();
        let env = Environment {
            initial_root_font_size,
            ..Environment::default()
        };
        let mut width_breakpoints =
            Vec::with_capacity(self.width_exprs.len() + usize::from(self.has_zero_width_bool));
        if self.has_zero_width_bool {
            width_breakpoints.push(0.0);
        }
        for expr in &self.width_exprs {
            if let Some(px) = eval_query_length_px(expr, &env)
                && px.is_finite()
            {
                width_breakpoints.push(px);
            }
        }
        let mut height_breakpoints =
            Vec::with_capacity(self.height_exprs.len() + usize::from(self.has_zero_height_bool));
        if self.has_zero_height_bool {
            height_breakpoints.push(0.0);
        }
        for expr in &self.height_exprs {
            if let Some(px) = eval_query_length_px(expr, &env)
                && px.is_finite()
            {
                height_breakpoints.push(px);
            }
        }
        let mut dpr_breakpoints =
            Vec::with_capacity(self.dpr_exprs.len() + usize::from(self.has_zero_dpr_bool));
        if self.has_zero_dpr_bool {
            dpr_breakpoints.push(0.0);
        }
        for expr in &self.dpr_exprs {
            let val = match expr {
                MediaDprExpr::Resolution(v) => eval_media_resolution_dppx(v, &env),
                MediaDprExpr::DevicePixelRatio(v) => eval_media_number(v, &env),
            };
            if let Some(v) = val
                && v.is_finite()
            {
                // 与 `eval_media_feature` 对齐 `f32` 比较精度。
                dpr_breakpoints.push(f64::from(v as f32));
            }
        }
        let mut out = EvaluatedViewportMedia {
            width_breakpoints,
            height_breakpoints,
            dpr_breakpoints,
            has_dynamic_width_media: self.has_dynamic_width_media,
            has_dynamic_height_media: self.has_dynamic_height_media,
            has_dynamic_dpr_media: self.has_dynamic_dpr_media,
            has_orientation_media: self.has_orientation_media,
            has_aspect_ratio_media: self.has_aspect_ratio_media,
            affects_doc_rules: self.affects_doc_rules,
            affects_keyframes: self.affects_keyframes,
        };
        out.finalize_sorted();
        out
    }
}

/// 面向渲染树增量视口索引的纯 Tier-1 数值 `@media` 断点摘要（零 `zenui-css` 类型暴露）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EvaluatedViewportMedia {
    /// 排序去重后的宽度断点（逻辑像素）。
    pub width_breakpoints: Vec<f64>,
    /// 排序去重后的高度断点（逻辑像素）。
    pub height_breakpoints: Vec<f64>,
    /// 排序去重后的 DPR / 分辨率断点（`dppx`）。
    pub dpr_breakpoints: Vec<f64>,
    /// 是否存在表达式本身依赖视口宽度的动态 `@media` 条件（如 `calc(50vw)`）。
    pub has_dynamic_width_media: bool,
    /// 是否存在表达式本身依赖视口高度的动态 `@media` 条件（如 `calc(50vh)`）。
    pub has_dynamic_height_media: bool,
    /// 是否存在动态 DPR `@media` 条件。
    pub has_dynamic_dpr_media: bool,
    /// 是否存在 `orientation` 查询（仅在 `(h >= w)` 翻转时失效）。
    pub has_orientation_media: bool,
    /// 是否存在 `aspect-ratio` 查询。
    pub has_aspect_ratio_media: bool,
    /// 是否存在受视口 `@media` 门控的文档级规则（`@layer` / `@property` / `@keyframes`）。
    pub affects_doc_rules: bool,
    /// 是否存在受视口 `@media` 门控的 `@keyframes` 规则。
    pub affects_keyframes: bool,
}

/// 断点穿越判定的保守容差：覆写一切定点量化与浮点尾数误差，确保 `<`/`<=`/`>`/`>=`/`=` 零漏判。
const BREAKPOINT_CROSS_EPS: f64 = 1e-4;

fn sort_and_dedup_f64(values: &mut Vec<f64>) {
    values.retain(|v| v.is_finite());
    super::sort_util::sort_f64s(values);
    values.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
}

#[inline]
fn sorted_axis_crossed(breakpoints: &[f64], v1: f64, v2: f64) -> bool {
    if breakpoints.is_empty() {
        return false;
    }
    debug_assert!(
        breakpoints.windows(2).all(|w| w[0] <= w[1]),
        "EvaluatedViewportMedia breakpoints must be sorted via finalize_sorted()"
    );
    let lo = v1.min(v2) - BREAKPOINT_CROSS_EPS;
    let hi = v1.max(v2) + BREAKPOINT_CROSS_EPS;
    let idx = breakpoints.partition_point(|&b| b < lo);
    breakpoints.get(idx).is_some_and(|&b| b <= hi)
}

impl EvaluatedViewportMedia {
    /// 是否完全没有任何视口或 DPR 相关的 `@media` 依赖。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.width_breakpoints.is_empty()
            && self.height_breakpoints.is_empty()
            && self.dpr_breakpoints.is_empty()
            && !self.has_dynamic_width_media
            && !self.has_dynamic_height_media
            && !self.has_dynamic_dpr_media
            && !self.has_orientation_media
            && !self.has_aspect_ratio_media
    }

    /// 合并另一份断点摘要（合并完毕后需调用 [`Self::finalize_sorted`]）。
    pub fn merge_from(&mut self, other: &Self) {
        self.width_breakpoints
            .extend_from_slice(&other.width_breakpoints);
        self.height_breakpoints
            .extend_from_slice(&other.height_breakpoints);
        self.dpr_breakpoints
            .extend_from_slice(&other.dpr_breakpoints);
        self.has_dynamic_width_media |= other.has_dynamic_width_media;
        self.has_dynamic_height_media |= other.has_dynamic_height_media;
        self.has_dynamic_dpr_media |= other.has_dynamic_dpr_media;
        self.has_orientation_media |= other.has_orientation_media;
        self.has_aspect_ratio_media |= other.has_aspect_ratio_media;
        self.affects_doc_rules |= other.affects_doc_rules;
        self.affects_keyframes |= other.affects_keyframes;
    }

    /// 对三个轴的断点数组排序并去重，供 $O(\log B)$ 二分查询。
    pub fn finalize_sorted(&mut self) {
        sort_and_dedup_f64(&mut self.width_breakpoints);
        sort_and_dedup_f64(&mut self.height_breakpoints);
        sort_and_dedup_f64(&mut self.dpr_breakpoints);
    }

    /// 判断视口从 `(old_w, old_h, old_dpr)` 变为 `(new_w, new_h, new_dpr)` 是否可能翻转本摘要中的任意 `@media` 条件。
    ///
    /// 数学完备性保证：返回 `false` 时，本摘要涵盖的全部 `@media` 查询真值严格不变（零漏判）。
    #[must_use]
    pub fn crossed(
        &self,
        old_w: f64,
        new_w: f64,
        old_h: f64,
        new_h: f64,
        old_dpr: f64,
        new_dpr: f64,
    ) -> bool {
        let w_changed = old_w != new_w;
        let h_changed = old_h != new_h;
        let old_dpr_f32 = f64::from(old_dpr as f32);
        let new_dpr_f32 = f64::from(new_dpr as f32);
        let dpr_changed = old_dpr_f32 != new_dpr_f32;

        if w_changed
            && (self.has_dynamic_width_media
                || sorted_axis_crossed(&self.width_breakpoints, old_w, new_w))
        {
            return true;
        }
        if h_changed
            && (self.has_dynamic_height_media
                || sorted_axis_crossed(&self.height_breakpoints, old_h, new_h))
        {
            return true;
        }
        if dpr_changed
            && (self.has_dynamic_dpr_media
                || sorted_axis_crossed(&self.dpr_breakpoints, old_dpr_f32, new_dpr_f32))
        {
            return true;
        }
        if self.has_orientation_media
            && (w_changed || h_changed)
            && ((old_h >= old_w) != (new_h >= new_w))
        {
            return true;
        }
        if self.has_aspect_ratio_media && (w_changed || h_changed) {
            // 任一轴在零与非零间切换（含 `(0, 0) <-> (w, h)`、`(0, 0) <-> (w, 0)` 与 `(0, 0) <-> (0, h)`）
            // 均会翻转 `aspect-ratio` 比较真值，而交叉乘法此时退化为 `0 == 0`；交叉乘溢出时亦保守视为穿越。
            if (old_w == 0.0) != (new_w == 0.0) || (old_h == 0.0) != (new_h == 0.0) {
                return true;
            }
            let lhs = old_w * new_h;
            let rhs = new_w * old_h;
            if !lhs.is_finite() || !rhs.is_finite() || lhs != rhs {
                return true;
            }
        }
        false
    }
}

#[derive(Default)]
struct MediaDepsBuilder {
    width_exprs: Vec<CssValue>,
    height_exprs: Vec<CssValue>,
    dpr_exprs: Vec<MediaDprExpr>,
    has_zero_width_bool: bool,
    has_zero_height_bool: bool,
    has_zero_dpr_bool: bool,
    has_dynamic_width_media: bool,
    has_dynamic_height_media: bool,
    has_dynamic_dpr_media: bool,
    has_orientation_media: bool,
    has_aspect_ratio_media: bool,
    affects_doc_rules: bool,
    affects_keyframes: bool,
    /// 按 `Arc<RuleCondition>` 指针地址去重：同一表内被多条规则/`@property`/`@keyframes`
    /// 共享的 `@media` 条件仅遍历并采集一次，阻断共享高扇出条件触发 O(rules × features) 克隆放大。
    /// 提取全程所有 `Arc<RuleCondition>` 均由入参切片保活，不存在地址复用 ABA。
    seen_media: HashMap<usize, bool>,
}

impl MediaDepsBuilder {
    fn is_empty(&self) -> bool {
        self.width_exprs.is_empty()
            && self.height_exprs.is_empty()
            && self.dpr_exprs.is_empty()
            && !self.has_zero_width_bool
            && !self.has_zero_height_bool
            && !self.has_zero_dpr_bool
            && !self.has_dynamic_width_media
            && !self.has_dynamic_height_media
            && !self.has_dynamic_dpr_media
            && !self.has_orientation_media
            && !self.has_aspect_ratio_media
    }

    fn finish(self) -> ViewportMediaDeps {
        ViewportMediaDeps {
            width_exprs: self.width_exprs.into_boxed_slice(),
            height_exprs: self.height_exprs.into_boxed_slice(),
            dpr_exprs: self.dpr_exprs.into_boxed_slice(),
            has_zero_width_bool: self.has_zero_width_bool,
            has_zero_height_bool: self.has_zero_height_bool,
            has_zero_dpr_bool: self.has_zero_dpr_bool,
            has_dynamic_width_media: self.has_dynamic_width_media,
            has_dynamic_height_media: self.has_dynamic_height_media,
            has_dynamic_dpr_media: self.has_dynamic_dpr_media,
            has_orientation_media: self.has_orientation_media,
            has_aspect_ratio_media: self.has_aspect_ratio_media,
            affects_doc_rules: self.affects_doc_rules,
            affects_keyframes: self.affects_keyframes,
        }
    }

    fn record_conditions(
        &mut self,
        conditions: &[Arc<RuleCondition>],
        is_doc_rule: bool,
        is_keyframes: bool,
    ) -> bool {
        let mut any_vp = false;
        for cond in conditions {
            if let RuleCondition::Media(list) = cond.as_ref() {
                let key = Arc::as_ptr(cond) as usize;
                let has_vp = if let Some(&cached) = self.seen_media.get(&key) {
                    cached
                } else {
                    let computed = self.record_media_query_list(list);
                    self.seen_media.insert(key, computed);
                    computed
                };
                any_vp |= has_vp;
            }
        }
        if any_vp {
            if is_doc_rule {
                self.affects_doc_rules = true;
            }
            if is_keyframes {
                self.affects_keyframes = true;
            }
        }
        any_vp
    }

    fn record_media_query_list(&mut self, list: &MediaQueryList) -> bool {
        let mut any_vp = false;
        for query in &list.queries {
            for feat in &query.features {
                any_vp |= self.record_media_feature(feat);
            }
        }
        any_vp
    }

    fn record_media_feature(&mut self, feat: &MediaFeature) -> bool {
        match feat {
            MediaFeature::Width { value, .. } => {
                let axes = css_value_viewport_axes(value);
                if axes.is_empty() {
                    self.width_exprs.push(value.clone());
                } else {
                    self.has_dynamic_width_media = true;
                    if axes.contains(ViewportUseFlags::HEIGHT) {
                        self.has_dynamic_height_media = true;
                    }
                }
                true
            }
            MediaFeature::Height { value, .. } => {
                let axes = css_value_viewport_axes(value);
                if axes.is_empty() {
                    self.height_exprs.push(value.clone());
                } else {
                    self.has_dynamic_height_media = true;
                    if axes.contains(ViewportUseFlags::WIDTH) {
                        self.has_dynamic_width_media = true;
                    }
                }
                true
            }
            MediaFeature::AspectRatio { value, .. } => {
                self.has_aspect_ratio_media = true;
                let axes = css_value_viewport_axes(value);
                if axes.contains(ViewportUseFlags::WIDTH) {
                    self.has_dynamic_width_media = true;
                }
                if axes.contains(ViewportUseFlags::HEIGHT) {
                    self.has_dynamic_height_media = true;
                }
                true
            }
            MediaFeature::Resolution { value, .. } => {
                let axes = css_value_viewport_axes(value);
                if axes.is_empty() {
                    self.dpr_exprs.push(MediaDprExpr::Resolution(value.clone()));
                } else {
                    self.has_dynamic_dpr_media = true;
                    if axes.contains(ViewportUseFlags::WIDTH) {
                        self.has_dynamic_width_media = true;
                    }
                    if axes.contains(ViewportUseFlags::HEIGHT) {
                        self.has_dynamic_height_media = true;
                    }
                }
                true
            }
            MediaFeature::DevicePixelRatio { value, .. } => {
                let axes = css_value_viewport_axes(value);
                if axes.is_empty() {
                    self.dpr_exprs
                        .push(MediaDprExpr::DevicePixelRatio(value.clone()));
                } else {
                    self.has_dynamic_dpr_media = true;
                    if axes.contains(ViewportUseFlags::WIDTH) {
                        self.has_dynamic_width_media = true;
                    }
                    if axes.contains(ViewportUseFlags::HEIGHT) {
                        self.has_dynamic_height_media = true;
                    }
                }
                true
            }
            MediaFeature::Orientation(_) => {
                self.has_orientation_media = true;
                true
            }
            MediaFeature::Color { value, .. }
            | MediaFeature::Monochrome { value, .. }
            | MediaFeature::ColorIndex { value, .. } => self.record_value_dynamic_axes(value),
            MediaFeature::Other { name, value: None } => match name.as_str() {
                "width" => {
                    self.has_zero_width_bool = true;
                    true
                }
                "height" => {
                    self.has_zero_height_bool = true;
                    true
                }
                "resolution" | "-webkit-device-pixel-ratio" => {
                    self.has_zero_dpr_bool = true;
                    true
                }
                _ => false,
            },
            MediaFeature::Other {
                value: Some(val), ..
            } => self.record_value_dynamic_axes(val),
            MediaFeature::PrefersColorScheme(_)
            | MediaFeature::PrefersReducedMotion(_)
            | MediaFeature::PrefersContrast(_)
            | MediaFeature::ForcedColors(_)
            | MediaFeature::Pointer(_)
            | MediaFeature::AnyPointer(_)
            | MediaFeature::Hover(_)
            | MediaFeature::AnyHover(_) => false,
        }
    }

    fn record_value_dynamic_axes(&mut self, value: &CssValue) -> bool {
        let axes = css_value_viewport_axes(value);
        if axes.contains(ViewportUseFlags::WIDTH) {
            self.has_dynamic_width_media = true;
        }
        if axes.contains(ViewportUseFlags::HEIGHT) {
            self.has_dynamic_height_media = true;
        }
        !axes.is_empty()
    }
}

/// 单源提取整张样式表的自身与后代传播 `@media` 视口/DPR 依赖摘要。
///
/// 在 `@media` 查询上下文中，`cqw`/`cqh`/`cqi`/`cqb`/`cqmin`/`cqmax` 按规范始终解析为小视口宽高，
/// 因此由 [`css_value_viewport_axes`] 一并视为动态视口依赖。
pub(crate) fn extract_sheet_viewport_media_deps(
    rules: &[CompiledRule],
    properties: &[CompiledPropertyRule],
    keyframe_conditions: &[Arc<[Arc<RuleCondition>]>],
    layer_order: &[LayerOrderDecl],
) -> (ViewportMediaDeps, ViewportMediaDeps) {
    let mut self_builder = MediaDepsBuilder::default();
    let mut desc_builder = MediaDepsBuilder::default();

    for rule in rules {
        if rule.conditions.is_empty() {
            continue;
        }
        self_builder.record_conditions(&rule.conditions, false, false);
        if rule.targets_descendants {
            desc_builder.record_conditions(&rule.conditions, false, false);
        }
    }
    for prop in properties {
        if !prop.conditions.is_empty() {
            self_builder.record_conditions(&prop.conditions, true, false);
            desc_builder.record_conditions(&prop.conditions, true, false);
        }
    }
    for conds in keyframe_conditions {
        if !conds.is_empty() {
            self_builder.record_conditions(conds, true, true);
            desc_builder.record_conditions(conds, true, true);
        }
    }
    for layer in layer_order {
        if !layer.conditions.is_empty() {
            self_builder.record_conditions(&layer.conditions, true, false);
            desc_builder.record_conditions(&layer.conditions, true, false);
        }
    }

    let self_deps = if self_builder.is_empty() {
        ViewportMediaDeps::default()
    } else {
        self_builder.finish()
    };
    let desc_deps = if desc_builder.is_empty() {
        ViewportMediaDeps::default()
    } else {
        desc_builder.finish()
    };
    (self_deps, desc_deps)
}

/// 检查在 `@media` 上下文中求值的 `Unit` 是否依赖视口宽高（含回退小视口的 `cq*` 单位）。
fn unit_viewport_axes_in_media(unit: &Unit) -> ViewportUseFlags {
    match unit {
        Unit::Vw | Unit::Dvw | Unit::Svw | Unit::Lvw | Unit::Cqw | Unit::Cqi => {
            ViewportUseFlags::WIDTH
        }
        Unit::Vh | Unit::Dvh | Unit::Svh | Unit::Lvh | Unit::Cqh | Unit::Cqb => {
            ViewportUseFlags::HEIGHT
        }
        Unit::Cqmin | Unit::Cqmax => ViewportUseFlags::WIDTH | ViewportUseFlags::HEIGHT,
        Unit::Other(u) => match u.to_ascii_lowercase().as_str() {
            "vi" | "svi" | "lvi" | "dvi" => ViewportUseFlags::WIDTH,
            "vb" | "svb" | "lvb" | "dvb" => ViewportUseFlags::HEIGHT,
            "vmin" | "svmin" | "lvmin" | "dvmin" | "vmax" | "svmax" | "lvmax" | "dvmax" => {
                ViewportUseFlags::WIDTH | ViewportUseFlags::HEIGHT
            }
            _ => ViewportUseFlags::NONE,
        },
        Unit::Px
        | Unit::Pt
        | Unit::Rem
        | Unit::Em
        | Unit::Fr
        | Unit::Deg
        | Unit::Rad
        | Unit::Turn
        | Unit::Grad
        | Unit::Ms
        | Unit::S
        | Unit::Ch
        | Unit::Ex
        | Unit::Cap
        | Unit::Ic
        | Unit::Lh
        | Unit::Rlh => ViewportUseFlags::NONE,
    }
}

/// 迭代扫描 `CssValue` AST 中是否出现任何依赖视口宽高的单位（用于 `@media` RHS 动态判定）。
fn css_value_viewport_axes(root: &CssValue) -> ViewportUseFlags {
    enum Work<'a> {
        Val(&'a CssValue),
        Calc(&'a CalcExpr),
    }
    let mut flags = ViewportUseFlags::NONE;
    let mut stack = vec![Work::Val(root)];
    while let Some(item) = stack.pop() {
        match item {
            Work::Val(v) => match v {
                CssValue::Empty
                | CssValue::Wide(_)
                | CssValue::Ident(_)
                | CssValue::String(_)
                | CssValue::Number(_)
                | CssValue::Percentage(_)
                | CssValue::Ratio { .. }
                | CssValue::Delim(_)
                | CssValue::Hash(_)
                | CssValue::RawTokens(_) => {}
                CssValue::Dimension { unit, .. } => {
                    flags |= unit_viewport_axes_in_media(unit);
                }
                CssValue::Calc(expr) => stack.push(Work::Calc(expr)),
                CssValue::Var { fallback, .. } => {
                    if let Some(fb) = fallback {
                        stack.push(Work::Val(fb));
                    }
                }
                CssValue::Function { args, .. } => {
                    for arg in args {
                        stack.push(Work::Val(arg));
                    }
                }
                CssValue::List { items, .. } => {
                    for it in items {
                        stack.push(Work::Val(it));
                    }
                }
                CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
                    stack.push(Work::Val(inner));
                }
                CssValue::Color(color) => match color {
                    CssColor::Hex(_)
                    | CssColor::Named { .. }
                    | CssColor::CurrentColor(_)
                    | CssColor::System { .. }
                    | CssColor::WebkitLink { .. } => {}
                    CssColor::Rgb { r, g, b, alpha } => {
                        stack.push(Work::Val(r));
                        stack.push(Work::Val(g));
                        stack.push(Work::Val(b));
                        if let Some(a) = alpha {
                            stack.push(Work::Val(a));
                        }
                    }
                    CssColor::Hsl { h, s, l, alpha, .. } => {
                        stack.push(Work::Val(h));
                        stack.push(Work::Val(s));
                        stack.push(Work::Val(l));
                        if let Some(a) = alpha {
                            stack.push(Work::Val(a));
                        }
                    }
                    CssColor::Oklch { l, c, h, alpha } => {
                        stack.push(Work::Val(l));
                        stack.push(Work::Val(c));
                        stack.push(Work::Val(h));
                        if let Some(a) = alpha {
                            stack.push(Work::Val(a));
                        }
                    }
                    CssColor::ColorMix { left, right, .. } => {
                        stack.push(Work::Val(&left.color));
                        if let Some(p) = &left.percentage {
                            stack.push(Work::Val(p));
                        }
                        stack.push(Work::Val(&right.color));
                        if let Some(p) = &right.percentage {
                            stack.push(Work::Val(p));
                        }
                    }
                },
            },
            Work::Calc(expr) => match expr {
                CalcExpr::Number(_)
                | CalcExpr::Const(_)
                | CalcExpr::Percentage(_)
                | CalcExpr::SizeKeyword => {}
                CalcExpr::Dimension { unit, .. } => {
                    flags |= unit_viewport_axes_in_media(unit);
                }
                CalcExpr::Var { fallback, .. } => {
                    if let Some(fb) = fallback {
                        stack.push(Work::Val(fb));
                    }
                }
                CalcExpr::Neg(a) => stack.push(Work::Calc(a)),
                CalcExpr::Add(a, b)
                | CalcExpr::Sub(a, b)
                | CalcExpr::Mul(a, b)
                | CalcExpr::Div(a, b) => {
                    stack.push(Work::Calc(a));
                    stack.push(Work::Calc(b));
                }
                CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
                    for x in xs {
                        stack.push(Work::Calc(x));
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    stack.push(Work::Calc(a));
                    stack.push(Work::Calc(b));
                    stack.push(Work::Calc(c));
                }
                CalcExpr::MathFn { args, .. } => {
                    for arg in args {
                        if let CalcMathArg::Expr(e) = arg {
                            stack.push(Work::Calc(e));
                        }
                    }
                }
            },
        }
    }
    flags
}

#[cfg(all(test, feature = "runtime-css"))]
mod tests {
    use super::*;
    use crate::cascade::animate_keyframes::CompiledKeyframeTimeline;
    use crate::cascade::capability::CapabilityMatrix;
    use crate::cascade::computed::{ComputedStyle, Inherited};
    use crate::cascade::facts::{ContainerTypeFact, ElementTree, Environment, Facts, NodeFacts};
    use crate::cascade::sheet::{SheetBuilder, StyleLayers};

    fn compile_full(css: &str) -> crate::cascade::CompiledSheet {
        let mut b = SheetBuilder::new(CapabilityMatrix::FULL_CASCADE);
        b.push_stylesheet(css).expect("valid css");
        b.build()
    }

    fn resolve_single(
        css: &str,
        facts: &Facts,
        inherited: &Inherited,
        env: &Environment,
    ) -> crate::cascade::ResolveOutput {
        let sheet = compile_full(css);
        let sheets = [&sheet];
        let layers = StyleLayers {
            base: &[],
            components: &[],
            utilities: &sheets,
            inline: &[],
        };
        crate::cascade::resolve::resolve_layers_with_written_inner(
            &layers, facts, inherited, None, env,
        )
        .expect("resolve ok")
    }

    #[test]
    fn dynamic_viewport_units_and_plain_lengths() {
        let env = Environment::default();
        let inherited = Inherited::default();
        let facts = Facts::standalone(NodeFacts::new("view").with_class("box"));

        let plain = resolve_single(
            ".box { width: 120px; padding: 1rem; }",
            &facts,
            &inherited,
            &env,
        );
        assert_eq!(plain.viewport_used, ViewportUseFlags::NONE);

        let vw = resolve_single(".box { width: 50vw; }", &facts, &inherited, &env);
        assert_eq!(vw.viewport_used, ViewportUseFlags::WIDTH);

        let vh = resolve_single(".box { height: 25dvh; }", &facts, &inherited, &env);
        assert_eq!(vh.viewport_used, ViewportUseFlags::HEIGHT);

        let vmin = resolve_single(".box { margin-left: 10vmin; }", &facts, &inherited, &env);
        assert_eq!(
            vmin.viewport_used,
            ViewportUseFlags::WIDTH | ViewportUseFlags::HEIGHT
        );
    }

    #[test]
    fn custom_prop_and_registered_property_viewport_propagation() {
        let env = Environment::default();
        let root_facts = Facts::standalone(NodeFacts::new("view").with_class("parent"));
        let parent_out = resolve_single(
            ".parent { --gap: 10vw; }",
            &root_facts,
            &Inherited::default(),
            &env,
        );
        // 未注册自定义属性在父节点仅存原始字符串，不触发视口求值。
        assert_eq!(parent_out.viewport_used, ViewportUseFlags::NONE);

        let child_inherited = Inherited::from_parent(&parent_out.style);
        let child_facts = Facts::standalone(NodeFacts::new("view").with_class("child"));
        let child_out = resolve_single(
            ".child { padding-left: var(--gap); }",
            &child_facts,
            &child_inherited,
            &env,
        );
        assert_eq!(child_out.viewport_used, ViewportUseFlags::WIDTH);

        // `@property` 初始值含 `2vw`，经 `var(--v)` 读取时必须记录 WIDTH。
        let typed_out = resolve_single(
            "@property --v { syntax: \"<length>\"; inherits: true; initial-value: 2vw; } .child { width: var(--v); }",
            &child_facts,
            &Inherited::default(),
            &env,
        );
        assert_eq!(typed_out.viewport_used, ViewportUseFlags::WIDTH);
    }

    #[test]
    fn cqw_viewport_fallback_vs_real_container_and_container_vw_query() {
        let env = Environment {
            capability: CapabilityMatrix::FULL_CASCADE,
            ..Environment::default()
        };
        let uncontained = Facts::standalone(NodeFacts::new("view").with_class("a"));
        let fallback_out = resolve_single(
            ".a { width: 50cqw; }",
            &uncontained,
            &Inherited::default(),
            &env,
        );
        assert_eq!(
            fallback_out.viewport_used,
            ViewportUseFlags::WIDTH | ViewportUseFlags::CONTAINER_UNIT
        );

        let mut tree = ElementTree::new();
        let mut parent_nf = NodeFacts::new("view").with_class("outer");
        parent_nf.container_type = ContainerTypeFact::InlineSize;
        parent_nf.container_size = Some((FixedPx::from_px_i32(400), FixedPx::from_px_i32(300)));
        let parent_id = tree.add_node(None, parent_nf).expect("add parent");
        let child_id = tree
            .add_node(Some(parent_id), NodeFacts::new("view").with_class("a"))
            .expect("add child");
        let in_container = Facts::in_tree(Arc::new(tree), child_id);

        // 在已测量 inline-size 容器内，`cqw` 不依赖视口宽度（仅标记 CONTAINER_UNIT），而 `cqh` 仍回退视口高度。
        let contained_w = resolve_single(
            ".a { width: 50cqw; }",
            &in_container,
            &Inherited::default(),
            &env,
        );
        assert_eq!(contained_w.viewport_used, ViewportUseFlags::CONTAINER_UNIT);

        let contained_h = resolve_single(
            ".a { height: 50cqh; }",
            &in_container,
            &Inherited::default(),
            &env,
        );
        assert_eq!(
            contained_h.viewport_used,
            ViewportUseFlags::HEIGHT | ViewportUseFlags::CONTAINER_UNIT
        );

        // `@container (width > 90vw)` 即使当前求值为 false（400 <= 921.6），仍必须记录 WIDTH。
        let cq_vw_false = resolve_single(
            "@container (width > 90vw) { .a { color: red; } }",
            &in_container,
            &Inherited::default(),
            &env,
        );
        assert_eq!(cq_vw_false.viewport_used, ViewportUseFlags::WIDTH);
    }

    #[test]
    fn compile_time_media_breakpoints_and_doc_rules() {
        let sheet = compile_full(
            "@media (min-width: 768px) and (max-width: 64rem) { .a { color: red; } }\
             @media (min-resolution: 2dppx) { .a { opacity: 0.5; } }\
             @media (orientation: portrait) { .a { margin: 1px; } }\
             @media (min-width: 640px) { @keyframes slide { from { opacity: 0; } to { opacity: 1; } } }",
        );
        assert!(sheet.has_viewport_media_queries());
        assert!(sheet.has_descendant_viewport_media_queries());

        let eval = sheet.evaluate_viewport_media_deps(FixedPx::from_px_i32(16));
        assert_eq!(eval.width_breakpoints, vec![640.0, 768.0, 1024.0]);
        assert_eq!(eval.dpr_breakpoints, vec![2.0]);
        assert!(eval.has_orientation_media);
        assert!(eval.affects_doc_rules);
        assert!(eval.affects_keyframes);

        // 未跨任何宽度断点且保持横屏、DPR 不变 -> false
        assert!(!eval.crossed(800.0, 900.0, 600.0, 650.0, 1.0, 1.0));
        // 跨越 768px 断点 -> true
        assert!(eval.crossed(760.0, 768.0, 600.0, 600.0, 1.0, 1.0));
        assert!(eval.crossed(768.0, 769.0, 600.0, 600.0, 1.0, 1.0));
        // 跨越 640px keyframe 断点 -> true
        assert!(eval.crossed(630.0, 650.0, 500.0, 500.0, 1.0, 1.0));
        // 跨越 2dppx -> true
        assert!(eval.crossed(800.0, 800.0, 600.0, 600.0, 1.0, 2.0));
        // 纵横翻转（横屏 -> 竖屏）-> true
        assert!(eval.crossed(800.0, 800.0, 600.0, 900.0, 1.0, 1.0));

        // 动态 `@media (min-width: calc(50vh + 10px))` 必须标记双轴动态。
        let dyn_sheet =
            compile_full("@media (min-width: calc(50vh + 10px)) { .a { color: red; } }");
        let dyn_eval = dyn_sheet.evaluate_viewport_media_deps(FixedPx::from_px_i32(16));
        assert!(dyn_eval.has_dynamic_width_media);
        assert!(dyn_eval.has_dynamic_height_media);
        assert!(dyn_eval.crossed(800.0, 800.0, 600.0, 601.0, 1.0, 1.0));
    }

    #[test]
    fn keyframe_timeline_tracks_viewport_usage() {
        let env = Environment::default();
        let base = ComputedStyle::default();

        let spin_sheet =
            compile_full("@keyframes spin { from { rotate: 0deg; } to { rotate: 360deg; } }");
        let spin_tl = CompiledKeyframeTimeline::compile(&spin_sheet.data.keyframes[0], &base, &env);
        assert_eq!(spin_tl.viewport_used, ViewportUseFlags::NONE);

        let slide_sheet = compile_full(
            "@keyframes slide { from { transform: translateX(0px); } to { transform: translateX(50vw); } }",
        );
        let slide_tl =
            CompiledKeyframeTimeline::compile(&slide_sheet.data.keyframes[0], &base, &env);
        assert_eq!(slide_tl.viewport_used, ViewportUseFlags::WIDTH);
    }

    #[test]
    fn aspect_ratio_zero_viewport_and_overflow_crossing_matches_eval() {
        let sheet = compile_full(
            "@media (aspect-ratio > 1/1) { .box { width: 10px; } } \
             @media (aspect-ratio: 16/9) { .box { height: 20px; } } \
             @media (max-aspect-ratio: 1/1) { .box { padding-left: 4px; } }",
        );
        let eval = sheet.evaluate_viewport_media_deps(FixedPx::from_px_i32(16));
        assert!(eval.has_aspect_ratio_media);

        // 零宽/零高与非零视口之间的全部翻转均不得被 `0 * x == y * 0` 漏判。
        assert!(eval.crossed(0.0, 800.0, 0.0, 600.0, 1.0, 1.0));
        assert!(eval.crossed(800.0, 0.0, 600.0, 0.0, 1.0, 1.0));
        assert!(eval.crossed(0.0, 100.0, 0.0, 0.0, 1.0, 1.0));
        assert!(eval.crossed(0.0, 0.0, 0.0, 100.0, 1.0, 1.0));
        assert!(eval.crossed(100.0, 0.0, 0.0, 0.0, 1.0, 1.0));
        assert!(eval.crossed(0.0, 0.0, 100.0, 0.0, 1.0, 1.0));
        // 等比例非零缩放与保持同零轴不变不误判。
        assert!(!eval.crossed(400.0, 800.0, 300.0, 600.0, 1.0, 1.0));
        assert!(!eval.crossed(0.0, 0.0, 100.0, 200.0, 1.0, 1.0));
        // 极大浮点值交叉乘法溢出时保守返回 true，不因 `+inf == +inf` 漏判。
        assert!(eval.crossed(1e200, 2e200, 1e200, 1e200, 1.0, 1.0));
    }

    #[test]
    fn viewport_use_scope_nested_isolation_and_panic_unwind() {
        let outer = ViewportUseScope::enter();
        record_viewport_use(ViewportUseFlags::WIDTH);
        {
            let inner = ViewportUseScope::enter();
            record_viewport_use(ViewportUseFlags::HEIGHT);
            assert_eq!(inner.finish(), ViewportUseFlags::HEIGHT);
        }
        let panicked = std::panic::catch_unwind(|| {
            let _inner = ViewportUseScope::enter();
            record_viewport_use(ViewportUseFlags::DPR);
            panic!("simulated panic inside nested scope");
        });
        assert!(panicked.is_err());
        assert_eq!(outer.finish(), ViewportUseFlags::WIDTH);
    }

    #[test]
    fn media_range_boolean_and_doc_rules_extraction() {
        let sheet = compile_full(
            "@media (400px <= width < 800px) { .a { width: 10px; } } \
             @media (width) and (resolution) { .b { height: 20px; } } \
             @media (min-width: 50rem) { @property --r { syntax: \"<length>\"; inherits: true; initial-value: 8px; } }",
        );
        let eval = sheet.evaluate_viewport_media_deps(FixedPx::from_px_i32(16));
        assert!(eval.affects_doc_rules);
        assert!(eval.crossed(399.0, 400.0, 600.0, 600.0, 1.0, 1.0));
        assert!(eval.crossed(799.0, 800.0, 600.0, 600.0, 1.0, 1.0));
        assert!(eval.crossed(799.0, 801.0, 600.0, 600.0, 1.0, 1.0));
        assert!(eval.crossed(0.0, 1.0, 600.0, 600.0, 1.0, 1.0));
        assert!(eval.crossed(500.0, 500.0, 600.0, 600.0, 0.0, 1.0));
        assert!(!eval.crossed(500.0, 600.0, 600.0, 600.0, 1.0, 1.0));
    }
}
