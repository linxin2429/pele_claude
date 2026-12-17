const darkThemes = ['github', 'gruvbox', 'tokyo', 'nord', 'flexoki']
const builtins = ['native', 'flexoki-light', ...darkThemes]
// 与 src/theme.rs 的导入校验一致。仅带参数的子命令仍可作为主题名称。
const reserved = new Set([...builtins, 'light', 'list', 'load', 'remove', 'source'])
const initial = { current: 'light', custom: [] }
const storeKey = 'themes'
const viewState = { plugin: 'pele-mermaid', key: 'view' }
// 同时运行的渲染进程上限。单图峰值约 57 MiB，多图同时出现时排队。
const maxRenders = 4
const maxEntries = 32
const maxBytes = 16 * 1024 * 1024
let active = selection(initial)
let session = newSession()
let changing = false
let running = 0
const waiting = []

function newSession() {
  return { pending: new Map(), completed: new Map(), bytes: 0, view: 'fit' }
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

function plainText(value) {
  return String(value)
    .replace(/\x1b\][^\x1b\x07]*(?:\x07|\x1b\\)|\x1b\[[0-?]*[ -/]*[@-~]/g, '')
    .replace(/\r\n?/g, '\n').replace(/\t/g, '    ')
    .replace(/[\x00-\x09\x0b-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/g, '')
}

function errorText(error) {
  return plainText(error.message ?? error).replace(/\n+/g, ' ').slice(0, 600)
}

function diagnostic(error) {
  const message = plainText(error.message ?? error).trimEnd()
  const line = message.match(/^(?:Error: )?Parse error on line (\d+):/)
  let hint = ''
  if (line) hint = `请检查第 ${line[1]} 行附近的 Mermaid 语法。`
  else if (/^(?:Error: )?No diagram type detected/.test(message)) hint = '未识别图表类型，请检查开头的声明。'
  else if (/^(?:Error: )?Mermaid input exceeds the 20000 character limit/.test(message)) {
    hint = '请把图表源码缩短到 20,000 个字符以内。'
  }
  const text = hint ? `${message}\n${hint}` : message
  return text.length <= 2048 ? text : text.slice(0, 2047) + '…'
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
  // 宿主可在 provider.plugin 或设置键中附加 @skills-dir、@marketplace 来源。
  const row = (await $.config.list())
    .find(item => item.provider.plugin.split('@')[0] === $.plugin.name && item.key.endsWith('.showSource'))
  if (!row) throw new Error('找不到 showSource 设置')
  if (!value) return `源码显示 · ${row.value ? 'on' : 'off'}`
  const { deny, value: saved } = await $.config.set({ key: row.key, value: value === 'on' })
  if (deny) throw new Error(deny)
  if (saved !== (value === 'on')) throw new Error('宿主未应用所选的源码显示设置')
  return `源码显示 · ${value}`
}

async function viewCommand($, mode) {
  if (mode === 'refresh') {
    if (active.error) throw new Error(active.error)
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
      '/pele source on|off 显示或隐藏图上方的 Mermaid 源码',
      `/pele view readable|fit 纵向滚动或适应一屏（当前 ${session.view}） · /pele view refresh 刷新当前配色的图片`,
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
  const job = { theme: theme.key }
  pending.set(key, job)
  const needed = () => session.pending === pending && pending.get(key) === job && active.key === theme.key
  job.promise = limited(async () => {
    try {
      if (!needed()) return
      const diagram = await runRenderer($, theme.args, source, needed)
      if (needed()) return remember(key, { theme, source, diagram })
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
    return entry.diagram
  }
  throw new Error('原会话已结束')
}

function imageSize(width, height, viewport) {
  // 以 8 × 16 像素的字符格估算尺寸，为消息缩进和链接留出空间。
  const maxCols = Math.max(1, Math.min(255, (viewport?.columns ?? 80) - 6))
  const maxRows = session.view === 'readable' ? 255 : Math.max(1, Math.min(255, (viewport?.rows ?? 30) - 6))
  const scale = Math.min(1, maxCols * 8 / width, maxRows * 16 / height)
  return {
    columns: Math.max(1, Math.round(width * scale / 8)),
    rows: Math.max(1, Math.round(height * scale / 16)),
  }
}

export function register(on, options) {
  const { showSource } = options

  on('session.start', async ($, e, next) => {
    if (e.surface === 'terminal') {
      session = newSession()
      try {
        active = selection(settings(await $.store.get(storeKey)))
        if ((await $.state.get(viewState)).value === 'readable') session.view = 'readable'
      } catch (error) {
        active = { error: errorText(error) }
      }
      await $.command.register({
        name: 'pele', description: '设置 Mermaid 主题、源码和视图，刷新图片',
        argumentHint: '[名称 | load 路径.json | remove 名称 | source on|off | view readable|fit|refresh]',
      })
    }
    return next(e)
  })

  on('session.end', async ($, e, next) => {
    // /clear 和窗口内恢复其他会话不会再次触发 session.start。
    session = newSession()
    if (e.reason === 'clear' || e.reason === 'resume') await $.state.set(viewState, 'fit')
    return next(e)
  })

  on('command.run', { command: 'pele' }, async ($, e) => {
    if (changing) return { text: '主题操作进行中，请稍后重试', isTextDisplayOnly: true }
    changing = true
    const args = e.args.trim()
    const source = args.match(/^source(?:\s+(on|off))?$/)
    const view = args.match(/^view\s+(.+)$/)
    try {
      const text = source ? await sourceCommand($, source[1])
        : view ? await viewCommand($, view[1]) : await themeCommand($, args)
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
      const { png, width, height, type, url, pngUrl, warning } = await renderDiagram($, source)
      const size = imageSize(width, height, e.viewport)
      return Box({
        flexDirection: 'column',
        children: [
          // 源码由 Claude Code 原样绘制，终端选择复制时与普通代码块一致。
          ...(showSource ? [await next(e)] : []),
          ...(warning ? [Text({ color: 'yellow', children: [`Pele · ${plainText(warning)}`] })] : []),
          Image({
            source: { png },
            alt: `Mermaid · ${type}`,
            ...size,
          }),
          Text({ children: [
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
