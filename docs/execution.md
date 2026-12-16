# Execução recuperável

O engine-server admite runs por identidade e chave idempotente. O ledger SQLite registra admissão, estados, decisões e resultados. A máquina de modelo e ferramentas persiste o checkpoint antes de devolver a ação ao host. A retomada verifica os identificadores e usa os dados registrados para evitar solicitar novamente uma conclusão já persistida.

A política controla aprovação e efeitos. Um resultado externo incerto exige reconciliação antes de nova execução. O cancelamento persiste o estado antes de liberar a capacidade do servidor. A identidade do host e a idempotência de efeitos externos continuam sob responsabilidade do consumidor.

O contexto resolvido integra os dados imutáveis da run. Alterar revisão, configuração ou instruções com a mesma identidade resulta em conflito. Eventos de conclusão pendente podem mudar durante a execução sem alterar a identidade da entrada.
