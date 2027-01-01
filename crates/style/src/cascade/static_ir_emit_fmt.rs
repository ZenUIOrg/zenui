//! 编译期静态级联 IR（`ZCT1`）确定性 Rust `const` 文本格式化器。
//!
//! 从 [`super::static_ir_emit`] 拆出以控制单文件体积；输出全部使用 `__z::` 短前缀并借助
//! `..__z::StaticSheet::EMPTY` / `..__z::StaticInlineDecls::EMPTY` 省略空数组，保持宏展开产物紧凑。

use std::fmt::Write as _;

use super::static_ir::{
    StaticAttrMatcher, StaticCalc, StaticCond, StaticContainerNode, StaticDecl, StaticDeclVal,
    StaticElement, StaticMediaNode, StaticPoolEntry, StaticPropId, StaticSelNode, StaticSyntaxNode,
    StaticUnit, StaticVal,
};
use super::static_ir_emit::EmitTables;
use super::value::{CascadeSystemColor, CascadeWideKeyword, CompactUnit};

fn fmt_f64_lit(out: &mut String, v: f64) {
    let s = format!("{v:?}");
    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
        let _ = write!(out, "{s}.0_f64");
    } else {
        let _ = write!(out, "{s}_f64");
    }
}

fn fmt_unit(out: &mut String, u: StaticUnit) {
    match u {
        StaticUnit::Other(idx) => {
            let _ = write!(out, "__z::StaticUnit::Other({idx})");
        }
        _ => {
            let _ = write!(out, "__z::StaticUnit::{u:?}");
        }
    }
}

fn fmt_compact_unit(out: &mut String, u: CompactUnit) {
    let _ = write!(out, "__z::CompactUnit::{u:?}");
}

fn fmt_wide_kw(out: &mut String, kw: CascadeWideKeyword) {
    let _ = write!(out, "__z::CascadeWideKeyword::{kw:?}");
}

fn fmt_sys_color(out: &mut String, s: CascadeSystemColor) {
    let _ = write!(out, "__z::CascadeSystemColor::{s:?}");
}

fn fmt_calc(out: &mut String, c: StaticCalc) {
    match c {
        StaticCalc::Num(a) => {
            let _ = write!(out, "__z::StaticCalc::Num({a})");
        }
        StaticCalc::Const(k) => {
            let _ = write!(out, "__z::StaticCalc::Const(__z::StaticCalcConst::{k:?})");
        }
        StaticCalc::Pct(a) => {
            let _ = write!(out, "__z::StaticCalc::Pct({a})");
        }
        StaticCalc::Dim(a, u) => {
            let _ = write!(out, "__z::StaticCalc::Dim({a},");
            fmt_unit(out, u);
            out.push(')');
        }
        StaticCalc::SizeKeyword => out.push_str("__z::StaticCalc::SizeKeyword"),
        StaticCalc::Var(a, b, c) => {
            let _ = write!(out, "__z::StaticCalc::Var({a},{b},{c})");
        }
        StaticCalc::Neg(a) => {
            let _ = write!(out, "__z::StaticCalc::Neg({a})");
        }
        StaticCalc::Add(a, b) => {
            let _ = write!(out, "__z::StaticCalc::Add({a},{b})");
        }
        StaticCalc::Sub(a, b) => {
            let _ = write!(out, "__z::StaticCalc::Sub({a},{b})");
        }
        StaticCalc::Mul(a, b) => {
            let _ = write!(out, "__z::StaticCalc::Mul({a},{b})");
        }
        StaticCalc::Div(a, b) => {
            let _ = write!(out, "__z::StaticCalc::Div({a},{b})");
        }
        StaticCalc::Min(a, b) => {
            let _ = write!(out, "__z::StaticCalc::Min({a},{b})");
        }
        StaticCalc::Max(a, b) => {
            let _ = write!(out, "__z::StaticCalc::Max({a},{b})");
        }
        StaticCalc::Clamp(a, b, c) => {
            let _ = write!(out, "__z::StaticCalc::Clamp({a},{b},{c})");
        }
        StaticCalc::MathFn(a, b, c) => {
            let _ = write!(out, "__z::StaticCalc::MathFn({a},{b},{c})");
        }
    }
}

