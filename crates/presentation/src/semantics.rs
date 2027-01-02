//! 已提交元素的类型化语义、编辑状态与呈现属性投影。

use std::sync::Arc;

use zenui_style::vocabulary::{AttrKey, Role};

use crate::NodeId;
#[cfg(doc)]
use crate::SnapshotElement;

/// 一个已提交元素的语义投影：固有键盘可聚焦性、已挂载的用户动作与
/// 类型化语义字段。
///
/// 这是 UIA 需要的运行时时序投影，不包含平台 provider。`focusable` 只表示
/// 元素的种类或 focus/blur 处理器允许键盘聚焦；`disabled` 与可见性仍是独立
/// 状态，由消费者组合。角色、名称、状态、方向、层级、值范围与关系是角色与
/// ARIA 语义的唯一来源；[`SnapshotElement::attrs`] 只发布数据属性。新增动作
/// 扩展 [`SnapshotAction`]，新增三态状态扩展 [`SnapshotState`]。
///
/// `focusable`/`actions` 内联在快照元素上；富语义经共享句柄持有，纯可聚焦
/// 元素没有额外分配。[`SnapshotElement::semantics`] 返回本类型时只拷贝两个
/// 内联字段并共享富语义句柄。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotSemantics {
    pub(crate) focusable: bool,
    pub(crate) actions: SnapshotActions,
    pub(crate) rich: Option<Arc<SnapshotRichSemantics>>,
}

impl SnapshotSemantics {
    /// runtime 专用：记录一个元素的固有可聚焦性与已挂载动作。
    #[doc(hidden)]
    pub const fn new(focusable: bool, actions: SnapshotActions) -> Self {
        Self {
            focusable,
            actions,
            rich: None,
        }
    }

    /// 为手工构造的快照设置类型化角色。
    ///
    /// 角色只来自封闭的 [`Role`]；没有字符串入口。
    pub fn with_role(mut self, role: Role) -> Self {
        self.set_role(role);
        self
    }

