"""SCons entry point for the Rust engine workspace."""

import glob
import io
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile
from pathlib import Path

sys.path.insert(0, os.path.join(Dir(".").abspath, "utils"))
from update_bindings import update_go, update_typescript


ROOT = Dir(".").abspath
NATS_VERSION = "2.15.3"
_CLI_REGISTERED = False
AddOption(
    "--simulate",
    action="store_true",
    dest="simulate_update",
    default=False,
    help="Show dependency updates without changing manifests or lockfiles",
)
AddOption(
    "--latest",
    action="store_true",
    dest="latest_update",
    default=False,
    help="Upgrade dependencies to the latest stable releases, including major versions",
)
DEV_SERVICE_IMAGES = (
    "docker.io/library/postgres:18.6-alpine",
    "docker.io/qdrant/qdrant:v1.18.0",
    "docker.io/library/redis:8.10.3-alpine",
    "docker.io/library/nats:2.15.3-alpine",
    "docker.io/falkordb/falkordb:6.0.3",
)


def _project_python_args() -> list[str]:
    """Select the pyenv-installed interpreter through uv when available."""
    configured = os.environ.get("UV_PYTHON")
    if configured:
        return ["--python", configured]
    if not sys.platform.startswith("linux"):
        return []
    pyenv_root = os.environ.get("PYENV_ROOT", os.path.expanduser("~/.pyenv"))
    candidates = glob.glob(
        os.path.join(pyenv_root, "versions", "3.13.*", "bin", "python")
    )
    if not candidates:
        return []
    latest = max(
        candidates,
        key=lambda path: tuple(
            int(part)
            for part in os.path.basename(
                os.path.dirname(os.path.dirname(path))
            ).split(".")
        ),
    )
    return ["--python", latest]


def _run(*command: str, cwd: str = ROOT) -> None:
    """Run a tool from the repository root and fail with its exit status."""
    executable = shutil.which(command[0])
    if executable is None:
        raise SystemExit(
            f"Required tool '{command[0]}' was not found. "
            "Install the prerequisites described in CONTRIBUTING.md."
        )
    result = subprocess.run(
        [executable, *command[1:]],
        cwd=cwd,
        stdin=subprocess.DEVNULL,
        check=False,
    )
    if result.returncode:
        raise SystemExit(result.returncode)


def _pnpm(*arguments: str, cwd: str = ROOT) -> None:
    """Run pnpm through the portable shim used by pre-commit."""
    _run(
        sys.executable,
        os.path.join(ROOT, "utils", "run_pnpm.py"),
        *arguments,
        cwd=cwd,
    )


def _activate_user_tool_paths() -> None:
    """Expose tools installed by the Linux bootstrap to this SCons process."""
    home = os.path.expanduser("~")
    paths = [
        os.path.join(home, ".local", "bin"),
        os.path.join(home, ".cargo", "bin"),
        os.path.join(
            os.environ.get("PYENV_ROOT", os.path.join(home, ".pyenv")), "bin"
        ),
        os.path.join(
            os.environ.get("PYENV_ROOT", os.path.join(home, ".pyenv")), "shims"
        ),
        os.environ.get(
            "PNPM_HOME", os.path.join(home, ".local", "share", "pnpm")
        ),
    ]
    node_root = os.path.join(
        os.environ.get("NVM_DIR", os.path.join(home, ".nvm")), "versions", "node"
    )
    if os.path.isdir(node_root):
        paths.extend(
            os.path.join(node_root, entry, "bin")
            for entry in os.listdir(node_root)
            if entry.startswith("v24")
        )
    current = os.environ.get("PATH", "")
    os.environ["PATH"] = os.pathsep.join(
        [path for path in paths if os.path.isdir(path)] + [current]
    )