fn fmt_val(out: &mut String, v: StaticVal) {
    match v {
        StaticVal::Empty => out.push_str("__z::StaticVal::Empty"),
        StaticVal::Wide(kw) => {
            out.push_str("__z::StaticVal::Wide(");
            fmt_wide_kw(out, kw);
            out.push(')');
        }
        StaticVal::Ident(a) => {
            let _ = write!(out, "__z::StaticVal::Ident({a})");
        }
        StaticVal::Str(a) => {
            let _ = write!(out, "__z::StaticVal::Str({a})");
        }
        StaticVal::Num(a) => {
            let _ = write!(out, "__z::StaticVal::Num({a})");
        }
        StaticVal::Pct(a) => {
            let _ = write!(out, "__z::StaticVal::Pct({a})");
        }
        StaticVal::Dim(a, u) => {
            let _ = write!(out, "__z::StaticVal::Dim({a},");
            fmt_unit(out, u);
            out.push(')');
        }
        StaticVal::ColorHex(c) => {
            let _ = write!(
                out,
                "__z::StaticVal::ColorHex([{},{},{},{}])",
                c[0], c[1], c[2], c[3]
            );
        }
        StaticVal::ColorNamed(a, b) => {
            let _ = write!(out, "__z::StaticVal::ColorNamed({a},{b})");
        }
        StaticVal::ColorCurrent(a) => {
            let _ = write!(out, "__z::StaticVal::ColorCurrent({a})");
        }
        StaticVal::ColorSystem(s, r) => {
            out.push_str("__z::StaticVal::ColorSystem(");
            fmt_sys_color(out, s);
            let _ = write!(out, ",{r})");
        }
        StaticVal::ColorRgb(s) => {
            let _ = write!(out, "__z::StaticVal::ColorRgb({s})");
        }
        StaticVal::ColorHsl(s, leg) => {
            let _ = write!(out, "__z::StaticVal::ColorHsl({s},{leg})");
        }
        StaticVal::ColorOklch(s) => {
            let _ = write!(out, "__z::StaticVal::ColorOklch({s})");
        }
        StaticVal::ColorMix(sp, hm, s) => {
            let _ = write!(
                out,
                "__z::StaticVal::ColorMix(__z::StaticColorSpace::{sp:?},"
            );
            match hm {
                Some(h) => {
                    let _ = write!(out, "Some(__z::StaticHueMethod::{h:?})");
                }
                None => out.push_str("None"),
            }
            let _ = write!(out, ",{s})");
        }
        StaticVal::Var(a, b, c) => {
            let _ = write!(out, "__z::StaticVal::Var({a},{b},{c})");
        }
        StaticVal::Calc(a) => {
            let _ = write!(out, "__z::StaticVal::Calc({a})");
        }
        StaticVal::Ratio(a, b) => {
            let _ = write!(out, "__z::StaticVal::Ratio({a},{b})");
        }
        StaticVal::Func(a, b, c) => {
            let _ = write!(out, "__z::StaticVal::Func({a},{b},{c})");
        }
        StaticVal::SpaceList(a, b) => {
            let _ = write!(out, "__z::StaticVal::SpaceList({a},{b})");
        }
        StaticVal::CommaList(a, b) => {
            let _ = write!(out, "__z::StaticVal::CommaList({a},{b})");
        }
        StaticVal::Delim(ch) => {
            let _ = write!(out, "__z::StaticVal::Delim({ch:?})");
        }
        StaticVal::Hash(a) => {
            let _ = write!(out, "__z::StaticVal::Hash({a})");
        }
        StaticVal::Paren(a) => {
            let _ = write!(out, "__z::StaticVal::Paren({a})");
        }
        StaticVal::Bracket(a) => {
            let _ = write!(out, "__z::StaticVal::Bracket({a})");
        }
        StaticVal::RawTokens(a) => {
            let _ = write!(out, "__z::StaticVal::RawTokens({a})");
        }
    }
}

fn fmt_pool_entry(out: &mut String, e: StaticPoolEntry) {
    match e {
        StaticPoolEntry::Css { val, raw } => {
            let _ = write!(out, "__z::StaticPoolEntry::Css{{val:{val},raw:{raw}}}");
        }
        StaticPoolEntry::Custom { val, raw, author } => {
            let _ = write!(
                out,
                "__z::StaticPoolEntry::Custom{{val:{val},raw:{raw},author:{author}}}"
            );
        }
    }
}

