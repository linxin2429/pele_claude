import { cacheCommand } from './cache.js'
import { byId, diagnostic, history, imageSize, plainText, saveRequest } from './diagrams.js'

const darkThemes = ['github', 'gruvbox', 'tokyo', 'nord', 'flexoki']
const builtins = ['native', 'flexoki-light', ...darkThemes]
// 与 src/theme.rs 的导入校验一致。仅带参数的子命令仍可作为主题名称。
const reserved = new Set([...builtins, 'light', 'list', 'load', 'remove', 'source'])
const initial = { current: 'light', custom: [] }
const storeKey = 'themes'
const viewState = { plugin: 'pele-mermaid', key: 'view' }
const numbersState = { plugin: 'pele-mermaid', key: 'numbers' }
// 同时运行的渲染进程上限。单图峰值约 57 MiB，多图同时出现时排队。
const maxRenders = 4
const maxEntries = 32
const maxBytes = 16 * 1024 * 1024
const foldAfter = 20
const numberRange = 1_000_000
let active = selection(initial)
let session = newSession()
let changing = false
let running = 0
const waiting = []

function newSession() {
  return {
    pending: new Map(), completed: new Map(), bytes: 0, view: 'fit',
    nextId: 1, restored: new Map(), auto: false,
  }
}

async function reserveIds($, current, value) {
  const { isSet, version } = await $.state.set(numbersState, value, { ifVersion: current.version })
  if (!isSet) throw new Error('图号分配冲突，请重新加载插件')
  current.version = version
  current.reserve = value.first
}

async function initialize($, current, showSource) {
  // ui.render 不能写宿主状态。加载时预留一段编号，意外热重载也不会从 1 重新分配。
  const { value, version } = await $.state.get(numbersState)
  const first = value?.first ?? 1
  current.version = version
  await reserveIds($, current, { first: first + numberRange })
  const resume = value?.resume && value.resume.shown === showSource ? value.resume : undefined
  current.nextId = resume?.nextId ?? first
  current.restored = new Map(resume?.items ?? [])
  const selected = selection(resume?.theme ?? settings(await $.store.get(storeKey)))
  if ((await $.state.get(viewState)).value === 'readable') current.view = 'readable'
  if (session === current) active = selected
}

// 宿主重载时只交接图号、显示选择与摘要，不把对话、图片或路径写进宿主状态。
async function fingerprint(key, diagram) {
  const data = new TextEncoder().encode(JSON.stringify([key, diagram.svgSha256, diagram.pngSha256]))
  const bytes = await crypto.subtle.digest('SHA-256', data)
  return Array.from(new Uint8Array(bytes), n => n.toString(16).padStart(2, '0')).join('')
}

async function prepareReload($, current, shown) {
  const items = []
  for (const [key, entry] of [...current.completed]) {
    if (entry.diagram && entry.theme.key === active.key) {
      const digest = await fingerprint(key, entry.diagram)
      if (current.completed.get(key) === entry) items.push([digest, { id: entry.id, choice: entry.choice ?? null }])
    }
  }
  if (session !== current) throw new Error('会话已切换，请重试')
  const theme = active.error ? undefined : {
    current: active.name, custom: active.args[0] === '--theme-json' ? [JSON.parse(active.args[1])] : [],
  }
  const resume = { shown, nextId: current.nextId, items, ...(theme ? { theme } : {}) }
  // 重载完成前，旧模块仍可能收到新图，给它单独的编号范围。
  const spare = current.reserve
  current.nextId = spare
  try {
    await reserveIds($, current, { first: spare + numberRange, resume })
  } catch (error) {
    if (current.nextId === spare) current.nextId = resume.nextId
    throw error
  }
  return async () => {
    if (current !== session) return
    if (current.nextId === spare) current.nextId = resume.nextId
    await reserveIds($, current, { first: current.reserve })
  }
}

// 兼容旧版允许的同名快照。只在下一次成功保存设置时写入新名称。
function settings({ current, custom } = initial) {
  const names = new Set(custom.map(item => item.name))
  const themes = custom.map(item => {
    if (!reserved.has(item.name)) return item
    let name = `${item.name}-custom`
    for (let i = 2; names.has(name); i++) name = `${item.name}-custom-${i}`
    names.add(name)
    if (current === item.name) current = name
    return { ...item, name }
  })
  return { current, custom: themes }
}

function canonical(name) {
  return name === 'light' ? 'native' : name
}

function selection({ current, custom }) {
  current = canonical(current)
  const theme = custom.find(item => item.name === current)
  if (!theme && !builtins.includes(current)) throw new Error('已保存的主题不存在')
  const args = theme ? ['--theme-json', JSON.stringify(theme)]
    : current === 'native' ? [] : ['--theme', current]
  return { name: current, args, key: JSON.stringify(args) }
}

