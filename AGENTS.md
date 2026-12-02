# Instruções para agentes: Vectora Engine

## Fonte de verdade

- Confirme comportamento implementado em crates/, bindings/, testes e workflows.
- Use os documentos para explicar o código atual. Uma proposta, issue, checklist ou nome de API não prova que uma capability está completa.
- O núcleo Rust é a implementação compartilhada. Não replique em Python ou TypeScript a lógica já presente no core.
- Issues e pull requests são estado remoto e podem mudar. Consulte o GitHub para obter status atual.
- Use descrições concretas do estágio de desenvolvimento, da versão e da maturidade por API.

## Limites de arquitetura

- Preserve as fronteiras entre core, adapters e produtos consumidores.
- O harness contém contratos e coordenação; não presuma que autentica o host, executa adapters, fornece sandbox ou garante exactly-once.
- A Engine usa MCP como cliente. Não adicione responsabilidade de servidor MCP ao produto.
- Não introduza frameworks ou runtimes paralelos sem decisão de arquitetura explícita.
- Não introduza unsafe sem revisão explícita.
- Justifique dependências Rust e confira compatibilidade com a versão mínima suportada. Registre mudanças nos manifests e lockfiles usando os gerenciadores do projeto.

## Documentação

- Escreva Markdown em português claro, com caminhos que existam.
- Descreva implementação com referências a símbolos do código e testes que a sustentem.
- Separe comportamento presente, limites conhecidos e propostas.
- Não copie relatórios históricos como se fossem estado atual. Se uma medição for importante, registre commit, comando, ambiente e resultado.
- Ao mudar a superfície pública, atualize os guias pertinentes e os bindings afetados.

## Fluxo de trabalho

- Antes de escolher uma etapa, confira a árvore de trabalho, branch, commits e pull requests abertos. Pull requests podem estar empilhados.
- Não crie worktree por iniciativa própria.
- Restrinja mudanças ao pedido; revise diff e stage e não inclua segredos nem artefatos gerados.
- Use Conventional Commits, com título em português que explique a mudança.
- Siga a política local de commit, push e pull request. Não aprove PR nem crie issue sem pedido de brunosrz.
- Decisões que alterem contrato, arquitetura, dados, segurança ou compatibilidade devem ser apresentadas a brunosrz depois do trabalho independente.

## Qualidade

Os comandos locais agregados são scons install, scons lint e scons tests. Rode verificações pertinentes à alteração e informe claramente o que passou, falhou ou não foi executado. Para mudanças em workflows, confira também a simulação aplicável descrita em CONTRIBUTING.md.
