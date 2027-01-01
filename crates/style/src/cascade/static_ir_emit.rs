//! 编译期类型化静态级联 IR（`ZCT1`）表构建器。
//!
//! 仅在 `blob-encode` feature（由 `zenui-macro` 与 `crates/render/build.rs` 在宿主编译期启用）
//! 或单测中编译，永不进入纯静态运行期应用二进制；负责将 `CURRENT` [`CompiledSheet`] /
//! `[InlineDecl]` 降级为平坦后序表并在宿主侧预解析全部 `@property initial-value` 与
//! `@theme default` 值为 `CssValue` 节点，随后交由 [`super::static_ir_emit_fmt`] 格式化为
//! 确定性 Rust `const` 表达式。

use std::collections::HashMap;

use zenui_css_ir::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, MediaCondition, MediaFeature, MediaQuery,
    MediaQueryList, MediaType, RangeOp,
};
use zenui_css_ir::parser::RuleCondition;
use zenui_css_ir::selector::{
    AttrCaseSensitivity, AttrMatcher, AttrNamespace, Combinator, ComplexSelector, CompoundSelector,
    ElementSelector, PseudoClass, PseudoElement, RelativeSelector, SelectorList, SimpleSelector,
    TextDirection,
};
use zenui_css_ir::value::{
    CalcConst, CalcExpr, CalcMathArg, ColorSpace, CssColor, CssValue, HueInterpolationMethod,
    ListSeparator, Unit, lookup_named_color_index,
};

use super::InlineDecl;
use super::capability::SelectorCheckMode;
use super::caps::{CapabilityFlags, required_caps_for_decl, required_caps_for_sheet_parts};
use super::property::{CustomPropId, PropertyId};
use super::sheet::{CompiledSheet, PropertySyntax, SheetParseError};
use super::static_ir::{
    NONE_U32, StaticAttrCase, StaticAttrMatcher, StaticCalc, StaticCalcConst, StaticColorSpace,
    StaticCombinator, StaticCond, StaticContainerNode, StaticDecl, StaticDeclVal, StaticElement,
    StaticHueMethod, StaticKeyframe, StaticKfStop, StaticMediaNode, StaticMediaType,
    StaticPoolEntry, StaticPropId, StaticPropRule, StaticPseudoElement, StaticRangeOp, StaticRule,
    StaticSelNode, StaticSimplePseudo, StaticSyntaxNode, StaticThemeDefault, StaticUnit, StaticVal,
    StaticZenuiTag,
};
use super::static_ir_emit_fmt::{format_static_inline_rust, format_static_sheet_rust};
use super::static_ir_hydrate::{
    StaticInlineView, StaticSheetView, hydrate_static_inline_view, hydrate_static_sheet_view,
};
use super::value::{
    CascadeSystemColor, CascadeWideKeyword, CompactColor, Decl, PoolEntrySnapshot, Value,
    ValuePoolId,
};

const fn emit_err(msg: &'static str) -> SheetParseError {
    SheetParseError::UnsupportedInput(msg)
}

pub(super) struct EmitTables {
    pub(super) strings: Vec<String>,
    string_map: HashMap<String, u32>,
    pub(super) f64s: Vec<f64>,
    f64_map: HashMap<u64, u32>,
    pub(super) u32s: Vec<u32>,
    pub(super) calc_nodes: Vec<StaticCalc>,
    pub(super) val_nodes: Vec<StaticVal>,
    pub(super) pool_entries: Vec<StaticPoolEntry>,
    pool_map: HashMap<ValuePoolId, u32>,
    pub(super) custom_props: Vec<u32>,
    custom_prop_map: HashMap<CustomPropId, u32>,
    pub(super) decls: Vec<StaticDecl>,
    pub(super) sel_nodes: Vec<StaticSelNode>,
    pub(super) media_nodes: Vec<StaticMediaNode>,
    pub(super) container_nodes: Vec<StaticContainerNode>,
    pub(super) conditions: Vec<StaticCond>,
    pub(super) syntax_nodes: Vec<StaticSyntaxNode>,
    pub(super) rules: Vec<StaticRule>,
    pub(super) properties: Vec<StaticPropRule>,
    pub(super) kf_stops: Vec<StaticKfStop>,
    pub(super) keyframes: Vec<StaticKeyframe>,
    pub(super) hooks: Vec<u32>,
    pub(super) theme_defaults: Vec<StaticThemeDefault>,
}

/// 拥有所有权的编译期静态样式表 IR（供宿主侧生成 Rust 源码与宏测试往返水合）。
pub struct OwnedStaticSheet {
    required_caps: u32,
    tables: EmitTables,
}

impl OwnedStaticSheet {
    /// 格式化为使用 `__z::` 短前缀的 `const StaticSheet` Rust 表达式。
    #[must_use]
    pub fn to_rust_expr(&self) -> String {
        format_static_sheet_rust(self.required_caps, &self.tables)
    }

    /// 经与运行期完全相同的 `static_ir_hydrate` 管线往返水合为 [`CompiledSheet`]。
    ///
    /// # Errors
    ///
    /// 水合校验失败或驻留池容量不足时返回 [`SheetParseError`]。
    pub fn hydrate(&self, strict_selectors: bool) -> Result<CompiledSheet, SheetParseError> {
        let str_refs: Vec<&str> = self.tables.strings.iter().map(String::as_str).collect();
        let view = StaticSheetView {
            required_caps: self.required_caps,
            strings: &str_refs,
            f64s: &self.tables.f64s,
            u32s: &self.tables.u32s,
            calc_nodes: &self.tables.calc_nodes,
            val_nodes: &self.tables.val_nodes,
            pool_entries: &self.tables.pool_entries,
            custom_props: &self.tables.custom_props,
            decls: &self.tables.decls,
            sel_nodes: &self.tables.sel_nodes,
            media_nodes: &self.tables.media_nodes,
            container_nodes: &self.tables.container_nodes,
            conditions: &self.tables.conditions,
            syntax_nodes: &self.tables.syntax_nodes,
            rules: &self.tables.rules,
            properties: &self.tables.properties,
            kf_stops: &self.tables.kf_stops,
            keyframes: &self.tables.keyframes,
            hooks: &self.tables.hooks,
            theme_defaults: &self.tables.theme_defaults,
        };
        let mode = if strict_selectors {
            SelectorCheckMode::Strict
        } else {
            SelectorCheckMode::Lowered
        };
        hydrate_static_sheet_view(&view, mode)
    }
}

/// 拥有所有权的编译期静态内联声明 IR（供宿主侧生成 Rust 源码与宏测试往返水合）。
pub struct OwnedStaticInlineDecls {
    required_caps: u32,
    tables: EmitTables,
}

