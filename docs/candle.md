# Inferência local com Candle

A feature opcional `candle` habilita o cliente CPU para pesos GGUF da arquitetura Llama. São necessários os pesos e um arquivo `tokenizer.json` correspondente. O ID de término vem dos metadados GGUF.

O template padrão `raw` aceita uma mensagem de texto. `llama3` formata conversas com cabeçalhos Llama 3 e transmite texto incrementalmente. `llama3_json_tools` solicita um objeto JSON de conteúdo ou chamadas, valida nomes e argumentos contra os schemas e emite chamadas após a geração completa. Use esse modo somente com modelos treinados ou verificados para esse protocolo. Respostas inválidas encerram a geração com erro. Mídia e GPU não são suportadas. Consulte `CandleClient::capabilities` para as operações habilitadas. Os limites de contexto e saída são configurados por cliente. O stream interrompe a geração quando é descartado, após a operação de inferência em andamento.

Para compilar o servidor com suporte local

```sh
cargo build -p vectora-engine-server --features candle --locked
```

Exemplo de configuração TOML

```toml
version = 1
sqlite_path = "engine-server.sqlite3"

[providers.local]
models = ["local"]

[providers.local.client]
protocol = "candle"

[providers.local.client.settings]
model_id = "local"
weights = "/models/llama.gguf"
tokenizer = "/models/tokenizer.json"
context_tokens = 2048
max_output_tokens = 256
chat_template = "llama3"
```

O servidor carrega os pesos na inicialização e compartilha os pesos entre requisições. Cada geração mantém seu próprio cache de atenção.

O teste de integração requer arquivos locais compatíveis. Para executá-lo

```sh
VECTORA_CANDLE_GGUF=/models/llama.gguf VECTORA_CANDLE_TOKENIZER=/models/tokenizer.json cargo test -p vectora-engine --features candle local_model_streams_and_completes -- --ignored
```

## Medição de referência

O exemplo `candle_reference` informa tempo de carregamento, geração e pico de memória residente no Linux. Configure `VECTORA_CANDLE_GGUF` e `VECTORA_CANDLE_TOKENIZER` e execute

```sh
cargo run -p vectora-engine --features candle --example candle_reference --locked
```

Uma execução do código do adaptador em um executável mínimo de verificação usou [SmolLM2-135M-Instruct Q4_K_M](https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF) e o [tokenizer correspondente](https://huggingface.co/HuggingFaceTB/SmolLM2-135M-Instruct). Em CPU Linux, com 16 tokens máximos e temperatura zero, o carregamento levou 632 ms, a geração 7143 ms e o pico residente foi 278924 KiB. A execução ocorreu em perfil de desenvolvimento sem informações de depuração. Os tempos variam com o hardware.

SHA-256 dos arquivos usados

- GGUF `2e8040ceae7815abe0dcb3540b9995eaa1fa0d2ca9e797d0a635ae4433c68c2d`
- Tokenizer `9ca9acddb6525a194ec8ac7a87f24fbba7232a9a15ffa1af0c1224fcd888e47c`

### Validação pelo crate completo

Em 17 de dezembro de 2026, o teste `local_model_streams_and_completes`
passou com os pesos e o tokenizer acima usando a feature `candle` no crate
completo. O exemplo `candle_reference` registrou 853 ms de carga,
9.671 ms de geração e 285.364 KiB de pico residente. A execução usou CPU
Intel i5-1135G7, Linux, perfil dev sem debuginfo, contexto de 512 tokens e
até 16 tokens de saída com temperatura zero. Os números correspondem a uma
execução local.

As revisões dos arquivos foram
[`09816acd5d99df7be770d85ea30822623dab342c`](https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/tree/09816acd5d99df7be770d85ea30822623dab342c)
para os pesos e
[`12fd25f77366fa6b3b4b768ec3050bf629380bac`](https://huggingface.co/HuggingFaceTB/SmolLM2-135M-Instruct/tree/12fd25f77366fa6b3b4b768ec3050bf629380bac)
para o tokenizer.
