# 彩色字形测试夹具

本目录的四个字体由 [`generate.py`](generate.py) 从零生成，只用于 render、
windows 与测试宿主的彩色字形回归。它们不含第三方字体或美术资源。

| 文件 | 表 | 用途 |
| --- | --- | --- |
| `ColorEmoji-Colr.ttf` | `COLR` v0 + `CPAL` | U+1F600 的分层彩色字形：左半红、右半绿，中间一条 50% alpha 的蓝色层 |
| `ColorEmoji-Cbdt.ttf` | `CBDT`/`CBLC` | U+1F600 的 32×32 PNG 位图：左红右绿，中心黄色 |
| `ColorEmoji-Unsupported.ttf` | `CBDT`/`CBLC`（原始 BGRA） | U+1F600 无轮廓，只能画替换标记；U+1F602 有轮廓，回退单色 |
| `ColorEmoji-Mono.ttf` | 无彩色表 | 同形单色轮廓，用于格式与 fallback 对照 |

字体家族名分别是 `ZenUI Color Colr`、`ZenUI Color Cbdt`、
`ZenUI Color Unsupported` 与 `ZenUI Color Mono`。所有字体共享同一 glyph
顺序与 `U+0041` 轮廓，便于混合文本与缓存断言。

## 生成

需要 fontTools（测试于 4.69.1）：

```sh,ignore
pip install fonttools==4.69.1
python generate.py
```

每次修改夹具都重新运行脚本并提交生成结果；脚本输出使用固定像素与固定
表顺序，因此重复生成得到相同字节。

## 许可

生成脚本与生成的字体文件由 ZenUI 仓库以 CC0-1.0 公有领域贡献发布。字形
只是矩形、位图方块与一个测试字母，不含任何真实 emoji 美术或第三方轮廓。
