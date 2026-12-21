# 告警 feed（`alerts-feed-v1`）规范

> 决策：伞仓 `docs/decisions/decisions.md` D144（Q-root-089..093 全 A）；infra M40 协同。
> 本文是 **lark_alert 与 infra `scripts/reporting/alerts_feed.py` 的共同契约**；
> 任何改动都必须同时更新 `tests/fixtures/alerts_feed_golden.json`（见 §9）并在两仓同步。
> 实现：`src/feed.rs`（库/CLI/daemon 共用）；daemon 接线在 `src/service/server.rs`。

## 1. 目标与非目标

- **目标**：`lark-alertd` 在告警**真正发出（sent）后**向本地 JSONL feed 追加一行；直发 webhook 的
  sender 通过 `lark-alert feed-emit`（或 `lark_alert::feed` 库）写**同一 schema / 同一脱敏 /
  同一轮转**的同一 feed；一行一个 JSON 对象，供 leaf relay / triage 只读消费。
- **只记 sent**：daemon 只在飞书返回成功（`outcome=sent`）后写；`deduplicated` / `busy` /
  `rate_limited` / `invalid_request` / `stopped` / `failed` / `upstream_timeout` 都不写。
- **写失败不阻断**：feed 写入失败只记 stderr + 计数（`feed_errors`），不改变发送结果与 HTTP 响应；
  库/CLI 返回错误，但直发 sender 必须忽略 feed 失败（先把告警发出去）。
- **非目标**：不做 relay/分类/expected 清单/告警路由（归 infra M40）；不写 webhook/secret/token；
  不新增网络端口；不改既有 HTTP 请求/响应字段（只在 `healthz.counters` 追加两个计数）。
- **不自动写入的场景**：`lark-alert --direct` / CLI 直发路径**不**自动写 feed（避免重复与
  来源混淆）；需要写时显式调用 `lark-alert feed-emit --source <src>`。18889 report 实例
  由部署配置保持 `[feed].enabled=false`（或没有 `[feed]` 段），代码不按端口硬编码。

## 2. Feed 行 schema（一行一个 JSON，UTF-8，紧凑序列化，**≤ 2048 字节**，不含换行）

字段顺序固定（`serde_json` 结构体声明顺序 / Python `dict` 插入顺序）：

| # | 字段 | 类型 | 规则 |
|---|---|---|---|
| 1 | `schema` | int | 固定 `1` |
| 2 | `ts` | string | UTC ISO-8601 秒：`YYYY-MM-DDTHH:MM:SSZ`（20 字符）。调用方在写入时刻取当前 UTC |
| 3 | `level` | string | `critical` / `error` / `warning` / `info` / `success`；缺省或空 → `info`；其它值报错 |
| 4 | `service` | string | 已脱敏 + 折叠空白 + trim；空 → `unknown`；≤ 100 字符 |
| 5 | `node` | string | 同上；空 → `unknown`；≤ 100 字符 |
| 6 | `source` | string | 写入方；非空（空报错）；脱敏/折叠/trim；≤ 100 字符。daemon 固定 `lark-alertd`；直发 `--source` 如 `alerting-fallback` / `exmon-push` / `market-data-notify` / `crypto-rebalance` |
| 7 | `idempotency_key` | string \| null | 输入为 `null`、缺省、空串或纯空白 → `null`；否则脱敏/折叠/trim ≤ 200 字符 |
| 8 | `title` | string | 脱敏 + 折叠空白 + trim；≤ 200 **字符**（Unicode scalar / Python code point）；可为空串 |
| 9 | `summary` | string | 同上；≤ 500 **字符** |
| 10 | `fingerprint` | string | 16 位小写 hex，算法见 §5 |

- 「折叠空白」：把任意连续 Unicode 空白（`char::is_whitespace` / Python `str.split()`）替换成
  单个 ASCII 空格并去掉首尾。
- 超长字节保护见 §6（字符截断后再压到 ≤ 2048 字节）。

