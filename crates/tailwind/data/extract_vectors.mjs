// 判定表的参考向量生成器。
//
// 每条向量是安装的 tailwindcss 运行时对一对输入的一次求值，结果写在
// `reference-vectors.tsv` 里；每条向量指向判定表（variant-compare.tsv、
// rule-sort.tsv、natural-compare.tsv、breakpoint-compare.tsv）的一行，
// 生成器核对每一行至少有一条向量、每条向量都指向存在的行。
//
// 用法（在 --tools 目录里执行）：
//   node extract_vectors.mjs --tools <含 node_modules 的目录> --out <data 目录> [--check]
//
// 向量各自在全新的设计系统上求值，互不影响。为了到达核心类名到不了的分支，
// 每个设计系统额外注册几个自定义变体（zz-alpha / zz-beta，与 hover 同序）与
// 自定义工具（probe-*）；求值全部由安装的运行时完成，生成器只准备输入。
//
// 输入描述：
//   变体      null、@same（与 a 同一个对象）、fnull(root)、fnamed(root,value)，
//             其余按 parseVariant 的变体原文解析
//   类名      Tailwind 候选或已注册的 probe-* 工具
//   候选串    variant-rank 用，逗号分隔

import { createHash } from 'node:crypto'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { pathToFileURL } from 'node:url'

const TAILWIND_VERSION = '4.3.5'
const TAILWIND_COMMIT = '30cfc528020405fb69c28d3904758c3cb0e4fd96'
const DECISION_TABLES = [
  'variant-compare.tsv',
  'rule-sort.tsv',
  'natural-compare.tsv',
  'breakpoint-compare.tsv',
  'variant-rank.tsv',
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

function loadTailwind(tools) {
  const require = createRequire(path.join(tools, 'package.json'))
  const resolveCss = (id, base) => {
    const file = require.resolve(id + '/index.css', { paths: [base] })
    return { path: file, base: path.dirname(file), content: readFileSync(file, 'utf8') }
  }
  const version = require('tailwindcss/package.json').version
  if (version !== TAILWIND_VERSION) throw new Error(`tailwindcss 版本是 ${version}，应为 ${TAILWIND_VERSION}`)
  const lock = JSON.parse(readFileSync(path.join(tools, 'package-lock.json'), 'utf8'))
  const bundle = path.join(tools, 'node_modules', 'tailwindcss', 'dist', 'lib.mjs')
  return {
    bundleSha256: createHash('sha256').update(readFileSync(bundle)).digest('hex'),
    integrity: lock.packages['node_modules/tailwindcss']?.integrity ?? null,
    loadDesign: async () =>
      (await import(pathToFileURL(require.resolve('tailwindcss')).href)).default.__unstable__loadDesignSystem(
        '@import "tailwindcss" source(none);',
        { base: tools, loadStylesheet: async (id, base) => resolveCss(id, base) },
      ),
  }
}

// ── 自定义变体与工具 ──

const decl = (property, value, important = false) => ({ kind: 'declaration', property, value, important })
const styleRule = (selector, nodes) => ({ kind: 'rule', selector, nodes })
const atRule = (name, params, nodes) => ({ kind: 'at-rule', name, params, nodes })

const PROBE_UTILITIES = {
  'probe-123': () => [decl('color', 'red')],
  'probe-0123': () => [decl('color', 'red')],
  'probe-count': () => [decl('--tw-foo', '1'), decl('--tw-bar', '2')],
  'probe-count1': () => [decl('--tw-foo', '1')],
  'probe-empty': () => [decl('--tw-foo', undefined), decl('color', 'red')],
  'probe-twosort': () => [decl('--tw-sort', 'order'), decl('--tw-sort', 'color'), decl('order', '1')],
  'probe-seen': () => [
    decl('--tw-sort', 'order'),
    decl('order', '1'),
    decl('--tw-sort', 'color'),
    decl('color', 'red'),
  ],
  'probe-badsort': () => [decl('--tw-sort', 'not-a-property'), decl('color', 'red')],
  'probe-nested': () => [
    styleRule('&:hover', [decl('color', 'red')]),
    atRule('@media', '(min-width: 100px)', [
      styleRule('&:focus', [decl('--tw-sort', 'z-index'), decl('z-index', '10')]),
    ]),
  ],
}

function prepare(design) {
  const order = design.variants.get('hover').order
  design.variants.static('zz-alpha', () => {}, { order })
  design.variants.static('zz-beta', () => {}, { order })
  for (const [name, compile] of Object.entries(PROBE_UTILITIES)) design.utilities.static(name, compile)
  return design
}

// ── 输入解析 ──

function variantOf(design, descriptor) {
  if (descriptor === 'null') return null
  const nullValue = /^fnull\(([a-z-]+)\)$/.exec(descriptor)
  if (nullValue) return { kind: 'functional', root: nullValue[1], value: null, modifier: null }
  const named = /^fnamed\(([a-z-]+),([^)]*)\)$/.exec(descriptor)
  if (named) {
    return { kind: 'functional', root: named[1], value: { kind: 'named', value: named[2] }, modifier: null }
  }
  const parsed = design.parseVariant(descriptor)
  if (parsed === null) throw new Error(`变体 ${descriptor} 解析不出`)
  return parsed
}

