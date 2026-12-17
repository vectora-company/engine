# Inferência real com SmolLM2

Execução Linux x86-64, Intel Core i5-1135G7, quatro núcleos e oito threads.
O servidor llama.cpp b13407 executou SmolLM2-135M-Instruct em GGUF na CPU,
em loopback, com duas threads, contexto 8192, paralelo 1, cache RAM desativado,
limite de 48 tokens e Jinja. O alias foi `smollm-local`.

- SHA-256 do GGUF: `2e8040ceae7815abe0dcb3540b9995eaa1fa0d2ca9e797d0a635ae4433c68c2d`.
- Engine CLI compilada no commit `5b4dbb801e577ba95a810a75dddbf0cf8321f51d`, perfil dev sem símbolos de depuração.
- Goose 1.63.0 e OpenCode 2.5.1.
- Cinco repetições sequenciais por agente, modo e tarefa. A configuração está em
  `config.json`. O modelo acertou zero das 60 tentativas pelo critério textual.
  Uma tentativa do OpenCode atingiu o limite de 90 segundos.
- Os tempos incluem inicialização dos processos. O RSS/PSS amostrado cobre
  a árvore do cliente e exclui o servidor de inferência. O cgroup é compartilhado.
  Os prompts internos dos agentes diferem mesmo no modo comum. Estes dados
  caracterizam esta execução e não estabelecem um ranking de qualidade.
- Não houve preço configurado. Os custos permanecem ausentes. A bateria não
  mede inferência no celular ou ferramentas remotas.

Para reproduzir, instale as versões indicadas dos três CLIs e inicie
`llama-server` com o GGUF e os parâmetros acima. Com os executáveis no PATH,
configure `BENCH_UPSTREAM`, `BENCH_MODEL` e `BENCH_API_KEY` para o servidor.
Execute `python3 benchmarks/compare.py benchmarks/results/real-smollm-text/config.json --output /tmp/bench-new`.
O diretório de saída deve ser novo. O resultado pode variar por carga, cache e
versão do sistema.
