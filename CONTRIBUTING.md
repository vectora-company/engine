# Contribuindo com a Vectora Engine

A Engine é um workspace Rust com bindings nativos Python e TypeScript/Node. Mudanças devem refletir o comportamento do código e preservar uma única implementação de runtime no core.

## Pré-requisitos

Consulte SConstruct, Cargo.toml, pyproject.toml e bindings/typescript/package.json para requisitos atuais. O CI configura Rust stable, protoc, Python, Node e pnpm. Para preparar serviços de teste local, instale Podman.

Em Linux, dotfiles.sh --check diagnostica o host; dotfiles.sh instala ferramentas de sistema quando necessário. scons install instala dependências travadas, compila e registra engine-cli, instala dependências pnpm, prepara o sidecar NATS e baixa as imagens de serviço fixadas pelo SConstruct. Ele não inicia os containers.

## Comandos locais

- scons build: core, CLI, binding Python e binding TypeScript.
- scons lint: rustfmt, Clippy, rustdoc, Ruff, ty, Bandit, oxlint e typecheck TypeScript.
- scons tests: testes Cargo, pytest, build do addon TypeScript e testes Node.
- scons ci: install, build, lint e tests.
- scons update: atualiza lockfiles conforme as faixas declaradas; revise todo o diff de dependências.

Os comandos e as verificações do CI estão em docs/development.md.

## Regras para mudanças

- Rust é a fonte da lógica compartilhada. Atualize bindings só para expor contratos existentes.
- Para mudança de comportamento, adicione ou atualize testes no domínio e nos bindings aplicáveis.
- Integrações condicionais sem endpoint configurado não contam como executadas.
- Não afirme equivalência de backends além dos cenários cobertos.
- Mensagens de erro devem ser úteis sem expor credenciais ou corpos sensíveis de providers.
- Documente limites reais de cancelamento, retry, durabilidade, segurança e operação.
- Não altere lockfiles manualmente.

## Pull requests

Use Conventional Commits e escreva título e descrição em português. Explique o comportamento entregue, os arquivos relevantes e as verificações executadas. Associe issue pública somente quando houver relação real. Pull requests empilhados devem usar a branch anterior como base; confira a stack atual no GitHub antes de publicar.

Não declare uma API estável apenas porque há um crate, binding, teste ou versão de pacote no manifest.
