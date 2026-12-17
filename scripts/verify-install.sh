#!/bin/sh
# 用法：verify-install.sh <期望版本> <marketplace 来源>，CLAUDE_CONFIG_DIR 须指向独立的空目录。
set -eu

expected=$1
repo=$2
: "${CLAUDE_CONFIG_DIR:?需要设置 CLAUDE_CONFIG_DIR，避免改动当前用户的配置}"
if [ -e "$CLAUDE_CONFIG_DIR" ] && [ -n "$(ls -A "$CLAUDE_CONFIG_DIR")" ]; then
    printf '验证安装需要空配置目录，未更改 %s\n' "$CLAUDE_CONFIG_DIR" >&2
    exit 1
fi

claude plugin marketplace add "$repo"
claude plugin install pele-mermaid@pele-mermaid
claude plugin list --json | node scripts/verify-render.mjs "$expected"
