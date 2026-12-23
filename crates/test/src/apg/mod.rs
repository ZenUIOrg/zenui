//! WAI-ARIA APG pattern 校验。
//!
//! 校验读已提交树与辅助功能树——键盘与读屏用户实际遇到的那份元素——按
//! APG 的角色、名称、状态、关系、tab stop 与键盘接口检查挂载结果。它不读
//! 组件内部结构：部件合并后的最终元素带着 `data-slot`，失败信息按槽位指出
//! 是哪个部件缺了哪条契约。
//!
//! ```no_run
//! use zenui_test::{TestApp, apg};
//!
//! let mut app = TestApp::new();
//! # fn mount(app: &mut TestApp) -> zenui::WindowCtx { unimplemented!() }
//! let window = mount(&mut app);
//! let mut view = app.window(window).expect("view");
//! apg::check_patterns(&mut view).expect("every pattern root satisfies its APG contract");
//! ```

mod composite;
mod context;
mod controls;
mod lists;
mod popups;
mod rules;
mod tree;

use std::fmt;

use zenui::presentation::NodeId;
use zenui::style::vocabulary::Role;

use crate::{TestError, TestWindow};
use context::{Checked, Context, Flow};
use tree::PatternTree;

/// 一个 WAI-ARIA APG pattern。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pattern {
    /// 复选框：名称、三态 `checked` 与 Space。
    Checkbox,
    /// 开关：名称、两态 `checked` 与 Space。
    Switch,
    /// 滑块：名称、值范围、方向键与 Home/End。
    Slider,
    /// 展开收起：带 `expanded` 的按钮，Enter 与 Space 切换。
    Disclosure,
    /// 手风琴：标题里的展开按钮，面板由 `controls` 命名。
    Accordion,
    /// 列表框：选项的 `selected`、唯一 tab stop、方向键、Home/End、Space 与 typeahead。
    Listbox,
    /// 标签页：tablist、tab、tabpanel、唯一 tab stop、方向键与激活。
    Tabs,
    /// 单选组：radiogroup、radio、唯一 tab stop 与方向键。
    RadioGroup,
    /// 工具栏：唯一 tab stop 与沿方向的箭头。
    Toolbar,
    /// 树：treeitem、唯一 tab stop、方向键、展开收起与 typeahead。
    Tree,
    /// 菜单：打开的菜单与它的按钮、方向键、typeahead、Escape 与 Enter。
    Menu,
    /// 对话框：名称、焦点在内、模态时 Tab 不离开、Escape 关闭。
    Dialog,
    /// 警告对话框：对话框的契约加 `described-by`。
    AlertDialog,
    /// 组合框：名称、`expanded`、tab stop、弹层、方向键与 Escape。
    Combobox,
    /// 按钮：名称、可聚焦与 Enter/Space 激活（切换按钮另检 `pressed`）。
    Button,
    /// 链接：名称、可聚焦与 Enter 激活。
    Link,
    /// 菜单栏：顶层菜单项的唯一 tab stop 与沿方向箭头导航。
    Menubar,
    /// 轮播：具名区域与导航/分页控件。
    Carousel,
    /// 微调数字输入：名称、值范围与上下/Home/End 步进。
    SpinButton,
    /// 交互式二维网格：名称、行列结构、唯一 tab stop 与二维方向键导航。
    Grid,
    /// 悬停提示：打开的 tooltip 文本、触发器 `described-by` 关联且不夺取焦点。
    Tooltip,
    /// 短时通知：实时区域角色（`status`/`alert`）与非空播报文本。
    Toast,
    /// 窗口分栏手柄：可聚焦带值范围的 `separator` 及方向键/Home/End 调整。
    WindowSplitter,
}

impl Pattern {
    /// APG 里的 pattern 名。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Checkbox => "checkbox",
            Self::Switch => "switch",
            Self::Slider => "slider",
            Self::Disclosure => "disclosure",
            Self::Accordion => "accordion",
            Self::Listbox => "listbox",
            Self::Tabs => "tabs",
            Self::RadioGroup => "radio group",
            Self::Toolbar => "toolbar",
            Self::Tree => "tree view",
            Self::Menu => "menu",
            Self::Dialog => "dialog (modal)",
            Self::AlertDialog => "alert dialog",
            Self::Combobox => "combobox",
            Self::Button => "button",
            Self::Link => "link",
            Self::Menubar => "menubar",
            Self::Carousel => "carousel",
            Self::SpinButton => "spinbutton",
            Self::Grid => "grid",
            Self::Tooltip => "tooltip",
            Self::Toast => "toast",
            Self::WindowSplitter => "window splitter",
        }
    }

    fn check(self) -> fn(&mut Context<'_, '_>, usize) -> Checked {
        match self {
            Self::Checkbox => controls::checkbox,
            Self::Switch => controls::switch,
            Self::Slider => controls::slider,
            Self::Disclosure => controls::disclosure,
            Self::Accordion => controls::accordion,
            Self::Listbox => lists::listbox,
            Self::Tabs => lists::tabs,
            Self::RadioGroup => lists::radio_group,
            Self::Toolbar => lists::toolbar,
            Self::Tree => lists::tree,
            Self::Menu => popups::menu,
            Self::Dialog => |ctx, root| popups::modal(ctx, root, Role::Dialog),
            Self::AlertDialog => |ctx, root| popups::modal(ctx, root, Role::AlertDialog),
            Self::Combobox => popups::combobox,
            Self::Button => controls::button,
            Self::Link => controls::link,
            Self::Menubar => lists::menubar,
            Self::Carousel => controls::carousel,
            Self::SpinButton => controls::spin_button,
            Self::Grid => lists::grid,
            Self::Tooltip => popups::tooltip,
            Self::Toast => controls::toast,
            Self::WindowSplitter => controls::window_splitter,
        }
    }
}

