# Especificações da Vectora Engine

## Propósito e maturidade

A Engine oferece contratos reutilizáveis para produtos que precisam chamar modelos, coordenar tools e persistir partes do estado de execução. O núcleo comum é Rust; os bindings Python e TypeScript/Node encaminham operações para esse núcleo. Cada consumidor continua responsável pela identidade de produto, experiência, credenciais, autorização confiável e execução dos seus adapters.

Este documento reúne contratos, requisitos e limites por domínio. “Implementado” significa que há uma operação ou contrato no código; não significa que o produto consumidor adotou a capacidade, que todos os caminhos têm conformidade completa ou que serviços remotos foram exercitados. “Experimental” indica que o contrato pode mudar. “Proposto” identifica requisitos ainda não implementados. Snapshot datado ou fixture offline não deve ser interpretado como estado remoto atual.

## Princípios comuns

- Protocolos e operações, não nomes comerciais, são a unidade de suporte. Um endpoint compatível não garante que todos os modelos e gateways aceitem os mesmos recursos.
- O host fornece contexto confiável, credenciais, política de produto, adapters de efeitos externos e armazenamento de mídia. Dados do modelo, usuário, memória e web são entrada não confiável e nunca elevam privilégio.
- A Engine valida contratos e coordena estados; o host autentica emissores e aprovadores, executa chamadas externas e reconcilia resultados cujo efeito seja incerto.
- IDs, eventos e snapshots versionados precisam de correlação explícita, limites, erros tipados, cancelamento e política de compatibilidade.
- Retry, replay e fallback não podem duplicar efeitos nem reapresentar saída parcial como se fosse uma única geração.
- Requests persistíveis não carregam segredos ou bytes efêmeros. Logs e erros redigem credenciais, conteúdo remoto e dados sensíveis.
- A presença de um binding não prova paridade integral. Todos os bindings devem preservar a semântica do núcleo e compartilhar fixtures onde o contrato for comum.

## Runtime e execução de agentes

### Fronteira entre Engine e host

A Engine define contratos para runs, turns, steps, tool calls, approvals, artifacts, evidence, usage e eventos terminais. O host autentica pessoas e serviços, emite identidade/contexto, escolhe ferramentas e providers, fornece os adapters que executam efeitos, decide regras de negócio e apresenta UX. A Engine não é, por si só, um servidor de agentes completo nem um orquestrador multiagente operacional.

O modelo propõe ações. A Engine prepara e valida dispatch contra contratos e contexto fornecido pelo host. Ausência de capability, decisão ambígua ou estado inválido deve negar a execução. Um texto de modelo, resultado de busca ou dado recuperado não pode afirmar que uma ação foi autorizada, aprovada ou concluída.

### Identidade e grants

`HostIdentityContext` v1 identifica issuer e subject, além da configuração do consumidor por ID, revisão e digest. `CapabilityGrant` liga capability, scope, digest de policy e validade. O validador rejeita campos desconhecidos, duplicatas e grants acima do limite de 1024, e verifica formato, validade, scope e digest. Isso não autentica o issuer, não implementa revogação e não concede acesso externo: o host autentica o contexto e impede seu uso após revogação.

`authorize_tool_dispatch_with_identity` correlaciona subject com actor do run, scope com o run e policy digest com o contexto. O host deve chamar a validação imediatamente antes do efeito, porque a Engine não observa mudanças de autorização posteriores.

### Lifecycle de run

`RunLifecycle` valida transições, sequência e repetição idempotente. O conjunto de estados cobre planejamento, execução, espera por aprovação/provider, execução de tool, verificação, conclusão, degradação, falha, cancelamento e necessidade de recuperação. Identidade de run pode incluir thread, turn, escopo, provider/model e capacidades declaradas pelo consumidor; validar formato não autentica nem autoriza esses valores.

