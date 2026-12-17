#!/bin/sh
# 按当前系统和架构选择预编译渲染器，参数和标准输入原样转交。
bin="$(dirname -- "$0")/pele-render-$(uname -s)-$(uname -m)"
if [ ! -x "$bin" ]; then
    printf '没有适用于 %s-%s 的 pele-render，请从源码构建\n' "$(uname -s)" "$(uname -m)" >&2
    exit 1
fi
if [ "${0##*/}" = pele ]; then
    set -- --cli "$@"
fi
exec "$bin" "$@"
