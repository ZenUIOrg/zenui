//! ZCS1 / ZCI1 二进制载荷的条件规则（`@media` / `@container` / `style()` / `@supports`）定界解码子模块。
//!
//! - 严格同步 `zenui-css` 的 `MAX_BLOCK_DEPTH`、`MAX_CONDITION_OPS`（含同轴双端范围查询豁免）、
//!   `MAX_CONDITION_NESTING_DEPTH` 与容器名保留字规则；
//! - `@supports` 条件采用堆上显式工作栈防调用栈递归，`selector(...)` 与所有盒装/派生特征克隆均向
//!   [`BlobReader::charge_bytes`] 精确记账。

use std::sync::Arc;

use zenui_css_value_parse::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, ContainerQueryList, MAX_CONDITION_OPS,
    MediaCondition, MediaFeature, MediaQuery, MediaQueryList, RangeOp, StyleCondition,
    StyleFeature, SupportsCondition,
};
use zenui_css_value_parse::lexer::{tokenize, trim_css_ascii_ws};
use zenui_css_value_parse::parser::{MAX_BLOCK_DEPTH, RuleCondition};
use zenui_css_value_parse::value::validate_declaration_value_tokens;

use super::super::blob_codec::{
    BlobReader, MAX_CONDITION_NESTING_DEPTH, StringTable, check_bounded_depth, u8_to_media_type,
    u8_to_range_op,
};
use super::super::property::PropertyId;
use super::super::sheet::SheetParseError;
use super::bad;
use super::val::read_css_value;

pub(super) fn read_conditions(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<Arc<[Arc<RuleCondition>]>, SheetParseError> {
    let count = r.read_count_with_extra::<Arc<RuleCondition>>(
        MAX_BLOCK_DEPTH,
        std::mem::size_of::<RuleCondition>().saturating_add(16),
    )?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let cond = match r.read_u8()? {
            0 => RuleCondition::Media(read_media_query_list(r, strings)?),
            1 => RuleCondition::Container(read_container_query_list(r, strings)?),
            2 => RuleCondition::Supports(read_supports_condition(r, strings)?),
            3 => RuleCondition::StartingStyle,
            _ => return Err(bad("invalid RuleCondition tag in compiled style blob")),
        };
        out.push(Arc::new(cond));
    }
    Ok(Arc::from(out))
}

fn read_non_empty_str(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    err_msg: &'static str,
) -> Result<String, SheetParseError> {
    let s = r.read_owned_str(strings)?;
    if s.is_empty() {
        return Err(bad(err_msg));
    }
    Ok(s)
}

fn is_reserved_container_name(name: &str) -> bool {
    name.len() <= 16
        && matches!(
            name.to_ascii_lowercase().as_str(),
            "none"
                | "and"
                | "or"
                | "not"
                | "default"
                | "initial"
                | "inherit"
                | "unset"
                | "revert"
                | "revert-layer"
        )
}

fn is_canonical_double_range_ops(op1: RangeOp, op2: RangeOp) -> bool {
    // 双端范围查询 `a < x < b` / `a > x > b` 经 `parse_range_feature` 翻转左侧运算符后，
    // 必然产出异向严格/非严格不等号对（`(Gt|Ge, Lt|Le)` 或 `(Lt|Le, Gt|Ge)`），绝不产出同向对或 `Eq`。
    matches!(
        (op1, op2),
        (RangeOp::Gt | RangeOp::Ge, RangeOp::Lt | RangeOp::Le)
            | (RangeOp::Lt | RangeOp::Le, RangeOp::Gt | RangeOp::Ge)
    )
}

fn media_range_axis_op(cond: &MediaCondition) -> Option<(u8, RangeOp)> {
    match cond {
        MediaCondition::Feature(feat) => match feat {
            MediaFeature::Width { op, .. } => Some((0, *op)),
            MediaFeature::Height { op, .. } => Some((1, *op)),
            MediaFeature::AspectRatio { op, .. } => Some((2, *op)),
            MediaFeature::Resolution { op, .. } => Some((3, *op)),
            MediaFeature::Color { op, .. } => Some((4, *op)),
            MediaFeature::Monochrome { op, .. } => Some((5, *op)),
            MediaFeature::ColorIndex { op, .. } => Some((6, *op)),
            MediaFeature::DevicePixelRatio { op, .. } => Some((7, *op)),
            _ => None,
        },
        _ => None,
    }
}

