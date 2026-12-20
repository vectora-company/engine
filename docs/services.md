# Cliente do Vectora Services

`services::ServicesClient` permite consultar a conta, pesquisar a Library e solicitar e verificar sessões de relay. Configure a URL base HTTPS do Services e forneça o token da conta obtido pelo host. HTTP é aceito apenas em loopback para desenvolvimento.

O cliente limita respostas a 25 MiB, rejeita redirecionamentos e verifica SHA-256 de downloads contra o valor fornecido pelo host. Downloads que dependem de redirecionamento para uma origem externa exigem tratamento explícito pelo host. Confira a procedência do checksum antes de instalar um recurso.

O token da conta é passado em `X-Vectora-Token`. O host deve proteger e renovar essa credencial. A abertura de relay retorna uma credencial sensível e a verificação de concessão deve ser repetida pelo host durante o uso.

Os fluxos locais de OAuth, skills, MCP e armazenamento funcionam sem conta Services. A integração opcional usa consentimento explícito para encaminhar credenciais. O broker recebe o callback no servidor e entrega o resultado uma única vez ao dispositivo associado à transação.

## Conta, catálogo e instalação

O cliente autenticado consulta organizações e provedores OAuth. Para conectar
uma integração sem conta Vectora, crie `IntegrationOAuthClient` com a URL do
Services. Consulte `providers`, inicie com `begin` e consentimento explícito,
abra `authorization_url` no navegador e mantenha a transação privada. Consulte
`store_result` até concluir ou expirar. O escopo local deve identificar o usuário
e o ID do provedor. O resultado é entregue uma única vez mediante prova de posse.
Se a resposta se perder após o consumo, inicie nova autorização.

`refresh_credential` mantém a exclusão mútua do armazenamento e grava uma
barreira antes da renovação. Uma troca de resultado incerto exige reconciliação
ou nova autorização. Uma renovação sem novo refresh token preserva o anterior.

Para credenciais vinculadas à conta e ao dispositivo, use
`ServicesClient::begin_broker_oauth` com `BrokerConsent::Allow` e consulte
`store_broker_result`. `refresh_broker_credential` coordena a renovação no
armazenamento local. Os segredos dos aplicativos OAuth permanecem no servidor.

`LibraryStore` guarda artefatos por escopo, valida tamanho e SHA-256 e publica
o diretório somente após a gravação dos arquivos. Os arquivos são mantidos como
artefatos opacos. O host decide quando importar uma skill, configurar um MCP ou
reindexar um bucket. Nenhum comando de instalação é executado pelo cache.

A CLI usa as variáveis `ENGINE_SERVICES_URL`, `ENGINE_SERVICES_TOKEN_FILE`,
`ENGINE_SERVICES_SCOPE`, `ENGINE_SERVICES_ACCOUNT_ID` e
`ENGINE_SERVICES_LIBRARY_DIR`.

```sh
engine-cli services account
engine-cli services organizations
engine-cli services list skills
engine-cli services install skills <slug> <version>
engine-cli services installed
```

O servidor aceita configuração opcional:

```toml
[services]
base_url = "https://services.example"
token_file = "/private/vectora-token"
account_id = "account-id"
library_directory = "/private/engine-library"
timeout_secs = 30
```

As rotas protegidas são `/v1/services/account`,
`/v1/services/organizations`, `/v1/services/library/{kind}`,
`/v1/services/library/{kind}/install` e `/v1/services/installed`.
A instalação exige que a conta do token corresponda à conta configurada.
A consulta local funciona sem conexão com o Services.

## Gateway e backups

Configure um cliente separado com a origem HTTPS do gateway para registro,
autorização e saúde. O registro retorna um segredo de conexão de uso sensível.
`connect_gateway` valida a origem WebSocket. O host recebe as mensagens e
autoriza cada destino antes de responder. O cliente não encaminha requisições
automaticamente para a rede local.

`EncryptedBackup` usa AES-256-GCM com chave de recuperação fornecida pelo host
e vincula o conteúdo ao escopo. A inclusão de credenciais exige consentimento
explícito na exportação e na importação. A guarda da chave, a resolução de
conflitos e o transporte remoto dependem do host. Os contratos atuais do
Services armazena revisões cifradas de credenciais mediante consentimento.
A exclusão usa a revisão esperada. O host deve guardar a chave de recuperação
fora do Services e disponibilizá-la ao dispositivo de destino por um canal seguro.

## Conexões MCP e buckets locais

`POST /v1/services/library/mcp/register` recebe `{"slug":"org/server"}`.
O servidor consulta o catálogo da conta configurada e registra a conexão
HTTP ou stdio no SQLite local. Para stdio, inclua `"allow_process":true`
após autorizar o comando. O registro não inicia processos. O host pode usar
`McpRegistration::connect` e deve autorizar novamente o início de processos.
`GET /v1/services/registered/mcp` consulta o registro offline.