    /// 为手工构造的快照设置辅助技术名称。
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.set_label(label);
        self
    }

    /// 为手工构造的快照设置三态状态。
    pub fn with_state(mut self, state: SnapshotState, value: bool) -> Self {
        self.set_state_value(state, Some(value));
        self
    }

    /// runtime 专用：把类型化角色写进语义。
    #[doc(hidden)]
    pub fn set_role(&mut self, role: Role) {
        self.rich_mut().role = Some(role);
    }

    /// runtime 专用：把已提交的名称文本写进语义。
    #[doc(hidden)]
    pub fn set_label(&mut self, label: impl Into<String>) {
        self.rich_mut().label = Some(label.into());
    }

    /// runtime 专用：同步 `tab-index` 等动态属性决定的可聚焦语义。
    #[doc(hidden)]
    pub const fn set_focusable(&mut self, focusable: bool) {
        self.focusable = focusable;
    }

    /// 元素是否具有键盘可聚焦的固有语义，忽略 `disabled` 与可见性。
    pub const fn focusable(&self) -> bool {
        self.focusable
    }

    /// 已挂载的用户动作集合。
    pub const fn actions(&self) -> SnapshotActions {
        self.actions
    }

    /// 指定动作是否有已挂载的处理器。
    pub const fn has_action(&self, action: SnapshotAction) -> bool {
        self.actions.contains(action)
    }

    /// 类型化语义角色；没有声明角色时为 `None`。
    ///
    /// 宏只接受登记过的字面量或 `Read<Role>`；运行时绑定直接保存 `Role`，
    /// 不存在字符串回退。
    pub fn role(&self) -> Option<Role> {
        self.rich.as_deref().and_then(|rich| rich.role)
    }

    /// 辅助技术名称；`label` 与旧名 `aria:label` 同源。
    pub fn label(&self) -> Option<&str> {
        self.rich.as_deref().and_then(SnapshotRichSemantics::label)
    }

    /// 三态语义状态；属性未出现时为 `None`，出现时区分 `false` 与 `true`。
    pub fn state(&self, state: SnapshotState) -> Option<bool> {
        self.rich.as_deref().and_then(|rich| rich.states.get(state))
    }

    /// 方向语义；`orientation` 属性缺失或无法识别时为 `None`。
    pub fn orientation(&self) -> Option<SnapshotOrientation> {
        self.rich.as_deref().and_then(|rich| rich.orientation)
    }

    /// 层级语义；`level` 属性缺失或不在 `1..=255` 时为 `None`。
    pub fn level(&self) -> Option<u8> {
        self.rich.as_deref().and_then(|rich| rich.level)
    }

    /// 列头的排序方向；`sort` 属性缺失或无法识别时为 `None`。
    pub fn sort_direction(&self) -> Option<SnapshotSortDirection> {
        self.rich.as_deref().and_then(|rich| rich.sort_direction)
    }

    /// 单元格声明的零基逻辑列号；`column-index` 缺失或无法解析时为 `None`。
    pub fn column_index(&self) -> Option<u32> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.column_index)
    }

    /// 表格声明的总列数；`column-count` 缺失或无法解析时为 `None`。
    pub fn column_count(&self) -> Option<u32> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.column_count)
    }

    /// 数值范围语义；下界、上界与步长都缺失时为 `None`。
    pub fn value_range(&self) -> Option<SnapshotValueRange> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.value_range)
    }

    /// 模态模式；支持布尔 `modal={true|false}` 与字符串 `modal="trap-focus"|"pointer"`。
    pub fn modal_mode(&self) -> Option<SnapshotModalMode> {
        self.rich.as_deref().and_then(|rich| rich.modal_mode)
    }

    /// 关联弹层类型（`aria-haspopup`）。
    pub fn has_popup(&self) -> Option<&str> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.has_popup)
    }

    /// 当前项指示（`aria-current`）。
    pub fn current(&self) -> Option<&str> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.current)
    }

    /// 显式实时区域播报策略（`aria-live`）。
    pub fn live(&self) -> Option<SnapshotLive> {
        self.rich.as_deref().and_then(|rich| rich.live)
    }

    /// 自动完成模式（`aria-autocomplete`）。
    pub fn auto_complete(&self) -> Option<&str> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.auto_complete)
    }

    /// 人类可读数值文本（`aria-valuetext`）。
    pub fn value_text(&self) -> Option<&str> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.value_text.as_deref())
    }

    /// 显式 1-based 集合位置（`aria-posinset`）。
    pub fn pos_in_set(&self) -> Option<u32> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.pos_in_set)
    }

    /// 显式集合总数（`aria-setsize`，`-1` 表示未知）。
    pub fn set_size(&self) -> Option<i32> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.set_size)
    }

    /// 元素关系语义；没有任何关系时为 `None`。
    pub fn relations(&self) -> Option<&SnapshotRelations> {
        self.rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .and_then(|extras| extras.relations.as_ref())
    }

    /// 将类型化无障碍语义投影为对应的标准 CSS 属性键值对（`role`、`aria-*`、`data-state`），
    /// 供级联元素树与运行时静态主体过滤共用同一事实源（显式作者属性由调用方保留优先）。
    pub fn for_each_projected_css_attr(
        &self,
        disabled: bool,
        mut visit: impl FnMut(&'static str, &str),
    ) {
        if let Some(role) = self.role() {
            visit("role", role.name());
        }
        let bool_pairs = [
            (SnapshotState::Expanded, "aria-expanded"),
            (SnapshotState::Selected, "aria-selected"),
            (SnapshotState::Pressed, "aria-pressed"),
            (SnapshotState::Invalid, "aria-invalid"),
            (SnapshotState::ReadOnly, "aria-readonly"),
            (SnapshotState::Required, "aria-required"),
            (SnapshotState::Modal, "aria-modal"),
            (SnapshotState::AriaHidden, "aria-hidden"),
            (SnapshotState::Busy, "aria-busy"),
            (SnapshotState::Atomic, "aria-atomic"),
        ];
        for (state, name) in bool_pairs {
            if let Some(v) = self.state(state) {
                visit(name, if v { "true" } else { "false" });
            }
        }
        if self.state(SnapshotState::Indeterminate) == Some(true) {
            visit("aria-checked", "mixed");
            visit("data-indeterminate", "");
        } else if let Some(checked) = self.state(SnapshotState::Checked) {
            visit("aria-checked", if checked { "true" } else { "false" });
            visit(
                if checked {
                    "data-checked"
                } else {
                    "data-unchecked"
                },
                "",
            );
        }
        if disabled {
            visit("aria-disabled", "true");
            visit("data-disabled", "");
        } else if let Some(aria_disabled) = self.state(SnapshotState::AriaDisabled) {
            visit(
                "aria-disabled",
                if aria_disabled { "true" } else { "false" },
            );
        }
        if let Some(expanded) = self.state(SnapshotState::Expanded) {
            visit(if expanded { "data-open" } else { "data-closed" }, "");
        }
        if self.state(SnapshotState::Selected) == Some(true) {
            visit("data-selected", "");
        }
        if self.state(SnapshotState::Highlighted) == Some(true) {
            visit("data-highlighted", "");
        }
        if self.state(SnapshotState::Pressed) == Some(true) {
            visit("data-pressed", "");
        }
        if self.state(SnapshotState::Invalid) == Some(true) {
            visit("data-invalid", "");
        }
        if self.state(SnapshotState::ReadOnly) == Some(true) {
            visit("data-readonly", "");
        }
        if self.state(SnapshotState::Required) == Some(true) {
            visit("data-required", "");
        }
        if self.state(SnapshotState::Busy) == Some(true) {
            visit("data-busy", "");
        }
        if let Some(popup) = self.has_popup() {
            visit("aria-haspopup", popup);
        }
        if let Some(current) = self.current() {
            visit("aria-current", current);
            if current != "false" {
                visit("data-current", current);
            }
        }
        if let Some(live) = self.live() {
            visit(
                "aria-live",
                match live {
                    SnapshotLive::Off => "off",
                    SnapshotLive::Polite => "polite",
                    SnapshotLive::Assertive => "assertive",
                },
            );
        }
        if let Some(ac) = self.auto_complete() {
            visit("aria-autocomplete", ac);
        }
        if let Some(vt) = self.value_text() {
            visit("aria-valuetext", vt);
        }
        if let Some(orient) = self.orientation() {
            let orient_str = match orient {
                SnapshotOrientation::Horizontal => "horizontal",
                SnapshotOrientation::Vertical => "vertical",
            };
            visit("aria-orientation", orient_str);
            visit("data-orientation", orient_str);
            visit(
                match orient {
                    SnapshotOrientation::Horizontal => "data-horizontal",
                    SnapshotOrientation::Vertical => "data-vertical",
                },
                "",
            );
        }
        if let Some(sort) = self.sort_direction() {
            visit(
                "aria-sort",
                match sort {
                    SnapshotSortDirection::Ascending => "ascending",
                    SnapshotSortDirection::Descending => "descending",
                },
            );
        }
        let projected_state = if let Some(expanded) = self.state(SnapshotState::Expanded) {
            Some(if expanded { "open" } else { "closed" })
        } else if self.state(SnapshotState::Indeterminate) == Some(true) {
            Some("indeterminate")
        } else if let Some(checked) = self.state(SnapshotState::Checked) {
            Some(if checked { "checked" } else { "unchecked" })
        } else if let Some(pressed) = self.state(SnapshotState::Pressed) {
            Some(if pressed { "on" } else { "off" })
        } else if let Some(selected) = self.state(SnapshotState::Selected) {
            Some(if selected { "active" } else { "inactive" })
        } else {
            None
        };
        if let Some(state_str) = projected_state {
            visit("data-state", state_str);
        }
    }

    /// runtime 专用：把一条已提交的文本或布尔语义属性投影进语义。
    ///
    /// 角色不经过本方法：类型化 `Role` 绑定由 [`Self::set_role`] 直接写入，
    /// 不存在字符串解析回退。无法识别的方向、层级与数值不产生对应语义；
    /// 状态只接受布尔值（`modal` 额外接受 `"trap-focus"` / `"pointer"`）。
    /// 没有产生富语义的属性不会触发分配。
    #[doc(hidden)]
    pub fn apply_attr(&mut self, key: AttrKey, value: &SnapshotValue) {
        match key {
            // 角色只来自类型化绑定；文本属性不是角色来源。
            AttrKey::Role => {}
            AttrKey::Label => {
                if let Some(label) = value.as_text() {
                    self.set_label(label);
                }
            }
            AttrKey::Pressed => self.set_state(SnapshotState::Pressed, value),
            AttrKey::Checked => self.set_state(SnapshotState::Checked, value),
            AttrKey::Highlighted => self.set_state(SnapshotState::Highlighted, value),
            AttrKey::Indeterminate => self.set_state(SnapshotState::Indeterminate, value),
            AttrKey::Selected => self.set_state(SnapshotState::Selected, value),
            AttrKey::MultiSelectable => self.set_state(SnapshotState::MultiSelectable, value),
            AttrKey::Expanded => self.set_state(SnapshotState::Expanded, value),
            AttrKey::ReadOnly => self.set_state(SnapshotState::ReadOnly, value),
            AttrKey::Required => self.set_state(SnapshotState::Required, value),
            AttrKey::Invalid => self.set_state(SnapshotState::Invalid, value),
            AttrKey::AriaDisabled => self.set_state(SnapshotState::AriaDisabled, value),
            AttrKey::AriaHidden => self.set_state(SnapshotState::AriaHidden, value),
            AttrKey::Busy => self.set_state(SnapshotState::Busy, value),
            AttrKey::Atomic => self.set_state(SnapshotState::Atomic, value),
            AttrKey::Modal => {
                if let Some(flag) = value.as_bool() {
                    self.set_state_value(SnapshotState::Modal, Some(flag));
                    self.rich_mut().modal_mode = Some(if flag {
                        SnapshotModalMode::Full
                    } else {
                        SnapshotModalMode::None
                    });
                } else if let Some(text) = value.as_text() {
                    let mode =
                        zenui_style::vocabulary::ModalMode::parse_attr(text).map(|m| match m {
                            zenui_style::vocabulary::ModalMode::Full => SnapshotModalMode::Full,
                            zenui_style::vocabulary::ModalMode::TrapFocus => {
                                SnapshotModalMode::TrapFocus
                            }
                            zenui_style::vocabulary::ModalMode::Pointer => {
                                SnapshotModalMode::Pointer
                            }
                            zenui_style::vocabulary::ModalMode::None => SnapshotModalMode::None,
                        });
                    if let Some(mode) = mode {
                        self.set_state_value(
                            SnapshotState::Modal,
                            Some(mode != SnapshotModalMode::None),
                        );
                        self.rich_mut().modal_mode = Some(mode);
                    }
                }
            }
            AttrKey::HasPopup => {
                let static_val = if let Some(text) = value.as_text() {
                    match text.trim() {
                        "true" => Some("true"),
                        "false" => Some("false"),
                        "menu" => Some("menu"),
                        "listbox" => Some("listbox"),
                        "tree" => Some("tree"),
                        "grid" => Some("grid"),
                        "dialog" => Some("dialog"),
                        _ => None,
                    }
                } else {
                    value
                        .as_bool()
                        .map(|flag| if flag { "true" } else { "false" })
                };
                if let Some(v) = static_val {
                    self.rich_extras_mut().has_popup = Some(v);
                }
            }
            AttrKey::Current => {
                let static_val = if let Some(text) = value.as_text() {
                    match text.trim() {
                        "page" => Some("page"),
                        "step" => Some("step"),
                        "location" => Some("location"),
                        "date" => Some("date"),
                        "time" => Some("time"),
                        "true" => Some("true"),
                        "false" => Some("false"),
                        _ => None,
                    }
                } else {
                    value
                        .as_bool()
                        .map(|flag| if flag { "true" } else { "false" })
                };
                if let Some(v) = static_val {
                    self.rich_extras_mut().current = Some(v);
                }
            }
            AttrKey::Live => {
                if let Some(text) = value.as_text() {
                    let live = match text.trim() {
                        "off" => Some(SnapshotLive::Off),
                        "polite" => Some(SnapshotLive::Polite),
                        "assertive" => Some(SnapshotLive::Assertive),
                        _ => None,
                    };
                    if let Some(live) = live {
                        self.rich_mut().live = Some(live);
                    }
                }
            }
            AttrKey::AutoComplete => {
                if let Some(text) = value.as_text() {
                    let static_val = match text.trim() {
                        "inline" => Some("inline"),
                        "list" => Some("list"),
                        "both" => Some("both"),
                        "none" => Some("none"),
                        _ => None,
                    };
                    if let Some(v) = static_val {
                        self.rich_extras_mut().auto_complete = Some(v);
                    }
                }
            }
            AttrKey::ValueText => {
                if let Some(text) = value.as_text() {
                    self.rich_extras_mut().value_text = Some(text.to_owned());
                }
            }
            AttrKey::PosInSet => {
                if let Some(pos) = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<u32>().ok())
                    .filter(|pos| *pos > 0)
                {
                    self.rich_extras_mut().pos_in_set = Some(pos);
                }
            }
            AttrKey::SetSize => {
                if let Some(size) = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<i32>().ok())
                    .filter(|size| *size >= -1)
                {
                    self.rich_extras_mut().set_size = Some(size);
                }
            }
            AttrKey::Orientation => {
                let orientation = value.as_text().and_then(|text| match text {
                    "horizontal" => Some(SnapshotOrientation::Horizontal),
                    "vertical" => Some(SnapshotOrientation::Vertical),
                    _ => None,
                });
                if let Some(orientation) = orientation {
                    self.rich_mut().orientation = Some(orientation);
                }
            }
            AttrKey::Level => {
                let level = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<u8>().ok())
                    .filter(|level| *level > 0);
                if let Some(level) = level {
                    self.rich_mut().level = Some(level);
                }
            }
            AttrKey::ValueMin | AttrKey::ValueMax | AttrKey::ValueStep => {
                self.set_value_bound(key, value);
            }
            AttrKey::Sort => {
                let direction = value.as_text().and_then(|text| match text {
                    "ascending" => Some(SnapshotSortDirection::Ascending),
                    "descending" => Some(SnapshotSortDirection::Descending),
                    _ => None,
                });
                if let Some(direction) = direction {
                    self.rich_mut().sort_direction = Some(direction);
                }
            }
            AttrKey::ColumnIndex => {
                if let Some(index) = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<u32>().ok())
                {
                    self.rich_extras_mut().column_index = Some(index);
                }
            }
            AttrKey::ColumnCount => {
                if let Some(count) = value
                    .as_text()
                    .and_then(|text| text.trim().parse::<u32>().ok())
                {
                    self.rich_extras_mut().column_count = Some(count);
                }
            }
            // 关系只经 `apply_relation_node` / `apply_relation_nodes` 发布已解析的元素身份；
            // 文本值不是关系来源，和未知形状一样被忽略。
            AttrKey::LabelledBy
            | AttrKey::DescribedBy
            | AttrKey::ErrorMessage
            | AttrKey::Controls
            | AttrKey::Owns
            | AttrKey::ActiveDescendant
            | AttrKey::Anchor => {}
            // 数据属性不产生语义；overlay 放置键、图标/图像名称、替代文本与
            // tab 顺序由消费者读取快照属性列表。
            AttrKey::Value
            | AttrKey::Disabled
            | AttrKey::Inert
            | AttrKey::Persistent
            | AttrKey::Id
            | AttrKey::Dir
            | AttrKey::Type
            | AttrKey::Name
            | AttrKey::Glyph
            | AttrKey::Mirror
            | AttrKey::Alt
            | AttrKey::Handle
            | AttrKey::Multiline
            | AttrKey::Rows
            | AttrKey::Placeholder
            | AttrKey::Password
            | AttrKey::MaxLength
            | AttrKey::TabIndex
            | AttrKey::AccessKey
            | AttrKey::Open
            | AttrKey::Side
            | AttrKey::Align
            | AttrKey::Offset
            | AttrKey::AlignOffset
            | AttrKey::Collision
            | AttrKey::CollisionPadding
            | AttrKey::ArrowPadding
            | AttrKey::AnchorX
            | AttrKey::AnchorY
            | AttrKey::Frame
            | AttrKey::SlideFrom
            | AttrKey::HitTransparent
            | AttrKey::AnchorFacts => {}
        }
    }

    /// runtime 专用：发布一条已解析到节点身份的关系语义。
    ///
    /// 只有关系键生效；目标来自 `ElementRef` 的当前绑定，已提交目标不再按
    /// 字符串 id、标签或结构回退。对多目标关系键（`labelled-by`、`described-by`、
    /// `controls`、`owns`）按声明顺序去重追加。
    #[doc(hidden)]
    pub fn apply_relation_node(&mut self, key: AttrKey, target: NodeId) {
        self.rich_extras_mut()
            .relations
            .get_or_insert_with(SnapshotRelations::default)
            .add_node(key, target);
    }

    /// runtime 专用：发布多目标关系语义（按顺序去重替换同键目标列表）。
    #[doc(hidden)]
    pub fn apply_relation_nodes(&mut self, key: AttrKey, targets: &[NodeId]) {
        if targets.is_empty() {
            return;
        }
        let relations = self
            .rich_extras_mut()
            .relations
            .get_or_insert_with(SnapshotRelations::default);
        relations.clear_node(key);
        for &target in targets {
            relations.add_node(key, target);
        }
    }

    /// runtime 专用：清除一条已提交关系语义。
    ///
    /// 动态 active descendant 由能力接管后，失效目标必须清除而不是回退到
    /// 同键的静态关系；没有关系句柄时是静默无操作。
    #[doc(hidden)]
    pub fn clear_relation_node(&mut self, key: AttrKey) {
        let has_relations = self
            .rich
            .as_deref()
            .and_then(|rich| rich.extras.as_deref())
            .is_some_and(|extras| extras.relations.is_some());
        if !has_relations {
            return;
        }
        if let Some(relations) = self.rich_extras_mut().relations.as_mut() {
            relations.clear_node(key);
        }
    }

    fn rich_mut(&mut self) -> &mut SnapshotRichSemantics {
        Arc::make_mut(
            self.rich
                .get_or_insert_with(|| Arc::new(SnapshotRichSemantics::default())),
        )
    }

    fn rich_extras_mut(&mut self) -> &mut SnapshotRichExtras {
        self.rich_mut()
            .extras
            .get_or_insert_with(|| Box::new(SnapshotRichExtras::default()))
    }

    fn set_state(&mut self, state: SnapshotState, value: &SnapshotValue) {
        if let Some(value) = value.as_bool() {
            self.set_state_value(state, Some(value));
        }
    }

    fn set_state_value(&mut self, state: SnapshotState, value: Option<bool>) {
        self.rich_mut().states.set(state, value);
    }

    fn set_value_bound(&mut self, key: AttrKey, value: &SnapshotValue) {
        let parsed = value
            .as_text()
            .and_then(|text| text.trim().parse::<f64>().ok())
            .filter(|number| number.is_finite());
        let Some(parsed) = parsed else {
            return;
        };
        // 非正步长无法量化取值，按缺失处理而不是制造零增量；无效输入也
        // 不分配空的范围语义。
        if key == AttrKey::ValueStep && parsed <= 0.0 {
            return;
        }
        let extras = self.rich_extras_mut();
        let mut range = extras.value_range.unwrap_or_default();
        match key {
            AttrKey::ValueMin => range.min = Some(parsed),
            AttrKey::ValueMax => range.max = Some(parsed),
            AttrKey::ValueStep => range.step = Some(parsed),
            _ => return,
        }
        extras.value_range = Some(range);
    }
}

