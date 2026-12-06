// 样式引擎语料生成器。
//
// 每条语料是「一组类名 + 变体状态 → Tailwind 4.3.5 一起编译生成的 CSS →
// getClassOrder 顺序 → 参考级联算出的每个 longhand 的胜者」。参考级联是无头
// Chrome 的 getComputedStyle；Tailwind 由钉住版本的 CLI 与 JS API 执行，二者都
// 来自 --tools 指向的安装目录（仓库与参考克隆之外）。
//
// 用法：
//   node generate.mjs --tools <含 node_modules 的目录> --work <tools 内的临时目录> \
//        --browser <chrome.exe> --out <corpus 目录> [--check]
//
// --check 重新执行 Tailwind 与浏览器并与已入库文件逐字节比对，任何差异以非零
// 状态退出。--work 必须在 --tools 之内：CLI 按输入文件位置解析 `tailwindcss`。

import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { pathToFileURL } from 'node:url'

import { SPEC } from './spec.mjs'

const TAILWIND_VERSION = '4.3.5'
const TAILWIND_COMMIT = '30cfc528020405fb69c28d3904758c3cb0e4fd96'
const INPUT_CSS = '@import "tailwindcss" source(none);\n@source inline("%s");\n'
const BANNER = '/*! tailwindcss v4.3.5 | MIT License | https://tailwindcss.com */\n'
// 默认媒体特性。Chrome 158 不支持 inverted-colors（两个取值都是 false），所以
// 不声明它：状态里只放浏览器能求值的特性。
const BASE_MEDIA = {
  'prefers-color-scheme': 'light',
  'prefers-reduced-motion': 'no-preference',
  'prefers-contrast': 'no-preference',
  'forced-colors': 'none',
}
const DEFAULT_VIEWPORT = { width: 1024, height: 768 }
// pointer / any-pointer / hover / any-hover 不受 Emulation.setEmulatedMedia 影响，
// 由触摸仿真驱动。
const POINTER_FEATURES = ['pointer', 'any-pointer', 'hover', 'any-hover']
const DEFAULT_FIXTURE = '<div data-probe></div>'

// Tailwind 的 utils/escape.ts 是 CSSOM 的「序列化标识符」算法，与浏览器的
// CSS.escape 相同；类名的转义形式直接向浏览器要。

function sha256(text) {
  return createHash('sha256').update(text, 'utf8').digest('hex')
}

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
  for (const key of ['tools', 'work', 'browser', 'out']) {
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
  const cliPackage = require('@tailwindcss/cli/package.json')
  if (cliPackage.version !== TAILWIND_VERSION) {
    throw new Error(`@tailwindcss/cli 版本是 ${cliPackage.version}，应为 ${TAILWIND_VERSION}`)
  }
  const lock = JSON.parse(readFileSync(path.join(tools, 'package-lock.json'), 'utf8'))
  const integrity = (name) => lock.packages[`node_modules/${name}`]?.integrity ?? null
  return {
    cli: path.join(tools, 'node_modules', '@tailwindcss', 'cli', 'dist', 'index.mjs'),
    loadDesign: async () =>
      (await import(pathToFileURL(require.resolve('tailwindcss')).href)).default.__unstable__loadDesignSystem(
        '@import "tailwindcss" source(none);',
        { base: tools, loadStylesheet: async (id, base) => resolveCss(id, base) },
      ),
    packages: {
      tailwindcss: { version, integrity: integrity('tailwindcss') },
      '@tailwindcss/cli': { version: cliPackage.version, integrity: integrity('@tailwindcss/cli') },
      '@tailwindcss/oxide': { version: require('@tailwindcss/oxide/package.json').version, integrity: integrity('@tailwindcss/oxide') },
      '@tailwindcss/oxide-win32-x64-msvc': {
        version: require('@tailwindcss/oxide-win32-x64-msvc/package.json').version,
        integrity: integrity('@tailwindcss/oxide-win32-x64-msvc'),
      },
    },
  }
}

