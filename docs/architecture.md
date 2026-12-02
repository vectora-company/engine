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

Os bindings são fachadas nativas e não runtimes alternativos. A CLI reutiliza APIs do core, mas mantém seu fluxo de configuração e sua interação próprios.

## Bibliotecas e framework de agentes

O código não usa framework externo de agentes. O harness é implementação própria de contratos e transições no core Rust; ele não é, isoladamente, um executor de agentes completo. A stack usa Tokio para I/O assíncrono e bibliotecas específicas para HTTP, serialização, banco de dados, mensageria e FFI, entre elas Reqwest, Serde, SQLx, rusqlite, Redis, async-nats, LanceDB, FalkorDB, PyO3 e N-API-RS. Essas bibliotecas fornecem infraestrutura ou protocolos, não um runtime de orquestração de agentes.

Essa composição mantém a lógica compartilhada em uma implementação Rust consumível por mais de uma linguagem e oferece controle sobre contratos de providers e storage específicos do projeto. Não há no checkout um ADR comparando formalmente todos os frameworks possíveis nem evidência suficiente para dizer que todos são incompatíveis. Uma integração adicional pode existir na aplicação consumidora, mas outro runtime dentro da Engine requer decisão arquitetural e um caso concreto.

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
