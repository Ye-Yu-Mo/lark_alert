# HTTP 契约 `lark-alert-http-v1`

本文件是 M1 冻结的外部契约。M2 的 `lark-alertd` 必须与此一致；改契约需要
`plan@lark_alert` 更新 `PLAN.md` 并通知 `main`。

## 1. 传输与鉴权

- HTTP/1.1 + JSON，`Content-Type: application/json`，请求体上限 **64 KiB**。
- `Authorization: Bearer <token>`：来源非回环时必需；配置 `require_token=true` 时回环也必需。
- 请求可带 `X-Request-Id`；响应总是返回 `X-Request-Id`（未提供则服务端生成 32 位 hex）。
- 时间一律 UTC ISO-8601（`YYYY-MM-DDTHH:MM:SSZ`）；`timestamp` 缺省由服务端填当前时间。
- 未知字段一律 400，避免拼写错误静默丢字段。

## 2. 端点

### POST /v1/card

```json
{
  "template": "alert",
  "fields": {
    "service": "market_data",
    "node": "leaf",
    "title": "A股日更失败",
    "markdown": "**授权失败**：沪市未更新",
    "level": "error",
    "timestamp": "2026-12-09T09:00:00Z",
    "summary": "可选一句话",
    "fields": [{"label": "host", "value": "10.0.0.1", "wide": false}],
    "mention": ["ou_xxxxxxxx"],
    "details": "可选详情",
    "note": "可选脚注"
  },
  "idempotency_key": "market-data-daily-2026-12-09",
  "channel": "default"
}
```

- `template`：`alert`（默认）| `simple` | `report`，字段与必填规则见
  [`templates.md`](./templates.md)。
- `mention` 只接受 `[A-Za-z0-9_-]`；渲染为 note 里的 `lark_md` 元素
  `<at id="…"></at>`（`plain_text` 不解析 at）；非法字符 400。
- `level` 只接受小写五值；`idempotency_key` 1–200 字符；`fields[].label/value` 非空。
- `channel` 预留；M1/M2 只支持单一默认 webhook，多机器人路由另立里程碑。

### POST /v1/text

```json
{
  "text": "deploy finished: v1.2.3",
  "service": "deploy",
  "node": "leaf",
  "level": "info",
  "idempotency_key": "deploy-2026-12-09",
  "channel": "default"
}
```

- `text` 1–4000 字符（按字符计），保留换行；空串或纯空白 400。
- `service` / `node` / `level` 可选：只写入审计 JSONL、参与幂等作用域，**不改变文本外观**
  （text 没有颜色/模板）。`level` 缺省 `info`，只接受小写五值。

### POST /v1/raw-card

仅 `allow_raw_card = true` 时启用。

```json
{"card": {"schema": "2.0", "header": {}, "body": {"elements": []}}, "idempotency_key": "…"}
```

- 仅允许元素 `div` / `note` / `hr` / `markdown`；拒绝 `button` / `action` / `image` / `open_url`。
- `header.template` 只允许 `blue|green|orange|red|carmine`；超限 400 `raw_card_invalid`。

### GET /healthz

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

回环免 token；LAN 需 token；不探测飞书，不做 readiness 外呼。

## 3. 错误码

| HTTP | `error.code` | 触发 | 客户端应 |
| --- | --- | --- | --- |
| 400 | `invalid_json` | JSON 解析失败 | 修请求 |
| 400 | `invalid_request` | 字段缺失/类型错/未知键/上限超限 | 修请求 |
| 400 | `raw_card_invalid` | raw card 元素不在白名单 | 修请求 |
| 401 | `unauthorized` | 缺 token / token 不匹配 | 加/换 token |
| 403 | `forbidden` | 非回环来源未启用 LAN / raw card 关闭 | 改配置 |
| 404 | `not_found` | 路径不存在 | — |
| 405 | `method_not_allowed` | 方法不对 | — |
| 413 | `payload_too_large` | body > 64 KiB | 缩小请求 |
| 429 | `rate_limited` | 触发每 token/全局限频 | 按 `Retry-After` 重试 |
| 502 | `upstream_error` | 飞书 HTTP/网络失败（重试后） | 稍后重试 |
| 502 | `upstream_business_error` | 飞书 `code != 0`（含 `feishu_code`） | 检查 webhook/签名 |
| 503 | `stopped` | STOP 文件存在 | 人工处理 |
| 503 | `busy` | 工作队列满 | 退避重试 |
| 504 | `upstream_timeout` | 总 deadline 超时 | 稍后重试 |
| 500 | `internal` | 未预期错误 | 报障 |

