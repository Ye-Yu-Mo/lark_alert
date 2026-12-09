# TODO-M1: 契约、模板与 lark-alert CLI（直发）

> 受验 SHA：4196cf21f59e6cc5d0fee167457e959e04327849

> 对应 PLAN：`PLAN.md` §6 M1、§7 接口契约　状态：已验收
> 程序阶段：P4　事实基准：`lark_alert@f3b057d`（0.2.2）、D46（2026-12-09）
> 决策引用：D46（HTTP/JSON、本地服务、CLI 降级直发）　前置：无
> 执行者：todo@lark_alert　验收：plan/main

## 0. 边界

- 做什么：冻结 `lark-alert-http-v1` 请求/响应类型与错误码；实现 `alert`/`simple`/`report`
  三个模板；实现 `lark-alert` CLI（`text`/`card`/`health`，服务不可用降级直发）；补齐三份文档。
- 不做什么：不实现 HTTP 服务（M2）；不实现鉴权/限频/去重/审计（只在文档定死，M2 实现）；
  不改现有 `Card`/`TextMessage`/`PostMessage` 的 JSON 形状与必填校验；不改 Python 绑定行为；
  不做部署、systemd/launchd、远端命令。
- 禁止改动：`PLAN.md`、本 TODO 的状态字段、`docs/evidence/**`、`docs/agent-questions.md`；
  不把 `axum`/`tokio` 加进默认 feature；不改 `Cargo.lock` 以外的锁文件。

### 0.1 影响文件

- **影响文件**：
  - `Cargo.toml`
  - `Cargo.lock`
  - `pyproject.toml`
  - `uv.lock`
  - `src/lib.rs`
  - `src/api.rs`
  - `src/templates.rs`
  - `src/cli/mod.rs`
  - `src/cli/args.rs`
  - `src/cli/run.rs`
  - `src/bin/lark-alert.rs`
  - `tests/templates_test.rs`
  - `tests/cli_test.rs`
  - `tests/support/mock_webhook.rs`
  - `docs/http-api.md`
  - `docs/templates.md`
  - `docs/config.md`
  - `README.md`
  - `CHANGELOG.md`

## 1. 任务

### T1 冻结 HTTP 契约类型

- **做什么**：
  1. 新增 `src/api.rs`：`CardRequest`、`TextRequest`（`text` + 可选 `service`/`node`/`level`/
     `idempotency_key`/`channel`，前三者只作审计元数据）、`RawCardRequest`、`ApiResponse`、
     `ApiError`、`ErrorCode`（serde + 显式字段校验）。未知字段一律拒绝（`deny_unknown_fields`），
     防止拼写错误静默丢字段。
  2. 错误码枚举与 HTTP status 映射严格按 PLAN §7.4；错误体包含 `code/message/field?`。
  3. `GET /healthz` 的响应类型一并定义（M2 直接用）。
  4. 校验规则：`markdown`/`text` 非空；`text` ≤4000 字符；`mention` 只允许 `[A-Za-z0-9_-]`；
     `level` 只允许五个枚举值；`idempotency_key` 1–200 字符；body 上限常量 64 KiB。
- **为什么**：M2 的服务与 M1 的 CLI 必须共用同一套字段，避免两套解析器。
- **测试**：`tests/templates_test.rs` 或 `src/api.rs` 单测覆盖：未知键拒绝、必填缺失、mention
  非法字符、级别大小写（只接受小写）、超长 text。
- **DoD**：契约类型可被 CLI 与 M2 服务直接复用；`docs/http-api.md` 与本模块字段一一对应。

### T2 模板解析与渲染

- **做什么**：
  1. `src/templates.rs`：`TemplateName`（`alert`/`simple`/`report`），`render_card(req)` 返回
     最终 `serde_json::Value`（`msg_type=interactive` + `card`）。
  2. `alert` 复用现有 `Card` builder，保证与库现有输出逐字节一致；`level` 映射 `Severity`。
  3. `simple`：header 颜色 + 标题 + 单个 `div`（lark_md）；可选 `note` 与 mention。
     不渲染 service/node/time 字段。
  4. `report`：标题 + 正文 + wide fields（`is_short=false`）+ 可选 note/mention。
  5. mention 统一追加到 `note`：`<at id="…"></at>`，仅白名单字符。**必须放在 `tag=lark_md`
     的 note 元素里**（`plain_text` 不解析 `<at>`，会显示原始字符串）；脚注文本仍用
     `plain_text`；同一个 note 可含两个元素（文本 + mention）。
  6. 统一无 emoji；颜色映射复用 `Severity::color()`，不复制常量。
- **为什么**：模板是 CLI/HTTP 的共同输入；先测死渲染形状，M2 只做传输。
- **测试**：三模板的 JSON 与 `docs/templates.md` 样例逐字节相等（`serde_json::Value` 比较）；
  alert 分支与 `Card::to_message()` 相等；mention 注入位置、`lark_md` 标签与转义；
  缺必填返回结构化错误。