fn fmt_decl(out: &mut String, d: StaticDecl) {
    out.push_str("__z::StaticDecl{prop:");
    match d.prop {
        StaticPropId::Std(p) => {
            let _ = write!(out, "__z::StaticPropId::Std(__z::StandardProperty::{p:?})");
        }
        StaticPropId::Custom(i) => {
            let _ = write!(out, "__z::StaticPropId::Custom({i})");
        }
    }
    out.push_str(",val:");
    match d.val {
        StaticDeclVal::Empty => out.push_str("__z::StaticDeclVal::Empty"),
        StaticDeclVal::Wide(kw) => {
            out.push_str("__z::StaticDeclVal::Wide(");
            fmt_wide_kw(out, kw);
            out.push(')');
        }
        StaticDeclVal::Num(b) => {
            let _ = write!(out, "__z::StaticDeclVal::Num({b})");
        }
        StaticDeclVal::Pct(b) => {
            let _ = write!(out, "__z::StaticDeclVal::Pct({b})");
        }
        StaticDeclVal::Dim(b, u) => {
            let _ = write!(out, "__z::StaticDeclVal::Dim({b},");
            fmt_compact_unit(out, u);
            out.push(')');
        }
        StaticDeclVal::Srgba(c) => {
            let _ = write!(
                out,
                "__z::StaticDeclVal::Srgba([{},{},{},{}])",
                c[0], c[1], c[2], c[3]
            );
        }
        StaticDeclVal::NamedColor(i) => {
            let _ = write!(out, "__z::StaticDeclVal::NamedColor({i})");
        }
        StaticDeclVal::CurrentColor => out.push_str("__z::StaticDeclVal::CurrentColor"),
        StaticDeclVal::SysColor(s) => {
            out.push_str("__z::StaticDeclVal::SysColor(");
            fmt_sys_color(out, s);
            out.push(')');
        }
        StaticDeclVal::Ratio(n, den) => {
            let _ = write!(out, "__z::StaticDeclVal::Ratio({n},{den})");
        }
        StaticDeclVal::Ident(i) => {
            let _ = write!(out, "__z::StaticDeclVal::Ident({i})");
        }
        StaticDeclVal::Var(i) => {
            let _ = write!(out, "__z::StaticDeclVal::Var({i})");
        }
        StaticDeclVal::Calc(i) => {
            let _ = write!(out, "__z::StaticDeclVal::Calc({i})");
        }
        StaticDeclVal::Complex(i) => {
            let _ = write!(out, "__z::StaticDeclVal::Complex({i})");
        }
        StaticDeclVal::CustomRaw(i) => {
            let _ = write!(out, "__z::StaticDeclVal::CustomRaw({i})");
        }
    }
    let _ = write!(out, ",important:{}}}", d.important);
}

fn fmt_sel_node(out: &mut String, n: StaticSelNode) {
    match n {
        StaticSelNode::Class(a) => {
            let _ = write!(out, "__z::StaticSelNode::Class({a})");
        }
        StaticSelNode::Id(a) => {
            let _ = write!(out, "__z::StaticSelNode::Id({a})");
        }
        StaticSelNode::Attr {
            name,
            matcher,
            case,
        } => {
            let _ = write!(out, "__z::StaticSelNode::Attr{{name:{name},matcher:");
            match matcher {
                StaticAttrMatcher::Exists => out.push_str("__z::StaticAttrMatcher::Exists"),
                StaticAttrMatcher::Exact(v) => {
                    let _ = write!(out, "__z::StaticAttrMatcher::Exact({v})");
                }
                StaticAttrMatcher::Includes(v) => {
                    let _ = write!(out, "__z::StaticAttrMatcher::Includes({v})");
                }
                StaticAttrMatcher::Prefix(v) => {
                    let _ = write!(out, "__z::StaticAttrMatcher::Prefix({v})");
                }
                StaticAttrMatcher::Suffix(v) => {
                    let _ = write!(out, "__z::StaticAttrMatcher::Suffix({v})");
                }
                StaticAttrMatcher::Substring(v) => {
                    let _ = write!(out, "__z::StaticAttrMatcher::Substring({v})");
                }
            }
            let _ = write!(out, ",case:__z::StaticAttrCase::{case:?}}}");
        }
        StaticSelNode::Pseudo(p) => {
            let _ = write!(
                out,
                "__z::StaticSelNode::Pseudo(__z::StaticSimplePseudo::{p:?})"
            );
        }
        StaticSelNode::NthChild(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::NthChild({a},{b})");
        }
        StaticSelNode::NthLastChild(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::NthLastChild({a},{b})");
        }
        StaticSelNode::NthOfType(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::NthOfType({a},{b})");
        }
        StaticSelNode::NthLastOfType(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::NthLastOfType({a},{b})");
        }
        StaticSelNode::Not(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::Not({a},{b})");
        }
        StaticSelNode::Is(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::Is({a},{b})");
        }
        StaticSelNode::Where(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::Where({a},{b})");
        }
        StaticSelNode::Has(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::Has({a},{b})");
        }
        StaticSelNode::Compound {
            element,
            simples_start,
            simples_len,
            pseudo_element,
        } => {
            out.push_str("__z::StaticSelNode::Compound{element:");
            match element {
                None => out.push_str("None"),
                Some(StaticElement::Universal) => {
                    out.push_str("Some(__z::StaticElement::Universal)")
                }
                Some(StaticElement::Tag(t)) => {
                    let _ = write!(
                        out,
                        "Some(__z::StaticElement::Tag(__z::StaticZenuiTag::{t:?}))"
                    );
                }
            }
            let _ = write!(
                out,
                ",simples_start:{simples_start},simples_len:{simples_len},pseudo_element:"
            );
            match pseudo_element {
                None => out.push_str("None"),
                Some(pe) => {
                    let _ = write!(out, "Some(__z::StaticPseudoElement::{pe:?})");
                }
            }
            out.push('}');
        }
        StaticSelNode::Complex {
            head,
            tail_start,
            tail_len,
        } => {
            let _ = write!(
                out,
                "__z::StaticSelNode::Complex{{head:{head},tail_start:{tail_start},tail_len:{tail_len}}}"
            );
        }
        StaticSelNode::RelSel { leading, selector } => {
            out.push_str("__z::StaticSelNode::RelSel{leading:");
            match leading {
                None => out.push_str("None"),
                Some(c) => {
                    let _ = write!(out, "Some(__z::StaticCombinator::{c:?})");
                }
            }
            let _ = write!(out, ",selector:{selector}}}");
        }
        StaticSelNode::List(a, b) => {
            let _ = write!(out, "__z::StaticSelNode::List({a},{b})");
        }
    }
}

