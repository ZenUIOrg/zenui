//! 非泛型共享排序工具：收敛 `core::slice::sort` 单态化膨胀，同时保持 16 项以内零堆分配与精确稳定语义。

/// 将 IEEE 754 `f32` 无损映射为与 [`f32::total_cmp`] 严格保序的 `u32` 键（含 sNaN/qNaN 载荷区分）。
#[inline]
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) const fn f32_total_key(x: f32) -> u32 {
    let bits = x.to_bits();
    let mask = ((bits as i32) >> 31) as u32 | (1u32 << 31);
    bits ^ mask
}

/// 将 IEEE 754 `f64` 无损映射为与 [`f64::total_cmp`] 严格保序的 `u64` 键。
#[inline]
pub(crate) const fn f64_total_key(x: f64) -> u64 {
    let bits = x.to_bits();
    let mask = ((bits as i64) >> 63) as u64 | (1u64 << 63);
    bits ^ mask
}

/// 将有符号 `i32` 映射为严格保序的无符号 `u32` 键。
#[inline]
pub(crate) const fn i32_order_key(x: i32) -> u32 {
    (x as u32) ^ (1u32 << 31)
}

/// 将 `(i32, u32)` 复合键打包为保序 `u64`（高 32 位为有符号 `i32`，低 32 位为无符号 `u32`）。
#[inline]
pub(crate) const fn i32_u32_order_key(hi: i32, lo: u32) -> u64 {
    ((i32_order_key(hi) as u64) << 32) | (lo as u64)
}

/// 将两个 `f64` 打包为与 `a.total_cmp(&b)` 字典序严格一致的 `u128` 键。
#[inline]
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) const fn f64_pair_total_key(a: f64, b: f64) -> u128 {
    ((f64_total_key(a) as u128) << 64) | (f64_total_key(b) as u128)
}

/// 原地按 [`f64::total_cmp`] 升序排序（16 项以内走插入排序，大切片共享唯一非泛型实例）。
#[inline(never)]
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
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

/// 按 `u64::from(node)` 升序排序 [`taffy::NodeId`] 切片（收敛多处重复闭包的单态化实例）。
#[inline(never)]
pub(crate) fn sort_taffy_nodes(nodes: &mut [taffy::NodeId]) {
    if nodes.len() <= 16 {
        for i in 1..nodes.len() {
            let item = nodes[i];
            let key = u64::from(item);
            let mut j = i;
            while j > 0 && u64::from(nodes[j - 1]) > key {
                nodes[j] = nodes[j - 1];
                j -= 1;
            }
            nodes[j] = item;
        }
        return;
    }
    nodes.sort_unstable_by_key(|n| u64::from(*n));
}

