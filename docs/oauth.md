# OAuth para integrações

`oauth::OAuthManager` implementa authorization code com PKCE S256, state de uso único com validade de dez minutos, troca, renovação e revogação. O host configura endpoints HTTPS ou HTTP de loopback e autentica o usuário antes de iniciar e concluir o fluxo. O callback precisa receber o escopo autenticado correspondente.

O host fornece `TokenStore` com armazenamento protegido por usuário e integração. Compartilhe uma instância do gerenciador por provedor para serializar refresh. Estados pendentes ficam na memória e expiram ao reiniciar. Em múltiplas instâncias, o host precisa coordenar o armazenamento e a renovação. Sem endpoint de revogação, a operação remove a credencial local.

`OAuthStates` também é a primitiva compartilhada para hosts que precisam receber o usuário do callback pelo state. O host fornece um relógio consistente em milissegundos. A operação de consumo verifica a integração e, quando fornecido, o usuário. O binding Python expõe a mesma primitiva.

## Recuperação e revogação

Prefira `callback_url` para validar o destino real e rejeitar parâmetros
duplicados antes de consumir o state. Uma falha de conexão anterior ao envio
preserva o verificador para uma tentativa explícita. Se o envio pode ter
ocorrido, inicie nova autorização.

A renovação grava `refresh_pending` antes de enviar o token ao provedor.
Um processo que encontra essa marca interrompe a renovação automática.
O host deve recuperar a credencial emitida ou autorizar novamente. Em caso de
falha ao salvar uma credencial emitida, `UnpersistedCredential` permite
recuperá-la com `recover_credential`. O armazenamento deve preservar a marca
e garantir exclusão por escopo entre processos.

A expiração ausente permite uso até rejeição pelo provedor. A rejeição pode
acionar `refresh_rejected` sob a mesma trava. A política de revogação pode
remover apenas localmente, exigir sucesso remoto ou remover localmente após
falha remota e informar o resultado.