impl OwnedStaticInlineDecls {
    /// 格式化为使用 `__z::` 短前缀的 `const StaticInlineDecls` Rust 表达式。
    #[must_use]
    pub fn to_rust_expr(&self) -> String {
        format_static_inline_rust(self.required_caps, &self.tables)
    }

    /// 经与运行期完全相同的 `static_ir_hydrate` 管线往返水合为 `Vec<InlineDecl>`。
    ///
    /// # Errors
    ///
    /// 水合校验失败或驻留池容量不足时返回 [`SheetParseError`]。
    pub fn hydrate(&self) -> Result<Vec<InlineDecl>, SheetParseError> {
        let str_refs: Vec<&str> = self.tables.strings.iter().map(String::as_str).collect();
        let view = StaticInlineView {
            required_caps: self.required_caps,
            strings: &str_refs,
            f64s: &self.tables.f64s,
            u32s: &self.tables.u32s,
            calc_nodes: &self.tables.calc_nodes,
            val_nodes: &self.tables.val_nodes,
            pool_entries: &self.tables.pool_entries,
            custom_props: &self.tables.custom_props,
            decls: &self.tables.decls,
        };
        hydrate_static_inline_view(&view)
    }
}

impl EmitTables {
    fn new() -> Self {
        Self {
            strings: Vec::new(),
            string_map: HashMap::new(),
            f64s: Vec::new(),
            f64_map: HashMap::new(),
            u32s: Vec::new(),
            calc_nodes: Vec::new(),
            val_nodes: Vec::new(),
            pool_entries: Vec::new(),
            pool_map: HashMap::new(),
            custom_props: Vec::new(),
            custom_prop_map: HashMap::new(),
            decls: Vec::new(),
            sel_nodes: Vec::new(),
            media_nodes: Vec::new(),
            container_nodes: Vec::new(),
            conditions: Vec::new(),
            syntax_nodes: Vec::new(),
            rules: Vec::new(),
            properties: Vec::new(),
            kf_stops: Vec::new(),
            keyframes: Vec::new(),
            hooks: Vec::new(),
            theme_defaults: Vec::new(),
        }
    }

    fn intern_str(&mut self, s: &str) -> u32 {
        if let Some(&idx) = self.string_map.get(s) {
            return idx;
        }
        let idx = self.strings.len() as u32;
        self.strings.push(s.to_owned());
        self.string_map.insert(s.to_owned(), idx);
        idx
    }

    fn intern_opt_str(&mut self, s: Option<&str>) -> u32 {
        match s {
            Some(v) => self.intern_str(v),
            None => NONE_U32,
        }
    }

    fn intern_f64(&mut self, v: f64) -> Result<u32, SheetParseError> {
        if !v.is_finite() {
            return Err(emit_err("non-finite f64 in static IR"));
        }
        let bits = v.to_bits();
        if let Some(&idx) = self.f64_map.get(&bits) {
            return Ok(idx);
        }
        let idx = self.f64s.len() as u32;
        self.f64s.push(v);
        self.f64_map.insert(bits, idx);
        Ok(idx)
    }

    fn push_u32s(&mut self, items: &[u32]) -> (u32, u32) {
        if items.is_empty() {
            return (0, 0);
        }
        let start = self.u32s.len() as u32;
        self.u32s.extend_from_slice(items);
        (start, items.len() as u32)
    }

    fn intern_custom_prop(&mut self, id: CustomPropId) -> u32 {
        if let Some(&idx) = self.custom_prop_map.get(&id) {
            return idx;
        }
        let sidx = self.intern_str(id.as_str());
        let idx = self.custom_props.len() as u32;
        self.custom_props.push(sidx);
        self.custom_prop_map.insert(id, idx);
        idx
    }

    fn emit_unit(&mut self, unit: &Unit) -> StaticUnit {
        match unit {
            Unit::Px => StaticUnit::Px,
            Unit::Pt => StaticUnit::Pt,
            Unit::Rem => StaticUnit::Rem,
            Unit::Em => StaticUnit::Em,
            Unit::Fr => StaticUnit::Fr,
            Unit::Deg => StaticUnit::Deg,
            Unit::Rad => StaticUnit::Rad,
            Unit::Turn => StaticUnit::Turn,
            Unit::Grad => StaticUnit::Grad,
            Unit::Ms => StaticUnit::Ms,
            Unit::S => StaticUnit::S,
            Unit::Vw => StaticUnit::Vw,
            Unit::Vh => StaticUnit::Vh,
            Unit::Dvw => StaticUnit::Dvw,
            Unit::Dvh => StaticUnit::Dvh,
            Unit::Svw => StaticUnit::Svw,
            Unit::Svh => StaticUnit::Svh,
            Unit::Lvw => StaticUnit::Lvw,
            Unit::Lvh => StaticUnit::Lvh,
            Unit::Ch => StaticUnit::Ch,
            Unit::Ex => StaticUnit::Ex,
            Unit::Cap => StaticUnit::Cap,
            Unit::Ic => StaticUnit::Ic,
            Unit::Lh => StaticUnit::Lh,
            Unit::Rlh => StaticUnit::Rlh,
            Unit::Cqw => StaticUnit::Cqw,
            Unit::Cqh => StaticUnit::Cqh,
            Unit::Cqi => StaticUnit::Cqi,
            Unit::Cqb => StaticUnit::Cqb,
            Unit::Cqmin => StaticUnit::Cqmin,
            Unit::Cqmax => StaticUnit::Cqmax,
            Unit::Other(s) => StaticUnit::Other(self.intern_str(s)),
        }
    }

