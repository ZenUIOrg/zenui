//! Tailwind CSS 4.3.5 `--tw-*` `@property` 登记表。
//!
//! Tailwind 4 使用 `@property --tw-* { syntax; inherits: false; initial-value; }`
//! 把组合式工具类（`box-shadow`、`filter`、`transform`、渐变、`border-style`、
//! `ring`、`space-*`、`divide-*` 等）的非继承槽位与初始值交给 CSS 级联。
//! 本模块统一提供这些内建定义，供前端展开与引擎 resolve 阶段共享。

use zenui_css::at_rule::PropertyRule;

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
}

/// 全部 Tailwind 4.3.5 `--tw-*` `@property` 定义（共 79 项，覆盖语料与 backdrop/divide 等组合槽位）。
pub const TW_PROPERTIES: &[TwPropertyDef] = &[
    TwPropertyDef {
        name: "--tw-backdrop-blur",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-backdrop-brightness",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-backdrop-contrast",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-backdrop-grayscale",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-backdrop-hue-rotate",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-backdrop-invert",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-backdrop-opacity",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-backdrop-saturate",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-backdrop-sepia",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-blur",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-border-style",
        syntax: "*",
        inherits: false,
        initial_value: Some("solid"),
    },
    TwPropertyDef {
        name: "--tw-brightness",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-content",
        syntax: "*",
        inherits: false,
        initial_value: Some("\"\""),
    },
    TwPropertyDef {
        name: "--tw-contrast",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-divide-x-reverse",
        syntax: "*",
        inherits: false,
        initial_value: Some("0"),
    },
    TwPropertyDef {
        name: "--tw-divide-y-reverse",
        syntax: "*",
        inherits: false,
        initial_value: Some("0"),
    },
    TwPropertyDef {
        name: "--tw-drop-shadow",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-drop-shadow-alpha",
        syntax: "<percentage>",
        inherits: false,
        initial_value: Some("100%"),
    },
    TwPropertyDef {
        name: "--tw-drop-shadow-color",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-drop-shadow-size",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-duration",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-ease",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-font-weight",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-gradient-from",
        syntax: "<color>",
        inherits: false,
        initial_value: Some("#0000"),
    },
    TwPropertyDef {
        name: "--tw-gradient-from-position",
        syntax: "<length-percentage>",
        inherits: false,
        initial_value: Some("0%"),
    },
    TwPropertyDef {
        name: "--tw-gradient-position",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-gradient-stops",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-gradient-to",
        syntax: "<color>",
        inherits: false,
        initial_value: Some("#0000"),
    },
    TwPropertyDef {
        name: "--tw-gradient-to-position",
        syntax: "<length-percentage>",
        inherits: false,
        initial_value: Some("100%"),
    },
    TwPropertyDef {
        name: "--tw-gradient-via",
        syntax: "<color>",
        inherits: false,
        initial_value: Some("#0000"),
    },
    TwPropertyDef {
        name: "--tw-gradient-via-position",
        syntax: "<length-percentage>",
        inherits: false,
        initial_value: Some("50%"),
    },
    TwPropertyDef {
        name: "--tw-gradient-via-stops",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-grayscale",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-hue-rotate",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-inset-ring-color",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-inset-ring-shadow",
        syntax: "*",
        inherits: false,
        initial_value: Some("0 0 #0000"),
    },
    TwPropertyDef {
        name: "--tw-inset-shadow",
        syntax: "*",
        inherits: false,
        initial_value: Some("0 0 #0000"),
    },
    TwPropertyDef {
        name: "--tw-inset-shadow-alpha",
        syntax: "<percentage>",
        inherits: false,
        initial_value: Some("100%"),
    },
    TwPropertyDef {
        name: "--tw-inset-shadow-color",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-invert",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-leading",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-numeric-figure",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-numeric-fraction",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-numeric-spacing",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-opacity",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-ordinal",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-outline-style",
        syntax: "*",
        inherits: false,
        initial_value: Some("solid"),
    },
    TwPropertyDef {
        name: "--tw-pan-x",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-pan-y",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-pinch-zoom",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-ring-color",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-ring-inset",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-ring-offset-color",
        syntax: "*",
        inherits: false,
        initial_value: Some("#fff"),
    },
    TwPropertyDef {
        name: "--tw-ring-offset-shadow",
        syntax: "*",
        inherits: false,
        initial_value: Some("0 0 #0000"),
    },
    TwPropertyDef {
        name: "--tw-ring-offset-width",
        syntax: "<length>",
        inherits: false,
        initial_value: Some("0px"),
    },
    TwPropertyDef {
        name: "--tw-ring-shadow",
        syntax: "*",
        inherits: false,
        initial_value: Some("0 0 #0000"),
    },
    TwPropertyDef {
        name: "--tw-rotate-x",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-rotate-y",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-rotate-z",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-saturate",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-scale-x",
        syntax: "*",
        inherits: false,
        initial_value: Some("1"),
    },
    TwPropertyDef {
        name: "--tw-scale-y",
        syntax: "*",
        inherits: false,
        initial_value: Some("1"),
    },
    TwPropertyDef {
        name: "--tw-scale-z",
        syntax: "*",
        inherits: false,
        initial_value: Some("1"),
    },
    TwPropertyDef {
        name: "--tw-scroll-snap-strictness",
        syntax: "*",
        inherits: false,
        initial_value: Some("proximity"),
    },
    TwPropertyDef {
        name: "--tw-sepia",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-shadow",
        syntax: "*",
        inherits: false,
        initial_value: Some("0 0 #0000"),
    },
    TwPropertyDef {
        name: "--tw-shadow-alpha",
        syntax: "<percentage>",
        inherits: false,
        initial_value: Some("100%"),
    },
    TwPropertyDef {
        name: "--tw-shadow-color",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-skew-x",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-skew-y",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-slashed-zero",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-space-x-reverse",
        syntax: "*",
        inherits: false,
        initial_value: Some("0"),
    },
    TwPropertyDef {
        name: "--tw-space-y-reverse",
        syntax: "*",
        inherits: false,
        initial_value: Some("0"),
    },
    TwPropertyDef {
        name: "--tw-text-shadow-alpha",
        syntax: "<percentage>",
        inherits: false,
        initial_value: Some("100%"),
    },
    TwPropertyDef {
        name: "--tw-text-shadow-color",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-tracking",
        syntax: "*",
        inherits: false,
        initial_value: None,
    },
    TwPropertyDef {
        name: "--tw-translate-x",
        syntax: "*",
        inherits: false,
        initial_value: Some("0"),
    },
    TwPropertyDef {
        name: "--tw-translate-y",
        syntax: "*",
        inherits: false,
        initial_value: Some("0"),
    },
    TwPropertyDef {
        name: "--tw-translate-z",
        syntax: "*",
        inherits: false,
        initial_value: Some("0"),
    },
];

/// 按属性名查找 Tailwind 4.3.5 `@property` 定义（按排序表二分查找）。
pub fn get_tw_property(name: &str) -> Option<&'static TwPropertyDef> {
    TW_PROPERTIES
        .binary_search_by_key(&name, |def| def.name)
        .ok()
        .map(|idx| &TW_PROPERTIES[idx])
}
