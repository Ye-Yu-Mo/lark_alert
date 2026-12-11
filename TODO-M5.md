# TODO-M5: 修复飞书 11246 —— 卡片 JSON 2.0 合法化

> 受验 SHA：4b168df394a5b62800918f787887cf55edefa82a

> 对应 PLAN：`PLAN.md` §6 M5　状态：已验收
> 程序阶段：P4　事实基准：`lark_alert@9bdcf8f`（0.3.0，M1–M4 已提交）、D46（2026-12-09）
> 决策引用：D46（本地通知服务）、D25（热更新）　前置：M4
> 执行者：todo@lark_alert（test 先写 red）　验收：plan/main

## 0. 边界

- 做什么：把三套模板（`alert`/`simple`/`report`）的卡片线格式改成**合法飞书卡片 JSON 2.0**，
  修掉 leaf daemon 全部 card 发送被 11246 拒绝的问题；同步 raw-card 白名单与文档；补回归测试。
- 不做什么：不改 `POST /v1/card|/v1/text` 的请求字段、错误码、HTTP status 映射、限频/去重/审计
  字段与 CLI 参数/退出码；不改 `Card`/`LarkAlert` 公共 API 形状；不改 leaf 配置值；不部署、
  不 push、不打 tag。
- 已知根因（plan 已核实）：三套卡片都声明 `schema: "2.0"`，却带 `config.wide_screen_mode`
  （v1 专有）和/或 `{"tag":"note"}`（v2 已废弃）。飞书 2.0 严格校验 → `11246 create message
  content fail`（note 的子错误为 200861）。text 消息不受影响，但 daemon 此前只收到 card。
- 禁止改动：`PLAN.md`、本 TODO 的状态字段、`docs/evidence/**`、`docs/agent-questions.md`、
  HTTP 契约中与本次无关的字段。

### 0.1 影响文件

- **影响文件**：
  - `src/models/card.rs`
  - `src/templates.rs`
  - `src/service/server.rs`
  - `tests/card_v2_test.rs`
  - `tests/templates_test.rs`
  - `tests/service_http_test.rs`
  - `tests/service_audit_test.rs`
  - `docs/templates.md`
  - `docs/message-schema.md`
  - `docs/http-api.md`
  - `docs/runbook.md`
  - `docs/operations.md`
  - `CHANGELOG.md`

## 1. 任务

### T1（red）v2 合法性回归测试

- **做什么**（test 角色先写，预期失败）：
  1. 新增 `tests/card_v2_test.rs`，实现一个递归校验器 `assert_v2_card(value)`：
     - 断言 `card.schema == "2.0"`；
     - 禁止出现 `config.wide_screen_mode`（v1 专有）；
     - 遍历所有对象，禁止 `tag == "note"`（v2 废弃）；
     - 顶层元素与嵌套 `elements` 的 `tag` 只允许 `div` / `markdown` / `hr` /
       `plain_text` / `lark_md`（以及 JSON 2.0 必需的容器/文本类型，出现别的就失败）。
  2. 对 `alert` / `simple` / `report` 三模板（带 note 与 mention 的最全字段）分别渲染并校验。
  3. 更新 `tests/templates_test.rs` 的期望 JSON：脚注/mention 应为
     `{"tag":"markdown","text_size":"notation",...}`，不再有 `tag=note`、`config.wide_screen_mode`。
  4. `tests/service_http_test.rs` 增加：
     - mock 飞书返回 `{"code":11246,"msg":"create message content fail"}` → daemon 返回
       502 `upstream_business_error`、`feishu_code=11246`；
     - raw card 含 `{"tag":"note"}` → 400 `raw_card_invalid`；合法 v2 raw card 仍成功。
  5. `tests/service_audit_test.rs` 增加 11246 失败审计行断言：`feishu_code=11246`，
     不含 webhook/secret/token/正文。
- **为什么**：现有测试只断言自产 JSON，从未校验飞书 v2 约束；这类错误只能靠严格断言拦住。
- **DoD**：新增/更新的测试在修复前确实失败（red），失败原因指向 `wide_screen_mode`/`note`。

### T2（green）Card 序列化改成合法 v2

- **做什么**：
  1. `src/models/card.rs`：删除 `CardConfig { wide_screen_mode }` 的输出（卡片不再带 `config`，
     或只带 v2 允许的字段）。
  2. `WireElement::Note` 改为 v2 富文本：序列化为
     `{"tag":"markdown","text_size":"notation","content":"<font color='grey'>…</font>"}`；
     `Card::note()` / `CardElement::Note` 的公共方法与语义保持不变。
  3. `src/templates.rs`：
     - `card_payload` 去掉 `config.wide_screen_mode`；
     - `note_payload` 生成 v2 markdown notation，不再生成 `tag=note`；
     - mention 用 `<at id="…"></at>` 放进 markdown 元素；
     - `attach_mentions` 改为追加/合并到 markdown 元素，而不是 note。
  4. 不改 `Card` 的字段构造与校验，不改 header/severity 映射。
- **DoD**：T1 的模板/序列化断言变绿；`alert`/`simple`/`report` 输出无
  `wide_screen_mode`、无 `tag=note`。

