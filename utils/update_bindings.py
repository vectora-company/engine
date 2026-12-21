"""Update binding dependencies, keeping simulation isolated from the checkout."""

from __future__ import annotations

import shutil
import tempfile
from collections.abc import Callable
from contextlib import nullcontext
from pathlib import Path

Run = Callable[..., None]


def update_go(root: Path, run: Run, *, simulate: bool = False) -> None:
    """Update Go modules without changing the frozen binding source."""
    source = root / "bindings" / "go"
    if not (source / "go.mod").is_file():
        raise FileNotFoundError(source / "go.mod")
    context = (
        tempfile.TemporaryDirectory(prefix="engine-go-update-")
        if simulate
        else nullcontext(None)
    )
    with context as temporary:
        destination = Path(temporary) / "go" if temporary else source
        if temporary:
            shutil.copytree(
                source, destination, ignore=shutil.ignore_patterns(".git", "vendor")
            )
        # Go module major versions require distinct import paths. The Go tool
        # selects the latest compatible release for each existing module path.
        run("go", "get", "-u", "./...", cwd=str(destination))
        run("go", "mod", "tidy", cwd=str(destination))


def update_typescript(
    root: Path, pnpm: Run, *, latest: bool, simulate: bool = False
) -> None:
    """Update the TypeScript manifest and lock, or resolve them in a temporary directory."""
    source = root / "bindings" / "typescript"
    context = (
        tempfile.TemporaryDirectory(prefix="engine-pnpm-update-")
        if simulate
        else nullcontext(None)
    )
    with context as temporary:
        destination = Path(temporary) if temporary else source
        if temporary:
            for name in (
                "package.json",
                "pnpm-lock.yaml",
                ".npmrc",
                "pnpm-workspace.yaml",
            ):
                if (source / name).is_file():
                    shutil.copy2(source / name, destination / name)
        arguments = ["update"]
        if latest:
            arguments.append("--latest")
        if temporary:
            arguments.extend(["--lockfile-only", "--ignore-scripts"])
        pnpm(*arguments, cwd=str(destination))
