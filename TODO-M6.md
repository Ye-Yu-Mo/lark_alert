# TODO-M6: 告警 feed：daemon sent-only 写入 + 共享 redact + `feed-emit` helper（D144 / infra M40 协同）

> 受验 SHA：4e565179f3ef52a4fa03cbc79fbbf2b04678f7da

> 对应 PLAN：`PLAN.md` §6 M6　状态：已验收
> 程序阶段：P4　事实基准：`lark_alert@df79943`（0.3.0，M1–M5 已提交）
> 决策引用：D144（Q-root-089..093 全 A）、D25（热更新）　前置：M5；协同：infra M40
> 执行者：todo@lark_alert（test 先写 red）　验收：plan/main
> 规范（冻结契约）：`docs/feed.md`（`alerts-feed-v1`）——实现与测试以它为准，本文件是任务拆分。

## 0. 边界

- **做什么**：
  1. 共享模块 `src/feed.rs`（默认 feature 可用）：`redact`、`normalize_for_fingerprint`、
     `fingerprint`、`FeedInput`/`FeedRecord`/`FeedError`、`build_record`/`build_line`
     （title≤200/summary≤500 字符、紧凑 JSON ≤2048 字节）、`emit`（`flock` + `O_APPEND`
     + UTC 日切轮转 + 保留清理 + 700/600 权限）、`now_ts()`。不新增 crate 依赖。
  2. `[feed] enabled(默认 false)/path(默认 ~/data/alerts/feed.jsonl)/retain_days(默认 14)`
     严格 TOML 配置，加入 `Config`；校验与热更新沿用现有机制。
  3. `lark-alertd` 仅在发送成功（`outcome=sent`）后写一行（`source=lark-alertd`），映射见
     `docs/feed.md` §10；写失败只 stderr + `healthz.counters.feed_errors`，不改变 200 响应；
     成功计 `feed_written`；`enabled=false` 不碰文件系统。
  4. `lark-alert feed-emit` 子命令（库 helper 同一实现）：不发 HTTP、不依赖 daemon，
     路径 `--path` > 配置 `[feed].path` > 默认，`retain_days` 同理，不受 `enabled` 门控；
     写失败退出码 8（`EXIT_FEED_FAILED`）。`--direct` 直发路径不自动写 feed。
  5. Golden fixture `tests/fixtures/alerts_feed_golden.json`（`docs/feed.md` §9 的 15 类用例），
     Rust 测试与 infra `alerts_feed.py` 共用。
  6. 文档：`docs/feed.md` 校对、`docs/config.md`、`docs/http-api.md`、`docs/operations.md`、
     `docs/runbook.md`、`README.md`、`deploy/config.example.toml`、`CHANGELOG.md`（0.3.0 未发布 Added）。
- **不做什么**：不做 relay/expected 分类/Orca automation（infra M40）；不改告警内容/路由/模板；
  不改既有 HTTP 请求字段、既有错误码、`text/card/health` 行为与退出码 0–7；不写 Python 绑定；
  不改历史 `docs/evidence/**`、`docs/agent-questions.md`、`PLAN.md`、`TODO-M6.md` 状态字段；
  不部署、不 ssh、不 push、不打 tag；不新增 crate、不改 `Cargo.lock`。
- **禁止改动**：`PLAN.md`、本 TODO 的状态/验收记录、`docs/agent-questions.md`、`docs/evidence/**`、
  `.git/**`、`.workflow/**`、其它仓。

### 0.1 影响文件

- **影响文件**：
  - `src/feed.rs`
  - `src/lib.rs`
  - `src/config.rs`
  - `src/api.rs`
  - `src/service/server.rs`
  - `src/service/state.rs`
  - `src/cli/args.rs`
  - `src/cli/run.rs`
  - `tests/fixtures/alerts_feed_golden.json`
  - `tests/feed_test.rs`
  - `tests/feed_cli_test.rs`
  - `tests/feed_service_test.rs`
  - `tests/service_config_test.rs`
  - `docs/feed.md`
  - `docs/config.md`
  - `docs/http-api.md`
  - `docs/operations.md`
  - `docs/runbook.md`
  - `README.md`
  - `deploy/config.example.toml`
  - `CHANGELOG.md`

