# Análises da Vectora Engine

## Escopo e método

Este documento consolida investigações e auditorias feitas sobre a Engine, seus consumidores e protocolos externos. As observações históricas permanecem evidências dos recortes examinados; não constituem inventário vivo. Código e testes do checkout atual decidem o comportamento presente. Proposta, issue, nome de módulo, configuração declarada ou fixture isolada não provam capacidade integrada.

Ao avaliar uma capability, separe: contrato desejado, implementação no core, exposição nos bindings, cobertura dos testes, adoção por consumer, operação real e maturidade de release. Evidência deve registrar revisão, símbolos/arquivos examinados, comando, plataforma, serviço/versão e resultado. Teste que não executa por falta de endpoint é “não executado”. Mocks, fixtures locais e smoke de serviço cobrem dimensões diferentes.

Uma comparação entre produtos ou frameworks precisa normalizar a camada, o workload e o snapshot. Um núcleo Rust, um backend integrado e um produto de plataforma não são equivalentes por terem conceitos com nomes parecidos. Documentação upstream descreve o que o fornecedor declara; não é benchmark independente.

## Síntese arquitetural

A Engine contém uma base Rust compartilhável e APIs Python/TypeScript que encaminham parte dos contratos ao mesmo core. Isso cria uma rota para convergência entre consumidores, mas não prova paridade global, adoção ou operação completa. O host ainda participa de provider, contexto, execução de tools, autenticação, apresentação e recuperação.

A Vectora foi descrita nas análises como produto integrado com backend conversacional, contexto, ferramentas, persistência, experiência desktop e fluxos específicos. O GH Bot foi tratado como consumidor distinto, com domínio GitHub e execução própria. Essas comparações são fotografias datadas dos repositórios consultados; não devem ser extrapoladas para os checkouts atuais.

Princípios resultantes:

- Mover mecanismos genéricos à Engine quando houver consumer e contrato reutilizável; manter UI, identidade, dados de negócio e integrações específicas nos hosts.
- Não confundir contratos de lifecycle/loop com um agente completo. O host ainda seleciona contexto/provider, executa adapters e reconcilia efeitos.
- Não confundir policy com autenticação, isolamento ou sandbox. Autenticação do issuer/aprovador e garantia do executor pertencem ao host.
- Não inferir memória, Context Planner ou RAG da existência de embeddings, vector store ou ledger.
- Não presumir benefício de multiagente, Rust, framework ou mudança de provider. Medir qualidade, latência, custo, falhas e trabalho humano para o workload concreto.

## Método de investigação por capability

1. Definir objetivo, consumidores e fronteiras; separar mecanismo genérico de UX/regra de produto.
2. Comparar contrato com símbolos do core, binding e testes de cada linguagem.
3. Verificar entradas, outputs, erros, versionamento, limites, timeout, cancelamento, retry, idempotência e ownership.
4. Identificar a fonte de verdade e o comportamento sob restart, concorrência, replay, falha parcial e resultado externo desconhecido.
5. Conferir que testes realmente exercitam o caminho descrito; marcar skips como não executados.
6. Para serviços/protocolos, consultar documentação primária e testar versão/configuração concreta. Distinguir declaração upstream de capacidade do adapter e do modelo.
7. Registrar limitações e evidências sem promover plano ou código de consumidor a implementação da Engine.

## Avaliação de providers e modalidades

A unidade de cobertura é **provider × protocolo × operação × modelo**. Chat Completions, Responses, Decision Model, embeddings, rerank, geração de imagem, STT, TTS e realtime são operações diferentes. Visão não implica PDF, áudio, vídeo, imagem em resultado de tool ou geração de imagem.

Perfis nativos podem diferir em autenticação, payload, streaming, usage e erros mesmo que compartilhem endpoint compatível. OpenAI Responses deve ser tratado separadamente de Chat Completions. Ollama nativo e compatibilidade OpenAI são superfícies distintas. OpenRouter depende do modelo/roteamento. Nomes como 9router, OmniRouter ou Kimi não bastam para declarar perfil suportado sem validação do serviço concreto.

Metadata de discovery é declaração do servidor, não prova de que o modelo execute a modalidade. A ordem conservadora é override do consumidor, metadata específica, perfil genérico e desconhecido. Sem evidência, não elevar capacidade; requests efêmeros precisam verificar os bytes, MIME, digest e limites antes da chamada.

Laya standalone e llama-server podem falar SystemOne, mas têm discovery, runtimes e capacidades próprias. Jev é um modelo, não um protocolo ou runtime. Compatibilidade de protocolo não unifica adapters.

As auditorias registraram fixtures offline para APIs e streams, mas smokes remotos, credenciais/modelos reais e disponibilidade variam por execução. Geração de imagem básica e transcrição batch tiveram casos HTTP locais; isso não valida cada provider/modelo. Edição de imagem e operações gerais de vídeo precisam de contratos próprios.

## Avaliação de storage e recuperação

Os recortes analisados registraram ledger SQLite com idempotência, conflitos de versão, concorrência, backup/restore e stores especializados; PostgreSQL recebe projeções por outbox, com rebuild/verify. A recuperação operacional integral do dump PostgreSQL permaneceu como critério pendente nos recortes. SQLite continua autoridade local; projeção remota não elimina essa cópia.

Para vetores, LanceDB e Qdrant foram comparados por score cosseno comum, dimensões e filtros escalares antes de top-k. Os testes reportados exercitaram filtros aninhados e semântica equivalente, com arrays fora do domínio filtrável. ANN configurável, quantização, busca lexical/híbrida, health, backup/snapshot e migração automática de schema antigo foram identificados como lacunas.

