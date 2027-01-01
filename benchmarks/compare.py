#!/usr/bin/env python3
"""Linux process-tree benchmark runner with an OpenAI-compatible usage proxy."""

import argparse
import contextlib
import http.server
import json
import os
import pathlib
import re
import shutil
import signal
import statistics
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request
from typing import Any


def process_tree(root: int) -> dict[str, int | None]:
    processes = {}
    for path in pathlib.Path("/proc").glob("[0-9]*/stat"):
        try:
            raw = path.read_text()
            fields = raw[raw.rfind(")") + 2 :].split()
            processes[int(path.parent.name)] = (
                int(fields[1]),
                int(fields[11]) + int(fields[12]),
            )
        except (OSError, ValueError, IndexError):
            continue
    selected = {root}
    while True:
        children = {pid for pid, (parent, _) in processes.items() if parent in selected}
        if children <= selected:
            break
        selected |= children
    rss = pss = ticks = read = written = 0
    pss_available = True
    for pid in selected:
        if pid not in processes:
            continue
        ticks += processes[pid][1]
        base = pathlib.Path("/proc") / str(pid)
        try:
            status = (base / "status").read_text()
            match = re.search(r"^VmRSS:\s+(\d+)", status, re.MULTILINE)
            rss += int(match.group(1)) * 1024 if match else 0
            rollup = (base / "smaps_rollup").read_text()
            match = re.search(r"^Pss:\s+(\d+)", rollup, re.MULTILINE)
            pss += int(match.group(1)) * 1024 if match else 0
        except OSError:
            pss_available = False
        try:
            io = dict(
                line.split(": ", 1) for line in (base / "io").read_text().splitlines()
            )
            read += int(io.get("read_bytes", 0))
            written += int(io.get("write_bytes", 0))
        except (OSError, ValueError):
            pass
    return {
        "rss_bytes": rss,
        "pss_bytes": pss if pss_available else None,
        "cpu_ticks": ticks,
        "read_bytes": read,
        "written_bytes": written,
    }


def cgroup_memory(root: int) -> int | None:
    try:
        entry = next(
            line
            for line in pathlib.Path(f"/proc/{root}/cgroup").read_text().splitlines()
            if line.startswith("0::")
        )
        relative = pathlib.PurePosixPath(entry[3:]).relative_to("/")
        if ".." in relative.parts:
            return None
        return int(
            (pathlib.Path("/sys/fs/cgroup") / relative / "memory.current").read_text()
        )
    except (OSError, ValueError, StopIteration):
        return None


class UsageProxy(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, upstream: str, key: str, stream_usage: bool = True) -> None:
        super().__init__(("127.0.0.1", 0), ProxyHandler)
        self.upstream = upstream.rstrip("/")
        self.key = key
        self.stream_usage = stream_usage
        self.events: list[dict[str, Any]] = []
        self.lock = threading.Lock()


def prepare_proxy_request(
    path: str, body: bytes | None, stream_usage: bool = False
) -> tuple[str, bytes | None, bool]:
    """Normalize common-mode tools and request usage from compatible servers."""
    common = path.startswith("/common/")
    if common:
        path = path.removeprefix("/common")
    if body and path.split("?")[0].endswith("/chat/completions"):
        data = json.loads(body)
        if not isinstance(data, dict):
            raise ValueError("invalid completion request")
        if common:
            for field in (
                "tools",
                "tool_choice",
                "parallel_tool_calls",
                "functions",
                "function_call",
            ):
                data.pop(field, None)
        if stream_usage and data.get("stream"):
            options = data.get("stream_options") or {}
            if not isinstance(options, dict):
                raise ValueError("invalid stream options")
            data["stream_options"] = {**options, "include_usage": True}
        body = json.dumps(data).encode()
    return path, body, common


class ProxyHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_: object) -> None:
        pass

    def do_GET(self) -> None:
        self.forward()

    def do_POST(self) -> None:
        self.forward()

    def forward(self) -> None:
        started = time.monotonic()
        length = int(self.headers.get("Content-Length", "0"))
        if length > 16 * 1024 * 1024:
            self.send_error(413)
            return
        body = self.rfile.read(length) if length else None
        try:
            path, body, common = prepare_proxy_request(
                self.path, body, self.server.stream_usage
            )
        except (ValueError, UnicodeError):
            self.send_error(400)
            return
        headers = {"Content-Type": self.headers.get("Content-Type", "application/json")}
        if self.server.key:
            headers["Authorization"] = "Bearer " + self.server.key
        request = urllib.request.Request(  # noqa: S310 - upstream configurado pelo operador do benchmark
            self.server.upstream + path, data=body, headers=headers, method=self.command
        )
        event = {
            "method": self.command,
            "path": path.split("?")[0],
            "common": common,
            "usage": None,
            "first_token_seconds": None,
        }
        try:
            try:
                response = urllib.request.urlopen(request, timeout=600)  # noqa: S310 - idem, proxy local do benchmark
            except urllib.error.HTTPError as error:
                response = error
            with response:
                event["status"] = response.status
                content_type = response.headers.get("Content-Type", "")
                self.send_response(response.status)
                self.send_header("Content-Type", content_type)
                self.end_headers()
                buffer = b""
                streaming = "text/event-stream" in content_type
                while chunk := response.read1(8192):
                    self.wfile.write(chunk)
                    self.wfile.flush()
                    buffer += chunk
                    if streaming:
                        while b"\n" in buffer:
                            line, buffer = buffer.split(b"\n", 1)
                            if line.startswith(b"data:"):
                                self.inspect(line[5:].strip(), event, started)
                    elif len(buffer) > 16 * 1024 * 1024:
                        buffer = b""
                if not streaming:
                    self.inspect(buffer, event, started)
        except (OSError, ValueError, urllib.error.URLError):
            event["error"] = "transport"
            self.close_connection = True
        finally:
            event["duration_seconds"] = time.monotonic() - started
            with self.server.lock:
                self.server.events.append(event)

    @staticmethod
    def inspect(data: bytes, event: dict[str, Any], started: float) -> None:
        try:
            obj = json.loads(data)
            if obj.get("usage"):
                event["usage"] = obj["usage"]
            for choice in obj.get("choices", []):
                delta = choice.get("delta", choice.get("message", {}))
                if any(
                    delta.get(k) for k in ("content", "tool_calls", "reasoning_content")
                ):
                    if event["first_token_seconds"] is None:
                        event["first_token_seconds"] = time.monotonic() - started
        except (ValueError, AttributeError, TypeError):
            pass


def cost(usage: dict[str, Any] | None, prices: dict[str, float] | None) -> float | None:
    if not usage or not prices:
        return None
    prompt = usage.get("prompt_tokens", 0)
    output = usage.get("completion_tokens", 0)
    cached = usage.get("prompt_tokens_details", {}).get("cached_tokens", 0)
    cached = min(max(cached or 0, 0), prompt)
    return (
        (prompt - cached) * prices["input"]
        + cached * prices["cache"]
        + output * prices["output"]
    ) / 1_000_000


def run_case(
    command: list[str],
    prompt: str,
    pattern: str,
    endpoint: str,
    timeout: float,
    fixture: str | None = None,
    verify: list[str] | None = None,
) -> dict[str, Any]:
    adapter = str(pathlib.Path(__file__).resolve().with_name("adapter.py"))
    args = [
        part.replace("{prompt}", prompt)
        .replace("{endpoint}", endpoint)
        .replace("{adapter}", adapter)
        for part in command
    ]
    before = time.monotonic()
    samples = []
    with tempfile.TemporaryDirectory(prefix="engine-bench-") as directory:
        if fixture:
            shutil.copytree(fixture, directory, dirs_exist_ok=True)
        with subprocess.Popen(  # noqa: S603 - comando do agente vem da config do operador
            args,
            cwd=directory,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=True,
        ) as process:
            output = []

            def collect() -> None:
                output.append(process.communicate())

            thread = threading.Thread(target=collect, daemon=True)
            thread.start()
            while thread.is_alive():
                sample = process_tree(process.pid)
                sample["cgroup_memory_bytes"] = cgroup_memory(process.pid)
                samples.append(sample)
                if time.monotonic() - before > timeout:
                    with contextlib.suppress(ProcessLookupError):
                        os.killpg(process.pid, signal.SIGKILL)
                    break
                thread.join(0.2)
            thread.join()
            stdout, stderr = output[0]
            duration = time.monotonic() - before
            text = stdout.decode(errors="replace")
            verification = None
            if verify and process.returncode == 0:
                # Restore trusted tests after the agent exits.
                if fixture:
                    for original in pathlib.Path(fixture).glob("test_*.py"):
                        target = pathlib.Path(directory) / original.name
                        if target.is_symlink() or target.exists():
                            target.unlink()
                        shutil.copyfile(original, target)
                with subprocess.Popen(  # noqa: S603 - comando de verificação da config do operador
                    verify,
                    cwd=directory,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    start_new_session=True,
                ) as check:
                    try:
                        out, err = check.communicate(timeout=min(timeout, 60))
                        verification = {
                            "exit_code": check.returncode,
                            "stdout": out.decode(errors="replace"),
                            "stderr": err.decode(errors="replace"),
                        }
                    except subprocess.TimeoutExpired:
                        with contextlib.suppress(ProcessLookupError):
                            os.killpg(check.pid, signal.SIGKILL)
                        check.communicate()
                        verification = {"exit_code": None, "error": "timeout"}
            workspace_bytes = 0
            for root, directories, files in os.walk(directory, followlinks=False):
                directories[:] = [
                    name for name in directories if name != ".benchmark-home"
                ]
                for name in files:
                    if name == ".engine-benchmark.json":
                        continue
                    try:
                        path = pathlib.Path(root) / name
                        if not path.is_symlink():
                            workspace_bytes += path.stat().st_size
                    except OSError:
                        pass
            approved = process.returncode == 0 and bool(
                re.search(pattern, text, re.DOTALL)
            )
            if verify:
                approved = (
                    approved
                    and verification is not None
                    and verification["exit_code"] == 0
                )
            return {
                "exit_code": process.returncode,
                "duration_seconds": duration,
                "approved": approved,
                "verification": verification,
                "stdout": text,
                "stderr": stderr.decode(errors="replace"),
                "samples": samples,
                "workspace_bytes": workspace_bytes,
            }


