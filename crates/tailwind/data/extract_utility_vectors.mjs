// Tailwind CSS 4.3.5 全量静态工具表与 1,201 键离线差分向量生成器。
//
// 从钉住的 `tailwindcss@4.3.5` 运行时提取两张入库表：
// 1. `static-utilities.tsv`：全部 889 个主题无关纯静态工具（全量 890 静态工具除去唯一
//    依赖 `--breakpoint-*` 的 `container`），含顶层声明、`AtRoot` `@property` 列表、
//    嵌套规则与内部 `@media`，由 `crates/tailwind/src/tables.rs` 在运行时 O(1) 加载；
// 2. `utility-parity-vectors.tsv`：覆盖全部 890 静态工具、245 正功能根 + 70 负功能根、
//    6 个 `--default-*` 主题覆写、50 个裸主题功能根、16 处 `--tw-sort` 排序对、4 组
//    静/动重叠键与多发射跨候选交错序列的离线差分向量，供 `cargo test` 离线零差异核对。
//
// 用法（在任意目录执行，指定安装 tailwindcss@4.3.5 的 --tools 目录）：
//   node crates/tailwind/data/extract_utility_vectors.mjs --tools <tools> --out crates/tailwind/data [--check]

import { createHash } from 'node:crypto'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { pathToFileURL } from 'node:url'

const TAILWIND_VERSION = '4.3.5'
const TAILWIND_COMMIT = '30cfc528020405fb69c28d3904758c3cb0e4fd96'

// ── 共享主题剖面（与 Rust 测试侧严格逐项对齐） ──

const MINIMAL_THEME = [
  ['--spacing', '0.25rem'],
]

const OVERRIDE_THEME = [
  ['--default-border-width', '3px'],
  ['--default-outline-width', '3px'],
  ['--default-ring-width', '3px'],
  ['--default-ring-color', '#123456'],
  ['--default-transition-timing-function', 'cubic-bezier(0.1, 0.2, 0.3, 0.4)'],
  ['--default-transition-duration', '250ms'],
  ['--translate-x-4', '3rem'],
  ['--color-solid', '#ff00ff'],
  ['--padding-px', '5px'],
  ['--size-auto', '42px'],
  ['--width-auto', '99px'],
  ['--border-width-2', '7px'],
  ['--color-2', '#222222'],
  ['--color-sm', '#abcdef'],
  ['--color-brand', '#336699'],
  ['--breakpoint-tablet', '50rem'],
  ['--shadow', '0 2px 4px red'],
  ['--inset-shadow', '0 2px 4px red'],
  ['--inset-shadow-custom', '0 1px 2px blue'],
  ['--text-shadow', '0 1px 2px black'],
  ['--text-shadow-custom', '0 2px 3px green'],
  ['--drop-shadow', '0 1px 2px rgba(0, 0, 0, 0.5)'],
  ['--blur', '6px'],
  ['--backdrop-blur', '10px'],
  ['--opacity', '0.42'],
  ['--z-index', '77'],
  ['--order', '5'],
  ['--aspect', '2 / 1'],
  ['--transform-origin', '10% 20%'],
  ['--perspective-origin', '30% 40%'],
  ['--perspective', '500px'],
  ['--cursor', 'crosshair'],
  ['--animate', 'pulse 2s infinite'],
  ['--tracking', '0.12em'],
  ['--outline-offset', '5px'],
  ['--text-underline-offset', '4px'],
  ['--ease', 'ease-in'],
  ['--transition-delay', '120ms'],
  ['--content', '"hello"'],
  ['--line-clamp', '3'],
  ['--grid-template-columns', '1fr 2fr'],
  ['--grid-template-rows', 'auto 1fr'],
  ['--grid-auto-columns', '100px'],
  ['--grid-auto-rows', '50px'],
  ['--grid-column', '1 / 3'],
  ['--grid-column-start', '2'],
  ['--grid-column-end', '4'],
  ['--grid-row', '1 / 2'],
  ['--grid-row-start', '1'],
  ['--grid-row-end', '3'],
  ['--columns', '4'],
  ['--list-style-type', 'square'],
  ['--list-style-image', 'url(x.png)'],
  ['--object-position', 'left top'],
  ['--radius', '6px'],
  ['--scale', '120%'],
  ['--skew', '15deg'],
  ['--rotate', '30deg'],
  ['--brightness', '80%'],
  ['--contrast', '90%'],
  ['--hue-rotate', '45deg'],
  ['--saturate', '110%'],
  ['--backdrop-brightness', '85%'],
  ['--backdrop-contrast', '95%'],
  ['--backdrop-hue-rotate', '60deg'],
  ['--backdrop-saturate', '130%'],
  ['--backdrop-opacity', '0.6'],
  ['--opacity-half', '0.5'],
  ['--background-image-hero', 'url(hero.png)'],
  ['--gradient-color-stop-positions-mid', '45%'],
  ['--stroke-width-thick', '4'],
  ['--text-decoration-thickness-thick', '3px'],
  ['--ring-width-thick', '5px'],
  ['--ring-offset-width-thick', '6px'],
  ['--outline-width-thick', '4px'],
  ['--divide-width-thick', '4px'],
  ['--transition-property-custom', 'width, height'],
  ['--transition-duration-fast', '80ms'],
  ['--leading-custom', '1.8'],
  ['--font-display', '"Display", sans-serif'],
  ['--font-display--font-feature-settings', '"ss01"'],
  ['--font-display--font-variation-settings', '"opsz" 32'],
  ['--text-hero', '4rem'],
  ['--text-hero--line-height', '1.1'],
  ['--text-hero--letter-spacing', '-0.02em'],
  ['--text-hero--font-weight', '700'],
  ['--spacing-custom', '13px'],
  ['--border-spacing-custom', '9px'],
  ['--scroll-margin-custom', '11px'],
  ['--scroll-padding-custom', '12px'],
  ['--text-indent-custom', '14px'],
  ['--width-custom', '200px'],
  ['--height-custom', '150px'],
  ['--size-custom', '88px'],
  ['--margin-custom', '7px'],
  ['--padding-custom', '8px'],
  ['--inset-custom', '9px'],
  ['--gap-custom', '10px'],
  ['--space-custom', '11px'],
  ['--flex-basis-custom', '120px'],
  ['--translate-custom', '15px'],
  ['--max-width-custom', '333px'],
  ['--min-width-custom', '44px'],
  ['--min-height-custom', '55px'],
  ['--max-height-custom', '66px'],
  ['--shadow-unmatched', '0 2px ) red'],
  ['--shadow-unmatched-bare', '0 1px 2px )'],
  ['--shadow-unmatched-word', '0 2px foo) red'],
  ['--breakpoint-eq-zeta', '40rem'],
  ['--breakpoint-eq-alpha', '40rem'],
  ['--breakpoint-eq-beta', '40.0rem'],
]

const INLINE_THEME = [
  ['--default-transition-timing-function', 'linear'],
  ['--default-transition-duration', '200ms'],
  ['--spacing', '0.5rem'],
  ['--color-brand', '#336699'],
  ['--shadow', '0 2px 4px red'],
]

const VAR_THEME = [
  ['--breakpoint-foo', 'var(--bar)'],
  ['--breakpoint-empty', ''],
  ['--container-foo', 'var(--bar)'],
  ['--container-empty', ''],
  ['--breakpoint-1_5', '30rem'],
  ['--container-2_5xl', '45rem'],
]