def _install(target, source, env):
    if platform.system() == "Linux":
        _activate_user_tool_paths()
    if shutil.which("rustup") is None:
        raise SystemExit(
            "Install Rust with rustup first; rust-toolchain.toml selects "
            "stable, rustfmt, and clippy."
        )
    if not os.environ.get("PROTOC") and shutil.which("protoc") is None:
        guidance = (
            "Run ./dotfiles.sh on Linux, then retry scons install."
            if sys.platform.startswith("linux")
            else "Install the Protocol Buffers compiler and retry scons install."
        )
        raise SystemExit(
            "Protocol Buffers compiler 'protoc' is required by the LanceDB "
            f"dependency. {guidance}"
        )
    _run("rustup", "component", "add", "rustfmt", "clippy")
    _run("cargo", "fetch", "--locked")
    _build_cli(target, source, env)
    _run("uv", "sync", "--locked", "--all-groups", *_project_python_args())
    if shutil.which("podman") is None:
        raise SystemExit(
            "Podman is required to install the development service images. "
            "Install Podman, then rerun scons install."
        )
    _pnpm(
        "ci",
        cwd=os.path.join(ROOT, "bindings", "typescript"),
    )
    _install_nats_sidecar()
    for image in DEV_SERVICE_IMAGES:
        _run("podman", "pull", image)
    go_manifest = os.path.join(ROOT, "bindings", "go", "go.mod")
    if os.path.isfile(go_manifest):
        if shutil.which("go") is None:
            raise SystemExit(
                "Go bindings exist, but Go is not installed. Install Go and retry."
            )
        _run("go", "mod", "download", cwd=os.path.dirname(go_manifest))


def _install_nats_sidecar() -> None:
    """Install the pinned NATS server binary used by local engine development."""
    system = platform.system().lower()
    platform_name = {"linux": "linux", "darwin": "darwin", "windows": "windows"}.get(
        system
    )
    if platform_name is None:
        raise SystemExit(f"NATS sidecar does not support this OS: {platform.system()}")
    machine = platform.machine().lower()
    architecture = {
        "x86_64": "amd64",
        "amd64": "amd64",
        "arm64": "arm64",
        "aarch64": "arm64",
    }.get(machine)
    if architecture is None:
        raise SystemExit(f"NATS sidecar does not support this architecture: {machine}")
    stem = f"nats-server-v{NATS_VERSION}-{platform_name}-{architecture}"
    archive_extension = "zip" if platform_name == "windows" else "tar.gz"
    archive_url = (
        "https://github.com/nats-io/nats-server/releases/download/"
        f"v{NATS_VERSION}/{stem}.{archive_extension}"
    )
    binary_name = "nats-server.exe" if platform_name == "windows" else "nats-server"
    member_name = f"{stem}/{binary_name}"
    destination_dir = os.path.join(ROOT, "resources")
    destination = os.path.join(destination_dir, binary_name)
    version_marker = os.path.join(destination_dir, ".nats-server-version")
    if os.path.isfile(destination) and os.path.isfile(version_marker):
        with open(version_marker, encoding="utf-8") as marker:
            if marker.read().strip() == NATS_VERSION:
                print(f">> NATS sidecar já instalado: {destination}")
                return

    print(f">> baixando NATS sidecar: {archive_url}")
    with urllib.request.urlopen(archive_url, timeout=60) as response:
        archive = response.read()
    if archive_extension == "zip":
        with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
            payload = bundle.read(member_name)
    else:
        with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as bundle:
            member = bundle.extractfile(member_name)
            if member is None:
                raise RuntimeError(f"NATS archive is missing {member_name}")
            payload = member.read()

    os.makedirs(destination_dir, exist_ok=True)
    temporary = f"{destination}.download"
    try:
        with open(temporary, "wb") as output:
            output.write(payload)
        os.replace(temporary, destination)
    finally:
        if os.path.exists(temporary):
            os.remove(temporary)
    if platform_name != "windows":
        os.chmod(destination, 0o755)
    with open(version_marker, "w", encoding="utf-8") as marker:
        marker.write(f"{NATS_VERSION}\n")
    print(f">> NATS sidecar instalado: {destination}")


def _configure_build_cache() -> None:
    """Share Cargo artifacts without retaining incremental compilation state."""
    os.environ.setdefault("CARGO_TARGET_DIR", os.path.join(ROOT, "target"))
    # Incremental compilation is inappropriate for this workspace's large
    # native/test artifacts: every changed fingerprint leaves multi-gigabyte
    # copies under target/**/build. Keep one reusable target directory, but
    # make Cargo produce replaceable non-incremental artifacts.
    os.environ["CARGO_INCREMENTAL"] = "0"


