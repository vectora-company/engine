# Automações duráveis

`storage::sqlite::automations` oferece agendamento por horário, dependências,
controle de versão, orçamento declarado e reivindicação exclusiva por versão.
O host chama `execute_automation` quando uma tarefa está apta e implementa
`AutomationExecutor` para autorizar cada ação e aplicar as políticas vigentes.

Os hooks anteriores e posteriores recebem o índice da ação. O hook anterior
pode negar a execução. Uma falha incerta ou uma concessão expirada exige
reconciliação. O host só deve solicitar uma nova tentativa após verificar a
segurança de repetir os efeitos. O armazenamento preserva as revisões.
