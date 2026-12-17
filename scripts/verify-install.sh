#!/bin/sh
# 从 GitHub marketplace 安装插件，核对安装的版本，并用安装副本中的渲染器画一张图。
# 用法：verify-install.sh <期望版本> <owner/repo>，CLAUDE_CONFIG_DIR 须指向空的配置目录。
set -eu

expected=$1
repo=$2
: "${CLAUDE_CONFIG_DIR:?需要设置 CLAUDE_CONFIG_DIR，避免改动当前用户的配置}"

claude plugin marketplace add "$repo"
claude plugin install pele-mermaid@pele-mermaid
info=$(claude plugin list --json | jq -c '.[] | select(.id == "pele-mermaid@pele-mermaid")')
version=$(printf '%s' "$info" | jq -r .version)
path=$(printf '%s' "$info" | jq -r .installPath)
if [ "$version" != "$expected" ]; then
    printf '安装的版本是 %s，期望 %s\n' "$version" "$expected" >&2
    exit 1
fi

# 与 hooks/register.js 的选择规则一致：Windows 直接运行 exe，其余平台经 sh 脚本选择。
case "$(uname -s)" in
MINGW* | MSYS* | CYGWIN*)
    path=$(cygpath -u "$path")
    bin="$path/bin/pele-render-Windows-x86_64.exe"
    ;;
*) bin="$path/bin/pele-render" ;;
esac
result=$(printf 'flowchart LR\n  A[install check] --> B\n' | "$bin")
type=$(printf '%s' "$result" | jq -r .type)
if [ "$type" != flowchart ] || [ -z "$(printf '%s' "$result" | jq -r '.png // empty')" ]; then
    printf '渲染结果异常：%.200s\n' "$result" >&2
    exit 1
fi
printf '已安装 %s，渲染器 %s 工作正常，字体提示：%s\n' \
    "$version" "$bin" "$(printf '%s' "$result" | jq -r '.warning // "无"')"
