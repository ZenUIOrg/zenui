// 原始 `style="…"` 文本与 `css!` 规则语料生成器（无头 Chrome 参考级联）。
//
// 用法：
//   node generate-raw-css.mjs --work <临时目录> --browser <chrome.exe> --out <corpus 目录> [--check]
//
// 驱动无头 Chrome 计算 `raw-css-spec.mjs` 中每条语料的真实 `getComputedStyle`，
// 写出 `raw-css.json` 与 `raw-css-manifest.json`。`--check` 逐字节核对可重现性。

import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'

import { RAW_CSS_SPEC } from './raw-css-spec.mjs'

const DEFAULT_VIEWPORT = { width: 1024, height: 768 }
const BASE_MEDIA = {
  'prefers-color-scheme': 'light',
  'prefers-reduced-motion': 'no-preference',
  'prefers-contrast': 'no-preference',
  'forced-colors': 'none',
}

function sha256(text) {
  return createHash('sha256').update(text, 'utf8').digest('hex')
}

function parseArgs(argv) {
  const args = { check: false }
  for (let i = 0; i < argv.length; i += 1) {
    const key = argv[i]
    if (key === '--check') args.check = true
    else if (key.startsWith('--')) {
      args[key.slice(2)] = argv[i + 1]
      i += 1
    } else throw new Error(`无法识别的参数 ${key}`)
  }
  for (const key of ['work', 'browser', 'out']) {
    if (!args[key]) throw new Error(`缺少 --${key}`)
  }
  return args
}

async function openBrowser(browser, work) {
  const profile = path.join(work, 'raw-css-chrome-profile')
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
  let socket = null
  try {
    const wsUrl = await new Promise((resolve, reject) => {
      let buffer = ''
      const timer = setTimeout(
        () => reject(new Error(`浏览器没有在 30 秒内就绪：${buffer}`)),
        30000,
      )
      child.stderr.on('data', (chunk) => {
        buffer += chunk
        const match = buffer.match(/DevTools listening on (ws:\/\/\S+)/)
        if (match) {
          clearTimeout(timer)
          resolve(match[1])
        }
      })
      child.on('exit', (code) => {
        clearTimeout(timer)
        reject(new Error(`浏览器提前退出（${code}）：${buffer}`))
      })
    })
    const port = new URL(wsUrl).port
    const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()
    const page = targets.find((target) => target.type === 'page')
    if (!page) throw new Error('未找到可用的 DevTools page 目标')
    socket = new WebSocket(page.webSocketDebuggerUrl)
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
      const result = await send('Runtime.evaluate', {
        expression,
        returnByValue: true,
        awaitPromise: true,
      })
      if (result.exceptionDetails) {
        throw new Error(
          `页面脚本失败：${result.exceptionDetails.exception?.description ?? result.exceptionDetails.text}`,
        )
      }
      return result.result.value
    }
    await send('Page.enable')
    await send('DOM.enable')
    await send('CSS.enable')
    await send('Runtime.enable')
    const version = (await send('Browser.getVersion')).product
    await evaluate(`document.head.innerHTML = '<style id="sheet"></style>'`)
    return {
      version,
      send,
      evaluate,
      async close() {
        socket.close()
        child.kill()
        await new Promise((resolve) => {
          if (child.exitCode !== null || child.signalCode !== null) resolve()
          else child.once('exit', resolve)
        })
        rmSync(profile, { recursive: true, force: true })
      },
    }
  } catch (err) {
    try {
      socket?.close()
    } catch {
      // 忽略关闭阶段二次错误
    }
    child.kill()
    await new Promise((resolve) => {
      if (child.exitCode !== null || child.signalCode !== null) resolve()
      else child.once('exit', resolve)
    })
    rmSync(profile, { recursive: true, force: true })
    throw err
  }
}

function buildStylesheet(entry) {
  const parts = ['@layer base, components, utilities;']
  if (entry.properties) parts.push(entry.properties)
  if (entry.base) parts.push(`@layer base {\n${entry.base}\n}`)
  if (entry.components && entry.components.length > 0) {
    for (const scope of entry.components) {
      parts.push(`@layer components {\n${scope}\n}`)
    }
  }
  if (entry.utilities) parts.push(`@layer utilities {\n${entry.utilities}\n}`)
  return parts.join('\n')
}

