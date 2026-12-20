# ACP

O binário `vectora-engine-acp` expõe JSON-RPC 2.0 por stdio e encaminha os turnos ao engine-server. Negocia ACP v1, cria sessões duráveis, transmite eventos de texto e ferramentas e encaminha decisões explícitas de permissão. O cancelamento é enviado ao servidor.

Configure `ENGINE_SERVER_URL`, `ENGINE_SERVER_TOKEN` e `ENGINE_ACP_RUN_TEMPLATE`. A última variável aponta para um arquivo JSON de criação de run com identidade, provider, model, request e tools válidos para o servidor. O adaptador substitui identificadores e mensagens a cada turno. Proteja o arquivo e a variável de token como credenciais do host.

As sessões são persistidas no engine-server e aceitam apenas conteúdo textual. O host deve fornecer a execução de ferramentas e seus resultados ao engine-server quando o template incluir ferramentas. O adaptador não instala servidores MCP recebidos do cliente. Após reinício, envie `session/load` com o identificador original. O adaptador
reconstitui mensagens e rodadas de ferramentas e retoma o acompanhamento de
uma admissão pendente com a mesma identidade. Uma falha de transporte conserva
a reserva do turno para recuperação. O servidor precisa manter seu banco SQLite.
A carga rejeita servidores MCP enviados pelo cliente. O host configura as
ferramentas no servidor. Os limites de quadro stdio e SSE são 2 MiB e 4 MiB,
respectivamente. A conexão SSE usa cursor e tenta reconectar até três vezes.
