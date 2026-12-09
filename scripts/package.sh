#!/usr/bin/env bash
# Build a relocatable tarball for lark-alert / lark-alertd.
#
# The package contains binaries, deploy templates and docs only — never a real
# config, secret or audit log.

set -euo pipefail

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

OUT="$REPO_DIR/dist"
TARGET=""

usage() {
    cat <<'EOF'
usage: package.sh [options]

  --out DIR       output directory (default: <repo>/dist)
  --target TRIPLE override the target triple used in the file name
  -h, --help
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --out) OUT=$2; shift 2 ;;
        --target) TARGET=$2; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) printf 'package.sh: unknown argument: %s\n' "$1" >&2; exit 2 ;;
    esac
done

VERSION=$(sed -n 's/^version = "\([0-9][^"]*\)"$/\1/p' "$REPO_DIR/Cargo.toml" | head -n 1)
[ -n "$VERSION" ] || { printf 'package.sh: cannot read version from Cargo.toml\n' >&2; exit 1; }
if [ -z "$TARGET" ]; then
    TARGET=$(rustc -vV | sed -n 's/^host: //p')
fi
[ -n "$TARGET" ] || { printf 'package.sh: cannot determine target triple\n' >&2; exit 1; }

NAME="lark-alert-$VERSION-$TARGET"
STAGE="$OUT/$NAME"
ARCHIVE="$OUT/$NAME.tar.gz"

printf 'building release binaries (features: cli service)...\n'
(cd "$REPO_DIR" && cargo build --release --features "cli service" --bins)

TARGET_DIR=$(cd "$REPO_DIR" && cargo metadata --no-deps --format-version 1 2>/dev/null \
    | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
[ -n "$TARGET_DIR" ] || TARGET_DIR="$REPO_DIR/target"

rm -rf "$STAGE"
mkdir -p "$STAGE/bin" "$STAGE/deploy/systemd" "$STAGE/deploy/launchd" "$STAGE/docs"

install -m 755 "$TARGET_DIR/release/lark-alert" "$STAGE/bin/lark-alert"
install -m 755 "$TARGET_DIR/release/lark-alertd" "$STAGE/bin/lark-alertd"
install -m 644 "$REPO_DIR/deploy/config.example.toml" "$STAGE/deploy/config.example.toml"
install -m 644 "$REPO_DIR/deploy/systemd/lark-alertd.service" "$STAGE/deploy/systemd/lark-alertd.service"
install -m 644 "$REPO_DIR/deploy/launchd/com.lark-alert.lark-alertd.plist" "$STAGE/deploy/launchd/com.lark-alert.lark-alertd.plist"
install -m 644 "$REPO_DIR/docs/deploy.md" "$STAGE/docs/deploy.md"
install -m 644 "$REPO_DIR/docs/runbook.md" "$STAGE/docs/runbook.md"
install -m 644 "$REPO_DIR/docs/config.md" "$STAGE/docs/config.md"
install -m 644 "$REPO_DIR/README.md" "$STAGE/README.md"
install -m 755 "$REPO_DIR/scripts/install.sh" "$STAGE/install.sh"

tar -czf "$ARCHIVE" -C "$STAGE" .

if command -v sha256sum >/dev/null 2>&1; then
    HASH=$(sha256sum "$ARCHIVE" | awk '{print $1}')
else
    HASH=$(shasum -a 256 "$ARCHIVE" | awk '{print $1}')
fi
printf '%s  %s\n' "$HASH" "$(basename "$ARCHIVE")" > "$OUT/SHA256SUMS"

SIZE=$(wc -c < "$ARCHIVE" | tr -d ' ')
printf '\npackage: %s\n' "$ARCHIVE"
printf 'size:    %s bytes\n' "$SIZE"
printf 'sha256:  %s\n' "$HASH"
printf 'sums:    %s\n' "$OUT/SHA256SUMS"