function errorText(error) {
  return plainText(error.message ?? error).replace(/\n+/g, ' ').slice(0, 600)
}

async function limited(task) {
  if (running >= maxRenders) await new Promise(resolve => waiting.push(resolve))
  else running++
  try {
    return await task()
  } finally {
    // 直接把名额交给队首，防止新请求抢先占用。
    if (waiting.length) waiting.shift()()
    else running--
  }
}

// Windows 不能执行 bin/pele-render 这个 sh 脚本，直接运行对应的 exe。
async function rendererPath($) {
  const { platform } = await $.session.info()
  return platform === 'windows'
    ? `${$.plugin.root}/bin/pele-render-Windows-x86_64.exe`
    : `${$.plugin.root}/bin/pele-render`
}

async function runRenderer($, args, source, needed) {
  const path = await rendererPath($)
  if (needed && !needed()) return
  const result = await $.process.run(
    [path, ...args],
    { stdin: source, timeoutMs: 10000 },
  )
  if (result.exitCode !== 0) {
    const error = new Error(result.stderr.slice(0, 4096).trimEnd() || `pele-render 退出码 ${result.exitCode}`)
    // 退出码 2 表示失败由图本身决定，同一主题下重试结果相同。
    error.isDiagramError = result.exitCode === 2
    throw error
  }
  if (result.isStdoutTruncated) throw new Error('渲染结果超出 Claude Code 进程输出限制')
  return JSON.parse(result.stdout)
}

async function sourceCommand($, value) {
  const single = value?.match(/^(\d+)\s+(on|off)$/)
  if (single) {
    const entry = byId(session, single[1])
    entry.choice = single[2] === 'on'
    $.ui.invalidate('ui.render')
    return `图 ${entry.id} 源码 · ${single[2]}，同一图号的所有位置一起切换`
  }
  if (value === 'auto') {
    session.auto = true
    $.ui.invalidate('ui.render')
    return `本会话源码 · auto，超过 ${foldAfter} 行自动折叠`
  }
  if (value && value !== 'on' && value !== 'off') throw new Error('用法 /pele source on|off|auto 或 /pele source 图号 on|off')
  // 宿主可在 provider.plugin 或设置键中附加 @skills-dir、@marketplace 来源。
  const row = (await $.config.list())
    .find(item => item.provider.plugin.split('@')[0] === $.plugin.name && item.key.endsWith('.showSource'))
  if (!row) throw new Error('找不到 showSource 设置')
  const setting = row.value ? 'on' : 'off'
  if (!value) return session.auto ? `源码显示 · auto（全局 ${setting}）` : `源码显示 · ${setting}`
  const current = session
  const shown = value === 'on'
  const cancel = current.reserve && shown !== row.value ? await prepareReload($, current, shown) : null
  try {
    const { deny, value: saved } = await $.config.set({ key: row.key, value: shown })
    if (deny) throw new Error(deny)
    if (saved !== shown) throw new Error('宿主未应用所选的源码显示设置')
  } catch (error) {
    if (cancel) {
      try {
        await cancel()
      } catch (restore) {
        throw new Error(`${errorText(error)}，取消重载也失败 · ${errorText(restore)}`)
      }
    }
    throw error
  }
  current.auto = false
  current.shown = shown
  $.ui.invalidate('ui.render')
  return `源码显示 · ${value}`
}

async function viewCommand($, mode) {
  if (mode === 'refresh') {
    if (active.error) throw new Error(active.error)
    session.restored.clear()
    for (const [key, entry] of session.completed) {
      if (entry.theme.key === active.key) forget(key)
    }
    for (const [key, job] of session.pending) {
      if (job.theme === active.key) session.pending.delete(key)
    }
    // 即使配色不变，旧请求恢复执行时也要重新取得本轮结果。
    active = { ...active }
    $.ui.invalidate('ui.render')
    return `已请求刷新 · ${active.name}，按显示需要重新渲染`
  }
  if (mode !== 'readable' && mode !== 'fit') throw new Error('用法 /pele view readable|fit|refresh')
  if (session.view !== mode) {
    // 修改 showSource 会热重载插件。仅让宿主在本会话保留视图，不写入消息。
    await $.state.set(viewState, mode)
    session.view = mode
    $.ui.invalidate('ui.render')
  }
  return `本会话视图 · ${mode}`
}

