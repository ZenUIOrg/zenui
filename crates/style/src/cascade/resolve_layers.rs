//! 多图层 `background-*` 与 `mask-*` 列表规范化（Stage 7：按图像图层数截断与循环扩展）。
//!
//! 对齐 CSS Backgrounds 3、CSS Compositing 1、CSS Masking 1 与 Chrome 158 计算值行为：
//! - 8 个背景子属性按 `background-image` 顶层逗号图层数 `N` 归一化；
//! - 7 个遮罩子属性按 `mask-image` 顶层逗号图层数 `N` 归一化；
//! - 仅在截断后的有效列表长度 `k = min(M, N)` 小于图层数 `N` 且元素不全相同时，
//!   稀疏保存原始前缀 `kept` 于 `layer_inherit_seeds`，保证多层 `inherit` 链与 Chrome 158 `FillLayer`
//!   语义完全一致，同时维持常态零额外堆分配与全相同列表的 `ComputedStyle` 结构 `Eq`。

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use zenui_css::lexer::{CssToken, tokenize};

use super::computed::ComputedStyle;
use super::facts::ResolveError;
use super::property::StandardProperty;
use super::resolve::{MAX_ELEMENT_CUSTOM_PROP_BYTES, PropertyTrace};
use super::resolve_format::format_computed_property_typed;

const BG_LAYER_PROPS: [StandardProperty; 8] = [
    StandardProperty::BackgroundPositionX,
    StandardProperty::BackgroundPositionY,
    StandardProperty::BackgroundSize,
    StandardProperty::BackgroundRepeat,
    StandardProperty::BackgroundOrigin,
    StandardProperty::BackgroundClip,
    StandardProperty::BackgroundAttachment,
    StandardProperty::BackgroundBlendMode,
];

const MASK_LAYER_PROPS: [StandardProperty; 7] = [
    StandardProperty::MaskRepeat,
    StandardProperty::MaskSize,
    StandardProperty::MaskPosition,
    StandardProperty::MaskOrigin,
    StandardProperty::MaskClip,
    StandardProperty::MaskComposite,
    StandardProperty::MaskMode,
];

/// 按词法层级统计顶层逗号分隔图层数（忽略 `url("a,b")`、`image-set(...)`、`calc(...)` 内部逗号），至少返回 1。
fn count_top_level_layers(text: &str) -> usize {
    let Ok(tokens) = tokenize(text) else {
        return 1;
    };
    let mut depth = 0usize;
    let mut count = 1usize;
    for tok in &tokens {
        match &tok.token {
            CssToken::Function(_)
            | CssToken::LeftParen
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Comma if depth == 0 => count += 1,
            _ => {}
        }
    }
    count
}

