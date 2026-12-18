"""Run the opt-in Engine/Services contract tests with an isolated local Worker."""

import argparse
import base64
import hashlib
import os
import secrets
import shutil
import signal
import socket
import sqlite3
import subprocess  # nosec B404 - fixed local test commands
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path


def seed_account(directory: Path) -> tuple[str, str, str, str]:
    account, device, token = str(uuid.uuid4()), str(uuid.uuid4()), secrets.token_hex(32)
    password = secrets.token_urlsafe(32)
    salt = secrets.token_bytes(16)
    digest = hashlib.pbkdf2_hmac("sha256", password.encode(), salt, 100_000)
    password_hash = (
        "pbkdf2$100000$"
        + base64.b64encode(salt).decode()
        + "$"
        + base64.b64encode(digest).decode()
    )
    for path in (directory / "v3/d1").glob("*/*.sqlite"):
        connection = sqlite3.connect(path)
        try:
            if not connection.execute(
                "SELECT 1 FROM sqlite_master WHERE name='sessions'"
            ).fetchone():
                continue
            with connection:
                connection.execute(
                    "INSERT INTO users(id,email,password_hash,email_verified) VALUES(?,?,?,1)",
                    (account, "test@example.test", password_hash),
                )
                connection.execute(
                    "INSERT INTO sessions(id,user_id,token_hash,expires_at) "
                    "VALUES(?,?,?,datetime('now','+1 day'))",
                    (
                        str(uuid.uuid4()),
                        account,
                        hashlib.sha256(token.encode()).hexdigest(),
                    ),
                )
                connection.execute(
                    "INSERT INTO subscriptions(id,user_id,tier,status) VALUES(?,?,'pro','active')",
                    (str(uuid.uuid4()), account),
                )
                connection.execute(
                    "INSERT INTO engine_devices(account_id,device_id,name,public_key,created_ms) "
                    "VALUES(?,?,?,?,?)",
                    (account, device, "test", "{}", int(time.time() * 1000)),
                )
            return account, device, token, password
        finally:
            connection.close()
    raise RuntimeError("Local D1 database not found")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--services-path", required=True, type=Path)
    args = parser.parse_args()
    services = args.services_path.resolve()
    engine = Path(__file__).resolve().parents[1]
    wrangler = services / "node_modules/.bin/wrangler"
    if not wrangler.exists():
        parser.error("Install the Services checkout dependencies first")
    cargo = shutil.which("cargo")
    if not cargo:
        parser.error("Cargo is required")
    with tempfile.TemporaryDirectory(prefix="engine-services-") as temporary:
        directory = Path(temporary)
        envfile = directory / "worker.env"
        envfile.write_text(
            "VECTORA_OAUTH_SECRET=" + secrets.token_hex(32) + "\n"
            "GITHUB_OAUTH_CLIENT_ID=local-test-client\n"
            "GITHUB_OAUTH_CLIENT_SECRET=local-test-secret\n"
            "OAUTH_PUBLIC_URL=https://services.example.test\n"
        )
        envfile.chmod(0o600)
        with (directory / "migration.log").open("w") as log:
            subprocess.run(  # noqa: S603  # nosec B603 - fixed local test commands
                [
                    wrangler,
                    "d1",
                    "migrations",
                    "apply",
                    "DB",
                    "--local",
                    "--persist-to",
                    directory,
                    "--config",
                    "wrangler.test.toml",
                ],
                cwd=services,
                stdout=log,
                stderr=subprocess.STDOUT,
                check=True,
            )
        account, device, token, password = seed_account(directory)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        url = f"http://127.0.0.1:{port}"
        with (directory / "worker.log").open("w") as log:
            worker = subprocess.Popen(  # noqa: S603  # nosec B603 - fixed local test commands
                [
                    wrangler,
                    "dev",
                    "--config",
                    "wrangler.test.toml",
                    "--local",
                    "--persist-to",
                    directory,
                    "--env-file",
                    envfile,
                    "--ip",
                    "127.0.0.1",
                    "--port",
                    str(port),
                ],
                cwd=services,
                stdout=log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
            try:
                for _ in range(90):
                    if worker.poll() is not None:
                        raise RuntimeError("Worker exited before becoming ready")
                    try:
                        with urllib.request.urlopen(url + "/health", timeout=1):  # noqa: S310  # nosec B310 - loopback URL constructed above
                            break
                    except (OSError, urllib.error.URLError):
                        time.sleep(1)
                else:
                    raise RuntimeError("Worker did not become ready")
                env = os.environ.copy()
                env.update(
                    VECTORA_TEST_SERVICES_URL=url,
                    VECTORA_TEST_SERVICES_TOKEN=token,
                    VECTORA_TEST_SERVICES_ACCOUNT=account,
                    VECTORA_TEST_SERVICES_DEVICE=device,
                    VECTORA_TEST_SERVICES_ALLOW_WRITE="1",
                    VECTORA_TEST_SERVICES_PASSWORD=password,
                )
                env.setdefault("CARGO_BUILD_JOBS", "1")
                env.setdefault("CARGO_PROFILE_DEV_DEBUG", "0")
                for test in (
                    "services::session::live_tests::login_and_revoke",
                    "services::resource_sync::tests::live_services_resource_roundtrip",
                    "services::oauth_broker::live_tests::broker_start_and_pending_against_services",
                ):
                    subprocess.run(  # noqa: S603  # nosec B603 - fixed local test commands
                        [
                            cargo,
                            "test",
                            "--profile",
                            "dev",
                            "-p",
                            "vectora-engine",
                            "--lib",
                            "--locked",
                            test,
                            "--",
                            "--ignored",
                            "--exact",
                            "--test-threads=1",
                        ],
                        cwd=engine,
                        env=env,
                        check=True,
                    )
            finally:
                if worker.poll() is None:
                    os.killpg(worker.pid, signal.SIGTERM)
                    try:
                        worker.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        os.killpg(worker.pid, signal.SIGKILL)
                        worker.wait()


if __name__ == "__main__":
    main()
