# PLAN: lark_alert — 本地通知服务（HTTP）与 CLI

> 版本：v0.2　日期：2026-12-11　作者：plan@lark_alert
> 程序阶段：P4（运维、CD 与退役）　状态：active
> 事实基准：`lark_alert@1f2b6ef`（0.3.0，M1–M3 已验收）读码；伞仓 `docs/decisions.md` D46（2026-12-09）
> 契约：本 PLAN §7 `lark-alert-http-v1`（草案，随 M1 冻结）；库 API 0.2.x 不变

## 1. 目标

把 `lark_alert` 从「只有 Rust/Python 库」扩展成「库 + 本地通知服务 + CLI」，让 shell、
Python 脚本和常驻服务都能用同一种稳定方式发飞书卡片：

1. **一个本地 HTTP 服务 `lark-alertd`**：默认只监听 `127.0.0.1:18888`，提供
   `POST /v1/card`、`POST /v1/text`、`GET /healthz`；统一处理模板、鉴权、幂等、去重、
   限频、重试/退避与审计。
2. **一个 CLI `lark-alert`**：shell 一行命令即可发 card/text；本地服务不可用时**降级直发**，
   不把「服务挂了」变成「告警丢了」。
3. **保留现有库与 PyO3 接口**：Rust/Python 现有用法与语义不变；新能力以可选 feature 叠加，
   不把 tokio/axum 拖进 Python wheel 的默认构建。
4. **每台机器本地部署**：leaf / xiaoxin / MacBook Air 各自跑一个 `lark-alertd`，
   避免中心单点；跨机只走 LAN + Bearer token，不引入公网端口。

## 2. 非目标

- **不做公网服务**：不监听 `0.0.0.0`、不做 TLS 终结、不接公网域名；跨机仅 LAN。
- **不做 gRPC**（D46 已定）；不做消息队列、持久化队列、多副本一致性。
- **不做模板编辑器/UI**；模板是代码内置的固定清单（§7.3），新增模板走代码评审。
- **不做多 webhook 路由**：M1/M2 只支持配置里的单一默认 webhook；`channel` 字段预留，
  多机器人路由以后另立里程碑。
- **不改现有 `Card`/`TextMessage`/`PostMessage` 的 JSON 形状与必填校验**；模板层只是构造它们。
- **不做部署/重启/回滚**：`plan`/`todo` 都不碰远端；上线由 `ops@infra` 走
  `ops_request → 用户批准 → ops_apply`。
- **不实现事件合约/交易参数**：本仓与服务只负责「把消息发出去」，不判断该不该发。

## 3. 前置条件与依赖

- 现有库 0.2.2：`LarkAlert` 已具备签名、超时、有限重试、指数退避，以及飞书限流码
  `11232` 的秒级退避（`src/client.rs`）。服务端重试直接复用它，不另写一套。
- 现有卡片模型 `Card` 已固定 header 颜色映射与必填上下文（service/node/timestamp/content），
  模板层只负责把 HTTP 字段映射到 builder（`src/models/card.rs`）。
- CI 当前只跑 `cargo fmt/clippy/test --locked`，默认 feature；M2 需要把 service feature
  纳入 CI（见 TODO-M2）。
- 部署目标机：leaf（Linux/systemd user）、xiaoxin（Linux/systemd user）、
  MacBook Air（launchd）。细节归 `infra`，本仓只提供单元文件与 runbook 草案。
- 跨仓依赖（Q-lark_alert-003，2026-12-09 main 定）：本仓保持 **0.3.0** 不降级；
  `ex_monitor` 另开小里程碑把 `lark_alert = "0.2"` 升到 `"0.3"` 并跑
  `cargo test -p ex_monitor`。在 ex_monitor 升级前，伞仓工作区对 ex_monitor 会解析到
  crates.io 0.2.2，属已知且已接受的短暂窗口。
- 未决问题：模板初始清单是否够用（§8 Q1）；raw card 是否在 M2 就开放（§8 Q2）。

## 4. 不可违反的约束

1. **默认只绑回环**。`bind` 必须是回环或 RFC1918 私网地址；显式拒绝 `0.0.0.0`/`::` 与公网地址。
2. **跨机必须 Bearer token**，比较用常量时间；`allow_lan=true` 但没配 token 时拒绝启动。
3. **配置文件权限必须 600**（目录 700）；权限过宽拒绝启动，不静默降级。
4. **webhook URL、secret、Bearer token 永不进日志/审计/错误响应**；审计默认只记内容哈希与长度。
5. **不引入公网入站端口**；不装代理；不改变 VPS 的只读采集角色（CLAUDE.md §6.2）。
6. **库的默认构建保持轻量**：`cli` / `service` 都是可选 feature；`features = ["python"]`
   的 Python wheel 不编译 HTTP 服务依赖。
7. **D25 热更新**：限频、去重窗口、重试、STOP 等运行参数支持热更新（mtime 或 SIGHUP）；
   非法配置保留旧值并告警，不崩溃、不静默采用半套配置。
8. **审计写失败不能阻断通知**：记 stderr + 计数器，发送继续。
9. **降级直发**：CLI 在服务不可达时必须能直发；只有显式 `--no-fallback` 才失败。
10. **部署边界**：本仓任何里程碑都不 ssh/rsync/systemctl/launchctl 远端机器。