## 3. 脱敏 `redact`（确定性、幂等：`redact(redact(s)) == redact(s)`）

输入字符串 → 输出字符串。按以下 **5 趟**顺序处理；每趟从左到右扫描，命中后从替换文本之后继续。
不新增 crate（Rust 用手写扫描；Python 可用 `re`，结果必须与本节逐字节一致）。

记号：ASCII 空格/制表符记作 `[ \t]`。

1. **URL**：匹配 `[A-Za-z][A-Za-z0-9+.-]*://`（前一个字符若存在不能是 `[A-Za-z0-9+.-]`），
   然后尽可能消费 `[A-Za-z0-9._~:/?#\[\]@!$&'()*+,;=%-]`（零个或多个）；若尾部字符落在
   `.,;:!?)]}` 就逐个去掉（留下的标点保留在原文里）。替换整段（scheme 到 trim 后的末尾）为
   `<redacted>`。覆盖 webhook URL 与 `postgres://…` 等 DSN。
   例：`see https://open.feishu.cn/open-apis/bot/v2/hook/abc.` → `see <redacted>.`
2. **认证方案**：ASCII 大小写不敏感的 `Bearer` 或 `Basic`（前一个字符若存在不能是
   `[A-Za-z0-9]`），后跟 1+ 个 `[ \t]`，再跟 1+ 个 `[A-Za-z0-9._~+/=-]`。整段替换为
   `<redacted>`（词本身也替换）。
   例：`Authorization: Bearer abc.def-1` → `Authorization: <redacted>`
3. **JWT**：`eyJ` + 零或多个 `[A-Za-z0-9_-]` + `.` + 1+ 个 `[A-Za-z0-9_-]` + `.` +
   零或多个 `[A-Za-z0-9_-]`；前后字符（若存在）不能是 `[A-Za-z0-9_-]`。替换为 `<redacted>`。
4. **键值秘密**：扫描候选键 = 极大连续 `[A-Za-z0-9_-]+`（前一个字符若存在不能是
   `[A-Za-z0-9_-]`）。把候选键按 `_` 和 `-` 切成子词，若**任一子词**的 ASCII 小写属于
   集合 `SECRET_WORDS = {token, secret, password, passwd, dsn, key, webhook, signature, sig,
   authorization, cookie}` 则命中（`monkey` 不命中，`api_key`/`LARK_ALERT_TOKEN`/`webhook_url`
   命中）。命中后：跳过零或多个 `[ \t]`，要求下一个字符是 `=` 或 `:`（否则不算命中，跳过该键），
   消费分隔符，再跳过零或多个 `[ \t]`；值：
   - 若下一个字符是 `"` 或 `'`：消费到配对的同名引号（含引号）；找不到闭合则消费到串尾；
   - 否则：消费零或多个既非空白、也非 `, ; & ) ] } " '` 的字符（可以为空）。
   整段（键 + 分隔符 + 空白 + 值）替换为 `<键原文>=<redacted>`（分隔符统一写成 `=`）。
   例：`token=abc123` → `token=<redacted>`；`api_key=KX9` → `api_key=<redacted>`；
   `password="p w"` → `password=<redacted>`；`cookie: sid=1; x=2` → `cookie=<redacted>; x=2`；
   经第 2 趟后的 `Authorization: <redacted>` → `Authorization=<redacted>`。
5. **长 hex**：任意极大连续 `[0-9a-fA-F]` 串、长度 ≥ 32 → 整段 `<redacted>`。覆盖 40 位 git SHA
   与 64 位 sha256；31 位及以下不动。

## 4. 应用顺序（字段归一化）

对 `service` / `node` / `source` / `idempotency_key` / `title` / `summary` 的每个原始输入：

1. `redact`（§3）；
2. 折叠空白 + trim（§2）；
3. 按 §2 上限按**字符**截断（`service`/`node`/`source` 100，`idempotency_key` 200，`title` 200，
   `summary` 500）；`idempotency_key` 截断前若为 `null`/空/纯空白 → `None`；
