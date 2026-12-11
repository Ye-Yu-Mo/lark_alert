---
sha: 4260f54acb61447e1afcc12d1e96d5f0b0226f6b
status: accepted
tdd: false
---

# TODO-M4: 文档更新与调用顺序收口

> 对应 PLAN：`PLAN.md` §6 M4　状态：待实现
> 程序阶段：P4　事实基准：`lark_alert@1f2b6ef`（0.3.0，M1–M3 已验收）、D46（2026-12-09）
> 决策引用：D46（本地通知服务）、D25（热更新）　前置：M3
> 执行者：todo@lark_alert　验收：plan/main

## 0. 边界

- 做什么：只更新文档、示例与部署/故障说明——README 的快速开始与调用顺序、Orca automation
  集成、`docs/{operations,deploy,runbook}.md` 的部署/排障/审计口径、CHANGELOG 的 0.3.0 文档条目；
  修掉 README 里旧路径/旧命令与过期「部署单元在 M3」表述。
- 不做什么：**不改任何运行行为**；不改 `src/**`、`tests/**`、`Cargo.toml`/`Cargo.lock`；
  不改 `docs/http-api.md` 的字段、错误码、状态码与模板语义（M1 冻结契约）；不改配置字段；
  不部署、不 ssh/rsync/systemctl/launchctl、不 push、不打 tag、不发布 crates.io/PyPI。
- 禁止改动：`PLAN.md`、本 TODO 的状态字段、`src/**`、`tests/**`、`Cargo.toml`、`Cargo.lock`、
  `docs/http-api.md` 的契约内容、`docs/evidence/**`、`docs/agent-questions.md`。
- 版本：保持 **0.3.0、未发布**；CHANGELOG 只补「文档」条目，不宣布发布。

### 0.1 影响文件

- **影响文件**：
  - `README.md`
  - `CHANGELOG.md`
  - `docs/operations.md`
  - `docs/deploy.md`
  - `docs/runbook.md`
  - `examples/python_local_http.py`
  - `examples/orca_automation_notify.sh`

## 1. 任务

### T1 README 快速开始与调用顺序

- **做什么**：
  1. 开头点明本仓现在是三件套：Rust/Python 直发库、`lark-alert` CLI、常驻本地服务
     `lark-alertd`。删掉「只是一个 Webhook 通知库」的单线叙事。
  2. 新增「本地服务与调用顺序」章节，明确写死：
     - `lark-alertd` 默认常驻 `127.0.0.1:18888`；
     - 端点：`POST /v1/card`、`POST /v1/text`（`allow_raw_card=true` 时另有
       `POST /v1/raw-card`）、`GET /healthz`；
     - **CLI 本地优先**：默认 POST 本地 daemon；连接失败、429、5xx 且配置有 `webhook_url`
       且未 `--no-fallback` 时，才降级直发并在 stderr 打 `fallback=direct`；
       503 `stopped` 是人工停机，不降级，退出 7；
     - Python/Rust **新调用方**优先给本地 HTTP/CLI 例子；库的 `LarkAlert::send_card`
       直发 webhook 保留，但标注为「兼容/兜底，不是本地优先路径」。
  3. 快速开始给出可复制命令：构建 daemon → 起服务 → `curl /healthz` → `curl POST /v1/text`
     → `lark-alert text ... --json`。构建命令与 feature 要和现有 `Cargo.toml` 一致。
  4. 修掉过期/易误读处：把「部署单元（systemd/launchd）在 M3」改为「已提供，见 deploy/runbook」；
     给 `lark_alert = "0.2"` 加一句「crates.io 已发布 0.2.x；本地工作区 0.3.0 含 `cli`/`service`
     feature，未发布」，避免读者以为 0.3.0 已在 crates.io。
- **为什么**：使用者现在最容易犯的错是继续在各脚本里散落 webhook URL、绕过本地 daemon，
  导致限频/去重/审计全部失效；文档必须把默认路径写清楚。
- **测试**：无运行时测试；验收时用 grep 断言关键事实都在 README。
- **DoD**：README 同时出现 `127.0.0.1:18888`、`POST /v1/card`、`POST /v1/text`、`/healthz`、
  `fallback=direct`，且调用顺序表述与 `docs/http-api.md` 不冲突。

### T2 Orca automation 集成说明

