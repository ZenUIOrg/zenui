//! 场景构建相对已应用帧产出的保守脏矩形集合（ADR-0042）。
//!
//! damage 是 renderer 与宿主之间的内部 seam：它不进入快照或
//! `PresentationDelta`，也不供 UIA 使用。矩形按逻辑像素表达、裁剪到
//! viewport，并保持两两不相交；合并只扩大覆盖范围，因此任意 damage 都是
//! 画面变化的保守超集。过大的 damage 只损失性能，不损失正确性。

use crate::layout::geometry::{Rect, Viewport, intersects};

/// 一次场景构建相对已应用帧的脏矩形集合。
///
/// 空集合表示画面不需要任何重绘工作：不重建绘制记录，也不请求重绘。
/// `full` 标记整客户区回退；回退集合同样只包含一个覆盖 viewport 的矩形，
/// 因此宿主与计数不需要额外分支。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Damage {
    rects: Vec<Rect>,
    full: bool,
}

impl Damage {
    /// 空集合：画面没有任何变化。
    pub const fn none() -> Self {
        Self {
            rects: Vec::new(),
            full: false,
        }
    }

    /// 整个客户区回退；viewport 为零尺寸时集合为空。
    #[must_use]
    pub fn full(viewport: Viewport) -> Self {
        let mut damage = Self {
            rects: Vec::new(),
            full: true,
        };
        damage.push(
            &Rect::new(0.0, 0.0, viewport.width(), viewport.height()),
            viewport,
        );
        damage
    }

    /// 是否没有需要重绘的区域。
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    /// 是否由整客户区回退产出。
    pub const fn is_full(&self) -> bool {
        self.full
    }

    /// 已裁剪、合并后的矩形；两两不相交，顺序不承诺。
    pub fn rects(&self) -> &[Rect] {
        &self.rects
    }

    /// 所有矩形的包围盒；宿主用它标记一块系统更新区域。空集合返回 `None`。
    pub fn bounds(&self) -> Option<Rect> {
        let mut rects = self.rects.iter();
        let first = *rects.next()?;
        let mut left = first.x;
        let mut top = first.y;
        let mut right = first.right();
        let mut bottom = first.bottom();
        for rect in rects {
            left = left.min(rect.x);
            top = top.min(rect.y);
            right = right.max(rect.right());
            bottom = bottom.max(rect.bottom());
        }
        Some(Rect::new(left, top, right - left, bottom - top))
    }

    /// 矩形并集的面积（逻辑 px²）；矩形不相交，因此直接求和。
    ///
    /// 结果饱和到 `u64`，与 ADR-0042 的计数口径一致。
    pub fn area(&self) -> u64 {
        let mut total = 0.0_f64;
        for rect in &self.rects {
            total += f64::from(rect.width) * f64::from(rect.height);
        }
        total.round().clamp(0.0, u64::MAX as f64) as u64
    }

    /// 是否存在与 `rect` 有正面积交集的部分。
    pub fn intersects(&self, rect: Rect) -> bool {
        self.rects.iter().any(|damage| intersects(*damage, rect))
    }

    /// 加入一个矩形：裁剪到 viewport，丢掉退化矩形，并与相交矩形合并。
    ///
    /// 合并可能把包围盒扩大到矩形之间的空隙；这是允许的保守超集。
    pub(crate) fn push(&mut self, rect: &Rect, viewport: Viewport) {
        let clip = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
        let Some(mut merged) = clip_rect(*rect, clip) else {
            return;
        };
        loop {
            let mut removed = false;
            let mut index = 0;
            while index < self.rects.len() {
                if intersects(self.rects[index], merged) {
                    merged = union(self.rects.swap_remove(index), merged);
                    removed = true;
                } else {
                    index += 1;
                }
            }
            if !removed {
                break;
            }
        }
        self.rects.push(merged);
    }

