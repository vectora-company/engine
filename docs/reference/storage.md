# Storage

A seleção em storage.rs descreve backends independentes. Validar a seleção não abre conexão nem verifica disponibilidade.

## Ledger e SQL

SQLite é usado para ledger append-only, idempotência, controle de versão, reservations, checkpoints, lifecycle durável, model/tool loop, policy e eventos de conversa. A API inclui backup online/offline, verificação e restore.

ResilientLedger grava primeiro no SQLite e pode projetar eventos para PostgreSQL por uma outbox. PostgreSQL não é autoridade de append e não substitui os stores SQLite de lifecycle, loop e policy. Rebuild da projeção deve ocorrer com writers pausados para comparação consistente. Backup PostgreSQL é responsabilidade operacional do consumidor.

## Vetores

LanceDB e Qdrant implementam upsert, busca, exclusão e filtros de metadata. O contrato normaliza score de similaridade cosseno em [-1, 1], maior é mais próximo. Filtros são aplicados antes da seleção top-k. O relatório de capability lista como não implementados índice ANN configurável, quantização, busca lexical e híbrida.

## KV

Redis e NATS JetStream oferecem get/put/delete, TTL por chave, revisão/CAS, incremento, listagem por prefixo e watch. Redis watch exige keyspace notifications configuradas pelo operador. TTL por chave em NATS exige versão de servidor compatível com a configuração do adapter.

## Filas

Redis Streams e NATS JetStream oferecem fila durável, enqueue idempotente dentro da janela configurada, receive, ACK/NACK, retry limitado, dead-letter queue e replay read-only por cursor. Os padrões incluem retenção máxima de 100000 mensagens, cinco tentativas, visibility timeout de 30 segundos e janela de deduplicação de 120 segundos; confirme QueueConfig antes de depender dos defaults.

NACK limita o atraso ao visibility/ack timeout. A transferência de dead letter no Redis é atômica com ACK da origem; no NATS pode duplicar se a publicação ocorrer e o ACK se perder. Shutdown gracioso e redrive atômico não são declarados pelo relatório como implementados.

## Pub/sub e graph

Redis Pub/Sub e NATS Core oferecem publicação/assinatura efêmera e padrões segmentados. Não oferecem replay nem entrega durável. Mensagens sem subscriber podem ser perdidas.

FalkorDB oferece property graph e extensão Cypher parametrizada. A extensão segue o dialeto FalkorDB; não promete compatibilidade completa com Neo4j. Busca full-text e busca vetorial portáveis não fazem parte do contrato.

## Relatório de capabilities

storage_capabilities descreve implementações e lacunas estaticamente. Não conecta nem faz health check. A disponibilidade efetiva depende da configuração e estado do serviço.
