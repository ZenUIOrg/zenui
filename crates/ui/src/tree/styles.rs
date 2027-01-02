//! `Tree` 的编译期配方表（Tailwind 4.3.5 + Cascade `Sheet`）。

use zenui_style::cascade::Sheet;

/// 树容器：有界视口的纵向滚动容器与辅助功能 Tree 根。
pub(crate) fn panel_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "flex flex-col overflow-y-auto p-1 bg-surface rounded-md border border-border"
    )
}

/// 单个树行：选中、悬浮、焦点与禁用都由 token 化状态变体表达。
pub(crate) fn row_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "flex flex-row items-center gap-2 px-2 shrink-0 overflow-hidden rounded-sm text-sm text-foreground cursor-pointer hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring outline-offset-2 data-selected:bg-primary data-selected:text-primary-foreground disabled:opacity-50 disabled:text-disabled-foreground transition duration-150"
    )
}

/// 展开箭头与节点图标共用的装饰叶样式。
pub(crate) fn icon_styles() -> &'static Sheet {
    crate::ui_recipe!("w-4 h-4 text-muted-foreground")
}

/// 展开箭头：方向性图标按字形自身的 `RTL_MIRROR` 标记在 `:dir(rtl)` 自动镜像。
pub(crate) fn chevron_styles() -> &'static Sheet {
    crate::ui_recipe!("w-4 h-4 text-muted-foreground")
}

/// 可勾选行的复选框：选中与部分选中都从主强调色 token 取色。
pub(crate) fn checkbox_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "w-4 h-4 flex flex-row items-center justify-center rounded-sm border border-border bg-surface checked:bg-primary checked:border-primary indeterminate:bg-primary indeterminate:border-primary disabled:opacity-50"
    )
}

/// 复选框内的对勾/减号：前景色由反色 token 提供。
pub(crate) fn checkbox_mark_styles() -> &'static Sheet {
    crate::ui_recipe!("w-3 h-3 text-primary-foreground")
}

/// 延迟节点的加载/错误状态行：只读文本，不进入焦点或选择。
pub(crate) fn status_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "flex flex-row items-center gap-2 px-2 shrink-0 overflow-hidden text-sm text-muted-foreground"
    )
}
