---
status: accepted
date: 2026-12-27
supersedes: [0003, 0087, 0090]
---

# 每窗口双轨色彩契约、跨视觉切片与 Render-Graph v3 单队列多 Pass 调度

## 背景

[ADR-0003](0003-native-renderer-stack.md) 将渲染表面固定为单一非 sRGB `Bgra8Unorm` 路径；[ADR-0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md) 与 [ADR-0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md) 在 `vello_gpu` 限制下采用了跨波次多次 `queue.submit`（`filter_graph.rs` 1 处 + `backdrop_graph.rs` 7 处）、手动 texel 加载的 `filter.wgsl`、RGBA 格式的 `mask_accum_a/b` 缓冲、每次上传即清理或按需重分配的暂存 Uniform 缓冲，以及整屏 `PersistentTarget` 局部编码暂存纹理。

要在桌面 4K 与高刷（至 240Hz）场景下同时满足 CSS sRGB 既有金图兼容、显式宽色域/HDR 输出、能量守恒亚像素文本、低显存占用与高精度阴影/超椭圆解析渲染，需要统一收口色彩工作空间、跨视觉合成资格、单队列多 Pass 资源调度与算法精度契约。

## 决策

部分取代 [ADR-0003](0003-native-renderer-stack.md) 的单一 `Bgra8Unorm` 表面条款，以及部分取代 [ADR-0087](0087-unified-wgsl-render-graph-for-filters-and-effects.md) / [ADR-0090](0090-unified-render-graph-for-mask-and-backdrop-filter.md) 中关于多 `queue.submit` 调度、手动加载滤波、RGBA 蒙版累积纹理与 96 B 静态终拷 UBO 的条款（保留三者关于非 sRGB 8-bit 兼容结论、10 项滤镜语义、W3C Backdrop Root 与依赖波次划分的条款）：

1. **Render-Graph v3：单命令队列（1 Submit）+ 有序多 `RenderPass` + 录制前定容 Uniform**：
   - 明确以“每帧 1 次命令队列提交内含多个有序 `RenderPass` + 显式资源屏障”演进 Render-Graph v2，而非强行合并为单一 `RenderPass`（`backdrop-filter`、非 `normal` 混合模式、多图层 `mask-*` 与隔离层必须先结束前序写入再以只读采样，杜绝附件回读环）。同一波次内的 SDF、文本、图像与内联 `SparseStrips` 合并入同一 `RenderPass` 顺序绘制。
   - 消灭全部 8 处跨波次 `queue.submit`；采用两阶段“先规划总字节数并完成容量扩容/锁定稳定 GPU 缓冲身份 → 再录制全部 Pass”的帧内单调 Uniform 分配（覆盖全部 7 处 `staging.clear()` / `upload_staged_uniforms` 调用点），严禁在录制任意 Pass 后替换底层缓冲或重复 `clear()`；同步将 `mask_pipeline.rs` 96 B 静态终拷 UBO 与 `sdf_pipeline.rs` 48 B 视口 UBO 迁至每 Pass 动态偏移或根常量。
   - `filter.wgsl` 切至槽位安全硬件双线性滤波：`EdgeMode::Clamp` 夹紧 UV 至 `[src_rect.xy + 0.5, src_rect.zw - 0.5] / tex_size`；`EdgeMode::Transparent` 配套 1-texel 零值 gutter 与逐采样脚印遮罩，且 `ScratchB`/`ScratchC` 每页首次写入执行 `LoadOp::Clear(TRANSPARENT)` 防止跨帧脏 gutter 渗入。
   - `mask_accum_a/b` 改为 `R8Unorm`（同步将 `mask_pipeline.rs` 采样通道由 `.a` 改为 `.r`、目标写入切为 `ColorWrites::RED`），仅 `mask_layer_tex` 保持 RGBA 以支撑 `mask-mode: luminance`。
   - 局部更新直接在 `PersistentTarget` 上按剪裁矩形清绘，消除现行整屏 `partial-encode scratch` 纹理。
2. **4K 显存分级账本与 DX12 Placed-Heap 铁律**：
   - 不可别名的交换链与 `PersistentTarget`（及可选 `Depth16Unorm`）归入固定常驻区，绝不计入瞬态别名池；仅离屏滤波、蒙版与隔离层中间纹理进入瞬态池。
   - 原生 DX12 瞬态池严格按 `D3D12_RESOURCE_HEAP_TIER_1`（与 `ResourceBindingTier >= TIER_2` 正交）拆分为三类互斥堆：`ALLOW_ONLY_BUFFERS`、`ALLOW_ONLY_NON_RT_DS_TEXTURES`、`ALLOW_ONLY_RT_DS_TEXTURES`；每次 `D3D12_RESOURCE_BARRIER_TYPE_ALIASING` 激活后首个 Pass 强制执行 `DiscardResource` 或 `LoadOp::Clear`（禁止 `LoadOp::Load` 防残留 DCC/HTILE 元数据触发 TDR）；资源析构严格先于堆释放且绑定 `device_epoch`。