    fn emit_calc(&mut self, expr: &CalcExpr) -> Result<u32, SheetParseError> {
        let node = match expr {
            CalcExpr::Number(v) => StaticCalc::Num(self.intern_f64(*v)?),
            CalcExpr::Const(c) => StaticCalc::Const(match c {
                CalcConst::Infinity => StaticCalcConst::Infinity,
                CalcConst::NegInfinity => StaticCalcConst::NegInfinity,
                CalcConst::NaN => StaticCalcConst::NaN,
                CalcConst::Pi => StaticCalcConst::Pi,
                CalcConst::E => StaticCalcConst::E,
            }),
            CalcExpr::Percentage(v) => StaticCalc::Pct(self.intern_f64(*v)?),
            CalcExpr::Dimension { value, unit } => {
                let fi = self.intern_f64(*value)?;
                let u = self.emit_unit(unit);
                StaticCalc::Dim(fi, u)
            }
            CalcExpr::SizeKeyword => StaticCalc::SizeKeyword,
            CalcExpr::Var {
                name,
                fallback,
                fallback_raw,
            } => {
                let ni = self.intern_str(name);
                let fb = match fallback.as_deref() {
                    Some(v) => self.emit_val(v)?,
                    None => NONE_U32,
                };
                let fbr = self.intern_opt_str(fallback_raw.as_deref());
                StaticCalc::Var(ni, fb, fbr)
            }
            CalcExpr::Neg(a) => StaticCalc::Neg(self.emit_calc(a)?),
            CalcExpr::Add(a, b) => StaticCalc::Add(self.emit_calc(a)?, self.emit_calc(b)?),
            CalcExpr::Sub(a, b) => StaticCalc::Sub(self.emit_calc(a)?, self.emit_calc(b)?),
            CalcExpr::Mul(a, b) => StaticCalc::Mul(self.emit_calc(a)?, self.emit_calc(b)?),
            CalcExpr::Div(a, b) => StaticCalc::Div(self.emit_calc(a)?, self.emit_calc(b)?),
            CalcExpr::Min(items) => {
                let mut ids = Vec::with_capacity(items.len());
                for item in items {
                    ids.push(self.emit_calc(item)?);
                }
                let (s, l) = self.push_u32s(&ids);
                StaticCalc::Min(s, l)
            }
            CalcExpr::Max(items) => {
                let mut ids = Vec::with_capacity(items.len());
                for item in items {
                    ids.push(self.emit_calc(item)?);
                }
                let (s, l) = self.push_u32s(&ids);
                StaticCalc::Max(s, l)
            }
            CalcExpr::Clamp(a, b, c) => {
                StaticCalc::Clamp(self.emit_calc(a)?, self.emit_calc(b)?, self.emit_calc(c)?)
            }
            CalcExpr::MathFn { name, args } => {
                let ni = self.intern_str(name);
                let mut raw = Vec::with_capacity(args.len() * 2);
                for arg in args {
                    match arg {
                        CalcMathArg::Expr(e) => {
                            raw.push(0);
                            raw.push(self.emit_calc(e)?);
                        }
                        CalcMathArg::Keyword(kw) => {
                            raw.push(1);
                            raw.push(self.intern_str(kw));
                        }
                    }
                }
                let (s, _) = self.push_u32s(&raw);
                StaticCalc::MathFn(ni, s, args.len() as u32)
            }
        };
        let idx = self.calc_nodes.len() as u32;
        self.calc_nodes.push(node);
        Ok(idx)
    }

    fn emit_val(&mut self, val: &CssValue) -> Result<u32, SheetParseError> {
        let node = match val {
            CssValue::Empty => StaticVal::Empty,
            CssValue::Wide(kw) => StaticVal::Wide(CascadeWideKeyword::from_css(*kw)),
            CssValue::Ident(s) => StaticVal::Ident(self.intern_str(s)),
            CssValue::String(s) => StaticVal::Str(self.intern_str(s)),
            CssValue::Number(v) => StaticVal::Num(self.intern_f64(*v)?),
            CssValue::Percentage(v) => StaticVal::Pct(self.intern_f64(*v)?),
            CssValue::Dimension { value, unit } => {
                let fi = self.intern_f64(*value)?;
                let u = self.emit_unit(unit);
                StaticVal::Dim(fi, u)
            }
            CssValue::Color(c) => match c {
                CssColor::Hex(rgba) => StaticVal::ColorHex(*rgba),
                CssColor::Named { name, raw, .. } => {
                    let idx = lookup_named_color_index(name)
                        .ok_or_else(|| emit_err("unknown named color in static IR"))?;
                    StaticVal::ColorNamed(idx, self.intern_opt_str(raw.as_deref()))
                }
                CssColor::CurrentColor(raw) => {
                    StaticVal::ColorCurrent(self.intern_opt_str(raw.as_deref()))
                }
                CssColor::System { color, raw } => StaticVal::ColorSystem(
                    CascadeSystemColor::from_css(*color),
                    self.intern_opt_str(raw.as_deref()),
                ),
                CssColor::WebkitLink { .. } => {
                    return Err(emit_err(
                        "-webkit-link color cannot enter CURRENT static IR",
                    ));
                }
                CssColor::Rgb { r, g, b, alpha } => {
                    let parts = [
                        self.emit_val(r)?,
                        self.emit_val(g)?,
                        self.emit_val(b)?,
                        match alpha.as_deref() {
                            Some(a) => self.emit_val(a)?,
                            None => NONE_U32,
                        },
                    ];
                    let (s, _) = self.push_u32s(&parts);
                    StaticVal::ColorRgb(s)
                }
                CssColor::Hsl {
                    h,
                    s: sat,
                    l,
                    alpha,
                    legacy_comma,
                } => {
                    let parts = [
                        self.emit_val(h)?,
                        self.emit_val(sat)?,
                        self.emit_val(l)?,
                        match alpha.as_deref() {
                            Some(a) => self.emit_val(a)?,
                            None => NONE_U32,
                        },
                    ];
                    let (s, _) = self.push_u32s(&parts);
                    StaticVal::ColorHsl(s, *legacy_comma)
                }
                CssColor::Oklch { l, c, h, alpha } => {
                    let parts = [
                        self.emit_val(l)?,
                        self.emit_val(c)?,
                        self.emit_val(h)?,
                        match alpha.as_deref() {
                            Some(a) => self.emit_val(a)?,
                            None => NONE_U32,
                        },
                    ];
                    let (s, _) = self.push_u32s(&parts);
                    StaticVal::ColorOklch(s)
                }
                CssColor::ColorMix {
                    space,
                    hue_method,
                    left,
                    right,
                } => {
                    let sp = match space {
                        ColorSpace::Srgb => StaticColorSpace::Srgb,
                        ColorSpace::SrgbLinear => StaticColorSpace::SrgbLinear,
                        ColorSpace::DisplayP3 => StaticColorSpace::DisplayP3,
                        ColorSpace::A98Rgb => StaticColorSpace::A98Rgb,
                        ColorSpace::ProphotoRgb => StaticColorSpace::ProphotoRgb,
                        ColorSpace::Rec2020 => StaticColorSpace::Rec2020,
                        ColorSpace::Xyz => StaticColorSpace::Xyz,
                        ColorSpace::XyzD50 => StaticColorSpace::XyzD50,
                        ColorSpace::XyzD65 => StaticColorSpace::XyzD65,
                        ColorSpace::Oklab => StaticColorSpace::Oklab,
                        ColorSpace::Oklch => StaticColorSpace::Oklch,
                        ColorSpace::Lab => StaticColorSpace::Lab,
                        ColorSpace::Lch => StaticColorSpace::Lch,
                        ColorSpace::Hsl => StaticColorSpace::Hsl,
                        ColorSpace::Hwb => StaticColorSpace::Hwb,
                    };
                    let hm = hue_method.map(|m| match m {
                        HueInterpolationMethod::Shorter => StaticHueMethod::Shorter,
                        HueInterpolationMethod::Longer => StaticHueMethod::Longer,
                        HueInterpolationMethod::Increasing => StaticHueMethod::Increasing,
                        HueInterpolationMethod::Decreasing => StaticHueMethod::Decreasing,
                    });
                    let parts = [
                        self.emit_val(&left.color)?,
                        match left.percentage.as_ref() {
                            Some(p) => self.emit_val(p)?,
                            None => NONE_U32,
                        },
                        self.emit_val(&right.color)?,
                        match right.percentage.as_ref() {
                            Some(p) => self.emit_val(p)?,
                            None => NONE_U32,
                        },
                    ];
                    let (s, _) = self.push_u32s(&parts);
                    StaticVal::ColorMix(sp, hm, s)
                }
            },
            CssValue::Var {
                name,
                fallback,
                fallback_raw,
            } => {
                let ni = self.intern_str(name);
                let fb = match fallback.as_deref() {
                    Some(v) => self.emit_val(v)?,
                    None => NONE_U32,
                };
                let fbr = self.intern_opt_str(fallback_raw.as_deref());
                StaticVal::Var(ni, fb, fbr)
            }
            CssValue::Calc(c) => StaticVal::Calc(self.emit_calc(c)?),
            CssValue::Ratio {
                numerator,
                denominator,
            } => StaticVal::Ratio(self.intern_f64(*numerator)?, self.intern_f64(*denominator)?),
            CssValue::Function { name, args } => {
                let ni = self.intern_str(name);
                let mut ids = Vec::with_capacity(args.len());
                for a in args {
                    ids.push(self.emit_val(a)?);
                }
                let (s, l) = self.push_u32s(&ids);
                StaticVal::Func(ni, s, l)
            }
            CssValue::List { separator, items } => {
                let mut ids = Vec::with_capacity(items.len());
                for it in items {
                    ids.push(self.emit_val(it)?);
                }
                let (s, l) = self.push_u32s(&ids);
                match separator {
                    ListSeparator::Space => StaticVal::SpaceList(s, l),
                    ListSeparator::Comma => StaticVal::CommaList(s, l),
                }
            }
            CssValue::Delim(ch) => StaticVal::Delim(*ch),
            CssValue::Hash(s) => StaticVal::Hash(self.intern_str(s)),
            CssValue::ParenBlock(inner) => StaticVal::Paren(self.emit_val(inner)?),
            CssValue::BracketBlock(inner) => StaticVal::Bracket(self.emit_val(inner)?),
            CssValue::RawTokens(s) => StaticVal::RawTokens(self.intern_str(s)),
        };
        let idx = self.val_nodes.len() as u32;
        self.val_nodes.push(node);
        Ok(idx)
    }

