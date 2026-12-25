//! 展示组件的取值归一与文本派生契约。

use super::avatar::initials_of;
use super::progress::{clamp_progress, percent_of};

#[test]
fn progress_values_clamp_and_non_finite_values_become_zero() {
    assert_eq!(clamp_progress(-1.0, 100.0), 0.0);
    assert_eq!(clamp_progress(101.0, 100.0), 100.0);
    assert_eq!(clamp_progress(42.0, 100.0), 42.0);
    assert_eq!(
        clamp_progress(f64::NAN, 100.0),
        0.0,
        "NaN is not a progress value"
    );
    assert_eq!(clamp_progress(f64::INFINITY, 100.0), 0.0);
    assert_eq!(percent_of(50.0, 200.0), 25.0);
    assert_eq!(percent_of(-5.0, 100.0), 0.0);
    assert_eq!(percent_of(500.0, 100.0), 100.0);
}

#[test]
fn initials_use_the_first_and_last_word_and_uppercase_unicode() {
    assert_eq!(initials_of("Ada Lovelace"), "AL");
    assert_eq!(initials_of("grace brewster hopper"), "GH");
    assert_eq!(initials_of("grace"), "G");
    assert_eq!(initials_of("张 伟"), "张伟");
    assert_eq!(initials_of("élodie durand"), "ÉD");
    assert_eq!(initials_of("   "), "");
}
