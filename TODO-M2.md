# TODO-M2: `lark-alertd` 本地通知服务

> 受验 SHA：8594b436fede69e5188599412e65c4c69e153808

> 对应 PLAN：`PLAN.md` §6 M2、§7 接口契约　状态：已验收
> 程序阶段：P4　事实基准：`lark_alert@9d4b00d`（0.3.0，M1 已提交）、D46（2026-12-09）
> 决策引用：D46、D25（配置热更新）、Q-lark_alert-002（text 审计字段）　前置：M1
> 执行者：todo@lark_alert　验收：plan/main

## 0. 边界

- 做什么：实现 `lark-alertd`（axum/tokio，`service` feature）：`POST /v1/card`、`POST /v1/text`、
  `POST /v1/raw-card`、`GET /healthz`；鉴权、幂等/去重、两级限频、有界发送队列、重试/退避、
  审计 JSONL、STOP、配置 600 + 热更新、受限 raw card。
- 不做什么：不做 TLS/公网/多 webhook；不做持久化去重；不做 systemd/launchd 单元与部署（M3）；
  不改 `Card`/`TextMessage` 现有序列化；不改 M1 的 CLI 行为（可提取共享配置解析，行为必须不变）。
- 禁止改动：`PLAN.md`、本 TODO 的状态字段、`docs/evidence/**`、`docs/agent-questions.md`；
  不把 `axum`/`tokio` 加进默认 feature；不在 daemon 内实现自动部署/远端命令。
- 版本：**保持 0.3.0**。M1–M3 是同一个未发布版本，M3 完成后统一发布/打 tag；M2 不改
  `pyproject.toml`/`uv.lock` 版本。

### 0.1 影响文件

- **影响文件**：
  - `Cargo.toml`
  - `Cargo.lock`
  - `src/lib.rs`
  - `src/api.rs`
  - `src/client.rs`
  - `src/config.rs`
  - `src/cli/run.rs`
  - `src/service/mod.rs`
  - `src/service/state.rs`
  - `src/service/server.rs`
  - `src/service/auth.rs`
  - `src/service/dedup.rs`
  - `src/service/rate_limit.rs`
  - `src/service/audit.rs`
  - `src/service/worker.rs`
  - `src/bin/lark-alertd.rs`
  - `tests/service_http_test.rs`
  - `tests/service_audit_test.rs`
  - `tests/service_config_test.rs`
  - `tests/support/mock_feishu.rs`
  - `docs/http-api.md`
  - `docs/config.md`
  - `docs/operations.md`
  - `README.md`
  - `CHANGELOG.md`
  - `.github/workflows/ci.yml`

## 1. 任务

### T1 共享配置与权限

- **做什么**：
  1. 新增 `src/config.rs`：完整 TOML 模型（`bind`、`webhook_url`、`secret`、`allow_lan`、
     `require_token`、`tokens`、`stop_file`、`max_body_bytes`、`allow_raw_card`、`[dur]`、
     `[rate_limit]`、`[dedup]`、`[audit]`），逐层 `deny_unknown_fields`；提供默认值。
  2. 权限校验：配置文件 600、目录 700（Unix `PermissionsExt`）；过宽直接报错，不打印文件内容。
  3. 语义校验：`bind` 只允许回环或 RFC1918，拒绝 `0.0.0.0`/`::`/公网；`allow_lan=true` 要求
     `tokens` 非空且 name/value 非空；`require_token=true` 也要求 `tokens` 非空（否则服务不可用）；
     token name 唯一；路径 `~` 展开用 `$HOME`。
  4. `src/cli/run.rs` 改用 `crate::config` 的解析与权限检查；M1 的 CLI 行为、退出码、
     不泄漏 secret 的测试必须保持不变。
  5. 配置文件缺失：daemon 启动失败（exit 非 0）；CLI 仍允许无配置（仅 HTTP 模式）。
- **为什么**：M1 的 CLI 配置解析只覆盖子集且是私有的；daemon 需要完整配置，两套解析会漂移。
- **测试**：`tests/service_config_test.rs` 覆盖默认值、未知键、600/700、allow_lan 无 token、
  非私网 bind、token 重名、`~` 展开；CLI 既有配置测试仍绿。
- **DoD**：同一份 `Config` 被 CLI 与 daemon 使用；非法配置错误可读、不含 secret。

