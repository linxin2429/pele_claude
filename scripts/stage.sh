#!/bin/sh
# 把运行插件所需的文件复制到空目录 $1。bin/ 中须已有至少一个平台的渲染器。
set -eu

dest=$1
set -- bin/pele-render-*-*
if [ ! -x "$1" ]; then
    printf 'bin/ 中没有渲染器，先运行 make build\n' >&2
    exit 1
fi

mkdir -p "$dest/.claude-plugin" "$dest/hooks" "$dest/bin" "$dest/vendor/pele" \
    "$dest/palettes" "$dest/docs/previews"
cp .claude-plugin/plugin.json "$dest/.claude-plugin/"
cp hooks/hooks.json hooks/register.js hooks/cache.js hooks/diagrams.js hooks/state.d.ts "$dest/hooks/"
cp scripts/pele-render.sh "$dest/bin/pele-render"
cp scripts/pele-render.sh "$dest/bin/pele"
cp scripts/pele.cmd "$dest/bin/pele.cmd"
cp "$@" "$dest/bin/"
chmod 755 "$dest/bin/"*
cp vendor/pele/LICENSE "$dest/vendor/pele/"
cp palettes/gruvbox-LICENSE palettes/builtins.json palettes/ocean.json "$dest/palettes/"
cp docs/ghostty-herdr.png "$dest/docs/"
cp docs/previews/themes.html docs/previews/themes.png docs/previews/light.png "$dest/docs/previews/"
cp README.md LICENSE "$dest/"