### T3（green）raw-card 白名单与 11246 映射

- **做什么**：
  1. `src/service/server.rs` 的 `ALLOWED` 移除 `note`，保留 `div/hr/markdown/plain_text/lark_md`。
  2. 确认 11246 仍按业务错误映射为 502 `upstream_business_error` + `feishu_code`，且不重试
     （与 11232 限流区分）；如已有逻辑无需改代码，只补测试。
- **DoD**：raw card 含 note → 400；11246 mock → 502 + feishu_code，审计有记录。

### T4（green）文档与 CHANGELOG

- **做什么**：
  1. `docs/templates.md`：三套样例改成合法 v2（无 `config.wide_screen_mode`、无 note），
     脚注/mention 用 markdown notation 示例；保留字段表。
  2. `docs/message-schema.md`：同步卡片样例与 note 说明。
  3. `docs/http-api.md`：raw-card 白名单去掉 note（plan 已改一版，todo 校对与测试一致）；
     mention/脚注渲染说明同步。
  4. `docs/runbook.md` / `docs/operations.md`：排障表补 11246（含义、根因、修复版本、
     `healthz.sent` 是否增长的判据）。
  5. `CHANGELOG.md`：在 0.3.0 未发布段补 `### Fixed`：卡片 JSON 2.0 合法化（删
     wide_screen_mode / note），说明修复 11246。
- **DoD**：grep 全仓 docs 不再出现带 `wide_screen_mode` 或 `"tag": "note"` 的可发送示例
  （历史 CHANGELOG 除外）；文档样例与测试断言一致。

### T5 部署验证交接（不是 todo 执行）

- 代码与测试全绿后由 plan 验收、commit_request；部署由 `ops@infra` 走
  `ops_request → 用户批准 → ops_apply`。
- ops 验证项：重部署 leaf daemon → `curl /healthz` 看 `sent` 增长、`failed` 不再增长 →
  发一张测试卡 → 审计 `outcome=sent`、无 `feishu_code`；同时核对 daemon 的
  `webhook_url`/`secret` 字段与 trade_report 指向同一机器人（只核对，不打印值）。

## 2. 测试计划

- **Red（test 角色）**：`cargo test --locked --features "cli service"`，新增断言应失败。
- **Green（todo 角色）**：同命令全绿；`cargo clippy --all-targets --locked --features "cli service" -- -D warnings`；
  `cargo fmt --all -- --check`。
- **回归**：`cargo test --locked`（默认 feature，不含 axum/tokio）。

## 3. 验收标准

- [x] `cargo test --locked --features "cli service"` 全绿，且新增 v2 断言确实覆盖三模板。
- [x] `cargo clippy --all-targets --locked --features "cli service" -- -D warnings` 与
      `cargo fmt --all -- --check` 通过。
- [x] 渲染结果不含 `config.wide_screen_mode`、不含 `"tag":"note"`；元素标签在 v2 白名单内。
- [x] mock 11246 → 502 `upstream_business_error` + `feishu_code=11246`，不重试；审计记录正确且脱敏。
- [x] raw card 含 note → 400 `raw_card_invalid`；合法 v2 raw card 仍成功。
- [x] `docs/templates.md` / `docs/message-schema.md` 可发送样例与实现一致。
- [x] `git diff --name-only` 未超出 §0.1 影响文件。
- [x] 部署验证（ops 回填）：leaf `healthz.sent` 增长、审计 `outcome=sent`。

## 4. 证据要求

```text
evidence_run(repo="lark_alert", milestone="M5",
  command="cargo test --locked --features \"cli service\"")
evidence_run(repo="lark_alert", milestone="M5",
  command="cargo clippy --all-targets --locked --features \"cli service\" -- -D warnings")
evidence_run(repo="lark_alert", milestone="M5",
  command="cargo fmt --all -- --check")
```

另附：三模板 JSON 片段（证明无 wide_screen_mode/note）与 ops 部署验证记录（字段/计数，不含值）。

## 5. 兼容性与回滚

- `Card`/`LarkAlert` 公共 API、HTTP 请求字段、错误码、CLI 参数/退出码不变；只改卡片线格式。
- 旧版飞书客户端（<7.20）本就无法渲染 schema 2.0 卡片，本次不新增兼容负担。
- 回滚：回退提交并由 ops 重部署上一版二进制；生产方 CLI 直发不受影响。

## 6. 提交与交付

- TDD：test 先 red → plan 审阅 handoff → todo green → test verify → plan accept → commit_request。
- 提交经用户批准；**不要 push**。GitHub 同步由 main 在用户授权后执行。

## 验收记录

- 2026-12-11T04:07:20.474Z **通过** by plan — head 4b168df3 (dirty)
  - 依据: cargo test --locked --features "cli service" --test templates_test (exit 0)
  - 说明: TDD verify E8–E16 全绿：v2 合法性（无 wide_screen_mode/note）、11246→502+feishu_code 不重试、raw-card note→400、审计脱敏、模板 docs 样例一致；clippy/fmt/默认回归通过，测试文件哈希未变。

