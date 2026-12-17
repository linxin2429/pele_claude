// resvg 不解析 CSS 变量。先为两种输出生成同一份带颜色的 SVG。
function applyTheme(svg, { colors, transparent }) {
  // 优先使用覆盖中文的常规字重，避免逐字匹配到粗体或其他地区的字形。
  const fonts = /[\u3400-\u9fff]/.test(svg)
    ? 'Noto Sans CJK SC, PingFang SC, Microsoft YaHei, sans-serif'
    : 'Noto Sans, DejaVu Sans, Segoe UI, sans-serif'
  const root = svg.slice(0, svg.indexOf('>'))
  // 图中显式指定的系列颜色优先于主题。
  for (const [, key, value] of root.matchAll(/;(--pele-series-\d+):([^;"]+)/g)) {
    colors[key] = value
  }
  const vars = new Map()
  for (const [, name, key, fallback] of root.matchAll(/(--_\w+):var\((--pele-[\w-]+),([^)]+)\)/g)) {
    vars.set(name, colors[key] ?? fallback)
  }
  const background = transparent ? '' :
    `<rect width="100%" height="100%" fill="${vars.get('--_bg')}"/>`
  const styled = svg.replace(/<svg [^>]+>/, tag =>
    tag.replace(/ style="[^"]*"/,
      ` style="max-width:100%;height:auto" font-family="${fonts}" font-size="16" color="${vars.get('--_fg')}"`) + background)
  // 只处理样式和绘图属性，保留标签文本和 data-id 中的字面量。
  return styled.replace(/<[^>]+>/g, tag => tag
    .replace(/ (?:fill|stroke|color|style|font-family|font-weight)="[^"]*"/g, attr => attr
      .replace(/var\((--pele-[\w-]+),([^)]+)\)/g, (_, key, fallback) => colors[key] ?? fallback)
      .replace(/var\((--_\w+)\)/g, (_, name) => {
        if (!vars.has(name)) throw new Error(`未知的 Pele 样式变量 ${name}`)
        return vars.get(name)
      }))
    .replace(/ style="rx:(\d+)px(?:;([^"]*))?"/, (_, radius, rest) =>
      ` rx="${radius}"` + (rest ? ` style="${rest}"` : '')))
}

const { svg, type } = pele.render(source, {
  links: false,
  images: false,
  limit: 20000,
  outputLimit: 512 * 1024,
})

;({ svg: applyTheme(svg, JSON.parse(themeJson)), type })