3. **每窗口双轨色彩契约、按平台/显示模式输出与跨视觉切片不变量**：
   - 默认窗口走 `LegacySrgb8`（`Bgra8Unorm` 直通），完整保持既有 CSS sRGB 与组件金图一致；显式启用宽色域/HDR 的窗口走 `LinearExtendedFP16`（内部统一扩展线性 BT.709/sRGB 原色，锚定 `1.0 = SDR white`），绝不在滚动中隐式切换主交换链格式。
   - `LinearExtendedFP16` 最终输出 Pass 按目标 `ColorSpace` 与显示模式严格分支：
     - **Windows `LinearScRgb`（`R16G16B16A16_FLOAT` + `DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709`）**：经 DisplayConfig `GET_ADVANCED_COLOR_INFO_2`（旧系统回退 `GET_ADVANCED_COLOR_INFO`）判定 `WindowsColorMode`；仅 `WindowsColorMode::Hdr` 下执行 `out.rgb = in.rgb * (sdr_white_level_nits / 80.0); out.a = in.a`（严格保持透明表面 `.a` 不超过 `1.0`）；`WideColorGamutSdr` 与 `Sdr` 均保持 `out = in` 恒等输出。
     - **macOS `LinearEdr`（`CAMetalLayer` + `wantsExtendedDynamicRangeContent = true` + `kCGColorSpaceExtendedLinearSRGB`）**：原生 `1.0 = 当前显示 SDR 亮度`，保持 `1.0 -> 1.0` 不乘 headroom；同时监听 `NSApplication.didChangeScreenParametersNotification` 与 `NSWindow.didChangeScreenNotification` 刷新 `maximumExtendedDynamicRangeColorComponentValue`，仅作高光色调映射/软夹紧上限。
     - **Windows `PqBt2020`（`R10G10B10A2_UNORM` + `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`）**：严格受“不透明非 Alpha 混合交换链 + `WindowsColorMode::Hdr` + `DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT`”三重门禁约束，任一条件不满足自动回退 `LinearScRgb` 或 `LegacySrgb8`；启用时执行四步管道（`in.rgb * sdr_white_level_nits` → 线性 BT.709→BT.2020 矩阵 → 高光色调映射/色域映射 → SMPTE ST 2084 PQ OETF，`out.a = 1.0`）。
   - **视觉层切片不变量与 `HdrOverlayEligibility`**：按绘制序将 `display_list` 划分为连续层切片，每个切片唯一归属一张视觉/表面；任何独立 HDR 或离载子视觉若与主目标在 Z 序交错，必须将主目标显式拆分为底层/顶层切片或执行预乘 Alpha 挖洞。独立 FP16 HDR 子视觉仅在同时满足无特效祖先、无未切片的后续主目标重叠、无后续跨边界 `backdrop-filter`/混合采样域且裁剪可由宿主准确表达时生效，否则自动并入共享 FP16 Render-Graph 单目标合成。
4. **分轨双路径文本引擎**：
   - **Path A（常规正文提示图集）**：共享 LCD 图集按物理从左到右 `(left, center, right)` 存入 `.rgb`；BGR 条纹屏仅将空间覆盖率重排为 `cov_rgb = tex.bgr`，前景色 `F_lin` / `f_srgb` 严格保持 `(R, G, B)` 色道不变。`LegacySrgb8` 不透明目标采用端点精确、中灰有界近似的双源 LCD 混合；`LinearExtendedFP16` 不透明目标采用能量守恒覆盖率公式 `c_adj = contrast_lut(cov_rgb, clamp(f_srgb, 0, 1))`、`α_rgb = F_a * clip_cov * c_adj`、`S0 = F_lin * α_rgb`、`S1 = α_rgb`（全覆盖时 `c_adj = (1, 1, 1)`，Alpha 混合态独立设为 `SrcAlpha = Zero, DstAlpha = One`）。静态 `SubpixelEligibility` 要求 `TargetOpacityClass == OpaqueScanout`、后端具备 `dual_source_blending`、表面具有已知 `Rgb`/`Bgr` `SubpixelLayout` 且无旋转/滤镜/非 1:1 光栅后缩放；`AlphaBearing` 离屏目标静态路由单通道预乘灰阶管线。
   - **Path B（公有领域 `Slug` GPU 二次贝塞尔直绘）**：承接大字、旋转/缩放与 240Hz 可变字体动效（含 CFF/CFF2 三次→二次有界细分与每帧曲线纹素流控，保留上游 MIT 许可声明）。
