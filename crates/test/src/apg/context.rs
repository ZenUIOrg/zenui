//! 每个 pattern 校验共用的上下文。
//!
//! 上下文持有最新读到的树、已发现的问题与按键能力。问题按「元素：缺失的
//! 契约」记录，同一条只记一次；按键后重新读树，焦点落到无处或控件卸载时
//! 用 [`Flow::Stopped`] 结束后续按键。

use zenui::Modifiers;
use zenui::presentation::NodeId;
use zenui::view::Key;
use zenui_render::Direction;

use super::tree::{PatternNode, PatternTree};
use super::{Pattern, PatternProblem};
use crate::{TestError, TestWindow};

/// 校验流程的控制流。
pub(crate) enum Flow {
    /// 继续按键已经没有意义：焦点丢失、控件卸载或无法聚焦。
    Stopped,
    /// 测试宿主入口失败。
    Harness(TestError),
}

impl From<TestError> for Flow {
    fn from(error: TestError) -> Self {
        Self::Harness(error)
    }
}

/// 一个校验步骤的结果。
pub(crate) type Checked = Result<(), Flow>;

/// 一次 pattern 校验的上下文。
pub(crate) struct Context<'w, 'a> {
    window: &'w mut TestWindow<'a>,
    pattern: Pattern,
    tree: PatternTree,
    problems: Vec<PatternProblem>,
    rtl: bool,
}

impl<'w, 'a> Context<'w, 'a> {
    pub(crate) fn new(window: &'w mut TestWindow<'a>, pattern: Pattern) -> Result<Self, TestError> {
        let tree = PatternTree::read(window)?;
        let rtl = window.direction() == Direction::Rtl;
        Ok(Self {
            window,
            pattern,
            tree,
            problems: Vec::new(),
            rtl,
        })
    }

    /// 最新读到的树。
    pub(crate) fn tree(&self) -> &PatternTree {
        &self.tree
    }

    /// 界面是否从右到左。
    pub(crate) fn rtl(&self) -> bool {
        self.rtl
    }

    /// 目标是否是一棵窗口树；headless 根树没有 Tab 遍历。
    pub(crate) fn is_window(&self) -> bool {
        self.window.window().is_some()
    }

    /// 已发现的问题，按发现顺序。
    pub(crate) fn into_problems(self) -> Vec<PatternProblem> {
        self.problems
    }

    /// 重新读取已提交树。
    fn refresh(&mut self) -> Result<(), Flow> {
        self.tree = PatternTree::read(self.window)?;
        Ok(())
    }

    /// 记录一个元素上缺失的契约；同一元素同一条契约只记一次。
    pub(crate) fn problem(&mut self, node: Option<NodeId>, rule: impl Into<String>) {
        let position = node.and_then(|id| self.tree.index_of(id));
        let problem = PatternProblem {
            pattern: self.pattern,
            element: self.tree.describe(position),
            rule: rule.into(),
        };
        if !self.problems.contains(&problem) {
            self.problems.push(problem);
        }
    }

    /// 节点身份在最新树里的下标；节点已卸载时为 `None`。
    pub(crate) fn index(&self, id: NodeId) -> Option<usize> {
        self.tree.index_of(id)
    }

    /// 节点身份在最新树里的元素。
    pub(crate) fn node(&self, id: NodeId) -> Option<&PatternNode> {
        self.tree
            .index_of(id)
            .map(|position| self.tree.node(position))
    }

    /// 节点身份仍在树里，否则结束后续按键。
    pub(crate) fn require(&self, id: NodeId) -> Result<usize, Flow> {
        self.tree.index_of(id).ok_or(Flow::Stopped)
    }

