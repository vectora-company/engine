# Mídia no chat

O contrato persistível usa `ContentPart` com tipos `image`, `audio`, `video`,
`document` e `file`. Cada parte contém `media_ref` com `asset_id`, `sha256`
(hexadecimal minúsculo), `mime_type`, `size_bytes` e `name`. Pode incluir
`text` e referências a `previews` produzidos pelo host. O nome é descritivo e
nunca deve ser usado como caminho.

O host mantém os bytes em seu `MediaStore`. A Engine verifica tamanho, digest e
tipo ao materializar a referência e limita o volume de mídia. Os bytes inline
existem apenas no pedido efêmero ao provider. Histórico, checkpoints e ledger
devem guardar referências e decisões, sem bytes. O host controla acesso e
retenção dos assets.

## Resolução por modalidade

O resolvedor usa override do consumidor, metadados do gateway, perfil conhecido
do modelo e perfil do provider, com padrão conservador. A capacidade depende do
modelo e da operação. A tabela mostra o perfil geral do adapter, sujeito a essas
regras.

| Provider      | Visão      | PDF        | Áudio      | Vídeo      | Imagem em resultado de tool |
| ------------- | ---------- | ---------- | ---------- | ---------- | --------------------------- |
| Anthropic     | Sim        | Sim        | Não        | Não        | Sim                         |
| Google/Gemini | Sim        | Sim        | Sim        | Sim        | Sim                         |
| OpenAI        | Sim        | Sim        | Indefinido | Não        | Sim                         |
| Cohere        | Indefinido | Não        | Não        | Não        | Não                         |
| Outros        | Indefinido | Indefinido | Indefinido | Indefinido | Indefinido                  |

A preparação escolhe envio nativo, imagens derivadas, texto ou referência.
Cada decisão registra modo e motivo sem incluir bytes. A conversão de páginas,
quadros e transcrições cabe ao host. Quando uma recusa de mídia é identificada
antes de uma resposta visível, o fluxo pode preparar a alternativa textual.
Resultados de ferramentas admitem partes de texto e imagem por referência.

As operações públicas de preparação em Python e TypeScript encaminham ao
núcleo Rust. Os adapters específicos determinam a codificação final e podem ter
restrições adicionais de modelo, tamanho e endpoint. Os testes de mídia do
núcleo e dos bindings cobrem validação de referências e preparação.