    fn intern_pool_value(&mut self, id: ValuePoolId) -> Result<u32, SheetParseError> {
        if let Some(&idx) = self.pool_map.get(&id) {
            return Ok(idx);
        }
        let entry = match id.snapshot_entry() {
            PoolEntrySnapshot::Css { value, raw } => {
                let val_idx = self.emit_val(value)?;
                let raw_idx = self.intern_opt_str(raw);
                StaticPoolEntry::Css {
                    val: val_idx,
                    raw: raw_idx,
                }
            }
            PoolEntrySnapshot::Custom {
                value,
                raw,
                author_raw,
                ..
            } => {
                let val_idx = self.emit_val(value)?;
                let raw_idx = self.intern_str(raw);
                let author_idx = self.intern_str(author_raw);
                StaticPoolEntry::Custom {
                    val: val_idx,
                    raw: raw_idx,
                    author: author_idx,
                }
            }
        };
        let idx = self.pool_entries.len() as u32;
        self.pool_entries.push(entry);
        self.pool_map.insert(id, idx);
        Ok(idx)
    }

    fn emit_decl(&mut self, decl: Decl) -> Result<StaticDecl, SheetParseError> {
        let prop = match decl.property {
            PropertyId::Standard(p) => StaticPropId::Std(p),
            PropertyId::Custom(c) => StaticPropId::Custom(self.intern_custom_prop(c)),
        };
        let val = match decl.value {
            Value::Empty => StaticDeclVal::Empty,
            Value::Wide(kw) => StaticDeclVal::Wide(kw),
            Value::Number(v) => StaticDeclVal::Num(v.to_f32().to_bits()),
            Value::Percentage(v) => StaticDeclVal::Pct(v.to_f32().to_bits()),
            Value::Dimension(v, u) => StaticDeclVal::Dim(v.to_f32().to_bits(), u),
            Value::Color(CompactColor::Srgba(rgba)) => StaticDeclVal::Srgba(rgba),
            Value::Color(CompactColor::Named(n)) => StaticDeclVal::NamedColor(n.raw_index()),
            Value::Color(CompactColor::CurrentColor) => StaticDeclVal::CurrentColor,
            Value::Color(CompactColor::System(s)) => StaticDeclVal::SysColor(s),
            Value::Ratio(n, d) => StaticDeclVal::Ratio(n.to_f32().to_bits(), d.to_f32().to_bits()),
            Value::Ident(id) => StaticDeclVal::Ident(self.intern_pool_value(id)?),
            Value::Var(id) => StaticDeclVal::Var(self.intern_pool_value(id)?),
            Value::Calc(id) => StaticDeclVal::Calc(self.intern_pool_value(id)?),
            Value::Complex(id) => StaticDeclVal::Complex(self.intern_pool_value(id)?),
            Value::CustomRaw(id) => StaticDeclVal::CustomRaw(self.intern_pool_value(id)?),
        };
        Ok(StaticDecl {
            prop,
            val,
            important: decl.important,
        })
    }

    const fn emit_combinator(comb: Combinator) -> u32 {
        match comb {
            Combinator::Descendant => 0,
            Combinator::Child => 1,
            Combinator::NextSibling => 2,
            Combinator::SubsequentSibling => 3,
        }
    }

