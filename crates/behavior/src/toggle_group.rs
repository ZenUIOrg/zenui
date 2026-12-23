//! 切换按钮组行为：单选/多选按下集合、按文档序稳定归整与 roving tab stop。
//!
//! 对齐 UI SDK `components/toggle/toggle-group.ts`：
//! - 单选模式默认可反选（`deselectable = true`），设为 `false` 时最后一项被按下
//!   的按钮不能再经点击反选，但程序化 `set_value(&[])` 仍可清空；
//! - 多选模式下按下集合按按钮出现顺序稳定归整（复用 [`in_order`]）；
//! - 复用 [`roving_stop`] 与 [`step_for`] 维护组内唯一 tab stop：首选第一个已按下
//!   且启用的按钮，其次首个启用按钮，用户交互后记忆最近聚焦项；整组禁用时保留
//!   首个按钮可聚焦以维持可发现性。

use zenui_view::Key;

use crate::kernel::change::{ChangeDetails, ChangeReason, ChangeSource};
use crate::roving::RovingAxis;
use crate::roving::collection::{
    CollectionStep, RovingCandidate, in_order, move_index, roving_stop, step_for,
};

/// 切换按钮组排列方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToggleGroupOrientation {
    /// 水平排列（左右方向键移动，RTL 互换）。
    #[default]
    Horizontal,
    /// 垂直排列（上下方向键移动）。
    Vertical,
}

/// 切换按钮组中的单个成员描述。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToggleGroupItem {
    /// 成员唯一值。
    pub value: String,
    /// 该按钮是否禁用。
    pub disabled: bool,
}

impl ToggleGroupItem {
    /// 构造一个启用的切换项。
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            disabled: false,
        }
    }

    /// 标记是否禁用。
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// 切换按钮组配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToggleGroupConfig {
    /// 是否允许同时按下多个按钮。
    pub multiple: bool,
    /// 单选模式下是否允许反选当前唯一按下的按钮（多选模式忽略此项）。
    pub deselectable: bool,
    /// 整组是否禁用。
    pub disabled: bool,
    /// 主轴方向。
    pub orientation: ToggleGroupOrientation,
    /// 方向键是否在首尾循环。
    pub loop_focus: bool,
}

impl Default for ToggleGroupConfig {
    fn default() -> Self {
        Self {
            multiple: false,
            deselectable: true,
            disabled: false,
            orientation: ToggleGroupOrientation::Horizontal,
            loop_focus: true,
        }
    }
}

/// 切换按钮组的值变更提案与详情。
#[derive(Clone, Debug)]
pub struct ToggleGroupChange {
    /// 变更后的按下值列表（按项文档序排列）。
    pub values: Vec<String>,
    /// 变更原因与来源。
    pub details: ChangeDetails,
}

/// 确定性切换按钮组状态机。
#[derive(Clone, Debug)]
pub struct ToggleGroupModel {
    config: ToggleGroupConfig,
    items: Vec<ToggleGroupItem>,
    pressed: Vec<String>,
    stop: Option<String>,
}

impl ToggleGroupModel {
    /// 以配置、项列表与初始按下值新建状态机。
    pub fn new(
        config: ToggleGroupConfig,
        items: Vec<ToggleGroupItem>,
        initial_values: Vec<String>,
    ) -> Self {
        let mut model = Self {
            config,
            items,
            pressed: Vec::new(),
            stop: None,
        };
        model.pressed = model.normalize_values(&initial_values);
        model.recompute_stop();
        model
    }

    /// 当前按下的值列表（按成员文档序排列）。
    pub fn values(&self) -> &[String] {
        &self.pressed
    }

    /// 判断某值是否处于按下状态。
    pub fn is_pressed(&self, value: &str) -> bool {
        self.pressed.iter().any(|v| v == value)
    }

    /// 当前持有组内唯一 tab stop 的成员值。
    pub fn tab_stop(&self) -> Option<&str> {
        self.stop.as_deref()
    }

    /// 更新配置。
    pub fn set_config(&mut self, config: ToggleGroupConfig) {
        self.config = config;
        self.pressed = self.normalize_values(&self.pressed);
        self.recompute_stop();
    }

    /// 更新成员列表。
    pub fn set_items(&mut self, items: Vec<ToggleGroupItem>) {
        self.items = items;
        self.pressed = self.normalize_values(&self.pressed);
        self.recompute_stop();
    }

    /// 按下或反选某个切换项。
    pub fn press(&mut self, value: &str, source: ChangeSource) -> Option<ToggleGroupChange> {
        if self.config.disabled {
            return None;
        }
        let item = self.items.iter().find(|item| item.value == value)?;
        if item.disabled {
            return None;
        }
        let currently_pressed = self.is_pressed(value);
        if currently_pressed && !self.config.multiple && !self.config.deselectable {
            return None;
        }
        let next = if !self.config.multiple {
            if currently_pressed {
                Vec::new()
            } else {
                vec![value.to_owned()]
            }
        } else {
            let mut next: Vec<String> = self
                .pressed
                .iter()
                .filter(|v| v.as_str() != value)
                .cloned()
                .collect();
            if !currently_pressed {
                next.push(value.to_owned());
            }
            self.normalize_values(&next)
        };
        if next == self.pressed {
            return None;
        }
        self.pressed = next.clone();
        self.stop = Some(value.to_owned());
        Some(ToggleGroupChange {
            values: next,
            details: ChangeDetails::new(ChangeReason::ItemPress, source),
        })
    }

