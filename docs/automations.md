# Automações duráveis

`storage::sqlite::automations` oferece agendamento por horário, dependências,
controle de versão, orçamento declarado e reivindicação exclusiva por versão.
O host chama `execute_automation` quando uma tarefa está apta e implementa
`AutomationExecutor` para autorizar cada ação e aplicar as políticas vigentes.

Os hooks anteriores e posteriores recebem o índice da ação. O hook anterior
pode negar a execução. Uma falha incerta ou uma concessão expirada exige
reconciliação. O host só deve solicitar uma nova tentativa após verificar a
segurança de repetir os efeitos. O armazenamento preserva as revisões.

## Controle pelo servidor

As rotas autenticadas `POST /v1/automations` e
`GET /v1/automations/{id}` criam e consultam tarefas. O host reivindica uma
versão com `POST /v1/automations/{id}/claim`, informando `expected`, `claim`
e `lease_ms`. O limite da concessão é uma hora. O host executa as ações com
sua política de ferramentas e registra o resultado em
`POST /v1/automations/{id}/finish` com `expected`, `claim` e `outcome`.
Uma repetição segura exige `outcome.status = "retry_safe"` e `retry_at_ms`.
Para cancelar, envie `expected` a `POST /v1/automations/{id}/cancel`.
Uma tarefa em execução cancelada ou com concessão expirada exige reconciliação
do host antes de qualquer repetição.
