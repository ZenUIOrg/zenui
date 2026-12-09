//! CSS 颜色函数（`rgb`/`rgba`/`hsl`/`hsla`/`oklch`/`color-mix`）的严格通道文法解析。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::value::{
    CalcExpr, ColorMixStop, ColorSpace, CssColor, CssValue, HueInterpolationMethod, ListSeparator,
    Unit, parse_component_depth, parse_space_list_depth, split_top_level_commas,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CalcChannelType {
    Number,
    Percentage,
    Angle,
    Dynamic,
}

fn combine_calc_channel(a: CalcChannelType, b: CalcChannelType) -> Option<CalcChannelType> {
    use CalcChannelType as T;
    match (a, b) {
        (T::Dynamic, x) | (x, T::Dynamic) => Some(x),
        (x, y) if x == y => Some(x),
        _ => None,
    }
}

fn infer_color_calc_type(expr: &CalcExpr) -> Option<CalcChannelType> {
    use CalcChannelType as T;
    match expr {
        CalcExpr::Number(_) => Some(T::Number),
        CalcExpr::Percentage(_) => Some(T::Percentage),
        CalcExpr::Dimension { unit, .. } => {
            matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad).then_some(T::Angle)
        }
        CalcExpr::Var { .. } => Some(T::Dynamic),
        CalcExpr::Neg(a) => infer_color_calc_type(a),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) => {
            combine_calc_channel(infer_color_calc_type(a)?, infer_color_calc_type(b)?)
        }
        CalcExpr::Mul(a, b) => match (infer_color_calc_type(a)?, infer_color_calc_type(b)?) {
            (T::Number, x) | (x, T::Number) | (T::Dynamic, x) | (x, T::Dynamic) => Some(x),
            _ => None,
        },
        CalcExpr::Div(a, b) => {
            let ta = infer_color_calc_type(a)?;
            let tb = infer_color_calc_type(b)?;
            matches!(tb, T::Number | T::Dynamic).then_some(ta)
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
            let mut iter = xs.iter();
            let mut acc = infer_color_calc_type(iter.next()?)?;
            for item in iter {
                acc = combine_calc_channel(acc, infer_color_calc_type(item)?)?;
            }
            Some(acc)
        }
        CalcExpr::Clamp(a, b, c) => combine_calc_channel(
            combine_calc_channel(infer_color_calc_type(a)?, infer_color_calc_type(b)?)?,
            infer_color_calc_type(c)?,
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelKind {
    /// 数值、百分比、`calc()`、`var()`（空格语法下可含 `none`）。
    NumberOrPercent,
    /// 仅百分比、`calc()`、`var()`（传统逗号 `hsl()` 的饱和度/亮度）。
    PercentOnly,
    /// 数值、角度、`calc()`、`var()`（空格语法下可含 `none`）。
    AngleOrNumber,
}

fn is_valid_channel(value: &CssValue, kind: ChannelKind, allow_none: bool) -> bool {
    match value {
        CssValue::Var { .. } => true,
        CssValue::Calc(expr) => {
            let Some(ty) = infer_color_calc_type(expr) else {
                return false;
            };
            match kind {
                ChannelKind::NumberOrPercent => matches!(
                    ty,
                    CalcChannelType::Number
                        | CalcChannelType::Percentage
                        | CalcChannelType::Dynamic
                ),
                ChannelKind::PercentOnly => {
                    matches!(ty, CalcChannelType::Percentage | CalcChannelType::Dynamic)
                }
                ChannelKind::AngleOrNumber => matches!(
                    ty,
                    CalcChannelType::Angle | CalcChannelType::Number | CalcChannelType::Dynamic
                ),
            }
        }
        CssValue::Ident(kw) if allow_none && kw.eq_ignore_ascii_case("none") => true,
        CssValue::Number(n) if n.is_finite() => {
            matches!(
                kind,
                ChannelKind::NumberOrPercent | ChannelKind::AngleOrNumber
            )
        }
        CssValue::Percentage(p) if p.is_finite() => {
            matches!(
                kind,
                ChannelKind::NumberOrPercent | ChannelKind::PercentOnly
            )
        }
        CssValue::Dimension { value: v, unit }
            if v.is_finite() && matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad) =>
        {
            matches!(kind, ChannelKind::AngleOrNumber)
        }
        _ => false,
    }
}

struct ChannelArgs {
    c1: CssValue,
    c2: CssValue,
    c3: CssValue,
    alpha: Option<CssValue>,
    comma_syntax: bool,
}

