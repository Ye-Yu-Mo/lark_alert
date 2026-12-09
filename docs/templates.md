# 模板（`lark-alert-http-v1`）

`POST /v1/card` 的 `template` 只允许三个值：`alert`（默认）、`simple`、`report`。
模板是代码内置的固定清单（`src/templates.rs`），新增模板走代码评审，不做运行时模板。

- **不使用 emoji**；严重程度只通过 header 颜色表达。
- `level` 只接受小写 `info` / `success` / `warning` / `error` / `critical`，默认 `info`。
  颜色映射复用 `Severity::color()`：`info=blue`、`success=green`、`warning=orange`、
  `error=red`、`critical=carmine`。
- `mention` 只允许 `[A-Za-z0-9_-]`，统一追加到卡片 note：`<at id="…"></at>`。
- 未知字段一律拒绝（400 `invalid_request`），避免拼写错误静默丢字段。

## 字段表

| 字段 | `alert` | `simple` | `report` | 说明 |
| --- | --- | --- | --- | --- |
| `service` | 必填 | 不渲染 | 不渲染 | 告警服务 |
| `node` | 必填 | 不渲染 | 不渲染 | 告警节点 |
| `title` | 可选（默认 `Alert`） | 可选（默认空） | **必填** | header 标题 |
| `markdown` | **必填** | **必填** | **必填** | 正文（`lark_md`） |
| `level` | 可选（默认 `info`） | 可选（默认 `info`） | 可选（默认 `info`） | header 颜色 |
| `timestamp` | 可选（默认当前 UTC） | 不渲染 | 不渲染 | 告警时间 |
| `summary` | 可选 | 不渲染 | 不渲染 | 正文前的一句话摘要 |
| `fields` | 可选 | 不渲染 | 可选 | `label`/`value`/`wide` 列表；`report` 一律 `is_short=false` |
| `mention` | 可选 | 可选 | 可选 | 追加到 note 的 `<at>` |
| `details` | 可选 | 不渲染 | 不渲染 | 分割线后的详情 |
| `note` | 可选 | 可选 | 可选 | 底部脚注：文本用 `plain_text`，mention 用 `lark_md` |

`alert` 直接复用库的 `Card` builder，因此输出与 `Card::to_message()` 逐字节一致：
摘要 → 正文 → 字段（服务/节点/环境/时间 + 自定义）→ 自定义元素 → 分割线 + 详情 → note。

## 样例

`docs/templates.md` 里的样例同时是测试断言源（`tests/templates_test.rs` 直接解析
`<!-- sample:… -->` 标记后的 JSON 并比较），改样例必须同步改渲染。

### alert