    fn emit_simple_sel(&mut self, s: &SimpleSelector) -> Result<u32, SheetParseError> {
        let node = match s {
            SimpleSelector::Nesting => {
                return Err(emit_err("CSS Nesting `&` cannot enter CURRENT static IR"));
            }
            SimpleSelector::Class(name) => StaticSelNode::Class(self.intern_str(name)),
            SimpleSelector::Id(name) => StaticSelNode::Id(self.intern_str(name)),
            SimpleSelector::Attribute(attr) => {
                if !matches!(attr.namespace, AttrNamespace::Default) {
                    return Err(emit_err(
                        "attribute namespace prefix rejected in CURRENT static IR",
                    ));
                }
                let name = self.intern_str(&attr.name);
                let matcher = match &attr.matcher {
                    None => StaticAttrMatcher::Exists,
                    Some(AttrMatcher::Exact(v)) => StaticAttrMatcher::Exact(self.intern_str(v)),
                    Some(AttrMatcher::Includes(v)) => {
                        StaticAttrMatcher::Includes(self.intern_str(v))
                    }
                    Some(AttrMatcher::Prefix(v)) => StaticAttrMatcher::Prefix(self.intern_str(v)),
                    Some(AttrMatcher::Suffix(v)) => StaticAttrMatcher::Suffix(self.intern_str(v)),
                    Some(AttrMatcher::Substring(v)) => {
                        StaticAttrMatcher::Substring(self.intern_str(v))
                    }
                    Some(AttrMatcher::DashMatch(_)) => {
                        return Err(emit_err(
                            "attribute `|=` matcher rejected in CURRENT static IR",
                        ));
                    }
                };
                let case = match attr.case_sensitivity {
                    AttrCaseSensitivity::Default => StaticAttrCase::Default,
                    AttrCaseSensitivity::Insensitive => StaticAttrCase::Insensitive,
                    AttrCaseSensitivity::Sensitive => StaticAttrCase::Sensitive,
                };
                StaticSelNode::Attr {
                    name,
                    matcher,
                    case,
                }
            }
            SimpleSelector::PseudoClass(pc) => match pc {
                PseudoClass::Hover => StaticSelNode::Pseudo(StaticSimplePseudo::Hover),
                PseudoClass::Focus => StaticSelNode::Pseudo(StaticSimplePseudo::Focus),
                PseudoClass::FocusVisible => {
                    StaticSelNode::Pseudo(StaticSimplePseudo::FocusVisible)
                }
                PseudoClass::FocusWithin => StaticSelNode::Pseudo(StaticSimplePseudo::FocusWithin),
                PseudoClass::Active => StaticSelNode::Pseudo(StaticSimplePseudo::Active),
                PseudoClass::Disabled => StaticSelNode::Pseudo(StaticSimplePseudo::Disabled),
                PseudoClass::Enabled => StaticSelNode::Pseudo(StaticSimplePseudo::Enabled),
                PseudoClass::Checked => StaticSelNode::Pseudo(StaticSimplePseudo::Checked),
                PseudoClass::Indeterminate => {
                    StaticSelNode::Pseudo(StaticSimplePseudo::Indeterminate)
                }
                PseudoClass::PlaceholderShown => {
                    StaticSelNode::Pseudo(StaticSimplePseudo::PlaceholderShown)
                }
                PseudoClass::Optional => StaticSelNode::Pseudo(StaticSimplePseudo::Optional),
                PseudoClass::Required => StaticSelNode::Pseudo(StaticSimplePseudo::Required),
                PseudoClass::Valid => StaticSelNode::Pseudo(StaticSimplePseudo::Valid),
                PseudoClass::Invalid => StaticSelNode::Pseudo(StaticSimplePseudo::Invalid),
                PseudoClass::InRange => StaticSelNode::Pseudo(StaticSimplePseudo::InRange),
                PseudoClass::OutOfRange => StaticSelNode::Pseudo(StaticSimplePseudo::OutOfRange),
                PseudoClass::ReadOnly => StaticSelNode::Pseudo(StaticSimplePseudo::ReadOnly),
                PseudoClass::ReadWrite => StaticSelNode::Pseudo(StaticSimplePseudo::ReadWrite),
                PseudoClass::Empty => StaticSelNode::Pseudo(StaticSimplePseudo::Empty),
                PseudoClass::Open => StaticSelNode::Pseudo(StaticSimplePseudo::Open),
                PseudoClass::Scope => StaticSelNode::Pseudo(StaticSimplePseudo::Scope),
                PseudoClass::Root => StaticSelNode::Pseudo(StaticSimplePseudo::Root),
                PseudoClass::FirstChild => StaticSelNode::Pseudo(StaticSimplePseudo::FirstChild),
                PseudoClass::LastChild => StaticSelNode::Pseudo(StaticSimplePseudo::LastChild),
                PseudoClass::OnlyChild => StaticSelNode::Pseudo(StaticSimplePseudo::OnlyChild),
                PseudoClass::FirstOfType => StaticSelNode::Pseudo(StaticSimplePseudo::FirstOfType),
                PseudoClass::LastOfType => StaticSelNode::Pseudo(StaticSimplePseudo::LastOfType),
                PseudoClass::OnlyOfType => StaticSelNode::Pseudo(StaticSimplePseudo::OnlyOfType),
                PseudoClass::Dir(TextDirection::Ltr) => {
                    StaticSelNode::Pseudo(StaticSimplePseudo::DirLtr)
                }
                PseudoClass::Dir(TextDirection::Rtl) => {
                    StaticSelNode::Pseudo(StaticSimplePseudo::DirRtl)
                }
                PseudoClass::NthChild(ab) => StaticSelNode::NthChild(ab.a, ab.b),
                PseudoClass::NthLastChild(ab) => StaticSelNode::NthLastChild(ab.a, ab.b),
                PseudoClass::NthOfType(ab) => StaticSelNode::NthOfType(ab.a, ab.b),
                PseudoClass::NthLastOfType(ab) => StaticSelNode::NthLastOfType(ab.a, ab.b),
                PseudoClass::Not(list) => {
                    let mut ids = Vec::with_capacity(list.len());
                    for c in list {
                        ids.push(self.emit_complex_sel(c)?);
                    }
                    let (s, l) = self.push_u32s(&ids);
                    StaticSelNode::Not(s, l)
                }
                PseudoClass::Is(list) => {
                    let mut ids = Vec::with_capacity(list.len());
                    for c in list {
                        ids.push(self.emit_complex_sel(c)?);
                    }
                    let (s, l) = self.push_u32s(&ids);
                    StaticSelNode::Is(s, l)
                }
                PseudoClass::Where(list) => {
                    let mut ids = Vec::with_capacity(list.len());
                    for c in list {
                        ids.push(self.emit_complex_sel(c)?);
                    }
                    let (s, l) = self.push_u32s(&ids);
                    StaticSelNode::Where(s, l)
                }
                PseudoClass::Has(rels) => {
                    let mut ids = Vec::with_capacity(rels.len());
                    for r in rels {
                        ids.push(self.emit_rel_sel(r)?);
                    }
                    let (s, l) = self.push_u32s(&ids);
                    StaticSelNode::Has(s, l)
                }
                _ => {
                    return Err(emit_err(
                        "FULL_CASCADE-only pseudo-class cannot enter static IR",
                    ));
                }
            },
        };
        let idx = self.sel_nodes.len() as u32;
        self.sel_nodes.push(node);
        Ok(idx)
    }

