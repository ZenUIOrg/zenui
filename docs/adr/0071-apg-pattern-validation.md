---
status: accepted
date: 2026-12-06
---

# APG pattern 校验的归属与扫描方式

## 背景

- 组件的键盘与辅助功能契约由各组件自己的测试逐条断言；换一个组件或改一次部件合并方式，就要重写一遍断言。
- UI SDK 的测试面用 `checkPattern(root, pattern)` 统一检查 APG 的角色、可访问名称、tab stop、id 引用与键盘接口。ZenUI 的类型化词汇与它不同：没有 `option`、`menubar` 与 `haspopup`，列表框是 `list` + `listitem` + `selected`；部件模型又让最终元素由调用方渲染。
- 战役 #724 要求 APG 校验进入门禁，新增组件默认纳入。

## 决策

**校验器在 `zenui-test::apg`**

- 校验读已提交呈现与辅助功能树，也就是键盘与读屏用户实际遇到的那份最终元素；它不读部件内部结构。元素带 `data-slot` 时，失败信息按槽位指出是哪个部件缺了哪条契约，否则按标签、角色、名称与结构路径指出。
- 覆盖 14 个 pattern：checkbox、switch、slider、disclosure、accordion、listbox、tabs、radio group、toolbar、tree view、menu、dialog (modal)、alert dialog、combobox。
- `check_pattern(window, pattern)` 校验指定 pattern；`check_patterns(window)` 扫描整棵树，pattern 由元素角色决定，组件不登记自己属于哪个 pattern。
- 扫描先校验弹层里的根，再校验弹层本身：弹层的校验用 Escape 关闭它，关闭后里面的根不再可见。轮到某个根时它已经不可见，这个根被跳过。
- 组合框的弹层列表归组合框的 pattern，不作为独立列表框。内联菜单（没有触发器、不在 overlay 里）不要求焦点在菜单内，Escape 也不归它。组合框与它的弹层同处一层 overlay 时，Escape 由那层 overlay 的 pattern 校验。
- 手风琴由「包含展开按钮的 heading」识别。标题不在 heading 里的手风琴与一组 disclosure 在结构上无法区分，扫描把它当 disclosure；需要 accordion 契约时显式调用 `check_pattern`。

**目录在 `zenui-conformance`**

- `tests/public_sdk/apg.rs` 给每个带 pattern 角色的公共组件一个最小挂载，扫描整棵窗口树。组件清单随 `zenui::ui` 的新增组件更新。
- 目录以 `zenui-test` 为 dev 依赖：它是公共测试宿主，conformance 仍然只依赖公共 SDK。
- 已知的组件偏差按 issue 逐条钉住：问题必须命中一条钉子，钉子也必须仍然命中一个问题，偏差修好后钉子失效。
- 另一个用例固定全部 pattern 都被目录覆盖。

## 后果

- 组件的 APG 契约由一份校验器固定；新增组件挂进目录即被校验，不需要改校验器。
- 校验会按键并改变已提交状态，结束时把能恢复的焦点与状态放回去；调用方要先把弹层打开。
- 目录首轮暴露四个组件偏差（#819–#822），修好之前以钉子的形式留在门禁里。

## 考虑过的选项

- **每个组件在自己的测试里写 APG 断言**：契约分散，换组件就要重写。
- **校验器读部件内部结构**：辅助技术看到的是部件合并后的最终元素，部件内部结构变化不应让校验失效。
- **扫描时用「两个以上展开按钮」识别手风琴**：并排的两个 Collapsible 会被误判。
- **把组件目录放在 `zenui-test`**：目录要从外部消费者视角固定公共组件面，conformance 才是那个位置。
