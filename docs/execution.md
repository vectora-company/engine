# Execução recuperável

O engine-server admite runs por identidade e chave idempotente. O ledger SQLite registra admissão, estados, decisões e resultados. A máquina de modelo e ferramentas persiste o checkpoint antes de devolver a ação ao host. A retomada verifica os identificadores e usa os dados registrados para evitar solicitar novamente uma conclusão já persistida.

A política controla aprovação e efeitos. Um resultado externo incerto exige reconciliação antes de nova execução. O cancelamento persiste o estado antes de liberar a capacidade do servidor. A identidade do host e a idempotência de efeitos externos continuam sob responsabilidade do consumidor.

O contexto resolvido integra os dados imutáveis da run. Alterar revisão, configuração ou instruções com a mesma identidade resulta em conflito. Eventos de conclusão pendente podem mudar durante a execução sem alterar a identidade da entrada.

## Identidade de chamadas entre rodadas

O loop mantém os IDs de chamadas já aceitas durante toda a run. Reutilizar um ID
em outra rodada é rejeitado antes da execução, inclusive após reabrir o snapshot.
Snapshots antigos com chamadas contabilizadas e sem os respectivos IDs exigem
reconciliação pelo host. A Engine não presume que esses efeitos possam ser repetidos.
