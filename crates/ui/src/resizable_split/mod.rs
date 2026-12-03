//! 可调整分栏组件。
//!
//! `ResizableSplit` 把 C06 的共享指针拖拽行为组合成两个窗格加一条可拖动
//! 分隔条：按下即捕获指针，位移换算成起始窗格的比例，抬起提交；取消把
//! 比例恢复到按下时的值。分隔条是唯一可交互元素，发布 `separator` 角色、
//! 可访问名称与 UIA RangeValue；方向键、Home/End 与双击复位提供完整键盘
//! 替代。
//!
//! ```rust,ignore
//! let ratio = signal(0.4);
//! view! {
//!     <ResizableSplit
//!         label="Resize editor and preview"
//!         ratio={ratio}
//!         start={|| view! { <view class="p-2">"Editor"</view> }}
//!         end={|| view! { <view class="p-2">"Preview"</view> }}
//!         on_change={move |next: f32| ratio.set(next)}
//!         on_change_end={|_ratio: f32| {}}
//!         options={SplitOptions::new().height(px(240.0))}
//!     />
//! }
//! ```

mod adapter;
mod mount;
mod props;

#[cfg(test)]
mod tests;

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{ChildrenFactory, MountPlan, MountResult};

use mount::mount_split;

pub use props::{SplitHandler, SplitOptions, SplitOrientation, SplitRatio};

/// 两个窗格之间可拖动分隔条。
///
/// `label` 是分隔条的可访问名称，必填且不能为空。两个窗格经 `start` 与
/// `end` 的 factory 挂载到独立容器；起始窗格（LTR 的左侧、垂直的上方）
/// 按比例占主轴，结束窗格占据剩余空间。`ratio` 是起始窗格的比例：传 `f32`
/// 时组件持有本地值，传 `Signal<f32>` 或 `Memo<f32>` 时外部读源是唯一权威。
///
/// 分隔条发布 `separator` 角色与 `value`/`value-min`/`value-max`/
/// `value-step` 语义（百分比 0–100），因此 UIA 同时暴露 Separator 控制类型
/// 与 RangeValue；`on_change` 接收 0–1 的比例，每个指针手势最多一次
/// `on_change_end`。取消（失焦、禁用、`pointercancel`、隐藏与关闭）恢复
/// 按下时的比例；这是分栏与滑块不同的策略，尺寸预览必须能回退。
///
/// 双击分隔条或按 `Enter` 复位到 `SplitOptions::reset_ratio`，未配置时
/// 回到挂载时的比例。
///
/// # Errors
///
/// 空 `label`、非法边界/步长/复位值或非有限初始比例返回
/// [`MountError::Component`](zenui_runtime::MountError)。
#[component(root = ::zenui_runtime)]
pub fn ResizableSplit(
    label: impl Into<String>,
    ratio: SplitRatio,
    start: impl Into<ChildrenFactory>,
    end: impl Into<ChildrenFactory>,
    on_change: SplitHandler,
    on_change_end: SplitHandler,
    options: SplitOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    if label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("ResizableSplit"));
    }
    mount_split(
        label,
        ratio,
        start.into(),
        end.into(),
        on_change,
        on_change_end,
        options,
    )
}
