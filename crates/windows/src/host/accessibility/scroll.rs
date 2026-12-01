//! 滚动容器的 UIA `IScrollProvider`。
//!
//! 窗口根与任意元素滚动容器共用同一个 provider；目标身份在创建时注入。
//! 滚动只改变宿主呈现偏移，与滚轮、分页键和滚动条共用同一份每容器偏移；
//! 这里不新增 scrollbar Node ID。读取侧使用发布树的场景几何；写侧只把
//! [`ScrollCommand`] 入队，由 UI 线程按当前场景重新夹取后调用宿主的显式
//! 滚动路径。

use std::sync::{Arc, Weak};

use windows::Win32::UI::Accessibility::{
    IScrollProvider, IScrollProvider_Impl, ScrollAmount, ScrollAmount_LargeDecrement,
    ScrollAmount_LargeIncrement, ScrollAmount_NoAmount, ScrollAmount_SmallDecrement,
    ScrollAmount_SmallIncrement, UIA_ScrollPatternNoScroll,
};
use windows::core::{BOOL, Result as WinResult, implement};
use zenui_presentation::NodeId;
use zenui_render::accessibility::ScrollGeometry;

use super::{
    AccessibilityTree, ScrollCommand, ScrollStep, WindowAccessibility, element_not_available,
    invalid_operation, window_enabled,
};

pub(super) fn provider(
    window: Weak<WindowAccessibility>,
    target: Option<NodeId>,
) -> IScrollProvider {
    ScrollPatternProvider { window, target }.into()
}

#[implement(IScrollProvider)]
struct ScrollPatternProvider {
    window: Weak<WindowAccessibility>,
    /// 容器元素；`None` 是窗口根。
    target: Option<NodeId>,
}

impl ScrollPatternProvider {
    fn resolve(&self) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>)> {
        let window = self.window.upgrade().ok_or_else(element_not_available)?;
        let tree = window.tree().ok_or_else(element_not_available)?;
        Ok((window, tree))
    }

    /// 目标容器当前的滚动几何。
    ///
    /// 目标卸载按元素不可用报告；目标存在但两轴都不可滚动时按无效操作
    /// 报告。provider 创建时的过滤不保证排队期间场景不变。
    fn geometry(&self, tree: &AccessibilityTree) -> WinResult<ScrollGeometry> {
        match self.target {
            None => tree.root().scroll_geometry().ok_or_else(not_scrollable),
            Some(node) => tree
                .node(node)
                .ok_or_else(element_not_available)?
                .scroll_geometry()
                .ok_or_else(not_scrollable),
        }
    }

    /// 写动作的共同前置条件：窗口仍启用、目标确实可滚动。
    fn actionable(&self, window: &WindowAccessibility, tree: &AccessibilityTree) -> WinResult<()> {
        if !window_enabled(window.hwnd()) || !tree.root().enabled() {
            return Err(element_not_available());
        }
        self.geometry(tree)?;
        Ok(())
    }

    fn enqueue(&self, window: &WindowAccessibility, command: ScrollCommand) -> WinResult<()> {
        if !window.enqueue_scroll(self.target, command) {
            return Err(element_not_available());
        }
        Ok(())
    }
}

fn not_scrollable() -> windows::core::Error {
    invalid_operation()
}

/// 把 UIA 的正向/反向转换成 `ScrollStep` 的正向布尔值。
#[allow(non_upper_case_globals)]
fn vertical_step(amount: ScrollAmount) -> WinResult<Option<ScrollStep>> {
    if amount == ScrollAmount_NoAmount {
        return Ok(None);
    }
    match amount {
        ScrollAmount_LargeIncrement => Ok(Some(ScrollStep::Page(true))),
        ScrollAmount_LargeDecrement => Ok(Some(ScrollStep::Page(false))),
        ScrollAmount_SmallIncrement => Ok(Some(ScrollStep::Line(true))),
        ScrollAmount_SmallDecrement => Ok(Some(ScrollStep::Line(false))),
        _ => Err(invalid_operation()),
    }
}

#[allow(non_upper_case_globals)]
fn horizontal_step(amount: ScrollAmount) -> WinResult<Option<ScrollStep>> {
    vertical_step(amount)
}

/// 百分比输入校验：有限且落在 0..=100，或 UIA 的 NoScroll 哨兵。
fn percent(value: f64) -> WinResult<Option<f64>> {
    if value == UIA_ScrollPatternNoScroll {
        return Ok(None);
    }
    if !value.is_finite() || !(0.0..=100.0).contains(&value) {
        return Err(invalid_operation());
    }
    Ok(Some(value))
}

