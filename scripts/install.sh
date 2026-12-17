#!/bin/sh
set -eu

root=${CLAUDE_CONFIG_DIR:-"$HOME/.claude"}
if [ "$#" -gt 1 ]; then
    printf '用法 sh scripts/install.sh [install|upgrade|rollback]\n' >&2
    exit 1
fi
exec target/release/pele-install "${1-install}" "$root"
