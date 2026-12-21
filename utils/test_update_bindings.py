"""Regression tests for binding dependency updates and isolated simulations."""

from pathlib import Path

import pytest
from update_bindings import update_go, update_typescript


def test_go_updates_in_checkout_and_simulates_without_writing(tmp_path: Path):
    source = tmp_path / "bindings/go"
    source.mkdir(parents=True)
    (source / "go.mod").write_text("module example.com/test\n", encoding="utf-8")
    calls = []

    def run(*args: str, cwd: str) -> None:
        calls.append((args, Path(cwd)))
        (Path(cwd) / "go.mod").write_text("updated", encoding="utf-8")

    update_go(tmp_path, run, simulate=True)
    assert [args for args, _ in calls] == [
        ("go", "get", "-u", "./..."),
        ("go", "mod", "tidy"),
    ]
    assert calls[0][1] != source
    assert not calls[0][1].exists()
    assert (source / "go.mod").read_text(encoding="utf-8") != "updated"
    calls.clear()
    update_go(tmp_path, run)
    assert all(cwd == source for _, cwd in calls)
    assert (source / "go.mod").read_text(encoding="utf-8") == "updated"


@pytest.mark.parametrize("latest", [False, True])
def test_typescript_simulation_preserves_manifest_and_uses_requested_mode(
    tmp_path: Path, latest: bool
):
    source = tmp_path / "bindings/typescript"
    source.mkdir(parents=True)
    (source / "package.json").write_text("{}", encoding="utf-8")
    (source / "pnpm-lock.yaml").write_text("lock", encoding="utf-8")
    calls = []

    def pnpm(*args: str, cwd: str) -> None:
        calls.append((args, Path(cwd)))
        (Path(cwd) / "package.json").write_text("changed", encoding="utf-8")

    update_typescript(tmp_path, pnpm, latest=latest, simulate=True)
    args, destination = calls[0]
    assert ("--latest" in args) is latest
    assert "--lockfile-only" in args
    assert "--ignore-scripts" in args
    assert destination != source and not destination.exists()
    assert (source / "package.json").read_text(encoding="utf-8") == "{}"
    update_typescript(tmp_path, pnpm, latest=latest)
    assert calls[-1][1] == source
    assert "--lockfile-only" not in calls[-1][0]


def test_missing_go_manifest_fails_explicitly(tmp_path: Path):
    with pytest.raises(FileNotFoundError):
        update_go(tmp_path, lambda *args, **kwargs: None)
