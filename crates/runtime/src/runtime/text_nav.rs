//! runtime `text_nav` 子模块。
//!
//! 文本输入的 L4 导航默认：单行编辑器在本模块完成字符与文档端点移动；
//! 多行编辑器的视觉行导航目标由宿主按场景 caret 几何算好，经 keydown 意图
//! 的 `caret` 提示传入，本模块只负责落到编辑器状态。Enter 的多行默认
//! （插入换行而不是提交表单）也在这里。

use super::*;

impl State {
    /// 文本输入的 L4 caret/selection 默认；返回是否改变本地编辑状态。
    ///
    /// 单行编辑器保留字符移动与文档首尾语义。多行编辑器的 Home/End 由宿主
    /// 按视觉行端点给出目标；Ctrl+Home/End 不需要几何，两端直接落到文档首尾。
    /// Up/Down/PageUp/PageDown 在多行模式下只接受宿主给出的视觉目标，没有
    /// 目标时不移动（单行编辑器保持既有行为：这些键不编辑文本）。
    pub(super) fn move_text_caret(
        &mut self,
        element: usize,
        key: Key,
        shift: bool,
        control: bool,
        hint: TextKeyHint,
    ) -> bool {
        let LocalState::TextInput(editor) = self.element_local_mut(element) else {
            return false;
        };
        let multiline = editor.config.multiline;
        let length = editor.value.chars().count();
        let caret = editor.caret.min(length);
        let anchor = editor.anchor.min(length);
        let selection = editor
            .selection
            .filter(|(start, end)| start != end)
            .map(|(start, end)| (start.min(length), end.min(length)));
        // 行导航目标：多行模式的行首尾/上下页来自宿主；控制键文档端点与
        // 单行端点不需要几何。
        let line_target = match key {
            Key::Home => Some(if multiline && !control {
                match hint.caret() {
                    Some(target) => target.min(length),
                    None => return false,
                }
            } else {
                0
            }),
            Key::End => Some(if multiline && !control {
                match hint.caret() {
                    Some(target) => target.min(length),
                    None => return false,
                }
            } else {
                length
            }),
            Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown if multiline => {
                match hint.caret() {
                    Some(target) => Some(target.min(length)),
                    None => return false,
                }
            }
            _ => None,
        };
        let (caret, anchor, selection) = match line_target {
            Some(target) => {
                if shift {
                    (
                        target,
                        anchor,
                        Some((anchor.min(target), anchor.max(target))),
                    )
                } else {
                    (target, target, None)
                }
            }
            None => match key {
                Key::ArrowLeft => match (shift, selection) {
                    (false, Some((start, _))) => (start, start, None),
                    _ => {
                        // Ctrl 的词目标由宿主按已提交场景的分词语料给出；
                        // 没有提示时退回一个 grapheme，不切开代理对或 ZWJ。
                        let next = if control {
                            hint.caret()
                                .map(|target| target.min(length))
                                .unwrap_or_else(|| text_edit::grapheme_before(&editor.value, caret))
                        } else {
                            text_edit::grapheme_before(&editor.value, caret)
                        };
                        if shift {
                            (next, anchor, Some((anchor.min(next), anchor.max(next))))
                        } else {
                            (next, next, None)
                        }
                    }
                },
                Key::ArrowRight => match (shift, selection) {
                    (false, Some((_, end))) => (end, end, None),
                    _ => {
                        let next = if control {
                            hint.caret()
                                .map(|target| target.min(length))
                                .unwrap_or_else(|| text_edit::grapheme_after(&editor.value, caret))
                        } else {
                            text_edit::grapheme_after(&editor.value, caret)
                        };
                        if shift {
                            (next, anchor, Some((anchor.min(next), anchor.max(next))))
                        } else {
                            (next, next, None)
                        }
                    }
                },
                _ => return false,
            },
        };
        let changed =
            editor.caret != caret || editor.anchor != anchor || editor.selection != selection;
        editor.caret = caret;
        editor.anchor = anchor;
        editor.selection = selection;
        changed
    }
}

impl Runtime {
    /// 多行输入 Enter 的 L4 默认：插入一个 LF，走普通编辑路径。
    ///
    /// 与用户可打印字符相同：一次 `on:input`、一个 turn 报告；只读配置让
    /// 归约器返回无操作。返回值附带这次编辑是否已经运行 turn 收尾。
    pub(super) fn insert_newline_node_inner(
        &mut self,
        node: NodeId,
        drain_intents: bool,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        crate::context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::InsertText,
                Edit::Insert("\n"),
                EventSource::Keyboard,
                drain_intents,
            )
        })
    }
}

impl Runtime {
    /// 多行输入的 Enter 默认；不是多行输入时返回 `None`。
    ///
    /// 只读配置由归约器拒绝；宿主把 typed 的 `Rejected` 视为无操作。
    pub(super) fn multiline_enter_default(
        &mut self,
        element: usize,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let multiline = with_state(|state| {
            matches!(
                state.element_local(element),
                LocalState::TextInput(editor) if editor.config.multiline
            )
        });
        if !multiline {
            return Ok(None);
        }
        if with_state(|state| state.element_effectively_disabled(element)) {
            return Ok(Some(false));
        }
        let node = with_state(|state| state.elements[element].id);
        let (edited, done) = self.insert_newline_node_inner(node, false)?;
        report.absorb(edited);
        Ok(Some(done))
    }

    /// 文本输入的 L4 caret 默认：只标脏元素，由收尾提交判定 `changed`。
    ///
    /// 宿主经 keydown 提示给出的视觉行目标只由多行输入的默认读取；没有
    /// 提示时 Up/Down/PageUp/PageDown 不移动。
    pub(super) fn text_caret_default(
        &mut self,
        element: usize,
        key: Key,
        modifiers: Modifiers,
        hint: TextKeyHint,
    ) -> Result<(), DispatchError> {
        if with_state(|state| state.element_tag(element)) != "text-input"
            || with_state(|state| state.element_effectively_disabled(element))
        {
            return Ok(());
        }
        if with_state(|state| {
            state.move_text_caret(element, key, modifiers.shift(), modifiers.control(), hint)
        }) {
            with_state(|state| state.mark_element_changed(element));
            let mut sel_report = TurnReport::default();
            self.fire_selection_change_slot(element, &mut sel_report);
        }
        Ok(())
    }
}
