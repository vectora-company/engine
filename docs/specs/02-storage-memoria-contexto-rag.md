# Storage, memória, contexto e recuperação na engine

## Objetivo

Definir contratos de persistência e contexto reutilizáveis por produtos diferentes, com adapters para SQLite, PostgreSQL, LanceDB, Qdrant, Redis e NATS JetStream quando cada consumer selecionar essas capacidades. A engine fornece interfaces e semântica explícita; não transforma dados de produto em schema universal.

Uma aplicação pode começar local e embarcada (por exemplo, SQLite + LanceDB), rodar como serviço (por exemplo, PostgreSQL + Qdrant + Redis) ou usar outras combinações. NATS JetStream é uma capability de messaging/stream/job quando contratada, não um requisito implícito de toda instalação.

## Fronteira da engine e do consumer

### Engine

- Contratos e adapters genéricos SQL, vector store, KV e filas/eventos.
- Ledger/checkpoints/eventos genéricos de execução, quando usados pelo runtime.
- Interfaces de memória e recuperação com provenance, escopo e confiança.
- Migrations versionadas dos schemas próprios da engine.
- Persistir primeiro em SQLite todo estado interno necessário à continuidade
  ou recuperação. Projeções PostgreSQL são retomáveis e nunca substituem essa
  cópia local obrigatória.
- Matriz de capabilities, readiness/health, telemetria e falhas/degradação.

### Produto consumidor

- Tabelas e políticas de contas, autenticação, RBAC, billing, workspaces, settings e entidades de negócio.
- Definição do tenant/principal/namespace confiável e das regras de retenção de produto.
- Autenticação de usuários, credenciais e RBAC do produto. A Engine não guarda
  credenciais em claro; persiste apenas estado técnico interno de policy quando
  necessário à recuperação do runtime.
- Origem e permissão de documentos, conversas e dados a indexar.
- Operação/configuração dos serviços remotos, credenciais, backups de deployment e seleção de planos/licenças.

O fato de o Vectora usar hoje determinadas tabelas ou diretórios não os torna parte da API da engine. A migração identifica separadamente dados do runtime e dados do produto.

## Capabilities e adapters

| Interface       | Backends candidatos           | Contrato comum                                                                                                                             | Onde a semântica observável deve ser igual nos dois lados do par                                            |
| --------------- | ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------- |
| SQL durável     | SQLite, PostgreSQL            | Transações, consultas tipadas/limitadas, migrações, paginação, health e fechamento de pool.                                                | Locks, concorrência, JSON, precisão/datas, isolamento, conflitos, constraints e comportamento de migration. |
| Vector store    | LanceDB, Qdrant               | Coleções, upsert/delete idempotente, busca cosseno, score de similaridade em `[-1, 1]` (maior é melhor), filtros/metadata, top-k e health. | Operadores/filtros suportados, lexical/hybrid search, consistência, limites de payload e criação de índice. |
| KV/cache        | NATS JetStream KV, Redis      | get/set/delete, TTL, namespace e operação atômica quando suportada. TTL por mensagem no NATS requer Server 2.11+ e `AllowMsgTTL`.          | Durabilidade, atomicidade, eviction, TTL e escopo multi-processo.                                           |
| Pub/sub efêmero | NATS Core, Redis Pub/Sub      | Publicar, assinar tópico e padrão de tópicos; entrega descartável e timeout.                                                               | Correspondência de padrões e descarte sem assinantes.                                                       |
| Event bus/queue | NATS JetStream, Redis Streams | Envelope versionado, idempotency/task ID, publish/consume, timeout, cancelamento, estado de entrega e health.                              | ACK, consumer/group, redelivery, retenção, replay, ordenação, DLQ, deduplicação e semântica de shutdown.    |

Um adapter não simula em silêncio uma capacidade ausente e não substitui automaticamente uma store durável por memória.

## Equivalência por par e especialização

Os backends formam cinco **pares**: SQL (SQLite, PostgreSQL), vetorial
(LanceDB, Qdrant), KV/cache (Redis, NATS JetStream KV), fila durável (Redis
Streams, NATS JetStream) e pub/sub (Redis Pub/Sub, NATS Core). O storage é
entregue em duas camadas, nesta ordem.