async function themeCommand($, args) {
  const { value, version } = await $.store.get(storeKey, { isVersioned: true })
  let { current, custom } = settings(value)
  if (!args || args === 'list') {
    return [
      active.error ? `主题读取失败 · ${active.error}` : `本会话 · ${active.name}`,
      `新会话 · ${canonical(current)}`,
      '浅色 · native（Pele 原生，别名 light）  flexoki-light（Flexoki Light）',
      `深色 · ${darkThemes.join('  ')}`,
      ...(custom.length ? [`自定义 · ${custom.map(item => item.name).join('  ')}`] : []),
      '/pele <名称> 切换  ·  /pele load <路径.json> 导入并使用  ·  /pele remove <名称> 移除',
      `/pele source on|off 全局开关 · /pele source auto 超过 ${foldAfter} 行折叠 · /pele source 图号 on|off 单图开关`,
      `/pele view readable|fit 纵向滚动或适应一屏（当前 ${session.view}） · /pele view refresh 刷新当前配色的图片`,
      '/pele history list 列出本会话的图 · /pele history find 关键词 搜索源码',
      '/pele save [图号] 路径 保存 .svg、.png 或 .mmd，不覆盖已有文件',
      '/pele cache status 查看缓存 · /pele cache clean [时长] 预览清理范围',
    ].join('\n')
  }

  const load = args.match(/^load\s+(.+)$/)
  const remove = args.match(/^remove\s+(\S+)$/)
  if (load) {
    const theme = await runRenderer($, ['--load-theme', load[1]])
    current = theme.name
    custom = [...custom.filter(item => item.name !== current), theme]
  } else if (remove) {
    const kept = custom.filter(item => item.name !== remove[1])
    if (kept.length === custom.length) throw new Error('只能移除已导入的自定义主题')
    custom = kept
    if (current === remove[1]) current = 'light'
  } else {
    current = canonical(args)
    if (!builtins.includes(current) && !custom.some(item => item.name === current)) {
      throw new Error('未知主题或命令，输入 /pele 查看用法')
    }
  }
  const updated = { current, custom }
  const selected = selection(updated)
  const { isSet } = await $.store.set(storeKey, updated, { ifVersion: version })
  if (!isSet) throw new Error('其他会话已更新主题，请查看 /pele 后重试')
  // 同名 JSON 重新导入时也要比较配色。移除其他主题不影响本窗口。
  const affectsSession = !remove || active.name === remove[1]
  if (affectsSession && active.key !== selected.key) {
    active = selected
    $.ui.invalidate('ui.render')
  }
  return remove ? `已移除 ${remove[1]}，本会话 · ${active.name}` : `Pele · ${current}`
}

function forget(key) {
  const entry = session.completed.get(key)
  session.bytes -= entry.bytes
  session.completed.delete(key)
}

function remember(key, entry) {
  const png = entry.diagram?.png ?? ''
  entry.bytes = png.length * 3 / 4 - (png.endsWith('==') ? 2 : png.endsWith('=') ? 1 : 0)
  if (entry.bytes > 2 * 1024 * 1024) throw new Error('PNG 超出 Claude Code 的 2 MiB 限制')
  while (session.completed.size >= maxEntries || session.bytes + entry.bytes > maxBytes) {
    forget(session.completed.keys().next().value)
  }
  session.completed.set(key, entry)
  session.bytes += entry.bytes
  return entry
}

function request($, theme, source, key) {
  const pending = session.pending
  // 按首次请求顺序预留编号，只有成功的结果可查找，淘汰和失败均不复用旧号。
  if (session.nextId >= session.reserve) throw new Error('图号用尽，请重新加载插件')
  const job = { theme: theme.key, id: session.nextId++ }
  pending.set(key, job)
  const needed = () => session.pending === pending && pending.get(key) === job && active.key === theme.key
  job.promise = limited(async () => {
    try {
      if (!needed()) return
      const diagram = await runRenderer($, theme.args, source, needed)
      if (!needed()) return
      const digest = session.restored.size ? await fingerprint(key, diagram) : null
      if (!needed()) return
      const matched = session.restored.get(digest)
      if (matched) session.restored.delete(digest)
      const lines = source.split(/\r\n?|\n/).length - (/[\r\n]$/.test(source) ? 1 : 0)
      return remember(key, { theme, source, diagram, lines, id: matched?.id ?? job.id, choice: matched?.choice })
    } catch (error) {
      if (!needed()) return
      if (!error.isDiagramError) throw error
      return remember(key, { theme, source, error })
    } finally {
      if (pending.get(key) === job) pending.delete(key)
    }
  })
  return job
}

async function renderDiagram($, source) {
  const current = session
  if (current.ready) await current.ready
  while (current === session) {
    const theme = active
    if (theme.error) throw new Error(theme.error)
    const key = `${theme.key}\n${source}`
    let entry = session.completed.get(key)
    if (entry) {
      session.completed.delete(key)
      session.completed.set(key, entry)
    } else {
      const job = session.pending.get(key) ?? request($, theme, source, key)
      try {
        entry = await job.promise
      } catch (error) {
        if (theme === active) throw error
      }
    }
    if (!entry || theme !== active || current !== session) continue
    if (entry.error) throw entry.error
    return entry
  }
  throw new Error('原会话已结束')
}

