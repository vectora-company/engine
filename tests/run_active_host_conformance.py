"""Run shared contract checks for the actively maintained hosts."""

import argparse
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
COMMANDS = {
    "Rust": (
        [
            "cargo",
            "test",
            "-p",
            "vectora-engine",
            "--test",
            "conformance_fixtures",
            "--locked",
        ],
        r"test result: ok\. ([1-9]\d*) passed",
    ),
    "Python": (
        [
            sys.executable,
            "-m",
            "pytest",
            "bindings/python/tests/test_binding.py",
            "-k",
            "shared_conformance_fixture or shared_fallback_fixture or shared_media_contract",
        ],
        r"\b([1-9]\d*) passed",
    ),
    "TypeScript": (
        [
            "node",
            "--test",
            "--test-reporter=tap",
            "--test-name-pattern=shared JSON fixture|conversation event binding conforms|shared media contract|fallback streaming|fallback follows",
            "bindings/typescript/test/package.test.mjs",
        ],
        r"(?m)^# pass ([1-9]\d*)\s*$",
    ),
}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", choices=COMMANDS)
    args = parser.parse_args()
    failed = False
    for host, (command, pattern) in COMMANDS.items():
        if args.host and args.host != host:
            continue
        print(f"Verificando {host}", flush=True)
        try:
            result = subprocess.run(  # noqa: S603 - fixed local test commands
                command,
                cwd=ROOT,
                check=False,
                capture_output=True,
                text=True,
                timeout=1800,
            )
            print(result.stdout, end="")
            print(result.stderr, end="", file=sys.stderr)
            if result.returncode or not re.search(pattern, result.stdout):
                print(f"{host}: falha ou nenhum teste executado", file=sys.stderr)
                failed = True
        except (OSError, subprocess.TimeoutExpired) as error:
            print(f"{host}: {error}", file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