## 5. 里程碑总览

| M | 名称 | 目标 | 验收 | 依赖 |
|---|---|---|---|---|
| M1 | 契约、模板与 CLI（直发） | 冻结 HTTP schema/错误码/模板清单；实现模板解析与 `lark-alert` CLI，服务不可用降级直发 | `cargo test --features cli` + mock webhook 实测 + 文档样例一致 | 现有库 0.2.2 |
| M2 | `lark-alertd` 本地服务 | axum 服务：鉴权、幂等/去重、限频、重试/退避、审计 JSONL、healthz、STOP、热更新、受限 raw card | 集成测试覆盖 200/401/403/413/429/502/503/504 + 审计脱敏 + 热更新 | M1 |
| M3 | 部署单元与跨机启用 | systemd/launchd 单元、安装/冒烟脚本、runbook、回滚；LAN + token 启用；每台本机自启 | 单元文件 lint + 本机冒烟 + 回滚演练记录；部署交接 ops | M2、ops@infra |
| M4 | 文档更新与调用顺序收口 | 只改文档/示例：README 快速开始、本地优先调用顺序、Orca automation 集成、部署/故障/审计说明、CHANGELOG | 文档一致性检查 + 示例语法检查；代码与 HTTP 契约零改动 | M3 |
| M5 | 修复飞书 11246：卡片 JSON 2.0 合法化 | 去掉 v2 不支持的 `config.wide_screen_mode` 与 `note` 标签，脚注/mention 改 v2 `markdown` notation；raw-card 白名单同步；补 schema 回归与 11246 mock 测试 | 三模板 JSON 通过 v2 合法性断言；`cargo test/clippy/fmt` 全绿；leaf 部署后 healthz `sent` 增长 | M4 |
| M6 | 告警 feed：daemon sent-only 写入 + 共享 redact + `feed-emit` helper（D144 / infra M40 协同） | `lark-alertd` 发送成功后按 `alerts-feed-v1` 追加 `~/data/alerts/feed.jsonl`（脱敏/指纹/≤2048B/flock 14 天轮转/`[feed]` 热更新/写失败不阻断）；共享 `redact`/fingerprint 模块；`lark-alert feed-emit` 库+CLI 供直发 sender 复用；与 infra `alerts_feed.py` 同一 golden fixture | golden fixture 全绿 + daemon sent-only/热更新/失败不阻断/轮转/权限测试 + `cargo test/clippy/fmt` 全绿；不部署不 push | D144、infra M40 |

## 6. 里程碑详情

### M1 — 契约、模板与 CLI（直发）

- **背景**：D46 要求 shell 能方便发 card。先冻结外部契约和模板，再让 CLI 可用；服务化（M2）
  复用同一套请求模型，避免 CLI 和服务各定义一套字段。
- **目标**：
  1. 在 `src/api.rs` 定义 HTTP 请求/响应 serde 类型与稳定错误码（不启动服务）。
  2. 在 `src/templates.rs` 实现模板 `alert` / `simple` / `report`，输出与现有 `Card` 完全一致的 JSON。
  3. 新增 `lark-alert` CLI：`text` / `card` / `health` 三个子命令；优先走 `--endpoint`
     （默认 `http://127.0.0.1:18888`），连接失败或 5xx 且未 `--no-fallback` 时用配置里的
     webhook 直发；`--json` 输出机器可读结果；退出码见 §7.5。
  4. 文档：`docs/http-api.md`（契约，作为 M2 实现依据）、`docs/templates.md`（模板与样例）、
     `docs/config.md`（配置文件、权限、最小示例）。
- **交付物**：`src/api.rs`、`src/templates.rs`、`src/cli/{mod,args,run}.rs`、
  `src/bin/lark-alert.rs`、`tests/templates_test.rs`、`tests/cli_test.rs`（内置 mock webhook，
  不引入测试依赖）、`docs/http-api.md`、`docs/templates.md`、`docs/config.md`、README/CHANGELOG 更新。
- **非目标**：不启动 HTTP 服务；不实现限频/去重（只在文档里定死，M2 实现）；
  不改现有 `Card` 序列化。
- **验收标准（可执行）**：
  - [ ] `cargo test --features cli` 全绿；`cargo clippy --all-targets --features cli -- -D warnings` 无告警。
  - [ ] `lark-alert text` / `card --template alert|simple|report` 对本地 mock webhook 发送成功，
        `--json` 输出含 `ok/mode/request_id/template`。
  - [ ] 模板渲染与 `docs/templates.md` 样例逐字节一致（测试断言 JSON 相等）。
  - [ ] 缺必填字段 → exit 3，stderr 指明字段（如 `fields.markdown`）；用法错误 → exit 2。
  - [ ] 服务不可达 → 自动直发，exit 0，stderr 一行 `fallback=direct`；`--no-fallback` → exit 6。
  - [ ] 任意输出与错误信息中不出现 webhook URL / secret / token（测试用占位 secret 断言 grep 不到）。
  - [ ] 默认 features 下 `cargo test --locked` 仍绿，Python 构建不受影响。
