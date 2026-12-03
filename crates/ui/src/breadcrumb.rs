//! `Breadcrumb`：层级路径的面包屑导航。
//!
//! 链接成员复用 `Link` 的同一个可按下适配器：Tab、Enter/Space、助记符与
//! 指针激活都只有一条路径。当前页是普通文本，不进入焦点顺序；用户因此
//! 只在一串链接之间移动。分隔符是方向性装饰图标，在 RTL 中随阅读方向
//! 镜像。
//!
//! 组件在挂载期固定成员，不读取布局几何：没有“空间不足才折叠”的自动
//! 溢出。默认策略是整行换行；需要单行时应用显式给出 `max_items`，组件
//! 保留首项、一个省略号与末尾的当前链路。被折叠的链接不进入场景与辅助
//! 功能树，应用应为这些目标提供另一条可达路径。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{MountError, Read, element_ref};
use zenui_style::vocabulary::Role;
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{PlanNode, semantic_label, semantic_role, styled_element};

use crate::action::{ActivateHandler, LinkOptions, icon_node, link_node};

/// 面包屑中的一项：可点击的链接或当前页。
#[derive(Clone)]
pub struct BreadcrumbItem {
    label: String,
    link: Option<ActivateHandler>,
}

impl BreadcrumbItem {
    /// 一个可导航的祖先项。
    pub fn link(label: impl Into<String>, on_click: impl Into<ActivateHandler>) -> Self {
        Self {
            label: label.into(),
            link: Some(on_click.into()),
        }
    }

    /// 当前页；没有动作、没有焦点，发布为普通文本。
    pub fn current(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            link: None,
        }
    }

    /// 可见文本，同时是链接的可访问名称。
    pub fn label(&self) -> &str {
        &self.label
    }
}

impl std::fmt::Debug for BreadcrumbItem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BreadcrumbItem")
            .field("label", &self.label)
            .field("link", &self.link.is_some())
            .finish()
    }
}

/// 面包屑的溢出策略。
///
/// 默认 `Wrap`：所有项参与自然换行，不读取几何，也不假装“按需折叠”。
/// `max_items` 与 `wrap(false)` 是应用对单行布局的显式承诺；组件不把
/// 被折叠的链接挂载成不可见节点。
#[derive(Clone, Debug)]
pub struct BreadcrumbOptions {
    max_items: Option<usize>,
    overflow_label: String,
    wrap: bool,
}

impl Default for BreadcrumbOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl BreadcrumbOptions {
    /// 全部项参与换行，没有折叠。
    pub fn new() -> Self {
        Self {
            max_items: None,
            overflow_label: String::from("Collapsed breadcrumb items"),
            wrap: true,
        }
    }

    /// 最多保留的项数；超过时显示首项、省略号与末尾 `max_items - 1` 项。
    ///
    /// 下限是 2（首项与当前页），省略号本身不计入上限。折叠的链接不进入
    /// 场景与辅助功能树。
    #[must_use]
    pub fn max_items(mut self, max_items: usize) -> Self {
        self.max_items = Some(max_items);
        self
    }

    /// 省略号的辅助技术名称；默认 `Collapsed breadcrumb items`。
    #[must_use]
    pub fn overflow_label(mut self, label: impl Into<String>) -> Self {
        self.overflow_label = label.into();
        self
    }

    /// 是否允许换行；默认 `true`。关闭换行时组件不裁剪内容，应用负责
    /// 给出足够的宽度或同时设置 `max_items`。
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }
}

