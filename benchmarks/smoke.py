"""Exercise agent adapters against a deterministic loopback model. No inference benchmark."""

import argparse
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
from pathlib import Path


class MockModel(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_: object) -> None:
        pass

    def do_GET(self) -> None:
        self.respond({"data": [{"id": "mock", "object": "model"}]})

    def respond(self, data: object) -> None:
        body = json.dumps(data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self) -> None:
        size = int(self.headers.get("Content-Length", 0))
        if size > 16 * 1024 * 1024:
            self.send_error(413)
            return
        body = json.loads(self.rfile.read(size))
        answer = "391" if "17 times 23" in json.dumps(body) else "32"
        usage = {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11}
        if not body.get("stream"):
            self.respond(
                {
                    "id": "mock",
                    "object": "chat.completion",
                    "created": 1,
                    "model": "mock",
                    "choices": [
                        {
                            "index": 0,
                            "message": {"role": "assistant", "content": answer},
                            "finish_reason": "stop",
                        }
                    ],
                    "usage": usage,
                }
            )
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        chunks = [
            {
                "choices": [
                    {
                        "index": 0,
                        "delta": {"role": "assistant", "content": answer},
                        "finish_reason": None,
                    }
                ]
            },
            {
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                "usage": usage,
            },
        ]
        try:
            for chunk in chunks:
                chunk.update(
                    id="mock", object="chat.completion.chunk", created=1, model="mock"
                )
                self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
                self.wfile.flush()
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    directory = Path(__file__).resolve().parent
    config = json.loads((directory / "example.json").read_text())
    config["tasks"] = config["tasks"][:2]
    config["timeout_seconds"] = 60
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), MockModel)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        with tempfile.TemporaryDirectory(prefix="engine-smoke-") as home:
            path = Path(home) / "config.json"
            path.write_text(json.dumps(config))
            env = os.environ.copy()
            env.update(
                HOME=home,
                XDG_CONFIG_HOME=home + "/config",
                XDG_DATA_HOME=home + "/data",
                XDG_CACHE_HOME=home + "/cache",
                BENCH_MODEL="mock",
                BENCH_UPSTREAM=f"http://127.0.0.1:{server.server_port}",
                BENCH_API_KEY="mock",
                GOOSE_DISABLE_KEYRING="1",
                GOOSE_TELEMETRY_ENABLED="false",
                OPENCODE_DISABLE_AUTOUPDATE="1",
            )
            subprocess.run(  # noqa: S603
                [
                    sys.executable,
                    directory / "compare.py",
                    path,
                    "--output",
                    args.output.resolve(),
                ],
                env=env,
                check=True,
            )
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


if __name__ == "__main__":
    main()