### T2 服务骨架、路由与错误映射

- **做什么**：
  1. `Cargo.toml`：`service = ["dep:axum", "dep:tokio", "dep:toml"]`；`[[bin]] name="lark-alertd"
     required-features=["service"]`；依赖按仓内风格 pin 精确版本（axum 0.8.x、tokio 1.x）。
  2. `src/service/mod.rs`：`start(config) -> RunningServer { addr, shutdown() }`，供测试与 bin 用；
    axum `Router` 实现四个端点；404/405 返回契约错误体。
  3. 统一响应：所有成功/失败都带 `X-Request-Id` 与 `ApiResponse` JSON；`ApiError` 增加可选
     `feishu_code`（补全 PLAN §7.4 的“含 feishu_code”，M1 未落）。
  4. 读请求体时手动 enforce 64 KiB（`DefaultBodyLimit::disable()` + 有界读取），超限返回
     413 `payload_too_large`，不是 axum 默认纯文本错误。
  5. `GET /healthz`：`ok/version/uptime_s/stopped/config{loaded_at,reload_ok}/queue{in_flight,depth}/
     counters{sent,failed,rate_limited,deduplicated}`；version 用 `CARGO_PKG_VERSION`。
- **为什么**：M2 的对外行为全部走这一层；契约错误体必须一致，CLI 才能正确映射退出码。
- **测试**：`tests/service_http_test.rs` 覆盖 healthz、404/405、413、未知字段 400、
  `X-Request-Id` 透传/生成。
- **DoD**：错误体与 `docs/http-api.md` 一致；服务可在 `127.0.0.1:0` 启动/优雅停止。

### T3 鉴权、来源限制与 STOP

- **做什么**：
  1. `src/service/auth.rs`：从 `ConnectInfo<SocketAddr>` 取 peer IP；回环判定用 `is_loopback()`。
  2. `allow_lan=false` 时非回环来源一律 403 `forbidden`；`allow_lan=true` 时非回环必须
     `Authorization: Bearer <token>`；`require_token=true` 时回环也要 token。
  3. token 比较用**常量时间**比较（自己实现字节比较即可，不引入新依赖）；未知/错误 token 401
     `unauthorized`，错误信息不区分“未知”与“错误”。
  4. STOP：每个发送端点先 stat `stop_file`；存在 → 503 `stopped`（不降级语义由 CLI 负责）。
     `/healthz` 返回 `stopped=true`，不拒绝。
- **为什么**：默认回环是安全底线；STOP 是人工急停，必须优先于任何发送。
- **测试**：loopback 无 token 200；非回环（用 auth 函数单测构造 peer）403/401；错误 token 401；
  STOP 文件 → 503、删除后恢复；healthz 不受 STOP 阻断。
- **DoD**：任何日志/响应不含 token；STOP 先于解析/限频/发送。

### T4 幂等去重与两级限频

- **做什么**：
  1. `src/service/dedup.rs`：作用域 = token 身份（name 或 `loopback`）+ `idempotency_key`；
     TTL `idempotency_ttl_secs`（默认 600）；只缓存**成功**；重放返回 200
     `deduplicated=true` 与原 `request_id`，不发送、不消耗限频。
  2. 可选内容指纹：`content_window_secs > 0` 时用 `sha256(身份 + 渲染后 payload)` 去重；
     默认 0（关闭）。进程重启丢失去重表（文档写明）。
  3. `src/service/rate_limit.rs`：每 token 与全局两级令牌桶；`per_minute`/`burst` 按配置；
     超限 429 `rate_limited` + `Retry-After`（秒，向上取整）；healthz 豁免。
  4. 顺序固定：STOP → 解析/校验 → 去重 → 限频 → 入队。非法请求不消耗限频。
  5. **并发幂等**：同一 `idempotency_key`（以及开启时的内容指纹）在首个请求完成前必须占位，
     第二个请求不得双发；等首个完成后再判定（成功则 replay，失败则允许发送）或返回 503 `busy`
     让客户端重试。任何失败/超时都必须清除占位，不能假报 `deduplicated=true` 却未发送。
- **为什么**：重复告警和飞书限流是 M2 的主要动机；顺序错会把重放算进额度或漏掉急停。
  并发重试（504 后客户端立刻重发）正是幂等要防的场景。
