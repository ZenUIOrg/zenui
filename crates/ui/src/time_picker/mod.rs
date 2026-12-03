//! `TimePicker`：一天内时间的严格文本输入、有界步进与 UIA Value。
//!
//! 组件是内联控件而不是弹层：时间没有需要跨月导航的大结构，弹层只会
//! 增加第二套 dismiss 与焦点路径。输入框复用单行编辑器与 C07 字段组合；
//! 解析、格式化与 `AM/PM` 词形来自注入的 `LocaleProvider`，组件不读取
//! 系统时钟、系统 locale 或时区。`min`/`max` 是闭区间；文本提交拒绝越界
//! 值，Up/Down 在边界处夹取，两侧都没有边界时按 24 小时环绕。
//!
//! ```rust,ignore
//! use zenui::ui::behavior::locale::TimeOfDay;
//! use zenui::ui::{TimePicker, TimePickerOptions};
//!
//! let open_at = TimeOfDay::new(9, 0, 0).expect("time");
//! view! {
//!     <TimePicker
//!         label="Starts at"
//!         time={Option::<TimeOfDay>::None}
//!         on_change={|time: Option<TimeOfDay>| println!("{time:?}")}
//!         options={TimePickerOptions::new()
//!             .min(open_at)
//!             .max(TimeOfDay::new(17, 0, 0).expect("time"))}
//!     />
//! }
//! ```

mod mount;
mod options;

pub use options::{TimePickerHandler, TimePickerOptions, TimePickerValue};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountError, MountPlan, MountResult};

/// 一个内联时间输入。
///
/// 文本先按 locale 时间模式解析，失败后接受规范 `HH:MM`/`HH:MM:SS`；
/// 空文本清除时间。解析失败、越界与部分输入保留原文并让字段进入无效
/// 状态。`step_minutes` 必须大于 0，`min > max` 在挂载期拒绝。
///
/// # Errors
///
/// 空标签、零步长、`min > max` 或行为宿主不可用时返回
/// [`MountError::Setup`](zenui_runtime::MountError::Setup) /
/// [`MountError::Component`](zenui_runtime::MountError::Component)。
#[component(root = ::zenui_runtime)]
pub fn TimePicker(
    label: impl Into<String>,
    time: impl Into<TimePickerValue>,
    on_change: impl Into<TimePickerHandler>,
    options: TimePickerOptions,
) -> MountResult<MountPlan> {
    mount::mount_time_picker(label.into(), time.into(), on_change.into(), options)
}
