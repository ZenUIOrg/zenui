//! 配方数据：类型化变体枚举与编译期下沉的 Tailwind 4.3.5 级联 [`Sheet`]。
//!
//! 配方在编译期经 [`zenui_macro::recipe!`] 下沉为 `&'static Sheet` 并落入
//! `Origin::Components`，调用方 `class`（`Origin::Utilities`）按 CSS 级联原点序覆写。

use zenui_macro::recipe;
use zenui_style::cascade::Sheet;

/// 分隔线的方向；镜像 shadcn `Separator` 的 `orientation`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SeparatorOrientation {
    /// 水平线，占满包含块宽度；默认。
    #[default]
    Horizontal,
    /// 垂直线，在行内拉伸到交叉轴高度。
    Vertical,
}

impl SeparatorOrientation {
    /// 写入 `data-orientation` 的文本；class 的数据属性条件按同一文本匹配。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }
}

/// `Separator` 的编译期 nova 配方表（直接落入 `Origin::Components`）。
#[must_use]
pub fn separator_recipe(orientation: SeparatorOrientation) -> &'static Sheet {
    match orientation {
        SeparatorOrientation::Horizontal => recipe!(
            root = ::zenui_runtime;
            "bg-border shrink-0 data-[orientation=horizontal]:h-px data-[orientation=horizontal]:w-full"
        ),
        SeparatorOrientation::Vertical => recipe!(
            root = ::zenui_runtime;
            "bg-border shrink-0 data-[orientation=vertical]:h-full data-[orientation=vertical]:w-px data-[orientation=vertical]:self-stretch"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{SeparatorOrientation, separator_recipe};

    #[test]
    fn separator_recipes_compile_into_valid_cascade_sheets() {
        for orientation in [
            SeparatorOrientation::Horizontal,
            SeparatorOrientation::Vertical,
        ] {
            let sheet = separator_recipe(orientation);
            assert!(
                sheet.is_compiled(),
                "{orientation:?} recipe must be compiled"
            );
        }
        assert_eq!(SeparatorOrientation::Horizontal.as_str(), "horizontal");
        assert_eq!(SeparatorOrientation::Vertical.as_str(), "vertical");
    }
}