5. **解析几何、阴影、光学材质与过绘优化契约**：
   - **Spandrel 卷积分解阴影**：圆形各向同性圆角在 `r/σ <= 4.0` 使用 `96×96×32 R16Float` 3D LUT（半纹素重映射 `uv = (n * (N - 1) + 0.5) / N`，无 `R16Float` 线性滤波时无缝回退 `GL10`），`r/σ > 4.0` 先做八分象限交换 `if u > v { swap(u, v) }` 再执行局部 `GL10` 求积，离线校验单角、4 角小盒与 `r/σ = 4.0` 接缝全项 `< 0.25 LSB`；非等比或椭圆模糊阴影路由各向异性求积或离屏滤波；外阴影跳过重绘仅允许在主 `PersistentTarget` 局部更新且全部向外取整 `clear_rects` 并集严格落于 `cutout_bounds.inset(1.0px)` 内且几何/阴影/特效不变时触发。
   - **椭圆/仿射圆角与能力门控 W3C `corner-shape: superellipse(K)`**：椭圆圆角经尺度约化复用精确解析面积；`superellipse(K)` 遵循 W3C CSS Borders 4 对称定义（令 `p = 2^|K|`：凸角 `K >= 0` 为 `x^p + y^p = 1`，如 `bevel` `K = 0` 得 `p = 1`、`round` `K = 1` 得 `p = 2`、`squircle` `K = 2` 得 `p = 4`；凹角 `K < 0` 为关于对角线 `x + y = 1` 的对称补集 `(1 - x)^p + (1 - y)^p = 1`，如 `scoop` `K = -1` 过 `(1 - 2^(-1/2), 1 - 2^(-1/2))`）与 §3.9.5 对角内凸包缩放前置，凹角（`K < 0`）走补集裁剪或 `SparseStrips`，凸角走对角拆分 `GL4` + `p = 4`（`squircle`）无相消代数有理化 + `u_n^p < 1e-2` / `t_n < 1e-2` 3 项 Horner 泰勒防 `f32` 相消（离线门禁 `r <= 4096` 全八分象限 `< 0.1 LSB`、`r = 50,000` 切线带 `< 0.25 LSB`）。
   - **模糊与材质分流**：CSS `filter: blur()` 走槽位安全硬件双线性可分离高斯；玻璃/光学材质走 9/13-tap 抗闪烁预滤 + `2^k` 相位锁定连续 Dual Kawase；输出端 IGN/蓝噪声 TPDF 抖动显式排除锐利文字与 UI 细边。
   - **过绘消除**：常驻 CMDC（512 B 位图）与全影响域 CDBR（冲突域覆盖 `effective_paint_bounds`、`world_input_outset`、`EffectSpan`/`BackdropRoot`/混合/裁剪屏障）；仅在无回读特效且遮挡体数 `<= 65,534` 时按条件启用根级纯深度整数内切核 Early-Z（从后到前递增秩 `k`，`z(k) = (65535 - k) / 65535.0`，Pass 1 纯深度 `Less` 写入凸角不透明矩形严格内切整数核，Pass 2 `LessEqual` 读测保精确绘制序）。

## 后果

- **帧提交与显存开销收敛**：每帧由多次 `queue.submit` 收敛为单次有序多 Pass 提交，通过 `mask_accum_a/b` `R8Unorm`、消除整屏局部暂存纹理与 Placed-Heap 别名大幅压低 4K 瞬态显存。
- **双轨兼容与零意外色偏**：既有 8-bit sRGB 窗口零行为回退，宽色域/HDR/EDR/PQ 窗口按平台显示协议精确输出且不会出现 SDR 下中灰过曝或透明表面非法 PQ 量化。
- **精度与验证门槛前移**：Spandrel 3D LUT/GL10、`superellipse(K)`、FP16 双源文本与 `Plus`/`PlusLighter` 均绑定离线数值表与像素金图门禁，避免隐蔽边界退化。

## 考虑过的选项

- **将全应用默认切换为单一 FP16 线性管线**：会翻倍默认 4K 交换链与持久目标固定显存并改变所有既有 8-bit sRGB CSS 混合与组件金图结果，破坏 [ADR-0003](0003-native-renderer-stack.md) 兼容基线。拒绝。
- **无条件启用 Early-Z 深度预通、2D 延迟渲染或桌面 16×16 软分块**：在常见低遮挡 UI 帧上深度清写或 G-Buffer 读写反而拉高带宽，且 IMR 混合阶段无法读目标 Alpha 早退。拒绝。
- **采用 MTSDF 作为 2D UI 正文主文本方案**：12–16px 常规桌面字号下缺乏网格提示与亚像素覆盖质量，仅保留解析曲线（`Slug`）处理大字、旋转缩放与高频可变字体动效。拒绝。
