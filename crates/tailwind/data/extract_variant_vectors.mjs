// Tailwind CSS 4.3.5 全量变体（88/88 注册变体 + 复合/任意变体矩阵）离线差分向量生成器。
//
// 从钉住的 `tailwindcss@4.3.5` 运行时提取 `variant-parity-vectors.tsv`，覆盖：
// 1. `variant-order.tsv` 中全部 88 个注册变体（71 静态 + 12 功能 + 5 复合）；
// 2. 复合变体组合、修饰符、De Morgan `not-hover` 取反与规范拒绝场景；
// 3. 任意变体 `replaceSelector` 模板（单/多 `&`、空逗号分支、前导 `*`、命名空间、
//    非选择器括号 `:dir(*ltr)`/`:nth-child(*2n)`、引号/方括号、伪元素嵌套与任意 at-rule）。
//
// 用法：
//   node crates/tailwind/data/extract_variant_vectors.mjs --tools <tools> --out crates/tailwind/data [--check]

import { createHash } from 'node:crypto'
import { existsSync, readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { pathToFileURL } from 'node:url'

const TAILWIND_VERSION = '4.3.5'
const TAILWIND_COMMIT = '30cfc528020405fb69c28d3904758c3cb0e4fd96'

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
  const ds = await mod.__unstable__loadDesignSystem(
    '@import "tailwindcss" source(none);',
    { base: tools, loadStylesheet: async (id, base) => resolveCss(id, base) },
  )
  return {
    bundleSha256: createHash('sha256').update(readFileSync(bundle)).digest('hex'),
    integrity: lock.packages['node_modules/tailwindcss']?.integrity ?? null,
    ds,
  }
}

function escapeCell(str) {
  let out = str.replaceAll('\\', '\\\\').replaceAll('\t', '\\t').replaceAll('\n', '\\n')
  if (out.endsWith(' ')) {
    out = out.slice(0, -1) + '\\s'
  }
  return out
}

function writeOrCheck(filePath, content, check, label) {
  if (!check) {
    writeFileSync(filePath, content, 'utf8')
    console.log(`已写出 ${label}`)
    return true
  }
  if (!existsSync(filePath)) {
    console.error(`${label} 不存在：${filePath}`)
    return false
  }
  const current = readFileSync(filePath, 'utf8').replaceAll('\r\n', '\n')
  if (current === content) {
    console.log(`${label} 可重现`)
    return true
  }
  const curLines = current.split('\n')
  const expLines = content.split('\n')
  const limit = Math.max(curLines.length, expLines.length)
  for (let i = 0; i < limit; i += 1) {
    if (curLines[i] !== expLines[i]) {
      console.error(`${label} 第 ${i + 1} 行不一致：`)
      console.error(`  当前: ${curLines[i]}`)
      console.error(`  期望: ${expLines[i]}`)
      break
    }
  }
  return false
}

function loadRegisteredVariants(outDir) {
  const text = readFileSync(path.join(outDir, 'variant-order.tsv'), 'utf8')
  const variants = []
  for (const line of text.split(/\r?\n/)) {
    if (!line || line.startsWith('#')) continue
    const [, kind, name] = line.split('\t')
    variants.push({ kind, name })
  }
  return variants
}

function sampleForRegisteredVariant({ kind, name }) {
  if (kind === 'static') return `${name}:flex`
  if (kind === 'functional') {
    const map = {
      aria: 'aria-expanded:flex',
      data: 'data-[state=open]:flex',
      nth: 'nth-2:flex',
      'nth-last': 'nth-last-2:flex',
      'nth-of-type': 'nth-of-type-3:flex',
      'nth-last-of-type': 'nth-last-of-type-3:flex',
      supports: 'supports-[display:grid]:flex',
      max: 'max-md:flex',
      min: 'min-[50rem]:flex',
      '@max': '@max-md:flex',
      '@': '@sm:flex',
      '@min': '@min-md:flex',
    }
    if (!map[name]) throw new Error(`未登记功能变体样例: ${name}`)
    return map[name]
  }
  if (kind === 'compound') {
    const map = {
      not: 'not-checked:flex',
      group: 'group-hover:flex',
      peer: 'peer-checked:flex',
      in: 'in-[.card]:flex',
      has: 'has-[.active]:flex',
    }
    if (!map[name]) throw new Error(`未登记复合变体样例: ${name}`)
    return map[name]
  }
  throw new Error(`未知变体种类: ${kind}`)
}