fn container_range_axis_op(cond: &ContainerCondition) -> Option<(u8, RangeOp)> {
    match cond {
        ContainerCondition::Feature(feat) => match feat {
            ContainerFeature::InlineSize { op, .. } => Some((0, *op)),
            ContainerFeature::BlockSize { op, .. } => Some((1, *op)),
            ContainerFeature::AspectRatio { op, .. } => Some((2, *op)),
            _ => None,
        },
        _ => None,
    }
}

fn read_media_query_list(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<MediaQueryList, SheetParseError> {
    let count =
        r.read_count::<MediaQuery>(zenui_css_value_parse::at_rule::MAX_MEDIA_QUERIES_PER_LIST)?;
    let mut queries = Vec::with_capacity(count);
    for _ in 0..count {
        let negated = r.read_bool()?;
        let media_type = match r.read_u8()? {
            0 => None,
            tag => Some(
                u8_to_media_type(tag - 1)
                    .ok_or_else(|| bad("invalid MediaType tag in compiled style blob"))?,
            ),
        };
        let has_condition = r.read_bool()?;
        if media_type.is_none() && !has_condition {
            return Err(bad(
                "MediaQuery must specify a media type or condition in compiled style blob",
            ));
        }
        let mut features = Vec::new();
        let mut ops = 0usize;
        let condition = if has_condition {
            Some(read_media_condition(
                r,
                strings,
                0,
                &mut ops,
                &mut features,
            )?)
        } else {
            None
        };
        queries.push(MediaQuery {
            negated,
            media_type,
            features,
            condition,
        });
    }
    Ok(MediaQueryList { queries })
}

fn read_media_condition(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    depth: usize,
    ops: &mut usize,
    features: &mut Vec<MediaFeature>,
) -> Result<MediaCondition, SheetParseError> {
    match r.read_u8()? {
        0 => {
            let before = r.decoded_bytes();
            let feat = read_media_feature(r, strings)?;
            // `features` 在前序解码期间同步派生，且视口媒体特征会在 Phase 2 额外克隆至
            // `self_viewport_media` 与 `descendant_viewport_media`，一并按真实增量记账。
            let inner_delta = r.decoded_bytes().saturating_sub(before);
            let viewport_clones = if matches!(
                feat,
                MediaFeature::Width { .. }
                    | MediaFeature::Height { .. }
                    | MediaFeature::AspectRatio { .. }
                    | MediaFeature::Resolution { .. }
                    | MediaFeature::DevicePixelRatio { .. }
            ) {
                inner_delta.saturating_mul(2)
            } else {
                0
            };
            r.charge_bytes(
                std::mem::size_of::<MediaFeature>()
                    .saturating_add(inner_delta)
                    .saturating_add(viewport_clones),
            )?;
            features.push(feat.clone());
            Ok(MediaCondition::Feature(feat))
        }
        1 => {
            r.charge_bytes(16)?;
            Ok(MediaCondition::GeneralEnclosed)
        }
        2 => {
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@media` condition exceeds maximum operator count in compiled style blob",
                ));
            }
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            r.charge_bytes(std::mem::size_of::<MediaCondition>())?;
            Ok(MediaCondition::Not(Box::new(read_media_condition(
                r, strings, next, ops, features,
            )?)))
        }
        3 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count::<MediaCondition>(MAX_CONDITION_OPS + 1)?;
            if n < 2 {
                return Err(bad(
                    "MediaCondition::And requires at least two items in compiled style blob",
                ));
            }
            // 双端范围查询（如 `100px < width < 500px`）由解析器去糖为 2 元同轴 `And([Feature, Feature])` 且不耗 op；
            // 因此 2 元 `And` 允许在 `*ops == MAX_CONDITION_OPS` 时临时借用 1 槽位，子节点解码完后仅当确为同轴双端范围时退还。
            let added = n - 1;
            let prev_ops = *ops;
            let next_ops = prev_ops.saturating_add(added);
            let provisional_range = n == 2 && prev_ops <= MAX_CONDITION_OPS;
            if next_ops > MAX_CONDITION_OPS && !provisional_range {
                return Err(bad(
                    "`@media` condition exceeds maximum operator count in compiled style blob",
                ));
            }
            *ops = next_ops;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_media_condition(r, strings, next, ops, features)?);
            }
            if n == 2
                && let (Some((a, op1)), Some((b, op2))) = (
                    media_range_axis_op(&items[0]),
                    media_range_axis_op(&items[1]),
                )
                && a == b
                && is_canonical_double_range_ops(op1, op2)
            {
                *ops = ops.saturating_sub(1);
            }
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@media` condition exceeds maximum operator count in compiled style blob",
                ));
            }
            Ok(MediaCondition::And(items))
        }
        4 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count::<MediaCondition>(MAX_CONDITION_OPS + 1)?;
            if n < 2 {
                return Err(bad(
                    "MediaCondition::Or requires at least two items in compiled style blob",
                ));
            }
            *ops = ops.saturating_add(n - 1);
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@media` condition exceeds maximum operator count in compiled style blob",
                ));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_media_condition(r, strings, next, ops, features)?);
            }
            Ok(MediaCondition::Or(items))
        }
        _ => Err(bad("invalid MediaCondition tag in compiled style blob")),
    }
}

fn read_media_feature(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<MediaFeature, SheetParseError> {
    let tag = r.read_u8()?;
    let read_op = |r: &mut BlobReader<'_>| {
        u8_to_range_op(r.read_u8()?).ok_or_else(|| bad("invalid RangeOp tag"))
    };
    match tag {
        0 => Ok(MediaFeature::Width {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        1 => Ok(MediaFeature::Height {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        2 => Ok(MediaFeature::AspectRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        3 => Ok(MediaFeature::Resolution {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        4 => Ok(MediaFeature::Color {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        5 => Ok(MediaFeature::Monochrome {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        6 => Ok(MediaFeature::ColorIndex {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        7 => Ok(MediaFeature::DevicePixelRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        8 => Ok(MediaFeature::Orientation(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::Orientation in compiled style blob",
        )?)),
        9 => Ok(MediaFeature::PrefersColorScheme(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::PrefersColorScheme in compiled style blob",
        )?)),
        10 => Ok(MediaFeature::PrefersReducedMotion(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::PrefersReducedMotion in compiled style blob",
        )?)),
        11 => Ok(MediaFeature::PrefersContrast(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::PrefersContrast in compiled style blob",
        )?)),
        12 => Ok(MediaFeature::ForcedColors(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::ForcedColors in compiled style blob",
        )?)),
        13 => Ok(MediaFeature::Pointer(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::Pointer in compiled style blob",
        )?)),
        14 => Ok(MediaFeature::AnyPointer(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::AnyPointer in compiled style blob",
        )?)),
        15 => Ok(MediaFeature::Hover(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::Hover in compiled style blob",
        )?)),
        16 => Ok(MediaFeature::AnyHover(read_non_empty_str(
            r,
            strings,
            "empty MediaFeature::AnyHover in compiled style blob",
        )?)),
        17 => {
            let name = read_non_empty_str(
                r,
                strings,
                "empty MediaFeature::Other name in compiled style blob",
            )?;
            let value = if r.read_bool()? {
                Some(read_css_value(r, strings, true)?)
            } else {
                None
            };
            Ok(MediaFeature::Other { name, value })
        }
        _ => Err(bad("invalid MediaFeature tag in compiled style blob")),
    }
}

fn read_container_query_list(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<ContainerQueryList, SheetParseError> {
    let count = r.read_count::<ContainerQuery>(
        zenui_css_value_parse::at_rule::MAX_CONTAINER_QUERIES_PER_LIST,
    )?;
    if count == 0 {
        return Err(bad("empty ContainerQueryList in compiled style blob"));
    }
    let mut queries = Vec::with_capacity(count);
    let mut ops = 0usize;
    for _ in 0..count {
        let name = r.read_opt_owned_str(strings)?;
        if let Some(ref cname) = name
            && (cname.is_empty() || is_reserved_container_name(cname))
        {
            return Err(bad("invalid ContainerQuery name in compiled style blob"));
        }
        let negated = r.read_bool()?;
        let has_condition = r.read_bool()?;
        if !has_condition && (name.is_none() || negated) {
            return Err(bad(
                "ContainerQuery without condition requires non-negated container name",
            ));
        }
        let mut features = Vec::new();
        let condition = if has_condition {
            Some(read_container_condition(
                r,
                strings,
                0,
                &mut ops,
                &mut features,
            )?)
        } else {
            None
        };
        if condition.is_some() && features.is_empty() {
            return Err(bad(
                "ContainerQuery condition must contain at least one feature",
            ));
        }
        queries.push(ContainerQuery {
            name,
            negated,
            features,
            condition,
        });
    }
    Ok(ContainerQueryList { queries })
}

fn read_container_condition(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    depth: usize,
    ops: &mut usize,
    features: &mut Vec<ContainerFeature>,
) -> Result<ContainerCondition, SheetParseError> {
    match r.read_u8()? {
        0 => {
            let before = r.decoded_bytes();
            let feat = read_container_feature(r, strings, depth, ops)?;
            let inner_delta = r.decoded_bytes().saturating_sub(before);
            r.charge_bytes(std::mem::size_of::<ContainerFeature>().saturating_add(inner_delta))?;
            features.push(feat.clone());
            Ok(ContainerCondition::Feature(feat))
        }
        1 => {
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@container` condition exceeds maximum operator count in compiled style blob",
                ));
            }
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            r.charge_bytes(std::mem::size_of::<ContainerCondition>())?;
            Ok(ContainerCondition::Not(Box::new(read_container_condition(
                r, strings, next, ops, features,
            )?)))
        }
        2 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count::<ContainerCondition>(MAX_CONDITION_OPS + 1)?;
            if n < 2 {
                return Err(bad(
                    "ContainerCondition::And requires at least two items in compiled style blob",
                ));
            }
            let added = n - 1;
            let prev_ops = *ops;
            let next_ops = prev_ops.saturating_add(added);
            let provisional_range = n == 2 && prev_ops <= MAX_CONDITION_OPS;
            if next_ops > MAX_CONDITION_OPS && !provisional_range {
                return Err(bad(
                    "`@container` condition exceeds maximum operator count in compiled style blob",
                ));
            }
            *ops = next_ops;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_container_condition(r, strings, next, ops, features)?);
            }
            if n == 2
                && let (Some((a, op1)), Some((b, op2))) = (
                    container_range_axis_op(&items[0]),
                    container_range_axis_op(&items[1]),
                )
                && a == b
                && is_canonical_double_range_ops(op1, op2)
            {
                *ops = ops.saturating_sub(1);
            }
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@container` condition exceeds maximum operator count in compiled style blob",
                ));
            }
            Ok(ContainerCondition::And(items))
        }
        3 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count::<ContainerCondition>(MAX_CONDITION_OPS + 1)?;
            if n < 2 {
                return Err(bad(
                    "ContainerCondition::Or requires at least two items in compiled style blob",
                ));
            }
            *ops = ops.saturating_add(n - 1);
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@container` condition exceeds maximum operator count in compiled style blob",
                ));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_container_condition(r, strings, next, ops, features)?);
            }
            Ok(ContainerCondition::Or(items))
        }
        _ => Err(bad("invalid ContainerCondition tag in compiled style blob")),
    }
}

