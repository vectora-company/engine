"""Exercise the Engine against an isolated local Services Worker."""

import argparse
import base64
import contextlib
import hashlib
import json
import os
import secrets
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--services", type=Path, required=True)
    parser.add_argument(
        "--test-binary",
        type=Path,
        help="Executável de testes Rust já compilado para esta revisão",
    )
    args = parser.parse_args()
    services = args.services.resolve()
    wrangler = services / "node_modules/.bin/wrangler"
    if not wrangler.is_file() or not (services / "wrangler.test.toml").is_file():
        parser.error("informe um checkout do Services com dependências instaladas")
    with tempfile.TemporaryDirectory(prefix="engine-services-") as tmp:
        root = Path(tmp)
        (root / "wrangler.toml").write_bytes(
            (services / "wrangler.test.toml").read_bytes()
        )
        for name in ("src", "migrations", "node_modules"):
            (root / name).symlink_to(services / name, target_is_directory=True)
        (root / ".dev.vars").write_text(
            "GITHUB_OAUTH_CLIENT_ID=local-test\n"
            "GITHUB_OAUTH_CLIENT_SECRET=local-test\n"
            f"VECTORA_OAUTH_SECRET={secrets.token_hex(32)}\n"
        )
        (root / ".dev.vars").chmod(0o600)
        revision = subprocess.run(  # noqa: S603 - git resolvido via shutil.which
            [shutil.which("git") or "git", "rev-parse", "HEAD"],
            cwd=services,
            check=True,
            capture_output=True,
            text=True,
            timeout=10,
        ).stdout.strip()
        print(f"Services: {revision}", flush=True)
        env = {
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
        env.update(
            CLOUDFLARE_LOAD_DEV_VARS_FROM_DOT_ENV="false",
            CARGO_PROFILE_DEV_DEBUG="0",
            CARGO_INCREMENTAL="0",
            CARGO_BUILD_JOBS="2",
        )
        state = root / "state"

        def wrangle(*command: str) -> None:
            subprocess.run(  # noqa: S603 - wrangler do checkout informado pelo operador
                [str(wrangler), *command, "--local", "--persist-to", str(state)],
                cwd=root,
                env=env,
                check=True,
                stdout=subprocess.DEVNULL,
                timeout=120,
            )

        wrangle("d1", "migrations", "apply", "DB")
        account, device = str(uuid.uuid4()), str(uuid.uuid4())
        token, password, salt = (
            secrets.token_hex(32),
            secrets.token_hex(16),
            secrets.token_bytes(16),
        )

        def b64(value: bytes) -> str:
            return base64.b64encode(value).decode()

        digest = f"pbkdf2$100000${b64(salt)}${b64(hashlib.pbkdf2_hmac('sha256', password.encode(), salt, 100000))}"
        seed = root / "seed.sql"
        seed.write_text(
            f"INSERT INTO users(id,email,password_hash,email_verified) VALUES('{account}','test@example.test','{digest}',1);\n"
            f"INSERT INTO sessions(id,user_id,token_hash,expires_at) VALUES('{uuid.uuid4()}','{account}','{hashlib.sha256(token.encode()).hexdigest()}','2099-01-01T00:00:00Z');"
        )
        seed.chmod(0o600)
        wrangle("d1", "execute", "DB", "--file", str(seed))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        url = f"http://127.0.0.1:{port}"
        with (root / "worker.log").open("w") as log:
            worker = subprocess.Popen(  # noqa: S603 - wrangler local do checkout informado
                [
                    str(wrangler),
                    "dev",
                    "--local",
                    "--ip",
                    "127.0.0.1",
                    "--port",
                    str(port),
                    "--persist-to",
                    str(state),
                ],
                cwd=root,
                env=env,
                stdout=log,
                stderr=log,
                start_new_session=True,
            )
            try:
                for _ in range(120):
                    if worker.poll() is not None:
                        raise RuntimeError("Worker local terminou antes de iniciar")
                    try:
                        urllib.request.urlopen(url + "/auth/me", timeout=1).close()  # noqa: S310 - worker local em 127.0.0.1
                        break
                    except urllib.error.HTTPError as error:
                        if error.code == 401:
                            break
                        time.sleep(0.25)
                    except OSError:
                        time.sleep(0.25)
                else:
                    raise RuntimeError("Worker local não iniciou")
                jwk = json.loads(
                    subprocess.check_output(  # noqa: S603 - script fixo, sem entrada externa
                        [
                            shutil.which("node") or "node",
                            "-e",
                            "const c=require('node:crypto'); const k=c.generateKeyPairSync('ec',{namedCurve:'prime256v1'}).publicKey.export({format:'jwk'}); process.stdout.write(JSON.stringify(k));",
                        ],
                        cwd=root,
                        env=env,
                        timeout=30,
                    )
                )
                # Only the public coordinates belong to the Services enrollment contract.
                jwk = {key: jwk[key] for key in ("kty", "crv", "x", "y")}
                request = urllib.request.Request(  # noqa: S310 - worker local em 127.0.0.1
                    url + "/engine-devices",
                    method="POST",
                    data=json.dumps(
                        {"id": device, "name": "Engine local test", "publicKey": jwk}
                    ).encode(),
                    headers={
                        "Authorization": "Bearer " + token,
                        "Content-Type": "application/json",
                    },
                )
                with urllib.request.urlopen(request, timeout=10) as response:  # noqa: S310 - worker local em 127.0.0.1
                    if response.status != 201:
                        raise RuntimeError("Falha ao registrar dispositivo local")
                test_env = dict(
                    env,
                    VECTORA_TEST_SERVICES_URL=url,
                    VECTORA_TEST_SERVICES_TOKEN=token,
                    VECTORA_TEST_SERVICES_PASSWORD=password,
                    VECTORA_TEST_SERVICES_EMAIL="test@example.test",
                    VECTORA_TEST_SERVICES_ACCOUNT=account,
                    VECTORA_TEST_SERVICES_DEVICE=device,
                    VECTORA_TEST_SERVICES_ALLOW_WRITE="1",
                )
                for test in (
                    "services::resource_sync::tests::live_services_resource_roundtrip",
                    "services::session::live_tests::login_and_revoke",
                    "services::oauth_broker::live_tests::broker_start_and_pending_against_services",
                    "services::credential_sync::tests::restores_encrypted_credential_on_another_device",
                ):
                    command = (
                        [
                            str(args.test_binary.resolve()),
                            test,
                            "--ignored",
                            "--exact",
                            "--test-threads=1",
                        ]
                        if args.test_binary
                        else [
                            shutil.which("cargo") or "cargo",
                            "test",
                            "-p",
                            "vectora-engine",
                            "--lib",
                            "--locked",
                            test,
                            "--",
                            "--ignored",
                            "--exact",
                            "--test-threads=1",
                        ]
                    )
                    result = subprocess.run(  # noqa: S603 - binário de teste informado ou cargo do repo
                        command,
                        cwd=ROOT,
                        env=test_env,
                        capture_output=True,
                        text=True,
                        timeout=1800,
                        check=False,
                    )
                    print(result.stdout, end="", flush=True)
                    if result.returncode or "1 passed; 0 failed" not in result.stdout:
                        raise RuntimeError(f"Falha em {test}: {result.stderr}")
            finally:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(worker.pid, signal.SIGTERM)
                try:
                    worker.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(worker.pid, signal.SIGKILL)
                    worker.wait()


if __name__ == "__main__":
    main()