`MemoryBucket` aceita um formato JSON portátil de versão 1 com
`embedding_model`, `dimensions` e `records` contendo `id`, `vector` e
`metadata`. `LibraryStore::import_bucket` valida a compatibilidade e grava
em um escopo novo. O host publica o escopo retornado após sucesso e controla
seu acesso. Outros formatos exigem conversão ou reindexação explícita.

A CLI registra conexões com `engine-cli services mcp-register <slug>` e
consulta com `engine-cli services mcp-list`. Configure
`ENGINE_SERVICES_REGISTRY_DB` com o caminho do SQLite local. Para registrar
um servidor stdio, autorize explicitamente com `--allow-process`.

## Revisões remotas opcionais

O cliente Rust e a CLI podem listar, enviar, baixar e marcar exclusões de
recursos no endpoint de revisões do Services. Configure a URL, o arquivo de
token e `ENGINE_SERVICES_ACCOUNT_ID`. O escopo remoto padrão é `account`.
Para uma organização, configure `ENGINE_SERVICES_REMOTE_SCOPE` com seu ID.

```sh
engine-cli services resources list
engine-cli services resources push skills minha-skill 0 ./skill.json
engine-cli services resources pull skills minha-skill latest ./restaurada.json
engine-cli services resources delete skills minha-skill 1
```

Envios exigem a revisão esperada. Um conflito HTTP 409 deve ser resolvido pelo
host antes de repetir. Downloads verificam SHA-256 e criam um arquivo novo.
Para credenciais, o host deve cifrar o conteúdo antes do envio e proteger a
chave de recuperação. As operações exigem `--credential-consent` explícito.

## Sincronização local

O armazenamento SQLite mantém recursos e revisões por conta e escopo. Configure
`ENGINE_SERVICES_SYNC_DB` em um diretório privado e use
`engine-cli services sync put skills <id> <arquivo>` para importar um recurso.
`sync run` sincroniza com o Services e relata conflitos sem sobrescrevê-los.
`sync get` exporta um arquivo novo. Credenciais ficam excluídas deste armazenamento.
Os recursos devem ser validados e ativados nos registros locais antes do uso.

A ponte de skills usa `ENGINE_SERVICES_SKILL_DB` para localizar o registro
SQLite no escopo serializado de conta e organização remota. `sync stage-skills`
prepara skills instaladas e recusa substituir uma cópia preparada diferente.
Após sincronizar, `sync activate-skills --consent` valida os pacotes e os
instala em uma transação com origem local `services-sync`. A ativação pode
atualizar skills existentes e exige consentimento explícito.

Para MCP, `sync stage-mcp` prepara as configurações do registro em
`ENGINE_SERVICES_REGISTRY_DB`. `sync activate-mcp --consent` valida e importa
as configurações sem iniciar processos. Transportes stdio exigem também
`--allow-process`.

Buckets podem ser preparados com `SqliteSyncStore::stage_bucket` a partir de
um escopo completo do LanceDB ou Qdrant. A ativação por `activate_bucket`
exige modelo, dimensões e consentimento. Ela retorna um novo escopo vetorial
para o host publicar após o sucesso.

Credenciais exigem consentimento e uma chave de recuperação de 32 bytes
fornecida pelo host. `backup_credential` cifra antes do envio e
`restore_credential` valida conta, organização, provedor e cliente. A restauração
em outro dispositivo recusa substituir credenciais existentes. A guarda e
recuperação da chave pertencem ao host. Credenciais pessoais usam o escopo
remoto da conta.

## Validação com o Worker local

O teste ignorado por padrão exercita autenticação e o ciclo de uma revisão
de skill, incluindo conflito e leitura após exclusão. Execute contra um
Worker Services de teste com as migrações aplicadas. Use uma conta dedicada,
pois o teste grava uma revisão e um tombstone. Informe a URL em
`VECTORA_TEST_SERVICES_URL`, o token em `VECTORA_TEST_SERVICES_TOKEN` e o
identificador da conta em `VECTORA_TEST_SERVICES_ACCOUNT`. Defina
`VECTORA_TEST_SERVICES_ALLOW_WRITE=1` para autorizar a escrita. O cliente
confere a identidade antes de gravar. Mantenha o token fora do Git.

```bash
cargo test -p vectora-engine --lib --locked services::resource_sync::tests::live_services_resource_roundtrip -- --ignored --exact --test-threads=1
```

### Catálogo nos hosts

Python expõe `services_catalog(config, operation)` e TypeScript expõe
`servicesCatalog(config, operation)`. A configuração inclui `base_url`,
`token`, `account_id`, `scope` e `directory`. As operações disponíveis são
`account`, `organizations`, `list`, `install` e `installed`. A instalação
verifica a conta e o checksum antes de gravar no cache local. A ativação
continua explícita. A listagem `installed` lê o cache local sem rede.
O cliente Go oferece operações equivalentes por HTTP no engine-server.

### Sincronização pelo engine-server

