# Capacidades presentes no código

Este mapa aponta módulos de implementação. Para detalhes, consulte os guias relacionados. A classificação não declara compatibilidade estável nem cobertura total.

| Domínio  | Implementação                                                                                                                                                      |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Chat     | OpenAI-compatible, OpenAI Responses, Anthropic, Google Gemini, Cohere, Ollama e llama-server; streaming, fallback, mídia e montagem de turno. Ver [chat](chat.md). |
| LLM      | Embeddings, rerank, geração de imagem e transcrição. Ver [LLM](llm.md).                                                                                            |
| Harness  | Run lifecycle, eventos de conversa, tool dispatch, policy/aprovação, model/tool loop e verification gates. Ver [harness](harness.md).                              |
| Storage  | Ledger e stores SQLite, projeção PostgreSQL, LanceDB, Qdrant, Redis, NATS JetStream/Core e FalkorDB. Ver [storage](storage.md).                                    |
| Bindings | Python/PyO3 e TypeScript/Node/N-API. Ver [bindings](bindings.md).                                                                                                  |
| CLI      | Wizard de provider, configuração local, chat ReAct com calculadora e Decision Model. Ver [CLI](cli.md).                                                            |

## Estado de compatibilidade

O core declara contratos versionados em cada domínio. O teste crates/vectora-engine/tests/conformance_fixtures.rs e as fixtures em tests/fixtures cobrem cenários compartilhados selecionados; isso não prova paridade integral de todas as APIs.

Adapters contra Redis, NATS, Qdrant e PostgreSQL têm testes dependentes de serviços. A existência de testes condicionais não prova que foram executados em um ambiente particular. Os requisitos estão em [desenvolvimento](../development.md).

## Fora do inventário

Este crate não contém UI, contas, billing, workbenches, catálogo de produto, scheduler de agentes, ferramentas genéricas de execução shell/Git/filesystem, sandbox operacional ou orquestrador multiagente completo. Um consumidor pode fornecer adapters e UX, mas isso não os torna capacidades implementadas pela Engine.