function compileWithCli(tailwind, tools, work, id, candidates) {
  const dir = path.join(work, id)
  mkdirSync(dir, { recursive: true })
  const input = path.join(dir, 'input.css')
  const output = path.join(dir, 'output.css')
  const escaped = candidates.map((candidate) => candidate.replace(/\\/g, '\\\\').replace(/"/g, '\\"')).join(' ')
  writeFileSync(input, INPUT_CSS.replace('%s', escaped), 'utf8')
  const run = spawnSync(process.execPath, [tailwind.cli, '-i', input, '-o', output], {
    cwd: tools,
    encoding: 'utf8',
  })
  if (run.status !== 0) throw new Error(`${id}: Tailwind CLI 失败\n${run.stderr}`)
  return readFileSync(output, 'utf8')
}

// 生成结果切成四段：banner 之后的层声明、theme 层（只含用到的变量）、base 层
// （preflight，所有条目共享）、utilities 层及其后的 @property 与 properties 回退。
function splitLayers(css, id) {
  const themeAt = css.indexOf('@layer theme {')
  const baseAt = css.indexOf('@layer base {')
  const utilitiesAt = css.indexOf('@layer utilities')
  if (themeAt === -1 || baseAt === -1 || utilitiesAt === -1 || !(themeAt < baseAt && baseAt < utilitiesAt)) {
    throw new Error(`${id}: 生成结果的层结构无法识别`)
  }
  if (!css.startsWith(BANNER)) throw new Error(`${id}: 生成结果的 banner 不是钉住的版本`)
  return {
    preamble: css.slice(BANNER.length, themeAt),
    theme: css.slice(themeAt, baseAt),
    base: css.slice(baseAt, utilitiesAt),
    utilities: css.slice(utilitiesAt),
  }
}

async function openBrowser(browser, work) {
  const profile = path.join(work, 'chrome-profile')
  rmSync(profile, { recursive: true, force: true })
  mkdirSync(profile, { recursive: true })
  const child = spawn(
    browser,
    [
      '--headless=new',
      '--remote-debugging-port=0',
      `--user-data-dir=${profile}`,
      '--no-first-run',
      '--no-default-browser-check',
      '--disable-gpu',
      '--hide-scrollbars',
      'about:blank',
    ],
    { stdio: ['ignore', 'ignore', 'pipe'] },
  )
  const wsUrl = await new Promise((resolve, reject) => {
    let buffer = ''
    const timer = setTimeout(() => reject(new Error(`浏览器没有在 30 秒内就绪：${buffer}`)), 30000)
    child.stderr.on('data', (chunk) => {
      buffer += chunk
      const match = buffer.match(/DevTools listening on (ws:\/\/\S+)/)
      if (match) {
        clearTimeout(timer)
        resolve(match[1])
      }
    })
    child.on('exit', (code) => reject(new Error(`浏览器提前退出（${code}）：${buffer}`)))
  })
  const port = new URL(wsUrl).port
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()
  const page = targets.find((target) => target.type === 'page')
  const socket = new WebSocket(page.webSocketDebuggerUrl)
  await new Promise((resolve, reject) => {
    socket.onopen = resolve
    socket.onerror = reject
  })
  let nextId = 1
  const pending = new Map()
  socket.onmessage = (event) => {
    const message = JSON.parse(event.data)
    if (!message.id || !pending.has(message.id)) return
    const { resolve, reject } = pending.get(message.id)
    pending.delete(message.id)
    if (message.error) reject(new Error(`${message.error.message}（${message.error.code}）`))
    else resolve(message.result)
  }
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = nextId++
      pending.set(id, { resolve, reject })
      socket.send(JSON.stringify({ id, method, params }))
    })
  const evaluate = async (expression) => {
    const result = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
    if (result.exceptionDetails) {
      throw new Error(`页面脚本失败：${result.exceptionDetails.exception?.description ?? result.exceptionDetails.text}`)
    }
    return result.result.value
  }
  await send('Page.enable')
  await send('DOM.enable')
  await send('CSS.enable')
  await send('Runtime.enable')
  const version = (await send('Browser.getVersion')).product
  await evaluate(`(() => {
    document.head.innerHTML = '<style id="sheet"></style>'
    window.__zenui = {
      setup(html, classOn, classes, dir) {
        document.documentElement.setAttribute('dir', dir)
        document.body.innerHTML = html
        const element = document.querySelector(classOn)
        if (!element) throw new Error('找不到挂 class 的元素 ' + classOn)
        // 夹具写在挂 class 的元素上的 class 保留，候选类名追加在后面；后续每次换
        // class 都从同一份夹具 class 出发。
        window.__zenui.fixtureClasses = [...element.classList]
        element.setAttribute('class', [...window.__zenui.fixtureClasses, ...classes].join(' '))
      },
      setClasses(classOn, classes) {
        document.querySelector(classOn).setAttribute('class', [...window.__zenui.fixtureClasses, ...classes].join(' '))
      },
      mutate(code) {
        const element = document.querySelector('[data-probe]')
        new Function('element', code)(element)
      },
      rules() {
        const styles = []
        const properties = []
        const declarationsOf = (style) => {
          const declarations = []
          for (let index = 0; index < style.length; index += 1) {
            const name = style[index]
            declarations.push([name, style.getPropertyValue(name), style.getPropertyPriority(name)])
          }
          return declarations
        }
        // owner 是最近一层样式规则的选择器：CSSNestedDeclarations 没有自己的
        // 选择器，它的声明属于外层样式规则（嵌套 at-rule 里的也一样）。声明按
        // 源码顺序入列：样式规则自己的声明在前，嵌套节点里的在后。conditions 是
        // 到这条规则为止的 @media 与 @supports 条件；嵌套在样式规则里的条件规则
        // 与外层规则同名，只有条件生效时才算命中。
        const walk = (rules, context, owner, conditions) => {
          for (const rule of rules) {
            if (rule instanceof CSSStyleRule) {
              styles.push({ selector: rule.selectorText, context, conditions, declarations: declarationsOf(rule.style) })
              walk(rule.cssRules, context, rule.selectorText, conditions)
            } else if (rule instanceof CSSNestedDeclarations) {
              if (owner === null) throw new Error('CSSNestedDeclarations 没有外层样式规则')
              styles.push({ selector: owner, context, conditions, declarations: declarationsOf(rule.style) })
            } else if (rule instanceof CSSPropertyRule) {
              properties.push({ name: rule.name, syntax: rule.syntax, inherits: rule.inherits, initial_value: rule.initialValue })
            } else if (rule.cssRules) {
              const label = rule.conditionText ?? rule.media?.mediaText ?? rule.name ?? ''
              let next = conditions
              if (rule instanceof CSSMediaRule) next = [...conditions, { type: 'media', text: rule.media.mediaText }]
              else if (rule instanceof CSSSupportsRule) next = [...conditions, { type: 'supports', text: rule.conditionText }]
              walk(rule.cssRules, context ? context + ' ' + label : label, owner, next)
            }
          }
        }
        walk(document.getElementById('sheet').sheet.cssRules, '', null, [])
        return { styles, properties }
      },
      conditionsActive(conditions) {
        return conditions.every((condition) =>
          condition.type === 'media' ? matchMedia(condition.text).matches : CSS.supports(condition.text),
        )
      },
      read(target, pseudo, names) {
        const element = document.querySelector(target)
        if (!element) throw new Error('找不到读取样式的元素 ' + target)
        const style = pseudo ? getComputedStyle(element, pseudo) : getComputedStyle(element)
        return names.map((name) => style.getPropertyValue(name))
      },
    }
  })()`)
  return {
    version,
    send,
    evaluate,
    close() {
      socket.close()
      child.kill()
    },
  }
}

