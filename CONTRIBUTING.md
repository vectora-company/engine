# Contribuindo com a Vectora Engine

Obrigado por contribuir. A Engine é um workspace Rust com bindings Python e TypeScript/Node; mudanças devem seguir os contratos do core e deixar claro quais consumidores e integrações foram validados. Leia também [AGENTS.md](AGENTS.md) antes de editar.

## Antes de propor uma mudança

Confira o código, os testes e o estado remoto de issues/PRs. Mudanças de funcionalidade ou contrato devem partir de uma spec em issue pública, com objetivo, exclusões, exemplos de entrada e saída, critérios de aceite de sucesso e erro, riscos e plano de validação. A issue deve estar pronta e aceita por um mantenedor antes de iniciar a implementação. Correções pequenas e óbvias podem dispensar issue; mudanças visíveis, de contrato, segurança ou várias áreas precisam de spec.

Issue não é prova de implementação. A implementação canônica compartilhada fica no núcleo Rust (`crates/vectora-engine`); os bindings devem expor os contratos sem replicar providers ou runtime. O CLI é consumidor do core e não substitui a aplicação nem o harness.

## Preparar o ambiente

Confira versões e pré-requisitos nos manifests e no workflow CI:

- Rust stable; MSRV declarado `1.95` em `Cargo.toml`; `rust-toolchain.toml` instala `rustfmt` e `clippy`.
- `protoc`, necessário à cadeia de dependências de LanceDB.
- Python `>=3.13` para os projetos Python.
- Node `>=22.13` e pnpm `11.5.0` para TypeScript/Node.
- Podman para baixar as imagens de serviços de desenvolvimento usadas por integração.

Em Linux, `./dotfiles.sh --check` diagnostica dependências de sistema e `./dotfiles.sh` prepara a toolchain quando necessário. Na raiz, `scons install` verifica Rust e `protoc`, busca dependências Cargo, compila e registra `engine-cli`, sincroniza todos os grupos uv, instala dependências pnpm, instala o sidecar NATS fixado e baixa as imagens de PostgreSQL, Qdrant, Redis, NATS e FalkorDB indicadas em `SConstruct`. O comando prepara dependências; não inicia os containers.

## Build, lint e testes

Execute da raiz:

| Comando                  | O que verifica ou produz                                                       |
| ------------------------ | ------------------------------------------------------------------------------ |
| `scons build`            | Core Rust, CLI, wheel Python e addon/pacote TypeScript.                        |
| `scons build-core`       | Crate `vectora-engine` com todas as features em release e CLI.                 |
| `scons build-python`     | Binding Python/PyO3 e CLI.                                                     |
| `scons build-typescript` | Binding TypeScript/N-API e CLI.                                                |
| `scons lint`             | `cargo fmt`, Clippy, rustdoc, Ruff, ty, Bandit, oxlint e typecheck TypeScript. |
| `scons tests`            | Testes Cargo, pytest, build do addon TypeScript e testes Node.                 |
| `scons ci`               | Instalação, build, lint e testes agregados.                                    |
| `scons clean`            | Limpa `target`, logs SCons e saídas TypeScript descritas no `SConstruct`.      |

Verificações direcionadas úteis:

```bash
cargo fmt --all -- --check
cargo test -p vectora-engine --all-features --locked
uv run pytest
pnpm --dir bindings/typescript typecheck
pnpm --dir bindings/typescript test
```

Use o comando mais restrito que cubra o diff, e consulte `docs/development.md` e `.github/workflows/ci.yml` para detalhes. Testes de Redis, NATS, PostgreSQL ou Qdrant dependem de endpoint/configuração. Se não executam por falta de serviço, registre como não executados, não como aprovados. A matriz remota em Linux/macOS/Windows e o job de MSRV são verificações adicionais.

## Regras de implementação

### Congelamento dos bindings Go

Os bindings em `bindings/go/` estão congelados por decisão do projeto. Preserve
o código existente e não amplie APIs, paridade, testes de funcionalidades ou
distribuição Go durante mudanças no core. Registre eventuais incompatibilidades
identificadas e consulte os mantenedores antes de retomar o desenvolvimento.
As regras de atualização dos bindings ativos continuam valendo para Python e
TypeScript/Node.

### Regras gerais

1. Mantenha a lógica compartilhada no core Rust e atualize cada binding ativo afetado, sem criar divergência de comportamento silenciosa.
2. Preserve compatibilidade e versionamento dos contratos. Se a alteração for incompatível, explique migração e impacto aos consumidores.
3. Cubra casos de sucesso, erros, limites e falhas relevantes. Inclua cancelamento, retry, concorrência, restart e recuperação quando fizerem parte do contrato.
4. Não transforme contratos do harness em garantias de autenticação, sandbox, exactly-once ou parada de efeitos remotos; essas responsabilidades dependem do host/adapters.
5. Trate mensagens, eventos, erros e logs como fronteiras de dados: redija credenciais e conteúdo sensível.
6. Não introduza `unsafe` no core. Avalie ownership e lifecycle com cuidado nas extensões PyO3 e N-API.
7. Declare dependências nos manifests adequados e gere lockfiles com as ferramentas oficiais. Revise o diff completo de lock antes de enviar.
8. Atualize docs de referência quando mudar superfície pública, sem afirmar que um provider/backend foi validado além dos testes executados.

## Pull requests

Use Conventional Commits: `feat:`, `fix:`, `docs:`, `refactor:`, `chore:`, `test:` ou `ci:`. Títulos e descrições são em português. Explique o comportamento, decisões relevantes, limites e validações executadas; indique comandos que falharam ou foram omitidos.

Quando houver spec, relacione a issue no corpo com uma linha isolada: `Closes #N`, `Refs #N` ou `Spec: #N`. Não acrescente números de issue/PR, planos de Sprint/Fase/Bloco, nem referências a ferramentas ou revisores de IA em título/descrição. Para uma correção sem issue, descreva a reprodução e a cobertura que a evita.

Branches empilhadas devem apontar para a base correta; confira PRs e CI atuais no GitHub antes de publicar. Não aprove PR nem abra issue sem autorização. Antes de commitar, confira `git status`, diff e stage, inclua apenas arquivos pretendidos e remova segredos/artefatos gerados.

## Licença, segurança e conduta

O projeto está sob AGPL-3.0-only. Novas dependências precisam ser compatíveis e aparecer nas notas de terceiros geradas pelo projeto, nunca editadas manualmente. Contribuições de terceiros requerem o aceite descrito em `CLA.md`. Vulnerabilidades devem seguir [SECURITY.md](SECURITY.md), não uma issue pública. Respeite [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
