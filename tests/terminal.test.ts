import { expect, test as base } from 'claude-code/testing'

type Body = Parameters<typeof base>[1]
type Options = { options: Record<string, boolean> }

// 默认在 Linux 会话中运行，渲染器路径取决于 $.session.info().platform。
function test(name: string, ...rest: [Body] | [Options, Body]) {
  const body = rest.pop() as Body
  const withPlatform: Body = ($, on) => {
    on('session.info', () => ({ value: { platform: 'linux' } }))
    return body($, on)
  }
  return rest.length ? base(name, rest[0] as Options, withPlatform) : base(name, withPlatform)
}

const block = {
  plugin: 'pele-mermaid',
  component: 'CodeBlock',
  surface: 'terminal',
  viewport: { columns: 80, rows: 30 },
  props: { language: 'mermaid', isClosed: true, source: 'flowchart LR\n  A --> B' },
} as const

const complete = { isStdoutTruncated: false, isStderrTruncated: false }
const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMBAATXAp0AAAAASUVORK5CYII='
const diagram = (name: string, extra: object = {}) => ({
  value: { ...complete, exitCode: 0, stderr: '', stdout: JSON.stringify({
    png, type: 'flowchart', width: 640, height: 320, url: `file:///tmp/${name}/diagram.svg`,
    pngUrl: `file:///tmp/${name}/diagram.png`, svgSha256: 'a'.repeat(64),
    pngSha256: 'b'.repeat(64), warning: null, ...extra,
  }) },
})
const failure = (exitCode: number, stderr: string) =>
  ({ value: { ...complete, exitCode, stderr, stdout: '' } })

test('只把闭合的 Mermaid 源码传给渲染器，重排时复用结果', async ($, on) => {
  const calls: string[] = []
  on('process.run', (_, e) => {
    expect(e.argv.length).toBe(1)
    expect(e.argv[0]).toMatch(/\/bin\/pele-render$/)
    if (e.init?.stdin === undefined) throw new Error('缺少 Mermaid 源码')
    calls.push(e.init.stdin)
    return diagram('pele-test')
  })
  for (const columns of [80, 40]) {
    const ui = await $.ui.mount({ ...block, viewport: { columns, rows: 30 } })
    const picture = await ui.find({ type: 'Image' })
    expect(picture?.props.columns).toBe(columns - 6)
    expect(picture?.props.source).toEqual({ png })
    const links = (await ui.findAll({ type: 'Link' })).map(link => link.props.href)
    expect(links).toEqual(['file:///tmp/pele-test/diagram.svg', 'file:///tmp/pele-test/diagram.png'])
    expect(await ui.find({ type: 'Text', text: /Pele ·/ })).toBeUndefined()
    // 默认同时保留 Claude Code 原样绘制的 Mermaid 代码块。
    expect(await ui.keepsBeneath()).toBe(true)
    await ui.unmount()
  }
  expect(calls).toEqual([block.props.source])
})

test('关闭 showSource 后只显示渲染图和链接', { options: { showSource: false } }, async ($, on) => {
  on('process.run', () => diagram('light'))
  const ui = await $.ui.mount(block)
  expect((await ui.find({ type: 'Image' }))?.props.source).toEqual({ png })
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/light/diagram.svg')
  expect(await ui.keepsBeneath()).toBe(false)
  await ui.unmount()
})

test('两种视口下的横向缩略图、纵向可读图与 Image 尺寸边界', async ($, on) => {
  const shapes: Record<string, number[]> = {
    wide: [1448, 64], tall: [116, 928], small: [64, 32], long: [116, 24544], square: [9000, 9000],
  }
  let calls = 0
  on('process.run', (_, e) => {
    calls++
    const source = e.init?.stdin ?? ''
    const [width, height] = shapes[source]
    return diagram(source, { width, height })
  })
  const run = (mode: string) => $.command.run({ command: 'pele', args: 'view ' + mode })
  const check = async (source: string, columns: number, rows: number, size: number[]) => {
    const ui = await $.ui.mount({ ...block, viewport: { columns, rows }, props: { ...block.props, source } })
    const image = await ui.find({ type: 'Image' })
    expect([image?.props.columns, image?.props.rows]).toEqual(size)
    expect(image?.props.alt).toBe('Mermaid · flowchart')
    const links = await ui.findAll({ type: 'Link' })
    expect(links.map(link => link.props.href)).toEqual([
      `file:///tmp/${source}/diagram.svg`, `file:///tmp/${source}/diagram.png`,
    ])
    expect(links[0].props.label).toMatch(/查看原图.*SVG/)
    expect(links[1].props.label).toBe('PNG')
    await ui.unmount()
  }
  await check('wide', 80, 30, [74, 2])
  await check('wide', 120, 40, [114, 3])
  await check('tall', 80, 30, [6, 24])
  await check('tall', 120, 40, [9, 34])
  expect((await run('readable')).text).toMatch(/readable/)
  await check('wide', 80, 30, [74, 2])
  await check('tall', 80, 30, [15, 58])
  await check('tall', 120, 40, [15, 58])
  await check('tall', 4, 5, [1, 4])
  await check('long', 120, 40, [2, 255])
  await check('square', 640, 640, [255, 128])
  await check('small', 120, 40, [8, 2])
  expect((await run('fit')).text).toMatch(/fit/)
  await check('tall', 80, 30, [6, 24])
  await check('small', 3, 2, [1, 1])
  expect(calls).toBe(5)
})

