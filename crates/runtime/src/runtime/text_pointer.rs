//! runtime `text_pointer` 子模块。
//!
//! 文本指针编辑：按下提示（caret、词/行区间）、Shift 扩展、拖选与多击选择。
//! 几何全部来自宿主按已提交场景算出的字符偏移；runtime 只消费提示并维护
//! 唯一一份 selection 状态，不依赖 renderer。

use super::pointer::TextPress;
use super::text::text_length;
use super::*;
use zenui_view::{Modifiers, PointerInput};

/// 宿主按已提交场景算出的 keydown 文本提示。
///
/// `caret` 是 Ctrl+Left/Right 的词边界目标（视觉行导航继续沿用同一个
/// 提示）；`word` 是 Ctrl+Backspace/Delete 要删除的词区间。runtime 只按
/// 字符偏移夹取，不计算布局或分词。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextKeyHint {
    caret: Option<usize>,
    word: Option<(usize, usize)>,
}

impl TextKeyHint {
    /// 以词移动目标与词删除区间构造提示；两者都可缺失。
    pub const fn new(caret: Option<usize>, word: Option<(usize, usize)>) -> Self {
        Self { caret, word }
    }

    /// 词边界移动目标（字符偏移）。
    pub const fn caret(self) -> Option<usize> {
        self.caret
    }

    /// 词级删除区间（字符偏移，半开）。
    pub const fn word(self) -> Option<(usize, usize)> {
        self.word
    }
}

/// 宿主按已提交场景算出的文本指针按下提示。
///
/// `caret` 是按下位置对应的字符偏移；`word` 与 `line` 是该偏移所在词与
/// 视觉行的区间，供双击/三击选择。宿主可用 [`TextPressHint::new`] 只给
/// caret，缺失的区间让对应多击退化为无选择。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextPressHint {
    caret: Option<usize>,
    word: Option<(usize, usize)>,
    line: Option<(usize, usize)>,
}

impl TextPressHint {
    /// 以 caret、词区间与视觉行区间构造提示。
    pub const fn new(
        caret: Option<usize>,
        word: Option<(usize, usize)>,
        line: Option<(usize, usize)>,
    ) -> Self {
        Self { caret, word, line }
    }

    /// 只携带 caret 的提示；多击选择没有可用区间。
    pub const fn with_caret(caret: Option<usize>) -> Self {
        Self {
            caret,
            word: None,
            line: None,
        }
    }

    /// 按下位置对应的字符偏移。
    pub const fn caret(self) -> Option<usize> {
        self.caret
    }

    /// 按下位置所在词的值区间。
    pub const fn word(self) -> Option<(usize, usize)> {
        self.word
    }

    /// 按下位置所在视觉行的值区间。
    pub const fn line(self) -> Option<(usize, usize)> {
        self.line
    }
}

fn clamped_range(range: Option<(usize, usize)>, length: usize) -> Option<(usize, usize)> {
    range.map(|(start, end)| {
        let start = start.min(length);
        let end = end.min(length);
        (start.min(end), start.max(end))
    })
}

impl State {
    /// 把编辑器 selection 设到 `anchor..focus`，返回是否提交了树 revision。
    ///
    /// 组合中拒绝位置写入：preedit 的临时 caret 由组合入口独占。折叠选择
    /// 与既有原语一样编码为 `Some((c, c))`，呈现层按位置比较。
    pub(super) fn set_text_selection(
        &mut self,
        element: usize,
        anchor: usize,
        focus: usize,
    ) -> bool {
        let LocalState::TextInput(editor) = self.element_local_mut(element) else {
            return false;
        };
        if editor.is_composing() {
            return false;
        }
        let length = editor.value.chars().count();
        let anchor = anchor.min(length);
        let focus = focus.min(length);
        let selection = Some((anchor.min(focus), anchor.max(focus)));
        let stored = editor.selection.filter(|(start, end)| start != end);
        let placed = selection.filter(|(start, end)| start != end);
        let changed = editor.caret != focus || editor.anchor != anchor || stored != placed;
        if !changed {
            return false;
        }
        editor.caret = focus;
        editor.anchor = anchor;
        editor.selection = selection;
        editor.history.break_run();
        self.mark_element_changed(element);
        self.tree_for_element(element)
            .is_some_and(|key| self.commit_tree_revision(key))
    }
}