O contrato em memória não persiste nem reserva IDs. `SqliteRunLifecycleStore` fornece admissão idempotente por scope/thread/turn, eventos de admissão e checkpoint inicial na mesma transação, transições ordenadas por compare-and-set, leitura do último checkpoint e cancelamento durável. `operation_id` torna repetição idempotente; chave reutilizada com conteúdo distinto ou snapshot obsoleto resulta em conflito. SQLite é o adapter disponível para este contrato. A store não executa tools, interrompe tarefas do host, autentica actor, coordena o loop inteiro ou reconcilia efeitos externos.

### Contratos e dispatch de tools

`ToolContract` versiona nome e schema, capability requerida, timeout, classe de efeito e idempotência declarada pelo adapter; `output_schema` pode validar partes de resultado. Schemas de entrada são objetos limitados a 256 KiB e compilados sem resolução remota. Argumentos e chamadas do modelo são validados integralmente; chamadas inválidas ou não autorizadas geram decisões tipadas de negação sem expor valores sensíveis.

`prepare_tool_dispatch` é uma primitiva: ordena invocações, pode permitir concorrência apenas para lotes somente de leitura e prepara as definições expostas ao provider. Não executa adapters, impõe timeout/cancelamento, faz RBAC, persiste resultados ou garante exactly-once. O host executa a decisão, impõe limites, revalida policy imediatamente antes do efeito e registra/reconcilia o resultado. Chaves determinísticas de idempotência ajudam somente se o adapter remoto as suportar.

### Policy e aprovação

`PolicySnapshot` é imutável, versionado e vinculado ao run, thread, turn, actor, scope e digest/revisão da policy. Ele pode restringir tools/capabilities, registrar proveniência de conteúdo não confiável, escolher estratégia de aprovação e expirar. Snapshot expirado, malformado ou de outro contexto interrompe a avaliação. Os modos genéricos de aprovação incluem exigir aprovação para todo efeito externo, somente para efeitos destrutivos ou confiar em capabilities emitidas pelo consumidor; o padrão é o modo mais restritivo.

`authorize_tool_dispatch` valida completion e schemas antes de aplicar policy. Aprovação é vinculada ao digest do run/thread/turn/call, ferramenta, argumentos normalizados, capability, efeito, versão do schema, scope e policy digest. Alterar argumentos ou policy invalida a aprovação. Enquanto qualquer chamada exigir aprovação, o lote inteiro fica retido; após obter recibo, o consumidor reavalia a mesma completion.

`SqliteToolPolicyStore` persiste snapshots, avaliações, pedidos e recibos no ledger/checkpoint antes de devolvê-los. Operações têm `operation_id`; estado tem limite de 512 KiB; estado obsoleto, binding conflitante, digest/revisão reaproveitados com conteúdo diferente e recibos incompatíveis são rejeitados. O host autentica o aprovador e o recibo, recarrega estado após restart e reavalia policy. O store não autentica o host, não cria assinatura criptográfica, não executa tools, não fornece sandbox e não torna efeitos exactly-once.

### Loop modelo/tool

`ModelToolLoopState` é um snapshot serializável, versão 3; não é um provider, executor ou fronteira de segurança. O host chama o provider, monta a resposta, aplica policy, executa adapters e persiste cada transição. O coordenador valida run/turn, ordem, chamadas pendentes e resultados correlacionados. Resultados podem chegar fora de ordem, mas voltam ao modelo na ordem original. Respostas repetidas, desconhecidas, incompatíveis ou acima dos limites são rejeitadas.

Os limites padrão são 50 rodadas do modelo, 128 tool calls, 1 MiB por resultado e 4 MiB por lote; limites de bytes podem ser configurados até 16 MiB. `ToolResult` v2 contém `parts` de texto e referências de imagem. Negações viram resultados `denied`/`not_applied` com código estável. Raciocínio do provider não entra no snapshot nem nos eventos de coordenação.