    fn emit_compound_sel(&mut self, c: &CompoundSelector) -> Result<u32, SheetParseError> {
        let element = match &c.element {
            None => None,
            Some(ElementSelector::Universal) => Some(StaticElement::Universal),
            Some(ElementSelector::Tag(t)) => {
                let tag = StaticZenuiTag::from_css(t)
                    .ok_or_else(|| emit_err("non-ZenUI element tag cannot enter static IR"))?;
                Some(StaticElement::Tag(tag))
            }
            Some(_) => {
                return Err(emit_err(
                    "namespaced element selector rejected in static IR",
                ));
            }
        };
        let mut sids = Vec::with_capacity(c.simples.len());
        for s in &c.simples {
            sids.push(self.emit_simple_sel(s)?);
        }
        let (simples_start, simples_len) = self.push_u32s(&sids);
        let pseudo_element = match &c.pseudo_element {
            None => None,
            Some(PseudoElement::Before) => Some(StaticPseudoElement::Before),
            Some(PseudoElement::After) => Some(StaticPseudoElement::After),
            Some(PseudoElement::Placeholder) => Some(StaticPseudoElement::Placeholder),
            Some(PseudoElement::Selection) => Some(StaticPseudoElement::Selection),
            Some(_) => {
                return Err(emit_err(
                    "FULL_CASCADE-only pseudo-element cannot enter static IR",
                ));
            }
        };
        let idx = self.sel_nodes.len() as u32;
        self.sel_nodes.push(StaticSelNode::Compound {
            element,
            simples_start,
            simples_len,
            pseudo_element,
        });
        Ok(idx)
    }

    fn emit_complex_sel(&mut self, c: &ComplexSelector) -> Result<u32, SheetParseError> {
        let head = self.emit_compound_sel(&c.head)?;
        let mut pairs = Vec::with_capacity(c.tail.len() * 2);
        for (comb, comp) in &c.tail {
            pairs.push(Self::emit_combinator(*comb));
            pairs.push(self.emit_compound_sel(comp)?);
        }
        let (tail_start, _) = self.push_u32s(&pairs);
        let idx = self.sel_nodes.len() as u32;
        self.sel_nodes.push(StaticSelNode::Complex {
            head,
            tail_start,
            tail_len: c.tail.len() as u32,
        });
        Ok(idx)
    }

    fn emit_rel_sel(&mut self, r: &RelativeSelector) -> Result<u32, SheetParseError> {
        let leading = match r.leading {
            None => None,
            Some(Combinator::Descendant) => Some(StaticCombinator::Descendant),
            Some(Combinator::Child) => Some(StaticCombinator::Child),
            Some(Combinator::NextSibling) => Some(StaticCombinator::NextSibling),
            Some(Combinator::SubsequentSibling) => {
                return Err(emit_err(":has(~ ...) rejected in CURRENT static IR"));
            }
        };
        let selector = self.emit_complex_sel(&r.selector)?;
        let idx = self.sel_nodes.len() as u32;
        self.sel_nodes
            .push(StaticSelNode::RelSel { leading, selector });
        Ok(idx)
    }

    fn emit_selector_list(&mut self, list: &SelectorList) -> Result<u32, SheetParseError> {
        let mut ids = Vec::with_capacity(list.selectors.len());
        for c in &list.selectors {
            ids.push(self.emit_complex_sel(c)?);
        }
        let (s, l) = self.push_u32s(&ids);
        let idx = self.sel_nodes.len() as u32;
        self.sel_nodes.push(StaticSelNode::List(s, l));
        Ok(idx)
    }

    const fn emit_range_op(op: RangeOp) -> StaticRangeOp {
        match op {
            RangeOp::Lt => StaticRangeOp::Lt,
            RangeOp::Le => StaticRangeOp::Le,
            RangeOp::Gt => StaticRangeOp::Gt,
            RangeOp::Ge => StaticRangeOp::Ge,
            RangeOp::Eq => StaticRangeOp::Eq,
        }
    }

    fn emit_media_cond(&mut self, cond: &MediaCondition) -> Result<u32, SheetParseError> {
        let node = match cond {
            MediaCondition::Feature(feat) => match feat {
                MediaFeature::Width { op, value } => {
                    StaticMediaNode::Width(Self::emit_range_op(*op), self.emit_val(value)?)
                }
                MediaFeature::Height { op, value } => {
                    StaticMediaNode::Height(Self::emit_range_op(*op), self.emit_val(value)?)
                }
                MediaFeature::Orientation(s) => StaticMediaNode::Orientation(self.intern_str(s)),
                MediaFeature::PrefersColorScheme(s) => {
                    StaticMediaNode::PrefersColorScheme(self.intern_str(s))
                }
                MediaFeature::PrefersReducedMotion(s) => {
                    StaticMediaNode::PrefersReducedMotion(self.intern_str(s))
                }
                MediaFeature::PrefersContrast(s) => {
                    StaticMediaNode::PrefersContrast(self.intern_str(s))
                }
                MediaFeature::ForcedColors(s) => StaticMediaNode::ForcedColors(self.intern_str(s)),
                MediaFeature::Pointer(s) => StaticMediaNode::Pointer(self.intern_str(s)),
                MediaFeature::AnyPointer(s) => StaticMediaNode::AnyPointer(self.intern_str(s)),
                MediaFeature::Hover(s) => StaticMediaNode::Hover(self.intern_str(s)),
                MediaFeature::AnyHover(s) => StaticMediaNode::AnyHover(self.intern_str(s)),
                _ => {
                    return Err(emit_err(
                        "FULL_CASCADE-only @media feature cannot enter static IR",
                    ));
                }
            },
            MediaCondition::GeneralEnclosed => {
                return Err(emit_err(
                    "@media general-enclosed cannot enter CURRENT static IR",
                ));
            }
            MediaCondition::Not(inner) => StaticMediaNode::Not(self.emit_media_cond(inner)?),
            MediaCondition::And(list) => {
                let mut ids = Vec::with_capacity(list.len());
                for c in list {
                    ids.push(self.emit_media_cond(c)?);
                }
                let (s, l) = self.push_u32s(&ids);
                StaticMediaNode::And(s, l)
            }
            MediaCondition::Or(list) => {
                let mut ids = Vec::with_capacity(list.len());
                for c in list {
                    ids.push(self.emit_media_cond(c)?);
                }
                let (s, l) = self.push_u32s(&ids);
                StaticMediaNode::Or(s, l)
            }
        };
        let idx = self.media_nodes.len() as u32;
        self.media_nodes.push(node);
        Ok(idx)
    }