/// 稀疏语义字段装箱载荷；仅在元素声明表格列号、数值范围、关系或弹层语义时分配。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SnapshotRichExtras {
    has_popup: Option<&'static str>,
    current: Option<&'static str>,
    auto_complete: Option<&'static str>,
    value_text: Option<String>,
    pos_in_set: Option<u32>,
    set_size: Option<i32>,
    column_index: Option<u32>,
    column_count: Option<u32>,
    value_range: Option<SnapshotValueRange>,
    relations: Option<SnapshotRelations>,
}

/// 元素的类型化语义载荷；只在出现非默认语义时分配，高频字段紧凑控制在 48 B 内。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SnapshotRichSemantics {
    label: Option<String>,
    extras: Option<Box<SnapshotRichExtras>>,
    pub(crate) states: SnapshotStates,
    role: Option<Role>,
    level: Option<u8>,
    modal_mode: Option<SnapshotModalMode>,
    live: Option<SnapshotLive>,
    orientation: Option<SnapshotOrientation>,
    sort_direction: Option<SnapshotSortDirection>,
}

const _: () = assert!(std::mem::size_of::<SnapshotRichSemantics>() <= 48);

impl SnapshotRichSemantics {
    pub(crate) fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }
}

/// 浮层模态模式：`Full` 同时拦截焦点与背景指针，`TrapFocus` 仅锁焦点，`Pointer` 仅拦截背景指针。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotModalMode {
    /// 非模态。
    None,
    /// 完整模态：锁定焦点并拦截背景指针。
    Full,
    /// 仅锁定键盘焦点，允许外部指针穿透。
    TrapFocus,
    /// 仅拦截外部指针交互，不强制锁定键盘焦点。
    Pointer,
}