Efeito externo de resultado `unknown` exige `recovery_required`. Após restart, chamadas sem resultado não são reenviadas automaticamente; o host autentica o reconciliador e confirma o efeito no adapter. Cancelamento do loop e cancelamento de stream/provider são distintos: ao cancelar com tools pendentes, o host interrompe tasks e fornece um resultado conhecido para cada chamada. O estado terminal não prova que o processo remoto parou. Snapshots v1/v2 e resultados v1 não são convertidos para os contratos atuais.

`SqliteModelToolLoopStore` grava evento e snapshot na mesma transação antes de devolver a ação; `operation_id` permite replay idempotente, e a sequência rejeita gravação de estado antigo. Recovery persiste `recovery_required`; reconciliação grava efeito conhecido. O store SQLite não torna atômico o efeito externo com o ledger, não oferece exactly-once e não tem adapter PostgreSQL equivalente.

### Verificação e gates

`VerificationReport` registra run, timestamp fornecido pelo host e checks com status `passed`, `failed`, `infra_error` ou `not_run`. Evidência referencia artifact opaco, origem, digest opcional, declaração de redação e expiração; conteúdo do artifact não é enviado à Engine. `EvidenceDispositionPolicy` marca checks obrigatórios, validade exigida de evidência e destino para falha ou resultado inconclusivo.

A precedência é determinística: falha obrigatória prevalece; sem ela, erro de infraestrutura; em seguida, check não executado; depois, evidência obrigatória ausente/expirada. Só checks obrigatórios aprovados com evidência vigente produzem `passed`. Status de verificação e veredito do gate são campos distintos. A avaliação pura não executa checks, valida o conteúdo dos artifacts, autentica o host nem prova que a declaração de redação é verdadeira.

Stores SQLite de lifecycle e loop persistem report e avaliação em operações separadas, correlacionadas por run. A verificação do loop requer fase `completed`; ela não encerra lifecycle. O lifecycle pode persistir um novo report quando a execução inconclusiva é retomada. A store do loop aceita um registro imutável por loop. Evidência registrada não substitui execução/autenticação dos checks pelo consumidor.

### Conversas, turns e eventos

Conversation/session representa uma sequência lógica sob scope confiável; turn é uma unidade idempotente de entrada/execução; run agrega steps, tools, aprovações e evidências; event é um fato versionado; projection é uma visão reconstruível; channel adapter traduz IDs/eventos do produto consumidor.

`ConversationEvent` v1 inclui versão, `event_id`, conversation ID, IDs de turn/run/step quando aplicáveis, sequência positiva, timestamp, source e payload tipado. A validação exige correlação por tipo, rejeita versão desconhecida e IDs vazios. `MessageDelta` contém somente texto destinado ao consumidor; raciocínio interno bruto não é evento. O log SQLite de conversa sequencia eventos, deduplica por ID e oferece leitura paginada por cursor; lifecycle é espelhado idempotentemente com um terminal por run.

Isso não equivale a um contrato completo de Conversation/Session. Admission genérica de turns, replay de stream após reconnect, adapters de canais, projeção de timeline e cancelamento de assinante têm contratos próprios ainda incompletos. Sem essas operações, não se promete retomada integral de conversa ou entrega de notificações.

Eventos terminais são autoritativos e não podem ser inferidos pelo texto do modelo. Eventos atrasados não reabrem turn terminal. Streaming é independente de SSE, WebSocket, IPC ou webhook; replay precisa de cursor válido, ordem, deduplicação e política explícita de gaps. Cancelar uma assinatura não cancela um run. O consumidor autentica scope de leitura, define retenção e mapeia as entidades da sua plataforma. A Engine não fornece composer, UI, notificações nem garantias de entrega de canal.

### Montagem de turno

