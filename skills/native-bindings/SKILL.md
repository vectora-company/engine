# Bindings PyO3 e N-API

## Quando usar

Use ao alterar `bindings/python/` ou `bindings/typescript/` e suas fronteiras nativas.

## Diretrizes

- Trate Rust core como implementação canônica. Binding converte tipos e expõe a API; não replique algoritmo, provider, storage nem regra de runtime.
- Atualize somente bindings afetados e mantenha mapeamento explícito de valores, erros, eventos, cancelamento e opções. Uma superfície parcial não prova paridade integral.
- Valide dados ao cruzar FFI e preserve semântica de `None`/`null`, inteiros, strings, bytes, enums e resultados assíncronos.
- Em PyO3/N-API, confira ownership, lifecycle, thread safety, runtime Tokio e conversão de erro. Não bloqueie runtime assíncrono nem retenha referência inválida através da fronteira.
- Atualize fixtures/conformance para representar o subconjunto realmente compartilhado. Não enfraqueça o teste para ignorar uma divergência entre core e binding.
- Mantenha manifests e lockfiles de cada binding sincronizados com seus gerenciadores oficiais.

## Verificação

Use `scons build-python` e/ou `scons build-typescript`; rode `uv run pytest` e `pnpm --dir bindings/typescript typecheck && pnpm --dir bindings/typescript test` conforme o binding alterado.
