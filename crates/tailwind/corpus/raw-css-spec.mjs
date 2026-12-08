// 原始 `style="…"` 文本与 `css!` 作用域规则语料规范。
//
// 本文件补充 `spec.mjs`（仅覆盖 Tailwind utilities）：覆盖 inline `style` 文本、
// `!important` 跨四原点层序反转、`components`/`utilities`/`inline` 交互、父子作用域
// 平局、组合符（` `、`>`、`+`、`~`）、属性运算符、`:has()`/`:not()`/`:where()`/`:nth-child()`、
// `@media` 范围、`@container` 命名容器、`@supports`、`@property` 非继承初始值、
// `var()` 回退、IACVT 继承与 `currentColor`/`oklch()`/`color-mix()`。

export const RAW_CSS_SPEC = [
  // ── 1. Inline style 与四原点 `!important` 层序反转（ADR-0074） ──
  {
    id: 'raw-inline-beats-utilities-normal',
    note: '普通 inline style 声明胜过 utilities 原点普通规则',
    fixture: '<div data-probe class="u"></div>',
    utilities: '.u { padding: 16px; }',
    inline: 'padding: 10px;',
    properties_to_check: ['padding-top', 'padding-right', 'padding-bottom', 'padding-left'],
    restricted_css: true,
  },
  {
    id: 'raw-inline-beats-components-normal',
    note: '普通 inline style 声明胜过 components 原点高特异性规则',
    fixture: '<div data-probe class="card" data-open="true"></div>',
    components: ['.card[data-open="true"] { padding: 24px; }'],
    inline: 'padding: 10px;',
    properties_to_check: ['padding-top', 'padding-left'],
    restricted_css: true,
  },
  {
    id: 'raw-utilities-important-beats-inline-normal',
    note: 'utilities `!important` 胜过普通 inline style',
    fixture: '<div data-probe class="u"></div>',
    utilities: '.u { padding: 16px !important; }',
    inline: 'padding: 10px;',
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-components-important-beats-utilities-important',
    note: '`!important` 层序反转：components `!important` 胜过 utilities `!important`',
    fixture: '<div data-probe class="card u"></div>',
    components: ['.card { padding: 24px !important; }'],
    utilities: '.u { padding: 16px !important; }',
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-base-important-beats-components-important',
    note: '`!important` 层序反转：base `!important` 胜过 components `!important`',
    fixture: '<div data-probe class="b card"></div>',
    base: '.b { padding: 8px !important; }',
    components: ['.card { padding: 24px !important; }'],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-inline-important-beats-all-layers',
    note: 'inline `!important` 居最顶层，胜过 base/components/utilities 的 `!important`',
    fixture: '<div data-probe class="b card u"></div>',
    base: '.b { padding: 8px !important; }',
    components: ['.card { padding: 24px !important; }'],
    utilities: '.u { padding: 16px !important; }',
    inline: 'padding: 12px !important;',
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-inline-later-declaration-wins',
    note: '同一 inline style 文本中后写声明覆盖先写声明',
    fixture: '<div data-probe></div>',
    inline: 'padding: 8px; padding: 20px;',
    properties_to_check: ['padding-top', 'padding-left'],
    restricted_css: true,
  },
  {
    id: 'raw-inline-important-beats-later-inline-normal',
    note: '同一 inline style 文本中先写的 `!important` 胜过后写的普通声明',
    fixture: '<div data-probe></div>',
    inline: 'padding: 8px !important; padding: 20px;',
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },

  // ── 2. components vs utilities 与父子作用域平局 ──
  {
    id: 'raw-utilities-beats-high-specificity-components',
    note: '普通级联中层序优先于特异性：utilities (0,1,0) 胜过 components (0,3,0)',
    fixture: '<div data-probe class="card u" data-active="true"></div>',
    state: { pseudo: { '@probe': ['hover'] } },
    components: ['.card[data-active="true"]:hover { padding: 28px; }'],
    utilities: '.u { padding: 12px; }',
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-parent-vs-child-scope-tiebreak',
    note: '同在 components 原点且特异性相同，子作用域在前、父作用域在后，父作用域（后出现）覆盖子作用域',
    scope_roles: ['child', 'parent'],
    fixture: '<div data-probe class="card"></div>',
    components: [
      '.card { padding: 8px; background-color: rgb(200, 0, 0); }',
      '.card { padding: 20px; }',
    ],
    properties_to_check: ['padding-top', 'background-color'],
    restricted_css: true,
  },
  {
    id: 'raw-shorthand-overridden-by-longhand',
    note: '`css!` 中长手声明局部覆盖同规则或后续规则的简写分量',
    fixture: '<div data-probe class="card"></div>',
    components: ['.card { padding: 16px; padding-left: 4px; }'],
    properties_to_check: ['padding-top', 'padding-right', 'padding-bottom', 'padding-left'],
    restricted_css: true,
  },
  {
    id: 'raw-logical-padding-rtl',
    note: 'RTL 环境下逻辑属性 `padding-inline-start` 映射到物理右边',
    fixture: '<div data-probe class="card"></div>',
    state: { dir: 'rtl' },
    components: ['.card { padding-inline-start: 20px; padding-inline-end: 4px; }'],
    properties_to_check: ['padding-left', 'padding-right'],
    restricted_css: true,
  },

  // ── 3. `css!` 组合符、属性运算符与函数式伪类 ──
  {
    id: 'raw-child-combinator-direct-only',
    note: '直接子组合符 `>` 只命中直接子元素，不命中孙节点',
    fixture: '<div class="parent"><div data-probe class="item"></div></div>',
    components: ['.parent > .item { padding: 14px; }'],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-child-combinator-miss-grandchild',
    note: '直接子组合符 `>` 不命中跨层孙节点',
    fixture: '<div class="parent"><div class="mid"><div data-probe class="item"></div></div></div>',
    components: ['.item { padding: 6px; } .parent > .item { padding: 14px; }'],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-descendant-combinator',
    note: '后代组合符命中任意深度的后代节点',
    fixture: '<div class="ancestor"><div><div data-probe class="target"></div></div></div>',
    components: ['.ancestor .target { color: rgb(255, 0, 0); }'],
    properties_to_check: ['color'],
    restricted_css: true,
  },
  {
    id: 'raw-next-sibling-combinator',
    note: '相邻兄弟组合符 `+` 命中紧随其后的兄弟节点',
    fixture: '<div><div class="lead"></div><div data-probe class="item"></div></div>',
    components: ['.item { padding: 4px; } .lead + .item { padding: 18px; }'],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-subsequent-sibling-combinator',
    note: '通用兄弟组合符 `~` 命中非相邻后序兄弟节点',
    fixture: '<div><div class="lead"></div><div class="gap"></div><div data-probe class="item"></div></div>',
    components: ['.item { padding: 4px; } .lead ~ .item { padding: 22px; }'],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-attribute-operators-all',
    note: '属性选择器 `=`/`~=`/`^=`/`$=`/`*=` 联合匹配',
    fixture: '<div data-probe data-role="ghost primary" data-id="btn-save-ok" data-tag="my-zen-box"></div>',
    components: [
      '[data-role~="primary"][data-id^="btn-"][data-id$="-ok"][data-tag*="zen"] { padding: 15px; }',
    ],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-has-specificity-and-matching',
    note: '`:has(:checked)` 条件命中并按参数最高特异性参与级联',
    fixture: '<div data-slot="row"><input type="checkbox" checked /><div data-probe data-slot="label" class="label"></div></div>',
    components: [
      '.label { color: rgb(0, 0, 255); }',
      '[data-slot="row"]:has(:checked) [data-slot="label"] { color: rgb(0, 128, 0); }',
    ],
    properties_to_check: ['color'],
    restricted_css: true,
  },
  {
    id: 'raw-where-zero-specificity',
    note: '`:where(...)` 特异性恒为 (0,0,0)，低于单元素选择器 (0,0,1)',
    fixture: '<div data-probe class="a b c"></div>',
    components: [
      'div { padding: 6px; }',
      ':where(.a.b.c) { padding: 24px; }',
    ],
    properties_to_check: ['padding-top'],
    restricted_css: false,
  },
  {
    id: 'raw-nth-child-an-plus-b',
    note: '`:nth-child(2n + 1)` 命中第 3 个子节点并凭借更高特异性覆盖 `.item`',
    fixture: '<div><div class="item"></div><div class="item"></div><div data-probe class="item"></div></div>',
    components: [
      '.item:nth-child(2n + 1) { padding: 19px; }',
      '.item { padding: 5px; }',
    ],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },

  // ── 4. `@media` 范围、`@container` 命名容器与 `@supports` ──
  {
    id: 'raw-media-range-match',
    note: '`@media (width >= 48rem)` 在 1024px 视口下命中',
    fixture: '<div data-probe class="box"></div>',
    state: { width: 1024 },
    components: [
      '.box { padding: 8px; } @media (width >= 48rem) { .box { padding: 24px; } }',
    ],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-media-range-miss',
    note: '`@media (width >= 48rem)` 在 500px 视口下不命中',
    fixture: '<div data-probe class="box"></div>',
    state: { width: 500 },
    components: [
      '.box { padding: 8px; } @media (width >= 48rem) { .box { padding: 24px; } }',
    ],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-container-named-width-query',
    note: '命名容器查询 `@container card (width >= 300px)` 查询最近匹配容器宽度',
    fixture: '<div class="wrap"><div data-probe class="inner"></div></div>',
    components: [
      '.wrap { container-type: inline-size; container-name: card; width: 400px; }',
      '.inner { padding: 4px; } @container card (width >= 300px) { .inner { padding: 20px; } }',
    ],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
  {
    id: 'raw-supports-compound-condition',
    note: '`@supports (display: grid) and (not (display: bogus))` 静态求值为真',
    fixture: '<div data-probe class="box"></div>',
    components: [
      '.box { padding: 4px; } @supports (display: grid) and (not (display: bogus)) { .box { padding: 18px; } }',
    ],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },

  // ── 5. 符号值：`var()` 回退、IACVT、`currentColor`、`oklch`、`color-mix`、`@property` ──
  {
    id: 'raw-var-inherited-and-fallback',
    note: '自定义属性默认沿祖先继承，缺失变量使用 `var(--missing, fallback)`',
    fixture: '<div class="root"><div data-probe class="child"></div></div>',
    components: [
      '.root { --pad: 14px; }',
      '.child { padding-top: var(--pad); padding-bottom: var(--missing, 6px); }',
    ],
    properties_to_check: ['padding-top', 'padding-bottom'],
    restricted_css: true,
  },
  {
    id: 'raw-var-iacvt-reverts-to-inherited',
    note: '未定义变量无回退触发 IACVT：继承属性回退到父值，不回落到同元素低优先级声明',
    fixture: '<div class="parent"><div data-probe class="child"></div></div>',
    components: [
      '.parent { color: rgb(10, 20, 30); }',
      '.child { color: rgb(255, 0, 0); color: var(--does-not-exist); }',
    ],
    properties_to_check: ['color'],
    restricted_css: true,
  },
  {
    id: 'raw-currentcolor-oklch-color-mix',
    note: '`oklch()`、`currentColor` 与 `color-mix(in oklab, ...)` 在 inline 与 `css!` 中协作求值',
    fixture: '<div data-probe class="chip"></div>',
    components: [
      '.chip { --brand: oklch(0.62 0.18 250); color: var(--brand); border-style: solid; border-width: 2px; border-color: currentColor; }',
    ],
    inline: 'background-color: color-mix(in oklab, var(--brand) 50%, transparent);',
    properties_to_check: ['color', 'border-top-color', 'background-color'],
    restricted_css: true,
  },
  {
    id: 'raw-property-non-inherited-initial',
    note: '`@property` 声明 `inherits: false` 与 `initial-value` 后，子节点不继承父节点赋值而取初始值',
    fixture: '<div class="parent"><div data-probe class="child"></div></div>',
    properties: '@property --card-pad { syntax: "<length>"; inherits: false; initial-value: 10px; }',
    components: [
      '.parent { --card-pad: 30px; }',
      '.child { padding-top: var(--card-pad); }',
    ],
    properties_to_check: ['padding-top'],
    restricted_css: true,
  },
]
