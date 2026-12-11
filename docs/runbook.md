# Runbook `lark-alertd`

日常运维、急停、回滚与事故升级。安装与单元细节见 [`deploy.md`](./deploy.md)，接口见
[`http-api.md`](./http-api.md)，配置见 [`config.md`](./config.md)。

## 1. 日常巡检

```bash
curl -s 127.0.0.1:18888/healthz | jq .
```

- `ok=true`、`config.reload_ok=true`、`stopped=false`。
- `queue.depth` 长期 > 0：发送变慢或队列太小；`in_flight` 长期打满同理。
- `counters.failed` 持续增长：看审计的 `outcome=failed` 与 `http_status/feishu_code`。

审计：

```bash
tail -f ~/.local/state/lark-alert/audit-$(date -u +%F).jsonl | jq -c
ls -l ~/.local/state/lark-alert
# 磁盘占用（保留 14 天，默认不记正文）
du -sh ~/.local/state/lark-alert
```

日志：

- Linux：`journalctl --user -u lark-alertd -n 100 --no-pager`
- macOS：`tail -n 100 ~/Library/Logs/lark-alertd.log ~/Library/Logs/lark-alertd.err.log`

## 2. STOP（急停）

```bash
touch ~/.config/lark-alert/STOP
curl -s -X POST 127.0.0.1:18888/v1/text -H 'content-type: application/json' \
  -d '{"text":"should be refused"}'
# 503 {"error":{"code":"stopped",...}}
curl -s 127.0.0.1:18888/healthz | jq '.stopped'   # true
```

- 发送端点全部 503 `stopped`；healthz 只报告不停。
- 处理完事故后 `rm ~/.config/lark-alert/STOP` 并在下一次请求前确认 healthz `stopped=false`。
- CLI 收到 503 `stopped` 退出 7，**不会**降级直发。

## 3. 配置热更新

- 修改 `config.toml`（保持 600）后，下一个请求自动重载；或 `kill -HUP <pid>`。
- 失败时旧配置继续用：`healthz.config.reload_ok=false`，审计出现 `config_reload_failed`
  （`error` 里有原因，不含 secret）。
- `bind` 需要重启；队列/线程池底层容量也在启动时固定。

## 4. daemon 挂了但告警不能丢

CLI 的降级直发独立于 daemon：

```bash
lark-alert --direct text "daemon down: manual notification" \
  --config ~/.config/lark-alert/config.toml
# 或走默认：服务不可达时自动 fallback=direct（stderr 一行）
```

- 先确认 CLI 能用，再排查 daemon；不要因为 daemon 故障而阻塞告警。
- 生产脚本应继续使用 `lark-alert` CLI，而不是直接依赖 HTTP 端点。

## 5. 常见故障

| 现象 | 处理 |
| --- | --- |
| 启动失败 `mode 600/700` | `chmod 700 ~/.config/lark-alert && chmod 600 ~/.config/lark-alert/config.toml` |
| 启动失败 `bind` | 只允许回环/私网；改 `bind` 或走 LAN + token |
| 启动失败 `require_token` | `tokens` 不能为空 |
| 启动失败 `webhook_url is required` | 填 `webhook_url` |
| 401/403 | 检查 `allow_lan`/`require_token`/token；错误信息不区分未知与错误 token |
| 429 | 按 `Retry-After` 重试；调整 `[rate_limit]` |
| 502 `upstream_business_error` | 看 `feishu_code`：11232 限流、19001 签名错误、11246 卡片内容非法（v1 遗留 `config.wide_screen_mode` 或 `note` 标签；0.3.0 起修复；判据是 `/healthz` 的 `sent` 不增长而 `failed` 增长） |
| 503 `busy` | 队列满或同 key 在途；稍后重试/调大 `queue_depth` |
| 503 `stopped` | 见 STOP |
| 504 `upstream_timeout` | 飞书慢；发送可能仍在后台完成（at-least-once） |
| 审计缺失 | 检查目录权限；stderr 会打印 audit write failed，发送不受影响 |