请求（节选，`idempotency_key`/`channel` 不参与渲染）：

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
    "summary": "沪市日线停在 12-08",
    "fields": [{"label": "host", "value": "10.0.0.1", "wide": false}],
    "mention": ["ou_abc123"],
    "details": "补跑 daily.sh 可自愈",
    "note": "lark_alert 自动生成"
  }
}
```

渲染结果：

<!-- sample:alert -->
```json
{
  "msg_type": "interactive",
  "card": {
    "schema": "2.0",
    "config": {"wide_screen_mode": true},
    "header": {
      "template": "red",
      "title": {"tag": "plain_text", "content": "A股日更失败"}
    },
    "body": {
      "elements": [
        {"tag": "div", "text": {"tag": "lark_md", "content": "沪市日线停在 12-08"}},
        {"tag": "div", "text": {"tag": "lark_md", "content": "**授权失败**：沪市未更新"}},
        {
          "tag": "div",
          "fields": [
            {"is_short": true, "text": {"tag": "lark_md", "content": "**服务**\nmarket_data"}},
            {"is_short": true, "text": {"tag": "lark_md", "content": "**节点**\nleaf"}},
            {"is_short": true, "text": {"tag": "lark_md", "content": "**时间**\n2026-12-09T09:00:00Z"}},
            {"is_short": true, "text": {"tag": "lark_md", "content": "**host**\n10.0.0.1"}}
          ]
        },
        {"tag": "hr"},
        {"tag": "div", "text": {"tag": "lark_md", "content": "补跑 daily.sh 可自愈"}},
        {
          "tag": "note",
          "elements": [
            {"tag": "plain_text", "content": "lark_alert 自动生成"},
            {"tag": "lark_md", "content": "<at id=\"ou_abc123\"></at>"}
          ]
        }
      ]
    }
  }
}
```

### simple

请求（节选）：

```json
{
  "template": "simple",
  "fields": {
    "markdown": "deploy finished: v1.2.3",
    "title": "Deploy",
    "level": "success",
    "note": "node=leaf"
  }
}
```

渲染结果（没有 service/node/time，适合进度通知）：

<!-- sample:simple -->
```json
{
  "msg_type": "interactive",
  "card": {
    "schema": "2.0",
    "config": {"wide_screen_mode": true},
    "header": {
      "template": "green",
      "title": {"tag": "plain_text", "content": "Deploy"}
    },
    "body": {
      "elements": [
        {"tag": "div", "text": {"tag": "lark_md", "content": "deploy finished: v1.2.3"}},
        {
          "tag": "note",
          "elements": [{"tag": "plain_text", "content": "node=leaf"}]
        }
      ]
    }
  }
}
```

### report

请求（节选）：

```json
{
  "template": "report",
  "fields": {
    "title": "日报 2026-12-09",
    "markdown": "**总览**：一切正常",
    "level": "info",
    "fields": [
      {"label": "A股", "value": "122 行", "wide": true},
      {"label": "LOB", "value": "正常", "wide": true}
    ],
    "note": "自动生成"
  }
}
```

渲染结果（字段一律整行 `is_short=false`）：

<!-- sample:report -->
```json
{
  "msg_type": "interactive",
  "card": {
    "schema": "2.0",
    "config": {"wide_screen_mode": true},
    "header": {
      "template": "blue",
      "title": {"tag": "plain_text", "content": "日报 2026-12-09"}
    },
    "body": {
      "elements": [
        {"tag": "div", "text": {"tag": "lark_md", "content": "**总览**：一切正常"}},
        {
          "tag": "div",
          "fields": [
            {"is_short": false, "text": {"tag": "lark_md", "content": "**A股**\n122 行"}},
            {"is_short": false, "text": {"tag": "lark_md", "content": "**LOB**\n正常"}}
          ]
        },
        {
          "tag": "note",
          "elements": [{"tag": "plain_text", "content": "自动生成"}]
        }
      ]
    }
  }
}
```

## mention 与 note

- `mention` 只允许 `[A-Za-z0-9_-]`；非法字符返回 400 `invalid_request`
  （字段 `fields.mention[i]`）。
- 脚注文本与 mention **必须分开放**：文本用 `tag=plain_text`，mention 用 `tag=lark_md`。
  飞书只在 markdown 里解析 `<at id="…"></at>`，放进 `plain_text` 会原样显示、@ 不生效。
- 同一个 note 最多两个元素：有文本时先 `plain_text`，有 mention 时再追加 `lark_md`：
  `{"tag":"note","elements":[{"tag":"plain_text","content":"脚注"},{"tag":"lark_md","content":"<at id=\"ou_x\"></at>"}]}`。
- 只有 mention、没有文本时，note 只含一个 `lark_md` 元素。
- `alert` 模板的 `Card::note()` 只能产出 `plain_text`，因此 mention 是在卡片 JSON 渲染完成后
  追加到 note 元素里；`Card` 的序列化输出本身不变。

## 文本消息

`POST /v1/text` 不经过模板，直接发送：

```json
{"msg_type": "text", "content": {"text": "deploy finished: v1.2.3"}}
```

`service` / `node` / `level` 是可选元数据，只进审计与幂等作用域，不改变文本外观。
