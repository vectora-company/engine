# Arquitetura

## Propósito e composição

A Vectora Engine reúne capacidades reutilizáveis de runtime, providers e storage em um workspace cuja implementação compartilhada é Rust, organizada em crates de módulo com fronteiras explícitas. A crate `crates/vectora-engine` é só a fachada pública: reexporta cada módulo da crate dona com o caminho histórico `vectora_engine::<modulo>` e monta o registro em `vectora_engine::registry()`; nenhum módulo interno vive nela. `bindings/python` e `bindings/typescript` expõem parte da mesma implementação por PyO3 e N-API e consomem a fachada, como consumidor externo. Os consumidores internos do workspace, `crates/engine-cli` e `crates/engine-server`, importam direto das crates donas, sem passar pela fachada.

## Mapa de crates

| Crate                                 | Módulos                               | Responsabilidade                                                                                                                                                                                                                       |
| ------------------------------------- | ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `engine-core`                         | `registry`                            | Crate principal: registro de módulos e capacidades (`ModuleDescriptor`, `Capability`, `Registry`), sem depender de nenhuma crate de módulo.                                                                                            |
| `engine-media`                        | contratos de chat e mídia             | Tipos de request/mensagem e primitivas de mídia (`MediaKind`, `MediaExecutionContext` e métodos inerentes), compartilhados por chat e LLM com a mesma identidade de tipo; sem descritor próprio.                                       |
| `engine-oauth`                        | `oauth`                               | OAuth, device flow e secret service.                                                                                                                                                                                                   |
| `engine-delegation`                   | `delegation`                          | Árvore e limites de delegação.                                                                                                                                                                                                         |
| `engine-llm`                          | `llm`                                 | Embeddings, rerank, geração de imagem e transcrição.                                                                                                                                                                                   |
| `engine-chat`                         | `chat`, `context_window`, `decisions` | Adapters de provider, streaming, fallback, turnos, speech, realtime, janela de contexto e decisões; reexporta os contratos de `engine-media` pelo caminho `chat`. A feature `candle` mora aqui e a fachada a reexpõe com o mesmo nome. |
| `engine-harness`                      | `harness`, `acp`                      | Identidade de run, lifecycle, eventos, dispatch/policy, loop modelo/tool, verificação e ACP.                                                                                                                                           |
| `engine-workspace`                    | `workspace`, `workspace_sandbox`      | Workspace e sandbox de workspace.                                                                                                                                                                                                      |
| `engine-storage`                      | `storage`, `delegation_supervisor`    | Catálogo de capabilities, ledger e stores SQLite, projeção PostgreSQL, adapters vetoriais, de mensageria e graph, e supervisão durável de delegação.                                                                                   |
| `engine-mcp`                          | `mcp`                                 | Cliente MCP (stdio/HTTP).                                                                                                                                                                                                              |
| `engine-services`                     | `services`, `skills`, `skill_store`   | Serviços, sincronização, skills e sua loja.                                                                                                                                                                                            |
| `vectora-engine`                      | — (fachada)                           | Só reexporta os módulos das crates donas, os tipos do registro e `registry()`.                                                                                                                                                         |
| `engine-cli`, `vectora-engine-server` | — (consumidores internos)             | CLI e servidor HTTP/ACP; importam das crates donas.                                                                                                                                                                                    |

## Grafo de dependências

Dependências entre crates próprias, sem ciclos (conferível com `cargo tree`/`cargo metadata`):

```text
engine-core        (nenhuma crate de módulo)
engine-media       (nenhuma; crate de contratos, sem descritor próprio)
engine-oauth       → engine-core
engine-delegation  → engine-core
engine-llm         → engine-core, engine-media
engine-chat        → engine-core, engine-llm, engine-media
engine-harness     → engine-core, engine-chat
engine-workspace   → engine-core, engine-chat, engine-harness
engine-storage     → engine-core, engine-harness, engine-chat, engine-delegation, engine-workspace
engine-mcp         → engine-core, engine-chat, engine-harness, engine-oauth
engine-services    → engine-core, engine-oauth, engine-mcp, engine-storage, engine-chat, engine-harness
vectora-engine     → todas as crates de módulo e engine-core; monta o Registry
engine-cli         → engine-chat, engine-harness, engine-mcp, engine-services, engine-storage, engine-workspace
vectora-engine-server → engine-chat, engine-delegation, engine-harness, engine-services, engine-storage, engine-workspace
bindings (Python/TypeScript) → vectora-engine (fachada, consumidor externo)
```