- **DoD**：`cargo test --features cli templates` 全绿。

### T3 CLI 与服务不可用降级

- **做什么**：
  1. `Cargo.toml`：`cli = ["dep:clap", "dep:toml"]`；新增 `[[bin]] name="lark-alert"
     required-features=["cli"]`；依赖按仓内风格 pin 精确版本。
  2. `src/cli/args.rs`：clap 子命令 `text`/`card`/`health`，参数见 PLAN §7.5；
     新增 `--direct`（跳过 HTTP 强制直发）与 `--no-fallback`。
  3. `src/cli/run.rs`：
     - 读配置（`--config` > `LARK_ALERT_CONFIG` > `~/.config/lark-alert/config.toml`），
       配置文件可选；CLI 直发只需要 `webhook_url`/`secret`。
     - 默认先 POST 到 `--endpoint`（默认 `http://127.0.0.1:18888`）；
       连接失败/429/5xx 且未 `--no-fallback` → 直发，stderr 一行 `fallback=direct`。
     - `health` 只探测 `/healthz`，服务不可达 → exit 6。
     - `text` 的 `--service`/`--node`/`--level` 仅作审计元数据，不改变 text 消息外观；
       `level` 缺省 `info`，只接受五个枚举值。
     - `--json` 结果：`{"ok":true,"mode":"http|direct","request_id":"…","template":"alert"}`；
       诊断写 stderr。退出码严格按 PLAN §7.5。
     - 任何输出不得包含 webhook/secret/token；错误信息只给主机与状态码。
  4. `src/bin/lark-alert.rs`：薄入口，调用 `cli::run`。
- **为什么**：告警工具的首要故障模式是「发不出去且没人知道」；降级直发必须在第一版就有。
- **测试**：`tests/support/mock_webhook.rs` 用 `std::net::TcpListener` 起本地 mock（无新依赖），
  断言收到 1 次请求且 body 正确；服务端口关闭时 CLI 走直发；`--no-fallback` 返回 6；
  控制台输出 grep 不到占位 secret。
- **DoD**：`cargo test --features cli --test cli_test` 全绿；手工命令两种模式各跑一次。

### T4 文档与示例

- **做什么**：
  1. `docs/http-api.md`：PLAN §7.1–7.6 定稿为外部契约（端点、schema、模板、错误码、CLI 退出码、
     配置、限频/去重/审计语义）。
  2. `docs/templates.md`：三模板的字段表 + 完整 JSON 样例 + mention 写法 + 无 emoji 约束。
  3. `docs/config.md`：完整 TOML 示例、权限 600 要求、热更新语义（M2 实现）、CLI 直发最小配置。
  4. README 增加「命令行」与「本地服务（M2）」两节；CHANGELOG 增加 `0.3.0`（未发布）条目。
- **为什么**：M2 的 todo、其他仓的调用方都需要一份稳定接口文档，不能只靠 PLAN。
- **测试**：文档样例被 T2 测试引用（样例文件即断言源，避免文档漂移）。
- **DoD**：三份文档齐全；README 安装/用法可复制执行。

### T5 版本与兼容

- **做什么**：`Cargo.toml`/`pyproject.toml` 版本升到 `0.3.0`（新增二进制与 feature，0.x 的 minor）；
  Python wheel 默认 features 不变；确认 `uv.lock`/`Cargo.lock` 自身版本同步（沿用 `971ac5f` 的做法）。
- **为什么**：加了公开二进制与契约，按仓内 semver 习惯应升 minor，且 Python/Rust 版本保持一致。
- **测试**：`cargo build --locked`、`uv run maturin develop`（默认 features）成功。
- **DoD**：`cargo metadata` 与 `pyproject.toml` 版本均为 `0.3.0`；`cargo test --locked` 默认 features 绿。

## 2. 测试计划

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --features cli -- -D warnings
cargo test --features cli
cargo test --locked                       # 默认 features，确认库/Python 构建不受影响
cargo build --features cli --bin lark-alert

# 手工冒烟（mock 或测试群）
./target/debug/lark-alert text "m1 smoke" --service lark_alert --node dev --level info --json
./target/debug/lark-alert card --template alert --service market_data --node leaf \
  --level error --title "M1 smoke" --markdown "**hello**" --field host=localhost --json