### Camada 1: base funcional equivalente (obrigatória)

Tudo o que **existe nos dois lados** de um par deve ser implementado nos dois,
com a mesma API, o mesmo comportamento observável (erros, ordenação, escopo,
limites, TTL, ACK, score) e a mesma suíte de conformidade executada contra cada
backend. A base é o **maior denominador comum viável**, não o menor: se os dois
backends conseguem fazer algo, os dois adapters fazem.

- Uma capacidade presente em um lado e viável no outro é uma **lacuna**, não uma
  "diferença a declarar". Lacunas ficam na matriz de equivalência do
  [plano de storage](../plans/04-plano-storage-ledger.md) até serem fechadas.
- A semântica visível ao consumidor é igual. Quando o serviço expõe valores
  diferentes (por exemplo, a métrica de distância ou a direção do score), o
  adapter alinha a configuração ou normaliza o resultado para o contrato comum.
- Implementar um lado primeiro é aceitável como etapa, desde que o outro lado
  entre na mesma stack de PRs e a lacuna esteja registrada. Prioridade, esforço
  ou preferência por um backend não justificam deixar um lado sem a capacidade.
- Diferença que vem só da **configuração do serviço** (por exemplo, durabilidade
  conforme o volume do contêiner) é declarada, não corrigida pela Engine.

### Camada 2: especialização (depois da base)

Só depois de a base ser equivalente cada backend se especializa no que o outro
**não consegue fazer por incompatibilidade técnica**. A especialização:

- exige um motivo de incompatibilidade verificado na documentação e na versão
  do projeto, registrado em `capabilities()`; não existe por decisão de
  produto;
- é uma capability opcional que consumidores descobrem antes de usar; chamá-la
  no backend incompatível retorna erro tipado, nunca um resultado aproximado;
- é emulada no outro lado quando houver emulação com a mesma semântica
  observável; a emulação é declarada como tal;
- deriva só do que a incompatibilidade impede: recursos derivados que ambos os
  lados puderem sustentar continuam na base.

Exemplos de **base a implementar e verificar** (não afirmação de que já estejam
disponíveis nos adapters): ANN configurável, quantização e busca híbrida; o
consumidor pode compor qualquer adapter conforme para RAG e contexto do agente.
Busca por metadados está implementada nos dois adapters. `VECTOR_CONTRACT_VERSION=3`
define filtros escalares portáveis por caminho (`eq`, `gt`, `gte`, `lt`, `lte`,
`in`, `and`, `or`, `not`), avaliados pelo backend antes do limite top-k. Cada
segmento de caminho começa com letra ASCII ou `_` e continua com caracteres
ASCII alfanuméricos ou `_`; filtros têm limites de
profundidade e quantidade. Valores armazenados como arrays não participam da
busca filtrada, para manter a mesma semântica nos dois backends. LanceDB grava
metadata no tipo JSON consultável nativo; coleções criadas com o schema antigo
`Utf8` precisam ser recriadas antes de usar filtros e upserts no novo contrato.
Ainda não há migração automática de coleções locais anteriores. LanceDB 0.22.3
contém builders IVF-HNSW-PQ e IVF-HNSW-SQ; isso não significa que o adapter já
configure índices. Tipos de índice e parâmetros precisam de mapeamento comum
testado, não só de nomes parecidos.
No SQL, a base inclui transações, migrações, backup/restore e JSON. No KV,
TTL, escrita condicional por revisão, incremento atômico, listagem por prefixo
e observação de mudanças. Nas filas, ACK/NACK, redelivery com teto, DLQ,
deduplicação e replay. NACK pode agendar redelivery até o visibility timeout
configurado, limite comum aos brokers. `enqueue_idempotent` recebe chave
restrita a ASCII alfanumérico, `_` ou `-`, retorna o ID original e preserva o
primeiro payload em repetições dentro de `deduplication_window_seconds` (padrão
120 segundos). A janela deve ser maior que zero e é comum aos brokers.
`replay_after(cursor, limit)` lê o histórico retido sem criar nem avançar grupos,
ACKs ou offsets de consumers. Sem cursor, começa na mensagem retida mais antiga;
com cursor, retorna posições posteriores em ordem. O limite aceita 1–1000 e o
cursor serializável contém versão do contrato, backend, namespace e posição do
stream, impedindo seu uso em outra fila/backend. Retenção que removeu a posição
retorna `ReplayCursorExpired`; cursores futuros ou incompatíveis são inválidos.
`next_cursor` aponta à última posição examinada, inclusive quando JetStream tem
sequências sem mensagem. Páginas seguem as posições imutáveis atribuídas pelo
broker, mas não representam snapshot: mensagens publicadas durante o replay
podem aparecer em páginas posteriores. A disponibilidade nativa ou emulada de cada item ainda deve ser confirmada por
versão e registrada na matriz do plano.

