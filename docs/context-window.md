# Janela de contexto

A projeção preserva instruções de sistema e o turno mais recente. Turnos
anteriores são mantidos inteiros, incluindo chamadas e resultados de ferramentas.
A entrada original permanece no histórico. A projeção registra os índices mantidos,
o digest da entrada e o orçamento para reprodução.

Hosts Rust podem usar `project_context` com um contador do tokenizer do modelo,
incluindo enquadramento e custo de mídia. Para modelos com tokenização baseada em
bytes, a CLI e o servidor oferecem uma estimativa conservadora opt-in. Essa
estimativa recusa mídia e não substitui a contagem específica do provedor.

No servidor, configure `context_budgets` por identificador de modelo no TOML,
com `window_tokens` e `reserved_output_tokens`. Na CLI, configure
`ENGINE_CONTEXT_BUDGET` como JSON com os mesmos campos. O limite reservado
também limita a saída enviada ao provedor.

Se as instruções e o último turno não couberem ou houver pares de ferramentas
incompletos, a chamada falha. A projeção registra explicitamente os índices
omitidos. A implementação atual usa seleção de turnos, sem sumarizador automático.
