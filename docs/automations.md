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

O worker executa apenas ferramentas locais classificadas como leitura pela
Engine. Ferramentas MCP exigem aprovação interativa e ficam indisponíveis
para o worker.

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
    "actions": [
      {
        "tool": "calculator",
        "arguments": { "expression": "2+2" },
        "budget": 1
      }
    ]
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

## Hooks do host

O host Rust pode registrar implementações de `AutomationHook` em
`AutomationHooks` e usar `execute_automation_with_hooks` ou
`dispatch_due_automations_with_hooks`. A ordem é prioridade crescente e
identificador. IDs devem ser únicos e versionados quando a lógica mudar. O
conjunto e o timeout ficam vinculados à revisão da receita para impedir que
uma retomada ignore hooks anteriores.

O executor autoriza cada ação sob a política vigente. Hooks anteriores podem
negar a ação e hooks posteriores verificam o resultado já persistido. Um hook
não concede permissões. Decisões e falhas ficam registradas no ledger sem
copiar argumentos ou resultados para o registro do hook. Hooks devem ser
livres de efeitos externos porque uma interrupção antes do registro permite
nova chamada. O timeout padrão é de cinco segundos por hook e pode ser
configurado até trinta segundos. Falhas interrompem o job.

O prazo da concessão limita a execução de ações. Se uma ação expirar após o
início, seu resultado fica incerto e exige reconciliação. O host continua
responsável por cancelar efeitos externos e verificar seu resultado.
