# Desenvolvimento e validação

Este guia documenta o fluxo presente nos manifests, `SConstruct`, testes e workflows do checkout. Quando as versões ou alvos mudarem, atualize este texto com base nessas fontes.

## Requisitos locais

| Ferramenta       | Requisito no checkout                                                          | Origem                                                  |
| ---------------- | ------------------------------------------------------------------------------ | ------------------------------------------------------- |
| Rust             | Stable; MSRV `1.95`; componentes `rustfmt` e `clippy`.                         | `Cargo.toml`, `rust-toolchain.toml`, CI.                |
| Protocol Buffers | `protoc` instalado ou configurado via `PROTOC`.                                | `SConstruct` e dependências do LanceDB.                 |
| Python           | `>=3.13` nos projetos; CI usa Python `3.15`.                                   | `pyproject.toml`, `bindings/python/pyproject.toml`, CI. |
| Node.js          | `>=22.13.0` no pacote; CI usa Node `24`.                                       | `bindings/typescript/package.json`, CI.                 |
| pnpm             | `11.5.0`.                                                                      | `package.json` e CI.                                    |
| Podman           | Necessário para `scons install` baixar imagens de serviços de desenvolvimento. | `SConstruct`.                                           |

Em Linux, `./dotfiles.sh --check` informa dependências ausentes e `./dotfiles.sh` prepara a toolchain de sistema prevista pelo repositório. A preparação de ambiente pode mudar ferramentas do usuário; consulte sua saída antes de executar em máquinas administradas.

## Alvos SCons

Execute os alvos a partir da raiz:

| Alvo                      | Comportamento                                                                                                                                                                                                                                                                                                                                            |
| ------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `scons install`           | Verifica Rust e `protoc`, adiciona componentes Rust, faz `cargo fetch --locked`, compila/registra `engine-cli`, sincroniza todos os grupos Python com uv, instala dependências TypeScript com pnpm, instala o sidecar NATS na versão fixada e baixa as imagens Postgres, Qdrant, Redis, NATS e FalkorDB fixadas em `SConstruct`. Não inicia os serviços. |
| `scons build`             | Compila o core Rust com todas as features em release, CLI, wheel Python, addon/pacote TypeScript e bindings Go somente se o manifest Go existir.                                                                                                                                                                                                         |
| `scons build-core`        | Compila `vectora-engine` com todas as features em release e registra a CLI no PATH do usuário.                                                                                                                                                                                                                                                           |
| `scons build-server`      | Compila o binário HTTP opcional `vectora-engine-server` em release.                                                                                                                                                                                                                                                                                      |
| `scons build-python`      | Compila wheel Python pelo maturin e registra a CLI.                                                                                                                                                                                                                                                                                                      |
| `scons build-typescript`  | Executa o build N-API/TypeScript e registra a CLI.                                                                                                                                                                                                                                                                                                       |
| `scons lint`              | Executa rustfmt, Clippy com warnings negados, rustdoc, Ruff check/format, ty, Bandit, oxlint e typecheck.                                                                                                                                                                                                                                                |
| `scons tests`             | Executa `cargo test --workspace --all-features --locked`, pytest, build TypeScript e testes Node.                                                                                                                                                                                                                                                        |
| `scons ci`                | Encadeia instalação, build, lint e testes.                                                                                                                                                                                                                                                                                                               |
| `scons update --simulate` | Simula updates de Cargo/uv e consulta atualizações pnpm sem escrever lockfiles. `--latest` simula elevação das versões diretas incluindo major.                                                                                                                                                                                                          |
| `scons update`            | Atualiza dependências e lockfiles Rust, Python e pnpm conforme as opções. Revise manifests e todo o diff de lockfiles.                                                                                                                                                                                                                                   |
| `scons clean`             | Executa `cargo clean`, remove logs SCons, `dist`, cache local e binários TypeScript `.node` gerados.                                                                                                                                                                                                                                                     |

Os detalhes completos, incluindo restrições de versões alinhadas e comportamento de `--latest`, estão no próprio `SConstruct` (`scons -h`). Build local pode compilar em modo diferente do workflow CI; compare flags antes de interpretar diferenças.

## Verificações direcionadas

Use comandos por área quando não for necessário executar o alvo agregado:

```bash
# Rust: formato, checagem de workspace e testes
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked
cargo test -p vectora-engine --all-features --locked

# Python: testes, lint, tipos e segurança
uv run pytest
uv run ruff check utils bindings/python
uv run ruff format --check utils bindings/python
uv run ty check utils bindings/python
uv run bandit -s B101 -r utils bindings/python

# TypeScript/Node
pnpm --dir bindings/typescript build
pnpm --dir bindings/typescript exec oxlint --deny-warnings src test
pnpm --dir bindings/typescript typecheck
pnpm --dir bindings/typescript test
```

