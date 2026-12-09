# 部署 `lark-alertd`

`lark-alertd` 是每台机器本地的通知服务。部署单元只面向**本机用户**（systemd user /
launchd），不开放公网、不做 TLS、不做多 webhook。

- 本仓的 M3 **不执行任何远端变更**。leaf / xiaoxin / MacBook Air 的实际安装、启停由
  `ops@infra` 走 `ops_request → 用户批准 → ops_apply`。
- 版本保持 `0.3.0`；发布 tag 由用户另行决定。
- 目标平台：Linux（leaf / xiaoxin）用 `systemd --user`；macOS（Air）用 `launchd`。

## 1. 产物与校验

```bash
bash scripts/package.sh --out dist
# 输出: dist/lark-alert-0.3.0-<target>.tar.gz + dist/SHA256SUMS
```

- 包内只有：`bin/lark-alert`、`bin/lark-alertd`、`deploy/**`、`docs/{deploy,runbook,config}.md`、README。
- **不含**真实 config、secret、audit。
- 交接时带上 `sha256`，对方解包后可复算：

```bash
sha256sum -c SHA256SUMS        # Linux
shasum -a 256 -c SHA256SUMS    # macOS
```

## 2. 安装（每台机器，本机操作）

从产物解包目录（含 `bin/`）：

```bash
tar -xzf lark-alert-0.3.0-<target>.tar.gz -C /tmp/lark-alert-pkg
bash /tmp/lark-alert-pkg/install.sh --from /tmp/lark-alert-pkg --dry-run
bash /tmp/lark-alert-pkg/install.sh --from /tmp/lark-alert-pkg          # 只写文件，不启动
```

或直接从仓库的 release 构建：

```bash
cargo build --release --features "cli service" --bins
bash scripts/install.sh --no-enable --from target/release
```

`install.sh` 只写 `$HOME`：

| 路径 | 权限 |
| --- | --- |
| `~/.local/bin/lark-alert`、`lark-alertd` | 755 |
| `~/.config/lark-alert/` | 700 |
| `~/.config/lark-alert/config.toml` | 600（已存在则不覆盖） |
| `~/.local/state/lark-alert/` | 700（审计） |
| Linux：`~/.config/systemd/user/lark-alertd.service` | 644 |
| macOS：`~/Library/LaunchAgents/com.lark-alert.lark-alertd.plist` | 644（`__HOME__` 已渲染） |

然后编辑 `config.toml`：填 `webhook_url`（必需）、按需 `secret` / `tokens`。

### 跨机（LAN + token）

```toml
allow_lan = true
require_token = false          # 回环免 token
tokens = [{ name = "leaf", value = "REPLACE_WITH_LONG_RANDOM" }]
bind = "192.168.0.109:18888"   # 只允许回环/私网
```

- 每台机器使用独立 token，name 会进审计；值只放在 600 的配置里。
- 非回环来源没有 token → 403/401；`require_token = true` 时回环也要 token。
- 不允许 `0.0.0.0` / `::` / 公网地址。

## 3. 启用与验证

### Linux（leaf / xiaoxin）

```bash
systemctl --user daemon-reload
systemctl --user enable --now lark-alertd
systemctl --user status lark-alertd
journalctl --user -u lark-alertd -n 50 --no-pager
```

### macOS（MacBook Air）

```bash
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.lark-alert.lark-alertd.plist
launchctl print gui/$(id -u)/com.lark-alert.lark-alertd
tail -n 50 ~/Library/Logs/lark-alertd.log ~/Library/Logs/lark-alertd.err.log
```

日志放在 `~/Library/Logs`，**不要**放 `~/Documents`（TCC）。

### 冒烟