- **测试**：同 key 两次只发 1 次；失败后同 key 可重试；重放不消耗额度；超过 `per_minute` 429
  且 `Retry-After` 合理；窗口后恢复；内容指纹开关；**两个并发同 key 请求只产生 1 次发送**
  （或第二个收到 503 后重试得到 replay），且不出现假成功。
- **DoD**：去重与限频均有时间可控单测（注入时钟或可配置的短窗口）；并发用例稳定。

### T5 发送队列、重试与 raw card

- **做什么**：
  1. `src/client.rs`：新增**增量** API `send_with_stats<T>(&self, msg) -> Result<SendStats, LarkAlertError>`，
     `SendStats { attempts: u32, elapsed_ms: u64 }`；现有 `send` 语义不变（内部复用之）。
  2. `src/service/worker.rs`：`max_in_flight` 个阻塞工作线程 + 有界 `sync_channel(queue_depth)`；
     满 → 503 `busy`（可带 `Retry-After: 1`）；handler 用 `oneshot` + `total_deadline_secs`
     等结果，超时 → 504 `upstream_timeout`（发送可能仍在后台完成，文档写明 at-least-once）。
     `queued` 计数必须**先加后 send**（失败回滚），dispatcher 用 `saturating_sub`，避免
     healthz 的 `depth` 瞬时回绕成 `u64::MAX`。
  3. 错误映射：`LarkAlertError::Business{code}` → 502 `upstream_business_error` + `feishu_code`；
     HTTP/网络 → 502 `upstream_error`；超时 → 504；`Validation` → 400 `invalid_request`。
  4. raw card（`allow_raw_card=false` 默认）：校验 `schema=="2.0"`、`header.template` 属于五色、
     递归只允许 `tag ∈ {div,note,hr,markdown,plain_text,lark_md}`，拒绝 `button/action/image/
     open_url/url/href` 与超 64 KiB → 400 `raw_card_invalid`；关闭时 403 `forbidden`。
     通过后包成 `{"msg_type":"interactive","card":…}` 发送。
- **为什么**：daemon 不能阻塞 tokio runtime；重试次数/耗时必须进审计，否则“发了没发出去”无法复盘。
- **测试**：mock 飞书 200/500/11232/慢响应；断言 attempts、502/504、`feishu_code`；队列满 503；
  raw card 开关与元素白名单。
- **DoD**：单次请求有明确 deadline；worker 退出时 `shutdown` 不丢已入队任务（或明确记录丢弃数）。

### T6 审计 JSONL

- **做什么**：
  1. `src/service/audit.rs`：目录 700、文件 600，按 UTC 日切 `audit-YYYY-MM-DD.jsonl`，
     `O_APPEND` 单行写入，保留 `retain_days`（默认 14），启动/日切时清理旧文件。
  2. 字段按 PLAN §7.6：`ts, request_id, source_ip, token, endpoint, template, service, node,
     level, idempotency_key, deduplicated, outcome, http_status, feishu_code, attempts,
     latency_ms, content_sha256, content_bytes`。
  3. 默认不记正文（`include_content=false`）；**永不记** webhook/secret/Bearer token；
     `content_sha256/bytes` 对渲染后的 Feishu payload 计算。
  4. `config_reload` / `config_reload_failed` / `busy` / `rate_limited` 也写审计，缺省字段为 null。
  5. 写审计失败：stderr + 内存错误计数，不阻断发送。
- **为什么**：审计是“告警是否真的发出去”的唯一凭证；脱敏是硬约束。
- **测试**：`tests/service_audit_test.rs` 解析 JSONL，断言字段、脱敏、日切/保留、写失败不 panic。
- **DoD**：审计行 < 4 KiB 且可被 `serde_json` 解析；默认 grep 不到 webhook/secret/token/正文。

### T7 配置热更新（D25）

- **做什么**：
  1. mtime 变化（每个请求 cheap stat，变化才解析）或 SIGHUP 触发重载；成功后新请求使用新配置。
  2. 解析/权限/语义失败：**保留旧配置**，进程不退出，审计一条 `config_reload_failed`
     （含原因，不含 secret），`healthz.config.reload_ok=false`。
  3. 限频、去重窗口、重试、STOP 路径、审计保留天数等运行参数全部热更新；token 列表也热更新。
  4. `bind` 不可热更新（需重启）；文档写明。