fn fmt_media_node(out: &mut String, n: StaticMediaNode) {
    match n {
        StaticMediaNode::Width(op, v) => {
            let _ = write!(
                out,
                "__z::StaticMediaNode::Width(__z::StaticRangeOp::{op:?},{v})"
            );
        }
        StaticMediaNode::Height(op, v) => {
            let _ = write!(
                out,
                "__z::StaticMediaNode::Height(__z::StaticRangeOp::{op:?},{v})"
            );
        }
        StaticMediaNode::Orientation(s) => {
            let _ = write!(out, "__z::StaticMediaNode::Orientation({s})");
        }
        StaticMediaNode::PrefersColorScheme(s) => {
            let _ = write!(out, "__z::StaticMediaNode::PrefersColorScheme({s})");
        }
        StaticMediaNode::PrefersReducedMotion(s) => {
            let _ = write!(out, "__z::StaticMediaNode::PrefersReducedMotion({s})");
        }
        StaticMediaNode::PrefersContrast(s) => {
            let _ = write!(out, "__z::StaticMediaNode::PrefersContrast({s})");
        }
        StaticMediaNode::ForcedColors(s) => {
            let _ = write!(out, "__z::StaticMediaNode::ForcedColors({s})");
        }
        StaticMediaNode::Pointer(s) => {
            let _ = write!(out, "__z::StaticMediaNode::Pointer({s})");
        }
        StaticMediaNode::AnyPointer(s) => {
            let _ = write!(out, "__z::StaticMediaNode::AnyPointer({s})");
        }
        StaticMediaNode::Hover(s) => {
            let _ = write!(out, "__z::StaticMediaNode::Hover({s})");
        }
        StaticMediaNode::AnyHover(s) => {
            let _ = write!(out, "__z::StaticMediaNode::AnyHover({s})");
        }
        StaticMediaNode::Not(a) => {
            let _ = write!(out, "__z::StaticMediaNode::Not({a})");
        }
        StaticMediaNode::And(a, b) => {
            let _ = write!(out, "__z::StaticMediaNode::And({a},{b})");
        }
        StaticMediaNode::Or(a, b) => {
            let _ = write!(out, "__z::StaticMediaNode::Or({a},{b})");
        }
        StaticMediaNode::Query {
            negated,
            media_type,
            condition,
        } => {
            let _ = write!(
                out,
                "__z::StaticMediaNode::Query{{negated:{negated},media_type:"
            );
            match media_type {
                None => out.push_str("None"),
                Some(mt) => {
                    let _ = write!(out, "Some(__z::StaticMediaType::{mt:?})");
                }
            }
            let _ = write!(out, ",condition:{condition}}}");
        }
        StaticMediaNode::List(a, b) => {
            let _ = write!(out, "__z::StaticMediaNode::List({a},{b})");
        }
    }
}