错误体：

```json
{"ok": false, "request_id": "…", "error": {"code": "invalid_request", "message": "fields.markdown is required", "field": "fields.markdown"}}
```

成功体：

```json
{"ok": true, "request_id": "…", "template": "alert", "deduplicated": false}
```

## 4. CLI `lark-alert`

```text
lark-alert text "deploy finished" --service deploy --node leaf --level info \
  [--endpoint http://127.0.0.1:18888] [--config PATH] [--direct] [--no-fallback] [--json]

lark-alert card --template alert --service market_data --node leaf --level error \
  --title "A股日更失败" --markdown "**授权失败**" [--field host=10.0.0.1]... \
  [--wide-field mount=/]... [--mention ou_xxx]... [--summary ...] [--details ...] \
  [--note ...] [--timestamp ...] [--idempotency-key ...] [--channel ...] \
  [--endpoint ...] [--config ...] [--direct] [--no-fallback] [--json]

lark-alert health [--endpoint ...] [--config ...] [--json]
```

- 默认 `--endpoint http://127.0.0.1:18888`；配置文件里的 `bind` 会作为 endpoint 的兜底。
- 默认先 POST 本地服务；**连接失败、429、5xx** 时，如果配置里有 `webhook_url` 且未
  `--no-fallback`，改为直发，stderr 打印一行 `fallback=direct`。
  例外：503 `stopped` 是人工停机，不降级，直接退出 7。
- `--direct` 跳过 HTTP；`--no-fallback` 禁止降级。
- `--json` 只把结果 JSON 打到 stdout，诊断写 stderr：
  - 成功：`{"ok":true,"mode":"http|direct","request_id":"…","template":"alert|simple|report|text"}`
  - 失败：`{"ok":false,"code":"…","message":"…","field":"…"?}`
- **任何 stdout/stderr/JSON 都不包含 webhook URL、secret、Bearer token**；错误只给主机与状态码。

### 退出码

| 退出码 | 含义 |
| --- | --- |
| 0 | 已发送（`mode=http` 或 `mode=direct`） |
| 2 | 用法/参数/配置错误 |
| 3 | 请求校验失败 |
| 4 | 鉴权失败（401/403） |
| 5 | 限频（429 且未降级） |
| 6 | 发送失败（含 `--no-fallback` 时服务不可达） |
| 7 | 服务处于 STOP（503 `stopped`，不降级） |

## 5. 限频、去重、审计（M2 实现，M1 冻结语义）

- **限频**：每 token 与全局两级令牌桶；`idempotency_key` 重放不消耗额度；超限 429 +
  `Retry-After`。
- **去重**：按 token 作用域 + `idempotency_key`，默认 TTL 600s；只缓存成功；重放返回
  `deduplicated=true` 与原 `request_id`，不重复发送。进程重启丢失去重表（本地服务可接受）。
- **审计 JSONL**：按 UTC 日切、0600、保留 14 天。字段：
  `ts, request_id, source_ip, token, endpoint, template, service, node, level,
  idempotency_key, deduplicated, outcome, http_status, feishu_code, attempts, latency_ms,
  content_sha256, content_bytes`。
- 审计默认不记正文，**永不记** webhook URL、secret、Bearer token；写审计失败只记 stderr +
  计数器，不阻断发送。
- **热更新**：配置 mtime 变化或 SIGHUP 重载；解析/校验失败保留旧值，审计一条
  `config_reload_failed`（不含 secret）。

配置字段与示例见 [`config.md`](./config.md)。

## 6. 版本与兼容

- M1 新增 `api` / `templates` 模块与 `cli` feature；库默认构建、现有卡片 JSON、Python
  绑定不变。
- `axum` / `tokio` 只在 M2 的 `service` feature 中出现，不进入默认/Python 构建。