`scons lint` acrescenta `cargo doc --workspace --all-features --no-deps --locked` às verificações Rust. A CI executa `cargo nextest` além de `cargo test --doc`, pois Nextest não executa doctests.

## Testes que usam serviços

Grande parte dos testes de contrato usa fixtures e servidores HTTP locais iniciados pelo próprio teste. Integrações de storage dependem de endpoints externos e podem ser ignoradas quando não configurados. Os testes Python e Node verificam estas variáveis no checkout:

| Variável                       | Backend/uso                                                 |
| ------------------------------ | ----------------------------------------------------------- |
| `VECTORA_TEST_REDIS_URL`       | Redis para KV, streams, filas e pub/sub.                    |
| `VECTORA_TEST_REDIS_WATCH_URL` | Redis configurado para testar KV watch/notificações.        |
| `VECTORA_TEST_NATS_URL`        | NATS para KV, JetStream e Core pub/sub.                     |
| `VECTORA_TEST_POSTGRES_URL`    | PostgreSQL para ledger, projeções, migrações e recuperação. |
| `VECTORA_TEST_QDRANT_URL`      | Qdrant para vector store.                                   |
| `VECTORA_TEST_FALKORDB_URL`    | FalkorDB para graph store.                                  |

LanceDB usa caminho local temporário em parte dos testes. Para variáveis de endpoint, forneça URLs sem registrar userinfo/credenciais em logs. Confirme no teste específico se a variável é usada antes de executar. Um `skip` ou retorno antecipado por ausência de serviço significa que a integração não foi executada; não conta como validação real.

O SCons baixa imagens, mas não gerencia o lifecycle dos containers. Inicie e encerre somente serviços que você mesmo criou ou cujo ownership esteja claro; evite apagar volumes/dados de outros usuários.

### Modelos no celular

O teste `crates/vectora-engine/tests/llama_server_device.rs` exercita o cliente real contra o `llama-server`: descoberta do modelo, chat não-streaming, streaming e rejeição de chave inválida. O teste `crates/vectora-engine/tests/laya_server_device.rs` cobre a saúde do Laya Server e decisões `choice`, `score` e `noul` pelo System One, além de rejeitar chave inválida. Ambos são ignorados por padrão porque fazem chamadas HTTP a serviços externos e podem consumir recursos do celular. Configure `AI_BASE_URL`, `AI_MODEL`, `AI_API_KEY`, `LAYA_BASE_URL` e `LAYA_API_KEY` no `.env` local (esse arquivo é ignorado pelo Git). O servidor Laya nativo usa o checkpoint carregado ao iniciar, sem seleção de modelo por requisição.

Para executar a integração com llama.cpp:

```bash
set -a
. ./.env
set +a
cargo test -p vectora-engine --test llama_server_device -- --ignored --test-threads=1
```

Para executar a integração Laya:

```bash
set -a
. ./.env
set +a
cargo test -p vectora-engine --test laya_server_device -- --ignored --test-threads=1
```

Esses testes só validam as integrações reais quando os respectivos servidores estão acessíveis e os casos passam; eles não são substituídos pelos testes unitários com servidores HTTP locais.

## CI

O workflow `.github/workflows/ci.yml` contém estes grupos de validação:

- **Rust / Linux, macOS e Windows:** formato, `cargo check` com todos os targets/features, Clippy, Nextest, doctests e documentação Rust. O Windows limita jobs e símbolos de debug por memória disponível.
- **Rust / MSRV:** `cargo check` do workspace com Rust `1.95.0`.
- **Rust / dependências:** `cargo machete` e `cargo-deny` para advisories, licenças, versões duplicadas e fontes.
- **Tooling Python:** sync uv, build/install PyO3 via maturin, compileall, Ruff, ty, Bandit e pytest.
- **Binding TypeScript:** instalação congelada, build nativo, oxlint, typecheck e testes Node em Node 24.
- **Metadados de PR:** validação do título com commitlint e configuração Conventional Commits.

Workflows separados executam auditoria de dependências e verificações de PR empilhado. O resultado de um alvo local não substitui a matriz remota; informe separadamente checks locais e CI.

## Relato dos resultados

Ao entregar uma mudança, liste os comandos executados e marque cada um como aprovado, falho ou não executado. Registre falhas reais sem resumir como aprovação parcial. Para integração externa, diga se o teste conectou a um serviço e sua versão; nunca inclua secrets ou URLs autenticadas. Testes unitários, fixtures, mocks e smoke tests com providers representam evidências diferentes.
