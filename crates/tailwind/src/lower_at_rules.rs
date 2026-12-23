//! Tailwind 下沉规则的 `@property` 提升收集与外层 at-rule 校验/层序保留辅助。
//!
//! 独立封装 `@root` `@property` 延迟收集与 `normalize_or_prune_at_rules`，使 `lower.rs`
//! 聚焦于自顶向下变体展开与 AST 扁平化，同时避免被 Tailwind 拒绝的候选提前污染样式表。

use std::borrow::Cow;

use zenui_css::at_rule::{
    parse_container_query_list, parse_keyframe_name, parse_keyframe_selector_offsets_bp,
    parse_media_query_list_full_cascade, parse_supports_condition,
};
use zenui_css::lexer::{CssToken, SpannedToken, tokenize, trim_css_ascii_ws};
use zenui_css::parser::{MAX_BLOCK_DEPTH, is_hard_resource_limit_error};
use zenui_css::selector::SelectorProfile;
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityStatus, LoweredKeyframeStop, LoweredSheetBuilder,
    LoweredSheetChecker, SheetParseError,
};

use crate::lower::{LowerError, MAX_LOWER_AST_DEPTH};
use crate::lower_conflicts::NormalizedConflictRule;
use crate::order::AstNode;
use crate::utility_capability::{
    check_extracted_at_rule_prelude, decode_single_property_ident,
    is_paired_legacy_vendor_companion,
};
use crate::utility_capability_slots::has_unbalanced_or_top_level_semi;

/// 待提交到 [`SheetBuilder`] 的提升 `@property` 或 `@keyframes` 记录。
pub(crate) type HoistedProperty = (String, Vec<(String, String)>);

/// 收集 `AstNode::AtRoot` 内的 `@property` 定义至暂存列表（测试辅助入口）。
#[cfg(test)]
pub(crate) fn collect_hoisted_at_root(
    node: &AstNode,
    out: &mut Vec<HoistedProperty>,
    depth: usize,
) -> Result<(), SheetParseError> {
    let mut ignored_kf = Vec::new();
    collect_hoisted_at_root_with_keyframes(node, out, &mut ignored_kf, depth, false)
}

/// 收集 `AstNode::AtRoot` 内的 `@property` 与 `@keyframes` 定义至暂存列表。
///
/// `strict == true`（`CURRENT`）时非法 `@keyframes` 立即报错；`false`（`FULL_CASCADE`）按容错规则忽略非法停点或单条 `!important` 声明。
pub(crate) fn collect_hoisted_at_root_with_keyframes(
    node: &AstNode,
    out_props: &mut Vec<HoistedProperty>,
    out_keyframes: &mut Vec<OwnedLoweredKeyframes>,
    depth: usize,
    strict: bool,
) -> Result<(), SheetParseError> {
    if depth > MAX_LOWER_AST_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "hoisted `@property`/`@keyframes` AST exceeds maximum nesting depth ({MAX_LOWER_AST_DEPTH})"
        )));
    }
    match node {
        AstNode::AtRule {
            name,
            params,
            nodes,
        } if name.eq_ignore_ascii_case("@property") => {
            let prop_name = trim_css_ascii_ws(params).to_owned();
            let mut descriptors: Vec<(String, String)> = Vec::new();
            for decl in nodes {
                if let AstNode::Declaration {
                    property,
                    value: Some(val),
                    important: false,
                } = decl
                {
                    descriptors.push((property.clone(), val.clone()));
                }
            }
            out_props.push((prop_name, descriptors));
        }
        AstNode::AtRule {
            name,
            params,
            nodes,
        } if name.eq_ignore_ascii_case("@keyframes") => {
            if let Some(kf) = lower_at_keyframes_ast_node(params, nodes, strict)
                .map_err(SheetParseError::Capability)?
            {
                out_keyframes.push(kf);
            }
        }
        AstNode::AtRoot { nodes } => {
            for child in nodes {
                collect_hoisted_at_root_with_keyframes(
                    child,
                    out_props,
                    out_keyframes,
                    depth + 1,
                    strict,
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// 以词法隔离方式直接把 Tailwind `@keyframes` AST 下沉为结构化 [`OwnedLoweredKeyframes`]，
/// 彻底消除原始 CSS 字符串拼接往返与注释/花括号走私风险。
fn lower_at_keyframes_ast_node(
    params: &str,
    nodes: &[AstNode],
    strict: bool,
) -> Result<Option<OwnedLoweredKeyframes>, CapabilityError> {
    let target = format!("@keyframes {}", trim_css_ascii_ws(params));
    let kf_name = match parse_keyframe_name(params) {
        Ok(name) => name,
        Err(_) if !strict => return Ok(None),
        Err(_) => {
            return Err(CapabilityError::new(
                target,
                CapabilityStatus::Unsupported {
                    reason: "`@keyframes` requires a single valid identifier or string name",
                    suggestion: "use a non-reserved identifier or quoted string for the `@keyframes` name",
                },
            ));
        }
    };
    let mut stops = Vec::with_capacity(nodes.len());
    for stop in nodes {
        let AstNode::Rule {
            selector,
            nodes: decls,
        } = stop
        else {
            if !strict {
                continue;
            }
            return Err(CapabilityError::new(
                target,
                CapabilityStatus::Unsupported {
                    reason: "`@keyframes` rule may only contain keyframe stop blocks",
                    suggestion: "write `from`/`to` or percentage stops containing declarations",
                },
            ));
        };
        let offsets_bp = match parse_keyframe_selector_offsets_bp(selector) {
            Ok(offsets) => offsets,
            Err(_) if !strict => continue,
            Err(_) => {
                return Err(CapabilityError::new(
                    target,
                    CapabilityStatus::Unsupported {
                        reason: "invalid `@keyframes` stop selector",
                        suggestion: "use `from`, `to`, or `0%..=100%` percentage stops",
                    },
                ));
            }
        };
        let mut stop_decls = Vec::with_capacity(decls.len());
        for decl in decls {
            let AstNode::Declaration {
                property,
                value: Some(val),
                important,
            } = decl
            else {
                if !strict {
                    continue;
                }
                return Err(CapabilityError::new(
                    target,
                    CapabilityStatus::Unsupported {
                        reason: "`@keyframes` stop may only contain property declarations",
                        suggestion: "place standard CSS declarations inside each keyframe stop",
                    },
                ));
            };
            if *important {
                if !strict {
                    continue;
                }
                return Err(CapabilityError::new(
                    target,
                    CapabilityStatus::Unsupported {
                        reason: "`!important` is not allowed inside `@keyframes` declarations",
                        suggestion: "omit `!important` inside `@keyframes`",
                    },
                ));
            }
            stop_decls.push((property.clone(), val.clone()));
        }
        stops.push(OwnedLoweredKeyframeStop {
            offsets_bp,
            decls: stop_decls,
        });
    }
    Ok(Some(OwnedLoweredKeyframes {
        name: kf_name,
        stops,
    }))
}

/// 在 `CURRENT` 下校验单条 `@keyframes` AST 节点（直连 `LoweredSheetChecker::check_lowered_keyframes` 单一真值源）。
pub(crate) fn check_at_keyframes_ast_node(
    _name: &str,
    params: &str,
    nodes: &[AstNode],
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let Some(kf) = lower_at_keyframes_ast_node(params, nodes, true)? else {
        return Err(CapabilityError::new(
            format!("@keyframes {}", trim_css_ascii_ws(params)),
            CapabilityStatus::Unsupported {
                reason: "invalid `@keyframes` rule",
                suggestion: "provide a valid `@keyframes` name and stop blocks",
            },
        ));
    };
    let stops: Vec<LoweredKeyframeStop<'_>> = kf
        .stops
        .iter()
        .map(|s| LoweredKeyframeStop {
            offsets_bp: &s.offsets_bp,
            decls: &s.decls,
        })
        .collect();
    let mut checker = LoweredSheetChecker::new(matrix);
    checker
        .check_lowered_keyframes(&kf.name, &stops)
        .map(|_| ())
        .map_err(|err| match err {
            SheetParseError::Capability(cap) => cap,
            _ => CapabilityError::new(
                format!("@keyframes {}", kf.name),
                CapabilityStatus::Unsupported {
                    reason: "`@keyframes` declaration failed strict CSS syntax or budget validation",
                    suggestion: "use valid single-property CSS declarations within `@keyframes` limits",
                },
            ),
        })
}

pub(crate) fn has_layer_at_rule(at_rules: &[(String, String)]) -> bool {
    at_rules
        .iter()
        .any(|(name, _)| name.trim_ascii().eq_ignore_ascii_case("@layer"))
}

/// 供编译期宏序列化为 `StaticLoweredRule` 的拥有型规则记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedLoweredRule {
    /// 确定性级联排序号。
    pub rule_order: u32,
    /// 下沉后的 CSS 选择器。
    pub selector: String,
    /// 外层 `@media`/`@container`/`@supports` 条件列表。
    pub at_rules: Vec<(String, String)>,
    /// 存活声明列表 `(property, value, important)`。
    pub decls: Vec<(String, String, bool)>,
    /// 可选源类名标签。
    pub label: Option<String>,
}

/// 供编译期宏序列化为 `StaticLoweredProperty` 的拥有型 `@property` 记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedLoweredProperty {
    /// 自定义属性名。
    pub name: String,
    /// 描述符列表。
    pub descriptors: Vec<(String, String)>,
}

/// 供编译期宏序列化为 `StaticLoweredKeyframeStop` 的拥有型关键帧停点记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedLoweredKeyframeStop {
    /// 万分之一百分点偏移列表（`0..=1_000_000`）。
    pub offsets_bp: Vec<u32>,
    /// 该停点上的声明列表 `(property, value)`。
    pub decls: Vec<(String, String)>,
}

/// 供编译期宏序列化为 `StaticLoweredKeyframes` 的拥有型 `@keyframes` 记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedLoweredKeyframes {
    /// 关键帧名称。
    pub name: String,
    /// 停点列表。
    pub stops: Vec<OwnedLoweredKeyframeStop>,
}