- **为什么**：D25 要求所有阈值/配置热更新，非法配置保留旧值并告警。
- **测试**：改 TTL/限频后新值生效；写坏 TOML 后旧值仍生效且审计出现失败；恢复后
  `reload_ok=true`。
- **DoD**：热更新不丢在途请求；重载并发安全（单飞，不重复解析）。

### T8 文档、CI 与回归

- **做什么**：
  1. `docs/http-api.md` 定稿：新增 `feishu_code`、`Retry-After`、healthz 字段、raw card 规则。
  2. `docs/config.md` 定稿：每个字段的类型/默认值/是否热更新；安全约束。
  3. 新增 `docs/operations.md`：启动/停止、healthz、审计查看、STOP、SIGHUP、常见 4xx/5xx 排查；
     明确“本地 daemon 不替代 CLI 降级直发”。
  4. README 增加服务端用法；CHANGELOG 0.3.0 补 M2 条目（不新增版本号）。
  5. `.github/workflows/ci.yml`：在现有默认测试外增加
     `cargo test --locked --features "cli service"` 与对应 clippy；保留只跑 push。
- **为什么**：M3 的部署单元直接依赖这些文档；CI 不覆盖 service 就等于没有回归。
- **测试**：上述命令全绿；文档字段与 `Config`/`ApiError` 一一对应。
- **DoD**：M1 的 CLI/模板测试数量不减少；默认 `cargo test --locked` 仍不编译 axum/tokio。

## 2. 测试计划

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --features "cli service" -- -D warnings
cargo test --features "cli service"
cargo test --locked                      # 默认 features 回归
cargo build --locked --features "cli service" --bins

# 手工冒烟（本地 mock 或测试群）
./target/debug/lark-alertd --config /tmp/lark-alert-test/config.toml &
curl -s 127.0.0.1:18888/healthz | jq .
curl -s -X POST 127.0.0.1:18888/v1/text -H 'content-type: application/json' \
  -d '{"text":"m2 smoke","service":"lark_alert","node":"dev","level":"info"}' | jq .