def _build_core(target, source, env):
    """Build the reusable Rust core without compiling test harnesses."""
    _configure_build_cache()
    _run(
        "cargo",
        "build",
        "-p",
        "vectora-engine",
        "--all-features",
        "--release",
        "--locked",
    )
    _build_cli(target, source, env)


def _build_server(target, source, env):
    """Build the optional standalone HTTP server binary."""
    _configure_build_cache()
    _run("cargo", "build", "-p", "vectora-engine-server", "--release", "--locked")


def _build_cli(target, source, env):
    """Build the standalone Engine exercise CLI."""
    global _CLI_REGISTERED
    if _CLI_REGISTERED:
        return
    _configure_build_cache()
    _run("cargo", "build", "-p", "engine-cli", "--release", "--locked")
    cargo_home = os.environ.get("CARGO_HOME", os.path.join(os.path.expanduser("~"), ".cargo"))
    cargo_bin = os.path.join(cargo_home, "bin")
    os.makedirs(cargo_bin, exist_ok=True)
    binary_name = "engine-cli.exe" if os.name == "nt" else "engine-cli"
    shutil.copy2(
        os.path.join(ROOT, "target", "release", binary_name),
        os.path.join(cargo_bin, binary_name),
    )
    _CLI_REGISTERED = True


def _build_python(target, source, env):
    """Build the Python package and its PyO3 extension."""
    _configure_build_cache()
    _run(
        "uv",
        "run",
        "--project",
        ROOT,
        "maturin",
        "build",
        "--locked",
        "--out",
        os.path.join(ROOT, "target", "wheels"),
        cwd=os.path.join(ROOT, "bindings", "python"),
    )
    _build_cli(target, source, env)


def _build_typescript(target, source, env):
    """Build the TypeScript package and its N-API extension."""
    _configure_build_cache()
    _pnpm("build", cwd=os.path.join(ROOT, "bindings", "typescript"))
    _build_cli(target, source, env)


def _build_go(target, source, env):
    """Build Go bindings when that package has been added to the repository."""
    go_manifest = os.path.join(ROOT, "bindings", "go", "go.mod")
    if os.path.isfile(go_manifest):
        if shutil.which("go") is None:
            raise SystemExit(
                "Go bindings exist, but Go is not installed. Install Go and retry."
            )
        _run("go", "build", "-mod=readonly", "./...", cwd=os.path.dirname(go_manifest))


def _build(target, source, env):
    """Build core and bindings sequentially into the shared Cargo cache."""
    _build_core(target, source, env)
    _build_python(target, source, env)
    _build_typescript(target, source, env)
    _build_go(target, source, env)


def _lint(target, source, env):
    _run("cargo", "fmt", "--all", "--", "--check")
    _run(
        "cargo",
        "clippy",
        "--workspace",
        "--all-targets",
        "--all-features",
        "--locked",
        "--",
        "-D",
        "warnings",
    )
    _run(
        "cargo",
        "doc",
        "--workspace",
        "--all-features",
        "--no-deps",
        "--locked",
    )
    _run("uv", "run", "ruff", "check", "utils", "bindings/python")
    _run("uv", "run", "ruff", "format", "--check", "utils", "bindings/python")
    _run("uv", "run", "ty", "check", "utils", "bindings/python")
    _run("uv", "run", "bandit", "-s", "B101", "-r", "utils", "bindings/python")
    _pnpm(
        "exec",
        "oxlint",
        "--deny-warnings",
        "src",
        "test",
        cwd=os.path.join(ROOT, "bindings", "typescript"),
    )
    _pnpm("typecheck", cwd=os.path.join(ROOT, "bindings", "typescript"))
    go_dir = os.path.join(ROOT, "bindings", "go")
    _run("go", "vet", "./...", cwd=go_dir)
    if subprocess.check_output(["gofmt", "-l", "."], cwd=go_dir, text=True).strip():
        raise SystemExit("Go files need gofmt")


def _tests(target, source, env):
    _run("cargo", "test", "--workspace", "--all-features", "--locked")
    _run("uv", "run", "pytest")
    _pnpm("build", cwd=os.path.join(ROOT, "bindings", "typescript"))
    _pnpm("test", cwd=os.path.join(ROOT, "bindings", "typescript"))
    _run("go", "test", "./...", cwd=os.path.join(ROOT, "bindings", "go"))