/// 供 `LowerSink::Build` 可选录制的规则、`@property` 与内置 `@keyframes` 列表。
#[derive(Default)]
pub(crate) struct RecordedLowered {
    pub(crate) rules: Vec<OwnedLoweredRule>,
    pub(crate) properties: Vec<OwnedLoweredProperty>,
    pub(crate) keyframes: Vec<OwnedLoweredKeyframes>,
}

/// 统一驱动下沉构建与干跑校验的单一真值源目标槽（消除影子预算器与真实 `SheetBuilder` 的双份漂移）。
pub(crate) enum LowerSink {
    Build {
        builder: Box<LoweredSheetBuilder>,
        conflict_rules: Vec<NormalizedConflictRule>,
        next_rule_order: u32,
        recorded: Option<Box<RecordedLowered>>,
        builtin_keyframes_mask: u16,
        explicit_keyframes_mask: u16,
    },
    Check {
        checker: LoweredSheetChecker,
        builtin_keyframes_mask: u16,
        explicit_keyframes_mask: u16,
    },
}

fn builtin_keyframe_bit_for_name(name: &str) -> u16 {
    match name {
        "spin" => BUILTIN_KF_SPIN,
        "ping" => BUILTIN_KF_PING,
        "pulse" => BUILTIN_KF_PULSE,
        "bounce" => BUILTIN_KF_BOUNCE,
        "enter" => BUILTIN_KF_ENTER,
        "exit" => BUILTIN_KF_EXIT,
        "accordion-down" => BUILTIN_KF_ACCORDION_DOWN,
        "accordion-up" => BUILTIN_KF_ACCORDION_UP,
        "caret-blink" => BUILTIN_KF_CARET_BLINK,
        "tw-shimmer" => BUILTIN_KF_SHIMMER,
        _ => 0,
    }
}

const BUILTIN_KF_SPIN: u16 = 1 << 0;
const BUILTIN_KF_PING: u16 = 1 << 1;
const BUILTIN_KF_PULSE: u16 = 1 << 2;
const BUILTIN_KF_BOUNCE: u16 = 1 << 3;
const BUILTIN_KF_ENTER: u16 = 1 << 4;
const BUILTIN_KF_EXIT: u16 = 1 << 5;
const BUILTIN_KF_ACCORDION_DOWN: u16 = 1 << 6;
const BUILTIN_KF_ACCORDION_UP: u16 = 1 << 7;
const BUILTIN_KF_CARET_BLINK: u16 = 1 << 8;
const BUILTIN_KF_SHIMMER: u16 = 1 << 9;

