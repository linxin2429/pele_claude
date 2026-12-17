export function plainText(value) {
  return String(value)
    .replace(/\x1b\][^\x1b\x07]*(?:\x07|\x1b\\)|\x1b\[[0-?]*[ -/]*[@-~]/g, '')
    .replace(/\r\n?/g, '\n').replace(/\t/g, '    ')
    .replace(/[\x00-\x09\x0b-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/g, '')
}

export function diagnostic(error) {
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

export function imageSize(width, height, viewport, mode) {
  // 以 8 × 16 像素的字符格估算尺寸，为消息缩进和链接留出空间。
  const maxCols = Math.max(1, Math.min(255, (viewport?.columns ?? 80) - 6))
  const maxRows = mode === 'readable' ? 255 : Math.max(1, Math.min(255, (viewport?.rows ?? 30) - 6))
  const scale = Math.min(1, maxCols * 8 / width, maxRows * 16 / height)
  return {
    columns: Math.max(1, Math.round(width * scale / 8)),
    rows: Math.max(1, Math.round(height * scale / 16)),
  }
}

function title(source) {
  const lines = plainText(source).split('\n').map(line => line.trim())
    .filter(line => line && !line.startsWith('%%'))
  const declared = lines.find(line => /^(?:pie\s+)?title(?:\s+|:\s*)\S/i.test(line))
  const summary = declared?.replace(/^(?:pie\s+)?title(?:\s+|:\s*)/i, '') ?? lines[1] ?? lines[0] ?? ''
  const chars = Array.from(summary)
  return chars.length > 48 ? chars.slice(0, 47).join('') + '…' : summary
}

export function available(session) {
  return Array.from(session.completed.values()).filter(item => item.diagram).sort((a, b) => a.id - b.id)
}

export function byId(session, id) {
  const entry = available(session).find(item => item.id === Number(id))
  if (!entry) throw new Error(`图 ${id} 不存在或已失效，请用 /pele history list 查看`)
  return entry
}

export function history(session, args) {
  const find = args.match(/^find\s+(.+)$/)
  if (!find && args !== 'list') throw new Error('用法 /pele history list 或 /pele history find 关键词')
  const results = available(session).filter(entry => !find || entry.source.includes(find[1]))
  if (!results.length) return find ? '未找到匹配的图' : '本会话暂无可用的图'
  return results.map(({ id, diagram, theme, source }) => {
    const palette = theme.args[0] === '--theme-json' ? `${theme.name} (${diagram.svgSha256.slice(0, 8)})` : theme.name
    return `图 ${id} · ${diagram.type} · ${palette} · ${title(source)}`
  }).join('\n')
}

export function saveRequest(session, args) {
  const match = args.match(/^([+-]?\d+(?:\.\d+)?)\s+(.+)$/)
  const path = match?.[2] ?? args
  const ext = path.match(/\.(svg|png|mmd)$/i)?.[1].toLowerCase()
  if (!ext || /[\x00-\x1f\x7f]/.test(path)) throw new Error('用法 /pele save [图号] 路径，支持 .svg、.png、.mmd')
  if (match && !/^\d+$/.test(match[1])) throw new Error('图号须为正整数')
  const entries = available(session)
  if (!match) {
    if (entries.length > 1) throw new Error(`请指定图号，可选 ${entries.map(entry => '图 ' + entry.id).join('、')}`)
    if (session.pending.size) throw new Error('还有图正在渲染，请指定图号或稍后重试')
    if (!entries.length) throw new Error('本会话暂无可用的图')
  }
  const entry = match ? byId(session, match[1]) : entries[0]
  const { diagram } = entry
  const input = ext === 'mmd' ? { source: entry.source }
    : ext === 'svg' ? { url: diagram.url, sha256: diagram.svgSha256 }
      : { url: diagram.pngUrl, sha256: diagram.pngSha256 }
  return { entry, path, input }
}
