//! 命令面板页面：打开的模态搜索、分组结果、快捷键与禁用命令行。

use zenui::prelude::*;
use zenui::ui::{CommandEntry, CommandPalette, CommandPaletteController, CommandPaletteOptions};

fn commands() -> Vec<CommandEntry> {
    vec![
        CommandEntry::new("open-file", "Open file")
            .group("File")
            .shortcut("Ctrl+O")
            .keywords(["load"]),
        CommandEntry::new("save-file", "Save file")
            .group("File")
            .shortcut("Ctrl+S"),
        CommandEntry::new("close-file", "Close file")
            .group("File")
            .keywords(["dismiss"]),
        CommandEntry::new("new-file", "New file")
            .group("File")
            .shortcut("Ctrl+N"),
        CommandEntry::new("clear-recent", "Clear recent files")
            .group("File")
            .disabled(true),
        CommandEntry::new("toggle-theme", "Toggle theme")
            .group("View")
            .shortcut("Ctrl+T"),
        CommandEntry::new("zoom-reset", "Reset zoom")
            .group("View")
            .keywords(["scale", "100%"]),
        CommandEntry::new("open-settings", "Open settings")
            .group("Settings")
            .shortcut("Ctrl+,"),
        CommandEntry::new("hidden-command", "Hidden command").hidden(true),
    ]
}

/// 一个打开的命令面板：分组标签、快捷键列、禁用行与最近命令的初始高亮。
#[component]
pub(crate) fn CommandsPage() -> MountResult<MountPlan> {
    let controller = CommandPaletteController::new(
        CommandPaletteOptions::default()
            .open(true)
            .recents(vec!["save-file"]),
    )?;
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Commands"</text>
            <text class="text-sm text-muted">
                "A modal command palette with grouped results, shortcut hints, keywords and disabled commands."
            </text>
            <CommandPalette label="Command palette" commands={commands()} controller={controller} />
        </view>
    }
}
