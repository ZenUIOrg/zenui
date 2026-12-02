//! roving 组的轴向、方向与键映射配置。

use std::time::Duration;

use zenui_runtime::{RovingMemory, RovingMove, Typeahead};
use zenui_view::Key;

/// roving 组接受的方向键轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RovingAxis {
    /// 只接受左右方向键。
    Horizontal,
    /// 只接受上下方向键。
    Vertical,
    /// 同时接受左右与上下方向键；四个键沿同一逻辑顺序移动。
    Both,
}

/// roving 组的逻辑方向。
///
/// 方向只交换水平移动：`Ltr` 下右是下一个、左是上一个；`Rtl` 相反。
/// Home/End 始终指向逻辑首尾，垂直移动不受方向影响。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RovingDirection {
    /// 从左到右。
    Ltr,
    /// 从右到左。
    Rtl,
}

/// roving 行为配置。
///
/// 配置在行为定义构造时固定；运行期可经 [`RovingEvent::SetPreferred`]
/// 更新首选成员。其余字段不随成员变化。
///
/// [`RovingEvent::SetPreferred`]: super::RovingEvent::SetPreferred
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RovingConfig {
    /// 接受的方向键轴。
    pub axis: RovingAxis,
    /// 水平移动的逻辑方向。
    pub direction: RovingDirection,
    /// 越过首尾时是否循环；`false` 时在边界停住。
    pub wrap: bool,
    /// tab stop 记忆策略。
    pub memory: RovingMemory,
    /// 首选成员；越界时按没有首选处理。
    pub preferred: Option<usize>,
    /// typeahead 累积的重置间隔。
    pub typeahead_timeout: Duration,
}

impl RovingConfig {
    /// 用指定轴构造默认配置：LTR、循环、记忆最后活动成员、默认 typeahead 超时。
    pub const fn with_axis(axis: RovingAxis) -> Self {
        Self {
            axis,
            direction: RovingDirection::Ltr,
            wrap: true,
            memory: RovingMemory::Remembered,
            preferred: None,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
        }
    }

    /// 水平组：只接受左右方向键。
    pub const fn horizontal() -> Self {
        Self::with_axis(RovingAxis::Horizontal)
    }

    /// 垂直组：只接受上下方向键。
    pub const fn vertical() -> Self {
        Self::with_axis(RovingAxis::Vertical)
    }

    /// 双轴组：左右与上下方向键沿同一逻辑顺序移动。
    pub const fn both() -> Self {
        Self::with_axis(RovingAxis::Both)
    }

    /// 把一个逻辑键映射为组内移动意图。
    ///
    /// 只映射本轴方向键与 Home/End；交叉轴、修饰键组合与普通按键返回
    /// `None`，适配器可以据此决定是否把按键交给其它行为。`Rtl` 只交换
    /// 水平键：左是逻辑下一个、右是逻辑上一个。
    pub const fn motion(self, key: Key) -> Option<RovingMove> {
        let forward = match (self.axis, key) {
            (_, Key::Home) => return Some(RovingMove::First),
            (_, Key::End) => return Some(RovingMove::Last),
            (RovingAxis::Horizontal | RovingAxis::Both, Key::ArrowRight) => {
                matches!(self.direction, RovingDirection::Ltr)
            }
            (RovingAxis::Horizontal | RovingAxis::Both, Key::ArrowLeft) => {
                matches!(self.direction, RovingDirection::Rtl)
            }
            (RovingAxis::Vertical | RovingAxis::Both, Key::ArrowDown) => true,
            (RovingAxis::Vertical | RovingAxis::Both, Key::ArrowUp) => false,
            _ => return None,
        };
        Some(if forward {
            RovingMove::Next
        } else {
            RovingMove::Previous
        })
    }
}

impl Default for RovingConfig {
    fn default() -> Self {
        Self::horizontal()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_maps_only_left_right_and_home_end() {
        let config = RovingConfig::horizontal();
        assert_eq!(config.motion(Key::ArrowLeft), Some(RovingMove::Previous));
        assert_eq!(config.motion(Key::ArrowRight), Some(RovingMove::Next));
        assert_eq!(config.motion(Key::ArrowUp), None);
        assert_eq!(config.motion(Key::ArrowDown), None);
        assert_eq!(config.motion(Key::Home), Some(RovingMove::First));
        assert_eq!(config.motion(Key::End), Some(RovingMove::Last));
        assert_eq!(config.motion(Key::Enter), None);
        assert_eq!(config.motion(Key::Character('a')), None);
    }

    #[test]
    fn vertical_maps_only_up_down_and_home_end() {
        let config = RovingConfig::vertical();
        assert_eq!(config.motion(Key::ArrowUp), Some(RovingMove::Previous));
        assert_eq!(config.motion(Key::ArrowDown), Some(RovingMove::Next));
        assert_eq!(config.motion(Key::ArrowLeft), None);
        assert_eq!(config.motion(Key::ArrowRight), None);
        assert_eq!(config.motion(Key::Home), Some(RovingMove::First));
        assert_eq!(config.motion(Key::End), Some(RovingMove::Last));
    }

    #[test]
    fn both_maps_all_four_arrows_on_one_axis() {
        let config = RovingConfig::both();
        assert_eq!(config.motion(Key::ArrowLeft), Some(RovingMove::Previous));
        assert_eq!(config.motion(Key::ArrowRight), Some(RovingMove::Next));
        assert_eq!(config.motion(Key::ArrowUp), Some(RovingMove::Previous));
        assert_eq!(config.motion(Key::ArrowDown), Some(RovingMove::Next));
    }

    #[test]
    fn rtl_swaps_horizontal_direction_only() {
        let config = RovingConfig {
            direction: RovingDirection::Rtl,
            ..RovingConfig::horizontal()
        };
        assert_eq!(config.motion(Key::ArrowLeft), Some(RovingMove::Next));
        assert_eq!(config.motion(Key::ArrowRight), Some(RovingMove::Previous));
        assert_eq!(config.motion(Key::Home), Some(RovingMove::First));
        assert_eq!(config.motion(Key::End), Some(RovingMove::Last));

        let both = RovingConfig {
            direction: RovingDirection::Rtl,
            ..RovingConfig::both()
        };
        assert_eq!(both.motion(Key::ArrowLeft), Some(RovingMove::Next));
        assert_eq!(both.motion(Key::ArrowRight), Some(RovingMove::Previous));
        assert_eq!(both.motion(Key::ArrowUp), Some(RovingMove::Previous));
        assert_eq!(both.motion(Key::ArrowDown), Some(RovingMove::Next));

        let vertical = RovingConfig {
            direction: RovingDirection::Rtl,
            ..RovingConfig::vertical()
        };
        assert_eq!(vertical.motion(Key::ArrowUp), Some(RovingMove::Previous));
        assert_eq!(vertical.motion(Key::ArrowDown), Some(RovingMove::Next));
        assert_eq!(vertical.motion(Key::ArrowLeft), None);
    }

    #[test]
    fn constructors_share_the_defaults_but_not_the_axis() {
        assert_eq!(RovingConfig::default(), RovingConfig::horizontal());
        assert_eq!(RovingConfig::vertical().axis, RovingAxis::Vertical);
        assert_eq!(RovingConfig::both().axis, RovingAxis::Both);
        assert!(RovingConfig::horizontal().wrap);
        assert_eq!(
            RovingConfig::horizontal().typeahead_timeout,
            Typeahead::DEFAULT_TIMEOUT
        );
    }
}