def _update(target, source, env):
    if GetOption("simulate_update"):
        _simulate_update(latest=GetOption("latest_update"))
        return
    if GetOption("latest_update"):
        _upgrade_latest()
        return
    _run("cargo", "update")
    _run("uv", "lock", "--upgrade")
    update_typescript(Path(ROOT), _pnpm, latest=False)
    update_go(Path(ROOT), _run)


def _cargo_upgrade_command(*args: str) -> list[str]:
    """Return cargo-edit's command, installing its stable release if needed."""
    if shutil.which("cargo-upgrade"):
        return ["cargo", "upgrade", *args]
    print("Installing cargo-edit (cargo upgrade) at its latest stable release.")
    _run("cargo", "install", "cargo-edit", "--locked")
    if not shutil.which("cargo-upgrade"):
        raise SystemExit("cargo-edit installed, but cargo-upgrade is not on PATH")
    return ["cargo", "upgrade", *args]


def _upgrade_python_requirements(root: str) -> None:
    """Upgrade uv's lock, direct Python lower bounds and the lock again."""
    _run("uv", "lock", "--upgrade", cwd=root)
    _run(
        sys.executable,
        os.path.join(root, "utils", "update_dependency_constraints.py"),
        cwd=root,
    )
    _run("uv", "lock", "--upgrade", cwd=root)


def _upgrade_latest() -> None:
    """Raise direct manifest requirements, then resolve all stable dependencies."""
    cargo_upgrade = _cargo_upgrade_command(
        "--incompatible",
        "allow",
        "--pinned",
        "allow",
        "--exclude",
        "arrow-array",
        "--exclude",
        "arrow-schema",
        "--exclude",
        "lance-arrow",
        "--exclude",
        "rusqlite",
    )
    _run(*cargo_upgrade)
    _run("cargo", "update")

    _upgrade_python_requirements(ROOT)

    update_typescript(Path(ROOT), _pnpm, latest=True)
    update_go(Path(ROOT), _run)


def _simulate_update(*, latest: bool = False) -> None:
    """Report available dependency updates without changing repository files."""
    if latest:
        print("Simulating latest stable Rust requirement upgrades (including major versions).")
        if shutil.which("cargo-upgrade"):
            _run(
                "cargo",
                "upgrade",
                "--incompatible",
                "allow",
                "--pinned",
                "allow",
                "--exclude",
                "arrow-array",
                "--exclude",
                "arrow-schema",
                "--exclude",
                "lance-arrow",
                "--exclude",
                "rusqlite",
                "--dry-run",
            )
        else:
            print("cargo-edit is not installed; the real command installs its latest stable release.")
        print("Simulating latest stable Python manifest upgrades in a temporary project.")
        with tempfile.TemporaryDirectory(prefix="engine-uv-latest-") as temporary:
            shutil.copy2(os.path.join(ROOT, "pyproject.toml"), temporary)
            shutil.copytree(
                os.path.join(ROOT, "utils"),
                os.path.join(temporary, "utils"),
                ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
            )
            shutil.copytree(
                os.path.join(ROOT, "bindings", "python"),
                os.path.join(temporary, "bindings", "python"),
                ignore=shutil.ignore_patterns("__pycache__", "*.pyc", ".venv"),
            )
            _upgrade_python_requirements(temporary)
    else:
        print("Simulating Rust dependency updates (Cargo.lock is not written).")
        _run("cargo", "update", "--dry-run")
        print("Simulating Python dependency updates (uv.lock is not written).")
        _run("uv", "lock", "--upgrade", "--dry-run")
    print("Simulating TypeScript dependency updates in a temporary directory.")
    update_typescript(Path(ROOT), _pnpm, latest=latest, simulate=True)
    print("Simulating Go module updates in a temporary directory.")
    update_go(Path(ROOT), _run, simulate=True)


