//! 中立契约的单元测试：只覆盖数据与消息，不调用操作系统。

use crate::{
    HostWindowId, ProviderError, SystemPreferences, TrayIcon, multiline_text, single_line_text,
};

#[test]
fn single_line_text_drops_controls_and_keeps_unicode() {
    assert_eq!(single_line_text("a\r\nb\0c\td"), "abcd");
    assert_eq!(single_line_text("你好🙂 x"), "你好🙂 x");
    assert_eq!(single_line_text("\r\n\t\0"), "");
}

#[test]
fn multiline_text_keeps_newlines_and_tabs_but_drops_other_controls() {
    assert_eq!(multiline_text("a\r\nb\0c\td"), "a\r\nbc\td");
    assert_eq!(multiline_text("你好🙂\n x"), "你好🙂\n x");
    assert_eq!(multiline_text("\r\n\t\0"), "\r\n\t");
}

#[test]
fn host_window_id_round_trips_the_raw_handle() {
    let anchor = HostWindowId::from_raw(0x1234_5678);
    assert_eq!(anchor.raw(), 0x1234_5678);
    assert_eq!(anchor, HostWindowId::from_raw(0x1234_5678));
    assert_ne!(anchor, HostWindowId::from_raw(0));
}

#[test]
fn tray_icon_downcasts_the_platform_payload() {
    let icon = TrayIcon::new(7u32);
    assert_eq!(icon.downcast_ref::<u32>(), Some(&7));
    assert!(icon.downcast_ref::<u64>().is_none());
    let cloned = icon.clone();
    assert_eq!(cloned.downcast_ref::<u32>(), Some(&7));
    assert_eq!(format!("{icon:?}"), "TrayIcon(..)");
}

#[test]
fn tray_icon_accepts_a_neutral_fake_payload() {
    let icon = TrayIcon::new(());
    assert!(icon.downcast_ref::<()>().is_some());
}

#[test]
fn provider_error_exposes_its_message() {
    let error = ProviderError::new("the shell refused");
    assert_eq!(error.message(), "the shell refused");
    assert_eq!(error.to_string(), "the shell refused");
}

#[test]
fn preferences_clamp_out_of_range_scale() {
    assert_eq!(
        SystemPreferences::new(true, 99),
        SystemPreferences::new(true, 100)
    );
    assert_eq!(
        SystemPreferences::new(true, 226),
        SystemPreferences::new(true, 100)
    );
    let preferences = SystemPreferences::new(true, 225);
    assert!(preferences.high_contrast());
    assert!(!preferences.reduced_motion());
    assert_eq!(preferences.text_scale_percent(), 225);
    assert!(
        SystemPreferences::new(false, 100)
            .with_reduced_motion(true)
            .reduced_motion()
    );
    assert_eq!(
        SystemPreferences::default(),
        SystemPreferences::new(false, 100)
    );
}