impl Runtime {
    /// Press turn：最近可聚焦祖先获得焦点，text-input 按宿主提示放置 caret。
    ///
    /// `Shift` 在输入已经持有焦点时保留 anchor，形成 Shift+click 扩展；焦点
    /// 从别处移入时仍折叠到按下位置。词/行区间随这次按下保存，供指针抬起
    /// 合成点击时按点击次数选择。禁用目标（含禁用祖先）不改变焦点；隐藏或
    /// 挂起窗口由目标校验拒绝。
    pub(super) fn dispatch_press_intent(
        &mut self,
        target: EventTarget,
        hint: TextPressHint,
        pointer_type: Option<zenui_view::PointerType>,
        modifiers: Modifiers,
    ) -> Result<TurnReport, DispatchError> {
        let EventTarget::Node(node) = target else {
            return Ok(TurnReport::default());
        };
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let path = with_state(|state| state.element_path(element));
            if path
                .iter()
                .any(|element| with_state(|state| state.element_is_disabled(*element)))
            {
                return Ok(TurnReport::default());
            }
            let focusable = path
                .iter()
                .rev()
                .copied()
                .find(|element| with_state(|state| state.is_focusable(*element)));
            let focus_node =
                focusable.map(|element| with_state(|state| state.elements[element].id));
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            // 新的按下取代上一次按下保存的多击/拖选提示；没有文本输入的
            // 按下不会让旧提示残留到后续点击。
            with_state(|state| state.pointer.text_press = None);
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 焦点/blur 处理器的可见写入可能落在别的树；写入证据只在本次
            // turn 确实提交过任何树时计入，不能只看被按压树的 revision。
            let revision_before = with_state(|state| state.next_tree_revision);
            let writes_before = with_state(State::write_witness);
            let baseline = self.focus_baseline(tree, focusable);
            let mut report = TurnReport::default();
            // 焦点移动的收尾 flush 失败属于本 turn；按压入口返回报告，宿主
            // 记录诊断后继续处理后续消息，不再升级成命令派发错误。
            let moved = with_state(|state| state.focused_in(tree)) != focusable;
            let already_focused = !moved;
            let mut caret_eligible = true;
            let mut finalize = None;
            if moved {
                let result = self.move_focus(tree, focusable, FocusOrigin::Pointer(pointer_type));
                caret_eligible = result.is_ok();
                finalize = Some(result);
            }
            if caret_eligible {
                // focus handler 可能写入并重挂载；caret 只落在 flush 后仍然聚焦、
                // 仍是同一个 text-input 的目标上。失败的 flush 没有补发刷新，
                // caret 不能落在未发布的树上。
                if let (Some(focus_node), Some(caret)) = (focus_node, hint.caret())
                    && let Some(focusable) =
                        with_state(|state| state.element_for_node(focus_node).ok())
                    && with_state(|state| state.focused_in(tree)) == Some(focusable)
                    && with_state(|state| state.element_tag(focusable)) == "text-input"
                {
                    let length = with_state(|state| text_length(state.element_local(focusable)));
                    let offset = caret.min(length);
                    let extend = modifiers.shift() && already_focused;
                    let (changed, anchor) = with_state(|state| {
                        let LocalState::TextInput(editor) = state.element_local_mut(focusable)
                        else {
                            return (false, offset);
                        };
                        if editor.is_composing() {
                            return (false, offset);
                        }
                        let anchor = if extend {
                            editor.anchor.min(length)
                        } else {
                            offset
                        };
                        let selection = Some((anchor.min(offset), anchor.max(offset)));
                        let stored = editor.selection.filter(|(start, end)| start != end);
                        let placed = selection.filter(|(start, end)| start != end);
                        let changed =
                            editor.caret != offset || editor.anchor != anchor || stored != placed;
                        editor.caret = offset;
                        editor.anchor = anchor;
                        editor.selection = selection;
                        editor.history.break_run();
                        if changed {
                            state.mark_element_changed(focusable);
                        }
                        (changed, anchor)
                    });
                    // 多击/拖选的提示与 selection 一起保存；同一次按下在
                    // 抬起合成 click 时按次数取用词或行区间。
                    with_state(|state| {
                        let pointer_id = state.sequence_pointer_id();
                        state.pointer.text_press = Some(TextPress {
                            pointer_id,
                            node: focus_node,
                            element: focusable,
                            caret: offset,
                            anchor,
                            word: clamped_range(hint.word(), length),
                            line: clamped_range(hint.line(), length),
                            dragged: false,
                        });
                    });
                    if changed {
                        // caret 落位先提交，让收尾的对账以它为基线；这次
                        // 提交是否构成呈现变化由 turn 开始时的已提交影子
                        // 判定，本地 caret 的移动本身不是证据。
                        if let Some(key) = with_state(|state| state.tree_for_element(focusable)) {
                            with_state(|state| state.commit_tree_revision(key));
                        }
                    }
                }
            }
            if let Some(result) = finalize {
                // 收尾恰好一次，且在 caret 之后：排队 Intent 在 caret 落位后
                // 才 drain，多树的其余失败也仍归属本 turn 的报告。
                self.finish_focus_turn(&mut report, result, baseline);
            } else {
                self.finish_turn_plain(&mut report);
            }
            // 刷新已经运行并失败时 `refresh_tree_once` 仍提交焦点/caret
            // 所在的树；刷新之前的失败（settle/fault）没有新快照，宿主的
            // 已提交帧仍是旧的。提交之后才报错的收尾同样算这次提交。
            // caret 只在 flush 成功时落位，失败路径没有额外的 caret 变化。
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 同一收尾在任一树里发布的保留帧也是呈现变化；处理器写入是
            // 等值提交的补充证据，只在本次 turn 确实提交过时计入。reveal
            // 只取已提交帧：caret 落位已由上面的提交进入影子，本地 caret
            // 的移动不另置位。
            let diff = frames.diff_since(Some(tree));
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 拖选的指针移动：把 pressed 文本输入的 selection 扩展到 `input.caret()`。
    ///
    /// 按下时保存的 anchor 保持不动，只有活动端跟随指针；组合中或选中
    /// 目标已卸载时忽略。返回值表示本次移动是否提交了新的 selection。
    pub(super) fn extend_text_drag(&mut self, input: &PointerInput) -> bool {
        let Some(caret) = input.caret() else {
            return false;
        };
        let Some(press) = with_state(|state| state.pointer.text_press) else {
            return false;
        };
        if press.pointer_id.is_some_and(|id| id != input.pointer_id()) {
            return false;
        }
        if !with_state(|state| {
            state.element_is_current(press.element, press.node)
                && !state.element_effectively_disabled(press.element)
        }) {
            return false;
        }
        let moved = caret != press.caret;
        if moved {
            with_state(|state| {
                if let Some(press) = state.pointer.text_press.as_mut() {
                    press.dragged = true;
                }
            });
        }
        with_state(|state| state.set_text_selection(press.element, press.anchor, caret))
    }

    /// 多击点击的文本默认：按点击次数选择按下位置的词或视觉行。
    ///
    /// 只消费与目标节点匹配、且这次按下没有发生拖选的提示；没有词/行
    /// 区间时保持按下时放置的 caret。只读输入仍允许选择；禁用目标在
    /// click 路由入口已经被拒绝。
    pub(super) fn apply_text_click_default(&mut self, element: usize, click_count: u8) -> bool {
        if click_count < 2 {
            return false;
        }
        let node = with_state(|state| state.elements.get(element).map(|held| held.id));
        let Some(node) = node else {
            return false;
        };
        let press = with_state(|state| match state.pointer.text_press {
            Some(press) if press.node == node && press.element == element => {
                state.pointer.text_press.take()
            }
            _ => None,
        });
        let Some(press) = press else {
            return false;
        };
        if press.dragged {
            return false;
        }
        if with_state(|state| state.element_effectively_disabled(element)) {
            return false;
        }
        let range = if click_count >= 3 {
            press.line
        } else {
            press.word
        };
        let Some((start, end)) = range else {
            return false;
        };
        if start >= end {
            return false;
        }
        // Shift+多击从原有 anchor 扩展：anchor 在词外时保留它，只把活动端
        // 放到靠近按下点的一端；普通多击仍选中整个词/行。
        let (anchor, focus) = if press.anchor == press.caret {
            (start, end)
        } else if press.anchor <= start {
            (press.anchor, end)
        } else if press.anchor >= end {
            (press.anchor, start)
        } else {
            (press.anchor, end)
        };
        with_state(|state| state.set_text_selection(element, anchor, focus))
    }
}
