//! 聚焦编辑器的快捷键策略。
//!
//! 这是宿主与文本编辑之间的唯一策略 seam：只有聚焦的可编辑输入、按下 Ctrl、
//! 且没有进行中的 IME 组合时才返回动作。Ctrl+A 接到全选，Ctrl+Z/Y 接到
//! runtime 的 undo/redo，Ctrl+C/X/V 接到宿主的剪贴板读写；X 只在写入成功后
//! 删除选区，避免这些按键落入普通字符编辑。

use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_A, VK_C, VK_V, VK_X, VK_Y, VK_Z,
};

/// 聚焦编辑器上的保留快捷键动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditorAction {
    /// 撤销聚焦输入的最近一次编辑。
    Undo,
    /// 重做聚焦输入最近撤销的编辑。
    Redo,
    /// 剪切选区。
    Cut,
    /// 复制选区。
    Copy,
    /// 用剪贴板内容替换选区或插入 caret。
    Paste,
    /// 全选聚焦输入。
    SelectAll,
}

/// 聚焦输入的菜单快捷键遮蔽策略。
///
/// 调用方已确认存在聚焦输入或进行中的 IME 组合。组合消费所有按键；其余情况下，
/// 聚焦输入的保留编辑键继续走编辑器路径，而不进入 `TranslateAccelerator`。
pub(crate) fn accelerator_is_shadowed(
    key: VIRTUAL_KEY,
    control: bool,
    shift: bool,
    composing: bool,
) -> bool {
    composing || editor_shortcut(key, control, shift, true, false).is_some()
}

/// 决定一个按键是否属于聚焦编辑器的保留快捷键。
///
/// 没有焦点、未按 Ctrl 或正在组合时返回 `None`，按键继续走原有路径：组合
/// 优先让 IME 消费，没有焦点时不吞掉任何编辑快捷键。`Ctrl+Shift+Z` 映射到
/// [`EditorAction::Redo`]，与 Windows/跨平台编辑器约定一致。
pub(crate) fn editor_shortcut(
    key: VIRTUAL_KEY,
    control: bool,
    shift: bool,
    focused: bool,
    composing: bool,
) -> Option<EditorAction> {
    if !control || !focused || composing {
        return None;
    }
    if key == VK_Z {
        Some(if shift {
            EditorAction::Redo
        } else {
            EditorAction::Undo
        })
    } else if key == VK_Y && !shift {
        Some(EditorAction::Redo)
    } else if key == VK_X && !shift {
        Some(EditorAction::Cut)
    } else if key == VK_C && !shift {
        Some(EditorAction::Copy)
    } else if key == VK_V && !shift {
        Some(EditorAction::Paste)
    } else if key == VK_A && !shift {
        Some(EditorAction::SelectAll)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LEFT, VK_S};

    use super::*;

    #[test]
    fn each_reserved_letter_maps_to_its_action() {
        for (key, shift, action) in [
            (VK_Z, false, EditorAction::Undo),
            (VK_Z, true, EditorAction::Redo),
            (VK_Y, false, EditorAction::Redo),
            (VK_X, false, EditorAction::Cut),
            (VK_C, false, EditorAction::Copy),
            (VK_V, false, EditorAction::Paste),
            (VK_A, false, EditorAction::SelectAll),
        ] {
            assert_eq!(editor_shortcut(key, true, shift, true, false), Some(action));
        }
    }

    #[test]
    fn control_and_focus_are_both_required() {
        assert_eq!(editor_shortcut(VK_C, false, false, true, false), None);
        assert_eq!(editor_shortcut(VK_C, true, false, false, false), None);
        assert_eq!(editor_shortcut(VK_C, false, false, false, false), None);
    }

    #[test]
    fn a_composition_wins_over_every_reserved_key() {
        for key in [VK_Z, VK_Y, VK_X, VK_C, VK_V, VK_A] {
            assert_eq!(
                editor_shortcut(key, true, false, true, true),
                None,
                "the IME consumes the key during composition"
            );
        }
    }

    #[test]
    fn unrelated_keys_and_modified_navigation_are_not_shortcuts() {
        assert_eq!(editor_shortcut(VK_LEFT, true, false, true, false), None);
    }

    #[test]
    fn accelerators_yield_to_a_composition_or_reserved_editor_key() {
        assert!(accelerator_is_shadowed(VK_S, true, false, true));
        assert!(accelerator_is_shadowed(VK_A, true, false, false));
        assert!(accelerator_is_shadowed(VK_Z, true, false, false));
        assert!(accelerator_is_shadowed(VK_Z, true, true, false));
        assert!(!accelerator_is_shadowed(VK_S, true, false, false));
        assert!(!accelerator_is_shadowed(VK_A, false, false, false));
        for key in [VK_C, VK_V, VK_X, VK_Y, VK_A] {
            assert!(
                !accelerator_is_shadowed(key, true, true, false),
                "Ctrl+Shift+{key:?} is not an editor shortcut and must reach menu accelerators"
            );
        }
    }
}