`TurnAccumulator` monta eventos versionados de chat em uma resposta única: concatena texto em ordem, agrupa tool calls por índice, preserva IDs/nome, cria ID determinístico derivado do turn quando ausente, ordena chamadas e associa último usage/model selecionado. Argumentos inválidos permanecem explicitamente inválidos. Exige `completed`, rejeita eventos posteriores, troca de modelo após saída visível, fragmentos conflitantes e IDs duplicados; aplica limites de texto, chamadas e argumentos. Raciocínio bruto é descartado.

O acumulador não executa, autoriza ou persiste tools/events. A API Rust é incremental; chamadas atuais nos bindings montam a partir de sequências coletadas. O consumidor redige argumentos/resultados antes de persistir.

## Chat e providers

### Contrato comum OpenAI-compatible

O contrato de chat v1 recebe modelo, mensagens, opções, tools e extensões específicas do endpoint. Conteúdo de mensagem é texto ou blocos discriminados de texto e imagem. Tool calls são dados de saída, nunca executados pelo cliente. Argumentos malformados são preservados como `invalid_json`.

Extensões são mescladas no nível superior do request de wire, mas campos reservados pelo contrato ou adapter não podem ser sobrescritos. Campos opcionais ausentes permanecem ausentes. Nome de modelo/tool não pode ser vazio, `max_tokens` deve ser positivo e temperatura deve ser finita e não negativa. O contrato interno não é enviado no payload do provider.

Eventos de stream incluem deltas de texto, reasoning, fragmentos de tool call, usage e conclusão, todos versionados. Fragmentos são acumulados por índice. `completed` ocorre uma vez, inclusive em EOF sem marcador terminal; `[DONE]` não duplica a conclusão. Backpressure é aplicado e descartar o stream cancela a leitura HTTP. Reasoning permanece separado do texto visível; usage pode incluir custo quando fornecido.

Erros tipados distinguem configuração/versão, autenticação, quota, rate limit, rejeição, erro de servidor, conexão, timeout, limite, resposta inválida, protocolo e cancelamento. Corpo remoto, chave, query/fragmento e headers secretos não aparecem em erros/logs. Retry ocorre apenas para falha de conexão antes de resposta; timeout, erro HTTP ou falha após início do stream não reiniciam a geração. O cliente não escolhe fallback ou provider.

### Protocolos e perfis de chat

- **OpenAI Chat Completions:** endpoint configurável com prefixo de path preservado, bearer opcional e headers não reservados. OpenAI, OpenRouter e gateways compatíveis são perfis separados quando há evidência. Perfil compatível não é promessa para todos os serviços.
- **OpenAI Responses:** protocolo independente, com input, itens de function call/result e eventos semânticos. Histórico portátil é enviado sem depender de `previous_response_id`; `store: false` é o padrão de privacidade com override explícito. Suporte inclui texto, imagem de entrada, function calling, reasoning/usage quando presentes e eventos mapeáveis. Áudio aceita WAV/MP3 como input efêmero. Built-in tools, vídeo e geração de imagem não fazem parte desse adapter.
- **OpenRouter:** perfil Chat Completions com endpoint padrão próprio, bearer, attribution headers opcionais e extensões por request para routing. Não implica preço, disponibilidade, privacidade ou capacidade de um modelo. Responses não é inferido desse perfil.
- **Anthropic Messages:** sistema é enviado em `system`, imagens em formatos URL/base64 do protocolo, tool results em mensagens de usuário. Streaming distingue texto e tool call; usage cumulativo e finish reasons são normalizados.
- **Google Gemini:** sistema vai para `systemInstruction`, assistant vira `model`, tool result vira `functionResponse`; schema de tools é convertido para a forma aceita. `safetySettings` requer decisão explícita do consumidor. Eventos SSE carregam response completo, chamadas funcionais e usage cumulativo.
- **Cohere Chat v2:** endpoint `/chat`, tool plan preservado, resultados de tools convertidos para blocos document; índices explícitos de stream são respeitados ou atribuídos de modo estável por ID.
- **Ollama:** API nativa `/api/chat` com JSON/NDJSON e opções próprias; imagens inline são suportadas por essa rota, URLs remotas não. Seu endpoint OpenAI-compatible é perfil separado e subconjunto próprio.
- **llama-server:** perfil para a versão HTTP declarada, com chat, discovery e APIs próprias. Não se compila nem incorpora o runtime C/C++ na Engine.
- **Laya standalone:** cliente de health e Decision Model SystemOne do runtime Laya. `model` pode ser omitido para roteamento do serviço; checkpoints Laya não são nomes de API. Laya e llama-server podem implementar SystemOne, mas são runtimes e adapters diferentes.

