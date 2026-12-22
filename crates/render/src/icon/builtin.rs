//! 内建 Lucide 矢量图标集合。
//!
//! 全部字形以 `crates/render/data/lucide.tsv`（钉住官方 `lucide@0.474.0`，ISC 许可）为
//! 单一事实源：枚举变体、名称映射、方向性与原始 SVG 2 路径表由 `build.rs` 在编译期生成，
//! 首次访问某字形时经 `zenui-style` 单源 SVG 2 路径解析器懒缓存为 [`IconShape`]，
//! 帧路径仅做 O(1) `Arc` 克隆，零字符串解析。

use std::sync::OnceLock;

use super::{IconShape, svg};

include!(concat!(env!("OUT_DIR"), "/lucide_builtins.rs"));

impl BuiltinIcon {
    /// 返回该字形的 24×24 矢量路径（按枚举下标懒缓存一次，重复调用仅克隆 `Arc`）。
    pub fn shape(self) -> IconShape {
        const { assert!(Self::ALL.len() == BUILTIN_COUNT) };
        static CACHE: [OnceLock<IconShape>; BUILTIN_COUNT] =
            [const { OnceLock::new() }; BUILTIN_COUNT];
        CACHE[self as usize]
            .get_or_init(|| {
                svg::parse_icon_shape(RAW_PATHS[self as usize].split('|')).unwrap_or_else(|err| {
                    panic!(
                        "invalid pinned Lucide SVG path in data/lucide.tsv for `{}`: {err}",
                        self.name()
                    )
                })
            })
            .clone()
    }
}
