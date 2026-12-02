# Fuzz 与 property 测试

本页是确定性 fuzz/property harness 的 canonical home：覆盖的输入面、语料格式、复现与最小化、CI 冒烟预算与本地长跑。测试金字塔、层预算与串行规则见[测试架构](测试架构.md)。

## 位置与覆盖

harness 是 `zenui-test-support` 的顶层集成目标 `tests/property`；它只经公开契约读取 `zenui-style`、`zenui-render` 与 `zenui-view`，不进入生产依赖图。通用机械在 `zenui_test_support::fuzz`：SplitMix64 PRNG、语料行读取与只接受严格下降代价的收缩器。

| 目标 | 断言 |
|---|---|
| `class` | 解析器从不 panic；坏 token 全部显式报告，`ClassError` 的字符偏移与 token 精确对应；状态变体只能设置绘制属性；合法语料的声明顺序与逐 token 解析一致。 |
| `vocabulary` | 每个登记项的 canonical 名称往返；别名指向同一值；名称在域内唯一且区分大小写；未知名称返回带词汇域与原文的错误。 |
| `placement` | 任意视口、锚点、浮层尺寸、边、对齐、碰撞与偏移下不 panic；`flip`/`clamp` 夹取到安全边距；可用空间按同一公式独立重算；浮层中心出现在命中链。 |
| `scroll` | 请求偏移逐轴夹到 `[0, max]`；`max` 与内容/padding 度量自洽；不可滚动轴保持 0；根滚动落在报告范围内。 |
| `hit` | `hit_test` 与暴力逆向扫描（视口 + 矩形 + 裁剪）一致；命中链最深→根有序、每级裁剪包含命中点；滚动平移与链内偏移一致。 |

`class`、`vocabulary` 的语料是手写输入；`placement`、`scroll`、`hit` 的生成器覆盖合法输入，另用固定用例覆盖零视口、极值偏移、NaN/无穷属性、RTL、重复 Node ID 与屏外锚点。

## 确定性与复现

固定 seed 在任意平台产生同一序列；测试不读取时间、网络、GPU 或屏幕状态。每个生成输入都先完整校验；失败信息包含 suite、seed、原始用例编码、最小化后的用例与最小化步数，以及可直接重放的环境变量命令。

```sh,run
ZENUI_FUZZ_SEED=0x0c1a55f000000003 cargo test -p zenui-test-support --test property placement --locked -- --test-threads=1 --nocapture
ZENUI_FUZZ_CASES=20000 cargo test -p zenui-test-support --test property --locked -- --test-threads=1
```

第一条复现单套件失败；`ZENUI_FUZZ_SEED` 也接受十进制。第二条是本地长跑模式，`ZENUI_FUZZ_CASES` 覆盖所有生成套件，上限 1,000,000；语料回放不受影响。默认 seed 与用例数写在各自模块顶部。

最小化器只接受代价严格下降且仍失败的候选，因此有限步终止；失败信息里的最小用例是实际重新执行过的输入。`class`/`vocabulary` 的最小用例按 seed 重放；`placement`/`scroll`/`hit` 的最小用例编码与语料同格式。

## 语料

语料在 `crates/test-support/tests/property/corpus/`，按输入面分文件。`#` 开头的行与空行忽略，其余行保留前后空白。

| 文件 | 行格式 |
|---|---|
| `class_valid.txt` | 完整 class 字面量；解析必须成功。 |
| `class_invalid.txt` | 完整 class 字面量；至少一个坏 token。 |
| `vocabulary.txt` | `domain\|name`，域为 `intrinsic`、`role`、`attr`、`event`、`side`、`align`、`collision`；`name` 可以为空。 |
| `placement.txt` | `viewport=WxH anchor=point@x,y\|rect@x,y,w,h popup=WxH side=… align=… collision=… offset=… direction=ltr\|rtl`。 |
| `scroll.txt` | `viewport=WxH container=WxH content=WxH overflow_x=… overflow_y=… requested=x,y`。 |
| `hit.txt` | `viewport=WxH`、可重复的 `box=x,y,w,h` 与 `point=x,y`。 |

新增回归：把失败信息里的最小编码加入对应文件，再运行该套件的语料测试。

## 预算

冒烟默认值：`class` 与 `vocabulary` 各 512 个生成用例，`placement`、`scroll`、`hit` 各 96 个；加上语料回放共 40 个测试，随 `cargo test --workspace` 的普通 CPU 测试运行，不进入 GPU/UIA 串行批次。每个输入面在图层预算里只占一个目标；需要更高覆盖时用 `ZENUI_FUZZ_CASES` 在本地长跑，而不是在 CI 增加目标。

## 非目标

- 不引入外部 fuzzing 框架或覆盖率插桩；崩溃与断言失败由 seed 与用例编码复现。
- 不做网络、GPU、UIA client 或可见窗口输入的 fuzz；这些依赖平台与显示资源。
- 不在 CI 运行长时间随机搜索；CI 只跑固定 seed 的冒烟预算与全部语料。
