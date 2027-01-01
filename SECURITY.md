# Segurança

Reporte vulnerabilidades por um GitHub Security Advisory privado do repositório: <https://github.com/vectora-workspace-ai/engine/security/advisories/new>. Não abra issue pública nem publique exploit, credenciais, dados pessoais ou detalhes que permitam reproduzir um problema antes de coordenar a correção.

Inclua no advisory, quando disponíveis, a revisão afetada, impacto, pré-condições, passos mínimos de reprodução, saída observada e mitigação conhecida. Remova tokens, URLs autenticadas, nomes/dados de usuários e payloads confidenciais. A equipe deve reconhecer o relato, coordenar validação e correção com o relator e acordar divulgação depois que houver mitigação adequada.

## Modelo de confiança

O consumidor é a fronteira de confiança do produto. Cabe ao host autenticar pessoas e serviços, definir autorização de negócio, emitir contextos confiáveis, guardar e rotacionar credenciais, autorizar assets de mídia, configurar endpoints e controlar os adapters que executam efeitos externos. A Engine fornece contratos e validações, mas não substitui controles de identidade do host.

`validate_host_identity_context` verifica campos, escopos, digest e frescor de `HostIdentityContext`/`CapabilityGrant`; não prova quem emitiu o objeto. `PolicySnapshot`, `ApprovalGrant` e a avaliação de dispatch estruturam decisões, mas o host autentica o aprovador, confere a origem do snapshot e deve revalidar autorização imediatamente antes do efeito. Uma aprovação armazenada não é uma permissão universal nem autorização para futuras chamadas.

O harness coordena estado, não executa sandbox. O host executa providers e tools. Efeitos podem ter sido aceitos remotamente mesmo quando há timeout, cancelamento ou perda da resposta; nesses casos a aplicação deve reconciliar antes de repetir. A máquina de estados não fornece exactly-once nem garante que o sistema remoto interrompeu o trabalho.

## Entradas, providers e dados

- Valide requests e respostas em cada fronteira: Rust, bindings, provider e adapter consumidor. Não confie em conteúdo gerado por modelo como instrução autorizada, argumento validado ou evidência autêntica.
- Configure endpoints explicitamente e considere riscos de SSRF, redirects, DNS e redes internas quando o host aceitar URLs controladas por usuário. O consumidor deve restringir destinos de provider e de adapters.
- Trate mensagens, mídia, eventos, resultados de tools, erros e logs como dados potencialmente sensíveis ou hostis. Limite tamanho, MIME e modalidades; autorize referências de asset antes de carregar bytes.
- Não inclua API keys, secrets, headers, corpos confidenciais, URLs com credenciais ou conteúdo pessoal em logs, eventos, fixtures, snapshots ou mensagens de erro. Tipos que armazenam credenciais devem redigir `Debug`.
- Secrets do `engine-cli` ficam em arquivo JSON separado do config, com permissões owner-only no Unix. O arquivo não é criptografado; acesso ao usuário local pode ler seu conteúdo. Variáveis de ambiente têm precedência conforme o fluxo da CLI.
- Stores e filas exigem configuração operacional própria. Proteja arquivos SQLite e backups, URLs de banco, credenciais de Redis/NATS/Qdrant e dados projetados no PostgreSQL com os controles do host.

## Implementação e dependências

O crate principal usa `#![forbid(unsafe_code)]`. Não remova essa proteção para contornar dificuldades de implementação. Código nativo PyO3/N-API cruza uma fronteira FFI: revise ownership, validade dos dados, conversões, callbacks, cancelamento, propagação de erro e shutdown conforme o contrato de cada binding.

Revise dependências Rust, Python e Node, features habilitadas, cadeia transitiva, licença e lockfiles antes da adoção. Fixações e atualizações seguem os manifests e lockfiles do workspace. Dependências precisam ser compatíveis com AGPL-3.0-only e registradas nas notas de terceiros geradas pelo repositório.

## Ao responder a um relato

1. Restrinja acesso ao advisory e confirme recebimento sem repetir o segredo no comentário.
2. Reproduza em ambiente controlado e determine versões, alcance, pré-condições e impacto; não use dados reais expostos.
3. Prepare correção e testes que cubram a fronteira afetada, evitando divulgar detalhes exploráveis enquanto a mitigação não estiver disponível.
4. Coordene atualização, versão corrigida e divulgação com quem reportou; siga a política e o fluxo de segurança do GitHub.

Essas orientações descrevem fronteiras técnicas do checkout; não são promessa de auditoria, certificação ou garantia de segurança de uma aplicação que integra a Engine.