def binary_version(name: str) -> str | None:
    executable = shutil.which(name)
    if not executable:
        return None
    try:
        result = subprocess.run(  # noqa: S603 - executável resolvido via shutil.which
            [executable, "--version"], capture_output=True, timeout=10, check=False
        )
        if result.returncode != 0:
            return None
        return (result.stdout + result.stderr).decode(errors="replace").strip()[:1024]
    except (OSError, subprocess.TimeoutExpired):
        return None


def distribution(values: list[float]) -> dict[str, float] | None:
    """Nearest-rank percentiles of observed samples, without interpolation."""
    if not values:
        return None
    import math

    ordered = sorted(values)
    return {
        "min": ordered[0],
        "p50": statistics.median(ordered),
        "p95": ordered[math.ceil(0.95 * len(ordered)) - 1],
        "max": ordered[-1],
    }


def summarize(results: list[dict[str, Any]]) -> dict[str, dict[str, Any]]:
    summary = {}
    for result in results:
        key = "/".join(str(result[k]) for k in ("mode", "agent", "task"))
        summary.setdefault(key, []).append(result)
    report = {}
    for key, rows in summary.items():
        approved = sum(r["approved"] for r in rows)
        durations = [r["duration_seconds"] for r in rows if "duration_seconds" in r]
        costs = [r["cost"] for r in rows if r.get("cost") is not None]
        peaks = [
            max((s["rss_bytes"] for s in r.get("samples", [])), default=0) for r in rows
        ]
        first = [
            e["first_token_seconds"]
            for r in rows
            for e in r.get("requests", [])
            if e.get("first_token_seconds") is not None
        ]
        metrics = {}
        for field in (
            "pss_bytes",
            "cgroup_memory_bytes",
            "cpu_ticks",
            "read_bytes",
            "written_bytes",
        ):
            observed = []
            for row in rows:
                samples = [
                    s[field] for s in row.get("samples", []) if s.get(field) is not None
                ]
                if samples:
                    observed.append(max(samples))
            metrics[field] = distribution(observed)
        usage = [
            e["usage"] for r in rows for e in r.get("requests", []) if e.get("usage")
        ]
        report[key] = {
            "attempts": len(rows),
            "approved": approved,
            "failed_processes": sum(r.get("exit_code", 1) != 0 for r in rows),
            "median_seconds": statistics.median(durations) if durations else None,
            "median_peak_rss_bytes": statistics.median(peaks),
            "median_first_token_seconds": statistics.median(first) if first else None,
            "distributions": {
                "seconds": distribution(durations),
                "peak_rss_bytes": distribution(peaks),
                "workspace_bytes": distribution(
                    [r["workspace_bytes"] for r in rows if "workspace_bytes" in r]
                ),
                "first_token_seconds": distribution(first),
                **metrics,
            },
            "reported_usage": {
                "requests": len(usage),
                "input_tokens": sum(u.get("prompt_tokens", 0) for u in usage),
                "output_tokens": sum(u.get("completion_tokens", 0) for u in usage),
                "cached_input_tokens": sum(
                    (u.get("prompt_tokens_details") or {}).get("cached_tokens", 0) or 0
                    for u in usage
                ),
            },
            "cost_per_attempt": sum(costs) / len(rows)
            if len(costs) == len(rows)
            else None,
            "cost_per_approved": sum(costs) / approved
            if approved and len(costs) == len(rows)
            else None,
        }
    return report