fn read_container_feature(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    depth: usize,
    ops: &mut usize,
) -> Result<ContainerFeature, SheetParseError> {
    let read_op = |r: &mut BlobReader<'_>| {
        u8_to_range_op(r.read_u8()?).ok_or_else(|| bad("invalid RangeOp tag"))
    };
    match r.read_u8()? {
        0 => Ok(ContainerFeature::InlineSize {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        1 => Ok(ContainerFeature::BlockSize {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        2 => Ok(ContainerFeature::Orientation(read_non_empty_str(
            r,
            strings,
            "empty ContainerFeature::Orientation in compiled style blob",
        )?)),
        3 => Ok(ContainerFeature::AspectRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings, true)?,
        }),
        4 => Ok(ContainerFeature::Boolean(read_non_empty_str(
            r,
            strings,
            "empty ContainerFeature::Boolean in compiled style blob",
        )?)),
        5 => {
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@container` style() query exceeds maximum operator count in compiled style blob",
                ));
            }
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            Ok(ContainerFeature::Style(read_style_condition(
                r, strings, next, ops,
            )?))
        }
        6 => Ok(ContainerFeature::Other(read_non_empty_str(
            r,
            strings,
            "empty ContainerFeature::Other in compiled style blob",
        )?)),
        _ => Err(bad("invalid ContainerFeature tag in compiled style blob")),
    }
}

fn read_style_condition(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
    depth: usize,
    ops: &mut usize,
) -> Result<StyleCondition, SheetParseError> {
    match r.read_u8()? {
        0 => {
            r.charge_bytes(std::mem::size_of::<StyleFeature>())?;
            let name = r.read_owned_str(strings)?;
            if !PropertyId::is_valid_custom_name(&name) {
                return Err(bad(
                    "invalid custom property name in style() query in compiled style blob",
                ));
            }
            let value = r.read_opt_owned_str(strings)?;
            if let Some(ref v) = value {
                r.check_css_tokenize_transient(v, false, 2)?;
                if trim_css_ascii_ws(v) != v.as_str() {
                    return Err(bad(
                        "non-trimmed style() custom property value in compiled style blob",
                    ));
                }
                let tokens = tokenize(v).map_err(|_| {
                    bad("invalid style() query value syntax in compiled style blob")
                })?;
                validate_declaration_value_tokens(&tokens, 0, true).map_err(|_| {
                    bad("invalid style() query value syntax in compiled style blob")
                })?;
            }
            Ok(StyleCondition::Feature(StyleFeature::CustomProp {
                name,
                value,
            }))
        }
        1 => {
            r.charge_bytes(std::mem::size_of::<StyleFeature>())?;
            Ok(StyleCondition::Feature(StyleFeature::Unsupported))
        }
        2 => {
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@container` style() condition exceeds maximum operator count in compiled style blob",
                ));
            }
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            r.charge_bytes(std::mem::size_of::<StyleCondition>())?;
            Ok(StyleCondition::Not(Box::new(read_style_condition(
                r, strings, next, ops,
            )?)))
        }
        3 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count::<StyleCondition>(MAX_CONDITION_OPS + 1)?;
            if n < 2 {
                return Err(bad(
                    "StyleCondition::And requires at least two items in compiled style blob",
                ));
            }
            *ops = ops.saturating_add(n - 1);
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@container` style() condition exceeds maximum operator count in compiled style blob",
                ));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_style_condition(r, strings, next, ops)?);
            }
            Ok(StyleCondition::And(items))
        }
        4 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count::<StyleCondition>(MAX_CONDITION_OPS + 1)?;
            if n < 2 {
                return Err(bad(
                    "StyleCondition::Or requires at least two items in compiled style blob",
                ));
            }
            *ops = ops.saturating_add(n - 1);
            if *ops > MAX_CONDITION_OPS {
                return Err(bad(
                    "`@container` style() condition exceeds maximum operator count in compiled style blob",
                ));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_style_condition(r, strings, next, ops)?);
            }
            Ok(StyleCondition::Or(items))
        }
        _ => Err(bad("invalid StyleCondition tag in compiled style blob")),
    }
}

fn read_supports_condition(
    r: &mut BlobReader<'_>,
    strings: &mut StringTable<'_>,
) -> Result<SupportsCondition, SheetParseError> {
    enum SupportsFrame {
        Not,
        Bin {
            is_or: bool,
            left: Option<Box<SupportsCondition>>,
        },
    }
    const NODE_BYTES: usize = std::mem::size_of::<SupportsCondition>();
    r.charge_bytes(NODE_BYTES)?;
    let mut frames: Vec<SupportsFrame> = Vec::new();
    let mut ops = 0usize;
    loop {
        let mut completed = match r.read_u8()? {
            0 => {
                let property = read_non_empty_str(
                    r,
                    strings,
                    "empty SupportsCondition::Declaration property in compiled style blob",
                )?;
                let value = r.read_owned_str(strings)?;
                // `@supports (prop: val)` 逐叶格式化拷贝并词法化解析（释放后回收）：
                // 按瞬时峰值核验预算（含 `format!` 拷贝、`raw_value` 及 `Vec<SpannedToken>` 扩容），
                // 既允许共享块多规则与 70 KiB 合法空白填充值，又阻断伪造超长值或高密度记号 OOM。
                r.check_css_tokenize_transient(&value, true, 3)?;
                SupportsCondition::Declaration { property, value }
            }
            1 => {
                // CSS Conditional Rules 4 允许空 `selector()`（求值为 `false`，`not selector()` 为有效规则）。
                let sel = r.read_owned_str(strings)?;
                r.check_css_tokenize_transient(&sel, true, 3)?;
                SupportsCondition::Selector(sel)
            }
            2 => SupportsCondition::FontTech(read_non_empty_str(
                r,
                strings,
                "empty SupportsCondition::FontTech in compiled style blob",
            )?),
            3 => SupportsCondition::FontFormat(read_non_empty_str(
                r,
                strings,
                "empty SupportsCondition::FontFormat in compiled style blob",
            )?),
            4 => SupportsCondition::GeneralEnclosed,
            5 => {
                ops += 1;
                if ops > MAX_CONDITION_OPS {
                    return Err(bad(
                        "`@supports` condition exceeds maximum operator count in compiled style blob",
                    ));
                }
                check_bounded_depth(frames.len(), MAX_CONDITION_NESTING_DEPTH)?;
                r.charge_bytes(NODE_BYTES)?;
                frames.push(SupportsFrame::Not);
                continue;
            }
            6 => {
                ops += 1;
                if ops > MAX_CONDITION_OPS {
                    return Err(bad(
                        "`@supports` condition exceeds maximum operator count in compiled style blob",
                    ));
                }
                check_bounded_depth(frames.len(), MAX_CONDITION_NESTING_DEPTH)?;
                r.charge_bytes(NODE_BYTES.saturating_mul(2))?;
                frames.push(SupportsFrame::Bin {
                    is_or: false,
                    left: None,
                });
                continue;
            }
            7 => {
                ops += 1;
                if ops > MAX_CONDITION_OPS {
                    return Err(bad(
                        "`@supports` condition exceeds maximum operator count in compiled style blob",
                    ));
                }
                check_bounded_depth(frames.len(), MAX_CONDITION_NESTING_DEPTH)?;
                r.charge_bytes(NODE_BYTES.saturating_mul(2))?;
                frames.push(SupportsFrame::Bin {
                    is_or: true,
                    left: None,
                });
                continue;
            }
            _ => return Err(bad("invalid SupportsCondition tag in compiled style blob")),
        };

        loop {
            match frames.pop() {
                None => return Ok(completed),
                Some(SupportsFrame::Not) => {
                    completed = SupportsCondition::Not(Box::new(completed));
                }
                Some(SupportsFrame::Bin { is_or, left: None }) => {
                    frames.push(SupportsFrame::Bin {
                        is_or,
                        left: Some(Box::new(completed)),
                    });
                    break;
                }
                Some(SupportsFrame::Bin {
                    is_or,
                    left: Some(lhs),
                }) => {
                    completed = if is_or {
                        SupportsCondition::Or(lhs, Box::new(completed))
                    } else {
                        SupportsCondition::And(lhs, Box::new(completed))
                    };
                }
            }
        }
    }
}
