# Changelog

变更记录

格式基于 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.0.0/)

版本号遵循 [语义化版本](https://semver.org/lang/zh-CN/)

---

## 版本号说明

- **主版本号（Major）**：不兼容的 API 变更或架构重构
- **次版本号（Minor）**：向后兼容的功能新增（新模块、新页面、新接口）
- **修订号（Patch）**：向后兼容的问题修正、小优化、文档更新

---

## [0.3.0] - 未发布

### Added

- **HTTP 契约 `lark-alert-http-v1`（M1 冻结）**：新增 `src/api.rs`
  （`CardRequest` / `TextRequest` / `RawCardRequest` / `ApiResponse` / `ApiError` /
  `ErrorCode` / `HealthResponse`），未知字段拒绝，错误码与 HTTP status 固定映射。
  `POST /v1/text` 的 `service` / `node` / `level` 为可选审计元数据，不改变文本外观。
- **模板渲染 `src/templates.rs`**：`alert`（复用 `Card` builder，输出与
  `Card::to_message()` 一致）/ `simple` / `report`；mention 与脚注共用底部
  `markdown` notation 元素，不使用 emoji。
- **`lark-alert` CLI（feature `cli`）**：`text` / `card` / `health` 子命令；默认 POST
  本地 `lark-alertd`，服务不可达、429 或 5xx 时降级直发（`--no-fallback` 关闭）；
  `--direct` 跳过 HTTP；`--json` 输出机器可读结果；退出码 0/2/3/4/5/6/7。
- 配置读取：`--config` > `LARK_ALERT_CONFIG` > `~/.config/lark-alert/config.toml`；
  强制文件 600、目录 700。
- 文档：`docs/http-api.md`、`docs/templates.md`、`docs/config.md`；README 增加命令行与
  本地服务章节。
- 测试：`tests/templates_test.rs`（文档样例即断言源）、`tests/cli_test.rs`（内置 mock
  webhook / mock 服务，覆盖降级、退出码与脱敏）。

### Added（M2：本地服务）

- **`lark-alertd`（feature `service`，axum/tokio）**：`POST /v1/card`、`POST /v1/text`、
  `POST /v1/raw-card`、`GET /healthz`；JSON 错误体与 `X-Request-Id` 全链路一致。
- **共享配置 `src/config.rs`**：CLI 与 daemon 共用完整 TOML 模型（逐层 `deny_unknown_fields`）、
  600/700 权限、私网 bind 校验、token 唯一性、`~` 展开。
- **鉴权与 STOP**：回环默认免 token，非回环必须 `allow_lan` + Bearer token（常量时间比较）；
  STOP 文件优先于解析/限频/发送。
- **去重与两级限频**：`idempotency_key`（作用域 = token 身份）只缓存成功，重放返回原
  `request_id`；可选内容指纹；每 token + 全局令牌桶，429 + `Retry-After`。
- **有界发送队列**：`max_in_flight` 并发 + `queue_depth` 队列，满 503 `busy`；
  `total_deadline_secs` 超时 504（at-least-once）。
- **审计 JSONL**：UTC 日切、目录 700/文件 600、保留 14 天；默认不记正文，
  永不记 webhook/secret/token；写失败不阻断发送。
- **热更新（D25）**：mtime 或 SIGHUP 重载；失败保留旧配置、审计 `config_reload_failed`、
  `healthz.config.reload_ok=false`。
- **受限 raw card**：`allow_raw_card` 默认关闭；只允许 `div/hr/markdown/plain_text/lark_md`。
- `LarkAlert::send_with_stats` 返回 `SendStats { attempts, elapsed_ms }`；`send` 语义不变。
- 文档：`docs/operations.md`；`http-api.md` / `config.md` 定稿；CI 增加
  `--features "cli service"` 的 test/clippy。

### Added（M3：部署单元与脚本）

- `deploy/systemd/lark-alertd.service`（user unit，最小权限、只写审计目录）与
  `deploy/launchd/com.lark-alert.lark-alertd.plist`（`__HOME__` 渲染，日志在
  `~/Library/Logs`）。
- `deploy/config.example.toml`（无 secret 模板）。
- `scripts/install.sh`：只写 `$HOME`，默认不启动；支持 `--dry-run`/`--no-enable`/
  `--enable`/`--uninstall`，配置不覆盖。
- `scripts/smoke_http.sh`：healthz/鉴权/发送/replay/STOP 冒烟矩阵，只依赖 curl+grep。
- `scripts/package.sh`：release 产物 + SHA256SUMS，包内无 config/secret/audit。
- `tests/units_check.sh`：systemd 字段断言、plutil lint、日志路径不含 Documents。
- `docs/deploy.md`、`docs/runbook.md`；CI 增加部署单元检查。

### Docs

- README：新增「快速开始与调用顺序」，写明 `lark-alertd` 默认监听 `127.0.0.1:18888`、
  `POST /v1/card`、`POST /v1/text`、`GET /healthz`；CLI 与 Python/Rust 新调用方优先走
  本地服务（HTTP/CLI），库直发 webhook 保留为兼容/兜底；修正过期 M3 表述与 crates.io
  版本说明。
- README 与 `docs/operations.md`：新增 Orca automation 集成说明——Orca 只做调度，
  不在 automation 配置、任务描述、命令参数或终端环境变量里保存 webhook URL / secret /
  Bearer token，凭证只放在 600 的 `~/.config/lark-alert/config.toml`。
- `docs/deploy.md`：补鉴权判定表、`idempotency_key` 语义（作用域 / 只缓存成功 /
  重启丢失）与 CLI 降级矩阵；部署现状更新为「单元与脚本已交付，远端操作由 ops 走
  `ops_request`」。
- `docs/runbook.md`：补 429/5xx/stopped/busy/timeout 的 CLI 退出码与降级表、
  `idempotency_key` 重放排障、审计 JSONL 字段与保留/脱敏说明。
- 示例：新增 `examples/python_local_http.py`（标准库本地 HTTP）与
  `examples/orca_automation_notify.sh`（Orca 调度最小脚本，不含任何凭证）。

### Added（M6：告警 feed / D144）

- **共享 `src/feed.rs`（默认 feature 可用，规范 `docs/feed.md` `alerts-feed-v1`）**：
  `redact` 5 趟脱敏、`normalize_for_fingerprint`、`fingerprint`（16 hex）、
  `build_record`/`build_line`（title ≤ 200 / summary ≤ 500 字符，紧凑 JSON ≤ 2048 字节保护）、
  `emit`（`flock` + `O_APPEND` 单次追加、UTC 日切归档 `feed-YYYY-MM-DD.jsonl`、按
  `retain_days` 清理匹配归档、目录 700 / 文件与锁 600）、`now_ts`；不新增 crate。
- **配置 `[feed]`**：`enabled`（默认 `false`，仅门控 daemon）、`path`（默认
  `~/data/alerts/feed.jsonl`）、`retain_days`（默认 14，必须 ≥ 1）；严格 TOML 校验、
  非法配置沿用旧值（热更新失败审计 `config_reload_failed`）。
- **daemon sent-only feed**：`lark-alertd` 仅在 `outcome=sent` 后写一行 `source=lark-alertd`
  （`/v1/card` / `/v1/text` / `/v1/raw-card` 映射见规范 §10）；写失败只 stderr +
  `healthz.counters.feed_errors`，不改变 HTTP 200；`enabled=false` 不碰文件系统。
- **`healthz.counters`** 追加 `feed_written` 与 `feed_errors`。
- **CLI `lark-alert feed-emit`**：不发 HTTP、不依赖 daemon，路径/保留天数优先级
  `--path`/`--retain-days` > 配置 > 默认；成功退出 0，写失败退出码 **8**
  （`EXIT_FEED_FAILED`）；`--direct` 直发路径不自动写 feed。
- **Golden fixture** `tests/fixtures/alerts_feed_golden.json`（15 类用例，与 infra
  `alerts_feed.py` 共用）；测试 `tests/feed_test.rs`、`tests/feed_service_test.rs`、
  `tests/feed_cli_test.rs`。
- 文档：`docs/feed.md`、`docs/config.md`、`docs/http-api.md`、`docs/operations.md`、
  `docs/runbook.md`、`README.md`、`deploy/config.example.toml`。

### Fixed（M5：卡片 JSON 2.0 合法化）

- **修复飞书 11246 `create message content fail`**：三套模板此前声明
  `schema: "2.0"` 却携带 v1 专有的 `config.wide_screen_mode`，脚注还使用 v2 已废弃的
  `note` 标签（子错误 200861），导致 leaf daemon 的全部卡片发送被拒。
  - 卡片不再输出 `config`；脚注改为
    `{"tag":"markdown","text_size":"notation","content":"<font color='grey'>…</font>"}`，
    mention 的 `<at id="…"></at>` 合并进同一元素。
  - `POST /v1/raw-card` 白名单移除 `note`，含 `note` 的 raw card 直接 400
    `raw_card_invalid`；11246 按业务错误返回 502 `upstream_business_error` +
    `feishu_code`，不重试。
  - 同步 `docs/templates.md`、`docs/message-schema.md`、`docs/http-api.md`、
    `docs/runbook.md`、`docs/operations.md` 的样例与排障说明。

### Changed

- 版本升到 `0.3.0`（Python 与 Rust 对齐）。
- `cli` 是可选 feature，默认构建与 Python wheel 不引入 `clap` / `toml`；库 API、
  现有消息 JSON 与绑定行为不变。

---

## [0.2.2] - 2026-09-23

### Fixed

- **限流错误不再被当成永久失败**：飞书对发送过快的机器人返回 HTTP 200 +
  business code `11232`（`frequency limited psm[...]appID[...]`），而不是 429。
  `is_retryable()` 只认 `Http` 与 5xx，于是限流被归类为永久错误，
  重试一次都不做，告警直接丢弃。
  - `is_retryable()` 补上 429 与 business code `11232`；
    非限流的业务错误（如签名错误）仍然不重试。
  - 新增 `is_rate_limited()`，限流单独走秒级退避（1s 起步、上限 10s）：
    飞书按分钟限流，而调用方默认的 100/200/400ms 会把每次重试
    都打在同一个限流窗口里，三次重试全部白费。该退避只拉长
    调用方配置的退避，绝不缩短。
  - `backoff()` 因此需要错误类型，签名增加一个参数（私有方法）。

`is_retryable` / `is_rate_limited` 均为私有函数，公共 API 未变。

---

## [0.2.1] - 2026-08-29

### Fixed

- 删除 `send()` 中不可达的 retry 死代码，避免误导后续维护
- 修复 HTTP 错误时 `HttpStatus` 丢失响应 body 的问题：
  - 移除 `ureq::Error::StatusCode` 映射中空 body 的死分支
  - 非 2xx 响应统一通过读取响应 body 构造 `HttpStatus`，保留错误详情

---

## [0.2.0] - 2026-08-28

### Changed

- **强制告警上下文**：
  - `Card` 构造必须提供 `service`、`node`、`timestamp`、`content`
  - 新增 `Card::node()`、`Card::content()` / `message()` 方法
  - `Card::to_json()` 和 `LarkAlert::send_card()` 会校验必填字段，拒绝空值
  - 卡片布局增加「报警内容」和「报警节点」字段
- Python `Card()` 构造必须传入 `service`、`node`、`timestamp`、`content`

---

## [0.1.0] - 2026-08-28

### Added

#### M1: Rust 核心库与 Python 绑定

- 新增飞书自定义机器人 Webhook 客户端：
  - 支持 `text` 消息
  - 支持 `post` 富文本消息
  - 支持 `interactive card` 卡片消息
- 新增统一卡片样式：
  - 不使用 emoji
  - 仅用 header 颜色区分级别
  - `info=blue`、`success=green`、`warning=orange`、`error=red`、`critical=carmine`
  - 默认卡片元素：标题、摘要、双列字段、自定义元素、详情、底部 note
- 新增可选签名校验：
  - 配置 `secret` 后自动在请求体中附加 `timestamp` 和 `sign`
  - 签名算法与飞书自定义机器人官方文档一致
- 新增生产级网络行为：
  - 默认超时
  - 可配置重试次数
  - 指数退避
  - 连接池复用
- 新增错误类型：
  - 非法 Webhook URL
  - HTTP 请求失败
  - 飞书非 2xx 状态
  - 飞书业务错误码
  - 响应解析失败
  - 重试耗尽
  - 消息校验失败
- 新增 PyO3/maturin Python 绑定：
  - `LarkAlert`
  - `Card`
  - `Severity`
  - `TextMessage`
  - `PostMessage`
- 新增测试：
  - Rust 单元测试
  - Rust mock HTTP 集成测试
  - Python 绑定测试
- 新增文档：
  - README
  - 消息模型与统一样式文档
  - Python 示例

### Changed

- 无（首次发布）

### Fixed

- 无（首次发布）

### Security

- Webhook 签名校验可选开启；未配置 `secret` 时保持与飞书默认行为一致
