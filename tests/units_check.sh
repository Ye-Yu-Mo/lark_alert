#!/usr/bin/env bash
# Static checks for the deployment units and example config.
# Safe on macOS and Linux; missing tools are skipped explicitly.

set -euo pipefail

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
UNIT="$ROOT/deploy/systemd/lark-alertd.service"
PLIST="$ROOT/deploy/launchd/com.lark-alert.lark-alertd.plist"
CONFIG="$ROOT/deploy/config.example.toml"

FAILURES=0

pass() { printf 'ok: %s\n' "$*"; }
skip() { printf 'skip: %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; FAILURES=$((FAILURES + 1)); }

contains() {
    file=$1
    needle=$2
    label=$3
    if grep -Fq -- "$needle" "$file"; then
        pass "$label"
    else
        fail "$label (missing: $needle)"
    fi
}

[ -f "$UNIT" ] || fail "missing $UNIT"
[ -f "$PLIST" ] || fail "missing $PLIST"
[ -f "$CONFIG" ] || fail "missing $CONFIG"

if [ -f "$UNIT" ]; then
    contains "$UNIT" 'ExecStart=%h/.local/bin/lark-alertd --config %h/.config/lark-alert/config.toml' 'systemd ExecStart'
    contains "$UNIT" 'Restart=on-failure' 'systemd Restart'
    contains "$UNIT" 'RestartSec=2' 'systemd RestartSec'
    contains "$UNIT" 'NoNewPrivileges=true' 'systemd NoNewPrivileges'
    contains "$UNIT" 'ProtectSystem=strict' 'systemd ProtectSystem'
    contains "$UNIT" 'ReadWritePaths=%h/.local/state/lark-alert' 'systemd ReadWritePaths'
    contains "$UNIT" 'RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6' 'systemd address families'
    contains "$UNIT" 'WantedBy=default.target' 'systemd install target'
fi

if [ -f "$PLIST" ]; then
    if command -v plutil >/dev/null 2>&1; then
        if plutil -lint "$PLIST" >/dev/null; then
            pass 'plist lint'
        else
            fail 'plist lint'
        fi
    else
        skip 'plutil not available (Linux)'
    fi
    contains "$PLIST" 'com.lark-alert.lark-alertd' 'plist label'
    contains "$PLIST" '__HOME__/.local/bin/lark-alertd' 'plist program'
    contains "$PLIST" 'SuccessfulExit' 'plist KeepAlive'
    contains "$PLIST" '__HOME__/Library/Logs/lark-alertd.log' 'plist stdout log'
    contains "$PLIST" '__HOME__/Library/Logs/lark-alertd.err.log' 'plist stderr log'
    if grep -Fq 'Documents' "$PLIST"; then
        fail 'plist must not log into ~/Documents (TCC)'
    else
        pass 'plist avoids ~/Documents'
    fi
fi

if [ -f "$CONFIG" ]; then
    contains "$CONFIG" 'webhook_url = "https://open.feishu.cn/open-apis/bot/v2/hook/REPLACE_ME"' 'example config placeholder webhook'
    contains "$CONFIG" 'secret = ""' 'example config empty secret'
    if grep -Eq 'hook/[A-Za-z0-9]{10,}' "$CONFIG"; then
        fail 'example config looks like it contains a real webhook token'
    else
        pass 'example config has no real webhook token'
    fi
fi

if command -v systemd-analyze >/dev/null 2>&1; then
    if [ -x "$HOME/.local/bin/lark-alertd" ]; then
        if systemd-analyze verify "$UNIT" >/dev/null 2>&1; then
            pass 'systemd-analyze verify'
        else
            fail 'systemd-analyze verify'
        fi
    else
        skip 'systemd-analyze verify (lark-alertd not installed in this HOME)'
    fi
else
    skip 'systemd-analyze not available'
fi

if [ "$FAILURES" -ne 0 ]; then
    printf '%d deployment check(s) failed\n' "$FAILURES" >&2
    exit 1
fi
printf 'all deployment checks passed\n'
