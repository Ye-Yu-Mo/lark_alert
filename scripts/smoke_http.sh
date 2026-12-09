#!/usr/bin/env bash
# Smoke-test a running lark-alertd within ~30 seconds.
#
# Only curl + grep/sed are required. The token is never printed.

set -euo pipefail

ENDPOINT=http://127.0.0.1:18888
TOKEN=${LARK_ALERT_TOKEN:-}
TEXT=""
EXPECT_STOPPED=0
EXPECT_RATE_LIMITED=0
REQUIRE_TOKEN=0
CHECK_CARD=0
SKIP_SEND=0

usage() {
    cat <<'EOF'
usage: smoke_http.sh [options]

  --endpoint URL     default: http://127.0.0.1:18888
  --token TOKEN      Bearer token (or set LARK_ALERT_TOKEN)
  --text TEXT        text message body (default: hostname + UTC time)
  --require-token    assert that a request without token returns 401
                     (only valid when the daemon has require_token = true)
  --expect-stopped   assert POST returns 503 stopped
  --expect-rate-limited  assert POST returns 429 rate_limited
  --card             also send one simple card
  --skip-send        only check healthz/auth, do not send
  -h, --help
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --endpoint) ENDPOINT=$2; shift 2 ;;
        --token) TOKEN=$2; shift 2 ;;
        --text) TEXT=$2; shift 2 ;;
        --expect-stopped) EXPECT_STOPPED=1; shift ;;
        --expect-rate-limited) EXPECT_RATE_LIMITED=1; shift ;;
        --require-token) REQUIRE_TOKEN=1; shift ;;
        --card) CHECK_CARD=1; shift ;;
        --skip-send) SKIP_SEND=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) printf 'smoke_http.sh: unknown argument: %s\n' "$1" >&2; exit 2 ;;
    esac
done

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

if [ "$REQUIRE_TOKEN" -eq 1 ] && [ -z "$TOKEN" ]; then
    printf 'smoke_http.sh: --require-token needs --token (or LARK_ALERT_TOKEN)\n' >&2
    exit 2
fi

TEXT=${TEXT:-"lark-alert smoke from $(hostname) at $(date -u +%FT%TZ)"}
# Escape for JSON and keep the message on one line.
escaped_text=$(printf '%s' "$TEXT" | tr '\n' ' ' | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g')

request() {
    # method path [body] [use_auth]
    method=$1
    path=$2
    body=${3:-}
    use_auth=${4:-1}
    set -- -sS -m 10 -o "$TMP/body" -w '%{http_code}' -X "$method" "$ENDPOINT$path"
    if [ -n "$body" ]; then
        set -- "$@" -H 'Content-Type: application/json' -d "$body"
    fi
    if [ "$use_auth" -eq 1 ] && [ -n "$TOKEN" ]; then
        set -- "$@" -H "Authorization: Bearer $TOKEN"
    fi
    response=$(curl "$@" 2>"$TMP/curl.err" || true)
    printf '%s' "${response:-000}"
}

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    if [ -s "$TMP/body" ]; then
        printf 'response: ' >&2
        head -c 1000 "$TMP/body" >&2
        printf '\n' >&2
    fi
    exit 1
}

expect_ok() {
    status=$1
    what=$2
    [ "$status" = 200 ] || fail "$what: HTTP $status"
}

printf 'endpoint: %s\n' "$ENDPOINT"
status=$(request GET /healthz)
expect_ok "$status" healthz
grep -Eq '"ok"[[:space:]]*:[[:space:]]*true' "$TMP/body" || fail "healthz ok=true missing"
printf 'healthz: 200 ok=true\n'

if [ -n "$TOKEN" ]; then
    if [ "$REQUIRE_TOKEN" -eq 1 ]; then
        status=$(request GET /healthz "" 0)
        [ "$status" = 401 ] || fail "healthz without token: expected 401, got $status"
        printf 'auth: no-token 401, token 200\n'
    else
        printf 'auth: token 200 (no-token 401 not asserted; use --require-token)\n'
    fi
fi

if [ "$EXPECT_RATE_LIMITED" -eq 1 ]; then
    body="{\"text\":\"$escaped_text\",\"idempotency_key\":\"smoke-limited-$(date -u +%s)-$$\"}"
    status=$(request POST /v1/text "$body")
    [ "$status" = 429 ] || fail "expected 429 rate_limited, got $status"
    grep -q '"rate_limited"' "$TMP/body" || fail "expected error.code=rate_limited"
    printf 'rate_limited: 429 rate_limited\n'
    exit 0
fi

if [ "$EXPECT_STOPPED" -eq 1 ]; then
    body="{\"text\":\"$escaped_text\",\"idempotency_key\":\"smoke-stopped-$(date -u +%s)-$$\"}"
    status=$(request POST /v1/text "$body")
    [ "$status" = 503 ] || fail "expected 503 stopped, got $status"
    grep -q '"stopped"' "$TMP/body" || fail "expected error.code=stopped"
    printf 'stopped: 503 stopped\n'
    exit 0
fi

if [ "$SKIP_SEND" -eq 1 ]; then
    printf 'skipped send (--skip-send)\n'
    exit 0
fi

key="smoke-$(hostname)-$(date -u +%s)-$$"
body="{\"text\":\"$escaped_text\",\"idempotency_key\":\"$key\"}"
status=$(request POST /v1/text "$body")
expect_ok "$status" "POST /v1/text"
grep -Eq '"deduplicated"[[:space:]]*:[[:space:]]*false' "$TMP/body" || fail "first send must not be deduplicated"
printf 'text: 200 deduplicated=false\n'

status=$(request POST /v1/text "$body")
expect_ok "$status" "replay POST /v1/text"
grep -Eq '"deduplicated"[[:space:]]*:[[:space:]]*true' "$TMP/body" || fail "replay must be deduplicated=true"
printf 'replay: 200 deduplicated=true\n'

if [ "$CHECK_CARD" -eq 1 ]; then
    body="{\"template\":\"simple\",\"fields\":{\"title\":\"lark-alert smoke\",\"markdown\":\"$escaped_text\",\"level\":\"info\"}}"
    status=$(request POST /v1/card "$body")
    expect_ok "$status" "POST /v1/card"
    printf 'card: 200\n'
fi

printf 'smoke OK\n'
