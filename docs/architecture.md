# Arquitetura

## Propósito e composição

A Vectora Engine reúne capacidades reutilizáveis de runtime, providers e storage em um workspace cuja implementação compartilhada é Rust. O crate `crates/vectora-engine` concentra contratos e adapters; `bindings/python` e `bindings/typescript` expõem parte da mesma implementação por PyO3 e N-API. `crates/engine-cli` é um consumidor separado para configuração e exercício de um subconjunto da API.

O workspace organiza quatro domínios principais no core:

| Domínio      | Módulos                          | Responsabilidade                                                                                                           |
| ------------ | -------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| Chat e mídia | `src/chat/`                      | Tipos de request/resposta/evento, adapters de provider, streaming, fallback, montagem de turnos, speech, realtime e mídia. |
| LLM          | `src/llm/`                       | Clientes de embeddings, rerank, geração de imagem e transcrição.                                                           |
| Harness      | `src/harness.rs`, `src/harness/` | Identidade de run, lifecycle, eventos, dispatch/policy, coordenação modelo/tool e avaliação de verificação.                |
| Storage      | `src/storage.rs`, `src/storage/` | Catálogo de capabilities, ledger e stores SQLite, projeção PostgreSQL e adapters vetoriais, de mensageria e graph.         |

O crate `crates/engine-core` é a crate principal: guarda o registro de módulos e capacidades (`ModuleDescriptor`, `Capability`, `Registry`), sem importar os módulos. Cada módulo declara capacidades com estado (implementada, parcial ou ausente) e versão de contrato; estado no registro é declaração de contrato, não disponibilidade em runtime, conexão ou credencial. Os módulos internos atuais ainda vivem em `crates/vectora-engine`, que reexporta os tipos do registro e monta o conjunto completo em `vectora_engine::registry()`, a partir do `DESCRIPTOR` declarado junto de cada módulo e do descritor do próprio núcleo.

Enquanto um módulo vive na fachada, o `crate_name` do seu descritor é `None`; quando ele mudar para uma crate própria, só esse campo muda para o nome da crate dona. Capacidade nova se declara no descritor do módulo dono, com identificador estável `<modulo>.<capacidade>` e versão de contrato começando em 1, apontando para uma operação concreta coberta por teste de contrato. Capacidade parcial exige a limitação no descritor e teste nomeando a porção implementada; capacidade ausente só entra para trabalho planejado com dono e frente aberta. Quem muda a operação atualiza o descritor no mesmo PR.

Os bindings são fachadas nativas e não runtimes alternativos. A CLI reutiliza APIs do core, mas mantém seu fluxo de configuração e sua interação próprios.

## Frameworks Rust e runtime assíncrono

No sentido de frameworks de aplicação da lista de exemplos — Axum, Actix Web, Rocket, Poem, Salvo, Tonic, Loco, Leptos, Dioxus, Yew ou Tauri — a Engine não usa nenhum. Os manifests e o código do workspace não definem servidor REST/gRPC, aplicação web, frontend ou shell desktop. O produto é uma biblioteca Rust com bindings nativos e uma CLI separada.

A Engine usa Tokio como runtime assíncrono: ele fornece execução de futures, tarefas e sincronização usados pelos adapters e pelos bindings. Isso é diferente de um framework de aplicação que define rotas HTTP, endpoints RPC, páginas ou estrutura de um produto. Reqwest é usado como cliente HTTP de saída para providers e serviços; SQLx/rusqlite, Redis, async-nats, LanceDB e FalkorDB são bibliotecas de integração com storage/mensageria; PyO3 e N-API-RS conectam o núcleo às linguagens consumidoras.

Essa divisão acompanha a forma atual do código: consumidores chamam as APIs Rust ou os bindings, enquanto a Engine implementa contratos e clientes de provider/storage. Não há servidor web no crate que precise de roteamento HTTP, nem interface web/desktop para um framework de UI. Um produto consumidor pode colocar Axum, Tonic, Tauri ou outro framework na camada de aplicação se precisar dessas funções, sem obrigar o core a carregar essa arquitetura.

O checkout não contém um ADR que compare formalmente as alternativas citadas, benchmarks entre frameworks ou uma decisão de que elas seriam inadequadas em qualquer cenário. Portanto, a justificativa documentada aqui é o formato e as responsabilidades presentes no código, não uma alegação de superioridade de performance ou de rejeição formal a frameworks.

