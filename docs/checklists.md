# Checklists da Vectora Engine

## Como usar

Este checklist consolida gates de implementação e verificação. Use uma cópia por etapa/capability e preencha estado e evidência no contexto do trabalho. Estados possíveis: `pendente`, `feito`, `parcial`, `bloqueado` e `não aplicável`. Só marque como feito depois de executar a verificação pertinente e registrar revisão, comando, ambiente e resultado. Testes skipped ou que retornam por falta de serviço são não executados.

## Preparação e escopo

- [ ] Confirmar repositório, checkout, branch, remote, SHA e working tree; preservar alterações alheias ao escopo.
- [ ] Identificar objetivo, consumer, fora de escopo, contrato e dependências.
- [ ] Consultar código e testes; separar implementação, cobertura, adoção e maturidade.
- [ ] Identificar linguagens/bindings e consumidores afetados.
- [ ] Para integração real, registrar serviço, versão e configuração sem credenciais; confirmar que o teste executou.
- [ ] Registrar decisões de contrato pendentes; seguir com trabalho independente.

## Contrato, segurança e compatibilidade

- [ ] Versionar tipos, invariantes, erros e compatibilidade de payload/snapshot.
- [ ] Definir timeout, retry, cancelamento, concorrência, ordenação, limites e idempotência.
- [ ] Definir owner, scope, autenticação, autorização e fronteiras de confiança.
- [ ] Identificar fonte de verdade, persistência, replay, recovery, migrations e rollback.
- [ ] Fazer fallback explícito; não esconder perda de durabilidade ou capability.
- [ ] Redigir credenciais e dados sensíveis em erros, Debug, logs, eventos e fixtures.
- [ ] Tratar texto do modelo, memória e web como dados não confiáveis.
- [ ] Justificar novas dependências e manter pequena a API pública.

## Core, bindings e testes

- [ ] Implementar semântica primeiro no core Rust.
- [ ] Expor somente operações implementadas nos bindings Python e TypeScript/Node.
- [ ] Usar fixtures comuns para entradas, outputs, erros, limites e cancelamento.
- [ ] Cobrir caminhos felizes, inválidos, timeout, cancelamento e payload excedido.
- [ ] Quando houver estado, testar concorrência, idempotência, restart, replay e recovery.
- [ ] Quando houver efeito externo, testar resultado `applied`, `not_applied` e `unknown` e não repetir cegamente.
- [ ] Separar fixture/mock, teste de serviço real e smoke de modelo/provider.
- [ ] Testar package instalado em ambiente limpo quando alteração tocar distribuição ou binding nativo.

## Storage e messaging

- [ ] Configurar SQL, vector, KV, queue, pub/sub e graph independentemente quando necessário.
- [ ] Em pares de backend, aplicar a mesma semântica viável e executar a suite nos dois lados.
- [ ] Registrar especialização apenas com incompatibilidade técnica confirmada.
- [ ] Verificar scope/tenant em cada operação; argumentos do modelo não definem autorização.
- [ ] Ledger SQLite e outbox são atômicos entre si; PostgreSQL é projeção reconstruível quando aplicável.
- [ ] Testar transações, conflito de versão, backup/restore, migration, outage e rebuild.
- [ ] Testar vetores: dimensões finitas, score/ranking, filtro antes do top-k, coleção ausente e erro de indexação.
- [ ] Testar KV: TTL/expiração, CAS, incremento, prefixo, watch, remoção e cancelamento.
- [ ] Testar filas: ACK/NACK, redelivery, retenção, dedupe, DLQ, replay/cursor, disconnect e shutdown.
- [ ] Testar pub/sub: mensagem sem assinante, matching de padrão e reconnect observável.
- [ ] Testar graph: parâmetro, timeout, limite de resultados, TLS e comportamento de cancelamento remoto.
- [ ] Não anunciar backup, readiness, ANN, quantização, híbrida, shutdown ou redrive que não tenha contrato e evidência.

## Providers, LLM e mídia

