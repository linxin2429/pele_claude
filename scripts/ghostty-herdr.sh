#!/bin/sh
set -eu

profile=$(dirname "$(realpath "$0")")/herdr-ghostty.toml
test -r "$profile" || { printf '无法读取 %s\n' "$profile" >&2; exit 1; }

# 新窗口直接由 Ghostty 承载，避免沿用启动脚本所在窗格的 Herdr 连接。
exec ghostty --gtk-single-instance=false --working-directory="$PWD" -e \
  env -u HERDR_ENV -u HERDR_SOCKET_PATH -u HERDR_SESSION \
  -u HERDR_WORKSPACE_ID -u HERDR_TAB_ID -u HERDR_PANE_ID \
  HERDR_CONFIG_PATH="$profile" CLAUDE_CODE_FORCE_TERMINAL_IMAGES=1 \
  herdr --session pele-ghostty
