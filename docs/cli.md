# CLI da Engine

A CLI usa os clientes de chat, o acumulador de streams, o loop de ferramentas e
o ledger SQLite da Engine. A configuração fica em
`$XDG_CONFIG_HOME/vectora/engine-cli/config.json` ou em
`~/.config/vectora/engine-cli/config.json`. A variável `ENGINE_CLI_CONFIG`
permite escolher outro arquivo.

## Comandos

```bash
engine-cli setup
engine-cli chat
engine-cli run "Quanto é 2 + 3?"
engine-cli session list
engine-cli session resume ID
engine-cli decide "O ticket precisa de revisão?"
```

O chat aceita `/help`, `/tools`, `/session`, `/new` e `/exit`. Ctrl+C durante
um turno interrompe a requisição local. O histórico só é gravado após um turno
concluído. As sessões ficam em `sessions/` ao lado da configuração e podem
conter dados sensíveis. Restrinja o acesso ao diretório e faça backups conforme
a política local.

## Ferramentas de workspace

Ative a leitura do diretório desejado no arquivo de configuração com
`engine-cli set workspace /caminho/do/projeto`. O modelo recebe
`workspace_list` e `workspace_read`. Caminhos devem ser relativos à raiz.
Links simbólicos, diretórios de credenciais e extensões de chave conhecidas são
recusados. Cada leitura aceita até 64 KiB de UTF-8 e cada listagem até 200
entradas. Revise o conteúdo do workspace antes de enviá-lo ao provedor de modelo.

## MCP

A configuração aceita servidores stdio executados diretamente, sem shell. Exemplo

```json
{
  "mcp": [
    {
      "program": "/caminho/do/servidor",
      "args": ["--stdio"],
      "tools": ["lookup"]
    }
  ]
}
```

Somente nomes explicitamente selecionados são registrados. O operador deve
verificar o executável. Ferramentas MCP exigem aprovação interativa para cada
chamada, pois a declaração de leitura do servidor não comprova ausência de efeitos.
Sem terminal interativo, a chamada é recusada. O campo antigo `read_only_tools`
é aceito como alias de `tools`. A calculadora está disponível por padrão.

## Inferência local com Candle

Compile a CLI com a feature opcional e informe um GGUF Llama e seu tokenizer
compatível. O prompt é enviado como texto ao tokenizer, incluindo o template
de conversa quando o modelo exigir.

```bash
cargo build -p engine-cli --features candle --locked
engine-cli candle local-model modelo.gguf tokenizer.json "Olá"
```

Esse comando executa um prompt por vez na CPU. O adapter Candle atual aceita
uma mensagem de usuário e não oferece tool calls ou histórico conversacional.

## Workspace e testes

Configure `workspace` com a raiz do projeto. Por padrão, as ferramentas do
modelo têm acesso de leitura. `workspace_writes: true` habilita prévia e edição
com confirmação interativa. A edição exige o SHA-256 atual ou `null` para criar
um arquivo. O modelo recebe o diff e o digest pela prévia.

`workspace_executables` habilita testes com uma lista de caminhos absolutos
em `/usr/bin`. O comando roda em uma cópia dos arquivos selecionados, com
bubblewrap, rede isolada e limites de tempo, memória e saída. Alterações no
sandbox são descartadas. Sem as dependências Linux necessárias, a execução
falha fechada.

O acesso a arquivos usa resolução Linux por descritores, sem seguir links.
As edições são atômicas e serializadas entre escritores que usam a Engine.
Escritores externos que ignoram o bloqueio não participam da comparação por
digest e podem substituir arquivos durante a edição.
