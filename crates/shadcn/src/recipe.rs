//! 配方数据：类型化变体枚举与 class 字面量。
//!
//! 配方是数据而不是代码：变体是枚举，视觉是 class 字面量。字面量经
//! `parse_class_literal` 按封闭词表解析，坏 token 是 crate 内部错误，由本
//! 模块的单元测试覆盖，不会等到用户挂载时才变成场景失败。配方与调用方
//! class 的合并顺序由部件上下文固定：配方在前、调用方 class 在后。

use std::sync::LazyLock;

use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::ClassList;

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

const SEPARATOR_BASE: &str = "shrink-0";
const SEPARATOR_HORIZONTAL: &str = "data-[orientation=horizontal]:w-full";
const SEPARATOR_VERTICAL: &str = "data-[orientation=vertical]:self-stretch";

/// `Separator` 的配方：基础 class 加当前方向的变体 class。
///
/// 这是 nova 配方里当前封闭词表能表达的部分。nova 的 `bg-border` 与
/// `h-px`/`w-px` 需要颜色角色与刻度补齐后才进入词表，届时这里换成 nova
/// 的写法；在此之前不画线的部分由调用方自己的元素决定。
pub fn separator_recipe(orientation: SeparatorOrientation) -> ClassList {
    let mut declarations = separator_base().to_vec();
    declarations.extend(match orientation {
        SeparatorOrientation::Horizontal => separator_horizontal().iter().copied(),
        SeparatorOrientation::Vertical => separator_vertical().iter().copied(),
    });
    ClassList::from_vec(declarations)
}

fn separator_base() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(SEPARATOR_BASE));
    STYLES.as_slice()
}

fn separator_horizontal() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(SEPARATOR_HORIZONTAL));
    STYLES.as_slice()
}

fn separator_vertical() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(SEPARATOR_VERTICAL));
    STYLES.as_slice()
}

fn parse(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal shadcn class literal {classes:?}: {errors:?}")
    })
}

#[cfg(test)]
mod tests {
    use zenui_style::vocabulary::DataKey;
    use zenui_style::{Condition, Property};

    use super::{SeparatorOrientation, separator_recipe};

    #[test]
    fn every_recipe_literal_parses_against_the_closed_vocabulary() {
        // 三段字面量都经 `separator_recipe` 解析；能取到声明即证明没有坏 token。
        for orientation in [
            SeparatorOrientation::Horizontal,
            SeparatorOrientation::Vertical,
        ] {
            assert!(
                !separator_recipe(orientation).is_empty(),
                "{orientation:?} 配方至少有一条声明"
            );
        }
    }

    #[test]
    fn the_orientation_text_matches_the_class_condition() {
        for (orientation, text) in [
            (SeparatorOrientation::Horizontal, "horizontal"),
            (SeparatorOrientation::Vertical, "vertical"),
        ] {
            assert_eq!(orientation.as_str(), text);
            assert!(
                separator_recipe(orientation).iter().any(|declaration| {
                    declaration.condition()
                        == Condition::Attr {
                            key: DataKey::Orientation,
                            value: Some(text),
                        }
                }),
                "{orientation:?} 的变体 class 按 data-orientation 条件分支"
            );
        }
    }

    #[test]
    fn the_recipe_starts_with_the_base_declarations() {
        let recipe = separator_recipe(SeparatorOrientation::Vertical);
        let declarations = recipe.as_slice();
        assert_eq!(declarations[0].property(), Property::FlexShrink);
        assert_eq!(declarations[0].condition(), Condition::Base);
        assert_eq!(
            declarations[1].condition(),
            Condition::Attr {
                key: DataKey::Orientation,
                value: Some("vertical"),
            },
            "变体声明在基础声明之后"
        );
    }
}