impl IScrollProvider_Impl for ScrollPatternProvider_Impl {
    fn Scroll(&self, horizontal: ScrollAmount, vertical: ScrollAmount) -> WinResult<()> {
        let (window, tree) = self.resolve()?;
        self.actionable(&window, &tree)?;
        let geometry = self.geometry(&tree)?;
        let horizontal = horizontal_step(horizontal)?;
        let vertical = vertical_step(vertical)?;
        if horizontal.is_some() && !geometry.horizontally_scrollable() {
            return Err(invalid_operation());
        }
        if vertical.is_some() && !geometry.vertically_scrollable() {
            return Err(invalid_operation());
        }
        if horizontal.is_none() && vertical.is_none() {
            return Ok(());
        }
        self.enqueue(
            &window,
            ScrollCommand::Steps {
                horizontal,
                vertical,
            },
        )
    }

    fn SetScrollPercent(&self, horizontal: f64, vertical: f64) -> WinResult<()> {
        let (window, tree) = self.resolve()?;
        self.actionable(&window, &tree)?;
        let horizontal = percent(horizontal)?;
        let vertical = percent(vertical)?;
        let geometry = self.geometry(&tree)?;
        if horizontal.is_some() && !geometry.horizontally_scrollable() {
            return Err(invalid_operation());
        }
        if vertical.is_some() && !geometry.vertically_scrollable() {
            return Err(invalid_operation());
        }
        if horizontal.is_none() && vertical.is_none() {
            return Ok(());
        }
        self.enqueue(
            &window,
            ScrollCommand::Percent {
                horizontal,
                vertical,
            },
        )
    }

    fn HorizontalScrollPercent(&self) -> WinResult<f64> {
        let (_, tree) = self.resolve()?;
        Ok(self
            .geometry(&tree)?
            .horizontal_scroll_percent()
            .unwrap_or(UIA_ScrollPatternNoScroll))
    }

    fn VerticalScrollPercent(&self) -> WinResult<f64> {
        let (_, tree) = self.resolve()?;
        Ok(self
            .geometry(&tree)?
            .vertical_scroll_percent()
            .unwrap_or(UIA_ScrollPatternNoScroll))
    }

    fn HorizontalViewSize(&self) -> WinResult<f64> {
        let (_, tree) = self.resolve()?;
        let geometry = self.geometry(&tree)?;
        Ok(if geometry.horizontally_scrollable() {
            geometry.horizontal_view_size()
        } else {
            UIA_ScrollPatternNoScroll
        })
    }

    fn VerticalViewSize(&self) -> WinResult<f64> {
        let (_, tree) = self.resolve()?;
        let geometry = self.geometry(&tree)?;
        Ok(if geometry.vertically_scrollable() {
            geometry.vertical_view_size()
        } else {
            UIA_ScrollPatternNoScroll
        })
    }

    fn HorizontallyScrollable(&self) -> WinResult<BOOL> {
        let (_, tree) = self.resolve()?;
        Ok(self.geometry(&tree)?.horizontally_scrollable().into())
    }

    fn VerticallyScrollable(&self) -> WinResult<BOOL> {
        let (_, tree) = self.resolve()?;
        Ok(self.geometry(&tree)?.vertically_scrollable().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Accessibility::ScrollAmount;

    #[test]
    fn uia_amounts_map_to_vertical_page_and_line_steps() {
        assert_eq!(
            vertical_step(ScrollAmount_LargeIncrement).expect("large increment"),
            Some(ScrollStep::Page(true))
        );
        assert_eq!(
            vertical_step(ScrollAmount_LargeDecrement).expect("large decrement"),
            Some(ScrollStep::Page(false))
        );
        assert_eq!(
            vertical_step(ScrollAmount_SmallIncrement).expect("small increment"),
            Some(ScrollStep::Line(true))
        );
        assert_eq!(
            vertical_step(ScrollAmount_SmallDecrement).expect("small decrement"),
            Some(ScrollStep::Line(false))
        );
        assert_eq!(
            vertical_step(ScrollAmount_NoAmount).expect("no amount"),
            None
        );
        assert_eq!(
            horizontal_step(ScrollAmount_SmallDecrement).expect("horizontal"),
            Some(ScrollStep::Line(false))
        );
    }

    #[test]
    fn unknown_scroll_amounts_are_invalid() {
        let error = vertical_step(ScrollAmount(99)).expect_err("unknown amount");
        assert_eq!(error.code(), invalid_operation().code());
    }

    #[test]
    fn scroll_percent_sentinels_and_ranges_are_validated() {
        assert_eq!(percent(UIA_ScrollPatternNoScroll).expect("no scroll"), None);
        assert_eq!(percent(-1.0).expect("NoScroll is the -1 sentinel"), None);
        assert_eq!(percent(0.0).expect("zero"), Some(0.0));
        assert_eq!(percent(100.0).expect("full"), Some(100.0));
        for invalid in [-2.0, 100.1, f64::NAN, f64::INFINITY] {
            let error = percent(invalid).expect_err("invalid percent");
            assert_eq!(error.code(), invalid_operation().code());
        }
    }
}