fn fmt_container_node(out: &mut String, n: StaticContainerNode) {
    match n {
        StaticContainerNode::InlineSize(op, v) => {
            let _ = write!(
                out,
                "__z::StaticContainerNode::InlineSize(__z::StaticRangeOp::{op:?},{v})"
            );
        }
        StaticContainerNode::BlockSize(op, v) => {
            let _ = write!(
                out,
                "__z::StaticContainerNode::BlockSize(__z::StaticRangeOp::{op:?},{v})"
            );
        }
        StaticContainerNode::Not(a) => {
            let _ = write!(out, "__z::StaticContainerNode::Not({a})");
        }
        StaticContainerNode::And(a, b) => {
            let _ = write!(out, "__z::StaticContainerNode::And({a},{b})");
        }
        StaticContainerNode::Or(a, b) => {
            let _ = write!(out, "__z::StaticContainerNode::Or({a},{b})");
        }
        StaticContainerNode::Query {
            name,
            negated,
            condition,
        } => {
            let _ = write!(
                out,
                "__z::StaticContainerNode::Query{{name:{name},negated:{negated},condition:{condition}}}"
            );
        }
    }
}

fn fmt_cond(out: &mut String, c: StaticCond) {
    match c {
        StaticCond::Media(a) => {
            let _ = write!(out, "__z::StaticCond::Media({a})");
        }
        StaticCond::Container(a) => {
            let _ = write!(out, "__z::StaticCond::Container({a})");
        }
        StaticCond::StartingStyle => out.push_str("__z::StaticCond::StartingStyle"),
    }
}

fn fmt_syntax_node(out: &mut String, n: StaticSyntaxNode) {
    match n {
        StaticSyntaxNode::Ident(a) => {
            let _ = write!(out, "__z::StaticSyntaxNode::Ident({a})");
        }
        StaticSyntaxNode::Union(a, b) => {
            let _ = write!(out, "__z::StaticSyntaxNode::Union({a},{b})");
        }
        StaticSyntaxNode::Multiplier(a, b) => {
            let _ = write!(out, "__z::StaticSyntaxNode::Multiplier({a},{b})");
        }
        _ => {
            let _ = write!(out, "__z::StaticSyntaxNode::{n:?}");
        }
    }
}

fn all_common_fields_present(required_caps: u32, t: &EmitTables) -> bool {
    required_caps != 0
        && !t.strings.is_empty()
        && !t.f64s.is_empty()
        && !t.u32s.is_empty()
        && !t.calc_nodes.is_empty()
        && !t.val_nodes.is_empty()
        && !t.pool_entries.is_empty()
        && !t.custom_props.is_empty()
        && !t.decls.is_empty()
}