fn scan_builtin_animate_var_mask(decls: &[(String, String, bool)]) -> u16 {
    let mut mask = 0u16;
    for (prop, val, _) in decls {
        if !prop.eq_ignore_ascii_case("animation") && !prop.eq_ignore_ascii_case("animation-name") {
            continue;
        }
        let Ok(tokens) = tokenize(val) else {
            continue;
        };
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i].token {
                CssToken::Function(fname) if fname.eq_ignore_ascii_case("var") => {
                    let mut j = i + 1;
                    while j < tokens.len() && matches!(tokens[j].token, CssToken::Whitespace) {
                        j += 1;
                    }
                    if let Some(CssToken::Ident(name)) = tokens.get(j).map(|t| &t.token) {
                        match name.as_str() {
                            "--animate-spin" => mask |= BUILTIN_KF_SPIN,
                            "--animate-ping" => mask |= BUILTIN_KF_PING,
                            "--animate-pulse" => mask |= BUILTIN_KF_PULSE,
                            "--animate-bounce" => mask |= BUILTIN_KF_BOUNCE,
                            "--animate-accordion-down" => mask |= BUILTIN_KF_ACCORDION_DOWN,
                            "--animate-accordion-up" => mask |= BUILTIN_KF_ACCORDION_UP,
                            "--animate-caret-blink" => mask |= BUILTIN_KF_CARET_BLINK,
                            _ => {}
                        }
                    }
                }
                CssToken::Ident(ident) => match ident.as_str() {
                    "enter" => mask |= BUILTIN_KF_ENTER,
                    "exit" => mask |= BUILTIN_KF_EXIT,
                    "accordion-down" => mask |= BUILTIN_KF_ACCORDION_DOWN,
                    "accordion-up" => mask |= BUILTIN_KF_ACCORDION_UP,
                    "caret-blink" => mask |= BUILTIN_KF_CARET_BLINK,
                    "tw-shimmer" => mask |= BUILTIN_KF_SHIMMER,
                    _ => {}
                },
                _ => {}
            }
            i += 1;
        }
    }
    mask
}

fn builtin_tailwind_keyframe_def(bit: u16) -> Option<OwnedLoweredKeyframes> {
    let kf = match bit {
        BUILTIN_KF_SPIN => OwnedLoweredKeyframes {
            name: "spin".to_owned(),
            stops: vec![OwnedLoweredKeyframeStop {
                offsets_bp: vec![1_000_000],
                decls: vec![("transform".to_owned(), "rotate(360deg)".to_owned())],
            }],
        },
        BUILTIN_KF_PING => OwnedLoweredKeyframes {
            name: "ping".to_owned(),
            stops: vec![OwnedLoweredKeyframeStop {
                offsets_bp: vec![750_000, 1_000_000],
                decls: vec![
                    ("transform".to_owned(), "scale(2)".to_owned()),
                    ("opacity".to_owned(), "0".to_owned()),
                ],
            }],
        },
        BUILTIN_KF_PULSE => OwnedLoweredKeyframes {
            name: "pulse".to_owned(),
            stops: vec![OwnedLoweredKeyframeStop {
                offsets_bp: vec![500_000],
                decls: vec![("opacity".to_owned(), "0.5".to_owned())],
            }],
        },
        BUILTIN_KF_BOUNCE => OwnedLoweredKeyframes {
            name: "bounce".to_owned(),
            stops: vec![
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![0, 1_000_000],
                    decls: vec![
                        ("transform".to_owned(), "translateY(-25%)".to_owned()),
                        (
                            "animation-timing-function".to_owned(),
                            "cubic-bezier(0.8, 0, 1, 1)".to_owned(),
                        ),
                    ],
                },
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![500_000],
                    decls: vec![
                        ("transform".to_owned(), "none".to_owned()),
                        (
                            "animation-timing-function".to_owned(),
                            "cubic-bezier(0, 0, 0.2, 1)".to_owned(),
                        ),
                    ],
                },
            ],
        },
        BUILTIN_KF_ENTER => OwnedLoweredKeyframes {
            name: "enter".to_owned(),
            stops: vec![OwnedLoweredKeyframeStop {
                offsets_bp: vec![0],
                decls: vec![
                    ("opacity".to_owned(), "var(--tw-enter-opacity, 1)".to_owned()),
                    (
                        "transform".to_owned(),
                        "translate(var(--tw-enter-translate-x, 0px), var(--tw-enter-translate-y, 0px)) scale(var(--tw-enter-scale, 1)) rotate(var(--tw-enter-rotate, 0deg))"
                            .to_owned(),
                    ),
                ],
            }],
        },
        BUILTIN_KF_EXIT => OwnedLoweredKeyframes {
            name: "exit".to_owned(),
            stops: vec![OwnedLoweredKeyframeStop {
                offsets_bp: vec![1_000_000],
                decls: vec![
                    ("opacity".to_owned(), "var(--tw-exit-opacity, 1)".to_owned()),
                    (
                        "transform".to_owned(),
                        "translate(var(--tw-exit-translate-x, 0px), var(--tw-exit-translate-y, 0px)) scale(var(--tw-exit-scale, 1)) rotate(var(--tw-exit-rotate, 0deg))"
                            .to_owned(),
                    ),
                ],
            }],
        },
        BUILTIN_KF_ACCORDION_DOWN => OwnedLoweredKeyframes {
            name: "accordion-down".to_owned(),
            stops: vec![
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![0],
                    decls: vec![("height".to_owned(), "0px".to_owned())],
                },
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![1_000_000],
                    decls: vec![(
                        "height".to_owned(),
                        "var(--accordion-panel-height, auto)".to_owned(),
                    )],
                },
            ],
        },
        BUILTIN_KF_ACCORDION_UP => OwnedLoweredKeyframes {
            name: "accordion-up".to_owned(),
            stops: vec![
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![0],
                    decls: vec![(
                        "height".to_owned(),
                        "var(--accordion-panel-height, auto)".to_owned(),
                    )],
                },
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![1_000_000],
                    decls: vec![("height".to_owned(), "0px".to_owned())],
                },
            ],
        },
        BUILTIN_KF_CARET_BLINK => OwnedLoweredKeyframes {
            name: "caret-blink".to_owned(),
            stops: vec![
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![0, 700_000, 1_000_000],
                    decls: vec![("opacity".to_owned(), "1".to_owned())],
                },
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![200_000, 500_000],
                    decls: vec![("opacity".to_owned(), "0".to_owned())],
                },
            ],
        },
        BUILTIN_KF_SHIMMER => OwnedLoweredKeyframes {
            name: "tw-shimmer".to_owned(),
            stops: vec![
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![0],
                    decls: vec![("background-position".to_owned(), "100% 0".to_owned())],
                },
                OwnedLoweredKeyframeStop {
                    offsets_bp: vec![1_000_000],
                    decls: vec![("background-position".to_owned(), "0 0".to_owned())],
                },
            ],
        },
        _ => return None,
    };
    Some(kf)
}

