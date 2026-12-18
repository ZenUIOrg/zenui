//! 场景构建错误。

use std::error::Error;
use std::fmt;

use zenui_presentation::NodeId;
use zenui_style::token::TokenId;
use zenui_style::{Property, StyleValue};

/// 从 presentation snapshot 构建场景时的显式失败。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneError {
    /// viewport 不是有限的逻辑尺寸，或 scale 不是正数。
    InvalidViewport {
        /// 具体拒绝原因。
        reason: &'static str,
    },
    /// 快照中有渲染器没有内建视觉的元素。
    UnsupportedTag {
        /// 该元素的 Node ID。
        node: NodeId,
        /// 未知的 intrinsic 名称。
        tag: &'static str,
    },
    /// 快照中有场景 seam 不理解的属性；不会静默丢弃。
    UnsupportedAttribute {
        /// 携带该属性的元素。
        node: NodeId,
        /// 未知的属性名。
        name: &'static str,
    },
    /// 快照中有场景 seam 不理解的样式声明；不会静默丢弃。
    UnsupportedStyle {
        /// 携带该声明的元素。
        node: NodeId,
        /// 声明影响的属性。
        property: Property,
        /// 声明给出的取值。
        value: StyleValue,
    },
    /// 当前主题没有声明引用的 token 值；不会回退默认值。
    MissingStyleToken {
        /// 携带该声明的元素。
        node: NodeId,
        /// 缺失的主题 token。
        token: TokenId,
    },
    /// 当前主题缺少绘制调色板需要的颜色 token；不会回退默认值。
    MissingThemeToken {
        /// 缺失的主题 token。
        token: TokenId,
    },
    /// leaf intrinsic（`checkbox` / `text-input` / `icon` / `image`）带有子节点。
    UnsupportedContent {
        /// 携带子节点的元素。
        node: NodeId,
        /// 为什么这些内容不受支持。
        reason: &'static str,
    },
    /// `icon` 元素缺少非空的 `name` 属性。
    MissingIconName {
        /// 缺少名称的图标元素。
        node: NodeId,
    },
    /// `icon` 的名称既不是内建图标，也没有在当前环境的注册表中登记。
    UnknownIcon {
        /// 引用未知名称的图标元素。
        node: NodeId,
        /// 快照给出的名称。
        name: String,
    },
    /// `image` 的 `name` 有效，但没有在当前环境的注册表中登记。
    ///
    /// 没有名称或带 `invalid` 状态的图像是占位，不会产生本错误。
    UnknownImage {
        /// 引用未知名称的图像元素。
        node: NodeId,
        /// 快照给出的名称。
        name: String,
    },
    /// `image` 的 `handle` 有效，但没有在当前环境的注册表中登记该内容身份。
    ///
    /// 没有选择器或带 `invalid` 状态的图像是占位，不会产生本错误。内容身份
    /// 随资产构造发布；注册表替换同名条目后旧身份不再命中。
    UnknownImageHandle {
        /// 引用未知内容身份的图像元素。
        node: NodeId,
        /// 快照给出的内容身份数值。
        id: u64,
    },
    /// 快照顶层直接包含裸文本；它没有 Node ID，不能成为场景元素。
    BareRootText,
    /// 尺寸条件出现在无法解析的位置；不会静默当作不成立。
    UnsupportedSizeCondition {
        /// 携带该条件的元素。
        node: NodeId,
        /// 为什么不支持。
        reason: &'static str,
    },
    /// container 尺寸条件在第二次布局后仍未到达固定点。
    ///
    /// 这表示条件依赖它自己控制的尺寸（例如查询的容器宽度随条件结果变化），
    /// 继续布局会震荡；场景显式失败，而不是返回不稳定几何或迭代任意次数。
    SizeConditionCycle {
        /// 激活结果在两次解析之间变化的元素。
        node: NodeId,
        /// 该元素查询的最近声明容器；没有容器时为 `None`。
        container: Option<NodeId>,
    },
    /// overlay 的放置意图或放置相关属性无法解析。
    InvalidPlacement {
        /// 携带无效放置意图的 overlay 元素。
        node: NodeId,
        /// 具体拒绝原因。
        reason: String,
    },
    /// 数据属性的取值无法解析。
    InvalidAttributeValue {
        /// 携带无效属性的元素。
        node: NodeId,
        /// 属性名。
        name: &'static str,
        /// 具体拒绝原因。
        reason: String,
    },
    /// overlay 声明的锚点不是本场景里的已提交元素。
    ///
    /// 运行时构建快照时不会发布已卸载目标的锚点关系；手工快照或指向关闭
    /// overlay 内部的目标会显式失败，而不是退回相邻元素或默认位置。
    MissingAnchor {
        /// 声明锚点的 overlay 元素。
        node: NodeId,
        /// 找不到的锚点目标。
        anchor: NodeId,
    },
    /// 元素声明了未在 `TextAssets` 中登记的字体族。
    UnknownFontFamily {
        /// 携带该声明的元素。
        node: NodeId,
        /// 未登记的字体族名。
        family: String,
    },
    /// Taffy 无法完成布局。
    Layout {
        /// Taffy 给出的错误描述。
        message: String,
    },
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidViewport { reason } => {
                write!(f, "invalid render viewport: {reason}")
            }
            Self::UnsupportedTag { node, tag } => {
                write!(f, "{node:?} has unsupported tag {tag:?}")
            }
            Self::UnsupportedAttribute { node, name } => {
                write!(f, "{node:?} has unsupported attribute {name:?}")
            }
            Self::UnsupportedStyle {
                node,
                property,
                value,
            } => {
                write!(f, "{node:?} has unsupported style {property:?} = {value:?}")
            }
            Self::MissingStyleToken { node, token } => {
                write!(
                    f,
                    "{node:?} references theme token `{}` but the theme has no value",
                    token.name()
                )
            }
            Self::MissingThemeToken { token } => {
                write!(
                    f,
                    "the scene palette needs theme token `{}` but the theme has no value",
                    token.name()
                )
            }
            Self::UnsupportedContent { node, reason } => {
                write!(f, "{node:?} has unsupported content: {reason}")
            }
            Self::MissingIconName { node } => {
                write!(
                    f,
                    "{node:?} is an icon without a non-empty `name` attribute"
                )
            }
            Self::UnknownIcon { node, name } => {
                write!(
                    f,
                    "{node:?} names icon `{name}` but it is neither built in nor registered"
                )
            }
            Self::UnknownImage { node, name } => {
                write!(f, "{node:?} names image `{name}` but it is not registered")
            }
            Self::UnknownImageHandle { node, id } => {
                write!(
                    f,
                    "{node:?} references image handle {id} but no registered asset owns it"
                )
            }
            Self::BareRootText => {
                f.write_str("a top-level text node has no Node ID and cannot enter a scene")
            }
            Self::UnsupportedSizeCondition { node, reason } => {
                write!(f, "{node:?} has an unsupported size condition: {reason}")
            }
            Self::SizeConditionCycle { node, container } => match container {
                Some(container) => write!(
                    f,
                    "{node:?} does not reach a fixed point after the second layout pass: its size conditions depend on container {container:?}"
                ),
                None => write!(
                    f,
                    "{node:?} does not reach a fixed point after the second layout pass: its size conditions depend on the size they control"
                ),
            },
            Self::InvalidPlacement { node, reason } => {
                write!(f, "{node:?} has an invalid overlay placement: {reason}")
            }
            Self::InvalidAttributeValue { node, name, reason } => {
                write!(f, "{node:?} has an invalid {name:?} attribute: {reason}")
            }
            Self::MissingAnchor { node, anchor } => {
                write!(
                    f,
                    "{node:?} is anchored to {anchor:?}, which is not a committed element of this scene"
                )
            }
            Self::UnknownFontFamily { node, family } => {
                write!(
                    f,
                    "{node:?} references font family `{family}` which is not registered in TextAssets"
                )
            }
            Self::Layout { message } => write!(f, "scene layout failed: {message}"),
        }
    }
}

impl Error for SceneError {}
