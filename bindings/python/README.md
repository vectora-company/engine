# Binding Python

O pacote `vectora-engine` expõe para Python parte das APIs Rust do crate `vectora-engine`, por uma extensão nativa construída com PyO3 e maturin. O pacote de alto nível converte valores, fornece anotações e encaminha as operações; não contém implementações Python paralelas dos protocolos ou do loop do harness.

## Superfície e estrutura

- `python/vectora_engine/__init__.py` reúne a API importável e aliases de tipos.
- `python/vectora_engine/_native.pyi` descreve tipos e funções exportados pela extensão.
- `native/src/lib.rs` registra módulos e funções PyO3 e adapta chamadas ao core Rust.
- `pyproject.toml` define metadados, versão, requisito mínimo Python e configuração maturin.

Os domínios expostos incluem chat, providers, streaming, APIs de LLM, partes do harness e storage. A lista concreta de símbolos e assinaturas tipadas está nos arquivos acima; veja também a [referência dos bindings](../../docs/reference/bindings.md) e guias de [chat](../../docs/reference/chat.md), [LLM](../../docs/reference/llm.md), [harness](../../docs/reference/harness.md) e [storage](../../docs/reference/storage.md).

O contrato Rust compartilhado e as fixtures em `tests/fixtures/` cobrem apenas cenários escolhidos. Uma operação presente neste binding não implica que todo comportamento tenha paridade exata com TypeScript ou que uma integração externa tenha sido executada.

## Ambiente de desenvolvimento

O projeto declara Python `>=3.13`; o CI pode testar uma versão mais recente. Na raiz, `scons install` sincroniza todos os grupos Python com uv, além de preparar toolchains e dependências descritas no [guia de desenvolvimento](../../docs/development.md).

O alvo de build de distribuição é `scons build-python`, que cria um wheel em `target/wheels`. O CI também instala a extensão no ambiente de desenvolvimento com `maturin develop`:

```bash
cd bindings/python
uv run --project ../.. maturin develop
```

Para criar wheel:

```bash
uv run --project ../.. maturin build --locked --out ../../target/wheels
```

O backend maturin lê `native/Cargo.toml`, usa `python/` como código de pacote e compila o módulo `vectora_engine._native`. A extensão requer toolchain Rust compatível e `protoc`, conforme a cadeia de dependências do workspace.

## Assincronia, streams e mídia

Operações que fazem I/O são assíncronas e dependem da integração Tokio configurada pelo binding. Use `await` para chamadas e `async for` para streams, conforme a assinatura em `_native.pyi`. Consumir ou fechar um stream encerra a leitura local; propagação do cancelamento ao provider depende do adapter e não prova que o servidor remoto parou de processar.

Requests destinados a persistência não devem carregar bytes inline. Para mídia temporária, use os contratos efêmeros e forneça o contexto/bytes exigidos; o host é responsável por autorizar a referência e controlar o store. Veja a seção de mídia em `docs/reference/chat.md` para capacidades, limites e formatos suportados.

## Testes

Na raiz, `uv run pytest` executa a suíte Python do repositório. Para validar o binding com a extensão nativa instalada, execute `maturin develop` como no CI e depois pytest; a suíte inclui `bindings/python/tests` e `tests/`. Testes que exigem endpoints externos só validam uma integração se o serviço estiver configurado e o caso chegar a executá-lo.

Confira `scons lint` para Ruff, ty e Bandit aplicáveis e a matriz Python do workflow CI. Registre os comandos efetivamente executados e não conte skips por ausência de configuração como validação.

## Versão e distribuição

O `pyproject.toml` deste checkout declara versão `0.1.0` e licença AGPL-3.0-only. Esse metadado não confirma publicação no PyPI ou estabilidade de API. Antes de divulgar uma release, verifique os workflows de publicação, artefatos e a compatibilidade com o core Rust.