fn parse_channel_color_args(
    inner: &[SpannedToken],
    offset: usize,
    fn_name: &str,
    allow_comma: bool,
    depth: usize,
) -> Result<ChannelArgs, ParseError> {
    let comma_parts = split_top_level_commas(inner)?;
    if comma_parts.len() == 3 || comma_parts.len() == 4 {
        if !allow_comma {
            return Err(ParseError::new(
                format!("`{fn_name}()` uses space-separated CSS Color 4 syntax, not commas"),
                offset,
            ));
        }
        let c1 = parse_space_list_depth(comma_parts[0], depth)?;
        let c2 = parse_space_list_depth(comma_parts[1], depth)?;
        let c3 = parse_space_list_depth(comma_parts[2], depth)?;
        if matches!(c1, CssValue::Empty | CssValue::List { .. })
            || matches!(c2, CssValue::Empty | CssValue::List { .. })
            || matches!(c3, CssValue::Empty | CssValue::List { .. })
        {
            return Err(ParseError::new(
                format!("each comma-separated channel in `{fn_name}()` must be a single value"),
                offset,
            ));
        }
        let alpha = if comma_parts.len() == 4 {
            let al = parse_space_list_depth(comma_parts[3], depth)?;
            if matches!(al, CssValue::Empty | CssValue::List { .. }) {
                return Err(ParseError::new(
                    format!("alpha channel in `{fn_name}()` must be a single value"),
                    offset,
                ));
            }
            Some(al)
        } else {
            None
        };
        return Ok(ChannelArgs {
            c1,
            c2,
            c3,
            alpha,
            comma_syntax: true,
        });
    }
    if comma_parts.len() != 1 {
        return Err(ParseError::new(
            format!("`{fn_name}()` expects 3 or 4 channel arguments"),
            offset,
        ));
    }
    let mut items = Vec::new();
    let mut pos = 0;
    let slice = comma_parts[0];
    while pos < slice.len() {
        if matches!(slice[pos].token, CssToken::Whitespace) {
            pos += 1;
            continue;
        }
        items.push(parse_component_depth(slice, &mut pos, depth)?);
    }
    if items.len() == 3 {
        if items.iter().any(|v| matches!(v, CssValue::Delim('/'))) {
            return Err(ParseError::new(
                format!("unexpected `/` in `{fn_name}()` color channels"),
                offset,
            ));
        }
        let mut iter = items.into_iter();
        return Ok(ChannelArgs {
            c1: iter.next().unwrap(),
            c2: iter.next().unwrap(),
            c3: iter.next().unwrap(),
            alpha: None,
            comma_syntax: false,
        });
    }
    if items.len() == 5
        && matches!(items[3], CssValue::Delim('/'))
        && !items[..3].iter().any(|v| matches!(v, CssValue::Delim('/')))
        && !matches!(items[4], CssValue::Delim('/'))
    {
        let mut iter = items.into_iter();
        let c1 = iter.next().unwrap();
        let c2 = iter.next().unwrap();
        let c3 = iter.next().unwrap();
        let _slash = iter.next().unwrap();
        let alpha = iter.next().unwrap();
        return Ok(ChannelArgs {
            c1,
            c2,
            c3,
            alpha: Some(alpha),
            comma_syntax: false,
        });
    }
    Err(ParseError::new(
        format!("`{fn_name}()` expects `c1 c2 c3 [/ alpha]`"),
        offset,
    ))
}

pub(crate) fn parse_rgb(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let args = parse_channel_color_args(inner, offset, "rgb", true, depth)?;
    let allow_none = !args.comma_syntax;
    if !is_valid_channel(&args.c1, ChannelKind::NumberOrPercent, allow_none)
        || !is_valid_channel(&args.c2, ChannelKind::NumberOrPercent, allow_none)
        || !is_valid_channel(&args.c3, ChannelKind::NumberOrPercent, allow_none)
        || args
            .alpha
            .as_ref()
            .is_some_and(|a| !is_valid_channel(a, ChannelKind::NumberOrPercent, allow_none))
    {
        return Err(ParseError::new(
            "invalid channel token in `rgb()`/`rgba()` (expected numbers or percentages)",
            offset,
        ));
    }
    if args.comma_syntax {
        let channels = [&args.c1, &args.c2, &args.c3];
        let is_definite_num = |c: &CssValue| {
            matches!(c, CssValue::Number(_))
                || matches!(c, CssValue::Calc(e) if infer_color_calc_type(e) == Some(CalcChannelType::Number))
        };
        let is_definite_pct = |c: &CssValue| {
            matches!(c, CssValue::Percentage(_))
                || matches!(c, CssValue::Calc(e) if infer_color_calc_type(e) == Some(CalcChannelType::Percentage))
        };
        let has_num = channels.iter().any(|c| is_definite_num(c));
        let has_pct = channels.iter().any(|c| is_definite_pct(c));
        if has_num && has_pct {
            return Err(ParseError::new(
                "legacy comma-separated `rgb()` cannot mix numbers and percentages",
                offset,
            ));
        }
    }
    Ok(CssValue::Color(CssColor::Rgb {
        r: Box::new(args.c1),
        g: Box::new(args.c2),
        b: Box::new(args.c3),
        alpha: args.alpha.map(Box::new),
    }))
}

pub(crate) fn parse_hsl(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let args = parse_channel_color_args(inner, offset, "hsl", true, depth)?;
    let allow_none = !args.comma_syntax;
    // CSS Color 4：传统逗号 `hsl(h, s%, l%)` 要求 S/L 为百分比，现代空格语法
    // `hsl(h s l [/ a])` 允许 `<percentage> | <number> | none`（与 Chrome 实测一致）。
    let sl_kind = if args.comma_syntax {
        ChannelKind::PercentOnly
    } else {
        ChannelKind::NumberOrPercent
    };
    if !is_valid_channel(&args.c1, ChannelKind::AngleOrNumber, allow_none)
        || !is_valid_channel(&args.c2, sl_kind, allow_none)
        || !is_valid_channel(&args.c3, sl_kind, allow_none)
        || args
            .alpha
            .as_ref()
            .is_some_and(|a| !is_valid_channel(a, ChannelKind::NumberOrPercent, allow_none))
    {
        return Err(ParseError::new(
            "invalid channel token in `hsl()`/`hsla()`",
            offset,
        ));
    }
    Ok(CssValue::Color(CssColor::Hsl {
        h: Box::new(args.c1),
        s: Box::new(args.c2),
        l: Box::new(args.c3),
        alpha: args.alpha.map(Box::new),
    }))
}