    /// 程序化写入按下值集合；单选模式只保留首个有效值，`set_value(&[])` 可清空。
    pub fn set_value(
        &mut self,
        values: &[String],
        reason: ChangeReason,
        source: ChangeSource,
    ) -> Option<ToggleGroupChange> {
        let next = self.normalize_values(values);
        if next == self.pressed {
            return None;
        }
        self.pressed = next.clone();
        self.recompute_stop();
        Some(ToggleGroupChange {
            values: next,
            details: ChangeDetails::new(reason, source),
        })
    }

    /// 受控同步外部值，不产生回调变更。
    pub fn sync_value(&mut self, values: &[String]) {
        self.pressed = self.normalize_values(values);
        self.recompute_stop();
    }

    /// 记录焦点落在指定项，更新记忆的 tab stop。
    pub fn note_focus(&mut self, value: &str) {
        if self.items.iter().any(|item| item.value == value) {
            self.stop = Some(value.to_owned());
        }
    }

    /// 处理方向键、Home 与 End，返回下一个应获得焦点的成员值。
    pub fn handle_key(&mut self, current_value: &str, key: Key, rtl: bool) -> Option<String> {
        let current_index = self
            .items
            .iter()
            .position(|item| item.value == current_value)?;
        let axis = match self.config.orientation {
            ToggleGroupOrientation::Horizontal => RovingAxis::Horizontal,
            ToggleGroupOrientation::Vertical => RovingAxis::Vertical,
        };
        let step = step_for(key, axis, rtl)?;
        let next_index = self.move_focusable(current_index, step)?;
        let target = self.items[next_index].value.clone();
        self.stop = Some(target.clone());
        Some(target)
    }

    fn move_focusable(&self, from: usize, step: CollectionStep) -> Option<usize> {
        let count = self.items.len();
        if count == 0 {
            return None;
        }
        if self.config.disabled {
            return move_index(from, step, count, self.config.loop_focus);
        }
        match step {
            CollectionStep::First => self.items.iter().position(|item| !item.disabled),
            CollectionStep::Last => self.items.iter().rposition(|item| !item.disabled),
            CollectionStep::Delta(delta) => {
                let dir = if delta >= 0 { 1 } else { -1 };
                let mut cursor = from;
                for _ in 0..count {
                    let next = move_index(
                        cursor,
                        CollectionStep::Delta(dir),
                        count,
                        self.config.loop_focus,
                    )?;
                    if next == cursor {
                        return None;
                    }
                    if !self.items[next].disabled {
                        return Some(next);
                    }
                    cursor = next;
                }
                None
            }
        }
    }

    fn normalize_values(&self, values: &[String]) -> Vec<String> {
        let order: Vec<String> = self.items.iter().map(|item| item.value.clone()).collect();
        let mut deduped: Vec<String> = Vec::new();
        for value in values {
            if order.iter().any(|known| known == value)
                && !deduped.iter().any(|existing| existing == value)
            {
                deduped.push(value.clone());
            }
        }
        let ordered = in_order(&deduped, &order);
        if self.config.multiple {
            ordered
        } else {
            ordered.into_iter().take(1).collect()
        }
    }

    fn recompute_stop(&mut self) {
        let candidates: Vec<RovingCandidate> = self
            .items
            .iter()
            .map(|item| {
                RovingCandidate::new(&item.value)
                    .disabled(!self.config.disabled && item.disabled)
                    .focusable(self.config.disabled || !item.disabled)
                    .preferred(self.is_pressed(&item.value))
            })
            .collect();
        self.stop = roving_stop(&candidates, self.stop.as_deref()).map(str::to_owned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<ToggleGroupItem> {
        vec![
            ToggleGroupItem::new("bold"),
            ToggleGroupItem::new("italic").disabled(true),
            ToggleGroupItem::new("underline"),
        ]
    }

    #[test]
    fn single_mode_honors_deselectable_and_imperative_clear() {
        let mut group = ToggleGroupModel::new(
            ToggleGroupConfig {
                multiple: false,
                deselectable: false,
                ..Default::default()
            },
            items(),
            vec!["underline".to_owned()],
        );
        // 初始 tab stop 首选已按下的启用项。
        assert_eq!(group.tab_stop(), Some("underline"));

        // deselectable=false 阻止点击反选。
        assert!(group.press("underline", ChangeSource::Mouse).is_none());
        assert_eq!(group.values(), &["underline"]);

        // 点击另一项切换选中。
        let switched = group.press("bold", ChangeSource::Mouse).expect("switch");
        assert_eq!(switched.values, vec!["bold"]);
        assert_eq!(switched.details.reason(), ChangeReason::ItemPress);

        // 程序化清空仍允许。
        let cleared = group
            .set_value(&[], ChangeReason::Imperative, ChangeSource::Programmatic)
            .expect("clear");
        assert!(cleared.values.is_empty());
    }

    #[test]
    fn multiple_mode_keeps_document_order_and_roving_skips_disabled() {
        let mut group = ToggleGroupModel::new(
            ToggleGroupConfig {
                multiple: true,
                ..Default::default()
            },
            items(),
            Vec::new(),
        );
        let first = group.press("underline", ChangeSource::Keyboard).expect("u");
        assert_eq!(first.values, vec!["underline"]);
        let second = group.press("bold", ChangeSource::Keyboard).expect("b");
        // 按文档顺序输出：bold 在 underline 之前。
        assert_eq!(second.values, vec!["bold", "underline"]);

        // 方向键跳过禁用的 italic。
        let next = group.handle_key("bold", Key::ArrowRight, false);
        assert_eq!(next.as_deref(), Some("underline"));
        assert_eq!(group.tab_stop(), Some("underline"));
    }
}
