//! 前端下沉 `@keyframes` 的单一真值源门禁与预算校验（供 `LoweredStaged` 与 `LoweredDryRun` 共用）。

use std::sync::Arc;

use zenui_css_value_parse::at_rule::{
    MAX_KEYFRAME_DECLS_PER_RULE, MAX_KEYFRAME_OFFSETS_PER_STOP, MAX_KEYFRAME_STOPS,
    MAX_PARSED_RULES_PER_SHEET,
};
use zenui_css_value_parse::parser::{
    parse_single_lowered_declaration, parse_single_lowered_declaration_strict,
};

use super::super::{CapabilityProfile, LoweredKeyframeStop, SheetParseError};
use super::{
    LoweredConfig, PreparedDecl, StagedKeyframeStop, StagedKeyframesRule,
    prepare_decl_parts_checked_into,
};

/// 校验并可选暂存单条前端下沉 `@keyframes` 规则。
///
/// 严格执行名称非空、停点/偏移/声明预算上限，以及 `CapabilityProfile::Current` 下逐声明的
/// `CapabilityMatrix::check_property_and_value` 门禁；`decl_sink == None` 时为纯干跑（不写入或
/// 锁定全局驻留池），出错时原子回滚 `decl_sink`。
pub(super) fn validate_and_stage_lowered_keyframes(
    config: LoweredConfig,
    existing_keyframes_count: usize,
    name: &str,
    stops: &[LoweredKeyframeStop<'_>],
    mut decl_sink: Option<&mut Vec<PreparedDecl>>,
) -> Result<Option<StagedKeyframesRule>, SheetParseError> {
    if name.is_empty() {
        return Err(SheetParseError::Parse(
            "`@keyframes` name must be non-empty".to_owned(),
        ));
    }
    if existing_keyframes_count >= MAX_PARSED_RULES_PER_SHEET {
        return Err(SheetParseError::Parse(format!(
            "stylesheet exceeds maximum `@keyframes` count ({MAX_PARSED_RULES_PER_SHEET})"
        )));
    }
    if stops.len() > MAX_KEYFRAME_STOPS {
        return Err(SheetParseError::Parse(format!(
            "`@keyframes` exceeds maximum stop count ({MAX_KEYFRAME_STOPS})"
        )));
    }

    let is_full = config.matrix.profile() == CapabilityProfile::FullCascade;
    let saved_decls = decl_sink.as_deref().map_or(0, Vec::len);
    let mut dry_scratch = Vec::new();
    let mut staged_stops = if decl_sink.is_some() {
        Vec::with_capacity(stops.len())
    } else {
        Vec::new()
    };
    let mut total_decls = 0usize;

    let res: Result<(), SheetParseError> = (|| {
        for stop in stops {
            if stop.offsets_bp.is_empty() {
                return Err(SheetParseError::Parse(
                    "keyframe stop must contain at least one offset".to_owned(),
                ));
            }
            if stop.offsets_bp.len() > MAX_KEYFRAME_OFFSETS_PER_STOP {
                return Err(SheetParseError::Parse(format!(
                    "keyframe stop exceeds maximum offset count ({MAX_KEYFRAME_OFFSETS_PER_STOP})"
                )));
            }
            for &bp in stop.offsets_bp {
                if bp > 1_000_000 {
                    return Err(SheetParseError::Parse(format!(
                        "keyframe stop offset out of range 0..=1_000_000: {bp}"
                    )));
                }
            }
            let decl_start = decl_sink.as_deref().map_or(0, Vec::len);
            let mut stop_decls = 0usize;
            for (prop, val) in stop.decls {
                let parsed = if is_full {
                    match parse_single_lowered_declaration(prop, val, false)
                        .map_err(|e| SheetParseError::Parse(e.to_string()))?
                    {
                        Some(d) => d,
                        None => continue,
                    }
                } else {
                    parse_single_lowered_declaration_strict(prop, val, false)
                        .map_err(|e| SheetParseError::Parse(e.to_string()))?
                };
                if parsed.important {
                    if is_full {
                        continue;
                    }
                    return Err(SheetParseError::Parse(
                        "`!important` is not allowed in `@keyframes`".to_owned(),
                    ));
                }
                if !is_full {
                    config.matrix.check_keyframe_declaration(
                        &parsed.property,
                        &parsed.value,
                        &parsed.raw_value,
                    )?;
                }
                let out_vec: &mut Vec<PreparedDecl> = match decl_sink.as_deref_mut() {
                    Some(sink) => sink,
                    None => {
                        dry_scratch.clear();
                        &mut dry_scratch
                    }
                };
                let survived = prepare_decl_parts_checked_into(
                    config.ignore_unknown_standard_props,
                    config.check_global_capacity,
                    &parsed.property,
                    &parsed.value,
                    &parsed.raw_value,
                    false,
                    out_vec,
                )?;
                if survived {
                    stop_decls = stop_decls.saturating_add(1);
                    total_decls = total_decls.saturating_add(1);
                    if total_decls > MAX_KEYFRAME_DECLS_PER_RULE {
                        return Err(SheetParseError::Parse(format!(
                            "`@keyframes` exceeds maximum total declaration count ({MAX_KEYFRAME_DECLS_PER_RULE})"
                        )));
                    }
                }
            }
            if decl_sink.is_some() {
                staged_stops.push(StagedKeyframeStop {
                    offsets_bp: stop.offsets_bp.to_vec(),
                    decl_start,
                    decl_len: stop_decls,
                });
            }
        }
        Ok(())
    })();

    if let Err(err) = res {
        if let Some(sink) = decl_sink {
            sink.truncate(saved_decls);
        }
        return Err(err);
    }

    Ok(decl_sink.map(|_| StagedKeyframesRule {
        name: name.to_owned(),
        stops: staged_stops,
        conditions: Arc::from([]),
        layer: None,
    }))
}