- **证据要求**：`cargo test --features cli`、`cargo clippy --all-targets --features cli -- -D warnings`、
  `cargo fmt --all -- --check`；CLI 对 mock webhook 的实测输出（含直发与降级两条）。
- **风险 / 回滚**：纯新增模块与二进制，库 API 不变；回滚 = 不发布 0.3.0、删除 `src/bin` 与 feature。

### M2 — `lark-alertd` 本地服务

- **背景**：M1 的 CLI 已能发，但常驻进程（cron 脚本、Python 服务、Rust 服务）需要统一入口，
  并且需要幂等/去重/限频/审计来防止重复告警与飞书限流。
- **目标**：
  1. `src/bin/lark-alertd.rs` + `src/service/*`（axum 0.8 + tokio，feature `service`）：
     默认 `127.0.0.1:18888`，实现 §7 的全部端点与错误码。
  2. 鉴权：回环免 token（可配置强制）；非回环必须 Bearer token；token 常量时间比较。
  3. 幂等/去重：`idempotency_key` 按 token 作用域 + TTL（默认 600s）；只缓存成功；重放返回
     `deduplicated=true` 与原 `request_id`，不重复发送、不消耗限频额度；可选内容指纹窗口（默认关）。
  4. 限频：每 token 与全局两级令牌桶；超限 429 + `Retry-After`；`/healthz` 豁免。
  5. 发送：复用 `LarkAlert` 的重试/退避；有界工作队列（`max_in_flight`，默认 8；队列满 503 busy）；
     总 deadline 15s。
  6. 审计 JSONL：按 UTC 日切、0600、保留 14 天；字段见 §7.6；默认不记内容、永不记 webhook/secret/token。
  7. 配置与热更新：TOML、权限 600；mtime 变化或 SIGHUP 重载；非法配置保留旧值并写一条审计告警；
     `STOP` 文件存在时发送端点返回 503 `stopped`。
  8. 受限 raw card（`allow_raw_card=false` 默认关闭）：允许 schema 2.0 的 div/note/hr/markdown，
     拒绝 button/action/image/url，实体 ≤64KB。
- **交付物**：`src/service/{mod,config,state,server,auth,dedup,rate_limit,audit,worker}.rs`、
  `src/bin/lark-alertd.rs`、`tests/service_http_test.rs`、`tests/service_audit_test.rs`、
  `tests/service_config_test.rs`、`tests/support/mock_feishu.rs`、CI 更新（all-features）、
  `docs/http-api.md`/`docs/config.md` 定稿、`docs/operations.md`。
- **非目标**：不做跨机 TLS、不做持久化去重、不做多 webhook、不做 Web UI。
- **验收标准（可执行）**：
  - [ ] 回环请求无 token 可发；`allow_lan=true` 时 LAN 请求无 token → 401，错误 token → 401。
  - [ ] 相同 `idempotency_key` 第二次 → 200 `deduplicated=true`，mock webhook 只收到 1 次。
  - [ ] 超过 `per_minute` → 429 且带 `Retry-After`；等待窗口后恢复。
  - [ ] mock 飞书返回 500 / 11232 / 超时：分别验证重试次数、退避与最终 502/504；`attempts` 正确。
  - [ ] `STOP` 文件存在 → 503 `stopped`；删除后恢复。
  - [ ] 非法配置热更新：旧值继续生效、审计出现一条 `config_reload_failed`、进程不退出。
  - [ ] 审计行可解析，默认不含 webhook/secret/token/正文；`include_content=true` 才含哈希与长度之外的正文。
  - [ ] raw card 默认 403 `raw_card_disabled`；开启后含 button 的卡片 → 400。
  - [ ] `cargo test --all-features`、`cargo clippy --all-targets --all-features -- -D warnings` 全绿。
- **证据要求**：上述测试命令 + 一次本地起服务的 curl 矩阵（healthz / card / text / 401 / 429）输出。
- **风险 / 回滚**：新增 feature 与二进制；库默认构建不变。回滚 = 停 daemon，生产方改回直发/CLI 直发。

### M3 — 部署单元与跨机启用

- **背景**：D46 要求每台需要发通知的机器本地跑 daemon，避免中心故障。M2 只证明服务可用，
  M3 把它变成可安装、可自启、可回滚的运维对象。
- **目标**：
  1. `deploy/systemd/lark-alertd.service`（user unit，`Restart=on-failure`，`ProtectSystem=strict`，
     `ReadWritePaths` 只给审计目录）。
  2. `deploy/launchd/com.lark-alert.lark-alertd.plist`（`RunAtLoad` + `KeepAlive`；日志进
     `~/Library/Logs`，**不放 `~/Documents`**，避开 TCC）。
  3. `scripts/install.sh`：本机安装二进制到 `~/.local/bin`、建配置目录 700、配置文件 600、
     安装单元；只操作本机，不做远端。
  4. `scripts/smoke_http.sh`：curl 冒烟矩阵（healthz/text/card/401/429/STOP），可对任意 endpoint 跑。
  5. `docs/deploy.md` + `docs/runbook.md`：leaf/xiaoxin/Air 的安装、自启、验证、日志、回滚；
     回滚 = `systemctl --user disable --now`（或 `launchctl bootout`），生产方继续用 CLI 直发。
  6. 跨机：`allow_lan=true` + 每台独立 token；只允许私网来源；文档给出两机互调示例。
