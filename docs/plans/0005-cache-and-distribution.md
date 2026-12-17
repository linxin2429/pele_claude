# 渲染缓存、文件复用与多平台分发

GOAL: 减少重复渲染和临时文件堆积，限制并发内存峰值，提供 PNG 链接、源码开关命令和缺字提示，并让他人可从 GitHub 一条命令安装预编译插件。
CONTEXT: 基线为 0.4.0（5f8a6be）。用户已确认使用 MIT 许可、并发上限 4，以及由 CI 把完整插件发布到孤立 dist 分支。
OUTPUT: 显示钩子、Rust 渲染器、测试、平台选择脚本、安装与暂存脚本、CI、marketplace、LICENSE 和 README。
BOUNDARY: 保持 /copy 原文、主题行为和失败时的源码显示。不支持 Windows。main 不提交二进制。
VERIFY: make test；挂载测试覆盖失败缓存、同源去重、并发上限、PNG 链接和 source 命令；Rust 测试覆盖文件复用、清理、退出码和缺字；本机安装后核对加载状态。

## 决策

- 渲染器以退出码 2 表示由图本身决定的失败（语法、尺寸、栅格化），钩子在本会话缓存这类失败。启动失败、超时和写文件失败仍按退出码 1 报告，不缓存，可重试。
- 钩子缓存进行中的 Promise，同一主题下同一源码只启动一个进程。全局最多 4 个渲染进程，其余排队。
- 输出文件放在 `$TMPDIR/pele-<uid>/`，按 SVG 内容的 SHA-256 命名 `<hash>.svg` 和 `<hash>.png`。目录须为本用户所有、权限 0700 且不是符号链接。每次渲染后保留最新 128 个文件，60 秒内的文件不删。交付失败时删除本次写入的两个文件。
- `/pele source on|off` 调用 `$.config.set` 修改 `showSource`，与 `/config` 共用同一设置。
- 缺字检测包装 usvg 的字体选择：没有任何字体或回退字体都找不到某字符时，在结果中返回 `warning`，钩子以黄色文字显示。
- `bin/pele-render` 是按 `uname -s`、`uname -m` 选择 `pele-render-<系统>-<架构>` 的 sh 脚本。CI 在 Linux x86_64/aarch64、macOS arm64 和 Windows x86_64 上测试并构建，把完整插件强推到孤立的 dist 分支。用户确认不支持 Intel 芯片的 Mac。marketplace 指向该分支。

## 进度和风险

- make test 通过：14 项 Rust 测试（含 2 项单元测试）、14 项挂载测试、格式、Clippy 和严格校验。新增挂载测试在 0.4.0 钩子上均失败。干净的 HOME 下无需登录即可运行插件测试和校验。
- 用户级插件已升级到 0.5.0，与 stage.sh 输出逐文件一致，Claude Code 列为已加载。安装副本经平台脚本渲染成功，输出位于 `/tmp/pele-<uid>/`。0.4.0 移至 `~/.claude/backups/`。
- 未在图形终端中查看新版显示，未实际执行 `/pele source` 触发的配置重载。
- 0.5.0 的 CI 在四个平台通过并发布 dist（macos-14 已下线，改用 macos-15）。隔离配置目录中从 marketplace 安装得到 0.5.0，安装副本渲染成功。

## Windows 与版本发布（0.6.0）

- 渲染器用 `cfg(unix)` 隔开所有者和权限检查；Windows 输出到 `%TEMP%\pele\`，由用户目录 ACL 保护。主题文件的非阻塞打开仅用于 Unix。字体列表加入 Microsoft YaHei 和 Segoe UI。
- SVG 和 PNG 各按自身内容哈希命名。已有同名文件时只刷新修改时间，不覆盖可能被其他程序打开的文件；交付失败只删除本次新建的文件。
- 钩子按 `$.session.info().platform` 选择渲染器，Windows 直接运行 exe。
- 只有 `v<版本号>` 标签发布 dist。CI 核对标签、plugin.json、Cargo.toml、Cargo.lock 一致，拒绝不高于已发布版本的发布；发布后在四个平台用独立配置目录从 marketplace 安装，核对版本并渲染。原因是 Claude Code 按版本号缓存插件，`plugins/cache/<marketplace>/<plugin>/<版本>`，同版本的新内容不会到达已安装的用户。
- 本地用只生成空目标文件的替身编译器完成了 Windows 目标的 clippy（含测试），未在 Windows 上运行。
- release 任务在 dist 发布且四个平台的 marketplace 安装验证通过后运行，附四个平台渲染器、从 dist 分支打包的插件 zip 和 SHA256SUMS，说明由 GitHub 按提交自动生成。
