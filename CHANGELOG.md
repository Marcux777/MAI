# Changelog

Todas as mudanças relevantes serão documentadas neste arquivo.

O formato segue [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
e este projeto adota [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.7.2] - 2026-12-18

### Added
- No menu **Aparência**, escolha separadamente o estilo do tema, da navegação e das prateleiras. O visual clássico continua sendo o padrão; o estilo moderno é opcional, e claro e escuro funcionam com qualquer combinação.
- Inicie uma releitura preservando as sessões, o progresso e a nota de cada leitura no histórico.
- Vincule um EPUB a uma edição já cadastrada. Filtre a biblioteca por ano de leitura e nota e ordene por status, estante ou data de leitura.
- Importe um CSV do Goodreads com prévia. A importação não sobrescreve edições existentes. Acervos SQLite antigos compatíveis são importados em uma cópia verificada, sem alterar o original.
- O indicador na barra superior mostra o estado de rede informado pelo sistema, sem prometer acesso a um serviço específico.
- Com `--allow-organize`, o agente pode editar descrições e assuntos de estantes, localizar itens sem estante, mover até 100 de uma vez e cadastrar artigos diretamente na estante escolhida.

### Changed
- Preferências de idioma e de consultas online por finalidade. Sem escolha de idioma, o desktop segue o idioma do sistema quando reconhecido.
- O esquema do acervo ganha campos de descrição e assuntos das estantes e notas por leitura. Para atualizar um acervo existente, confirme a atualização no desktop; a MAI cria uma cópia de segurança antes de modificar o banco.

### Fixed
- A nota anterior à primeira leitura é preservada, inclusive ao importar do Goodreads. Sessões com data futura são recusadas; uma sessão anterior à mais recente entra apenas no histórico.
- Desligar **Adicionar artigo** bloqueia imediatamente as consultas externas e downloads por identificador via MCP na sessão aberta, sem desligar a busca local.
- Ao trocar de acervo, o seletor pendente de destino BibTeX é cancelado. Capas de estantes com poucos livros se mantêm juntas, com as legendas alinhadas.

### Uso e instalação
- O download assinado inclui o desktop para Linux x86-64. Consulte as [instruções de instalação](https://github.com/Marcux777/MAI/blob/v0.7.2/README.md).

## [0.7.1] - 2026-12-13

### Added
- Leia PDFs e EPUBs na MAI e retome a leitura de onde parou.
- Busque nos anexos, salve filtros e compare destaques no fichamento.
- Edite referências e gere citações e bibliografias em seis estilos.
- Anexe cópias de PDFs ou vincule os originais sem movê-los.
- Restaure itens da lixeira e encontre trabalhos relacionados.
- Conecte agentes pelo MCP com permissões separadas para leitura e escrita.

### Changed
- A biblioteca reúne os filtros em uma lista pesquisável e dá mais espaço às capas.
- A atualização do acervo pede confirmação e cria uma cópia de segurança do banco.

### Fixed
- Ao trocar de acervo, a seleção e os avisos anteriores deixam de aparecer na nova biblioteca.
- Notas, referências, comentários e cadastros com alterações pedem confirmação antes do descarte.
- Editar um destaque preserva a página aberta. Trocar o tema mantém a posição na biblioteca.
- O seletor de arquivos mantém as ações visíveis em janelas estreitas.

### Uso e instalação
- O download contém o desktop para Linux x86-64. Para PDFs, instale Poppler e prlimit. O OCR usa Tesseract. As citações usam Pandoc com citeproc e estilos CSL. Veja as [instruções de instalação](https://github.com/Marcux777/MAI/blob/v0.7.1/README.md).
- A importação de BibTeX, BibLaTeX, RIS, CSL-JSON e parte do Zotero RDF oferece prévia e relatório. Confira os [limites do intercâmbio](https://github.com/Marcux777/MAI/blob/v0.7.1/docs/specs/intercambio.md) e mantenha uma cópia dos anexos além do backup do banco.
- O [servidor MCP](https://github.com/Marcux777/MAI/blob/v0.7.1/docs/specs/mcp.md), a captura para Chromium, os conectores de editores e o serviço de grupos são opcionais e têm instalação separada. Trechos enviados a um agente podem ficar no histórico do modelo. Consulte os [testes e limites das integrações](https://github.com/Marcux777/MAI/blob/v0.7.1/docs/serie-07.md).

## [0.6.2] - 2026-12-12

### Added
- Progresso de leitura por página ou porcentagem na aba Leitura, enquanto o livro está em "Lendo", com o total
  de páginas no mesmo painel. O valor pode ser trocado de formato ou removido.
- Registro manual de sessões de leitura (data, páginas inicial e final, duração). Salvar uma sessão atualiza a
  página do progresso, e o histórico continua visível quando o livro passa a "Lido".
- Cronômetro de sessão em Leitura, com pausar e retomar; o tempo das pausas fica de fora. "Salvar sessão" grava
  a sessão medida e "Descartar sessão" fecha sem gravar.
- A ficha do livro se organiza pelo status da leitura ("Quero ler", "Lendo", "Lido"), e a Visão geral mostra
  sinopse, total de páginas, média pública com o número de avaliadores e a fonte, gêneros e etiquetas, e um
  link para as resenhas no catálogo. Dados que o catálogo não fornece aparecem como "Não informado".

### Changed
- A aba "Dados" passou a se chamar "Configurações".
- O acervo ganha campos de progresso e a tabela de sessões. Ao abrir um acervo existente, a MAI pede
  "Atualizar este acervo" e grava uma cópia de segurança conferida antes de mudar a estrutura.

### Fixed
- Quando a atualização do acervo recusa um progresso antigo inválido (fração, fora do limite ou conflitante), a
  mensagem diz o motivo em vez de um erro interno do banco.

## [0.6.1] - 2026-12-08

### Fixed
- A Biblioteca não chama mais artigos de "livros": contagens e mensagens dizem "itens", ou "artigos"/"livros"
  no filtro do grupo.
- As legendas das prateleiras (páginas, nota) ficam alinhadas com as capas.
- Marcar um artigo como livro e depois como artigo de novo mantém o subtipo do catálogo (por exemplo, artigo de
  periódico) em vez de gravar o tipo genérico "artigo".

## [0.6.0] - 2026-12-08

### Added
- Livros e artigos separados na Biblioteca (filtros "Livros", "Artigos" e "Outros"), com palpite do tipo na
  importação de PDF e "Marcar como livro/artigo" na ficha.
- "+ Artigo por DOI": cadastra um artigo pelo DOI ou id do arXiv (Crossref, com DataCite como reserva) e, se
  houver, baixa o PDF aberto (arXiv ou OpenAlex), pedindo confirmação antes de baixar de outro site.
- Modo "Selecionar" na Biblioteca e "Exportar .bib…": exporta os itens marcados em BibTeX, com chaves no estilo
  do Zotero.
- Logo novo da MAI na barra superior e no ícone da janela.
## [0.5.3] - 2026-12-08

### Added
- "Buscar metadados" nos detalhes rápidos (botão direito num livro): identifica o livro nos catálogos online e
  preenche só os campos vazios; resultado incerto vai para a revisão. Sem resposta ou sem resultado, a identificação
  anterior fica.

### Fixed
- Artigo com muitos autores (o arquivo traz só o primeiro) não cai mais para o fim da lista nem fica fora da revisão:
  a semelhança de autor considera cada autor do arquivo. Isso só ordena os resultados; não grava nada sozinho.

## [0.5.2] - 2026-12-08

### Added
- A página do livro avisa quando ele parece o mesmo livro que outro do acervo (mesmo título e primeiro autor) e
  oferece "Comparar e mesclar".
- Sinopse do Open Library (da edição ou, se ela não tiver, da obra) na consulta por ISBN; a importação passa a
  gravar a sinopse do resultado escolhido, sem trocar a que já existe.

### Changed
- O OpenAlex passa a ser o primeiro plugin nativo, pelo contrato de plugins (SPEC-PLG-1); o comportamento visível é
  o mesmo.
- A estante recarrega a cada livro importado, sem esperar o fim do lote.
- O painel "Tarefas" da tela Dados vira "Tarefas do servidor" e diz que as importações da janela aparecem na barra
  de baixo.

### Fixed
- Capas indicadas pelos catálogos são baixadas depois da importação, da busca automática e da revisão (antes só o
  endereço era gravado).
- Editora e páginas vêm da ficha da edição no Open Library (`/isbn/{isbn}.json`), não da obra.
- Idioma do Open Library gravado em duas letras ("en", não "eng").
- "Adicionar livro" guarda o ano do resultado escolhido; editora, páginas e idioma quando a busca foi por ISBN.
- Sem chave do Google Books, a busca manual não diz mais "Busca online indisponível" quando o Open Library responde.
- "1 página" no singular; "Nada para revisar" só com a fila de revisão vazia.

## [0.5.1] - 2026-12-07

### Added
- "Adicionar livro" aceita DOI: busca no Crossref e, se ele não conhecer, no DataCite (inclui arXiv). O livro ou
  artigo cadastrado ganha o tipo e os dados bibliográficos na busca automática seguinte.

### Changed
- Nota da identificação automática: título 45%, autor 45% e ano 10%, só sobre o que os dois lados têm; o que falta
  não pesa contra. Livro sem autor vai no máximo para a revisão. Editora e idioma não pontuam. Grava sozinho só com
  título e autor batendo, nota de 0,85 e folga de 0,05 sobre outra obra; outra edição da mesma obra não atrapalha
  (Sapiens e Clean Code deixam de ir para a revisão).

### Fixed
- A fila de revisão mostra todo livro não gravado com nota a partir de 0,65; resultados do OpenAlex com nota acima
  de 0,85 sumiam dela.

## [0.5.0] - 2026-12-07

### Added
- Tipo e dados bibliográficos em CSL por edição: tipo (artigo de periódico, trabalho de evento, livro, capítulo,
  tese, relatório…), periódico, data, volume, número, páginas e chave de citação (`sobrenome` + `ano` + `palavra`),
  vindos do Crossref, DataCite e OpenAlex. Livros já identificados com DOI ou arXiv são completados uma vez.
  A ficha do livro mostra esses dados.

### Changed
- A estrutura do acervo muda: ao abrir, a MAI pede "Atualizar este acervo", com cópia de segurança antes.
- Dos resultados do Crossref e do OpenAlex guardados, só os nomes dos autores (sem ORCID nem afiliação).

## [0.4.2] - 2026-12-07

### Fixed
- Busca automática de metadados que terminava sem gravar nada: sem chave, o Google Books (cota esgotada o dia todo)
  fica de fora; no Open Library, sem resultado para título e autor, a busca tenta só o título.
- Open Library não mistura mais editora, idioma e ISBN de outras edições (um livro em português saía "em inglês").
- OpenAlex não grava sozinho: o resultado vai para a revisão, sem o idioma dele.
- Autor vazio ou "Desconhecido" é preenchido também em livro cadastrado à mão.

## [0.4.1] - 2026-12-07

### Fixed
- A busca automática de metadados parava em "Buscando dados: 0 de N" logo no primeiro lote (erro interno na tela);
  agora a passada anda e termina.

## [0.4.0] - 2026-12-07

### Added
- Busca automática de metadados: ao abrir, com o modo online ligado, a MAI completa em segundo plano os livros nunca
  pesquisados, com "Buscando dados: X de N · Parar" e retomada na abertura seguinte. Só preenche campos vazios e não
  sobrescreve o que foi editado; confiança média vai para a revisão.
- Artigos científicos: DOI e arXiv lidos do PDF, com dados do Crossref e do DataCite; PDF sem identificador é buscado
  pelo título no OpenAlex. Livros didáticos pelo ISBN, com o volume na série.
- Privacidade: título que é só o nome do arquivo não sai na busca automática; a tela Dados diz o que é enviado e para
  onde. O cliente de metadados do desktop aceita só HTTPS e uma lista fechada de sites, também nos redirecionamentos.

## [0.3.0] - 2026-12-07

### Added
- Capas na ficha do livro: anexar PNG ou JPEG, buscar no Open Library ou no Google Books, remover e "Desfazer" a
  última troca. A capa fica no acervo e funciona sem internet; com o modo offline ligado, a busca não sai do computador.
- Organizador pela tela: aplicar a prévia com confirmação e progresso, lista das últimas 10 organizações com "Desfazer".
  Nada é sobrescrito; uma organização interrompida é concluída ou desfeita ao abrir o acervo.
- Fila de revisão para livros com confiança entre 0,65 e 0,85 (aceitar, recusar ou corrigir) e mesclagem de
  duplicatas, com cópia de segurança automática antes de cada mesclagem.

## [0.2.0] - 2026-12-06

### Added
- Aviso de atualização ao abrir, no canto inferior esquerdo, com "Baixar e instalar" (assinado e conferido).
- Cópia de segurança, restauração e exportação (JSON e CSV do Goodreads) na tela Dados.
- Atualização do acervo pela tela, com cópia antes e confirmação.
- Status de leitura (Quero ler, Lendo, Pausado, Lido, Abandonado) e prévia do organizador.
- Modo offline: liga ou desliga as consultas online e mostra para onde vão os dados.
- Interface gráfica em GTK4 (etapa 1): escolha do acervo, Início, Biblioteca, Ficha do livro, Descobrir, Desafios,
  Estatísticas e Dados, em claro e escuro; busca, nota, lido/não lido, importação por cópia e abrir arquivo.
- Atualização ao abrir: a MAI busca uma versão nova no GitHub e mostra um cartão no canto inferior esquerdo, com as
  novidades, "Baixar e instalar", "Agora não" e "Pular esta versão". O manifesto é assinado (Ed25519) e a troca do
  executável é atômica, com prova de carga e a versão anterior guardada ao lado. Dados > "Buscar atualizações ao abrir"
  desliga a busca. Só as versões publicadas buscam e instalam; o GitHub vê o endereço IP.
- Publicação em três jobs (build, sign, publish) com o manifesto assinado em um ambiente protegido.

### Removed
- Todo o código Python: backend antigo, interface Qt, testes Python, empacotamento, Docker e Makefile. O projeto fica
  sem interface gráfica até a interface em Rust.

## [0.1.0] - 2025-12-13

### Added
- Release inicial (MVP).
