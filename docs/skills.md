# Skills e receitas

O módulo `vectora_engine::skills` recebe pacotes de um host confiável. Cada pacote contém nome, versão semântica, instruções, dependências e um digest BLAKE3 do JSON serializado com o campo integrity vazio. O digest detecta alterações, mas não autentica o autor.

`SkillRegistry::install` valida o conjunto inteiro antes de alterar o escopo. A instalação exige dependências presentes e compatíveis, sem ciclos. `remove` impede excluir pacotes ainda utilizados. `context_layer` resolve as dependências na ordem de uso e produz uma camada para o contexto da run. O host deve persistir o resultado de `export` em armazenamento com controle de acesso e restaurá-lo por `install`. Os escopos são independentes. A API ainda não oferece um catálogo remoto ou instalação de arquivos.

Os bindings Python e TypeScript expõem a validação de dependências de conjuntos instalados com uma versão por skill. A função retorna a ordem de dependências e rejeita versões incompatíveis, ausências e ciclos.