/// 实时区域显式播报策略（`aria-live`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotLive {
    /// 关闭播报。
    Off,
    /// 礼貌播报。
    Polite,
    /// 立即打断播报。
    Assertive,
}

/// 快照语义的三态状态；属性缺失时没有条目，出现时区分 `false` 与 `true`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotState {
    /// 选中状态；列表项、标签等复合控件使用。
    Selected,
    /// 选择容器是否支持多选；只影响容器的 Selection 能力。
    MultiSelectable,
    /// 展开状态；树项、菜单与折叠区域使用。
    Expanded,
    /// 按下状态；宏的 `pressed`（旧名 `aria:pressed`）投影到这里。
    Pressed,
    /// 勾选状态；与快照数据属性 `checked` 同源。
    Checked,
    /// 高亮状态；列表、菜单的键盘选中项或指针高亮项。
    Highlighted,
    /// 部分选中状态；复选框的第三态。
    Indeterminate,
    /// 只读状态。
    ReadOnly,
    /// 必填状态。
    Required,
    /// 无效状态。
    Invalid,
    /// 模态焦点作用域；`dialog`/`alertdialog` 上的 `modal` 属性投影到这里。
    Modal,
    /// WAI-ARIA 语义禁用（`aria-disabled`）；保留焦点与键盘遍历。
    AriaDisabled,
    /// 从无障碍树隐藏（`aria-hidden`）。
    AriaHidden,
    /// 区域繁忙/更新中（`aria-busy`）。
    Busy,
    /// 实时区域原子播报（`aria-atomic`）。
    Atomic,
}

