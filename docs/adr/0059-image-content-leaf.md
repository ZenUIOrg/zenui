---
status: accepted
date: 2026-12-01
---

# 2D 图像内容叶与图像管线

## 背景

基础 UI 组件需要 Image 与 Avatar 图像。当前 scene 只有文本、图形与内建控件视觉，没有内容叶；文档中的 `CanvasContent`、`TextureSource`、`SceneHandle` 仍是目标模型。若 Image 在组件层用字符或占位图拼装，尺寸、裁剪、色彩、alpha、UIA 与 GPU 资源生命周期都会失真。视频与 3D 仍属于愿景中的独立扩展，不属于本 ADR。

## 决策

- 新增 2D 图像内容叶：布局中的普通叶节点，参与尺寸、裁剪、命中与 UIA，不形成第二棵界面树。
- 内容描述使用平台中立的图像 handle：解码后的尺寸、像素格式、颜色空间与 alpha 约定；handle 是 Copy，但原生纹理 attachment 仍按窗口/设备代际独立创建与释放。
- 解码在平台/资源边界完成：Windows 使用 WIC 解码常见格式；核心 runtime 与 renderer 不内嵌图像解码器，也不把平台类型泄漏进契约。
- 绘制支持 fit 模式（contain、cover、fill、none、scale-down）、对齐、圆角裁剪、占位与错误状态；采样与 alpha 规则在 ADR 中固定，不同颜色空间不得隐式混用。
- GPU 纹理按设备 epoch 上传与缓存；同一图像在不同窗口/设备各自持有 attachment；设备丢失后按新 epoch 重建。
- UIA 暴露 Image 角色、Name/Alt 与 BoundingRectangle；装饰性图像可显式标记为不进入可访问性树。
- 视频、外部纹理与 3D 内容叶继续作为独立扩展；本 ADR 只固定 2D 静态图像。

## 后果

- Image、Avatar、ImagePreview 等组件拥有统一的内容、fit、裁剪与资源语义。
- 宿主/资源层需要 WIC 解码与像素格式转换；renderer 需要纹理上传、采样与 damage 扩张。
- 图像色彩/alpha 错误会成为显式错误，不静默显示错误像素。
- 图像测试需要固定解码样本与离屏像素回归；真实图片格式与色彩空间在 Windows 上验收。

## 考虑过的选项

- **不做图像内容叶**：基础 UI 不完整，Avatar/Image 只能用占位字符。
- **直接用原生图片控件**：与自绘、统一焦点/UIA/DPI/主题冲突。
- **一次做完整视频/3D 资产管线**：超出基础 UI 与当前内容模型，先固定 2D 图像契约。
