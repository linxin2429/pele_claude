# Pele Mermaid

在 Claude Code 终端对话中自动显示 [Pele](https://github.com/obsidianmd/pele) 渲染的 Mermaid 图。默认先显示 Mermaid 源码，再显示渲染图。支持图片的终端直接显示图，所有终端都会显示本地 SVG 和 PNG 链接。

**`/copy` 保留原文。** 选择完整回复会复制前后文字、Markdown 围栏和 Mermaid 源码。选择单个代码块会复制其中的源码。图片和临时文件路径都不会混入复制结果。

## 安装

使用支持 `ui.render` 的 `CodeBlock` 事件的 Claude Code 终端版。已在 Linux x86_64、Claude Code 2.1.351 验证。请保持 [Mods](https://code.claude.com/docs/en/plugins/mods/overview) 启用。运行时无需 Node.js、npm 或 Rust 工具链。

在 Claude Code 中输入下面一行，按 `y` 添加 marketplace，再选择安装范围。

```
/plugin install pele-mermaid --marketplace linxin2429/pele_claude
```

安装的是 `dist` 分支上的预编译插件，包含 Linux x86_64、Linux aarch64、macOS arm64（Apple 芯片）和 Windows x86_64 的渲染器，不支持 Intel 芯片的 Mac。Windows 上的 Claude Code 终端多半不能直接显示图片，可打开图下方的 SVG 或 PNG 链接查看。

第三方 marketplace 默认不自动更新。在 `/plugin` 的 **Marketplaces** 标签中选择 `pele-mermaid` 并打开自动更新后，Claude Code 会在交互会话发出第一条消息后的十分钟内检查新版本并下载，运行 `/reload-plugins` 或下次启动时生效。也可以随时用 `claude plugin update pele-mermaid@pele-mermaid` 手动更新。Claude Code 按版本号判断是否有更新，每个版本的内容发布后不再改变。

### 发布新版本

1. 同时修改 `.claude-plugin/plugin.json`、`Cargo.toml` 和 `Cargo.lock` 中的项目版本号，运行 `make test`，提交并推送到 `main`。
2. 打标签 `v<版本号>` 并推送。CI 核对标签与版本号一致、版本高于 `dist` 上已发布的版本，在四个平台测试并构建后更新 `dist`，再在每个平台按用户的方式从 marketplace 安装，核对版本并实际渲染一张图。全部通过后创建 GitHub Release。

### 从 GitHub Release 下载

每个 [Release](https://github.com/linxin2429/pele_claude/releases) 附带以下文件，`SHA256SUMS` 列出它们的校验和。

| 文件 | 内容 |
| --- | --- |
| `pele-mermaid-<版本>.zip` | 与 marketplace 安装内容相同的完整插件。解压到 `~/.claude/skills/pele-mermaid` 后，新会话会自动加载 |
| `pele-render-<系统>-<架构>` | 独立渲染器。支持命令行子命令，无参数时从标准输入读入 Mermaid 源码，输出含 PNG（Base64）和本地 SVG、PNG 路径的 JSON |

### 从源码安装

源码安装支持 Linux 和 Apple 芯片的 macOS。需要 Rust 稳定版、Cargo、C 编译器、GNU Make 和 GNU coreutils。测试还需要 jq 和 Claude Code。在仓库根目录执行以下命令。

```sh
make test
make install
```

`make build` 把当前平台的渲染器放在 `bin/pele-render-<系统>-<架构>`，`bin/pele-render` 按 `uname -s` 和 `uname -m` 选择它，Windows 会话直接运行 `bin/pele-render-Windows-x86_64.exe`。只想试用时，在未安装的情况下运行 `make build` 和 `claude --plugin-dir "$PWD"`。

默认安装位置为 `~/.claude/skills/pele-mermaid`。若设置了 `CLAUDE_CONFIG_DIR`，则使用该配置目录下的 `skills/pele-mermaid`。新会话会加载 `pele-mermaid@skills-dir`，可用 `claude plugin list` 查看启用状态。

### 升级和回滚源码安装

| 命令 | 作用 |
| --- | --- |
| `make install` | 首次安装，目标已经存在时拒绝覆盖 |
| `make upgrade` | 在新版源码目录执行。核对旧版归属和版本，要求新版本号更高 |
| `make rollback` | 使用上一次升级记录中的备份恢复旧版，保留当前的额外文件 |

安装器先在配置目录下组装完整插件，编译检查钩子，启动渲染器绘制一张中文图并核对文件。升级和回滚通过文件系统的原子目录交换保留原版，备份位置为配置目录下的 `backups/pele-mermaid/previous-*`。交换后再次核对内容并启动，检查失败时自动恢复。若有其他程序同时替换了安装目录，安装器保留现场并提示要核对的路径。

主题快照和全局源码开关由 Claude Code 保存。安装器不修改这些设置。插件目录内额外添加的普通文件（如自定义色板）随升级和回滚保留。自带文件被修改、额外文件与新版重名、存在链接或归属不明时，先将需要保留的改动另行备份并解决冲突，再重试。新版源码安装在 `.pele-install.json` 记录自带文件摘要和上版备份。未带安装记录的 0.3.1、0.4.0、0.5.0 和 0.6.0 会按对应版本的原始资源校验，本地编译的旧渲染器随原目录备份。

升级或回滚后重启会话。卸载时将插件移出 `skills/`。通过 marketplace 安装的插件使用 Claude Code 的更新命令。

请 Claude 用顶层 `mermaid` 代码块回答，例如输入「请用 Mermaid 画一张从提交到发布的流程图，前后各写一句说明」。下面是可以触发渲染的回复格式。

````markdown
提交后先运行测试。

```mermaid
flowchart LR
  A[提交] --> B{测试通过?}
  B -->|是| C[发布]
  B -->|否| D[修复]
  D --> B
```

修复后重新测试。
````

## 命令行工具

从源码执行 `make build` 后可直接使用 `bin/pele`。已安装的插件也在其 `bin/` 目录中提供 `pele`，Windows 使用 `pele.cmd`。将该目录加入 `PATH` 后，可在没有启动 Claude Code 的环境中运行以下命令。单独下载的渲染器也接受相同子命令，将 `pele` 换成可执行文件的路径即可。

```sh
pele render architecture.mmd -o architecture.svg
pele render architecture.mmd -o architecture.png --theme github
pele check architecture.mmd
pele themes
pele --version
```

输入为只含 Mermaid 源码的 UTF-8 文件，最多 20,000 个 UTF-16 单元。默认使用 `native`，`themes` 列出七套内置名称和 `light` 别名。`render` 按文件扩展名选择格式，输出目录须已存在，不会覆盖已有文件。SVG 输出和 `check` 都不加载系统字体或生成 PNG。`check` 使用同一套 Pele 解析和布局逻辑，不写入图片。PNG 输出使用与终端插件相同的字体和缩放规则，缺字提示写入标准错误。

退出码为 `0` 表示成功，`1` 表示参数、文件或运行环境错误，`2` 表示图表错误。原有 `bin/pele-render` 无参数调用仍使用标准输入和 JSON 协议。

## 阅读图表

| 命令 | 当前会话中的效果 |
| --- | --- |
| `/pele view fit` | 默认模式。按窗口宽高缩放，尽量把整张图放进一屏 |
| `/pele view readable` | 按宽度缩放，纵向长图可以随对话滚动。终端图片最多占 255 行、255 列 |
| `/pele view refresh` | 让当前主题的渲染缓存失效，按重绘请求重新生成图片和链接。其他主题的缓存和临时文件保留 |

横向长图在终端保留完整缩略图。打开「查看原图（SVG）」可在查看器中放大和平移，打开「PNG」可取得光栅图。只调整窗口高度时，Claude Code 2.1.351 会在下次绘制时使用新高度。链接过期或补装字体后，请用 `/pele view refresh`。

PNG 按 SVG 原始宽高等比缩放，最多放大到 2 倍，最长边不超过 2048 像素。例如 264 × 64 的图生成 528 × 128 的 PNG，1448 × 64 的宽图生成 2048 × 91 的 PNG。终端窗口大小只影响显示尺寸。PNG 文件超过 2 MiB 时会报错，可用命令行单独生成 SVG。

## 查找与保存

每张成功渲染的图在链接旁显示图号。按首次请求次序编号，允许跳号。同一份源码和配色快照在重排时共用图号，换色后另取号。图号随会话缓存淘汰而失效。刷新、插件重载或清空对话后，请以当前显示的图号为准。

| 命令 | 用途 |
| --- | --- |
| `/pele history list` | 按图号列出可用的图、类型、主题和简短标题 |
| `/pele history find 订单` | 在这些图的源码中查找“订单”，支持含空格的关键词 |
| `/pele save 3 docs/系统 架构.svg` | 保存图 3 的 SVG，路径包含空格时直接输入，不加引号 |
| `/pele save 3 订单.png` | 保存图 3 当时展示的 PNG |
| `/pele save 3 订单.mmd` | 保存围栏内的原始源码，图片链接失效时仍可使用 |

仅有一张可用图且没有等待中的渲染时，可以简写为 `/pele save 订单.svg`。多图时会列出候选图号。搜索只查当前会话内存，不扫描临时目录或写入历史文件。

相对路径以会话工作目录为准，也可用绝对路径或 `~/`。目标目录必须已经存在。导出图片前核对原链接和完整 SHA-256，原文件丢失或内容变化会报错。保存先在目标目录写入临时文件，提交时不覆盖任何已有文件或符号链接。

## 源码显示

`showSource` 默认开启，渲染图上方保留原样的 Mermaid 代码块，可以直接用鼠标选择复制。**渲染失败时始终显示源码。** 成功时优先使用单图设置，其次是本会话的自动模式，最后使用全局开关。

| 命令 | 作用范围 |
| --- | --- |
| `/pele source` | 查看当前模式和全局设置 |
| `/pele source auto` | 当前会话中，20 行及以下的源码展开，超过 20 行时显示行数和展开命令 |
| `/pele source 3 on` 或 `/pele source 3 off` | 单独展开或折叠图 3。共用这个图号的所有位置一起切换，图号失效时选择也失效 |
| `/pele source on` 或 `/pele source off` | 退出本会话的自动模式，并全局开启或关闭源码显示 |

全局开关也可以在 `/config` 中修改「同时显示 Mermaid 源码」，值保存在 `settings.json` 的 `pluginConfigs` 中。用 `/pele source on` 或 `off` 修改全局值会触发插件热重载。重绘时若当前配色、源码和两份图片的内容均未改变，保留对应图号和单图选择。

## 查看与清理缓存

| 命令 | 行为 |
| --- | --- |
| `/pele cache status` | 分开显示本会话的内存缓存、磁盘上可核实的文件数和字节数、当前可清理的范围 |
| `/pele cache clean` | 只预览，默认筛选至少 60 秒未写入或复用的文件，显示本批数量和预计释放的字节数 |
| `/pele cache clean 1h` | 只预览至少一小时未写入或复用的文件。支持正整数加 `s`、`m`、`h` 或 `d`，最短 60 秒 |
| `/pele cache clean confirm` | 只执行本会话最近一次预览的清单。报告实际删除、跳过、失败数量和删除的文件字节数 |

**临时链接由同一用户的多个会话共享。** 清理会使对应链接失效，已导出的文件和内存缓存保留。清理前可先用 `/pele save` 保存需要的图片。确认时会再次核对文件身份、时间、权限和内容，跳过使用中或已经变化的文件。每批最多 256 个文件，确认后、插件重载或清空对话后需重新预览。若清理中断，请先用 `/pele cache status` 核对结果。

临时图片没有固定到期时间。插件成功渲染并交付后会检查缓存，尽量保留最近 128 个文件，SVG 和 PNG 分开计数。正在交付或最近 60 秒内写入、被渲染器复用的文件受保护，可能暂时超过 128 个。只命中会话内存缓存时不会更新磁盘时间。系统也可能清理临时目录。

## 图表主题

在 Claude Code 中输入 `/pele` 查看当前会话的主题、新会话默认值和可用名称。初始主题为 Pele 原生。输入 `/pele flexoki-light` 后，当前会话会重新绘图，新会话也会使用 Flexoki Light。其他已打开的窗口保留各自的主题。已保存的旧 SVG 链接仍指向原来的图。

| 命令 | 配色 | 背景 |
| --- | --- | --- |
| `/pele native` | Pele 原生 | `#ffffff` |
| `/pele flexoki-light` | Flexoki Light | `#fffcf0` |
| `/pele github` | GitHub Dark | `#0d1117` |
| `/pele gruvbox` | Gruvbox Dark | `#282828` |
| `/pele tokyo` | Tokyo Night | `#1a1b26` |
| `/pele nord` | Nord | `#2e3440` |
| `/pele flexoki` | Flexoki Dark | `#100f0f` |

`native` 使用 Pele 自带的白底和灰色节点，`light` 是它的别名。旧命令 `/pele light` 和自定义 JSON 中的 `"base": "light"` 均可继续使用。`flexoki-light` 采用暖白底和墨色文字，`flexoki` 为深色版。

![Pele 原生和 Flexoki Light 的流程图与饼图对比](docs/previews/light.png)

[在浏览器中切换七款主题](docs/previews/themes.html) · [查看全部配色](docs/previews/themes.png)

### 导入自定义主题

从源码默认安装后可直接使用 `/pele load ~/.claude/skills/pele-mermaid/palettes/ocean.json` 试用[示例文件](palettes/ocean.json)，通过 marketplace 安装时把路径换成插件所在目录。也可以复制示例并按下列格式修改。

```json
{
  "name": "lagoon",
  "base": "nord",
  "transparent": true,
  "colors": {
    "--pele-surface": "#17384e",
    "--pele-border": "#4286a1",
    "--pele-line": "#78dce8",
    "--pele-series-1": "#38bdf8"
  }
}
```

1. 保存为 `~/lagoon.json`，运行 `/pele load ~/lagoon.json`。支持绝对路径、`~/` 和会话工作目录下的相对路径。路径含空格时直接输入完整路径，无需加引号。
2. 导入成功后立即应用。以后用 `/pele lagoon` 切换回来。插件将配色和选择保存到 Claude Code 的本机插件存储，源文件可以移走。修改后重新导入会替换同名自定义主题。
3. 用 `/pele remove lagoon` 移除已导入的配色，源文件保持不变。若移除了新会话的默认主题，默认值恢复为 Pele 原生。若当前窗口使用被移除的主题，它会切换到保存的默认值。

文件为不超过 16 KiB 的 UTF-8 JSON。`name` 以小写英文字母开头，允许小写英文字母、数字和短横线，最长 32 个字符。内置名称和 `list`、`load`、`remove`、`source` 为保留字。`base` 选上表中的内置名称，`colors` 只填写要覆盖的变量，完整列表见[内置色板](palettes/builtins.json)。颜色使用 `#RRGGBB`，圆角 `--pele-radius` 使用 `0px` 到 `32px` 的整数值。可选的 `transparent` 默认为 `false`，开启后仅画布透明，图中标签仍可使用背景色。图中显式指定的颜色优先。主题文件只含数据，插件不执行其中的代码。

若旧主题与内置名称或保留字重名，`/pele` 会给自定义主题加上 `-custom` 后缀，必要时再加编号。例如已存在 `source-custom` 时，旧主题 `source` 会显示为 `source-custom-2`。选中状态和配色保持不变。下次成功保存主题设置时记录新名称，原 JSON 文件不变。重新导入这类文件前需在 JSON 中改用新名称。

配色参考 [Pele README 的浅色示例](https://github.com/obsidianmd/pele#theme)、[ob-pele](https://github.com/wangjia15/ob-pele/blob/main/styles.css) 和 [mermaid-pele-preview 的 Gruvbox](https://github.com/pdanpdan/mermaid-pele-preview/blob/main/examples/themes/gruvbox.json)（[MIT 许可](palettes/gruvbox-LICENSE)）。这些变量对应 [Pele 的主题接口](https://pele.run/theming)。

## 在 Ghostty 中使用 Herdr

若只看到 `Mermaid · flowchart` 和 SVG 链接，说明 Claude Code 显示了图片的替代文字。Terminator 不支持这条图片显示路径。在 Linux 桌面上，可以从目标项目目录运行仓库里的启动脚本。

```sh
/path/to/pele_claude/scripts/ghostty-herdr.sh
```

在打开的 Ghostty 窗口中运行 `claude`。脚本新建或连接名为 `pele-ghostty` 的独立 Herdr 会话，使用 `scripts/herdr-ghostty.toml`，不会迁移已有窗格或修改全局配置。该会话使用独立配置，原有自定义快捷键等设置不会自动带入。

Herdr 需要启用 `[experimental]` 下的 `kitty_graphics = true`，Claude Code 还需要 `CLAUDE_CODE_FORCE_TERMINAL_IMAGES=1`。脚本只在这个新环境中设置它们。在不支持 Kitty 图片协议的终端中强制启用可能留下空白占位符。

![Ghostty 1.2.3 中通过 Herdr 0.9.5 显示 Claude Code 2.1.351 的 Mermaid 流程图](docs/ghostty-herdr.png)

## 显示与排查

- Claude Code 的 [Image 元素](https://code.claude.com/docs/en/plugins/mods/gallery#image-and-client) 支持 Kitty 0.28+、Ghostty 和 iTerm2 3.5+ 等终端。iTerm2 需要全屏模式，tmux 需要启用图片透传。图下方依次是 SVG 和 PNG 的 `file://` 链接。终端无法显示图片时打开链接查看；需要粘贴到聊天工具或文档时用 PNG。通过 SSH 使用时文件位于运行 Claude Code 的主机上。
- 仅处理助手消息中已闭合的顶层 Mermaid 围栏。列表、引用、工具结果、用户输入和 `claude -p` 不触发终端渲染。Claude Code 对超过 20,000 字符的围栏直接显示源码。
- 解析失败时会显示原始错误和源码，保留解析器提供的行号、缩进和指示符。超长错误会截短。同一配色下的同一张错误图命中缓存时不重复渲染。超时等运行环境的失败在下次绘制时重试。若提示无法启动程序或没有适用的渲染器，检查插件内 `bin/` 中是否有当前平台的 `pele-render-<系统>-<架构>`。
- PNG 使用主机的系统字体。若某些字符没有可用字体，图上方会以黄色文字列出这些字符，PNG 中对应位置为空白。安装覆盖这些字符的字体（中文可用 Noto Sans CJK）后执行 `/pele view refresh`。SVG 由打开它的程序选择字体。
- 插件通过 `CodeBlock` 显示图表，`/pele` 的操作结果仅在界面显示。鼠标选择终端画面或导出显示结果与 `/copy` 行为不同。要获取原始 Markdown，请用 `/copy`。

## 数据与验证

每张未缓存的图通过标准输入交给独立的本机 Rust 进程，渲染后退出。最多 4 个进程并行，其余排队。同一主题快照下相同源码的请求共用一次渲染。各主题共享会话内最近使用的 32 项结果，包括由图本身导致的失败。缓存中的 PNG 按解码后大小合计不超过 16 MiB，达到任一上限时先淘汰最久未使用的结果。排队和执行中的请求单独管理。

二进制内嵌 QuickJS 和 [Pele 1.13.0](https://www.npmjs.com/package/pele/v/1.13.0) 的原版 `dist/pele.global.js`，源码仓库中的发行文件和 MIT 许可位于 `vendor/pele/`。Pele 禁用图中链接和外部图片，生成 SVG 后由 resvg 转为 PNG。渲染无需网络。SVG 和 PNG 保存在系统临时目录下当前用户独占的 `pele-<uid>/`（Windows 为 `%TEMP%\pele\`）中，各自按文件内容的哈希命名。复用前核对文件字节，遇到同名异内容会报错并保留原文件。图片包含图中文字，临时链接会随[缓存清理](#查看与清理缓存)失效。

运行 `make test` 检查渲染器、插件挂载、清单和钩子。CI 在四个平台上运行 Rust 检查，用 Claude Code 2.1.351 运行插件测试，并检查各处版本号一致。手动验证时，用上面的示例查看图片和链接，再执行两次 `/copy`，分别选择完整回复和单个代码块，检查围栏、缩进及前后文字。

在 Linux 上执行 `make build` 后，可用 Node.js 22.7+ 运行 `node scripts/bench.mjs`。基准在独立进程中调用真实钩子和渲染器，比较首次绘制与改变视口宽度后的耗时、调用次数和采样内存。
