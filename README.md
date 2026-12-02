# Vectora Engine

A Vectora Engine é uma biblioteca Rust com bindings nativos para Python e TypeScript/Node. O repositório contém adapters de modelos e storage, contratos de execução e uma CLI para exercitar parte dessas APIs.

A implementação está no workspace Cargo. Python usa PyO3; TypeScript/Node usa N-API. Ambos chamam o mesmo núcleo Rust. A Engine não depende de um framework externo de agentes: o harness é implementado no próprio crate e ainda não executa sozinho uma aplicação agêntica completa.

## O que existe no código

- Chat por protocolos OpenAI-compatible, OpenAI Responses, Anthropic, Google Gemini, Cohere, Ollama e llama-server.
- Streaming, fallback configurável, montagem de turnos, requests com mídia persistível ou efêmera, speech e realtime onde o adapter oferece suporte.
- APIs de embeddings, rerank, geração de imagem e transcrição.
- Contratos de run, eventos de conversa, dispatch e policy de tools, aprovação, coordenação modelo/tool e verificação.
- Ledger e stores duráveis em SQLite; projeção retomável do ledger para PostgreSQL.
- Adapters vetoriais LanceDB e Qdrant; KV, filas e pub/sub com Redis e NATS; graph store FalkorDB.
- CLI engine-cli com wizard de configuração, chat ReAct de escopo limitado e chamadas de Decision Model.

A lista e os limites estão em [referência de capacidades](docs/reference/capabilities.md). A presença de uma API não significa que todo caminho foi testado com serviço real ou integrado por um produto consumidor.

## Estrutura

- crates/vectora-engine: núcleo Rust.
- crates/engine-cli: ferramenta de desenvolvimento e exercício do núcleo.
- bindings/python: fachada Python e extensão PyO3.
- bindings/typescript: API TypeScript e extensão Node N-API.
- tests/fixtures: fixtures compartilhadas de conformidade.
- utils e SConstruct: automação e verificações locais.
- .github/workflows: CI e auditoria de dependências.

Veja [arquitetura](docs/architecture.md), [referência técnica](docs/README.md) e [contribuição](CONTRIBUTING.md).

## Ambiente e comandos

Requisitos principais: Rust stable com versão mínima declarada no Cargo.toml, protoc, Python compatível com pyproject.toml, Node compatível com bindings/typescript/package.json, pnpm e Podman para preparar serviços locais.

Na raiz do repositório:

- scons install instala dependências travadas, prepara o CLI, sidecar NATS e imagens de serviços de desenvolvimento.
- scons build compila o core, CLI e bindings.
- scons lint executa formatador, Clippy, documentação Rust, verificações Python e TypeScript.
- scons tests executa testes Cargo, pytest e testes Node.
- scons ci executa install, build, lint e tests.
- scons clean remove artefatos de build do Cargo e logs do SCons.

Os comandos e a diferença entre verificações locais e CI estão em [desenvolvimento e validação](docs/development.md).

## Versões

As versões declaradas nos manifests são independentes: o workspace Rust e CLI usam 0.0.1; os manifests dos bindings Python e TypeScript usam 0.1.0. Esses números descrevem os pacotes no checkout e não afirmam, por si só, que houve publicação ou que a API está estável.