impl SnapshotState {
    const fn index(self) -> usize {
        match self {
            Self::Selected => 0,
            Self::MultiSelectable => 1,
            Self::Expanded => 2,
            Self::Pressed => 3,
            Self::Checked => 4,
            Self::Highlighted => 5,
            Self::Indeterminate => 6,
            Self::ReadOnly => 7,
            Self::Required => 8,
            Self::Invalid => 9,
            Self::Modal => 10,
            Self::AriaDisabled => 11,
            Self::AriaHidden => 12,
            Self::Busy => 13,
            Self::Atomic => 14,
        }
    }
}

/// 三态状态的紧凑 2-bit/项 位存储（15 项共占 30 bit，4 B）；
/// `0 = None`，`1 = Some(false)`，`2 = Some(true)`，缺省与 `Some(false)` 严格区分。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SnapshotStates(u32);

impl SnapshotStates {
    pub(crate) const fn get(self, state: SnapshotState) -> Option<bool> {
        let shift = (state.index() as u32) * 2;
        match (self.0 >> shift) & 0b11 {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    fn set(&mut self, state: SnapshotState, value: Option<bool>) {
        let shift = (state.index() as u32) * 2;
        let bits = match value {
            None => 0u32,
            Some(false) => 1u32,
            Some(true) => 2u32,
        };
        self.0 = (self.0 & !(0b11u32 << shift)) | (bits << shift);
    }
}

/// 文本与布局的书写方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotOrientation {
    /// 水平方向。
    Horizontal,
    /// 垂直方向。
    Vertical,
}

/// 列头的排序方向；`sort` 语义只接受这两个值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotSortDirection {
    /// 升序。
    Ascending,
    /// 降序。
    Descending,
}