function parseArgs(argv) {
  const args = { check: false }
  for (let index = 0; index < argv.length; index += 1) {
    const key = argv[index]
    if (key === '--check') args.check = true
    else if (key.startsWith('--')) {
      args[key.slice(2)] = argv[index + 1]
      index += 1
    } else throw new Error(`无法识别的参数 ${key}`)
  }
  for (const key of ['tools', 'out']) {
    if (!args[key]) throw new Error(`缺少 --${key}`)
  }
  return args
}

async function loadTailwind(tools) {
  const require = createRequire(path.join(tools, 'package.json'))
  const resolveCss = (id, base) => {
    const file = require.resolve(id + '/index.css', { paths: [base] })
    return { path: file, base: path.dirname(file), content: readFileSync(file, 'utf8') }
  }
  const version = require('tailwindcss/package.json').version
  if (version !== TAILWIND_VERSION) {
    throw new Error(`tailwindcss 版本是 ${version}，应为 ${TAILWIND_VERSION}`)
  }
  const lock = JSON.parse(readFileSync(path.join(tools, 'package-lock.json'), 'utf8'))
  const bundle = path.join(tools, 'node_modules', 'tailwindcss', 'dist', 'lib.mjs')
  const mod = (await import(pathToFileURL(require.resolve('tailwindcss')).href)).default
  const loadDesign = async (css) =>
    mod.__unstable__loadDesignSystem(
      css,
      { base: tools, loadStylesheet: async (id, base) => resolveCss(id, base) },
    )
  const compileCss = async (css) =>
    mod.compile(css, { base: tools, loadStylesheet: async (id, base) => resolveCss(id, base) })
  return {
    bundleSha256: createHash('sha256').update(readFileSync(bundle)).digest('hex'),
    integrity: lock.packages['node_modules/tailwindcss']?.integrity ?? null,
    loadDesign,
    compileCss,
  }
}

function formatThemeBlock(entries, modifiers = '') {
  const decls = entries.map(([k, v]) => `  ${k}: ${v};`).join('\n')
  return `@theme${modifiers ? ' ' + modifiers : ''} {\n${decls}\n}`
}

async function buildThemes(tailwind) {
  const specs = {
    default: '@import "tailwindcss" source(none);',
    minimal: `@import "tailwindcss" source(none);\n@theme {\n  --*: initial;\n${MINIMAL_THEME.map(([k, v]) => `  ${k}: ${v};`).join('\n')}\n}`,
    overrides: `@import "tailwindcss" source(none);\n${formatThemeBlock(OVERRIDE_THEME)}`,
    'inline-theme': `@import "tailwindcss" source(none);\n${formatThemeBlock(INLINE_THEME, 'inline')}`,
    'var-theme': `@import "tailwindcss" source(none);\n${formatThemeBlock(VAR_THEME)}`,
  }
  const out = {}
  for (const [name, css] of Object.entries(specs)) {
    out[name] = {
      ds: await tailwind.loadDesign(css),
      css,
    }
  }
  return out
}

// ── AST 规范化序列化（与 Rust 测试侧逐字节一致） ──

function escapeCell(str) {
  let out = str.replaceAll('\\', '\\\\').replaceAll('\t', '\\t').replaceAll('\n', '\\n')
  if (out.endsWith(' ')) {
    out = out.slice(0, -1) + '\\s'
  }
  return out
}

function formatAtProperty(child) {
  const byProp = new Map()
  for (const d of child.nodes) {
    if (d.kind !== 'declaration' || d.value === undefined || d.value === null) continue
    const imp = d.important ? ' !important' : ''
    byProp.set(d.property, `${d.property}:${d.value}${imp}`)
  }
  const ordered = []
  for (const key of ['syntax', 'inherits', 'initial-value']) {
    if (byProp.has(key)) {
      ordered.push(byProp.get(key))
      byProp.delete(key)
    }
  }
  for (const rest of byProp.values()) ordered.push(rest)
  return `${child.params}{${ordered.join(';')}}`
}

function formatNodes(nodes) {
  const parts = []
  for (const node of nodes) {
    if (node.kind === 'declaration') {
      if (node.value === undefined || node.value === null) continue
      const imp = node.important ? ' !important' : ''
      parts.push(`${node.property}:${node.value}${imp}`)
    } else if (node.kind === 'rule') {
      parts.push(`rule(${node.selector}){${formatNodes(node.nodes)}}`)
    } else if (node.kind === 'at-rule') {
      const head = node.params ? `${node.name} ${node.params}` : node.name
      parts.push(`at(${head}){${formatNodes(node.nodes)}}`)
    } else if (node.kind === 'at-root') {
      const props = []
      for (const child of node.nodes) {
        if (child.kind !== 'at-rule' || child.name !== '@property') {
          throw new Error(`意外的非 @property at-root 节点: ${JSON.stringify(child)}`)
        }
        props.push(formatAtProperty(child))
      }
      parts.push(`at-root(${props.join(',')})`)
    } else {
      throw new Error(`意外的 AST 节点类型: ${node.kind}`)
    }
  }
  return parts.join(';')
}

function formatRuleEmission(rule, includeRaw = false, raw = '') {
  const sort = `order=${rule.propertySort.order.join(',')};count=${rule.propertySort.count}`
  const body = formatNodes(rule.node.nodes)
  return includeRaw ? `${raw}@${sort}|${body}` : `${sort}|${body}`
}

function compileSingleFormatted(ds, cls) {
  const cands = ds.parseCandidate(cls)
  if (cands.length === 0) return 'NONE'
  const rules = []
  for (const cand of cands) {
    for (const r of ds.compileAstNodes(cand, 0)) {
      if (r.node.nodes.length > 0) rules.push(r)
    }
  }
  if (rules.length === 0) return 'NONE'
  return rules.map((r) => formatRuleEmission(r, false)).join(' || ')
}

function naturalCompare(a, z) {
  const aLen = a.length
  const zLen = z.length
  const minLen = aLen < zLen ? aLen : zLen
  for (let i = 0; i < minLen; i += 1) {
    const aCode = a.charCodeAt(i)
    const zCode = z.charCodeAt(i)
    if (aCode >= 48 && aCode <= 57 && zCode >= 48 && zCode <= 57) {
      let aEnd = i + 1
      let zEnd = i + 1
      while (aEnd < aLen && a.charCodeAt(aEnd) >= 48 && a.charCodeAt(aEnd) <= 57) aEnd += 1
      while (zEnd < zLen && z.charCodeAt(zEnd) >= 48 && z.charCodeAt(zEnd) <= 57) zEnd += 1
      const aStr = a.slice(i, aEnd)
      const zStr = z.slice(i, zEnd)
      const diff = Number(aStr) - Number(zStr)
      if (diff) return diff
      if (aStr < zStr) return -1
      if (aStr > zStr) return 1
      i = aEnd - 1
      continue
    }
    if (aCode !== zCode) return aCode - zCode
  }
  return aLen - zLen
}