fn fmt_common_fields(out: &mut String, required_caps: u32, t: &EmitTables) {
    if required_caps != 0 {
        let _ = write!(out, "required_caps:{required_caps},");
    }
    if !t.strings.is_empty() {
        out.push_str("strings:&[");
        for s in &t.strings {
            let _ = write!(out, "{s:?},");
        }
        out.push_str("],");
    }
    if !t.f64s.is_empty() {
        out.push_str("f64s:&[");
        for &v in &t.f64s {
            fmt_f64_lit(out, v);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.u32s.is_empty() {
        out.push_str("u32s:&[");
        for &u in &t.u32s {
            let _ = write!(out, "{u},");
        }
        out.push_str("],");
    }
    if !t.calc_nodes.is_empty() {
        out.push_str("calc_nodes:&[");
        for &c in &t.calc_nodes {
            fmt_calc(out, c);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.val_nodes.is_empty() {
        out.push_str("val_nodes:&[");
        for &v in &t.val_nodes {
            fmt_val(out, v);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.pool_entries.is_empty() {
        out.push_str("pool_entries:&[");
        for &e in &t.pool_entries {
            fmt_pool_entry(out, e);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.custom_props.is_empty() {
        out.push_str("custom_props:&[");
        for &c in &t.custom_props {
            let _ = write!(out, "{c},");
        }
        out.push_str("],");
    }
    if !t.decls.is_empty() {
        out.push_str("decls:&[");
        for &d in &t.decls {
            fmt_decl(out, d);
            out.push(',');
        }
        out.push_str("],");
    }
}

pub(super) fn format_static_sheet_rust(required_caps: u32, t: &EmitTables) -> String {
    let mut out = String::with_capacity(512);
    out.push_str("__z::StaticSheet{");
    fmt_common_fields(&mut out, required_caps, t);
    if !t.sel_nodes.is_empty() {
        out.push_str("sel_nodes:&[");
        for &n in &t.sel_nodes {
            fmt_sel_node(&mut out, n);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.media_nodes.is_empty() {
        out.push_str("media_nodes:&[");
        for &n in &t.media_nodes {
            fmt_media_node(&mut out, n);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.container_nodes.is_empty() {
        out.push_str("container_nodes:&[");
        for &n in &t.container_nodes {
            fmt_container_node(&mut out, n);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.conditions.is_empty() {
        out.push_str("conditions:&[");
        for &c in &t.conditions {
            fmt_cond(&mut out, c);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.syntax_nodes.is_empty() {
        out.push_str("syntax_nodes:&[");
        for &n in &t.syntax_nodes {
            fmt_syntax_node(&mut out, n);
            out.push(',');
        }
        out.push_str("],");
    }
    if !t.rules.is_empty() {
        out.push_str("rules:&[");
        for r in &t.rules {
            let _ = write!(
                out,
                "__z::StaticRule{{sel_list:{},cond_start:{},cond_len:{},decl_start:{},decl_len:{},label:{},match_subject_directly:{}}},",
                r.sel_list,
                r.cond_start,
                r.cond_len,
                r.decl_start,
                r.decl_len,
                r.label,
                r.match_subject_directly,
            );
        }
        out.push_str("],");
    }
    if !t.properties.is_empty() {
        out.push_str("properties:&[");
        for p in &t.properties {
            let _ = write!(
                out,
                "__z::StaticPropRule{{custom_idx:{},syntax:{},inherits:{},initial_raw:{},cond_start:{},cond_len:{}}},",
                p.custom_idx, p.syntax, p.inherits, p.initial_raw, p.cond_start, p.cond_len,
            );
        }
        out.push_str("],");
    }
    if !t.kf_stops.is_empty() {
        out.push_str("kf_stops:&[");
        for s in &t.kf_stops {
            let _ = write!(
                out,
                "__z::StaticKfStop{{off_start:{},off_len:{},decl_start:{},decl_len:{}}},",
                s.off_start, s.off_len, s.decl_start, s.decl_len
            );
        }
        out.push_str("],");
    }
    if !t.keyframes.is_empty() {
        out.push_str("keyframes:&[");
        for k in &t.keyframes {
            let _ = write!(
                out,
                "__z::StaticKeyframe{{name:{},stop_start:{},stop_len:{},cond_start:{},cond_len:{}}},",
                k.name, k.stop_start, k.stop_len, k.cond_start, k.cond_len
            );
        }
        out.push_str("],");
    }
    if !t.hooks.is_empty() {
        out.push_str("hooks:&[");
        for &h in &t.hooks {
            let _ = write!(out, "{h},");
        }
        out.push_str("],");
    }
    if !t.theme_defaults.is_empty() {
        out.push_str("theme_defaults:&[");
        for td in &t.theme_defaults {
            let _ = write!(
                out,
                "__z::StaticThemeDefault{{custom_idx:{},raw:{}}},",
                td.custom_idx, td.raw
            );
        }
        out.push_str("],");
    }
    let all_sheet = all_common_fields_present(required_caps, t)
        && !t.sel_nodes.is_empty()
        && !t.media_nodes.is_empty()
        && !t.container_nodes.is_empty()
        && !t.conditions.is_empty()
        && !t.syntax_nodes.is_empty()
        && !t.rules.is_empty()
        && !t.properties.is_empty()
        && !t.kf_stops.is_empty()
        && !t.keyframes.is_empty()
        && !t.hooks.is_empty()
        && !t.theme_defaults.is_empty();
    if all_sheet {
        out.push('}');
    } else {
        out.push_str("..__z::StaticSheet::EMPTY}");
    }
    out
}

pub(super) fn format_static_inline_rust(required_caps: u32, t: &EmitTables) -> String {
    let mut out = String::with_capacity(256);
    out.push_str("__z::StaticInlineDecls{");
    fmt_common_fields(&mut out, required_caps, t);
    if all_common_fields_present(required_caps, t) {
        out.push('}');
    } else {
        out.push_str("..__z::StaticInlineDecls::EMPTY}");
    }
    out
}
