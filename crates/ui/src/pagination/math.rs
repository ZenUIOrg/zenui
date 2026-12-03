//! 分页窗口的纯函数：当前页、总页数与兄弟页数到槽位列表的映射。
//!
//! 槽位数量只由兄弟页数决定（`2 * siblings + 5`）：首页、一个可选的前邻页
//! 或省略号、围绕当前页的 `2 * siblings + 1` 页、一个可选的后邻页或省略号、
//! 末页。`total <= capacity` 时直接展示全部页。所有输入先夹到
//! `1..=max(1, total)`，因此零页等价于一页空页，越界当前页不会产生空窗口。

/// 一个分页槽位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageSlot {
    /// 可点击的页码（1 基）。
    Page(usize),
    /// 省略号，表示中间页被折叠。
    Gap,
    /// 本窗口不使用的位置；不渲染任何节点。
    Empty,
}

/// 把页码夹到 `1..=max(1, total)`。
pub(crate) fn clamp_page(page: usize, total: usize) -> usize {
    page.clamp(1, total.max(1))
}

/// 固定槽位预算：兄弟页数决定的最大槽数。
pub(crate) fn capacity(siblings: usize) -> usize {
    siblings.saturating_mul(2).saturating_add(5)
}

/// 计算当前页附近的分页槽位；结果长度恒为 [`capacity`]。
pub(crate) fn slots(current: usize, total: usize, siblings: usize) -> Vec<PageSlot> {
    let total = total.max(1);
    let current = clamp_page(current, total);
    let capacity = capacity(siblings);
    let mut out = vec![PageSlot::Empty; capacity];
    if total <= capacity {
        for (index, slot) in out.iter_mut().enumerate().take(total) {
            *slot = PageSlot::Page(index + 1);
        }
        return out;
    }
    let last_window_start = total - 1 - 2 * siblings;
    let start = current.saturating_sub(siblings).clamp(2, last_window_start);
    let end = start + 2 * siblings;
    let mut position = 0;
    out[position] = PageSlot::Page(1);
    position += 1;
    if start == 3 {
        out[position] = PageSlot::Page(2);
        position += 1;
    } else if start > 3 {
        out[position] = PageSlot::Gap;
        position += 1;
    }
    for page in start..=end {
        out[position] = PageSlot::Page(page);
        position += 1;
    }
    if end == total - 2 {
        out[position] = PageSlot::Page(total - 1);
        position += 1;
    } else if end < total - 1 {
        out[position] = PageSlot::Gap;
        position += 1;
    }
    out[position] = PageSlot::Page(total);
    out
}

#[cfg(test)]
mod tests {
    use super::{PageSlot, capacity, clamp_page, slots};

    fn pages(slots: &[PageSlot]) -> Vec<usize> {
        slots
            .iter()
            .filter_map(|slot| match slot {
                PageSlot::Page(page) => Some(*page),
                PageSlot::Gap | PageSlot::Empty => None,
            })
            .collect()
    }

    #[test]
    fn zero_and_one_page_are_single_clamped_pages() {
        for total in [0, 1] {
            let window = slots(5, total, 1);
            assert_eq!(window.len(), capacity(1));
            assert_eq!(pages(&window), [1]);
            assert_eq!(clamp_page(0, total), 1);
            assert_eq!(clamp_page(9, total), 1);
        }
    }

    #[test]
    fn small_totals_show_every_page_in_order() {
        for total in 1..=capacity(1) {
            let window = slots(total / 2 + 1, total, 1);
            assert_eq!(pages(&window), (1..=total).collect::<Vec<_>>());
            assert!(!window.contains(&PageSlot::Gap));
        }
    }

    #[test]
    fn windows_always_include_first_last_and_the_current_page() {
        let total = 40;
        for current in 1..=total {
            let window = slots(current, total, 2);
            let shown = pages(&window);
            assert_eq!(window.len(), capacity(2));
            assert_eq!(shown.first(), Some(&1));
            assert_eq!(shown.last(), Some(&total));
            assert!(
                shown.contains(&current),
                "current page {current} is visible"
            );
            let mut unique = shown.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique, shown, "no duplicate page numbers for {current}");
            assert!(
                shown.windows(2).all(|pair| pair[0] < pair[1]),
                "pages stay ascending for {current}: {shown:?}"
            );
        }
    }

    #[test]
    fn gaps_appear_only_where_pages_are_folded() {
        let window = slots(20, 40, 1);
        assert_eq!(window[0], PageSlot::Page(1));
        assert_eq!(window[1], PageSlot::Gap);
        assert_eq!(window[window.len() - 2], PageSlot::Gap);
        assert_eq!(window[window.len() - 1], PageSlot::Page(40));

        let window = slots(2, 40, 1);
        assert_eq!(
            window[1],
            PageSlot::Page(2),
            "a single folded page becomes a page instead of a gap"
        );
    }

    #[test]
    fn neighbours_avoid_gaps_when_one_page_would_be_folded() {
        let total = 40;
        let window = slots(3, total, 1);
        assert_eq!(window[0], PageSlot::Page(1));
        assert_eq!(
            window[1],
            PageSlot::Page(2),
            "page 2 fills the leading slot"
        );
        assert_eq!(
            window.iter().filter(|slot| **slot == PageSlot::Gap).count(),
            1,
            "only the far side keeps a gap"
        );

        let window = slots(total - 2, total, 1);
        let shown = pages(&window);
        assert_eq!(shown.first(), Some(&1));
        assert!(shown.contains(&(total - 1)));
        assert!(shown.contains(&total));
        assert_eq!(
            window.iter().filter(|slot| **slot == PageSlot::Gap).count(),
            1,
            "the trailing neighbour becomes a page, not a gap"
        );
    }

    #[test]
    fn out_of_range_current_values_clamp_before_window_selection() {
        assert_eq!(pages(&slots(0, 10, 1)), pages(&slots(1, 10, 1)));
        assert_eq!(pages(&slots(99, 10, 1)), pages(&slots(10, 10, 1)));
    }

    #[test]
    fn zero_siblings_render_a_compact_window() {
        let window = slots(20, 40, 0);
        assert_eq!(window.len(), capacity(0));
        let shown = pages(&window);
        assert!(shown.contains(&20));
        assert_eq!(shown.first(), Some(&1));
        assert_eq!(shown.last(), Some(&40));
    }
}
