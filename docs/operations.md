# `lark-alertd` 运维手册

本文件覆盖 `lark-alertd` 的日常运维；部署单元（systemd/launchd）、安装、升级与回滚见
[`deploy.md`](./deploy.md)，故障与急停见 [`runbook.md`](./runbook.md)。

## 启动与停止

```bash
cargo build --locked --features service --bin lark-alertd
./target/debug/lark-alertd --config ~/.config/lark-alert/config.toml
# 或 LARK_ALERT_CONFIG=… lark-alertd
```

- 默认 `bind = 127.0.0.1:18888`；`webhook_url` 为空时拒绝启动。
- 进程收到 `SIGTERM` 或 `Ctrl-C` 后优雅停止；HTTP 不再接受新连接。
- 已入队的发送任务会尽量完成；进程被强杀时可能丢失队列（at-least-once 语义，见下）。
- **本地 daemon 不替代 CLI 降级直发**：daemon 停了，`lark-alert` 仍会在服务不可达时
  用配置里的 webhook 直发。

## 健康检查

```bash
curl -s 127.0.0.1:18888/healthz | jq .
```

```json
{
  "ok": true,
  "version": "0.3.0",
  "uptime_s": 123,
  "stopped": false,
  "config": {"loaded_at": "2026-12-09T09:00:00Z", "reload_ok": true},
  "queue": {"in_flight": 0, "depth": 0},
  "counters": {"sent": 10, "failed": 1, "rate_limited": 0, "deduplicated": 2}
}
```

- `config.reload_ok=false`：最近一次热更新失败，旧配置仍在用；看审计
  `config_reload_failed` 的 `error`。
- `queue.depth` 持续 > 0：发送变慢或队列容量太小。
- `/healthz` 不受 STOP 阻断（返回 `stopped=true`），但同样受来源/鉴权约束。

## STOP（人工急停）

```bash
touch  ~/.config/lark-alert/STOP     # 所有发送端点立刻 503 stopped
rm     ~/.config/lark-alert/STOP     # 恢复
```

- STOP 检查先于解析/去重/限频/入队；`/healthz` 只报告不停。
- CLI 收到 503 `stopped` 会退出 7，且**不会**降级直发（人工停机就是要停）。

## 热更新

- 修改配置文件（保持 600/700）后，下一个请求自动重载；也可 `kill -HUP <pid>` 强制重载。
- 失败时旧配置继续生效，审计 `config_reload_failed`，进程不退出。
- `bind` 需要重启才生效。

## 审计

- 默认目录 `~/.local/state/lark-alert`（700），文件 `audit-YYYY-MM-DD.jsonl`（600，UTC 日切）。
- 一行一个事件，可直接 `jq`：

```bash
tail -f ~/.local/state/lark-alert/audit-$(date -u +%F).jsonl | jq -c
jq -c 'select(.outcome != "sent")' ~/.local/state/lark-alert/audit-*.jsonl
```

- `outcome`：`sent` / `failed` / `deduplicated` / `rate_limited` / `busy` / `stopped` /
  `invalid_request` / `config_reload` / `config_reload_failed`。
- `token` 是 token 的 **name**（回环为 `loopback`）；webhook、secret、token 值、正文默认都不记录。
- 需要正文时设 `[audit] include_content = true`（会截断，且仍不记 webhook/secret/token）。
- 写审计失败只在 stderr 告警，不影响发送。
- 保留 `retain_days`（默认 14）天，日切时清理更早的文件。

## 被调度器（Orca）调用

- **Orca 只做调度**：按时间或事件触发 automation，执行一个脚本；脚本内部调用 `lark-alert`
  CLI（或直接 POST `127.0.0.1:18888`），鉴权、去重、限频、审计全部由本机 `lark-alertd`
  完成。示例见 [`../examples/orca_automation_notify.sh`](../examples/orca_automation_notify.sh)。
- **权限边界**：Orca 不是可信凭证存储。不要在 automation 配置、任务描述、命令参数或终端
  环境变量里保存 webhook URL / secret / Bearer token；这些值只放在本机 600 的
  `~/.config/lark-alert/config.toml`。
- **故障边界**：调度失败先看 automation 脚本退出码与 `lark-alert` 的 exit code
  （0/2–7，见 [`http-api.md`](./http-api.md)），再看 `/healthz`（`ok`、`stopped`、
  `config.reload_ok`、队列）与当天审计 JSONL。daemon 不可用时 CLI 仍按「本地优先」规则
  自动 `fallback=direct`（503 `stopped` 除外），Orca 侧不需要也不应该持有凭证。

## 排查表

| 现象 | 可能原因 | 处理 |
| --- | --- | --- |
| 401 `unauthorized` | 缺/错 Bearer token | 检查 `tokens` 与调用方 header |
| 403 `forbidden` | 非回环且 `allow_lan=false`，或 raw card 关闭 | 改来源或配置 |
| 400 `invalid_request` | 未知字段、缺必填、level 大小写不对 | 对照 `docs/http-api.md` / `templates.md` |
| 400 `raw_card_invalid` | 元素不在白名单、schema/header 不对 | 只用 `div/hr/markdown/plain_text/lark_md` |
| 413 `payload_too_large` | body > `max_body_bytes` | 缩小请求 |
| 429 `rate_limited` | 超过每 token/全局限频 | 按 `Retry-After` 重试；调 `[rate_limit]` |
| 502 `upstream_error` | 飞书 HTTP/网络失败（重试后） | 看 `attempts`/`http_status`，稍后重试 |
| 502 `upstream_business_error` | 飞书 `code != 0` | 看 `feishu_code`；常见 11232 限流、19001 签名、11246 卡片内容非法（v1 遗留 `config.wide_screen_mode`/`note`，0.3.0 起修复；`healthz.sent` 不增长而 `failed` 增长即命中） |
| 503 `busy` | 发送队列满，或同 key/同内容请求在途 | 稍后重试（会 replay 或重新发送） |
| 503 `stopped` | STOP 文件存在 | 确认后删除 |
| 504 `upstream_timeout` | 超过 `total_deadline_secs` | 飞书慢；发送可能仍在后台完成 |
| 启动失败：mode 600/700 | 配置权限过宽 | `chmod` 修正 |
| 启动失败：bind | 非回环/私网地址 | 改 `bind`，需要跨机用 LAN token |

## 部署、升级与回滚

- 安装/单元/跨机 token：见 [`deploy.md`](./deploy.md)。
- 日常巡检、STOP、故障、升级/回滚与事故升级：见 [`runbook.md`](./runbook.md)。
- 本仓不执行远端变更；leaf/xiaoxin/Air 的实际启停由 `ops@infra` 在交接后执行。

## 语义与限制

- **at-least-once**：handler 超时（504）时后台线程可能仍在发送并最终成功；调用方重试
  可能重复。需要严格一次时用 `idempotency_key`，但去重表在进程内，重启后失效。
- 去重只缓存成功；失败可用同 key 重试。
- 收到 429/5xx 的 CLI 是否降级由 `--no-fallback` 控制；daemon 自身不降级。
- 只支持单一默认 webhook；多机器人路由未实现。
