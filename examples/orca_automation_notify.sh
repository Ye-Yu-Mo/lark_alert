#!/usr/bin/env bash
# Orca automation 通知脚本（最小示例）。
#
# Orca 只负责调度：按时间或事件运行本脚本。脚本内部调用本机 `lark-alert` CLI，
# 由 `lark-alertd`（127.0.0.1:18888）统一鉴权、去重、限频与审计。
#
# 凭证边界：
# - webhook URL / secret / Bearer token 只放在本机 600 的
#   ~/.config/lark-alert/config.toml；
# - 本脚本不接收、不保存、不打印任何凭证；也不要把凭证写进 Orca 的
#   automation 配置、任务描述、命令参数或终端环境变量。
#
# 退出码透传 `lark-alert` 的退出码：
#   0 成功；2 用法/配置错误；3 校验失败；4 鉴权失败；5 限频；
#   6 发送失败；7 服务处于 STOP。
# daemon 不可用时 CLI 会按「本地优先」规则降级直发（503 stopped 除外）。
set -eu

MESSAGE="${1:-orca automation finished}"
SERVICE="${2:-orca}"
NODE="${3:-automation}"
LEVEL="${4:-info}"

exec lark-alert text "$MESSAGE" \
  --service "$SERVICE" \
  --node "$NODE" \
  --level "$LEVEL" \
  --json
