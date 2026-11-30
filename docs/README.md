# Documentação da Vectora Engine

Use este índice para navegar da orientação geral às especificações de uma
capability. `AGENTS.md` continua sendo a autoridade para as regras do repositório.

## EPIC e capabilities

**Estado do projeto:** a Engine está em desenvolvimento ativo, com capabilities
funcionais implementadas em Rust e superfícies Python/TypeScript. O nível de
maturidade varia por capability: algumas estão experimentais ou parciais e há
gaps explícitos no plano. Isso não significa que a release 1.0 ou a publicação
de todos os pacotes esteja concluída. O plano ativo registra o estado verificado
em 30/11/2026 contra `main` (`e61e180`, PRs até #168); revalide código, testes,
issues e PRs para qualquer afirmação posterior.

O plano da primeira release completa e seu backlog por fases estão em
[`docs/plans/03-plano-continuidade.md`](plans/03-plano-continuidade.md). O
estado atual de implementação deve ser confirmado nos códigos, testes e
artefatos específicos. A posição da stack e a base do próximo PR são dinâmicas;
consulte GitHub no início de cada sessão. Este índice não mantém uma lista
cronológica de PRs.

- Providers e modalidades de IA: spec
  [`docs/specs/18-providers-e-modalidades-llama-cpp-v1.md`](specs/18-providers-e-modalidades-llama-cpp-v1.md),
  plano [`docs/plans/06-plano-provedores-e-modalidades-llama-cpp-v1.md`](plans/06-plano-provedores-e-modalidades-llama-cpp-v1.md),
  checklist [`docs/checklists/05-providers-e-modalidades-llama-cpp-v1.md`](checklists/05-providers-e-modalidades-llama-cpp-v1.md)
  e análise [`docs/analyses/06-auditoria-providers-modalidades.md`](analyses/06-auditoria-providers-modalidades.md).
- Storage de grafos: spec
  [`docs/specs/19-storage-de-grafos-falkordb.md`](specs/19-storage-de-grafos-falkordb.md),
  plano [`docs/plans/07-plano-storage-grafos-falkordb.md`](plans/07-plano-storage-grafos-falkordb.md),
  checklist [`docs/checklists/06-storage-grafos-falkordb.md`](checklists/06-storage-grafos-falkordb.md)
  e análise [`docs/analyses/07-auditoria-storage-grafos-falkordb.md`](analyses/07-auditoria-storage-grafos-falkordb.md).
- CLI e harness local: spec
  [`docs/specs/20-engine-cli.md`](specs/20-engine-cli.md),
  plano [`docs/plans/08-plano-engine-cli.md`](plans/08-plano-engine-cli.md),
  checklist [`docs/checklists/08-engine-cli.md`](checklists/08-engine-cli.md)
  e análise [`docs/analyses/08-auditoria-engine-cli.md`](analyses/08-auditoria-engine-cli.md).
- Mídia no chat: [`docs/specs/17-midia-no-chat.md`](specs/17-midia-no-chat.md)
  e [`docs/checklists/04-midia-no-chat.md`](checklists/04-midia-no-chat.md).
- Storage e ledger: [`docs/specs/02-storage-memoria-contexto-rag.md`](specs/02-storage-memoria-contexto-rag.md),
  [`docs/plans/04-plano-storage-ledger.md`](plans/04-plano-storage-ledger.md)
  e [`docs/analyses/05-auditoria-storage-s0-s5.md`](analyses/05-auditoria-storage-s0-s5.md).
- Harness, tools e isolamento: [`docs/specs/21-harness-tools-identidade-e-isolamento.md`](specs/21-harness-tools-identidade-e-isolamento.md),
  [`docs/plans/09-plano-runtime-tools-identidade-e-isolamento.md`](plans/09-plano-runtime-tools-identidade-e-isolamento.md),
  [`docs/checklists/09-runtime-tools-identidade-e-isolamento.md`](checklists/09-runtime-tools-identidade-e-isolamento.md)
  e [`docs/analyses/09-runtime-tools-vectora.md`](analyses/09-runtime-tools-vectora.md).
- Eventos versionados, conversas e replay: [`docs/specs/04-conversas-streaming-e-threads.md`](specs/04-conversas-streaming-e-threads.md),
  [`docs/plans/conversation-events.md`](plans/conversation-events.md),
  [`docs/checklists/conversation-events.md`](checklists/conversation-events.md)
  e [`docs/analyses/conversation-events.md`](analyses/conversation-events.md).

## Operação de desenvolvimento

- [Prompt curto para o goal](plans/00-prompt-loop-goal.md): texto reutilizável
  para iniciar o loop, apontando para os documentos de referência e as regras
  de encerramento.
- [Pacote do goal loop](goal-loop/README.md): índice e regras operacionais do
  mantenedor, com
  [`docs/goal-loop/01-plano-operacional.md`](goal-loop/01-plano-operacional.md),
  [`docs/goal-loop/02-checklist-do-loop.md`](goal-loop/02-checklist-do-loop.md),
  [`docs/goal-loop/03-fontes-e-evidencias.md`](goal-loop/03-fontes-e-evidencias.md) e
  [`docs/goal-loop/04-criterios-de-encerramento.md`](goal-loop/04-criterios-de-encerramento.md).
- [Plano do loop de desenvolvimento](plans/05-loop-de-desenvolvimento.md): ordem
  de leitura, ciclo de implementação, atualização dos documentos e critérios
  explícitos para continuar ou encerrar o loop.
- [Checklist de implementação](checklists/00-checklist-de-implementacao.md):
  checklist completo para preparar, implementar, verificar e entregar cada
  etapa de um plano.
- [`docs/checklists/07-checklist-completo-da-engine.md`](checklists/07-checklist-completo-da-engine.md): inventário do estado das capabilities, gaps, issues abertas e documentos da Engine, atualizado em 30/11/2026; revalidar código, issues e testes ao retomar.
- [Checklist da auditoria OpenAI-compatible](checklists/01-cliente-openai-compatible.md):
  classificação dos findings antigos e verificação das correções desta etapa.
- [Análise e referências de desenvolvimento](analyses/00-analise-e-referencias-de-desenvolvimento.md):
  hierarquia das fontes, investigação obrigatória, registro de decisões e
  limites para inferências.
- [Templates de desenvolvimento](templates/README.md): modelos reutilizáveis
  [`docs/templates/00-plano-de-capability.md`](templates/00-plano-de-capability.md),
  [`docs/templates/01-analise-de-capability.md`](templates/01-analise-de-capability.md) e
  [`docs/templates/02-checklist-de-etapa.md`](templates/02-checklist-de-etapa.md).
- [Auditoria histórica do cliente OpenAI-compatible](analyses/01-auditoria-cliente-openai-compatible.md): findings antigos e evidências; não representa o estado global da Engine.
- [Matriz de conformidade das capabilities](analyses/02-matriz-conformidade-capabilities.md):
  contratos, APIs Rust/Python/TypeScript, testes existentes, maturidade e gaps.
- [Análise cruzada: Akita, Engine, Vectora e GH Bot](analyses/03-analise-cruzada-akita-engine-vectora-gh-bot.md):
  livro, snapshots de código, capacidades comparadas, fronteiras e sabatina.
- [Sabatina da Engine e do ecossistema](analyses/04-sabatina-engine-ecossistema.md):
  200 perguntas e respostas sobre arquitetura, implementação, lacunas,
  consumidores e frameworks/harnesses relacionados. Atualize-a em cada ciclo
  do goal loop conforme o [prompt](plans/00-prompt-loop-goal.md).
- [Checklist da matriz de conformidade](checklists/02-matriz-conformidade-capabilities.md):
  inventário de 11 de novembro de 2026, concluído; registro histórico.
- [Auditoria de storage S0–S5](analyses/05-auditoria-storage-s0-s5.md):
  evidências, execuções service-real e decisões do mantenedor sobre storage.
- [Checklist da auditoria de storage](checklists/03-auditoria-storage-s0-s5.md):
  itens feitos e pendentes da capability de storage.
- [`docs/checklists/05-providers-e-modalidades-llama-cpp-v1.md`](checklists/05-providers-e-modalidades-llama-cpp-v1.md):
  matriz de capacidade e gates para providers/modalidades.
- [`docs/checklists/06-storage-grafos-falkordb.md`](checklists/06-storage-grafos-falkordb.md): contrato, estado, aceite, timeouts, limites e TLS do FalkorDB.
- [`docs/analyses/06-auditoria-providers-modalidades.md`](analyses/06-auditoria-providers-modalidades.md): evidências do inventário e leitura da API `llama-server` v1.0.0.
- [`docs/analyses/07-auditoria-storage-grafos-falkordb.md`](analyses/07-auditoria-storage-grafos-falkordb.md): auditoria de integração FalkorDB 6.0.3, paridade dos bindings, TLS real e limites de cancelamento remoto do client oficial.
- [`docs/checklists/04-midia-no-chat.md`](checklists/04-midia-no-chat.md): contrato,
  payloads nativos e verificações da etapa de mídia.

## Planos

- [Portabilidade de LLM para Rust](plans/01-plano-portabilidade-llm-rust.md)
- [Loop agêntico](plans/02-plano-loop-agentico.md)
- [Continuidade](plans/03-plano-continuidade.md)
- [Storage e ledger](plans/04-plano-storage-ledger.md)
- [Loop de desenvolvimento](plans/05-loop-de-desenvolvimento.md)
- [`docs/plans/06-plano-provedores-e-modalidades-llama-cpp-v1.md`](plans/06-plano-provedores-e-modalidades-llama-cpp-v1.md): plano ativo de providers e modalidades com referência llama.cpp v1.0.0.
- [`docs/plans/07-plano-storage-grafos-falkordb.md`](plans/07-plano-storage-grafos-falkordb.md): plano da capability graph, conformidade observada e limites de TLS/cancelamento.
- [`docs/plans/09-plano-runtime-tools-identidade-e-isolamento.md`](plans/09-plano-runtime-tools-identidade-e-isolamento.md): sequência de durabilidade, identidade host, tools, sandbox, plano, memória, subagentes e navegação.

## Documentação pública

A documentação pública da Engine é mantida no portal central da organização:
[docs.vectora.company/engine](https://docs.vectora.company/engine/). O site e o
workflow de publicação pertencem ao repositório
[`documentation`](https://github.com/vectora-company/documentation); este
repositório mantém planos, auditorias, sabatina e especificações internas em
`docs/`.

## Especificações

Consulte [o índice de specs](specs/README.md) para os contratos propostos e suas
referências locais. Specs definem o escopo da engine; planos ordenam a execução.

## Auditorias

- [Fotografia histórica do estágio inicial](audits/01-fotografia-historica-do-estagio-inicial.md)

As auditorias registram observações datadas. Revalide o estado do código antes
de tratar uma observação histórica como estado atual.
