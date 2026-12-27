//! 滑块纯数学与多 thumb 边界单元测试。

use zenui_view::{Key, Point};

use super::model::{
    SliderRange, bounds_between, format_default_value, fraction_along, key_target, move_thumb,
    normalize_values, percent_of, thumb_bounds, thumb_for_direction, thumb_for_press, value_at,
};

#[test]
fn range_snapping_and_normalization_eliminate_float_drift_and_neg_zero() {
    let range = SliderRange {
        min: -1.0,
        max: 1.0,
        step: 0.1,
        large_step: 0.5,
        min_steps_between_thumbs: 0,
    };
    assert!(range.is_valid());
    let snapped = range.snap(-0.0);
    assert!(snapped == 0.0 && snapped.is_sign_positive());
    assert_eq!(range.snap(0.30000000000000004), 0.3);
    assert_eq!(format_default_value(0.3, range), "0.3");
    assert_eq!(format_default_value(40.0, SliderRange::default()), "40");

    // 十进制网格端点不被 IEEE-754 除法下溢吞掉（0.3 / 0.1 == 2.9999999999999996）。
    let dec = SliderRange {
        min: 0.0,
        max: 0.3,
        step: 0.1,
        large_step: 0.2,
        min_steps_between_thumbs: 0,
    };
    assert_eq!(dec.max_on_grid(), 0.3);
    assert_eq!(dec.snap(0.3), 0.3);

    let dec7 = SliderRange {
        min: 0.0,
        max: 0.7,
        step: 0.1,
        large_step: 0.2,
        min_steps_between_thumbs: 0,
    };
    assert_eq!(dec7.max_on_grid(), 0.7);
    assert_eq!(dec7.snap(0.7), 0.7);

    // min 拥有比 step 更多小数位时不把 min 错舍入（min=0.25, step=0.5）。
    let offset = SliderRange {
        min: 0.25,
        max: 2.0,
        step: 0.5,
        large_step: 1.0,
        min_steps_between_thumbs: 0,
    };
    assert_eq!(offset.snap(0.25), 0.25);
    assert_eq!(offset.snap(0.75), 0.75);
    assert_eq!(offset.max_on_grid(), 1.75);
    assert_eq!(format_default_value(0.25, offset), "0.25");

    // 小数 gap 的 bounds_between 不泄露 0.30000000000000004 尾差。
    let dec_gap = SliderRange {
        min: 0.0,
        max: 1.0,
        step: 0.1,
        large_step: 0.5,
        min_steps_between_thumbs: 2,
    };
    assert_eq!(bounds_between(Some(0.1), Some(0.9), dec_gap), (0.3, 0.7));

    // 非法范围（min > max 或 NaN）永不 panic，供挂载期返回 MountError。
    let invalid = SliderRange {
        min: 10.0,
        max: 0.0,
        step: 1.0,
        large_step: 10.0,
        min_steps_between_thumbs: 0,
    };
    assert!(!invalid.is_valid());
    assert!(!invalid.can_fit_thumbs(1));
    assert_eq!(invalid.max_on_grid(), 10.0);
    assert_eq!(invalid.snap(5.0), 10.0);
    assert_eq!(normalize_values(&[5.0], invalid), vec![10.0]);
    assert_eq!(bounds_between(None, None, invalid), (10.0, 10.0));

    let normalized = normalize_values(
        &[9.0, 2.0],
        SliderRange {
            min: 0.0,
            max: 10.0,
            step: 3.0,
            large_step: 6.0,
            min_steps_between_thumbs: 0,
        },
    );
    assert_eq!(normalized, vec![3.0, 9.0]);
    assert_eq!(normalize_values(&[], range), vec![-1.0]);
}

#[test]
fn normalize_values_enforces_min_steps_between_thumbs_and_keeps_bounds_consistent() {
    let range = SliderRange {
        min: 0.0,
        max: 100.0,
        step: 10.0,
        large_step: 20.0,
        min_steps_between_thumbs: 2, // gap = 20
    };
    assert!(range.can_fit_thumbs(2));
    assert!(range.can_fit_thumbs(6));
    assert!(!range.can_fit_thumbs(7));

    // 初始值间距不足时自动推开到满足 gap，确保每个 thumb 均满足 min <= value <= max。
    let sep_low = normalize_values(&[0.0, 10.0], range);
    assert_eq!(sep_low, vec![0.0, 20.0]);
    let (lo0, hi0) = thumb_bounds(&sep_low, 0, range);
    let (lo1, hi1) = thumb_bounds(&sep_low, 1, range);
    assert!(lo0 <= sep_low[0] && sep_low[0] <= hi0);
    assert!(lo1 <= sep_low[1] && sep_low[1] <= hi1);

    let sep_high = normalize_values(&[90.0, 100.0], range);
    assert_eq!(sep_high, vec![80.0, 100.0]);

    let sep_mid = normalize_values(&[50.0, 50.0], range);
    assert_eq!(sep_mid, vec![50.0, 70.0]);

    // 不可行间距配置：bounds_between 与 thumb_bounds 绝不反转越过相邻 thumb。
    let tight = SliderRange {
        min: 0.0,
        max: 10.0,
        step: 10.0,
        large_step: 10.0,
        min_steps_between_thumbs: 2,
    };
    assert!(!tight.can_fit_thumbs(2));
    assert_eq!(thumb_bounds(&[0.0, 10.0], 0, tight), (0.0, 0.0));
    assert_eq!(thumb_bounds(&[0.0, 10.0], 1, tight), (10.0, 10.0));
}

