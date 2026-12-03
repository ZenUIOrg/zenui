//! `Kbd`：键盘按键与快捷键组合的展示单元。
//!
//! 每个按键是一个带 `kbd` 角色的 `text` 元素；组合按逻辑顺序排列，按键
//! 之间渲染加号分隔符。组件不上报全局按键，也不注册快捷键——它只描述
//! 界面上已经写明的按键提示。按键文本是唯一的名称来源，没有动作、焦点
//! 或状态。

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use zenui_runtime::{MountError, Read};
use zenui_style::vocabulary::Role;
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{PlanNode, semantic_role, styled_element};

/// 一组按键。
///
/// 由 [`KbdKeys::combo`] 按 `+` 拆分快捷键组合，或由 [`KbdKeys::keys`]
/// 直接给出已经拆开的按键。组合里要展示加号键本身时请用 `keys(["+"] )`：
/// `combo` 按加号拆分，无法表达这个按键。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KbdKeys(Vec<String>);

impl KbdKeys {
    /// 从快捷键组合拆分按键；每段保留原样（仅去除首尾空白）。
    ///
    /// 空段不会在构造时被丢弃：`"Ctrl++P"` 在挂载期作为空按键被拒绝，
    /// 而不是静默吞掉一个键。
    pub fn combo(combo: impl Into<String>) -> Self {
        Self(
            combo
                .into()
                .split('+')
                .map(|key| key.trim().to_owned())
                .collect(),
        )
    }

    /// 从已经拆开的按键构造。
    pub fn keys<I, S>(keys: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self(keys.into_iter().map(Into::into).collect())
    }
}

impl From<&'static str> for KbdKeys {
    fn from(combo: &'static str) -> Self {
        Self::combo(combo)
    }
}

impl From<String> for KbdKeys {
    fn from(combo: String) -> Self {
        Self::combo(combo)
    }
}

impl From<Vec<String>> for KbdKeys {
    fn from(keys: Vec<String>) -> Self {
        Self::keys(keys)
    }
}

/// 键盘按键提示。
///
/// `keys` 接受 [`KbdKeys`]、组合字符串或已拆开的按键列表；至少一个按键，
/// 每个按键都必须是非空白文本，否则挂载被拒绝。按键之间渲染一个装饰性
/// 的 `+` 文本；每个按键是 `kbd` 角色的文本节点，名称就是按键文本。
#[component(root = ::zenui_runtime)]
pub fn Kbd(keys: impl Into<KbdKeys>) -> MountResult<MountPlan> {
    let keys = keys.into();
    if keys.0.is_empty() {
        return Err(MountError::Component("Kbd"));
    }
    if keys.0.iter().any(|key| key.trim().is_empty()) {
        return Err(MountError::Component("Kbd"));
    }
    let mut children = Vec::with_capacity(keys.0.len() * 2);
    for (index, key) in keys.0.into_iter().enumerate() {
        if index > 0 {
            children.push(styled_element(
                "text",
                Vec::new(),
                PLUS_STYLES.as_slice(),
                Vec::new(),
                vec![PlanNode::Text(Read::Static(String::from("+")))],
            ));
        }
        children.push(styled_element(
            "text",
            vec![semantic_role(Role::Kbd)],
            KEY_STYLES.as_slice(),
            Vec::new(),
            vec![PlanNode::Text(Read::Static(key))],
        ));
    }
    Ok(MountPlan::new(vec![styled_element(
        "view",
        Vec::new(),
        ROOT_STYLES.as_slice(),
        Vec::new(),
        children,
    )]))
}

const ROOT_CLASSES: &str = "flex flex-row items-center gap-1";
const KEY_CLASSES: &str = "text-xs bg-control text-default border rounded-sm px-1 py-1";
const PLUS_CLASSES: &str = "text-xs text-muted";

static ROOT_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> = std::sync::LazyLock::new(|| {
    parse_class_literal(ROOT_CLASSES)
        .unwrap_or_else(|errors| panic!("invalid internal Kbd class literal: {errors:?}"))
});
static KEY_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> = std::sync::LazyLock::new(|| {
    parse_class_literal(KEY_CLASSES)
        .unwrap_or_else(|errors| panic!("invalid internal Kbd class literal: {errors:?}"))
});
static PLUS_STYLES: std::sync::LazyLock<Vec<StyleDeclaration>> = std::sync::LazyLock::new(|| {
    parse_class_literal(PLUS_CLASSES)
        .unwrap_or_else(|errors| panic!("invalid internal Kbd class literal: {errors:?}"))
});
