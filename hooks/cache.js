import { plainText } from './diagrams.js'

const scale = { s: 1, m: 60, h: 3600, d: 86400 }

function reasons({ examples }) {
  return examples.map(example => plainText(example).slice(0, 300))
}

function failures(detail) {
  return detail.count ? [`核对失败 ${detail.count} 个文件`, ...reasons(detail)] : []
}

export async function cacheCommand(session, args, run) {
  if (args === 'status') {
    const disk = await run(['status'])
    return [
      `本会话 · 已缓存 ${session.completed.size} 项，PNG ${session.bytes} B · 等待或渲染中 ${session.pending.size} 项`,
      `磁盘 · ${disk.files} 个文件，${disk.bytes} B`,
      `可清理 · 至少 60 秒未写入或复用的 ${disk.eligible} 个文件，${disk.eligibleBytes} B`,
      ...failures(disk.failures),
      '/pele cache clean 先预览 · 可加时长，例如 /pele cache clean 1h',
    ].join('\n')
  }
  const batch = session.preview
  // 只允许确认最近一次成功的预览，结果未知时先核对，不能自动重放删除。
  session.preview = undefined
  if (args === 'clean confirm') {
    if (!batch) throw new Error('请先用 /pele cache clean 预览待清理文件')
    try {
      const report = await run(['clean', batch.seconds], JSON.stringify(batch.items))
      return [
        `已删除 ${report.removed} 个文件，释放 ${report.bytes} B · 跳过 ${report.skipped} · 失败 ${report.failures.count}`,
        ...(report.skipped ? ['跳过了已变化、缺失或仍在使用的文件'] : []),
        ...reasons(report.failures),
        ...(report.failures.count ? ['请处理上述问题后重新预览'] : []),
      ].join('\n')
    } catch (error) {
      throw new Error(`${error.message ?? error}，请用 /pele cache status 核对清理结果`)
    }
  }
  const match = args.match(/^clean(?:\s+([1-9]\d*)([smhd]))?$/)
  if (!match) throw new Error('用法 /pele cache status 或 /pele cache clean [时长]，例如 60s、5m、1h、7d')
  const age = match[1] ? Number(match[1]) * scale[match[2]] : 60
  if (!Number.isSafeInteger(age) || age < 60) throw new Error('无效的清理时长，至少保留 60 秒')
  const seconds = String(age)
  const plan = await run(['preview', seconds])
  const count = plan.items.length
  const range = match[1] ? match[1] + match[2] : '60s'
  if (!count) return [`清理预览 · 没有超过 ${range} 的可清理文件`, ...failures(plan.failures)].join('\n')
  session.preview = { seconds, items: plan.items }
  return [
    `清理预览 · 至少 ${range} 未写入或复用的 ${count} 个文件，预计释放 ${plan.plannedBytes} B`,
    ...(count < plan.eligible ? [`共 ${plan.eligible} 个文件符合条件，分批处理，其余文件请再次预览`] : []),
    ...failures(plan.failures),
    '删除后对应的临时链接将失效，可能影响其他会话。输入 /pele cache clean confirm 确认本批次。',
  ].join('\n')
}
