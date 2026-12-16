# Inferência local com Candle

A feature opcional `candle` habilita o cliente CPU para pesos GGUF da arquitetura Llama. São necessários os pesos e um arquivo `tokenizer.json` correspondente. O ID de término vem dos metadados GGUF.

A API aceita uma mensagem de texto do usuário. O consumidor deve aplicar o template esperado pelo modelo ao texto. Ferramentas, mídia e mensagens de múltiplos papéis são rejeitadas explicitamente. Os limites de contexto e saída são configurados por cliente. O stream interrompe a geração quando é descartado, após a operação de inferência em andamento.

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
```

O servidor carrega os pesos na inicialização e compartilha os pesos entre requisições. Cada geração mantém seu próprio cache de atenção.

O teste de integração requer arquivos locais compatíveis. Para executá-lo

```sh
VECTORA_CANDLE_GGUF=/models/llama.gguf VECTORA_CANDLE_TOKENIZER=/models/tokenizer.json cargo test -p vectora-engine --features candle local_model_streams_and_completes -- --ignored
```
