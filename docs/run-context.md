# Contexto da run

O host pode fornecer `context` na criação de uma run. O contrato v1 contém `scope_id`, `revision` e `layers`. Cada camada tem nome e mapas de instruções, skills e configuração. A última camada vence para uma mesma chave. O escopo precisa coincidir com o configurado no servidor.

A resolução limita quantidade e tamanho, gera um digest determinístico e registra o snapshot na run. Instruções e skills são inseridas antes das mensagens originais. Configuração permanece como metadado e não concede permissões. O host deve autenticar a origem das instruções antes de enviá-las.