#[inline(never)]
pub(crate) fn sort_u64_u32_pairs(pairs: &mut [(u64, u32)]) {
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

#[inline(never)]
pub(crate) fn sort_u128_u32_pairs(pairs: &mut [(u128, u32)]) {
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

/// 按排序后的 `pairs[dst].1 == src` 置换数组原地重排 `slice`（O(N) 轮换交换，零 `Clone`/`unsafe`）。
fn apply_u64_permutation<T>(slice: &mut [T], pairs: &mut [(u64, u32)]) {
    for i in 0..pairs.len() {
        let mut src = pairs[i].1;
        if src == u32::MAX || src as usize == i {
            pairs[i].1 = u32::MAX;
            continue;
        }
        let mut cur = i;
        while src as usize != i {
            slice.swap(cur, src as usize);
            pairs[cur].1 = u32::MAX;
            cur = src as usize;
            src = pairs[cur].1;
        }
        pairs[cur].1 = u32::MAX;
    }
}

fn apply_u128_permutation<T>(slice: &mut [T], pairs: &mut [(u128, u32)]) {
    for i in 0..pairs.len() {
        let mut src = pairs[i].1;
        if src == u32::MAX || src as usize == i {
            pairs[i].1 = u32::MAX;
            continue;
        }
        let mut cur = i;
        while src as usize != i {
            slice.swap(cur, src as usize);
            pairs[cur].1 = u32::MAX;
            cur = src as usize;
            src = pairs[cur].1;
        }
        pairs[cur].1 = u32::MAX;
    }
}

/// 按保序 `u64` 键对任意切片执行精确**稳定**排序（16 项以内零堆分配，所有调用点共享唯一非泛型排序器）。
pub(crate) fn sort_by_u64_key<T>(slice: &mut [T], mut key: impl FnMut(&T) -> u64) {
    let n = slice.len();
    if n <= 1 {
        return;
    }
    assert!(
        n < u32::MAX as usize,
        "slice length exceeds u32 permutation index limit"
    );
    if n <= 16 {
        let mut buf = [(0u64, 0u32); 16];
        for (i, item) in slice.iter().enumerate() {
            buf[i] = (key(item), i as u32);
        }
        sort_u64_u32_pairs(&mut buf[..n]);
        apply_u64_permutation(slice, &mut buf[..n]);
        return;
    }
    let mut pairs: Vec<(u64, u32)> = slice
        .iter()
        .enumerate()
        .map(|(i, item)| (key(item), i as u32))
        .collect();
    sort_u64_u32_pairs(&mut pairs);
    apply_u64_permutation(slice, &mut pairs);
}

/// 按保序 `u128` 复合键对任意切片执行精确**稳定**排序（16 项以内零堆分配，共享唯一非泛型排序器）。
pub(crate) fn sort_by_u128_key<T>(slice: &mut [T], mut key: impl FnMut(&T) -> u128) {
    let n = slice.len();
    if n <= 1 {
        return;
    }
    assert!(
        n < u32::MAX as usize,
        "slice length exceeds u32 permutation index limit"
    );
    if n <= 16 {
        let mut buf = [(0u128, 0u32); 16];
        for (i, item) in slice.iter().enumerate() {
            buf[i] = (key(item), i as u32);
        }
        sort_u128_u32_pairs(&mut buf[..n]);
        apply_u128_permutation(slice, &mut buf[..n]);
        return;
    }
    let mut pairs: Vec<(u128, u32)> = slice
        .iter()
        .enumerate()
        .map(|(i, item)| (key(item), i as u32))
        .collect();
    sort_u128_u32_pairs(&mut pairs);
    apply_u128_permutation(slice, &mut pairs);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f32_total_key_matches_total_cmp_across_special_values() {
        let samples = [
            f32::from_bits(0xffc0_0001),
            f32::from_bits(0xff80_0001),
            -f32::NAN,
            f32::NEG_INFINITY,
            -1e20,
            -1.0,
            -f32::MIN_POSITIVE,
            -f32::from_bits(1),
            -0.0,
            0.0,
            f32::from_bits(1),
            f32::MIN_POSITIVE,
            1.0,
            1e20,
            f32::INFINITY,
            f32::from_bits(0x7f80_0001),
            f32::from_bits(0x7fc0_0001),
            f32::NAN,
        ];
        for &a in &samples {
            for &b in &samples {
                assert_eq!(
                    f32_total_key(a).cmp(&f32_total_key(b)),
                    a.total_cmp(&b),
                    "mismatch for {a:?} ({:#x}) vs {b:?} ({:#x})",
                    a.to_bits(),
                    b.to_bits()
                );
            }
        }
    }

    #[test]
    fn f64_total_key_matches_total_cmp_across_special_values() {
        let samples = [
            f64::from_bits(0xfff8_0000_0000_0001),
            -f64::NAN,
            f64::NEG_INFINITY,
            -1e100,
            -1.0,
            -f64::MIN_POSITIVE,
            -f64::from_bits(1),
            -0.0,
            0.0,
            f64::from_bits(1),
            f64::MIN_POSITIVE,
            1.0,
            1e100,
            f64::INFINITY,
            f64::NAN,
            f64::from_bits(0x7ff8_0000_0000_0001),
        ];
        for &a in &samples {
            for &b in &samples {
                assert_eq!(
                    f64_total_key(a).cmp(&f64_total_key(b)),
                    a.total_cmp(&b),
                    "mismatch for {a:?} ({:#x}) vs {b:?} ({:#x})",
                    a.to_bits(),
                    b.to_bits()
                );
            }
        }
    }

    #[test]
    fn sort_by_u64_and_u128_preserve_exact_stability_for_small_and_large_slices() {
        for n in [0usize, 1, 2, 5, 16, 17, 64] {
            let mut items: Vec<(i32, usize)> =
                (0..n).map(|i| (((i as i32 * 7 + 3) % 5) - 2, i)).collect();
            let mut expected = items.clone();
            expected.sort_by_key(|&(k, _)| k);

            sort_by_u64_key(&mut items, |&(k, _)| u64::from(i32_order_key(k)));
            assert_eq!(items, expected, "u64 stable sort mismatch for n={n}");

            let mut pairs: Vec<(f64, f64, usize)> = (0..n)
                .map(|i| (((i % 4) as f64) - 1.5, ((i % 3) as f64) * 0.5, i))
                .collect();
            let mut exp_pairs = pairs.clone();
            exp_pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
            sort_by_u128_key(&mut pairs, |p| f64_pair_total_key(p.0, p.1));
            assert_eq!(pairs, exp_pairs, "u128 stable sort mismatch for n={n}");
        }
    }

    #[test]
    fn sort_f64s_matches_total_cmp_for_small_and_large_inputs() {
        for n in [0usize, 1, 2, 16, 17, 80] {
            let mut v: Vec<f64> = (0..n)
                .map(|i| {
                    if i % 7 == 0 {
                        -0.0
                    } else {
                        ((i * 13) % 19) as f64 - 9.0
                    }
                })
                .collect();
            let mut expected = v.clone();
            expected.sort_by(f64::total_cmp);
            sort_f64s(&mut v);
            assert!(
                v.iter()
                    .zip(&expected)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "sort_f64s mismatch for n={n}"
            );
        }
    }
}