impl LowerSink {
    pub(crate) fn build(matrix: CapabilityMatrix) -> Self {
        Self::Build {
            builder: Box::new(LoweredSheetBuilder::new(matrix)),
            conflict_rules: Vec::new(),
            next_rule_order: 0,
            recorded: None,
            builtin_keyframes_mask: 0,
            explicit_keyframes_mask: 0,
        }
    }

    pub(crate) fn build_recording(matrix: CapabilityMatrix) -> Self {
        Self::Build {
            builder: Box::new(LoweredSheetBuilder::new(matrix)),
            conflict_rules: Vec::new(),
            next_rule_order: 0,
            recorded: Some(Box::new(RecordedLowered::default())),
            builtin_keyframes_mask: 0,
            explicit_keyframes_mask: 0,
        }
    }

    pub(crate) fn check(matrix: CapabilityMatrix) -> Self {
        Self::Check {
            checker: LoweredSheetChecker::new(matrix),
            builtin_keyframes_mask: 0,
            explicit_keyframes_mask: 0,
        }
    }

    pub(crate) fn push_property(
        &mut self,
        name: &str,
        descriptors: &[(String, String)],
    ) -> Result<(), SheetParseError> {
        match self {
            Self::Build {
                builder, recorded, ..
            } => {
                builder.push_lowered_property(name, descriptors)?;
                if let Some(rec) = recorded {
                    rec.properties.push(OwnedLoweredProperty {
                        name: name.to_owned(),
                        descriptors: descriptors.to_vec(),
                    });
                }
            }
            Self::Check { checker, .. } => {
                checker.check_lowered_property(name, descriptors)?;
            }
        }
        Ok(())
    }

    pub(crate) fn push_keyframes(
        &mut self,
        kf: OwnedLoweredKeyframes,
    ) -> Result<(), SheetParseError> {
        let stops: Vec<LoweredKeyframeStop<'_>> = kf
            .stops
            .iter()
            .map(|s| LoweredKeyframeStop {
                offsets_bp: &s.offsets_bp,
                decls: &s.decls,
            })
            .collect();
        let bit = builtin_keyframe_bit_for_name(&kf.name);
        match self {
            Self::Build {
                builder,
                recorded,
                explicit_keyframes_mask,
                ..
            } => {
                builder.push_lowered_keyframes(&kf.name, &stops)?;
                *explicit_keyframes_mask |= bit;
                if let Some(rec) = recorded {
                    rec.keyframes.push(kf);
                }
            }
            Self::Check {
                checker,
                explicit_keyframes_mask,
                ..
            } => {
                checker.check_lowered_keyframes(&kf.name, &stops)?;
                *explicit_keyframes_mask |= bit;
            }
        }
        Ok(())
    }

    pub(crate) fn record_outer_layers(
        &mut self,
        at_rules: &[(String, String)],
    ) -> Result<(), SheetParseError> {
        if !has_layer_at_rule(at_rules) {
            return Ok(());
        }
        match self {
            Self::Build { builder, .. } => {
                let _ = builder.push_lowered_rule(0, "*", at_rules, &[], None)?;
            }
            Self::Check { checker, .. } => {
                checker.check_lowered_rule("*", at_rules, &[])?;
            }
        }
        Ok(())
    }

    pub(crate) fn record_pruned_outer_layers(
        &mut self,
        at_rules: Vec<(String, String)>,
    ) -> Result<(), SheetParseError> {
        if at_rules.len() > MAX_BLOCK_DEPTH {
            return Err(SheetParseError::Parse(format!(
                "CSS at-rule nesting exceeds maximum depth ({MAX_BLOCK_DEPTH})"
            )));
        }
        let prefix = match normalize_or_prune_at_rules(at_rules)? {
            NormalizedAtRules::Live(v) | NormalizedAtRules::Pruned(v) => v,
        };
        self.record_outer_layers(&prefix)
    }

    pub(crate) fn push_rule(
        &mut self,
        emission_idx: usize,
        raw: &str,
        injected_content: bool,
        rule: FlattenedCssRule,
    ) -> Result<(), SheetParseError> {
        match self {
            Self::Build {
                builder,
                conflict_rules,
                next_rule_order,
                recorded,
                builtin_keyframes_mask,
                ..
            } => {
                let order = *next_rule_order;
                let surviving = builder.push_lowered_rule(
                    order,
                    &rule.selector,
                    &rule.at_rules,
                    &rule.decls,
                    Some(raw),
                )?;
                if surviving.is_empty() {
                    return Ok(());
                }
                *next_rule_order = next_rule_order.saturating_add(1);
                let surviving_decls: Vec<(String, String, bool)> = surviving
                    .into_iter()
                    .filter_map(|idx| rule.decls.get(idx).cloned())
                    .collect();
                *builtin_keyframes_mask |= scan_builtin_animate_var_mask(&surviving_decls);
                if let Some(rec) = recorded {
                    rec.rules.push(OwnedLoweredRule {
                        rule_order: order,
                        selector: rule.selector.clone(),
                        at_rules: rule.at_rules.clone(),
                        decls: surviving_decls.clone(),
                        label: Some(raw.to_owned()),
                    });
                }
                let mut sorted_at = rule.at_rules;
                sorted_at.sort();
                conflict_rules.push(NormalizedConflictRule {
                    class_raw: raw.to_owned(),
                    emission_order: emission_idx,
                    selector_pattern: rule.selector_pattern,
                    sorted_at_rules: sorted_at,
                    decls: surviving_decls,
                    skip_synthetic_tw_content: injected_content,
                });
                Ok(())
            }
            Self::Check {
                checker,
                builtin_keyframes_mask,
                ..
            } => {
                let surviving = checker.check_lowered_rule_surviving(
                    &rule.selector,
                    &rule.at_rules,
                    &rule.decls,
                )?;
                if !surviving.is_empty() {
                    let surviving_decls: Vec<(String, String, bool)> = surviving
                        .into_iter()
                        .filter_map(|idx| rule.decls.get(idx).cloned())
                        .collect();
                    *builtin_keyframes_mask |= scan_builtin_animate_var_mask(&surviving_decls);
                }
                Ok(())
            }
        }
    }

