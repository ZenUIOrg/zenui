//! 组合/IME 与非可打印输入的边界：行为不吞掉编辑器输入。

use zenui_behavior::roving::{RovingConfig, RovingEvent};
use zenui_view::Key;

use super::support::{apply, items, start, text};

#[test]
fn character_keydowns_are_left_to_the_editor() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["Alpha", "Beta"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    for character in ['a', 'b', '中', '文'] {
        let out = apply(
            &behavior,
            &state,
            RovingEvent::Key(Key::Character(character)),
        );
        assert!(
            !out.changed,
            "a character keydown is not a navigation intent"
        );
        assert!(out.commands.is_empty());
        assert_eq!(out.state.typeahead_buffer(), "");
    }
}

#[test]
fn non_printable_keys_are_never_typeahead() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["Alpha", "Beta"]));
    let state = apply(&behavior, &state, RovingEvent::Focus(0)).state;

    for key in [
        Key::Enter,
        Key::Tab,
        Key::Space,
        Key::Escape,
        Key::Backspace,
        Key::Delete,
        Key::PageUp,
        Key::PageDown,
    ] {
        let out = apply(&behavior, &state, RovingEvent::Key(key));
        assert!(!out.changed, "{key:?} belongs to another behavior");
        assert!(out.commands.is_empty());
        assert_eq!(out.state.typeahead_buffer(), "");
    }
}

#[test]
fn committed_composition_text_is_matched_only_after_commit() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["中文", "日本語"]));

    // preedit 不进入行为：组合阶段的按键只是普通字符键，被忽略。
    let out = apply(&behavior, &state, RovingEvent::Key(Key::Character('に')));
    assert!(!out.changed);
    assert_eq!(out.state.typeahead_buffer(), "");

    // compositionend 提交的文本作为一段查询进入。
    let out = apply(&behavior, &out.state, text("日本", 0));
    assert_eq!(out.state.active(), Some(1));
    assert_eq!(out.state.typeahead_buffer(), "日本");
}

#[test]
fn control_text_and_empty_text_are_ignored() {
    let (behavior, state) = start(RovingConfig::horizontal(), items(&["Alpha", "Beta"]));

    for candidate in ["", "\n", "\t", "a\nb", "\u{7}"] {
        let out = apply(&behavior, &state, text(candidate, 0));
        assert!(!out.changed, "{candidate:?} is not printable text");
        assert!(out.commands.is_empty());
        assert_eq!(out.state.typeahead_buffer(), "");
    }
}
