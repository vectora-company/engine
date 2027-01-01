# Servidor HTTP da Engine

`vectora-engine-server` é um binário e crate de serviço opcional no workspace. Ele compõe `vectora-engine` com Axum, SQLite, autenticação de serviço e transporte SSE. O core e os bindings não dependem de Axum.

## Configuração

O processo lê o caminho TOML do primeiro argumento ou de `VECTORA_ENGINE_SERVER_CONFIG`. Variáveis de ambiente substituem os campos correspondentes do arquivo:

| Variável                                      | Campo TOML                   | Default                  |
| --------------------------------------------- | ---------------------------- | ------------------------ |
| `VECTORA_ENGINE_SERVER_BIND`                  | `bind`                       | `127.0.0.1:8787`         |
| `VECTORA_ENGINE_SERVER_SCOPE_ID`              | `scope_id`                   | `vectora-engine-server`  |
| `VECTORA_ENGINE_SERVER_SQLITE_PATH`           | `sqlite_path`                | `engine-server.sqlite3`  |
| `VECTORA_ENGINE_SERVER_TOKEN`                 | `service_token`              | obrigatório              |
| `VECTORA_ENGINE_SERVER_MAX_BODY_BYTES`        | `max_body_bytes`             | `1048576`                |
| `VECTORA_ENGINE_SERVER_MAX_CONCURRENT_RUNS`   | `max_concurrent_runs`        | `64`                     |
| `VECTORA_ENGINE_SERVER_MAX_TOOL_CALLS`        | `max_tool_calls_per_turn`    | `32`                     |
| `VECTORA_ENGINE_SERVER_PROVIDER_TIMEOUT_SECS` | `provider_timeout_secs`      | `300`                    |
| `VECTORA_ENGINE_SERVER_PROVIDER_ALLOWLIST`    | providers/modelos permitidos | não definido; usa o TOML |

Exemplo TOML:

```toml
version = 1
bind = "127.0.0.1:8787"
scope_id = "vectora-bot-production"
sqlite_path = "./state/engine.sqlite3"
service_token = "configure-outside-source-control"
max_body_bytes = 1048576
max_concurrent_runs = 64
max_tool_calls_per_turn = 32
provider_timeout_secs = 300

[providers.openai]
models = ["gpt-4.1-mini"]

[providers.openai.client]
protocol = "open_ai_compatible"

[providers.openai.client.settings]
profile = "openai"
api_key = "${OPENAI_API_KEY}"
```

`VECTORA_ENGINE_SERVER_PROVIDER_ALLOWLIST` aceita um objeto JSON como `{"openai":["gpt-4.1-mini"]}` e substitui a allowlist de providers/modelos do TOML. Valores de settings de provider escritos como `${NOME_DA_VARIAVEL}` são resolvidos no startup; variável ausente ou malformada impede abrir o listener. Isso também funciona para valores de `headers` configurados pelo adapter.

Execute a partir da raiz do workspace com `cargo run -p vectora-engine-server -- caminho/servidor.toml` ou compile o binário com `scons build-server`. Sem caminho explícito, `VECTORA_ENGINE_SERVER_CONFIG` aponta o arquivo; se nenhum deles estiver definido, o startup falha pela ausência de provider configurado.

A validação ocorre antes de abrir o listener: versão, bind, token, caminho, limites, providers, modelos e settings precisam ser válidos. Bind não local exige token; as rotas de controle sempre exigem `Authorization: Bearer <token>`. `/health/live`, `/health/ready` e `/openapi.json` são públicos. O readiness só consulta o SQLite local.

Cada processo opera em um único `scope_id` configurado; requests precisam carregar o mesmo scope ou omiti-lo para herdar o scope do servidor. Para scopes distintos, execute instâncias com configuração e credenciais de serviço próprias.

O token e as credenciais dos providers devem vir de configuração protegida ou injeção do ambiente de execução. O servidor redige caminhos e segredo do `Debug` da configuração e não registra bodies de provider. O token autentica o serviço consumidor; autorização dos usuários finais e isolamento de scopes são responsabilidades do consumidor.

As regras opcionais de decisão e seus endpoints estão descritos em [Modelos de decisão](decisions.md).

## API v1

O documento OpenAPI fica em `GET /openapi.json`. Erros do servidor usam JSON com `code`, mensagem segura e `request_id`. Endpoints de controle:

| Método e rota                                        | Comportamento                                                                                                                                                                                                 |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `POST /v1/runs`                                      | Persiste admission/lifecycle, policy e loop antes de retornar `202`; chave idempotente e identidade precisam ser estáveis.                                                                                    |
| `GET /v1/runs/{run_id}`                              | Retorna apenas IDs de correlação, estado, sequência e provider/modelo.                                                                                                                                        |
| `GET /v1/runs/{run_id}/events`                       | Reproduz eventos persistidos por SSE e continua consultando o log até um estado terminal. `Last-Event-ID` retoma após um evento armazenado; gaps são enviados com o nome `gap`.                               |
| `POST /v1/runs/{run_id}/tool-results/{tool_call_id}` | Confere run, turno, call ID, tool, schema de saída, tamanho e efeito declarado pelo adapter antes de persistir e avançar o loop. Repetição idêntica é idempotente; conteúdo divergente conflita.              |
| `POST /v1/runs/{run_id}/reconcile/{tool_call_id}`    | Registra o resultado de uma reconciliação feita pelo consumidor para uma chamada em `recovery_required`. Exige um `ToolResult` correlacionado com `effect_state` conhecido; não executa nem repete o adapter. |
| `POST /v1/runs/{run_id}/approvals/{approval_id}`     | Registra grant validado e limitado ao binding; recusa ou grant inválido não libera execução.                                                                                                                  |
| `POST /v1/runs/{run_id}/cancel`                      | Persiste cancelamento local; chamada remota ou adapter possivelmente ativo leva a `recovery_required`.                                                                                                        |