def run_attempt(
    upstream: str,
    key: str,
    config: dict[str, Any],
    config_dir: pathlib.Path,
    mode: str,
    name: str,
    command: list[str],
    task: dict[str, Any],
    iteration: int,
) -> dict[str, Any]:
    # Each attempt owns a proxy so concurrent requests cannot mix usage or costs.
    proxy = UsageProxy(upstream, key, config.get("stream_usage", True))
    thread = threading.Thread(
        target=proxy.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True
    )
    thread.start()
    endpoint = f"http://127.0.0.1:{proxy.server_port}/v1"
    try:
        try:
            result = run_case(
                command,
                task["prompt"],
                task["pattern"],
                endpoint,
                config.get("timeout_seconds", 600),
                str(config_dir / task["fixture"]) if task.get("fixture") else None,
                task.get("verify"),
            )
        except OSError as error:
            result = {"approved": False, "error": type(error).__name__}
        with proxy.lock:
            events = list(proxy.events)
    finally:
        proxy.shutdown()
        proxy.server_close()
        thread.join()
    costs = [
        cost(e.get("usage"), config.get("prices"))
        for e in events
        if e["method"] == "POST" and "completion" in e["path"]
    ]
    result.update(
        agent=name,
        mode=mode,
        task=task["id"],
        repetition=iteration,
        requests=events,
        cost=sum(c for c in costs if c is not None)
        if costs and all(c is not None for c in costs)
        else None,
    )
    return result


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("config", type=pathlib.Path)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    args = parser.parse_args()
    config = json.loads(args.config.read_text())
    repetitions = config.get("repetitions", 5)
    if repetitions < 5:
        parser.error("at least five repetitions are required")
    upstream = os.environ[config["endpoint_env"]]
    key = os.environ.get(config.get("key_env", ""), "")
    concurrency = config.get("concurrency", 1)
    if type(concurrency) is not int or not 1 <= concurrency <= 32:
        parser.error("concurrency must be an integer between 1 and 32")
    args.output.mkdir(parents=True, exist_ok=False)

    def attempt(
        job: tuple[str, str, list[str], dict[str, Any], int],
    ) -> dict[str, Any]:
        mode, name, command, task, iteration = job
        return run_attempt(
            upstream,
            key,
            config,
            args.config.parent,
            mode,
            name,
            command,
            task,
            iteration,
        )

    jobs = [
        (mode, name, commands[mode], task, iteration)
        for mode in ("common", "default")
        for name, commands in config["agents"].items()
        for task in config["tasks"]
        if mode in task.get("modes", ["common", "default"])
        for iteration in range(repetitions)
    ]
    from concurrent.futures import ThreadPoolExecutor, as_completed

    results = []
    with ThreadPoolExecutor(max_workers=concurrency) as pool:
        futures = {pool.submit(attempt, job): job for job in jobs}
        for future in as_completed(futures):
            mode, name, _, task, iteration = futures[future]
            try:
                result = future.result()
            except Exception as error:
                result = {
                    "agent": name,
                    "mode": mode,
                    "task": task["id"],
                    "repetition": iteration,
                    "approved": False,
                    "error": type(error).__name__,
                }
            results.append(result)
            with (args.output / "results.jsonl").open("a") as file:
                file.write(json.dumps(result, ensure_ascii=False) + "\n")
    results.sort(key=lambda r: (r["mode"], r["agent"], r["task"], r["repetition"]))
    report = summarize(results)
    (args.output / "summary.json").write_text(json.dumps(report, indent=2))
    (args.output / "environment.json").write_text(
        json.dumps(
            {
                "platform": os.uname().sysname,
                "kernel": os.uname().release,
                "clock_ticks": os.sysconf("SC_CLK_TCK"),
                "repetitions": repetitions,
                "concurrency": concurrency,
                "agents": list(config["agents"]),
                "tasks": [t["id"] for t in config["tasks"]],
                "versions": {
                    name: binary_version(binary)
                    for name, binary in {
                        "engine": "engine-cli",
                        "goose": "goose",
                        "opencode": "opencode",
                    }.items()
                },
                "engine_revision": subprocess.run(  # noqa: S603 - git resolvido via shutil.which
                    [shutil.which("git") or "git", "rev-parse", "HEAD"],
                    cwd=pathlib.Path(__file__).resolve().parents[1],
                    capture_output=True,
                    text=True,
                    timeout=10,
                    check=False,
                ).stdout.strip()
                or None,
                "model": os.environ.get("BENCH_MODEL"),
            },
            indent=2,
        )
        + "\n"
    )


if __name__ == "__main__":
    main()
