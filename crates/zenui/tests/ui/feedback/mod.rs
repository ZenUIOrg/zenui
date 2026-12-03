//! 反馈与展示组件（Progress、Meter、Alert、Spinner、Separator、Badge、
//! Avatar、Image、Skeleton、VisuallyHidden、Kbd）的公共入口测试。
//!
//! 用例只经 `zenui::ui` 挂载组件，并从呈现快照读取角色、状态、属性、样式与
//! 子树形状。循环动画的采样属于 renderer 的确定性时钟，由
//! `zenui-render` 的场景目标覆盖；这里断言组件只声明封闭的动画 class。

mod alert;
mod avatar;
mod badge;
mod image;
mod kbd;
mod meter;
mod progress;
mod separator;
mod skeleton;
mod spinner;
mod support;
mod visually_hidden;