No JetStream KV, a chave tem até 512 bytes e usa letras ASCII, números,
`-`, `_`, `/`, `=` e pontos que separam segmentos não vazios. Leitura,
escrita com ou sem TTL e remoção aplicam essa regra antes da operação no
bucket. Redis mantém o conjunto de chaves mais amplo que já aceita.

A leitura com revisão retorna o valor e um token opaco para aquela chave,
namespace e backend, ou ausência. A escrita condicional retorna verdadeiro
se substituiu o valor com a revisão esperada, e falso se a chave expirou,
foi removida ou mudou. Sem TTL, a escrita condicional remove o TTL anterior.
Redis mantém o valor em seu formato atual e guarda a revisão numa chave
interna. Escritas externas ao adapter e deploy misto com versões que não
invalidam a revisão ficam fora da garantia. A conta Redis precisa de EVAL
e acesso ao namespace interno de revisões `:vectora-kv-revision:`.

A observação KV abre uma assinatura de mudanças futuras para um prefixo
literal no namespace. Cada aviso contém a chave e o tipo `put` ou `remove`.
Remoção abrange delete e expiração. Os avisos servem para invalidar cache.
O consumidor relê a chave se precisar do valor atual e ressincroniza após
interrupção. A assinatura não entrega snapshot, cursor persistente nem replay
portável. A leitura tem timeout e o fechamento cancela a leitura pendente.
Redis requer notificações de keyspace `K$gxe` (ou `KA`) e acesso a
`CONFIG GET notify-keyspace-events` e `PSUBSCRIBE`. A Engine não altera a
configuração Redis. JetStream usa observação de mudanças novas no bucket.

O incremento KV soma um delta inteiro a um inteiro JSON. Para chave ausente,
usa zero e cria o valor de forma condicional. O valor anterior, o delta e o
resultado devem caber no intervalo de inteiros exatos do JavaScript
(`-9007199254740991` a `9007199254740991`). Valor inválido ou overflow deixa
a chave intacta. O TTL informado substitui o anterior. Quando omitido, o
adapter grava sem TTL por chave. Após 32 conflitos, retorna erro de
concorrência. Falhas de comunicação com resultado desconhecido não são
repetidas automaticamente.

A remoção KV é idempotente, opera no namespace selecionado e fica disponível
em Rust, Python e TypeScript. Uma chave removida deixa de aparecer na leitura
e na listagem.

A listagem KV recebe um prefixo literal, inclusive vazio, e um limite de 1 a 1000. Retorna até esse número de chaves distintas do namespace, em ordem
lexicográfica por bytes. Chaves removidas ou expiradas antes da varredura
ficam fora do resultado. Escritas concorrentes podem mudar o que a varredura
observa. O limite restringe a resposta e o conjunto mantido pela Engine,
enquanto o custo da varredura depende do tamanho do namespace e do backend.

TurboQuant (arXiv:2504.19874) é quantização de vetores em geral. Qdrant só
oferece a implementação nativa documentada a partir da versão 1.18.0, enquanto
o contêiner em execução é 1.12.4 (`SConstruct` provisiona 1.15.5). O suporte equivalente no
LanceDB 0.22.3 não está confirmado. Se a Engine implementar o método em camada
comum, a capability pertence à base; se depender de implementação exclusiva
de um backend, deve permanecer fora da base até haver equivalência ou uma
incompatibilidade documentada. PolarQuant (arXiv:2502.02617) trata da
quantização de KV cache de LLM, não do KV store Redis/NATS.

