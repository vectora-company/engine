# Bindings Python e TypeScript

Python e TypeScript/Node chamam o núcleo Rust: PyO3 expõe a extensão Python; N-API expõe o addon Node. As camadas de linguagem mapeiam tipos e operações, não mantêm loops de agente ou protocolos de provider independentes.

## Superfície

Os bindings expõem APIs de chat, LLM, harness e storage. Os exports são definidos em bindings/python/python/vectora_engine/**init**.py e bindings/typescript/src/index.ts. Tipos e funções exatos devem ser conferidos nesses arquivos; este guia descreve domínios, não substitui assinaturas.

As fixtures compartilhadas em tests/fixtures cobrem parte dos contratos. Elas não demonstram que todas as funções e erros são idênticos em todas as linguagens.

## Python

O pacote usa maturin/PyO3. APIs de I/O são assíncronas; streams são consumidos com async for. A versão mínima declarada está em bindings/python/pyproject.toml. O CI configura uma versão de Python fixada no workflow, que pode ser superior ao mínimo do pacote.

## TypeScript e Node

O pacote usa N-API-RS e TypeScript. Operações de I/O retornam Promises; streams têm lifecycle explícito quando disponíveis. package.json declara versões suportadas de Node e alvos binários configurados. Configuração de alvos não prova publicação de binários para cada plataforma.

## Distribuição

Manifests, versões, targets e scripts de build estão nos diretórios dos bindings. Build local e configuração de publicação não comprovam release em PyPI ou npm. Confirme registries e releases oficiais antes de anunciar disponibilidade.
