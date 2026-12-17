#!/bin/sh
# 把运行插件所需的文件复制到空目录 $1。源码安装只传当前平台的渲染器 $2。
set -eu

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ] || [ -z "$1" ]; then
    printf '用法 sh scripts/stage.sh <空目录> [本机渲染器]\n' >&2
    exit 1
fi
dest=$1
if [ -L "$dest" ] || { [ -e "$dest" ] && [ ! -d "$dest" ]; }; then
    printf '暂存路径须为实际目录 %s\n' "$dest" >&2
    exit 1
fi
if [ -d "$dest" ] && [ -n "$(ls -A "$dest")" ]; then
    printf '暂存目录必须为空，未覆盖 %s\n' "$dest" >&2
    exit 1
fi

mkdir -p "$dest/.claude-plugin" "$dest/hooks" "$dest/bin" "$dest/vendor/pele" \
    "$dest/palettes" "$dest/docs/previews"
cp .claude-plugin/plugin.json "$dest/.claude-plugin/"
cp hooks/hooks.json hooks/register.js hooks/cache.js hooks/diagrams.js hooks/state.d.ts "$dest/hooks/"
cp scripts/pele-render.sh "$dest/bin/pele-render"
cp scripts/pele-render.sh "$dest/bin/pele"
if [ "$#" -eq 2 ]; then
    cp "$2" "$dest/bin/pele-render-$(uname -s)-$(uname -m)"
else
    set -- bin/pele-render-*-*
    for bin do
        case "$bin" in
            bin/pele-render-Linux-x86_64|bin/pele-render-Linux-aarch64|bin/pele-render-Darwin-arm64) ;;
            bin/pele-render-Windows-x86_64.exe) cp scripts/pele.cmd "$dest/bin/pele.cmd" ;;
            *) printf '渲染器缺失或平台未知 %s\n' "$bin" >&2; exit 1 ;;
        esac
        test -x "$bin"
        cp "$bin" "$dest/bin/"
    done
fi
chmod 755 "$dest/bin/"*
cp vendor/pele/LICENSE "$dest/vendor/pele/"
cp palettes/gruvbox-LICENSE palettes/builtins.json palettes/ocean.json "$dest/palettes/"
cp docs/ghostty-herdr.png "$dest/docs/"
cp docs/previews/themes.html docs/previews/themes.png docs/previews/light.png "$dest/docs/previews/"
cp README.md LICENSE "$dest/"