    /// 向当前焦点按键，再检查焦点没有丢失或落进 inert 内容。
    pub(crate) fn press(&mut self, key: Key, modifiers: Modifiers) -> Checked {
        let before = self.tree.focus();
        match self.window.key(key, modifiers) {
            Ok(_) => {}
            Err(TestError::NoFocus) => {
                self.problem(before, focus_lost(key, modifiers));
                return Err(Flow::Stopped);
            }
            Err(error) => return Err(Flow::Harness(error)),
        }
        self.refresh()?;
        let Some(focus) = self.tree.focus() else {
            self.problem(before, focus_lost(key, modifiers));
            return Err(Flow::Stopped);
        };
        if self
            .tree
            .index_of(focus)
            .is_some_and(|position| self.tree.is_inert(position))
        {
            self.problem(
                Some(focus),
                format!(
                    "after {}, focus is inside inert content, where a screen reader can't follow it.",
                    key_name(key, modifiers)
                ),
            );
        }
        self.check_references();
        Ok(())
    }

    /// 像 Tab 或脚本那样聚焦一个元素。
    pub(crate) fn focus(&mut self, id: NodeId) -> Checked {
        match self.window.focus_node(id) {
            Ok(_) => {}
            Err(TestError::Dispatch(_)) => {
                self.problem(Some(id), "can't take focus.");
                return Err(Flow::Stopped);
            }
            Err(error) => return Err(Flow::Harness(error)),
        }
        self.refresh()?;
        if self.tree.focus() == Some(id) {
            return Ok(());
        }
        self.problem(Some(id), "can't take focus.");
        Err(Flow::Stopped)
    }

    /// 关系目标必须是同一棵树里可被辅助技术遇到的元素。
    ///
    /// 折叠的触发器可以继续指向尚未显示的弹层，这是 ARIA 允许的写法；其余
    /// 关系指向未显示的节点都是悬空引用。
    fn check_references(&mut self) {
        for position in 0..self.tree.len() {
            if !self.tree.is_shown(position) {
                continue;
            }
            let node = self.tree.node(position);
            let id = node.id;
            let relations = node.relations.clone();
            let collapsed = node.expanded == Some(false);
            let mut targets: Vec<(&'static str, NodeId)> = Vec::new();
            for target in relations.labelled_by_all {
                targets.push(("labelled-by", target));
            }
            for target in relations.described_by_all {
                targets.push(("described-by", target));
            }
            for target in relations.controls_all {
                targets.push(("controls", target));
            }
            if let Some(target) = relations.active_descendant {
                targets.push(("active-descendant", target));
            }
            for (name, target) in targets {
                if name == "controls" && collapsed {
                    continue;
                }
                let resolved = self.tree.index_of(target).is_some_and(|target_pos| {
                    self.tree.is_shown(target_pos)
                        || (name == "described-by"
                            && !self.tree.node(target_pos).open
                            && self.tree.node(target_pos).role
                                == Some(zenui::style::vocabulary::Role::Tooltip))
                });
                if !resolved {
                    self.problem(
                        Some(id),
                        format!(
                            "{name} points at a node that isn't shown; every relation names a real element (ARIA)."
                        ),
                    );
                }
            }
        }
    }
}

fn focus_lost(key: Key, modifiers: Modifiers) -> String {
    format!(
        "after {}, focus fell to nothing; a key never loses focus (APG: keyboard interface).",
        key_name(key, modifiers)
    )
}

/// 失败信息里的按键名。
pub(crate) fn key_name(key: Key, modifiers: Modifiers) -> String {
    let base = match key {
        Key::Escape => "Escape".to_owned(),
        Key::Enter => "Enter".to_owned(),
        Key::Tab => "Tab".to_owned(),
        Key::Space => "Space".to_owned(),
        Key::Backspace => "Backspace".to_owned(),
        Key::Delete => "Delete".to_owned(),
        Key::Insert => "Insert".to_owned(),
        Key::ArrowLeft => "ArrowLeft".to_owned(),
        Key::ArrowRight => "ArrowRight".to_owned(),
        Key::ArrowUp => "ArrowUp".to_owned(),
        Key::ArrowDown => "ArrowDown".to_owned(),
        Key::Home => "Home".to_owned(),
        Key::End => "End".to_owned(),
        Key::PageUp => "PageUp".to_owned(),
        Key::PageDown => "PageDown".to_owned(),
        Key::Character(character) => format!("\"{character}\""),
        Key::Function(number) => format!("F{number}"),
        Key::Other => "Other".to_owned(),
    };
    if modifiers.shift() {
        format!("Shift+{base}")
    } else {
        base
    }
}