    pub(crate) fn has_pending_builtin_keyframes(&self) -> bool {
        let mask = match self {
            Self::Build {
                builtin_keyframes_mask,
                explicit_keyframes_mask,
                ..
            }
            | Self::Check {
                builtin_keyframes_mask,
                explicit_keyframes_mask,
                ..
            } => *builtin_keyframes_mask & !*explicit_keyframes_mask,
        };
        mask != 0
    }

    pub(crate) fn emit_builtin_keyframes(&mut self) -> Result<(), SheetParseError> {
        let mask = match self {
            Self::Build {
                builtin_keyframes_mask,
                explicit_keyframes_mask,
                ..
            }
            | Self::Check {
                builtin_keyframes_mask,
                explicit_keyframes_mask,
                ..
            } => *builtin_keyframes_mask & !*explicit_keyframes_mask,
        };
        if mask == 0 {
            return Ok(());
        }
        for bit in [
            BUILTIN_KF_SPIN,
            BUILTIN_KF_PING,
            BUILTIN_KF_PULSE,
            BUILTIN_KF_BOUNCE,
            BUILTIN_KF_ENTER,
            BUILTIN_KF_EXIT,
            BUILTIN_KF_ACCORDION_DOWN,
            BUILTIN_KF_ACCORDION_UP,
            BUILTIN_KF_CARET_BLINK,
            BUILTIN_KF_SHIMMER,
        ] {
            if (mask & bit) == 0 {
                continue;
            }
            if let Some(kf) = builtin_tailwind_keyframe_def(bit) {
                let stops: Vec<LoweredKeyframeStop<'_>> = kf
                    .stops
                    .iter()
                    .map(|s| LoweredKeyframeStop {
                        offsets_bp: &s.offsets_bp,
                        decls: &s.decls,
                    })
                    .collect();
                match self {
                    Self::Build {
                        builder, recorded, ..
                    } => {
                        builder.push_lowered_keyframes(&kf.name, &stops)?;
                        if let Some(rec) = recorded {
                            rec.keyframes.push(kf);
                        }
                    }
                    Self::Check { checker, .. } => {
                        checker.check_lowered_keyframes(&kf.name, &stops)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn is_valid_single_layer_name(tokens: &[SpannedToken]) -> bool {
    let start = tokens
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|t| !matches!(t.token, CssToken::Whitespace))
        .map_or(start, |i| i + 1);
    let trimmed = &tokens[start..end];
    if trimmed.is_empty() {
        return false;
    }
    let mut expect_ident = true;
    for tok in trimmed {
        match &tok.token {
            CssToken::Ident(_) if expect_ident => expect_ident = false,
            CssToken::Delim('.') if !expect_ident => expect_ident = true,
            _ => return false,
        }
    }
    !expect_ident
}

fn prelude_tokens_safe_and_balanced(tokens: &[SpannedToken]) -> bool {
    let mut stack: Vec<u8> = Vec::new();
    for tok in tokens {
        if stack.is_empty()
            && matches!(
                tok.token,
                CssToken::Semicolon | CssToken::LeftBrace | CssToken::RightBrace
            )
        {
            return false;
        }
        match &tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(b')'),
            CssToken::LeftBracket => stack.push(b']'),
            CssToken::LeftBrace => stack.push(b'}'),
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                let expected = match &tok.token {
                    CssToken::RightParen => b')',
                    CssToken::RightBracket => b']',
                    CssToken::RightBrace => b'}',
                    _ => unreachable!(),
                };
                if stack.pop() != Some(expected) {
                    return false;
                }
            }
            _ => {}
        }
    }
    stack.is_empty()
}

/// 校验并规范化下沉规则的 at-rule 包装栈：
/// 匹配浏览器容错语义，将非法/未知 at-rule（如 `not-[@media_only_screen]:`、`[@unknown_foo]:`）
/// 裁剪为死分支并返回其外层已合法前缀以保留 `@layer` 声明顺序，省略空 `@media` 无条件包装，
/// 并直接复用 `zenui-css` 的 `FullCascade` 解析器处理 `@media` 容错逗号列表、`<general-enclosed>`
/// 与 `@container` 逗号查询列表。
pub(crate) enum NormalizedAtRules {
    Live(Vec<(String, String)>),
    Pruned(Vec<(String, String)>),
}

fn parse_at_rule_header(raw_name: &str, raw_params: &str) -> Option<(String, String)> {
    if let Ok(tokens) = tokenize(raw_name) {
        let mut non_ws = tokens
            .iter()
            .filter(|t| !matches!(t.token, CssToken::Whitespace));
        if let Some(SpannedToken {
            token: CssToken::AtKeyword(kw),
            ..
        }) = non_ws.next()
            && non_ws.next().is_none()
        {
            let lower = kw.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "media" | "supports" | "container" | "starting-style" | "layer"
            ) {
                return Some((lower, trim_css_ascii_ws(raw_params).to_owned()));
            }
        }
    }
    let full: Cow<'_, str> = if raw_params.is_empty() {
        Cow::Borrowed(raw_name)
    } else {
        Cow::Owned(format!("{raw_name} {raw_params}"))
    };
    let tokens = tokenize(&full).ok()?;
    let first = tokens
        .iter()
        .find(|t| !matches!(t.token, CssToken::Whitespace))?;
    let CssToken::AtKeyword(kw) = &first.token else {
        return None;
    };
    let params = trim_css_ascii_ws(&full[first.span.offset + first.span.len..]).to_owned();
    Some((kw.to_ascii_lowercase(), params))
}

pub(crate) fn normalize_or_prune_at_rules(
    at_rules: Vec<(String, String)>,
) -> Result<NormalizedAtRules, SheetParseError> {
    let mut out = Vec::with_capacity(at_rules.len());
    for (raw_name, raw_params) in at_rules {
        let Some((lower, trimmed_owned)) = parse_at_rule_header(&raw_name, &raw_params) else {
            return Ok(NormalizedAtRules::Pruned(out));
        };
        let trimmed = trimmed_owned.as_str();
        // `@media` 直接委托 `zenui-css` 的 `FullCascade` 容错前奏解析器（先于严格词法切分），
        // 确保含 `<bad-url>`/`<bad-string>` 的混合列表仅降级坏分支为 `not all`，
        // 同时拒绝未闭合分隔符、未闭合词法单元以及顶层 `;`/`{`/`}`，硬资源上限错误向上传播。
        if lower == "media" {
            match parse_media_query_list_full_cascade(trimmed) {
                Ok(Some(list)) => {
                    if !list.queries.is_empty() {
                        out.push(("@media".to_owned(), trimmed_owned));
                    }
                    continue;
                }
                Err(err) if is_hard_resource_limit_error(&err) => {
                    return Err(SheetParseError::Parse(err.to_string()));
                }
                Ok(None) | Err(_) => return Ok(NormalizedAtRules::Pruned(out)),
            }
        }
        let param_tokens = match tokenize(trimmed) {
            Ok(toks) => toks,
            Err(err) if is_hard_resource_limit_error(&err) => {
                return Err(SheetParseError::Parse(err.to_string()));
            }
            Err(_) => return Ok(NormalizedAtRules::Pruned(out)),
        };
        let has_non_ws_params = param_tokens
            .iter()
            .any(|t| !matches!(t.token, CssToken::Whitespace));
        match lower.as_str() {
            "supports" => {
                if !has_non_ws_params || !prelude_tokens_safe_and_balanced(&param_tokens) {
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                if let Err(err) = parse_supports_condition(trimmed, SelectorProfile::FullCascade) {
                    if is_hard_resource_limit_error(&err) {
                        return Err(SheetParseError::Parse(err.to_string()));
                    }
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                out.push(("@supports".to_owned(), trimmed_owned));
            }
            "container" => {
                if !has_non_ws_params || !prelude_tokens_safe_and_balanced(&param_tokens) {
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                if let Err(err) = parse_container_query_list(trimmed, SelectorProfile::FullCascade)
                {
                    if is_hard_resource_limit_error(&err) {
                        return Err(SheetParseError::Parse(err.to_string()));
                    }
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                out.push(("@container".to_owned(), trimmed_owned));
            }
            "starting-style" => {
                if has_non_ws_params {
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                out.push(("@starting-style".to_owned(), String::new()));
            }
            "layer" => {
                if !prelude_tokens_safe_and_balanced(&param_tokens)
                    || (has_non_ws_params && !is_valid_single_layer_name(&param_tokens))
                {
                    return Ok(NormalizedAtRules::Pruned(out));
                }
                out.push(("@layer".to_owned(), trimmed_owned));
            }
            _ => return Ok(NormalizedAtRules::Pruned(out)),
        }
    }
    Ok(NormalizedAtRules::Live(out))
}

/// 扁平化前的下沉 AST 节点（迭代析构，避免深嵌套触发栈溢出）。
#[derive(Clone, Debug)]
pub(crate) enum LowerNode {
    Decl {
        property: String,
        value: String,
        important: bool,
    },
    Rule {
        selector: String,
        children: Vec<LowerNode>,
    },
    AtRule {
        name: String,
        params: String,
        children: Vec<LowerNode>,
    },
}

impl Drop for LowerNode {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Rule { children, .. } | Self::AtRule { children, .. } => {
                stack.append(children);
            }
            Self::Decl { .. } => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Rule { children, .. } | Self::AtRule { children, .. } => {
                    stack.append(children);
                }
                Self::Decl { .. } => {}
            }
        }
    }
}

pub(crate) fn ast_contains_at_supports(nodes: &[AstNode]) -> bool {
    nodes.iter().any(|n| match n {
        AstNode::AtRule { name, nodes, .. } => {
            name.eq_ignore_ascii_case("@supports") || ast_contains_at_supports(nodes)
        }
        AstNode::Rule { nodes, .. } | AstNode::AtRoot { nodes } => ast_contains_at_supports(nodes),
        AstNode::Declaration { .. } => false,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn convert_ast_nodes(
    nodes: &[AstNode],
    strip_injected_content: &mut bool,
    pending_props: &mut Vec<HoistedProperty>,
    pending_keyframes: &mut Vec<OwnedLoweredKeyframes>,
    prune_inactive_supports: Option<CapabilityMatrix>,
    depth: usize,
    allow_bare_property: bool,
    strict_keyframes: bool,
) -> Result<Vec<LowerNode>, SheetParseError> {
    if depth > MAX_LOWER_AST_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "lowered AST exceeds maximum nesting depth ({MAX_LOWER_AST_DEPTH})"
        )));
    }
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(val),
                important,
            } => {
                if property == "--tw-sort" {
                    continue;
                }
                if *strip_injected_content
                    && !*important
                    && property == "content"
                    && val == "var(--tw-content)"
                {
                    *strip_injected_content = false;
                    continue;
                }
                if strict_keyframes
                    && decode_single_property_ident(property).is_ok_and(|decoded| {
                        is_paired_legacy_vendor_companion(&decoded, val, *important, nodes)
                    })
                {
                    continue;
                }
                out.push(LowerNode::Decl {
                    property: property.clone(),
                    value: val.clone(),
                    important: *important,
                });
            }
            AstNode::Declaration { value: None, .. } => {}
            AstNode::AtRoot { nodes: root_nodes } => {
                for rn in root_nodes {
                    collect_hoisted_at_root_with_keyframes(
                        rn,
                        pending_props,
                        pending_keyframes,
                        depth + 1,
                        strict_keyframes,
                    )?;
                }
            }
            AstNode::Rule {
                selector,
                nodes: nested_nodes,
            } => {
                let children = convert_ast_nodes(
                    nested_nodes,
                    strip_injected_content,
                    pending_props,
                    pending_keyframes,
                    prune_inactive_supports,
                    depth + 1,
                    false,
                    strict_keyframes,
                )?;
                out.push(LowerNode::Rule {
                    selector: selector.clone(),
                    children,
                });
            }
            AstNode::AtRule {
                name,
                params,
                nodes: nested_nodes,
            } => {
                if name.eq_ignore_ascii_case("@property") || name.eq_ignore_ascii_case("@keyframes")
                {
                    if allow_bare_property {
                        collect_hoisted_at_root_with_keyframes(
                            node,
                            pending_props,
                            pending_keyframes,
                            depth,
                            strict_keyframes,
                        )?;
                    }
                    continue;
                }
                if let Some(matrix) = prune_inactive_supports
                    && name.eq_ignore_ascii_case("@supports")
                    && !matrix
                        .evaluate_supports_css(trim_css_ascii_ws(params))
                        .unwrap_or(false)
                {
                    continue;
                }
                let children = convert_ast_nodes(
                    nested_nodes,
                    strip_injected_content,
                    pending_props,
                    pending_keyframes,
                    prune_inactive_supports,
                    depth + 1,
                    false,
                    strict_keyframes,
                )?;
                out.push(LowerNode::AtRule {
                    name: name.clone(),
                    params: params.clone(),
                    children,
                });
            }
        }
    }
    Ok(out)
}

