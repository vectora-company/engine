# Delegação

`DelegationTree` controla identidade, relações pai e filho, orçamento reservado, profundidade, concorrência e ferramentas permitidas. O host deve persistir a árvore por revisão com escrita condicional antes de iniciar efeitos. Uma reserva repetida com a mesma especificação é idempotente. O retorno de `start` indica se houve uma nova transição.

O cancelamento retorna os IDs a interromper. O host executa a interrupção e publica eventos correlacionados. Resultados terminais guardam o digest para detectar repetições conflitantes. A árvore não executa ferramentas nem substitui a política de autorização de cada run.

`SqliteDelegationStore` persiste cada operação e checkpoint no ledger existente. O host fornece um identificador estável e a sequência esperada. Repetir a operação retorna o resultado registrado com o indicador de novidade desativado. O host deve usar esse indicador e uma chave de efeito estável ao iniciar o filho. Falhas após a reserva exigem reconciliação antes de repetir efeitos externos.

O servidor expõe `POST /v1/runs/{run_id}/delegation` para iniciar a árvore com limites, `GET` no mesmo caminho para consultar o checkpoint e `POST /v1/runs/{run_id}/delegation/operations` para aplicar operações com `operation_id`, `expected_sequence` e `operation`. A árvore herda as ferramentas disponíveis ao pai. Alterações publicam progresso na conversa. O cancelamento do pai marca os descendentes na árvore. O host ainda deve executar ou interromper os processos filhos e reconciliar efeitos externos.