### 0.2 冻结的公共 API / 行为（test 与 todo 都按此写）

- `lark_alert::feed`（`src/lib.rs` 无条件 `pub mod feed;`）：
  - `pub fn redact(input: &str) -> String;`
  - `pub fn normalize_for_fingerprint(input: &str) -> String;`
  - `pub fn fingerprint(service: &str, idempotency_key: Option<&str>, title: &str, summary: &str) -> String;`
    （入参假定已是 `docs/feed.md` §4 处理后的最终字段值，只做 §5 归一化 + sha256 前 16 hex）
  - `pub struct FeedInput { pub ts: String, pub source: String, pub service: Option<String>,
    pub node: Option<String>, pub level: Option<String>, pub idempotency_key: Option<String>,
    pub title: String, pub summary: String }`
  - `pub struct FeedRecord`：`schema: u8, ts, level, service, node, source,
    idempotency_key: Option<String>, title, summary, fingerprint`（字段全 pub，声明顺序即 JSON 顺序，
    可 `Serialize`/`Deserialize`）
  - `pub enum FeedError { InvalidInput(String), InvalidLevel(String), Io(String) }`
    （`Display` + `std::error::Error`）
  - `pub fn now_ts() -> String;`（UTC `YYYY-MM-DDTHH:MM:SSZ`）
  - `pub fn build_record(input: &FeedInput) -> Result<FeedRecord, FeedError>;`
  - `pub fn build_line(input: &FeedInput) -> Result<String, FeedError>;`
  - `pub fn emit(path: &std::path::Path, retain_days: u32, input: &FeedInput) -> Result<FeedRecord, FeedError>;`
- 配置：`Config.feed: FeedConfig { enabled: bool, path: String, retain_days: u32 }`，默认
  `false` / `"~/data/alerts/feed.jsonl"` / `14`，`#[serde(default, deny_unknown_fields)]`；
  校验 `path` 非空且可 `expand_home`、`retain_days >= 1`。
- `HealthCounters` 追加 `feed_written: u64`、`feed_errors: u64`（恒序列化）。
- CLI：`Command::FeedEmit(FeedEmitArgs)`，退出码常量 `EXIT_FEED_FAILED = 8`；
  `feed-emit` 在 `run()` 中先于 endpoint 解析分派（不校验/不连接 endpoint）。
- 所有算法细节（5 趟脱敏、归一化、指纹、截断、2048 字节保护、轮转/清理、`[feed]` 校验、
  daemon 映射）逐字以 `docs/feed.md` 为准；有歧义先 `ask(to="plan")`，不要自行改规范。

## 1. 任务

### T1（red，test 角色）golden fixture + 三套失败测试