4. `service` / `node` 若为空 → `unknown`；`source` 若为空 → 报错（`InvalidInput`）。

截断**不加省略号**；按 Unicode 字符（Rust `chars()` = Python 码点切片）。

## 5. 指纹 `fingerprint`（16 位小写 hex）

### 5.1 归一化 `normalize_for_fingerprint(s)`

输入是 §4 之后的最终字段值。步骤：

1. 折叠空白 + trim（§2）；
2. ASCII 小写（仅 `A`–`Z` → `a`–`z`）；
3. 时间戳 → `<ts>`：匹配 `YYYY-MM-DD` 后紧跟 `t` 或空格，再紧跟 `HH:MM`，可选 `:SS`，可选
   `.` + 1–9 位数字，可选 `z` 或 `±HH:MM`/`±HHMM`；匹配起始前一个字符不能是数字。整段替换为
   `<ts>`。
4. 易变数字+单位 → `<n>`：数字串 = 1+ 位数字，可选 `.` + 1+ 位数字（前一个字符若存在不能是
   `[A-Za-z0-9_.]`）；后面跟可选一个 ASCII 空格，再跟单位（长单位优先）：
   `bytes, byte, 分钟, 小时, secs, mins, hrs, ms, sec, min, hr, kb, mb, gb, 秒, s, h, b, %,
   次, 条, 笔, 个`；单位后一个字符若存在不能是 ASCII 字母或数字。只把**数字部分**替换成
   `<n>`，空格与单位原样保留。例：`120ms` → `<n>ms`；`3 次` → `<n> 次`；`45.2%` → `<n>%`；
   `518850` 与 `518850.XSHG` 不变（不误伤代码/标的）。
5. trim，返回。

### 5.2 公式

- 若 `idempotency_key` 为 `Some`：`key_part = normalize_for_fingerprint(idempotency_key)`；
- 否则：`key_part = normalize_for_fingerprint(title) + "\u{001f}" + normalize_for_fingerprint(summary)`；
- `input = normalize_for_fingerprint(service) + "\u{001f}" + key_part`；
- `fingerprint = lowercase_hex(sha256(input.as_utf8_bytes()))[0..16]`（前 16 个 hex 字符）。

## 6. 行构造 `build_line` 与 ≤ 2048 字节保护

1. 校验：`ts` 必须匹配 `^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$`；`level` 缺省/空 → `info`，否则必须
   是五个值之一；`source` 归一化后非空。不合法 → `FeedError::InvalidLevel` / `InvalidInput`。
2. 对字段做 §4；`service`/`node`/`source`/`idempotency_key` 若变为空分别按 `unknown` /
   `null` 处理（`source` 仍报错）。
3. 先按 §2 顺序组对象，`fingerprint` 用 16 个 `0` 占位，紧凑序列化（无空格）；
   若 UTF-8 字节数 > 2048，则循环按以下顺序从字段**末尾删除 1 个字符**直到 ≤ 2048：
   `summary` → `title` → `idempotency_key` → `node` → `service` → `source`（`source` 至少保留
   1 个字符；若仍超限则报错）。正常 CJK 数据只会削 `summary`。
4. 用**最终字段值**按 §5 计算 `fingerprint`（长度仍是 16，序列化字节数不变），得到最终对象与
   紧凑 JSON 行（不含 `\n`，字节数 ≤ 2048）。
5. 校验 `redact` 幂等：字段已脱敏；序列化后不再做正则式替换（避免破坏 JSON）。

## 7. 写入、锁与轮转

入口：`lark_alert::feed::emit(path, retain_days, &FeedInput) -> Result<FeedRecord, FeedError>`，
以及 CLI `lark-alert feed-emit`。

- `path` 支持 `~/` 展开；父目录以 `0700` 创建（已存在则 best-effort `chmod 0700`），
  feed 文件与锁文件 `0600`（创建用 mode，并在之后 best-effort `set_permissions`）。