// 规则归属：选择器里最靠右的候选类名。转义后的类名以 `.` 开头，匹配位置之后的
// 字符不能继续标识符（反斜杠转义也是标识符的一部分）；同位置取更长的类名。
function ownerOf(selector, needles) {
  let owner = null
  let best = -1
  let bestLength = 0
  for (const [candidate, needle] of Object.entries(needles)) {
    let from = 0
    for (;;) {
      const at = selector.indexOf(needle, from)
      if (at === -1) break
      const next = selector[at + needle.length]
      if (next === undefined || !/[A-Za-z0-9_\\-]/.test(next)) {
        if (at > best || (at === best && needle.length > bestLength)) {
          best = at
          bestLength = needle.length
          owner = candidate
        }
      }
      from = at + 1
    }
  }
  return owner
}

// 逻辑属性按当前方向映射到物理属性；返回 null 表示不是逻辑属性。
// 映射表由浏览器逐条核对：只有逻辑声明时，映射到的物理属性计算值必须等于
// 逻辑属性自身的计算值。
function physicalNames(name, direction) {
  const inline = direction === 'rtl' ? ['right', 'left'] : ['left', 'right']
  const sides = { inline, block: ['top', 'bottom'] }
  const sized = /^(min-|max-)?(inline|block)-size$/.exec(name)
  if (sized) return [`${sized[1] ?? ''}${sized[2] === 'inline' ? 'width' : 'height'}`]
  const radius = /^border-(start|end)-(start|end)-radius$/.exec(name)
  if (radius) {
    const vertical = radius[1] === 'start' ? 'top' : 'bottom'
    return [`border-${vertical}-${inline[radius[2] === 'start' ? 0 : 1]}-radius`]
  }
  const edge = /^([a-z-]+)-(inline|block)-(start|end)(?:-(width|color|style))?$/.exec(name)
  if (edge) {
    const [, base, axis, end, kind] = edge
    if ((base === 'border') !== (kind !== undefined)) return null
    if (base === 'border') return [`border-${sides[axis][end === 'start' ? 0 : 1]}-${kind}`]
    if (base === 'overscroll-behavior') return [`overscroll-behavior-${axis === 'inline' ? 'x' : 'y'}`]
    const side = sides[axis][end === 'start' ? 0 : 1]
    return [base === 'inset' ? side : `${base}-${side}`]
  }
  const both = /^([a-z-]+)-(inline|block)(?:-(width|color|style))?$/.exec(name)
  if (both) {
    const [, base, axis, kind] = both
    if ((base === 'border') !== (kind !== undefined)) return null
    if (base === 'overscroll-behavior') return [`overscroll-behavior-${axis === 'inline' ? 'x' : 'y'}`]
    if (base === 'overflow') return [`overflow-${axis === 'inline' ? 'x' : 'y'}`]
    return sides[axis].map((side) =>
      base === 'border' ? `border-${side}-${kind}` : base === 'inset' ? side : `${base}-${side}`,
    )
  }
  return null
}

function shuffled(classes, seed) {
  const result = classes.slice()
  let state = seed >>> 0
  for (let index = result.length - 1; index > 0; index -= 1) {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0
    const other = state % (index + 1)
    const swap = result[index]
    result[index] = result[other]
    result[other] = swap
  }
  return result
}

// Tailwind 阶段：一起编译候选、取 getClassOrder，并核对每个类名都是有效候选。
async function prepareEntry(tailwind, tools, work, entry, baseCss) {
  const id = entry.id
  const classes = entry.classes
  const extra = entry.extra ?? []
  const candidates = [...classes, ...extra]
  const css = compileWithCli(tailwind, tools, work, id, candidates)
  const layers = splitLayers(css, id)
  if (layers.base !== baseCss) throw new Error(`${id}: base 层（preflight）与其它条目不一致`)

  const design = await tailwind.loadDesign()
  const order = design.getClassOrder(candidates)
  const classOrder = {}
  for (const [name, value] of order) classOrder[name] = value === null ? null : Number(value)
  const ranked = new Map()
  for (const [name, rank] of Object.entries(classOrder)) {
    if (rank === null) {
      if (classes.includes(name) && !(entry.hooks ?? []).includes(name)) {
        throw new Error(`${id}: ${name} 不是 Tailwind 候选，也没有登记在 hooks 里`)
      }
      continue
    }
    if (ranked.has(rank)) throw new Error(`${id}: getClassOrder 给 ${ranked.get(rank)} 与 ${name} 的名次重复`)
    ranked.set(rank, name)
  }
  return { css, layers, classOrder, candidates }
}

