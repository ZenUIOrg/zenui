//! 无样式部件化 `Slider` 原语家族（对齐 `@ui-sdk/core/slider`）：
//! 统一支持单值、双端范围与任意 N-thumb，零旧版 `RangeSlider` / `track_length` 像素假设。

mod context;
mod model;
mod parts;
#[cfg(test)]
mod tests;
mod types;

pub use context::{SliderContext, SliderContextBuilder};
pub use model::SliderRange;
pub use parts::{Slider, SliderControl, SliderIndicator, SliderThumb, SliderTrack, SliderValue};
pub use types::{
    SliderChange, SliderChangeDetails, SliderCommit, SliderCommitDetails, SliderController,
    SliderFormat, SliderOrientation, SliderThumbAlignment, SliderValues,
};
