//! 可选的 Lucide 图标可枚举目录与名称查表（仅面向画廊、编辑器等需要遍历全部图标的应用）。
//!
//! 常规产品代码应直接引用 `zenui::icons::*`（`zenui-icons-lucide`）常量以获得零未用链接开销；
//! 只有确实需要列出全集或按字符串动态查表时才引入本 crate。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use zenui_asset::IconGlyph;

#[rustfmt::skip]
mod catalog_gen;

/// 目录中的单个 Lucide 图标条目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LucideCatalogEntry {
    /// 官方 kebab-case 图标名称（如 `"chevron-right"`）。
    pub name: &'static str,
    /// 规范名称；别名条目指向其规范目标名。
    pub canonical_name: &'static str,
    /// 对应的常量标识符（如 `"CHEVRON_RIGHT"`）。
    pub const_ident: &'static str,
    /// 编译期图标句柄。
    pub glyph: IconGlyph,
    /// 是否带方向性自动镜像标记（`IconFlags::RTL_MIRROR`）。
    pub directional: bool,
    /// 是否为官方别名条目。
    pub is_alias: bool,
}

/// 全部规范 Lucide 图标条目（按 `name` 升序排列，不含别名）。
pub const ALL_CANONICAL: &[LucideCatalogEntry] = catalog_gen::ALL_CANONICAL;

/// 全部规范与别名 Lucide 图标条目（按 `name` 升序排列）。
pub const ALL: &[LucideCatalogEntry] = catalog_gen::ALL;

/// 按官方 kebab-case 名称二分查找图标条目（支持规范名与官方别名）。
#[must_use]
pub fn entry_by_name(name: &str) -> Option<&'static LucideCatalogEntry> {
    ALL.binary_search_by_key(&name, |entry| entry.name)
        .ok()
        .map(|idx| &ALL[idx])
}

/// 按官方 kebab-case 名称二分查找 [`IconGlyph`]。
#[must_use]
pub fn from_name(name: &str) -> Option<IconGlyph> {
    entry_by_name(name).map(|entry| entry.glyph)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_sorted_unique_and_matches_lookup() {
        assert!(ALL_CANONICAL.len() >= 1550);
        assert!(ALL.len() >= ALL_CANONICAL.len());
        for pair in ALL.windows(2) {
            assert!(pair[0].name < pair[1].name, "ALL must be strictly sorted");
        }
        for pair in ALL_CANONICAL.windows(2) {
            assert!(
                pair[0].name < pair[1].name,
                "ALL_CANONICAL must be strictly sorted"
            );
            assert!(!pair[0].is_alias);
        }
        assert_eq!(from_name("check"), Some(zenui_icons_lucide::CHECK));
        assert_eq!(
            from_name("chevron-right"),
            Some(zenui_icons_lucide::CHEVRON_RIGHT)
        );
        assert!(
            entry_by_name("chevron-right")
                .expect("chevron-right")
                .directional
        );
        assert_eq!(from_name("home"), Some(zenui_icons_lucide::HOUSE));
        assert!(from_name("does-not-exist").is_none());
    }
}
