# Ficha por status de leitura

Esta etapa organiza os controles da ficha conforme o status da leitura mais recente. A ERS já separa status e datas (RF-EST-01/03), avaliação e resenha (RF-AVA-01/02), e metas e desafios (RF-DES-01/02); não é necessário mudar esses requisitos para definir a disposição na interface.

| Status | Área mostrada na ficha | Situação |
| --- | --- | --- |
| Quero ler | Planejamento com estantes e acesso ao progresso | O vínculo com uma estante é independente do status. Metas formais continuam pendentes. |
| Lendo | Data de início, barra e edição do progresso | Data e progresso são salvos na leitura atual. |
| Lido | Data de término e avaliação por estrelas | Data fica na leitura atual; a nota existente pertence à edição. Resenha por leitura e humor continuam pendentes. |
| Pausado/Abandonado | Visão geral | Nenhum controle de progresso ou avaliação é oferecido fora do status pertinente. |

Visão geral e Arquivo e metadados são abas comuns a todos os status. O cabeçalho oferece o leitor interno para o primeiro anexo compatível. A aba de arquivos permite escolher outro anexo ou abri-lo no aplicativo do sistema. Ao mudar o status, a ficha seleciona a área pertinente e remove as áreas de outros status. A mudança de status não apaga datas nem progresso já salvos. Quando a ficha é aberta a partir da biblioteca, sua área inicial acompanha o status atual.

Na Visão geral, a sinopse e o total de páginas vêm dos metadados locais da edição. A ficha mostra a média pública e o número de avaliadores com a fonte identificada, separados da nota pessoal da aba Leitura concluída. Google Books e Open Library podem fornecer esses números na identificação do livro; valores ausentes aparecem como “Não informado”. A lista de gêneros, assuntos e etiquetas reúne as categorias obtidas do catálogo e as etiquetas locais já associadas à edição, sem atribuir uma origem falsa a cada item. A área de resenhas online abre a página correspondente do catálogo identificado ou a página da Open Library pelo ISBN. A disponibilidade de resenhas depende do catálogo e da conexão; textos de terceiros não são copiados para o banco, pois as APIs públicas de metadados não os fornecem de modo confiável. Os vínculos externos são validados antes de abrir o navegador.

Captura sintética da nova disposição: [`overview-pt.png`](../screenshots/rf-prg-01/overview-pt.png). Ela mostra o caso offline em que o catálogo não fornece avaliações nem vínculo para resenhas; números ou textos não são fabricados para preencher a ficha.

Em “Lendo”, total de páginas, barra e edição ficam no mesmo painel da aba Leitura; não há um segundo resumo de progresso no cabeçalho. A aba abre diretamente nesse status.

O vínculo atual com **estantes** é armazenado em `collection_item` por `edition_id`, separado do status em `reading`; mudar o status não remove o livro da estante. O vínculo com **metas ou desafios** ainda não foi implementado (RF-DES). Quando existir, deve permanecer associado ao livro ao mudar o status; a área de planejamento pode ficar oculta fora de “Quero ler”, mas isso não deve apagar o vínculo.

As datas são opcionais. O formato aceito é `AAAA-MM-DD`, validado como data real; o término não pode anteceder o início. Apagar o conteúdo e salvar remove somente aquela data. A gravação usa a chave `(edition_id, number)` e uma transação SQLite, sem alterar status, nota ou progresso. O banco já tinha as colunas `started_on` e `finished_on`, portanto não há migração de esquema.

Verificação: teste de transação e validação no `mai-db`, testes focados do workspace, e capturas GTK sintéticas em PT/EN que mudam o status e salvam as duas datas. Nenhum banco pessoal é usado nesses testes.

O teste de contrato GTK `ui_smoke` foi atualizado, com autorização da responsável pelo projeto, para exigir que a avaliação não apareça em “Quero ler” nem em “Lendo”, e apareça em “Lido”. Essa alteração está em `verifier_paths` do VSDD e exige recalibração pelo Development Lead antes de considerar o novo contrato calibrado.

## Navegação pelo acervo na série 0.7.x

O Início destaca o item mais recente. As prateleiras seguintes mostram primeiro as outras leituras em andamento e depois os demais itens recentes, sem repetir o destaque. A Biblioteca continua reunindo as estantes completas e os filtros por status. Quando uma prateleira limita a prévia a 24 capas, a contagem distingue o recorte do total.

Em Desafios, a pessoa pode usar uma estante como lista de leitura. Cada lista conta os itens ativos com status Lido e o total de itens ativos da própria estante. Abrir a lista aplica seu filtro na Biblioteca e limpa uma busca anterior. Uma estante vazia não indica conclusão. As contagens são locais e não criam vínculos com metas anuais nem gravam conquistas.

A conferência usa um acervo de teste com uma única edição, uma lista vazia, listas com itens em mais de um status e uma prateleira com mais de 24 itens. O total de cada lista deve coincidir com os itens exibidos ao abrir seu filtro, inclusive após uma mudança de status.
