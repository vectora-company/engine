"""Run storage integration tests with disposable local services."""
import argparse
import os
import re
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def ready(port, process):
    for _ in range(300):
        if process.poll() is not None:
            raise RuntimeError(f"Serviço terminou com código {process.returncode}")
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError("Serviço não iniciou no prazo")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--test-binary", type=Path)
    args = parser.parse_args()
    names = ("initdb", "postgres", "redis-server", "nats-server", "qdrant")
    binaries = {name: shutil.which(name) for name in names}
    missing = [name for name, path in binaries.items() if not path]
    if missing:
        raise SystemExit("Executáveis ausentes: " + ", ".join(missing))
    processes, logs = [], []
    with tempfile.TemporaryDirectory(prefix="engine-storage-") as directory:
        root = Path(directory)
        ports = {name: free_port() for name in ("postgres", "redis", "nats", "qdrant")}
        base_env = {key: value for key, value in os.environ.items()
                    if key in {"PATH", "HOME", "TMPDIR", "LANG", "RUSTUP_HOME", "CARGO_HOME", "LD_LIBRARY_PATH"}
                    or key.startswith("LC_")}
        for name in ("postgres", "redis-server", "nats-server", "qdrant"):
            result = subprocess.run([binaries[name], "--version"], capture_output=True, text=True,
                                    timeout=15, check=True)
            print(f"{name}: {(result.stdout or result.stderr).strip()[:512]}", flush=True)
        pg_env = base_env.copy()
        # Some portable PostgreSQL distributions ship libraries beside bin/.
        lib = Path(binaries["postgres"]).resolve().parent.parent / "lib"
        if lib.is_dir():
            pg_env["LD_LIBRARY_PATH"] = str(lib) + (":" + pg_env["LD_LIBRARY_PATH"] if pg_env.get("LD_LIBRARY_PATH") else "")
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
            CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0", CARGO_BUILD_JOBS="2",
        )
        def launch(name, command, port, environment=env):
            log = (root / (name + ".log")).open("w")
            logs.append(log)
            process = subprocess.Popen(command, cwd=root, env=environment, stdout=log, stderr=log)
            processes.append(process)
            ready(port, process)

        try:
            subprocess.run([binaries["initdb"], "-D", str(root / "pg"), "-A", "trust",
                            "-U", "engine_test", "--no-locale"], cwd=root, env=pg_env,
                           check=True, stdout=subprocess.DEVNULL)
            launch("postgres", [binaries["postgres"], "-D", str(root / "pg"), "-h", "127.0.0.1",
                                "-p", str(ports["postgres"]), "-k", str(root)], ports["postgres"], pg_env)
            launch("redis", [binaries["redis-server"], "--bind", "127.0.0.1", "--port",
                             str(ports["redis"]), "--save", "", "--appendonly", "no",
                             "--notify-keyspace-events", "KA"], ports["redis"])
            launch("nats", [binaries["nats-server"], "-a", "127.0.0.1", "-p", str(ports["nats"]),
                            "-js", "-sd", str(root / "nats")], ports["nats"])
            launch("qdrant", [binaries["qdrant"]], ports["qdrant"])
            for module in ("messaging", "resilient_ledger", "vector"):
                test_filter = f"storage::{module}::tests"
                command = ([str(args.test_binary.resolve()), test_filter, "--test-threads=1"]
                           if args.test_binary else
                           ["cargo", "test", "-p", "vectora-engine", "--lib", "--locked",
                            test_filter, "--", "--test-threads=1"])
                result = subprocess.run(command, cwd=ROOT, env=env, check=True,
                                        capture_output=True, text=True, timeout=1800)
                print(result.stdout, end="", flush=True)
                if not re.search(r"test result: ok\. [1-9]\d* passed", result.stdout):
                    raise RuntimeError(f"Nenhum teste executado para {module}")
        finally:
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
