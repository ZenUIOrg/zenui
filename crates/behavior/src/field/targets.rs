//! 字段的关系与播报目标，以及重复目标的显式错误。

use std::fmt;

use zenui_style::vocabulary::AttrKey;

/// 字段中一个语义角色对应的目标。
///
/// 角色用于拒绝同一目标承担两个语义；它不进入关系语义本身。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FieldPart {
    /// 字段控件本身。
    Control,
    /// 提供名称的 label 元素。
    Label,
    /// 提供详细描述的 description 元素。
    Description,
    /// 呈报错误文本的 error 元素。
    Error,
}

impl FieldPart {
    /// 稳定的开发者可读名称；用于错误文本与测试断言。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Label => "label",
            Self::Description => "description",
            Self::Error => "error",
        }
    }
}

impl fmt::Display for FieldPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// 字段目标配置错误。
///
/// 字段关系与错误播报都依赖元素身份；同一目标承担多个角色时，读屏会把
/// 名称、描述或错误混在一起，因此构造阶段显式拒绝，而不是让运行时的
/// “最后一个绑定”决定语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FieldConfigError {
    /// 两个角色引用了同一个目标；`first` 是声明顺序靠前的角色。
    DuplicateTarget {
        /// 先声明的角色。
        first: FieldPart,
        /// 后声明的角色。
        second: FieldPart,
    },
}

impl fmt::Display for FieldConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateTarget { first, second } => write!(
                f,
                "field targets must be distinct: the {first} and {second} refer to the same element"
            ),
        }
    }
}

impl std::error::Error for FieldConfigError {}

/// 字段的可选关系目标与错误播报目标。
///
/// `T` 是行为选择的目标类型：生产代码通常是
/// [`ElementRef`](zenui_runtime::ElementRef)，测试可用可比较的标签。label
/// 与 description 经 [`FieldTargets::relations`] 投影为
/// `labelled-by`/`described-by`；error 不是关系语义键，它只承载错误元素的
/// 实时区域播报。
///
/// 缺失的目标是合法的：没有 label 的字段不发布名称关系，没有 error 的字段
/// 不产生播报命令。目标未绑定到元素时 runtime 不发布关系，也不回退到
/// 字符串 id 或结构位置。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldTargets<T> {
    label: Option<T>,
    description: Option<T>,
    error: Option<T>,
}

impl<T> FieldTargets<T> {
    /// 没有任何可选目标。
    pub const fn new() -> Self {
        Self {
            label: None,
            description: None,
            error: None,
        }
    }

    /// 设置名称来源关系目标。
    #[must_use]
    pub fn label(mut self, target: T) -> Self {
        self.label = Some(target);
        self
    }

    /// 设置详细描述来源关系目标。
    #[must_use]
    pub fn description(mut self, target: T) -> Self {
        self.description = Some(target);
        self
    }

    /// 设置错误文本的实时区域目标。
    #[must_use]
    pub fn error(mut self, target: T) -> Self {
        self.error = Some(target);
        self
    }

    /// 名称来源目标。
    pub const fn label_target(&self) -> Option<&T> {
        self.label.as_ref()
    }

    /// 描述来源目标。
    pub const fn description_target(&self) -> Option<&T> {
        self.description.as_ref()
    }

    /// 错误播报目标。
    pub const fn error_target(&self) -> Option<&T> {
        self.error.as_ref()
    }

    /// 按 `labelled-by`、`described-by` 顺序投影已声明的关系目标。
    ///
    /// error 不在其中：错误经实时区域播报，不是关系语义键。适配器把每项
    /// 交给 `semantic_relation`，或按需直接绑定到同一关系键。
    pub fn relations(&self) -> impl Iterator<Item = (AttrKey, &T)> + '_ {
        [
            (AttrKey::LabelledBy, self.label.as_ref()),
            (AttrKey::DescribedBy, self.description.as_ref()),
        ]
        .into_iter()
        .filter_map(|(key, target)| target.map(|target| (key, target)))
    }
}
