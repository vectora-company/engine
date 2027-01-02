# Vectora Engine

A Vectora Engine é um workspace de runtime e capacidades reutilizáveis, implementado principalmente em Rust. O mesmo núcleo é exposto a Python por PyO3 e a TypeScript/Node por N-API; os bindings convertem contratos e encaminham chamadas, sem manter uma segunda implementação de providers ou do loop de execução.

O repositório já contém subsistemas substanciais de chat, APIs de LLM, mídia, persistência, adapters de infraestrutura, contratos de execução e uma CLI. A maturidade e a cobertura variam por API e por integração. A existência de código ou teste não prova estabilidade pública, publicação em registry, execução contra serviço real ou adoção por um consumidor.

Tokio é o runtime assíncrono usado pelo core e pelos bindings. As crates de módulo e a fachada são biblioteca Rust consumida por aplicações host, sem framework de aplicação; o consumidor interno `engine-server` usa Axum para a API HTTP, sem levar esse transporte para as crates de módulo. Veja o [mapa de crates e o grafo de dependências](docs/architecture.md#mapa-de-crates).

## Capacidades no checkout

### Chat, providers e conteúdo

O módulo `chat` define mensagens, partes de conteúdo, chamadas de tools, opções de geração, completions, uso e eventos de streaming. Há adapters para APIs OpenAI-compatible, OpenAI Responses, Anthropic Messages, Google Gemini, Cohere Chat v2, Ollama e llama-server, além de clientes específicos para Laya. O código inclui fallback, montagem de turnos, speech, sessões realtime e preparação de mídia, conforme cada protocolo.

Os protocolos não têm paridade automática. Cada adapter possui conversões, campos, erros e operações próprios. Mídia distingue referências persistíveis de bytes efêmeros; o consumidor fornece o `MediaStore`, autoriza os assets e define limites. Capability declarada de modalidade não garante que todo modelo ou deployment aceite o payload.

### APIs de LLM

Fora do chat, `llm` implementa embeddings, rerank, geração de imagem e transcrição. Requests e respostas tipados são encaminhados aos protocolos suportados pelos respectivos clientes. O crate não monta pipeline de RAG, não faz ingestão/chunking/indexação, não administra catálogo de modelos, credenciais, orçamento ou políticas de produto.

### Harness e estado de execução

`harness` contém identidade de run, validação estrutural de contexto emitido pelo host, lifecycle, eventos de conversa, dispatch de tools, policy/aprovação, estado do ciclo modelo/tool e gates de verificação. O core valida contratos e calcula decisões/transições; o host continua responsável por autenticar contextos e aprovadores, chamar o provider, executar adapters de ferramentas, persistir o estado quando aplicável, revalidar autorização antes do efeito e reconciliar resultados incertos.

O loop não executa ferramentas nem chama providers por conta própria. Não é sandbox, servidor completo de agentes, garantia exactly-once, nem prova de que um efeito remoto parou após cancelamento. Veja [harness](docs/reference/harness.md) e [arquitetura](docs/architecture.md).

### Storage e mensageria

O domínio `storage` reúne seleção e relatório estático de capabilities, ledger SQLite, stores SQLite de runs, policy, loop e eventos de conversa, backup/verificação/restauração SQLite, e projeção do ledger para PostgreSQL via outbox. Também contém adapters de vetores para LanceDB e Qdrant, KV e filas com Redis e NATS, pub/sub Redis e NATS Core, e property graph FalkorDB.

Esses contratos têm semânticas e limites diferentes. SQLite é a autoridade local do ledger resiliente; PostgreSQL recebe projeção. Testes que dependem de endpoint só demonstram integração real quando o serviço foi configurado e o caso efetivamente executou. Consulte [storage](docs/reference/storage.md) antes de assumir retenção, atomicidade, replay ou equivalência entre backends.

### CLI e bindings

**Bindings Go congelados intencionalmente.** O código existente em
`bindings/go/` é mantido como referência histórica. O desenvolvimento de novas
capacidades, paridade e distribuição Go está suspenso até decisão explícita dos
mantenedores de reabrir esse trabalho. Python e TypeScript/Node seguem ativos.

`engine-cli` oferece configuração de providers, chat com streaming, execução de
prompts, sessões locais em SQLite e consultas ao Decision Model. O loop usa os
contratos da Engine e disponibiliza calculadora, leitura opcional do workspace
e ferramentas MCP de leitura explicitamente configuradas. Consulte o
[guia da CLI](docs/cli.md) para comandos e limites. O arquivo de segredos separado
não é criptografado.

Python e TypeScript/Node publicam superfícies documentadas nos próprios diretórios. As versões de pacote nos manifests não garantem que uma versão tenha sido publicada. A lista de exports, tipos e limites está em [bindings](docs/reference/bindings.md), [guia Python](bindings/python/README.md) e [guia TypeScript](bindings/typescript/README.md).

## O que pertence ao consumidor

Aplicações consumidoras integram a Engine ao produto e fornecem UX, contas, autenticação, autorização do negócio, gestão e rotação de credenciais, seleção de modelos, quotas, policy de produto, adapters que produzem efeitos externos, entrega de eventos, operação de serviços e reconciliação. A Engine oferece contratos para algumas dessas fronteiras, mas validar um objeto recebido não autentica sua origem. MCP é tratado como integração cliente; o repositório não transforma o produto em servidor MCP.

## Organização do repositório

| Caminho                  | Responsabilidade                                                                                                                                            |
| ------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/engine-*/`       | Crates de módulo (core/registro, media, oauth, delegation, llm, chat, harness, workspace, storage, mcp, services) e consumidores internos (CLI e servidor). |
| `crates/vectora-engine/` | Fachada pública: só reexporta os módulos das crates donas e monta o registro.                                                                               |
| `crates/engine-cli/`     | CLI independente que consome o núcleo.                                                                                                                      |
| `bindings/python/`       | Pacote Python, tipos e extensão PyO3.                                                                                                                       |
| `bindings/typescript/`   | Pacote TypeScript/Node e extensão N-API.                                                                                                                    |
| `tests/fixtures/`        | Fixtures de contratos compartilhados selecionados.                                                                                                          |
| `docs/`                  | Arquitetura, desenvolvimento e referências técnicas.                                                                                                        |
| `utils/`, `SConstruct`   | Instalação, build, validações e manutenção do workspace.                                                                                                    |
| `.github/workflows/`     | CI e automações de repositório.                                                                                                                             |

O inventário de APIs fica em [capacidades](docs/reference/capabilities.md); o índice completo está em [docs](docs/README.md). A direção planejada não é prova de implementação: planos, análises, specs, auditorias, checklists, templates e orientação do goal loop estão nos documentos guarda-chuva vinculados nesse índice.

## Ambiente e comandos

Use os requisitos declarados em `rust-toolchain.toml`, `Cargo.toml`, `pyproject.toml` e `bindings/typescript/package.json`: Rust stable (MSRV 1.95), `protoc`, Python 3.13 ou superior, Node 22.13 ou superior e pnpm 11.5. Podman é necessário para que `scons install` baixe as imagens dos serviços locais. No Linux, `dotfiles.sh` prepara ferramentas do sistema e aceita `--check` para diagnóstico.

| Comando (raiz)            | Ação                                                                                                                                                                                                       |
| ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `scons install`           | Verifica toolchain e protoc, busca dependências travadas, compila/registra `engine-cli`, sincroniza grupos Python e pnpm, instala NATS sidecar e baixa imagens fixadas de serviços. Não inicia containers. |
| `scons build`             | Compila core Rust, CLI, wheel Python e pacote/addon TypeScript.                                                                                                                                            |
| `scons build-core`        | Compila o crate Rust `vectora-engine` com todas as features em release e registra `engine-cli` no PATH.                                                                                                    |
| `scons build-server`      | Compila o binário HTTP opcional `vectora-engine-server` em release.                                                                                                                                        |
| `scons build-python`      | Compila o binding Python e CLI.                                                                                                                                                                            |
| `scons build-typescript`  | Compila o binding TypeScript/Node e CLI.                                                                                                                                                                   |
| `scons lint`              | Executa rustfmt, Clippy, rustdoc, Ruff, ty, Bandit, oxlint e typecheck TypeScript.                                                                                                                         |
| `scons tests`             | Executa testes Cargo, pytest, build do addon TypeScript e testes Node.                                                                                                                                     |
| `scons ci`                | Encadeia install, build, lint e tests localmente.                                                                                                                                                          |
| `scons update --simulate` | Mostra atualizações sem escrever lockfiles. `scons update` aplica atualizações; revise manifests e lockfiles.                                                                                              |
| `scons clean`             | Remove artefatos Cargo, logs SCons e saídas de build TypeScript listadas no SConstruct.                                                                                                                    |

Para validar uma área sem rodar tudo, use os comandos de [desenvolvimento](docs/development.md). A CI também executa matriz Rust em Linux, macOS e Windows, checagem de MSRV, testes Python e TypeScript e auditorias configuradas nos workflows. Um check local agregado não substitui cada job remoto.

## Versões, compatibilidade e licença

O workspace Rust e a CLI declaram `0.0.1`; os manifests dos bindings Python e TypeScript declaram `0.1.0`. São valores independentes do checkout e não afirmam release, estabilidade ou compatibilidade semântica. As fixtures de conformidade cobrem apenas cenários selecionados.

O projeto está sob AGPL-3.0-only. Verifique compatibilidade de licença antes de incluir dependências e preserve as notas de terceiros geradas pelo projeto. Para vulnerabilidades, use o canal privado descrito em [SECURITY.md](SECURITY.md).

## Contribuir

Leia [CONTRIBUTING.md](CONTRIBUTING.md) e [AGENTS.md](AGENTS.md) antes de alterar o repositório. Mudanças devem seguir os contratos existentes, incluir evidência compatível com o comportamento afirmado e deixar claros os limites de integração e validação executada.