- **交付物**：上述单元/脚本/文档；`tests/deploy_units_test.sh`（plutil 校验 plist、systemd 单元
  关键字段断言；无 systemd 的机器跳过并明示）。
- **非目标**：不在 M3 里替 ops 部署；不做 Ansible/配置管理平台；不开放公网。
- **验收标准（可执行）**：
  - [ ] `scripts/install.sh --dry-run` 在本机输出将执行的动作，不写系统目录；实跑只改 `$HOME`。
  - [ ] `plutil -lint` 通过；systemd 单元通过 `systemd-analyze verify`（Linux）或字段断言（Mac 跳过）。
  - [ ] `scripts/smoke_http.sh` 对本机 daemon 全部通过；STOP 用例恢复后能再发。
  - [ ] 本机 launchd `bootstrap` → `curl /healthz` 200 → `bootout` 的演练有记录（Air 或 Pro）。
  - [ ] 回滚步骤按 runbook 演练一次：停 daemon 后 CLI 直发仍成功。
  - [ ] 部署交接 alert 发 `main`：目标机、产物 sha256、验证命令、回滚命令；未做任何远端变更。
- **证据要求**：脚本输出、plutil/systemd-analyze 输出、本机 launchd 演练记录、交接消息内容。
- **风险 / 回滚**：单元文件写错会导致开机不自启或反复重启；用 `Restart=on-failure` 与
  `StartLimitBurst` 限制，runbook 给 `journalctl --user -u lark-alertd` 排查。

### M4 — 文档更新与调用顺序收口

- **背景**：0.3.0 的库 + CLI + 本地 daemon 已交付（M1–M3），但 README 仍以「Webhook 通知库」
  为主叙事，调用顺序、Orca automation 集成与故障降级没有一处讲完整；部署文档里还留着
  「部署单元在 M3」这类过期表述。用户要求更新本仓维护的文档，并准备 GitHub 同步。
- **目标**（只改文档/示例/部署说明，不改代码行为）：
  1. README/快速开始：明确 `lark-alertd` 常驻本地 HTTP `127.0.0.1:18888`，提供
     `POST /v1/card`、`POST /v1/text`（可选 `POST /v1/raw-card`）与 `GET /healthz`；
     **调用顺序 = 本地优先**：CLI 默认 POST 本地 daemon，webhook 直发只作 fallback；
     Python/Rust 新调用方给本地 HTTP 示例；直发库示例明确标注为「兼容/兜底」用法。
  2. 补 Orca automation 集成说明：**Orca 只做调度**，被调脚本调用本地 `lark-alert` CLI
     或 `127.0.0.1:18888`；**不要在 Orca 的 automation 配置、任务描述或终端环境里
     保存 webhook URL / secret / Bearer token**，凭证只放在本机 600 的
     `~/.config/lark-alert/config.toml`。
  3. 更新 deployment/troubleshooting：systemd/launchd 现状、`token`/`require_token` 判定、
     `idempotency_key` 语义与重启丢失、429/5xx 的 CLI 降级矩阵（含 503 `stopped` 不降级）、
     审计 JSONL 字段与保留策略；修掉 README 的旧路径/旧命令与过期 M3 表述。
  4. CHANGELOG 的 `0.3.0` 补一条本次文档更新记录（能力清单不虚构、不提前宣布发布）。
- **交付物**：`README.md`、`docs/operations.md`、`docs/deploy.md`、`docs/runbook.md`、
  `CHANGELOG.md`、`examples/python_local_http.py`、`examples/orca_automation_notify.sh`。
- **非目标**：不改 `src/**`、`tests/**`、`Cargo.toml` 或任何运行行为；不改
  `docs/http-api.md` 的字段、错误码、状态码与模板语义（契约是 M1 冻结件）；不改配置字段；
  不部署、不 push、不打 tag。
- **验收标准（可执行）**：
  - [ ] README 同时出现 `127.0.0.1:18888`、`POST /v1/card`、`POST /v1/text`、`/healthz`，
        并明确「CLI/Python 本地优先、webhook 仅 fallback」；直发库示例有兼容/兜底标注。
  - [ ] README 有 Orca automation 小节：Orca 只调度、不在 Orca 保存 webhook/token。
  - [ ] `docs/deploy.md` / `docs/runbook.md` / `docs/operations.md` 覆盖 systemd/launchd、
        token/require_token、幂等 key、429/5xx/stopped 降级与审计 JSONL，且不再出现
        「部署单元在 M3」这类过期表述。
  - [ ] `docs/http-api.md`、`src/**`、`tests/**`、`Cargo.toml` 零 diff（`git diff --name-only`
        只列影响文件）。
  - [ ] `bash -n examples/orca_automation_notify.sh` 与
        `python3 -m py_compile examples/python_local_http.py` 通过；`git diff --check` 干净。
  - [ ] CHANGELOG `0.3.0` 有本次文档更新条目，版本仍标「未发布」。
- **证据要求**：上述语法检查命令输出、`git diff --stat`、README 关键字段 grep 输出。
- **风险 / 回滚**：纯文档与示例；回滚 = 撤销本次文档提交，不影响运行中的 daemon/CLI。

