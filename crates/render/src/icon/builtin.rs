//! 内建矢量图标集合。
//!
//! 所有字形在 24×24 设计坐标中声明，默认 2 单位描边、圆形端点与圆角连接。
//! 集合是封闭的：新增字形要同时更新 [`BuiltinIcon::ALL`]、`name` 与 `shape`
//! 三处，单元测试固定名称、数量与每个字形的非空性。

use super::{IconCommand, IconPath, IconShape};

/// `view!` 的 `<icon name="…">` 可以选择的内建字形。
///
/// 名称区分大小写。应用可以用 [`IconRegistry`](super::IconRegistry) 以同名
/// 条目替换任一字形；封闭集合只约束内建默认值，不限制注册名称。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltinIcon {
    /// 对勾。
    Check,
    /// 向下箭头。
    ChevronDown,
    /// 向上箭头。
    ChevronUp,
    /// 向左箭头。
    ChevronLeft,
    /// 向右箭头。
    ChevronRight,
    /// 关闭叉号。
    X,
    /// 加号。
    Plus,
    /// 减号。
    Minus,
    /// 可见的眼睛。
    Eye,
    /// 带斜线的眼睛，表示隐藏。
    EyeOff,
    /// 日历。
    Calendar,
    /// 取色管。
    Pipette,
    /// 五角星。
    Star,
    /// 放大镜。
    Search,
    /// 三条横线。
    Menu,
    /// 三个水平点。
    MoreHorizontal,
    /// 两列三行的拖拽手柄。
    DragHandle,
    /// 带缺口的不完整圆环；旋转时表示进行中。
    Loader,
}

impl BuiltinIcon {
    /// 全部内建字形，按登记顺序。
    pub const ALL: &[Self] = &[
        Self::Check,
        Self::ChevronDown,
        Self::ChevronUp,
        Self::ChevronLeft,
        Self::ChevronRight,
        Self::X,
        Self::Plus,
        Self::Minus,
        Self::Eye,
        Self::EyeOff,
        Self::Calendar,
        Self::Pipette,
        Self::Star,
        Self::Search,
        Self::Menu,
        Self::MoreHorizontal,
        Self::DragHandle,
        Self::Loader,
    ];

    /// 按 canonical 名称查找内建字形；区分大小写。
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|icon| icon.name() == name)
    }

    /// canonical 名称。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::ChevronDown => "chevron-down",
            Self::ChevronUp => "chevron-up",
            Self::ChevronLeft => "chevron-left",
            Self::ChevronRight => "chevron-right",
            Self::X => "x",
            Self::Plus => "plus",
            Self::Minus => "minus",
            Self::Eye => "eye",
            Self::EyeOff => "eye-off",
            Self::Calendar => "calendar",
            Self::Pipette => "pipette",
            Self::Star => "star",
            Self::Search => "search",
            Self::Menu => "menu",
            Self::MoreHorizontal => "more-horizontal",
            Self::DragHandle => "drag-handle",
            Self::Loader => "loader",
        }
    }

    /// 字形是否表达行内方向；只有这类图标值得声明 `mirror-rtl`。
    ///
    /// 镜像仍是显式 opt-in：标记本身不按名称推断，组件按语义选择是否添加。
    pub const fn is_directional(self) -> bool {
        matches!(self, Self::ChevronLeft | Self::ChevronRight)
    }

    /// 构造字形路径。
    pub fn shape(self) -> IconShape {
        match self {
            Self::Check => check(),
            Self::ChevronDown => chevron_down(),
            Self::ChevronUp => chevron_up(),
            Self::ChevronLeft => chevron_left(),
            Self::ChevronRight => chevron_right(),
            Self::X => x(),
            Self::Plus => plus(),
            Self::Minus => minus(),
            Self::Eye => eye(),
            Self::EyeOff => eye_off(),
            Self::Calendar => calendar(),
            Self::Pipette => pipette(),
            Self::Star => star(),
            Self::Search => search(),
            Self::Menu => menu(),
            Self::MoreHorizontal => more_horizontal(),
            Self::DragHandle => drag_handle(),
            Self::Loader => loader(),
        }
    }
}

fn shape(paths: impl IntoIterator<Item = IconPath>) -> IconShape {
    IconShape::new(paths)
}

fn polyline(points: &[(f32, f32)]) -> IconPath {
    let mut commands = Vec::with_capacity(points.len());
    for (index, &(x, y)) in points.iter().enumerate() {
        commands.push(if index == 0 {
            IconCommand::move_to(x, y)
        } else {
            IconCommand::line_to(x, y)
        });
    }
    IconPath::stroked(commands)
}

fn closed_polyline(points: &[(f32, f32)]) -> IconPath {
    let mut commands = Vec::with_capacity(points.len() + 1);
    for (index, &(x, y)) in points.iter().enumerate() {
        commands.push(if index == 0 {
            IconCommand::move_to(x, y)
        } else {
            IconCommand::line_to(x, y)
        });
    }
    commands.push(IconCommand::Close);
    IconPath::stroked(commands)
}

fn line(x1: f32, y1: f32, x2: f32, y2: f32) -> IconPath {
    polyline(&[(x1, y1), (x2, y2)])
}

