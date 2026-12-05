//! `zenui-test` 的公开错误类型。

use std::fmt;

use zenui::presentation::NodeId;
use zenui::{
    CatalogError, CommandError, DispatchError, FileDialogRequestError, MountError, SessionError,
    WindowError,
};
use zenui_host::ClipboardError;
use zenui_render::{SceneError, TextAssetError};

/// 测试宿主入口的失败。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum TestError {
    /// 窗口请求或窗口读取失败。
    Window(WindowError),
    /// 会话请求失败。
    Session(SessionError),
    /// 挂载、刷新或快照读取失败。
    Mount(MountError),
    /// 直接原语或 Intent 派发失败。
    Dispatch(DispatchError),
    /// 窗口目录声明失败。
    Catalog(CatalogError),
    /// 菜单、托盘或应用命令失败。
    Command(CommandError),
    /// 宿主剪贴板读写失败。
    Clipboard(ClipboardError),
    /// 完成文件对话框请求失败。
    FileDialog(FileDialogRequestError),
    /// 坐标没有命中任何场景元素。
    NoHit {
        /// 查询的 x 坐标。
        x: f32,
        /// 查询的 y 坐标。
        y: f32,
    },
    /// 场景构建或视口构造失败。
    Scene(SceneError),
    /// 目标节点不是当前场景里的可滚动容器。
    NotScrollContainer(NodeId),
    /// 随包字体或应用字体资产无效。
    TextAssets(TextAssetError),
    /// 标签查找失败。
    Lookup(LookupError),
    /// 窗口专属方法在 headless 根树上调用。
    NotAWindow,
    /// 目标窗口已经关闭或不属于当前 Runtime。
    Closed(&'static str),
    /// headless 根树没有焦点节点，keydown 没有目标。
    NoFocus,
    /// 按键序列里的名称不是已登记的写法。
    UnknownKey(String),
    /// 当前没有可读取的已提交树。
    NoInterface,
    /// 受控观察与锚点事实反馈未在有界轮数内收敛。
    FactFeedback,
    /// 结算阶段收集到处理器错误；阶段名标识失败来源。
    ///
    /// 已提交阶段不回退：错误只表示某次观察或事实处理器失败，调用方可以
    /// 继续读取报告中的其余阶段。
    Report {
        /// 产生报告的阶段，例如 `settle`。
        phase: &'static str,
        /// 按观察轮次与接收者顺序保留的错误。
        errors: Vec<zenui::TurnError>,
    },
}

impl fmt::Display for TestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Window(error) => write!(formatter, "window error: {error}"),
            Self::Session(error) => write!(formatter, "session error: {error}"),
            Self::Mount(error) => write!(formatter, "mount error: {error}"),
            Self::Dispatch(error) => write!(formatter, "dispatch error: {error}"),
            Self::Catalog(error) => write!(formatter, "catalog error: {error}"),
            Self::Command(error) => write!(formatter, "command error: {error}"),
            Self::Clipboard(error) => write!(formatter, "clipboard error: {error}"),
            Self::FileDialog(error) => write!(formatter, "file dialog error: {error}"),
            Self::NoHit { x, y } => write!(formatter, "no scene element is at ({x}, {y})"),
            Self::Scene(error) => write!(formatter, "scene error: {error}"),
            Self::NotScrollContainer(node) => {
                write!(formatter, "the node {node:?} is not a scroll container")
            }
            Self::TextAssets(error) => write!(formatter, "text asset error: {error}"),
            Self::Lookup(error) => error.fmt(formatter),
            Self::NotAWindow => formatter.write_str("the operation requires a window target"),
            Self::Closed(key) => write!(formatter, "the window `{key}` is closed"),
            Self::NoFocus => formatter.write_str("the headless root has no focused node"),
            Self::UnknownKey(name) => write!(formatter, "`{name}` is not a key name"),
            Self::NoInterface => formatter.write_str("no committed interface is available"),
            Self::FactFeedback => {
                formatter.write_str("overlay observation/fact feedback did not converge")
            }
            Self::Report { phase, errors } => {
                write!(
                    formatter,
                    "{phase} reported {} handler error(s)",
                    errors.len()
                )?;
                if let Some(first) = errors.first() {
                    write!(formatter, "; first: {first}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for TestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Window(error) => Some(error),
            Self::Session(error) => Some(error),
            Self::Mount(error) => Some(error),
            Self::Dispatch(error) => Some(error),
            Self::Catalog(error) => Some(error),
            Self::Command(error) => Some(error),
            Self::Clipboard(error) => Some(error),
            Self::FileDialog(error) => Some(error),
            Self::NoHit { .. } => None,
            Self::Scene(error) => Some(error),
            Self::NotScrollContainer(_) => None,
            Self::TextAssets(error) => Some(error),
            Self::Lookup(error) => Some(error),
            Self::NotAWindow
            | Self::Closed(_)
            | Self::NoFocus
            | Self::UnknownKey(_)
            | Self::NoInterface
            | Self::FactFeedback
            | Self::Report { .. } => None,
        }
    }
}

impl From<WindowError> for TestError {
    fn from(error: WindowError) -> Self {
        Self::Window(error)
    }
}

impl From<SessionError> for TestError {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

impl From<MountError> for TestError {
    fn from(error: MountError) -> Self {
        Self::Mount(error)
    }
}

impl From<DispatchError> for TestError {
    fn from(error: DispatchError) -> Self {
        Self::Dispatch(error)
    }
}

impl From<CatalogError> for TestError {
    fn from(error: CatalogError) -> Self {
        Self::Catalog(error)
    }
}

impl From<CommandError> for TestError {
    fn from(error: CommandError) -> Self {
        Self::Command(error)
    }
}

impl From<ClipboardError> for TestError {
    fn from(error: ClipboardError) -> Self {
        Self::Clipboard(error)
    }
}

impl From<FileDialogRequestError> for TestError {
    fn from(error: FileDialogRequestError) -> Self {
        Self::FileDialog(error)
    }
}

impl From<SceneError> for TestError {
    fn from(error: SceneError) -> Self {
        Self::Scene(error)
    }
}

impl From<TextAssetError> for TestError {
    fn from(error: TextAssetError) -> Self {
        Self::TextAssets(error)
    }
}

impl From<LookupError> for TestError {
    fn from(error: LookupError) -> Self {
        Self::Lookup(error)
    }
}

/// 标签查找失败。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LookupError {
    /// 当前树中没有 `label` 等于该值的元素。
    NotFound(String),
    /// 同一棵树中有多个元素使用同一个标签。
    Ambiguous {
        /// 查询的标签。
        label: String,
        /// 匹配数量。
        count: usize,
    },
}

impl fmt::Display for LookupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(label) => write!(formatter, "no element is labelled `{label}`"),
            Self::Ambiguous { label, count } => {
                write!(formatter, "{count} elements are labelled `{label}`")
            }
        }
    }
}

impl std::error::Error for LookupError {}