### M5 — 修复飞书 11246：卡片 JSON 2.0 合法化

- **背景**：2026-12-11 用户报告通知未直发。leaf `lark-alertd` 自 2026-12-09 22:59 起
  `healthz.sent=0`；M8 发送返回 502 `upstream_business_error`、`feishu_code=11246`
  （`create message content fail`），reporting 只能靠 CLI 降级直发 webhook 发出。
- **已确认根因**（读码 + 飞书 2.0 文档）：M1–M4 的三套卡片（`alert`/`simple`/`report`）
  都声明 `"schema":"2.0"`，但携带两处 **v1 专有、v2 严格校验会拒绝** 的结构：
  1. `config.wide_screen_mode`：v2 `config` 只接受 `update_multi` 等受支持字段，未知属性报错；
  2. `{"tag":"note"}`：v2 已废弃 note 组件（子错误码 200861 `unsupported tag note`）。
  结果所有 card 请求都在飞书侧被拒；text 消息不受影响，但 daemon 只收到过 card。
- **目标**：
  1. `src/models/card.rs`：卡片序列化去掉 `config.wide_screen_mode`（不再输出 `config`）；
     `note` 线格式改为 v2 富文本：`{"tag":"markdown","text_size":"notation",
     "content":"<font color='grey'>…</font>"}`；`Card::note()` 公共 API 与语义不变。
  2. `src/templates.rs`：`simple`/`report` 的脚注与 mention 走同一 v2 markdown notation；
     mention 仍用 `<at id="…"></at>`，但放在 markdown 元素内，不再生成 note。
  3. `src/service/server.rs` raw-card 白名单移除 `note`（v2 不支持，放行只会 11246）；
     文档与契约同步，`note` 改为 400 `raw_card_invalid`。
  4. 回归测试：新增一个 v2 合法性断言（禁止 `config.wide_screen_mode` 与 `tag=note`，
     只允许 v2 组件标签），覆盖 `alert`/`simple`/`report` 与 raw card；service mock 增加
     11246 业务错误 → 502 `upstream_business_error` + `feishu_code=11246` + 审计记录；
     保留 200/4xx/5xx 发送路径测试。
  5. 文档：`docs/templates.md`、`docs/message-schema.md` 样例改成合法 v2；`docs/http-api.md`
     raw-card 白名单与 `note` 说明同步；`docs/runbook.md`/`docs/operations.md` 排障表补 11246；
     CHANGELOG 记 0.3.1（或 0.3.0 未发布内的 Fixed 条目，由实施时定，版本号请示 main）。
- **非目标**：不改 `POST /v1/card|/v1/text` 的字段、错误码与状态码映射；不改 CLI 参数与退出码；
  不改限频/去重/审计字段；不改 leaf 配置值（webhook/token 只由 ops 核对字段名，不打印值）；
  不部署、不 push。
- **验收标准（可执行）**：
  - [ ] `cargo test --locked --features "cli service"` 全绿；`cargo clippy --all-targets
        --locked --features "cli service" -- -D warnings` 与 `cargo fmt --all -- --check` 通过。
  - [ ] 三模板渲染结果不含 `wide_screen_mode`，不含 `"tag":"note"`；元素标签均在 v2 白名单内。
  - [ ] mock 飞书返回 11246 → daemon 502 `upstream_business_error`、`feishu_code=11246`，
        不重试；审计行含 `feishu_code=11246` 且不含 webhook/secret/token。
  - [ ] raw card 含 `note` → 400 `raw_card_invalid`；合法 v2 card 仍可发。
  - [ ] `docs/templates.md` 样例与实际渲染一致（测试断言）。
  - [ ] 部署验证（ops 执行）：leaf 重部署后发一张测试卡，`/healthz` 的 `sent` 增加、
        `failed` 不再增长，审计 `outcome=sent`（无 `feishu_code`）。
- **证据要求**：上述测试/静态检查命令输出；模板 JSON 片段（无 wide_screen_mode/note）；
  ops 的部署与 healthz/audit 验证记录（只报字段与计数，不发 webhook/token 值）。
- **风险 / 回滚**：改变卡片线格式与脚注样式，公共 API 不变；旧版客户端（<7.20）本就无法
  显示 v2 卡片，无新增影响。回滚 = 回退提交并让 ops 重部署上一版二进制；生产方 CLI 直发
  不受影响。

### M6 — 告警 feed：daemon sent-only 写入 + 共享 redact + `feed-emit` helper（D144 / infra M40 协同）

- **背景**：伞仓 D144（2026-12-21，Q-root-089..093 全 A）决定由 infra M40 主责「告警 →
  main/triage 自动化」，其中 leaf `lark-alertd`（18888）需在发送成功后写统一 feed
  `~/data/alerts/feed.jsonl`，直发 webhook 的少量 sender 用同一 helper 写同一 feed；
  plan@infra 只读核对：当前 lark-alertd 无 feed 写入、lark_alert 无导出 redact、无 feed helper。
  **规范全文见 `docs/feed.md`（`alerts-feed-v1`）**，本段只记目标与验收。
