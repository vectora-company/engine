# Documentação técnica da Vectora Engine

Este diretório documenta a implementação presente no checkout e organiza referências por domínio. O código Rust em `crates/vectora-engine`, os bindings, os testes/fixtures, manifests e workflows são as fontes primárias para confirmar comportamento. Quando houver diferença, confira essas fontes e atualize o guia afetado.

## Guias de código e uso

| Documento                                    | Conteúdo                                                                                          |
| -------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| [Arquitetura](architecture.md)               | Componentes, fluxo de chamadas, uso de runtime/libraries, fronteiras e responsabilidades do host. |
| [Capacidades](reference/capabilities.md)     | Inventário de módulos existentes, cobertura e limites do escopo do crate.                         |
| [Chat, providers e mídia](reference/chat.md) | Contratos de chat, adapters de protocolo, fallback, streaming, conteúdo e mídia.                  |
| [APIs de LLM](reference/llm.md)              | Embeddings, rerank, geração de imagem e transcrição.                                              |
| [Harness](reference/harness.md)              | Run lifecycle, eventos, dispatch, policy/aprovação, loop modelo/tool e verification.              |
| [Storage](reference/storage.md)              | Ledger, SQLite, projeção PostgreSQL, vetores, KV, filas, pub/sub e graph.                         |
| [Bindings](reference/bindings.md)            | Superfícies Python e TypeScript/Node, build e limites de equivalência.                            |
| [CLI](reference/cli.md)                      | `engine-cli`, comandos, providers do wizard e tratamento local da configuração.                   |
| [Servidor](reference/server.md)              | `vectora-engine-server`, configuração segura, API HTTP v1, runs, SSE, tools e recuperação.        |
| [Modelos de decisão](reference/decisions.md) | Políticas SystemOne, integração ao runtime e contratos de auditoria.                              |
| [Desenvolvimento](development.md)            | Requisitos, SCons, build, lint, testes, CI e serviços condicionais.                               |

## Documentos de trabalho consolidados

Os arquivos abaixo descrevem intenção, métodos de análise e processo de trabalho. Eles não declaram implementação por si mesmos; confira código, testes e estado remoto antes de usar um status como atual.

| Documento                   | Papel                                                                  |
| --------------------------- | ---------------------------------------------------------------------- |
| [Specs](specs.md)           | Requisitos, contratos e critérios normativos por capability.           |
| [Planos](plans.md)          | Direção, dependências, etapas e critérios de saída planejados.         |
| [Análises](analyses.md)     | Fontes, evidências, hipóteses, alternativas e riscos.                  |
| [Auditorias](audits.md)     | Findings e procedimentos de revisão que precisam de revalidação.       |
| [Checklists](checklists.md) | Gatilhos de qualidade, segurança, operação e entrega por área.         |
| [Goal loop](goal-loop.md)   | Como retomar trabalho, avançar etapas e encerrar de forma verificável. |
| [Templates](templates.md)   | Modelos para organizar novos planos, análises e checklists.            |

## Vocabulário de evidência

- **Presente no código:** há implementação no checkout; isso não implica estabilidade ou cobertura completa.
- **Coberto por teste:** existe um caso para o cenário descrito; leia sua configuração e assertions para conhecer limites.
- **Executado nesta revisão:** o comando foi rodado nesta revisão e seu resultado está registrado. Teste que retorna cedo por serviço ausente não foi executado de ponta a ponta.
- **Integração real:** o caso alcançou serviço/provider configurado; fixtures e mocks demonstram contratos locais, não disponibilidade externa.
- **Planejado ou especificado:** intenção registrada, ainda sujeita a conferência no código.
- **Não implementado:** o código ou capability report indica ausência; confira a revisão antes de repetir a afirmação.

Issues e pull requests do GitHub são estado remoto e não estão espelhados como fonte canônica neste diretório. Consulte-os para requisitos e andamento; use o código para responder o que o checkout faz.