async function saveCommand($, args) {
  const { entry, path, input } = saveRequest(session, args)
  // 取得平台信息期间可能发生淘汰或切换会话，启动保存进程前再次核对。
  const result = await runRenderer($, ['--save', path], JSON.stringify(input), () => {
    if (saveRequest(session, args).entry !== entry) throw new Error(`图 ${entry.id} 已失效`)
    return true
  })
  if (!result?.path) throw new Error('未收到保存结果，请先核对目标文件')
  return `已保存图 ${entry.id} · ${plainText(result.path)}`
}

function command($, args) {
  if (args === 'source') return sourceCommand($)
  const sub = args.match(/^(\S+)\s+(.+)$/)
  const current = session
  switch (sub?.[1]) {
    case 'source': return sourceCommand($, sub[2])
    case 'view': return viewCommand($, sub[2])
    case 'history': return history(session, sub[2])
    case 'save': return saveCommand($, sub[2])
    case 'cache': return cacheCommand(current, sub[2], (flags, input) =>
      runRenderer($, ['--cache', ...flags], input, () => {
        if (session !== current) throw new Error('会话已切换，请重试')
        return true
      }))
    default: return themeCommand($, args)
  }
}

export function register(on, options) {
  const { showSource = true } = options

  on('session.start', async ($, e, next) => {
    if (e.surface === 'terminal') {
      session = newSession()
      const current = session
      current.ready = initialize($, current, showSource).catch(error => {
        if (current === session) active = { error: errorText(error) }
      })
      await current.ready
      await $.command.register({
        name: 'pele', description: '查找和保存 Mermaid 图，设置主题、源码与视图，管理缓存',
        argumentHint: '[名称 | load | remove | source | view | history list|find | save [图号] 路径 | cache status|clean]',
      })
    }
    return next(e)
  })

  on('session.end', async ($, e, next) => {
    // /clear 和窗口内恢复其他会话不会再次触发 session.start。
    session = newSession()
    if (e.reason === 'clear' || e.reason === 'resume') {
      const current = session
      await $.state.set(viewState, 'fit')
      await reserveIds($, current, { first: 1 + numberRange })
    }
    return next(e)
  })

  on('command.run', { command: 'pele' }, async ($, e) => {
    if (changing) return { text: 'Pele 操作进行中，请稍后重试', isTextDisplayOnly: true }
    changing = true
    try {
      const text = await command($, e.args.trim())
      return { text, isTextDisplayOnly: true }
    } catch (error) {
      return { text: `Pele 操作失败 · ${errorText(error)}`, isTextDisplayOnly: true }
    } finally {
      changing = false
    }
  })

  on('ui.render', { component: 'CodeBlock', props: { language: 'mermaid' } }, async ($, e, next) => {
    const { isClosed, source } = e.props
    if (e.surface !== 'terminal' || !isClosed) return next(e)

    const { Box, Image, Link, Text } = $.ui.resolve(e)
    try {
      const { id, diagram, lines, choice } = await renderDiagram($, source)
      const { png, width, height, type, url, pngUrl, warning } = diagram
      const size = imageSize(width, height, e.viewport, session.view)
      const visible = choice ?? (session.auto ? lines <= foldAfter : session.shown ?? showSource)
      const folded = !visible && (session.auto || choice === false)
      return Box({
        flexDirection: 'column',
        children: [
          // 源码由 Claude Code 原样绘制，终端选择复制时与普通代码块一致。
          ...(visible ? [await next(e)] : []),
          ...(folded ? [Text({ dimColor: true, children: [
            `源码已折叠 · 共 ${lines} 行 · /pele source ${id} on 展开`,
          ] })] : []),
          ...(warning ? [Text({ color: 'yellow', children: [`Pele · ${plainText(warning)}`] })] : []),
          Image({
            source: { png },
            alt: `Mermaid · ${type}`,
            ...size,
          }),
          Text({ children: [
            `图 ${id} · `,
            ...(width > size.columns * 8 + 4 ? ['缩略图 · '] : []),
            Link({ href: url, label: '查看原图（SVG）' }),
            ' · ',
            Link({ href: pngUrl, label: 'PNG' }),
          ] }),
        ],
      })
    } catch (error) {
      const message = diagnostic(error)
      return Box({
        flexDirection: 'column',
        children: [
          Text({ color: 'red', children: [`Pele 渲染失败 · ${message}`] }),
          await next(e),
        ],
      })
    }
  })
}
