# Programas de ferramentas

O runtime oferece uma sequência declarativa opcional de chamadas. Cada passo
pode preencher argumentos a partir de ponteiros JSON de resultados anteriores.
O formato não executa código nativo, não permite recursão e não oferece acesso
direto a arquivos ou rede. O host autoriza cada chamada com a identidade, o recurso e a política vigentes.

O executor limita quantidade de passos, bytes e tempo. Os adaptadores devem
impor seus próprios limites de CPU, memória e saída durante a execução do
efeito. O host deve persistir os registros antes de executar o efeito, usar a
chave de idempotência e reconciliar estados incertos após interrupções.
Cancelar uma chamada em andamento produz um estado incerto.

`execute_tool_program` é a API de baixo nível. Para persistência SQLite, use
`execute_durable_tool_program` com um implementador de `ProgramEffects`.
O diário vincula o ID ao conteúdo do programa, reaproveita resultados concluídos
e bloqueia efeitos incertos até reconciliação explícita.
`reconcile_tool_program_step` exige que o executor anterior esteja parado e
que o host tenha verificado o resultado ou autorizado a repetição.

## CLI

```sh
engine-cli program run ./programs.sqlite workspace ./program.json ./config.json
```

```json
{
  "version": 1,
  "id": "example",
  "steps": [{ "tool": "calculator", "arguments": { "expression": "2+2" } }]
}
```

A CLI usa a mesma lista de ferramentas de leitura da conversa. Reexecutar
o mesmo programa e escopo reutiliza os resultados concluídos. Uma alteração
de conteúdo exige outro ID. A CLI interrompe a execução se houver um efeito
incerto. A reconciliação é feita pelo host Rust.

## Limites de execução

O interpretador aceita no máximo 1.024 passos, 16 MiB de JSON e 30 minutos.
A política fornecida pelo host pode reduzir esses limites. A quantidade de
passos limita o trabalho do interpretador, que não executa laços ou código
arbitrário. O limite de bytes é aplicado também aos resultados acumulados e
aos argumentos resolvidos, usando contagem durante a serialização.

O prazo cobre autorização, registro e invocação assíncronos. Uma gravação
interrompida pode ter sido efetivada. O host deve consultar o diário antes de
retomar. Um efeito iniciado sem confirmação final exige reconciliação.

Os limites de CPU e memória do processo que executa uma ferramenta são
responsabilidade do adaptador confiável. Ferramentas externas não confiáveis
devem executar em processo isolado com limites do sistema operacional.
O sandbox Linux de workspace oferece limites de CPU, memória, tempo e saída
para comandos explicitamente autorizados. A disponibilidade depende de
bubblewrap e dos namespaces do sistema.

## Ferramentas em processo isolado

No Linux, `storage::sqlite::tool_programs::sandbox::SandboxProgramEffects`
executa ferramentas registradas pelo host no sandbox de workspace. Cada
ferramenta define executável, argumentos fixos, arquivos permitidos e limites
de CPU, memória, tempo e saída. A autorização é verificada novamente antes
da execução. O verificador deve ser repetível e não consumir aprovações.

A entrada padrão recebe um objeto JSON com `idempotency_key` e `arguments`.
Os argumentos fixos do executável permanecem na linha de comando. A saída
padrão deve conter um único valor JSON. Falhas de execução exigem reconciliação
no diário. O sandbox requer bubblewrap, prlimit e namespaces disponíveis.
A execução falha se o ambiente não oferecer isolamento.

O prazo cobre autorização, efeito e gravação normal. Após um efeito de
resultado incerto, o diário pode tentar registrar a incerteza por até mais um
segundo. A queda do emissor do canal de cancelamento interrompe o programa
por segurança. A execução direta do sandbox distingue falha de execução de
falha de gravação do diário.
