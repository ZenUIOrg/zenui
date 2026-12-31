//! CSS Fonts 4 OpenType 特性/变体轴合并与 `skrifa` GSUB 小型大写合成回退判定。
//!
//! 遵循 CSS Fonts 4 优先级：`font-variant-numeric` → `font-variant-caps` → 显式
//! `font-feature-settings`（后者覆写前者）；当字体缺少原生 `smcp`/`c2sc`/`pcap`/`c2pc`
//! GSUB 特性表时，触发确定性的 `0.8 × font-size` 大写合成小型大写回退。

use parley::FontData;
use parley::setting::{FontFeature, FontVariation, Tag};
use skrifa::FontRef;
use skrifa::raw::TableProvider;
use zenui_style::cascade::{
    FontFeatureSettingsId, FontVariantCapsVal, FontVariantNumericFlags, FontVariationSettingsId,
};

/// 合成小型大写模式（仅在字体原生 GSUB 缺失对应特性时启用）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum SyntheticCapsMode {
    /// 使用字体原生字形，不做合成缩放。
    #[default]
    None,
    /// 仅将小写字母转为大写并缩放到 `0.8 × font-size`（`small-caps` / `petite-caps`）。
    LowercaseOnly,
    /// 将全部字母转为大写并缩放到 `0.8 × font-size`（`all-small-caps` / `all-petite-caps`）。
    AllLetters,
}

/// `font-variant-caps` 的单源规划结果：同时决定发给 HarfRust 的特性标签与合成小型大写回退模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CapsPlan {
    /// 需开启的 OpenType 特性标签列表（最多 4 个，按优先级顺序）。
    tags: &'static [[u8; 4]],
    /// 字体原生表缺失对应特性时的合成小型大写回退策略。
    synthetic: SyntheticCapsMode,
}

const TAGS_UNIC: &[[u8; 4]] = &[*b"unic"];
const TAGS_TITL: &[[u8; 4]] = &[*b"titl"];
const TAGS_SMCP: &[[u8; 4]] = &[*b"smcp"];
const TAGS_ALL_SMCP: &[[u8; 4]] = &[*b"c2sc", *b"smcp"];
const TAGS_PCAP: &[[u8; 4]] = &[*b"pcap"];
const TAGS_PCAP_SMCP: &[[u8; 4]] = &[*b"pcap", *b"smcp"];
const TAGS_ALL_PCAP: &[[u8; 4]] = &[*b"c2pc", *b"pcap"];
const TAGS_ALL_PCAP_SMCP: &[[u8; 4]] = &[*b"c2pc", *b"pcap", *b"c2sc", *b"smcp"];

