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
- `mention` 只接受 `[A-Za-z0-9_-]`；渲染为 v2 `markdown` 元素里的 `<at id="…"></at>`
  （`plain_text` 不解析 at）；脚注用同一元素的 `<font color='grey'>…</font>`；非法字符 400。
  卡片线格式必须是合法 JSON 2.0：不得携带 v1 专有的 `config.wide_screen_mode`，也不得使用
  已废弃的 `note` 标签（两者都会被飞书以 11246 拒绝，M5 修复）。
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

仅 `allow_raw_card = true` 时启用；关闭时返回 403 `forbidden`。

```json
{"card": {"schema": "2.0", "header": {}, "body": {"elements": []}}, "idempotency_key": "…"}
```

- 要求 `card.schema == "2.0"`、`card.header.template ∈ {blue, green, orange, red, carmine}`。
- 递归白名单：`tag ∈ {div, hr, markdown, plain_text, lark_md}`；
  拒绝 `button` / `action` / `image` / `img` / `open_url` / `url` / `href` 与 v2 已废弃的
  `note`（M5 起返回 400 `raw_card_invalid`）；超限 400 `raw_card_invalid`。
- 通过后包成 `{"msg_type":"interactive","card": …}` 发送。

### GET /healthz

```json
{
  "ok": true,
  "version": "0.3.0",
  "uptime_s": 123,
  "stopped": false,
  "config": {"loaded_at": "2026-12-09T09:00:00Z", "reload_ok": true},
  "queue": {"in_flight": 0, "depth": 0},
  "counters": {"sent": 10, "failed": 1, "rate_limited": 0, "deduplicated": 2, "feed_written": 10, "feed_errors": 0}
}
```

回环免 token；LAN 需 token；不探测飞书，不做 readiness 外呼。

- M6 起 `healthz.counters` 追加 `feed_written` 与 `feed_errors`（u64，恒存在，默认 0）：
  仅在发送成功（`outcome=sent`）且 `[feed].enabled=true` 时写 feed，写成功计
  `feed_written`，写失败计 `feed_errors`（stderr `lark-alertd: feed write failed: …`）
  且**不改变** HTTP 200 `ok:true`。`deduplicated` / `failed` / `rate_limited` / `busy` /
  `stopped` / `invalid_request` / `upstream_timeout` 均不写 feed。字段映射见
  [`feed.md`](./feed.md) §10。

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

飞书业务错误额外带 `feishu_code`：

```json
{"ok": false, "request_id": "…", "error": {"code": "upstream_business_error", "message": "feishu business error 11232: frequency limited", "feishu_code": 11232}}
```

成功体（`template` 为 `alert` / `simple` / `report` / `text` / `raw`）：

```json
{"ok": true, "request_id": "…", "template": "alert", "deduplicated": false}
```

- 429 `rate_limited` 带 `Retry-After`（秒，向上取整）。
- 503 `busy` 带 `Retry-After: 1`；503 `stopped` 不带。
- 所有响应都带 `X-Request-Id`；请求里的合法值会被原样回传，否则服务端生成 32 位 hex。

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

lark-alert feed-emit --source <SRC> [--service S] [--node N] [--level L] \
  [--title T] [--summary S] [--idempotency-key K] [--path P] [--retain-days N] \
  [--config PATH] [--json]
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
- `feed-emit`（M6）：不发 HTTP、不需要 daemon/endpoint，不校验也不解析 `--direct`；
  路径优先级 `--path` > 配置 `[feed].path` > `~/data/alerts/feed.jsonl`，`retain_days`
  优先级 `--retain-days` > 配置 `[feed].retain_days` > 14；不受 `[feed].enabled` 门控。
  成功 `--json` 输出 `{"ok":true,"path":"…","ts":"…","fingerprint":"…"}`（非 `--json`
  单行 `feed ok <fp> <path>`）；写失败退出 8，`--json` 输出
  `{"ok":false,"error":{"code":"feed_write_failed","message":"…"}}`，消息只含路径/IO 原因。
- `--direct` 直发路径**不**自动写 feed；需要时显式调用 `lark-alert feed-emit --source <src>`。

### 退出码

| 退出码 | 含义 |
| --- | --- |
| 0 | 已发送（`mode=http` 或 `mode=direct`），或 `feed-emit` 写入成功 |
| 2 | 用法/参数/配置错误（含 `feed-emit` 空 source / 非法 level / `--retain-days 0`） |
| 3 | 请求校验失败 |
| 4 | 鉴权失败（401/403） |
| 5 | 限频（429 且未降级） |
| 6 | 发送失败（含 `--no-fallback` 时服务不可达） |
| 7 | 服务处于 STOP（503 `stopped`，不降级） |
| 8 | `feed-emit` 写 feed 失败（`feed_write_failed`，stderr 不含原文/secret） |

## 5. 限频、去重、审计（M2 已实现）

- **处理顺序**：鉴权 → STOP → 读 body/解析/校验 → 去重 → 限频 → 入队 → 发送。
  非法请求不消耗限频；重放不发送、不消耗额度。
- **限频**：每 token（`name`，回环为 `loopback`）与全局两级令牌桶；默认每 token 20/min、
  burst 5，全局 60/min、burst 10；超限 429 + `Retry-After`；`/healthz` 豁免。
- **去重**：作用域 = token 身份 + `idempotency_key`，默认 TTL 600s；只缓存成功；重放返回
  200 `deduplicated=true` 与原 `request_id`。可选内容指纹（`content_window_secs > 0`）。
  发送开始前先占位：同 key/同指纹的并发请求只能有一个发送，另一个立即 503 `busy`
  （`Retry-After: 1`，可重试后拿到 replay）；失败/超时释放占位。
  进程重启丢失去重表（本地服务可接受）。
- **发送队列**：`max_in_flight` 个并发阻塞发送 + `queue_depth` 有界队列；满 → 503 `busy`；
  `total_deadline_secs` 超时 → 504（发送可能仍在后台完成，at-least-once）。
- **审计 JSONL**：按 UTC 日切、0600、目录 700、保留 `retain_days` 天。字段：
  `ts, request_id, source_ip, token, endpoint, template, service, node, level,
  idempotency_key, deduplicated, outcome, http_status, feishu_code, attempts, latency_ms,
  content_sha256, content_bytes`（`include_content=true` 时另有 `content`；
  `config_reload_failed` 另有 `error`）。
- 审计默认不记正文，**永不记** webhook URL、secret、Bearer token；写审计失败只记 stderr，
  不阻断发送。
- **热更新**：配置 mtime 变化或 SIGHUP 重载；解析/权限/语义失败保留旧值，进程不退出，
  审计一条 `config_reload_failed`（不含 secret），`healthz.config.reload_ok=false`。
  `bind` 不可热更新（需重启）。

配置字段与示例见 [`config.md`](./config.md)，运维操作见 [`operations.md`](./operations.md)。

## 6. 版本与兼容

- M1 新增 `api` / `templates` 模块与 `cli` feature；M2 新增 `service` feature 与
  `lark-alertd` 二进制；库默认构建、现有卡片 JSON、Python 绑定不变。
- M6 新增 `lark_alert::feed` 模块、`[feed]` 配置段、`healthz.counters.feed_written/feed_errors`、
  `lark-alert feed-emit` 子命令与退出码 8；均为向后兼容增量，既有请求/响应字段与 0–7
  退出码不变。规范见 [`feed.md`](./feed.md)。
- 默认构建/Python wheel 不编译 `axum` / `tokio`；它们只在 `service` feature 下引入。
- 版本保持 `0.3.0`，M3 完成后再统一发布。
