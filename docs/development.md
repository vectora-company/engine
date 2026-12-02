# Desenvolvimento e validação

## Requisitos declarados

- Rust stable; Cargo.toml declara rust-version 1.95 e rust-toolchain.toml seleciona stable com rustfmt e clippy.
- protoc é exigido pela cadeia de dependências de LanceDB.
- Python: pyproject.toml e o binding declaram requires-python >=3.13; o CI configura Python 3.15.
- Node: o binding declara >=22.13; CI instala Node 24 e pnpm 11.5.0.
- Podman é exigido por scons install para preparar imagens de serviços usados em integração.

Os manifests e o CI são a fonte das versões. Não mantenha uma versão divergente nesta documentação.

## SCons

- scons install verifica toolchain, instala componentes Rust, baixa dependências travadas, compila CLI, sincroniza grupos Python, instala pnpm, instala sidecar NATS e baixa imagens dos serviços.
- scons build compila core, CLI, wheel Python e addon/pacote TypeScript.
- scons lint executa rustfmt, Clippy, rustdoc, Ruff check/format, ty, Bandit, oxlint e typecheck.
- scons tests executa cargo test, pytest, build TypeScript e node:test.
- scons ci executa instalação, build, lint e testes.
- scons clean remove target e logs do SCons.

Consulte SConstruct para a lista e o comportamento atuais dos alvos.

## CI

ci.yml verifica Rust em Linux, macOS e Windows, além de uma checagem de MSRV, cargo-machete, policy de dependências, tooling Python e binding TypeScript. Rust passa por formato, check, Clippy, Nextest, doctests e rustdoc. Integrações externas dependem dos serviços configurados nos jobs e workflows correspondentes.

dependency-audit.yml também agenda auditoria de dependências. stacked-pr-ci.yml valida a stack de pull requests.

## Serviços de teste

Adapters Redis, NATS, Qdrant e PostgreSQL têm testes dependentes de endpoints/configuração. Um teste que retorna cedo por falta de endpoint não valida integração real. Registre endpoints usados sem incluir credenciais em logs ou documentos.
