# 配置 `lark-alert`

配置文件默认 `~/.config/lark-alert/config.toml`，可用 `--config PATH` 或环境变量
`LARK_ALERT_CONFIG` 覆盖。M1 的 CLI 读取 `bind` / `webhook_url` / `secret`（其余字段留给
M2 的 `lark-alertd`）。

## 权限

- 配置文件必须是 **600**（`-rw-------`），目录必须是 **700**（`drwx------`）。
- 权限过宽直接拒绝启动/退出（CLI 退出码 2），不静默降级。
  报错只给路径与期望权限，不打印文件内容。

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
```

未知顶层键会被拒绝（防止 `webhook_urll` 这类拼写错误静默丢掉 webhook）；M2 的
`dur` / `rate_limit` / `dedup` / `audit` 在 M1 里按不透明表接受。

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

## 热更新（M2）

- 配置 mtime 变化或收到 SIGHUP 时重载；限频、去重窗口、重试、STOP 等运行参数按 D25
  支持热更新。
- 解析/校验失败时**保留旧配置**，审计写一条 `config_reload_failed`（含原因，不含 secret），
  进程不退出。
- STOP 文件存在时发送端点返回 503 `stopped`；删除后自动恢复。

## 安全约束

- `bind` 只允许回环或 RFC1918 私网地址；拒绝 `0.0.0.0` / `::` 与公网地址。
- `allow_lan = true` 必须配置非空 `tokens`，否则拒绝启动。
- 跨机只用 LAN + Bearer token；不开放公网端口、不装代理。
- webhook URL、secret、Bearer token 永不进日志/审计/错误响应。