function compareRuleSort(a, z) {
  if (a.variants !== z.variants) return a.variants < z.variants ? -1 : 1
  let offset = 0
  while (
    offset < a.properties.order.length &&
    offset < z.properties.order.length &&
    a.properties.order[offset] === z.properties.order[offset]
  ) {
    offset += 1
  }
  const aOrd = a.properties.order[offset] ?? Infinity
  const zOrd = z.properties.order[offset] ?? Infinity
  if (aOrd !== zOrd) return aOrd - zOrd
  if (a.properties.count !== z.properties.count) return z.properties.count - a.properties.count
  return naturalCompare(a.candidate, z.candidate)
}

function extractUtilitiesLayerRules(css) {
  const marker = '@layer utilities {'
  const start = css.indexOf(marker)
  if (start === -1) return []
  let idx = start + marker.length
  let depth = 1
  let end = idx
  while (idx < css.length && depth > 0) {
    if (css[idx] === '{') depth += 1
    else if (css[idx] === '}') depth -= 1
    if (depth === 0) {
      end = idx
      break
    }
    idx += 1
  }
  const body = css.slice(start + marker.length, end)
  const selectors = []
  let cur = ''
  let d = 0
  for (let i = 0; i < body.length; i += 1) {
    const ch = body[i]
    if (ch === '{') {
      if (d === 0) {
        const sel = cur.trim()
        if (sel && !sel.startsWith('@')) selectors.push(sel)
      }
      d += 1
      cur = ''
    } else if (ch === '}') {
      d -= 1
      cur = ''
    } else if (d === 0) {
      cur += ch
    }
  }
  return selectors
}

async function compileSequenceFormatted(tailwind, themeEntry, classes, includeAst = true) {
  const { ds, css } = themeEntry
  const unique = [...new Set(classes)]
  const valid = new Map()
  for (const raw of unique) {
    const cands = ds.parseCandidate(raw)
    if (cands.length > 0) valid.set(raw, cands)
  }
  const variantOrder = valid.size > 1 ? ds.getVariantOrder() : null
  const entries = []
  for (const [raw, cands] of valid) {
    for (const cand of cands) {
      for (const rule of ds.compileAstNodes(cand, 0)) {
        if (rule.node.nodes.length === 0) continue
        let mask = 0n
        if (variantOrder) {
          for (const v of cand.variants) {
            mask |= 1n << BigInt(variantOrder.get(v))
          }
        }
        entries.push({
          raw,
          rule,
          sort: { variants: mask, properties: rule.propertySort, candidate: raw },
        })
      }
    }
  }
  entries.sort((a, z) => compareRuleSort(a.sort, z.sort))
  if (entries.length === 0) return 'NONE'

  // 双重核验：对照全新 `tw.compile().build(classes)` 的 `@layer utilities` 选择器交错序列
  if (includeAst) {
    const fresh = await tailwind.compileCss(css)
    const builtCss = fresh.build(classes)
    const builtSelectors = extractUtilitiesLayerRules(builtCss).map((s) => {
      const m = /^:where\((\.[^ ]+) > :not\(:last-child\)\)$/.exec(s)
      return m ? m[1] : s
    })
    const collapsed = []
    for (const e of entries) {
      const sel = e.rule.node.selector
      if (collapsed[collapsed.length - 1] !== sel) collapsed.push(sel)
    }
    if (JSON.stringify(collapsed) !== JSON.stringify(builtSelectors)) {
      throw new Error(
        `compile-seq [${classes.join(' ')}] 与 tw.compile().build() 交错序列不一致:\n  Se: ${JSON.stringify(collapsed)}\n  build: ${JSON.stringify(builtSelectors)}`,
      )
    }
  }

  return entries
    .map(({ raw, rule }) => {
      if (includeAst) return formatRuleEmission(rule, true, raw)
      const sort = `order=${rule.propertySort.order.join(',')};count=${rule.propertySort.count}`
      return `${raw}@${sort}`
    })
    .join(' || ')
}

function classOrderFormatted(ds, classes) {
  return ds
    .getClassOrder(classes)
    .map(([cls, rank]) => `${cls}=${rank === null ? 'null' : String(rank)}`)
    .join(',')
}

// ── 表 1：提取全部 889 纯静态工具 ──

function extractStaticTable(defaultDs, minimalDs) {
  const staticKeys = [...defaultDs.utilities.keys('static')].sort()
  const rows = []
  const themeDependent = []

  for (const name of staticKeys) {
    const c1 = defaultDs.parseCandidate(name).filter((c) => c.kind === 'static')
    const c2 = minimalDs.parseCandidate(name).filter((c) => c.kind === 'static')
    const r1 = c1.flatMap((c) => defaultDs.compileAstNodes(c, 0))
    const r2 = c2.flatMap((c) => minimalDs.compileAstNodes(c, 0))
    if (r1.length !== 1) throw new Error(`静态工具 ${name} 发射数为 ${r1.length}，应为 1`)
    if (JSON.stringify(r1.map((r) => r.node)) !== JSON.stringify(r2.map((r) => r.node))) {
      themeDependent.push(name)
      continue
    }
    const nodes = r1[0].node.nodes
    for (const node of nodes) {
      if (node.kind === 'declaration') {
        if (node.value === undefined || node.value === null) continue
        if (node.important) throw new Error(`静态工具 ${name} 含 !important 声明`)
        rows.push([name, '-', node.property, escapeCell(node.value)])
      } else if (node.kind === 'at-root') {
        for (const child of node.nodes) {
          if (child.kind !== 'at-rule' || child.name !== '@property') {
            throw new Error(`静态工具 ${name} 的 at-root 含非 @property 节点`)
          }
          rows.push([name, 'at-root', child.params, '-'])
        }
      } else if (node.kind === 'rule') {
        for (const child of node.nodes) {
          if (child.kind !== 'declaration') {
            throw new Error(`静态工具 ${name} 嵌套规则深度 > 1`)
          }
          if (child.value === undefined || child.value === null) continue
          rows.push([name, `rule:${node.selector}`, child.property, escapeCell(child.value)])
        }
      } else if (node.kind === 'at-rule') {
        const scope = `at:${node.name}${node.params ? ' ' + node.params : ''}`
        for (const child of node.nodes) {
          if (child.kind !== 'declaration') {
            throw new Error(`静态工具 ${name} 嵌套 at-rule 深度 > 1`)
          }
          if (child.value === undefined || child.value === null) continue
          rows.push([name, scope, child.property, escapeCell(child.value)])
        }
      } else {
        throw new Error(`静态工具 ${name} 出现未知节点类型 ${node.kind}`)
      }
    }
  }

  if (JSON.stringify(themeDependent) !== JSON.stringify(['container'])) {
    throw new Error(`主题相关静态工具预期为 ["container"]，实为 ${JSON.stringify(themeDependent)}`)
  }
  return { rows, pureCount: staticKeys.length - themeDependent.length, totalStatic: staticKeys.length }
}

// ── 表 2：构建 7 维全覆盖离线差分向量 ──