pub(crate) fn parse_oklch(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let args = parse_channel_color_args(inner, offset, "oklch", false, depth)?;
    if !is_valid_channel(&args.c1, ChannelKind::NumberOrPercent, true)
        || !is_valid_channel(&args.c2, ChannelKind::NumberOrPercent, true)
        || !is_valid_channel(&args.c3, ChannelKind::AngleOrNumber, true)
        || args
            .alpha
            .as_ref()
            .is_some_and(|a| !is_valid_channel(a, ChannelKind::NumberOrPercent, true))
    {
        return Err(ParseError::new(
            "invalid channel token in `oklch()` (expected `L C H [/ alpha]`)",
            offset,
        ));
    }
    Ok(CssValue::Color(CssColor::Oklch {
        l: Box::new(args.c1),
        c: Box::new(args.c2),
        h: Box::new(args.c3),
        alpha: args.alpha.map(Box::new),
    }))
}

fn parse_color_mix_header(
    tokens: &[SpannedToken],
    offset: usize,
) -> Result<(ColorSpace, Option<HueInterpolationMethod>), ParseError> {
    let header: Vec<&CssToken> = tokens
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    match header.as_slice() {
        [CssToken::Ident(in_kw), CssToken::Ident(space_name)]
            if in_kw.eq_ignore_ascii_case("in") =>
        {
            let space = ColorSpace::from_css(space_name).ok_or_else(|| {
                ParseError::new(
                    format!("unsupported `color-mix()` color space `{space_name}`"),
                    offset,
                )
            })?;
            Ok((space, None))
        }
        [
            CssToken::Ident(in_kw),
            CssToken::Ident(space_name),
            CssToken::Ident(method_name),
            CssToken::Ident(hue_kw),
        ] if in_kw.eq_ignore_ascii_case("in") && hue_kw.eq_ignore_ascii_case("hue") => {
            let space = ColorSpace::from_css(space_name).ok_or_else(|| {
                ParseError::new(
                    format!("unsupported `color-mix()` color space `{space_name}`"),
                    offset,
                )
            })?;
            if !space.is_polar() {
                return Err(ParseError::new(
                    format!(
                        "hue interpolation method is only valid for polar color spaces, not `{space_name}`"
                    ),
                    offset,
                ));
            }
            let method = HueInterpolationMethod::from_css(method_name).ok_or_else(|| {
                ParseError::new(
                    format!("unsupported `color-mix()` hue interpolation method `{method_name}`"),
                    offset,
                )
            })?;
            Ok((space, Some(method)))
        }
        _ => Err(ParseError::new(
            "`color-mix()` must start with `in <colorspace> [<shorter|longer|increasing|decreasing> hue]`",
            offset,
        )),
    }
}

pub(crate) fn parse_color_mix(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let parts = split_top_level_commas(inner)?;
    // CSS Color 5：`color-mix()` 的 `<color-interpolation-method>` 可省略，默认使用 `in oklab`。
    let (space, hue_method, left, right) = match parts.as_slice() {
        [left_toks, right_toks] => (
            ColorSpace::Oklab,
            None,
            parse_color_mix_stop(left_toks, offset, depth)?,
            parse_color_mix_stop(right_toks, offset, depth)?,
        ),
        [header_toks, left_toks, right_toks] => {
            let (space, hue_method) = parse_color_mix_header(header_toks, offset)?;
            let left = parse_color_mix_stop(left_toks, offset, depth)?;
            let right = parse_color_mix_stop(right_toks, offset, depth)?;
            (space, hue_method, left, right)
        }
        _ => {
            return Err(ParseError::new(
                "`color-mix()` expects `[in <colorspace>,] <color1>, <color2>`",
                offset,
            ));
        }
    };
    Ok(CssValue::Color(CssColor::ColorMix {
        space,
        hue_method,
        left: Box::new(left),
        right: Box::new(right),
    }))
}

fn is_color_mix_color_like(v: &CssValue) -> bool {
    match v {
        CssValue::Color(_) | CssValue::Var { .. } => true,
        CssValue::Function { name, .. } => matches!(
            name.to_ascii_lowercase().as_str(),
            "rgb"
                | "rgba"
                | "hsl"
                | "hsla"
                | "oklch"
                | "color-mix"
                | "oklab"
                | "lab"
                | "lch"
                | "hwb"
                | "color"
                | "light-dark"
        ),
        _ => false,
    }
}