- **做什么**：
  1. README 增加「Orca automation」小节（可放在部署/集成附近），讲清：
     - **Orca 只做调度**：定时/触发 automation，执行脚本；
     - 被调脚本内部调用 `lark-alert` CLI 或 `127.0.0.1:18888`，由本机 daemon 统一鉴权、
       去重、限频、审计；
     - **不要在 Orca 的 automation 配置、任务描述、命令参数或终端环境变量里保存
       webhook URL / secret / Bearer token**；这些值只放在本机 600 的
       `~/.config/lark-alert/config.toml`；
     - daemon 不可用时 CLI 仍按 T1 的规则降级直发，Orca 侧不需要也不应该持有凭证。
  2. 指向新增示例 `examples/orca_automation_notify.sh`（只调用 CLI，不含任何凭证）。
  3. `docs/operations.md` 增加对应的「被调度器（Orca）调用」小节，写清权限与故障边界
     （Orca 不是可信凭证存储；调度失败先看脚本退出码与 `lark-alert` 的 exit code，
     再看 daemon `/healthz` 与审计）。
- **为什么**：Orca 在多 agent/多仓里会反复执行脚本；把 webhook/token 放进调度配置会
  扩大泄露面，也绕开本机配置权限检查。
- **测试**：`bash -n examples/orca_automation_notify.sh`。
- **DoD**：README 与 operations 都不出现「在 Orca 里配 webhook/token」的错误引导；
  示例脚本可被 `bash -n` 解析且不含真实 URL/secret/token 字面量。

### T3 部署 / 故障 / 审计文档更新

- **做什么**：
  1. `docs/deploy.md`：
     - 把「M3 不执行远端变更」改为现状表述：部署单元与脚本已实现（M3），实际安装/启停由
       `ops@infra` 走 `ops_request → 用户批准 → ops_apply`；
     - 补一张 **鉴权判定表**：回环 + `require_token=false` → 免 token；回环 +
       `require_token=true` → 必须 token；非回环 + `allow_lan=false` → 403；非回环 +
       `allow_lan=true` → 必须 Bearer token；
     - 明确 `idempotency_key` 作用域（token 身份 + key）、只缓存成功、进程重启丢失；
     - 明确 CLI 降级矩阵：连接失败 / 429 / 5xx → 有 webhook 且未 `--no-fallback` 时直发；
       503 `stopped` → 不降级，退出 7。
  2. `docs/runbook.md`：
     - 把 429/5xx/stopped/busy/timeout 的处理写成表（含 CLI 退出码与是否降级）；
     - 补 `idempotency_key` 排障：同 key 重放返回 `deduplicated=true` 与原 `request_id`；
       重启后同 key 会再发一次，需要严格一次时由调用方持久化；
     - 明确审计 JSONL 位置、字段、保留 14 天、默认不记正文、永不记 webhook/secret/token。
  3. `docs/operations.md`：修正开头「部署单元见 M3」的过期表述；补 Orca 调度小节
     （见 T2）；与 deploy/runbook 交叉链接。
- **为什么**：M1–M3 的能力已经分散在三份文档里，新手排障时找不到「429 到底降不降级」
  「token 什么时候要」这类直接答案。
- **测试**：grep 断言关键段落存在；`git diff --check` 无空白错误。
- **DoD**：三份文档都不再出现「在 M3」「见 M3」这类过期表述；鉴权表、降级矩阵、
  幂等语义、审计字段各有一处明确说明。

### T4 示例脚本

- **做什么**：
  1. `examples/python_local_http.py`：只用标准库 `urllib.request` POST
     `http://127.0.0.1:18888/v1/text`（可选从环境变量读 token 加到
     `Authorization: Bearer`），连接失败时打印清晰提示并以非零退出；不内置任何 webhook/secret。
     文件头注释说明这是「本地优先」的 Python 调用方式，直发库见 `examples/python_basic.py`。
  2. `examples/orca_automation_notify.sh`：Orca automation 调用的最小脚本——
     `set -eu`，调用 `lark-alert text ... --json`，按退出码返回；注释写明
     Orca 只调度、凭证只在 `~/.config/lark-alert/config.toml`，脚本不接收也不保存 token。