### Fallback

Fallback é opt-in e usa lista ordenada que o consumidor configurou/autorizou. A Engine valida `provider:model`, remove IDs repetidos e candidatos do mesmo provider inicial conforme o contrato, e muda apenas o campo model da mesma requisição. Quota, rate limit, conexão, timeout, indisponibilidade temporária reconhecida e incompatibilidades explícitas de tool-plan/mídia são elegíveis; autenticação, configuração, protocolo, cancelamento e demais erros permanentes propagam.

No stream, `model_switched` só pode ocorrer antes de qualquer evento do provider. Depois de saída, usage ou conclusão observável, a falha é propagada e não se repete nem concatena resposta parcial. Se todos os candidatos elegíveis falharem, retorna erro tipado com último candidato; incompatibilidade multimodal preserva seu erro. Os bindings partilham o mesmo núcleo. Fallback de embeddings/rerank segue política própria e mais restrita: somente quota/rate limit; uma página parcial já cobrada pode levar a nova execução inteira e não deve ser persistida parcialmente.

## Operações LLM

### Embeddings

Entrada inclui modelo, textos não vazios, tipo lógico `document`/`query` e dimensão opcional. A resposta mantém ordem, dimensão e usage/custo quando fornecido. Lote vazio não faz HTTP. Quantidade, vetor vazio, dimensão inconsistente, índice duplicado/ausente, valor não finito ou formato inválido geram erro tipado.

Perfis descritos incluem Cohere Embed v2, Voyage, OpenRouter, Ollama e llama-server. Cada protocolo declara se oferece tipo query/documento, dimensões, truncamento e índices; não se atribui ao adapter opção que o endpoint não aceita. O adapter calcula vetor, mas não grava em vector store, escolhe coleção ou decide reindexação.

### Rerank

Entrada contém modelo, consulta, documentos e `top_n` opcional; resposta traz índice no array original e score bruto na ordem do provider, podendo ser subconjunto. Índices inválidos ou repetidos falham. Lista vazia não faz rede; resposta vazia não é silenciosamente transformada em ordem original. Perfis incluem Cohere, Voyage, OpenRouter e llama-server; opções e formatos permanecem específicos por protocolo.

### Geração de imagem

`ImageGenerationRequest/Response` é operação separada de chat e visão. Perfis implementados incluem OpenAI Images, OpenAI-compatible configurável e OpenRouter. Saídas PNG/JPEG/WebP são conferidas pela assinatura, MIME, base64, tamanho e ausência de conteúdo vazio. O padrão retorna bytes efêmeros com MIME, tamanho e SHA-256; opção pode escrever via `MediaStore` e devolver `MediaRef`. URL remota não é baixada automaticamente. Não há retry, streaming, edição/inpainting ou geração de vídeo nesse contrato.

### Transcrição e fala

O cliente de transcrição batch OpenAI-compatible recebe asset pelo mapa efêmero, verifica digest/MIME/orçamento e respeita teto de 25 MiB do provider. Formatos de saída incluem JSON, verbose/diarized JSON, texto, SRT e VTT, com intervalos validados. Não há retry automático quando o resultado remoto é incerto.

