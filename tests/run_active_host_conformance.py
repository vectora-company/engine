"""Run shared contract checks for the actively maintained hosts."""
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
COMMANDS = (
    ("Rust", ["cargo", "test", "-p", "vectora-engine", "--test", "conformance_fixtures", "--locked"]),
    ("Python", [sys.executable, "-m", "pytest", "bindings/python/tests/test_binding.py", "-q",
                "-k", "shared_conformance_fixture or shared_fallback_fixture or shared_media_contract"]),
    ("TypeScript", ["node", "--test",
                    "--test-name-pattern=shared JSON fixture|conversation event binding conforms|shared media contract|fallback streaming|fallback follows",
                    "bindings/typescript/test/package.test.mjs"]),
)


def main() -> int:
    failed = False
    for host, command in COMMANDS:
        print(f"Verificando {host}", flush=True)
        try:
            result = subprocess.run(command, cwd=ROOT, check=False)
            failed |= result.returncode != 0
        except OSError as error:
            print(f"{host}: {error}", file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