const EXTRA_VECTORS = [
  // Functional extras (arbitrary values, modifiers, named containers, supports selector)
  ['functional', 'aria-[sort=ascending]:flex'],
  ['functional', 'data-[active]:flex'],
  ['functional', 'nth-[2n+1]:flex'],
  ['functional', 'nth-[2n+1_of_.item]:flex'],
  ['functional', 'supports-[selector(:has(*))]:flex'],
  ['functional', 'supports-backdrop-filter:flex'],
  ['functional', 'max-[600px]:flex'],
  ['functional', '@[400px]:flex'],
  ['functional', '@md/card:flex'],
  ['functional', '@max-md/card:flex'],
  ['functional', '@min-[32rem]/panel:flex'],

  // Compound combinations, modifiers & De Morgan `not-hover`
  ['compound', 'group-hover/item:flex'],
  ['compound', 'peer-checked/nav:flex'],
  ['compound', 'not-hover:flex'],
  ['compound', 'not-dark:flex'],
  ['compound', 'not-md:flex'],
  ['compound', 'not-print:flex'],
  ['compound', 'not-supports-[display:grid]:flex'],
  ['compound', 'not-group-hover:flex'],
  ['compound', 'not-peer-focus:flex'],
  ['compound', 'not-has-[.x]:flex'],
  ['compound', 'not-first:flex'],
  ['compound', 'in-hover:flex'],
  ['compound', 'in-focus:flex'],
  ['compound', 'has-[>img]:flex'],
  ['compound', 'group-has-[.icon]:flex'],
  ['compound', 'peer-has-[.badge]:flex'],
  ['compound', 'group-not-checked:flex'],
  ['compound', 'peer-not-disabled:flex'],
  ['compound', 'not-[@media(min-width:100px)]:flex'],
  ['compound', 'not-[@supports(display:grid)]:flex'],
  ['compound', 'not-[@media(width>=1px)_and_(height>=1px)]:flex'],
  ['compound', 'not-[@media_only_screen]:flex'],

  // Rejected variants (must emit zero CSS and zero @property)
  ['rejected', 'not-before:flex'],
  ['rejected', 'not-after:flex'],
  ['rejected', 'not-[&::before]:flex'],
  ['rejected', 'group-not-dark:flex'],
  ['rejected', 'group-not-hover:flex'],
  ['rejected', 'peer-dark:flex'],
  ['rejected', 'has-dark:flex'],
  ['rejected', 'in-dark:flex'],
  ['rejected', 'not-[@media(width>=1px),_(height>=1px)]:flex'],
  ['rejected', 'not-starting:flex'],

  // Arbitrary variant `replaceSelector` templates & edge cases
  ['arbitrary', '[&>view]:flex'],
  ['arbitrary', '[&_view]:flex'],
  ['arbitrary', '[&+view]:flex'],
  ['arbitrary', '[&~view]:flex'],
  ['arbitrary', '[.a_&]:flex'],
  ['arbitrary', '[&_.a,&_.b]:flex'],
  ['arbitrary', '[&.a,&.b]:flex'],
  ['arbitrary', '[&.a,]:flex'],
  ['arbitrary', '[,&.a]:flex'],
  ['arbitrary', '[&]:flex'],
  ['arbitrary', '[&:hover]:flex'],
  ['arbitrary', '[&:is(.a,.b)]:flex'],
  ['arbitrary', '[&[data-x="&"]]:flex'],
  ['arbitrary', '[&[data-x="*"]]:flex'],
  ['arbitrary', '[&[data-a="b,c"]]:flex'],
  ['arbitrary', '[&[data-x=\'a>b\']]:flex'],
  ['arbitrary', '[*view]:flex'],
  ['arbitrary', '[&>*view]:flex'],
  ['arbitrary', '[**]:flex'],
  ['arbitrary', '[*|div]:flex'],
  ['arbitrary', 'group-[*view]:flex'],
  ['arbitrary', 'peer-[*view]:flex'],
  ['arbitrary', 'has-[*view]:flex'],
  ['arbitrary', 'not-[*view]:flex'],
  ['arbitrary', 'in-[*view]:flex'],
  ['arbitrary', 'has-[**]:flex'],
  ['arbitrary', 'has-[>*view]:flex'],
  ['arbitrary', 'has-[*]:flex'],
  ['arbitrary', 'has-[*|div]:flex'],
  ['arbitrary', 'has-[&|div]:flex'],
  ['arbitrary', 'group-has-[*view]:flex'],
  ['arbitrary', 'peer-has-[*view]:flex'],
  ['arbitrary', 'has-[&[data-x="&"]]:flex'],
  ['arbitrary', 'has-[:dir(*ltr)]:flex'],
  ['arbitrary', 'has-[:dir(&ltr)]:flex'],
  ['arbitrary', 'has-[:nth-child(*2n)]:flex'],
  ['arbitrary', 'has-[:nth-child(&2n)]:flex'],
  ['arbitrary', 'not-[:dir(*ltr)]:flex'],
  ['arbitrary', 'has-[:lang(*en)]:flex'],
  ['arbitrary', 'has-[:nth-child(2n_of_*view)]:flex'],
  ['arbitrary', 'has-[:nth-child(2n_OF_*view)]:flex'],
  ['arbitrary', 'not-[&_.a,_:unknown-pseudo]:flex'],
  ['arbitrary', 'not-[&>.a,]:flex'],

  // Pseudo-element nesting, chaining & at-rules
  ['arbitrary', 'before:hover:flex'],
  ['arbitrary', 'hover:before:flex'],
  ['arbitrary', 'before:after:flex'],
  ['arbitrary', 'before:[&.a,]:flex'],
  ['arbitrary', 'marker:hover:flex'],
  ['arbitrary', 'placeholder:focus:flex'],
  ['arbitrary', 'selection:dark:flex'],
  ['arbitrary', 'before:not-hover:flex'],
  ['arbitrary', '[@media(min-width:500px)]:flex'],
  ['arbitrary', '[@media_print]:flex'],
  ['arbitrary', '[@supports(display:grid)]:flex'],
  ['arbitrary', '[@container(min-width:200px)]:flex'],
  ['arbitrary', '[@container_card(width>=20rem)]:flex'],
  ['arbitrary', '[@media(width>=48rem)]:hover:flex'],
  ['arbitrary', '[@media(min-width:1px),_(max-width:2px)]:flex'],

  // Stacked multi-variant chains
  ['stacked', 'dark:md:hover:flex'],
  ['stacked', 'md:dark:hover:flex'],
  ['stacked', 'group-hover:peer-focus:dark:sm:flex'],
  ['stacked', '*:hover:flex'],
  ['stacked', '**:data-[open]:flex'],
  ['stacked', 'hover:focus:active:disabled:flex'],
]

