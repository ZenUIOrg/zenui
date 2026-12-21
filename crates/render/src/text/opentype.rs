//! CSS Fonts 4 OpenType 特性/变体轴合并与 `skrifa` GSUB 小型大写合成回退判定。
//!
//! 遵循 CSS Fonts 4 优先级：`font-variant-numeric` → `font-variant-caps` → 显式
//! `font-feature-settings`（后者覆写前者）；当字体缺少原生 `smcp`/`c2sc`/`pcap`/`c2pc`
//! GSUB 特性表时，触发确定性的 `0.8 × font-size` 大写合成小型大写回退。

use std::collections::BTreeMap;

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

/// 合并 `font-variant-numeric`、`font-variant-caps` 与 `font-feature-settings` 为有序
/// [`FontFeature`] 列表（按 CSS Fonts 4 层级覆写）。
pub(crate) fn resolve_font_features(
    numeric: FontVariantNumericFlags,
    caps: FontVariantCapsVal,
    explicit: FontFeatureSettingsId,
) -> Vec<FontFeature> {
    if numeric == FontVariantNumericFlags::NORMAL
        && caps == FontVariantCapsVal::Normal
        && explicit == FontFeatureSettingsId::NORMAL
    {
        return Vec::new();
    }
    let mut merged: BTreeMap<[u8; 4], u16> = BTreeMap::new();

    // 1. `font-variant-numeric`
    if numeric != FontVariantNumericFlags::NORMAL {
        if numeric.contains(FontVariantNumericFlags::ORDINAL) {
            merged.insert(*b"ordn", 1);
        }
        if numeric.contains(FontVariantNumericFlags::SLASHED_ZERO) {
            merged.insert(*b"zero", 1);
        }
        if numeric.contains(FontVariantNumericFlags::LINING_NUMS) {
            merged.insert(*b"lnum", 1);
        }
        if numeric.contains(FontVariantNumericFlags::OLDSTYLE_NUMS) {
            merged.insert(*b"onum", 1);
        }
        if numeric.contains(FontVariantNumericFlags::PROPORTIONAL_NUMS) {
            merged.insert(*b"pnum", 1);
        }
        if numeric.contains(FontVariantNumericFlags::TABULAR_NUMS) {
            merged.insert(*b"tnum", 1);
        }
        if numeric.contains(FontVariantNumericFlags::DIAGONAL_FRACTIONS) {
            merged.insert(*b"frac", 1);
        }
        if numeric.contains(FontVariantNumericFlags::STACKED_FRACTIONS) {
            merged.insert(*b"afrc", 1);
        }
    }

    // 2. `font-variant-caps`
    match caps {
        FontVariantCapsVal::Normal => {}
        FontVariantCapsVal::SmallCaps => {
            merged.insert(*b"smcp", 1);
        }
        FontVariantCapsVal::AllSmallCaps => {
            merged.insert(*b"c2sc", 1);
            merged.insert(*b"smcp", 1);
        }
        FontVariantCapsVal::PetiteCaps => {
            merged.insert(*b"pcap", 1);
        }
        FontVariantCapsVal::AllPetiteCaps => {
            merged.insert(*b"c2pc", 1);
            merged.insert(*b"pcap", 1);
        }
        FontVariantCapsVal::Unicase => {
            merged.insert(*b"unic", 1);
        }
        FontVariantCapsVal::TitlingCaps => {
            merged.insert(*b"titl", 1);
        }
    }

    // 3. 显式 `font-feature-settings` 始终具有最高优先级，覆盖前述同名标签。
    for feat in explicit.entries() {
        let val = feat.value.min(u32::from(u16::MAX)) as u16;
        merged.insert(feat.tag, val);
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
        FontVariantCapsVal::SmallCaps => {
            if explicit_val(b"smcp") == Some(0) || font_has(*b"smcp") {
                SyntheticCapsMode::None
            } else {
                SyntheticCapsMode::LowercaseOnly
            }
        }
        FontVariantCapsVal::AllSmallCaps => {
            if (explicit_val(b"smcp") == Some(0) && explicit_val(b"c2sc") == Some(0))
                || (font_has(*b"smcp") && font_has(*b"c2sc"))
            {
                SyntheticCapsMode::None
            } else {
                SyntheticCapsMode::AllLetters
            }
        }
        FontVariantCapsVal::PetiteCaps => {
            if explicit_val(b"pcap") == Some(0) || font_has(*b"pcap") || font_has(*b"smcp") {
                SyntheticCapsMode::None
            } else {
                SyntheticCapsMode::LowercaseOnly
            }
        }
        FontVariantCapsVal::AllPetiteCaps => {
            if (explicit_val(b"pcap") == Some(0) && explicit_val(b"c2pc") == Some(0))
                || (font_has(*b"pcap") && font_has(*b"c2pc"))
                || (font_has(*b"smcp") && font_has(*b"c2sc"))
            {
                SyntheticCapsMode::None
            } else {
                SyntheticCapsMode::AllLetters
            }
        }
        FontVariantCapsVal::Normal
        | FontVariantCapsVal::Unicase
        | FontVariantCapsVal::TitlingCaps => SyntheticCapsMode::None,
    }
}

/// 合成小型大写字号比例（CSS Fonts 4 推荐近似值）。
pub(crate) const SYNTHETIC_SMALL_CAPS_SCALE: f32 = 0.8;