test('刷新只使当前配色失效，按需更新缺字提示、PNG 和链接，环境错误可重试', async ($, on) => {
  let calls = 0
  const nextPng = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='
  on('store.get', () => ({ value: undefined, version: 0 }))
  on('store.set', () => ({ value: { isSet: true, version: 1 } }))
  on('process.run', (_, e) => {
    calls++
    if (e.argv[2] === 'nord') return diagram('nord')
    if (calls === 1) return diagram('missing', { warning: '缺少中文字体' })
    if (calls === 4) return failure(1, '磁盘只读')
    return diagram('new', { png: nextPng })
  })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  const ui = await $.ui.mount(block)
  expect(await ui.find({ type: 'Text', text: /缺少中文字体/ })).toBeDefined()
  await run('nord')
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/nord/diagram.svg')
  await run('native')
  expect((await ui.find({ type: 'Image' }))?.props.source).toEqual({ png })
  expect((await run('view refresh')).text).toMatch(/刷新/)
  expect((await ui.find({ type: 'Image' }))?.props.source).toEqual({ png: nextPng })
  expect(await ui.find({ type: 'Text', text: /缺少中文字体/ })).toBeUndefined()
  expect((await ui.findAll({ type: 'Link' })).map(link => link.props.href))
    .toEqual(['file:///tmp/new/diagram.svg', 'file:///tmp/new/diagram.png'])
  await run('nord')
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/nord/diagram.svg')
  expect(calls).toBe(3)
  await run('native')
  await run('view refresh')
  expect(await ui.find({ type: 'Text', text: /磁盘只读/ })).toBeDefined()
  expect(await ui.keepsBeneath()).toBe(true)
  await ui.unmount()
  const retry = await $.ui.mount(block)
  expect((await retry.find({ type: 'Image' }))?.props.source).toEqual({ png: nextPng })
  await retry.unmount()
  expect(calls).toBe(5)
  await run('view refresh')
  expect(calls).toBe(5)
})

