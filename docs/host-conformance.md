# Conformidade entre hosts

Os contratos Rust são a referência para versões, formatos e invariantes.
As fixtures em `tests/fixtures` são compartilhadas pelos testes dos hosts.

| Superfície          | Rust                | Python         | TypeScript     | Go                    |
| ------------------- | ------------------- | -------------- | -------------- | --------------------- |
| Eventos de conversa | validação completa  | validação      | validação      | envelope e correlação |
| Chat e ferramentas  | contrato e execução | binding nativo | binding nativo | tipos HTTP            |
| Runs e cancelamento | runtime             | binding        | binding        | cliente HTTP          |
| SSE de runs         | produtor            | binding        | binding        | consumidor HTTP       |

O cliente Go depende de um engine-server em execução. A validação de envelope
em Go cobre versão, sequência e correlações, e o runtime Rust continua responsável
pelas demais invariantes do payload. A disponibilidade de operações de
persistência e mídia depende do host e do backend configurado.

Os bindings Go estão congelados por decisão do projeto. A coluna Go descreve
o contrato existente e fica fora da validação ativa.

Com as extensões nativas Python e TypeScript compiladas e instaladas, execute

```sh
python tests/run_active_host_conformance.py
```

O comando usa o Python do ambiente ativo, executa os testes Rust, Python e
TypeScript e retorna falha se qualquer host falhar. Os testes usam fixtures e
servidores HTTP locais. Migração de dados e validação dos produtos completos
exigem testes próprios nos repositórios consumidores.