Redis e JetStream KV tiveram cobertura reportada para CAS, incremento, TTL, prefix listing e watch, com pré-requisitos do serviço. Filas tiveram cobertura para enqueue idempotente, ACK/NACK, retry limitado, DLQ e replay somente leitura por cursor; shutdown gracioso e redrive atômico permaneceram gaps. Pub/sub é efêmero; matching de padrão precisa ter semântica comum, e reconexão observável não deve ser presumida.

FalkorDB é um graph store separado, não equivalente ao KV Redis nem substituto de LanceDB/Qdrant. A análise descreveu API de graph portátil e extensão Cypher parametrizada, timeouts e limites. Dados e persistência do deployment continuam no host. Cancelar espera local não prova cancelamento remoto; retry cego de write é inseguro. O exporter de contexto da Vectora foi caracterizado como fluxo específico do produto e não sincronização genérica completa.

## Harness, segurança e consumidores

O lifecycle, o dispatch, policy/aprovação, loop modelo/tool, verificação e stores SQLite são contratos/componentes, não fluxo completo de execução. O host autentica principal e aprovador, decide policy de produto, chama provider e adapter, impõe timeout/cancelamento e confirma resultado. Status de verificação avalia evidência declarada; não autentica nem executa o oráculo.

Um contexto/grant validado estruturalmente não autentica seu emissor nem impede revogação posterior. Aprovação ligada a digest impede reuso após alteração coberta, mas não prova que a pessoa foi autenticada ou que a UI exibiu o pedido. Tool policy não é proteção autônoma contra prompt injection. Configurar sandbox não prova isolamento; somente relatório do executor efetivo pode sustentar tal afirmação.

Filesystem, Git, shell, browser, pesquisa profunda, plano de alto nível, memória estruturada e subagentes exigem adapters/brokers e contratos próprios quando ainda não estão implementados. Limites de raiz, egress, credencial, budget, cancelamento e provenance devem ser aplicados a cada hop/operação. Pesquisa precisa validar redirect, DNS/IP, MIME e tamanho contra SSRF.

O risco operacional principal é duplicar efeito ou afirmar conclusão após resultado incerto. Persistir intenção antes da chamada e resultado depois permite recovery, mas não torna transação SQLite e efeito remoto atômicos. A reconciliação deve consultar fonte de verdade do adapter; exactly-once geral não é garantido.

## Comparação com frameworks e avaliação

Frameworks de agentes ocupam níveis diferentes: abstração de tools/agents, grafo/workflow durável, pipeline de documentos/RAG, SDK de modelo ou plataforma opinativa. Comparação útil descreve camada, extensão, storage, HITL, recuperação, observabilidade, bindings e deployment por versão. A análise não conclui que um nome popular seja substituto direto da Engine.

Lições transversais avaliadas:

- Harness, tools, contexto e policy determinam comportamento observável tanto quanto o modelo; benchmark precisa fixar todos esses fatores.
- Contexto é limitado e retrieval pode estar errado. Preservar provenance e avaliar qualidade do oráculo.
- Software funcional pode falhar sob restart, concorrência, cancelamento e operação; testar integração e recovery.
- Multiagente adiciona custo e complexidade; adotar apenas quando um workload demonstra ganho.
- Tracing pode expor dados; redaction e limites de exportação fazem parte do desenho.
- Uma fixture verde prova apenas seus casos. Avaliar sucesso, falsos positivos, custo, latência e trabalho humano residual com dataset reproduzível.

Para comparação de performance, fixar SHA, hardware, dados, provider, configuração e repetições. Relatar intervalos e falhas; não atribuir ganho ao Rust quando prompt, contexto, ferramentas ou modelo também mudaram.

## Auditorias específicas consolidadas

### Cliente HTTP OpenAI-compatible

Uma auditoria histórica reproduziu redirects automáticos, validação incompleta de valor de API key e serialização de opcionais como `null`; as correções foram observadas posteriormente, com testes locais. Também verificou tratamento de `null` em usage/tool calls e identificou dependência de artefato N-API gerado para typecheck. A declaração gerada foi mantida no checkout examinado para permitir validação independente. Esses achados são histórico; validar novamente no código corrente.

### CLI

As análises posicionam a CLI como consumidor fino para configuração e exercício dos contratos, sem duplicar o harness. O loop ReAct fica limitado a uma calculadora allowlisted. Credenciais capturadas no wizard ficam fora do JSON e em arquivo separado; no Unix, o modo foi reportado como 0600, mas o arquivo é texto legível, não criptografado. Selecionar um provider não prova inferência real sem servidor/modelo configurado. Os testes e tempos registrados são específicos da execução histórica.

### Eventos de conversa

O envelope versionado, append SQLite, sequência atribuída pela store, idempotência por `event_id`, histórico paginado e espelho de transições de run foram analisados separadamente do stream de provider. Cursor é vinculado a scope/conversa/versão; host continua autorizando leitura. Modo estrito rejeita lacunas; modo tolerante as reporta. `RecoveryRequired` é progresso, não terminal, se o run puder retomar. Posição de cursor/histórico não implica retenção ilimitada, delivery ao assinante ou replay do transporte.

Decisões de admission por conversa (fila durável limitada ou rejeição imediata), semântica de `blocked`, limites, subscriber, backpressure e cancelamento do assinante afetam contrato e UX; não devem ser inferidas do store existente.

## Como usar as conclusões

As análises ajudam a formular hipóteses, localizar riscos e comparar responsabilidades; contratos normativos e critérios de implementação devem ser definidos em seus artefatos próprios. Antes de reutilizar número de testes, snapshot de consumer, comparação de framework, estado de provider ou conclusão de segurança, revalidar a fonte e o ambiente. Se não houver evidência atual, declarar a incerteza em vez de converter a fotografia em fato presente.
