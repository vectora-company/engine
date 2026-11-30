# Vectora Engine

![Engine](assets/branding/engine-banner.png)

Runtime agêntico reutilizável em Rust para os produtos Vectora. O núcleo e os
bindings Python e TypeScript já implementam capacidades funcionais em chat,
providers, harness, policy, conversas e eventos, mídia e storage. O projeto está
em desenvolvimento ativo: algumas capacidades estão implementadas, outras são
experimentais e outras seguem no roadmap. A meta da versão 1.0 é uma entrega
ampla e completa, não um MVP. O estado de cada capacidade, seus limites e seus
gates estão no [plano ativo](docs/plans/03-plano-continuidade.md).

Documentação pública: [docs.vectora.company/engine](https://docs.vectora.company/engine/).

O desenvolvimento é incremental e guiado por contratos. Cada capacidade deve
ter comportamento de referência, casos de conformidade entre implementações,
medições reproduzíveis e um caminho de rollback antes de substituir qualquer
comportamento existente. Rust é a implementação canônica. Os pacotes Rust,
Python e TypeScript são superfícies para consumidores; disponibilidade,
versionamento e maturidade de publicação são específicos de cada pacote e não
devem ser inferidos da existência de um binding. Os bindings encaminham
chamadas ao mesmo núcleo Rust; não mantêm motores nem regras de execução
duplicados.

## Produtos consumidores

| Consumidor      | Pacote                  | Uso                                               |
| --------------- | ----------------------- | ------------------------------------------------- |
| Vectora Backend | Binding Python          | O backend pode consumir o runtime Rust pelo PyO3. |
| Vectora GH Bot  | Binding TypeScript/Node | O bot pode consumir o runtime Rust pelo N-API.    |
| Aplicações Rust | Crate `vectora-engine`  | Integração pela API Rust canônica.                |

As bindings traduzem tipos, eventos, erros e cancelamento conforme contratos
compartilhados e testes de conformidade. Publicar três pacotes não significa
manter três implementações.

## Escopo

O código atual inclui providers e streaming, fallback, embeddings e rerank,
partes do harness e do loop modelo/tool, policy e aprovação, ledger e eventos
duráveis, stores e adapters de storage, mídia e uma CLI. O plano distingue o que
está implementado do que está parcial, experimental ou ainda planejado; código
existente não prova por si só paridade entre bindings, prontidão de produção,
distribuição publicada ou ganho de desempenho.

Autenticação, contas, cobrança, workspaces, UI, workbenches, onboarding e
distribuição continuam sendo responsabilidades dos produtos consumidores. A
engine usa MCP como cliente; ela não transforma o app Vectora em servidor MCP.
Cada capacidade Rust deve ser avaliada sem pressupor que todo workload será
mais rápido ou barato.

## Preparar o ambiente

No Linux, `dotfiles.sh` detecta a distribuição e configura somente o host:
pacotes de sistema, Rust, `protoc`, Podman, Python 3.13, Node.js 24, pnpm, uv,
SCons e pre-commit. Ele não instala dependências do checkout, não chama SCons,
não compila o projeto e não inicia containers.

```bash
./dotfiles.sh --check
./dotfiles.sh
```

Em macOS e Windows, instale os requisitos de `CONTRIBUTING.md` diretamente.
`scons install` instala dependências do projeto, baixa o binário NATS e prepara
imagens Podman de PostgreSQL, Qdrant, Redis e NATS (2.15.3; o TTL por chave do
KV exige NATS Server 2.11+) para desenvolvimento. Não compila
bindings nem inicia containers. `scons build` é o alvo explícito para compilar o
workspace Rust e os bindings presentes.

## Comandos

```bash
scons                 # mostra os alvos disponíveis
scons install         # instala dependências do projeto e sidecars de desenvolvimento
scons build           # compila Rust e bindings Python/TypeScript (e Go quando existir)
scons lint            # Rust: rustfmt + Clippy; Python: Ruff + ty + Bandit
scons tests           # testes Cargo, pytest e pacote Node nativo
scons ci              # install, build, lint e tests
scons update          # atualiza Cargo e uv.lock; revise os lockfiles
scons clean           # remove artefatos de build
```

Comandos Rust equivalentes:

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo doc --workspace --all-features --no-deps --locked
```

O pre-commit e o CI verificam sintaxe, lint, formatação, tipos, segurança e
testes Python e TypeScript. CI também compila os addons nativos e executa os
checks Rust em Linux, macOS e Windows.

## Organização do repositório

- `crates/`: crates Rust da engine e API canônica.
- `bindings/python/`: binding para o Vectora Backend, distribuído no PyPI.
- `bindings/typescript/`: binding Node/TypeScript para o Vectora GH Bot,
  distribuído no npm.
- `utils/`: verificações e automações compartilhadas do repositório.
- `docs/`: decisões de arquitetura e contratos específicos da engine.
- `.github/workflows/`: CI Rust multiplataforma e tooling do repositório.

O backend atual do Vectora continua sendo a referência de comportamento para a
migração incremental de cada capability. Não use este repositório como
autorização para uma reescrita ampla ou para remover o backend existente antes
de demonstrar conformidade, operação sustentada e rollback.

## Licença e governança

Vectora Engine é open source sob a licença GNU AGPL-3.0, a mesma licença do
Vectora. Consulte [`LICENSE`](LICENSE). A organização oficial é
[vectora-company](https://github.com/vectora-company); o fundador e principal
mantenedor é [brunosrz](https://github.com/brunosrz/).