```bash
bash scripts/smoke_http.sh --endpoint http://127.0.0.1:18888
# 配了 token 时（默认只验证“带 token 的请求 200”）：
bash scripts/smoke_http.sh --endpoint http://127.0.0.1:18888 --token "$TOKEN"
# 仅当 daemon 配了 require_token = true 时，才断言“无 token = 401”：
bash scripts/smoke_http.sh --endpoint http://127.0.0.1:18888 --token "$TOKEN" --require-token
# STOP 期间：
bash scripts/smoke_http.sh --endpoint http://127.0.0.1:18888 --expect-stopped
# 可选：顺带发一张卡片 / 断言已触发限频
bash scripts/smoke_http.sh --endpoint http://127.0.0.1:18888 --card
bash scripts/smoke_http.sh --endpoint http://127.0.0.1:18888 --expect-rate-limited
```

跨机推荐的 `allow_lan = true` + `require_token = false` 下，回环请求本来就不需要 token，
所以不要加 `--require-token`（否则会误报失败）。

`smoke_http.sh` 检查 healthz、鉴权（按上面的规则）、发送、同 key replay；30 秒内可判断服务
是否可用。

### 本轮部署批次（2026-12-09，main 批准）

- **范围：仅 leaf 一台**；xiaoxin / Air 等 leaf 稳定后另排。
- **产物**：从 `30337b0` 在 leaf 本地构建 Linux release
  （`cargo build --release --features "cli service" --bins`）；不要把 macOS 产物拷到 Linux。
- **配置**：只填 `webhook_url`；保持 `allow_lan = false`、`require_token = false`、`tokens = []`，
  只监听回环。
- **安装**：`bash scripts/install.sh --no-enable --from target/release`；默认不启停服务。
- **验证**：`/healthz` 200 → `smoke_http.sh`（healthz/text/replay）→ STOP 时 503
  → 删除 STOP 恢复 → 停 daemon 后 `lark-alert --direct text` 成功。
- **版本**：0.3.0 **不发布、不打 tag**；crates.io / PyPI 以后另行决定。
- **已知限制**：去重表不持久；504 时后台发送可能已送达（at-least-once）；单 webhook。
  详见 [`runbook.md`](./runbook.md)。
- **执行人**：`ops@infra`（`ops_request → 用户批准 → ops_apply`）；plan/todo 不执行远端变更。

## 4. 升级

1. 解包新版本到临时目录并校验 sha256。
2. 停 daemon（`systemctl --user stop lark-alertd` / `launchctl bootout …`）。
3. 备份并替换 `~/.local/bin/lark-alert{,d}`（保留上一版二进制）。
4. 启动 daemon，跑 `smoke_http.sh`。
5. 失败则换回旧二进制并重启。

## 5. 回滚

```bash
# Linux
systemctl --user disable --now lark-alertd
# macOS
launchctl bootout gui/$(id -u)/com.lark-alert.lark-alertd

# 生产方继续用 CLI 直发（不依赖 daemon）
lark-alert --direct text "rollback check" --config ~/.config/lark-alert/config.toml
```

回滚不需要改生产方代码：CLI 的服务不可达降级直发仍然有效。

## 6. 安全边界

- 只监听回环或私网；不开放公网端口、不装代理。
- 配置 600 / 目录 700，daemon 启动与热更新都会检查。
- 审计只记 token 的 name；webhook/secret/token 永不进日志。
- systemd unit：`NoNewPrivileges`、`ProtectSystem=strict`、`ProtectHome=read-only`、
  `ReadWritePaths` 只给审计目录。

## 7. 本机演练记录（由用户/ops 回填）

M3 只提供文件与命令，以下在交接后执行并记录结果：

| 主机 | 操作 | 结果 | 日期 |
| --- | --- | --- | --- |
| leaf | `systemctl --user enable --now lark-alertd` → `/healthz` 200 → `disable --now` | 待执行 | — |
| xiaoxin | 同上 | 待执行 | — |
| Air | `launchctl bootstrap gui/$UID …` → `/healthz` 200 → `bootout` | 待执行 | — |
| 任一 | 停 daemon 后 `lark-alert --direct text` | 本地已验证（todo） | 2026-12-09 |

## 8. 交接

给 `main`/`ops` 的信息应包含：commit、target、产物 sha256、每台目标机、配置差异
（token/webhook 只说明字段，不发值）、验证命令、回滚命令。M3 本身不执行远端命令。
