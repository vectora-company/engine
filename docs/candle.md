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

## Capacidades e roteamento

`CapabilityMatrix` registra operações por identidade `provider:model`, com
estados desconhecido, incompatível, declarado e verificado. As capacidades
declaradas pelo adaptador Candle dependem do template. A descoberta do
llama.cpp não comprova suporte a chamadas de ferramentas. O host pode usar
`FallbackChatClient::with_routing_policy` para restringir modelos, operações e
custo máximo estimado. Custos desconhecidos são recusados quando há teto.
O host deve verificar o modelo e registrar a evidência antes de marcar uma
operação como verificada. A política não garante o custo efetivo do provedor.

## Referência remota llama.cpp

Carregue o `.env` local com `AI_BASE_URL`, `AI_MODEL` e `AI_API_KEY`.
A execução abaixo registra latência total, primeiro token, uso e pico de
memória do cliente Linux. A memória do servidor deve ser coletada no host
remoto separadamente.

```sh
set -a
source .env
set +a
cargo run -p vectora-engine --example llama_device_reference --locked
cargo test -p vectora-engine --test llama_server_device -- --ignored --test-threads=1
```

Uma execução local do exemplo Candle com o modelo de referência registrou
1.150 ms de carga, 9.866 ms de geração e 285.932 KiB de pico residente.
Os valores correspondem à máquina e aos pesos dessa execução.

Em 18 de dezembro de 2026, o llama-server local com os mesmos pesos de
referência passou nos quatro testes HTTP. O exemplo registrou 616 ms totais,
129 ms até o primeiro token, 51 tokens de entrada e 64 de saída. O pico RSS
do cliente foi 11.664 KiB. A medição do servidor não foi coletada.
A tentativa contra o celular configurado expirou. O peer Tailscale estava
offline. Repita a suíte com o celular conectado para validar esse ambiente.

Uma capacidade marcada como `Verified` exige referência de evidência não vazia
mesmo quando `require_verified` é falso. Nesse modo, `Declared` pode ser aceita
como declaração explícita do host. Um registro `Verified` sem evidência é inválido
para roteamento.
### Revalidação do crate completo

Na revisão `1afd7c3`, o teste opt-in com os pesos e tokenizer de referência
acima passou novamente em Linux CPU. O exemplo registrou 708 ms de carga,
6.430 ms de geração e 285.684 KiB de pico RSS. Trata-se de uma amostra local.
O servidor no celular precisa estar conectado para repetir a validação remota.

### Referência local do cliente llama.cpp

Em Linux x86_64, llama.cpp b13407 e Qwen2.5-0.5B-Instruct-Q4_K_M
(SHA-256 `6eb923e7d26e9cea28811e1a8e852009b21242fb157b26149d3b188f3a8c8653`),
foram executados os quatro testes opt-in de descoberta, autenticação, chat e
streaming. O servidor foi iniciado com 4 threads, contexto 8192, uma sessão
paralela e `--jinja`. O alias `qwen-local` identifica este processo local.

Uma execução do exemplo registrou 135 ms até o primeiro token, 1062 ms totais,
45 tokens de entrada e 64 de saída. O pico RSS do servidor observado em
`/proc` foi 599036 KiB e o do cliente 11632 KiB. Os valores incluem efeitos
do ambiente e não constituem estimativa para Android. O endpoint do celular
estava inacessível durante esta execução.

Para repetir, inicie o llama-server com o modelo e uma chave local, configure
`AI_BASE_URL`, `AI_MODEL` e `AI_API_KEY` e execute os comandos acima.


Para repetir a referência remota com o ambiente configurado:

```sh
set -a
source .env
set +a
cargo run -p vectora-engine --example llama_device_reference --locked
cargo test -p vectora-engine --test llama_server_device --locked -- --ignored --test-threads=1
```
