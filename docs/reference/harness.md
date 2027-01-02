# Harness e contratos de execução

O harness fica em crates/engine-harness/src/harness, reexportado pela fachada como vectora_engine::harness (o ACP, em crates/engine-harness/src/acp.rs, como vectora_engine::acp). É um conjunto de contratos e operações determinísticas; não é um executor completo de agentes.

## Run lifecycle e identidade

RunIdentity carrega identificadores e metadados da execução. HostIdentityContext e CapabilityGrant representam contexto emitido pelo host, com escopo, digest, emissão e validade. validate_host_identity_context valida estrutura e frescor; não autentica issuer nem substitui autorização do host.

RunLifecycle aplica transições válidas a estados como planned, running, waiting_approval, waiting_provider, tool_running, verifying, completed, degraded, failed, cancelled e recovery_required.

## Eventos de conversa

ConversationEvent v2 é um envelope versionado para progresso, tools, approvals, deltas, usage e eventos terminais. O tipo não persiste, entrega ou redige eventos automaticamente. A variante tool_call_requested leva argumentos JSON objeto já validados pelo ToolContract e limitado a 64 KiB. O store SQLite de conversa persiste, sequencia, deduplica por event_id e lê páginas com cursor; strict detecta lacunas e tolerant as reporta. Eventos v1 persistidos são lidos como v2 pelo adapter SQLite; novos eventos usam v2.

## Tools e policy

ToolContract descreve schema, capabilities, efeito e idempotência. prepare_tool_dispatch valida e produz decisões; tool_chat_definitions converte definições para o provider. A execução é feita pelo adapter do host.

PolicySnapshot, ApprovalRequest e ApprovalGrant permitem avaliar autorização e vincular aprovação ao alvo e à revisão da policy. O host autentica o aprovador e deve revalidar a decisão imediatamente antes do efeito.

## Model/tool loop

ModelToolLoopState valida ordem, chamadas pendentes, resultados, limites, cancelamento, recuperação e reconciliação. O host ainda chama o provider, executa adapters, persiste transições e reporta o resultado de cada efeito. O estado recovery_required impede continuação cega quando o efeito é incerto.

O loop não oferece exactly-once, não repete adapters e não prova que uma chamada cancelada parou no sistema remoto. ToolResult possui partes tipadas, incluindo texto e referência de imagem.

## Serviço HTTP

O crate opcional `vectora-engine-server` compõe os stores duráveis e contratos do harness com Axum. O crate `vectora-engine` continua independente do transporte HTTP. O servidor não executa tools: publica chamadas autorizadas e correlacionadas, recebe resultados de adapters do consumidor e só então avança o loop.

## Verification gates

VerificationReport e VerificationEvidence separam status dos checks e veredito do gate. evaluate_verification avalia dados fornecidos conforme policy. O host executa os checks e é responsável pela autenticidade da evidência.