Exemplos de **especialização** (só se a incompatibilidade for confirmada):
compartilhar buckets vetoriais como arquivos em armazenamento de objetos
(LanceDB, por ser embutido e baseado em arquivos), versionamento e _time
travel_ nativo de tabelas (LanceDB), multi-tenancy por payload e sharding
distribuído (Qdrant), Row-Level Security, `LISTEN/NOTIFY` e replicação lógica
(PostgreSQL), request/reply nativo (NATS), estruturas como hashes e sorted sets
(Redis). Cada item acima precisa de confirmação na documentação antes de virar
especialização; se o outro lado puder oferecê-lo, volta para a base.

## Ledger e estado de execução

Estado verificado em 17 de novembro de 2026 no checkout local e comparado
com a revisão publicada de `main`. A implementação atual inclui ledger,
checkpoints e stores SQLite de lifecycle, loop e policy; backup online/offline,
verificação e restore SQLite; projeção PostgreSQL retomável com outbox local,
flush e rebuild/verify; adapters vetoriais LanceDB/Qdrant; KV, filas e pub/sub
Redis/NATS. A capability graph FalkorDB é independente e está descrita na
[spec de graph storage](19-storage-de-grafos-falkordb.md); não integra os cinco
pares de equivalência desta spec.

SQLite permanece a cópia local obrigatória e a autoridade de recuperação para
o ledger e estados críticos. PostgreSQL recebe projeção; backup PostgreSQL é
gerenciado pelo operador (`pg_dump` ou serviço equivalente), e a Engine verifica
e reconstrói a projeção a partir da cópia SQLite. PostgreSQL ainda não oferece
stores equivalentes de lifecycle/loop/policy. O schema PostgreSQL tem versão
explícita e migrations transacionais com advisory lock; rollback usa restore de
backup gerenciado pelo operador e verify/rebuild pela autoridade SQLite, sem
migration destrutiva automática. A restauração ainda precisa de ensaio de ponta
a ponta. A concorrência multiprocesso de projetores, incluindo
outage, admission e reservations, foi validada contra PostgreSQL real.

A configuração pública aceita somente os backends concretos definidos nesta
spec; implementações em memória são doubles internos de teste. A matriz de
conformidade, os pré-requisitos por serviço e as lacunas atuais estão no
[plano de storage](../plans/04-plano-storage-ledger.md) e na
[auditoria de storage](../analyses/05-auditoria-storage-s0-s5.md). Testes contra
serviços reais dependem das variáveis `VECTORA_TEST_*`; consulte os registros de
execução para saber quais cenários foram realmente executados. A presença de
adapters não prova equivalência operacional. Ainda faltam, entre outras lacunas,
shutdown gracioso e redrive atômico de filas, filtros vetoriais e health.

Pub/sub expõe `subscribe_pattern` nos dois adapters com sintaxe comum de
segmentos separados por ponto: `*` corresponde a exatamente um segmento e `>`
final corresponde a um ou mais segmentos restantes. Wildcards precisam ocupar
um segmento inteiro; padrão malformado é rejeitado antes de assinar. Redis
`PSUBSCRIBE` pode fazer correspondência mais ampla que NATS por tratar `*` como
texto arbitrário, por isso o adapter filtra cada canal recebido com a semântica
de segmentos compartilhada. Essa operação continua efêmera e não acrescenta
reconexão automática/observável.

Não há ainda APIs de Memory, Context Planner, compactação/context engineering,
indexação documental ou RAG. Os bindings de ledger exigem arquivo SQLite
persistente.

