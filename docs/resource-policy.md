# Política de ferramentas e recursos

O registro compartilhado associa cada nome a um proprietário, contrato e regra
de recurso. Nomes duplicados e alterações de contrato são recusados. O host
instala os contratos e seleciona quais estarão disponíveis em cada run.

No servidor, configure `trusted_tools` com entradas contendo `owner`,
`contract` e `resource`. Cada contrato contém versão, schemas, capacidade,
timeout, efeito e idempotência. Uma regra pode ser `unrestricted`,
`workspace_path` com argumento e prefixos, ou `https_origin` com argumento
e origens HTTPS. A ausência de um registro impede a seleção da ferramenta.
O cliente deve enviar o digest e a revisão da política configurada ao fornecer
uma política própria. O servidor usa a política do registro quando ela é omitida.

O operador define `minimum_approval_mode`, com padrão `require_all_effects`.
Solicitações não podem reduzir essa exigência. A aprovação vincula chamada,
argumentos, identidade, escopo, contrato e política. O armazenamento permite
revogar uma aprovação antes da execução e impede seu uso posterior.

A CLI exige aprovação interativa para MCP. O executor continua responsável por
aplicar limites reais de arquivos, rede e tempo. Regras de origem verificam
URLs e portas, mas o executor deve controlar DNS e redirecionamentos. Uma
declaração de leitura de um servidor MCP não garante ausência de efeitos.

O servidor oferece `/v1/workspace/read`, `/list`, `/preview`, `/replace`
e `/test` sob o prefixo `/v1/workspace`. A raiz é configurada pelo operador.
Escritas exigem `workspace_writes` e confirmação. Testes exigem confirmação
e um executável presente em `workspace_executables`.
