//! Tailwind CSS 4.3.5 `--tw-*` `@property` 登记表。
//!
//! Tailwind 4 使用 `@property --tw-* { syntax; inherits: false; initial-value; }`
//! 把组合式工具类（`box-shadow`、`filter`、`transform`、渐变、`border-style`、
//! `ring`、`space-*`、`divide-*`、`mask-*`、`contain-*`、`scrollbar-*` 等）的非继承槽位与
//! 初始值交给 CSS 级联。本模块统一提供全部 127 项内建定义，供前端展开与引擎 resolve 阶段共享。

use zenui_css::at_rule::PropertyRule;

use crate::order::AstNode;

/// 一条 Tailwind 4.3.5 内建 `--tw-*` `@property` 定义。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TwPropertyDef {
    /// 自定义属性名（含 `--tw-` 前缀）。
    pub name: &'static str,
    /// CSS `@property` `syntax` 描述串（不含外层引号）。
    pub syntax: &'static str,
    /// 是否继承（Tailwind `--tw-*` 槽位统一为 `false`）。
    pub inherits: bool,
    /// 可选初始值（CSS 原文）；`None` 表示通用 `*` 语法无初始值（guaranteed-invalid）。
    pub initial_value: Option<&'static str>,
}

impl TwPropertyDef {
    /// 转换为 `zenui-css` 的 [`PropertyRule`]，供引擎直接登记。
    pub fn to_property_rule(self) -> PropertyRule {
        PropertyRule {
            name: self.name.to_owned(),
            syntax: Some(self.syntax.to_owned()),
            inherits: Some(self.inherits),
            initial_value: self.initial_value.map(str::to_owned),
        }
    }

    /// 转换为单个 `@property` CSS AST 节点（供 `AtRoot` 组装使用）。
    pub(crate) fn to_at_rule(self) -> AstNode {
        let mut nodes = vec![
            AstNode::decl("syntax", format!("\"{}\"", self.syntax)),
            AstNode::decl("inherits", if self.inherits { "true" } else { "false" }),
        ];
        if let Some(init) = self.initial_value {
            nodes.push(AstNode::decl("initial-value", init));
        }
        AstNode::AtRule {
            name: "@property".to_owned(),
            params: self.name.to_owned(),
            nodes,
        }
    }
}

const fn prop(
    name: &'static str,
    syntax: &'static str,
    initial_value: Option<&'static str>,
) -> TwPropertyDef {
    TwPropertyDef {
        name,
        syntax,
        inherits: false,
        initial_value,
    }
}

const MASK_GRAD: Option<&str> = Some("linear-gradient(#fff, #fff)");
const ZERO_SHADOW: Option<&str> = Some("0 0 #0000");

