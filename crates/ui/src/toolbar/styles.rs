//! `Toolbar` 的编译期配方表（Tailwind 4.3.5 + Cascade `Sheet`）。

use zenui_style::cascade::Sheet;

/// 工具栏根：横向排列，空间不足时换行而不是裁掉成员。
pub(crate) fn root_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-row flex-wrap items-center gap-1 p-1 bg-muted rounded-md")
}

/// 一个动作分组：成员之间保持同一间距。
pub(crate) fn group_styles() -> &'static Sheet {
    crate::ui_recipe!("flex flex-row items-center gap-1")
}

/// 分组之间的竖直分隔线；几何由边框与高度声明表达。
pub(crate) fn separator_styles() -> &'static Sheet {
    crate::ui_recipe!("border-l border-border h-6")
}