function variantsOf(design, a, z) {
  const left = variantOf(design, a)
  return [left, z === '@same' ? left : variantOf(design, z)]
}

function candidateOf(design, name) {
  const parsed = design.parseCandidate(name)
  if (parsed.length !== 1) throw new Error(`${name}: 候选数是 ${parsed.length}，应为 1`)
  return parsed[0]
}

function sortOf(design, name) {
  const candidate = candidateOf(design, name)
  const rules = design.compileAstNodes(candidate, 0)
  if (rules.length !== 1) throw new Error(`${name}: 规则数是 ${rules.length}，应为 1`)
  return { candidate, sort: rules[0].propertySort, node: rules[0].node }
}

function rankSet(design, candidate) {
  const order = design.getVariantOrder()
  return candidate.variants
    .map((variant) => order.get(variant))
    .sort((left, right) => left - right)
    .join(',')
}

function classSign(design, a, z) {
  const forward = new Map(design.getClassOrder([a, z]))
  const backward = new Map(design.getClassOrder([z, a]))
  if (forward.get(a) === null || forward.get(z) === null) throw new Error(`${a} / ${z}: 不是 Tailwind 候选`)
  const sign = Math.sign(Number(forward.get(a) - forward.get(z)))
  if (sign === 0 || sign !== Math.sign(Number(backward.get(a) - backward.get(z)))) {
    throw new Error(`${a} / ${z}: 两种输入顺序给出的先后不一致`)
  }
  return String(sign)
}

// ── 各 scope 的求值 ──

const same = (left, right) => JSON.stringify(left) === JSON.stringify(right)