```

- 测试中的 webhook 用 `127.0.0.1:0` 随机端口 mock，不访问真实飞书。
- 断言审计/日志脱敏：用固定占位 `secret=TEST_SECRET_DO_NOT_LOG`，grep 所有输出为 0。

## 3. 验收标准

- [x] `cargo test --features cli` 全绿；`cargo clippy --all-targets --features cli -- -D warnings` 无告警；`cargo fmt --all -- --check` 通过。
- [x] `lark-alert text` 与 `card --template alert|simple|report` 对 mock webhook 各发送成功，`--json` 含 `ok/mode/request_id/template`。
- [x] 三模板渲染与 `docs/templates.md` 样例 JSON 相等；`alert` 与现有 `Card::to_message()` 相等。
- [x] mention 位于 note 的 `tag=lark_md` 元素（`plain_text` 不解析 `<at>`），脚注文本仍为 `plain_text`。
- [x] 缺必填字段 → exit 3 且 stderr 指明字段；用法错误 → exit 2。
- [x] 服务不可达自动直发 → exit 0 且 stderr 有 `fallback=direct`；`--no-fallback` → exit 6；`--direct` 不发 HTTP。
- [x] 所有 stdout/stderr/JSON 不含 webhook URL、secret、Bearer token（占位串 grep 为 0）。
- [x] `cargo test --locked` 默认 features 通过；`cargo build --locked` 不编译 clap/toml 之外的 CLI 依赖。
- [x] `docs/http-api.md`、`docs/templates.md`、`docs/config.md` 与实现字段一致。
- [x] 版本升到 `0.3.0`，Python 与 Rust 版本一致，wheel 默认 features 可构建。

## 4. 证据要求

```text
evidence_run(repo="lark_alert", milestone="M1", command="cargo test --features cli")
evidence_run(repo="lark_alert", milestone="M1", command="cargo clippy --all-targets --features cli -- -D warnings")
evidence_run(repo="lark_alert", milestone="M1", command="cargo fmt --all -- --check")
```

- 另附两条 CLI 手工冒烟输出（`mode=http` 与 `fallback=direct`）与 `cargo test --locked` 结果。

## 5. 兼容性与回滚

- 现有库 API、消息 JSON、Python 绑定不变；新增能力全部在 `cli` feature 之后。
- 回滚：不发布 0.3.0 即可；已发布则回退 tag，`lark-alert` 二进制删除不影响任何现有调用方。
- 不引入 `service` feature 依赖；M2 才加 `axum`/`tokio`，且不进入默认/Python 构建。

## 6. 提交与交付

- 由 `todo@lark_alert` 提交；`commit_request` 后等用户批准，**不 push**。
- 交付给 `main` 的内容：M1 验收结果、契约文档路径、CLI 用法示例、已知限制（服务端 M2 未实现）。
- M2 开工前若需调整模板清单或 raw card 范围，先 `ask` plan，不在实现中擅自扩展。

## 验收记录

- 2026-12-09T09:41:20.974Z **打回** by plan — head 4196cf21 (dirty)
  - 说明: M1 整体质量过关（40+16+11 测试、clippy/fmt 全绿，独立复跑通过），但 mention 渲染有功能性缺陷，需修后重新验收：  1. 阻塞项：`combined_note` 把 mention 拼进 `tag=plain_text` 的 note 元素（`src/templates.rs`）。飞书 `plain_text` 不解析 `<at id=...>`，会原样显示，@ 不会生效。要求：    - 脚注文本（note）继续用 `plain_text`；    - mention 放进同一 note 的 `tag=lark_md` 元素（或单独的 lark_md note），确保 `<at id="…"></at>` 被解析；    - `alert` 路径不能只靠 `Card::note()`；可在渲染后追加/合并 lark_md note，或扩展 Card 的 note 能力（不改现有 Card 序列化输出）。    - 同步更新 `docs/templates.md` 的 mention 样例与说明、`tests/templates_test.rs`（断言 lark_md 标签）。    已把该要求写进 `TODO-M1.md` T2 与验收框。  2. 非阻塞、需一并确认：`docs/http-api.md` 成功体只有 `ok/request_id/template/deduplicated`，与 PLAN 一致（attempts/latency 在审计里），这点不用改。  修好后请重新 `evidence_run`（cargo test --features cli / clippy / fmt）并 `milestone_complete`。

- 2026-12-09T09:48:57.975Z **通过** by plan — head 4196cf21 (dirty)
  - 依据: cargo fmt --all -- --check (exit 0)
  - 说明: 验收通过（plan@lark_alert，2026-12-09）。复核：40+16+13 测试全绿、clippy/fmt exit 0（独立重跑），tree e4170b8e，scope_check PASS 19 文件。mention 已改为同 note 内 lark_md 元素，alert 渲染后追加、不改 Card 序列化；docs/templates.md、docs/http-api.md 与测试同步。M1 交付：lark-alert-http-v1 契约类型、alert/simple/report 模板、lark-alert CLI（HTTP 优先 + 降级直发）、0.3.0 版本同步。 注意：最新证据之后工作区又发生了变化，建议重新跑 evidence_run。

