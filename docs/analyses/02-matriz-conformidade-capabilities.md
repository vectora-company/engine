# Matriz de conformidade das capabilities

**Base de referência:** `main` em `e61e180`, verificado em 30 de novembro de
2026, com PRs integrados até #168. O PR #169 e qualquer trabalho posterior não
fazem parte desta base. Revalide branches, integrações e testes ao retomar; esta
matriz registra capacidades, evidência e gaps, não um selo de prontidão de
release. A Engine está em desenvolvimento ativo; maturidade varia por
capability, e a 1.0 abrangente permanece trabalho em andamento.
**Plano:** [`03-plano-continuidade.md`](../plans/03-plano-continuidade.md)
**Checklist:** [`02-matriz-conformidade-capabilities.md`](../checklists/02-matriz-conformidade-capabilities.md)

Esta matriz distingue código, binding, testes existentes e maturidade. A
presença de uma função ou teste não prova conformidade integral nem uso por um
consumer. O backlog atual está no [plano ativo](../plans/03-plano-continuidade.md).

## Legenda

- **Implementada experimentalmente:** existe no core e a API indicada chega ao
  binding; pode continuar incompleta para produção ou adoção por consumer.
- **Parcial:** somente parte do contrato planejado está implementada, ou a
  seleção/configuração existe sem adapter executável.
- **Planejada:** a capability está especificada, mas não há API correspondente
  no core/bindings.
- **Cobertura local:** Rust tem testes unitários nos módulos citados; Python e
  TypeScript têm testes de binding. Isso não significa que cada adapter foi
  testado contra um serviço real.

## Matriz por capability