llama-server oferece speech em `/v1/audio/speech` e `/tts`, com WAV/PCM, formatos/sample rates dependentes do endpoint/modelo e chunks limitados no stream; não se presume MP3, voz ou 24 kHz. `speaker_ref_b64` é efêmero. Sessão realtime WebSocket tem lifecycle próprio, PCM16 mono em chunks base64, eventos tipados e cancelamento. Não deve ser confundida com batch STT.

## Mídia e requests efêmeros

`ContentPart` representa texto, imagem, áudio, vídeo, documento e arquivo por referência. `MediaRef` contém ID opaco, SHA-256, MIME detectado, tamanho original e nome; nome é dado, nunca caminho. Bytes inline pertencem apenas ao envelope efêmero, não a histórico, ledger ou checkpoint. O host autoriza acesso e fornece `asset_id → bytes`; a Engine não baixa URLs nem abre paths.

`PersistableChatRequest` rejeita bytes inline e data URLs ao serializar/deserializar. `EphemeralChatRequest` v1 aceita payload de envio, valida limite global/configurado, assinatura dos bytes e compatibilidade de MIME antes de chamar provider. Há preparação manual, contexto por chamada e contexto padrão no client; o contexto explícito prevalece. Limite padrão é 20 MiB por asset; teto agregado opcional limita bytes/partes por envio e combina todas as mensagens do turno e resultados de tools. Excedentes do asset map viram referência sem leitura; bytes inline excedendo o teto falham antes da rede.

Assinatura dos bytes prevalece sobre MIME/extensão declarados. Tipos conhecidos incluem imagem, áudio, vídeo, PDF/documentos Office/ODF, texto e arquivo genérico. Digest ausente/divergente ou asset indisponível vira nota textual e decisão observável; mídia que não corresponde à modalidade é rebaixada para referência/texto. Só o turno atual é reidratado por padrão. Conteúdo derivado e recuperado é não confiável.

O provider/modelo pode declarar `vision`, `pdf`, `audio_input`, `video_input` e `tool_result_images` como suportado, não suportado ou desconhecido. Precedência: override do consumidor, metadata específica, perfil genérico e default desconhecido. Desconhecido é fechado para envio nativo. Imagem/previews derivados só são usados se fornecidos pelo consumer; a Engine não executa OCR, STT local, renderiza PDF nem extrai frames.

Por parte, roteamento escolhe `native`, imagem derivada, texto ou referência. Resultado de tool v2 contém partes ordenadas de texto e referência de imagem; binário nunca é serializado. Adaptadores convertem imagem de tool conforme suporte declarado; sem capability, usam referência textual. Se provider rejeitar mídia por incompatibilidade reconhecida antes de entregar stream, a Engine pode rebaixar para forma textual e repetir uma vez no mesmo modelo. Nenhum erro após saída parcial reabre a chamada.

## Storage, ledger e messaging

### Limites de domínio

A Engine define adapters genéricos para SQL, vector store, KV, pub/sub e filas, além de estado técnico de runtime. Contas, autenticação, RBAC, billing, workspaces, entidades de negócio, origem/permissão dos documentos e política de retenção pertencem ao consumidor. Configuração, credenciais, backups e operação dos serviços remotos também pertencem ao operador/consumer.

Cinco pares de backends têm contrato comum: SQLite/PostgreSQL; LanceDB/Qdrant; Redis/NATS JetStream KV; Redis Streams/NATS JetStream; Redis Pub/Sub/NATS Core. A base é o maior conjunto de semânticas viáveis nos dois lados, com mesmo comportamento observável e suite de conformidade. Lacuna viável é trabalho incompleto, não especialização. Especialização só é exposta após a base e exige incompatibilidade técnica verificada e registrada; recurso não suportado gera erro tipado, não aproximação silenciosa.

### Ledger SQL e recuperação