Nenhuma crate de módulo depende da fachada, e dependência nova entre crates precisa caber neste grafo; se não couber, a fronteira é redesenhada antes do PR. Tipos compartilhados moram na crate de menor nível que os define; não há crate "common" genérica além de `engine-core` (registro) e `engine-media` (contratos de chat e mídia), e tipo sem relação com registro não entra em `engine-core` só por conveniência.

## Registro de capacidades

Cada módulo declara um descritor (`DESCRIPTOR`) na crate dona, junto do código, com `crate_name` preenchido com o nome dessa crate; `engine-media`, por ser crate de contratos sem descritor próprio, não depende de `engine-core`. A fachada monta o conjunto completo em `vectora_engine::registry()` a partir do descritor do núcleo e do de cada módulo, sem dependência inversa. Cada capacidade tem estado (`implemented`, `partial` ou `absent`) e versão de contrato; estado no registro é declaração de contrato, não disponibilidade em runtime, conexão ou credencial — isso continua sendo reportado pelos adapters e pela operação. Os testes `registry_consistency` e `public_api` da fachada conferem o conjunto montado e os caminhos públicos preservados.

### Como declarar uma capacidade nova

1. Declare a capacidade no descritor do módulo dono, na crate que implementa a operação, com identificador estável `<modulo>.<capacidade>` e versão de contrato começando em 1. Cada capacidade tem exatamente uma crate dona; composição com outra capacidade se documenta no módulo dono, sem duplicar o ID.
2. Aponte para uma operação ou interface concreta da crate dona, coberta por teste de contrato dessa crate. Capacidade sem operação correspondente é defeito do registro.
3. `partial` exige a limitação no descritor (o que funciona e o que não cobre) e teste de contrato nomeando a porção implementada. `absent` só entra para capacidade planejada com dono e frente aberta, e sai do registro quando a frente fecha sem implementação.
4. Mudança de semântica observável incompatível para quem consome sobe a versão do contrato, mesmo sem mudar a assinatura Rust; mudança compatível não sobe. Renomear é criar ID novo e descontinuar o antigo no mesmo PR, registrando a remoção no changelog da crate; ID nunca é reutilizado com outro significado.
5. Quem muda a operação atualiza o descritor no mesmo PR; os testes de consistência do registro montado rodam na CI.

Os bindings são fachadas nativas e não runtimes alternativos. A CLI e o servidor reutilizam as APIs das crates de módulo, mas mantêm configuração, interação e transporte próprios.

## Frameworks Rust e runtime assíncrono

As crates de módulo e a fachada não usam framework de aplicação: são biblioteca Rust consumida por aplicações host e pelos bindings. A exceção é o consumidor interno `crates/engine-server`, que usa Axum para a API HTTP do servidor; esse transporte não entra nas crates de módulo nem na fachada.

A Engine usa Tokio como runtime assíncrono: ele fornece execução de futures, tarefas e sincronização usados pelos adapters e pelos bindings. Reqwest é usado como cliente HTTP de saída para providers e serviços; SQLx/rusqlite, Redis, async-nats, LanceDB e FalkorDB são bibliotecas de integração com storage/mensageria; PyO3 e N-API-RS conectam o núcleo às linguagens consumidoras.

Essa divisão acompanha a forma atual do código: consumidores chamam as APIs Rust das crates de módulo (internos) ou a fachada e os bindings (externos), enquanto a Engine implementa contratos e clientes de provider/storage. Um produto consumidor pode colocar Axum, Tonic, Tauri ou outro framework na camada de aplicação se precisar dessas funções, sem obrigar as crates de módulo a carregar essa arquitetura.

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