O request de run inclui `identity`, `request`, `provider`, `model`, `tools` e policy opcional. O provider e modelo são escolhidos apenas da allowlist configurada; endpoint, headers e credenciais não podem vir no request. Tool schemas são self-contained JSON Schema e os argumentos são validados pelo harness antes de serem incluídos em `tool_call_requested`.

Exemplo de envio:

```http
POST /v1/runs HTTP/1.1
Authorization: Bearer <service-token>
Idempotency-Key: turn-42
Content-Type: application/json
```

O header `Idempotency-Key` precisa corresponder a `identity.idempotency_key` no JSON; divergência ou ausência retorna `422`. Exemplo mínimo de corpo sem tools:

```json
{
  "identity": {
    "contract_version": 1,
    "run_id": "run-42",
    "idempotency_key": "turn-42",
    "thread_id": "thread-7",
    "turn_id": "turn-42",
    "actor_id": "user-3",
    "scope_id": "vectora-bot-production",
    "capabilities": []
  },
  "request": {
    "contract_version": 1,
    "model": "gpt-4.1-mini",
    "messages": [{ "role": "user", "content": "Olá" }]
  },
  "provider": "openai",
  "model": "gpt-4.1-mini",
  "tools": []
}
```

Um request malformado usa o formato de erro estável, por exemplo `{"code":"invalid_request","message":"request is invalid","request_id":"req-…"}`. Requests aceitos respondem `202` com `run_id`, `status` e `query_url`.

Após receber `tool_call_requested`, o consumidor executa seu adapter autorizado e envia `ToolResult` correlacionado em `/tool-results/{tool_call_id}`. O servidor nunca interpreta argumentos como shell, filesystem, Git ou efeito externo. Se o processo reiniciar durante chamada ao provider/tool, a inicialização muda estados incertos para `recovery_required`; não repete efeitos automaticamente. Quando um efeito de tool precisa de reconciliação, o consumidor verifica o sistema externo e envia o resultado conhecido ao endpoint `/reconcile`; só então o ciclo continua.

SSE desconectado não cancela a run. Os eventos v2 preservam envelope, sequência e timestamp do contrato de conversa e adicionam a chamada de tool com argumentos já validados. Leitores do SQLite ainda aceitam eventos v1 persistidos.

## Limites da primeira versão

O bearer é uma credencial de serviço compartilhada, não identidade de produto, RBAC ou isolamento por usuário. Providers configurados são protocolos individuais; fallback entre providers não é automático. O servidor não promete exactly-once, não afirma que o cancelamento local parou uma geração remota e exige reconciliação explícita quando o estado de efeito é incerto. Providers reais são necessários para uma integração externa; testes de rota devem usar stores temporários e não dependem de rede pública.

## Operação e observabilidade

`GET /health/live` verifica o processo HTTP. `GET /health/ready` verifica o SQLite local e os probes marcados como obrigatórios. Os probes são opcionais, executam GET com timeout, não seguem redirecionamentos e têm cache de cinco segundos. Sem probes, readiness depende apenas do SQLite. Configure somente endpoints confiáveis, sem credenciais na URL.

```toml
observe_provider_stream = true

[readiness_probes.model]
url = "http://127.0.0.1:8080/health"
timeout_ms = 1000
required = false
```

As rotas abaixo exigem o bearer de serviço.

| Rota                               | Conteúdo                                                                                                                             |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| `GET /v1/operations/status`        | Contadores e duração agregada de admissão, provider, ferramentas e aprovações, tokens, custo informado pelo provider e recuperações. |
| `GET /v1/operations/dependencies`  | Estado dos probes por nome, duração e obrigatoriedade.                                                                               |
| `GET /v1/runs/{run_id}/operations` | Identidade da run, escopo, política, versão, flags e seleções de modelo persistidas.                                                 |

As métricas são locais ao processo e reiniciam com ele. Admissão é imediata, sem fila interna. Rejeições por capacidade são contadas separadamente. A duração de ferramenta e aprovação é medida enquanto o processo permanece ativo, portanto um reinício pode perder a amostra. O custo informado é somado quando o valor é válido. O contrato não identifica a moeda. A soma pode misturar unidades de providers diferentes e não deve ser usada como valor financeiro consolidado.

Com `observe_provider_stream`, providers OpenAI-compatible e nativos usam streaming interno para medir o primeiro conteúdo observável, incluindo texto, raciocínio ou chamada de ferramenta. O evento de saída observada é persistido antes de continuar a leitura. Candle e chamadas não streaming não fornecem essa medida. A resposta da run continua seguindo o contrato existente.

O token de serviço autoriza o host para um escopo configurado. O host deve autenticar o usuário e fornecer a identidade e a política confiáveis. Execute uma instância e credenciais por escopo. Para acesso remoto, termine TLS em um proxy confiável e restrinja acesso de rede. Um arquivo `service_token_file` permite rotação atômica sem reiniciar o servidor. Evite colocar prompts, tokens e dados pessoais em identificadores, nomes de probes e nomes de modelo.

Os arquivos de token devem ser regulares. Pipes e dispositivos são recusados. Em Unix, configure permissões como `0600` ou `0400`. No Linux, links relativos são resolvidos dentro do diretório configurado, permitindo rotação por volumes projetados. Em outros Unix, links no último componente são recusados.