async function runEntry(browser, prepared, entry) {
  const id = entry.id
  const classes = entry.classes
  const extra = entry.extra ?? []
  const { css, layers, classOrder, candidates } = prepared

  const fixture = entry.fixture ?? DEFAULT_FIXTURE
  const classOn = entry.classOn ?? '[data-probe]'
  const target = entry.target ?? classOn
  const dir = entry.dir ?? 'ltr'
  const mode = entry.mode ?? 'computed'
  const pseudoElement = entry.pseudoElement ?? null
  const host = mode === 'rendered' ? '<div id="host" style="width:640px">' : '<div id="host" style="display:none">'
  const media = { ...BASE_MEDIA, ...(entry.media ?? {}) }
  const width = entry.width ?? DEFAULT_VIEWPORT.width

  await browser.send('Emulation.setDeviceMetricsOverride', {
    width,
    height: DEFAULT_VIEWPORT.height,
    deviceScaleFactor: 1,
    mobile: false,
  })
  const touch =
    media.pointer === 'coarse' ||
    media['any-pointer'] === 'coarse' ||
    media.hover === 'none' ||
    media['any-hover'] === 'none'
  await browser.send(
    'Emulation.setTouchEmulationEnabled',
    touch ? { enabled: true, maxTouchPoints: 1 } : { enabled: false },
  )
  await browser.send('Emulation.setEmulatedMedia', {
    media: entry.mediaType ?? 'screen',
    features: Object.entries(media)
      .filter(([name]) => !POINTER_FEATURES.includes(name))
      .map(([name, value]) => ({ name, value })),
  })
  // 声明的每个媒体特性与媒体类型都必须真的生效，否则条目记录的是一个浏览器没有
  // 求值过的状态。
  const queries = [
    ...Object.entries(media).map(([name, value]) => `(${name}: ${value})`),
    entry.mediaType ?? 'screen',
  ]
  const active = await browser.evaluate(
    `[${queries.map((query) => JSON.stringify(query)).join(',')}].map((query) => matchMedia(query).matches)`,
  )
  const inactive = queries.filter((_, index) => !active[index])
  if (inactive.length) {
    throw new Error(`${id}: 媒体查询 ${inactive.join('、')} 没有生效，Chrome 无法仿真这个状态`)
  }
  await browser.evaluate(`document.getElementById('sheet').textContent = ${JSON.stringify(css)}`)
  await browser.evaluate(
    `window.__zenui.setup(${JSON.stringify(host + fixture + '</div>')}, ${JSON.stringify(classOn)}, ${JSON.stringify(classes)}, ${JSON.stringify(dir)})`,
  )
  if (entry.mutate) await browser.evaluate(`window.__zenui.mutate(${JSON.stringify(entry.mutate)})`)

  // 对照元素：探针的浅克隆（同样的标签与属性）放进独立的隐藏宿主，并关掉原生外观。
  // 表单控件的原生外观会屏蔽作者声明的 padding 等属性，关掉之后同一组类名才能看出
  // 是否改变这个属性。只在读探针自身的计算值时需要；伪元素、rendered 模式与读其它
  // 元素的条目不建。
  const neutral = mode === 'computed' && target === classOn && !pseudoElement
  if (neutral) {
    await browser.evaluate(`(() => {
      const clone = document.querySelector(${JSON.stringify(classOn)}).cloneNode(false)
      clone.removeAttribute('id')
      clone.setAttribute('data-neutral', '')
      clone.style.appearance = 'none'
      const host = document.createElement('div')
      host.id = 'neutral-host'
      host.style.display = 'none'
      host.appendChild(clone)
      document.body.appendChild(host)
    })()`)
  }

  const { root } = await browser.send('DOM.getDocument', { depth: -1 })
  const nodeIdOf = async (selector) => {
    const { nodeId } = await browser.send('DOM.querySelector', { nodeId: root.nodeId, selector })
    if (!nodeId) throw new Error(`${id}: 找不到 ${selector}`)
    return nodeId
  }
  for (const [selector, forced] of Object.entries(entry.pseudo ?? {})) {
    const resolved = selector === '@probe' ? classOn : selector === '@target' ? target : selector
    await browser.send('CSS.forcePseudoState', { nodeId: await nodeIdOf(resolved), forcedPseudoClasses: forced })
  }
  if (neutral) {
    const forced = Object.entries(entry.pseudo ?? {})
      .filter(([selector]) => selector === '@probe' || selector === classOn)
      .flatMap(([, states]) => states)
    if (forced.length) {
      await browser.send('CSS.forcePseudoState', {
        nodeId: await nodeIdOf('[data-neutral]'),
        forcedPseudoClasses: forced,
      })
    }
  }
  const targetNode = await nodeIdOf(target)

  const matchedSelectors = async () => {
    const matched = await browser.send('CSS.getMatchedStylesForNode', { nodeId: targetNode })
    // 命中规则的选择器与浏览器给出的特异性（选择器列表取其中最高的）。
    const selectors = new Set()
    const specificity = new Map()
    // 命中规则声明的 CSS 文本；完整性检查用它，不经过下面的 CSSOM 遍历。
    const declared = []
    const add = (rule) => {
      selectors.add(rule.selectorList.text)
      let best = null
      for (const selector of rule.selectorList.selectors) {
        const value = selector.specificity
        if (best === null || value.a > best.a || (value.a === best.a && (value.b > best.b || (value.b === best.b && value.c > best.c)))) {
          best = { a: value.a, b: value.b, c: value.c }
        }
      }
      if (best !== null) specificity.set(rule.selectorList.text, best)
      if (rule.origin === 'regular') {
        declared.push({ selector: rule.selectorList.text, cssText: rule.style.cssText })
      }
    }
    for (const match of matched.matchedCSSRules ?? []) add(match.rule)
    let listed = !pseudoElement
    if (pseudoElement) {
      const type = pseudoElement.replace(/^::/, '')
      const pseudo = (matched.pseudoElements ?? []).find((element) => element.pseudoType === type)
      listed = pseudo !== undefined
      for (const match of pseudo?.matches ?? []) add(match.rule)
    }
    return { selectors, specificity, listed, declared }
  }

  // key 在级联顺序上是否排在 other 之后：逐位比较，第一个不同的位置决定先后。
  const laterKey = (key, other) => {
    for (let position = 0; position < key.length; position += 1) {
      if (key[position] !== other[position]) return key[position] > other[position]
    }
    return false
  }

  // 命中当前状态、声明了这个 longhand 的写入者规则里，按级联顺序（重要性、特异性、
  // 源码顺序）排在最后的那个类名。特异性取自浏览器的 CSS.getMatchedStylesForNode，
  // 源码顺序取自 CSSOM 的枚举顺序（语料里的规则都在同一个 utilities 层里）。用于
  // 观测分不出胜者的等值并列。
  const cascadeWinner = (name, matching) => {
    let best = null
    let bestKey = null
    let bestDeclared = null
    let bestPriority = null
    let bestSelector = null
    for (const rule of owned) {
      if (!matching.includes(rule.owner) || !rule.active || !fullMatched.has(rule.selector)) continue
      const declaration = rule.declarations.find(([declared]) => declared === name)
      if (declaration === undefined) continue
      const spec = specificity.get(rule.selector)
      if (spec === undefined) throw new Error(`${id}: ${name} 的规则 ${rule.selector} 没有浏览器给出的特异性`)
      const key = [declaration[2] === 'important' ? 1 : 0, spec.a, spec.b, spec.c, rule.index]
      // 逐位比较：第一个不同的位置决定先后（重要性 → 特异性 → 源码顺序），
      // 后面的位置不再看。
      const better = bestKey === null || laterKey(key, bestKey)
      if (better) {
        bestKey = key
        best = rule.owner
        bestDeclared = declaration[1]
        bestPriority = declaration[2]
        bestSelector = rule.selector
      }
    }
    if (best === null) {
      throw new Error(`${id}: ${name} 的写入者 ${matching.join(',')} 里找不到命中当前状态且声明了它的规则`)
    }
    return { owner: best, declared: bestDeclared, priority: bestPriority, selector: bestSelector }
  }
  // 声明的指定值里引用、且没有回退的自定义属性。
  const referencedCustomProperties = (value) => {
    const found = []
    for (const match of value.matchAll(/var\(\s*(--[A-Za-z0-9_-]+)\s*(,?)/g)) {
      if (match[2] === '') found.push(match[1])
    }
    return found
  }
  const customValues = new Map()
  const customValue = async (property) => {
    if (!customValues.has(property)) {
      const [value] = await read([property])
      customValues.set(property, value)
    }
    return customValues.get(property)
  }
  const read = (names) =>
    browser.evaluate(
      `window.__zenui.read(${JSON.stringify(target)}, ${JSON.stringify(pseudoElement)}, ${JSON.stringify(names)})`,
    )

  const rules = await browser.evaluate('window.__zenui.rules()')
  const needles = await browser.evaluate(
    `Object.fromEntries(${JSON.stringify(candidates)}.map((name) => [name, '.' + CSS.escape(name)]))`,
  )
  const direction = await browser.evaluate(
    `getComputedStyle(document.querySelector(${JSON.stringify(target)})).direction`,
  )
  const logical = new Map()
  const owned = []
  for (const [index, rule] of rules.styles.entries()) {
    const owner = ownerOf(rule.selector, needles)
    if (owner === null) continue
    const declarations = []
    for (const [name, value, priority] of rule.declarations) {
      const physical = physicalNames(name, direction)
      if (physical === null) {
        declarations.push([name, value, priority])
        continue
      }
      if (value !== '') logical.set(`${name}|${value}`, { name, value, physical })
      for (const mapped of physical) declarations.push([mapped, value, priority])
    }
    owned.push({ index, owner, selector: rule.selector, conditions: rule.conditions, declarations })
  }
  const conditionLists = [...new Set(owned.map((rule) => JSON.stringify(rule.conditions)))]
  if (conditionLists.length) {
    const active = await browser.evaluate(
      `[${conditionLists.join(',')}].map((conditions) => window.__zenui.conditionsActive(conditions))`,
    )
    const byList = new Map(conditionLists.map((key, index) => [key, active[index]]))
    for (const rule of owned) rule.active = byList.get(JSON.stringify(rule.conditions))
  }
  for (const { name, value, physical } of logical.values()) {
    const probe = await browser.evaluate(`(() => {
      const scratch = document.createElement('div')
      scratch.style.setProperty(${JSON.stringify(name)}, ${JSON.stringify(value)})
      document.getElementById('host').appendChild(scratch)
      const style = getComputedStyle(scratch)
      const result = {
        logical: style.getPropertyValue(${JSON.stringify(name)}),
        physical: ${JSON.stringify(physical)}.map((property) => style.getPropertyValue(property)),
      }
      scratch.remove()
      return result
    })()`)
    for (const mapped of probe.physical) {
      if (mapped !== probe.logical) {
        throw new Error(
          `${id}: ${name}: ${value} 在 ${direction} 下应映射到 ${physical.join('/')}，浏览器给出 ${probe.physical.join('/')}（逻辑值 ${probe.logical}）`,
        )
      }
    }
  }
  for (const name of classes) {
    if (classOrder[name] === null) continue
    const first = owned.find((rule) => rule.owner === name)
    if (!first) throw new Error(`${id}: ${name} 有名次但生成 CSS 里没有它的规则`)
  }
  const ordered = classes
    .filter((name) => classOrder[name] !== null)
    .sort((left, right) => classOrder[left] - classOrder[right])
  let previous = -1
  for (const name of ordered) {
    const first = owned.find((rule) => rule.owner === name).index
    if (first < previous) throw new Error(`${id}: ${name} 的规则位置与 getClassOrder 不一致`)
    previous = first
  }

  const writers = new Map()
  for (const rule of owned) {
    if (!classes.includes(rule.owner)) continue
    for (const [name] of rule.declarations) {
      if (!writers.has(name)) writers.set(name, new Map())
      const byOwner = writers.get(name)
      if (!byOwner.has(rule.owner)) byOwner.set(rule.owner, new Set())
      byOwner.get(rule.owner).add(rule)
    }
  }
  const names = [...writers.keys()].sort()
  for (const name of entry.read ?? []) {
    if (!names.includes(name)) names.push(name)
  }
  names.sort()

  const { selectors: fullMatched, specificity, listed, declared } = await matchedSelectors()
  // 完整性：候选类名命中的每条规则声明的每个 longhand 都必须有记录。命中的规则与
  // 它们的声明文本取自浏览器的 CDP 响应，不经过 CSSOM 遍历，所以遍历漏掉的节点
  // （例如 CSSNestedDeclarations）会让生成失败，而不是静默少记一个属性。
  const recorded = new Set(names)
  const expanded = new Map()
  const longhandsOf = async (cssText) => {
    if (!expanded.has(cssText)) {
      expanded.set(
        cssText,
        await browser.evaluate(`(() => {
          const style = document.createElement('div').style
          style.cssText = ${JSON.stringify(cssText)}
          return [...style]
        })()`),
      )
    }
    return expanded.get(cssText)
  }
  const unrecorded = []
  for (const rule of declared) {
    const owner = ownerOf(rule.selector, needles)
    if (owner === null || !classes.includes(owner)) continue
    for (const declaredName of await longhandsOf(rule.cssText)) {
      for (const name of physicalNames(declaredName, direction) ?? [declaredName]) {
        if (!recorded.has(name)) unrecorded.push(`${name}（${owner}）`)
      }
    }
  }
  if (unrecorded.length) {
    throw new Error(`${id}: 命中的规则声明了没有记录的属性：${[...new Set(unrecorded)].join('、')}`)
  }
  // 命中的规则里，每个类名最高的特异性；注释里的 (a,b,c) 断言对着它核对。
  const matchedSpecificity = {}
  for (const selector of fullMatched) {
    const owner = ownerOf(selector, needles)
    if (owner === null || !classes.includes(owner)) continue
    const spec = specificity.get(selector)
    const key = [spec.a, spec.b, spec.c]
    const previous = matchedSpecificity[owner]
    if (previous === undefined || laterKey(key, previous)) matchedSpecificity[owner] = key
  }
  const full = await read(names)
  // 没有任何 class 时的读数；CDP 不列出 ::placeholder 之类的伪元素规则，
  // 这类条目只能按「单独的值是否不同于控制组」判断规则是否命中。
  await browser.evaluate(`window.__zenui.setClasses(${JSON.stringify(classOn)}, [])`)
  const control = await read(names)
  let neutralFull = null
  let neutralControl = null
  if (neutral) {
    const setNeutral = (value) =>
      browser.evaluate(`document.querySelector('[data-neutral]').setAttribute('class', ${JSON.stringify(value)})`)
    await setNeutral(classes.join(' '))
    neutralFull = await browser.evaluate(`window.__zenui.read('[data-neutral]', null, ${JSON.stringify(names)})`)
    await setNeutral('')
    neutralControl = await browser.evaluate(`window.__zenui.read('[data-neutral]', null, ${JSON.stringify(names)})`)
  }
  const only = {}
  const without = {}
  for (const name of classes) {
    await browser.evaluate(`window.__zenui.setClasses(${JSON.stringify(classOn)}, ${JSON.stringify([name])})`)
    only[name] = await read(names)
    await browser.evaluate(
      `window.__zenui.setClasses(${JSON.stringify(classOn)}, ${JSON.stringify(classes.filter((other) => other !== name))})`,
    )
    without[name] = await read(names)
  }

  const seed = Number.parseInt(sha256(id).slice(0, 8), 16)
  const permutations = [classes.slice().reverse(), shuffled(classes, seed)]
  for (const permutation of permutations) {
    await browser.evaluate(`window.__zenui.setClasses(${JSON.stringify(classOn)}, ${JSON.stringify(permutation)})`)
    const values = await read(names)
    for (const [index, name] of names.entries()) {
      if (values[index] !== full[index]) {
        throw new Error(`${id}: 置换 ${permutation.join(' ')} 改变了 ${name}（${full[index]} → ${values[index]}）`)
      }
    }
  }
  await browser.evaluate(`window.__zenui.setClasses(${JSON.stringify(classOn)}, ${JSON.stringify(classes)})`)

  const winners = {}
  for (const [index, name] of names.entries()) {
    const value = full[index]
    const byOwner = writers.get(name)
    // affects：不写这个 longhand、但去掉后会改变最终值的类。没有直接写入者时也要算。
    const affects = classes.filter(
      (owner) => !byOwner?.has(owner) && without[owner][index] !== value,
    )
    if (!byOwner) {
      winners[name] = { value, winner: [], matched: [], affects }
      continue
    }
    // 写入者是声明了这个 longhand 的类；其中在当前状态下规则命中的才参与级联。
    const matching = [...byOwner.entries()]
      .filter(([owner, rules]) => {
        if ([...rules].some((rule) => rule.active && fullMatched.has(rule.selector))) return true
        if (listed) return false
        return only[owner][index] !== control[index] || without[owner][index] !== value
      })
      .map(([owner]) => owner)
    const matched = matching.slice().sort()
    // 命中的写入者在探针上不改变这个属性的值，在对照元素上却会改变：探针的 UA
    // 屏蔽了这个属性（例如 checkbox 的 padding），谁胜出不可观测。
    if (
      neutralFull !== null &&
      matching.length > 0 &&
      value === control[index] &&
      neutralFull[index] !== neutralControl[index]
    ) {
      throw new Error(
        `${id}: ${name} 被 UA 屏蔽：探针上 ${matching.join(',')} 不改变 ${value}，对照元素上是 ${neutralFull[index]}（无类时 ${neutralControl[index]}）`,
      )
    }
    let winner
    if (matching.length === 0) winner = []
    else if (matching.length === 1) winner = matching
    else {
      const pivotal = matching.filter((owner) => without[owner][index] !== value)
      if (pivotal.length === 1) winner = pivotal
      else if (pivotal.length > 1) winner = pivotal.slice().sort()
      else {
        // 去掉任何一个写入者都不改变最终值：等值并列，或最终值被别的属性改写
        // （border-style: none 把宽度归零、currentColor 取别的类写的 color）。
        // 观测分不出谁胜出，按级联顺序取语法上的胜者。
        winner = [cascadeWinner(name, matching).owner]
      }
    }
    // 胜者守卫：记录为胜者的写入者必须改变探针上这个 longhand 的计算值，或者它的
    // 声明与基线等值（声明的值就是无类时的值）。后者用「把胜出的声明内联到探针上」
    // 证明：内联声明不受 :visited 的隐私限制，也不经过级联，如果内联后计算值不同于
    // 级联下的值，说明 Chrome 在级联里忽略了这个声明，胜者不可信。
    let invalidAtComputedValueTime = false
    for (const owner of winner) {
      if (only[owner][index] !== control[index] || without[owner][index] !== value) continue
      // 胜者不改变探针的计算值。胜出规则的声明取自浏览器的 CDP 响应（CSSOM 会把
      // :visited 规则里受隐私限制的属性值藏成空串），内联到探针上：内联声明不经过
      // 级联，也不受 :visited 的隐私限制。计算值必须与级联下的一致，否则 Chrome 在
      // 级联里忽略了这个声明，胜者不可信。
      const effective = cascadeWinner(name, matching)
      let cssText = null
      for (const rule of declared) {
        if (rule.selector !== effective.selector) continue
        const names = await longhandsOf(rule.cssText)
        if (names.some((found) => (physicalNames(found, direction) ?? [found]).includes(name))) {
          cssText = rule.cssText
        }
      }
      if (cssText === null) {
        throw new Error(`${id}: ${name} 的胜出规则 ${effective.selector} 在浏览器的命中规则里没有声明它`)
      }
      if (!pseudoElement) {
        const inline = await browser.evaluate(`(() => {
          const element = document.querySelector(${JSON.stringify(target)})
          const previous = element.getAttribute('style')
          element.style.cssText = previous === null ? ${JSON.stringify(cssText)} : previous + ';' + ${JSON.stringify(cssText)}
          const reading = getComputedStyle(element).getPropertyValue(${JSON.stringify(name)})
          if (previous === null) element.removeAttribute('style')
          else element.setAttribute('style', previous)
          return reading
        })()`)
        if (inline !== value) {
          throw new Error(
            `${id}: ${name} 的胜者 ${owner} 在级联里不改变探针的计算值（${value}，无类时 ${control[index]}），` +
              `把胜出规则的声明内联到探针上却得到 ${inline}：Chrome 在级联里忽略了这个声明`,
          )
        }
      }
      // 与基线等值。胜出的声明引用了探针上没有计算值、也没有回退的自定义属性时，
      // 它在计算值阶段无效，参考值是回退值。
      // CSSOM 把含 var() 的简写展开成空串的 longhand，这种情形看整条规则的声明文本。
      const declaredText = effective.declared === '' ? cssText : effective.declared
      for (const property of referencedCustomProperties(declaredText)) {
        if ((await customValue(property)) === '') invalidAtComputedValueTime = true
      }
    }
    winners[name] = { value, winner, matched, affects }
    if (invalidAtComputedValueTime) winners[name].invalid_at_computed_value_time = true
  }
  await browser.evaluate(`window.__zenui.setClasses(${JSON.stringify(classOn)}, ${JSON.stringify(classes)})`)

  const record = {
    id,
    note: entry.note,
    classes,
    fixture,
    state: {
      mode,
      dir,
      width,
      media_type: entry.mediaType ?? 'screen',
      media,
      pseudo: entry.pseudo ?? {},
      pseudo_element: pseudoElement,
      ...(entry.classOn ? { class_on: classOn } : {}),
      ...(entry.target ? { target } : {}),
    },
    class_order: classOrder,
    specificity: Object.fromEntries(Object.keys(matchedSpecificity).sort().map((owner) => [owner, matchedSpecificity[owner]])),
    preamble: layers.preamble,
    theme: layers.theme,
    css: layers.utilities,
    properties: rules.properties,
    winners,
  }
  record.extra_candidates = extra
  if (entry.mutate) record.mutate = entry.mutate
  return record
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
  const work = path.resolve(args.work)
  const out = path.resolve(args.out)
  if (!work.startsWith(tools + path.sep)) throw new Error('--work 必须在 --tools 之内')
  mkdirSync(work, { recursive: true })

  const tailwind = loadTailwind(tools)
  // preflight 层不随候选变化；用一条哨兵候选拿到共享的 base 层。
  const first = compileWithCli(tailwind, tools, work, 'base', ['flex'])
  const baseCss = splitLayers(first, 'base').base
  // 先把全部条目交给 Tailwind，一次报出所有无效候选，再启动浏览器。
  const prepared = []
  const problems = []
  const seen = new Set()
  for (const entry of SPEC) {
    if (seen.has(entry.id)) {
      problems.push(`条目 id 重复：${entry.id}`)
      continue
    }
    seen.add(entry.id)
    try {
      prepared.push([entry, await prepareEntry(tailwind, tools, work, entry, baseCss)])
    } catch (error) {
      problems.push(error.message)
    }
  }
  if (problems.length) {
    console.error(`Tailwind 阶段有 ${problems.length} 个问题：`)
    for (const problem of problems) console.error(problem)
    process.exitCode = 2
    return
  }
  const browser = await openBrowser(args.browser, work)
  const entries = []
  try {
    for (const [entry, data] of prepared) {
      entries.push(await runEntry(browser, data, entry))
    }
  } finally {
    browser.close()
  }

  const corpus = JSON.stringify({ schema: 1, entries }, null, 2) + '\n'
  const manifest =
    JSON.stringify(
      {
        schema: 1,
        tailwind: { version: TAILWIND_VERSION, commit: TAILWIND_COMMIT, packages: tailwind.packages },
        browser: browser.version,
        node: process.version,
        cli: 'node <tools>/node_modules/@tailwindcss/cli/dist/index.mjs -i <work>/<id>/input.css -o <work>/<id>/output.css',
        input_css: INPUT_CSS,
        banner: BANNER.trimEnd(),
        generate: 'node generate.mjs --tools <tools> --work <work> --browser <chrome.exe> --out <corpus> [--check]',
        entry_count: entries.length,
        base_css_sha256: sha256(baseCss),
        corpus_sha256: sha256(corpus),
      },
      null,
      2,
    ) + '\n'
  const files = { 'base.css': baseCss, 'corpus.json': corpus, 'manifest.json': manifest }

  if (args.check) {
    const differences = []
    for (const [name, content] of Object.entries(files)) {
      const file = path.join(out, name)
      if (!existsSync(file)) {
        differences.push(`${name}: 缺少文件`)
        continue
      }
      const actual = readFileSync(file, 'utf8')
      if (actual !== content) differences.push(`${name}: ${firstDifference(content, actual)}`)
    }
    if (differences.length) {
      console.error('语料与钉住的 Tailwind / 浏览器不一致：')
      for (const difference of differences) console.error(difference)
      process.exitCode = 1
      return
    }
    console.log(`语料可重现（${entries.length} 条，${browser.version}，tailwindcss ${TAILWIND_VERSION}）`)
    return
  }

  mkdirSync(out, { recursive: true })
  for (const [name, content] of Object.entries(files)) {
    writeFileSync(path.join(out, name), content, 'utf8')
  }
  console.log(`已写入 ${entries.length} 条语料到 ${out}（${browser.version}）`)
}

main().catch((error) => {
  console.error(error.stack ?? error.message)
  process.exitCode = 2
})