/// 构造 `CURRENT` 下沉遇到非法或死选择器分支时的闭默认能力错误。
pub(crate) fn dead_selector_capability_error(target: &str) -> CapabilityError {
    CapabilityError::new(
        target,
        CapabilityStatus::Unsupported {
            reason: "lowered variant or nested rule selector is invalid under `CapabilityMatrix::CURRENT`",
            suggestion: "avoid incompatible variant chains or nested `:has()`/`:not()` combinator injections",
        },
    )
}

/// 校验单个 `@property` `AstNode::AtRule` 节点的名称、描述符与边界，再经 Tier-1 样式表门禁完成完整校验。
pub(crate) fn check_at_property_ast_node(
    name: &str,
    params: &str,
    nodes: &[AstNode],
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let target = format!("{name} {params}");
    let params_trimmed = trim_css_ascii_ws(params);
    let decoded_name = decode_single_property_ident(params_trimmed)?;
    let params_boundary_ok = tokenize(&format!("{params_trimmed}  {{")).is_ok_and(|toks| {
        matches!(
            toks.iter().map(|t| &t.token).collect::<Vec<_>>().as_slice(),
            [
                CssToken::Ident(id),
                CssToken::Whitespace,
                CssToken::LeftBrace
            ] if id == &decoded_name
        )
    });
    if !decoded_name.starts_with("--") || !params_boundary_ok {
        return Err(CapabilityError::new(
            target,
            CapabilityStatus::Unsupported {
                reason: "`@property` name must be a single valid custom property identifier starting with `--`",
                suggestion: "use a custom property name such as `--my-token`",
            },
        ));
    }
    let mut body = String::new();
    for child in nodes {
        match child {
            AstNode::Declaration {
                property,
                value: Some(val),
                important,
            } => {
                if *important {
                    return Err(CapabilityError::new(
                        target,
                        CapabilityStatus::Unsupported {
                            reason: "`@property` descriptors must not use `!important`",
                            suggestion: "remove `!important` from `@property` descriptors",
                        },
                    ));
                }
                let prop_trimmed = trim_css_ascii_ws(property);
                let decoded_prop = decode_single_property_ident(prop_trimmed)?;
                let prop_boundary_ok = tokenize(&format!("{prop_trimmed}:")).is_ok_and(|toks| {
                    matches!(
                        toks.iter().map(|t| &t.token).collect::<Vec<_>>().as_slice(),
                        [CssToken::Ident(id), CssToken::Colon] if id == &decoded_prop
                    )
                });
                let val_tokens = tokenize(val).map_err(|_| {
                    CapabilityError::new(
                        target.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "malformed `@property` descriptor value",
                            suggestion: "provide a valid CSS value for each `@property` descriptor",
                        },
                    )
                })?;
                let val_boundary_ok = tokenize(&format!("{val};")).is_ok_and(|toks| {
                    toks.len() == val_tokens.len() + 1
                        && matches!(toks.last().map(|t| &t.token), Some(CssToken::Semicolon))
                });
                if !prop_boundary_ok
                    || !val_boundary_ok
                    || has_unbalanced_or_top_level_semi(&val_tokens)
                {
                    return Err(CapabilityError::new(
                        target,
                        CapabilityStatus::Unsupported {
                            reason: "`@property` descriptor must be a single balanced declaration without top-level `;` or unclosed tokens",
                            suggestion: "declare each `@property` descriptor as a clean single declaration",
                        },
                    ));
                }
                body.push_str(prop_trimmed);
                body.push_str(": ");
                body.push_str(val);
                body.push_str("; ");
            }
            _ => {
                return Err(CapabilityError::new(
                    target,
                    CapabilityStatus::Unsupported {
                        reason: "`@property` rule may only contain descriptor declarations",
                        suggestion: "declare `syntax`, `inherits`, and optional `initial-value` inside `@property`",
                    },
                ));
            }
        }
    }
    let css = format!("@property {params_trimmed}  {{ {body}}}");
    matrix.check_stylesheet_css(&css)
}

