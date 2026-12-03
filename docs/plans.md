# Planos da Vectora Engine

## Objetivo

Este documento reúne a direção planejada para evoluir a Engine por capabilities. Os planos descrevem intenção, dependências, critérios de saída e adoção; não provam implementação. Estado de código, serviços e entregas deve ser conferido na revisão de trabalho correspondente.

A Engine mantém um núcleo Rust compartilhado pelos bindings Python e TypeScript/Node. O consumidor continua responsável por UX, identidade de produto, autenticação, credenciais, policy de negócio e adapters de efeitos externos. A evolução deve ser incremental, reversível e guiada por contratos e evidências.

## Princípios para todo o roadmap

1. Implementar semântica comum no core Rust; bindings encaminham e demonstram comportamento equivalente por fixtures.
2. Não transformar requisitos de produto em dependências do runtime. Hosts autenticam, autorizam, operam serviços e executam adapters.
3. Fail closed para efeitos externos, redigir segredos e tratar conteúdo de modelo/recuperação como não confiável.
4. Versionar contratos e migrations. Repetição idempotente deve ser explícita; falhas com efeito remoto incerto exigem reconciliação, nunca retry cego.
5. Em pares de backends, fechar primeiro a base de semânticas que ambos suportam. Diferença só é especialização quando incompatibilidade técnica estiver demonstrada.
6. Não alegar paridade, estabilidade, segurança, performance ou prontidão com base na existência de tipos ou fixtures offline. Identificar commit, configuração, ambiente e execução para cada evidência.
7. Separar evolução da Engine da migração dos consumidores. Adotar capability a capability, com fallback e rollback e sem duplicar efeitos externos.

## Fronteiras e escopo de produto

A direção de longo prazo é uma Engine reutilizável que permita a hosts executar fluxos agênticos com providers, tools, eventos, storage, memória e avaliação compartilhados. Isso não torna todas essas áreas prontas nem define uma release estável. Contas, billing, UI, workbenches, identidade de produto, credenciais, catálogo de modelos, webhooks e regras de plataforma permanecem nos consumidores.

A expansão proposta do harness inclui contexto confiável, dispatch com policy, execução controlada por adapters, recuperação durável, tools reutilizáveis, sandbox reportável, planos, memória com proveniência, subagentes limitados e navegação com proteção SSRF. Esses itens precisam de contratos e evidência antes de serem tratados como entregues. Não há autorização implícita para migrar um produto inteiro nem para duplicar um runtime em outro binding.

## Dependências e sequência sugerida

### 1. Contratos, fixtures e gates

- Identificar consumidores e definir schemas, erros, ownership, timeout, cancelamento, retry, concorrência, durabilidade, redaction e observabilidade.
- Criar fixtures determinísticas comuns e declarar capacidades por operação, protocolo e backend.
- Definir matriz de instalação/publicação e compatibilidade antes de promover pacote a estável.

### 2. Inferência e mídia

- Completar cobertura de chat, streaming, providers nativos, Responses e fallback; manter o fallback antes da primeira saída observável.
- Manter Decision Model distinto de chat e dar contratos independentes a embeddings, rerank, geração de imagem, STT, TTS e realtime.
- Fechar matriz provider × operação × modalidade, catálogo confiável por modelo e limites. Integração paga ou remota permanece opt-in.
- Continuar requests persistíveis sem bytes e requests efêmeros com asset map, integridade e limites agregados. Conversões de arquivos permanecem no consumer.

### 3. Storage e ledger

- Preservar SQLite como autoridade local do ledger e dos estados críticos; manter projeção PostgreSQL retomável, verificável e reconstruível.
- Fechar comportamento comum por par: SQLite/PostgreSQL; LanceDB/Qdrant; Redis/NATS KV; Redis Streams/JetStream; Redis Pub/Sub/NATS Core.
- Prioridades identificadas incluem SQL genérico tipado, health/readiness, capabilities estruturadas, filtros/índices vetoriais comuns, quantização e busca lexical/híbrida, shutdown de filas, redrive atômico, reconexão observável e restore operacional.
- Manter FalkorDB como capability graph adicional, independente dos demais pares; não inferir equivalência por usar protocolo Redis.

### 4. Eventos, conversas e replay

- Evoluir envelope e log durável para admission de turnos, history/projection, retenção e cursor expirado.
- Definir política de saturação/concurrency por conversa e o significado dos estados queued, blocked e rejected.
- Implementar subscriber com backpressure/coalescência e cancelamento de assinatura distinto do cancelamento de run.
- Referenciar artifacts grandes fora do ledger, com digest, tamanho, expiração e controle de acesso.

### 5. Runtime e recuperação

- Ligar lifecycle, loop e policy de forma que toda transição necessária seja persistida antes de efeito.
- Completar budgets de tempo/tokens/custo/contexto, output schema, dry-run, hooks e Plan Mode conforme consumidores concretos.
- Aplicar e revalidar grants imediatamente antes do adapter; host autentica issuer/aprovador e confirma revogação.
- Desenvolver ferramentas portáveis de filesystem, Git e shell somente com capabilities de escopo, broker de sandbox e evidência de isolamento efetivo.
- Fazer recuperação após restart distinguir aplicado, não aplicado e desconhecido. Resultado desconhecido exige fonte de verdade do adapter.

### 6. Memória, contexto e RAG

