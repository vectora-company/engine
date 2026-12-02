# Templates de desenvolvimento

## Uso

Use os modelos abaixo para produzir um conjunto coerente por capability ou etapa: plano, análise e checklist. Substitua os campos entre colchetes, elimine instruções que não se aplicam e registre justificativa para item `não aplicável`. O estado deve ter evidência; atualize os três artefatos quando código, testes ou decisão mudarem.

Cada modelo pode ser copiado para o diretório correspondente ao tipo. Vincule os documentos entre si e a partir dos índices aplicáveis. Não use template como registro de estado sem preencher revisão, fontes e resultados reais.

## Modelo de plano

```markdown
# Plano: [nome da capability]

**Estado:** `proposto | aprovado | em andamento | concluído | bloqueado`
**Atualizado em:** [AAAA-MM-DD]
**Responsável pela decisão:** [pessoa/equipe]
**Spec/requisitos:** [referências]
**Análise:** [referência]
**Checklist:** [referência]

## Objetivo e resultado

[Problema, consumidores e resultado observável.]

## Escopo

### Inclui

- [capability/contrato]

### Não inclui

- [responsabilidade de host/produto/infraestrutura]

## Estado de partida

| Camada    | Evidência               | Estado   | Gap   |
| --------- | ----------------------- | -------- | ----- |
| Core      | [caminho/símbolo/teste] | [estado] | [gap] |
| Binding A | [evidência]             | [estado] | [gap] |

## Entregas ordenadas

| Ordem | Entrega | Dependências | Critério verificável | Estado |
| ----- | ------- | ------------ | -------------------- | ------ |

## Decisões e gates

- Decididas: [decisão, fonte, data]
- Pendentes: [pergunta, opções, impactos, trabalho dependente]
- Gate seguinte: [condição mensurável]
- Gate de adoção/release: [compatibilidade, segurança, operação]

## Critérios de aceite

- [ ] Contrato, versão, erros e limites documentados.
- [ ] Camadas aplicáveis expõem comportamento coerente.
- [ ] Testes cobrem sucesso, erro e falhas relevantes.
- [ ] Persistência, cancelamento e recovery cobertos quando aplicáveis.
- [ ] Fallback/rollback demonstrados quando aplicáveis.

## Riscos e rollback

| Risco | Impacto | Mitigação | Reversão |
| ----- | ------- | --------- | -------- |

## Estado e próximo passo

- Concluído: [links de evidência]
- Pendente: [itens]
- Bloqueado: [condição de retomada ou nenhum]
- Próxima etapa: [etapa aprovada]
```

## Modelo de análise

```markdown
# Análise: [nome da capability]

**Atualizada em:** [AAAA-MM-DD]
**Plano:** [referência]
**Spec/requisitos:** [referências]
**Revisão examinada:** [SHA/branch local]

## Pergunta de investigação

[Decisão ou lacuna a resolver.]

## Fontes consultadas

| Fonte         | Símbolo/localização | O que confirma       | Limite                  |
| ------------- | ------------------- | -------------------- | ----------------------- |
| Contrato      | [referência]        | [intenção]           | Não prova implementação |
| Código        | [caminho:símbolo]   | [comportamento]      | [limite]                |
| Teste         | [caminho/caso]      | [cenário exercitado] | Não cobre [lacunas]     |
| Fonte externa | [link/versão/data]  | [fato]               | [escopo]                |

## Estado por camada

| Camada/consumer | Implementado | Testado | Limites/gaps |
| --------------- | ------------ | ------- | ------------ |

## Contratos e invariantes

- Entrada/saída/versão: [ ]
- Erros/degradação: [ ]
- Timeout/retry/cancelamento: [ ]
- Concorrência/idempotência: [ ]
- Dados/persistência/replay/recovery: [ ]
- Autenticação/autorização/trust boundary: [ ]
- Observabilidade/redaction: [ ]
- Fallback/rollback: [ ]

## Findings

| ID  | Fato ou hipótese | Evidência reproduzível | Impacto | Ação |
| --- | ---------------- | ---------------------- | ------- | ---- |

## Alternativas e decisões

| Opção | Benefícios | Custos/riscos | Decisão ou responsável |
| ----- | ---------- | ------------- | ---------------------- |

## Decisão vital pendente

[Pergunta, opções, impactos, dependências e condição para retomada; ou `nenhuma`.]

## Conclusão limitada pela evidência

[O que se conclui, o que não se conclui e próxima verificação necessária.]
```

## Modelo de checklist

```markdown
# Checklist: [etapa/capability]

**Estado:** `proposto | aprovado | em andamento | concluído | bloqueado`
**Plano:** [referência]
**Análise:** [referência]
**Spec/requisitos:** [referências]

Estados por item: `pendente`, `feito`, `bloqueado`, `não aplicável`.
Para `feito`, inclua evidência; para bloqueio/não aplicável, explique.

## Preparação

- [ ] Confirmar checkout, branch, base e working tree. Evidência: [ ]
- [ ] Ler contratos, plano e análise aplicáveis. Evidência: [ ]
- [ ] Identificar consumers, camadas, testes, objetivo e exclusões. Evidência: [ ]
- [ ] Registrar decisões e dependências. Evidência: [ ]

## Contrato e segurança

- [ ] Tipos, versão, erros e compatibilidade. Evidência: [ ]
- [ ] Ownership, confiança e autorização. Evidência: [ ]
- [ ] Timeout, retry, cancelamento, concorrência e idempotência. Evidência: [ ]
- [ ] Persistência, replay, migration e recovery. Evidência: [ ]
- [ ] Redaction, observabilidade, fallback e rollback. Evidência: [ ]

## Implementação e verificação

- [ ] Core implementado dentro do escopo. Evidência: [ ]
- [ ] Bindings aplicáveis coerentes. Evidência: [ ]
- [ ] Casos de sucesso, erro, limites e falha testados. Evidência: [ ]
- [ ] Restart/replay/concorrência/cancelamento testados quando aplicáveis. Evidência: [ ]
- [ ] Checks locais executados; registrar comando e resultado: [ ]
- [ ] Serviço real executado quando aplicável; skips não contam. Evidência: [ ]

## Revisão e saída

- [ ] Diff, stage, links, segredos e artefatos revisados. Evidência: [ ]
- [ ] Plano/análise/documentação sincronizados. Evidência: [ ]
- [ ] Gaps ou próxima etapa registrados. Evidência: [ ]
- [ ] Entrega conforme fluxo vigente. Evidência: [ ]

## Critério de fechamento

[Condições verificáveis de conclusão; itens pendentes não são marcados feitos.]
```