function buildFunctionalSamples(defaultDs) {
  const funcKeys = [...defaultDs.utilities.keys('functional')].sort()
  const posRoots = funcKeys.filter((k) => !k.startsWith('-'))
  const negRootSet = new Set(funcKeys.filter((k) => k.startsWith('-')))
  const samples = new Set()

  // 为全部 245 个正功能根自动生成系统性探针
  for (const root of posRoots) {
    // 1. 裸调用（default 下测试无参数行为）
    samples.add(root)
    // 2. 从 Tailwind 自身 completions 取代表性命名值 / 分数 / modifier
    const comps = defaultDs.utilities.getCompletions(root) ?? []
    let pickedNamed = 0
    let pickedFraction = 0
    let pickedModifier = 0
    for (const group of comps) {
      for (const v of group.values ?? []) {
        if (v === null) continue
        if (String(v).includes('/')) {
          if (pickedFraction < 1) {
            samples.add(`${root}-${v}`)
            if (negRootSet.has(`-${root}`)) samples.add(`-${root}-${v}`)
            pickedFraction += 1
          }
        } else if (pickedNamed < 2) {
          samples.add(`${root}-${v}`)
          if (pickedModifier < 1 && (group.modifiers?.length ?? 0) > 0) {
            samples.add(`${root}-${v}/${group.modifiers[Math.min(10, group.modifiers.length - 1)]}`)
            pickedModifier += 1
          }
          pickedNamed += 1
        }
      }
    }
    // 3. 通用探针（覆盖整数、0、1、百分比、颜色、任意值、负值与非法值）
    if (root === '@container') {
      samples.add('@container/sidebar')
      samples.add('@container-normal')
      samples.add('@container-size')
      samples.add('@container-size/card')
      samples.add('@container-[inline-size]')
      samples.add('@container-invalid')
      continue
    }
    // 常见命名值 / 整数 / 颜色 / 任意值（按需精简去重）
    let hasArb = false
    let hasNum = false
    for (const suffix of ['0', '4', '50%', 'red-500/50', '[10px]', '[#123456]']) {
      if ((suffix === '4' && hasNum) || (suffix === '[#123456]' && hasArb)) continue
      const candidate = `${root}-${suffix}`
      if (defaultDs.parseCandidate(candidate).length > 0) {
        samples.add(candidate)
        if (suffix === '0' || suffix === '4') hasNum = true
        if (suffix.startsWith('[')) hasArb = true
      }
    }
    if (!hasArb) samples.add(`${root}-[10px]`)
    samples.add(`${root}-nonexistent-xyz`)
    if (negRootSet.has(`-${root}`)) {
      // 确保每个负功能根都被测到合法负例
      let foundNeg = false
      for (const suffix of ['4', '1', '0', '45', '1/2', 'sm', '[10px]']) {
        const negCand = `-${root}-${suffix}`
        if (defaultDs.parseCandidate(negCand).length > 0) {
          samples.add(negCand)
          foundNeg = true
          break
        }
      }
      if (!foundNeg) throw new Error(`负功能根 -${root} 未找到有效样例`)
    } else {
      // 验证不支持负值的根不会误接受负值
      samples.add(`-${root}-4`)
    }
  }

  // 补充高危与边界探针（显式 dataType、阴影、渐变、颜色修饰符、字体、边框、mask、3D、legacy）
  const extraDefault = [
    // 颜色修饰符 & ie() 边界
    'bg-red-500/0', 'bg-red-500/50', 'bg-red-500/100', 'bg-red-500/2.5', 'bg-red-500/2.3',
    'bg-red-500/[0.5]', 'bg-red-500/[1]', 'bg-red-500/[100%]', 'bg-red-500/[-50%]', 'bg-red-500/[150%]',
    'bg-red-500/[var(--a)]', 'bg-red-500/(--a)', 'bg-current', 'bg-current/50', 'bg-inherit', 'bg-transparent',
    'bg-[url(a.png)]', 'bg-[length:20px_30px]', 'bg-[position:10px_20px]', 'bg-[color:var(--c)]/50',
    'bg-[image:var(--img)]', 'bg-[50%]', 'bg-[linear-gradient(red,blue)]',
    // 渐变（含 bg-radial / bg-conic / -bg-linear / -bg-conic 与所有修饰符）
    'bg-linear-to-r', 'bg-linear-to-r/srgb', 'bg-linear-to-r/longer', 'bg-linear-to-r/shorter',
    'bg-linear-to-r/increasing', 'bg-linear-to-r/decreasing', 'bg-linear-to-r/[in_lab]',
    'bg-linear-45', '-bg-linear-45', 'bg-linear-[45deg]', '-bg-linear-[45deg]', 'bg-linear-[to_right,red,blue]',
    '-bg-linear-[to_right,red,blue]', 'bg-linear-[angle:var(--a)]', '-bg-linear-[angle:var(--a)]',
    'bg-radial', 'bg-radial/srgb', 'bg-radial/longer', 'bg-radial-[at_25%_25%]', 'bg-radial-[at_25%_25%]/srgb',
    'bg-conic', 'bg-conic/hsl', 'bg-conic-90', '-bg-conic-90', 'bg-conic-90/longer', 'bg-conic-[from_10deg]', '-bg-conic-[from_10deg]',
    'from-red-500', 'from-red-500/50', 'from-10%', 'from-[20px]', 'from-[color:var(--c)]/50',
    'via-blue-500/50', 'via-50%', 'to-green-500', 'to-100%',
    // 阴影家族全形态
    'shadow', 'shadow/50', 'shadow-sm', 'shadow-sm/50', 'shadow-sm/[0.3]', 'shadow-sm/[var(--a)]',
    'shadow-none', 'shadow-none/50', 'shadow-inherit', 'shadow-inherit/50', 'shadow-current/50',
    'shadow-red-500', 'shadow-red-500/50', 'shadow-[0_1px_2px_red]', 'shadow-[0_1px_2px_red]/50',
    'shadow-[0_1px_2px_var(--c)]/50', 'shadow-[0_1px_2px_currentcolor]/50', 'shadow-[#123456]/50',
    'inset-shadow-sm', 'inset-shadow-sm/50', 'inset-shadow-none', 'inset-shadow-inherit', 'inset-shadow-inherit/50',
    'inset-shadow-red-500/50', 'inset-shadow-[0_1px_2px_blue]', 'inset-shadow-[inset_0_1px_2px_blue]',
    'inset-shadow-[0_1px_2px_blue,0_2px_4px_red]/50', 'inset-shadow-[#123456]/50',
    'text-shadow-sm', 'text-shadow-sm/50', 'text-shadow-none', 'text-shadow-inherit', 'text-shadow-inherit/50',
    'text-shadow-red-500/50', 'text-shadow-[0_1px_2px_black]/50', 'text-shadow-[#123456]/50',
    'drop-shadow', 'drop-shadow/50', 'drop-shadow-sm', 'drop-shadow-sm/50', 'drop-shadow-sm/[var(--a)]',
    'drop-shadow-none', 'drop-shadow-inherit', 'drop-shadow-inherit/50', 'drop-shadow-red-500/50',
    'drop-shadow-[0_1px_2px_black]/50', 'drop-shadow-[#123456]/50',
    // ring / inset-ring / ring-offset / outline / border / divide
    'ring', 'ring-0', 'ring-2', 'ring-red-500/50', 'ring-[3px]', 'ring-[#123456]/50', 'ring-[length:var(--w)]',
    'inset-ring', 'inset-ring-0', 'inset-ring-2', 'inset-ring-red-500/50', 'inset-ring-[3px]', 'inset-ring-[#123456]/50',
    'ring-offset-0', 'ring-offset-2', 'ring-offset-2/50', 'ring-offset-red-500/50', 'ring-offset-[3px]', 'ring-offset-[#123456]/50',
    'outline', 'outline-0', 'outline-2', 'outline-red-500/50', 'outline-[3px]', 'outline-[#123456]/50', 'outline-offset-2', '-outline-offset-2',
    'border', 'border-0', 'border-2', 'border-t', 'border-t-2', 'border-x-4', 'border-bs-2', 'border-be-2', 'border-s-2', 'border-e-2',
    'border-red-500/50', 'border-[3px]', 'border-[thin]', 'border-[#123456]/50',
    'divide-x', 'divide-x-0', 'divide-x-2', 'divide-y', 'divide-y-4', 'divide-red-500/50',
    // 排版 & 装饰
    'text-sm', 'text-sm/6', 'text-sm/none', 'text-sm/[1.4]', 'text-sm/bad', 'text-[14px]/6', 'text-[14px]/none',
    'text-[length:var(--fs)]/6', 'text-[color:var(--c)]/50', 'text-red-500/50', 'text-[large]', 'text-[smaller]',
    'font-sans', 'font-bold', 'font-[700]', 'font-[serif]', 'font-["Open_Sans"]', 'font-[family-name:var(--f)]', 'font-[number:var(--w)]',
    'font-features-["smcp"]', 'font-stretch-50%', 'font-stretch-125%', 'font-stretch-200%', 'font-stretch-49%', 'font-stretch-201%', 'font-stretch-50.5%', 'font-stretch-[115%]',
    'decoration-2', 'decoration-2/50', 'decoration-red-500/50', 'decoration-[3px]', 'decoration-[#123456]/50',
    'leading-none', 'leading-6', 'leading-[1.5]', 'tracking-tight', '-tracking-tight', 'tracking-[0.1em]', '-tracking-[0.1em]',
    'underline-offset-auto', 'underline-offset-2', '-underline-offset-2', 'tab-4', 'tab-[8]',
    'placeholder-red-500/50', 'placeholder-[#123456]/50', 'line-clamp-3', 'line-clamp-none',
    // 变换 & 滤镜 & 过渡 & 动效
    'transform', 'transform-[translateX(1px)_rotate(2deg)]', 'transform-[scale(2)]', 'transform/50',
    'translate-4', '-translate-4', 'translate-1/2', '-translate-1/2', 'translate-x-4', '-translate-x-4', 'translate-y-1/2', 'translate-z-4', '-translate-z-4',
    'scale-50', '-scale-50', 'scale-[1.2]', '-scale-[1.2]', 'scale-x-75', '-scale-x-75', 'scale-y-50', 'scale-z-50', '-scale-z-50',
    'rotate-45', '-rotate-45', 'rotate-[45deg]', '-rotate-[45deg]', 'rotate-[1_0_0]', 'rotate-[vector:var(--v)]', 'rotate-[var(--r)]', '-rotate-[var(--r)]',
    'rotate-x-45', '-rotate-x-45', 'rotate-y-45', 'rotate-z-45',
    'skew-6', '-skew-6', 'skew-x-6', '-skew-x-6', 'skew-y-6', '-skew-y-6',
    'filter', 'filter-none', 'filter-[blur(2px)]', 'backdrop-filter', 'backdrop-filter-none', 'backdrop-filter-[blur(2px)]',
    'blur', 'blur-none', 'blur-sm', 'blur-[3px]', 'backdrop-blur', 'backdrop-blur-none', 'backdrop-blur-sm',
    'grayscale', 'grayscale-0', 'grayscale-50', 'backdrop-grayscale', 'backdrop-grayscale-50',
    'invert', 'invert-25', 'backdrop-invert', 'sepia', 'sepia-50', 'backdrop-sepia',
    'hue-rotate-30', '-hue-rotate-30', 'backdrop-hue-rotate-30', '-backdrop-hue-rotate-30',
    'brightness-50', 'backdrop-brightness-50', 'contrast-125', 'backdrop-contrast-125', 'saturate-150', 'backdrop-saturate-150',
    'opacity-50', 'opacity-2.5', 'backdrop-opacity-50', 'backdrop-opacity-2.5',
    'transition', 'transition-none', 'transition-all', 'transition-colors', 'transition-opacity', 'transition-shadow', 'transition-transform', 'transition-[width]',
    'duration-150', 'duration-[200ms]', 'duration-initial', 'delay-100', 'delay-[50ms]', 'ease-in', 'ease-linear', 'ease-initial', 'ease-[cubic-bezier(0,0,1,1)]',
    'animate-spin', 'animate-none', 'animate-[wiggle_1s_ease-in-out_infinite]',
    // 布局 & 间距 & 逻辑尺寸 & legacy
    'space-x-0', '-space-x-0', 'space-x-4', '-space-x-4', 'space-x-[0]', 'space-x-[0px]', 'space-x-[10px]',
    'space-y-0', 'space-y-4', '-space-y-4', 'space-y-[0rem]', 'space-y-[1rem]',
    'aspect-auto', 'aspect-square', 'aspect-video', 'aspect-16/9', 'aspect-1.5/2', 'aspect-1.3/2', 'aspect-[4/3]',
    'grid-cols-0', 'grid-cols-3', 'grid-cols-none', 'grid-cols-subgrid', 'grid-rows-0', 'grid-rows-2', 'grid-rows-subgrid',
    'auto-cols-auto', 'auto-cols-min', 'auto-cols-max', 'auto-cols-fr', 'auto-cols-4', 'auto-rows-4',
    'col-auto', 'col-2', '-col-2', 'col-span-2', 'col-span-full', 'col-start-2', '-col-start-2', 'col-end-3', '-col-end-3',
    'row-auto', 'row-2', '-row-2', 'row-span-2', 'row-span-full', 'row-start-2', '-row-start-2', 'row-end-3', '-row-end-3',
    'flex', 'flex-1', 'flex-1/2', 'flex-[2_2_0%]', 'grow', 'grow-0', 'grow-2', 'shrink', 'shrink-0', 'shrink-2',
    'flex-grow', 'flex-grow-0', 'flex-grow-2', 'flex-grow-[3]', 'flex-shrink', 'flex-shrink-0', 'flex-shrink-2', 'flex-shrink-[3]',
    'max-w-screen', 'max-w-screen-sm', 'max-w-screen-md', 'max-w-screen-2xl', 'max-w-screen-[50rem]',
    'start-0', 'start-1', 'start-4', '-start-4', 'start-1/2', '-start-1/2', 'start-[10px]', '-start-[10px]',
    'end-0', 'end-4', '-end-4', 'end-1/2', '-end-1/2',
    'inline-4', 'inline-1/2', 'min-inline-4', 'max-inline-4', 'block-4', 'block-1/2', 'min-block-4', 'max-block-4',
    'border-spacing-4', 'border-spacing-x-4', 'border-spacing-y-4', 'border-spacing-[10px]',
    'scrollbar-thumb-red-500/50', 'scrollbar-track-blue-500/50',
    'stroke-2', 'stroke-red-500/50', 'stroke-[3px]', 'stroke-[2]', 'stroke-[#123456]/50', 'fill-red-500/50',
    'zoom-50', 'zoom-[1.5]', 'align-[middle]', 'will-change-[top,left]', 'contain-[layout]', 'content-["hi"]',
    'perspective-normal', 'perspective-none', 'perspective-[500px]', 'perspective-origin-center', 'perspective-origin-top-right',
    'origin-top-right', 'origin-[10%_20%]', 'object-top-left', 'object-[50%_50%]', 'list-disc', 'list-image-none',
    'columns-3', 'columns-sm', 'columns-auto', 'order-first', 'order-last', 'order-2', '-order-2', 'z-10', '-z-10', 'z-auto',
    // Mask 家族全形态
    'mask-[url(a.png)]', 'mask-[length:20px]', 'mask-[position:10px_20px]', 'mask-size-[50%]', 'mask-position-[center]',
    'mask-x-from-10%', 'mask-x-from-4', 'mask-x-from-red-500/50', 'mask-x-to-90%', 'mask-y-from-20%', 'mask-y-to-80%',
    'mask-t-from-10%', 'mask-t-to-90%', 'mask-r-from-10%', 'mask-r-to-90%', 'mask-b-from-10%', 'mask-b-to-90%', 'mask-l-from-10%', 'mask-l-to-90%',
    'mask-linear-0', 'mask-linear-1', 'mask-linear-45', '-mask-linear-0', '-mask-linear-1', '-mask-linear-45', 'mask-linear-[30deg]',
    'mask-linear-from-10%', 'mask-linear-from-4', 'mask-linear-from-red-500/50', 'mask-linear-to-90%',
    'mask-radial-[50%_50%]', 'mask-radial-at-[25%_25%]', 'mask-radial-from-10%', 'mask-radial-to-90%',
    'mask-conic-0', 'mask-conic-1', 'mask-conic-45', '-mask-conic-1', '-mask-conic-45', 'mask-conic-from-10%', 'mask-conic-to-90%',
    'mask-x-from-[color:var(--c)]/50', 'mask-x-from-[50%]', 'mask-x-from-[50.5%]', 'mask-x-from-[10px]',
    // `!important` 跳过 AtRoot + ECMA-262 JS Number() / Number::toString 透明度与进制字面量
    'translate-x-4!', '!translate-x-4', 'shadow-sm!', 'bg-linear-to-r!', 'border!', 'duration-300!',
    'bg-red-500/[0.29]', 'bg-red-500/[0.07]', 'bg-red-500/[0.58]', 'bg-red-500/[0.9999999999]',
    'bg-red-500/[0x10]', 'bg-red-500/[0b10]', 'bg-red-500/[0o10]', 'bg-red-500/[0x01]',
    'bg-red-500/[Infinity]', 'bg-red-500/[-Infinity]', 'bg-red-500/[1e-9]', 'bg-red-500/[1e19]', 'bg-red-500/[1e21]',
    'bg-[--alpha(var(--c)/0.29)]', 'bg-[--alpha(var(--c)/0x10)]', 'bg-[--alpha(var(--c)/Infinity)]',
    'shadow-sm/[0.29]', 'shadow-sm/[0x10]', 'shadow-sm/[Infinity]', 'font-stretch-0x64%',
    // Tailwind `ae()` 数学运算符空白规范化 1:1 边界向量
    'content-["calc(1+2)"]', 'content-[Xcalc(1+2)]', 'w-[calc(a+1)]', 'w-[calc(1,)]', 'w-[calc(10px\u00A0+1px)]',
    // 平衡 `[...]` / `(...)` / `/[...]` 内部字面空白与任意属性首字符边界向量
    '[color: red]', '[color:red ]', '[ color:red]', '[color :red]', '[--foo: 1px]', '[color:red]/[ 50% ]',
    'w-[10px ]', 'w-[ 10px]', 'w-[var(--x, 1px)]', 'w-[calc(10px + 2px)]', 'p-[10px 20px]',
    'bg-[rgb(1 2 3 / 0.5)]', "content-['a b']", 'w-[length: 10px]', 'w-[ length:10px]',
    'p-(--x, 1rem)', 'p-(--x )', 'p-(length:--x, 1rem)', 'p-( --x)',
    'bg-red-500/[0.5 ]', 'bg-red-500/[ 0.5]', 'bg-red-500/(--op, 0.5)', 'bg-red-500/(--op )',
    // 任意属性 `[prop:val]` 拆分后括号平衡与合法任意属性边界向量
    '[a(b:c):d]', '[a[b:c]:d]', '[--a(b:c):d]', '[--a[b:c]:d]',
    '[--a(b):c]', '[--a[b]:c]', '[a():b]',
    '[color:a(b)]', '[color:a)b]', '[color:a]b]', '[color:"a:b"]', '[color:url(a:b)]', '[color:a({b})]',
    // `yi()` 单遍 `V.Replace(Y(l))` 嵌套展开与禁止跨兄弟合并向量
    'w-[--theme(--missing,_--spacing)(4)]', 'w-[--alpha(--theme(--color-red-500)/50%)]',
    'w-[--spacing(--theme(--missing,_0))]',
  ]
  for (const s of extraDefault) samples.add(s)
  return [...samples].sort()
}