- 锁文件 = `<path>.lock`（默认 `feed.jsonl.lock`，不删除，不被清理，也不匹配 `feed-*.jsonl`）。
  unix 上用 `flock(2)` `LOCK_EX`（Rust 可用 `extern "C"` 声明 `flock`，**不新增 crate**；非 unix
  退化为无锁）。持锁期间完成下面全部步骤，再解锁。
- `today` = 输入 `ts` 的 UTC 日期（前 10 字符 `YYYY-MM-DD`）。
- **日切轮转**（持锁）：若 `<path>` 存在且非空，取它的 UTC mtime 日期 `file_day`（mtime 不可读则
  跳过轮转）；若 `file_day != today`：归档名 = 把 `<path>` 文件名末尾 `.jsonl` 换成
  `-<file_day>.jsonl`（`feed.jsonl` → `feed-YYYY-MM-DD.jsonl`，同目录）。目标不存在则
  `rename`；目标已存在则把活动文件内容追加到目标后删除活动文件。
- **清理**（持锁，每次写入都跑）：同目录内匹配 `<stem>-YYYY-MM-DD.jsonl`（`<stem>` 为配置文件名
  去掉 `.jsonl`，如 `feed`）且日期合法的文件，若 `file_day < today - retain_days`（按天相减）则
  删除。只删匹配此模式的文件；不删活动文件、锁文件、其它文件。`retain_days == 0` 在配置/参数
  校验阶段就拒绝（不删任何文件）。例：`today=2026-12-21, retain_days=14` → 删除 `2026-12-07`
  之前的归档（`2026-12-07` 保留）。
- **追加**：`OpenOptions` create+append，单次 `write_all(line + "\n")`，flush；持锁。
- 失败返回 `FeedError::Io(String)`（消息只含路径/系统错误，不含文件内容与任何 secret）。

## 8. 配置 `[feed]`（严格 TOML，热更新）

```toml
[feed]
enabled = false                     # 默认 false；只有 18888 alerts 实例在 leaf 启用
path = "~/data/alerts/feed.jsonl"   # 默认值；支持 ~/path
retain_days = 14                    # 默认 14；必须 >= 1
```

- `FeedConfig` 必须 `#[serde(default, deny_unknown_fields)]`，加入 `Config`（未知键继续拒绝）。
- 校验：`path` 非空且 `expand_home` 成功；`retain_days >= 1`；否则 `ConfigError::Invalid`。
- 热更新：沿用现有整体重载（mtime 或 SIGHUP）；解析/校验失败保留旧配置并审计
  `config_reload_failed`（`healthz.config.reload_ok=false`）；成功则新 `[feed]` 立即对下一个请求生效
  （enabled / path / retain_days 均可热改）。
- daemon：`[feed].enabled == false`（或缺省）完全不碰文件系统、不建目录不建文件。
- CLI `feed-emit`：**显式调用，不受 `enabled` 门控**；路径优先级 `--path` > 配置 `[feed].path` >
  默认 `~/data/alerts/feed.jsonl`；`retain_days` 优先级 `--retain-days` > 配置 `[feed].retain_days` > 14。

## 9. Golden fixture（两仓共用）

路径（本仓）：`tests/fixtures/alerts_feed_golden.json`；infra 侧复制到
`scripts/reporting/tests/fixtures/alerts_feed_golden.json`（**逐字节相同**，sha256 记录在交接消息里），
`alerts_feed.py` 的单测与 `tests/feed_test.rs` 都读它。本仓可用
`shasum -a 256 tests/fixtures/alerts_feed_golden.json` 复核；red 阶段哈希记录在
`docs/milestones/M6/handoff.md`，两仓同步时以此对照（Rust 测试会校验全部 golden 用例与字段顺序）。

结构：