/// 统一判定 `font-variant-caps` 在当前字体与显式 `font-feature-settings` 下的特性与合成策略。
///
/// 遵循 CSS Fonts 4 规则：
/// - `petite-caps` 在字体支持 `pcap` 时直走原生 `pcap`；缺少 `pcap` 但具备 `smcp` 时原生回退到 `smcp`；
///   两者皆缺时触发 `0.8 × font-size` 合成回退；
/// - `all-petite-caps` 同理优先 `c2pc`+`pcap`，缺失时原生回退到 `c2sc`+`smcp`，否则合成全字母小型大写；
/// - 显式 `font-feature-settings` 关闭所需特性（值为 `0`）时尊重作者意图，不触发合成。
fn resolve_caps_plan(
    caps: FontVariantCapsVal,
    explicit: FontFeatureSettingsId,
    primary_font: Option<&FontData>,
) -> CapsPlan {
    let explicit_val = |tag: &[u8; 4]| -> Option<u32> {
        explicit
            .entries()
            .iter()
            .find(|f| &f.tag == tag)
            .map(|f| f.value)
    };
    let font_has = |tag: [u8; 4]| -> bool {
        primary_font.is_some_and(|font| font_supports_gsub_feature(font, tag))
    };

    match caps {
        FontVariantCapsVal::Normal => CapsPlan {
            tags: &[],
            synthetic: SyntheticCapsMode::None,
        },
        FontVariantCapsVal::Unicase => CapsPlan {
            tags: TAGS_UNIC,
            synthetic: SyntheticCapsMode::None,
        },
        FontVariantCapsVal::TitlingCaps => CapsPlan {
            tags: TAGS_TITL,
            synthetic: SyntheticCapsMode::None,
        },
        FontVariantCapsVal::SmallCaps => {
            if explicit_val(b"smcp") == Some(0) || font_has(*b"smcp") {
                CapsPlan {
                    tags: TAGS_SMCP,
                    synthetic: SyntheticCapsMode::None,
                }
            } else {
                // 启用合成小型大写时不再同时下发原生特性标签，避免回退字体或部分表造成双重缩放。
                CapsPlan {
                    tags: &[],
                    synthetic: SyntheticCapsMode::LowercaseOnly,
                }
            }
        }
        FontVariantCapsVal::AllSmallCaps => {
            if (explicit_val(b"smcp") == Some(0) && explicit_val(b"c2sc") == Some(0))
                || (font_has(*b"smcp") && font_has(*b"c2sc"))
            {
                CapsPlan {
                    tags: TAGS_ALL_SMCP,
                    synthetic: SyntheticCapsMode::None,
                }
            } else {
                CapsPlan {
                    tags: &[],
                    synthetic: SyntheticCapsMode::AllLetters,
                }
            }
        }
        FontVariantCapsVal::PetiteCaps => {
            if font_has(*b"pcap") || explicit_val(b"pcap") == Some(0) {
                CapsPlan {
                    tags: TAGS_PCAP,
                    synthetic: SyntheticCapsMode::None,
                }
            } else if font_has(*b"smcp") {
                CapsPlan {
                    tags: TAGS_PCAP_SMCP,
                    synthetic: SyntheticCapsMode::None,
                }
            } else {
                CapsPlan {
                    tags: &[],
                    synthetic: SyntheticCapsMode::LowercaseOnly,
                }
            }
        }
        FontVariantCapsVal::AllPetiteCaps => {
            if (font_has(*b"pcap") && font_has(*b"c2pc"))
                || (explicit_val(b"pcap") == Some(0) && explicit_val(b"c2pc") == Some(0))
            {
                CapsPlan {
                    tags: TAGS_ALL_PCAP,
                    synthetic: SyntheticCapsMode::None,
                }
            } else if font_has(*b"smcp") && font_has(*b"c2sc") {
                CapsPlan {
                    tags: TAGS_ALL_PCAP_SMCP,
                    synthetic: SyntheticCapsMode::None,
                }
            } else {
                CapsPlan {
                    tags: &[],
                    synthetic: SyntheticCapsMode::AllLetters,
                }
            }
        }
    }
}

