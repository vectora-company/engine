# Comparação de agentes

O executor Linux usa processos isolados em diretórios temporários e um proxy
OpenAI-compatible local. Os agentes precisam estar instalados no PATH.
Configure o endpoint base do servidor sem o sufixo `/v1`.

```bash
export BENCH_UPSTREAM=http://100.115.214.83:8080
export BENCH_MODEL=qwen-local
read -rs BENCH_API_KEY
export BENCH_API_KEY
python3 benchmarks/compare.py benchmarks/example.json --output /tmp/engine-bench-001
```

O arquivo de saída deve ser um diretório novo. A execução faz pelo menos cinco
repetições por tarefa, agente e modo. Os adaptadores selecionam o mesmo modelo e
proxy. O modo comum fixa o endpoint e usa tarefas sem ferramentas. O modo padrão
preserva as configurações de ferramentas de cada agente, incluindo o workspace
da CLI da Engine. Para comparar ferramentas, adapte as configurações dos três
agentes e registre as diferenças. Os comandos são executados sem shell.

`results.jsonl` contém saídas, erros, amostras da árvore de processos e eventos
do proxy. `summary.json` resume aprovação, duração, RSS, primeiro token e custos.
`environment.json` registra as condições básicas. Guarde também as versões dos
binários e os commits usados em cada execução. O resultado pode conter conteúdo
produzido pelos agentes. Revise antes de publicar.

Para estimar custo, adicione `prices` ao JSON com `input`, `cache` e `output`
em moeda por milhão de tokens. Tokens em cache são subtraídos da entrada comum.
Sem uso informado pelo provedor, o custo fica ausente. A disponibilidade de
usage em streaming depende do cliente e do servidor.

RSS pode contar páginas compartilhadas mais de uma vez. PSS depende de acesso a
`smaps_rollup`. A memória do cgroup pode incluir outros processos da mesma
sessão. As amostras de CPU e I/O refletem os processos ainda vivos no instante
da coleta e podem perder filhos muito curtos. Primeiro token é observado no
proxy, incluindo o tempo de rede até o upstream.

Os exemplos usam tarefas textuais simples. Para tarefas de arquivo, informe
`fixture` em cada tarefa com o diretório de entrada copiado para cada tentativa.
A expressão `pattern` avalia stdout. Ajuste os comandos e critérios às versões
instaladas dos agentes antes de publicar resultados.

As tarefas de edição do modo padrão usam fixtures e testes restaurados pelo
executor antes da verificação. O relatório registra versões disponíveis dos
binários e o modelo configurado. Os comandos de verificação executam código
produzido pelos agentes. Use um ambiente isolado para executar a bateria.

## Verificação dos adaptadores

Com os três executáveis no PATH, a verificação sintética executa cinco
repetições de duas tarefas textuais em ambos os modos, usando um servidor
determinístico em loopback.

```bash
python3 benchmarks/smoke.py --output /tmp/engine-bench-smoke
```

O modo comum remove declarações de ferramentas no proxy. O modo padrão
preserva as configurações de cada agente. Os tempos sintéticos verificam o
executor e a integração dos clientes. A qualidade e a latência de inferência
exigem uma execução com um modelo real.

O proxy solicita `stream_options.include_usage` em respostas streaming para
coletar tokens. Defina `"stream_usage": false` na configuração quando o
servidor não aceitar essa opção. Nesse caso a contagem pode ficar indisponível.

O resumo inclui distribuições das amostras observadas, falhas de processo e
tokens reportados. CPU e I/O usam o máximo observado na árvore durante cada
tentativa e podem subestimar processos já encerrados. O cgroup é compartilhado
com outros processos quando não há isolamento dedicado. Os percentis de primeiro
token são calculados por requisição observada.

## Concorrência

A configuração opcional `concurrency` controla quantas tentativas executam
simultaneamente, de 1 a 32. O padrão é 1. Cada tentativa recebe um proxy próprio
para separar requisições e custos. O ambiente registra a concorrência usada.
Aumentar esse valor também aumenta a disputa pelo servidor do modelo.
O resumo inclui o tamanho lógico do workspace ao final da tentativa, quando
disponível. Essa medida inclui os arquivos iniciais da fixture.