| Capability e contrato                                                           | Rust                                                                                           | Python                                                                                            | TypeScript/Node                                                                           | Evidência de teste em `main`                                                                                                                                                         | Maturidade e limite observado                                                                                                                                                                                                           |
| ------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Chat comum, mensagens, completion e eventos — `CHAT_CONTRACT_VERSION=1`         | `chat/types.rs`, `chat/openai_compatible.rs`                                                   | `chat_complete`, `chat_stream`                                                                    | `chatComplete`, `chatStream`                                                              | Rust `chat/*`; Python/TS têm testes locais de protocolo                                                                                                                              | **Implementada experimentalmente.** Transporte OpenAI-compatible e SSE. Testes locais cobrem protocolo, transporte e parsing; não comprovam compatibilidade com todos os serviços externos.                                             |
| Providers nativos Anthropic, Google e Cohere — contrato de chat v1              | `chat/native_providers.rs`                                                                     | `native_chat_complete`, `native_chat_stream`                                                      | `nativeChatComplete`, `nativeChatStream`                                                  | Conversão request/response/stream nos três níveis de teste                                                                                                                           | **Implementada experimentalmente.** Sem catálogo, descoberta de credenciais, billing ou policy de produto.                                                                                                                              |
| Fallback de chat                                                                | `chat/fallback.rs`                                                                             | `fallback_chat_complete`, `fallback_chat_stream`                                                  | `fallbackChatComplete`, `fallbackChatStream`                                              | Fixture comum de completion, stream e interrupção da iteração nos três bindings; testes locais passaram                                                                              | **Implementada experimentalmente.** Candidatos são explícitos e fornecidos pelo host; não há decisão automática de provider. Interromper a leitura do stream não comprova tempo de cancelamento do socket upstream.                     |
| Montagem de turno streaming — chat v1                                           | `chat/turn.rs::assemble_turn`                                                                  | `assemble_turn`                                                                                   | `assembleTurn`                                                                            | Testes Rust e casos de binding para fragmentos, limites e evento terminal                                                                                                            | **Implementada experimentalmente.** Acumula eventos em completion; não é armazenamento de conversa, sessão ou replay.                                                                                                                   |
| Embeddings — `EMBEDDING_CONTRACT_VERSION=1`                                     | `llm/embeddings.rs`                                                                            | `embed`, `fallback_embed`                                                                         | `embed`, `fallbackEmbed`                                                                  | Adaptadores de protocolo e fallback local em Python/TS, testes unitários Rust                                                                                                        | **Implementada experimentalmente.** Fallback e limites de cada provider precisam manter cobertura por protocolo. Não há pipeline de indexação ou memória.                                                                               |
| Rerank — `RERANK_CONTRACT_VERSION=1`                                            | `llm/rerank.rs`                                                                                | `rerank`, `fallback_rerank`                                                                       | `rerank`, `fallbackRerank`                                                                | Protocolo, ordenação e respostas vazias cobertos localmente                                                                                                                          | **Implementada experimentalmente.** Não define recuperação ou RAG por si só.                                                                                                                                                            |
| Identidade e máquina de estados de run — `RUN_CONTRACT_VERSION=1`               | `harness.rs`                                                                                   | `create_run`, `transition_run`                                                                    | `createRun`, `transitionRun`                                                              | Transições válidas/inválidas no core e bindings                                                                                                                                      | **Implementada experimentalmente.** Máquina de estados pura; não autentica a identidade fornecida pelo host.                                                                                                                            |
| Contrato e preparo de tools — `TOOL_CONTRACT_VERSION=1`, dispatch v1            | `harness/tool_dispatch.rs`                                                                     | `prepare_tool_dispatch`, `tool_chat_definitions`                                                  | `prepareToolDispatch`, `toolChatDefinitions`                                              | Schema, argumentos, run ativo e default-deny cobertos localmente                                                                                                                     | **Parcial.** Valida e prepara dispatch, mas não descobre nem executa adapters, não aplica sandbox e não prova que o host aplicou timeout/capability no efeito.                                                                          |
| Policy e aprovação — `TOOL_POLICY_CONTRACT_VERSION=1`                           | `harness/policy.rs`                                                                            | `authorize_tool_dispatch`, versões e serialização                                                 | `authorizeToolDispatch`, versões e serialização                                           | Binding e testes de aprovação vinculada à chamada                                                                                                                                    | **Implementada experimentalmente.** Engine valida o vínculo; host autentica aprovador e recibo, recompila policy e executa a tool.                                                                                                      |
| Gates de verificação — `EVIDENCE_GATE_CONTRACT_VERSION=1`                       | `harness/verification.rs`                                                                      | `evaluate_verification`                                                                           | `evaluateVerification`                                                                    | Precedência, evidência expirada/redação e veredito separados nos bindings                                                                                                            | **Implementada experimentalmente.** SQLite persiste report/avaliação em stores específicos; engine não executa checks nem valida a veracidade de `redacted`.                                                                            |
| Loop modelo/tool — `MODEL_TOOL_LOOP_CONTRACT_VERSION=3`, resultado de tool v2   | `harness/model_tool_loop.rs`                                                                   | start/accept/submit/recover/cancel/reconcile                                                      | APIs equivalentes camelCase                                                               | Rust e bindings cobrem transições, cancelamento e reconciliação                                                                                                                      | **Implementada experimentalmente.** Estado de coordenação, não execução de adapter; resultado de efeito incerto requer decisão do host.                                                                                                 |
| Ledger append-only e reserva em SQLite; `CHECKPOINT_VERSION=1`                  | `storage/sqlite.rs`                                                                            | append/read/reserve/checkpoint/admit                                                              | APIs `sqlite*` correspondentes                                                            | Rust, Python e TS exercitam idempotência, reopen, conflito e checkpoint                                                                                                              | **Implementada experimentalmente.** API é ledger de eventos/checkpoints, não interface SQL genérica nem schema de produto. Escopo e redação são responsabilidade do host.                                                               |
| Lifecycle durável de run — store SQLite v1                                      | `storage/sqlite_run.rs`                                                                        | `sqlite_run_*`                                                                                    | `sqliteRun*`                                                                              | Admission/transição/verificação/reopen testados nos bindings                                                                                                                         | **Implementada experimentalmente.** Persistência específica SQLite; não existe adapter PostgreSQL equivalente para lifecycle.                                                                                                           |
| Persistência de loop e verificação — store SQLite v2                            | `storage/sqlite_loop.rs`                                                                       | `sqlite_model_tool_loop_*`                                                                        | `sqliteModelToolLoop*`                                                                    | Start, submit de resultado idempotente, recovery sem replay, reconciliação após reopen, cancelamento e verificação persistida testados no core Rust                                  | **Implementada experimentalmente.** Snapshot v1 é migrado/leitura limitada; não coordena sozinho processos do host nem effects externos.                                                                                                |
| Persistência de policy/aprovação — store SQLite v1                              | `storage/sqlite_policy.rs`                                                                     | `sqlite_tool_policy_*`                                                                            | `sqliteToolPolicy*`                                                                       | Reopen, stale state, receipts e boundaries `PolicyDigestReuse`/`StateTooLarge` cobertos; cases de tamanho/digest agora no core Rust                                                  | **Implementada experimentalmente.** Não autentica aprovador e não é RBAC compartilhado entre produtos.                                                                                                                                  |
| Ledger PostgreSQL e projeção resiliente SQLite-first                            | `storage/postgres.rs`, `storage/resilient_ledger.rs`                                           | `resilient_ledger_append`, `resilient_ledger_flush_outbox`, `resilient_ledger_rebuild_projection` | `resilientLedgerAppend`, `resilientLedgerFlushOutbox`, `resilientLedgerRebuildProjection` | PostgreSQL real: projeção, conflito, indisponibilidade, rebuild/verify e dois projetores independentes no mesmo processo                                                             | **Parcial/experimental.** SQLite mantém a autoridade; projeção, rebuild/verify, migration versionada e concorrência multiprocesso estão testados contra PostgreSQL real. O ensaio operacional de restore ainda falta.                   |
| Seleção de storage e relatório de capabilities — `STORAGE_CONTRACT_VERSION=1`   | `storage.rs`, `storage/capabilities.rs`                                                        | `validate_storage_selection`, `storage_capabilities`                                              | `validateStorageSelection`, `storageCapabilities`                                         | Serialização, versão, rejeição de `memory` e relatório por backend                                                                                                                   | **Implementada experimentalmente.** O relatório é estático; não tem campo estruturado de lacuna/emulação/especialização nem health/readiness.                                                                                           |
| Busca vetorial — `VECTOR_CONTRACT_VERSION=3`                                    | `storage/vector.rs`: LanceDB e Qdrant                                                          | `vector_store_upsert/search/search_filtered/delete`                                               | `vectorStoreUpsert/Search/SearchFiltered/Delete`                                          | Rust, Python e Node com LanceDB e Qdrant reais; cosseno, limites, isolamento, filtros aninhados/numéricos/booleanos e arrays fora do espaço filtrável                                | **Implementada experimentalmente.** Faltam ANN configurável, quantização, busca híbrida, falhas de indexação observáveis e health. Coleções LanceDB com metadata `Utf8` precisam ser recriadas.                                         |
| KV — messaging v1                                                               | `storage/messaging.rs`: Redis e NATS JetStream                                                 | `kv_store_put/get/delete/list_keys/compare_and_set/increment`, `kv_watch_*`                       | equivalentes camelCase                                                                    | Node com Redis e NATS reais para TTL, CAS, incremento, prefixo, watch e remoção; reinício testado em Rust                                                                            | **Implementada experimentalmente.** TTL nos dois (NATS 2.11+); operações selecionadas têm cobertura local e service-real. Watch do Redis exige `notify-keyspace-events`; completar a matriz de falhas e conformidade continua pendente. |
| Fila durável — messaging v1                                                     | `DurableQueue`: Redis Streams e NATS JetStream                                                 | `queue_*`, `queue_receive_dead_letter`                                                            | `queue*`                                                                                  | Rust, Python e Node; ACK/NACK agendado, redelivery, retenção, teto de tentativas, DLQ consumível, enqueue idempotente e replay read-only por cursor exercitados contra brokers reais | **Implementada experimentalmente.** Permanecem shutdown gracioso, redrive atômico e completar a matriz de conformidade service-real.                                                                                                    |
| Pub/sub efêmero — messaging v1                                                  | `EphemeralPubSub`: Redis e NATS Core                                                           | `pubsub_*`                                                                                        | `pubsub*`                                                                                 | Rust service-real: mensagem sem assinante descartada                                                                                                                                 | **Implementada experimentalmente.** Não é durável; faltam reconexão observável e assinatura por curinga.                                                                                                                                |
| Backup/restore do ledger SQLite                                                 | `storage/sqlite/backup.rs`                                                                     | `sqlite_ledger_backup_online/offline`, `sqlite_ledger_verify_backup`, `sqlite_ledger_restore`     | equivalentes camelCase                                                                    | 5 testes Rust (snapshot com escritor ativo, `Busy`, `.replaced`, arquivos inválidos) e testes Python/Node                                                                            | **Implementada experimentalmente.** Sem equivalente no PostgreSQL.                                                                                                                                                                      |
| Mídia no chat (spec 17)                                                         | `chat/media.rs`, `native_providers.rs`, `openai_compatible.rs`                                 | `prepare_chat_content`, complete/stream persistível e efêmero                                     | `prepareChatContent`, complete/stream persistível e efêmero                               | Preparo manual, contextos por chamada/padrão, asset map, limites por asset/agregados, retry classificado e resultados de tool tipados                                                | **Parcial.** Catálogo automático e limites de duração/resolução ainda faltam; veja spec 17 e checklist de mídia.                                                                                                                        |
| Memória, Context Planner, compactação/context engineering e RAG                 | Não há módulo/API de memory/context/RAG no core atual                                          | Ausente                                                                                           | Ausente                                                                                   | Ausente                                                                                                                                                                              | **Planejada.** Embedding, vector store e ledger são primitivas; não equivalem a esses sistemas.                                                                                                                                         |
| Conversa/sessão, timeline de eventos e replay de stream/canal                   | Eventos versionados, ledger durável, checkpoints, cursor e replay/recovery com gaps conhecidos | APIs equivalentes encaminham ao core; conformidade completa ainda pendente                        | APIs equivalentes encaminham ao core; conformidade completa ainda pendente                | Eventos persistidos no ledger; cursor/replay e gaps cobertos no trabalho integrado até #168                                                                                          | **Parcial/experimental.** Persistência e replay já existem; retenção, subscriber/admission e outras lacunas registradas no plano continuam pendentes.                                                                                   |
| Subagentes, workflow/orquestração multiagente, scheduler, skills, hooks/plugins | Sem API correspondente                                                                         | Ausente                                                                                           | Ausente                                                                                   | Ausente                                                                                                                                                                              | **Planejada.** Não inferir suporte a partir de tipos de run, dispatch ou loop modelo/tool.                                                                                                                                              |
| Sandbox, hooks de egress, permission runtime, execução de ferramentas           | Não há execução isolada de tools no core                                                       | Ausente                                                                                           | Ausente                                                                                   | Ausente                                                                                                                                                                              | **Planejada/fora do core até contrato definido.** A policy é um gate de autorização; o host ainda executa e isola adapters.                                                                                                             |

