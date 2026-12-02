# Documentação técnica

Esta documentação descreve o checkout pelo código. Use manifests, fontes e testes como referência primária quando houver diferença.

## Guias

- [Arquitetura](architecture.md): componentes, fluxo de dados, frameworks e fronteiras de responsabilidade.
- [Capacidades](reference/capabilities.md): mapa das APIs existentes no core.
- [Chat e mídia](reference/chat.md): contratos de chat, providers, streaming e conteúdo multimodal.
- [LLM](reference/llm.md): embeddings, rerank, imagens e transcrição.
- [Harness](reference/harness.md): lifecycle, eventos, dispatch, policy, loop e verificação.
- [Storage](reference/storage.md): SQLite, PostgreSQL, vetores, mensagens e graph.
- [Bindings](reference/bindings.md): Python e TypeScript/Node.
- [CLI](reference/cli.md): configuração e uso do engine-cli.
- [Desenvolvimento](development.md): instalação, build, lint, testes e CI.

## Como ler estes documentos

“Implementado” significa que há código no checkout. “Testado” significa que há cobertura para o cenário indicado; não implica que um serviço externo foi usado nesta execução. “Experimental” indica que o projeto não declara a API estável. Não inferimos maturidade de um nome de pacote, issue ou PR.

Não há cópias locais das issues do GitHub neste checkout. Issues descrevem propostas ou trabalho; consulte o código para estado implementado e o GitHub para estado remoto.
