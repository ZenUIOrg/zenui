//! runtime `text_pointer` 子模块。
//!
//! 文本指针编辑：按下提示（caret、词/行区间）、Shift 扩展、拖选与多击选择。
//! 几何全部来自宿主按已提交场景算出的字符偏移；runtime 只消费提示并维护
//! 唯一一份 selection 状态，不依赖 renderer。

use super::text::text_length;
use super::*;
use zenui_view::{Modifiers, PointerInput};

/// 一次文本输入按下保存的编辑提示与选区粒度；不进入快照。
///
/// 多击（双击选词、三击选段）在按下时刻立即落选并锁定对应粒度，使按住拖动
/// 自然按字符 / 整词 / 整段扩选，且微小抖动不会取消多击。同时保留多击前的
/// 单点回退位置，以便 `on:dblclick` 消费事件时在抬起处精确回滚。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextSelectionGranularity {
    Character,
    Word,
    Paragraph,
}

#[derive(Clone, Copy)]
pub(crate) struct TextPress {
    /// 按下序列的指针身份；没有指针序列（直接 Press intent）时为空。
    pub(crate) pointer_id: Option<u32>,
    pub(crate) node: NodeId,
    pub(crate) element: usize,
    pub(crate) caret: usize,
    pub(crate) anchor: usize,
    pub(crate) granularity: TextSelectionGranularity,
    /// 多击按下的锚定区间（单点时为 `(anchor, anchor)`，词/段多击时为初始词/段区间）。
    pub(crate) anchor_range: (usize, usize),
    pub(crate) word: Option<(usize, usize)>,
    pub(crate) line: Option<(usize, usize)>,
    pub(crate) dragged: bool,
    /// 是否已在本次按下阶段即时应用了词/段多击选区。
    pub(crate) applied_multiclick: bool,
    /// 多击被 `on:dblclick` / `on:click` 消费时恢复的单点 `(anchor, caret)`。
    pub(crate) fallback_anchor: usize,
    pub(crate) fallback_caret: usize,
    /// 按下阶段编辑器文本摘要，用于判定事件处理器是否已改写内容（含等长替换）。
    pub(crate) value_hash: u64,
}

fn value_digest(value: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &byte in value.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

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
/// 逻辑段落区间，供双击/三击选择。宿主可用 [`TextPressHint::with_caret`] 只给
/// caret，缺失的区间让对应多击退化为无选择。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextPressHint {
    caret: Option<usize>,
    word: Option<(usize, usize)>,
    line: Option<(usize, usize)>,
}

impl TextPressHint {
    /// 以 caret、词区间与逻辑段落区间构造提示。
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

