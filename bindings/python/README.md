# Binding Python

O pacote vectora-engine fornece uma API Python sobre o núcleo Rust usando PyO3. A camada Python converte valores e encaminha operações para a extensão nativa; não implementa clientes de provider em paralelo.

## Desenvolvimento

Na raiz, instale dependências com scons install. Para compilar e instalar no ambiente Python ativo:

    cd bindings/python
    uv run --project ../.. maturin develop

A API pública está em python/vectora_engine/**init**.py e a extensão em native/src/lib.rs. O arquivo _native.pyi descreve a superfície nativa tipada.

As funções de chat incluem chamadas completas e streaming assíncrono. Fechar o iterador encerra a leitura do stream e propaga cancelamento conforme o adapter HTTP. Requests persistíveis não incorporam bytes inline; requests efêmeros aceitam mídia apenas para a chamada atual.

O pacote também expõe APIs de provider, LLM, harness e storage. Consulte docs/reference/ e a anotação de tipos para assinaturas, retornos e erros exatos.

## Testes

Na raiz, rode uv run pytest. Para focar no binding, use pytest em bindings/python/tests. Integrações com serviços só executam quando os endpoints de teste correspondentes estão configurados.