SQLite é autoridade local obrigatória para ledger e estado crítico de continuidade/recuperação. Events append-only, checkpoints, cursores e referências a artifacts são distintos. Payload grande fica fora do ledger, referenciado por digest, tamanho, classificação e política de expiração/acesso. Evento e checkpoint podem ser gravados atomicamente no SQLite; snapshots têm versão e checkpoint incompatível falha explicitamente.

`ResilientLedger` pode projetar SQLite → PostgreSQL usando outbox local; a gravação local e outbox compartilham transação. Flush é limitado e retomável; rebuild/verify da projeção é idempotente e exige writers pausados para comparação consistente. PostgreSQL não é autoridade do append nem substitui as stores SQLite de lifecycle/loop/policy. Backup PostgreSQL é tarefa do operador; SQLite pode reconstruir projeção. A gravação de efeito remoto e ledger não é atômica: registre intenção antes do efeito e resultado depois; interrupção entre ambos exige reconciliação. Não há exactly-once global.

### Vetores

LanceDB e Qdrant têm contrato de coleção, upsert/delete idempotente, busca de cosseno e filtros. Score comum é similaridade `[-1, 1]`, maior é mais próximo; filtros escalares portáveis são aplicados antes de top-k. Caminhos de metadata têm sintaxe limitada; valores array não participam do filtro. Vetores precisam conter 1–65536 valores finitos; dimensão diferente ou coleção ausente gera erro, sem criação implícita.

Índices ANN configuráveis, quantização e busca lexical/híbrida não são presumidos apenas porque backend upstream oferece builder/recurso. Coleções LanceDB com schema anterior de metadata podem requerer recriação; migração automática não é presumida. Configuração de indexação, payload e health precisa de semântica comum antes de alegar equivalência.

### KV

Redis e JetStream KV oferecem get/put/delete, TTL, revisão/CAS, incremento, prefix listing e watch, conforme capabilities do adapter. Chaves JetStream seguem alfabeto e segmentos restritos; Redis pode permitir conjunto mais amplo. CAS retorna falso se valor expirou, foi removido ou mudou. Incremento opera sobre inteiros exatos seguros de JavaScript; overflow ou tipo inválido não altera a chave. TTL informado substitui anterior; ausência grava sem TTL. Contenção excessiva resulta em conflito, e falha remota de resultado desconhecido não é repetida automaticamente.

Listagem aceita prefixo literal e limite 1–1000, ordena por bytes e não promete snapshot durante escrita concorrente. Watch é aviso futuro para invalidação, sem snapshot, cursor persistente ou replay. Redis requer keyspace notifications e permissões; expiração conta como remoção. NATS TTL por chave depende de versão/configuração compatível do servidor.

### Filas e pub/sub

Redis Streams e JetStream oferecem enqueue idempotente dentro da janela, receive, ACK/NACK, redelivery limitada, DLQ e replay somente leitura por cursor. Defaults descritos incluem retenção de 100000 mensagens, cinco tentativas, visibilidade de 30 segundos e deduplicação de 120 segundos; consumers confirmam `QueueConfig`. Chave de idempotência é restrita a ASCII alfanumérico, `_` e `-`; primeira carga permanece durante a janela. Replay usa cursor versionado por backend/namespace/posição, não cria nem avança grupo de consumo, e pode observar mensagens publicadas entre páginas. Cursor removido por retenção expira explicitamente.

A transferência para DLQ pode ter semântica diferente: Redis pode combinar DLQ e ACK de origem atomicamente; NATS pode duplicar se publicação ocorrer e ACK se perder. Shutdown gracioso e redrive atômico não devem ser presumidos. Retenção é finita e mensagens pendentes antigas também podem ser descartadas quando o limite é atingido.

Redis Pub/Sub e NATS Core são efêmeros. Publicação sem subscriber pode perder mensagem; não existe durabilidade ou replay. Padrões usam segmentos por ponto: `*` casa um segmento e `>` final casa um ou mais. Redis pode casar mais amplamente, por isso adapter filtra canais recebidos. Watch/pubsub não promete reconexão automática.