    /// 按下位置所在逻辑段落的值区间（软换行属于同一段落，三击整段选中）。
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

/// 将多击计数映射为 Chrome 文本选区周期：1=单点、2=词、3=段，第 4 击循环回单点。
const fn text_multiclick_cycle(click_count: u32) -> u8 {
    if click_count <= 1 {
        1
    } else {
        (((click_count - 1) % 3) + 1) as u8
    }
}

/// 从多击锚定区间按词或段粒度向目标区间扩选，锚定区间本身始终保持被选中；
/// 当 Shift+多击的锚定区间折叠为单点 `(a, a)` 且目标区间包含该点时，按 `caret` 相对锚点方向扩展。
fn extend_granularity_range(
    base: (usize, usize),
    target: (usize, usize),
    caret: usize,
) -> (usize, usize) {
    let (base_start, base_end) = (base.0.min(base.1), base.0.max(base.1));
    let (tgt_start, tgt_end) = (target.0.min(target.1), target.0.max(target.1));
    if tgt_end <= base_start {
        (base_end, tgt_start)
    } else if tgt_start >= base_end {
        (base_start, tgt_end)
    } else if base_start == base_end {
        if caret < base_start {
            (base_end, tgt_start)
        } else {
            (base_start, tgt_end)
        }
    } else if tgt_start < base_start && tgt_end > base_end {
        (tgt_start, tgt_end)
    } else if tgt_start < base_start {
        (base_end, tgt_start)
    } else {
        (base_start, tgt_end.max(base_end))
    }
}

/// Shift+多击从原有 anchor 扩展到多击区间的远端，普通多击直接选中整个区间。
const fn apply_range_with_shift(
    extend: bool,
    existing_anchor: usize,
    start: usize,
    end: usize,
) -> (usize, usize) {
    if !extend {
        (start, end)
    } else if existing_anchor <= start {
        (existing_anchor, end)
    } else if existing_anchor >= end {
        (existing_anchor, start)
    } else {
        (start, end)
    }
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
    /// 从别处移入时仍折叠到按下位置。词/逻辑段落区间随按下即时按点击周期
    /// 应用，并保存回滚与粒度拖选锚点（若抬起合成的 `on:click`/`on:dblclick`
    /// 消费事件且未拖选则回滚）。禁用目标（含禁用祖先）不改变焦点；隐藏或
    /// 挂起窗口由目标校验拒绝。
    pub(super) fn dispatch_press_intent(
        &mut self,
        target: EventTarget,
        hint: TextPressHint,
        pointer_type: Option<zenui_view::PointerType>,
        pointer_id: Option<u32>,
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
            // 并发第二指针按下时不得抢夺或清空第一指针在同树存活输入框上正在进行的文本拖选/焦点序列。
            if let Some(pid) = pointer_id
                && with_state(|state| {
                    state.pointer.text_press.is_some_and(|press| {
                        press.pointer_id.is_some_and(|owner| owner != pid)
                            && state.element_is_current(press.element, press.node)
                            && state.tree_for_element(press.element) == Some(tree)
                    })
                })
            {
                return Ok(TurnReport::default());
            }
            // 新的按下取代同指针（或无归属）的上一次多击/拖选提示；没有文本输入的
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
                    let word = clamped_range(hint.word(), length);
                    let line = clamped_range(hint.line(), length);
                    let (click_count, sequence_pointer_id) = with_state(|state| {
                        match state.sequence_for_element(focusable, pointer_id) {
                            Some((count, pid)) => (count, Some(pid)),
                            None => (1, pointer_id),
                        }
                    });
                    let cycle = text_multiclick_cycle(click_count);
                    let (
                        changed,
                        anchor,
                        focus_caret,
                        granularity,
                        anchor_range,
                        applied_multiclick,
                        fallback_anchor,
                    ) = with_state(|state| {
                        let LocalState::TextInput(editor) = state.element_local_mut(focusable)
                        else {
                            return (
                                false,
                                offset,
                                offset,
                                TextSelectionGranularity::Character,
                                (offset, offset),
                                false,
                                offset,
                            );
                        };
                        if editor.is_composing() {
                            return (
                                false,
                                offset,
                                offset,
                                TextSelectionGranularity::Character,
                                (offset, offset),
                                false,
                                offset,
                            );
                        }
                        let fallback_anchor = if extend {
                            editor.anchor.min(length)
                        } else {
                            offset
                        };
                        let (anchor, focus_caret, granularity, anchor_range, applied_multiclick) =
                            match cycle {
                                2 => match word.filter(|(s, e)| s < e) {
                                    Some((ws, we)) => {
                                        let (a, f) =
                                            apply_range_with_shift(extend, fallback_anchor, ws, we);
                                        let base = if extend
                                            && !(ws < fallback_anchor && fallback_anchor < we)
                                        {
                                            (fallback_anchor, fallback_anchor)
                                        } else {
                                            (ws, we)
                                        };
                                        (a, f, TextSelectionGranularity::Word, base, true)
                                    }
                                    None => (
                                        fallback_anchor,
                                        offset,
                                        TextSelectionGranularity::Character,
                                        (fallback_anchor, fallback_anchor),
                                        false,
                                    ),
                                },
                                3 => match line.filter(|(s, e)| s < e) {
                                    Some((ls, le)) => {
                                        let (a, f) =
                                            apply_range_with_shift(extend, fallback_anchor, ls, le);
                                        let base = if extend
                                            && !(ls < fallback_anchor && fallback_anchor < le)
                                        {
                                            (fallback_anchor, fallback_anchor)
                                        } else {
                                            (ls, le)
                                        };
                                        (a, f, TextSelectionGranularity::Paragraph, base, true)
                                    }
                                    None => (
                                        fallback_anchor,
                                        offset,
                                        TextSelectionGranularity::Character,
                                        (fallback_anchor, fallback_anchor),
                                        false,
                                    ),
                                },
                                _ => (
                                    fallback_anchor,
                                    offset,
                                    TextSelectionGranularity::Character,
                                    (fallback_anchor, fallback_anchor),
                                    false,
                                ),
                            };
                        let selection = Some((anchor.min(focus_caret), anchor.max(focus_caret)));
                        let stored = editor.selection.filter(|(start, end)| start != end);
                        let placed = selection.filter(|(start, end)| start != end);
                        let changed = editor.caret != focus_caret
                            || editor.anchor != anchor
                            || stored != placed;
                        editor.caret = focus_caret;
                        editor.anchor = anchor;
                        editor.selection = selection;
                        editor.history.break_run();
                        if changed {
                            state.mark_element_changed(focusable);
                        }
                        (
                            changed,
                            anchor,
                            focus_caret,
                            granularity,
                            anchor_range,
                            applied_multiclick,
                            fallback_anchor,
                        )
                    });
                    let value_hash = with_state(|state| {
                        let LocalState::TextInput(editor) = state.element_local(focusable) else {
                            return 0;
                        };
                        value_digest(&editor.value)
                    });
                    // 多击与粒度拖选状态随本次按下保存：移动时按对应粒度扩展，
                    // 抬起若被 `on:dblclick` 消费则恢复单点回退位置。
                    with_state(|state| {
                        state.pointer.text_press = Some(TextPress {
                            pointer_id: sequence_pointer_id,
                            node: focus_node,
                            element: focusable,
                            caret: focus_caret,
                            anchor,
                            granularity,
                            anchor_range,
                            word,
                            line,
                            dragged: false,
                            applied_multiclick,
                            fallback_anchor,
                            fallback_caret: offset,
                            value_hash,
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

    /// 拖选的指针移动：按按下建立的粒度（字符 / 整词 / 整段）扩展 selection。
    ///
    /// - 字符粒度：按下时保存的 anchor 保持不动，活动端跟随 `input.caret()`；
    /// - 词粒度（双击按住拖动）：锚定初始词 `anchor_range` 不动，向指针所在词扩缩；
    /// - 段粒度（三击按住拖动）：锚定初始段落 `anchor_range` 不动，向指针所在段落扩缩。
    ///
    /// 组合中或选中目标已卸载时忽略；返回值表示本次移动是否提交了新的 selection。
    pub(super) fn extend_text_drag(&mut self, input: &PointerInput) -> bool {
        let active_contact = input.buttons().primary()
            || (input.pointer_type() != zenui_view::PointerType::Mouse && input.pressure() > 0.0);
        if !active_contact {
            with_state(|state| state.pointer.clear_text_press_for(input.pointer_id()));
            return false;
        }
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
        let length = with_state(|state| text_length(state.element_local(press.element)));
        let caret = caret.min(length);
        let (next_anchor, next_focus) = match press.granularity {
            TextSelectionGranularity::Character => (press.anchor, caret),
            TextSelectionGranularity::Word => {
                let target = clamped_range(input.drag_word(), length).unwrap_or((caret, caret));
                extend_granularity_range(press.anchor_range, target, caret)
            }
            TextSelectionGranularity::Paragraph => {
                let target = clamped_range(input.drag_line(), length).unwrap_or((caret, caret));
                extend_granularity_range(press.anchor_range, target, caret)
            }
        };
        let moved = (next_anchor, next_focus) != (press.anchor, press.caret);
        if moved {
            with_state(|state| {
                if let Some(press) = state.pointer.text_press.as_mut() {
                    press.dragged = true;
                }
            });
        }
        with_state(|state| state.set_text_selection(press.element, next_anchor, next_focus))
    }

    /// 当 `on:click` / `on:dblclick` 消费了本次多击事件且未发生拖选、且处理器本身未改写
    /// 编辑器内容或选区时，回滚按下阶段即时应用的词/段多击选区至单点位置。
    pub(super) fn revert_text_multiclick(&mut self, element: usize) -> bool {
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
        if !press.applied_multiclick || press.dragged {
            return false;
        }
        if with_state(|state| state.element_effectively_disabled(element)) {
            return false;
        }
        let still_untouched = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                return false;
            };
            editor.anchor == press.anchor
                && editor.caret == press.caret
                && value_digest(&editor.value) == press.value_hash
        });
        if !still_untouched {
            return false;
        }
        with_state(|state| {
            state.set_text_selection(element, press.fallback_anchor, press.fallback_caret)
        })
    }

    /// 多击点击的文本默认：指针序列已由按下阶段按完整 `u32` 3 档周期即时处理，
    /// 此处仅在直接派发 `Intent::press_hinted` + `Intent::click_detailed`（无 `pointer_id`）时补齐选区。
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
        if press.pointer_id.is_some() || press.applied_multiclick || press.dragged {
            return false;
        }
        if with_state(|state| state.element_effectively_disabled(element)) {
            return false;
        }
        let range = match text_multiclick_cycle(u32::from(click_count)) {
            2 => press.word,
            3 => press.line,
            _ => return false,
        };
        let Some((start, end)) = range else {
            return false;
        };
        if start >= end {
            return false;
        }
        let (anchor, focus) = apply_range_with_shift(
            press.fallback_anchor != press.fallback_caret,
            press.fallback_anchor,
            start,
            end,
        );
        with_state(|state| state.set_text_selection(element, anchor, focus))
    }
}
