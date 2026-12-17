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
  "steps": [{"tool": "calculator", "arguments": {"expression": "2+2"}}]
}
```

A CLI usa a mesma lista de ferramentas de leitura da conversa. Reexecutar
o mesmo programa e escopo reutiliza os resultados concluídos. Uma alteração
de conteúdo exige outro ID. A CLI interrompe a execução se houver um efeito
incerto. A reconciliação é feita pelo host Rust.