#[test]
fn multi_thumb_bounds_enforce_min_steps_and_prevent_crossing() {
    let range = SliderRange {
        min: 0.0,
        max: 100.0,
        step: 5.0,
        large_step: 20.0,
        min_steps_between_thumbs: 2, // 最小间距 10
    };
    let vals = vec![20.0, 50.0, 80.0];
    assert_eq!(bounds_between(None, Some(50.0), range), (0.0, 40.0));
    assert_eq!(bounds_between(Some(20.0), Some(80.0), range), (30.0, 70.0));
    assert_eq!(bounds_between(Some(50.0), None, range), (60.0, 100.0));

    // 尝试把第 0 个 thumb 拖到 60，应被夹在 40（与第 1 个 thumb 保持 10 间距）。
    assert_eq!(
        move_thumb(&vals, 0, 60.0, range),
        Some(vec![40.0, 50.0, 80.0])
    );
    // 尝试把中间 thumb 拖到 20，应被夹在 30。
    assert_eq!(
        move_thumb(&vals, 1, 20.0, range),
        Some(vec![20.0, 30.0, 80.0])
    );
}

#[test]
fn stacked_thumbs_resolve_by_press_side_or_first_drag_direction() {
    let vals = vec![50.0, 50.0];
    assert_eq!(thumb_for_press(&vals, 30.0), (Some(0), vec![0, 1]));
    assert_eq!(thumb_for_press(&vals, 70.0), (Some(1), vec![0, 1]));
    assert_eq!(thumb_for_press(&vals, 50.0), (None, vec![0, 1]));
    assert_eq!(thumb_for_direction(&[0, 1], -1.0), Some(0));
    assert_eq!(thumb_for_direction(&[0, 1], 1.0), Some(1));
}

#[test]
fn keyboard_and_geometry_respect_rtl_and_vertical_axes() {
    let range = SliderRange::default();
    let vals = vec![20.0, 80.0];
    // LTR 右箭头递增，RTL 右箭头递减。
    assert_eq!(
        key_target(Key::ArrowRight, false, false, false, &vals, 0, range),
        Some(21.0)
    );
    assert_eq!(
        key_target(Key::ArrowRight, false, false, true, &vals, 0, range),
        Some(19.0)
    );
    // Shift+Arrow 走 large_step。
    assert_eq!(
        key_target(Key::ArrowUp, true, true, false, &vals, 0, range),
        Some(30.0)
    );
    // Home/End 落在该 thumb 的邻居边界。
    assert_eq!(
        key_target(Key::End, false, false, false, &vals, 0, range),
        Some(80.0)
    );
    assert_eq!(
        key_target(Key::Home, false, false, false, &vals, 1, range),
        Some(20.0)
    );

    // 百分比与轨道比例映射（LTR / RTL / Vertical）。
    assert_eq!(percent_of(25.0, range), 25.0);
    assert!(
        (fraction_along(
            Point::new(25.0, 5.0),
            Point::new(0.0, 0.0),
            (100.0, 10.0),
            false,
            false
        ) - 0.25)
            .abs()
            < 1e-6
    );
    assert!(
        (fraction_along(
            Point::new(25.0, 5.0),
            Point::new(0.0, 0.0),
            (100.0, 10.0),
            false,
            true
        ) - 0.75)
            .abs()
            < 1e-6
    );
    assert!(
        (fraction_along(
            Point::new(5.0, 25.0),
            Point::new(0.0, 0.0),
            (10.0, 100.0),
            true,
            false
        ) - 0.75)
            .abs()
            < 1e-6
    );
    assert_eq!(value_at(0.5, range), 50.0);
}

