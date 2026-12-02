# APIs de LLM fora do chat

O código está em crates/vectora-engine/src/llm.

## Embeddings

EmbeddingClient implementa protocolos OpenAI-compatible, OpenRouter, Cohere, Voyage e Ollama. O request declara modelo, tipo de entrada, textos e dimensões opcionais. Há fallback configurável e registro de troca de modelo na resposta. A API não implementa ingestão, chunking, indexação ou pipeline de RAG.

## Rerank

RerankClient implementa Cohere, Voyage, OpenRouter e llama-server. A resposta preserva a ordem do provider, com índice e score. Há fallback configurável. Diferenças entre protocolos são validadas; opções não são universalmente intercambiáveis.

## Geração de imagem

ImageGenerationClient fala os protocolos OpenAI Images, OpenAI-compatible opt-in e OpenRouter. Por padrão, a resposta pode conter bytes efêmeros. A gravação opcional usa MediaExecutionContext fornecido pelo consumidor. A API não faz upload permanente por conta própria.

## Transcrição

TranscriptionClient usa o protocolo POST /audio/transcriptions OpenAI ou um endpoint compatível. O request referencia mídia carregada no contexto do consumidor, com formatos como JSON, texto, SRT, VTT e variantes estruturadas previstas pelo tipo. O adapter aplica limite de bytes antes do envio.

Essas APIs não inferem disponibilidade de modelo, credenciais, orçamento ou políticas do produto.