- Separar registro append-only de eventos, projeções consultáveis, checkpoints, cursor e referências a artifacts.
- Envelope deve carregar `event_id`, sequência por agregado/stream, versão do schema, idempotency key, run/turno e escopo confiável do consumidor.
- Retry, redelivery, reconexão e replay não duplicam eventos ou efeitos; lacunas de sequência são representáveis e reconciliáveis.
- Garantir atomicidade entre eventos relacionados somente onde o adapter/contrato realmente a oferecer; declarar fronteiras transacionais entre SQL, vector stores e message bus.
- Payload grande fica fora do ledger com referência, hash, tamanho, classificação, expiração e política de acesso.
- Checkpoints são versionados e restauráveis; checkpoint incompatível falha com erro explícito, não inicia estado novo silenciosamente.
- SQLite permite append de evento e checkpoint na mesma transação por `sqlite_ledger_append_checkpointed`; o snapshot e o evento devem representar o mesmo sequence.
- O ledger resiliente mantém append local e outbox na mesma transação SQLite. As bindings expõem `resilient_ledger_flush_outbox`/`resilientLedgerFlushOutbox` (lote limitado a 1–1000) e `resilient_ledger_pending_count`/`resilientLedgerPendingCount`. Sem PostgreSQL, flush válido retorna zero e preserva pendências; SQLite continua autoridade local. A projeção abrange eventos, checkpoints dos stores lifecycle/loop/policy, admissions e reservations, com backfill ao ativar e rebuild idempotente. A decisão de `brunosrz` combina backup PostgreSQL gerenciado pelo operador (`pg_dump`) com verify/rebuild da projeção a partir do SQLite, sem formato próprio de backup. A verificação compara agregados e versões por scope, exige writers pausados e rejeita linhas extras ou conteúdo divergente. Testes reais cobrem projetores em processos independentes, outage com outbox preservada, concorrência com admissions/reservations e migração inicial do schema v1. Rollback usa restore do dump pelo operador e verify/rebuild; o ensaio integral ainda falta.
- Antes de entregar uma tool com efeito externo ao adapter, persista um evento/checkpoint `effect_started`; após o resultado, persista o resultado e novo checkpoint. Uma execução interrompida nesse intervalo é incerta e requer reconciliação explícita.

## Memória, contexto e RAG

- Contratos genéricos para itens de memória, documento, chunk, embedding, provenance, origem, versão, escopo, data e confiança.
- Context Planner seleciona deterministicamente por escopo autorizado, relevância, recência e orçamento; retorna razão da seleção, não apenas texto concatenado.
- Preservar unidades relacionadas do histórico (chamada de tool e resultado, aprovação e decisão, falha pendente) ao compactar ou truncar contexto.
- Conteúdo recuperado e documentos externos são dados não confiáveis; não alteram política, capabilities nem identidade.
- Falhas de embedding ou indexação ficam visíveis e não convertem corpus parcialmente indexado em status completo.
- Estratégias BM25/lexical, vetor, híbrida, reranker e query expansion são capabilities opt-in. Avaliar qualidade, custo e latência separadamente, com corpus e configuração identificados.
- Estruturas de knowledge/context graph podem integrar-se por contrato, mas visualização, painéis, navegação e UX pertencem ao produto.

## Jobs e mensageria

- Envelope versionado para job: task ID idempotente, tipo/versão, owner/escopo, prazo, política de retry, cancelamento, estado e vínculo opcional a run.
- Distinguir execução interativa do loop de agente de jobs longos de indexação, crawl, avaliação ou manutenção.
- O ledger ou store durável definido pelo contrato é a autoridade para estado; eventos de fila são transporte/projeção quando assim configurado.
- Não introduzir Celery ou outro broker sem comparação documentada contra adapters e consumidores necessários.
- Redis Streams e NATS JetStream devem expor a mesma semântica de ACK, redelivery, retenção, replay e DLQ. A mecânica específica de cada protocolo pode diferir internamente; qualquer diferença de comportamento observável precisa de prova de incompatibilidade e registro em `capabilities()`. Reconexão e shutdown são parte dos testes de paridade.
- Toda fila tem retenção finita configurável por `max_messages` (padrão 100000); ao atingir o limite, o broker descarta as mensagens mais antigas, inclusive entregas pendentes. O contrato comum limita a cinco entregas por padrão e encaminha falhas terminais para uma DLQ recuperável, também limitada por `max_messages`. A DLQ é consumida pela API `receive_dead_letter`; a aplicação pode tratar e confirmar a falha ou republicá-la na fila original.