```json
{
  "spec": "alerts-feed-v1",
  "fixture_version": 1,
  "cases": [
    {
      "name": "<唯一名>",
      "input": {
        "ts": "2026-12-21T05:00:00Z",
        "source": "lark-alertd",
        "service": "trade-system",
        "node": "leaf",
        "level": "error",
        "idempotency_key": null,
        "title": "…",
        "summary": "…"
      },
      "expect": {
        "schema": 1, "ts": "2026-12-21T05:00:00Z", "level": "error",
        "service": "trade-system", "node": "leaf", "source": "lark-alertd",
        "idempotency_key": null, "title": "…", "summary": "…",
        "fingerprint": "0123456789abcdef"
      }
    }
  ]
}
```

- `input` 中 `service`/`node`/`level`/`idempotency_key`/`title`/`summary` 可缺省或 `null`
  （`level`→info、`service`/`node`→unknown、`title`/`summary`→""）；`source` 与 `ts` 必有。
- `expect` 是完整 `FeedRecord`（10 字段）。测试断言：按 `input` 调 `build_line`/`build_record`
  后解析 JSON 与 `expect` **深度相等**，且序列化行 ≤ 2048 字节；Rust 侧另断言字段顺序一致。
- 必须覆盖的用例（名称自定，语义如下）：
  1. 基本 daemon card（五字段齐全，`idempotency_key=null`）；
  2. 缺省：`level=null` → info，`node=null`/空 → unknown，`service` 空 → unknown；
  3. `idempotency_key` 非空：两条同 key、不同 title/summary → **同一** fingerprint（key 路径）；
  4. 指纹稳定性：同 service、title/summary 仅 ISO 时间戳 / `120ms` vs `987ms` / `3 次` vs `10 次`
     不同 → 同 fingerprint；
  5. 指纹区分：不同 service → 不同 fingerprint；不同 title → 不同；
  6. 数字不误伤：`518850` 与 `518850.XSHG` 保留原文（可放进 title 断言输出与指纹不受单位规则影响）；
  7. redact URL：`https://open.feishu.cn/open-apis/bot/v2/hook/SECRET-HOOK-123.` → `<redacted>.`；
     `postgres://user:pass@leaf:5432/stockdb` → `<redacted>`；
  8. redact 键值：`token=abc123`、`secret=s3cr3t`、`password="p w"`、`api_key=KX9`、
     `webhook_url=https://x/y`、`signature=sig1`、`cookie: sid=1; x=2`；
  9. redact Bearer/Basic：`Authorization: Bearer abc.def-1` → `Authorization=<redacted>`；
     `Authorization: Basic dXNlcjpwYXNz` → `Authorization=<redacted>`；独立 `Bearer tok_123` → `<redacted>`；
  10. redact 独立 JWT（`eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c`）→ `<redacted>`；
  11. redact 长 hex：40 位 git SHA 与 64 位 sha256 → `<redacted>`；31 位 hex 不变；
  12. 截断：title 250 个 ASCII → 前 200；summary 600 个 ASCII → 前 500；summary 600 个 CJK 汉字 → 前 500 个字符；
  13. 空白折叠：title/summary 含 `\n`、`\t`、多空格 → 单个空格 + trim；JSON 引号/反斜杠正确转义（解析后一致）；
  14. `idempotency_key` 为 `""` 或纯空白 → `null`；
  15. ≤ 2048 字节保护：title 200 个 CJK + summary 500 个 CJK（3 字节/字）→ `expect.summary` 被削短到
      恰好使紧凑 JSON ≤ 2048 字节（用最终 summary 计算 fingerprint）。

## 10. daemon 映射（`/v1/card` / `/v1/text` / `/v1/raw-card` → FeedInput）

`source = "lark-alertd"`，`ts = now_ts()`（写入时刻 UTC）。