- **做什么**（只写测试与 fixture，不改生产源码）：
  1. 新增 `tests/fixtures/alerts_feed_golden.json`：按 `docs/feed.md` §9 结构写齐 §9 的 15 类用例
     （每类 ≥1 条；redaction 每类 canary 单独成条便于定位）。`expect.fingerprint` 与
     `expect.summary`（2048 字节保护那条）按 `docs/feed.md` 用独立参考脚本（如 `/tmp` 下 Python
     `hashlib`，不入库）算出，不要猜；fixture 中**不得**出现真实 webhook/token，只用 `CANARY-…` 假值。
  2. 新增 `tests/feed_test.rs`（默认 feature 可编译）：读 golden fixture（`include_str!` 或
     `CARGO_MANIFEST_DIR` 路径），对每条调 `build_line` / `build_record` 断言解析后 JSON 与
     `expect` 深度相等、行 ≤2048 字节、字段顺序与 §2 一致；再补规范里的单测：
     `redact` 幂等（`redact(redact(s)) == redact(s)`）、`normalize_for_fingerprint` 的关键样例、
     `build_line` 非法 ts / 非法 level / 空 source 返回 `FeedError`、`emit` 的
     `retain_days=0` 报 `InvalidInput` 且不建不删。
  3. 新增 `tests/feed_service_test.rs`（`#![cfg(feature = "service")]`，复用
     `tests/support/mock_feishu.rs`）：
     - `[feed] enabled=true, path=<temp>/feed.jsonl`：`/v1/card`(alert)、`/v1/text`、`/v1/raw-card`
       mock 成功 → 各写一行，字段/映射符合 §10（card 的 title/summary/service/node/level，
       text 首行/title，简单模板无 title → `simple`，raw-card header 提取），行 JSON 解析正确、
       `source=lark-alertd`、`ts` 匹配格式；
     - 失败路径不写：mock 返回 11246/500、STOP、429 限频、busy（如需）、invalid_request、
       idempotency 重放命中 dedup → 均无新增行；
     - 默认/未配置 `[feed]`（enabled=false）→ 目录/文件都不创建；`enabled=false` 时也不写；
     - 脱敏：请求 title/summary 带 URL / `token=…` / Bearer / JWT / `api_key=…` canary，feed 行
       不含原文且含 `<redacted>`；feed 行 ≤2048 字节；
     - 写失败不阻断：把 `[feed].path` 指向一个**已存在的目录**（open append 失败）或不可写路径 →
       mock 成功时 HTTP 仍 200 `ok:true`、`healthz.counters.feed_errors` 增长、`feed_written=0`；
     - `healthz.counters` 有 `feed_written`/`feed_errors` 且计数正确；
     - 热更新：改写配置 mtime（`support::touch`）+ `enabled=true`/path 切换/`retain_days` 变化 →
       下一个请求生效（写新 path）；非法 `[feed]`（`retain_days=0`、未知键）→ 保留旧配置、请求仍用
       旧 feed 行为、`healthz.config.reload_ok=false`；
     - 权限：feed 文件 600、目录 700；
     - 轮转/清理：先用构造的旧 `ts` 调库 `emit` 造历史归档（或先写 `feed.jsonl` 并把 mtime 设为
       昨天，或经 `lark_alert::feed::emit` 传两天的 ts + 文件 mtime 调整），断言日切归档名
       `feed-YYYY-MM-DD.jsonl`、`retain_days=14` 只删 `< today-14` 的归档、不删活动/锁/无关文件；
       如果仅靠 HTTP 端点难注入 `ts`，轮转细节可在 `tests/feed_test.rs` 直接用 `emit`+显式 `FeedInput.ts`
       覆盖（HTTP 测试只断言当天追加一行即可，避免改时钟）。
  4. 新增 `tests/feed_cli_test.rs`：用 `env!("CARGO_BIN_EXE_lark-alert")` 跑
     `feed-emit --source test-src --service svc --node leaf --level error --title t --summary s --path <tmp>/feed.jsonl --json`
     → 退出 0、stdout JSON 含 `ok/path/ts/fingerprint`、文件新增一行且内容符合 golden 规则；
     不传 `--path` 但 `--config` 的 `[feed].path` 指向临时文件 → 写配置路径（`enabled=false` 时
     也照写）；`--path` 覆盖配置；`--retain-days 0` / 缺 `--source` / 非法 `--level` → 退出 2；
     `--path` 指向目录 → 退出 8 且 stderr 不含 secret/原文；`--config` 不存在 → 退出 2；
     确认不向任何 endpoint 发请求。
  5. 更新 `tests/service_config_test.rs`：`[feed]` 默认值（false / `~/data/alerts/feed.jsonl` / 14）、
     合法解析、未知键拒绝、`retain_days=0` 与空 path 拒绝、`~other/x` 拒绝、旧配置无 `[feed]`
     仍可解析。
- **为什么**：先把 `docs/feed.md` 契约固化成可执行断言；golden fixture 同时是 infra
  `alerts_feed.py` 的对照物。
- **DoD**：上述新测试在实现前确实失败（red），失败原因指向缺失的模块/类型/行为；fixture 通过 JSON
  解析且 15 类用例齐全；把 fixture 的 sha256 记进 handoff。

### T2（green）共享 `src/feed.rs` 核心

- **做什么**：
  1. 实现 `docs/feed.md` §3（5 趟 `redact`）、§4（字段归一化）、§5（`normalize_for_fingerprint`/
     `fingerprint`）、§6（`build_record`/`build_line` 与 2048 字节保护）、§7（`emit`：目录 700/
     文件锁 600、`flock` 排他、`O_APPEND` 单次写、UTC 日切归档、保留清理、`~` 展开）、§12 公共 API。
  2. `flock` 用 `#[cfg(unix)] extern "C" { fn flock(fd: i32, operation: i32) -> i32; }`
     （`LOCK_EX = 2`，`LOCK_UN = 8`；drop 时解锁/关闭），非 unix 退化为无锁；不新增 crate。
     锁文件 `<path>.lock` 用 `OpenOptions` create+write mode 600；目录/文件/锁均 best-effort
     `chmod`。`now_ts()` 复用/复制 `api.rs` 的 UTC 秒格式化（`YYYY-MM-DDTHH:MM:SSZ`）。
  3. `src/lib.rs` 无条件 `pub mod feed;`（默认 feature 可用）。
