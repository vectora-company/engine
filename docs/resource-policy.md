# Política de recursos de ferramentas

O host pode usar `authorize_tool_dispatch_with_resources` com uma
`ResourcePolicy` por escopo e o registro de proprietários das ferramentas.
O digest da política e sua revisão devem corresponder ao snapshot da run.
Ferramentas sem regra ou com proprietário divergente são negadas.

Regras de caminhos aceitam caminhos relativos e prefixos por componente.
A entrada `*` permite qualquer caminho relativo válido, sujeito às restrições
do executor. Regras HTTPS comparam a origem completa, incluindo a porta.
O executor continua responsável pela abertura segura de arquivos, resolução
de DNS, redirecionamentos e limites de rede.

A CLI aplica a política às ferramentas registradas. O servidor aceita
`resource_policy` e `tool_owners` na configuração e exige que o digest
fornecido na run corresponda à política configurada. Sem configuração de
recursos, o servidor mantém a autorização por capacidade e aprovação.
