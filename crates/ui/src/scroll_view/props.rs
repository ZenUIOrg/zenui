//! 滚动视图组件的公开选项与轴/滚动条词汇。

use zenui_runtime::{ElementRef, MountError};
use zenui_style::Length;

/// 滚动视图允许用户滚动的轴。
///
/// 非滚动轴按 `overflow-hidden` 裁剪：内容被裁掉但不接受滚轮、键盘、滚动条
/// 或 UIA 滚动。只声明单轴 `overflow-auto` 会让另一个 `visible` 轴按 CSS
/// 规则计算成 `auto`，因此单轴滚动视图必须显式隐藏另一轴。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollViewAxes {
    /// 只允许垂直滚动；水平方向裁剪。
    #[default]
    Vertical,
    /// 只允许水平滚动；垂直方向裁剪，内容按行排布。
    Horizontal,
    /// 两个轴都允许滚动。
    Both,
}

/// 覆盖式滚动条的宽度档位。
///
/// 滚动条是绘制在容器内侧的覆盖层，不预留布局空间；颜色与厚度来自主题
/// token。隐藏滚动条不改变滚动能力。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollViewScrollbar {
    /// 主题默认厚度（当前 8 逻辑点）。
    #[default]
    Auto,
    /// 细滚动条（当前 4 逻辑点）。
    Thin,
    /// 不绘制滚动条；滚轮、键盘与 UIA 滚动仍然可用。
    Hidden,
}

/// `ScrollView` 的共享选项。
///
/// 选项用链式 setter 构造；未设置的尺寸由内容决定。滚动偏移不在组件里：
/// 偏移、夹取、覆盖式滚动条几何与 UIA 百分比都由宿主持有的 presentation
/// 状态和场景派生（ADR-0048），组件不保存第二份偏移，也不提供受控偏移
/// 或 `on_scroll` 回调。
#[derive(Clone, Debug)]
pub struct ScrollViewOptions {
    axes: ScrollViewAxes,
    scrollbar: ScrollViewScrollbar,
    focusable: bool,
    height: Option<Length>,
    max_height: Option<Length>,
    width: Option<Length>,
    max_width: Option<Length>,
    control: Option<ElementRef>,
}

impl Default for ScrollViewOptions {
    fn default() -> Self {
        Self {
            axes: ScrollViewAxes::Vertical,
            scrollbar: ScrollViewScrollbar::Auto,
            focusable: true,
            height: None,
            max_height: None,
            width: None,
            max_width: None,
            control: None,
        }
    }
}

impl ScrollViewOptions {
    /// 全部使用默认值的选项：垂直轴、主题默认滚动条、可聚焦、尺寸由内容决定。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置可滚动轴。
    #[must_use]
    pub const fn axes(mut self, axes: ScrollViewAxes) -> Self {
        self.axes = axes;
        self
    }

    /// 设置覆盖式滚动条的宽度档位。
    #[must_use]
    pub const fn scrollbar(mut self, scrollbar: ScrollViewScrollbar) -> Self {
        self.scrollbar = scrollbar;
        self
    }

    /// 设置视口本身是否进入焦点/Tab 顺序。
    ///
    /// 默认 `true`：没有可聚焦子节点的滚动区域仍能接收 PageUp/PageDown、
    /// Home/End。内容已有可聚焦控件时可设为 `false`，避免多一个 Tab stop；
    /// 子节点的键盘滚动仍沿祖先链找到本容器。
    #[must_use]
    pub const fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// 设置视口固定高度；与 [`Self::max_height`] 同时存在时固定高度决定布局，
    /// 最大高度仍作为上界参与约束。
    #[must_use]
    pub const fn height(mut self, height: Length) -> Self {
        self.height = Some(height);
        self
    }

    /// 设置视口最大高度：内容不足时视口收缩到内容，内容更高时在上界处裁剪。
    #[must_use]
    pub const fn max_height(mut self, max_height: Length) -> Self {
        self.max_height = Some(max_height);
        self
    }

    /// 设置视口固定宽度。
    #[must_use]
    pub const fn width(mut self, width: Length) -> Self {
        self.width = Some(width);
        self
    }

    /// 设置视口最大宽度：内容不足时视口收缩到内容，内容更宽时在上界处裁剪。
    #[must_use]
    pub const fn max_width(mut self, max_width: Length) -> Self {
        self.max_width = Some(max_width);
        self
    }

    /// 把视口绑定到调用方的元素引用。
    ///
    /// 绑定后可以对该引用调用元素能力，例如 `focus()` 或 `scroll_into_view()`
    /// 把整个视口显露到外层滚动容器。引用只绑定容器本身，不读取或写入偏移。
    #[must_use]
    pub fn control(mut self, control: ElementRef) -> Self {
        self.control = Some(control);
        self
    }

    pub(super) const fn get_axes(&self) -> ScrollViewAxes {
        self.axes
    }

    pub(super) const fn get_scrollbar(&self) -> ScrollViewScrollbar {
        self.scrollbar
    }

    pub(super) const fn get_focusable(&self) -> bool {
        self.focusable
    }

    pub(super) const fn get_height(&self) -> Option<Length> {
        self.height
    }

    pub(super) const fn get_max_height(&self) -> Option<Length> {
        self.max_height
    }

    pub(super) const fn get_width(&self) -> Option<Length> {
        self.width
    }

    pub(super) const fn get_max_width(&self) -> Option<Length> {
        self.max_width
    }

    pub(super) const fn get_control(&self) -> Option<ElementRef> {
        self.control
    }

    /// 拒绝负尺寸；`Length` 已把非有限值折成 0。
    pub(super) fn validate(&self, component: &'static str) -> Result<(), MountError> {
        let lengths = [self.height, self.max_height, self.width, self.max_width];
        if lengths
            .into_iter()
            .flatten()
            .any(|length| length.fixed() < 0)
        {
            return Err(MountError::Component(component));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_style::px;

    #[test]
    fn defaults_are_vertical_auto_and_focusable() {
        let options = ScrollViewOptions::default();
        assert_eq!(options.get_axes(), ScrollViewAxes::Vertical);
        assert_eq!(options.get_scrollbar(), ScrollViewScrollbar::Auto);
        assert!(options.get_focusable());
        assert!(options.get_height().is_none());
        assert!(options.get_max_height().is_none());
        assert!(options.get_width().is_none());
        assert!(options.get_max_width().is_none());
        assert!(options.get_control().is_none());
    }

    #[test]
    fn setters_are_chainable() {
        let options = ScrollViewOptions::new()
            .axes(ScrollViewAxes::Both)
            .scrollbar(ScrollViewScrollbar::Thin)
            .focusable(false)
            .height(px(120.0))
            .max_height(px(240.0))
            .width(px(80.0))
            .max_width(px(160.0));
        assert_eq!(options.get_axes(), ScrollViewAxes::Both);
        assert_eq!(options.get_scrollbar(), ScrollViewScrollbar::Thin);
        assert!(!options.get_focusable());
        assert_eq!(options.get_height(), Some(px(120.0)));
        assert_eq!(options.get_max_height(), Some(px(240.0)));
        assert_eq!(options.get_width(), Some(px(80.0)));
        assert_eq!(options.get_max_width(), Some(px(160.0)));
    }

    #[test]
    fn negative_sizes_are_rejected() {
        let options = ScrollViewOptions::new().max_height(px(-1.0));
        assert!(options.validate("ScrollView").is_err());
    }
}