## Fluxo de chamada

1. O consumidor constrói tipos/configuração Rust diretamente ou chama a fachada Python/TypeScript.
2. A operação chega ao mesmo core Rust. Um adapter de chat/LLM serializa o protocolo correspondente; um adapter de storage mapeia o contrato ao backend escolhido.
3. O core retorna resultado, erro tipado ou eventos/itens assíncronos segundo a API.
4. Quando o harness é usado, o host fornece identidade/contexto e adapters. O core valida dados e decide ou aplica uma transição determinística; o host chama provider, executa tool, persiste o estado e reporta o resultado.
5. O consumidor integra a saída ao seu produto, aplica controles de negócio e reconcilia efeitos externos quando a resposta ficou incerta.

Os bindings mapeiam contratos; não executam uma cópia do loop de agente em cada linguagem. Conversões específicas não implicam paridade integral de funcionalidades ou erros.

## Responsabilidades do host e fronteiras

O consumidor autentica usuários, serviços e aprovadores; decide autorização do produto; emite identidade confiável; gerencia credenciais; escolhe endpoint/modelo e quotas; fornece execução de tools e stores de mídia; opera serviços e transporta eventos. A Engine pode validar formato, escopo, digest, prazo ou schema, mas validar um objeto não autentica seu issuer.

O `harness` descreve lifecycle, policy e chamadas pendentes, sem executar efeitos. O timeout/cancelamento do lado local não prova cancelamento remoto. Se uma chamada externa puder ter sido aceita antes de uma falha, o host precisa reconciliar seu efeito antes de repetir; não existe garantia genérica exactly-once.

MCP é uma integração cliente. Servidor MCP, UI, contas, billing, scheduler de produto, sandbox de execução e ferramentas genéricas pertencem aos consumidores ou a componentes externos, não são capacidades inferidas da presença do harness.

## Persistência e projeções

SQLite sustenta ledger e estados duráveis relacionados a run, conversa, loop e policy. O `ResilientLedger` registra localmente e pode projetar eventos a PostgreSQL via outbox. PostgreSQL é uma projeção, não substitui o ledger local como autoridade de append desse fluxo. A recuperação/reconstrução da projeção precisa considerar writers concorrentes e o procedimento indicado no guia de [storage](reference/storage.md).

Os adapters Redis/NATS, LanceDB/Qdrant e FalkorDB implementam contratos próprios. Relatórios estáticos em `storage_capabilities` descrevem suporte conhecido pelo código, não verificam conexão, versão do serviço, readiness ou saúde. Retenção, deduplicação, ordem, atomicidade e recuperação dependem do backend e da configuração.

## Limites da arquitetura atual

- Ter contratos no harness não significa um executor autônomo de agentes.
- O core não autentica o host nem o aprovador e não fornece sandbox de processo.
- O core não promete execução exactly-once nem interrupção remota após cancelamento.
- Adapters de provider não têm operações e payloads intercambiáveis; siga o protocolo específico.
- Fixtures de conformance representam subconjuntos explícitos e não equivalência total dos bindings.
- Código e testes que dependem de serviço externo não confirmam integração real sem endpoint e execução do cenário.

Para inventário atual por domínio, consulte [capacidades](reference/capabilities.md) e as [referências técnicas](README.md). Para requisitos, planos e decisões de trabalho, consulte os documentos consolidados no índice.

## Operação do engine-server

O endpoint autenticado `GET /v1/operations/status` informa a versão, o escopo
configurado, vagas de execução e contadores agregados de autenticação e chamadas
ao provedor. Os contadores são locais ao processo e não incluem prompts ou tokens.

Para rotação de credenciais, configure `service_token_file` com um arquivo
privado contendo o bearer token. Substitua o arquivo atomicamente para rotacionar
a chave. Quando o arquivo está ausente ou inválido, a autenticação falha fechada.
Proteja o arquivo e seu diretório com permissões do sistema operacional.

Use TLS no proxy de entrada para acesso por rede. Cada instância do servidor
opera no escopo configurado em `scope_id`; o host deve autenticar usuários e
isolar instâncias por escopo quando houver múltiplos clientes.
