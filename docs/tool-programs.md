# Programas de ferramentas

O runtime oferece uma sequência declarativa opcional de chamadas. Cada passo
pode preencher argumentos a partir de ponteiros JSON de resultados anteriores.
O formato não executa código nativo, não permite recursão e não oferece acesso
direto a arquivos ou rede. O host implementa `ProgramHost` e autoriza cada
chamada com a identidade, o recurso e a política vigentes.

O executor limita quantidade de passos, bytes e tempo. Os adaptadores devem
impor seus próprios limites de CPU, memória e saída durante a execução do
efeito. O host deve persistir os registros antes de executar o efeito, usar a
chave de idempotência e reconciliar estados incertos após interrupções.
Cancelar uma chamada em andamento produz um estado incerto.

`execute_tool_program` é uma API Rust de baixo nível. A integração depende de
um host que implemente autorização e armazenamento durável.
