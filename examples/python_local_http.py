#!/usr/bin/env python3
"""lark_alert「本地优先」Python 调用示例（只用标准库）。

通过本机常驻服务 `lark-alertd` 发送文本，而不是直接调用飞书 webhook：

    POST http://127.0.0.1:18888/v1/text

这是新调用方推荐的 Python 方式；直发库（`LarkAlert` + webhook）见
`examples/python_basic.py`，属于兼容/兜底路径。

可选环境变量：

- `LARK_ALERT_ENDPOINT`：daemon 地址，默认 `http://127.0.0.1:18888`。
- `LARK_ALERT_TOKEN`：daemon 要求 Bearer token 时填写；回环且
  `require_token = false` 时可省略。

本脚本不包含、也不接收任何 webhook URL / secret。
"""

from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.request


def main() -> int:
    endpoint = os.getenv("LARK_ALERT_ENDPOINT", "http://127.0.0.1:18888").rstrip("/")
    url = f"{endpoint}/v1/text"

    payload = {
        "text": "hello from examples/python_local_http.py",
        "service": "lark_alert",
        "node": "dev",
        "level": "info",
    }
    headers = {"content-type": "application/json"}
    token = os.getenv("LARK_ALERT_TOKEN")
    if token:
        headers["authorization"] = f"Bearer {token}"

    request = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers=headers,
        method="POST",
    )

    try:
        with urllib.request.urlopen(request, timeout=10) as response:
            data = json.loads(response.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", "replace")
        print(f"lark-alertd 返回 HTTP {exc.code}: {detail}", file=sys.stderr)
        return 1
    except OSError as exc:
        print(
            f"无法连接本地 lark-alertd ({url})：{exc}\n"
            "请先启动服务：\n"
            "  cargo build --locked --features service --bin lark-alertd\n"
            "  ./target/debug/lark-alertd --config ~/.config/lark-alert/config.toml",
            file=sys.stderr,
        )
        return 1

    print(json.dumps(data, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