    fn emit_media_query(&mut self, q: &MediaQuery) -> Result<u32, SheetParseError> {
        let media_type = match q.media_type {
            None => None,
            Some(MediaType::All) => Some(StaticMediaType::All),
            Some(MediaType::Screen) => Some(StaticMediaType::Screen),
            Some(_) => return Err(emit_err("non-desktop @media type cannot enter static IR")),
        };
        let condition = match q.condition.as_ref() {
            Some(c) => self.emit_media_cond(c)?,
            None => NONE_U32,
        };
        let idx = self.media_nodes.len() as u32;
        self.media_nodes.push(StaticMediaNode::Query {
            negated: q.negated,
            media_type,
            condition,
        });
        Ok(idx)
    }

    fn emit_media_list(&mut self, list: &MediaQueryList) -> Result<u32, SheetParseError> {
        let mut ids = Vec::with_capacity(list.queries.len());
        for q in &list.queries {
            ids.push(self.emit_media_query(q)?);
        }
        let (s, l) = self.push_u32s(&ids);
        let idx = self.media_nodes.len() as u32;
        self.media_nodes.push(StaticMediaNode::List(s, l));
        Ok(idx)
    }

    fn emit_container_cond(&mut self, cond: &ContainerCondition) -> Result<u32, SheetParseError> {
        let node = match cond {
            ContainerCondition::Feature(feat) => match feat {
                ContainerFeature::InlineSize { op, value } => {
                    StaticContainerNode::InlineSize(Self::emit_range_op(*op), self.emit_val(value)?)
                }
                ContainerFeature::BlockSize { op, value } => {
                    StaticContainerNode::BlockSize(Self::emit_range_op(*op), self.emit_val(value)?)
                }
                _ => {
                    return Err(emit_err(
                        "FULL_CASCADE-only @container feature cannot enter static IR",
                    ));
                }
            },
            ContainerCondition::Not(inner) => {
                StaticContainerNode::Not(self.emit_container_cond(inner)?)
            }
            ContainerCondition::And(list) => {
                let mut ids = Vec::with_capacity(list.len());
                for c in list {
                    ids.push(self.emit_container_cond(c)?);
                }
                let (s, l) = self.push_u32s(&ids);
                StaticContainerNode::And(s, l)
            }
            ContainerCondition::Or(list) => {
                let mut ids = Vec::with_capacity(list.len());
                for c in list {
                    ids.push(self.emit_container_cond(c)?);
                }
                let (s, l) = self.push_u32s(&ids);
                StaticContainerNode::Or(s, l)
            }
        };
        let idx = self.container_nodes.len() as u32;
        self.container_nodes.push(node);
        Ok(idx)
    }

    fn emit_container_query(&mut self, q: &ContainerQuery) -> Result<u32, SheetParseError> {
        let cond = q
            .condition
            .as_ref()
            .ok_or_else(|| emit_err("name-only @container query cannot enter CURRENT static IR"))?;
        let condition = self.emit_container_cond(cond)?;
        let name = self.intern_opt_str(q.name.as_deref());
        let idx = self.container_nodes.len() as u32;
        self.container_nodes.push(StaticContainerNode::Query {
            name,
            negated: q.negated,
            condition,
        });
        Ok(idx)
    }

    fn emit_conditions(
        &mut self,
        conds: &[std::sync::Arc<RuleCondition>],
    ) -> Result<(u32, u32), SheetParseError> {
        if conds.is_empty() {
            return Ok((0, 0));
        }
        let mut emitted = Vec::with_capacity(conds.len());
        for c in conds {
            match c.as_ref() {
                RuleCondition::Media(m) => {
                    emitted.push(StaticCond::Media(self.emit_media_list(m)?))
                }
                RuleCondition::Container(cl) => {
                    if cl.queries.len() != 1 {
                        return Err(emit_err(
                            "multi-branch @container list cannot enter CURRENT static IR",
                        ));
                    }
                    emitted.push(StaticCond::Container(
                        self.emit_container_query(&cl.queries[0])?,
                    ));
                }
                RuleCondition::Supports(_) => {
                    return Err(emit_err(
                        "unstripped @supports condition cannot enter CURRENT static IR",
                    ));
                }
                RuleCondition::StartingStyle => emitted.push(StaticCond::StartingStyle),
            }
        }
        let start = self.conditions.len() as u32;
        self.conditions.extend(emitted);
        Ok((start, conds.len() as u32))
    }

    fn emit_syntax(&mut self, syn: &PropertySyntax) -> u32 {
        let node = match syn {
            PropertySyntax::Universal => StaticSyntaxNode::Universal,
            PropertySyntax::Length => StaticSyntaxNode::Length,
            PropertySyntax::Percentage => StaticSyntaxNode::Percentage,
            PropertySyntax::LengthPercentage => StaticSyntaxNode::LengthPercentage,
            PropertySyntax::Color => StaticSyntaxNode::Color,
            PropertySyntax::Number => StaticSyntaxNode::Number,
            PropertySyntax::Integer => StaticSyntaxNode::Integer,
            PropertySyntax::Angle => StaticSyntaxNode::Angle,
            PropertySyntax::Time => StaticSyntaxNode::Time,
            PropertySyntax::Resolution => StaticSyntaxNode::Resolution,
            PropertySyntax::CustomIdent => StaticSyntaxNode::CustomIdent,
            PropertySyntax::StringVal => StaticSyntaxNode::StringVal,
            PropertySyntax::Url => StaticSyntaxNode::Url,
            PropertySyntax::Image => StaticSyntaxNode::Image,
            PropertySyntax::TransformFunction => StaticSyntaxNode::TransformFunction,
            PropertySyntax::TransformList => StaticSyntaxNode::TransformList,
            PropertySyntax::Ident(s) => StaticSyntaxNode::Ident(self.intern_str(s)),
            PropertySyntax::Union(items) => {
                let mut ids = Vec::with_capacity(items.len());
                for item in items {
                    ids.push(self.emit_syntax(item));
                }
                let (s, l) = self.push_u32s(&ids);
                StaticSyntaxNode::Union(s, l)
            }
            PropertySyntax::Multiplier(inner, ch) => {
                let ci = self.emit_syntax(inner);
                StaticSyntaxNode::Multiplier(ci, *ch == '#')
            }
        };
        let idx = self.syntax_nodes.len() as u32;
        self.syntax_nodes.push(node);
        idx
    }
}

