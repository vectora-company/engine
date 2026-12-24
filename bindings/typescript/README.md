# Binding TypeScript e Node.js

O pacote `@vectora-ai/engine` expõe para TypeScript/Node parte das APIs Rust do crate `vectora-engine`, por meio de um addon nativo N-API. `src/index.ts` fornece a superfície de alto nível, enquanto `native/src/lib.rs` converte chamadas e valores para o core. A camada não mantém clientes de provider ou loop de agente independentes.

## Superfície e estrutura

- `src/index.ts`: funções, interfaces, tipos públicos e exports do pacote.
- `native/src/lib.rs`: funções e classes N-API implementadas em Rust.
- `native/index.d.ts`: declarações da ponte nativa geradas/mantidas pelo N-API-RS.
- `package.json`: nome, versão, scripts, requisito de Node, package manager e targets nativos configurados.
- `test/`: testes Node do pacote.

Os domínios expostos cobrem partes de chat, streaming, providers, APIs de LLM, harness e storage. Confira os exports e assinaturas atuais em `src/index.ts`; o [guia de bindings](../../docs/reference/bindings.md) e as referências de [chat](../../docs/reference/chat.md), [LLM](../../docs/reference/llm.md), [harness](../../docs/reference/harness.md) e [storage](../../docs/reference/storage.md) explicam os contratos e limites.

As fixtures compartilhadas em `tests/fixtures/` validam cenários selecionados. Elas não provam equivalência integral com Python, nem que todos os serviços ou providers tenham sido usados em um teste real.

## Requisitos e desenvolvimento

O package declara Node `>=22.13.0` e pnpm `11.5.0`. Os targets N-API configurados abrangem Linux x64/arm64, Windows x64 e macOS x64/arm64. Essa lista é configuração de build; não confirma que cada binário foi publicado ou validado em cada plataforma.

Na raiz, `scons install` instala dependências pnpm com lockfile congelado e prepara as ferramentas do workspace. Para trabalhar dentro do pacote:

```bash
pnpm --dir bindings/typescript build
pnpm --dir bindings/typescript typecheck
pnpm --dir bindings/typescript test
```

`build` executa N-API-RS para compilar a extensão Rust em modo release e depois gera JavaScript/declarations TypeScript. O build precisa de Rust, dos componentes definidos pelo toolchain e de `protoc` para a cadeia atual de dependências. `typecheck` usa os tipos sem emitir saídas; `test` usa `node:test` nos arquivos `test/*.test.mjs`.

Também existem os alvos raiz `scons build-typescript`, `scons lint` e `scons tests`; consulte [desenvolvimento](../../docs/development.md) para o que cada alvo agrega. O lockfile deve ser atualizado pelo pnpm, não editado manualmente.

## Promises, streams e cancelamento

Operações de I/O são expostas como Promises conforme os tipos exportados. Streams oferecem lifecycle específico quando declarados; consuma e finalize-os conforme a API pública. Encerrar a iteração local não garante que um provider remoto interrompeu a geração ou descartou o request.

Requests persistíveis e efêmeros têm contratos distintos para payloads de mídia. Não retenha bytes temporários em histórico; o host autoriza assets, injeta os contextos de execução e controla o armazenamento. Capabilities e limites variam por provider.

## Exemplo Node.js

Um consumidor como o Vectora Bot pode consumir o provider diretamente pelo
binding. Configure `MODEL_BASE_URL`, `MODEL_API_KEY` e `MODEL_ID` no ambiente
do processo de trabalho.

```js
import { chatStream } from "@vectora-ai/engine";

const stream = chatStream(
  { base_url: process.env.MODEL_BASE_URL, api_key: process.env.MODEL_API_KEY },
  {
    contract_version: 1,
    model: process.env.MODEL_ID,
    messages: [{ role: "user", content: "Resuma a alteração." }],
  },
);
for await (const event of stream) {
  if (event.type === "text_delta") process.stdout.write(event.text);
}
```

Sair do `for await` antecipadamente encerra o stream local. A interrupção
do pedido remoto depende do provider. Para efeitos de ferramentas, o host deve
persistir decisões e resultados e reconciliar operações de resultado incerto.
Falhas do runtime de chat são expostas como `EngineChatError`, com a categoria
em `code` (`ChatErrorCode`). Isso inclui erros durante a leitura de streams.
Erros de validação da ponte nativa também podem ser exceções comuns.
Dados sensíveis de respostas do provider são redigidos. Repetições de operações com efeitos exigem decisão do host.

## Versão e distribuição

O manifest deste checkout declara `@vectora-ai/engine` versão `0.1.0`, licença AGPL-3.0-only e os arquivos incluídos no pacote principal (`dist` e loaders e declarações nativos). O build local e os targets não provam publicação no npm. Verifique releases e CI antes de anunciar uma versão ou compatibilidade de plataforma.

## Distribuição npm

O pacote `@vectora-ai/engine` contém o JavaScript e as declarações TypeScript.
Os addons N-API são distribuídos em pacotes opcionais por plataforma para
Linux glibc x64/ARM64, Windows x64 e macOS x64/ARM64.
A versão do pacote é independente da versão do workspace Rust. A compatibilidade
dos contratos é verificada pelos testes da binding. Node.js 22.13 ou superior
é exigido pelo pacote.

O workflow `npm package verification` constrói e testa cada addon na plataforma
correspondente, monta o tarball e verifica a instalação em um projeto isolado.
A montagem gera um loader que seleciona o pacote da plataforma e
`native/manifest.json` com a versão
do pacote e SHA-256 de cada addon. O CI instala o tarball final em cada alvo,
confere o digest do addon local e carrega os exports nativos. Os digests
detectam alterações nos arquivos e não autenticam a origem do pacote.
A etapa `node utils/verify_npm_registry.mjs bindings/typescript`, executada na
raiz após montar os addons, publica e instala o pacote em um registro descartável
de loopback, verifica a importação e chama contratos nativos. O workflow também
executa `npm publish --dry-run`. A publicação de produção exige publicar primeiro os pacotes de plataforma e
depois o pacote principal, com credenciais da organização npm. Em plataformas sem addon
compatível, compile a binding a partir do código-fonte com Rust e as dependências
de desenvolvimento do repositório.