| 端点 | service | node | level | title | summary |
|---|---|---|---|---|---|
| `/v1/card` | `fields.service` | `fields.node` | `fields.level` | `fields.title`（非空）；空则模板名 `alert` / `simple` / `report` | `fields.summary`（非空）；空则 `fields.markdown` |
| `/v1/text` | `request.service` | `request.node` | `request.level` | `text` 第一行（trim 后非空）；否则 `text` | `text` 全文 |
| `/v1/raw-card` | `unknown` | `unknown` | `info` | `card.header.title.content`（非空字符串）；否则 `raw-card` | `card.header.subtitle.content`（非空字符串）；否则空串 |

- `idempotency_key` 均取请求的 `idempotency_key`。
- 写入点：`handle_send` 的 `Ok(stats)` 分支，`audit.record` 之后、返回 200 之前；仅当
  `config.feed.enabled`。写入失败：`eprintln!("lark-alertd: feed write failed: {error}")` + 计数
  `feed_errors += 1`，继续返回 200；成功 `feed_written += 1`。
- `healthz.counters` 追加 `feed_written`、`feed_errors`（u64，恒存在，默认 0）。
- 写入用同步调用（与 `audit.record` 一致）；若实现选择 `spawn_blocking` 也必须等结果后再返回，
  保持顺序与计数确定性。

## 11. CLI `lark-alert feed-emit`

```
lark-alert feed-emit --source <SRC> [--service S] [--node N] [--level L] \
  [--title T] [--summary S] [--idempotency-key K] [--path P] [--retain-days N] \
  [--config PATH] [--json]
```

- 不发 HTTP、不需要 daemon、不需要 `--endpoint`/`--direct`；`--level` 非五值 / `--source` 空 /
  `--retain-days 0` → 退出码 2（`code=usage`/`invalid_request` 风格沿用现有 `--json` 失败体）。
- 写成功退出 0；`--json` 输出 `{"ok":true,"path":"…","ts":"…","fingerprint":"…"}`（不含任何
  原文/secret）；非 `--json` 输出单行摘要 `feed ok `<fp>` `<path>`。
- 写失败退出 **8**（`EXIT_FEED_FAILED`），stderr 输出安全错误（路径/IO，不含内容）；`--json`
  输出 `{"ok":false,"error":{"code":"feed_write_failed","message":"…"}}`。
- 直发 sender 用法（伪代码）：webhook 成功后执行
  `lark-alert feed-emit --source market-data-notify --service market-data --node leaf --level error --title ... --summary ... || true`。

## 12. 公共库 API（`lark_alert::feed`，默认 feature 即可用）

```rust
pub struct FeedInput {
    pub ts: String,
    pub source: String,
    pub service: Option<String>,
    pub node: Option<String>,
    pub level: Option<String>,
    pub idempotency_key: Option<String>,
    pub title: String,
    pub summary: String,
}
pub struct FeedRecord {  // 字段与 §2 顺序一致，均 pub，可 Serialize/Deserialize
    pub schema: u8, pub ts: String, pub level: String, pub service: String, pub node: String,
    pub source: String, pub idempotency_key: Option<String>, pub title: String, pub summary: String,
    pub fingerprint: String,
}
pub enum FeedError { InvalidInput(String), InvalidLevel(String), Io(String) }
pub fn now_ts() -> String;                       // UTC YYYY-MM-DDTHH:MM:SSZ
pub fn redact(input: &str) -> String;
pub fn normalize_for_fingerprint(input: &str) -> String;
pub fn fingerprint(service: &str, idempotency_key: Option<&str>, title: &str, summary: &str) -> String;
pub fn build_record(input: &FeedInput) -> Result<FeedRecord, FeedError>;
pub fn build_line(input: &FeedInput) -> Result<String, FeedError>;   // 紧凑 JSON，≤2048 字节，无 \n
pub fn emit(path: &std::path::Path, retain_days: u32, input: &FeedInput) -> Result<FeedRecord, FeedError>;
```

- `fingerprint(...)` 假定入参已是 §4 之后的最终字段值（只做 §5.1 归一化与 §5.2 哈希）。
- `retain_days == 0` → `FeedError::InvalidInput`，不写、不删。
- 不新增 crate 依赖；不改 `Cargo.lock`。