## Conformidade e cobertura observadas no snapshot de 17/11/2026

Os parágrafos seguintes preservam medições e achados daquela auditoria; não
representam contagem atual de testes nem estado atual de `main`. Para o estado
funcional atual, use a matriz acima e o [plano ativo](../plans/03-plano-continuidade.md).

- No snapshot `main`, há **101 testes unitários Rust** declarados nos módulos
  do core, **38 testes Python** em `bindings/python/tests/test_binding.py` e
  **28 testes Node** em `bindings/typescript/test/package.test.mjs`. A contagem
  indica volume, não cobertura completa.
- A branch desta matriz adiciona uma fixture versionada compartilhada para
  lifecycle, verificação, seleção de storage, fallback, policy, loop e append
  do ledger. A fixture passou em Rust, Python e Node. A execução Node revelou
  artefatos N-API locais desatualizados em relação ao código-fonte. A compilação
  padrão `napi build --platform --esm --manifest-path native/Cargo.toml`
  concluiu e gerou o loader e o stub atuais;
  a variante anterior com `--profile dev` procurava o artefato no diretório
  errado. A suíte de pacote passou com o addon gerado. Isso cobre cenários
  escolhidos, não uma suite completa das três entradas nem uma instalação limpa
  do pacote Node.
- Não foi evidenciada nesta auditoria uma suite de integração que inicie todos
  os serviços reais (PostgreSQL, Qdrant, Redis e NATS) e prove a matriz completa
  de failure/restart/retention. Código adapter e unit tests não bastam para
  afirmar isso. Os testes existentes são condicionais às variáveis
  `VECTORA_TEST_POSTGRES_URL`, `VECTORA_TEST_QDRANT_URL`,
  `VECTORA_TEST_REDIS_URL` e `VECTORA_TEST_NATS_URL`; quando ausentes, retornam
  sem validar conectividade nem comportamento do serviço.
