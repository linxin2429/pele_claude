// Linux 开发基准。每轮用独立 Node 进程加载真实钩子和 release 渲染器。
// make build 后运行 node scripts/bench.mjs [一个或多个已构建的仓库路径]。
import { spawn, execFileSync } from 'node:child_process'
import { mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const graph = (nodes, id = 0) => 'flowchart TD\n' + Array.from(
  { length: nodes }, (_, i) => `N${id}_${i}[中文节点]`,
).join(' --> ')
const nine = Array.from({ length: 9 }, (_, i) => graph(3, i))
const cases = {
  '3 节点': [graph(3)],
  '256 节点': [graph(256)],
  '九图并发并重复首图': [...nine, nine[0]],
  '九图顺序重排': nine,
}

function rss(pid) {
  try {
    return Number(readFileSync(`/proc/${pid}/status`, 'utf8').match(/VmRSS:\s+(\d+)/)?.[1] ?? 0)
  } catch (error) {
    if (error.code === 'ENOENT' || error.code === 'ESRCH') return 0
    throw error
  }
}

async function measure(root, name) {
  const { register } = await import(pathToFileURL(join(root, 'hooks/register.js')))
  const temp = mkdtempSync(join(tmpdir(), 'pele-bench-'))
  const pids = new Set()
  let calls = 0
  let peak = 0
  const sample = () => {
    let total = process.memoryUsage.rss() / 1024
    for (const pid of pids) total += rss(pid)
    peak = Math.max(peak, total)
  }
  const run = ([bin, ...args], { stdin, timeoutMs }) => new Promise((done, fail) => {
    const child = spawn(bin, args, { env: { ...process.env, TMPDIR: temp }, timeout: timeoutMs })
    calls++
    pids.add(child.pid)
    let stdout = ''
    let stderr = ''
    child.stdout.setEncoding('utf8').on('data', chunk => { stdout += chunk })
    child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk })
    child.on('error', fail).on('close', exitCode => {
      pids.delete(child.pid)
      done({ exitCode, stdout, stderr })
    })
    child.stdin.end(stdin)
  })
  const node = props => props
  const $ = {
    plugin: { root }, process: { run }, session: { info: () => ({ platform: 'linux' }) },
    ui: { resolve: () => ({ Box: node, Image: node, Link: node, Text: node }) },
  }
  let draw
  register((event, filter, hook) => {
    if (event === 'ui.render') draw = hook
  }, { showSource: true })
  const render = async (source, columns) => {
    const result = await draw($, {
      surface: 'terminal', props: { source, language: 'mermaid', isClosed: true }, viewport: { rows: 30, columns },
    }, () => ({}))
    if (!result.children.some(item => item?.source?.png)) throw new Error(JSON.stringify(result))
  }
  const results = []
  const timer = setInterval(sample, 5)
  try {
    for (const columns of [80, 120]) {
      calls = peak = 0
      sample()
      const start = performance.now()
      if (name === '九图并发并重复首图') {
        await Promise.all(cases[name].map(source => render(source, columns)))
      } else {
        for (const source of cases[name]) await render(source, columns)
      }
      const ms = performance.now() - start
      sample()
      results.push({ ms, calls, mib: peak / 1024 })
    }
    return results
  } finally {
    clearInterval(timer)
    rmSync(temp, { recursive: true })
  }
}

const [first, ...args] = process.argv.slice(2)
if (first === '--worker') {
  console.log(JSON.stringify(await measure(...args)))
} else {
  const roots = (first ? [first, ...args] : ['.']).map(path => resolve(path))
  const median = values => values.sort((a, b) => a - b)[Math.floor(values.length / 2)]
  console.log('| 目录 | 负载 | 视口 | 耗时中位数 (ms) | 调用次数 | 峰值 RSS 中位数 (MiB) |')
  console.log('| --- | --- | --- | ---: | ---: | ---: |')
  for (const name of Object.keys(cases)) {
    const trials = roots.map(() => [])
    for (let i = 0; i < 5; i++) {
      roots.forEach((root, index) => {
        const result = execFileSync(process.execPath, [process.argv[1], '--worker', root, name])
        trials[index].push(JSON.parse(result))
      })
    }
    roots.forEach((root, index) => {
      for (const [phase, label] of ['80 列', '120 列'].entries()) {
        const values = key => trials[index].map(pair => pair[phase][key])
        const counts = [...new Set(values('calls'))].join('/')
        console.log(`| ${root} | ${name} | ${label} | ${median(values('ms')).toFixed(2)} | ${counts} | ${median(values('mib')).toFixed(1)} |`)
      }
    })
  }
}