- **DoD**：`tests/feed_test.rs`（golden + 单测）全绿；`cargo test --locked`（默认 feature）通过。

### T3（green）配置 `[feed]` 与校验/热更新

- **做什么**：
  1. `src/config.rs`：新增 `FeedConfig`（`enabled=false`、`path="~/data/alerts/feed.jsonl"`、
     `retain_days=14`、`#[serde(default, deny_unknown_fields)]`）并挂到 `Config.feed`；
     `Config::validate` 校验 `path` 非空、`expand_home` 可解析、`retain_days >= 1`；加
     `Config::feed_path() -> Result<PathBuf, ConfigError>`（`expand_home(&self.feed.path)`）。
  2. `src/lib.rs` 导出 `FeedConfig`（与其它 `*Config` 一起）。
  3. 热更新不新增机制：现有 `ConfigStore` 整体重载即生效；确保失败路径保留旧 `feed`。
- **DoD**：`tests/service_config_test.rs` 新增断言全绿；既有 config 测试不变。

### T4（green）daemon 接线（sent-only / 计数 / 不阻断）

- **做什么**：
  1. `src/api.rs`：`HealthCounters` 追加 `feed_written: u64`、`feed_errors: u64`。
  2. `src/service/state.rs`：`Counters` 增加 `feed_written`/`feed_errors`（`AtomicU64`），
     扩展 `snapshot()` 或提供单独 getter（同步改 server.rs 唯一调用点）。
  3. `src/service/server.rs`：
     - `Prepared` 增加 feed 所需字段（title/summary 的原始值或 `Option<(String,String)>`；按
       `docs/feed.md` §10 在 `prepare()` 从 `CardFields`/`TextRequest`/`RawCardRequest` 提取）；
     - 在 `Ok(stats)` 分支、`audit.record` 之后：若 `config.feed.enabled`：
       `let path = config.feed_path()`；构造 `FeedInput { ts: feed::now_ts(), source:
       "lark-alertd".into(), service, node, level, idempotency_key, title, summary }`，调
       `feed::emit(&path, config.feed.retain_days, &input)`；`Ok(_)` → `feed_written += 1`；
       `Err(e)` → `feed_errors += 1` + `eprintln!("lark-alertd: feed write failed: {e}")`；
       无论 feed 结果都继续返回 200 `ok:true`。`enabled=false` 时完全不调用 `emit`。
     - `/v1/card` 的 title 空则模板名（`prepared.template`），summary 空则 `fields.markdown`；
       text 的 title 取第一行（空则 `text`，再不行原文）、summary 取全文；raw-card 从
       `card.header.title.content` / `card.header.subtitle.content` 取字符串，否则 `raw-card` / 空串。
     - `health()` 填新计数。
  4. `docs/http-api.md` 同步 `healthz.counters` 新字段（与实现同提交）。
- **DoD**：`tests/feed_service_test.rs` 全绿；既有 `service_http_test`/`service_audit_test` 不回归。

### T5（green）`lark-alert feed-emit` CLI