/// 一个元素上缺失的一条契约。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternProblem {
    /// 违反的 pattern。
    pub pattern: Pattern,
    /// 元素描述：部件槽位、标签、角色、名称与结构路径。
    pub element: String,
    /// 缺失的契约。
    pub rule: String,
}

impl fmt::Display for PatternProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "[{}] {}: {}",
            self.pattern.name(),
            self.element,
            self.rule
        )
    }
}

/// 一次校验发现的全部问题。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternReport {
    /// 问题，按发现顺序；同一元素同一契约只出现一次。
    pub problems: Vec<PatternProblem>,
}

impl fmt::Display for PatternReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.problems.len();
        writeln!(
            formatter,
            "the pattern check found {count} problem{}:",
            if count == 1 { "" } else { "s" }
        )?;
        for problem in &self.problems {
            writeln!(formatter, "- {problem}")?;
        }
        Ok(())
    }
}

/// 校验失败。
#[derive(Clone, Debug, PartialEq)]
pub enum PatternError {
    /// 校验过程中测试宿主入口失败。
    Harness(TestError),
    /// 挂载结果违反 pattern 契约。
    Problems(PatternReport),
}

impl fmt::Display for PatternError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Harness(error) => {
                write!(
                    formatter,
                    "the test host failed during the pattern check: {error}"
                )
            }
            Self::Problems(report) => report.fmt(formatter),
        }
    }
}

impl std::error::Error for PatternError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Harness(error) => Some(error),
            Self::Problems(_) => None,
        }
    }
}

/// 树里一个被校验的 pattern 根。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternRoot {
    /// 根元素所属的 pattern。
    pub pattern: Pattern,
    /// 根元素的描述。
    pub element: String,
}

/// 弹层角色：折叠的触发器控制着它们时，触发器由弹层的 pattern 校验。
const POPUP_ROLES: [Role; 8] = [
    Role::Menu,
    Role::Dialog,
    Role::AlertDialog,
    Role::Listbox,
    Role::List,
    Role::Tree,
    Role::Table,
    Role::Grid,
];

/// 校验 `root`（缺省是整棵树）是否符合 `pattern`。
///
/// 弹层必须已经打开；校验会按键、改变已提交状态，并在结束时把能恢复的
/// 焦点与状态放回去。
///
/// # Errors
///
/// 违反契约时返回 [`PatternError::Problems`]，宿主入口失败时返回
/// [`PatternError::Harness`]。
pub fn check_pattern(window: &mut TestWindow<'_>, pattern: Pattern) -> Result<(), PatternError> {
    let problems = run(window, pattern, None).map_err(PatternError::Harness)?;
    if problems.is_empty() {
        Ok(())
    } else {
        Err(PatternError::Problems(PatternReport { problems }))
    }
}

/// 扫描整棵已提交树，校验每个 pattern 根。
///
/// pattern 由元素角色决定：新增组件不需要登记它属于哪个 pattern，只要挂载
/// 出来就会被校验。返回被校验的全部根；没有违反契约时为空错误。
///
/// 弹层里的根先于弹层本身校验：弹层的校验用 Escape 关闭它，关闭后里面的
/// 根不再可见。轮到某个根时它已经不可见，它就被跳过，不计入返回值。
///
/// # Errors
///
/// 任一根违反契约时返回 [`PatternError::Problems`]，宿主入口失败时返回
/// [`PatternError::Harness`]。
pub fn check_patterns(window: &mut TestWindow<'_>) -> Result<Vec<PatternRoot>, PatternError> {
    let tree = PatternTree::read(window).map_err(PatternError::Harness)?;
    let mut roots = Vec::new();
    let mut problems = Vec::new();
    for (pattern, position) in roots_of(&tree).into_iter().rev() {
        let id = tree.node(position).id;
        let current = PatternTree::read(window).map_err(PatternError::Harness)?;
        let Some(position) = current
            .index_of(id)
            .filter(|&position| current.is_shown(position))
        else {
            continue;
        };
        roots.push(PatternRoot {
            pattern,
            element: current.describe(Some(position)),
        });
        let found = if pattern == Pattern::Disclosure {
            run_disclosure(window, id)
        } else {
            run(window, pattern, Some(id))
        }
        .map_err(PatternError::Harness)?;
        problems.extend(found);
    }
    if problems.is_empty() {
        Ok(roots)
    } else {
        Err(PatternError::Problems(PatternReport { problems }))
    }
}

