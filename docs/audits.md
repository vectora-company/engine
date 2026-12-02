# Auditorias da Vectora Engine

## Fotografia do estágio inicial

**Data do registro:** 9 de novembro de 2026

**Base examinada:** `main` no commit `43a26552194d979f64d2fe12f1464f14f23f07a2`

Este é um registro histórico, não uma descrição do checkout atual. Ele cobre o estágio inicial do núcleo Rust, providers, contratos iniciais do harness e verificações disponíveis naquele snapshot.

### Núcleo e distribuição

O workspace Cargo e o crate Rust já estabeleciam Rust como implementação canônica. `SConstruct`, utilitários, pre-commit e CI formavam o fluxo de build e verificação. Os bindings Python/PyO3 e TypeScript/N-API encaminhavam operações ao mesmo núcleo. Havia contratos JSON versionados e fixtures locais, mas isso não demonstrava publicação em crates.io, PyPI ou npm.

### Providers e modelos

O snapshot incluía chat OpenAI-compatible, extensões para gateways, adapters nativos Anthropic, Gemini e Cohere, streaming e fallback explícito. A regra distinguia falhas temporárias e permanentes, evitando repetir resposta após saída parcial. Embeddings e rerank cobriam providers selecionados, incluindo OpenAI-compatible, OpenRouter, Cohere, Voyage e Ollama.

O inventário não provava paridade integral entre providers, modalidades ou bindings. Também não implicava suporte universal a visão, áudio, vídeo, Decision Model ou modelos específicos.

### Harness e tools

Os contratos iniciais incluíam lifecycle em memória, montagem de turnos a partir de stream, schemas/capabilities de tools, validação/dispatch e coordenação entre rodadas do modelo e resultados de tools. O host continuava responsável por executar adapters, autenticar identidade, autorizar ações e persistir estado durável. Esses contratos não constituíam sandbox nem runtime de produto completo.

### Limites observados

Na base auditada, storage vetorial/relacional, ledger durável, RAG, publicação dos pacotes e adoção pelo Vectora/GH Bot não estavam demonstrados. Planos e specs da época eram intenção, não evidência de implementação. O snapshot não provava equivalência com o backend Python nem vantagem de performance; isso exigiria conformidade e benchmarks reproduzíveis.

### Evidência daquela execução

A auditoria inspecionou a cadeia de commits da base e os arquivos alterados. O `scons ci` registrado executou lint para Rust/Python/TypeScript, 44 testes Rust, 89 Python e 17 TypeScript. Esses números descrevem exclusivamente aquele ambiente e revisão. Os testes unitários de fallback cobriam categorias temporárias, permanentes e posição do candidato.

Não reutilize essas contagens como gates ou estado atual. Toda afirmação sobre o código presente precisa ser revalidada contra a revisão e o ambiente atuais.