/// 将已剥离 `@supports` 的 `CURRENT` [`CompiledSheet`] 构造为 [`OwnedStaticSheet`]。
///
/// # Errors
///
/// 非 `CURRENT` 样式表或包含不支持的 `@layer`/`@supports`/非 ZenUI 元素/非有限数值时返回 [`SheetParseError`]。
pub fn build_static_sheet(sheet: &CompiledSheet) -> Result<OwnedStaticSheet, SheetParseError> {
    let data = &sheet.data;
    if !data.checked_current {
        return Err(emit_err(
            "only CapabilityMatrix::CURRENT sheets may emit StaticSheet IR",
        ));
    }
    if !data.layer_order.is_empty() {
        return Err(emit_err("@layer rules cannot enter CURRENT StaticSheet IR"));
    }
    let mut t = EmitTables::new();

    for rule in &data.rules {
        if rule.layer.is_some() {
            return Err(emit_err("layered rule cannot enter CURRENT StaticSheet IR"));
        }
        let sel_list = t.emit_selector_list(&rule.selector)?;
        let (cond_start, cond_len) = t.emit_conditions(&rule.conditions)?;
        let decl_start = t.decls.len() as u32;
        for &d in rule.decls.iter() {
            let sd = t.emit_decl(d)?;
            t.decls.push(sd);
        }
        let decl_len = rule.decls.len() as u32;
        let label = t.intern_opt_str(rule.label.as_deref());
        t.rules.push(StaticRule {
            sel_list,
            cond_start,
            cond_len,
            decl_start,
            decl_len,
            label,
            match_subject_directly: rule.match_subject_directly,
        });
    }

    for prop in &data.properties {
        if prop.layer.is_some() {
            return Err(emit_err(
                "layered @property cannot enter CURRENT StaticSheet IR",
            ));
        }
        let custom_idx = t.intern_custom_prop(prop.prop.name);
        let syntax = t.emit_syntax(&prop.prop.syntax);
        let initial_raw = t.intern_opt_str(prop.prop.initial_value.as_deref());
        let initial_val = match prop.prop.initial_value.as_deref() {
            Some(raw) => match zenui_css_value_parse::value::parse_value(raw) {
                Ok(parsed) => t.emit_val(&parsed)?,
                Err(_) => NONE_U32,
            },
            None => NONE_U32,
        };
        let (cond_start, cond_len) = t.emit_conditions(&prop.conditions)?;
        t.properties.push(StaticPropRule {
            custom_idx,
            syntax,
            inherits: prop.prop.inherits,
            initial_raw,
            initial_val,
            cond_start,
            cond_len,
        });
    }

    for (idx, kf) in data.keyframes.iter().enumerate() {
        if data
            .keyframe_layers
            .get(idx)
            .and_then(|l| l.as_deref())
            .is_some()
        {
            return Err(emit_err(
                "layered @keyframes cannot enter CURRENT StaticSheet IR",
            ));
        }
        let name = t.intern_str(&kf.name);
        let stop_start = t.kf_stops.len() as u32;
        for stop in &kf.stops {
            let (off_start, off_len) = t.push_u32s(&stop.offsets_bp);
            let decl_start = t.decls.len() as u32;
            for &d in stop.decls.iter() {
                let sd = t.emit_decl(d)?;
                t.decls.push(sd);
            }
            let decl_len = stop.decls.len() as u32;
            t.kf_stops.push(StaticKfStop {
                off_start,
                off_len,
                decl_start,
                decl_len,
            });
        }
        let stop_len = kf.stops.len() as u32;
        let conds = data
            .keyframe_conditions
            .get(idx)
            .map_or(&[][..], |c| c.as_ref());
        let (cond_start, cond_len) = t.emit_conditions(conds)?;
        t.keyframes.push(StaticKeyframe {
            name,
            stop_start,
            stop_len,
            cond_start,
            cond_len,
        });
    }

    for hook in &data.hooks {
        let h = t.intern_str(hook);
        t.hooks.push(h);
    }

    let mut sorted_defaults: Vec<(CustomPropId, &str)> = data
        .theme_defaults
        .iter()
        .map(|(cid, val)| (*cid, val.as_ref()))
        .collect();
    sorted_defaults.sort_unstable_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    for (cid, raw) in sorted_defaults {
        let custom_idx = t.intern_custom_prop(cid);
        let raw_idx = t.intern_str(raw);
        let val_idx = match zenui_css_value_parse::value::parse_value(raw) {
            Ok(parsed) => t.emit_val(&parsed)?,
            Err(_) => NONE_U32,
        };
        t.theme_defaults.push(StaticThemeDefault {
            custom_idx,
            raw: raw_idx,
            val: val_idx,
        });
    }

    let required_caps =
        required_caps_for_sheet_parts(&data.rules, &data.properties, &data.keyframes).bits();
    Ok(OwnedStaticSheet {
        required_caps,
        tables: t,
    })
}

/// 将 `CURRENT` 内联声明切片构造为 [`OwnedStaticInlineDecls`]。
///
/// # Errors
///
/// 存在未经 `CURRENT` 校验或含非法值的声明时返回 [`SheetParseError`]。
pub fn build_static_inline(
    decls: &[InlineDecl],
) -> Result<OwnedStaticInlineDecls, SheetParseError> {
    let mut t = EmitTables::new();
    let mut caps = CapabilityFlags::NONE;
    for &entry in decls {
        if !entry.is_checked_current() {
            return Err(emit_err(
                "only CapabilityMatrix::CURRENT InlineDecls may emit StaticInlineDecls IR",
            ));
        }
        let d = entry.decl();
        caps = caps.union(required_caps_for_decl(d));
        let sd = t.emit_decl(d)?;
        t.decls.push(sd);
    }
    Ok(OwnedStaticInlineDecls {
        required_caps: caps.bits(),
        tables: t,
    })
}

/// 将已剥离 `@supports` 的 `CURRENT` [`CompiledSheet`] 发射为使用 `__z::` 短前缀的 `StaticSheet` Rust 常量初始化表达式。
///
/// # Errors
///
/// 非 `CURRENT` 或包含不支持构造时返回 [`SheetParseError`]。
pub fn emit_static_sheet_rust(sheet: &CompiledSheet) -> Result<String, SheetParseError> {
    Ok(build_static_sheet(sheet)?.to_rust_expr())
}

/// 将 `CURRENT` 内联声明切片发射为使用 `__z::` 短前缀的 `StaticInlineDecls` Rust 常量初始化表达式。
///
/// # Errors
///
/// 存在未经 `CURRENT` 校验的声明时返回 [`SheetParseError`]。
pub fn emit_static_inline_rust(decls: &[InlineDecl]) -> Result<String, SheetParseError> {
    Ok(build_static_inline(decls)?.to_rust_expr())
}