lark-alert --endpoint http://127.0.0.1:18888 text "via cli" --json
```

- 所有飞书请求打到 `tests/support/mock_feishu.rs` 的本地 mock（`TcpListener`），不访问真实网络。
- 时间相关测试用短 TTL/窗口（≤2s），避免 1s 级退避把测试拖长；需要退避的用例把
  `max_retries` 设为 0 或 1。

## 3. 验收标准

- [x] 回环无 token 可发；`allow_lan=true` 时非回环无 token → 403/401，错误 token → 401；token 常量时间比较。
- [x] 相同 `idempotency_key` 第二次 → 200 `deduplicated=true`，mock 只收到 1 次；失败请求不缓存，可重试。
- [x] 两个并发同 key 请求不会双发：最多 1 次发送；第二个要么 replay，要么 503 `busy` 后重试得到 replay；不得假成功。
- [x] `healthz.queue.depth` 在入队/派发瞬时不得回绕成巨大值（计数先加后发 + saturating 减）。
- [x] 超过每 token 限频 → 429 + `Retry-After`；去重重放不消耗额度；窗口后恢复。
- [x] mock 飞书 500 / 11232 / 慢响应：分别映射 502 `upstream_error`、502 `upstream_business_error` + `feishu_code`、504；审计 `attempts/latency_ms` 正确。
- [x] 队列满 → 503 `busy`；`healthz.queue` 反映 in_flight/depth；shutdown 行为符合文档。
- [x] `STOP` 存在 → 发送端点 503 `stopped`，healthz `stopped=true`；删除后恢复。
- [x] raw card 默认 403；开启后合法卡片 200，含 button/action/image/open_url/url/href → 400 `raw_card_invalid`。
- [x] 非法配置热更新：旧值继续生效、审计 `config_reload_failed`、`reload_ok=false`、进程不退出；合法更新生效。
- [x] 审计 JSONL 可解析，默认不含 webhook/secret/token/正文；目录 700、文件 600；日切与保留天数生效。
- [x] `cargo test --features "cli service"`、clippy、fmt 全绿；M1 的 40+16+13 测试不减少。
- [x] 默认 `cargo test --locked` 通过，且默认构建不引入 axum/tokio；版本仍为 0.3.0。

## 4. 证据要求

```text
evidence_run(repo="lark_alert", milestone="M2", command="cargo test --features \"cli service\"")
evidence_run(repo="lark_alert", milestone="M2", command="cargo clippy --all-targets --features \"cli service\" -- -D warnings")
evidence_run(repo="lark_alert", milestone="M2", command="cargo fmt --all -- --check")
evidence_run(repo="lark_alert", milestone="M2", command="cargo test --locked")
```

- 另附一次手工服务冒烟（healthz/card/text/401/429/STOP）的 curl 输出；审计文件脱敏 grep 结果。

## 5. 兼容性与回滚

- `service` 是可选 feature；默认库、Python wheel、M1 CLI 构建不变。
- 版本保持 0.3.0；若 M2 需要破坏性改动，先 `ask` plan，不在实现中自行改契约。
- 回滚：停 daemon；生产方继续用 `lark-alert` CLI 直发（M1 能力），不依赖服务。

## 6. 提交与交付

- 由 `todo@lark_alert` 提交；`commit_request` 后等用户批准，**不 push**。
- 交付给 `main`：M2 验收结果、启动/健康检查/审计路径、配置样例、已知限制
  （去重不持久、超时可能已送达、多 webhook 未实现）。
- M3（systemd/launchd 与部署）不在本 TODO 内；部署只走 `ops@infra`。

## 验收记录

- 2026-12-09T13:42:26.983Z **打回** by plan — head 8594b436 (dirty)
  - 说明: M2 整体质量高（14 HTTP + 8 config + 7 audit 等全绿，clippy/fmt/默认测试通过，文档与契约一致），但有 2 个需要修的实现缺陷：  1. 阻塞（幂等并发）：同一 `idempotency_key` 的两个并发请求会双发。我实测：mock 飞书 sleep 1s，两个并发 `POST /v1/text`（同 key）返回均为 `deduplicated:false`，mock 收到 2 次请求。当前只在成功后 `remember`，没有 in-flight 占位；这正是 504 后客户端立刻重发时最危险的重复告警场景。要求：同 key（及开启时的内容指纹）在首个请求完成前占位；第二个请求在首个完成后 replay，或返回 503 `busy` 让客户端重试；任何失败/超时清除占位，不得假报 `deduplicated=true`。已写入 TODO-M2 T4 与验收框。 2. 阻塞（队列计数）：`Worker::try_enqueue` 先 `try_send` 后 `queued.fetch_add(1)`，dispatcher 可能先 `fetch_sub` 导致 u64 下溢，healthz `queue.depth` 瞬间变成巨大值。要求先加后 send（失败回滚），dispatcher 用 `saturating_sub`。已写入 T5 与验收框。  3. 非阻塞但请一并修：`require_token=true` 且 `tokens=[]` 时当前能启动但所有请求 401（含回环），服务不可用；`Config::validate` 应在该组合下直接拒绝启动，并补配置测试。已写入 T1。  其余（鉴权常量时间、STOP 顺序、限频、审计脱敏/日切、raw card 白名单、热更新保留旧值、SIGTERM 退出、文档）复核通过。修好后重跑证据并 `milestone_complete`。

- 2026-12-09T13:48:29.623Z **通过** by plan — head 8594b436 (dirty)
  - 依据: cargo test --locked (exit 0)
  - 说明: 验收通过（plan@lark_alert，2026-12-09）。独立复跑：64+16+7+9+16+13 全绿，clippy/fmt/default --locked exit 0。并发同 key 实测：并发两请求得到 [200,503]（Retry-After:1），mock 仅 1 次；重试同 key 返回 200 deduplicated=true 且 request_id 与首个一致，mock 仍 1 次；healthz queue={depth:0,in_flight:0}, counters={sent:1,deduplicated:1}。queue 计数先加后发 + saturating；require_token 空 tokens 启动即拒绝。鉴权/STOP/限频/审计脱敏/raw card/热更新与文档复核通过。M2 交付：lark-alertd 四端点服务、service feature、共享 config、send_with_stats、审计与热更新。 注意：最新证据之后工作区又发生了变化，建议重新跑 evidence_run。