#[test]
fn high_precision_huge_span_and_irrational_step_grid_invariants() {
    // 1. 超过 10 位小数的步长与下限不得被截断到 0 或产出 value < min。
    let tiny = SliderRange {
        min: 1e-12,
        max: 1e-11,
        step: 1e-12,
        large_step: 5e-12,
        min_steps_between_thumbs: 0,
    };
    assert!(tiny.is_valid());
    assert_eq!(tiny.snap(tiny.min), 1e-12);
    assert_eq!(tiny.snap(5e-12), 5e-12);
    assert_eq!(tiny.max_on_grid(), 1e-11);
    assert_eq!(format_default_value(1e-12, tiny), "0.000000000001");

    let tiny_min = SliderRange {
        min: 1e-12,
        max: 1.0,
        step: 1.0,
        large_step: 1.0,
        min_steps_between_thumbs: 0,
    };
    assert_eq!(tiny_min.snap(tiny_min.min), 1e-12);
    assert!(tiny_min.snap(tiny_min.min) >= tiny_min.min);
    assert_eq!(tiny_min.max_on_grid(), 1e-12);

    let tiny_step = SliderRange {
        min: 0.0,
        max: 1.0,
        step: 1e-12,
        large_step: 1e-11,
        min_steps_between_thumbs: 0,
    };
    assert_eq!(tiny_step.snap(1e-12), 1e-12);
    assert_eq!(tiny_step.max_on_grid(), 1.0);

    // 2. 超大步数区间（1e9 / 0.1 == 1e10）不受绝对 +1e-9 ULP 下溢影响。
    let huge = SliderRange {
        min: 0.0,
        max: 1e9,
        step: 0.1,
        large_step: 10.0,
        min_steps_between_thumbs: 1,
    };
    assert_eq!(huge.max_on_grid(), 1e9);
    assert_eq!(huge.snap(1e9), 1e9);
    assert!(huge.can_fit_thumbs(2));

    // 3. 非整除边界（0.2999999999 step 0.1）绝不越过 max。
    let below_three = SliderRange {
        min: 0.0,
        max: 0.299_999_999_9,
        step: 0.1,
        large_step: 0.2,
        min_steps_between_thumbs: 0,
    };
    assert_eq!(below_three.max_on_grid(), 0.2);
    assert!(below_three.max_on_grid() <= below_three.max);

    // 4. 非有限十进制分数（1/3）不被错误截断且始终满足 min <= snap(raw) <= max_on_grid <= max。
    let third_min = SliderRange {
        min: 1.0 / 3.0,
        max: 2.0,
        step: 1.0,
        large_step: 1.0,
        min_steps_between_thumbs: 0,
    };
    assert_eq!(third_min.snap(third_min.min), third_min.min);
    assert!(third_min.max_on_grid() <= third_min.max);

    let third_step = SliderRange {
        min: 0.0,
        max: 1.0,
        step: 1.0 / 3.0,
        large_step: 1.0 / 3.0,
        min_steps_between_thumbs: 0,
    };
    for raw in [-1.0, 0.0, 0.2, 0.5, 0.8, 1.0, 2.0] {
        let s = third_step.snap(raw);
        assert!(s >= third_step.min && s <= third_step.max_on_grid());
        assert!(third_step.max_on_grid() <= third_step.max);
    }

    // 5. 不可行动态多值（超出 can_fit_thumbs）时每个 thumb 仍严格满足 lower <= value <= upper。
    let crowded = SliderRange {
        min: 0.0,
        max: 100.0,
        step: 10.0,
        large_step: 20.0,
        min_steps_between_thumbs: 3,
    };
    assert!(!crowded.can_fit_thumbs(5));
    let vals = normalize_values(&[60.0, 70.0, 80.0, 90.0, 100.0], crowded);
    for (idx, &v) in vals.iter().enumerate() {
        let (lo, hi) = thumb_bounds(&vals, idx, crowded);
        assert!(
            lo <= v && v <= hi && lo >= crowded.min && hi <= crowded.max_on_grid(),
            "thumb {idx} violates bounds: value={v}, bounds=({lo}, {hi})"
        );
    }

    // 6. 非有限值保护：+∞ 夹取到 max_on_grid，-∞ 与 NaN 退回 min。
    let finite_r = SliderRange {
        min: 10.0,
        max: 90.0,
        step: 5.0,
        large_step: 20.0,
        min_steps_between_thumbs: 0,
    };
    assert_eq!(finite_r.snap(f64::INFINITY), 90.0);
    assert_eq!(finite_r.snap(f64::NEG_INFINITY), 10.0);
    assert_eq!(finite_r.snap(f64::NAN), 10.0);

    // 7. 极端合法区间（(max - min) / step 溢出为 +∞）走连续回退而不塌缩到 min。
    let extreme = SliderRange {
        min: 0.0,
        max: 1e300,
        step: 1e-100,
        large_step: 1e299,
        min_steps_between_thumbs: 1,
    };
    assert!(extreme.is_valid());
    assert_eq!(extreme.max_on_grid(), 1e300);
    assert_eq!(extreme.snap(5e299), 5e299);
    assert!(extreme.can_fit_thumbs(2));
}
