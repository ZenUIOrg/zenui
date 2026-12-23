//! `Pagination` 的编译期配方表（Tailwind 4.3.5 + Cascade `Sheet`）。

use zenui_style::cascade::Sheet;

/// 分页根：控件与页码横向排列，窄宽度下换行。
pub(crate) fn root_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-row flex-wrap items-center gap-1")
}

/// 首页/上一页/下一页/末页控件。
pub(crate) fn control_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "p-1 min-w-6 min-h-6 rounded-sm bg-surface text-foreground border-0 cursor-pointer hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring outline-offset-2 disabled:opacity-50 disabled:text-disabled-foreground"
    )
}

/// 页码按钮。
pub(crate) fn page_styles() -> &'static Sheet {
    crate::ui_recipe!(
        "px-2 py-1 min-w-6 text-sm rounded-sm bg-surface text-muted-foreground border-0 cursor-pointer hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring outline-offset-2 data-selected:bg-primary data-selected:text-primary-foreground disabled:opacity-50 disabled:text-disabled-foreground"
    )
}

/// 紧凑模式的页码摘要。
pub(crate) fn summary_styles() -> &'static Sheet {
    crate::ui_recipe!("text-xs text-muted-foreground")
}

/// 省略号：可见但不可聚焦、不可激活。
pub(crate) fn gap_styles() -> &'static Sheet {
    crate::ui_recipe!("px-2 py-1 text-sm text-muted-foreground")
}