### Memória, contexto e jobs

APIs de memória, Context Planner, compactação de contexto, indexação documental e RAG não decorrem da existência de storage vetorial. Quando definidas, devem manter provenance, origem, versão, scope, confiança e data; seleção deve respeitar escopo autorizado, relevância, recência e orçamento e justificar escolhas. Compactação preserva pares relacionados de tool call/result, approval/decision e falha pendente. Recuperado é conteúdo não confiável.

Jobs longos distinguem-se do loop interativo e têm task ID idempotente, versão/tipo, owner/scope, deadline, retry, cancelamento, estado e vínculo opcional com run. Store durável é autoridade; fila pode ser transporte/projeção. Fallbacks devem deixar visível backend efetivo e garantias reduzidas.

### Graph store

FalkorDB é capability independente de property graph; não substitui SQL, vector, KV ou ledger. O contrato combina operações portáveis tipadas de nós/relações/traversal com extensão explícita de Cypher FalkorDB parametrizada. Query nunca interpola parâmetros; nome do grafo é validado; autenticação/TLS, timeout, limites de linhas/bytes, erros, redaction e suporte nos bindings são explícitos.

Defaults contratados incluem connect/query timeout de 10 s, response timeout de 30 s, até 1000 linhas e 4 MiB de resultado. Cancelar a future encerra espera local, mas não garante cancelamento no servidor; timeout remoto e deadline local são sinais distintos. Não há promessa de compatibilidade total com Neo4j: FalkorDB usa subconjunto/extensões OpenCypher por protocolo Redis. Persistência/backup dependem do deployment. Ingestão de corpus, entity extraction, GraphRAG SDK, visualização e regras de produto pertencem ao consumer.

## CLI `engine-cli`

A CLI é consumidor de referência do crate, não um runtime paralelo. Configuração JSON local suporta variável/caminho explícito e diretório XDG; comandos incluem `init`, `show`, `validate`, `set` e `setup`. Segredos ficam em arquivo separado de permissão restrita no Unix; variável exportada tem precedência. O wizard configura endpoints/protocolos conhecidos sem gravar chave no JSON.

Chat interativo usa o cliente da Engine e um loop ReAct limitado à ferramenta local `calculator`, com número de chamadas limitado a 32. `decide` chama o contrato tipado Decision Model e não o transforma em chat. Laya e llama-server permanecem backends distintos. A CLI não oferece execução arbitrária de shell, MCP, filesystem tools, histórico de conversa persistido, gestão de servidor/checkpoint ou TUI complexa. Servidores são operados externamente. Erros não expõem segredo, corpo HTTP ou configuração sensível.

## Conformidade e critérios gerais

- Fixtures locais determinísticas cobrem validação, serialização, ordem, erro, cancelamento, limites, redaction e comportamento de stream sem credenciais externas.
- Os bindings exercitam os mesmos vetores de entrada/saída do core; diferenças específicas de runtime têm testes próprios.
- Testes de adapter contra serviços reais são distintos de fixtures e devem registrar versões/configuração efetivamente usadas. Teste que não executa por ausência de endpoint não conta como validação real.
- Retry/fallback só é permitido antes de resposta observável e quando a classe de erro é explicitamente elegível.
- Integração de storage cobre concorrência, restart, idempotência, retenção, reconexão, timeout, cancelamento, replay e recovery, conforme o adapter.
- Compatibilidade entre contratos é versionada. Quebra de snapshot ou payload deve falhar explicitamente, sem conversão silenciosa.
- Benchmarks identificam revisão, hardware, workload, adapter e configuração; não generalizam para serviços/modelos não medidos.
- Nenhum status de run, resposta textual ou declaração do host substitui evidência de verificação apropriada ao consumidor.

O contrato detalhado de mídia está em [specs/media.md](specs/media.md).