fn run(
    window: &mut TestWindow<'_>,
    pattern: Pattern,
    root: Option<NodeId>,
) -> Result<Vec<PatternProblem>, TestError> {
    let mut ctx = Context::new(window, pattern)?;
    if ctx.tree().len() == 0 {
        return Ok(Vec::new());
    }
    let Some(target) = root.map_or(Some(0), |id| ctx.index(id)) else {
        return Ok(Vec::new());
    };
    let outcome = pattern.check()(&mut ctx, target);
    finish(outcome)?;
    Ok(ctx.into_problems())
}

fn finish(outcome: Checked) -> Result<(), TestError> {
    match outcome {
        Ok(()) | Err(Flow::Stopped) => Ok(()),
        Err(Flow::Harness(error)) => Err(error),
    }
}

/// 展开按钮的扫描入口：控制弹层的触发器由弹层的 pattern 校验。
fn run_disclosure(
    window: &mut TestWindow<'_>,
    id: NodeId,
) -> Result<Vec<PatternProblem>, TestError> {
    let mut ctx = Context::new(window, Pattern::Disclosure)?;
    let Some(position) = ctx.index(id) else {
        return Ok(Vec::new());
    };
    if ctx
        .tree()
        .node(position)
        .relations
        .controls_all
        .iter()
        .copied()
        .any(|target| {
            ctx.tree()
                .index_of(target)
                .is_some_and(|target| !ctx.tree().is_shown(target))
        })
    {
        // 折叠的弹层触发器：它的 `controls` 指向尚未显示的弹层。
        return Ok(Vec::new());
    }
    if ctx.tree().popup_of(position, &POPUP_ROLES).is_some() {
        return Ok(Vec::new());
    }
    let outcome = controls::disclosure(&mut ctx, position);
    finish(outcome)?;
    Ok(ctx.into_problems())
}

/// 树里的 pattern 根：角色决定 pattern。
fn roots_of(tree: &PatternTree) -> Vec<(Pattern, usize)> {
    let mut roots = Vec::new();
    for position in 0..tree.len() {
        if !tree.is_shown(position) {
            continue;
        }
        let node = tree.node(position);
        let pattern = match node.role {
            Some(Role::Checkbox) => Pattern::Checkbox,
            Some(Role::Switch) => Pattern::Switch,
            Some(Role::Slider) => Pattern::Slider,
            Some(Role::RadioGroup) => Pattern::RadioGroup,
            Some(Role::TabList) => Pattern::Tabs,
            Some(Role::Toolbar) => Pattern::Toolbar,
            Some(Role::Tree) => Pattern::Tree,
            Some(Role::Menu) => Pattern::Menu,
            Some(Role::MenuBar) => Pattern::Menubar,
            Some(Role::Dialog) => Pattern::Dialog,
            Some(Role::AlertDialog) => Pattern::AlertDialog,
            Some(Role::Combobox) => Pattern::Combobox,
            Some(Role::SpinButton) => Pattern::SpinButton,
            Some(Role::Grid) => Pattern::Grid,
            Some(Role::Tooltip) => Pattern::Tooltip,
            Some(Role::Separator) if node.focusable && node.value.is_some() => {
                Pattern::WindowSplitter
            }
            Some(Role::Listbox | Role::List)
                if is_selection_list(tree, position) && !is_combobox_popup(tree, position) =>
            {
                Pattern::Listbox
            }
            Some(Role::Button) if node.expanded.is_some() => Pattern::Disclosure,
            Some(Role::Heading)
                if tree
                    .with_role(position, &[Role::Button])
                    .into_iter()
                    .any(|button| tree.node(button).expanded.is_some()) =>
            {
                Pattern::Accordion
            }
            _ => continue,
        };
        roots.push((pattern, position));
    }
    roots
}

/// 组合框的弹层列表由组合框的 pattern 校验：选项由 active descendant 或
/// 移入的焦点指名，列表本身不是独立的列表框。
fn is_combobox_popup(tree: &PatternTree, position: usize) -> bool {
    tree.trigger_of(position)
        .is_some_and(|trigger| tree.node(trigger).role == Some(Role::Combobox))
}

/// 带可选项的列表才是列表框：选项声明 `selected`，或容器声明多选。
fn is_selection_list(tree: &PatternTree, position: usize) -> bool {
    tree.node(position).role == Some(Role::Listbox)
        || tree.node(position).multi_selectable.is_some()
        || tree.scope(position).into_iter().any(|member| {
            member != position
                && matches!(tree.node(member).role, Some(Role::ListItem | Role::Option))
                && tree.node(member).selected.is_some()
        })
}