Com Services configurado, as rotas autenticadas `GET /v1/services/sync` e
`GET /v1/services/sync/{kind}/{id}` consultam o cache da conta configurada.
`PUT /v1/services/sync/{kind}/{id}` aceita `payload_base64` e
`expected_digest`. Use digest nulo para criar e o digest observado para
substituir. Para excluir, envie payload nulo e o digest observado. Alterações
concorrentes retornam 409. Os tipos aceitos são `skills`, `mcp` e
`memory-buckets`. O limite de corpo configurado no servidor também se aplica.

`POST /v1/services/sync` executa uma passagem de sincronização para a conta
configurada e retorna as chaves aplicadas e em conflito. Credenciais exigem o
fluxo protegido específico. A ativação de recursos permanece explícita.

Para validar o início e a consulta pendente do broker OAuth contra um
Services de teste, configure também `VECTORA_TEST_SERVICES_DEVICE` com um
dispositivo UUID cadastrado na conta Pro de teste e habilite GitHub no
Worker. Com as variáveis de conta e escrita descritas acima, execute

```bash
cargo test -p vectora-engine --lib --locked services::oauth_broker::live_tests::broker_start_and_pending_against_services -- --ignored --exact --test-threads=1
```

O teste cria uma transação pendente e verifica o isolamento por dispositivo.
A conclusão e a renovação exigem autorização no provedor e são cobertas
separadamente pelos testes do Worker.

Para reproduzir os dois testes com um Worker e D1 efêmeros, instale as
dependências do checkout Services e execute

```bash
python3 tests/run_services_worker_conformance.py --services /caminho/para/services
```

O utilitário verifica sessão, recursos, início do broker e restauração de credencial
criptografada em outro dispositivo. Cria uma conta sintética e um dispositivo local, aplica as
migrações em um diretório temporário e encerra o Worker ao terminar. Nenhuma
autorização é enviada ao GitHub.

## Sessão da conta

A API de autenticação do Services emite uma sessão opaca com prazo de 30 dias.
Após expirar, o usuário autentica novamente. O logout revoga a sessão no
servidor e remove o arquivo local após confirmação. A opção `--local-only`
remove apenas a credencial local durante uma indisponibilidade.

Configure `ENGINE_SERVICES_URL` e `ENGINE_SERVICES_TOKEN_FILE` para um caminho
privado ainda inexistente. A senha é lida de stdin. Em zsh, por exemplo

```zsh
read -rs password
print -r -- "$password" | engine-cli services login pessoa@example.com
unset password
engine-cli services logout
```

Em Unix o arquivo é criado com permissão 0600. O host deve proteger também
o diretório pai. O token nunca é impresso pela CLI.

Se o provedor rotaciona um token e o armazenamento falha, o core retorna
`OAuthError::Unpersisted` com uma credencial recuperável. No fluxo Services,
o erro está em `ServicesError::CredentialPersistence`. O chamador deve
recuperar o token no armazenamento protegido antes de tentar novamente.
O formato de debug do erro oculta o conteúdo.

No callback direto, falhas de conexão anteriores ao envio preservam a
transação até sua expiração. O host pode tentar novamente após
`OAuthError::Connection`. Uma resposta perdida após o envio produz
`OAuthError::ExchangeUncertain` e consome o estado. Nesse caso, inicie uma
nova autorização ou reconcilie a credencial com o provedor.

### Conformidade com o Worker local

Com Node, Rust e as dependências do checkout do Services instaladas, execute

```sh
python tests/run_services_worker_conformance.py --services /caminho/para/services
```

O script cria armazenamento D1 temporário, aplica migrações e inicia o
Worker em loopback com credenciais descartáveis. Verifica login/logout,
revisões de recursos e início e consulta pendente do OAuth intermediado.
Requer a implementação do broker disponível nesta revisão. O Worker e seus
dados locais são removidos ao terminar. Nenhuma autorização OAuth externa é
concluída por este teste.

Para o teste de login contra uma conta de teste já existente, configure também
`VECTORA_TEST_SERVICES_EMAIL` com o email dessa conta.


## Migração do OAuth público

O cliente Rust público usa `IntegrationOAuthClient::begin` e
`IntegrationOAuthClient::poll`. O host mantém a transação privada até
concluir a autorização e decide onde persistir o token. Para fluxos ligados
a conta e dispositivo, use `ServicesClient::begin_broker_oauth` e
`poll_broker_oauth`. A lista de provedores configurados pode ser consultada
com `oauth_providers`. O catálogo local limita os destinos aceitos.

O cliente valida host, caminho e PKCE dos provedores que usam essa proteção.
O Services rejeita provedores não configurados. Retentativas automáticas
são restritas a leituras. Um Retry-After superior a dois segundos, em formato
de data ou inválido é devolvido ao chamador sem nova tentativa imediata.

Os antigos símbolos Rust `ServiceOAuthStart` e `start_oauth` foram
substituídos pelo cliente de integrações públicas. Atualize os consumidores
para manter uma `IntegrationTransaction` entre `begin` e `poll`.
O cliente de transações públicas é exposto em Rust. Os contratos de catálogo
e importação disponíveis nos bindings têm suas próprias operações.
