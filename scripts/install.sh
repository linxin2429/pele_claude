#!/bin/sh
set -eu

root=${CLAUDE_CONFIG_DIR:-"$HOME/.claude"}
dest="$root/skills/pele-mermaid"
if [ -e "$dest" ] || [ -L "$dest" ]; then
    printf '已存在同名插件，未覆盖 %s\n' "$dest" >&2
    exit 1
fi

# 先在同一文件系统组装完整插件，避免 Claude Code 加载到半成品。
mkdir -p "$root/skills"
stage=$(mktemp -d "$root/.pele-install.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
install -Dm644 .claude-plugin/plugin.json "$stage/.claude-plugin/plugin.json"
install -Dm644 hooks/hooks.json "$stage/hooks/hooks.json"
install -Dm644 hooks/register.js "$stage/hooks/register.js"
install -Dm755 bin/pele-render "$stage/bin/pele-render"
install -Dm644 vendor/pele/LICENSE "$stage/vendor/pele/LICENSE"
install -Dm644 palettes/gruvbox-LICENSE "$stage/palettes/gruvbox-LICENSE"
install -m644 palettes/builtins.json palettes/ocean.json "$stage/palettes/"
install -Dm644 docs/ghostty-herdr.png "$stage/docs/ghostty-herdr.png"
install -Dm644 docs/previews/themes.html "$stage/docs/previews/themes.html"
install -m644 docs/previews/themes.png docs/previews/light.png "$stage/docs/previews/"
install -m644 README.md "$stage/README.md"

# GNU mv -n 在未移动时也可能返回成功，需要检查暂存目录是否仍在。
mv -Tn -- "$stage" "$dest"
if [ -d "$stage" ]; then
    printf '安装期间目标已存在，未覆盖 %s\n' "$dest" >&2
    exit 1
fi
trap - EXIT
printf '已安装到 %s\n' "$dest"