- **目标**：
  1. **共享模块 `src/feed.rs`（默认 feature 可用，不新增 crate 依赖）**：`redact`（URL / Bearer·Basic /
     JWT / 键值秘密 / 长 hex，幂等）、`normalize_for_fingerprint` + `fingerprint`（16 hex）、
     `build_line`/`build_record`（schema `1`：`ts/level/service/node/source/idempotency_key/
     title/summary/fingerprint`；title≤200、summary≤500 字符；紧凑 JSON ≤2048 字节）、
     `emit`（`flock` 排他锁 + `O_APPEND` 单次写 + UTC 日切归档 `feed-YYYY-MM-DD.jsonl` +
     清理 >retain_days 归档；目录 700、文件/锁 600）、`now_ts()`。
  2. **daemon 接线**：`[feed] enabled(默认 false)/path(默认 ~/data/alerts/feed.jsonl)/
     retain_days(默认 14)` 严格 TOML、随现有机制热更新（失败保留旧值）；仅 `outcome=sent`
     后写一行（`source=lark-alertd`），dedup/busy/rate_limited/失败/超时不写；写失败只
     stderr + `healthz.counters.feed_errors`，不改变 200 响应；成功记 `feed_written`；映射表见
     `docs/feed.md` §10。`enabled=false` 时完全不碰文件系统；18888 启用、18889 report 不启用
     由配置决定（代码不按端口分支）。
  3. **`feed-emit` CLI 与库 helper**：`lark-alert feed-emit --source …`（不发 HTTP、不依赖 daemon，
     路径 `--path` > 配置 `[feed].path` > 默认，`retain_days` 同理，不受 `enabled` 门控）；
     写失败退出码 8；供 market_data notify / exmon 等直发 sender 复用同一 schema/redact/轮转。
     `lark-alert --direct` 不自动写 feed。
  4. **Golden fixture**：`tests/fixtures/alerts_feed_golden.json`（§9 必含用例），Rust 测试与
     infra `scripts/reporting/alerts_feed.py` 测试共用同一份（main 转发 plan@infra 逐字节复制并
     记录 sha256）。Python 绑定本轮可不做（非目标，后续需要再加）。
  5. **文档**：`docs/feed.md`（规范，plan 已写）、`docs/config.md`（`[feed]` 字段表）、
     `docs/http-api.md`（healthz 计数追加）、`docs/operations.md` / `docs/runbook.md`（feed 巡检/
     排障）、`deploy/config.example.toml`、`README.md`、`CHANGELOG.md`（0.3.0 未发布 Added）。
- **非目标**：不做 relay/expected 分类/Orca automation（infra M40）；不改告警内容、路由、模板、
  既有 HTTP 请求字段与已有错误码；不改 `lark-alert text/card/health` 行为与既有退出码；不写
  Python 绑定；不部署、不 push、不打 tag；不改 leaf 配置（ops 在 M6 验收后按 infra O2 配置）。
- **验收标准（可执行）**：
  - [ ] `cargo test --locked --features "cli service"` 全绿；新增 feed golden/daemon/CLI 测试覆盖
        `docs/feed.md` §9 全部 15 类用例；`cargo test --locked`（默认 feature）全绿。
  - [ ] `cargo clippy --all-targets --locked --features "cli service" -- -D warnings` 与
        `cargo fmt --all -- --check` 通过。
  - [ ] daemon：sent 写一行、dedup/failed/stopped/rate_limited/busy/invalid 不写；`enabled=false`
        不建目录不建文件；写失败（如 path 指向目录/不可写）仍返回 200 且 `feed_errors` 增长；
        热更新 enabled/path/retain_days 生效、非法配置保留旧值并 `reload_ok=false`；
        feed 行脱敏 canary 全通过且 ≤2048 字节；健康检查计数正确。
  - [ ] 轮转/清理：UTC 日切归档名为 `feed-<file_day>.jsonl`，`retain_days=14` 只删
        `< today-14` 的归档，不动活动文件/锁/无关文件；文件 600、目录 700；并发/锁下不截断行。
  - [ ] CLI `feed-emit`：写成功 0 + `--json` 字段；空 source / 非法 level / retain-days 0 → 2；
        写失败 → 8；配置 path/retain_days 与 `--path` 优先级符合规范；不触发任何 HTTP 请求。
  - [ ] golden fixture 已生成并由 plan 把路径与 sha256 报 main（供 infra 侧逐字节复用）。
  - [ ] `git diff --name-only` 未超出 TODO-M6 §0.1 影响文件（PLAN.md/TODO-M6.md/docs/feed.md 由 plan 提交）。
- **证据要求**：`cargo test --locked --features "cli service"`、`cargo test --locked`、
  `cargo clippy --all-targets --locked --features "cli service" -- -D warnings`、
  `cargo fmt --all -- --check` 的 evidence_run 输出；golden fixture sha256；`git diff --stat`。
- **风险 / 回滚**：默认 `[feed].enabled=false`，未配置的实例行为完全不变；feed 写失败绝不
  影响发送；新增 `healthz.counters` 两个字段为向后兼容追加；CLI 新增子命令与退出码 8 不影响
  既有命令。回滚 = 回退提交并由 ops 重部署上一版二进制；已写 feed 文件不参与发送主链路。