fn parse_color_mix_stop(
    tokens: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<ColorMixStop, ParseError> {
    let value = parse_space_list_depth(tokens, depth)?;
    let is_pct_like = |v: &CssValue| match v {
        CssValue::Percentage(p) => p.is_finite() && (0.0..=100.0).contains(p),
        CssValue::Calc(expr) => matches!(
            infer_color_calc_type(expr),
            Some(CalcChannelType::Percentage | CalcChannelType::Dynamic)
        ),
        CssValue::Var { .. } => true,
        _ => false,
    };
    match value {
        CssValue::List {
            separator: ListSeparator::Space,
            mut items,
        } if items.len() == 2 => {
            let second = items.pop().unwrap();
            let first = items.pop().unwrap();
            if is_color_mix_color_like(&first) && is_pct_like(&second) {
                Ok(ColorMixStop {
                    color: first,
                    percentage: Some(second),
                })
            } else if is_pct_like(&first) && is_color_mix_color_like(&second) {
                Ok(ColorMixStop {
                    color: second,
                    percentage: Some(first),
                })
            } else {
                Err(ParseError::new("invalid `color-mix()` stop", offset))
            }
        }
        CssValue::List { .. } => Err(ParseError::new(
            "expected `<color>` or `<color> <percentage>` in `color-mix()` stop",
            offset,
        )),
        CssValue::Empty => Err(ParseError::new("empty `color-mix()` stop", offset)),
        color if is_color_mix_color_like(&color) => Ok(ColorMixStop {
            color,
            percentage: None,
        }),
        _ => Err(ParseError::new("invalid `color-mix()` color stop", offset)),
    }
}

fn tokens_contain_var_call(tokens: &[SpannedToken]) -> bool {
    tokens
        .iter()
        .any(|t| matches!(&t.token, CssToken::Function(f) if f.eq_ignore_ascii_case("var")))
}

fn starts_with_from_ident(tokens: &[SpannedToken]) -> bool {
    tokens
        .iter()
        .map(|t| &t.token)
        .find(|t| !matches!(t, CssToken::Whitespace))
        .is_some_and(|t| matches!(t, CssToken::Ident(kw) if kw.eq_ignore_ascii_case("from")))
}

fn space_slice(v: &CssValue) -> Option<&[CssValue]> {
    match v {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => Some(items.as_slice()),
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
        | CssValue::Empty => None,
        other => Some(std::slice::from_ref(other)),
    }
}

fn has_direct_var(v: &CssValue) -> bool {
    space_slice(v).is_some_and(|items| items.iter().any(|it| matches!(it, CssValue::Var { .. })))
}

fn value_has_top_level_slash(v: &CssValue) -> bool {
    match v {
        CssValue::Delim('/') => true,
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items
            .iter()
            .any(|item| matches!(item, CssValue::Delim('/'))),
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelGrammar {
    Rgb,
    Hsl,
    Oklch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelSlot {
    NumPct,
    AngleNum,
}

impl ChannelGrammar {
    const fn slots(self) -> [ChannelSlot; 3] {
        match self {
            Self::Rgb => [
                ChannelSlot::NumPct,
                ChannelSlot::NumPct,
                ChannelSlot::NumPct,
            ],
            Self::Hsl => [
                ChannelSlot::AngleNum,
                ChannelSlot::NumPct,
                ChannelSlot::NumPct,
            ],
            Self::Oklch => [
                ChannelSlot::NumPct,
                ChannelSlot::NumPct,
                ChannelSlot::AngleNum,
            ],
        }
    }

    const fn has_angle_slot(self) -> bool {
        matches!(self, Self::Hsl | Self::Oklch)
    }

    const fn rel_keywords(self) -> &'static [&'static str] {
        match self {
            Self::Rgb => &["r", "g", "b", "alpha"],
            Self::Hsl => &["h", "s", "l", "alpha"],
            Self::Oklch => &["l", "c", "h", "alpha"],
        }
    }
}

fn is_valid_slot_token(
    v: &CssValue,
    slot: ChannelSlot,
    legacy_comma: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    match v {
        CssValue::Var { .. } => true,
        CssValue::Ident(kw) => {
            (!legacy_comma && kw.eq_ignore_ascii_case("none"))
                || rel_keywords.is_some_and(|kws| kws.iter().any(|k| kw.eq_ignore_ascii_case(k)))
        }
        CssValue::Number(n) => n.is_finite(),
        CssValue::Percentage(p) => matches!(slot, ChannelSlot::NumPct) && p.is_finite(),
        CssValue::Dimension { value, unit } => {
            matches!(slot, ChannelSlot::AngleNum)
                && value.is_finite()
                && matches!(unit, Unit::Deg | Unit::Rad | Unit::Grad | Unit::Turn)
        }
        CssValue::Calc(expr) => matches!(
            (slot, infer_color_calc_type(expr)),
            (
                ChannelSlot::NumPct,
                Some(
                    CalcChannelType::Number
                        | CalcChannelType::Percentage
                        | CalcChannelType::Dynamic,
                ),
            ) | (
                ChannelSlot::AngleNum,
                Some(CalcChannelType::Angle | CalcChannelType::Number | CalcChannelType::Dynamic),
            )
        ),
        _ => false,
    }
}

fn is_valid_any_channel_token(
    v: &CssValue,
    grammar: ChannelGrammar,
    legacy_comma: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    is_valid_slot_token(v, ChannelSlot::NumPct, legacy_comma, rel_keywords)
        || (grammar.has_angle_slot()
            && is_valid_slot_token(v, ChannelSlot::AngleNum, legacy_comma, rel_keywords))
}

fn check_non_var_bounds(items: &[CssValue], max_total: usize, max_contiguous: usize) -> bool {
    let mut total = 0usize;
    let mut run = 0usize;
    for it in items {
        if matches!(it, CssValue::Var { .. }) {
            run = 0;
        } else {
            total += 1;
            run += 1;
            if total > max_total || run > max_contiguous {
                return false;
            }
        }
    }
    true
}

fn is_angle_only_token(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && matches!(unit, Unit::Deg | Unit::Rad | Unit::Grad | Unit::Turn)
        }
        CssValue::Calc(expr) => matches!(infer_color_calc_type(expr), Some(CalcChannelType::Angle)),
        _ => false,
    }
}

fn is_legacy_hsl_percent_token(v: &CssValue) -> bool {
    match v {
        CssValue::Percentage(p) => p.is_finite(),
        CssValue::Calc(expr) => matches!(
            infer_color_calc_type(expr),
            Some(CalcChannelType::Percentage | CalcChannelType::Dynamic)
        ),
        _ => false,
    }
}

fn check_channel_sequence(
    channels: &[CssValue],
    grammar: ChannelGrammar,
    prefix_has_var: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    let slots = grammar.slots();
    let mut saw_var = prefix_has_var;
    let mut leading_fixed = 0usize;
    let mut non_var_seen = 0usize;
    let mut angle_only_seen = false;
    let mut after_last_slot_angle = false;
    let mut saw_var_after_last_slot_angle = false;
    let mut non_var_after_last_slot_angle = 0usize;
    for (idx, tok) in channels.iter().enumerate() {
        if matches!(tok, CssValue::Var { .. }) {
            saw_var = true;
            if after_last_slot_angle {
                saw_var_after_last_slot_angle = true;
            }
            continue;
        }
        if after_last_slot_angle {
            // `oklch`/`lch` 中色相角位于第 3 槽，其后若还有非 `var()` 记号则只能是经 `var()` 引入 `/` 后的单个 alpha。
            non_var_after_last_slot_angle += 1;
            if !saw_var_after_last_slot_angle
                || non_var_after_last_slot_angle > 1
                || !is_valid_slot_token(tok, ChannelSlot::NumPct, false, rel_keywords)
            {
                return false;
            }
        }
        if is_angle_only_token(tok) {
            if angle_only_seen || (slots[0] == ChannelSlot::AngleNum && non_var_seen >= 1) {
                return false;
            }
            angle_only_seen = true;
            if slots[2] == ChannelSlot::AngleNum {
                after_last_slot_angle = true;
            }
        }
        if !saw_var {
            let Some(&slot) = slots.get(idx) else {
                return false;
            };
            if !is_valid_slot_token(tok, slot, false, rel_keywords) {
                return false;
            }
            leading_fixed += 1;
        } else if leading_fixed == 3 {
            // 前 3 个显式通道槽已填满，后续非 `var()` 记号仅可能是经 `var()` 引入 `/` 后的 alpha。
            if !is_valid_slot_token(tok, ChannelSlot::NumPct, false, rel_keywords) {
                return false;
            }
        } else if !is_valid_any_channel_token(tok, grammar, false, rel_keywords) {
            return false;
        }
        non_var_seen += 1;
    }
    true
}

fn validate_space_channel_body(
    channels: &[CssValue],
    after_slash: Option<&[CssValue]>,
    grammar: ChannelGrammar,
    prefix_has_var: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    let is_var = |v: &CssValue| matches!(v, CssValue::Var { .. });
    if let Some(after) = after_slash {
        if after.is_empty()
            || !check_non_var_bounds(channels, 3, 3)
            || !check_non_var_bounds(after, 1, 1)
        {
            return false;
        }
        let channels_has_var = prefix_has_var || channels.iter().any(is_var);
        if (!channels_has_var && channels.len() != 3)
            || !check_channel_sequence(channels, grammar, prefix_has_var, rel_keywords)
        {
            return false;
        }
        // 含显式 `/` 时 `channels` 展开后恰为 3 槽，因此最后一个 `var()` 右侧的固定记号也具有确定槽位（自右向左 2、1、0）。
        let slots = grammar.slots();
        for (rev_idx, tok) in channels.iter().rev().enumerate() {
            if matches!(tok, CssValue::Var { .. }) {
                break;
            }
            let Some(slot_idx) = 2usize.checked_sub(rev_idx) else {
                return false;
            };
            if !is_valid_slot_token(tok, slots[slot_idx], false, rel_keywords) {
                return false;
            }
        }
        after
            .iter()
            .all(|it| is_valid_slot_token(it, ChannelSlot::NumPct, false, rel_keywords))
    } else {
        if !check_non_var_bounds(channels, 4, 3) {
            return false;
        }
        let channels_has_var = prefix_has_var || channels.iter().any(is_var);
        if !channels_has_var && channels.len() != 3 {
            return false;
        }
        let non_var_indices: Vec<usize> = channels
            .iter()
            .enumerate()
            .filter_map(|(i, it)| (!is_var(it)).then_some(i))
            .collect();
        if non_var_indices.len() == 4 {
            // 无字面 `/` 却有 4 个非 `var()` 记号时，必由第 3、4 项之间的 `var()` 补出 `/`，
            // 且 4 项分别固定对应 3 个通道槽与 alpha 槽。
            if non_var_indices[3] <= non_var_indices[2] + 1 {
                return false;
            }
            let slots = grammar.slots();
            return is_valid_slot_token(
                &channels[non_var_indices[0]],
                slots[0],
                false,
                rel_keywords,
            ) && is_valid_slot_token(
                &channels[non_var_indices[1]],
                slots[1],
                false,
                rel_keywords,
            ) && is_valid_slot_token(
                &channels[non_var_indices[2]],
                slots[2],
                false,
                rel_keywords,
            ) && is_valid_slot_token(
                &channels[non_var_indices[3]],
                ChannelSlot::NumPct,
                false,
                rel_keywords,
            );
        }
        check_channel_sequence(channels, grammar, prefix_has_var, rel_keywords)
    }
}

fn is_color_mix_method_keyword(v: &CssValue) -> bool {
    let CssValue::Ident(kw) = v else {
        return false;
    };
    let lower = kw.to_ascii_lowercase();
    lower == "in"
        || lower == "hue"
        || ColorSpace::from_css(&lower).is_some()
        || HueInterpolationMethod::from_css(&lower).is_some()
}

fn is_valid_var_color_mix_method_ast(v: &CssValue) -> bool {
    let Some(items) = space_slice(v) else {
        return false;
    };
    if !items.iter().any(|it| matches!(it, CssValue::Var { .. })) {
        return false;
    }
    let first_ok = matches!(items.first(), Some(CssValue::Var { .. }))
        || matches!(items.first(), Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("in"));
    first_ok
        && items
            .iter()
            .all(|it| matches!(it, CssValue::Var { .. }) || is_color_mix_method_keyword(it))
}

fn is_color_mix_stop_token(v: &CssValue) -> bool {
    is_color_mix_color_like(v)
        || matches!(v, CssValue::Percentage(p) if p.is_finite() && (0.0..=100.0).contains(p))
        || matches!(
            v,
            CssValue::Calc(expr)
                if matches!(
                    infer_color_calc_type(expr),
                    Some(CalcChannelType::Percentage | CalcChannelType::Dynamic)
                )
        )
}

fn is_valid_var_color_mix_stop_part_ast(v: &CssValue) -> bool {
    let Some(items) = space_slice(v) else {
        return false;
    };
    items.iter().any(|it| matches!(it, CssValue::Var { .. }))
        && items.iter().all(is_color_mix_stop_token)
}

fn is_valid_var_color_mix_head_ast(v: &CssValue) -> bool {
    let Some(items) = space_slice(v) else {
        return false;
    };
    items.iter().any(|it| matches!(it, CssValue::Var { .. }))
        && items
            .iter()
            .all(|it| is_color_mix_method_keyword(it) || is_color_mix_stop_token(it))
}

/// 优先按 CSS Color 4 严格解析通道颜色函数；仅当实参因包含 `var()` 而呈现不定长通道列表或
/// CSS Color 5 相对颜色语法（如 `rgb(var(--channels))`、`rgb(var(--rg), 0)`、`rgb(var(--ch) / 0.5)`、
/// `oklch(from var(--c) l c h / 50%)`）时保留为符号级 `CssValue::Function`（仍严格校验全部
/// `var()` 语法、源色合法性、通道位置类型、非 `var()` 数量上界与斜杠约束）；
/// 非相对颜色下写全 3/4 个显式通道参数的调用继续执行严格静态通道类型校验。
fn parse_channel_color_or_var(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
    strict_parse: fn(&[SpannedToken], usize, usize) -> Result<CssValue, ParseError>,
    grammar: ChannelGrammar,
) -> Result<CssValue, ParseError> {
    let allow_comma_syntax = matches!(grammar, ChannelGrammar::Rgb | ChannelGrammar::Hsl);
    match strict_parse(inner, offset, depth) {
        Ok(val) => Ok(val),
        Err(err) if tokens_contain_var_call(inner) || starts_with_from_ident(inner) => {
            let generic = crate::value::parse_generic_function_args(name, inner, offset, depth)?;
            let CssValue::Function { ref args, .. } = generic else {
                return Err(err);
            };
            if args.len() > 1 {
                // 仅允许传统逗号语法函数（rgb/rgba/hsl/hsla）在含直接 `var()` 时退化为 2 段逗号实参
                // （如 `rgb(var(--rg), 0)`、`hsl(200deg, var(--sl))`），禁止携带 `/` 且严格校验位置类型与连续长度。
                if !(allow_comma_syntax && args.len() == 2) {
                    return Err(err);
                }
                if args.iter().any(value_has_top_level_slash) || !args.iter().any(has_direct_var) {
                    return Err(err);
                }
                let (Some(items0), Some(items1)) = (space_slice(&args[0]), space_slice(&args[1]))
                else {
                    return Err(err);
                };
                if !check_non_var_bounds(items0, 4, 1) || !check_non_var_bounds(items1, 4, 1) {
                    return Err(err);
                }
                let total_non_var = items0
                    .iter()
                    .chain(items1.iter())
                    .filter(|it| !matches!(it, CssValue::Var { .. }))
                    .count();
                if total_non_var > 4 {
                    return Err(err);
                }
                let mut saw_var = false;
                let mut non_var_seen = 0usize;
                let mut angle_only_seen = false;
                for it in items0 {
                    if matches!(it, CssValue::Var { .. }) {
                        saw_var = true;
                        continue;
                    }
                    if is_angle_only_token(it) {
                        if angle_only_seen || non_var_seen >= 1 {
                            return Err(err);
                        }
                        angle_only_seen = true;
                    }
                    let ok = if grammar == ChannelGrammar::Hsl {
                        if !saw_var {
                            is_valid_slot_token(it, ChannelSlot::AngleNum, true, None)
                        } else {
                            is_valid_any_channel_token(it, grammar, true, None)
                        }
                    } else {
                        is_valid_slot_token(it, ChannelSlot::NumPct, true, None)
                    };
                    if !ok {
                        return Err(err);
                    }
                    non_var_seen += 1;
                }
                // 当 `items0` 无 `var()` 时，`hsl()` 逗号后的首项固定为饱和度 S，必须为 `<percentage>`。
                if grammar == ChannelGrammar::Hsl
                    && !saw_var
                    && let Some(first1) = items1.first()
                    && !matches!(first1, CssValue::Var { .. })
                    && !is_legacy_hsl_percent_token(first1)
                {
                    return Err(err);
                }
                // 逗号之后仅可能是 S/L/G/B/Alpha，绝不可能是色相角。
                if !items1
                    .iter()
                    .all(|it| is_valid_slot_token(it, ChannelSlot::NumPct, true, None))
                {
                    return Err(err);
                }
                return Ok(generic);
            }
            let Some(single) = args.first() else {
                return Err(err);
            };
            let items: &[CssValue] = match single {
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } => items.as_slice(),
                other => std::slice::from_ref(other),
            };
            let slash_positions: Vec<usize> = items
                .iter()
                .enumerate()
                .filter_map(|(idx, v)| matches!(v, CssValue::Delim('/')).then_some(idx))
                .collect();
            if slash_positions.len() > 1 {
                return Err(err);
            }
            // 先于非相对定长 arity 检查识别 CSS Color 5 相对颜色（如 `oklch(from var(--c) var(--lch) / 50%)`）。
            let is_relative_color = matches!(
                items.first(),
                Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("from")
            );
            if is_relative_color {
                let Some(origin) = items.get(1) else {
                    return Err(err);
                };
                if !is_color_mix_color_like(origin) {
                    return Err(err);
                }
                let origin_is_var = matches!(origin, CssValue::Var { .. });
                let rest = &items[2..];
                let (channels, after_slash) = match slash_positions.first().copied() {
                    Some(si) if si >= 2 => (&rest[..si - 2], Some(&rest[si - 1..])),
                    Some(_) => return Err(err),
                    None => (rest, None),
                };
                if !validate_space_channel_body(
                    channels,
                    after_slash,
                    grammar,
                    origin_is_var,
                    Some(grammar.rel_keywords()),
                ) {
                    return Err(err);
                }
                return Ok(generic);
            }
            if !items.iter().any(|it| matches!(it, CssValue::Var { .. })) {
                return Err(err);
            }
            let (channels, after_slash) = match slash_positions.first().copied() {
                Some(si) if si > 0 => (&items[..si], Some(&items[si + 1..])),
                Some(_) => return Err(err),
                None => (items, None),
            };
            if !validate_space_channel_body(channels, after_slash, grammar, false, None) {
                return Err(err);
            }
            Ok(generic)
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn parse_rgb_or_var(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    parse_channel_color_or_var(name, inner, offset, depth, parse_rgb, ChannelGrammar::Rgb)
}

pub(crate) fn parse_hsl_or_var(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    parse_channel_color_or_var(name, inner, offset, depth, parse_hsl, ChannelGrammar::Hsl)
}

pub(crate) fn parse_oklch_or_var(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    parse_channel_color_or_var(
        "oklch",
        inner,
        offset,
        depth,
        parse_oklch,
        ChannelGrammar::Oklch,
    )
}

/// `color-mix()` 在 2/3 段逗号参数齐全时保持严格校验；
/// 仅在含直接 `var()` 导致逗号段数不足（如 `color-mix(var(--all))`、`color-mix(in oklab, var(--stops))`）
/// 或第 1 段插值方法为合理的 `var()` 形式（`var(...)` 或 `in ... var(...)` 且两侧色标均合法）时
/// 保留符号级 `Function`。
pub(crate) fn parse_color_mix_or_var(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    match parse_color_mix(inner, offset, depth) {
        Ok(val) => Ok(val),
        Err(err) if tokens_contain_var_call(inner) => {
            let generic =
                crate::value::parse_generic_function_args("color-mix", inner, offset, depth)?;
            let CssValue::Function { ref args, .. } = generic else {
                return Err(err);
            };
            let parts = split_top_level_commas(inner)?;
            match args.len() {
                1 if is_valid_var_color_mix_head_ast(&args[0]) => Ok(generic),
                2 if parts.len() == 2 => {
                    let valid_header_and_var = (parse_color_mix_header(parts[0], offset).is_ok()
                        || is_valid_var_color_mix_method_ast(&args[0]))
                        && is_valid_var_color_mix_stop_part_ast(&args[1]);
                    let valid_stop_and_var = (parse_color_mix_stop(parts[0], offset, depth)
                        .is_ok()
                        && is_valid_var_color_mix_stop_part_ast(&args[1]))
                        || (is_valid_var_color_mix_head_ast(&args[0])
                            && parse_color_mix_stop(parts[1], offset, depth).is_ok());
                    if valid_header_and_var || valid_stop_and_var {
                        Ok(generic)
                    } else {
                        Err(err)
                    }
                }
                3 if parts.len() == 3 => {
                    if is_valid_var_color_mix_method_ast(&args[0])
                        && parse_color_mix_stop(parts[1], offset, depth).is_ok()
                        && parse_color_mix_stop(parts[2], offset, depth).is_ok()
                    {
                        Ok(generic)
                    } else {
                        Err(err)
                    }
                }
                _ => Err(err),
            }
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use crate::value::parse_value;

    #[test]
    fn symbolic_var_color_channels_reject_invalid_wrappers_and_units() {
        for bad in [
            "rgb(var(--x) garbage, 0)",
            "hsl(var(--h) 10px, 50%)",
            "hsl(var(--h), 50% 50%)",
            "rgb(calc(var(--x) + 1), 0)",
            "rgb(none, var(--gb))",
            "oklch(bogus(var(--x)))",
            "rgb(bogus(var(--x)))",
            "rgb(calc(1px + var(--x)))",
            "oklch(calc(1px + var(--x)))",
            "rgb(calc(var(--x) + 1))",
            "rgb((var(--x) 10px))",
            "rgb(255 0 / var(--a))",
            "color-mix(bogus(var(--x)))",
            "color-mix(in oklab, bogus(var(--x)))",
            "color-mix(in bogus(var(--x)), red, blue)",
            "color-mix(var(--x) garbage, red)",
            "rgb(from bogus(var(--x)))",
            "oklch(from bogus(var(--x)) 10px 20px)",
            "rgb(from var(--c) / )",
            "oklch(from var(--c) l c h / )",
            "rgb(from var(--c) 10px 20px 30px)",
            "rgb(from red 10px 20px 30px / var(--a))",
            "hsl(from red 50% s l / var(--a))",
            "oklch(from red 120deg c h / var(--a))",
            "hsl(50%, var(--sl))",
            "hsl(var(--hs), 120deg)",
            "hsl(50% var(--sl))",
            "oklch(120deg var(--ch))",
            "rgb(1 2 3 4 var(--x))",
            "oklch(0.5 0.1 120 0.5 var(--x))",
            "rgb(1 2 var(--x) 3 4 / 0.5)",
            "rgb(1 2 3 / 0.5 0.5 var(--x))",
            "rgb(1 2 3 / 0.5 var(--x) 0.5)",
            "oklch(0.5 0.1 120 / 0.5 0.5 var(--x))",
            "rgb(1 2 var(--x), 0)",
            "hsl(120deg 50% 50% var(--x) 120deg)",
            "rgb(from red 10px 20px 30px)",
            "hsl(from red 50% s l)",
            "oklch(from red 120deg c h)",
            "rgb(from red r g)",
            "rgb(from red r g b / )",
            "hsl(120deg var(--x) 120deg)",
            "hsl(0 var(--x) 120deg)",
            "hsl(120deg var(--x) 120deg, var(--y))",
            "hsl(from var(--c) 50% 50% 120deg)",
            "hsl(var(--x) 120deg 120deg)",
            "oklch(var(--x) 120deg 120deg)",
            "hsl(120deg, 50 var(--x))",
            "rgb(1 var(--x) 2 3 4)",
            "rgb(1 2 var(--x) 3 4)",
            "oklch(0.5 0.1 var(--x) 120 0.5)",
            "oklch(var(--l) 120deg 0.5)",
        ] {
            assert!(
                parse_value(bad).is_err(),
                "invalid symbolic var() color expression must be rejected: `{bad}`"
            );
        }
        for ok in [
            "rgb(var(--channels))",
            "rgb(var(--rg), 0)",
            "rgb(var(--r) 0, 0)",
            "rgb(calc(var(--r) + 1), var(--gb))",
            "rgb(var(--ch) / 0.5)",
            "rgb(1 2 3 var(--x) 0.5)",
            "rgb(1 2 3 / 0.5 var(--x))",
            "hsl(200deg, var(--sl))",
            "hsl(120deg, 50% var(--x))",
            "hsl(var(--h) 120deg var(--sl))",
            "hsl(var(--h), 50)",
            "oklch(var(--channels))",
            "oklch(var(--l) 120deg var(--slash) 0.5)",
            "oklch(var(--l) 120deg / 50%)",
            "rgb(from red r g b)",
            "rgb(from rgb(0 0 0 / 0.1) r g b / 50%)",
            "rgb(from currentcolor r g b)",
            "hsl(from red h s l / alpha)",
            "oklch(from red l c h / 50%)",
            "rgb(from var(--c))",
            "rgb(from var(--c) var(--ch))",
            "rgb(from var(--c) r g b / r)",
            "oklch(from var(--c) l c h / 50%)",
            "oklch(from var(--c) var(--lch))",
            "oklch(from var(--c) var(--lch) / 50%)",
            "oklch(from red calc(0.5 + var(--dl)) c h)",
            "color-mix(var(--all))",
            "color-mix(in oklab, var(--stops))",
            "color-mix(in var(--space), red, blue)",
            "color-mix(var(--method), red 20%, blue)",
        ] {
            assert!(
                parse_value(ok).is_ok(),
                "valid symbolic var() color expression must parse: `{ok}`"
            );
        }
    }
}
