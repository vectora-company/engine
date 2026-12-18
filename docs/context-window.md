# Janela de contexto

A CLI e o servidor projetam o histórico pelo mesmo módulo da Engine. A janela
reserva a saída, preserva instruções de sistema e o turno mais recente. Turnos
anteriores são mantidos inteiros, incluindo chamadas e resultados de ferramentas.
Pares incompletos e instruções obrigatórias que excedem a janela geram erro.

A estimativa por bytes é opt-in. Na CLI, configure `ENGINE_CONTEXT_BUDGET`
como JSON com `window_tokens` e `reserved_output_tokens`. No servidor,
configure `context_budgets` por identificador de modelo no TOML. A reserva
também limita a saída enviada ao provedor. A estimativa recusa mídia. Hosts Rust
podem fornecer um contador específico do modelo, incluindo o custo de mídia e
do enquadramento, a `project_context`.

Quando há espaço, a projeção por bytes inclui um resumo extrativo identificado
como conteúdo não confiável. A API `project_context_with_summary` aceita um
sumarizador com algoritmo, revisão e reserva explícitos. Falhas ou resumos acima
do limite geram erro. Se a reserva não couber junto ao conteúdo obrigatório,
a projeção mantém a seleção de turnos completos e registra os índices omitidos.

Antes de enviar a requisição, CLI e servidor persistem um `context_snapshot.v1`
com a entrada original, o digest, os índices, o orçamento e o resumo. O método
`ContextSnapshot::replay` valida a origem e reproduz a entrada selecionada.
O histórico da sessão permanece íntegro. Os snapshots contêm dados da conversa
e seguem as mesmas restrições de acesso do armazenamento da Engine.
