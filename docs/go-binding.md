# Cliente Go da Engine

O módulo `github.com/vectora-company/engine/bindings/go` conecta aplicações Go ao
`engine-server` por HTTP e SSE. A execução de modelos, ferramentas, políticas e
persistência permanece no runtime Rust do servidor.

## Decisão de integração

Uma ABI C com cgo permitiria chamadas no processo e exigiria distribuição de
bibliotecas por plataforma, compilador C em diversos fluxos e uma política
explícita de memória, callbacks e encerramento. O cliente HTTP reutiliza o
contrato do servidor e funciona com `CGO_ENABLED=0`. O custo é operar um processo
separado, configurar autenticação e lidar com falhas de rede. O cliente não
inicia nem encerra o servidor.

## Uso

Instale Go 1.23 ou superior e disponibilize uma instância do engine-server.
Aponte `engine.New` para a URL do servidor e forneça o token configurado nele.
`CreateRun` envia a identidade e o pedido canônicos. Use `Events` para consumir
eventos até o terminal, `SubmitToolResult` para resultados executados pelo host,
`ResolveApproval` para decisões e `Cancel` para solicitar cancelamento.

```go
client, err := engine.New("http://127.0.0.1:8080", os.Getenv("ENGINE_TOKEN"))
if err != nil {
    return err
}
defer client.Close()
ctx, cancel := engine.RequestContext(context.Background())
defer cancel()
_, err = client.CreateRun(ctx, request)
return err
```

O consumidor fornece `request` com IDs únicos e configuração válida no servidor.
Para uma resposta textual sem ferramentas, `Complete(ctx, request)` cria a run
e agrega os deltas até o terminal `completed`. O método rejeita ferramentas,
eventos de outra run, sequências repetidas, intervenção do host e respostas
incompletas. O limite de texto agregado é 4 MiB. O resultado contém o ID da run.
Se o contexto expirar, a run remota pode continuar. Use `Cancel` com o ID
conhecido e um novo contexto para solicitar cancelamento. Preserve o ID e a
chave de idempotência antes de iniciar para recuperar uma admissão incerta.
O módulo usa Go Modules diretamente a partir do repositório. Nenhuma publicação
de produção foi realizada. O servidor Rust deve ser instalado separadamente.
O CI verifica Linux, macOS e Windows. Outras plataformas ainda não têm validação
no CI.

## Ciclo de vida

O cliente aceita chamadas concorrentes. Cada operação usa seu contexto e cada
stream deve ser fechado pelo consumidor. Cancelar o contexto interrompe a leitura
HTTP, enquanto `Cancel` solicita o cancelamento da execução no servidor.
`Close` libera conexões ociosas. Não há retry automático de operações com
efeitos. Para repetir a criação, preserve a chave de idempotência e siga o
contrato do servidor. Erros HTTP expõem o status sem incluir o corpo da resposta.
Eventos são limitados a 4 MiB por mensagem. O host deve validar e autorizar
resultados e aprovações antes do envio.

## Conformidade com o servidor Rust

O teste de integração inicia o binário real em loopback com SQLite temporário
e um provider HTTP local determinístico. Ele verifica conclusão, repetição
idempotente, conflito e autenticação. Para executá-lo na raiz

```sh
cargo build -p vectora-engine-server --locked
VECTORA_ENGINE_SERVER_BIN="$PWD/target/debug/vectora-engine-server" \
  go -C bindings/go test -race -count=1 -run '^TestRustServerIntegration$' ./...
```

Sem a variável, o teste é ignorado. O CI o executa em Linux e verifica os
testes unitários Go em Linux, macOS e Windows. O servidor escolhe o provider e
suas credenciais pela configuração local. O cliente Go não distribui esses
segredos nem inicia o servidor em produção.
