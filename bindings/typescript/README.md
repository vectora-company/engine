# Binding TypeScript e Node

O pacote @vectora/engine expõe APIs TypeScript sobre o núcleo Rust por meio de N-API. A camada TypeScript mapeia contratos e chama o addon nativo.

## Desenvolvimento

Na raiz, instale as dependências com scons install. No pacote:

    pnpm --dir bindings/typescript build
    pnpm --dir bindings/typescript typecheck
    pnpm --dir bindings/typescript test

A API de alto nível está em src/index.ts; a ponte Rust fica em native/src/lib.rs e os tipos de declaração nativa estão em native/index.d.ts.

O package.json declara as plataformas N-API empacotadas. A configuração de build não comprova que um artefato foi publicado ou testado em cada plataforma; verifique o release e o CI correspondentes.

A API cobre chat e streaming, providers, LLM, harness e storage conforme os exports em src/index.ts. Para a lista de domínios e limites, consulte docs/reference/.
