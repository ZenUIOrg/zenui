//! listbox 项描述：选项、分组、分隔线与项的显示属性。
//!
//! 描述类型只携带数据：稳定键、标签、禁用标记与助记符。键在整张列表里
//! 唯一，是选择值、`on_change` 与受控值使用的业务身份；标签只参与显示、
//! typeahead 与辅助技术名称。分组与分隔线只影响呈现和阅读顺序，不进入
//! 选择模型。

/// 一个可选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListOption {
    key: String,
    label: String,
    disabled: bool,
    access_key: Option<char>,
}

impl ListOption {
    /// 用稳定键与显示标签创建选项。
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            disabled: false,
            access_key: None,
        }
    }

    /// 设置禁用标记；禁用项不可聚焦、不可选择，也不参与 typeahead。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 声明 Alt 助记符；列表打开时经普通 click 激活路径生效。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub(crate) fn access_key_char(&self) -> Option<char> {
        self.access_key
    }
}

/// 一个有名称的选项分组。
///
/// 组标签渲染在组内选项之前；组内选项仍属于同一张列表的选择容器与导航
/// 顺序，分组不建立嵌套的选择范围。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGroup {
    label: String,
    options: Vec<ListOption>,
}

impl ListGroup {
    /// 用组名称与组内选项创建分组。
    pub fn new(label: impl Into<String>, options: impl IntoIterator<Item = ListOption>) -> Self {
        Self {
            label: label.into(),
            options: options.into_iter().collect(),
        }
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn options(&self) -> &[ListOption] {
        &self.options
    }
}

/// 列表中的一条呈现项。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListEntry {
    /// 一个可选项。
    Option(ListOption),
    /// 一个有名称的选项分组。
    Group(ListGroup),
    /// 分隔线；不参与导航、typeahead 与选择。
    Separator,
}

impl ListEntry {
    /// 一个可选项。
    pub fn option(option: ListOption) -> Self {
        Self::Option(option)
    }

    /// 一个有名称的选项分组。
    pub fn group(group: ListGroup) -> Self {
        Self::Group(group)
    }

    /// 分隔线。
    pub const fn separator() -> Self {
        Self::Separator
    }
}

impl From<ListOption> for ListEntry {
    fn from(option: ListOption) -> Self {
        Self::Option(option)
    }
}

impl From<ListGroup> for ListEntry {
    fn from(group: ListGroup) -> Self {
        Self::Group(group)
    }
}