async function runEntry(session, entry) {
  const state = entry.state ?? {}
  const dir = state.dir ?? 'ltr'
  const width = state.width ?? DEFAULT_VIEWPORT.width
  const media = { ...BASE_MEDIA, ...(state.media ?? {}) }

  const mediaType = state.media_type ?? 'screen'
  await session.send('Emulation.setDeviceMetricsOverride', {
    width,
    height: DEFAULT_VIEWPORT.height,
    deviceScaleFactor: 1,
    mobile: false,
  })
  await session.send('Emulation.setEmulatedMedia', {
    media: mediaType,
    features: Object.entries(media).map(([name, value]) => ({ name, value })),
  })

  const mediaCheck = await session.evaluate(`(() => {
    const expectedWidth = ${JSON.stringify(width)}
    if (window.innerWidth !== expectedWidth) {
      return 'innerWidth=' + window.innerWidth + ' != ' + expectedWidth
    }
    const expectedMedia = ${JSON.stringify(mediaType)}
    if (!window.matchMedia(expectedMedia).matches) {
      return 'matchMedia(' + expectedMedia + ') did not match'
    }
    for (const [name, value] of ${JSON.stringify(Object.entries(media))}) {
      const query = '(' + name + ': ' + value + ')'
      if (!window.matchMedia(query).matches) {
        return 'matchMedia(' + query + ') did not match'
      }
    }
    return null
  })()`)
  if (mediaCheck) {
    throw new Error(`${entry.id}: 媒体模拟校验失败：${mediaCheck}`)
  }

  const css = buildStylesheet(entry)
  const inlineText = entry.inline ?? ''

  await session.evaluate(`(() => {
    document.documentElement.setAttribute('dir', ${JSON.stringify(dir)})
    document.getElementById('sheet').textContent = ${JSON.stringify(css)}
    document.body.innerHTML = ${JSON.stringify(entry.fixture)}
    const probe = document.querySelector('[data-probe]')
    if (!probe) throw new Error('missing [data-probe]')
    if (${JSON.stringify(inlineText)}) probe.setAttribute('style', ${JSON.stringify(inlineText)})
  })()`)

  // Apply forced pseudo-classes if requested.
  const forcedNodeIds = []
  if (state.pseudo && Object.keys(state.pseudo).length > 0) {
    const doc = await session.send('DOM.getDocument', { depth: -1 })
    for (const [target, pseudos] of Object.entries(state.pseudo)) {
      const selector = target === '@probe' ? '[data-probe]' : target
      const queried = await session.send('DOM.querySelector', {
        nodeId: doc.root.nodeId,
        selector,
      })
      if (!queried.nodeId) throw new Error(`${entry.id}: selector ${selector} not found`)
      await session.send('CSS.forcePseudoState', {
        nodeId: queried.nodeId,
        forcedPseudoClasses: pseudos,
      })
      forcedNodeIds.push(queried.nodeId)
    }
  }

  const computed = await session.evaluate(`(() => {
    const probe = document.querySelector('[data-probe]')
    const cs = getComputedStyle(probe)
    const out = {}
    for (const prop of ${JSON.stringify(entry.properties_to_check)}) {
      const val = cs.getPropertyValue(prop)
      if (!val || val.trim() === '') {
        throw new Error(${JSON.stringify(entry.id)} + ': empty computed value for ' + prop)
      }
      out[prop] = val
    }
    return out
  })()`)

  for (const nodeId of forcedNodeIds) {
    await session.send('CSS.forcePseudoState', { nodeId, forcedPseudoClasses: [] })
  }

  return {
    id: entry.id,
    note: entry.note,
    ...(entry.scope_roles ? { scope_roles: entry.scope_roles } : {}),
    fixture: entry.fixture,
    state: {
      dir,
      width,
      media_type: state.media_type ?? 'screen',
      media,
      pseudo: state.pseudo ?? {},
    },
    properties_css: entry.properties ?? '',
    base_css: entry.base ?? '',
    components_css: entry.components ?? [],
    utilities_css: entry.utilities ?? '',
    inline_style: inlineText,
    restricted_css: entry.restricted_css ?? true,
    computed,
  }
}

async function main() {
  const args = parseArgs(process.argv.slice(2))
  const work = path.resolve(args.work)
  const out = path.resolve(args.out)
  mkdirSync(work, { recursive: true })

  const session = await openBrowser(args.browser, work)
  let entries
  try {
    entries = []
    for (const spec of RAW_CSS_SPEC) {
      entries.push(await runEntry(session, spec))
    }
  } finally {
    await session.close()
  }

  const corpusText = JSON.stringify({ schema: 1, entries }, null, 2) + '\n'
  const specText = readFileSync(path.join(import.meta.dirname, 'raw-css-spec.mjs'), 'utf8')
  const genText = readFileSync(path.join(import.meta.dirname, 'generate-raw-css.mjs'), 'utf8')
  const manifest = {
    schema: 1,
    browser: session.version,
    node: process.version,
    entry_count: entries.length,
    files: {
      'raw-css.json': { sha256: sha256(corpusText) },
      'raw-css-spec.mjs': { sha256: sha256(specText) },
      'generate-raw-css.mjs': { sha256: sha256(genText) },
    },
    command:
      'node crates/tailwind/corpus/generate-raw-css.mjs --work <work> --browser <chrome.exe> --out crates/tailwind/corpus',
  }
  const manifestText = JSON.stringify(manifest, null, 2) + '\n'

  const corpusFile = path.join(out, 'raw-css.json')
  const manifestFile = path.join(out, 'raw-css-manifest.json')

  if (args.check) {
    for (const [file, expected] of [
      [corpusFile, corpusText],
      [manifestFile, manifestText],
    ]) {
      if (!existsSync(file)) throw new Error(`缺少入库文件 ${file}`)
      const actual = readFileSync(file, 'utf8')
      if (actual !== expected) {
        console.error(`${path.basename(file)} 与重新生成的结果不一致`)
        process.exitCode = 1
        return
      }
    }
    console.log(`raw-css 语料可重现（${entries.length} 条）`)
    return
  }

  writeFileSync(corpusFile, corpusText, 'utf8')
  writeFileSync(manifestFile, manifestText, 'utf8')
  console.log(`已写入 ${entries.length} 条 raw-css 语料到 ${corpusFile}`)
}

main().catch((err) => {
  console.error(err.stack ?? err.message)
  process.exitCode = 2
})