function buildThemeVectors() {
  const vectors = []
  const add = (theme, cls) => vectors.push({ theme, cls })

  // 1. 全部 6 个 --default-* 消费者 × 4 主题
  const defaultConsumers = [
    'border', 'border-t', 'divide-x', 'divide-y', 'outline',
    'ring', 'ring-2', 'ring-[4px]', 'inset-ring',
    'transition', 'transition-none', 'transition-all', 'transition-colors',
    'transition-opacity', 'transition-shadow', 'transition-transform',
    'p-0', 'p-1', 'p-4', 'start-0', 'start-1', 'start-4', 'bg-brand', 'bg-brand/50',
    'container',
  ]
  for (const theme of ['default', 'minimal', 'overrides', 'inline-theme']) {
    for (const cls of defaultConsumers) add(theme, cls)
  }

  // 2. 全部裸主题根功能工具 + 阴影/字体/排版/尺寸主题覆写（在 overrides 主题下）
  const overrideCases = [
    // 裸主题功能根（全部 50+）
    'opacity', 'z', '-z', 'order', '-order', 'aspect', 'origin', 'perspective-origin', 'perspective',
    'cursor', 'animate', 'tracking', '-tracking', 'outline-offset', '-outline-offset',
    'underline-offset', '-underline-offset', 'ease', 'delay', 'content', 'line-clamp',
    'grid-cols', 'grid-rows', 'auto-cols', 'auto-rows',
    'col', '-col', 'col-start', '-col-start', 'col-end', '-col-end',
    'row', '-row', 'row-start', '-row-start', 'row-end', '-row-end',
    'columns', 'list', 'list-image', 'object', 'rounded', 'rounded-t',
    'scale-x', '-scale-x', 'scale-y', 'scale-z', 'skew', '-skew', 'skew-x', 'skew-y',
    'rotate-x', '-rotate-x', 'rotate-y', 'rotate-z',
    'blur', 'backdrop-blur', 'brightness', 'backdrop-brightness',
    'contrast', 'backdrop-contrast', 'hue-rotate', '-hue-rotate', 'backdrop-hue-rotate',
    'saturate', 'backdrop-saturate', 'backdrop-opacity',
    'shadow', 'shadow/50', 'inset-shadow', 'inset-shadow/50', 'inset-shadow-custom', 'inset-shadow-custom/50',
    'text-shadow', 'text-shadow/50', 'text-shadow-custom', 'text-shadow-custom/50',
    'drop-shadow', 'drop-shadow/50',
    // 命名覆写与碰撞
    'w-auto', 'w-custom', 'min-w-custom', 'max-w-custom', 'h-custom', 'min-h-custom', 'max-h-custom',
    'size-auto', 'size-custom', 'p-px', 'p-custom', 'm-custom', '-m-custom', 'inset-custom',
    'gap-custom', 'space-x-custom', 'basis-custom', 'translate-custom', 'translate-x-4',
    'border-spacing-custom', 'scroll-m-custom', 'scroll-p-custom', 'indent-custom',
    'max-w-screen-tablet', 'bg-hero', 'bg-brand/half', 'from-mid', 'stroke-thick', 'decoration-thick',
    'ring-thick', 'ring-offset-thick', 'outline-thick', 'divide-x-thick', 'transition-custom', 'duration-fast',
    'leading-custom', 'font-display', 'text-hero', 'text-hero/custom', 'text-hero/6',
    'text-sm', 'border-2', 'ring-2', 'ring-offset-2', 'decoration-2', 'stroke-2', 'divide-solid',
    'shadow-unmatched', 'shadow-unmatched-bare', 'shadow-unmatched-word',
    '[--y:--theme(--shadow-unmatched_inline)]', '[--y:--theme(--shadow-unmatched-word_inline)]',
  ]
  for (const cls of overrideCases) add('overrides', cls)

  // 去重
  const seen = new Set()
  return vectors.filter(({ theme, cls }) => {
    const key = `${theme}\t${cls}`
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

const ORDER_VECTORS = [
  // 全部 --tw-sort 排序对
  ['default', 'size-4 w-4 h-4'],
  ['default', 'size-auto w-auto h-auto'],
  ['default', 'container w-full'],
  ['default', 'space-x-4 gap-y-4'],
  ['default', 'space-y-4 gap-x-4'],
  ['default', 'space-x-px space-x-reverse space-y-px space-y-reverse'],
  ['default', 'divide-solid divide-red-500'],
  ['default', 'divide-dashed divide-red-500'],
  ['default', 'divide-dotted divide-red-500'],
  ['default', 'divide-double divide-red-500'],
  ['default', 'divide-none divide-red-500'],
  ['default', 'divide-x-2 divide-x-reverse divide-y-2 divide-y-reverse'],
  ['default', 'from-red-500 via-blue-500 to-green-500'],
  ['default', 'placeholder-red-500 text-red-500'],
  // 全部 4 个静态/功能重叠键
  ['default', 'block block-4'],
  ['default', 'inline inline-4'],
  ['default', 'flex flex-1'],
  ['default', 'max-w-screen max-w-screen-md'],
  // 主题碰撞与多发射排序
  ['overrides', 'translate-x-4 translate-x-2'],
  ['overrides', 'divide-solid divide-red-500'],
  ['overrides', 'p-px p-2'],
  ['overrides', 'size-auto size-4'],
  ['overrides', 'w-auto w-4'],
  ['overrides', 'text-sm text-base'],
  ['overrides', 'border-2 border-red-500'],
  ['overrides', 'ring-2 ring-red-500'],
  ['overrides', 'ring-offset-2 ring-offset-red-500'],
  ['overrides', 'decoration-2 decoration-red-500'],
  ['overrides', 'stroke-2 stroke-red-500'],
  ['overrides', 'hover:translate-x-4 hover:translate-x-2 translate-x-4 translate-x-2'],
  // 变体右→左解析与短路、括号变量简写、data/aria 属性选择器校验与 before/after 排序
  ['default', '[.a]:[&:is(.a)]:p-4 [.a]:p-4 [&:is(.a)]:p-4'],
  ['default', '[@media(width>=calc(100%-1rem))]:[@media(width>=calc(100%_-_1rem))]:p-4 [@media(width>=calc(100%-1rem))]:p-4 [@media(width>=calc(100%_-_1rem))]:p-4'],
  ['default', '[@media(width>=calc(100%-1rem))]:not-a-var:p-4 [@media(width>=calc(100%_-_1rem))]:p-4 [@media(width>=calc(100%-1rem))]:p-4'],
  ['default', 'supports-(--foo):p-4 not-supports-(--foo):p-4 nth-(--foo):p-4 data-(--foo):p-4 aria-(--foo):p-4 data-[var(--foo)]:p-4'],
  ['default', 'before:p-4 before:p-4! before:content-["x"] before:content-["x"]!'],
  // 变体解析/编译两阶段边界、compoundsWith 位掩码与单段括号校验对 getClassOrder 缓存序的影响
  ['default', '[.a]:data-a.b:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:nth-odd:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:data-open/foo:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:min-md/foo:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:data:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:@:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:group-not-md:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:foo) [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:p-[10px]] [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:group-md:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:group-before:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:not-before:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:group-[@media(a)]:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:not-[&::before]:p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', '[.a]:hover):p-4 [&:is(.a)]:p-4 [.a]:p-4'],
  // 空工具主体、复合外层非法/空 modifier 延迟校验、`not` 逗号 at-rule 与裸 `not-[@media/supports/container]`
  ['default', '[.a]: [&:is(.a)]:p-4 [.a]:p-4'],
  ['default', 'group-[.x]/bad$mod:p-4 [&:is(.x)]:p-4 [.x]:p-4'],
  ['default', 'group-[.x]/bad):p-4 [&:is(.x)]:p-4 [.x]:p-4'],
  ['default', 'not-[.x]/:p-4 [&:is(.x)]:p-4 [.x]:p-4'],
  ['default', 'not-group-[.x]/bad$mod:p-4 [&:is(.x)]:p-4 [.x]:p-4'],
  ['default', 'not-supports-[(a:1),_(b:2)]:p-4 not-supports-[_not_(a:1),_(b:2)]:p-4 not-@md/[a,b]:p-4'],
  ['default', 'not-[@media]:p-4 not-[@supports]:p-4 not-[@container]:p-4 not-[@mediax]:p-4'],
  // `Qi()` 自动补引号的 `data-*` / `aria-*` 变体（含复合包装与命名/任意排序）
  ['default', 'data-[step=1]:p-4 data-[state=hello_world]:p-4 data-[foo=123_i]:p-4 data-[foo=bar=baz]:p-4 data-[foo=]:p-4'],
  ['default', 'aria-[valuenow=50]:p-4 aria-[label=Close_dialog]:p-4 group-data-[step=1]:p-4 not-data-[step=1]:p-4'],
  ['default', 'aria-checked:p-4 aria-[checked]:p-4 aria-[checked=true]:p-4'],
  // `not-supports-*` 取反后解析、`Y()` 注释内 `selector(` 与命名 `var(`/空值/小数点回退断点排序
  ['default', 'not-supports-[not_(display:flex)_and_(color:red)]:p-4 not-supports-[not(display:flex)_and_(color:red)]:p-4 supports-[((display:flex)_/*_selector(*/and(color:red)/*)*/)]:p-4'],
  ['var-theme', 'foo:p-4 min-foo:p-4 max-foo:p-4 @foo:p-4 @min-foo:p-4 @max-foo:p-4 empty:p-4 min-empty:p-4 @empty:p-4 min-1.5:p-4 @2.5xl:p-4 1.5:p-4 1_5:p-4 sm:p-4'],
  // 字节 0 非 `@` 任意变体、`Qe()` 裁剪后 `Me()`、`not` 先于 `Me()` 与 `@*` 容器修饰符主题展开
  ['default', '[_@media_(width>=1px)_/*&*/]:p-4 [/*x*/@media_(width>=1px)_/*&*/]:p-4 not-[_@media_(width>=1px)_/*&*/]:p-4 [/*x*/@supports_(display:table)_/*&*/]:p-4 group-[/*x*/@media_(width>=1px)_/*&*/]:p-4 group-[_@media_(width>=1px)_/*&*/]:p-4 peer-[/*x*/@media_(width>=1px)_/*&*/]:p-4 has-[/*x*/@media_(width>=1px)_/*&*/]:p-4 in-[/*x*/@media_(width>=1px)_/*&*/]:p-4'],
  ['default', '[@media_\u00A0--theme(--missing)]:p-4 not-[@media_\u00A0--theme(--missing)]:p-4 @md/[--theme(--missing)]:p-4 @[30rem]/[--theme(--missing)]:p-4 @md/[--theme(--missing,_card)]:p-4 not-@md/[--theme(--missing,_card)]:p-4 not-@md/[/*x*/card]:p-4 not-@md/[not]:p-4 not-supports-[--theme(--missing,_not_(display:flex))]:p-4'],
]

const COMPILE_SEQ_VECTORS = [
  // 纯无变体（校验完整发射序列 + AST）
  ['overrides', 'translate-x-4 translate-x-2', true],
  ['overrides', 'divide-solid divide-red-500', true],
  ['overrides', 'p-px p-2', true],
  ['overrides', 'size-auto size-4', true],
  ['overrides', 'w-auto w-4', true],
  ['overrides', 'text-sm text-base', true],
  ['overrides', 'border-2 border-red-500', true],
  ['overrides', 'ring-2 ring-red-500', true],
  ['overrides', 'ring-offset-2 ring-offset-red-500', true],
  ['overrides', 'decoration-2 decoration-red-500', true],
  ['overrides', 'stroke-2 stroke-red-500', true],
  ['default', 'block block-4', true],
  ['default', 'inline inline-4', true],
  ['default', 'flex flex-1', true],
  ['default', 'max-w-screen max-w-screen-md', true],
  // 带变体交错（校验交错发射顺序与每条发射的 propertySort）
  ['overrides', 'hover:translate-x-4 hover:translate-x-2 translate-x-4 translate-x-2', false],
]

function firstDifference(expected, actual) {
  const left = expected.split('\n')
  const right = actual.split('\n')
  for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
    if (left[index] !== right[index]) {
      return `第 ${index + 1} 行\n  期望：${left[index]}\n  实际：${right[index]}`
    }
  }
  return '内容相同'
}

function writeOrCheck(file, content, check, label) {
  if (check) {
    if (!existsSync(file)) throw new Error(`${file} 不存在`)
    const actual = readFileSync(file, 'utf8')
    if (actual !== content) {
      console.error(`${label} 与安装的运行时不一致：${firstDifference(content, actual)}`)
      return false
    }
    console.log(`${label} 可重现`)
    return true
  }
  writeFileSync(file, content, 'utf8')
  console.log(`已写入 ${label} 到 ${file}`)
  return true
}

async function main() {
  const args = parseArgs(process.argv.slice(2))
  const tools = path.resolve(args.tools)
  const out = path.resolve(args.out)
  const tailwind = await loadTailwind(tools)
  const themes = await buildThemes(tailwind)

  // 1. 生成 static-utilities.tsv
  const { rows: staticRows, pureCount, totalStatic } = extractStaticTable(
    themes.default.ds,
    themes.minimal.ds,
  )
  const staticHeader = [
    '# table: static-utilities',
    '# source: npm:tailwindcss@4.3.5/dist/lib.mjs',
    `# commit: ${TAILWIND_COMMIT}`,
    `# version: ${TAILWIND_VERSION}`,
    `# sha256: ${tailwind.bundleSha256}`,
    `# note: 全部 ${pureCount} 个主题无关纯静态工具（总计 ${totalStatic} 静态工具除去依赖断点的 container）。`,
    `# note: npm integrity ${tailwind.integrity}`,
    '# columns: name\tscope\tproperty\tvalue',
  ]
  const staticContent = staticHeader.concat(staticRows.map((r) => r.join('\t'))).join('\n') + '\n'

  // 2. 生成 utility-parity-vectors.tsv
  const vectorRows = []

  // 维度 1：全量 890 静态工具
  const allStaticKeys = [...themes.default.ds.utilities.keys('static')].sort()
  for (const name of allStaticKeys) {
    vectorRows.push(['static', 'default', name, escapeCell(compileSingleFormatted(themes.default.ds, name))])
  }

  // 维度 2：全量 245 正功能根 + 70 负功能根采样矩阵
  const funcSamples = buildFunctionalSamples(themes.default.ds)
  for (const cls of funcSamples) {
    vectorRows.push(['functional', 'default', cls, escapeCell(compileSingleFormatted(themes.default.ds, cls))])
  }

  // 维度 3：--default-* 与裸主题根覆写矩阵
  const themeVectors = buildThemeVectors()
  for (const { theme, cls } of themeVectors) {
    vectorRows.push(['theme', theme, cls, escapeCell(compileSingleFormatted(themes[theme].ds, cls))])
  }

  // 维度 4：getClassOrder 排序矩阵（每条在独立 DesignSystem 上求值，精确对齐变体名次缓存隔离）
  for (const [theme, input] of ORDER_VECTORS) {
    const classes = input.split(' ')
    const freshDs = await tailwind.loadDesign(themes[theme].css)
    vectorRows.push(['order', theme, input, escapeCell(classOrderFormatted(freshDs, classes))])
  }

  // 维度 5：多发射跨候选交错序列
  for (const [theme, input, includeAst] of COMPILE_SEQ_VECTORS) {
    const classes = input.split(' ')
    const scope = includeAst ? 'compile-seq' : 'compile-seq-sort'
    const expected = await compileSequenceFormatted(tailwind, themes[theme], classes, includeAst)
    vectorRows.push([scope, theme, input, escapeCell(expected)])
  }

  const vectorHeader = [
    '# table: utility-parity-vectors',
    '# source: npm:tailwindcss@4.3.5/dist/lib.mjs',
    `# commit: ${TAILWIND_COMMIT}`,
    `# version: ${TAILWIND_VERSION}`,
    `# sha256: ${tailwind.bundleSha256}`,
    `# note: 覆盖全部 ${totalStatic} 静态工具、245 正功能根 + 70 负功能根、6 个 --default-* 主题覆写、16 处 --tw-sort 与多发射跨候选交错序列。`,
    `# note: npm integrity ${tailwind.integrity}`,
    '# columns: scope\ttheme\tinput\texpected',
  ]
  const vectorContent = vectorHeader.concat(vectorRows.map((r) => r.join('\t'))).join('\n') + '\n'

  const ok1 = writeOrCheck(
    path.join(out, 'static-utilities.tsv'),
    staticContent,
    args.check,
    `static-utilities.tsv（${pureCount} 工具，${staticRows.length} 行）`,
  )
  const ok2 = writeOrCheck(
    path.join(out, 'utility-parity-vectors.tsv'),
    vectorContent,
    args.check,
    `utility-parity-vectors.tsv（${vectorRows.length} 条向量）`,
  )
  if (!ok1 || !ok2) process.exitCode = 1
}

main().catch((error) => {
  console.error(error.stack ?? error.message)
  process.exitCode = 2
})
