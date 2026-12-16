# ACP

O binário `vectora-engine-acp` expõe JSON-RPC 2.0 por stdio e encaminha os turnos ao engine-server. Negocia ACP v1, cria sessões em memória, transmite eventos de texto e ferramentas e encaminha decisões explícitas de permissão. O cancelamento é enviado ao servidor.

Configure `ENGINE_SERVER_URL`, `ENGINE_SERVER_TOKEN` e `ENGINE_ACP_RUN_TEMPLATE`. A última variável aponta para um arquivo JSON de criação de run com identidade, provider, model, request e tools válidos para o servidor. O adaptador substitui identificadores e mensagens a cada turno. Proteja o arquivo e a variável de token como credenciais do host.

A sessão é local ao processo e aceita apenas conteúdo textual. O host deve fornecer a execução de ferramentas e seus resultados ao engine-server quando o template incluir ferramentas. O adaptador não instala servidores MCP recebidos do cliente. Reiniciar o processo perde o histórico local.
