# Modelos de decisão no runtime

A Engine usa Laya ou o endpoint de decisões do llama-server para perguntas tipadas. Os modelos continuam hospedados pelo operador. O coordenador Rust aplica a mesma política nos consumidores e devolve um resultado estruturado com auditoria. A configuração é opcional. Sem regras, o fluxo determinístico existente permanece ativo.

## Configuração do servidor

Acrescente ao TOML do servidor um provider e as regras desejadas. O exemplo usa um Laya acessível na rede privada. Ajuste o endereço e classifique a fronteira de rede conforme sua política.

```toml
[decisions]
run_timeout_ms = 60000

[decisions.providers.laya]
remote = true

[decisions.providers.laya.client]
protocol = "laya"

[decisions.providers.laya.client.settings]
base_url = "http://100.115.214.83:8123"
api_key = "${LAYA_API_KEY}"

[decisions.rules.tool_risk]
provider = "laya"
mode = "shadow"
min_confidence = 0.7
positive_threshold = 0.5
timeout_ms = 5000
allow_remote = true
on_failure = "abstain"
```

O servidor resolve referências `${VARIAVEL}` no startup. O provider `llama_server` aceita os mesmos settings de `LlamaServerSettings`, incluindo `base_url` e a chave opcional. Para selecionar um modelo, configure `model` na regra. A classificação `remote` assume `true` quando omitida. Use `allow_remote = true` somente para destinos autorizados a receber o estado. Um endereço privado também pode ser remoto.

| Finalidade          | Uso no servidor                                                                                                                                                                                                                                                                                       |
| ------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tool_risk`         | Avalia o efeito, o nome e um resumo limitado dos argumentos por escala ordinal. Somente campos de caminho são enviados como texto; os demais são representados pelo tipo. Em modo enforced, níveis high e critical bloqueiam a chamada. A política de autorização da ferramenta continua obrigatória. |
| `task_routing`      | Com `route_with_decision` na criação da run, escolhe entre os pares de provider e modelo da allowlist.                                                                                                                                                                                                |
| `subagent_routing`  | Aplica a seleção aos filhos quando há regra configurada.                                                                                                                                                                                                                                              |
| `goal_progress`     | Verifica se a resposta final atende ao objetivo original. Uma resposta negativa em modo enforced interrompe a conclusão.                                                                                                                                                                              |
| `context_retention` | Verifica suficiência do contexto antes da chamada ao modelo. A projeção e os limites de contexto continuam determinísticos.                                                                                                                                                                           |
| `evidence_support`  | Verifica se o resultado da ferramenta sustenta a continuação.                                                                                                                                                                                                                                         |
| `retry_disposition` | Autoriza uma única nova tentativa após falha de conexão sem saída observada. Runs delegadas exigem reconciliação e não são repetidas automaticamente.                                                                                                                                                 |

Os modos são `shadow`, que registra sem aplicar a resposta, `advisory`, que disponibiliza a recomendação, e `enforced`, que permite bloquear os gates configurados. O roteamento exige opt-in na criação da run, inclusive em modo advisory. A repetição automática exige enforced. Confiança abaixo do limiar, resposta inválida, timeout, destino não autorizado e falha do provider seguem `on_failure`. `abstain` não fornece resposta. `require_human` bloqueia o avanço nos modos não shadow e exige revisão pelo host antes de iniciar outra execução. Uma decisão nunca concede acesso a ferramentas nem substitui a aprovação determinística.

## Contratos

`POST /v1/decisions/evaluate` aceita `purpose` e `request` com `state` e `questions`. A resposta contém `audit` e `answers`. Cada pergunta usa `type` igual a `choice`, `score` ou `noul`. Choice exige um objeto de alternativas em `criteria`, score exige uma lista ordenada de níveis, e noul representa a probabilidade de sim. O resultado tipado só é disponibilizado após validação e aplicação do limiar. Em shadow, as previsões ficam em `observed_answers` para avaliação e nunca são aplicadas. Os demais modos usam `answers`.

```json
{
  "purpose": "goal_progress",
  "request": {
    "state": {
      "task": "Classificar o ticket",
      "answer": "Categoria: cobrança"
    },
    "questions": {
      "decision": {
        "type": "noul",
        "instructions": "A resposta conclui o objetivo?"
      }
    }
  }
}
```

A rota requer o bearer de serviço e uma regra configurada. `GET /v1/runs/{run_id}/decisions` retorna avaliações e registros de consumo persistidos para a run. A auditoria guarda identificadores, status, confiança, duração, fingerprint e resposta tipada, sem estado ou headers. A resposta choice contém o identificador da alternativa, portanto use IDs opacos quando os valores forem sensíveis. O ledger e os backups continuam sendo dados de acesso restrito. Uma avaliação avulsa não é vinculada a uma run.

## CLI e bibliotecas

```bash
engine-cli decision evaluate config.json goal_progress request.json
```

O arquivo JSON contém o objeto `decisions` mostrado no TOML, convertido para JSON sem a chave externa. O arquivo de request contém apenas o campo `request` do exemplo HTTP. A CLI lê os arquivos locais e não expande variáveis de ambiente em JSON. Proteja arquivos que contenham credenciais.

Python usa `await decision_evaluate(config, "goal_progress", request)`. TypeScript usa `await decisionEvaluate(config, "goal_progress", request)`. Ambas as funções usam o coordenador Rust e retornam o mesmo contrato. As credenciais são fornecidas pelo host. Avaliações avulsas não executam as ações recomendadas.

## Validação

Os testes Rust cobrem validação, limites, privacidade, timeout e modos. Os testes HTTP locais exercitam o bloqueio e a observação no loop do servidor. Os testes de integração com dispositivos dependem de configuração explícita de Laya ou llama-server. Qualidade e calibração das probabilidades dependem do checkpoint e dos dados da aplicação. Avalie em shadow antes de aplicar gates a operações reais.

O prazo `run_timeout_ms` começa na primeira decisão persistida da run e inclui
o tempo entre decisões. Após o prazo, novas decisões falham com conflito.
`positive_threshold` define o limiar das decisões booleanas por finalidade.
A consulta ao histórico aceita os cursores `evaluation` e `consumption`
retornados nos campos `next_evaluation` e `next_consumption`.
Em shadow, previsões válidas de baixa confiança também são preservadas.

O prazo de decisão é independente do prazo da chamada ao provider principal.
A configuração e as credenciais do provider de decisão participam de um
digest de identidade. Reutilizar uma chave com configuração diferente produz
conflito e exige uma nova identidade de operação.
