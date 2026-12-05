# 证据目录

本目录保存历史验收的截图与日志。证据冻结在对应记录的 baseline commit，不描述当前实现；**新证据不再默认进入本目录**：能自动化测试的行为写成测试，运行结果放 PR / issue / release。

## 规则

- 每个目录对应一个能力或一次记录；文件名形如 `<dpi>-<step>-<name>.png`，日志用 `states.txt` 或 `*.log`。
- 每个被引用的文件必须在验收页或 `manifest.json` 中出现；没有引用的文件删除或移入 archive。
- 不修改历史截图；重新运行产生新记录和新证据。历史日志中的路径记录采集时的位置，不随仓库迁移改写。
- 总预算 32 MB；超过时先删孤儿与重复截图，再评估 Git LFS 或独立 archive 仓库。
- 新增目录请写 `manifest.json`：`baseline`、`captured_at`、`tool`、`files`。

| 目录 | 文件数 | 大小 |
|---|---:|---:|
| [color-glyphs](color-glyphs/) | 1 | 0.0 MiB |
| [device-loss](device-loss/) | 5 | 0.1 MiB |
| [empty-directory](empty-directory/) | 3 | 0.0 MiB |
| [file-picker](file-picker/) | 16 | 0.8 MiB |
| [final-cross](final-cross/) | 46 | 1.4 MiB |
| [high-contrast](high-contrast/) | 3 | 0.1 MiB |
| [host-accelerator](host-accelerator/) | 9 | 0.1 MiB |
| [host-clipboard](host-clipboard/) | 18 | 0.5 MiB |
| [host-context-menu](host-context-menu/) | 12 | 0.1 MiB |
| [host-drop](host-drop/) | 43 | 1.8 MiB |
| [host-external-reset](host-external-reset/) | 9 | 0.1 MiB |
| [host-history](host-history/) | 22 | 0.9 MiB |
| [host-idle](host-idle/) | 2 | 0.0 MiB |
| [host-menu](host-menu/) | 13 | 0.1 MiB |
| [host-reveal](host-reveal/) | 21 | 1.3 MiB |
| [host-scroll](host-scroll/) | 24 | 1.3 MiB |
| [host-scroll-total](host-scroll-total/) | 12 | 0.6 MiB |
| [host-scrollbar](host-scrollbar/) | 22 | 1.3 MiB |
| [host-session](host-session/) | 9 | 1.0 MiB |
| [host-soak](host-soak/) | 4 | 0.2 MiB |
| [host-tray](host-tray/) | 9 | 1.5 MiB |
| [host-uia](host-uia/) | 11 | 0.1 MiB |
| [host-uia-actions](host-uia-actions/) | 14 | 0.6 MiB |
| [host-uia-contract](host-uia-contract/) | 9 | 0.5 MiB |
| [host-uia-events](host-uia-events/) | 11 | 0.2 MiB |
| [host-uia-scroll](host-uia-scroll/) | 11 | 0.3 MiB |
| [host-uia-text](host-uia-text/) | 13 | 0.5 MiB |
| [host-windowed-for](host-windowed-for/) | 20 | 1.4 MiB |
| [multi-window](multi-window/) | 30 | 0.6 MiB |
| [release](release/) | 5 | 0.0 MiB |
| [save-folder](save-folder/) | 22 | 0.6 MiB |
| [stage-two](stage-two/) | 13 | 0.4 MiB |
| [styling](styling/) | 24 | 0.7 MiB |
| [system-preferences](system-preferences/) | 3 | 0.2 MiB |
| [template-text-assets](template-text-assets/) | 4 | 0.0 MiB |
| [text-scale](text-scale/) | 3 | 0.2 MiB |
| [toolbar-wrap](toolbar-wrap/) | 4 | 0.1 MiB |
| [visible-dpi-contrast](visible-dpi-contrast/) | 45 | 5.1 MiB |

合计：545 个文件，24.8 MiB。
