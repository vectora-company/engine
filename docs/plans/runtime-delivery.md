# Plano de conclusão do runtime compartilhado

## Critério de entrega

Cada PR novo parte do topo da stack existente. O histórico dos PRs existentes permanece intacto, exceto para corrigir falhas verificadas naquele PR. Cada entrega deve conter código, testes positivos e negativos, regressão, documentação e evidência de validação. O estado das issues deve refletir critérios demonstrados. Integrações externas dependem de execução real e as migrações de produto exigem PRs nos consumidores. A versão 0.0.1 permanece em desenvolvimento.

## Engine

| Referência    | Entrega e evidência necessária                                                                                                                                                    |
| ------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| #210, #186    | Coordenar admissão e mensagens de sessão com idempotência; recuperar runs e efeitos incertos após queda. Testar conflitos, reinício e CLI/servidor.                               |
| #211, #187    | Persistir resumos versionados e projeções, preservar instruções, mídia e pares de ferramentas; testar compactações sucessivas e falha de sumarização.                             |
| #212          | Unificar tentativas de provider, passos lógicos, streaming e reconciliação no fluxo compartilhado. Testar falha antes e depois de deltas e efeitos.                               |
| #213          | Revalidar identidade, recurso e aprovação no momento do efeito; testar revogação, colisões, timeout e saídas grandes.                                                             |
| #214          | Completar edição e execução seguras, garantias por plataforma, cancelamento e testes de corrida. Documentar dependências e recusar plataformas sem garantia.                      |
| #215          | Contabilizar orçamento acumulado, reconciliar reserva/admissão e acompanhar cancelamento de toda a árvore. Testar concorrência e queda em cada transição.                         |
| #216, #182    | Gerenciar conexão MCP, backoff, credenciais e catálogos suportados, com testes de servidores reais stdio/HTTP e respostas tardias.                                                |
| #217, #180    | Persistir transações OAuth e tratar troca ou gravação de token incerta, refresh concorrente, revogação e Device Flow. Testar falhas entre etapas e isolamento.                    |
| #218, #185    | Recuperar sessões ACP e streams com cursor, validar identidade e erros, integrar clientes reais e documentar limites de mídia/MCP.                                                |
| #219, #181    | Persistir receitas e procedência, reproduzir snapshots e integrar descoberta e hooks nos hosts. Testar ciclos, confiança e atualização.                                           |
| #220, #184    | Matriz de modelos e templates Candle/provider com limites, streaming e cancelamento; executar referências reais e integração llama.cpp no celular.                                |
| #221          | Verificar cada operação por backend, backup, migração, restauração e concorrência multiprocesso; declarar diferenças de PostgreSQL e testar backends reais.                       |
| #222          | Métricas por run, fila, primeiro token, ferramenta, aprovação e custo; identidade do host, rotação, isolamento, readiness e logs.                                                 |
| #223          | Despachante de agendamentos e checkpoints por ação, concessões, hooks e recuperação segura. Testar duplicação, cancelamento e queda após efeito.                                  |
| #224          | Persistir e recuperar programas declarativos por passo; impor limites e autorização por chamada no executor e hosts. Testar falhas e cancelamento.                                |
| #225          | Executar bateria comum e padrão de Engine, Goose e OpenCode, com tarefas de código, modelos e cinco repetições; guardar dados brutos, limites e versões.                          |
| #226, #20, #2 | Validar fluxos e migração entre Rust, Python, TypeScript e Go conforme capacidades, distribuição npm e matriz de plataformas.                                                     |
| #58           | Validar referências de mídia, digest, fallback e resultados de ferramentas por provider e host.                                                                                   |
| #227          | Completar conta, dispositivo, OAuth direto e intermediado, catálogo, instalação, buckets, backup/sync e gateway/relay opcionais. Testar isolamento, revogação e operação offline. |
| #179, #188    | Reconciliar todas as filhas e evidências. Migração de consumidores requer mudanças nos produtos e validação própria.                                                              |

## Vectora Services

1. Definir protocolo autenticado de dispositivo, entrega OAuth de uso único e renovação sem distribuir segredos de servidor. Validar expiração, replay e associação de conta.
2. Implementar armazenamento versionado de recursos e backups cifrados com consentimento, escopo de conta/organização, conflitos, exclusão e restauração entre dispositivos. Migrations aditivas e testes D1/R2.
3. Completar contratos de catálogo e integridade, concessões de gateway/relay, revogação e limites. Testar autorização e indisponibilidade no ambiente Cloudflare local.
4. Publicar contratos verificáveis e exercitar a integração Engine/Services com endpoints reais autorizados. Deploy e segredos de produção exigem operação própria.

## Evidências incrementais

- Engine #248 implementa retomada e validação de streams ACP.
- Services #51 fornece revisões autenticadas de recursos com controle de concorrência.
- Engine #249 integra o transporte dessas revisões ao cliente e à CLI.
- Engine #250 gerencia reconexão MCP e rejeita mudanças de catálogo após reconectar. Chamadas com resultado incerto não são repetidas automaticamente.

Essas entregas cobrem partes dos critérios acima. A sincronização completa, o fluxo de credenciais e a validação em serviços reais ainda exigem trabalho.

## Ordem e verificação

Começar pelas invariantes de efeitos, OAuth e protocolo remoto. Em seguida integrar MCP, sessões/ACP, delegação, automações e contexto. Finalizar hosts, plataformas, modelos e benchmarks. Separar PRs por domínio e dependência com gh stack. Rodar fmt, check, clippy e testes direcionados na Engine, e typecheck, Vitest e pytest no Services. Conferir CI de cada PR e corrigir falhas na branch responsável. Conferir cada critério antes de fechar issues.