- Os testes de providers usam servidores locais/fakes ou transformações puras;
  não demonstram disponibilidade, performance ou compatibilidade de todos os
  serviços externos.
- Os wrappers Python e TypeScript chamam o mesmo core Rust para as superfícies
  listadas. A fixture comum compara policy/loop/ledger nos três bindings; a
  paridade global não está demonstrada.

## Gaps que alimentam o plano

1. A iteração do stream é interrompida nos três bindings após o primeiro delta;
   isso verifica a superfície do consumidor, mas não o prazo de fechamento do
   socket/upstream. A classificação e a regra de não repetir saída parcial já
   foram comparadas com código e testes.
2. Adicionar testes de integração reproduzíveis por serviço e por backend, com
   falha, reconnect, restart, ACK/redelivery, TTL/retention e encerramento.
3. **Resolvido nesta etapa:** seleção pública de `memory` foi removida de Rust
   e TypeScript e é rejeitada no parse dos bindings Python/TypeScript. Doubles
   em memória continuam internos aos testes; não representam modo de execução
   anunciado aos consumidores.
4. Desenhar as APIs de conversa/sessão/replay, memória/contexto/RAG, execução de
   tools e extensões antes de anunciar essas capacidades como harness completo.
5. Planejar stores PostgreSQL para lifecycle/loop/policy somente após definir as
   garantias e a relação com o ledger SQLite-first.

