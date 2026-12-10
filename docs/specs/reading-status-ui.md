# Ficha por status de leitura

Esta etapa organiza os controles da ficha conforme o status da leitura mais recente. A ERS já separa status e datas (RF-EST-01/03), avaliação e resenha (RF-AVA-01/02), e metas e desafios (RF-DES-01/02); não é necessário mudar esses requisitos para definir a disposição na interface.

| Status | Área mostrada na ficha | Situação |
| --- | --- | --- |
| Quero ler | Planejamento: indicação de associação a metas e desafios | A associação depende da implementação de RF-DES. Não há botão que simule uma gravação inexistente. |
| Lendo | Data de início, barra e edição do progresso | Data e progresso são salvos na leitura atual. |
| Lido | Data de término e avaliação por estrelas | Data fica na leitura atual; a nota existente pertence à edição. Resenha por leitura, citações e humor são mostrados como pendentes. |
| Pausado/Abandonado | Visão geral | Nenhum controle de progresso ou avaliação é oferecido fora do status pertinente. |

Visão geral e Arquivo e metadados são abas comuns a todos os status. Ao mudar o status, a ficha seleciona a área pertinente e remove as áreas de outros status. A mudança de status não apaga datas nem progresso já salvos. Quando a ficha é aberta a partir da biblioteca, sua área inicial acompanha o status atual.

As datas são opcionais. O formato aceito é `AAAA-MM-DD`, validado como data real; o término não pode anteceder o início. Apagar o conteúdo e salvar remove somente aquela data. A gravação usa a chave `(edition_id, number)` e uma transação SQLite, sem alterar status, nota ou progresso. O banco já tinha as colunas `started_on` e `finished_on`, portanto não há migração de esquema.

Verificação: teste de transação e validação no `mai-db`, testes focados do workspace, e capturas GTK sintéticas em PT/EN que mudam o status e salvam as duas datas. Nenhum banco pessoal é usado nesses testes.

O teste de contrato GTK `ui_smoke` foi atualizado, com autorização da responsável pelo projeto, para exigir que a avaliação não apareça em “Quero ler” nem em “Lendo”, e apareça em “Lido”. Essa alteração está em `verifier_paths` do VSDD e exige recalibração pelo Development Lead antes de considerar o novo contrato calibrado.