/// 面包屑导航。
///
/// `items` 至少一项，最后一项必须是 [`BreadcrumbItem::current`]；更早的
/// 当前项或缺少当前项都会在挂载期拒绝。空白名称同样拒绝。容器是带名称的
/// `group`，链接发布 `link` 角色并进入 Tab 顺序，当前页是 Text，分隔符是
/// 装饰叶。
#[component(root = ::zenui_runtime)]
pub fn Breadcrumb(
    label: impl Into<String>,
    items: Vec<BreadcrumbItem>,
    options: BreadcrumbOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    if label.trim().is_empty() {
        return Err(MountError::Component("Breadcrumb"));
    }
    if items.is_empty() || items.iter().any(|item| item.label.trim().is_empty()) {
        return Err(MountError::Component("Breadcrumb"));
    }
    let last = items.len() - 1;
    for (index, item) in items.iter().enumerate() {
        if (item.link.is_none()) != (index == last) {
            return Err(MountError::Component("Breadcrumb"));
        }
    }
    if let Some(max_items) = options.max_items
        && max_items < 2
    {
        return Err(MountError::Component("Breadcrumb"));
    }
    if options.max_items.is_some() && options.overflow_label.trim().is_empty() {
        return Err(MountError::Component("Breadcrumb"));
    }
    let slots = visible_slots(items.len(), options.max_items);
    let mut children = Vec::with_capacity(slots.len() * 2);
    let mut first = true;
    for slot in slots {
        if !first {
            children.push(icon_node("chevron-right"));
        }
        first = false;
        match slot {
            Slot::Item(index) => {
                let item = items
                    .get(index)
                    .ok_or(MountError::Setup("breadcrumb slot lost its item"))?;
                children.push(match &item.link {
                    Some(on_click) => link_node(
                        element_ref(),
                        item.label.clone(),
                        on_click.clone(),
                        LinkOptions::default(),
                    )?,
                    None => styled_element(
                        "text",
                        Vec::new(),
                        CURRENT_STYLES.as_slice(),
                        Vec::new(),
                        vec![PlanNode::Text(Read::Static(item.label.clone()))],
                    ),
                });
            }
            Slot::Ellipsis => children.push(styled_element(
                "text",
                vec![semantic_label(Read::Static(options.overflow_label.clone()))],
                OVERFLOW_STYLES.as_slice(),
                Vec::new(),
                vec![PlanNode::Text(Read::Static(String::from("…")))],
            )),
        }
    }
    let attrs = vec![
        semantic_role(Role::Group),
        semantic_label(Read::Static(label)),
    ];
    Ok(MountPlan::new(vec![styled_element(
        "view",
        attrs,
        root_styles(options.wrap),
        Vec::new(),
        children,
    )]))
}

/// 可见槽位：项目下标或一个省略号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Item(usize),
    Ellipsis,
}

/// 计算可显示项；折叠时保留首项、省略号与末尾 `max_items - 1` 项。
fn visible_slots(len: usize, max_items: Option<usize>) -> Vec<Slot> {
    let Some(max_items) = max_items else {
        return (0..len).map(Slot::Item).collect();
    };
    if len <= max_items {
        return (0..len).map(Slot::Item).collect();
    }
    let mut slots = Vec::with_capacity(max_items + 1);
    slots.push(Slot::Item(0));
    slots.push(Slot::Ellipsis);
    slots.extend((len - (max_items - 1)..len).map(Slot::Item));
    slots
}

fn root_styles(wrap: bool) -> &'static [StyleDeclaration] {
    if wrap {
        WRAP_STYLES.as_slice()
    } else {
        NOWRAP_STYLES.as_slice()
    }
}

const WRAP_CLASSES: &str = "flex flex-row flex-wrap items-center gap-1";
const NOWRAP_CLASSES: &str = "flex flex-row items-center gap-1";
const CURRENT_CLASSES: &str = "text-sm text-default font-medium";
const OVERFLOW_CLASSES: &str = "text-sm text-muted";

static WRAP_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> = std::sync::LazyLock::new(|| {
    parse_class_literal(WRAP_CLASSES)
        .unwrap_or_else(|errors| panic!("invalid internal Breadcrumb class literal: {errors:?}"))
});
static NOWRAP_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> = std::sync::LazyLock::new(|| {
    parse_class_literal(NOWRAP_CLASSES)
        .unwrap_or_else(|errors| panic!("invalid internal Breadcrumb class literal: {errors:?}"))
});
static CURRENT_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> =
    std::sync::LazyLock::new(|| {
        parse_class_literal(CURRENT_CLASSES).unwrap_or_else(|errors| {
            panic!("invalid internal Breadcrumb class literal: {errors:?}")
        })
    });
static OVERFLOW_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> =
    std::sync::LazyLock::new(|| {
        parse_class_literal(OVERFLOW_CLASSES).unwrap_or_else(|errors| {
            panic!("invalid internal Breadcrumb class literal: {errors:?}")
        })
    });

#[cfg(test)]
mod tests {
    use super::{Slot, visible_slots};

    #[test]
    fn an_explicit_limit_keeps_the_head_the_tail_and_one_ellipsis() {
        assert_eq!(
            visible_slots(6, Some(3)),
            vec![Slot::Item(0), Slot::Ellipsis, Slot::Item(4), Slot::Item(5)]
        );
        assert_eq!(
            visible_slots(3, Some(3)),
            vec![Slot::Item(0), Slot::Item(1), Slot::Item(2)],
            "a trail within the limit is never collapsed"
        );
        assert_eq!(
            visible_slots(4, Some(2)),
            vec![Slot::Item(0), Slot::Ellipsis, Slot::Item(3)]
        );
    }

    #[test]
    fn without_a_limit_every_item_is_visible() {
        assert_eq!(
            visible_slots(3, None),
            vec![Slot::Item(0), Slot::Item(1), Slot::Item(2)]
        );
    }
}
