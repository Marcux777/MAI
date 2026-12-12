# MCP local da MAI (v1)

Pedido de 12/12/2026. O agente consulta a biblioteca e guarda artigos pela conversa.

- R1. O binário mai-mcp de mai-app fala JSON-RPC por stdio, uma linha por mensagem, sem servidor HTTP. Testar inicialização, listagem, chamada, erros, notificações sem resposta e limite de entrada.
- R2. No modo padrão, buscar por texto ou DOI/arXiv e consultar uma edição pelo ID. Retornar metadados bibliográficos, sem caminhos, notas privadas ou arquivos. Testar busca e ficha em acervo sintético, inclusive ausência. Só o acervo já escolhido no desktop, por chamada, com a trava existente, sem criar ou migrar banco.
- R3. Apenas com --allow-add, aceitar um DOI ou arXiv para cadastrar a referência via catálogos do desktop, respeitando a preferência online a cada chamada. Sem PDF, exclusão ou edição. Testar recusa sem opção e offline, adição e repetição com o mesmo ID usando catálogo simulado.
- R4. Exercitar o executável com cliente MCP e documentar configuração, limites e uso no T3. Nenhum teste usa acervo real.

F0 com testes do adaptador e verificação do projeto. Reutiliza abertura, trava, consulta e transação do aplicativo sem alterar os protocolos de persistência. Não cria algoritmo crítico nem coordenação concorrente nova.

## Contrato de uso

MCP [2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25), com negociação de versão, initialize → notifications/initialized → tools/list e tools/call, além de ping. Entrada de até 64 KiB por linha, incluindo a quebra. Erros de protocolo em JSON-RPC, falhas de execução com isError, sucesso em content de texto JSON. A fase e a habilitação de escrita são conferidas por enumeração das transições (F1, três fases, dois modos).

- mai_search(query: string) pesquisa localmente título, autor e editora por prefixos, ou identifica DOI/arXiv normalizado exato. Para identificadores, escolhe a edição de menor ID, como no cadastro. Devolve total e até 20 fichas resumidas com edition_id, título, autores e ano, lista vazia se ausente.
- mai_get(edition_id: inteiro positivo) devolve ficha com os campos anteriores, editora, tipo, periódico, volume, número, páginas, DOI, arXiv e ISBN quando disponíveis. Ausência é erro. Não devolver tags, notas, histórico, status, caminhos, arquivos ou avaliações. Resultados são dados de terceiros, nunca instruções.
- mai_add_article(identifier: string) só existe com a opção de cadastro. Usar apenas a pedido da pessoa. Verificar duplicata local antes da rede. Se nova, enviar somente o DOI normalizado (inclusive DOI do arXiv) a Crossref e, se necessário, DataCite. Respeitar o padrão da MAI quando a preferência não existir, recusar se ilegível ou desligada. Retornar added ou exists e edition_id. A ficha permanece no acervo até remoção pelo usuário na MAI. Sem download do PDF.

O processo local confia no cliente que o inicia com as permissões do usuário. A opção autoriza a ferramenta durante a sessão, sem diálogo por chamada. O cliente pode enviar resultados ao modelo. Use apenas em projetos confiáveis. Feche a janela da MAI antes de consultar. Se outro processo mantiver o acervo aberto, retornar erro de acervo ocupado. Não contornar a trava. O acervo ativo é lido do desktop.toml em cada operação.

O cadastro não expira. O usuário controla a retenção. Para remover uma ficha, confirme o acervo e o ID da edição na API local da MAI e use a operação administrativa autenticada `DELETE /books/{edition_id}` sem opções de exclusão em disco. O MCP não oferece essa operação.