/// 在 `CURRENT` 下严格校验 `AstNode::AtRoot` 子节点：允许提升 `@property` / `@keyframes` 规则与非空嵌套 `AtRoot`，
/// 拒绝其余会在下沉阶段被丢弃的规则/声明/条件块。
pub(crate) fn check_at_root_nodes_capability(
    nodes: &[AstNode],
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    if nodes.is_empty() {
        return Err(CapabilityError::new(
            "@root",
            CapabilityStatus::Unsupported {
                reason: "`AstNode::AtRoot` must contain at least one `@property` or `@keyframes` rule under `CapabilityMatrix::CURRENT`",
                suggestion: "remove empty `AstNode::AtRoot` containers or emit `@property`/`@keyframes` rules inside them",
            },
        ));
    }
    for child in nodes {
        match child {
            AstNode::AtRule {
                name,
                params,
                nodes,
            } if name.eq_ignore_ascii_case("@property") => {
                check_at_property_ast_node(name, params, nodes, matrix)?;
            }
            AstNode::AtRule {
                name,
                params,
                nodes,
            } if name.eq_ignore_ascii_case("@keyframes") => {
                check_at_keyframes_ast_node(name, params, nodes, matrix)?;
            }
            AstNode::AtRoot { nodes: inner } => {
                check_at_root_nodes_capability(inner, matrix)?;
            }
            _ => {
                return Err(CapabilityError::new(
                    "@root",
                    CapabilityStatus::Unsupported {
                        reason: "`AstNode::AtRoot` only supports hoisted `@property` or `@keyframes` rules under `CapabilityMatrix::CURRENT`",
                        suggestion: "place style rules, declarations, and conditional at-rules outside `AstNode::AtRoot`",
                    },
                ));
            }
        }
    }
    Ok(())
}

