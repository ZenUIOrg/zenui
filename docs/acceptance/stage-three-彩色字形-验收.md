---
kind: record
status: historical
date: 2026-12-03
baseline: abcee9c8
evidence: evidence/color-glyphs/
---

# Stage-three 彩色字形与 Emoji 验收（实机）

验收日期：2026-12-03。功能基线为 `main` 的 `abcee9c8`；可见运行使用该基线之上的工作树内 `crates/windows/examples/color_glyph_gallery.rs`，合成字体来自 `zenui-test-support`。本记录证明应用交付的 COLR/CPAL 字体在真实可见 HWND 与隐藏 smoke 中绘制彩色字形，且 UIA 文本值保持逐标量一致；它不代表真实 Windows Emoji 字体组合或人工注视下的 DWM 时序。

## 环境

- Windows 11 Pro 10.0.26300，单显示器，系统 DPI 100%。
- 可见运行使用 `HostConfig::visible`，隐藏 smoke 使用 `HostConfig::hidden`；两者都是真实 Win32/DX12 宿主。
- 字体资产是检入仓库的合成字体：`ColorEmoji-Colr.ttf`（COLR v0 + CPAL，公有领域，生成脚本在同目录 README 记录）。`system_fallback` 保持关闭。

## 可见运行

步骤：

1. `cargo run -p zenui-windows --example color_glyph_gallery --locked` 打开标题为 `ZenUI Color Glyphs` 的可见窗口。
2. 窗口内有一个 `text` 横幅和一个单行 `text-input`，两者都显示 `A` 与 U+1F600；字体只含 `A` 的方块轮廓与 U+1F600 的红/绿/半透明蓝图层，因此拉丁字符显示为 `.notdef` 方块，彩色字形显示为红/绿分层方块。
3. 截图使用 `PrintWindow(PW_RENDERFULLCONTENT)` 读取整个窗口，只包含该窗口的标题栏与客户区；采集后发送 `WM_CLOSE`。
4. 客户区与请求的逻辑尺寸一致（560×320），确认 100% 缩放。

读数：

| # | 观察 | 结果 | 截图 |
|---|---|---|---|
| 1 | 横幅中的 U+1F600 | 左侧红、右侧绿，中间深色竖条为 50% alpha 蓝层与红/绿混合 | [visible-colr-window.png](evidence/color-glyphs/visible-colr-window.png) |
| 2 | 编辑器中的同一字形 | 与横幅同样的彩色像素，说明输入与静态文本共用绘制路径 | 同一截图 |
| 3 | 系统字体是否参与 | 窗口内容全部来自交付字体；未启用系统 fallback | 同一截图 |
| 4 | 截图范围 | 只有应用窗口，无桌面、其它窗口或用户内容 | 同一截图 |

## 隐藏 smoke 与离屏回归

- `cargo test -p zenui-windows --test hidden_smoke -- app_delivered_color_glyphs --test-threads=1`：在真实隐藏宿主与 surface 上渲染交付字体，读回帧中同时存在红色与绿色 COLR 图层；发布的辅助功能节点 `value()` 等于 `A\u{1F600}`，UIA 文本按标量发布。
- `cargo test -p zenui-render --test gpu -- --test-threads=1`：COLR 图层在 100%/150% 下画红/绿，第三层以 50% alpha 与底层混合；CBDT/CBLC PNG 位图画左红右绿与中心黄；不支持的原始位图在有轮廓时回退单色、无轮廓时画替换标记并计数；超出 128 ppem 图集上限的 PNG 位图画替换标记而非失败；混排单色/彩色 run 与设备代际重建后像素一致。
- `cargo test -p zenui-render --test scene color_glyphs --test-threads=1`：应用交付的 fallback 链为 U+1F600 选到彩色字体，Latin 仍用主字体；文本输入 `A😀B` 的 caret/selection 几何与 `TextGeometry` 值偏移保持 3/selection (1,3)，彩色格式变化不移动元素矩形或字形前进；同一缓存重建的 run 身份稳定，字号变化不复用整形结果。

## 未覆盖边界

- 真实系统 Emoji 字体（如 Segoe UI Emoji 的 COLR v1）与多字体混合链仍需要人工可见检查；本记录只使用检入的合成 COLR 字体。
- 本页没有 CBDT/CBLC 的可见窗口证据；CBDT 像素只在离屏 GPU 回归中断言。
- Narrator/Inspect 的朗读与 TextPattern 几何仍按[可见 Windows 验收矩阵](stage-three-可见验收矩阵.md)执行，本页不替代辅助技术人工验收。
- 图集耗尽、多显示器混合 DPI 与真实 GPU 设备丢失不在本记录范围内。
