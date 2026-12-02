//! locale 与格式化 provider 的集成 harness。
//!
//! 这些用例只经 `zenui_behavior::locale` 的公开 API 断言签入表、回退规则、
//! 显式覆盖、日期/时间/数字的格式化与解析，以及固定偏移下的夏令时行为。

mod dates;
mod fallback;
mod numbers;
mod time_zones;