/// 在 `CURRENT` 下严格校验下沉规则的全部外层 at-rule，拒绝静默裁剪、空 `@media` 省略、非法前奏与超深嵌套。
pub(crate) fn validate_lowered_at_rules_for_current(
    at_rules: &[(String, String)],
    current: CapabilityMatrix,
) -> Result<Vec<(String, String)>, LowerError> {
    if at_rules.len() > zenui_css::parser::MAX_BLOCK_DEPTH {
        return Err(SheetParseError::Parse(format!(
            "CSS at-rule nesting exceeds maximum depth ({})",
            zenui_css::parser::MAX_BLOCK_DEPTH
        ))
        .into());
    }
    for (raw_name, raw_params) in at_rules {
        let Some((lower, trimmed)) = parse_at_rule_header(raw_name, raw_params) else {
            return Err(CapabilityError::new(
                raw_name.clone(),
                CapabilityStatus::Unsupported {
                    reason: "malformed CSS at-rule emitted by Tailwind candidate",
                    suggestion: "use supported `@media`, `@container`, or `@supports` variants",
                },
            )
            .into());
        };
        let param_tokens = tokenize(&trimmed).map_err(|_| {
            CapabilityError::new(
                raw_name.clone(),
                CapabilityStatus::Unsupported {
                    reason: "malformed CSS at-rule prelude emitted by Tailwind candidate",
                    suggestion: "use supported `@media`, `@container`, or `@supports` variants",
                },
            )
        })?;
        if !prelude_tokens_safe_and_balanced(&param_tokens) {
            return Err(CapabilityError::new(
                raw_name.clone(),
                CapabilityStatus::Unsupported {
                    reason: "at-rule prelude contains forbidden tokens or unbalanced delimiters",
                    suggestion: "use supported `@media`, `@container`, or `@supports` variants",
                },
            )
            .into());
        }
        check_extracted_at_rule_prelude(
            &lower,
            &trimmed,
            raw_name,
            "unsupported CSS at-rule emitted by Tailwind candidate",
            "use supported `@media`, `@container`, or `@supports` variants",
            current,
        )?;
    }
    match normalize_or_prune_at_rules(at_rules.to_vec())? {
        NormalizedAtRules::Live(live) if live.len() == at_rules.len() => Ok(live),
        NormalizedAtRules::Live(_) | NormalizedAtRules::Pruned(_) => Err(CapabilityError::new(
            "@rule",
            CapabilityStatus::Unsupported {
                reason: "malformed or pruned CSS at-rule is not allowed under `CapabilityMatrix::CURRENT`",
                suggestion: "use supported `@media`, `@container`, or `@supports` variants",
            },
        )
        .into()),
    }
}

/// 将下沉阶段错误统一映射为面向 `check_capability` / `compile_checked` 的 [`CapabilityError`]。
pub(crate) fn map_lower_err_to_capability(raw: &str, err: LowerError) -> CapabilityError {
    match err {
        LowerError::Capability(cap) => cap,
        LowerError::Parse(_) => CapabilityError::new(
            raw,
            CapabilityStatus::Unsupported {
                reason: "lowered candidate exceeds selector, at-rule nesting, or branch resource budget",
                suggestion: "simplify chained or recursive variants",
            },
        ),
    }
}

/// 构造自定义工具 AST 超过深度/节点预算时的闭默认 [`CapabilityError`]。
pub(crate) fn over_budget_ast_capability_error(raw: &str) -> CapabilityError {
    CapabilityError::new(
        raw,
        CapabilityStatus::Unsupported {
            reason: "custom utility exceeds AST depth or node resource budget",
            suggestion: "simplify the custom utility AST within ZenUI's depth and node limits",
        },
    )
}

#[derive(Clone, Debug)]
pub(crate) struct FlattenedCssRule {
    pub(crate) selector: String,
    pub(crate) selector_pattern: String,
    pub(crate) at_rules: Vec<(String, String)>,
    pub(crate) decls: Vec<(String, String, bool)>,
}

pub(crate) enum LoweredEmissionItem {
    Rule(FlattenedCssRule),
    EmptyBranch {
        selector: String,
        at_rules: Vec<(String, String)>,
    },
    PrunedLayers(Vec<(String, String)>),
    DeadSelector {
        selector: String,
    },
}

pub(crate) enum CandidateLoweringOutcome {
    Rejected,
    Emitted(Vec<LoweredEmissionItem>),
}

/// 在 `CURRENT` 下校验单候选下沉产出的全部规则、空分支与死选择器标记（单一真值源）。
pub(crate) fn validate_lowered_items_for_current(
    raw_candidate: &str,
    outcome: &CandidateLoweringOutcome,
    current: CapabilityMatrix,
) -> Result<(), LowerError> {
    let CandidateLoweringOutcome::Emitted(items) = outcome else {
        return Err(dead_selector_capability_error(raw_candidate).into());
    };
    for item in items {
        match item {
            LoweredEmissionItem::DeadSelector { selector } => {
                let target = if selector.is_empty() {
                    raw_candidate
                } else {
                    selector.as_str()
                };
                return Err(dead_selector_capability_error(target).into());
            }
            LoweredEmissionItem::PrunedLayers(at_rules) => {
                if has_layer_at_rule(at_rules) {
                    return Err(CapabilityError::new(
                        "@layer",
                        CapabilityStatus::Unsupported {
                            reason: "`@layer` cascade layers require the full cascade profile",
                            suggestion: "use `CapabilityMatrix::FULL_CASCADE` or omit `@layer` under `CapabilityMatrix::CURRENT`",
                        },
                    )
                    .into());
                }
            }
            LoweredEmissionItem::Rule(FlattenedCssRule {
                selector, at_rules, ..
            }) => {
                current.check_lowered_selector_css(selector)?;
                let _ = validate_lowered_at_rules_for_current(at_rules, current)?;
            }
            LoweredEmissionItem::EmptyBranch { selector, at_rules } => {
                current.check_lowered_selector_css(selector)?;
                let _ = validate_lowered_at_rules_for_current(at_rules, current)?;
            }
        }
    }
    Ok(())
}