/// 合并 `font-variant-numeric`、`font-variant-caps` 与 `font-feature-settings` 为有序
/// [`FontFeature`] 列表（按 CSS Fonts 4 层级覆写，并与 [`determine_synthetic_caps`] 共享同一回退判定）。
pub(crate) fn resolve_font_features(
    numeric: FontVariantNumericFlags,
    caps: FontVariantCapsVal,
    explicit: FontFeatureSettingsId,
    primary_font: Option<&FontData>,
) -> Vec<FontFeature> {
    if numeric == FontVariantNumericFlags::NORMAL
        && caps == FontVariantCapsVal::Normal
        && explicit == FontFeatureSettingsId::NORMAL
    {
        return Vec::new();
    }
    let mut merged: Vec<([u8; 4], u16)> = Vec::new();
    let upsert = |list: &mut Vec<([u8; 4], u16)>, tag: [u8; 4], val: u16| match list
        .binary_search_by_key(&tag, |&(t, _)| t)
    {
        Ok(idx) => list[idx].1 = val,
        Err(idx) => list.insert(idx, (tag, val)),
    };

    // 1. `font-variant-numeric`
    if numeric != FontVariantNumericFlags::NORMAL {
        if numeric.contains(FontVariantNumericFlags::ORDINAL) {
            upsert(&mut merged, *b"ordn", 1);
        }
        if numeric.contains(FontVariantNumericFlags::SLASHED_ZERO) {
            upsert(&mut merged, *b"zero", 1);
        }
        if numeric.contains(FontVariantNumericFlags::LINING_NUMS) {
            upsert(&mut merged, *b"lnum", 1);
        }
        if numeric.contains(FontVariantNumericFlags::OLDSTYLE_NUMS) {
            upsert(&mut merged, *b"onum", 1);
        }
        if numeric.contains(FontVariantNumericFlags::PROPORTIONAL_NUMS) {
            upsert(&mut merged, *b"pnum", 1);
        }
        if numeric.contains(FontVariantNumericFlags::TABULAR_NUMS) {
            upsert(&mut merged, *b"tnum", 1);
        }
        if numeric.contains(FontVariantNumericFlags::DIAGONAL_FRACTIONS) {
            upsert(&mut merged, *b"frac", 1);
        }
        if numeric.contains(FontVariantNumericFlags::STACKED_FRACTIONS) {
            upsert(&mut merged, *b"afrc", 1);
        }
    }

    // 2. `font-variant-caps`（含 `pcap -> smcp` / `c2pc -> c2sc` 单源原生回退）
    let caps_plan = resolve_caps_plan(caps, explicit, primary_font);
    for &tag in caps_plan.tags {
        upsert(&mut merged, tag, 1);
    }

    // 3. 显式 `font-feature-settings` 始终具有最高优先级，覆盖前述同名标签。
    for feat in explicit.entries() {
        let val = feat.value.min(u32::from(u16::MAX)) as u16;
        upsert(&mut merged, feat.tag, val);
    }

    merged
        .into_iter()
        .map(|(tag, value)| FontFeature::new(Tag::from_bytes(tag), value))
        .collect()
}

/// 将驻留的 `font-variation-settings` 转换为 Parley [`FontVariation`] 列表。
pub(crate) fn resolve_font_variations(explicit: FontVariationSettingsId) -> Vec<FontVariation> {
    if explicit == FontVariationSettingsId::NORMAL {
        return Vec::new();
    }
    explicit
        .entries()
        .iter()
        .map(|v| FontVariation::new(Tag::from_bytes(v.tag), v.value()))
        .collect()
}

/// 查询字体 GSUB 表是否声明了指定 4 字节 OpenType 特性标签。
pub(crate) fn font_supports_gsub_feature(font: &FontData, tag: [u8; 4]) -> bool {
    let Ok(font_ref) = FontRef::from_index(font.data.data(), font.index) else {
        return false;
    };
    let Ok(gsub) = font_ref.gsub() else {
        return false;
    };
    let Ok(feature_list) = gsub.feature_list() else {
        return false;
    };
    let wanted = skrifa::Tag::new(&tag);
    feature_list
        .feature_records()
        .iter()
        .any(|rec| rec.feature_tag() == wanted)
}

/// 判定在当前字体与显式特性设置下，是否应启用合成小型大写回退。
///
/// 若 `font-feature-settings` 显式关闭了对应特性（如 `"smcp" 0`），尊重作者意图不合成；
/// 若字体原生 GSUB 表支持所需特性，由 HarfRust 直接替换字形而不合成。
pub(crate) fn determine_synthetic_caps(
    caps: FontVariantCapsVal,
    explicit: FontFeatureSettingsId,
    primary_font: Option<&FontData>,
) -> SyntheticCapsMode {
    resolve_caps_plan(caps, explicit, primary_font).synthetic
}

/// 合成小型大写字号比例（CSS Fonts 4 推荐近似值）。
pub(crate) const SYNTHETIC_SMALL_CAPS_SCALE: f32 = 0.8;
