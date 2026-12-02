# CLI engine-cli

O CLI em crates/engine-cli é uma ferramenta pequena para configurar e exercitar adapters do core. Não é a aplicação Vectora nem um harness geral de produção.

## Comandos

Sem argumentos, abre o setup na primeira execução e inicia chat quando já há configuração. Há comandos setup, init, show, validate, set, chat, decide e help. A ajuda do binário lista os argumentos atuais.

O chat ReAct aceita apenas a ferramenta local calculator, com expressão aritmética limitada e quantidade máxima configurável de rodadas de tools. Isso exercita a sequência provider/tool, não executa tools arbitrárias.

## Configuração e segredos

O caminho pode ser passado por argumento ou ENGINE_CLI_CONFIG. O padrão usa XDG_CONFIG_HOME; na ausência, usa HOME/.config/vectora/engine-cli/config.json.

A configuração guarda referências a nomes de variáveis para API keys, não os valores. secrets.json é arquivo JSON separado, sem criptografia; no Unix o modo é 0600. Variável de ambiente tem precedência. O setup de chat usa ENGINE_API_KEY como nome padrão e não persiste valor vazio. Chaves do Decision Model têm configuração própria.

## Providers do wizard

O setup contempla llama-server/Laya, Ollama, OpenAI Chat Completions, OpenAI Responses, OpenRouter, Anthropic, Google, Cohere e endpoint OpenAI-compatible. Configurar sem servidor/modelo disponível não comprova inferência de ponta a ponta.
