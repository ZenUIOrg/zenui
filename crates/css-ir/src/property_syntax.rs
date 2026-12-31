//! CSS Properties & Values Level 1 `<syntax>` 抽象语法树数据结构。

/// 语法组件乘数（单个、空白分隔 `+` 或逗号分隔 `#`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SyntaxMultiplier {
    /// 单个值。
    Single,
    /// 空白分隔列表（`+`）。
    Plus,
    /// 逗号分隔列表（`#`）。
    Hash,
}

/// 单个 `<syntax-component>` 的基础类型或字面标识符。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SyntaxDataType {
    /// `<length>`
    Length,
    /// `<number>`
    Number,
    /// `<percentage>`
    Percentage,
    /// `<length-percentage>`
    LengthPercentage,
    /// `<color>`
    Color,
    /// `<image>`
    Image,
    /// `<url>`
    Url,
    /// `<integer>`
    Integer,
    /// `<angle>`
    Angle,
    /// `<time>`
    Time,
    /// `<resolution>`
    Resolution,
    /// `<transform-function>`
    TransformFunction,
    /// `<transform-list>`
    TransformList,
    /// `<string>`
    String,
    /// `<custom-ident>`
    CustomIdent,
    /// 精确匹配的字面 `<custom-ident>` 关键字（已按 CSS 规则反转义）。
    LiteralIdent(String),
}

/// 由基础类型与乘数组成的单个 `<syntax-component>`。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SyntaxComponent {
    /// 基础数据类型或字面标识符。
    pub data_type: SyntaxDataType,
    /// 列表乘数。
    pub multiplier: SyntaxMultiplier,
}

/// 解析后的 `<syntax>` 定义（通配 `"*"` 或 `|` 分隔的组件列表）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CssSyntaxDef {
    /// 通配语法 `"*"`（无类型约束）。
    Universal,
    /// 一个或多个 `|` 分隔的语法组件。
    Components(Vec<SyntaxComponent>),
}
