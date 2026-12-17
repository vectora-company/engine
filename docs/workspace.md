# Workspace local

A API Rust `workspace::Workspace` usa descritores de diretório e `openat2`
no Linux. Caminhos absolutos, links simbólicos, montagens externas e nomes
sensíveis são recusados. Plataformas sem a garantia equivalente recusam acesso.
A leitura exige arquivos regulares sem links físicos e limita o tamanho.

A prévia retorna um diff e o SHA-256 do conteúdo atual. A substituição grava
um arquivo temporário, sincroniza e renomeia no diretório aberto. Sem hash
esperado, somente a criação de arquivo novo é permitida. Escritores da Engine
coordenam por lock no diretório. Escritores externos precisam respeitar esse
lock para garantir comparação e troca sem corrida.

```sh
engine-cli workspace preview <root> <path> <content-file>
engine-cli workspace replace <root> <path> <sha256|new> <content-file> --confirm
```

O servidor permite configurar `workspace_root` e habilitar separadamente
`workspace_writes`. As rotas autenticadas são `/v1/workspace/read`,
`/v1/workspace/preview` e `/v1/workspace/replace`. A última exige
`confirmed: true` e aceita `expected_sha256` nulo para criação.
As ferramentas oferecidas ao modelo permanecem somente leitura até o host
implementar aprovação por chamada para efeitos de escrita.

## Execução isolada

No Linux, `workspace test` copia somente os arquivos explicitamente indicados
para um snapshot privado. Bubblewrap isola rede e processos, e `prlimit`
limita memória e CPU. O processo recebe limites de tempo e saída. As alterações
no snapshot são descartadas. São necessários `/usr/bin/bwrap`,
`/usr/bin/prlimit` e namespaces de usuário habilitados.

```sh
engine-cli workspace test <root> /usr/bin/cat --confirm file.txt -- file.txt
```

O servidor aceita `workspace_executables` como lista de caminhos permitidos e
expõe `POST /v1/workspace/test` com confirmação explícita. O host seleciona
arquivos e argumentos. A execução não recebe credenciais do ambiente.