    /// 加入平移后的内容坐标矩形；`offset` 是场景已应用滚动偏移。
    pub(crate) fn push_translated(&mut self, rect: &Rect, offset: i32, viewport: Viewport) {
        self.push(&translated(*rect, offset), viewport);
    }

    /// 并入另一个 damage；用于把 caret/滚动条等覆盖层差异与元素差异合在一起。
    pub(crate) fn absorb(&mut self, other: &Self, viewport: Viewport) {
        self.full |= other.full;
        for rect in &other.rects {
            self.push(rect, viewport);
        }
    }
}

/// 内容坐标矩形平移成场景坐标：滚动偏移向负 y 平移。
pub(crate) fn translated(rect: Rect, offset: i32) -> Rect {
    Rect::new(rect.x, rect.y - offset as f32, rect.width, rect.height)
}

fn clip_rect(rect: Rect, clip: Rect) -> Option<Rect> {
    let left = rect.x.max(clip.x);
    let top = rect.y.max(clip.y);
    let right = rect.right().min(clip.right());
    let bottom = rect.bottom().min(clip.bottom());
    (right > left && bottom > top).then(|| Rect::new(left, top, right - left, bottom - top))
}

fn union(left: Rect, right: Rect) -> Rect {
    let x = left.x.min(right.x);
    let y = left.y.min(right.y);
    let end = left.right().max(right.right());
    let bottom = left.bottom().max(right.bottom());
    Rect::new(x, y, end - x, bottom - y)
}

#[cfg(test)]
mod tests {
    use super::Damage;
    use crate::layout::geometry::{Rect, Viewport};

    fn viewport() -> Viewport {
        Viewport::new(100.0, 100.0, 1.0).expect("viewport")
    }

    #[test]
    fn a_full_fallback_covers_the_viewport_and_saturates_area() {
        let damage = Damage::full(viewport());
        assert!(damage.is_full());
        assert!(!damage.is_empty());
        assert_eq!(damage.area(), 10_000);
        assert_eq!(damage.bounds(), Some(Rect::new(0.0, 0.0, 100.0, 100.0)));
        assert!(Damage::full(Viewport::new(0.0, 0.0, 1.0).expect("zero")).is_empty());
    }

    #[test]
    fn rects_are_clipped_merged_and_never_overlap() {
        let mut damage = Damage::none();
        damage.push(&Rect::new(-10.0, 10.0, 20.0, 20.0), viewport());
        damage.push(&Rect::new(5.0, 15.0, 20.0, 20.0), viewport());
        // 两个矩形相交，合并成一个包围盒；裁剪去掉了负坐标。
        assert_eq!(damage.rects(), &[Rect::new(0.0, 10.0, 25.0, 25.0)]);
        assert_eq!(damage.area(), 625);
        // 与视口外的矩形没有交集，也不是空集合。
        assert!(damage.intersects(Rect::new(10.0, 20.0, 1.0, 1.0)));
        assert!(!damage.intersects(Rect::new(50.0, 50.0, 10.0, 10.0)));
        // 完全在视口外或退化的矩形被忽略。
        damage.push(&Rect::new(200.0, 200.0, 10.0, 10.0), viewport());
        damage.push(&Rect::new(10.0, 10.0, 0.0, 0.0), viewport());
        assert_eq!(damage.rects().len(), 1);
    }

    #[test]
    fn disjoint_rects_sum_and_absorb_keeps_merging() {
        let mut left = Damage::none();
        left.push(&Rect::new(0.0, 0.0, 10.0, 10.0), viewport());
        let mut right = Damage::none();
        right.push(&Rect::new(50.0, 50.0, 10.0, 10.0), viewport());
        left.absorb(&right, viewport());
        assert_eq!(left.area(), 200);
        assert_eq!(left.rects().len(), 2);
        let full = Damage::full(viewport());
        left.absorb(&full, viewport());
        assert!(left.is_full());
        assert_eq!(left.area(), 10_000);
    }
}