- Criar contratos para memória, documentos, chunks, provenance, versão, escopo, confiança, sensibilidade, validade e remoção.
- Implementar Context Planner determinístico por escopo, relevância, recência e orçamento, com razão de seleção.
- Preservar pares relacionados de histórico ao compactar; tornar indexação parcial visível.
- Habilitar estratégias lexical, vetorial, híbrida, reranker e query expansion de forma opt-in, com qualidade/custo/latência medidos.

### 7. Adoção e release

- Validar primeiro com consumidores reais em fluxos reversíveis; usar o GH Bot e depois a Vectora somente quando cada capability estiver pronta.
- Não fazer shadow mode que duplique efeitos externos. Não migrar dados sem contagem, hashes, plano de divergência e rollback.
- Publicar crate e bindings com versões, plataformas, licença, SBOM e workflow de release explícitos. A versão dos manifests não significa automaticamente publicação ou estabilidade.
- Medir por SHA, hardware, dados e configuração. Não extrapolar de uma carga/modelo/serviço.

### 8. Trabalho transversal de longo prazo

Orquestração durável e jobs com scheduler/leases, extensibilidade segura por plugins/skills/hooks, operação multi-réplica, bindings adicionais, política de licença, i18n/acessibilidade e governança de depreciação são áreas de roadmap. Devem entrar na sequência quando houver consumidor, contrato, decisão arquitetural e critérios verificáveis; não são garantias implícitas da Engine.

## Planos por capability

### Inferência Rust e bindings

Construir APIs tipadas reutilizáveis para chat, streaming, providers e operações LLM sem duplicar protocolo nos bindings. A matriz precisa distinguir protocolo e operação, cobrir erros, timeout, cancelamento, limites, redaction e fallback e registrar quais serviços reais foram exercitados. Um perfil nominal exige fixtures que confirmem diferenças materiais; nomes como OpenAI-compatible ou provider não garantem todas as rotas.

### Harness agêntico

Evoluir lifecycle, montagem de turno, dispatch, policy/aprovação, armazenamento e verificação em camadas. O ponto de integração continua no host: Engine não executa adapters, não autentica host/aprovador e não oferece atomicidade remota. Critérios incluem concorrência, persistência/reopen, recovery, resultados desconhecidos, fixtures de redaction e adoção reversível.

### Storage, ledger e mensageria

Permitir seleção independente de SQL, vetor, KV, filas e pub/sub. Ledger SQLite-first mantém outbox transacional; PostgreSQL recebe projeção recuperável. Cada par precisa de suite comum em ambos os lados e estados explícitos para lacunas e pré-requisitos operacionais. Testes reais devem cobrir restart, concorrência, disconnect, retries, replay, retenção, ACK, cancelamento e restore conforme aplicável.

### Providers e modalidades

Manter a versão de referência de `llama-server` explicitamente fixada e contratos próprios para health/discovery, chat, Decision Model, embeddings, rerank, TTS, realtime e transcrição. Laya standalone é outro runtime, embora ambos implementem SystemOne. Smoke real é separado de fixture offline. Geração/edição de imagem e vídeo, discovery confiável de modalidades e limites de duração/resolução só avançam por operações concretas com endpoints verificáveis.

### Conversas e eventos

Consolidar envelope tipado, sequenciamento no store, idempotência por ID, history paginado e sync de eventos de run. Em seguida resolver retenção/cursores expirados, admission concorrente e subscriber. O terminal do run é autoritativo; texto do modelo e confirmação HTTP não representam conclusão.

### Runtime tools, identidade e isolamento

Validar contexto e grants emitidos pelo host; ligar policy ao dispatch imediatamente antes dos efeitos. Em sequência: durabilidade/recovery, filesystem confinada, Git local/remoto por capabilities, shell via broker, plano/memória/subagente e navegação limitada contra SSRF. Nenhuma configuração solicitada prova isolamento real; resultado deve reportar estado efetivo.

### FalkorDB

Manter property graph selecionável e separado dos cinco pares de storage. Combinar API portável com Cypher parametrizada, TLS, timeouts e limites. Próximos critérios registrados são reconexão/recovery com configuração de persistência e avaliação contínua do dialeto; evitar retries cegos de writes e alegações de compatibilidade plena com Neo4j.

### CLI

Usar `engine-cli` como consumidor de referência para configurar endpoints, exercitar chat ReAct limitado e testar Decision Model, reutilizando clientes existentes. Preservar segredo fora do JSON e limitar o único tool local. Instalação integral, gates e comportamento de empacotamento devem ser verificados independentemente do build.

## Gates de saída por capability

- Contrato e erros versionados; consumidores e responsabilidades identificados.
- Core e bindings afetados passam por fixtures equivalentes; diferenças de runtime têm testes próprios.
- Testes de serviço real registram versão e configuração; teste condicionado que não executou não conta como evidência.
- Limites, timeout, cancelamento, redaction e falhas parciais são verificáveis.
- Persistência cobre concorrência/restart/idempotência e recovery quando a capability tiver estado ou efeitos.
- Adoção tem rollback e não duplica efeitos; gaps e restrições aparecem junto ao contrato.
- Alteração de schema ou storage tem migração e recuperação demonstráveis, sem conversão silenciosa.

## Priorização e manutenção

Priorize a capability incompleta com dependências satisfeitas que reduza um gap real de uso ou release. Decisões irreversíveis ou vitais precisam de comparativo de alternativas e validação do mantenedor. Continue trabalho independente enquanto uma decisão ou integração externa aguarda. Atualize o roadmap somente com status observável; não use branch, PR, sprint ou ordem de entrega como estrutura conceitual do produto.
