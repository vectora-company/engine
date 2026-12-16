# Cliente do Vectora Services

`services::ServicesClient` permite consultar a conta, pesquisar a Library e solicitar e verificar sessões de relay. Configure a URL base HTTPS do Services e forneça o token da conta obtido pelo host. HTTP é aceito apenas em loopback para desenvolvimento.

O cliente limita respostas a 25 MiB, rejeita redirecionamentos e verifica SHA-256 de downloads contra o valor fornecido pelo host. Downloads que dependem de redirecionamento para uma origem externa exigem tratamento explícito pelo host. Confira a procedência do checksum antes de instalar um recurso.

O token da conta é passado em `X-Vectora-Token`. O host deve proteger e renovar essa credencial. A abertura de relay retorna uma credencial sensível e a verificação de concessão deve ser repetida pelo host durante o uso.

O cliente não altera os fluxos locais de OAuth, skills, MCP ou armazenamento. O endpoint de resultado OAuth do Services exige um segredo exclusivo do servidor e não pode ser chamado diretamente pelo desktop. A integração de entrega segura de resultados e os endpoints de backup e sincronização dependem de contratos adicionais no Services.