- **做什么**：
  1. `src/cli/args.rs`：`Command::FeedEmit(FeedEmitArgs)`；参数 `--source`（必填）、`--service`、
     `--node`、`--level`（复用 `LevelArg`）、`--title`、`--summary`、`--idempotency-key`、`--path`、
     `--retain-days`（u32）、`--json` 复用全局 flag。
  2. `src/cli/run.rs`：
     - `run()` 在 `resolve_endpoint` 之前分派 `Command::FeedEmit`（不解析/不连接 endpoint；
       `load_config` 仍按全局 `--config` 读取，配置错误退出 2）。
     - 解析：`--source` trim 后空 → 退出 2；`--level` 由 `LevelArg` 转字符串；`--retain-days 0` →
       退出 2；path = `--path` > 配置 `config.feed_path()` > 默认 `~/data/alerts/feed.jsonl`
       （用 `expand_home` 展开）；retain = `--retain-days` > 配置 `config.feed.retain_days` > 14；
       不检查 `[feed].enabled`。
     - 调 `feed::emit`：成功 → 退出 0，`--json` 输出
       `{"ok":true,"path":…,"ts":…,"fingerprint":…}`（路径按解析后绝对/展开路径），否则单行
       `feed ok <fp> <path>`；失败 → 退出 `EXIT_FEED_FAILED`(8)，`--json` 输出
       `{"ok":false,"error":{"code":"feed_write_failed","message":…}}`，消息只含路径/IO 原因，
       不含 title/summary/secret。
     - 新增 `pub const EXIT_FEED_FAILED: i32 = 8;`。
  3. `docs/http-api.md`?（CLI 文档在 README/docs/feed.md §11 已写）校对即可；保留 `--direct` 不写 feed。
- **DoD**：`tests/feed_cli_test.rs` 全绿；既有 `tests/cli_test.rs` 不回归。

### T6（green）文档、示例与 CHANGELOG

- **做什么**：
  1. `docs/feed.md`：校对实现与规范一致（若实现中发现规范需澄清，先 `ask(to="plan")`，
     不要静默偏离）；补「golden fixture 位置与 infra 同步说明」。
  2. `docs/config.md`：示例加 `[feed]` 块；字段表加 `feed.enabled` / `feed.path` /
     `feed.retain_days`（默认值、热更新=是、校验）；安全约束补 feed 脱敏/权限/轮转；
     说明 `enabled` 只门控 daemon，`feed-emit` 不受其门控。
  3. `docs/http-api.md`：`healthz.counters` 追加 `feed_written`/`feed_errors`；全局说明 M6 追加
     字段与 sent-only feed。
  4. `docs/operations.md` / `docs/runbook.md`：feed 巡检（文件/权限/行数/轮转/`feed_errors`/
     `journalctl` 关键字 `feed write failed`）、常见故障（写失败不影响发送；目录不可写；
     历史归档命名；锁文件 `feed.jsonl.lock` 勿删）、与 infra relay 的关系（本仓只写）。
  5. `deploy/config.example.toml`：追加 `[feed]` 示例（默认 `enabled = false`，路径/保留注释）。
  6. `README.md`：CLI 章节加 `feed-emit` 简要用法（直发 sender 先发成功再写 feed）与
     `docs/feed.md` 链接。
  7. `CHANGELOG.md` `[0.3.0] - 未发布` 的 `Added` 补 M6 条目（feed 模块/`[feed]`/daemon feed/
     `feed-emit`/healthz 计数/退出码 8；不升版本号）。
- **DoD**：文档样例与实际输出一致（测试/命令可复核）；`git diff` 不触及非影响文件。

## 2. 测试计划

- **Red（test 角色）**：`cargo test --locked --features "cli service" --test feed_test --test feed_service_test --test feed_cli_test --test service_config_test`（新测试失败）。
- **Green（todo 角色）**：
  ```bash
  cargo test --locked --features "cli service"
  cargo test --locked
  cargo clippy --all-targets --locked --features "cli service" -- -D warnings
  cargo fmt --all -- --check
  ```
- **Verify（test 角色）**：同 Green 四命令；补 `sha256sum tests/fixtures/alerts_feed_golden.json`
  （macOS `shasum -a 256`）记录；确认测试文件与 red 时一致（todo 不得改测试）。
- **回归**：`cargo test --locked`（默认 feature，不含 axum/tokio）与既有测试全部仍通过。

## 3. 验收标准

- [x] `cargo test --locked --features "cli service"` 全绿；`tests/feed_test.rs` 覆盖
      `docs/feed.md` §9 全部 15 类 golden 用例，以及 redact 幂等、非法输入、`emit` 校验。
- [x] `cargo test --locked`（默认 feature）全绿；`cargo clippy --all-targets --locked
      --features "cli service" -- -D warnings` 与 `cargo fmt --all -- --check` 通过。
- [x] daemon sent-only：成功写一行且映射符合 §10；dedup/failed/stopped/rate_limited/busy/
      invalid_request/upstream_timeout 不写；`enabled=false` 不建目录/文件。