/// 数值范围语义：`min`、`max` 与 `step` 都可缺失。
///
/// 相等性按 IEEE 754 位模式比较，因此快照差分把 NaN 视为与自身相等，
/// 并把 `-0.0` 与 `0.0` 视为不同。
#[derive(Clone, Copy, Debug, Default)]
pub struct SnapshotValueRange {
    min: Option<f64>,
    max: Option<f64>,
    step: Option<f64>,
}

impl SnapshotValueRange {
    /// 由可缺失的下界与上界构造；没有步长。
    pub const fn new(min: Option<f64>, max: Option<f64>) -> Self {
        Self {
            min,
            max,
            step: None,
        }
    }

    /// 下界。
    pub const fn min(self) -> Option<f64> {
        self.min
    }

    /// 上界。
    pub const fn max(self) -> Option<f64> {
        self.max
    }

    /// 步长；只有正数会发布。
    pub const fn step(self) -> Option<f64> {
        self.step
    }
}

impl PartialEq for SnapshotValueRange {
    fn eq(&self, other: &Self) -> bool {
        self.min.map(f64::to_bits) == other.min.map(f64::to_bits)
            && self.max.map(f64::to_bits) == other.max.map(f64::to_bits)
            && self.step.map(f64::to_bits) == other.step.map(f64::to_bits)
    }
}

impl Eq for SnapshotValueRange {}

/// 元素关系语义：名称、描述、错误消息、控制、拥有、活动后代与锚点目标。
///
/// 关系目标来自 `labelled-by`、`described-by`、`error-message`、`controls`、
/// `owns`、`active-descendant` 与 `anchor` 语义键。目标只来自 `ElementRef` 的当前
/// 绑定，发布同一棵树里的已提交节点身份；没有字符串 id、标签或结构回退。
/// `labelled-by`、`described-by`、`controls` 与 `owns` 支持多目标有序列表。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotRelations {
    labelled_by: Vec<NodeId>,
    described_by: Vec<NodeId>,
    error_message: Option<NodeId>,
    controls: Vec<NodeId>,
    owns: Vec<NodeId>,
    active_descendant: Option<NodeId>,
    anchor: Option<NodeId>,
}

