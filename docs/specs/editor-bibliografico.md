# A3 · Editor bibliográfico

Uma ficha editável por edição com os tipos CSL da MAI, título obrigatório, subtítulo, autoria, orientação, edição, tradução, resumo, palavras-chave, DOI, ISBN, ISSN, PMID, periódico, evento, volume, número, páginas, publicação, editora, URL, acesso e chave. Um nome por linha na ordem de citação (Sobrenome, Nome ou literal). Datas ISO, publicação aceita ano e ano-mês. IDs de outros esquemas e demais campos do registro CSL são preservados.

- A3a, serviço local. Ler o estado bibliográfico atual e devolver campos editáveis e revisão. Receber alterações parciais com revisão obrigatória. Conferir novamente na transação de escrita. Rejeitar revisão antiga, campo desconhecido, valor inválido, título vazio, DOI/ISBN duplicados, colisão de chave ou campo extenso sem alterar a ficha. Uma string vazia limpa apenas o campo opcional indicado. ISSN pertence ao periódico e pode se repetir. Não compartilhar alterações entre edições de uma obra. Campos do trabalho comuns a várias edições exigem tratamento explícito. Usar a estrutura CSL existente e manter coerência com a busca, o cadastro e a exportação. Não enviar dados a serviços externos.
- A3b, janela de edição na ficha. Mostrar os valores atuais, validar ao salvar, manter o formulário em erro e atualizar a ficha após sucesso. Cancelar não muda dados. Leitura e gravação fora da thread gráfica. Um diálogo não grava em outro acervo.
- A3c, ferramentas MCP. Exigir nova capacidade independente de edição nas duas pontas. Ler campos e revisão, alterar só os campos pedidos na versão esperada. Impedir gravação cruzada após troca de acervo. Não incluir tags pessoais, notas, anexos, histórico ou caminhos. Avisar que resumo, URL e campos bibliográficos poderão ir ao modelo. Configuração instalada inalterada.
- Testes em acervo de exemplo, incluindo criação por DOI, editar e reabrir, campos apagados, caracteres acentuados, duplicatas e revisões concorrentes, permissões, FTS e exportação. Conferir o GTK e SDK.

O resumo e as palavras-chave são os campos CSL abstract e keyword da edição. Manter separados descrição da obra e tags pessoais. Papéis não autorais ficam no CSL. Conservar a autoria estruturada quando não editada. Para obra compartilhada, ao alterar autores ou título criar uma obra própria para a edição, preservando dados compartilhados e série. Usar revisão derivada apenas dos campos bibliográficos e da identidade do banco e edição. Usar uma lista fechada de campos de texto, no máximo 64 KiB no registro, validar identificadores, datas reais, chave BibTeX e URLs HTTP(S) sem credenciais. Nenhum enriquecimento deve substituir o registro manual.

O conjunto fechado é a constante CSL_TYPES em mai-core/src/csl.rs, os 45 tipos do CHECK de edition.item_type. Todos aceitam os mesmos campos, sem apagar os demais ao trocar de tipo.

| Campos | Projeção |
| --- | --- |
| type, title, publisher, container-title, volume, issue, page, issued | Registro CSL e colunas homônimas da edição (item_type, container_title e ano em pub_year) |
| subtitle, citation_key | Colunas da edição, chave validada por bibtex::valid_key |
| author | Array CSL na ordem informada e nomes em work_author para a busca |
| editor, translator, supervisor | Arrays de nomes no registro da edição. supervisor é uma extensão da MAI |
| abstract, keyword, event-title, URL, accessed, ISSN | Registro da edição, sem substituir tags ou descrição |
| DOI, ISBN, PMID | Registro e identificadores. ISBN válido fica na forma ISBN13 |

Na mudança de título ou autores, se houver outra edição nessa obra, copiar work e seus vínculos de autoria e série e redirecionar apenas a edição escolhida à nova obra. Preservar IDs da edição, anexos e relacionamentos. Editar os campos da nova obra e atualizar FTS pelo serviço de livros. O título e os autores novos devem ser recuperáveis pela busca e pela exportação BibTeX.

A revisão é SHA-256 de uma serialização JSON determinística de identidade do banco (dispositivo e inode), edição, ID de obra, campos ordenados por chave, identificadores e registro CSL de origem. A atualização relê e compara sob BEGIN IMMEDIATE antes de aplicar. Conflitos preservam a edição concorrente. A revisão não constitui permissão.

Somente a opção explícita --allow-edit e, com ponte, também o sufixo ,edit de MAI_MCP, autorizam acesso a uma ficha ampliada por chamada e gravação nessa sessão. O cliente pode compartilhar ou reter os campos. O serviço não grava logs de conteúdo. Remover a opção e reiniciar encerra a autorização. A ferramenta mai_get mantém o escopo anterior.

ISSN não é chave exclusiva de uma edição. A tabela identifier exige unicidade global por esquema e valor. Ao editar o ISSN de uma ficha antiga que o guardava como identificador, transferir o valor atualizado para o CSL e retirar o identificador antigo nessa mesma transação. Apagar o ISSN remove as duas representações. Se o campo for omitido, manter inclusive o identificador legado.
