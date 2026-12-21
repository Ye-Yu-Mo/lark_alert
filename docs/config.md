# 配置 `lark-alert`

CLI 与 `lark-alertd` 共用同一份解析（`src/config.rs`）。路径优先级：

1. `--config PATH`
2. `LARK_ALERT_CONFIG`
3. `~/.config/lark-alert/config.toml`

CLI 在没有配置文件时仍可只用 HTTP 模式；daemon 必须能读到配置文件，否则启动失败。

## 权限

- 配置文件必须是 **600**（`-rw-------`），目录必须是 **700**（`drwx------`）。
- 权限过宽直接拒绝启动/退出（CLI 退出码 2），不静默降级。
- 报错只给路径与期望权限，不打印文件内容；每次热更新也会重新检查权限。

## 完整示例

```toml
bind = "127.0.0.1:18888"
webhook_url = "https://open.feishu.cn/open-apis/bot/v2/hook/…"
secret = ""                     # 可选，飞书签名
allow_lan = false               # true 时强制要求 tokens 非空
require_token = false           # true 时回环也要 token
tokens = [{ name = "leaf", value = "…" }]
stop_file = "~/.config/lark-alert/STOP"
max_body_bytes = 65536
allow_raw_card = false

[dur]
request_timeout_secs = 10
max_retries = 3
max_in_flight = 8
queue_depth = 32
total_deadline_secs = 15

[rate_limit]
per_minute = 20
burst = 5
global_per_minute = 60
global_burst = 10

[dedup]
idempotency_ttl_secs = 600
content_window_secs = 0          # 0 = 关闭内容指纹去重

[audit]
dir = "~/.local/state/lark-alert"
include_content = false
retain_days = 14

[feed]
enabled = false                     # 只有 18888 alerts 实例在 leaf 启用；18889 保持关闭
path = "~/data/alerts/feed.jsonl"   # 支持 ~/path
retain_days = 14                    # 必须 >= 1
```

未知键在每一层都会被拒绝（防止 `webhook_urll` 这类拼写错误静默丢掉 webhook）。

## 字段

| 字段 | 类型 | 默认 | 热更新 | 说明 |
| --- | --- | --- | --- | --- |
| `bind` | string | `127.0.0.1:18888` | **否**（重启） | 只允许回环 / RFC1918 / ULA |
| `webhook_url` | string | 空 | 是 | daemon 必填；只接受 http(s) |
| `secret` | string | 空 | 是 | 飞书签名；永不进日志 |
| `allow_lan` | bool | `false` | 是 | true 时非回环请求必须带 token |
| `require_token` | bool | `false` | 是 | true 时回环也要 token；`tokens` 不能为空 |
| `tokens` | array | `[]` | 是 | `{name, value}`；name 唯一且进审计，value 永不记录 |
| `stop_file` | string | `~/.config/lark-alert/STOP` | 是 | 存在时发送端点返回 503 `stopped` |
| `max_body_bytes` | int | `65536` | 是 | 1–65536；超限 413 |
| `allow_raw_card` | bool | `false` | 是 | 关闭时 `/v1/raw-card` → 403 |
| `dur.request_timeout_secs` | int | `10` | 是 | 单次飞书请求超时 |
| `dur.max_retries` | int | `3` | 是 | 重试次数（限流另走秒级退避） |
| `dur.max_in_flight` | int | `8` | 是 | 并发阻塞发送上限（启动时创建调度器，数值改动下次启动才完整生效） |
| `dur.queue_depth` | int | `32` | 是 | 有界队列长度（通道容量在启动时固定） |
| `dur.total_deadline_secs` | int | `15` | 是 | handler 等待发送结果的上限，超时 504 |
| `rate_limit.per_minute` / `burst` | int | `20` / `5` | 是 | 每 token 令牌桶 |
| `rate_limit.global_per_minute` / `global_burst` | int | `60` / `10` | 是 | 全局令牌桶 |
| `dedup.idempotency_ttl_secs` | int | `600` | 是 | 幂等窗口 |
| `dedup.content_window_secs` | int | `0` | 是 | `>0` 时启用内容指纹去重 |
| `audit.dir` | string | `~/.local/state/lark-alert` | 是 | 目录 700、文件 600 |
| `audit.include_content` | bool | `false` | 是 | true 时审计额外记渲染后正文（截断） |
| `audit.retain_days` | int | `14` | 是 | 日切时清理更早文件 |
| `feed.enabled` | bool | `false` | 是 | 仅门控 daemon 的 sent-only feed 写入；`false` 时完全不碰文件系统（CLI `feed-emit` 不受此门控） |
| `feed.path` | string | `~/data/alerts/feed.jsonl` | 是 | 非空且可 `~` 展开；目录 700、文件/锁 600；UTC 日切轮转 `feed-YYYY-MM-DD.jsonl` |
| `feed.retain_days` | int | `14` | 是 | 必须 `>= 1`；清理日期 `< today - retain_days` 的匹配归档 |

`~` 只支持当前用户（`~/path`），不支持 `~user`。

## 安全约束

- `bind` 只允许回环或私网；拒绝 `0.0.0.0` / `::` / 公网地址。
- `allow_lan = true` 必须配置非空 `tokens`，name/value 非空且 name 唯一，否则拒绝启动。
- 跨机只用 LAN + Bearer token；不开放公网端口、不装代理。
- webhook URL、secret、Bearer token 永不进日志/审计/错误响应；审计只记 token 的 name。
- 告警 feed（`[feed]`，规范见 [`feed.md`](./feed.md)）：写入前按固定 5 趟脱敏（URL/DSN、
  Bearer/Basic、JWT、键值秘密、长 hex），行紧凑 JSON ≤ 2048 字节；目录 700、文件与锁
  `feed.jsonl.lock` 600；UTC 日切归档并按 `retain_days` 清理；写失败不影响发送结果与
  HTTP 200。`[feed].enabled` 只门控 daemon，`lark-alert feed-emit` 显式调用时始终可用。

## 热更新（D25）

- 配置 mtime 变化（每个请求 cheap stat）或 SIGHUP 触发重载；成功后新请求立即使用新值。
- 解析 / 权限 / 语义失败：**保留旧配置**，进程不退出，审计一条 `config_reload_failed`
  （含安全的原因，不含 secret），`healthz.config.reload_ok=false`。
- `bind` 和队列/线程池的底层容量在进程启动时固定；其余阈值、token、STOP 路径、审计参数
  与 `[feed]`（`enabled` / `path` / `retain_days`）均可热更新；非法 `[feed]` 保留旧配置。

## CLI 最小配置（只直发）

```toml
webhook_url = "https://open.feishu.cn/open-apis/bot/v2/hook/…"
secret = ""
```

```bash
chmod 700 ~/.config/lark-alert
chmod 600 ~/.config/lark-alert/config.toml
lark-alert --direct text "deploy finished"
```

只走本地服务、不配置 webhook 也可以：CLI 默认 POST `http://127.0.0.1:18888`，此时没有降级
直发能力，服务不可达直接退出 6（加不加 `--no-fallback` 结果相同）。