impl SnapshotRelations {
    /// 提供名称的首个目标。
    pub fn labelled_by(&self) -> Option<NodeId> {
        self.labelled_by.first().copied()
    }

    /// 提供名称的全部有序目标。
    pub fn labelled_by_all(&self) -> &[NodeId] {
        &self.labelled_by
    }

    /// 提供详细描述的首个目标。
    pub fn described_by(&self) -> Option<NodeId> {
        self.described_by.first().copied()
    }

    /// 提供详细描述的全部有序目标。
    pub fn described_by_all(&self) -> &[NodeId] {
        &self.described_by
    }

    /// 提供错误提示的目标（`aria-errormessage`）。
    pub const fn error_message(&self) -> Option<NodeId> {
        self.error_message
    }

    /// 被该控件操作的首个目标。
    pub fn controls(&self) -> Option<NodeId> {
        self.controls.first().copied()
    }

    /// 被该控件操作的全部有序目标。
    pub fn controls_all(&self) -> &[NodeId] {
        &self.controls
    }

    /// 逻辑拥有的全部有序目标（`aria-owns`）。
    pub fn owns_all(&self) -> &[NodeId] {
        &self.owns
    }

    /// 焦点停留在控件上时的活动后代目标。
    pub const fn active_descendant(&self) -> Option<NodeId> {
        self.active_descendant
    }

    /// overlay 或 popup 的锚点目标。
    pub const fn anchor(&self) -> Option<NodeId> {
        self.anchor
    }

    fn add_node(&mut self, key: AttrKey, target: NodeId) {
        match key {
            AttrKey::LabelledBy => {
                if !self.labelled_by.contains(&target) {
                    self.labelled_by.push(target);
                }
            }
            AttrKey::DescribedBy => {
                if !self.described_by.contains(&target) {
                    self.described_by.push(target);
                }
            }
            AttrKey::ErrorMessage => self.error_message = Some(target),
            AttrKey::Controls => {
                if !self.controls.contains(&target) {
                    self.controls.push(target);
                }
            }
            AttrKey::Owns => {
                if !self.owns.contains(&target) {
                    self.owns.push(target);
                }
            }
            AttrKey::ActiveDescendant => self.active_descendant = Some(target),
            AttrKey::Anchor => self.anchor = Some(target),
            _ => {}
        }
    }

    fn clear_node(&mut self, key: AttrKey) {
        match key {
            AttrKey::LabelledBy => self.labelled_by.clear(),
            AttrKey::DescribedBy => self.described_by.clear(),
            AttrKey::ErrorMessage => self.error_message = None,
            AttrKey::Controls => self.controls.clear(),
            AttrKey::Owns => self.owns.clear(),
            AttrKey::ActiveDescendant => self.active_descendant = None,
            AttrKey::Anchor => self.anchor = None,
            _ => {}
        }
    }
}

/// 快照可能报告的用户动作；新增动作扩展此枚举和 [`SnapshotActions`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapshotAction {
    /// 点击动作。
    Click,
    /// 值变化动作。
    Change,
    /// 文本输入动作。
    Input,
}

impl SnapshotAction {
    const fn bit(self) -> u8 {
        match self {
            Self::Click => 1 << 0,
            Self::Change => 1 << 1,
            Self::Input => 1 << 2,
        }
    }
}

/// 一个元素上已挂载的用户动作集合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotActions(u8);

impl SnapshotActions {
    /// runtime 专用：登记一个已挂载的用户动作。
    #[doc(hidden)]
    pub fn insert(&mut self, action: SnapshotAction) {
        self.0 |= action.bit();
    }

    /// 集合是否为空。
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 指定动作是否在集合中。
    pub const fn contains(self, action: SnapshotAction) -> bool {
        self.0 & action.bit() != 0
    }

    /// 按固定顺序遍历已挂载的动作。
    pub fn iter(self) -> impl Iterator<Item = SnapshotAction> {
        [
            SnapshotAction::Click,
            SnapshotAction::Change,
            SnapshotAction::Input,
        ]
        .into_iter()
        .filter(move |action| self.contains(*action))
    }
}

/// 文本输入控件的本地编辑状态；caret 与 selection 以字符数计。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEditState {
    pub(crate) caret: usize,
    pub(crate) anchor: usize,
    pub(crate) selection: Option<(usize, usize)>,
    pub(crate) preedit: Option<String>,
    pub(crate) composition: Option<(usize, usize)>,
}

impl TextEditState {
    /// runtime 专用：发布文本输入控件某一帧的本地编辑状态。
    #[doc(hidden)]
    pub fn new(
        caret: usize,
        anchor: usize,
        selection: Option<(usize, usize)>,
        preedit: Option<String>,
        composition: Option<(usize, usize)>,
    ) -> Self {
        Self {
            caret,
            anchor,
            selection,
            preedit,
            composition,
        }
    }

    /// 选择的活动端（焦点）；折叠时与 `anchor` 相同。
    pub const fn caret(&self) -> usize {
        self.caret
    }

    /// 选择的活动端（焦点）；折叠时等于 `caret`。Shift 扩展选择时另一端保持不动。
    pub const fn anchor(&self) -> usize {
        self.anchor
    }