def _clean(target, source, env):
    _run("cargo", "clean")
    log_dir = os.path.join(ROOT, ".scons-logs")
    if os.path.isdir(log_dir):
        shutil.rmtree(log_dir)
    for path in (
        os.path.join(ROOT, "bindings", "typescript", "dist"),
        os.path.join(ROOT, "bindings", "typescript", ".cache"),
    ):
        if os.path.isdir(path):
            shutil.rmtree(path)
    native_dir = os.path.join(ROOT, "bindings", "typescript", "native")
    # Keep the checked-in declaration available for typechecking without a
    # native build. NAPI regenerates it during scons build-typescript.
    for name in ("index.js",):
        generated_file = os.path.join(native_dir, name)
        if os.path.isfile(generated_file):
            os.remove(generated_file)
    for name in os.listdir(native_dir):
        if name.endswith(".node"):
            os.remove(os.path.join(native_dir, name))


def _help(target, source, env):
    print(
        """
Vectora Engine — alvos SCons (rodar da raiz do repositório)

Setup
  scons install    instala dependências, sidecars e engine-cli no PATH
  scons build      compila core, instala engine-cli no PATH e compila bindings

Build focado
  scons build-core       compila o core Rust e registra engine-cli no PATH
  scons build-server     compila o binário HTTP opcional vectora-engine-server
  scons build-python     compila Python/PyO3 e registra engine-cli no PATH
  scons build-typescript compila TypeScript/N-API e registra engine-cli no PATH

Qualidade
  scons lint       Rust (rustfmt + Clippy) e Python (Ruff + ty + Bandit)
  scons tests      Cargo, pytest e testes do pacote Node nativo
  scons ci         install + build + lint + tests

Manutenção
  scons update     atualiza Cargo.lock, uv.lock e pnpm-lock.yaml; revise os lockfiles
  scons update --latest  eleva requirements a releases stable mais recentes, inclusive major
  scons update --latest --simulate  simula a elevação de versões sem alterar o checkout
  scons update --simulate  mostra atualizações nas faixas atuais sem alterar lockfiles
  scons clean      remove target/ e logs do SCons

`scons update` segue as faixas declaradas nos manifests Rust/Python. `--latest`
eleva requisitos diretos do workspace Cargo (cargo-edit), dependências do uv e
pacotes pnpm para as releases stable mais novas, incluindo major; depois resolve
transitivas e mantém o requisito PEP 517 do binding Python alinhado ao maturin.
O primeiro uso instala cargo-edit no toolchain do usuário. Revise manifests e
lockfiles, rode `scons lint` e `scons tests`, e recue individualmente qualquer
dependência incompatível. `arrow-array`, `arrow-schema` e `lance-arrow` ficam
alinhados à versão consumida pelo LanceDB; `rusqlite` fica alinhado ao
`libsqlite3-sys` exigido pelo SQLx SQLite. O Go também executa `go get -u` e
`go mod tidy`; versões major com novos caminhos de importação exigem migração
explícita. Isso mantém os módulos sem alterar o código Go congelado.
`--simulate` resolve Python, TypeScript e Go em diretórios temporários e mostra
o plano Rust sem editar
manifests ou lockfiles. Pins de imagens de serviços e NATS sidecar continuam
gerenciados no SConstruct e não são alterados pelo alvo update.

""".strip()
    )


def _ci(target, source, env):
    _install(target, source, env)
    _build(target, source, env)
    _lint(target, source, env)
    _tests(target, source, env)


env = Environment(ENV=os.environ)
env.Command("_help", [], _help)
env.Command("_install", [], _install)
env.Command("_build_core", [], _build_core)
env.Command("_build_server", [], _build_server)
env.Command("_build_python", [], _build_python)
env.Command("_build_typescript", [], _build_typescript)
env.Command("_build", [], _build)
env.Command("_lint", [], _lint)
env.Command("_tests", [], _tests)
env.Command("_ci", [], _ci)
env.Command("_update", [], _update)
env.Command("_clean", [], _clean)

Default("_help")
for alias, target in {
    "install": "_install",
    "build-core": "_build_core",
    "build-server": "_build_server",
    "build-python": "_build_python",
    "build-typescript": "_build_typescript",
    "build": "_build",
    "lint": "_lint",
    "tests": "_tests",
    "ci": "_ci",
    "update": "_update",
    "clean": "_clean",
}.items():
    Alias(alias, target)
