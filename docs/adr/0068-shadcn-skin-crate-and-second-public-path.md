---
status: superseded-in-part
date: 2026-12-06
superseded_by: [0074, 0105]
---

# zenui-shadcn 皮肤 crate 与第二条公共路径

## 背景

ADR-0066 把 `zenui-ui` 收敛为无样式行为原语加部件，并决定配方与组件外观移入皮肤 crate。皮肤需要独立于行为演进：同一批原语要能套用 shadcn `--base ui-sdk` 的 nova 配方，换皮肤不改组件代码。

- 配方是数据（class 字面量加类型化变体枚举），需要一个不承载行为、也不被原语实现细节污染的归属。
- 皮肤部件要经 facade 的规范路径进入应用；`zenui::ui` 已经承担组件与行为层，再往里塞皮肤会让两条路径混在一起。
- 新 crate 必须落在既有的依赖边、unsafe 边界与预算检查里，否则皮肤会成为架构检查的盲区。

## 决策

- 新增内部实现 crate `zenui-shadcn`（`crates/shadcn`），依赖 `zenui-ui`、`zenui-style`、`zenui-view` 与 `zenui-macro`；它是 Tier 3、`publish = false`、crate 级 `doc(hidden)`，不链接 renderer、host 或平台 crate。
- facade 依赖 `zenui-shadcn` 并 re-export 为 `zenui::shadcn`。这是 facade 的第二条公共路径：组件与行为经 `zenui::ui`，皮肤经 `zenui::shadcn`。皮肤类型不进入 `prelude`；`prelude` 仍然只汇总高频稳定类型。
- crate 只放皮肤与组合：配方是数据，部件把配方、slot 与变体 data 属性交给调用方渲染的元素。行为、键盘、焦点与可访问性语义留在 `zenui-ui` 的原语里，皮肤不实现也不覆盖它们。
- 配方是 class 字面量加类型化变体枚举：字面量按封闭词表解析，坏 token 是 crate 内部错误并由单元测试覆盖。合并顺序固定为配方在前、调用方 class 在后，同属性同条件按后来者胜。
- 皮肤部件基于 `PartContext`、`PartRenderer`、`view::data_attr` 与 `ClassList`，用 `#[component(root = ::zenui_view)]` 成为组件，因此 facade 的 `view!` 可以直接使用皮肤部件标签。
- 接入 workspace、`check-architecture` 的依赖边允许表与 SDK 预算集合；`zenui-shadcn` 的生产文件按 SDK crate 计预算。
- 组件集成测试放在 facade 层的 `ui` 测试目标里，皮肤 crate 内只保留配方等单元测试，避免 `shadcn -> zenui-test -> facade -> shadcn` 的 dev 依赖环。

## 后果

- 用户只依赖 `zenui` 即可获得组件与皮肤；配方与部件皮肤的规范路径只有 `zenui::shadcn` 一处。
- facade 的 workspace 依赖从七个增加到八个，仍是纯 re-export。
- 皮肤层与行为层分离后，原语去样式化与皮肤落地可以各自推进；皮肤部件在原语部件化之前只发布 slot、变体 data 属性与配方。
- 配方内容受封闭词表约束：词表缺的条件、颜色角色与刻度在皮肤里仍然是解析错误，不做静默降级。

## 考虑过的选项

- **把皮肤放进 `zenui-ui`**：皮肤与行为绑回同一个 crate，无法独立演进，也违背 ADR-0066 的去样式化方向。
- **皮肤作为用户直接依赖的外部 crate**：用户要维护两个依赖，皮肤也无法随 SDK 一起测试与门禁。
- **皮肤部件写成普通函数**：部件不是组件，facade 的 `view!` 无法把它当作组件标签使用，每个调用方都要自己包一层。
- **让皮肤 crate 依赖 `zenui-macro` 之外的过程宏或 CSS 运行时**：配方必须留在编译期封闭词表内，运行时字符串与选择器引擎不在范围内。