- **部署交接（不是 todo 执行）**：验收+提交后由 plan 报 main；infra M40 O2 由 ops 走
  `ops_request → 批准 → ops_apply` 在 leaf 18888 配置 `[feed] enabled=true,
  path=~/data/alerts/feed.jsonl, retain_days=14`，18889 不启用。
- **交付记录（2026-12-21）**：状态 **merged / committed**。立项 docs 提交 `4e565179`；
  TDD red E1 → green E2–E5 → verify E6–E9 全 exit 0（`cargo test --locked --features
  "cli service"`、`cargo test --locked`、clippy `-D warnings`、fmt）；lane
  `lark_alert-M6-0f00c2` 实现提交 `6dbbec18`（`feat(M6)`，22 文件），main 合并 **`f91d07b9`**
  到 canonical 并释放 lane。Golden fixture `tests/fixtures/alerts_feed_golden.json`
  sha256 `eb04d117a131eaf208771c9fa25a5ca6848181918c4f933110e484bafcaef27b`（40 条 / §9 15 类）
  已交 main 转 plan@infra 逐字节复用；规范 `docs/feed.md`（`alerts-feed-v1`）。部署待 infra M40
  落地后由 ops 走 `ops_request → 批准 → ops_apply`（leaf 18888 `[feed] enabled=true`，18889 不启用）。

## 7. 接口契约（`lark-alert-http-v1`，草案）

> M1 冻结后写入 `docs/http-api.md`；M2 实现必须与此一致，改契约需 plan 更新 PLAN 并通知 main。

### 7.1 传输与鉴权

- HTTP/1.1 + JSON；`Content-Type: application/json`；请求体上限 64 KiB。
- `Authorization: Bearer <token>`：来源非回环时必需；回环在配置了 `require_token=true` 时也必需。
- 请求可带 `X-Request-Id`；响应总是返回 `X-Request-Id`（未提供则生成 32 位 hex）。
- 时间一律 UTC ISO-8601；`timestamp` 缺省由服务端填当前时间。

### 7.2 端点

**POST /v1/card**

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

- `template`：`alert`（默认）| `simple` | `report`。
- 必填随模板不同（§7.3）；未知键 → 400，避免拼写错误静默丢字段。
- `mention` 只接受 `[A-Za-z0-9_-]` 的 user id/open_id，渲染为 v2 `markdown` 元素里的
  `<at id="..."></at>`（`plain_text` 不解析 `<at>`）；脚注用同一 markdown 元素的
  `<font color='grey'>…</font>` 表示；非法字符 → 400。

**POST /v1/text**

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

- `text` 1–4000 字符，保留换行；空串 → 400。
- `service` / `node` / `level` 均为**可选审计元数据**：不改变 text 消息外观（text 没有颜色/模板），
  只写入审计 JSONL 并参与幂等作用域；`level` 仍只接受五个枚举值，缺省 `info`。

**POST /v1/raw-card**（`allow_raw_card=true` 才启用）

```json
{"card": {"schema": "2.0", "header": {...}, "body": {"elements": [...]}}, "idempotency_key": "..."}
```

- 仅允许元素 `div` / `hr` / `markdown` / `plain_text` / `lark_md`；拒绝 `button`/`action`/`image`/`open_url`
  与 v2 已废弃的 `note`；`header.template` 只允许 `blue|green|orange|red|carmine`，超限 → 400。

**GET /healthz**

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

- 回环免 token；LAN 需 token；不探测飞书，不做 readiness 外呼。

### 7.3 模板清单（`lark-alert-http-v1` 初始集）

| 模板 | 必填 | 可选 | 渲染 |
|---|---|---|---|
| `alert` | `service`、`node`、`markdown` | `title`（默认 `Alert`）、`level`（默认 `info`）、`timestamp`（默认 now）、`summary`、`fields`、`mention`、`details`、`note` | 复用 `Card`：header 颜色随 level，正文 markdown，key-value 字段；脚注/mention 以 v2 `markdown`（notation、grey）渲染 |
| `simple` | `markdown` | `title`（默认空）、`level`（默认 `info`）、`mention`、`note` | 单 div + 可选 note；无 service/node 字段，适合进度通知 |
| `report` | `title`、`markdown` | `level`（默认 `info`）、`fields`、`mention`、`note` | 标题 + 正文 + 宽字段列表，适合日报/摘要 |

- `level` 固定映射：`info=blue`、`success=green`、`warning=orange`、`error=red`、`critical=carmine`。
- 不使用 emoji；模板渲染结果必须与 `docs/message-schema.md` 的统一卡片样式一致。

### 7.4 错误码（稳定，不再改名）

| HTTP | `error.code` | 触发 | 客户端应 |
|---|---|---|---|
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

### 7.5 CLI 与退出码

