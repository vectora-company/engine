# Arquitetura

## Visão

O workspace implementa capacidades reutilizáveis em Rust e expõe parte delas por bindings Python e TypeScript/Node. O crate central é crates/vectora-engine. O CLI é uma aplicação separada que consome esse crate.

O projeto não usa um framework externo de agentes. O harness de execução é código próprio em crates/vectora-engine/src/harness e fornece contratos e transições de estado. Tokio é o runtime assíncrono; Reqwest, SQLx, rusqlite, Redis, async-nats, LanceDB, FalkorDB, PyO3 e N-API são bibliotecas de infraestrutura ou integração, não frameworks de agentes.

## Componentes

- chat: tipos de request e evento, clientes de providers, fallback, mídia, speech, realtime e montagem de turno.
- llm: embeddings, rerank, geração de imagem e transcrição.
- harness: identidade fornecida pelo host, lifecycle, eventos, dispatch/policy, loop modelo/tool e verificação.
- storage: seleção, relatório de capabilities, ledger SQLite, projeção PostgreSQL e adapters de vector, messaging e graph.
- bindings: conversão de tipos e chamadas ao núcleo nativo.
- engine-cli: ferramenta independente para configurar e exercitar um subconjunto de chat e Decision Models.

## Fluxo de chamada

Um consumidor configura a API Rust ou um binding. Os clientes chamam providers ou stores concretos com configurações explícitas. No harness, o host fornece identidade/contexto e adapters: o core valida contratos e decide a próxima transição, enquanto o host chama o provider, executa a tool, persiste quando necessário e reconcilia efeitos incertos.

Os bindings não executam um segundo loop de agente. Eles expõem operações do mesmo núcleo Rust.

## O que o harness não faz

O harness não é, por si só, um servidor de agentes completo. O loop modelo/tool não chama o provider nem executa tools. Policy não autentica o emissor do contexto. A validação de grants não concede autorização externa. Verification avalia evidências fornecidas; não executa o processo de verificação. O core não oferece isolamento de processos ou garantia exactly-once para efeitos remotos.

## Por que não há framework de agentes externo

O código concentra contratos Rust compartilhados entre consumidores Python e TypeScript e implementa adapters e estados específicos do domínio. A documentação de arquitetura escolhe essa fonte canônica em vez de delegar o runtime a uma implementação de linguagem. Não existe no checkout um ADR que compare formalmente todas as alternativas ou proíba frameworks externos em qualquer integração. A regra prática é não adicionar outro runtime sem decisão explícita e consumidor demonstrável.
