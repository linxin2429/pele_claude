const darkThemes = ['github', 'gruvbox', 'tokyo', 'nord', 'flexoki']
const builtins = ['native', 'flexoki-light', ...darkThemes]
const initial = { current: 'light', custom: [] }
const storeKey = 'themes'
// 同时运行的渲染进程上限。单图峰值约 57 MiB，多图同时出现时排队。
const maxRenders = 4
let active = selection(initial)
let changing = false
let running = 0
const waiting = []

// 旧版允许自定义主题使用新内置名。保留它的配色和选中状态，不覆盖已有快照。
function settings({ current, custom } = initial) {
  const names = new Set(custom.map(item => item.name))
  const themes = custom.map(item => {
    if (!builtins.includes(item.name)) return item
    let name = `${item.name}-custom`
    for (let i = 2; names.has(name); i++) name = `${item.name}-custom-${i}`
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
  return { name: current, args, diagrams: new Map() }
}

function errorText(error) {
  return String(error.message ?? error).replace(/[\x00-\x1f\x7f-\x9f]+/g, ' ').slice(0, 600)
}

async function limited(task) {
  while (running >= maxRenders) await new Promise(resolve => waiting.push(resolve))
  running++
  try {
    return await task()
  } finally {
    running--
    waiting.shift()?.()
  }
}

// Windows 不能执行 bin/pele-render 这个 sh 脚本，直接运行对应的 exe。
async function rendererPath($) {
  const { platform } = await $.session.info()
  return platform === 'windows'
    ? `${$.plugin.root}/bin/pele-render-Windows-x86_64.exe`
    : `${$.plugin.root}/bin/pele-render`
}

async function runRenderer($, args, source) {
  const result = await $.process.run(
    [await rendererPath($), ...args],
    { stdin: source, timeoutMs: 10000 },
  )
  if (result.exitCode !== 0) {
    const error = new Error(result.stderr.trim() || `pele-render 退出码 ${result.exitCode}`)
    // 退出码 2 表示失败由图本身决定，同一主题下重试结果相同。
    error.isDiagramError = result.exitCode === 2
    throw error
  }
  if (result.isStdoutTruncated) throw new Error('渲染结果超出 Claude Code 进程输出限制')
  return JSON.parse(result.stdout)
}

async function sourceCommand($, value) {
  const row = (await $.config.list())
    .find(item => item.provider.plugin === $.plugin.name && item.key.endsWith('.showSource'))
  if (!row) throw new Error('找不到 showSource 设置')
  if (!value) return `源码显示 · ${row.value ? 'on' : 'off'}`
  const { deny } = await $.config.set({ key: row.key, value: value === 'on' })
  if (deny) throw new Error(deny)
  return `源码显示 · ${value}`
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
  if (affectsSession && JSON.stringify(active.args) !== JSON.stringify(selected.args)) {
    active = selected
    $.ui.invalidate('ui.render')
  }
  return remove ? `已移除 ${remove[1]}，本会话 · ${active.name}` : `Pele · ${current}`
}

function remember(theme, source, $) {
  const cache = theme.diagrams
  const pending = limited(() => runRenderer($, theme.args, source))
  if (cache.size >= 8) cache.delete(cache.keys().next().value)
  cache.set(source, pending)
  // 运行环境的失败可以重试，不留在缓存中。
  pending.catch(error => {
    if (!error.isDiagramError && cache.get(source) === pending) cache.delete(source)
  })
  return pending
}

async function renderDiagram($, source) {
  // 缓存进行中的请求，同一主题下同一张图只渲染一次。切换主题时替换整个缓存，
  // 旧请求晚到时只使用当前主题的结果。
  for (;;) {
    const theme = active
    if (theme.error) throw new Error(theme.error)
    const pending = theme.diagrams.get(source) ?? remember(theme, source, $)
    try {
      const diagram = await pending
      if (theme === active) return diagram
    } catch (error) {
      if (theme === active) throw error
    }
  }
}

function imageSize(width, height, viewport) {
  // 以 8 × 16 像素的字符格估算尺寸，为消息缩进和链接留出空间。
  const maxCols = Math.max(1, Math.min(255, (viewport?.columns ?? 80) - 6))
  const maxRows = Math.max(1, Math.min(255, (viewport?.rows ?? 30) - 6))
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
      try {
        active = selection(settings(await $.store.get(storeKey)))
      } catch (error) {
        active = { error: errorText(error) }
      }
      await $.command.register({
        name: 'pele', description: '查看、切换或导入 Mermaid 图表主题，开关源码显示',
        argumentHint: '[名称 | load 路径.json | remove 名称 | source on|off]',
      })
    }
    return next(e)
  })

  on('command.run', { command: 'pele' }, async ($, e) => {
    if (changing) return { text: '主题操作进行中，请稍后重试', isTextDisplayOnly: true }
    changing = true
    const args = e.args.trim()
    const source = args.match(/^source(?:\s+(on|off))?$/)
    try {
      const text = source ? await sourceCommand($, source[1]) : await themeCommand($, args)
      return { text, isTextDisplayOnly: true }
    } catch (error) {
      return { text: `Pele 操作失败 · ${errorText(error)}`, isTextDisplayOnly: true }
    } finally {
      changing = false
    }
  })

  on('ui.render', { component: 'CodeBlock', props: { language: 'mermaid' } }, async ($, e, next) => {
    const { isClosed, source } = e.props
    if (!isClosed) return next(e)

    const { Box, Image, Link, Text } = $.ui.resolve(e)
    try {
      const { png, width, height, type, url, pngUrl, warning } = await renderDiagram($, source)
      return Box({
        flexDirection: 'column',
        children: [
          // 源码由 Claude Code 原样绘制，终端选择复制时与普通代码块一致。
          ...(showSource ? [await next(e)] : []),
          ...(warning ? [Text({ color: 'yellow', children: [`Pele · ${warning}`] })] : []),
          Image({
            source: { png },
            alt: `Mermaid · ${type}`,
            ...imageSize(width, height, e.viewport),
          }),
          Link({ href: url }),
          Link({ href: pngUrl }),
        ],
      })
    } catch (error) {
      const message = errorText(error)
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
