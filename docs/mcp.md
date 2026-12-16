# Cliente MCP

O módulo `mcp` conecta servidores por stdio ou HTTP com respostas JSON e SSE. O host cria o transporte, inicializa o cliente e descobre ferramentas com paginação. A versão negociada é 2025-03-26.

O host define capacidade, efeito e timeout ao converter cada ferramenta em `ToolContract`. A execução deve passar pelas verificações de política e aprovação do harness antes de entregar a decisão ao cliente. O transporte não autentica o host. O token HTTP é opcional e deve vir do gerenciador de credenciais do host. O host encerra o cliente ao terminar. O cliente HTTP não segue redirecionamentos.
