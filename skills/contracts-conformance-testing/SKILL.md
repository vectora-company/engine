# Contratos, conformance e TDD na Engine

## Quando usar

Use em mudanças públicas, eventos, schemas, serialização, erros e comportamento exposto pelos bindings.

## Fluxo de teste

1. Descreva o contrato com exemplos válidos, inválidos, limites e compatibilidade.
2. Escreva primeiro um teste de regressão para bug; para comportamento novo, cubra sucesso e erro antes de alterar a implementação.
3. Rode a fatia correspondente em RED, implemente o mínimo GREEN e refatore com as assertions preservadas.
4. Atualize testes Rust e conformance de Python/TypeScript quando os consumidores cruzarem a fronteira alterada.
5. Separe comportamento confirmado em fixtures do que depende de serviços externos ou de integração real.

## Padrões e comandos

- Rust: testes unitários/integrados e doctests conforme o crate; `cargo test -p vectora-engine --all-features --locked` quando aplicável.
- Python: `uv run pytest`; tipagem `uv run ty check utils bindings/python` e lint conforme `docs/development.md`.
- TypeScript: `pnpm --dir bindings/typescript typecheck` e `pnpm --dir bindings/typescript test`.
- Integrações Redis/NATS/PostgreSQL/Qdrant/FalkorDB exigem endpoints descritos em `docs/development.md`; retorno antecipado não é prova de integração.
- Não afirme cobertura, paridade ou garantia de runtime maior que os cenários executados demonstram.