- **为什么**：把「本地优先」「Orca 不留凭证」从口号变成可复制示例。
- **测试**：`python3 -m py_compile examples/python_local_http.py`、
  `bash -n examples/orca_automation_notify.sh`。
- **DoD**：两个示例语法通过，且 grep 不到真实 webhook URL / secret / token 字面量。

### T5 CHANGELOG

- **做什么**：在 `[0.3.0] - 未发布` 下新增 `### Docs` 条目，列出本次更新：
  README 调用顺序与快速开始、Orca automation 集成、deploy/runbook/operations 的
  鉴权/降级/幂等/审计说明、两个示例；不虚构新功能，不改版本号与发布日期。
- **为什么**：0.3.0 的变更记录要能说明「为什么文档看起来变了」，同时保持未发布状态。
- **测试**：grep 确认条目存在且版本仍为「未发布」。
- **DoD**：CHANGELOG 的 0.3.0 同时包含已有 Added 与本次 Docs 条目。

## 2. 测试计划

- **语法检查**：`python3 -m py_compile examples/python_local_http.py`
- **脚本检查**：`bash -n examples/orca_automation_notify.sh`
- **空白检查**：`git diff --check`
- **范围检查**：`git diff --name-only` 只允许 §0.1 的 7 个文件（外加工具生成的 evidence）
- **回归**：无需跑 `cargo test`（零代码改动）；如顺手可跑 `cargo test --locked` 证明未影响，
  但不是本里程碑的必需要求。

## 3. 验收标准

- [x] README 同时包含 `127.0.0.1:18888`、`POST /v1/card`、`POST /v1/text`、`/healthz`、
      `fallback=direct`，并明确 CLI/Python 本地优先、webhook 仅 fallback。
- [x] README 有 Orca automation 小节，明确「Orca 只调度、不在 Orca 保存 webhook/token」。
- [x] `docs/deploy.md` 有鉴权判定表与 CLI 降级矩阵；`docs/runbook.md` 有 429/5xx/stopped 排障
      与幂等/审计说明；`docs/operations.md` 有过期 M3 表述修正与 Orca 小节。
- [x] 三份 docs 不再出现「部署单元在 M3」「见 M3」这类过期表述。
- [x] `examples/python_local_http.py` 与 `examples/orca_automation_notify.sh` 语法检查通过，
      且不含真实 webhook URL / secret / token。
- [x] `docs/http-api.md`、`src/**`、`tests/**`、`Cargo.toml`、`Cargo.lock` 零 diff。
- [x] CHANGELOG `0.3.0` 有本次 Docs 条目，版本仍是「未发布」。
- [x] `git diff --name-only` 未超出 §0.1 影响文件。

## 4. 证据要求

```text
evidence_run(repo="lark_alert", milestone="M4",
  command="python3 -m py_compile examples/python_local_http.py && bash -n examples/orca_automation_notify.sh && git diff --check")
evidence_run(repo="lark_alert", milestone="M4",
  command="git diff --name-only && grep -n '127.0.0.1:18888\\|POST /v1/card\\|Orca\\|fallback=direct' README.md")
```

## 5. 兼容性与回滚

- 纯文档/示例改动，不触碰二进制、库 API、HTTP 契约与配置字段；运行中的 daemon/CLI 不受影响。
- 回滚 = 撤销本次文档提交；无数据迁移、无版本回退。

## 6. 提交与交付

- 完成后 `milestone_complete` 并 alert plan 验收；由 plan 驱动 `commit_request`，
  经用户批准后提交。
- **不要 push**。当前 remote 为 `https://github.com/Ye-Yu-Mo/lark_alert.git`、分支 `master`；
  GitHub 同步由 main 在用户授权后执行。

## 验收记录

- 2026-12-11T03:15:55.122Z **通过** by plan — head 4260f54a (dirty)
  - 依据: python3 -m py_compile examples/python_local_http.py && bash -n examples/orca_automation_notify.sh && git diff --check -- . ':(exclude)TODO-M4.md' && echo M4_DOCS_EVIDENCE_OK (exit 0)
  - 说明: 状态修复验收：M4 文档已提交 4260f54 并 push；canonical 证据 E1 exit 0（py_compile / bash -n / git diff --check）；7 文件范围与零代码/契约改动均已在前次验收确认。 注意：最新证据之后工作区又发生了变化，建议重新跑 evidence_run。

