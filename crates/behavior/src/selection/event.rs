//! 选择意图与过渡结果类型。
//!
//! 意图是平台中立的值：指针、键盘与辅助技术适配器把输入映射成
//! [`SelectionEvent`]，模型只按模式、所有权与项状态解释它。过渡结果
//! [`SelectionUpdate`] 同时报告应呈现的选择值与结果类别；受控模式下选择
//! 值是提案，不改变模型已提交的值。

use zenui_view::Modifiers;

/// 一次 active 移动意图。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SelectionMove {
    /// 下一个启用项；已在末尾时不动。
    Next,
    /// 上一个启用项；已在开头时不动。
    Previous,
    /// 第一个启用项。
    First,
    /// 最后一个启用项。
    Last,
}

/// 选择模型的一次输入意图。
///
/// 事件按值消费，不保留历史：同一事件在当前状态上重复应用是幂等的。
/// 目标键不在项列表中或项被禁用时，交互类事件返回
/// [`SelectionOutcome::Ignored`]，不改变选择、active 或 anchor。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SelectionEvent<K> {
    /// 把 active 设为给定键；不改变选择与 anchor。
    ///
    /// 禁用或不在项列表中的键被忽略。
    SetActive(K),
    /// 按导航动作移动 active。
    ///
    /// 无 Shift 时多选模式只移动 active，不改变选择；单选模式让选择跟随
    /// active。Shift 扩展范围，Control 或 Meta 让范围与既有选择合并。
    /// 禁用项被跳过，移动不循环。
    MoveActive {
        /// 移动方向。
        motion: SelectionMove,
        /// 键盘修饰键；Shift 扩展，Control/Meta 增量合并。
        modifiers: Modifiers,
    },
    /// 指针点击一个项。
    ///
    /// 无修饰键替换选择；Control 或 Meta 切换该项；Shift 从 anchor 扩展
    /// 范围（同时按 Control/Meta 时与既有选择合并）。
    Pointer {
        /// 被点击的项。
        key: K,
        /// 点击时的修饰键。
        modifiers: Modifiers,
    },
    /// 键盘激活一个项（Space/Enter）。
    ///
    /// Shift 扩展范围；多选模式下无修饰键的激活切换该项（保留其它已选
    /// 项），单选模式下替换选择。Control 或 Meta 与 Shift 组合时让范围
    /// 与既有选择合并。
    Keyboard {
        /// 被激活的项。
        key: K,
        /// 激活时的修饰键。
        modifiers: Modifiers,
    },
    /// 替换选择为单个项，并把 active 与 anchor 移到它。
    Replace(K),
    /// 切换单个项并保留其它已选项；单选模式下折叠为替换。
    Toggle(K),
    /// 从 anchor 扩展到目标项。
    ///
    /// `additive` 为真时范围与既有选择合并，否则替换选择。目标禁用或缺失
    /// 时忽略；anchor 缺失时退回当前 active，再缺失时目标自身成为 anchor。
    Extend {
        /// 范围终点。
        key: K,
        /// 是否与既有选择合并。
        additive: bool,
    },
    /// 选择全部启用项。
    ///
    /// 多选模式下与既有选择合并，因此被过滤掉或已从项列表移除的已选键
    /// 仍然保留。单选模式返回 [`SelectionOutcome::Unsupported`]。
    SelectAll,
    /// 清空选择；active 与 anchor 保持不变。
    Clear,
}

/// 一次过渡的结果类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SelectionOutcome {
    /// 模型状态发生变化：选择已提交或已生成提案，或 active/anchor 移动。
    Applied,
    /// 意图有效，但结果与当前状态一致。
    Unchanged,
    /// 目标键不在项列表中或项被禁用，事件被忽略。
    Ignored,
    /// 当前策略不支持该意图，例如单选模式下的全选或多值受控同步。
    Unsupported,
}

/// 一次过渡应呈现的选择值。
///
/// 非受控模式返回已提交选择；受控模式返回父级应采纳的提案，模型自身
/// 仍保留父级上一次同步的值。`selection` 的顺序是稳定的选择顺序：既有
/// 选择保持原序，范围与全选新增的键按项顺序追加。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionUpdate<K> {
    selection: Vec<K>,
    outcome: SelectionOutcome,
    selection_changed: bool,
}

impl<K> SelectionUpdate<K> {
    pub(crate) fn new(
        selection: Vec<K>,
        outcome: SelectionOutcome,
        selection_changed: bool,
    ) -> Self {
        Self {
            selection,
            outcome,
            selection_changed,
        }
    }

    /// 过渡后的选择值；受控模式下是提案。
    pub fn selection(&self) -> &[K] {
        &self.selection
    }

    /// 结果类别。
    pub fn outcome(&self) -> SelectionOutcome {
        self.outcome
    }

    /// 过渡是否产生了效果：选择已提交或已生成不同提案，或 active/anchor
    /// 移动。
    pub fn changed(&self) -> bool {
        self.outcome == SelectionOutcome::Applied
    }

    /// 选择值本身是否变化或产生了不同提案。
    ///
    /// 受控适配器只在这个方法为真时向父级发变更：纯 active 移动的
    /// [`changed`](Self::changed) 为真，但选择值没有变化。
    pub fn selection_changed(&self) -> bool {
        self.selection_changed
    }

    /// 取出选择值。
    pub fn into_selection(self) -> Vec<K> {
        self.selection
    }
}
