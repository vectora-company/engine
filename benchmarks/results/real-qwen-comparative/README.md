# Comparação real com Qwen2.5 0.5B

Foram executadas 90 tentativas, cinco por combinação de agente, tarefa e modo.
Três tentativas podiam executar simultaneamente. O modelo rodou em CPU no
mesmo computador, com llama.cpp b13407, quatro threads, três slots, contexto
total 24576 e limite de geração de 128 tokens. Cada tentativa usou um diretório
de trabalho e de configuração próprio. O prazo por tentativa foi 60 segundos.

O GGUF é [Qwen2.5-0.5B-Instruct Q4_K_M](https://huggingface.co/bartowski/Qwen2.5-0.5B-Instruct-GGUF/tree/41ba88dbac95fed2528c92514c131d73eb5a174b).
SHA-256 `6eb923e7d26e9cea28811e1a8e852009b21242fb157b26149d3b188f3a8c8653`.
CPU Intel Core i5-1135G7, Arch Linux. O código Rust da CLI corresponde à
revisão `1afd7c3`. As versões dos agentes estão em `environment.json`.

Foram aprovadas 32 de 90 tentativas. Nenhuma tarefa de edição foi aprovada.
O OpenCode atingiu o prazo em todas as tentativas do modo padrão nesta
configuração. Esses números refletem este modelo pequeno e a disputa por CPU.
Os prompts internos e ferramentas variam por agente. O cgroup é compartilhado,
e as medidas de workspace incluem o diretório de configuração isolado.
Não foram configurados preços. A memória do servidor está fora do RSS dos
clientes. A saída bruta e as distribuições estão em `results.jsonl` e
`summary.json`.

Para reproduzir, inicie o llama-server com os parâmetros acima e configure
`BENCH_UPSTREAM` e `BENCH_MODEL`. Disponibilize os três CLIs no PATH e execute

```sh
python3 benchmarks/compare.py benchmarks/results/real-qwen-comparative/config.json --output /tmp/engine-qwen-new
```

O endpoint do celular e um provedor remoto com ferramentas não foram
validados nesta execução.
