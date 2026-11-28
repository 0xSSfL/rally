"""A mock provider that records the model id and Authorization header of every request.

Used by `plan/control-plane/live-test-phase-67.md`: the test reads this log to prove *which* model and
*whose* key actually reached the turn, rather than trusting what the driver intended to send.

usage: mock_recorder.py <script.json> <log.jsonl> [port]
Prints `PORT <n>` on stdout once listening.
"""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from mock import Mock  # noqa: E402


def main() -> int:
    script_path, log_path = sys.argv[1], sys.argv[2]
    port = int(sys.argv[3]) if len(sys.argv) > 3 else 0
    with open(script_path) as f:
        script = json.load(f)

    mock = Mock(port, script)
    original = mock._record

    def record(kind, path, body, headers):
        model = body.get("model") if isinstance(body, dict) else None
        auth = None
        if headers:
            for k, v in headers.items():
                if k.lower() == "authorization":
                    auth = v
                    break
        with open(log_path, "a") as f:
            f.write(json.dumps({"at": time.time(), "kind": kind, "path": path, "model": model, "auth": auth}) + "\n")
        return original(kind, path, body, headers)

    mock._record = record
    print(f"PORT {mock.port}", flush=True)
    try:
        while True:
            time.sleep(3600)
    except KeyboardInterrupt:
        mock.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