/// 全部 Tailwind 4.3.5 `--tw-*` `@property` 定义（共 127 项，按字典序排列以供二分查找）。
pub const TW_PROPERTIES: &[TwPropertyDef] = &[
    prop("--tw-backdrop-blur", "*", None),
    prop("--tw-backdrop-brightness", "*", None),
    prop("--tw-backdrop-contrast", "*", None),
    prop("--tw-backdrop-grayscale", "*", None),
    prop("--tw-backdrop-hue-rotate", "*", None),
    prop("--tw-backdrop-invert", "*", None),
    prop("--tw-backdrop-opacity", "*", None),
    prop("--tw-backdrop-saturate", "*", None),
    prop("--tw-backdrop-sepia", "*", None),
    prop("--tw-blur", "*", None),
    prop("--tw-border-spacing-x", "<length>", Some("0")),
    prop("--tw-border-spacing-y", "<length>", Some("0")),
    prop("--tw-border-style", "*", Some("solid")),
    prop("--tw-brightness", "*", None),
    prop("--tw-contain-layout", "*", None),
    prop("--tw-contain-paint", "*", None),
    prop("--tw-contain-size", "*", None),
    prop("--tw-contain-style", "*", None),
    prop("--tw-content", "*", Some("\"\"")),
    prop("--tw-contrast", "*", None),
    prop("--tw-divide-x-reverse", "*", Some("0")),
    prop("--tw-divide-y-reverse", "*", Some("0")),
    prop("--tw-drop-shadow", "*", None),
    prop("--tw-drop-shadow-alpha", "<percentage>", Some("100%")),
    prop("--tw-drop-shadow-color", "*", None),
    prop("--tw-drop-shadow-size", "*", None),
    prop("--tw-duration", "*", None),
    prop("--tw-ease", "*", None),
    prop("--tw-font-weight", "*", None),
    prop("--tw-gradient-from", "<color>", Some("#0000")),
    prop(
        "--tw-gradient-from-position",
        "<length-percentage>",
        Some("0%"),
    ),
    prop("--tw-gradient-position", "*", None),
    prop("--tw-gradient-stops", "*", None),
    prop("--tw-gradient-to", "<color>", Some("#0000")),
    prop(
        "--tw-gradient-to-position",
        "<length-percentage>",
        Some("100%"),
    ),
    prop("--tw-gradient-via", "<color>", Some("#0000")),
    prop(
        "--tw-gradient-via-position",
        "<length-percentage>",
        Some("50%"),
    ),
    prop("--tw-gradient-via-stops", "*", None),
    prop("--tw-grayscale", "*", None),
    prop("--tw-hue-rotate", "*", None),
    prop("--tw-inset-ring-color", "*", None),
    prop("--tw-inset-ring-shadow", "*", ZERO_SHADOW),
    prop("--tw-inset-shadow", "*", ZERO_SHADOW),
    prop("--tw-inset-shadow-alpha", "<percentage>", Some("100%")),
    prop("--tw-inset-shadow-color", "*", None),
    prop("--tw-invert", "*", None),
    prop("--tw-leading", "*", None),
    prop("--tw-mask-bottom", "*", MASK_GRAD),
    prop("--tw-mask-bottom-from-color", "*", Some("black")),
    prop("--tw-mask-bottom-from-position", "*", Some("0%")),
    prop("--tw-mask-bottom-to-color", "*", Some("transparent")),
    prop("--tw-mask-bottom-to-position", "*", Some("100%")),
    prop("--tw-mask-conic", "*", MASK_GRAD),
    prop("--tw-mask-conic-from-color", "*", Some("black")),
    prop("--tw-mask-conic-from-position", "*", Some("0%")),
    prop("--tw-mask-conic-position", "*", Some("0deg")),
    prop("--tw-mask-conic-to-color", "*", Some("transparent")),
    prop("--tw-mask-conic-to-position", "*", Some("100%")),
    prop("--tw-mask-left", "*", MASK_GRAD),
    prop("--tw-mask-left-from-color", "*", Some("black")),
    prop("--tw-mask-left-from-position", "*", Some("0%")),
    prop("--tw-mask-left-to-color", "*", Some("transparent")),
    prop("--tw-mask-left-to-position", "*", Some("100%")),
    prop("--tw-mask-linear", "*", MASK_GRAD),
    prop("--tw-mask-linear-from-color", "*", Some("black")),
    prop("--tw-mask-linear-from-position", "*", Some("0%")),
    prop("--tw-mask-linear-position", "*", Some("0deg")),
    prop("--tw-mask-linear-to-color", "*", Some("transparent")),
    prop("--tw-mask-linear-to-position", "*", Some("100%")),
    prop("--tw-mask-radial", "*", MASK_GRAD),
    prop("--tw-mask-radial-from-color", "*", Some("black")),
    prop("--tw-mask-radial-from-position", "*", Some("0%")),
    prop("--tw-mask-radial-position", "*", Some("center")),
    prop("--tw-mask-radial-shape", "*", Some("ellipse")),
    prop("--tw-mask-radial-size", "*", Some("farthest-corner")),
    prop("--tw-mask-radial-to-color", "*", Some("transparent")),
    prop("--tw-mask-radial-to-position", "*", Some("100%")),
    prop("--tw-mask-right", "*", MASK_GRAD),
    prop("--tw-mask-right-from-color", "*", Some("black")),
    prop("--tw-mask-right-from-position", "*", Some("0%")),
    prop("--tw-mask-right-to-color", "*", Some("transparent")),
    prop("--tw-mask-right-to-position", "*", Some("100%")),
    prop("--tw-mask-top", "*", MASK_GRAD),
    prop("--tw-mask-top-from-color", "*", Some("black")),
    prop("--tw-mask-top-from-position", "*", Some("0%")),
    prop("--tw-mask-top-to-color", "*", Some("transparent")),
    prop("--tw-mask-top-to-position", "*", Some("100%")),
    prop("--tw-numeric-figure", "*", None),
    prop("--tw-numeric-fraction", "*", None),
    prop("--tw-numeric-spacing", "*", None),
    prop("--tw-opacity", "*", None),
    prop("--tw-ordinal", "*", None),
    prop("--tw-outline-style", "*", Some("solid")),
    prop("--tw-pan-x", "*", None),
    prop("--tw-pan-y", "*", None),
    prop("--tw-pinch-zoom", "*", None),
    prop("--tw-ring-color", "*", None),
    prop("--tw-ring-inset", "*", None),
    prop("--tw-ring-offset-color", "*", Some("#fff")),
    prop("--tw-ring-offset-shadow", "*", ZERO_SHADOW),
    prop("--tw-ring-offset-width", "<length>", Some("0px")),
    prop("--tw-ring-shadow", "*", ZERO_SHADOW),
    prop("--tw-rotate-x", "*", None),
    prop("--tw-rotate-y", "*", None),
    prop("--tw-rotate-z", "*", None),
    prop("--tw-saturate", "*", None),
    prop("--tw-scale-x", "*", Some("1")),
    prop("--tw-scale-y", "*", Some("1")),
    prop("--tw-scale-z", "*", Some("1")),
    prop("--tw-scroll-snap-strictness", "*", Some("proximity")),
    prop("--tw-scrollbar-thumb", "<color>", Some("#0000")),
    prop("--tw-scrollbar-track", "<color>", Some("#0000")),
    prop("--tw-sepia", "*", None),
    prop("--tw-shadow", "*", ZERO_SHADOW),
    prop("--tw-shadow-alpha", "<percentage>", Some("100%")),
    prop("--tw-shadow-color", "*", None),
    prop("--tw-skew-x", "*", None),
    prop("--tw-skew-y", "*", None),
    prop("--tw-slashed-zero", "*", None),
    prop("--tw-space-x-reverse", "*", Some("0")),
    prop("--tw-space-y-reverse", "*", Some("0")),
    prop("--tw-text-shadow-alpha", "<percentage>", Some("100%")),
    prop("--tw-text-shadow-color", "*", None),
    prop("--tw-tracking", "*", None),
    prop("--tw-translate-x", "*", Some("0")),
    prop("--tw-translate-y", "*", Some("0")),
    prop("--tw-translate-z", "*", Some("0")),
];

/// 按属性名查找 Tailwind 4.3.5 `@property` 定义（按排序表二分查找）。
pub fn get_tw_property(name: &str) -> Option<&'static TwPropertyDef> {
    TW_PROPERTIES
        .binary_search_by_key(&name, |def| def.name)
        .ok()
        .map(|idx| &TW_PROPERTIES[idx])
}

/// 由内建 `--tw-*` 属性名列表构造一个 [`AstNode::AtRoot`] 节点。
pub(crate) fn at_root_properties(names: &[&str]) -> AstNode {
    let nodes = names
        .iter()
        .map(|name| {
            get_tw_property(name)
                .unwrap_or_else(|| panic!("unknown built-in Tailwind @property `{name}`"))
                .to_at_rule()
        })
        .collect();
    AstNode::AtRoot { nodes }
}