## Contratos dos clientes HTTP

Redirects, validação do header de API key, serialização de opcionais e
independência do typecheck são requisitos dos clientes de provider e estão
registrados na [auditoria de clientes HTTP](01-auditoria-cliente-openai-compatible.md).

## Fixture de conformidade

A branch desta análise acrescenta
[`conformance-v1.json`](../../tests/fixtures/conformance-v1.json), exercitada
para run lifecycle, gate de verificação, seleção de storage, fallback, policy,
loop e ledger. Ela passou nos três bindings. A verificação também encontrou
artefatos locais N-API de Node desatualizados frente às funções existentes no
core. A compilação padrão via `napi build --platform --esm --manifest-path
native/Cargo.toml` regenerou loader e stub; o problema anterior ocorria ao
informar `--profile dev`, que apontava o empacotador para o diretório incorreto.
A suíte do pacote passou com o addon gerado. Isso é uma amostra de contratos
serializáveis, não cobertura de todas as APIs nem evidência de paridade geral.
A fixture está integrada em `main` em `tests/fixtures/conformance-v1.json` e é
exercitada por `crates/vectora-engine/tests/conformance_fixtures.rs` e pelos
dois bindings. Ela ainda não cobre KV, filas, vetores nem mídia.

### Cobertura service-real observada

Há testes condicionais de PostgreSQL (ledger e lifecycle/checkpoint), projeção
SQLite-first, Qdrant (isolamento por scope e upsert/search/delete), Redis
(KV/TTL, pub/sub e redelivery de Redis Streams) e NATS (KV, pub/sub e
redelivery de JetStream). Eles não iniciam os serviços; ausência da variável de
ambiente correspondente faz o teste retornar sem executar as asserções de
serviço. Na data do snapshot não havia cobertura integrada de
indisponibilidade/reconnect, restart, retenção e falhas combinadas. A auditoria
atualizada por capability está em
[auditoria de storage](05-auditoria-storage-s0-s5.md). Isso não demonstra
paridade operacional.

### Métrica, filtros e score vetorial

`VECTOR_CONTRACT_VERSION=3` normaliza LanceDB e Qdrant para similaridade
cosseno `[-1, 1]`, com score maior significando maior proximidade. Filtros
escalares por caminhos aninhados, comparação numérica, `in` e composição
booleana são executados pelo backend antes do limite top-k. Os dois adapters
ignoram campos armazenados como arrays no espaço filtrável, preservando o mesmo
resultado para `not`. LanceDB usa a coluna JSON consultável; coleções criadas
com o schema anterior `Utf8` precisam ser recriadas. A suíte real Rust, Python
e Node valida igualdade, intervalo, caminhos aninhados, composição e isolamento.
ANN configurável, quantização e busca híbrida permanecem lacunas.
