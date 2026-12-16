# OAuth para integrações

`oauth::OAuthManager` implementa authorization code com PKCE S256, state de uso único com validade de dez minutos, troca, renovação e revogação. O host configura endpoints HTTPS ou HTTP de loopback e autentica o usuário antes de iniciar e concluir o fluxo. O callback precisa receber o escopo autenticado correspondente.

O host fornece `TokenStore` com armazenamento protegido por usuário e integração. Compartilhe uma instância do gerenciador por provedor para serializar refresh. Estados pendentes ficam na memória e expiram ao reiniciar. Em múltiplas instâncias, o host precisa coordenar o armazenamento e a renovação. Sem endpoint de revogação, a operação remove a credencial local.
