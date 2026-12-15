# Rust no core da Engine

## Quando usar

Use para alterar `crates/vectora-engine`, APIs públicas, adapters, harness ou CLI.

## Diretrizes

- Mantenha lógica genérica e contratos reutilizáveis no core Rust. CLI e bindings consomem o core; não duplique runtime por linguagem ou produto.
- Preserve edition, MSRV, features e dependências do workspace em `Cargo.toml`. Use APIs compatíveis com o MSRV declarado e não edite lockfiles manualmente.
- Não introduza `unsafe` no core. Modele invariantes, ownership e lifetimes em tipos; mantenha `unsafe` fora do core conforme a regra existente.
- Use erros tipados e propagação explícita. Não converta erro de programação, cancelamento ou falha de adapter em sucesso vazio.
- Pense em concorrência e lifecycle: cancelamento, timeout, retry, ordenação, idempotência, persistência e recuperação quando forem parte do contrato.
- Use traits e generics para abstrações justificadas pelos consumidores atuais; não acrescente framework ou runtime paralelo sem decisão de arquitetura.
- Documente APIs públicas com semântica e limites verificáveis, sem prometer segurança ou equivalência que o código não garante.

## Verificação

Rode `cargo fmt --all -- --check`, `cargo check -p vectora-engine --all-targets --all-features --locked`, `cargo clippy -p vectora-engine --all-targets --all-features --locked -- -D warnings` e os testes do crate afetado. Valide doctests quando a API pública mudar.
