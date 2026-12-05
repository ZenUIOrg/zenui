# 验收记录

本目录保存已经执行过的验收记录与证据。记录冻结在各自的 baseline commit，不描述当前能力；当前能力见 [status](../status.md)。
新运行优先用 [验收记录模板](../../.github/ISSUE_TEMPLATE/acceptance.yml) 记录在 GitHub issue；仓库只保留需要长期离线审计的里程碑摘要。不改旧记录；能用自动化测试覆盖的行为应进入测试，不再新增验收文档。

| 记录 | 类型 | 状态 | 日期 | 基线 | 证据 |
|---|---|---|---|---|---|
| [Windows 手动检查清单](windows-手动检查清单.md) | protocol | current | 2026-11-28 | - | - |
| [Windows 混合 DPI 检查](windows-混合dpi-检查.md) | record | historical | 2026-11-21 | 未记录 | - |
| [Stage-one headless Todo 验收](stage-one-验收.md) | record | historical | 2026-11-20 | `30381cf` | - |
| [Stage-two IDE 体验验收（rust-analyzer）](stage-two-ide-体验-验收.md) | record | historical | 2026-11-26 | `49b6c3e` | - |
| [Stage-two 外部开发者试用协议](stage-two-外部开发者试用-协议.md) | protocol | historical | 2026-11-26 | - | - |
| [Stage-two 工具栏换行验收（实机）](stage-two-工具栏换行-验收.md) | record | historical | 2026-11-26 | `deb7e60` | [evidence](evidence/) |
| [Stage-two 文本资产验收（实机）](stage-two-文本资产-验收.md) | record | historical | 2026-11-26 | `697e5d8` | [evidence](evidence/) |
| [Stage-two Windows 验收（实机记录）](stage-two-验收.md) | record | historical | 2026-11-21 | `edd0383` | [evidence](evidence/) |
| [Stage-three 窗口级上下文菜单验收（实机）](stage-three-上下文菜单-验收.md) | record | historical | 2026-11-24 | `4cc0e12` | [evidence](evidence/) |
| [Stage-three 节点级上下文菜单验收（实机）](stage-three-节点上下文菜单-验收.md) | record | historical | 2026-12-01 | `5d367c61` | - |
| [Stage-three 应用会话与显式退出验收（实机）](stage-three-会话-验收.md) | record | historical | 2026-11-24 | `33dbb96` | [evidence](evidence/) |
| [Stage-three 保存与文件夹对话框验收（实机记录）](stage-three-保存与文件夹-验收.md) | record | historical | 2026-11-23 | `9dd132d` | [evidence](evidence/) |
| [stage-three 剪贴板验收](stage-three-剪贴板-验收.md) | record | historical | 2026-11-24 | `ac58dcd` | [evidence](evidence/) |
| [Stage-three 发布打包验收（实机记录）](stage-three-发布打包-验收.md) | record | historical | 2026-11-25 | `9c3caee` | [evidence](evidence/) |
| [可见 Windows 验收矩阵](stage-three-可见验收矩阵.md) | matrix | current | 2026-11-28 | - | - |
| [Stage-three 外部替换与组合验收（实机）](stage-three-外部替换与组合-验收.md) | record | historical | 2026-11-25 | `f4c493f` | [evidence](evidence/) |
| [Stage-three 多窗口与关闭确认验收（实机记录）](stage-three-多窗口-验收.md) | record | historical | 2026-11-22 | `bcf3bbc` | [evidence](evidence/) |
| [Stage-three 宿主滚动验收（实机记录）](stage-three-宿主滚动-验收.md) | record | historical | 2026-11-23 | `9e44d48` | [evidence](evidence/) |
| [Stage-three 菜单快捷键验收（实机）](stage-three-快捷键-验收.md) | record | historical | 2026-11-24 | `8e19335` | [evidence](evidence/) |
| [Stage-three 应用托盘验收（实机）](stage-three-托盘-验收.md) | record | historical | 2026-11-24 | `3290780` | [evidence](evidence/) |
| [Stage-three 文件选择器与导入验收（实机记录）](stage-three-文件对话框-验收.md) | record | historical | 2026-11-22 | `f6ad947` | [evidence](evidence/) |
| [stage-three 文件拖放验收](stage-three-文件拖放-验收.md) | record | historical | 2026-11-25 | `3cb3cdb` | - |
| [Stage-three 文本编辑历史验收（实机）](stage-three-文本编辑历史-验收.md) | record | historical | 2026-11-24 | `ae7cd74` | [evidence](evidence/) |
| [Stage-three 彩色字形与 Emoji 验收（实机）](stage-three-彩色字形-验收.md) | record | historical | 2026-12-03 | `abcee9c8` | [evidence](evidence/) |
| [Stage-three 辅助功能文本缩放验收（实机）](stage-three-文本缩放-验收.md) | record | historical | 2026-11-26 | `2718b48` | [evidence](evidence/) |
| [Stage-three 最终跨方向验收](stage-three-最终跨方向-验收.md) | record | historical | 2026-11-25 | `ad7538d` | [evidence](evidence/) |
| [Stage-three 滚动总验收（实机汇总）](stage-three-滚动总验收.md) | record | historical | 2026-11-23 | `663ddb6` | [evidence](evidence/) |
| [Stage-three 滚动条验收（实机记录）](stage-three-滚动条-验收.md) | record | historical | 2026-11-23 | `03d0e2b` | [evidence](evidence/) |
| [Stage-three 焦点显露验收（实机记录）](stage-three-焦点显露-验收.md) | record | historical | 2026-11-23 | `a4cc53d` | [evidence](evidence/) |
| [Stage-three 空目录启动验收（实机记录）](stage-three-空目录启动-验收.md) | record | historical | 2026-11-25 | `9c3caee` | [evidence](evidence/) |
| [Stage-three 空闲窗口重绘验收（实机）](stage-three-空闲重绘-验收.md) | record | historical | 2026-11-26 | `f505b22` | [evidence](evidence/) |
| [Stage-three 窗口化 For 验收（实机记录）](stage-three-窗口化-for-验收.md) | record | historical | 2026-11-23 | `663ddb6` | [evidence](evidence/) |
| [Stage-three 系统偏好验收（高对比度 + 文本缩放，实机）](stage-three-系统偏好-验收.md) | record | historical | 2026-11-26 | `820fd21` | [evidence](evidence/) |
| [Stage-three 原生菜单栏与菜单状态验收（实机）](stage-three-菜单栏-验收.md) | record | historical | 2026-11-24 | `02f7e1a` | [evidence](evidence/) |
| [Stage-three 设备丢失实机尝试（单显示器）](stage-three-设备丢失-验收.md) | record | historical | 2026-11-25 | `4d0ea63` | [evidence](evidence/) |
| [Stage-three 辅助技术验收（实机）](stage-three-辅助技术-验收.md) | record | historical | 2026-11-23 | `aec5b9b` | [evidence](evidence/) |
| [Stage-three 辅助技术事件验收（实机）](stage-three-辅助技术事件-验收.md) | record | historical | 2026-11-24 | `413331d` | [evidence](evidence/) |
| [Stage-three 辅助技术动作验收（实机）](stage-three-辅助技术动作-验收.md) | record | historical | 2026-11-23 | `ede7513` | [evidence](evidence/) |
| [Stage-three 辅助技术合同与朗读验收（实机）](stage-three-辅助技术总验收.md) | record | historical | 2026-11-24 | `6d5aa13` | [evidence](evidence/) |
| [Stage-three 辅助技术文本验收（实机）](stage-three-辅助技术文本-验收.md) | record | historical | 2026-11-24 | `714ee67` | [evidence](evidence/) |
| [Stage-three 辅助技术 overlay 协议](stage-three-辅助技术-overlay-协议.md) | protocol | current | 2026-12-02 | - | - |
| [Stage-three 辅助技术滚动验收（实机）](stage-three-辅助技术滚动-验收.md) | record | historical | 2026-11-24 | `0f19c42` | [evidence](evidence/) |
| [Stage-three 长运行验收（实机）](stage-three-长运行-验收.md) | record | historical | 2026-11-26 | `8b7ccc7` | [evidence](evidence/) |
| [Stage-three 系统高对比度验收（实机）](stage-three-高对比度-验收.md) | record | historical | 2026-11-26 | `ffdd62a` | [evidence](evidence/) |
| [Stage-two 外部开发者试用记录（agent 模拟）](stage-two-外部开发者试用-记录-2026-12-01.md) | record | historical | 2026-12-01 | `25663228` | - |
| [基础 UI 层战役可见验收补齐（100% DPI 与系统高对比度）](基础UI层战役-可见验收补齐-验收.md) | record | historical | 2026-12-05 | `1093b49b` | [evidence](evidence/visible-dpi-contrast/) |

阶段只作为历史元数据；查能力请按记录标题或证据目录，不要按阶段查找。

证据命名、引用与预算见 [证据目录说明](evidence/README.md)。
