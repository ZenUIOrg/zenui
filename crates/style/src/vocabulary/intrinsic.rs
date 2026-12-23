//! intrinsic 标签登记。

use super::{UnknownName, VocabularyKind};

/// `view!` 的 intrinsic 标签。
///
/// 组件标签（PascalCase）与控制标签 `Show`、`For` 不在此列：它们由宏单独处理，
/// 不产生场景元素。标签名区分大小写，intrinsic 目前没有旧别名。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Intrinsic {
    /// 通用容器；布局、背景、边框与 `role` 都落在它上面。
    View,
    /// 表单容器；聚焦输入中的 Enter 向最近的 `form` 派发提交。
    Form,
    /// 文本容器；文本整形、换行与 caret 几何来自它的内容。
    Text,
    /// 按钮；指针点击与键盘激活派发点击事件。
    Button,
    /// 复选框容器；`checked` 表示勾选状态，可托管自定义勾选图标或作为空控件使用原生 `accent-color` 指示。
    Checkbox,
    /// 单行文本输入叶子；`value` 是受控文本值。
    TextInput,
    /// 窗口内 overlay 容器；逻辑树位置不变，绘制与命中提升到 overlay 层。
    Overlay,
    /// 矢量图标叶子；`name` 选择内建或环境注册表中的图标。
    Icon,
    /// 2D 图像叶子；`name` 选择环境注册表中的已解码图像。
    Image,
}

/// intrinsic 的子节点模型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntrinsicContent {
    /// 接受任意子节点。
    Container,
    /// 不接受子节点；带子节点在场景构建时报错。
    Leaf,
}

/// intrinsic 的登记项：枚举值、canonical 名称与子节点模型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntrinsicDescriptor {
    intrinsic: Intrinsic,
    name: &'static str,
    aliases: &'static [&'static str],
    content: IntrinsicContent,
}

impl IntrinsicDescriptor {
    const fn new(intrinsic: Intrinsic, name: &'static str, content: IntrinsicContent) -> Self {
        Self {
            intrinsic,
            name,
            aliases: &[],
            content,
        }
    }

    /// 这条登记对应的 intrinsic。
    pub const fn intrinsic(self) -> Intrinsic {
        self.intrinsic
    }

    /// canonical 标签名。
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// 仍被接受的旧标签名；intrinsic 目前没有旧别名。
    pub const fn aliases(self) -> &'static [&'static str] {
        self.aliases
    }

    /// 子节点模型。
    pub const fn content(self) -> IntrinsicContent {
        self.content
    }

    /// 名称是否命中 canonical 名称或任一旧名称；区分大小写。
    pub fn matches(self, name: &str) -> bool {
        self.name == name || self.aliases.contains(&name)
    }
}

/// 当前 intrinsic 登记表；顺序即迭代顺序。
pub const INTRINSICS: &[IntrinsicDescriptor] = &[
    IntrinsicDescriptor::new(Intrinsic::View, "view", IntrinsicContent::Container),
    IntrinsicDescriptor::new(Intrinsic::Form, "form", IntrinsicContent::Container),
    IntrinsicDescriptor::new(Intrinsic::Text, "text", IntrinsicContent::Container),
    IntrinsicDescriptor::new(Intrinsic::Button, "button", IntrinsicContent::Container),
    IntrinsicDescriptor::new(Intrinsic::Checkbox, "checkbox", IntrinsicContent::Container),
    IntrinsicDescriptor::new(Intrinsic::TextInput, "text-input", IntrinsicContent::Leaf),
    IntrinsicDescriptor::new(Intrinsic::Overlay, "overlay", IntrinsicContent::Container),
    IntrinsicDescriptor::new(Intrinsic::Icon, "icon", IntrinsicContent::Leaf),
    IntrinsicDescriptor::new(Intrinsic::Image, "image", IntrinsicContent::Leaf),
];

impl Intrinsic {
    /// 按 canonical 标签名查找 intrinsic。
    ///
    /// # Errors
    ///
    /// 名称未登记时返回 [`UnknownName`]，其
    /// [`kind`](UnknownName::kind) 是 [`VocabularyKind::Intrinsic`]。
    pub fn from_name(name: &str) -> Result<Self, UnknownName> {
        INTRINSICS
            .iter()
            .find(|entry| entry.matches(name))
            .map(|entry| entry.intrinsic())
            .ok_or_else(|| UnknownName::new(VocabularyKind::Intrinsic, name))
    }

    /// 这个 intrinsic 的登记项。
    ///
    /// 每个 variant 在 [`INTRINSICS`] 中恰有一条登记；缺登记是 crate 内部错误，
    /// 由本模块的单元测试覆盖。
    pub fn descriptor(self) -> &'static IntrinsicDescriptor {
        INTRINSICS
            .iter()
            .find(|entry| entry.intrinsic() == self)
            .expect("every Intrinsic variant has exactly one INTRINSICS entry")
    }

    /// canonical 标签名。
    pub fn name(self) -> &'static str {
        self.descriptor().name()
    }

    /// 仍被接受的旧标签名；目前为空。
    pub fn aliases(self) -> &'static [&'static str] {
        self.descriptor().aliases()
    }

    /// 子节点模型。
    pub fn content(self) -> IntrinsicContent {
        self.descriptor().content()
    }

    /// 是否不接受子节点。
    pub fn is_leaf(self) -> bool {
        self.content() == IntrinsicContent::Leaf
    }

    /// 是否接受任意子节点。
    pub fn is_container(self) -> bool {
        self.content() == IntrinsicContent::Container
    }
}