```
lark-alert text "deploy finished" --service deploy --node leaf --level info \
  [--endpoint http://127.0.0.1:18888] [--config PATH] [--direct] [--no-fallback] [--json]

lark-alert card --template alert --service market_data --node leaf --level error \
  --title "A股日更失败" --markdown "**授权失败**" [--field host=10.0.0.1]... \
  [--mention ou_xxx]... [--summary ...] [--details ...] [--note ...] \
  [--idempotency-key ...] [--endpoint ...] [--config ...] [--direct] [--no-fallback] [--json]

lark-alert health [--endpoint ...] [--json]

lark-alert feed-emit --source SRC [--service S] [--node N] [--level L] \
  [--title T] [--summary S] [--idempotency-key K] [--path P] [--retain-days N] \
  [--config ...] [--json]
```

| 退出码 | 含义 |
|---|---|
| 0 | 已发送（`mode=http` 或 `mode=direct`）；或 `feed-emit` 写入成功 |
| 2 | 用法/参数错误 |
| 3 | 请求校验失败 |
| 4 | 鉴权失败 |
| 5 | 限频（服务端 429） |
| 6 | 发送失败（含 `--no-fallback` 时服务不可达） |
| 7 | 服务处于 STOP |
| 8 | `feed-emit` 写 feed 失败（M6 新增；不影响已发送告警） |

- 默认 `--endpoint http://127.0.0.1:18888`；连接失败、429、5xx 时，若配置里有 webhook 且未
  `--no-fallback`，则直发并 stderr 打印 `fallback=direct`。
- `--json` 只输出结果 JSON（stdout），诊断写 stderr；任何输出不得含 webhook/secret/token。

### 7.6 配置、限频、去重、审计

配置文件默认 `~/.config/lark-alert/config.toml`（可用 `--config` 或 `LARK_ALERT_CONFIG`），
权限必须 600；目录 700。

```toml
bind = "127.0.0.1:18888"
webhook_url = "https://open.feishu.cn/open-apis/bot/v2/hook/…"
secret = ""                     # 可选，飞书签名
allow_lan = false               # true 时强制要求 tokens 非空
require_token = false           # true 时回环也要 token
tokens = [{ name = "leaf", value = "…" }]
stop_file = "~/.config/lark-alert/STOP"
max_body_bytes = 65536
allow_raw_card = false

[dur]
request_timeout_secs = 10
max_retries = 3
max_in_flight = 8
queue_depth = 32
total_deadline_secs = 15

[rate_limit]
per_minute = 20
burst = 5
global_per_minute = 60
global_burst = 10

[dedup]
idempotency_ttl_secs = 600
content_window_secs = 0          # 0 = 关闭内容指纹去重

[audit]
dir = "~/.local/state/lark-alert"
include_content = false
retain_days = 14

[feed]                           # M6 新增；规范 docs/feed.md
enabled = false                  # 默认 false；只有 18888 alerts 实例在 leaf 启用
path = "~/data/alerts/feed.jsonl"
retain_days = 14
```

- 限频：每 token 与全局两级令牌桶；`idempotency_key` 重放不消耗额度；超限 429 + `Retry-After`。
- 去重：仅缓存成功发送；失败允许同 key 重试；进程重启丢失去重表（本地服务可接受，文档写明）。
- 审计 JSONL 字段：`ts, request_id, source_ip, token, endpoint, template, service, node, level,
  idempotency_key, deduplicated, outcome, http_status, feishu_code, attempts, latency_ms,
  content_sha256, content_bytes`。
- 审计不含：webhook URL、secret、Bearer token、请求正文（`include_content=true` 才额外记正文）。
- 写审计失败：stderr + 计数器，不阻断发送。
- 热更新：配置 mtime 变化或 SIGHUP 重载；解析/校验失败保留旧配置，审计一条
  `config_reload_failed`（含原因，不含 secret）。

### 7.7 部署与回滚（M3 交付，ops 执行）

- 单元：`systemd --user`（leaf/xiaoxin）；`launchd`（Air，日志在 `~/Library/Logs`）。
- 顺序：leaf → xiaoxin → Air；每台先 `curl /healthz`，再发一条测试卡片。
- 回滚：`systemctl --user disable --now lark-alertd` / `launchctl bootout`；生产方继续用
  `lark-alert` CLI 直发（不依赖 daemon）。不改动任何生产方代码即可回退。
- 远端操作只由 `ops@infra` 执行；本仓里程碑只提供文件与验证命令。

## 8. 风险与未决问题

1. **模板初始集是否够用**：`alert`/`simple`/`report` 覆盖告警、一行通知、日报；交易类卡片
   （订单/成交）暂用 `alert` + fields。若 main 认为需要专用 `trade`/`deploy` 模板，M1 前提出。
2. **raw card 是否 M2 就开放**：默认关闭、仅白名单元素；若判断风险高可整体后移，不影响主链路。
3. **axum/tokio 体积**：只进 `service` feature，默认/Python 构建不引入；CI 需加 all-features 任务。
4. **去重不持久**：daemon 重启后同一 `idempotency_key` 会再发一次；本地服务可接受，
   需要更强语义时改用落盘 SQLite（另立里程碑）。
5. **飞书限流**：单 bot 约每分钟上限未知且会变；默认 20/min 保守，超限错误码 11232 已有秒级退避。
6. **配置 600 的跨平台检查**：macOS 与 Linux 的 mode 位语义一致；若未来 Windows 支持需另定。
7. **热更新与 D25**：资金/开关类参数不在本服务内；本服务的限频/去重属于运行阈值，按 D25 热更新。
