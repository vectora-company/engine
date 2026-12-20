# Skills e receitas

O módulo `vectora_engine::skills` recebe pacotes de um host confiável. Cada pacote contém nome, versão semântica, instruções, dependências e um digest BLAKE3 do JSON serializado com o campo integrity vazio. O digest detecta alterações, mas não autentica o autor.

`SkillRegistry::install` valida o conjunto inteiro antes de alterar o escopo. A instalação exige dependências presentes e compatíveis, sem ciclos. `remove` impede excluir pacotes ainda utilizados. `context_layer` resolve as dependências na ordem de uso e produz uma camada para o contexto da run. O host deve persistir o resultado de `export` em armazenamento com controle de acesso e restaurá-lo por `install`. Os escopos são independentes. A API ainda não oferece um catálogo remoto ou instalação de arquivos.

Os bindings Python e TypeScript expõem a validação de dependências de conjuntos instalados com uma versão por skill. A função retorna a ordem de dependências e rejeita versões incompatíveis, ausências e ciclos.

## Instalações persistentes e reprodução

`SqliteSkillStore` mantém instalações por escopo no SQLite. O host autentica a
origem antes de instalar e configura a lista `trusted_sources`. O digest verifica
integridade do conteúdo, sem comprovar a identidade do publicador.

No engine-server, configure `trusted_skill_sources` no TOML. A lista vazia
recusa novas instalações. As operações abaixo usam a autenticação do serviço e
o escopo configurado no servidor.

- `GET /v1/skills` lista instalações.
- `POST /v1/skills` recebe uma lista de objetos com `package` e `origin`.
  A origem contém `source` e `revision`.
- `DELETE /v1/skills/{name}` remove uma instalação sem dependentes.
- `POST /v1/skill-snapshots/{run_id}` recebe `{"selected":["review"]}`.
  Faça isso antes de criar a run. A Engine captura as dependências e inclui as
  instruções na requisição da run.
- `GET /v1/skill-snapshots/{run_id}` recupera a captura original.

Atualizações e remoções posteriores preservam as capturas existentes. Repetir
uma captura com conteúdo diferente retorna conflito. O host pode usar
`SkillSnapshot::messages` para reproduzir as instruções em outros consumidores.

A CLI oferece `skills <database> <scope> list|install|remove|snapshot|replay`.
Para instalar, informe o caminho do JSON com a lista de instalações e configure
`ENGINE_TRUSTED_SKILL_SOURCES` com as origens autorizadas separadas por vírgula.
Para usar skills em uma conversa, configure `ENGINE_SKILL_DB`,
`ENGINE_SKILL_SCOPE` e `ENGINE_SKILLS` (lista JSON de nomes). Cada turno captura
sua seleção antes da primeira chamada ao modelo.

## Ativação de skills da Library

Após instalar um artefato verificado na Library local, envie
`POST /v1/services/library/skills/activate` com `{"slug":"org/skill","version":"1.0.0"}`.
O servidor lê o artefato do cache do escopo da conta configurada, valida seu
checksum e registra o texto UTF-8 como instruções. Configure
`services:<account_id>` em `trusted_skill_sources` para autorizar a origem.
A ativação não executa comandos nem extrai arquivos. O nome local é derivado
do identificador da entrada e retornado na resposta. Selecione esse nome nas
capturas de run. Arquivos binários ou sem integridade verificável são recusados.

## Procedência assinada

Para publicadores externos, configure `trusted_skill_sources` e
`trusted_skill_signers` no servidor. O segundo mapa associa a origem à chave
pública Ed25519 em base64url sem padding. Pacotes dessa origem exigem
`origin.signature` no mesmo formato. A assinatura cobre os bytes retornados
por `SqliteSkillStore::attestation_payload`, incluindo origem, revisão e
digest do pacote. Um digest recalculado após alteração não substitui a assinatura.

Origens sem chave são declarações do host autenticado. Reserve esse modo a
instalações locais controladas pelo host. A sincronização exige consentimento
explícito e não transfere confiança automaticamente. Origens que exigem
assinatura precisam de um pacote assinado para a origem configurada.

A seleção respeita a ordem solicitada e inclui dependências antes dos
consumidores. Uma nova captura usa as versões instaladas e a política de
origem atual. Repetir a mesma seleção para uma run já capturada devolve a
captura original, mesmo após atualização ou remoção. Uma seleção diferente
para o mesmo identificador retorna conflito. Capturas antigas sem a lista de
seleção podem ser consultadas por replay.

## Importação de SKILL.md

`SkillPackage::from_markdown` converte o frontmatter YAML e o corpo de um
`SKILL.md` em um pacote validado. Informe `PackageKind::Skill` ou
`PackageKind::Recipe`. O cabeçalho exige `name`, `description` e
`version` semântica. `requires_skills` aceita um mapa de nomes para
restrições ou uma lista de objetos com `id` e `version` ou `constraint`.
`category` e `tags` são aceitos como metadados de entrada e não fazem parte
do contrato de execução.

```rust
use vectora_engine::skills::{PackageKind, SkillPackage};

let document = "---\nname: review\ndescription: Revisão\nversion: '1.0.0'\n---\nRevise o código.";
let package = SkillPackage::from_markdown(document, PackageKind::Skill)?;
# Ok::<(), vectora_engine::skills::SkillError>(())
```

A conversão não lê arquivos ou executa scripts auxiliares. O host deve limitar
a leitura, verificar a origem e fornecer `SkillOrigin` ao instalar no store.
O digest calculado verifica integridade do pacote convertido e não autentica
seu publicador. A instalação conjunta valida dependências e ciclos.
