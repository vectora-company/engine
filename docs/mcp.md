# Cliente MCP

O módulo `mcp` conecta servidores por stdio ou HTTP com respostas JSON e SSE. O host cria o transporte, inicializa o cliente e descobre ferramentas com paginação. A versão negociada é 2025-03-26.

O host define capacidade, efeito e timeout ao converter cada ferramenta em `ToolContract`. A execução deve passar pelas verificações de política e aprovação do harness antes de entregar a decisão ao cliente. O transporte não autentica o host. O token HTTP é opcional e deve vir do gerenciador de credenciais do host. O host encerra o cliente ao terminar. O cliente HTTP não segue redirecionamentos.

O cliente também oferece `resources`, `prompts`, `read_resource` e
`get_prompt`. Os catálogos têm paginação limitada e rejeitam identidades
duplicadas. O host deve autorizar a URI ou o prompt antes da leitura e tratar
o conteúdo recebido como dados externos.

`ReconnectingMcpClient` refaz a inicialização antes de uma nova chamada após
falha de transporte. O catálogo de ferramentas precisa permanecer idêntico ao
registrado. Uma chamada interrompida pode ter produzido efeitos e seu resultado
é sinalizado como incerto, sem repetição automática. O host fornece uma fábrica
de transportes para obter credenciais atualizadas quando necessário.

A inicialização exige `serverInfo` e a versão suportada `2025-03-26`.
A identidade e o catálogo são comparados na reconexão. O catálogo também é
consultado antes de cada invocação, inclusive em conexões ativas. Uma mudança
exige novo registro e autorização pelo host. O cliente limita cada quadro a
4 MiB e aplica o timeout configurado a cada troca.

Para HTTP, `HttpTransport::with_credential` aceita um
`OAuthCredential` vinculado ao escopo do host. Em HTTP 401, a credencial pode
ser renovada sob a trava do armazenamento. A chamada original não é repetida.
O transporte aceita respostas JSON e SSE. O host pode fornecer um bearer estático
por `HttpTransport::new`. A CLI aceita `http_url` e, opcionalmente,
`bearer_env` no registro MCP, ou `program` e `args` para stdio.
