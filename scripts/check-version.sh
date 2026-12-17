#!/bin/sh
# 检查 plugin.json、Cargo.toml 和 Cargo.lock 的版本一致。
# 传入 Git 标签（如 v0.6.0）时还要求标签与版本一致。
# Claude Code 按版本号缓存插件，版本不一致会让用户装到错误的内容。
set -eu

plugin=$(jq -r .version .claude-plugin/plugin.json)
cargo=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
lock=$(awk '/^name = "pele-render"$/ { getline; gsub(/version = |"/, ""); print }' Cargo.lock)

if [ "$plugin" != "$cargo" ] || [ "$plugin" != "$lock" ]; then
    printf '版本不一致：plugin.json %s，Cargo.toml %s，Cargo.lock %s\n' "$plugin" "$cargo" "$lock" >&2
    exit 1
fi
if [ $# -gt 0 ] && [ "$1" != "v$plugin" ]; then
    printf '标签 %s 与版本 %s 不一致\n' "$1" "$plugin" >&2
    exit 1
fi
printf '%s\n' "$plugin"