### CLI 降级与退出码

| daemon 返回 | 有 `webhook_url` 且未 `--no-fallback` | `--no-fallback` |
| --- | --- | --- |
| 连接失败 / 超时 | 降级直发，退出 0（stderr `fallback=direct`） | 退出 6 |
| 429 `rate_limited` | 降级直发，退出 0 | 退出 5 |
| 5xx（`busy` / `upstream_error` / `upstream_timeout`） | 降级直发，退出 0 | 退出 6 |
| 503 `stopped`（人工急停） | **不降级**，退出 7 | 不降级，退出 7 |
| 400 / 401 / 403 | 不降级，退出 3 / 4 | 同左 |

### 幂等 `idempotency_key` 排障

- 同 key 重放返回 200 `deduplicated=true` 与原 `request_id`：第一次已经发送成功，本次没有重发。
- 同 key / 同内容指纹的并发请求只允许一个发送，其余立即 503 `busy`；退避重试后可拿到 replay。
- 去重表在进程内、只缓存成功、默认 TTL 600s；daemon 重启后同 key 会再发一次。
  需要严格一次时由调用方持久化 key 与发送结果。
- 想重新发送就要换 `idempotency_key`；复用旧 key 不会重发。

### 审计 JSONL

- 位置 `~/.local/state/lark-alert/audit-YYYY-MM-DD.jsonl`（目录 700、文件 600、UTC 日切），
  保留 `retain_days`（默认 14）天。
- 字段：`ts, request_id, source_ip, token, endpoint, template, service, node, level,
  idempotency_key, deduplicated, outcome, http_status, feishu_code, attempts, latency_ms,
  content_sha256, content_bytes`；`include_content=true` 时另有 `content`；
  `config_reload_failed` 另有 `error`。
- 默认不记正文；**永不记** webhook URL、secret、Bearer token（`token` 只是 name）。
- 只看失败：`jq -c 'select(.outcome!="sent")' ~/.local/state/lark-alert/audit-*.jsonl`。

## 6. 升级 / 回滚 / 卸载

- 升级：解包新产物 → 停 daemon → 备份并替换 `~/.local/bin/lark-alert{,d}` → 启动 →
  `bash scripts/smoke_http.sh`。保留上一版二进制。
- 回滚：

```bash
systemctl --user disable --now lark-alertd          # Linux
launchctl bootout gui/$(id -u)/com.lark-alert.lark-alertd   # macOS
lark-alert --direct text "rollback check"           # CLI 仍可用
```

- 卸载文件：`bash scripts/install.sh --uninstall`（保留配置与审计）。

## 7. 事故升级路径

1. 先 STOP（若继续发送有害）并保留审计。
2. 用 `lark-alert --direct` 发关键人工通知，确保告警不断。
3. 收集：`/healthz`、daemon 日志、当天审计 JSONL、配置（脱敏后）。
4. 按 D46/部署边界：本仓不可 ssh/重启远端；把证据交给 `main`，由 `main` 转
   `ops@infra` 走 `ops_request → 用户批准 → ops_apply`。
5. 事故记录写到伞仓 `docs/incidents/`（由 main/ops 负责）。

## 8. 演练记录

| 项目 | 结果 | 日期 |
| --- | --- | --- |
| 本地：`smoke_http.sh` 正常模式 | 通过（todo） | 2026-12-09 |
| 本地：STOP 后 `--expect-stopped` | 通过（todo） | 2026-12-09 |
| 本地回滚：停 daemon → `lark-alert --direct text` | 通过（todo） | 2026-12-09 |
| leaf/xiaoxin systemd 启停 | 待 ops/用户执行 | — |
| Air launchd bootstrap/bootout | 待 ops/用户执行 | — |

## 9. 已知限制

- 去重表不持久；daemon 重启后同一 key 会再发一次。
- 504 时后台发送可能最终成功（at-least-once）；需要严格一次时依赖调用方幂等。
- 仅单一 webhook；多机器人路由未实现。