/// 按顶层逗号切分已格式化的列表属性，保留函数与括号内部逗号不被误拆。
fn split_top_level_comma_items(text: &str) -> Vec<&str> {
    let Ok(tokens) = tokenize(text) else {
        return vec![text.trim()];
    };
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut out = Vec::new();
    for tok in &tokens {
        match &tok.token {
            CssToken::Function(_)
            | CssToken::LeftParen
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Comma if depth == 0 => {
                out.push(text[start..tok.span.offset].trim());
                start = tok.span.offset + tok.span.len;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}

fn normalize_layer_group(
    style: &mut ComputedStyle,
    props: &[StandardProperty],
    layer_count: usize,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) -> Result<(), ResolveError> {
    use StandardProperty as P;
    for &prop in props {
        let (normalized, seed_opt) = {
            let raw: Cow<'_, str> = if prop == P::BackgroundSize {
                style
                    .computed_text_overrides
                    .as_ref()
                    .and_then(|m| m.get(&prop))
                    .map(|s| Cow::Borrowed(s.as_ref()))
                    .unwrap_or_else(|| {
                        Cow::Borrowed(style.paint.background_size.as_deref().unwrap_or("auto"))
                    })
            } else {
                style
                    .computed_text_overrides
                    .as_ref()
                    .and_then(|m| m.get(&prop))
                    .map(|s| Cow::Borrowed(s.as_ref()))
                    .unwrap_or_else(|| {
                        Cow::Owned(format_computed_property_typed(prop, style, None))
                    })
            };
            let items = split_top_level_comma_items(&raw);
            if items.is_empty() {
                continue;
            }
            let kept = &items[..items.len().min(layer_count)];
            let k = kept.len();
            // 预分配前校验总字节上限，拦截多图层 `none` 乘大 `calc(...)` 项造成的二次方内存放大 DoS。
            let mut total_bytes = 2usize.saturating_mul(layer_count.saturating_sub(1));
            for i in 0..layer_count {
                total_bytes = total_bytes.saturating_add(kept[i % k].len());
                if total_bytes > MAX_ELEMENT_CUSTOM_PROP_BYTES {
                    return Err(ResolveError::EvalDepthExceeded {
                        property: prop.css_name().to_owned(),
                    });
                }
            }
            let mut normalized = String::with_capacity(total_bytes);
            for i in 0..layer_count {
                if i > 0 {
                    normalized.push_str(", ");
                }
                normalized.push_str(kept[i % k]);
            }
            // 保留原始截断长度 `k` 而非按最小周期折叠：当 `k < layer_count` 且项不全相同时，
            // 多跳 `inherit`（如 `N=4,M=2 -> N=3 -> N=4` 与 `N=5,M=4 -> N=3 -> N=4`）会观测到 `k` 本身。
            let all_same = kept.iter().all(|&item| item == kept[0]);
            let seed_opt: Option<Arc<str>> =
                (k < layer_count && !all_same).then(|| Arc::from(kept.join(", ").as_str()));
            (normalized, seed_opt)
        };

        if prop == P::BackgroundSize {
            style.paint.background_size =
                (normalized != "auto").then(|| Arc::from(normalized.as_str()));
            style.clear_text_override(P::BackgroundSize);
        } else {
            let typed = format_computed_property_typed(prop, style, None);
            if normalized == typed {
                style.clear_text_override(prop);
            } else {
                style.set_text_override(prop, Arc::from(normalized.as_str()));
            }
        }
        if let Some(seed) = seed_opt {
            style.set_layer_inherit_seed(prop, seed);
        } else {
            style.clear_layer_inherit_seed(prop);
        }
        if record_trace && let Some(tr) = traces.get_mut(prop.css_name()) {
            tr.value = normalized;
        }
    }
    Ok(())
}

/// 按最终 `background-image` / `mask-image` 图层数规范化所有多图层背景与遮罩子属性。
pub(crate) fn apply_layer_list_normalization(
    style: &mut ComputedStyle,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) -> Result<(), ResolveError> {
    use StandardProperty as P;
    let bg_layers = style
        .computed_text_overrides
        .as_ref()
        .and_then(|m| m.get(&P::BackgroundImage))
        .map(Arc::as_ref)
        .or(style.paint.background_image.as_deref())
        .map_or(1, count_top_level_layers);
    if bg_layers > 1
        || style.computed_text_overrides.is_some()
        || style.paint.background_size.is_some()
        || style.layer_inherit_seeds.is_some()
    {
        normalize_layer_group(style, &BG_LAYER_PROPS, bg_layers, traces, record_trace)?;
    }

    let mask_layers = style
        .computed_text_overrides
        .as_ref()
        .and_then(|m| m.get(&P::MaskImage))
        .map_or(1, |s| count_top_level_layers(s));
    if mask_layers > 1
        || style.computed_text_overrides.is_some()
        || style.layer_inherit_seeds.is_some()
    {
        normalize_layer_group(style, &MASK_LAYER_PROPS, mask_layers, traces, record_trace)?;
    }
    Ok(())
}
