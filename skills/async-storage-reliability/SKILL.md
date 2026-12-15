# Concorrência, storage e confiabilidade

## Quando usar

Use em APIs async, adapters de storage/mensageria, ledger, checkpoints, retries, recuperação e cancelamento.

## Diretrizes

- Preserve os contratos específicos de cada backend. Capability declarada não significa conexão, readiness, semântica idêntica ou durabilidade confirmada.
- Delimite autoridade e efeito: append no ledger, projeção, outbox e efeito externo não são automaticamente uma transação única.
- Analise crash entre cada passo, repetição, concorrência de escritores, ordem, deduplicação, timeout e cancelamento. Se o resultado remoto for incerto, exija reconciliação antes de repetir efeitos.
- Não chame `spawn_blocking`/threads ou locks sem avaliar cancelamento, backpressure e lifecycle do runtime. Preserve APIs async e limites de fila.
- Mantenha erros de backend distintos e diagnósticos seguros; redija segredos em `Debug`, tracing, eventos e mensagens de erro.
- Testes com endpoints externos devem declarar o serviço necessário. Se retornarem cedo ou forem ignorados por falta de endpoint, relate como não executados.

## Verificação

Rode testes unitários e de falha/recovery do adapter alterado. Use serviços reais apenas quando o contrato exigir e a configuração estiver disponível; identifique backend e cenário exercitado.