const EVALUATORS = {
  compare(design, vector) {
    const [a, z] = variantsOf(design, vector.a, vector.z)
    return String(Math.sign(design.variants.compare(a, z)))
  },
  'breakpoint-variants'(design, vector) {
    // 直接调用注册表里该组的比较函数。
    const [a, z] = variantsOf(design, vector.a, vector.z)
    const compare = design.variants.compareFns.get(design.variants.get(a.root).order)
    if (compare === undefined) throw new Error(`${vector.a} 不在带比较函数的组里`)
    return String(Math.sign(compare(a, z)))
  },
  'breakpoint-compare'(design, vector) {
    const [a, z] = variantsOf(design, vector.a, vector.z)
    return String(Math.sign(design.variants.compare(a, z)))
  },
  'natural-compare'(design, vector) {
    // 只有类名不同：没有变体，属性顺序与声明条数都相同。
    const left = sortOf(design, vector.a)
    const right = sortOf(design, vector.z)
    if (left.candidate.variants.length !== 0 || right.candidate.variants.length !== 0) {
      throw new Error(`${vector.a} / ${vector.z}: 带变体`)
    }
    if (!same(left.sort.order, right.sort.order) || left.sort.count !== right.sort.count) {
      throw new Error(`${vector.a} / ${vector.z}: 排序键在类名之前就不同`)
    }
    return classSign(design, vector.a, vector.z)
  },
  'rule-sort'(design, vector) {
    const left = sortOf(design, vector.a)
    const right = sortOf(design, vector.z)
    const ranksEqual = rankSet(design, left.candidate) === rankSet(design, right.candidate)
    const ordersEqual = same(left.sort.order, right.sort.order)
    const prefix = left.sort.order.findIndex((value, index) => value !== right.sort.order[index])
    const facts = {
      'variant-mask-differs': () =>
        ordersEqual && left.sort.count === right.sort.count && !ranksEqual,
      'offset-loop': () => ranksEqual && !ordersEqual && prefix === vector.prefix,
      'property-difference': () =>
        ranksEqual &&
        !ordersEqual &&
        (vector.missing
          ? (left.sort.order.length === 0) !== (right.sort.order.length === 0)
          : left.sort.order.length > 0 && right.sort.order.length > 0),
      'declaration-count': () => ranksEqual && ordersEqual && left.sort.count !== right.sort.count,
      'candidate-compare': () => ranksEqual && ordersEqual && left.sort.count === right.sort.count,
    }[vector.key]
    if (facts !== undefined && !facts()) {
      throw new Error(`${vector.key}: ${vector.a} / ${vector.z} 没有隔离出这一键`)
    }
    return classSign(design, vector.a, vector.z)
  },
  'variant-mask'(design, vector) {
    if (vector.z === '-') {
      const [, order] = design.getClassOrder([vector.a])[0]
      return order === null ? 'null' : String(order)
    }
    return classSign(design, vector.a, vector.z)
  },
  'property-sort'(design, vector) {
    const { node, sort } = sortOf(design, vector.a)
    const declarations = []
    const walk = (nodes) => {
      for (const child of nodes) {
        if (child.kind === 'declaration') declarations.push(child)
        else if (child.nodes) walk(child.nodes)
      }
    }
    walk(node.nodes ?? [])
    const shape = {
      declaration: () => declarations[0]?.kind === 'declaration' && node.nodes[0].kind === 'declaration',
      'not-declaration': () => node.nodes[0].kind !== 'declaration',
      'empty-value': () => declarations.some((item) => item.value === undefined),
      'seen-tw-sort': () =>
        declarations.filter((item) => item.property === '--tw-sort').length === 2 &&
        declarations.some((item) => item.property !== '--tw-sort' && item.property !== 'order'),
      'tw-sort-property': () => declarations[0].property === '--tw-sort',
      'not-tw-sort-property': () => declarations.every((item) => item.property !== '--tw-sort'),
      'tw-sort-index': () => declarations[0].property === '--tw-sort',
      'tw-sort-valid': () =>
        declarations[0].property === '--tw-sort' && declarations[1].property === '--tw-sort',
      'tw-sort-invalid': () =>
        declarations[0].property === '--tw-sort' && declarations[1].property !== '--tw-sort',
      'declared-index': () => declarations[0].property !== '--tw-sort',
      'declared-valid': () => declarations.length === 1 && sort.order.length === 1,
      'declared-unknown': () => declarations.length === 1 && sort.order.length === 0,
      'nested-nodes': () => node.nodes.some((child) => child.kind === 'rule' || child.kind === 'at-rule'),
      'other-node-kind': () => node.nodes.some((child) => child.kind === 'at-root'),
    }[vector.key]
    if (shape !== undefined && !shape()) {
      throw new Error(`${vector.key}: ${vector.a} 的 AST 形状不符合这一行`)
    }
    return `order=${sort.order.join(',')};count=${sort.count}`
  },
  'variant-rank'(design, vector) {
    const variants = vector.a.split(',').map((name) => {
      const parsed = design.parseCandidate(name)
      if (parsed.length === 0) return null
      if (parsed.length !== 1 || parsed[0].variants.length !== 1) throw new Error(`${name}: 变体数不是 1`)
      return parsed[0].variants[0]
    })
    const order = design.getVariantOrder()
    if (vector.z === '@again') {
      if (design.getVariantOrder() !== order) throw new Error('再次调用没有命中缓存')
      return 'same'
    }
    return variants.map((variant) => (variant === null ? '-' : String(order.get(variant)))).join(',')
  },
}

// ── 向量 ──

