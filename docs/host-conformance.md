# Conformidade entre hosts

Os contratos Rust são a referência para versões, formatos e invariantes.
As fixtures em `tests/fixtures` são compartilhadas pelos testes dos hosts.

| Superfície | Rust | Python | TypeScript | Go |
| --- | --- | --- | --- | --- |
| Eventos de conversa | validação completa | validação | validação | envelope e correlação |
| Chat e ferramentas | contrato e execução | binding nativo | binding nativo | tipos HTTP |
| Runs e cancelamento | runtime | binding | binding | cliente HTTP |
| SSE de runs | produtor | binding | binding | consumidor HTTP |

O cliente Go depende de um engine-server em execução. A validação de envelope
em Go cobre versão, sequência e correlações, e o runtime Rust continua responsável
pelas demais invariantes do payload. A disponibilidade de operações de
persistência e mídia depende do host e do backend configurado.

Execute `go test ./...` em `bindings/go`. Os testes de bindings nativos
requerem seus ambientes de desenvolvimento e os comandos documentados em
`bindings/python/README.md` e `bindings/typescript/README.md`.