## Migrations, compatibilidade e recuperação

- Todo schema da engine tem versão, migration idempotente, compatibilidade definida e caminho de downgrade ou rollback documentado.
- Migrações de backend identificam fonte de verdade, congelamento/continuidade de escrita, mapeamento de IDs, contagens, hashes, divergências, repetição segura e rollback.
- Sem dual-write entre implementações e sem shadow mode que cause efeitos duplicados. Comparação de leitura usa snapshots/fixtures isolados.
- Backup, restore e reconciliação são capabilities com resultado observável, não consequência presumida do adapter.
- Isolamento entre tenants/consumidores deve vir do contexto confiável e ser aplicado em cada query/key/collection; não aceitar escopo vindo apenas dos argumentos do modelo.

## Observabilidade e degradação

Cada operação deve permitir registrar adapter/capability escolhida, versão/config sem segredo, duração, resultado, timeout/retry e correlação com run/turno. Debug, erros e logs de configuração também devem redigir credenciais e endpoints que possam conter autenticação. Health distingue configuração inválida, indisponível, degradado, read-only, não requerido e funcional. Fallbacks indicam exatamente o backend efetivo e as garantias reduzidas.

## Fases de implementação

1. **Contrato Rust:** criar tipos, capabilities, matriz semântica e suite comum; seleções públicas devem corresponder apenas aos seis backends concretos desta spec, além de capabilities adicionais especificadas separadamente. Doubles em memória ficam restritos aos testes.
2. **SQL:** implementar SQLite e PostgreSQL com a mesma base funcional; especializações só depois e com motivo de incompatibilidade.
3. **Vetorial:** implementar LanceDB e Qdrant com a mesma base funcional (métrica e score alinhados, filtros, índices, quantização, busca híbrida); especializações só depois e com motivo de incompatibilidade.
4. **KV/mensageria:** implementar Redis e NATS JetStream com a mesma base funcional (TTL, revisão, ACK, redelivery, retenção, DLQ); semânticas distintas só quando a incompatibilidade for confirmada e registrada.
5. **Distribuição e adoção:** cada capability pública inclui bindings Python e TypeScript no mesmo PR. Preparar publicação e adotar de forma reversível, começando pelo GH Bot TypeScript e seguindo posteriormente com o backend Python do Vectora.
6. **Migração de dados:** por entidade/capability, com métricas de integridade e rollback aprovados antes da troca de padrão.

A ordem pode mudar conforme dependências reais, mas não remove os gates de contrato, conformidade e recuperação.

## Critérios de aceite

- Todo adapter declara capabilities e passa pela suíte comum e por casos próprios.
- Toda capability presente em um lado de um par e viável no outro está implementada nos dois e passa pela mesma suíte de conformidade; cada diferença restante tem motivo de incompatibilidade registrado.
- Testes reais de serviços cobrem restart/reconnect, timeout, cancelamento, concorrência, idempotência e ciclo de vida; mocks não substituem esses testes.
- SQL cobre transactions, migrations, lock/contention, conflicts, rollback, paginação e diferenças de tipos.
- LanceDB e Qdrant aceitam vetores com 1 a 65536 componentes finitos na gravação e na busca. O adapter valida esse intervalo antes de acessar o backend. Uma consulta com dimensão diferente da coleção existente retorna erro de entrada inválida. Buscar em coleção ausente retorna erro de storage e não a cria.
- Vector stores cobrem IDs, upsert/delete, filtros, dimensões, ranking, score, ordenação, coleção ausente e erro de indexação.
- Redis/NATS cobrem TTL/retention, ack/redelivery, duplicate event, replay, disconnect, shutdown e degradação.
- Contratos de memória/Context Planner não ultrapassam tenant/escopo autorizado e preservam origem, confiança e motivo.
- Migração demonstra contagens, hashes, divergências, estado final e rollback sem dual-write.
- Nenhum fallback disfarça menor durabilidade, garantias ausentes ou conteúdo RAG incompleto.
- Benchmarks registram SHA, adapter/versão, hardware, dados e configuração; não generalizam para backends/cargas não medidos.