- [ ] Manter matriz por provider × protocolo × operação × modelo.
- [ ] Separar Chat Completions, Responses, Decision Model, embeddings, rerank, imagem, STT, TTS e realtime.
- [ ] Cobrir autenticação, payload, stream, usage, erros, limits e cancelamento específicos de cada protocolo.
- [ ] Configurar fallback explicitamente e impedir troca após primeiro evento observável.
- [ ] Preservar requests persistíveis sem bytes e requests efêmeros com assets autorizados.
- [ ] Validar digest, MIME pela assinatura, modalidade e limites antes do envio.
- [ ] Testar capability desconhecida, override e metadata sem elevar suporte declarado.
- [ ] Cobrir geração de imagem por bytes ou store host; não buscar URLs de resposta automaticamente.
- [ ] Fazer smoke opt-in com endpoint/modelo real quando disponível; não contar fixtures como serviço real.

## Harness, identidade e tools

- [ ] O host autentica issuer/aprovador; validação estrutural não é autenticação.
- [ ] Revalidar grant/policy imediatamente antes de cada efeito, batch ou retomada.
- [ ] Aprovação está vinculada a argumentos normalizados, chamada, scope e digest de policy.
- [ ] Persistir intenção antes do adapter e resultado depois; efeito incerto exige reconciliação.
- [ ] Validar schema de entrada/saída, limite de payload e redaction antes de expor resultado.
- [ ] Timeout/cancelamento chegam ao adapter; registrar quando o remoto não confirma parada.
- [ ] Para filesystem/Git, testar confinamento, symlink, snapshot, credenciais e fronteira local/remota.
- [ ] Para shell, usar argv aprovado e broker de sandbox; reportar isolamento efetivo, parcial, soft ou indisponível.
- [ ] Para plano/memória/subagentes, testar scope, provenance, budget, parent IDs, revogação e recovery.
- [ ] Para navegação, limitar profundidade/bytes/domínios e validar DNS/IP/redirect em cada hop.

## Conversas, eventos e verificação

- [ ] Eventos têm schema versionado, IDs correlacionados, sequência, timestamp e payload tipado.
- [ ] Evento terminal é autoritativo; mensagem atrasada não reabre run/turn.
- [ ] Idempotência e cursores vinculam scope/conversa/versão; lacunas têm política explícita.
- [ ] Cancelar subscriber não cancela run; cancelar run produz estado observável.
- [ ] Retenção, cursor expirado, backpressure e payloads grandes têm comportamento definido.
- [ ] Verification distingue status de checks e veredito; `not_run` nunca equivale a sucesso.
- [ ] Evidência referencia artefato/digest e expiração; host executa e autentica o oráculo.

## CLI e operação

- [ ] CLI reutiliza contratos e clientes do core, sem runtime paralelo.
- [ ] Segredos não são salvos no JSON; arquivo separado tem permissão documentada e limitação de criptografia explícita.
- [ ] Tools locais são allowlisted e limitadas; não há execução arbitrária não autorizada.
- [ ] Configuração/provider selecionado não é descrito como inferência real sem servidor/modelo.
- [ ] Build, install, PATH e package são testados separadamente; informar quando instalação completa não foi executada.

## Verificação e encerramento

- [ ] Executar checks pertinentes à área e registrar os que passaram, falharam ou foram omitidos.
- [ ] Revisar diff, links, formatos, arquivos em stage e ausência de segredos/artefatos.
- [ ] Atualizar contrato, evidência e limitações afetados sem copiar status transitório de PR.
- [ ] Confirmar que não há decisão vital pendente que bloqueie a etapa.
- [ ] Fazer commit com Conventional Commit e seguir o fluxo de entrega configurado no repositório.
- [ ] Antes de parar serviço de teste, verificar propriedade/auto-remove e não destruir dados alheios.

## Critério de conclusão

Uma etapa termina quando critérios de aceite correspondentes estão implementados, verificações pertinentes têm resultado registrado, limitações são explícitas e a documentação descreve o comportamento observado. Conclusão de uma etapa não declara a capability estável, integrada a consumidor ou pronta para produção sem seus gates próprios.
