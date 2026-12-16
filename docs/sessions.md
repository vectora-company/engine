# Sessões duráveis

O armazenamento `storage::sqlite::sessions` usa o ledger SQLite por escopo.
Cada sessão começa com metadados e recebe entradas ordenadas de mensagens,
início e término de runs. Escritas exigem a versão esperada e uma chave de
idempotência. Uma run ativa impede a abertura de outra e mensagens externas
à run. Após reiniciar, o host deve consultar o histórico e reconciliar a run
ativa com o armazenamento de runs antes de registrar seu término.

A CLI importa os lotes das sessões antigas com chaves estáveis e preserva
os eventos originais. A importação pode ser retomada após interrupção.

O engine-server oferece `GET/POST /v1/sessions` e
`GET/POST /v1/sessions/{session_id}/entries`. A leitura aceita `after`
como sequência exclusiva. A escrita recebe `expected_version`,
`idempotency_key` e `entry`. O escopo vem da configuração autenticada
do servidor. A associação entre sessão e execução é registrada pelo host
com entradas `run_started` e `run_finished`.
