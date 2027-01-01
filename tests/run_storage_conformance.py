"""Run storage integration tests with disposable local services."""

# This runner invokes explicitly selected local service binaries and Cargo.
# ruff: noqa: S603

import argparse
import os
import re
import secrets
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Lock, Thread

ROOT = Path(__file__).resolve().parents[1]


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def ready(port: int, process: subprocess.Popen[bytes], postgres: bool = False) -> None:
    for _ in range(300):
        if process.poll() is not None:
            raise RuntimeError(f"Serviço terminou com código {process.returncode}")
        try:
            with socket.create_connection(
                ("127.0.0.1", port), timeout=0.2
            ) as connection:
                if postgres:
                    payload = (
                        struct.pack("!I", 196608)
                        + b"user\0engine_test\0database\0postgres\0\0"
                    )
                    connection.sendall(struct.pack("!I", len(payload) + 4) + payload)
                    if connection.recv(1) != b"R":
                        time.sleep(0.1)
                        continue
                return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError("Serviço não iniciou no prazo")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--test-binary",
        type=Path,
        help="Executável de testes Rust já compilado para esta revisão",
    )
    args = parser.parse_args()
    names = ("initdb", "postgres", "redis-server", "nats-server", "qdrant")
    binaries = {name: shutil.which(name) for name in names}
    missing = [name for name, path in binaries.items() if not path]
    if missing:
        raise SystemExit("Executáveis ausentes: " + ", ".join(missing))
    processes, logs, services = [], [], {}
    control = None
    with tempfile.TemporaryDirectory(prefix="engine-storage-") as directory:
        root = Path(directory)
        ports = {name: free_port() for name in ("postgres", "redis", "nats", "qdrant")}
        base_env = {
            key: value
            for key, value in os.environ.items()
            if key
            in {
                "PATH",
                "HOME",
                "TMPDIR",
                "LANG",
                "RUSTUP_HOME",
                "CARGO_HOME",
                "LD_LIBRARY_PATH",
            }
            or key.startswith("LC_")
        }
        for name in ("postgres", "redis-server", "nats-server", "qdrant"):
            result = subprocess.run(
                [binaries[name], "--version"],
                capture_output=True,
                text=True,
                timeout=15,
                check=True,
            )
            print(
                f"{name}: {(result.stdout or result.stderr).strip()[:512]}", flush=True
            )
        pg_env = base_env.copy()
        # Some portable PostgreSQL distributions ship libraries beside bin/.
        lib = Path(binaries["postgres"]).resolve().parent.parent / "lib"
        if lib.is_dir():
            pg_env["LD_LIBRARY_PATH"] = str(lib) + (
                ":" + pg_env["LD_LIBRARY_PATH"] if pg_env.get("LD_LIBRARY_PATH") else ""
            )
        env = base_env.copy()
        for key in tuple(env):
            if key.startswith("VECTORA_TEST_"):
                del env[key]
        env.update(
            VECTORA_TEST_POSTGRES_URL=f"postgresql://engine_test@127.0.0.1:{ports['postgres']}/postgres",
            VECTORA_TEST_REDIS_URL=f"redis://127.0.0.1:{ports['redis']}",
            VECTORA_TEST_NATS_URL=f"nats://127.0.0.1:{ports['nats']}",
            VECTORA_TEST_QDRANT_URL=f"http://127.0.0.1:{ports['qdrant']}",
            QDRANT__STORAGE__STORAGE_PATH=str(root / "qdrant"),
            QDRANT__SERVICE__HOST="127.0.0.1",
            QDRANT__SERVICE__HTTP_PORT=str(ports["qdrant"]),
            CARGO_PROFILE_DEV_DEBUG="0",
            CARGO_INCREMENTAL="0",
            CARGO_BUILD_JOBS="2",
        )

        def launch(
            name: str, command: list[str], port: int, environment: dict[str, str] = env
        ) -> None:
            log = (root / (name + ".log")).open("a")
            logs.append(log)
            process = subprocess.Popen(
                command, cwd=root, env=environment, stdout=log, stderr=log
            )
            processes.append(process)
            services[name] = (process, command, port, environment)
            ready(port, process, postgres=name == "postgres")

        try:
            subprocess.run(
                [
                    binaries["initdb"],
                    "-D",
                    str(root / "pg"),
                    "-A",
                    "trust",
                    "-U",
                    "engine_test",
                    "--no-locale",
                ],
                cwd=root,
                env=pg_env,
                check=True,
                stdout=subprocess.DEVNULL,
                timeout=120,
            )
            launch(
                "postgres",
                [
                    binaries["postgres"],
                    "-D",
                    str(root / "pg"),
                    "-h",
                    "127.0.0.1",
                    "-p",
                    str(ports["postgres"]),
                    "-k",
                    str(root),
                ],
                ports["postgres"],
                pg_env,
            )
            launch(
                "redis",
                [
                    binaries["redis-server"],
                    "--bind",
                    "127.0.0.1",
                    "--port",
                    str(ports["redis"]),
                    "--save",
                    "",
                    "--appendonly",
                    "yes",
                    "--appendfsync",
                    "always",
                    "--notify-keyspace-events",
                    "KA",
                ],
                ports["redis"],
            )
            launch(
                "nats",
                [
                    binaries["nats-server"],
                    "-a",
                    "127.0.0.1",
                    "-p",
                    str(ports["nats"]),
                    "-js",
                    "-sd",
                    str(root / "nats"),
                ],
                ports["nats"],
            )
            launch("qdrant", [binaries["qdrant"]], ports["qdrant"])
            token = secrets.token_hex(32)
            lock = Lock()

            class RestartHandler(BaseHTTPRequestHandler):
                def log_message(self, fmt: str, *args: object) -> None:
                    pass

                def do_POST(self) -> None:
                    supplied = self.headers.get("x-test-control-token", "")
                    parts = self.path.split("/")
                    allowed = {
                        ("restart", "redis"),
                        ("restart", "nats"),
                        ("restart", "qdrant"),
                        ("stop", "postgres"),
                        ("start", "postgres"),
                    }
                    if (
                        len(parts) != 3
                        or parts[0]
                        or (parts[1], parts[2]) not in allowed
                        or not secrets.compare_digest(supplied, token)
                    ):
                        self.send_error(403)
                        return
                    action, name = parts[1:]
                    try:
                        with lock:
                            process, command, port, environment = services[name]
                            if action in ("stop", "restart"):
                                if name == "postgres":
                                    process.send_signal(signal.SIGINT)
                                else:
                                    process.terminate()
                                try:
                                    process.wait(timeout=10)
                                except subprocess.TimeoutExpired:
                                    process.kill()
                                    process.wait()
                            if action in ("start", "restart"):
                                if process.poll() is None:
                                    raise RuntimeError("Serviço já está ativo")
                                launch(name, command, port, environment)
                        self.send_response(204)
                        self.end_headers()
                    except (
                        OSError,
                        RuntimeError,
                        subprocess.SubprocessError,
                        KeyError,
                    ):
                        self.send_error(500)

            control = ThreadingHTTPServer(("127.0.0.1", 0), RestartHandler)
            Thread(target=control.serve_forever, daemon=True).start()
            env["VECTORA_TEST_RESTART_CONTROL"] = (
                f"http://127.0.0.1:{control.server_port}"
            )
            env["VECTORA_TEST_RESTART_TOKEN"] = token
            for module in ("messaging", "resilient_ledger", "vector"):
                test_filter = f"storage::{module}::tests"
                command = (
                    [str(args.test_binary.resolve()), test_filter, "--test-threads=1"]
                    if args.test_binary
                    else [
                        "cargo",
                        "test",
                        "-p",
                        "vectora-engine",
                        "--lib",
                        "--locked",
                        test_filter,
                        "--",
                        "--test-threads=1",
                    ]
                )
                result = subprocess.run(
                    command,
                    cwd=ROOT,
                    env=env,
                    check=True,
                    capture_output=True,
                    text=True,
                    timeout=1800,
                )
                print(result.stdout, end="", flush=True)
                if not re.search(r"test result: ok\. [1-9]\d* passed", result.stdout):
                    raise RuntimeError(f"Nenhum teste executado para {module}")
        except Exception:
            for name in services:
                log_path = root / (name + ".log")
                if log_path.exists():
                    print(f"--- {name} ---", flush=True)
                    print(log_path.read_text(errors="replace")[-4096:], flush=True)
            raise
        finally:
            if control is not None:
                control.shutdown()
                control.server_close()
            for process in reversed(processes):
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            for log in logs:
                log.close()


if __name__ == "__main__":
    main()
