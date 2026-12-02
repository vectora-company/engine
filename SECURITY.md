# Segurança

Reporte vulnerabilidades por um GitHub Security Advisory privado do repositório. Não publique detalhes exploráveis, credenciais ou dados pessoais em issues públicas.

## Fronteiras de confiança

O host consumidor autentica usuários e serviços, define autorização de produto, emite contexto confiável e controla os adapters que realizam efeitos externos. Validar a estrutura de HostIdentityContext ou PolicySnapshot no core não autentica quem os emitiu.

O harness valida contratos de dispatch, policy, aprovação e resultado; não é sandbox nem garante que o host revalidou a autorização imediatamente antes do efeito. Resultados de efeitos externos podem exigir reconciliação.

Providers recebem credenciais por settings do consumidor. Tipos sensíveis devem redigir valores de Debug; mudanças nessas estruturas devem preservar essa propriedade. Não inclua segredos em eventos, erros, logs, exemplos ou fixtures.

A CLI grava segredos em arquivo separado. No Unix, secrets.json recebe modo owner-only; o conteúdo não é criptografado. Variáveis de ambiente têm precedência. Considere isso ao escolher onde executar engine-cli.

O crate principal proíbe unsafe com forbid(unsafe_code). O código nativo dos bindings tem uma fronteira FFI própria que deve ser revisada em alterações.
