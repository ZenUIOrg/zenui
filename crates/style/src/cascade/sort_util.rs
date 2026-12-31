//! 非泛型共享排序与小表归并工具：收敛单态化 `core::slice::sort` 与单点 `BTreeMap` 实例。

use std::sync::Arc;

use super::CascadeKey;
use super::property::CustomPropId;

/// 对 `f64` 切片按 IEEE 754 `total_cmp` 原地升序排序（小切片走插入排序，大切片共享唯一非泛型实例）。
#[inline(never)]
pub(crate) fn sort_f64s(slice: &mut [f64]) {
    if slice.len() <= 16 {
        for i in 1..slice.len() {
            let item = slice[i];
            let mut j = i;
            while j > 0 && slice[j - 1].total_cmp(&item).is_gt() {
                slice[j] = slice[j - 1];
                j -= 1;
            }
            slice[j] = item;
        }
        return;
    }
    slice.sort_unstable_by(f64::total_cmp);
}

/// 按 `(CascadeKey, original_index)` 稳定排序（小切片走插入排序，大切片共享唯一非泛型实例）。
#[inline(never)]
pub(crate) fn sort_cascade_key_pairs(pairs: &mut [(CascadeKey, usize)]) {
    if pairs.len() <= 16 {
        for i in 1..pairs.len() {
            let item = pairs[i];
            let mut j = i;
            while j > 0 && pairs[j - 1] > item {
                pairs[j] = pairs[j - 1];
                j -= 1;
            }
            pairs[j] = item;
        }
        return;
    }
    pairs.sort_unstable();
}

/// 按 [`CascadeKey`] 稳定升序返回切片下标列表（16 项以内零临时堆分配，复用唯一非泛型排序器）。
pub(crate) fn sorted_indices_by_cascade_key<T>(
    slice: &[T],
    key_of: fn(&T) -> CascadeKey,
) -> Vec<usize> {
    let n = slice.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![0];
    }
    if n <= 16 {
        let mut buf = [(key_of(&slice[0]), 0usize); 16];
        for (i, item) in slice.iter().enumerate().skip(1) {
            buf[i] = (key_of(item), i);
        }
        sort_cascade_key_pairs(&mut buf[..n]);
        let mut out = Vec::with_capacity(n);
        for &(_, idx) in &buf[..n] {
            out.push(idx);
        }
        return out;
    }
    let mut pairs: Vec<(CascadeKey, usize)> = slice
        .iter()
        .enumerate()
        .map(|(i, item)| (key_of(item), i))
        .collect();
    sort_cascade_key_pairs(&mut pairs);
    pairs.into_iter().map(|(_, idx)| idx).collect()
}

/// 将 `(CustomPropId, Arc<str>)` 列表按 ID 升序归并去重（同 ID 后项覆写前项），替代一次性 `BTreeMap`。
#[inline(never)]
pub(crate) fn sort_and_dedup_theme_defaults(
    mut entries: Vec<(CustomPropId, Arc<str>)>,
) -> Arc<[(CustomPropId, Arc<str>)]> {
    if entries.len() <= 1 {
        return Arc::from(entries);
    }
    // 使用稳定排序保持同 ID 后项在后，随后正向就地覆写压缩，严格等价于 `BTreeMap::insert`。
    let mut indexed: Vec<(CustomPropId, usize, Arc<str>)> = entries
        .drain(..)
        .enumerate()
        .map(|(i, (id, v))| (id, i, v))
        .collect();
    indexed.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut out: Vec<(CustomPropId, Arc<str>)> = Vec::with_capacity(indexed.len());
    for (id, _, val) in indexed {
        if let Some(last) = out.last_mut()
            && last.0 == id
        {
            last.1 = val;
        } else {
            out.push((id, val));
        }
    }
    Arc::from(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cascade::{CascadeSpecificity, Importance, Origin};

    #[test]
    fn sort_and_dedup_theme_defaults_sorts_by_id_and_keeps_last_duplicate() {
        let a = CustomPropId::intern("--z-sort-util-a").expect("a");
        let b = CustomPropId::intern("--z-sort-util-b").expect("b");
        let c = CustomPropId::intern("--z-sort-util-c").expect("c");
        let result = sort_and_dedup_theme_defaults(vec![
            (c, Arc::from("c1")),
            (a, Arc::from("a1")),
            (b, Arc::from("b1")),
            (a, Arc::from("a2")),
            (c, Arc::from("c2")),
            (a, Arc::from("a3")),
        ]);
        let mut expected = vec![
            (a, Arc::<str>::from("a3")),
            (b, Arc::<str>::from("b1")),
            (c, Arc::<str>::from("c2")),
        ];
        expected.sort_by_key(|(id, _)| *id);
        assert_eq!(&*result, expected.as_slice());
    }

    #[test]
    fn sorted_indices_by_cascade_key_is_stable_across_small_and_large_slices() {
        for n in [0usize, 1, 5, 16, 17, 40] {
            let items: Vec<(CascadeKey, usize)> = (0..n)
                .map(|i| {
                    let key = CascadeKey::new(
                        Origin::Utilities,
                        Importance::Normal,
                        0,
                        CascadeSpecificity::new(0, (i % 4) as u16, 0),
                        0,
                        (i % 3) as u32,
                        0,
                    );
                    (key, i)
                })
                .collect();
            let got = sorted_indices_by_cascade_key(&items, |x| x.0);
            let mut expected: Vec<usize> = (0..n).collect();
            expected.sort_by_key(|&i| items[i].0);
            assert_eq!(got, expected, "mismatch for n={n}");
        }
    }
}
