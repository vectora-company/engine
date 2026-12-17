# Verificação sintética dos adaptadores

Execução em Linux com o modelo determinístico de `benchmarks/smoke.py`.
Foram usadas duas tarefas textuais, cinco repetições por agente e modo.
Goose 1.63.0 e OpenCode 2.5.1 vieram das releases oficiais com SHA-256
verificado. A CLI da Engine foi compilada localmente em perfil dev sem
informações de depuração.

Os dados brutos e os resumos verificam a execução e a coleta de métricas.
Os tempos refletem o servidor simulado e as condições locais desta execução.
A avaliação de inferência com o modelo do celular permanece pendente.

Para repetir, consulte `benchmarks/README.md`.
