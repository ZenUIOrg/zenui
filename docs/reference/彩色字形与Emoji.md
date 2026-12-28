# 彩色字形与 Emoji

本页是彩色字形、Emoji 与字体 fallback 的 canonical 页面：文本 run 如何报告字体声明的彩色格式、原生 SDF 图集路径与回退路径如何绘制、无法绘制时如何显式回退，以及缓存与辅助功能边界。文本排版与显示映射见[文本排版参考](文本排版参考.md)，字体资产契约见 [ADR-0021](../adr/0021-text-assets-contract.md)，决策见 [ADR-0061](../adr/0061-color-glyphs-and-emoji-fallback.md)。

本页只描述 `main` 上已实现的行为。富文本、内嵌图片与 SVG-in-text 仍不在范围内。

## 字体来源

字体、Emoji 字体与有序 fallback 链都由应用通过 `TextAssets` 交付；`system_fallback` 默认关闭，因此覆盖的文本不会静默换成机器字体。`SceneCache::with_text_assets` 在构造期校验缺失、非字体容器与未注册家族，失败返回与文本资产相同的 typed error。需要系统字体组合时由应用显式开启系统 fallback 并把系统家族写进 fallback 链。

同一份缓存内的字体资产不可变；切换字体集合就是构造新的 `SceneCache`。

## 格式识别

每个 `TextRun` 从实际 shaping 字体报告一个 `ColorGlyphFormat`：

| 格式 | 字体表 | 绘制 |
| --- | --- | --- |
| `Colr` | `COLR` + `CPAL` | COLR/CPAL 分层彩色字形；COLR 优先于位图 |
| `Bitmap` | `CBDT`/`CBLC` 成对表，或 `sbix` | PNG 位图经字形图集绘制；其余位图数据回退轮廓 |
| `Monochrome` | 无彩色/位图表 | 文本色轮廓 |

识别只读 sfnt 表目录（含 `ttcf` 集合的 face 偏移）并要求表长非零：零长度、越界或截断的彩色表按缺失处理，回退单色，不 panic。`COLR` 缺少 `CPAL` 不算可着色；`CBDT` 缺少 `CBLC` 无法定位位图。

`TextRun::color_glyph_format()` 是公开的能力结果。格式由字体决定，同一份缓存内不会变化；它只决定像素来源，不改变 run 的字形、位置、caret、selection 或 UIA 偏移。

## 绘制与回退

绘制采用统一的 COLR > 位图 > 轮廓级联（常规文本与标准 UI 走零 Vello 原生 SDF 多页 `ColorRgba8`/`MaskR8` 图集路径，涉及滤镜/裁剪等回退元素走 glifo/`vello_gpu` 路径并保持一致语义）：

- `COLRv0`/`COLRv1` 字形按 CPAL 调色板与 `ColorPainter` 绘制（支持线性/径向/扫描渐变、变换/裁剪栈与全套 OpenType 合成模式），调色板的 alpha 与底层混合；`0xFFFF` 调色板项使用当前文本色。
- `CBDT`/`CBLC` 与 `sbix` 的 PNG 位图经原生 PNG 解码器（回退路径经 glifo 图集）转为预乘 `RGBA8` 并上传至当前设备代际的多页 Shelf-LRU `ColorRgba8` 图集页后绘制。
- 位图数据是原始 BGRA、掩码或无法解码时，回退到字形轮廓；字体没有可见轮廓时空位会被填空，因此绘制层先检查能力。
- 伪粗体（`FontEmbolden`）在两条路径下一致对字形轮廓执行描边扩展。

无法绘制时不会让整帧失败，也不会留白：绘制层在字形位置画一个确定性的替换标记（描边矩形加对角线），使用当前文本色与不透明度。替换标记出现在以下情况：

- 字形没有任何轮廓，且没有可绘制的彩色表示（例如只有不支持的原始位图数据）；
- PNG 位图字形的字号超过字形图集的缓存上限（128 ppem）。超过上限时按显式替换处理，避免超大位图绕过图集上限。

`PaintStats::glyph_fallbacks()` 报告最近一次 `render_prepared` 中以替换标记绘制的字形数。替换标记只用于绘制，不进入命中、caret、selection 或 UIA 几何。

## 显示映射与辅助功能

彩色字形不改变文本的显示映射：

- shaping、断行、截断、caret、selection、点击映射与辅助功能字符范围仍共用同一份整形结果。
- UIA TextPattern 按已提交的 Unicode 文本发布；UTF-16 偏移、selection 与 caret 几何与单色字体一致，不因彩色层或替换标记移动。
- 文本输入、Textarea、标签与按钮使用同一条绘制路径；emoji 与混排文本中的单色/彩色 run 各自按其字体绘制。

## 缓存身份

- shaping 缓存按文本、字号、字重、行高、字距、断行、换行、截断、对齐与装饰区分；同一文本的不同字号不会复用整形结果。
- 绘制记录按元素载荷比较，文本 run 的身份包含字体句柄、字号、variation、字形位置与 `ColorGlyphFormat`；字体或格式变化不会复用另一个 run 的绘制记录。
- 彩色与单色字形图集属于当前渲染器的设备代际（原生路径使用 `SdfMaskAtlas` 的多页格式分离 Shelf-LRU `ColorRgba8`/`MaskR8`/`LcdRgba8` 池，回退路径使用 `vello_gpu::Resources`）：缓存键包含字体身份、glyph、字号、variation、伪粗体标志、上下文颜色与格式分支，图集随渲染器实例的设备代际重建。设备丢失后新渲染器重新缓存并重绘，像素结果一致。
- 字体资产是不可变的缓存输入；改变资产或 fallback 链需要新的 `SceneCache`，不会把旧字形的缓存键迁移到新字体。

## 明确限制

- sbix 的非 PNG 图形类型（JPEG、TIFF、原始数据）与 CBDT 的原始 BGRA/掩码位图不产生彩色像素；有轮廓时回退单色轮廓，没有轮廓时使用替换标记。
- 图集上限之外（>128 ppem）的 PNG 位图字形使用替换标记，而不是未缓存位图路径。
- SVG-in-text、Colorful SVG 表与富文本不在范围内。
- 真实 Windows 字体组合、系统 Emoji 字体与不同 DPI 下的可见结果仍按[可见 Windows 验收矩阵](../acceptance/stage-three-可见验收矩阵.md)人工检查；离屏像素回归使用 `zenui-test-support` 中检入的合成 COLR、CBDT 与不可绘制夹具。

## 验证

```sh,ignore
cargo test -p zenui-render --lib text::color
cargo test -p zenui-render --test scene color_glyphs
cargo test -p zenui-render --test gpu -- --test-threads=1
cargo test -p zenui-windows --test hidden_smoke -- app_delivered_color_glyphs --test-threads=1
```

场景用例在 `crates/render/tests/scene/color_glyphs.rs`：格式识别、应用交付的 fallback 链、混合字体的单色/彩色 run、caret/selection/UIA 偏移、空文本与缓存身份。像素回归在 `crates/render/tests/gpu.rs`：COLR 图层（含调色板 alpha）在 100%/150% 下的颜色、CBDT PNG 像素、不支持位图的轮廓回退、无轮廓字形的替换标记、超出图集上限的标记、混排与设备重建。Windows 隐藏 smoke 在真实宿主与 surface 上读取一帧并检查彩色像素与 UIA 值。