// arm 不在这里写：每个 key 在所属 scope 里唯一，arm 由判定表给出。
const vector = (scope, key, a, z, extra = {}) => ({ scope, key, a, z, ...extra })
const pair = (scope, key, a, z, extra) => [vector(scope, key, a, z, extra)]

const VECTORS = [
  // compare
  ...pair('compare', 'identity', 'hover', '@same'),
  ...pair('compare', 'a-null', 'null', 'hover'),
  ...pair('compare', 'z-null', 'hover', 'null'),
  ...pair('compare', 'both-arbitrary', '[&_i]', '[&_p]'),
  ...pair('compare', 'a-arbitrary', '[&_p]', 'hover'),
  ...pair('compare', 'z-arbitrary', 'hover', '[&_p]'),
  ...pair('compare', 'neither-arbitrary', 'hover', 'focus'),
  ...pair('compare', 'arbitrary-selector-less', '[&_i]', '[&_p]'),
  ...pair('compare', 'arbitrary-selector-greater', '[&_p]', '[&_i]'),
  ...pair('compare', 'root-orders', 'hover', 'focus'),
  ...pair('compare', 'root-order', 'hover', 'focus'),
  ...pair('compare', 'both-compound', 'group-hover', 'group-focus'),
  ...pair('compare', 'not-both-compound', 'md', 'min-md'),
  ...pair('compare', 'compound-inner-compare', 'group-hover', 'group-focus'),
  ...pair('compare', 'compound-inner-order', 'group-hover', 'group-focus'),
  ...pair('compare', 'both-modifiers', 'group-hover/foo', 'group-hover/bar'),
  ...pair('compare', 'a-modifier', 'group-hover/foo', 'group-hover'),
  ...pair('compare', 'z-modifier', 'group-hover', 'group-hover/foo'),
  ...pair('compare', 'no-modifier', 'not-md', 'not-min-md'),
  ...pair('compare', 'modifier-less', 'group-hover/bar', 'group-hover/foo'),
  ...pair('compare', 'modifier-greater', 'group-hover/foo', 'group-hover/bar'),
  ...pair('compare', 'group-compare-fn-lookup', 'md', 'lg'),
  ...pair('compare', 'group-compare-fn', 'md', 'lg'),
  ...pair('compare', 'root-name-differs', 'zz-alpha', 'zz-beta'),
  ...pair('compare', 'root-name-equal', 'fnamed(data,a)', 'fnamed(data,a)'),
  ...pair('compare', 'root-name-less', 'zz-alpha', 'zz-beta'),
  ...pair('compare', 'root-name-greater', 'zz-beta', 'zz-alpha'),
  ...pair('compare', 'functional-values', 'data-a', 'data-b'),
  ...pair('compare', 'a-value-null', 'fnull(data)', 'fnamed(data,a)'),
  ...pair('compare', 'z-value-null', 'fnamed(data,a)', 'fnull(data)'),
  ...pair('compare', 'a-arbitrary-value', 'data-[foo]', 'data-bar'),
  ...pair('compare', 'z-arbitrary-value', 'data-bar', 'data-[foo]'),
  ...pair('compare', 'value-less', 'data-a', 'data-b'),
  ...pair('compare', 'value-greater', 'data-b', 'data-a'),
  // breakpoint-variants
  ...pair('breakpoint-variants', 'identity', 'md', '@same'),
  ...pair('breakpoint-variants', 'a-value-null', 'min-foo', 'md'),
  ...pair('breakpoint-variants', 'a-value-null', 'max-foo', 'max-md'),
  ...pair('breakpoint-variants', 'z-value-null', 'md', 'min-foo'),
  ...pair('breakpoint-variants', 'z-value-null', 'max-md', 'max-foo'),
  ...pair('breakpoint-variants', 'breakpoint-compare', 'md', 'lg'),
  // breakpoint-compare
  ...pair('breakpoint-compare', 'identity', 'md', 'min-md'),
  ...pair('breakpoint-compare', 'a-bucket-unit', 'min-[400px]', 'min-[500px]'),
  ...pair('breakpoint-compare', 'a-bucket-function', 'min-[calc(100%-1rem)]', 'min-[400px]'),
  ...pair('breakpoint-compare', 'z-bucket-unit', 'min-[400px]', 'min-[calc(100%-1rem)]'),
  ...pair('breakpoint-compare', 'z-bucket-function', 'min-[calc(100%-1rem)]', 'min-[calc(100%-2rem)]'),
  ...pair('breakpoint-compare', 'bucket-equal', 'min-[400px]', 'min-[500px]'),
  ...pair('breakpoint-compare', 'bucket-less', 'min-[calc(100%-1rem)]', 'min-[400px]'),
  ...pair('breakpoint-compare', 'bucket-greater', 'min-[30rem]', 'min-[400px]'),
  ...pair('breakpoint-compare', 'value-asc', 'min-[400px]', 'min-[500px]'),
  ...pair('breakpoint-compare', 'value-desc', 'max-[500px]', 'max-[400px]'),
  ...pair('breakpoint-compare', 'nan-order', 'min-[calc(100%-1rem)]', 'min-[calc(100%-2rem)]'),
  ...pair('breakpoint-compare', 'not-nan', 'min-[400px]', 'min-[500px]'),
  ...pair('breakpoint-compare', 'nan-lexical-less', 'min-[calc(100%-1rem)]', 'min-[calc(100%-2rem)]'),
  ...pair('breakpoint-compare', 'nan-lexical-greater', 'min-[calc(100%-2rem)]', 'min-[calc(100%-1rem)]'),
  ...pair('breakpoint-compare', 'order', 'min-[400px]', 'min-[500px]'),
  // natural-compare
  ...pair('natural-compare', 'lengths', 'p-1', 'p-2'),
  ...pair('natural-compare', 'min-length-shorter', 'p-1', 'p-2'),
  ...pair('natural-compare', 'min-length-longer', 'p-2', 'p-1'),
  ...pair('natural-compare', 'index-loop', 'p-1', 'p-2'),
  ...pair('natural-compare', 'char-codes', 'p-1', 'p-2'),
  ...pair('natural-compare', 'both-digit-runs', 'p-1', 'p-2'),
  ...pair('natural-compare', 'not-both-digit-runs', 'bg-red-500', 'bg-blue-500'),
  ...pair('natural-compare', 'digit-run-start', 'p-1', 'p-2'),
  ...pair('natural-compare', 'consume-a', 'p-10', 'p-2'),
  ...pair('natural-compare', 'consume-z-start', 'p-2', 'p-10'),
  ...pair('natural-compare', 'consume-z', 'p-2', 'p-10'),
  ...pair('natural-compare', 'digit-numbers', 'p-1', 'p-2'),
  ...pair('natural-compare', 'digit-diff', 'p-1', 'p-2'),
  ...pair('natural-compare', 'digit-diff', 'p-2', 'p-10'),
  ...pair('natural-compare', 'equal-number-less', 'probe-0123', 'probe-123'),
  ...pair('natural-compare', 'equal-number-greater', 'probe-123', 'probe-0123'),
  ...pair('natural-compare', 'digit-run-continue', 'p-1', 'p-1.5'),
  ...pair('natural-compare', 'same-char', 'p-1', 'p-2'),
  ...pair('natural-compare', 'char-code-diff', 'bg-red-500', 'bg-blue-500'),
  ...pair('natural-compare', 'char-code-diff', 'bg-blue-500', 'bg-red-500'),
  ...pair('natural-compare', 'shorter-first', 'p-1', 'p-1.5'),
  ...pair('natural-compare', 'shorter-first', 'p-1.5', 'p-1'),
  // rule-sort
  ...pair('rule-sort', 'sorting-entries', 'p-1', 'p-2'),
  ...pair('rule-sort', 'variant-mask-differs', 'hover:p-1', 'focus:p-1'),
  ...pair('rule-sort', 'variant-mask-differs', 'hover:focus:p-1', 'focus:p-1'),
  ...pair('rule-sort', 'variant-mask-differs', 'md:p-1', 'dark:p-1'),
  ...pair('rule-sort', 'offset-init', 'p-1', 'p-2'),
  ...pair('rule-sort', 'offset-loop', 'shadow-sm', 'ring', { prefix: 1 }),
  ...pair('rule-sort', 'offset-loop', 'p-1', 'px-1', { prefix: 0 }),
  ...pair('rule-sort', 'property-difference', 'p-1', 'px-1'),
  ...pair('rule-sort', 'property-difference', '[--foo:1]', 'p-1', { missing: true }),
  ...pair('rule-sort', 'property-difference', 'p-1', '[--foo:1]', { missing: true }),
  ...pair('rule-sort', 'declaration-count', 'probe-count', 'probe-count1'),
  ...pair('rule-sort', 'declaration-count', 'probe-count1', 'probe-count'),
  ...pair('rule-sort', 'candidate-compare', 'bg-red-500', 'bg-blue-500'),
  ...pair('rule-sort', 'candidate-compare', '[--foo:1]', '[--bar:2]'),
  // variant-mask
  ...pair('variant-mask', 'variant-order-map', 'hover:p-1', 'focus:p-1'),
  ...pair('variant-mask', 'no-variant-order-map', 'p-1', '-'),
  ...pair('variant-mask', 'matches-loop', 'p-1', 'p-2'),
  ...pair('variant-mask', 'candidates-loop', 'p-1', 'p-2'),
  ...pair('variant-mask', 'skip-empty-rules', 'min-foo:p-1', '-'),
  ...pair('variant-mask', 'rules-loop', 'p-1', 'p-2'),
  ...pair('variant-mask', 'variant-order-init', 'hover:p-1', 'focus:p-1'),
  ...pair('variant-mask', 'map-present', 'hover:p-1', 'focus:p-1'),
  ...pair('variant-mask', 'map-absent', 'p-1', '-'),
  ...pair('variant-mask', 'variants-loop', 'hover:focus:p-1', 'focus:p-1'),
  ...pair('variant-mask', 'node-sorting', 'p-1', 'p-2'),
  // property-sort
  ...pair('property-sort', 'queue-loop', 'p-1', '-'),
  ...pair('property-sort', 'declaration', 'p-1', '-'),
  ...pair('property-sort', 'not-declaration', 'space-x-4', '-'),
  ...pair('property-sort', 'empty-value', 'probe-empty', '-'),
  ...pair('property-sort', 'count', 'p-1', '-'),
  ...pair('property-sort', 'seen-tw-sort', 'probe-seen', '-'),
  ...pair('property-sort', 'tw-sort-property', 'probe-twosort', '-'),
  ...pair('property-sort', 'not-tw-sort-property', 'p-1', '-'),
  ...pair('property-sort', 'tw-sort-index', 'probe-twosort', '-'),
  ...pair('property-sort', 'tw-sort-valid', 'probe-twosort', '-'),
  ...pair('property-sort', 'tw-sort-invalid', 'probe-badsort', '-'),
  ...pair('property-sort', 'declared-index', 'p-1', '-'),
  ...pair('property-sort', 'declared-valid', 'p-1', '-'),
  ...pair('property-sort', 'declared-unknown', '[--foo:1]', '-'),
  ...pair('property-sort', 'nested-nodes', 'space-x-4', '-'),
  ...pair('property-sort', 'nested-nodes', 'probe-nested', '-'),
  ...pair('property-sort', 'other-node-kind', 'shadow-sm', '-'),
  ...pair('property-sort', 'sorted-result', 'p-1', '-'),
  // variant-rank
  ...pair('variant-rank', 'cache-hit', 'hover:p-4,focus:p-4', '@again'),
  ...pair('variant-rank', 'parsed-variants', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'sort-by-compare', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'order-map', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'prev-variant-init', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'index-init', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'variants-loop', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'skip-null', 'unknown-variant:p-4,hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'new-index', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'new-index', 'data-a:p-4,data-b:p-4', '-'),
  ...pair('variant-rank', 'set-order', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'set-order', 'md:p-4,min-md:p-4', '-'),
  ...pair('variant-rank', 'prev-variant-advance', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'cache-store', 'hover:p-4,focus:p-4', '-'),
  ...pair('variant-rank', 'return-order', 'hover:p-4,focus:p-4', '-'),
]

// ── 表的读写与核对 ──

function readTsv(file) {
  const columns = []
  const rows = []
  for (const line of readFileSync(file, 'utf8').split('\n')) {
    if (line.startsWith('# ')) {
      const [key, ...rest] = line.slice(2).split(': ')
      if (key === 'columns') columns.push(...rest.join(': ').split('\t'))
    } else if (line !== '') {
      rows.push(line.split('\t'))
    }
  }
  return { columns, rows }
}

function checkCoverage(out) {
  const arms = new Map()
  for (const name of DECISION_TABLES) {
    const table = readTsv(path.join(out, name))
    for (const row of table.rows) {
      const id = `${row[2]}|${row[3]}`
      if (arms.has(id)) throw new Error(`判定表里 ${id} 出现了两次`)
      arms.set(id, row[1])
    }
  }
  const covered = new Set()
  for (const item of VECTORS) {
    const id = `${item.scope}|${item.key}`
    if (!arms.has(id)) throw new Error(`向量指向不存在的行 ${id}`)
    covered.add(id)
  }
  const missing = [...arms.keys()].filter((id) => !covered.has(id))
  if (missing.length) throw new Error(`判定表有 ${missing.length} 行没有向量：\n${missing.join('\n')}`)
  return arms
}

// 变体注册表与 variant-order.tsv 逐行一致（名字、种类、注册顺序）。
function checkRegistry(design, out) {
  const table = readTsv(path.join(out, 'variant-order.tsv'))
  const expected = table.rows.map((row) => `${row[0]}|${row[1]}|${row[2]}`).sort()
  const actual = [...design.variants.entries()].map(([name, entry]) => `${entry.order}|${entry.kind}|${name}`).sort()
  if (JSON.stringify(expected) !== JSON.stringify(actual)) {
    throw new Error('variant-order.tsv 与安装的运行时注册表不一致')
  }
}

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

async function main() {
  const args = parseArgs(process.argv.slice(2))
  const tools = path.resolve(args.tools)
  const out = path.resolve(args.out)
  const tailwind = loadTailwind(tools)
  checkRegistry(await tailwind.loadDesign(), out)
  const arms = checkCoverage(out)

  const rows = []
  for (const item of VECTORS) {
    const design = prepare(await tailwind.loadDesign())
    const evaluate = EVALUATORS[item.scope]
    if (evaluate === undefined) throw new Error(`没有 ${item.scope} 的求值器`)
    const expected = evaluate(design, item)
    rows.push([item.scope, item.key, arms.get(`${item.scope}|${item.key}`), item.a, item.z, expected])
  }
  const rowCount = arms.size

  const header = [
    '# table: reference-vectors',
    '# source: npm:tailwindcss@4.3.5/dist/lib.mjs',
    `# commit: ${TAILWIND_COMMIT}`,
    `# version: ${TAILWIND_VERSION}`,
    `# sha256: ${tailwind.bundleSha256}`,
    '# note: 每行是安装的 tailwindcss 运行时对 (a, z) 的一次求值，指向判定表的一行；输入与 expected 的编码见 data/README.md。',
    '# note: source 是 npm 包的构建产物，sha256 是它的摘要；它不在钉住的 commit 里，不是 git blob 的出处。',
    `# note: npm integrity ${tailwind.integrity}`,
    '# columns: scope\tkey\tarm\ta\tz\texpected',
  ]
  const content = header.concat(rows.map((row) => row.join('\t'))).join('\n') + '\n'
  const file = path.join(out, 'reference-vectors.tsv')

  if (args.check) {
    if (!existsSync(file)) throw new Error('reference-vectors.tsv 不存在')
    const actual = readFileSync(file, 'utf8')
    if (actual !== content) {
      console.error(`参考向量与安装的运行时不一致：${firstDifference(content, actual)}`)
      process.exitCode = 1
      return
    }
    console.log(`参考向量可重现（${rows.length} 条，覆盖 ${rowCount} 行）`)
    return
  }
  writeFileSync(file, content, 'utf8')
  console.log(`已写入 ${rows.length} 条参考向量到 ${file}（覆盖 ${rowCount} 行）`)
}

main().catch((error) => {
  console.error(error.stack ?? error.message)
  process.exitCode = 2
})