async function main() {
  const args = parseArgs(process.argv.slice(2))
  const tools = path.resolve(args.tools)
  const out = path.resolve(args.out)
  const tailwind = await loadTailwind(tools)
  const registered = loadRegisteredVariants(out)

  const seen = new Set()
  const entries = []
  for (const v of registered) {
    const candidate = sampleForRegisteredVariant(v)
    if (!seen.has(candidate)) {
      seen.add(candidate)
      entries.push([`reg-${v.kind}`, v.name, candidate])
    }
  }
  for (const [category, candidate] of EXTRA_VECTORS) {
    if (!seen.has(candidate)) {
      seen.add(candidate)
      entries.push([category, '-', candidate])
    }
  }

  const rows = []
  for (const [category, regName, candidate] of entries) {
    const css = tailwind.ds.candidatesToCss([candidate])[0]
    const emitted = css !== null && css !== undefined && css.trim().length > 0 ? '1' : '0'
    rows.push([category, regName, candidate, emitted, escapeCell(css ?? '')])
  }

  const header = [
    '# table: variant-parity-vectors',
    '# source: npm:tailwindcss@4.3.5/dist/lib.mjs',
    `# commit: ${TAILWIND_COMMIT}`,
    `# version: ${TAILWIND_VERSION}`,
    `# sha256: ${tailwind.bundleSha256}`,
    `# note: 覆盖全部 ${registered.length} 个注册变体（71 静态 + 12 功能 + 5 复合）及复合/任意变体下沉矩阵。`,
    `# note: npm integrity ${tailwind.integrity}`,
    '# columns: category\tregistered\tcandidate\temitted\tcss',
  ]
  const content = header.concat(rows.map((r) => r.join('\t'))).join('\n') + '\n'
  const ok = writeOrCheck(
    path.join(out, 'variant-parity-vectors.tsv'),
    content,
    args.check,
    `variant-parity-vectors.tsv（${rows.length} 条向量，覆盖 ${registered.length} 注册变体）`,
  )
  if (!ok) process.exitCode = 1
}

main().catch((error) => {
  console.error(error.stack ?? error.message)
  process.exitCode = 2
})
