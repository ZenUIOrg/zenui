//! 锚点放置的逻辑侧与对齐。
//!
//! 物理边（top/right/bottom/left）是显式绘制方向；逻辑边（start/end）按
//! [`Direction`] 落在行内起点或末端。场景在布局后做锚点解析时使用这里的
//! 映射，组件不读取几何，也不自行翻转 side。

use zenui_style::Direction;

/// 锚点放置的一侧；逻辑 side 与物理 side 共用同一个词汇。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnchorSide {
    /// 锚点的上方。
    Top,
    /// 锚点的右方。
    Right,
    /// 锚点的下方。
    Bottom,
    /// 锚点的左方。
    Left,
    /// 书写方向的行内起点：LTR 是左方，RTL 是右方。
    Start,
    /// 书写方向的行内末端：LTR 是右方，RTL 是左方。
    End,
}

/// 锚点放置的交叉轴对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnchorAlign {
    /// 对齐到交叉轴的起点。
    Start,
    /// 对齐到交叉轴的中心。
    Center,
    /// 对齐到交叉轴的末端。
    End,
}

/// 解析后的物理侧；只包含四个物理边。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhysicalSide {
    /// 上方。
    Top,
    /// 右方。
    Right,
    /// 下方。
    Bottom,
    /// 左方。
    Left,
}

/// 解析后的物理对齐边。
///
/// 顶部/底部 side 沿水平轴对齐，可能得到左、右或居中；左侧/右侧 side
/// 沿垂直轴对齐，可能得到上、下或居中。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhysicalAlign {
    /// 上方。
    Top,
    /// 右方。
    Right,
    /// 下方。
    Bottom,
    /// 左方。
    Left,
    /// 居中。
    Center,
}

impl AnchorSide {
    /// 把逻辑 side 解析成物理 side；物理 side 原样返回。
    pub const fn resolve(self, direction: Direction) -> PhysicalSide {
        match self {
            Self::Top => PhysicalSide::Top,
            Self::Right => PhysicalSide::Right,
            Self::Bottom => PhysicalSide::Bottom,
            Self::Left => PhysicalSide::Left,
            Self::Start => {
                if direction.is_rtl() {
                    PhysicalSide::Right
                } else {
                    PhysicalSide::Left
                }
            }
            Self::End => {
                if direction.is_rtl() {
                    PhysicalSide::Left
                } else {
                    PhysicalSide::Right
                }
            }
        }
    }
}

impl AnchorAlign {
    /// 沿 `side` 的交叉轴解析对齐边。
    ///
    /// 顶部/底部 side 的交叉轴是水平轴，`Start`/`End` 随方向翻转；左侧/右侧
    /// side 的交叉轴是垂直轴，`Start` 是上方，方向不改变结果。中心不受方向
    /// 影响。
    pub const fn resolve(self, side: AnchorSide, direction: Direction) -> PhysicalAlign {
        match side.resolve(direction) {
            PhysicalSide::Top | PhysicalSide::Bottom => match self {
                Self::Start => {
                    if direction.is_rtl() {
                        PhysicalAlign::Right
                    } else {
                        PhysicalAlign::Left
                    }
                }
                Self::Center => PhysicalAlign::Center,
                Self::End => {
                    if direction.is_rtl() {
                        PhysicalAlign::Left
                    } else {
                        PhysicalAlign::Right
                    }
                }
            },
            PhysicalSide::Left | PhysicalSide::Right => match self {
                Self::Start => PhysicalAlign::Top,
                Self::Center => PhysicalAlign::Center,
                Self::End => PhysicalAlign::Bottom,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AnchorAlign, AnchorSide, PhysicalAlign, PhysicalSide};
    use zenui_style::Direction;

    #[test]
    fn logical_sides_resolve_on_the_inline_axis() {
        for direction in [Direction::Ltr, Direction::Rtl] {
            assert_eq!(AnchorSide::Top.resolve(direction), PhysicalSide::Top);
            assert_eq!(AnchorSide::Right.resolve(direction), PhysicalSide::Right);
            assert_eq!(AnchorSide::Bottom.resolve(direction), PhysicalSide::Bottom);
            assert_eq!(AnchorSide::Left.resolve(direction), PhysicalSide::Left);
        }
        assert_eq!(
            AnchorSide::Start.resolve(Direction::Ltr),
            PhysicalSide::Left
        );
        assert_eq!(
            AnchorSide::Start.resolve(Direction::Rtl),
            PhysicalSide::Right
        );
        assert_eq!(AnchorSide::End.resolve(Direction::Ltr), PhysicalSide::Right);
        assert_eq!(AnchorSide::End.resolve(Direction::Rtl), PhysicalSide::Left);
    }

    #[test]
    fn alignment_follows_the_cross_axis_of_the_resolved_side() {
        assert_eq!(
            AnchorAlign::Start.resolve(AnchorSide::Top, Direction::Ltr),
            PhysicalAlign::Left
        );
        assert_eq!(
            AnchorAlign::Start.resolve(AnchorSide::Top, Direction::Rtl),
            PhysicalAlign::Right
        );
        assert_eq!(
            AnchorAlign::End.resolve(AnchorSide::Top, Direction::Rtl),
            PhysicalAlign::Left,
            "the end of a top placement flips with the inline direction"
        );
        assert_eq!(
            AnchorAlign::End.resolve(AnchorSide::Start, Direction::Rtl),
            PhysicalAlign::Bottom,
            "a start/end side aligns on the vertical axis"
        );
        assert_eq!(
            AnchorAlign::Start.resolve(AnchorSide::Left, Direction::Rtl),
            PhysicalAlign::Top,
            "vertical alignment does not follow the inline direction"
        );
        assert_eq!(
            AnchorAlign::End.resolve(AnchorSide::Right, Direction::Ltr),
            PhysicalAlign::Bottom
        );
        assert_eq!(
            AnchorAlign::Center.resolve(AnchorSide::Bottom, Direction::Rtl),
            PhysicalAlign::Center
        );
    }
}