test('刷新后旧请求晚到不能替换新图', async ($, on) => {
  let ready!: () => void
  const started = new Promise<void>(resolve => { ready = resolve })
  let release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  let calls = 0
  on('process.run', async () => {
    if (++calls === 1) {
      ready()
      await gate
      return diagram('old')
    }
    return diagram('fresh')
  })
  const late = $.ui.mount(block)
  await started
  try {
    const answer = await $.command.run({ command: 'pele', args: 'view refresh' })
    expect(answer.text).toMatch(/刷新/)
    const fresh = await $.ui.mount({ ...block, viewport: { columns: 120, rows: 40 } })
    expect((await fresh.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/fresh/diagram.svg')
    await fresh.unmount()
  } finally {
    release()
  }
  const ui = await late
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/fresh/diagram.svg')
  await ui.unmount()
  expect(calls).toBe(2)
})

test('会话视图经插件重载保留，清空对话后恢复 fit', async ($, on) => {
  on('session.start', () => ({ cwd: '/work' }))
  on('session.end', (_, e) => ({ sessionId: e.sessionId }))
  on('command.register', () => ({ value: undefined }))
  on('store.get', (_, e) => ({ value: undefined, ...(e.isVersioned ? { version: 0 } : {}) }))
  const start = () => $.session.start({ surface: 'terminal', isInteractive: true, cwd: '/work' })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  await start()
  expect((await run('view readable')).text).toMatch(/readable/)
  await start()
  expect((await run('')).text).toMatch(/当前 readable/)
  await $.session.end({ reason: 'clear', sessionId: 'old', resume: { id: 'old' } })
  expect((await run('')).text).toMatch(/当前 fit/)
})

test('图号按首次请求分配，逆序完成、重排和换色后仍能按号搜索和保存', async ($, on) => {
  const order = 'flowchart TD\r\n  A[客户 订单] --> B[提交]  \r\n'
  const stock = 'sequenceDiagram\n  用户->>商家: 库存'
  const saves: unknown[] = []
  let ready!: () => void
  let finish!: () => void
  const started = new Promise<void>(resolve => { ready = resolve })
  const pending = new Promise<void>(resolve => { finish = resolve })
  let renders = 0
  on('store.get', () => ({ value: undefined, version: 0 }))
  on('store.set', () => ({ value: { isSet: true, version: 1 } }))
  on('process.run', async (_, e) => {
    if (e.argv[1] === '--save') {
      saves.push([e.argv.slice(1), JSON.parse(e.init?.stdin ?? '')])
      return { value: { ...complete, exitCode: 0, stderr: '', stdout: JSON.stringify({ path: e.argv[2] }) } }
    }
    renders++
    if (e.init?.stdin === order && e.argv.length === 1) {
      ready()
      await pending
    }
    if (e.init?.stdin === stock) return diagram('stock', { type: 'sequence' })
    return diagram(e.argv[2] ?? 'order')
  })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  const draw = (source: string, columns = 80) =>
    $.ui.mount({ ...block, viewport: { columns, rows: 40 }, props: { ...block.props, source } })
  const first = draw(order)
  await started
  const second = await draw(stock)
  const ambiguous = await run('save 抢先完成.svg')
  finish()
  const late = await first
  expect(ambiguous.text).toMatch(/正在渲染/)
  expect(await late.find({ type: 'Text', text: /图 1/ })).toBeDefined()
  expect(await second.find({ type: 'Text', text: /图 2/ })).toBeDefined()
  await late.unmount()
  await second.unmount()
  const resize = await draw(order, 120)
  expect(await resize.find({ type: 'Text', text: /图 1/ })).toBeDefined()
  await resize.unmount()
  await run('github')
  const changed = await draw(order)
  expect(await changed.find({ type: 'Text', text: /图 3/ })).toBeDefined()
  await changed.unmount()
  const list = await run('history list')
  expect(list.isTextDisplayOnly).toBe(true)
  expect(list.text).toMatch(/图 1.*flowchart.*native.*客户 订单.*\n图 2.*sequence.*native.*库存.*\n图 3.*flowchart.*github.*客户 订单/)
  const found = await run('history find 客户 订单')
  expect(found.text).toMatch(/图 1.*\n图 3/)
  expect(found.text).not.toMatch(/库存/)
  expect((await run('history find 无结果')).text).toMatch(/未找到/)
  expect((await run('save 图示.svg')).text).toMatch(/图 1.*图 2.*图 3/)
  expect((await run('save 99 不存在.svg')).text).toMatch(/失效/)
  expect((await run('save -1 other.svg')).text).toMatch(/正整数/)
  expect((await run('save 2 bad.txt')).text).toMatch(/\.svg.*\.png.*\.mmd/)
  expect(saves).toHaveLength(0)
  for (const args of ['1 docs/系统 架构.svg', '2 库 存.png', '3 /tmp/订单.svg', '1 客户 原文.mmd']) {
    const saved = await run('save ' + args)
    expect(saved.text).toMatch(/已保存/)
    expect(saved.isTextDisplayOnly).toBe(true)
  }
  expect(saves).toEqual([
    [['--save', 'docs/系统 架构.svg'], { url: 'file:///tmp/order/diagram.svg', sha256: 'a'.repeat(64) }],
    [['--save', '库 存.png'], { url: 'file:///tmp/stock/diagram.png', sha256: 'b'.repeat(64) }],
    [['--save', '/tmp/订单.svg'], { url: 'file:///tmp/github/diagram.svg', sha256: 'a'.repeat(64) }],
    [['--save', '客户 原文.mmd'], { source: order }],
  ])
  expect(renders).toBe(3)
})

test('只有成功且未淘汰的图可用，唯一目标可简写，失败不改存或重画', async ($, on) => {
  const saved: string[] = []
  let renders = 0
  on('session.end', (_, e) => ({ sessionId: e.sessionId }))
  on('process.run', (_, e) => {
    if (e.argv[1] === '--save') {
      saved.push(e.argv[2])
      if (e.argv[2].endsWith('.png')) return failure(1, '图片已失效')
      return { value: { ...complete, exitCode: 0, stderr: '', stdout: JSON.stringify({ path: e.argv[2] }) } }
    }
    renders++
    return e.init?.stdin === 'bad' ? failure(2, 'syntax') : diagram('one')
  })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  const draw = async (source: string) => {
    const ui = await $.ui.mount({ ...block, props: { ...block.props, source } })
    await ui.unmount()
  }
  expect((await run('history list')).text).toMatch(/暂无/)
  await draw('flowchart TD\n A[第一张]')
  await draw('bad')
  expect((await run('save 唯一目标.png')).text).toMatch(/图片已失效/)
  expect((await run('save 中文 路径.mmd')).text).toMatch(/已保存/)
  expect(renders).toBe(2)
  for (let i = 0; i < 31; i++) await draw(`graph LR\n A-->B${i}`)
  expect((await run('history list')).text).not.toMatch(/第一张|syntax/)
  expect((await run('save 1 old.mmd')).text).toMatch(/失效/)
  await draw('flowchart TD\n A[第一张]')
  expect((await run('history find 第一张')).text).not.toMatch(/图 1\b/)
  await $.session.end({ reason: 'clear', sessionId: 'old', resume: { id: 'old' } })
  expect((await run('history list')).text).toMatch(/暂无/)
  expect((await run('save 隔离.svg')).text).toMatch(/暂无/)
  expect(saved).toEqual(['唯一目标.png', '中文 路径.mmd'])
})

test('插件热重载不能把上一轮图号交给另一张图', async ($, on) => {
  on('session.start', () => ({ cwd: '/work' }))
  on('command.register', () => ({ value: undefined }))
  on('store.get', () => ({ value: undefined }))
  const started = () => $.session.start({ surface: 'terminal', isInteractive: true, cwd: '/work' })
  let renders = 0
  on('process.run', () => diagram(String(++renders)))
  const draw = async (source: string) => {
    const ui = await $.ui.mount({ ...block, props: { ...block.props, source } })
    await ui.unmount()
  }
  await started()
  await draw('graph LR\n A-->B')
  await started()
  await draw('graph LR\n X-->Y')
  const saved = await $.command.run({ command: 'pele', args: 'save 1 wrong.mmd' })
  expect(saved.text).toMatch(/失效/)
  expect(renders).toBe(2)
})

test('恢复主题、切换、导入路径含空格的主题和移除，原图按主题重绘', async ($, on) => {
  let saved: unknown = { current: 'nord', custom: [] }
  let version = 3
  const ocean = { name: 'ocean', base: 'github', colors: { '--pele-bg': '#102434' } }
  const calls: string[][] = []
  let command = ''
  on('session.start', () => ({ cwd: '/work' }))
  on('command.register', (_, e) => {
    command = e.name
    return { value: undefined }
  })
  on('store.get', (_, e) => ({ value: saved, ...(e.isVersioned ? { version } : {}) }))
  on('store.set', (_, e) => {
    expect(e.ifVersion).toBe(version)
    saved = e.value
    return { value: { isSet: true, version: ++version } }
  })
  on('process.run', (_, e) => {
    const args = e.argv.slice(1)
    calls.push(args)
    if (args[0] === '--load-theme') {
      return { value: { ...complete, exitCode: 0, stderr: '', stdout: JSON.stringify(ocean) } }
    }
    expect(e.init?.stdin).toBe(block.props.source)
    return diagram(args[0] === '--theme-json' ? JSON.parse(args[1]).name : args[1] ?? 'light')
  })
  await $.session.start({ surface: 'terminal', isInteractive: true, cwd: '/work' })
  expect(command).toBe('pele')
  const run = (args: string) => $.command.run({ command, args })
  const menu = await run('')
  expect(menu.isTextDisplayOnly).toBe(true)
  expect(menu.text).toMatch(/nord.*\n.*nord.*\n.*native.*light.*flexoki-light.*\n.*github.*gruvbox.*tokyo.*nord.*flexoki/)
  const ui = await $.ui.mount(block)
  const url = async () => (await ui.find({ type: 'Link' }))?.props.href
  expect(await url()).toBe('file:///tmp/nord/diagram.svg')
  expect((await run('tokyo')).text).toBe('Pele · tokyo')
  expect(await url()).toBe('file:///tmp/tokyo/diagram.svg')
  expect((await run('load ./ocean blue.json')).text).toBe('Pele · ocean')
  expect(await url()).toBe('file:///tmp/ocean/diagram.svg')
  expect(saved).toEqual({ current: 'ocean', custom: [ocean] })
  const firstOcean = JSON.stringify(ocean)
  ocean.colors['--pele-bg'] = '#010203'
  expect((await run('load ./ocean blue.json')).text).toBe('Pele · ocean')
  expect(await url()).toBe('file:///tmp/ocean/diagram.svg')
  expect(saved).toEqual({ current: 'ocean', custom: [ocean] })
  expect((await run('remove ocean')).text).toMatch(/已移除/)
  expect(saved).toEqual({ current: 'light', custom: [] })
  expect(await url()).toBe('file:///tmp/light/diagram.svg')
  expect(calls).toEqual([
    ['--theme', 'nord'], ['--theme', 'tokyo'], ['--load-theme', './ocean blue.json'],
    ['--theme-json', firstOcean], ['--load-theme', './ocean blue.json'],
    ['--theme-json', JSON.stringify(ocean)], [],
  ])
  await ui.unmount()
})

test('恢复旧 light、切换暖白和原生，同一配色的别名不引发重复渲染', async ($, on) => {
  let saved: unknown = { current: 'light', custom: [] }
  let version = 1
  const calls: string[][] = []
  on('session.start', () => ({ cwd: '/work' }))
  on('command.register', () => ({ value: undefined }))
  on('store.get', (_, e) => ({ value: saved, ...(e.isVersioned ? { version } : {}) }))
  on('store.set', (_, e) => {
    expect(e.ifVersion).toBe(version)
    saved = e.value
    return { value: { isSet: true, version: ++version } }
  })
  on('process.run', (_, e) => {
    calls.push(e.argv.slice(1))
    return diagram(e.argv[2] ?? 'native')
  })
  await $.session.start({ surface: 'terminal', isInteractive: true, cwd: '/work' })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  expect((await run('')).text).toMatch(/本会话 · native\n新会话 · native/)
  const ui = await $.ui.mount(block)
  const url = async () => (await ui.find({ type: 'Link' }))?.props.href
  expect(await url()).toBe('file:///tmp/native/diagram.svg')
  expect((await run('flexoki-light')).text).toBe('Pele · flexoki-light')
  expect(await url()).toBe('file:///tmp/flexoki-light/diagram.svg')
  expect(saved).toEqual({ current: 'flexoki-light', custom: [] })
  for (const alias of ['native', 'light']) {
    expect((await run(alias)).text).toBe('Pele · native')
    expect(await url()).toBe('file:///tmp/native/diagram.svg')
  }
  expect(saved).toEqual({ current: 'native', custom: [] })
  expect(calls).toEqual([[], ['--theme', 'flexoki-light']])
  await ui.unmount()
})

test('旧自定义主题同名时保留选中项和颜色，列出主题不改写存储', async ($, on) => {
  const custom = ['native', 'native-custom', 'flexoki-light'].map((name, i) =>
    ({ name, base: 'light', colors: { '--pele-bg': ['#abcdef', '#ffffff', '#123456'][i] } }))
  let saved: unknown = { current: 'native', custom }
  on('session.start', () => ({ cwd: '/work' }))
  on('command.register', () => ({ value: undefined }))
  on('store.get', (_, e) => ({ value: saved, ...(e.isVersioned ? { version: 1 } : {}) }))
  on('store.set', (_, e) => {
    saved = e.value
    return { value: { isSet: true, version: 2 } }
  })
  on('process.run', (_, e) => {
    if (e.argv.length === 1) return diagram('native')
    const theme = JSON.parse(e.argv[2])
    expect(theme.colors['--pele-bg']).toBe('#abcdef')
    return diagram(theme.name)
  })
  await $.session.start({ surface: 'terminal', isInteractive: true, cwd: '/work' })
  const menu = await $.command.run({ command: 'pele', args: 'list' })
  expect(menu.text).toMatch(/本会话 · native-custom-2/)
  expect(menu.text).toMatch(/自定义 · native-custom-2  native-custom  flexoki-light-custom/)
  expect(saved).toEqual({ current: 'native', custom })
  const ui = await $.ui.mount(block)
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/native-custom-2/diagram.svg')
  await $.command.run({ command: 'pele', args: 'native' })
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/native/diagram.svg')
  expect(saved).toEqual({ current: 'native', custom: [
    { ...custom[0], name: 'native-custom-2' }, custom[1], { ...custom[2], name: 'flexoki-light-custom' },
  ] })
  await ui.unmount()
})

test('迁移与 source 冲突的旧快照，保留颜色、重名后缀和版本检查', async ($, on) => {
  const custom = ['source', 'source-custom', 'view', 'save', 'history', 'cache', 'auto'].map((name, i) =>
    ({ name, base: 'github', colors: { '--pele-bg': i ? '#eeeeee' : '#123456' } }))
  const migrated = { ...custom[0], name: 'source-custom-2' }
  let saved: unknown = { current: 'source', custom }
  let version = 7
  let writes = 0
  const seen: unknown[] = []
  on('session.start', () => ({ cwd: '/work' }))
  on('command.register', () => ({ value: undefined }))
  on('store.get', (_, e) => ({ value: saved, ...(e.isVersioned ? { version } : {}) }))
  on('store.set', (_, e) => {
    expect(e.ifVersion).toBe(version)
    if (++writes === 1) return { value: { isSet: false, version: ++version } }
    saved = e.value
    return { value: { isSet: true, version: ++version } }
  })
  on('config.list', () => ({ value: [{
    key: 'pele-mermaid@skills-dir.showSource', value: true,
    provider: { plugin: 'pele-mermaid', tier: 'user' },
  }] }))
  on('process.run', (_, e) => {
    if (e.argv[1] === '--load-theme') {
      return { value: { ...complete, exitCode: 0, stderr: '', stdout: JSON.stringify(migrated) } }
    }
    if (e.argv.length === 1) return diagram('native')
    const theme = JSON.parse(e.argv[2])
    seen.push(theme)
    return diagram(theme.name)
  })
  const start = () => $.session.start({ surface: 'terminal', isInteractive: true, cwd: '/work' })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  await start()
  expect((await run('list')).text).toMatch(/本会话 · source-custom-2\n新会话 · source-custom-2/)
  expect((await run('source')).text).toBe('源码显示 · on')
  const ui = await $.ui.mount(block)
  expect(seen).toEqual([migrated])
  await ui.unmount()
  expect(writes).toBe(0)
  expect((await run(migrated.name)).text).toMatch(/其他会话/)
  expect(saved).toEqual({ current: 'source', custom })
  expect((await run(migrated.name)).text).toBe('Pele · source-custom-2')
  expect(saved).toEqual({ current: migrated.name, custom: [migrated, ...custom.slice(1)] })
  await start()
  expect((await run('')).text).toMatch(/本会话 · source-custom-2/)
  expect((await run('remove source-custom-2')).text).toMatch(/已移除.*native/)
  expect((await run('load renamed.json')).text).toBe('Pele · source-custom-2')
  for (const { name } of custom.slice(2)) {
    expect((await run(name)).text).toBe(`Pele · ${name}`)
  }
})

test('导入失败、存储拒绝或版本冲突时保留原主题并允许重试', async ($, on) => {
  let writes = 0
  on('store.get', () => ({ value: undefined, version: 0 }))
  on('store.set', (_, e) => {
    expect(e.ifVersion).toBe(0)
    writes++
    if (writes === 1) return { deny: 'disk full' }
    return { value: { isSet: writes === 3, version: 1 } }
  })
  on('process.run', (_, e) => {
    if (e.argv[1] === '--load-theme') {
      return { value: { ...complete, exitCode: 1, stderr: '主题 JSON 格式错误', stdout: '' } }
    }
    return diagram(e.argv[2] ?? 'light')
  })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  expect((await run('load bad.json')).text).toMatch(/JSON 格式错误/)
  expect((await run('foo')).text).toMatch(/未知主题/)
  expect(writes).toBe(0)
  expect((await run('github')).text).toMatch(/disk full/)
  expect((await run('github')).text).toMatch(/其他会话/)
  const ui = await $.ui.mount(block)
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/light/diagram.svg')
  expect((await run('github')).text).toBe('Pele · github')
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/github/diagram.svg')
  await ui.unmount()
})

test('切换前发出的渲染晚于新主题返回时不覆盖当前缓存', async ($, on) => {
  let start!: () => void
  let finish!: () => void
  const started = new Promise<void>(resolve => { start = resolve })
  const pending = new Promise<void>(resolve => { finish = resolve })
  on('store.get', () => ({ value: undefined, version: 0 }))
  on('store.set', () => ({ value: { isSet: true, version: 1 } }))
  on('process.run', async (_, e) => {
    if (e.argv.length === 1) {
      start()
      await pending
      return diagram('light')
    }
    return diagram(e.argv[2])
  })
  const first = $.ui.mount(block)
  await started
  try {
    const answer = await $.command.run({ command: 'pele', args: 'gruvbox' })
    expect(answer.text).toBe('Pele · gruvbox')
    const second = await $.ui.mount({ ...block, viewport: { columns: 90, rows: 30 } })
    expect((await second.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/gruvbox/diagram.svg')
    await second.unmount()
  } finally {
    finish()
  }
  const late = await first
  expect((await late.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/gruvbox/diagram.svg')
  await late.unmount()
  const last = await $.ui.mount(block)
  expect((await last.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/gruvbox/diagram.svg')
  await last.unmount()
})

test('普通代码、未闭合围栏及原始消息由 Claude Code 处理', async ($, on) => {
  let calls = 0
  on('process.run', () => {
    calls++
    throw new Error('不应运行渲染器')
  })
  for (const props of [
    { ...block.props, language: 'typescript' },
    { ...block.props, source: '', isClosed: false },
  ]) {
    const ui = await $.ui.mount({ ...block, props })
    expect(await ui.keepsBeneath()).toBe(true)
    await ui.unmount()
  }
  const message = await $.ui.mount({
    ...block, component: 'AssistantMessage',
    props: { text: '示例\n```mermaid\nflowchart LR\n A-->B\n```', isFirstOfReply: true },
  })
  expect(await message.keepsBeneath()).toBe(true)
  expect(calls).toBe(0)
  await message.unmount()
})

test('失败时保留源码和原始错误', async ($, on) => {
  on('process.run', () => ({
    value: { ...complete, exitCode: 1, stderr: 'Parse error on line 2', stdout: '' },
  }))
  const ui = await $.ui.mount({ ...block, props: { ...block.props, source: 'flowchart TD\n A[' } })
  expect(await ui.find({ type: 'Text', text: /Parse error on line 2/ })).toBeDefined()
  expect(await ui.keepsBeneath()).toBe(true)
  expect(await ui.find({ type: 'Image' })).toBeUndefined()
  await ui.unmount()
})

test('渲染诊断保留行号、中文、缩进和指示符，去掉控制字符并限制长度',
  { options: { showSource: false } }, async ($, on) => {
  const errors = [
    'Error: Parse error on line 2:\r\n A[\r\n---^\r\nExpecting \'SQE\', got \'$end\'\n',
    'Error: No diagram type detected for the given text.\n',
    '\x1b[31m意外错误\x1b[0m\x00\x07\x9b\u202e\n   缩进保留\n' + '长'.repeat(8000),
    'process timed out after 10000 ms',
  ]
  on('process.run', (_, e) => failure(2, errors[Number(e.init?.stdin)]))
  for (const index of [0, 1, 2, 3]) {
    const ui = await $.ui.mount({ ...block, props: { ...block.props, source: String(index) } })
    expect(await ui.keepsBeneath()).toBe(true)
    const text = (await ui.find({ type: 'Text', text: /Pele 渲染失败/ }))?.text ?? ''
    if (index === 0) {
      expect(text).toMatch(/Parse error on line 2:\n A\[\n---\^\nExpecting 'SQE', got '\$end'/)
      expect(text).toMatch(/第 2 行/)
    } else {
      expect(text).not.toMatch(/第 \d+ [行列]/)
    }
    if (index === 1) expect(text).toMatch(/No diagram type detected.*\n.*图表类型/)
    if (index === 2) {
      expect(text).toMatch(/意外错误\n   缩进保留/)
      expect(text).not.toMatch(/[\x00-\x09\x0b-\x1f\x7f-\x9f\u202e]|\[31m/)
      expect(text.length <= 2100).toBe(true)
      expect(text.endsWith('…')).toBe(true)
    }
    if (index === 3) expect(text).toMatch(/timed out after 10000 ms/)
    await ui.unmount()
  }
})

test('图本身的失败在本会话缓存，运行环境的失败允许重试', async ($, on) => {
  const calls: Record<string, number> = {}
  on('process.run', (_, e) => {
    const source = e.init?.stdin ?? ''
    calls[source] = (calls[source] ?? 0) + 1
    return source.includes('[') ? failure(2, 'Parse error on line 2') : failure(1, 'timed out')
  })
  for (const source of ['flowchart TD\n A[', 'flowchart TD\n A']) {
    for (let i = 0; i < 2; i++) {
      const ui = await $.ui.mount({ ...block, props: { ...block.props, source } })
      expect(await ui.find({ type: 'Text', text: /Pele 渲染失败/ })).toBeDefined()
      await ui.unmount()
    }
  }
  expect(calls).toEqual({ 'flowchart TD\n A[': 1, 'flowchart TD\n A': 2 })
})

test('同一张图同时绘制只启动一个渲染进程', async ($, on) => {
  let calls = 0
  let finish!: () => void
  const pending = new Promise<void>(resolve => { finish = resolve })
  on('process.run', async () => {
    calls++
    await pending
    return diagram('shared')
  })
  const first = $.ui.mount(block)
  const second = $.ui.mount({ ...block, viewport: { columns: 60, rows: 30 } })
  await new Promise(resolve => setTimeout(resolve, 10))
  finish()
  for (const ui of await Promise.all([first, second])) {
    expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/shared/diagram.svg')
    await ui.unmount()
  }
  expect(calls).toBe(1)
})

test('九图排队期间再次请求首图只运行九次，最多同时运行四个进程', async ($, on) => {
  let running = 0
  let peak = 0
  let calls = 0
  let ready!: () => void
  const started = new Promise<void>(resolve => { ready = resolve })
  let release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  on('process.run', async (_, e) => {
    calls++
    running++
    peak = Math.max(peak, running)
    if (running === 4) ready()
    await gate
    running--
    return diagram(e.init?.stdin?.split(' ').pop() ?? '')
  })
  const sources = Array.from({ length: 9 }, (_, i) => `flowchart LR\n A --> n${i}`)
  const mounts = sources.map(source => $.ui.mount({ ...block, props: { ...block.props, source } }))
  await started
  mounts.push($.ui.mount({ ...block, viewport: { columns: 120, rows: 40 },
    props: { ...block.props, source: sources[0] } }))
  expect(running).toBe(4)
  release()
  const drawn = await Promise.all(mounts)
  for (const [i, ui] of drawn.entries()) {
    expect((await ui.find({ type: 'Link' }))?.props.href).toBe(`file:///tmp/n${i % 9}/diagram.svg`)
    await ui.unmount()
  }
  expect(peak).toBe(4)
  expect(calls).toBe(9)
})

test('九图顺序重排无新增调用，32 项按最近使用顺序跨主题淘汰', async ($, on) => {
  const calls: string[] = []
  on('process.run', (_, e) => {
    const name = e.init?.stdin?.split(' ').pop() ?? ''
    calls.push(`${e.argv[2] ?? 'native'}-${name}`)
    return diagram(name)
  })
  on('store.get', () => ({ value: undefined, version: 0 }))
  on('store.set', () => ({ value: { isSet: true, version: 1 } }))
  const draw = async (index: number, columns = 80) => {
    const source = `flowchart LR\n A --> n${index}`
    const ui = await $.ui.mount({ ...block, viewport: { columns, rows: 40 }, props: { ...block.props, source } })
    expect((await ui.find({ type: 'Link' }))?.props.href).toBe(`file:///tmp/n${index}/diagram.svg`)
    await ui.unmount()
  }
  for (const columns of [80, 120]) {
    for (let i = 0; i < 9; i++) await draw(i, columns)
    expect(calls).toHaveLength(9)
  }
  for (let i = 9; i < 32; i++) await draw(i)
  await draw(0)
  expect(calls).toHaveLength(32)
  await $.command.run({ command: 'pele', args: 'nord' })
  await draw(0)
  await $.command.run({ command: 'pele', args: 'native' })
  await draw(0)
  await draw(1)
  expect(calls.slice(32)).toEqual(['nord-n0', 'native-n1'])
})

test('按 PNG 解码后的 16 MiB 限制淘汰，命中续期', async ($, on) => {
  const calls: string[] = []
  // 2 MiB 恰有一个 Base64 填充字符，八份正好占满。
  const large = png.slice(0, -1).padEnd(2796203, 'A') + '='
  on('process.run', (_, e) => {
    const name = e.init?.stdin?.split(' ').pop() ?? ''
    calls.push(name)
    return diagram(name, { png: name === 'n8' ? png : large })
  })
  for (const i of [0, 1, 2, 3, 4, 5, 6, 7, 0, 8, 0, 1]) {
    const source = `flowchart LR\n A --> n${i}`
    const ui = await $.ui.mount({ ...block, props: { ...block.props, source } })
    expect((await ui.find({ type: 'Link' }))?.props.href).toBe(`file:///tmp/n${i}/diagram.svg`)
    await ui.unmount()
  }
  expect(calls).toEqual(['n0', 'n1', 'n2', 'n3', 'n4', 'n5', 'n6', 'n7', 'n8', 'n1'])
})

test('切换时跳过排队中的旧主题，晚到的图使用新主题', async ($, on) => {
  let ready!: () => void
  const started = new Promise<void>(resolve => { ready = resolve })
  let release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  const old: string[] = []
  const fresh: string[] = []
  on('store.get', () => ({ value: undefined, version: 0 }))
  on('store.set', () => ({ value: { isSet: true, version: 1 } }))
  on('process.run', async (_, e) => {
    const source = e.init?.stdin ?? ''
    if (!e.argv[1]) {
      old.push(source)
      if (old.length === 4) ready()
      await gate
      return diagram('old')
    }
    fresh.push(source)
    return diagram('nord')
  })
  const sources = Array.from({ length: 9 }, (_, i) => `flowchart LR\n A --> n${i}`)
  const mounts = sources.map(source => $.ui.mount({ ...block, props: { ...block.props, source } }))
  await started
  try {
    expect((await $.command.run({ command: 'pele', args: 'nord' })).text).toBe('Pele · nord')
  } finally {
    release()
  }
  for (const ui of await Promise.all(mounts)) {
    expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/nord/diagram.svg')
    await ui.unmount()
  }
  expect(old).toHaveLength(4)
  expect(fresh.sort()).toEqual(sources)
})

test('缺字时在图上方显示提示', async ($, on) => {
  on('process.run', () => diagram('light', { warning: '系统字体缺少「\u0378」等字符' }))
  const ui = await $.ui.mount(block)
  expect(await ui.find({ type: 'Text', text: /Pele · 系统字体缺少/ })).toBeDefined()
  expect(await ui.find({ type: 'Image' })).toBeDefined()
  await ui.unmount()
})

test('/pele source 查看和修改 showSource 设置', async ($, on) => {
  const rows = [
    { key: 'other.showSource', value: true, provider: { plugin: 'other', tier: 'user' } },
    { key: 'pele-mermaid@skills-dir.showSource', value: true,
      provider: { plugin: 'pele-mermaid', tier: 'user' } },
  ]
  const writes: unknown[] = []
  on('config.list', () => ({ value: rows }))
  on('store.get', () => ({ value: undefined, version: 0 }))
  on('config.set', (_, e) => {
    writes.push([e.key, e.value])
    return writes.length === 2 ? { deny: '由组织策略管理' } : { value: e.value }
  })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  expect((await run('source')).text).toBe('源码显示 · on')
  expect((await run('source off')).text).toBe('源码显示 · off')
  expect((await run('source on')).text).toMatch(/由组织策略管理/)
  expect(writes).toEqual([
    ['pele-mermaid@skills-dir.showSource', false], ['pele-mermaid@skills-dir.showSource', true],
  ])
  expect((await run('')).text).toMatch(/source on\|off/)
})

test('Claude Code 2.1.351 的设置行使用短键和带来源的插件标识', async ($, on) => {
  const key = 'pele-mermaid.showSource'
  on('config.list', () => ({ value: [
    { key: 'another.showSource', value: true, provider: { plugin: 'pele-mermaid-x@skills-dir', tier: 'user' } },
    { key, value: false, provider: { plugin: 'pele-mermaid@skills-dir', tier: 'user' } },
  ] }))
  on('config.set', (_, e) => {
    expect(e.key).toBe(key)
    return { value: e.value }
  })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  expect((await run('source')).text).toBe('源码显示 · off')
  expect((await run('source on')).text).toBe('源码显示 · on')
})

test('auto 超过 20 行折叠，单图优先，共用图号联动，拒绝全局写入时保留模式',
  { options: { showSource: false } }, async ($, on) => {
  let shown = false
  let writes = 0
  let renders = 0
  const code = (lines: number) => [
    'flowchart TD', ...Array.from({ length: lines - 1 }, (_, i) => `  A${i} --> A${i + 1}`),
  ].join('\r\n') + '\r\n'
  on('config.list', () => ({ value: [{
    key: 'pele-mermaid.showSource', value: shown,
    provider: { plugin: 'pele-mermaid@skills-dir', tier: 'user' },
  }] }))
  on('config.set', (_, e) => {
    if (++writes === 1) return { deny: '组织策略' }
    shown = Boolean(e.value)
    return { value: e.value }
  })
  on('process.run', () => diagram('auto-' + ++renders))
  const run = (args: string) => $.command.run({ command: 'pele', args })
  expect((await run('source auto')).text).toMatch(/auto.*20/)
  expect((await run('source')).text).toMatch(/auto.*off/)
  const mount = (n: number, columns = 80) => $.ui.mount({
    ...block, viewport: { columns, rows: 30 }, props: { ...block.props, source: code(n) },
  })
  const short = await mount(19)
  const limit = await mount(20)
  const long = await mount(21)
  const repeated = await mount(21, 120)
  expect(await short.keepsBeneath()).toBe(true)
  expect(await limit.keepsBeneath()).toBe(true)
  for (const ui of [long, repeated]) {
    expect(await ui.keepsBeneath()).toBe(false)
    expect(await ui.find({ type: 'Text', text: /21 行.*\/pele source 3 on/ })).toBeDefined()
  }
  expect((await run('source 3 on')).text).toMatch(/图 3.*on.*同/)
  expect(await long.keepsBeneath()).toBe(true)
  expect(await repeated.keepsBeneath()).toBe(true)
  expect((await run('source 1 off')).text).toMatch(/图 1.*off/)
  expect(await short.keepsBeneath()).toBe(false)
  expect((await run('source 98 on')).text).toMatch(/失效/)
  expect((await run('source typo')).text).toMatch(/用法/)
  expect(writes).toBe(0)
  expect((await run('source on')).text).toMatch(/组织策略/)
  expect((await run('source')).text).toMatch(/auto/)
  expect((await run('source on')).text).toBe('源码显示 · on')
  expect(await short.keepsBeneath()).toBe(false)
  expect((await run('source off')).text).toBe('源码显示 · off')
  expect(await long.keepsBeneath()).toBe(true)
  expect(await limit.keepsBeneath()).toBe(false)
  expect((await run('source 3 off')).text).toMatch(/图 3.*off/)
  expect(await repeated.keepsBeneath()).toBe(false)
  expect(renders).toBe(3)
  expect(writes).toBe(3)
  for (const ui of [short, limit, long, repeated]) await ui.unmount()
})

test('自动折叠模式下解析失败仍保留完整原代码块', async ($, on) => {
  on('process.run', () => failure(2, 'Error: Parse error on line 21:'))
  await $.command.run({ command: 'pele', args: 'source auto' })
  const source = 'flowchart TD\n' + ' %% 注释\n'.repeat(19) + '  A['
  const ui = await $.ui.mount({ ...block, props: { ...block.props, source } })
  expect(await ui.keepsBeneath()).toBe(true)
  expect(await ui.find({ type: 'Text', text: /第 21 行/ })).toBeDefined()
  expect(await ui.find({ type: 'Text', text: /\/pele source/ })).toBeUndefined()
  await ui.unmount()
})

test('全局开关热重载只交接配色、源码和图片字节均相同的图号与单图开关', async ($, on) => {
  on('session.start', () => ({ cwd: '/work' }))
  on('command.register', () => ({ value: undefined }))
  on('store.get', () => ({ value: { current: 'github', custom: [] } }))
  on('config.list', () => ({ value: [{
    key: 'pele-mermaid.showSource', value: false,
    provider: { plugin: 'pele-mermaid@skills-dir', tier: 'user' },
  }] }))
  let deny = true
  on('config.set', (_, e) => deny ? { deny: '组织策略' } : { value: e.value })
  let changed = false
  on('process.run', (_, e) => {
    expect(e.argv.slice(1)).toEqual(['--theme', 'github'])
    return diagram('same', changed && e.init?.stdin === 'B' ? { pngSha256: 'c'.repeat(64) } : {})
  })
  const run = (args: string) => $.command.run({ command: 'pele', args })
  const start = () => $.session.start({ surface: 'terminal', isInteractive: true, cwd: '/work' })
  const draw = async (source: string) => {
    const ui = await $.ui.mount({ ...block, props: { ...block.props, source } })
    const visible = await ui.keepsBeneath()
    await ui.unmount()
    return visible
  }
  await start()
  await draw('A')
  await run('source 1 off')
  expect((await run('source on')).text).toMatch(/组织策略/)
  await draw('B')
  expect((await run('history list')).text).toMatch(/图 2 .*B/)
  await run('source 2 off')
  deny = false
  expect((await run('source on')).text).toBe('源码显示 · on')
  changed = true
  await start()
  expect(await draw('B')).toBe(true)
  expect(await draw('C')).toBe(true)
  expect(await draw('A')).toBe(false)
  const result = (await run('history list')).text
  expect(result).toMatch(/图 1 .*A/)
  expect(result).not.toMatch(/图 2 /)
  expect(result).toMatch(/图 3 .*B/)
  expect(result).toMatch(/图 4 .*C/)
})

test('缓存状态与清理预览分开，确认只提交最后一批，报告实际结果与原始原因', async ($, on) => {
  const actions: string[][] = []
  const items = [{ file: 'old.png', stamp: 'a' }, { file: 'old.svg', stamp: 'b' }]
  const success = (value: object) => ({
    value: { ...complete, exitCode: 0, stderr: '', stdout: JSON.stringify(value) },
  })
  on('process.run', (_, e) => {
    if (e.argv[1] !== '--cache') return diagram('live')
    actions.push(e.argv.slice(2))
    if (e.argv[2] === 'clean') {
      expect(JSON.parse(e.init?.stdin ?? '')).toEqual(items)
      return success({ removed: 1, skipped: 0, bytes: 123, failures: { count: 1, examples: ['old.svg · 目录只读'] } })
    }
    const all = e.argv[3] !== '7200'
    return success({
      files: 5, bytes: 950, eligible: all ? 3 : 2, eligibleBytes: all ? 900 : 800,
      items: all ? [{ file: 'young.svg', stamp: 'c' }, ...items] : items,
      plannedBytes: all ? 900 : 800, failures: { count: 0, examples: [] },
    })
  })
  const run = (args: string) => $.command.run({ command: 'pele', args: 'cache ' + args })
  const ui = await $.ui.mount(block)
  for (const arg of ['clean confirm', 'clean 59s', 'clean 0m', 'clean 2x', 'clean 1h confirm', 'clear']) {
    expect((await run(arg)).text).toMatch(/失败/)
  }
  expect(actions.length).toBe(0)
  const status = (await run('status')).text
  expect(status).toMatch(/会话.*1 项/)
  expect(status).toMatch(/磁盘.*5 个文件.*950 B/)
  expect(status).toMatch(/可清理.*3 个文件.*900 B/)
  const first = await run('clean')
  expect(first.isTextDisplayOnly).toBe(true)
  expect(first.text).toMatch(/预览.*3 个文件.*900 B/)
  expect(first.text).toMatch(/链接.*失效/)
  expect(first.text).toMatch(/\/pele cache clean confirm/)
  expect((await run('clean 2h')).text).toMatch(/2h.*2 个文件.*800 B/)
  expect(actions).toEqual([['status'], ['preview', '60'], ['preview', '7200']])
  const result = await run('clean confirm')
  expect(result.text).toMatch(/删除 1.*123 B.*失败 1/)
  expect(result.text).toMatch(/目录只读/)
  expect((await run('clean confirm')).text).toMatch(/先.*预览/)
  expect(actions.slice(3)).toEqual([['clean', '7200']])
  expect((await $.command.run({ command: 'pele', args: 'history list' })).text).toMatch(/图 1/)
  await ui.unmount()
})

test('空预览、预览失败、清空会话和确认超时使原清理批次失效', async ($, on) => {
  on('session.end', (_, e) => ({ sessionId: e.sessionId }))
  let cleaned = 0
  on('process.run', (_, e) => {
    if (e.argv[2] === 'clean') {
      cleaned++
      return failure(1, 'timeout')
    }
    if (e.argv[3] === '120') return failure(1, '权限不足')
    const empty = e.argv[3] === '86400'
    return { value: { ...complete, exitCode: 0, stderr: '', stdout: JSON.stringify({
      items: empty ? [] : [{ file: 'old.svg', stamp: 'b' }], eligible: empty ? 0 : 2,
      plannedBytes: empty ? 0 : 999, failures: { count: 0, examples: [] },
    }) } }
  })
  const run = (suffix = '') => $.command.run({ command: 'pele', args: 'cache clean' + suffix })
  expect((await run()).text).toMatch(/分批/)
  expect((await run(' 1d')).text).toMatch(/没有/)
  expect((await run(' confirm')).text).toMatch(/先.*预览/)
  await run()
  expect((await run(' 2m')).text).toMatch(/权限不足/)
  expect((await run(' confirm')).text).toMatch(/先.*预览/)
  await run()
  await $.session.end({ reason: 'clear', sessionId: 'old', resume: { id: 'old' } })
  expect((await run(' confirm')).text).toMatch(/先.*预览/)
  await run()
  expect((await run(' confirm')).text).toMatch(/timeout.*核对/)
  expect((await run(' confirm')).text).toMatch(/先.*预览/)
  expect(cleaned).toBe(1)
})

base('Windows 会话直接运行 exe 渲染器', async ($, on) => {
  const programs: string[] = []
  on('session.info', () => ({ value: { platform: 'windows' } }))
  on('process.run', (_, e) => {
    programs.push(e.argv[0])
    return diagram('windows')
  })
  const ui = await $.ui.mount(block)
  expect((await ui.find({ type: 'Link' }))?.props.href).toBe('file:///tmp/windows/diagram.svg')
  await ui.unmount()
  expect(programs).toHaveLength(1)
  expect(programs[0]).toMatch(/\/bin\/pele-render-Windows-x86_64\.exe$/)
})
