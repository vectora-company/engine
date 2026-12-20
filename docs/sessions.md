# Sessões duráveis

CLI e engine-server usam `storage::sqlite::sessions` sobre o ledger SQLite.
Cada sessão tem escopo, identidade, histórico ordenado e versão. Escritas usam
versão esperada e chave de idempotência. Uma sessão aceita um turno ativo por
vez. Repetir a mesma chave e conteúdo recupera a escrita original.

## Compartilhar sessões

A CLI usa `sessions.sqlite3` ao lado de sua configuração por padrão. Para
compartilhar com o servidor, configure o mesmo arquivo e o mesmo escopo nos
dois processos. No servidor, use `sqlite_path` e `scope_id` na configuração.
Na CLI, por exemplo

```sh
export ENGINE_SESSION_DB=/caminho/privado/engine.sqlite3
export ENGINE_SESSION_SCOPE=meu-escopo
engine-cli session list
engine-cli session resume <id>
```

O escopo padrão da CLI é `engine-cli`. Proteja o arquivo e seus diretórios
com permissões locais. O acesso direto ao SQLite concede acesso aos dados do
arquivo. O servidor usa seu escopo configurado e autentica suas rotas.

A CLI importa sessões antigas de `sessions/<id>.sqlite3` ao listar ou
retomar no escopo padrão. A importação preserva as entradas e usa chaves
estáveis para permitir repetição após interrupção. Os arquivos antigos ficam
no lugar. A importação automática não cruza escopos.

## Turnos e recuperação

O início do turno e a mensagem do usuário são gravados juntos antes de chamar
o modelo. A conclusão grava as mensagens, inclusive chamadas e resultados de
ferramentas, e libera a sessão em uma única entrada. Falha ou interrupção
deixa o turno ativo. Nenhum efeito externo é repetido automaticamente.

```sh
engine-cli session inspect <id>
# Depois de verificar e reconciliar os efeitos externos do turno
engine-cli session abandon <id> <run-id> --reconciled
```

O abandono preserva o histórico. Se houver resultados recuperáveis, o host
pode registrá-los com as entradas do turno antes de encerrá-lo.

## Servidor

O engine-server oferece `GET/POST /v1/sessions` e
`GET/POST /v1/sessions/{session_id}/entries`. A leitura aceita `after`
como sequência exclusiva. A escrita recebe `expected_version`,
`idempotency_key` e `entry`. O host registra `turn_started` com `run_id`
e mensagem, e `turn_finished` com o mesmo identificador, mensagens e
resultado. Os contratos anteriores `run_started`, `run_finished` e
`messages` continuam disponíveis.

## Continuação de um turno interrompido

`engine-cli session inspect <id>` mostra o checkpoint ativo. Se houver
ferramentas pendentes, verifique os efeitos externos e grave cada resultado
confirmado com `engine-cli session reconcile <id> <arquivo.json>`. O arquivo
deve conter um `ToolResult` com os identificadores do checkpoint e um estado
de efeito conhecido. Depois, `engine-cli session continue <id>` reproduz o
histórico confirmado e continua do próximo passo.

Tentativas do provedor têm identidade própria. Uma tentativa que já expôs
saída ou ficou interrompida não é repetida automaticamente. Se não houver
checkpoint seguro para continuar, reconcilie os efeitos e use o comando de
abandono. O ledger preserva as transições anteriores.
