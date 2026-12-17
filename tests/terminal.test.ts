import { expect, test } from 'claude-code/testing'

const block = {
  plugin: 'pele-mermaid',
  component: 'CodeBlock',
  surface: 'terminal',
  viewport: { columns: 80, rows: 30 },
  props: { language: 'mermaid', isClosed: true, source: 'flowchart LR\n  A --> B' },
} as const

const complete = { isStdoutTruncated: false, isStderrTruncated: false }
const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMBAATXAp0AAAAASUVORK5CYII='
const diagram = (name: string) => ({
  value: { ...complete, exitCode: 0, stderr: '', stdout: JSON.stringify({
    png, type: 'flowchart', width: 640, height: 320, url: `file:///tmp/${name}/diagram.svg`,
  }) },
})

test('只把闭合的 Mermaid 源码传给渲染器，重排时复用结果', async ($, on) => {
  const calls: string[] = []
  const url = 'file:///tmp/pele-test/diagram.svg'
  on('process.run', (_, e) => {
    expect(e.argv.length).toBe(1)
    expect(e.argv[0]).toMatch(/\/bin\/pele-render$/)
    if (e.init?.stdin === undefined) throw new Error('缺少 Mermaid 源码')
    calls.push(e.init.stdin)
    const stdout = JSON.stringify({ png, type: 'flowchart', width: 640, height: 320, url })
    return { value: { ...complete, exitCode: 0, stdout, stderr: '' } }
  })
  for (const columns of [80, 40]) {
    const ui = await $.ui.mount({ ...block, viewport: { columns, rows: 30 } })
    const picture = await ui.find({ type: 'Image' })
    expect(picture?.props.columns).toBe(columns - 6)
    expect(picture?.props.source).toEqual({ png })
    expect((await ui.find({ type: 'Link' }))?.props.href).toBe(url)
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
  expect(calls).toEqual([[], ['--theme', 'flexoki-light'], []])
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
