//! 菜单项描述：动作、复选、单选、子菜单、分隔线与分组。
//!
//! 描述类型只携带数据：稳定键、标签、初始勾选值、快捷键与禁用标记。键在
//! 一整棵菜单里唯一，是 `on_select`、受控勾选值与 `MenuHandle` 查询使用的
//! 业务身份；标签只参与显示、typeahead 与辅助技术名称。

/// 一个动作项：激活时产生一次选择回调。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    key: String,
    label: String,
    disabled: bool,
    shortcut: Option<String>,
    icon: Option<zenui_asset::IconGlyph>,
    access_key: Option<char>,
}

impl MenuItem {
    /// 用稳定键与显示标签创建动作项。
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            disabled: false,
            shortcut: None,
            icon: None,
            access_key: None,
        }
    }

    /// 设置右侧显示的快捷键文本；它只用于显示，不建立键盘绑定。
    #[must_use]
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// 在标签前放置一个编译期矢量装饰图标。
    #[must_use]
    pub fn icon(mut self, icon: zenui_asset::IconGlyph) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 声明 Alt 助记符；菜单打开时经普通 click 激活路径生效。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 设置禁用标记；禁用项不可聚焦、不可悬停激活，也不参与 typeahead。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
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

    pub(crate) fn shortcut_text(&self) -> Option<&str> {
        self.shortcut
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }

    pub(crate) fn icon_glyph(&self) -> Option<zenui_asset::IconGlyph> {
        self.icon
    }

    pub(crate) fn access_key_char(&self) -> Option<char> {
        self.access_key
    }
}

/// 一个复选项：每次激活翻转自身的勾选值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuCheckboxItem {
    key: String,
    label: String,
    checked: bool,
    disabled: bool,
    shortcut: Option<String>,
    icon: Option<zenui_asset::IconGlyph>,
    access_key: Option<char>,
}

impl MenuCheckboxItem {
    /// 用稳定键、显示标签与初始勾选值创建复选项。
    pub fn new(key: impl Into<String>, label: impl Into<String>, checked: bool) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            checked,
            disabled: false,
            shortcut: None,
            icon: None,
            access_key: None,
        }
    }

    /// 设置右侧显示的快捷键文本。
    #[must_use]
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// 在标签前放置装饰图标。
    #[must_use]
    pub fn icon(mut self, icon: zenui_asset::IconGlyph) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 声明 Alt 助记符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 设置禁用标记。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn checked(&self) -> bool {
        self.checked
    }

    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub(crate) fn shortcut_text(&self) -> Option<&str> {
        self.shortcut
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }

    pub(crate) fn icon_glyph(&self) -> Option<zenui_asset::IconGlyph> {
        self.icon
    }

    pub(crate) fn access_key_char(&self) -> Option<char> {
        self.access_key
    }
}

/// 一个单选项：同层同组至多一项勾选。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuRadioItem {
    key: String,
    label: String,
    group: String,
    checked: bool,
    disabled: bool,
    shortcut: Option<String>,
    icon: Option<zenui_asset::IconGlyph>,
    access_key: Option<char>,
}

impl MenuRadioItem {
    /// 用稳定键、显示标签、组标识与初始勾选值创建单选项。
    ///
    /// 组只在同一菜单层级内比较；不同层可以复用同一组名。
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        group: impl Into<String>,
        checked: bool,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            group: group.into(),
            checked,
            disabled: false,
            shortcut: None,
            icon: None,
            access_key: None,
        }
    }

    /// 设置右侧显示的快捷键文本。
    #[must_use]
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// 在标签前放置装饰图标。
    #[must_use]
    pub fn icon(mut self, icon: zenui_asset::IconGlyph) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 声明 Alt 助记符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 设置禁用标记。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn group(&self) -> &str {
        &self.group
    }

    pub(crate) fn checked(&self) -> bool {
        self.checked
    }

    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub(crate) fn shortcut_text(&self) -> Option<&str> {
        self.shortcut
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    }

    pub(crate) fn icon_glyph(&self) -> Option<zenui_asset::IconGlyph> {
        self.icon
    }

    pub(crate) fn access_key_char(&self) -> Option<char> {
        self.access_key
    }
}

/// 一个子菜单项：展开后是一层新的导航状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSubmenu {
    key: String,
    label: String,
    entries: Vec<MenuEntry>,
    disabled: bool,
    icon: Option<zenui_asset::IconGlyph>,
    access_key: Option<char>,
}

impl MenuSubmenu {
    /// 用稳定键、显示标签与子项创建子菜单项。
    pub fn new(
        key: impl Into<String>,
        label: impl Into<String>,
        entries: impl IntoIterator<Item = MenuEntry>,
    ) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            entries: entries.into_iter().collect(),
            disabled: false,
            icon: None,
            access_key: None,
        }
    }

    /// 在标签前放置装饰图标。
    #[must_use]
    pub fn icon(mut self, icon: zenui_asset::IconGlyph) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 声明 Alt 助记符。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 设置禁用标记。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn entries(&self) -> &[MenuEntry] {
        &self.entries
    }

    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub(crate) fn icon_glyph(&self) -> Option<zenui_asset::IconGlyph> {
        self.icon
    }

    pub(crate) fn access_key_char(&self) -> Option<char> {
        self.access_key
    }
}

/// 一个有名称的分组；组内项与同层其它项共享导航顺序。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuGroup {
    label: String,
    entries: Vec<MenuEntry>,
}

impl MenuGroup {
    /// 用组名称与组内项创建分组。
    pub fn new(label: impl Into<String>, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        Self {
            label: label.into(),
            entries: entries.into_iter().collect(),
        }
    }

    pub(crate) fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn entries(&self) -> &[MenuEntry] {
        &self.entries
    }
}

/// 菜单一层中的一项。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MenuEntry {
    /// 动作项。
    Action(MenuItem),
    /// 复选项。
    Checkbox(MenuCheckboxItem),
    /// 单选项。
    Radio(MenuRadioItem),
    /// 子菜单项。
    Submenu(MenuSubmenu),
    /// 分隔线；不参与导航与 typeahead。
    Separator,
    /// 有名称的分组；组内项参与同一层的导航顺序。
    Group(MenuGroup),
}

impl MenuEntry {
    /// 动作项。
    pub fn action(item: MenuItem) -> Self {
        Self::Action(item)
    }

    /// 复选项。
    pub fn checkbox(item: MenuCheckboxItem) -> Self {
        Self::Checkbox(item)
    }

    /// 单选项。
    pub fn radio(item: MenuRadioItem) -> Self {
        Self::Radio(item)
    }

    /// 子菜单项。
    pub fn submenu(item: MenuSubmenu) -> Self {
        Self::Submenu(item)
    }

    /// 分隔线。
    pub const fn separator() -> Self {
        Self::Separator
    }

    /// 有名称的分组。
    pub fn group(group: MenuGroup) -> Self {
        Self::Group(group)
    }
}

impl From<MenuItem> for MenuEntry {
    fn from(item: MenuItem) -> Self {
        Self::Action(item)
    }
}

impl From<MenuCheckboxItem> for MenuEntry {
    fn from(item: MenuCheckboxItem) -> Self {
        Self::Checkbox(item)
    }
}

impl From<MenuRadioItem> for MenuEntry {
    fn from(item: MenuRadioItem) -> Self {
        Self::Radio(item)
    }
}

impl From<MenuSubmenu> for MenuEntry {
    fn from(item: MenuSubmenu) -> Self {
        Self::Submenu(item)
    }
}

impl From<MenuGroup> for MenuEntry {
    fn from(group: MenuGroup) -> Self {
        Self::Group(group)
    }
}
