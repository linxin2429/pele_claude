// CI 从实际安装记录定位插件，核对版本、命令行和终端使用的文件。仅在验证时使用 Node.js。
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

const expected = process.argv[2]
const plugins = JSON.parse(readFileSync(0, 'utf8')).filter(plugin => plugin.id === 'pele-mermaid@pele-mermaid')
assert.equal(plugins.length, 1, '应当恰好安装一个 pele-mermaid@pele-mermaid')
const [{ enabled, installPath, version }] = plugins
assert.equal(enabled, true, '插件未启用')
assert.equal(version, expected, '已安装版本与期望版本不符')
const manifest = JSON.parse(readFileSync(join(installPath, '.claude-plugin/plugin.json'), 'utf8'))
assert.equal(manifest.name, 'pele-mermaid')
assert.equal(manifest.version, expected)
const bin = join(installPath, 'bin')
const windows = process.platform === 'win32'
const renderer = join(bin, windows ? 'pele-render-Windows-x86_64.exe' : 'pele-render')
const cli = windows ? renderer : join(bin, 'pele')
const cwd = mkdtempSync(join(tmpdir(), 'pele-check-'))
try {
  const options = {
    cwd, encoding: 'utf8', timeout: 10000, maxBuffer: 4 * 1024 * 1024,
    env: { ...process.env, TMPDIR: cwd, TMP: cwd, TEMP: cwd },
  }
  assert.equal(execFileSync(cli, ['--version'], options).trim(), `pele ${expected}`)
  const input = 'flowchart LR\n  A[安装检查] --> B[通过]\n'
  writeFileSync(join(cwd, 'test.mmd'), input)
  execFileSync(cli, ['check', 'test.mmd'], options)
  const data = JSON.parse(execFileSync(renderer, [], { ...options, input }))
  assert.equal(data.type, 'flowchart')
  for (const [ext, link] of [['svg', data.url], ['png', data.pngUrl]]) {
    const output = `test.${ext}`
    execFileSync(cli, ['render', 'test.mmd', '-o', output], options)
    const bytes = readFileSync(fileURLToPath(link))
    assert.equal(createHash('sha256').update(bytes).digest('hex'), data[ext + 'Sha256'])
    assert.ok(readFileSync(join(cwd, output)).equals(bytes), `${ext} 与插件输出不同`)
    if (ext === 'svg') assert.ok(bytes.toString().includes('安装检查'))
    else assert.ok(bytes.length && Buffer.from(data.png, 'base64').equals(bytes))
  }
  console.log(`已启用 Pele Mermaid ${version}，中文 SVG 和 PNG 与 CLI 一致。字体提示 · ${data.warning ?? '无'}`)
} finally {
  rmSync(cwd, { recursive: true, force: true })
}