    /// 归一化的选择区间，未选择时为 `None`。折叠的 `None` 与
    /// `Some((c, c))` 表示同一位置：`set_caret` 只在实际移动时写入
    /// `(offset, offset)`，等位写入保持已有编码。
    pub const fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    /// 非空选择区间（`start < end`）；未选择或折叠为 `Some((c, c))` 时返回 `None`。
    pub const fn non_empty_selection(&self) -> Option<(usize, usize)> {
        match self.selection {
            Some((start, end)) if start < end => Some((start, end)),
            _ => None,
        }
    }

    /// 是否存在非空选择区间（`start < end`）。
    pub const fn has_non_empty_selection(&self) -> bool {
        self.non_empty_selection().is_some()
    }

    /// 组合中的 preedit 文本；未组合时为 `None`。
    pub fn preedit(&self) -> Option<&str> {
        self.preedit.as_deref()
    }

    /// 组合替换的字符区间（`start..end`，按当前值计）；未组合时为 `None`。
    /// 提交时会用 preedit 替换该区间。
    pub const fn composition(&self) -> Option<(usize, usize)> {
        self.composition
    }
}

/// 一个已解析的呈现属性。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotAttr {
    pub(crate) name: &'static str,
    pub(crate) value: SnapshotValue,
}

impl SnapshotAttr {
    /// runtime 专用：构建一个已解析的呈现属性。
    #[doc(hidden)]
    pub fn new(name: &'static str, value: SnapshotValue) -> Self {
        Self { name, value }
    }

    /// runtime 专用：用已提交的本地状态覆盖属性值。
    #[doc(hidden)]
    pub fn set_value(&mut self, value: SnapshotValue) {
        self.value = value;
    }

    /// 属性名。
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// 属性值。
    pub const fn value(&self) -> &SnapshotValue {
        &self.value
    }

    /// 若属性值是文本，返回其内容。
    pub fn as_text(&self) -> Option<&str> {
        self.value.as_text()
    }

    /// 若属性值是布尔，返回其内容。
    pub fn as_bool(&self) -> Option<bool> {
        self.value.as_bool()
    }

    /// 若属性值是矢量图标句柄，返回其内容。
    pub const fn as_icon(&self) -> Option<zenui_asset::IconGlyph> {
        self.value.as_icon()
    }

    /// 若属性值是图像句柄，返回其内容。
    pub const fn as_image(&self) -> Option<zenui_asset::ImageHandle> {
        self.value.as_image()
    }
}

/// 已解析属性的类型化值（编译期锁死 24 B / 8 B 对齐，覆盖静态/共享文本、布尔、图标与图像句柄）。
#[derive(Clone, Debug)]
pub enum SnapshotValue {
    /// 静态文本值（零堆分配）。
    StaticText(&'static str),
    /// 共享堆文本值（`Arc<str>`）。
    SharedText(std::sync::Arc<str>),
    /// 布尔值。
    Bool(bool),
    /// 编译期矢量图标句柄（8 B Copy）。
    Icon(zenui_asset::IconGlyph),
    /// 2D 图像内容句柄（16 B Copy）。
    Image(zenui_asset::ImageHandle),
}

const _: () = assert!(std::mem::size_of::<SnapshotValue>() == 24);
const _: () = assert!(std::mem::align_of::<SnapshotValue>() == 8);

impl PartialEq for SnapshotValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::StaticText(a), Self::StaticText(b)) => a == b,
            (Self::SharedText(a), Self::SharedText(b)) => {
                std::sync::Arc::ptr_eq(a, b) || a.as_ref() == b.as_ref()
            }
            (Self::StaticText(a), Self::SharedText(b))
            | (Self::SharedText(b), Self::StaticText(a)) => *a == b.as_ref(),
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Icon(a), Self::Icon(b)) => a == b,
            (Self::Image(a), Self::Image(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for SnapshotValue {}

impl SnapshotValue {
    /// 由任意字符串构造共享文本值。
    #[must_use]
    pub fn text(value: impl Into<std::sync::Arc<str>>) -> Self {
        Self::SharedText(value.into())
    }

    /// 由编译期静态字符串构造零堆分配文本值。
    #[must_use]
    pub const fn static_text(value: &'static str) -> Self {
        Self::StaticText(value)
    }

    /// 若值是文本，返回其内容。
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::StaticText(text) => Some(text),
            Self::SharedText(text) => Some(text.as_ref()),
            Self::Bool(_) | Self::Icon(_) | Self::Image(_) => None,
        }
    }

    /// 若值是布尔，返回其内容。
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            Self::StaticText(_) | Self::SharedText(_) | Self::Icon(_) | Self::Image(_) => None,
        }
    }

    /// 若值是矢量图标句柄，返回其内容。
    pub const fn as_icon(&self) -> Option<zenui_asset::IconGlyph> {
        match self {
            Self::Icon(glyph) => Some(*glyph),
            Self::StaticText(_) | Self::SharedText(_) | Self::Bool(_) | Self::Image(_) => None,
        }
    }

    /// 若值是图像句柄，返回其内容。
    pub const fn as_image(&self) -> Option<zenui_asset::ImageHandle> {
        match self {
            Self::Image(handle) => Some(*handle),
            Self::StaticText(_) | Self::SharedText(_) | Self::Bool(_) | Self::Icon(_) => None,
        }
    }
}
