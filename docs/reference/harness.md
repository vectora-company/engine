# Harness e contratos de execução

O harness fica em crates/vectora-engine/src/harness. É um conjunto de contratos e operações determinísticas; não é um executor completo de agentes.

## Run lifecycle e identidade

RunIdentity carrega identificadores e metadados da execução. HostIdentityContext e CapabilityGrant representam contexto emitido pelo host, com escopo, digest, emissão e validade. validate_host_identity_context valida estrutura e frescor; não autentica issuer nem substitui autorização do host.

RunLifecycle aplica transições válidas a estados como planned, running, waiting_approval, waiting_provider, tool_running, verifying, completed, degraded, failed, cancelled e recovery_required.

## Eventos de conversa

ConversationEvent é um envelope versionado para progresso, tools, approvals, deltas, usage e eventos terminais. O tipo não persiste, entrega ou redige eventos automaticamente. O store SQLite de conversa persiste, sequencia, deduplica por event_id e lê páginas com cursor; strict detecta lacunas e tolerant as reporta.

## Tools e policy

ToolContract descreve schema, capabilities, efeito e idempotência. prepare_tool_dispatch valida e produz decisões; tool_chat_definitions converte definições para o provider. A execução é feita pelo adapter do host.

PolicySnapshot, ApprovalRequest e ApprovalGrant permitem avaliar autorização e vincular aprovação ao alvo e à revisão da policy. O host autentica o aprovador e deve revalidar a decisão imediatamente antes do efeito.

## Model/tool loop

ModelToolLoopState valida ordem, chamadas pendentes, resultados, limites, cancelamento, recuperação e reconciliação. O host ainda chama o provider, executa adapters, persiste transições e reporta o resultado de cada efeito. O estado recovery_required impede continuação cega quando o efeito é incerto.

O loop não oferece exactly-once, não repete adapters e não prova que uma chamada cancelada parou no sistema remoto. ToolResult possui partes tipadas, incluindo texto e referência de imagem.

## Verification gates

VerificationReport e VerificationEvidence separam status dos checks e veredito do gate. evaluate_verification avalia dados fornecidos conforme policy. O host executa os checks e é responsável pela autenticidade da evidência.
