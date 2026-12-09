#!/usr/bin/env bash
# Install lark-alert / lark-alertd for the current user only.
#
# Default: write files, do not start or enable anything.
# Never touches the network or any path outside $HOME.

set -euo pipefail

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
if [ -f "$SCRIPT_DIR/deploy/config.example.toml" ]; then
    # Unpacked release package: install.sh sits next to deploy/.
    REPO_DIR="$SCRIPT_DIR"
else
    REPO_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
fi

FROM="$REPO_DIR/target/release"
DRY_RUN=0
ENABLE=0
UNINSTALL=0

usage() {
    cat <<'EOF'
usage: install.sh [options]

  --from DIR         binaries directory or unpacked package root (default: target/release)
  --bin-dir DIR      default: $HOME/.local/bin
  --config-dir DIR   default: $HOME/.config/lark-alert
  --state-dir DIR    default: $HOME/.local/state/lark-alert
  --dry-run          print actions, write nothing
  --no-enable        write files only (default)
  --enable           also start/enable the user service on this machine
  --uninstall        remove the unit/plist and binaries; keep config and audit
  -h, --help         show this help
EOF
}

die() {
    printf 'install.sh: %s\n' "$*" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case "$1" in
        --from) FROM=$2; shift 2 ;;
        --bin-dir) BIN_DIR_OVERRIDE=$2; shift 2 ;;
        --config-dir) CONFIG_DIR_OVERRIDE=$2; shift 2 ;;
        --state-dir) STATE_DIR_OVERRIDE=$2; shift 2 ;;
        --dry-run) DRY_RUN=1; shift ;;
        --no-enable) ENABLE=0; shift ;;
        --enable) ENABLE=1; shift ;;
        --uninstall) UNINSTALL=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown argument: $1" ;;
    esac
done

[ -n "${HOME:-}" ] || die "HOME is not set"
[ "$HOME" != "/" ] || die "refusing to install with HOME=/"

BIN_DIR=${BIN_DIR_OVERRIDE:-$HOME/.local/bin}
CONFIG_DIR=${CONFIG_DIR_OVERRIDE:-$HOME/.config/lark-alert}
STATE_DIR=${STATE_DIR_OVERRIDE:-$HOME/.local/state/lark-alert}

case "$(uname -s)" in
    Linux) PLATFORM=linux ;;
    Darwin) PLATFORM=macos ;;
    *) die "unsupported platform: $(uname -s)" ;;
esac

SYSTEMD_DEST="$HOME/.config/systemd/user/lark-alertd.service"
PLIST_LABEL=com.lark-alert.lark-alertd
PLIST_DEST="$HOME/Library/LaunchAgents/$PLIST_LABEL.plist"
LOG_DIR="$HOME/Library/Logs"

run() {
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '+ %s\n' "$*"
    else
        "$@"
    fi
}

note() {
    printf '%s\n' "$*"
}

find_bin() {
    name=$1
    for candidate in "$FROM/$name" "$FROM/bin/$name"; do
        if [ -f "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    case "$FROM" in
        /*) return 1 ;;
    esac
    # In the umbrella workspace `target/` lives one level above this repo.
    for candidate in "$REPO_DIR/../$FROM/$name" "$REPO_DIR/../$FROM/bin/$name"; do
        if [ -f "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    return 1
}

if [ "$UNINSTALL" -eq 1 ]; then
    note "uninstall: this removes only the unit/plist and the two binaries."
    note "config ($CONFIG_DIR) and audit ($STATE_DIR) are kept."
    note "Stop the service first if it is running:"
    if [ "$PLATFORM" = linux ]; then
        note "  systemctl --user disable --now lark-alertd"
        run rm -f "$SYSTEMD_DEST"
        if [ "$DRY_RUN" -eq 0 ] && command -v systemctl >/dev/null 2>&1; then
            systemctl --user daemon-reload || true
        fi
    else
        note "  launchctl bootout gui/$(id -u)/$PLIST_LABEL"
        run rm -f "$PLIST_DEST"
    fi
    run rm -f "$BIN_DIR/lark-alert" "$BIN_DIR/lark-alertd"
    note "done."
    exit 0
fi

ALERT_BIN=$(find_bin lark-alert || true)
DAEMON_BIN=$(find_bin lark-alertd || true)
if [ "$DRY_RUN" -eq 0 ] && { [ -z "$ALERT_BIN" ] || [ -z "$DAEMON_BIN" ]; }; then
    die "missing binaries under $FROM (expected lark-alert and lark-alertd, or bin/…); build with: cargo build --release --features 'cli service' --bins"
fi
[ -n "$ALERT_BIN" ] || ALERT_BIN="$FROM/lark-alert"
[ -n "$DAEMON_BIN" ] || DAEMON_BIN="$FROM/lark-alertd"

note "installing for user: $USER ($PLATFORM)"
note "  binaries: $BIN_DIR"
note "  config:   $CONFIG_DIR"
note "  state:    $STATE_DIR"

run mkdir -p "$BIN_DIR" "$CONFIG_DIR" "$STATE_DIR"
run chmod 700 "$CONFIG_DIR" "$STATE_DIR"
run install -m 755 "$ALERT_BIN" "$BIN_DIR/lark-alert"
run install -m 755 "$DAEMON_BIN" "$BIN_DIR/lark-alertd"

if [ -f "$CONFIG_DIR/config.toml" ]; then
    note "keeping existing config: $CONFIG_DIR/config.toml"
else
    run install -m 600 "$REPO_DIR/deploy/config.example.toml" "$CONFIG_DIR/config.toml"
    note "installed example config (edit webhook_url before starting): $CONFIG_DIR/config.toml"
fi

if [ "$PLATFORM" = linux ]; then
    run mkdir -p "$HOME/.config/systemd/user"
    run install -m 644 "$REPO_DIR/deploy/systemd/lark-alertd.service" "$SYSTEMD_DEST"
    note "unit: $SYSTEMD_DEST"
else
    run mkdir -p "$HOME/Library/LaunchAgents" "$LOG_DIR"
    if [ "$DRY_RUN" -eq 1 ]; then
        note "+ sed s|__HOME__|$HOME|g $REPO_DIR/deploy/launchd/$PLIST_LABEL.plist > $PLIST_DEST"
    else
        sed "s|__HOME__|$HOME|g" "$REPO_DIR/deploy/launchd/$PLIST_LABEL.plist" > "$PLIST_DEST"
        chmod 644 "$PLIST_DEST"
    fi
    note "launchd: $PLIST_DEST (logs in $LOG_DIR)"
fi

if [ "$ENABLE" -eq 1 ]; then
    note "enabling and starting the service on THIS machine (user scope):"
    if [ "$PLATFORM" = linux ]; then
        run systemctl --user daemon-reload
        run systemctl --user enable --now lark-alertd
    else
        run launchctl bootstrap "gui/$(id -u)" "$PLIST_DEST"
    fi
else
    note "not starting (default). Enable later with --enable, or manually:"
    if [ "$PLATFORM" = linux ]; then
        note "  systemctl --user daemon-reload && systemctl --user enable --now lark-alertd"
    else
        note "  launchctl bootstrap gui/$(id -u) $PLIST_DEST"
    fi
fi

note "done."