/// 四段三次贝塞尔逼近的整圆；填充与描边共用。
fn circle(cx: f32, cy: f32, radius: f32) -> Vec<IconCommand> {
    // 圆上四分之一弧的控制点偏移：4/3·tan(π/8)。
    let k = radius * 0.552_284_8;
    vec![
        IconCommand::move_to(cx + radius, cy),
        IconCommand::cubic_to(cx + radius, cy + k, cx + k, cy + radius, cx, cy + radius),
        IconCommand::cubic_to(cx - k, cy + radius, cx - radius, cy + k, cx - radius, cy),
        IconCommand::cubic_to(cx - radius, cy - k, cx - k, cy - radius, cx, cy - radius),
        IconCommand::cubic_to(cx + k, cy - radius, cx + radius, cy - k, cx + radius, cy),
        IconCommand::Close,
    ]
}

fn circle_path(cx: f32, cy: f32, radius: f32) -> IconPath {
    IconPath::stroked(circle(cx, cy, radius))
}

fn dot(cx: f32, cy: f32, radius: f32) -> IconPath {
    IconPath::filled(circle(cx, cy, radius))
}

fn check() -> IconShape {
    shape([polyline(&[(4.5, 12.5), (9.5, 17.5), (19.5, 7.0)])])
}

fn chevron_down() -> IconShape {
    shape([polyline(&[(5.5, 9.0), (12.0, 15.5), (18.5, 9.0)])])
}

fn chevron_up() -> IconShape {
    shape([polyline(&[(5.5, 15.5), (12.0, 9.0), (18.5, 15.5)])])
}

fn chevron_left() -> IconShape {
    shape([polyline(&[(15.5, 5.5), (9.0, 12.0), (15.5, 18.5)])])
}

fn chevron_right() -> IconShape {
    shape([polyline(&[(8.5, 5.5), (15.0, 12.0), (8.5, 18.5)])])
}

fn x() -> IconShape {
    shape([line(6.0, 6.0, 18.0, 18.0), line(18.0, 6.0, 6.0, 18.0)])
}

fn plus() -> IconShape {
    shape([line(12.0, 5.0, 12.0, 19.0), line(5.0, 12.0, 19.0, 12.0)])
}

fn minus() -> IconShape {
    shape([line(5.0, 12.0, 19.0, 12.0)])
}

fn eye() -> IconShape {
    shape([eye_outline(), circle_path(12.0, 12.0, 3.2)])
}

fn eye_off() -> IconShape {
    shape([
        eye_outline(),
        circle_path(12.0, 12.0, 3.2),
        line(3.0, 3.0, 21.0, 21.0),
    ])
}

fn eye_outline() -> IconPath {
    IconPath::stroked([
        IconCommand::move_to(2.5, 12.0),
        IconCommand::cubic_to(5.5, 6.8, 8.6, 5.0, 12.0, 5.0),
        IconCommand::cubic_to(15.4, 5.0, 18.5, 6.8, 21.5, 12.0),
        IconCommand::cubic_to(18.5, 17.2, 15.4, 19.0, 12.0, 19.0),
        IconCommand::cubic_to(8.6, 19.0, 5.5, 17.2, 2.5, 12.0),
        IconCommand::Close,
    ])
}

fn calendar() -> IconShape {
    shape([
        closed_polyline(&[(4.0, 6.0), (20.0, 6.0), (20.0, 20.0), (4.0, 20.0)]),
        line(8.0, 3.5, 8.0, 8.5),
        line(16.0, 3.5, 16.0, 8.5),
        line(4.0, 10.5, 20.0, 10.5),
    ])
}

fn pipette() -> IconShape {
    shape([
        closed_polyline(&[
            (3.0, 21.0),
            (6.5, 20.0),
            (20.5, 6.0),
            (18.0, 3.5),
            (4.0, 17.5),
        ]),
        line(13.5, 7.0, 17.0, 10.5),
    ])
}

fn star() -> IconShape {
    shape([closed_polyline(&[
        (12.0, 3.0),
        (14.2, 9.0),
        (20.5, 9.2),
        (15.5, 13.1),
        (17.3, 19.3),
        (12.0, 15.7),
        (6.7, 19.3),
        (8.5, 13.1),
        (3.5, 9.2),
        (9.8, 9.0),
    ])])
}

fn search() -> IconShape {
    shape([circle_path(10.5, 10.5, 6.5), line(15.2, 15.2, 20.0, 20.0)])
}

fn menu() -> IconShape {
    shape([
        line(4.0, 6.5, 20.0, 6.5),
        line(4.0, 12.0, 20.0, 12.0),
        line(4.0, 17.5, 20.0, 17.5),
    ])
}

fn more_horizontal() -> IconShape {
    shape([
        dot(5.0, 12.0, 1.4),
        dot(12.0, 12.0, 1.4),
        dot(19.0, 12.0, 1.4),
    ])
}

fn drag_handle() -> IconShape {
    shape([
        dot(9.0, 5.5, 1.3),
        dot(15.0, 5.5, 1.3),
        dot(9.0, 12.0, 1.3),
        dot(15.0, 12.0, 1.3),
        dot(9.0, 18.5, 1.3),
        dot(15.0, 18.5, 1.3),
    ])
}

/// 从顶部顺时针四分之三圈的圆环；缺口让旋转可见。
fn loader() -> IconShape {
    shape([IconPath::stroked([
        IconCommand::move_to(12.0, 4.0),
        IconCommand::cubic_to(16.418, 4.0, 20.0, 7.582, 20.0, 12.0),
        IconCommand::cubic_to(20.0, 16.418, 16.418, 20.0, 12.0, 20.0),
        IconCommand::cubic_to(7.582, 20.0, 4.0, 16.418, 4.0, 12.0),
    ])])
}
