import importlib.util
import json
import pathlib
import unittest

spec = importlib.util.spec_from_file_location(
    "compare", pathlib.Path(__file__).with_name("compare.py")
)
compare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compare)


class BenchmarkTests(unittest.TestCase):
    def test_common_mode_removes_tool_definitions(self):
        body = json.dumps(
            {
                "model": "test",
                "tools": [{"type": "function"}],
                "tool_choice": "auto",
                "parallel_tool_calls": True,
            }
        ).encode()
        path, cleaned, common = compare.prepare_proxy_request(
            "/common/v1/chat/completions", body
        )
        self.assertTrue(common)
        self.assertEqual(path, "/v1/chat/completions")
        self.assertEqual(json.loads(cleaned), {"model": "test"})
        path, unchanged, common = compare.prepare_proxy_request(
            "/v1/chat/completions", body
        )
        self.assertFalse(common)
        self.assertEqual(unchanged, body)

    def test_stream_usage_is_requested_only_when_enabled(self):
        body = json.dumps({"stream": True, "stream_options": {"other": 1}}).encode()
        _, updated, _ = compare.prepare_proxy_request(
            "/v1/chat/completions", body, True
        )
        self.assertEqual(
            json.loads(updated)["stream_options"], {"other": 1, "include_usage": True}
        )
        _, unchanged, _ = compare.prepare_proxy_request(
            "/v1/chat/completions", body, False
        )
        self.assertNotIn("include_usage", json.loads(unchanged)["stream_options"])

    def test_cache_is_not_billed_twice(self):
        usage = {
            "prompt_tokens": 100,
            "completion_tokens": 10,
            "prompt_tokens_details": {"cached_tokens": 40},
        }
        self.assertAlmostEqual(
            compare.cost(usage, {"input": 2, "cache": 1, "output": 3}),
            (60 * 2 + 40 + 10 * 3) / 1_000_000,
        )
        self.assertIsNone(compare.cost(None, None))

    def test_stream_usage_and_first_token(self):
        import time

        event = {"first_token_seconds": None, "usage": None}
        start = time.monotonic()
        compare.ProxyHandler.inspect(
            b'{"choices":[{"delta":{"content":"a"}}]}', event, start
        )
        first = event["first_token_seconds"]
        compare.ProxyHandler.inspect(
            b'{"usage":{"prompt_tokens":5},"choices":[]}', event, start
        )
        self.assertIsNotNone(first)
        self.assertEqual(event["first_token_seconds"], first)
        self.assertEqual(event["usage"]["prompt_tokens"], 5)

    def test_command_runs_in_fresh_workspace(self):
        result = compare.run_case(
            ["python3", "-c", "print(391)"], "", r"^391", "unused", 5
        )
        self.assertTrue(result["approved"])
        self.assertEqual(result["exit_code"], 0)

    def test_verification_runs_before_workspace_is_removed(self):
        import tempfile

        with tempfile.TemporaryDirectory() as fixture:
            pathlib.Path(fixture, "test_result.py").write_text(
                "import unittest\nclass Test(unittest.TestCase):\n def test_it(self): self.assertTrue(False)\n"
            )
            result = compare.run_case(
                [
                    "python3",
                    "-c",
                    "open('test_result.py','w').write(''); print('DONE')",
                ],
                "",
                "DONE",
                "unused",
                5,
                fixture,
                ["python3", "-m", "unittest", "discover"],
            )
            self.assertFalse(result["approved"])
            self.assertNotEqual(result["verification"]["exit_code"], 0)

    def test_summary_preserves_missing_metrics_and_distributions(self):
        self.assertIsNone(compare.distribution([]))
        self.assertEqual(compare.distribution(list(range(1, 21)))["p95"], 19)
        report = compare.summarize(
            [
                {
                    "mode": "common",
                    "agent": "engine",
                    "task": "test",
                    "approved": False,
                    "exit_code": 1,
                    "duration_seconds": 2,
                    "cost": None,
                    "samples": [{"rss_bytes": 10, "pss_bytes": None}],
                    "requests": [
                        {
                            "usage": {
                                "prompt_tokens": 10,
                                "completion_tokens": 2,
                                "prompt_tokens_details": {"cached_tokens": 4},
                            }
                        }
                    ],
                }
            ]
        )["common/engine/test"]
        self.assertEqual(report["failed_processes"], 1)
        self.assertIsNone(report["distributions"]["pss_bytes"])
        self.assertEqual(report["reported_usage"]["cached_input_tokens"], 4)
        self.assertIsNone(report["cost_per_approved"])

    def test_concurrent_attempts_have_independent_proxies(self):
        import http.server
        import threading
        from concurrent.futures import ThreadPoolExecutor

        class Upstream(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_POST(self):
                self.rfile.read(int(self.headers["Content-Length"]))
                body = (
                    b'{"usage":{"prompt_tokens":3,"completion_tokens":2},"choices":[]}'
                )
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            task = {"id": "test", "prompt": "", "pattern": "391"}
            command = [
                "python3",
                "-c",
                "import urllib.request; urllib.request.urlopen(urllib.request.Request('{endpoint}/chat/completions', data=b\"{}\")).read(); print(391)",
            ]

            def attempt(index):
                return compare.run_attempt(
                    f"http://127.0.0.1:{server.server_port}",
                    "",
                    {},
                    pathlib.Path(),
                    "default",
                    "engine",
                    command,
                    task,
                    index,
                )

            with ThreadPoolExecutor(max_workers=2) as pool:
                rows = list(pool.map(attempt, range(5)))
            self.assertTrue(
                all(row["approved"] and len(row["requests"]) == 1 for row in rows)
            )
            self.assertTrue(
                all(row["requests"][0]["usage"]["prompt_tokens"] == 3 for row in rows)
            )
        finally:
            server.shutdown()
            server.server_close()
            thread.join()

    def test_agent_environment_excludes_operator_secrets(self):
        import os
        import subprocess
        import sys
        import tempfile

        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            executable = root / "engine-cli"
            executable.write_text(
                "#!/usr/bin/env python3\nimport os, json\nprint(json.dumps(dict(os.environ)))\n"
            )
            executable.chmod(0o700)
            env = dict(
                os.environ,
                PATH=str(root) + os.pathsep + os.environ["PATH"],
                BENCH_MODEL="test",
                BENCH_API_KEY="operator-secret",
                OTHER_SECRET="hidden",
            )
            result = subprocess.run(
                [
                    sys.executable,
                    str(pathlib.Path(compare.__file__).with_name("adapter.py")),
                    "engine",
                    "common",
                    "http://127.0.0.1:1234/v1",
                    "test",
                ],
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                check=True,
                timeout=10,
            )
            actual = json.loads(result.stdout)
            self.assertNotIn("BENCH_API_KEY", actual)
            self.assertNotIn("OTHER_SECRET", actual)
            self.assertEqual(actual["ENGINE_API_KEY"], "benchmark-proxy")

    def test_example_configuration(self):
        config = json.loads(
            pathlib.Path(__file__).with_name("example.json").read_text()
        )
        self.assertEqual(set(config["agents"]), {"engine", "goose", "opencode"})
        self.assertGreaterEqual(config["repetitions"], 5)


if __name__ == "__main__":
    unittest.main()