- [x] 写失败不阻断：HTTP 仍 200 `ok:true`、`feed_errors` 增长、stderr 安全；成功后
      `feed_written` 增长；`healthz.counters` 含两字段。
- [x] `[feed]` 严格 TOML：默认 false/`~/data/alerts/feed.jsonl`/14；未知键、`retain_days=0`、
      空 path、`~user/x` 拒绝；enabled/path/retain_days mtime 热更新立即生效；非法配置保留旧值 +
      `reload_ok=false`。
- [x] 脱敏 canary（URL/DSN/token/secret/password/api_key/webhook/signature/cookie/Bearer/Basic/
      JWT/长 hex）在 golden 与 service 端到端均不泄露；title≤200、summary≤500 字符、
      行 ≤2048 字节；指纹按 §5（key 路径/归一化/跨 service 区分）。
- [x] 轮转/清理/权限：日切归档 `feed-YYYY-MM-DD.jsonl`；`retain_days=14` 只删 `< today-14`；
      不删活动/锁/无关文件；目录 700、文件与锁 600；锁下追加不产生半行。
- [x] CLI `feed-emit`：成功 0（`--json` 字段齐全）；空 source / 非法 level / retain-days 0 →
      2；写失败 → 8 且不泄露原文；路径/保留优先级正确；不发任何 HTTP 请求；`--direct` 不写 feed。
- [x] 文档（config/http-api/operations/runbook/README/CHANGELOG/config.example.toml）与实现一致；
      无新 crate 依赖、`Cargo.lock` 未改。
- [x] `git diff --name-only` 未超出 §0.1 影响文件；golden fixture sha256 已记录并交 plan 报 main。

## 4. 证据要求

```text
evidence_run(repo="lark_alert", milestone="M6",
  command="cargo test --locked --features \"cli service\"")
evidence_run(repo="lark_alert", milestone="M6",
  command="cargo test --locked")
evidence_run(repo="lark_alert", milestone="M6",
  command="cargo clippy --all-targets --locked --features \"cli service\" -- -D warnings")
evidence_run(repo="lark_alert", milestone="M6",
  command="cargo fmt --all -- --check")
```

另附：golden fixture sha256、`git diff --stat`、daemon 端到端测试关键断言摘要（不含真实 secret）。
证据写入 `docs/evidence/**` 由 evidence_run 管理，不手改。

## 5. 兼容性与回滚

- 新增 `lark_alert::feed` 模块（默认 feature 可用）、`[feed]` 可选配置段（默认关闭）、
  `healthz.counters` 追加两个字段、`lark-alert feed-emit` 子命令与退出码 8——均为向后兼容增量；
  现有 `text/card/health`、错误码、HTTP 请求字段、审计格式、模板不变。
- 未配置 `[feed]` 的实例行为与之前完全一致；feed 写失败不改变发送结果。
- 回滚：回退 M6 提交并由 ops 重部署上一版二进制；已写 `~/data/alerts/feed.jsonl*` 仅为旁路数据，
  可保留或按 infra runbook 清理，不影响告警发送链路。

## 6. 提交与交付

- TDD：test 先写 red（handoff + `git diff` + fixture sha256）→ plan 审阅 → todo green →
  test verify（含测试文件哈希未变）→ plan `milestone_accept` → `commit_request` → 批准后 `commit`。
- plan 在验收/提交后向 main 报：M6 结论、commit SHA、golden fixture 路径与 sha256
  （供 plan@infra 的 `alerts_feed.py` 与 `tests/fixtures/alerts_feed_golden.json` 逐字节复用）、
  部署交接要点（ops 在 leaf 18888 配置 `[feed] enabled=true`，18889 不启用）。
- 提交经用户/main 批准；**不要 push**。

## 验收记录

- 2026-12-21T04:23:10.401Z **通过** by plan — head 4e565179 (dirty)
  - 依据: cargo fmt --all -- --check (exit 0)
  - 说明: verify E6–E9 全绿；tests/fixture sha256 与 red handoff 一致；golden 40/40 独立复核一致；docs/feed.md 规范、sent-only/失败不阻断/热更新保留旧值/轮转权限/CLI 退出码 8 均覆盖；无新 crate。

