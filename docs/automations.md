# Automações duráveis

`storage::sqlite::automations` oferece agendamento por horário, dependências,
controle de versão, orçamento declarado e reivindicação exclusiva por versão.
O host pode chamar `dispatch_due_automations` para processar um lote limitado.
O executor persiste o início e a conclusão de cada ação. O host implementa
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


## Worker da CLI

A CLI executa apenas ferramentas registradas como leitura. Ferramentas MCP
precisam constar na configuração `read_only_tools`. O operador deve verificar
essa classificação antes de iniciar o worker.

```sh
engine-cli automation schedule ./jobs.sqlite workspace ./job.json
engine-cli automation status ./jobs.sqlite workspace example
engine-cli automation serve ./jobs.sqlite workspace ./config.json
engine-cli automation cancel ./jobs.sqlite workspace example <version>
```

Exemplo de `job.json`

```json
{
  "id": "example",
  "recipe": {
    "revision": "v1",
    "actions": [{"tool": "calculator", "arguments": {"expression": "2+2"}, "budget": 1}]
  },
  "dependencies": [],
  "due_ms": 0,
  "max_attempts": 2,
  "attempts": 0,
  "budget": 1,
  "status": "scheduled",
  "claim": null,
  "lease_until_ms": null,
  "result": null,
  "checkpoints": {}
}
```

O worker consulta tarefas a cada segundo e processa até quatro em paralelo.
Interromper um efeito em andamento pode exigir reconciliação. O host Rust
pode usar `reconcile_automation_action` após verificar o resultado externo
ou `resume_automation` quando não houver ação iniciada pendente.
