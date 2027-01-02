# Chat, providers e mídia

A implementação fica em crates/engine-chat/src/chat, reexportada pela fachada como vectora_engine::chat. O contrato inclui mensagens, conteúdo, definições e chamadas de tools, opções de geração, completion, usage e eventos de streaming. A versão está em CHAT_CONTRACT_VERSION.

## Protocolos de chat

| Adapter           | O que o código oferece                                                                                                                         |
| ----------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| OpenAI-compatible | Chat Completions com endpoint configurável e perfis OpenAI e OpenRouter.                                                                       |
| Nativo            | Anthropic Messages, Google Gemini, Cohere Chat v2, Ollama /api/chat e OpenAI Responses. Cada protocolo tem conversão própria.                  |
| llama-server      | Cliente para endpoint compatível com llama.cpp, health/model discovery, chat, Decision Model e operações específicas oferecidas pelo servidor. |
| Laya              | Cliente separado para health e Decision Model SystemOne.                                                                                       |

“Compatível” significa que existe adapter para o wire format configurado; não significa compatibilidade universal de todos os recursos do provider.

## Streaming e fallback

Os clientes de stream retornam eventos tipados. Fallback usa a ordem de candidatos fornecida na configuração. Não troca de provider depois que conteúdo observável foi entregue, para evitar repetir saída. O host continua responsável por deadlines e lifecycle da chamada.

assemble_turn acumula eventos em uma completion canônica. Não armazena histórico nem substitui o event store de conversa.

## Mídia

Os tipos de mídia distinguem referências a assets de bytes temporários. MediaExecutionContext recebe bytes sob controle do consumidor. Requests persistíveis guardam referências; o envelope efêmero serve à chamada atual. A preparação resolve capabilities e limites configurados e pode selecionar representação nativa ou textual conforme o contrato.

Não persista payload inline ou data URL em histórico. O host deve autorizar o asset antes de colocá-lo no contexto. Limites por modalidade e provider são configurações explícitas; não são descoberta infalível das capacidades do modelo.

ToolResult pode conter partes textuais e imagens. O adapter traduz apenas os formatos suportados pelo protocolo; capabilities variam por provider.

## Speech e realtime

O módulo inclui contratos e adapters para síntese/streaming de speech, sessões realtime e chamadas específicas ao llama-server. Verifique o tipo de endpoint e o contrato do adapter antes de assumir paridade entre providers.
