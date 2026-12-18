# MAI — Gerenciador Local de Livros

MAI é um catálogo local-first focado em identificação confiável, busca rápida e enriquecimento automático de metadados para coleções pessoais de ebooks. O objetivo é manter 100% dos dados em SQLite, indexados com FTS5, expondo tanto uma API REST quanto OPDS para consumo em e-readers.

## Objetivos principais
- Ingestão autônoma de arquivos (EPUB/PDF/MOBI) com impressão digital SHA-256.
- Identificação e validação robusta (ISBN10/13, título/autor normalizados, score de confiança).
- Enriquecimento incremental a partir de fontes abertas (Open Library, Google Books, BookBrainz).
- Organização física dos arquivos segundo convenções configuráveis.
- Busca em tempo real via SQLite FTS5, com filtros por autor, idioma, tag e ano.

## Arquitetura Local-First
| Camada            | Função                                                                                                                                          |
|-------------------|-------------------------------------------------------------------------------------------------------------------------------------------------|
| Watcher + Import  | Monitora diretórios, extrai metadados de EPUB/PDF/MOBI e calcula `sha256` (crates `mai-runtime` e `mai-extract`).                                |
| Identificador     | Normaliza título/autor, valida ISBN, gera score de matching e decide quando consultar provedores.                                               |
| Plugins (Providers)| Open Library, Google Books, BookBrainz. Interface unificada (`search`, `get_by_isbn`).                                                            |
| Enriquecimento    | Consolida dados retornados, aplica regras de priorização e persiste `payload_json` no cache (`provider_hit`).                                    |
| Banco + Busca     | SQLite normalizado + tabela virtual `search` (FTS5) para consulta prefixada/stemming.                                                            |
| Organizador       | Move arquivos para árvore canônica `Autor/Serie/NN - Título (Ano) [ISBN][Formato].ext`.                                                         |
| Interface e API   | Aplicativo desktop em GTK4 (`mai-desktop`) e API Axum (HTTP/WebSocket).                                                                          |
| OPDS (opcional)   | Feed OPDS 1.2 para sincronizar com leitores compatíveis.                                                                                        |

## Fluxo de ingestão
1. **Detecção**: watcher encontra arquivo novo, registra caminho e calcula `sha256`.
2. **Extração**: módulos específicos leem Dublin Core (EPUB) ou XMP (PDF) e retornam metadados brutos.
3. **Normalização**: limpeza de acentos/pontuação, lower-case, remoção de stopwords, heurísticas de autor (sobrenome dominante).
4. **Identificação**:
   - ISBN válido → consulta direta via `get_by_isbn` nos provedores.
   - Sem ISBN → busca textual (`search`) com título + autor + ano.
5. **Scoring**: aplica pesos (ISBN exacto=1.0, título≥0.92 Jaro-Winkler=0.35, autor=0.35, ano/publisher/idioma ±0.05, penalidades por conflito).
6. **Persistência**: cria/atualiza `work`, `edition`, `author`, `identifier`, `file`, `provider_hit`, popula `search` (FTS5) e salva thumbnails.
7. **Organização**: renomeia/move arquivos e agenda otimizações (`ANALYZE`, `fts5 optimize`).
8. **Revisão manual** (score 0.65–0.84) pela API para merges e correções.

## Banco de Dados
- Script completo em `db/schema.sql`.
- Principais entidades: `work`, `edition`, `author`, `work_author`, `identifier`, `file`, `provider_hit`, `series`, `series_entry`, `tag`, `book_tag`, `task`.
- Busca full-text via `search` (FTS5) cobrindo título, autores, séries, editora e tags.
- `provider_hit` armazena o payload bruto e um score para auditoria/caching (30 dias recomendado).

## Plugins de metadados
- **Open Library**: Search/Works/Editions + Covers; ratings públicos por Work.
- **Google Books**: endpoint `volumes` (busca e ISBN); thumbnails em `imageLinks` e ratings quando disponíveis.
- **BookBrainz**: dados complementares de obras/séries.
Cada plugin retorna um DTO padronizado (`title`, `authors`, `year`, `publisher`, `ids`, `cover_url`) para simplificar o reconciliador.

## API Local
- `GET /books?q=...` (FTS + filtros: `author`, `language`, `year`, `tag`).
- `GET /books/{edition_id}` (detalhes completos + arquivos físicos + hits de provedores).
- `PATCH /books/{edition_id}` (atualiza metadados: título/autores/tags/identificadores etc.).
- `DELETE /books/{edition_id}` (remove do catálogo; opcionalmente remove arquivos do disco via `delete_disk=true`).
- `POST /import/scan` (varre diretórios configurados manualmente).
- `POST /import/upload` (upload de um arquivo e ingestão imediata).
- `POST /providers/fetch` (força enriquecimento/reconsulta).
- `POST /files/attach` (associa arquivo existente a uma edição).
- `DELETE /files/{file_id}` (remove o registro de arquivo; opcionalmente remove do disco).
- `POST /social/goodreads/import` (importa CSV do Goodreads e sincroniza leitura/ratings).
- `GET /opds/**` (opcional, catálogo OPDS 1.2).
- `POST /import/scan` / `POST|DELETE /import/watch` (já disponíveis na API) para disparar ingestões e controlar o watcher.
- `POST /organize/preview` (gera manifestos de organização com caminhos sugeridos e permite revisão antes de aplicar).
- `POST /organize/apply/{id}` e `POST /organize/rollback/{id}` controlam a aplicação e reversão dos manifestos.
- `GET /organize/{id}` lista detalhes/ops de um manifesto com filtros por status para aplicação incremental.

## Roadmap sugerido
1. **Fase A (MVP)**: scanner + extração EPUB/PDF, validação ISBN, plugins Open Library/Google Books, SQLite + FTS5, UI mínima, renomeação automática.
2. **Fase B**: painel de revisão/manual merge, cache inteligente, OPDS, thumbnails locais, filas de tarefas assíncronas.
3. **Fase C**: import de CSVs (sem dependência de Goodreads), suporte a séries/tags inteligentes, internacionalização, analytics.

## Stack
- Rust (workspace em `rust/`): Axum, rusqlite (SQLite/FTS5 embutido), reqwest, notify, lopdf.
- Interface gráfica: GTK4 (`gtk4-rs`, sem libadwaita).

## Boas práticas e limites
- Copie `.env.example` para `.env` e configure `MAI_ADMIN_USERNAME` e `MAI_ADMIN_PASSWORD` antes de expor a API; os valores padrão do código servem apenas para desenvolvimento local.
- Respeitar ToS/limites de cada API (Open Library desencoraja bulk via REST, use dumps mensais ao precisar de massa).
- Não remover DRM; somente arquivos legítimos.
- Cache por ISBN/título com expiração configurável; aplicar backoff exponencial em erros 429/5xx.
- Armazenar `payload_json` para auditoria e repetir decisões determinísticas.
- Log estruturado + métricas (taxa de acerto, tempo médio de ingestão, falhas por provedor).
- Testes unitários (ISBN, normalização, scoring), testes integrados com fixtures de payload e um catálogo de exemplo end-to-end.

## Uso local rápido

### Interface gráfica

Requer GTK 4.14 ou mais novo (Fedora: `gtk4-devel`; Ubuntu: `libgtk-4-dev`).

```bash
cargo run --release --locked --manifest-path rust/Cargo.toml -p mai-desktop --bin mai-desktop
```

Em **Biblioteca → Adicionar → Importar CSV do Goodreads**, selecione o arquivo UTF-8 exportado pelo Goodreads (até 16 MiB).
Confira a prévia e escolha **Importar**. O MAI lê o arquivo localmente e converte `read` em Lido, `currently-reading` em Lendo e `to-read` em Quero ler.
Linhas sem título ou com estante desconhecida ficam de fora. Possíveis duplicatas por ID do Goodreads, ISBN ou título e autor são ignoradas, inclusive no próprio CSV.
A importação preserva o histórico local. Não importa resenhas, datas ou estantes personalizadas.

Na Biblioteca, **Ordenar por** muda a ordem dos livros nas prateleiras, na grade e nos resultados de busca.
Escolha data de cadastro, título, autor, maior nota, status, estante ou início e conclusão da leitura.
As datas são da última leitura de cada edição, das mais recentes às mais antigas. Itens sem a data escolhida ficam no fim.
Para ordenar por estante, vale a primeira em ordem alfabética. Itens sem estante ficam no fim.
Em **Filtro**, escolha também o ano de início ou conclusão, a nota mínima ou os itens sem avaliação.
A busca por título ou autor pode ser combinada com o filtro e a ordenação.

Para trazer um banco de outra versão, feche o MAI de origem e escolha **Seu acervo → Importar acervo SQLite…**.
Se já houver um acervo aberto, use **Trocar de acervo ou ajustar pastas** para voltar à seleção.
Selecione o banco local e confirme. A MAI atualiza uma cópia privada separada e mostra a quantidade de obras, edições, arquivos registrados e estantes.
O banco original fica intacto. Os ebooks permanecem nos caminhos registrados. Confira as pastas antes de abrir o novo acervo.
Se houver um diário SQLite pendente, use o aplicativo de origem para fechar o banco corretamente ou gerar uma cópia de segurança.

Na primeira vez, a tela "Seu acervo" pede para criar um acervo novo (`~/.local/share/MAI/data/mai.db`) ou escolher
um banco existente e conferir as pastas. Nada é aberto sozinho. A interface **não** migra a estrutura de um banco
por conta própria: se ele precisar de atualização, ela avisa, não altera nada e oferece **Atualizar este acervo**.
A atualização só começa depois da sua confirmação e de uma cópia de segurança gravada e conferida em
`~/.local/share/MAI/backups`. Arquivos adicionados são copiados para a pasta de importação; os originais não são
movidos. Com a interface aberta, os programas de linha de comando não abrem o mesmo acervo.

Em **Configurações**:

- **Fazer cópia de segurança** grava uma cópia conferida do acervo (arquivo novo, só da sua conta) na pasta que
  você escolher, fora da pasta do acervo.
- **Restaurar de uma cópia** cria um acervo **novo** a partir da cópia e passa a usá-lo. O acervo atual e a cópia
  não são alterados; para voltar, use **Trocar de acervo**. A mesma opção existe na tela "Seu acervo".
- **Exportar** grava um JSON com os dados do acervo, incluindo as sessões e notas por leitura (formato `mai-export/1`) ou um CSV nas colunas do
  Goodreads. No CSV, os cinco status viram as três estantes do Goodreads (Pausado e Abandonado ficam também como
  estante comum).
- **Idioma** permite escolher português ou inglês para a navegação e os controles localizados. Sem uma escolha salva, o MAI segue o idioma do sistema e usa português quando não reconhece o idioma. Algumas telas ainda têm textos apenas em português.
- **Aparência**, no cabeçalho, permite escolher separadamente o tema e as cores, a navegação e as prateleiras. Cada opção tem os estilos clássico (padrão) e moderno. O modo claro ou escuro é independente; até a primeira escolha, ele acompanha o tema do GTK. As escolhas são aplicadas na hora e mantidas ao reabrir.
- **Conexão** na barra superior mostra o estado informado pelo sistema. A rede pode estar offline, limitada ou exigir login. Se o sistema não puder determinar a conexão, aparece “Rede incerta”. O indicador não testa serviços externos nem muda as permissões de consulta.
- **Internet** liga ou desliga as consultas online. Ligadas (padrão), a importação envia o ISBN ou o título e o
  primeiro autor ao Open Library, ao Google Books e ao BookBrainz, e a busca de **Adicionar livro** envia o termo
  digitado ao Open Library e ao Google Books. A chave geral (`privacy.toml`) prevalece sobre os controles de livros, artigos, capas, importação, pesquisa automática e pesquisa manual. Desligar **Adicionar artigo** também bloqueia consultas externas e downloads de PDF por identificador via MCP. A busca de atualizações tem configuração própria. O idioma e as escolhas por finalidade ficam em `preferences.toml` na pasta de configuração do MAI.

A ficha permite editar o status atual da edição, e a biblioteca oferece filtros e estantes para os cinco estados.
O status segue o registro de leitura mais recente. Os nomes dos estados seguem o idioma escolhido.

Na **Biblioteca**, a lista **Filtro** encontra status, tipos, estantes e etiquetas pelo nome. **Grade** mostra os itens em uma só lista de capas e **Prateleiras** os agrupa. **Selecionar** abre a grade com caixas de marcação. Os itens marcados continuam na seleção ao trocar de filtro. **Marcar todos** acrescenta os resultados atuais, **Limpar** desmarca tudo e **Concluir seleção** sai desse modo.

Em **Biblioteca → Adicionar → Livro**, preencha o título e os dados que souber para cadastrar um livro físico ou emprestado.
A busca por título, autor ou ISBN em Open Library e Google Books é opcional. Escolha um resultado e confira
os dados da edição antes de salvar. **Importar ebook** continua disponível no mesmo diálogo.

O progresso por página ou porcentagem e o registro manual de sessões ficam na aba **Leitura** enquanto o status é **Lendo**. A data da sessão pode ser hoje ou um dia anterior. A página do progresso só avança se não houver uma sessão de data posterior nessa leitura. As sessões concluídas permanecem visíveis no histórico quando o livro passa a **Lido**.

Para medir o tempo, escolha **Iniciar cronômetro** em **Leitura**. Use **Pausar** e **Retomar** quando precisar. Confira a data e a página inicial, informe a página atual e escolha **Salvar sessão**. O tempo das pausas fica de fora. **Descartar sessão** fecha o cronômetro sem gravar.

Ao pausar ou abandonar, confira a página de parada na aba Geral. Se o progresso era percentual e o total de páginas é conhecido, o MAI estima a página arredondando para baixo. Ao retomar, a porcentagem original é preservada até você editar a página.

Em **Lido**, escolha **Iniciar releitura** para abrir um novo registro com progresso independente. As datas, notas e sessões anteriores permanecem no histórico. A estante exibe a última nota da obra, considerando a data de término, de início ou de criação da leitura, nessa ordem. Na migração a nota antiga é associada ao registro mais recente da edição, pois o banco antigo não informa a qual leitura ela pertencia.

Em **Desafios**, acompanhe quantos itens de cada estante foram lidos. **Ver estante** abre a lista na Biblioteca.
A fila personalizada, as metas anuais, as conquistas, o humor, a resenha por leitura e a importação de histórico em CSV continuam pendentes.

### Documentos de texto

Na ficha, **Mover para a lixeira** retira a edição da biblioteca ativa. Na biblioteca, **Organizar → Lixeira** permite restaurá-la ou confirmar a exclusão definitiva dos dados da edição no banco atual. Nenhuma das opções apaga arquivos no disco. Backups anteriores podem restaurar os dados até que você os apague.

Use **Ler na MAI** na ficha para abrir o primeiro anexo compatível. Em **Arquivo e metadados**, escolha qual anexo ler ou use **Abrir no sistema**. A opção **Ler** na busca também abre o anexo no leitor da MAI. O sumário permite buscar pela primeira linha de cada página, documento EPUB ou bloco. A posição e os marcadores ficam no banco até a remoção ou substituição do anexo. Backups anteriores permanecem.

Para PDFs, instale Poppler e `prlimit` (util-linux). Escolha **Texto** ou **Original**. O leitor mantém a escolha ao navegar ou marcar a página. A opção **OCR** usa Tesseract com os dados de português ou inglês em uma página por vez. O resultado aparece em **Texto por OCR** e não é salvo automaticamente. Copie o que precisar antes de mudar de página, criar ou remover um marcador ou fechar a aba.

Na biblioteca, abra **Buscar nos anexos** e confirme **Atualizar índice**. O texto fica no banco local e nos backups. Confira os erros e as páginas ou blocos sem texto. **Limpar índice** remove o conteúdo pesquisável do banco atual, inclusive o dos itens na lixeira. Os arquivos, as pesquisas salvas e os backups anteriores permanecem.

Digite uma palavra ou frase e pressione Enter. Abra **Filtros** para restringir por título, autor, ano, página ou bloco, tipo e estante. Em **Pesquisas salvas**, escolha um nome para guardar a consulta com seus filtros. Selecione uma pesquisa e clique em **Abrir** para repeti-la com o índice atual.

Escolha arquivos TXT e HTML em UTF-8 diretamente no seletor da biblioteca. Eles ficam fora do monitor de pastas e das consultas automáticas a catálogos. A extração local de HTML e EPUB ignora scripts, estilos e cabeçalhos. Como a MAI lê o texto do arquivo sem renderizar CSS, o índice e os trechos compartilhados podem incluir texto oculto no navegador. Confira a origem antes de indexar ou permitir acesso por agentes.

A ferramenta `mai_search_text` exige `mai-mcp --allow-text` e, com a janela aberta, o sufixo `,text` no desktop, por exemplo `MAI_MCP=read,text mai-desktop`. A autorização permite enviar ao modelo trechos de todos os formatos indexados, inclusive PDF, que podem permanecer no histórico. A leitura direta de páginas continua dependendo de `--allow-pdf`. A busca retorna até 20 unidades por vez, com até 400 caracteres por trecho. Use `offset` para avançar. Remova as opções e reinicie para revogar.

No leitor, selecione um trecho na aba **Texto** e escolha **Destacar seleção**. Escolha uma cor e um campo de análise, como método ou resultados. Abra **Fichamento** na ficha ou selecione várias obras na biblioteca para consultar os trechos e comentários em conjunto.

Em **Fichamento**, use **Relacionar** para indicar se a fonte cita, contesta, usa, melhora ou reproduz outra obra. Em **Referências e relações**, a ficha mostra vínculos recebidos e enviados no acervo. Excluir a evidência exclui também os vínculos dela.

Em **Referências e relações → Trabalhos semelhantes**, a MAI compara título, palavras-chave e resumo no próprio computador. O modelo RI-256 aprende associações do vocabulário local. Um acervo pequeno ou com fichas incompletas pode gerar poucos resultados ou coincidências. Limites de 10.000 edições ativas e 100.000 termos. Com acesso à ficha completa, o agente usa `mai_similar` a partir de uma edição ou `mai_semantic_search` a partir de um tema. Uma consulta só com termos desconhecidos retorna uma lista vazia.

Para citar, instale Pandoc com citeproc e prlimit. Execute `scripts/fetch-csl` uma vez com internet para obter os seis [estilos CSL](https://github.com/citation-style-language/styles/tree/3e7cf0b65bafe78080e78beba9050a7b7acf7d6e) em `$XDG_DATA_HOME/MAI/csl` (por padrão `~/.local/share/MAI/csl`). Em **Biblioteca → Selecionar**, marque até 50 obras na ordem desejada. Escolha **Citar**, selecione o estilo e clique em **Gerar**. Copie a citação ou a bibliografia em texto simples. URLs com parâmetros, fragmentos ou @ são omitidas nas citações. Confira a autoria na ficha. Para separar sobrenome e prenome, use “Costa, Maria”. Para exportar uma entrada pelo agente, use `mai_bibtex` com `--allow-bibliography` e `MAI_MCP=read,bibliography`. A ficha completa pode chegar ao modelo e ao histórico. Essa opção só autoriza leitura.

Para comparar fichamentos de até 50 edições, `mai_evidence_matrix` exige `--allow-annotations` e o sufixo final `,annotations` na ponte. Essa permissão inclui trechos e comentários privados, mesmo após desvincular um arquivo, e pode expô-los ao modelo e ao histórico. Exclui notas livres. Com `--allow-text --allow-annotations` e `MAI_MCP=read,text,annotations`, o agente também pode registrar destaques pelo `mai_annotate` em arquivos indexados. Com essas opções, a sessão permite gravações sem confirmação individual. A MAI confere o trecho e identifica a autoria de IA. Para revogar, remova as opções e reinicie. Backups ficam sob seu controle até você apagá-los.

### Intercâmbio de referências

Na **Biblioteca**, clique em **Adicionar → Importar referências…** e escolha CSL-JSON, RIS, BibTeX, BibLaTeX ou Zotero RDF (metadados). Confira na prévia os títulos, recusas e avisos. Ao confirmar, um conflito de DOI, ISBN, PMID ou chave impede a gravação daquela referência. Uma entrada sem identificador pode se repetir. O relatório final indica o resultado por linha.

Para exportar, use **Selecionar**, marque os itens e abra **Exportar → Outros formatos…**. Escolha um arquivo novo. A exportação simples inclui metadados como resumo e URL. Notas pessoais e anexos ficam no acervo. O atalho **Exportar .bib…** mantém o exportador anterior.

Para migrar estantes, notas privadas e PDFs, escolha **Pacote privado…** e confirme a inclusão desses dados. Ao exportar, informe um nome novo para a pasta. A MAI grava `referencias.rdf` por último. Se faltar esse arquivo, o pacote está incompleto. Ao importar, escolha o RDF e mantenha os PDFs sob `files/`. Confira os avisos sobre arquivos omitidos. Cada PDF pode ter até 50 MiB, com limite de 1 GiB no conjunto. As notas são guardadas como texto, inclusive a marcação original. A atualização do banco exige confirmação e backup.

Na ficha, abra **Visão geral → Notas privadas** para consultar, criar, editar ou excluir notas. Uma exclusão afeta apenas a nota atual. Os pacotes já exportados e os backups permanecem intactos. A origem declarada no pacote é informativa e não comprova a autoria.

Os arquivos de intercâmbio usam UTF-8, até 16 MiB e 5 mil registros. Consulte os [formatos e limites](docs/specs/intercambio.md), inclusive os tipos RIS aceitos e as restrições a macros BibTeX.

### Agentes de IA via MCP

O servidor local `mai-mcp` usa o acervo escolhido na interface. Com a janela fechada, abre o banco a cada chamada e libera a trava ao terminar. Para usar os dois ao mesmo tempo, inicie o desktop com `MAI_MCP=read,pdf,add mai-desktop`. O desktop atende no acervo aberto e mantém a trava. A ponte local confia nos processos da mesma conta Linux. Sem a variável, a ponte fica desligada.

Use `read` para consultar fichas, `read,pdf` para incluir leitura dos anexos ou `read,add` para permitir cadastro sem leitura dos anexos. PDF e cadastro precisam estar permitidos também no cliente. Depois de trocar de acervo, aguarde a abertura terminar.

Compile com `cargo build --locked --offline --manifest-path rust/Cargo.toml -p mai-app --bin mai-mcp`. No projeto MAI do T3, adicione um servidor MCP local chamado `mai`, com transporte stdio e o caminho absoluto de `rust/target/debug/mai-mcp` como comando. Sem argumentos, o agente só consulta. Para permitir cadastro, passe `--allow-add` como argumento. Reinicie a sessão do agente para carregar as ferramentas.

| Exemplo de pedido | Ferramenta |
| --- | --- |
| “Procure artigos de LeCun na MAI.” | `mai_search` com `query` |
| “Mostre a ficha da edição 42.” | `mai_get` com `edition_id` |
| “Guarde o artigo arXiv:1706.03762 na MAI.” | `mai_add_article` com `identifier` |
| “Onde entram artigos sobre redes em grafos?” | `mai_collections` com `query` |
| “Organize o que ainda está sem estante.” | `mai_collection_items` com `unfiled`, depois `mai_set_membership` |

Para o agente organizar o acervo por tema, inicie `mai-mcp --allow-organize` e, com a janela aberta, `MAI_MCP=read,organize mai-desktop`. Com cadastro, use `--allow-add --allow-organize` e `read,add,organize`. O agente cria estantes com título, descrição e assuntos, como “Aprendizado em grafos” com `GNN` e `química`, e procura por esses assuntos antes de guardar algo novo. Em `mai_add_article`, `collection_id` já coloca o artigo na estante. As mudanças valem sem confirmação a cada chamada e aparecem nas estantes do desktop, que ainda não mostra descrição nem assuntos. O agente não exclui estantes nem referências. Os textos das estantes podem ficar no histórico do modelo. Um acervo de versão anterior precisa antes de **Atualizar este acervo** no desktop. Veja [estantes temáticas](docs/specs/estantes-mcp.md).

Para autorizar notas livres de IA, habilite `--allow-notes` no servidor e, com a janela aberta, use `MAI_MCP=read,notes mai-desktop`. A ferramenta `mai_create_note` mostra o acervo, a edição e o texto em uma janela do Zenity. Confira e confirme em até um minuto. Recusar, deixar o prazo vencer ou não ter o Zenity disponível impede a gravação. A permissão permite acrescentar notas de até 4.000 bytes e mantém as notas anteriores privadas. O texto pode permanecer em backups e no histórico do modelo. Remova as opções e reinicie para revogar.

A pesquisa local devolve até 20 resultados. O cadastro guarda a referência sem PDF. Se já existir, devolve o ID sem consultar a rede. Para novas referências, a MAI envia o DOI a Crossref ou DataCite conforme a preferência de consultas online. O cliente pode compartilhar os metadados retornados com o modelo. Habilite o cadastro apenas em projetos confiáveis, pois ele vale para todas as chamadas da sessão. Veja o [contrato MCP](docs/specs/mcp.md).

#### Leitura e comparação de PDFs

Passe `--allow-pdf` para permitir leitura de anexos. Essa opção funciona com ou sem `--allow-add`. Para revogar o acesso, retire a opção e encerre as sessões antigas. A extração roda localmente com `pdftotext` (Poppler). O T3 pode enviar o texto retornado ao modelo e mantê-lo no histórico. Habilite a opção apenas para acervos que você pode compartilhar.

- “Leia as páginas 2 a 4 do PDF da edição 42.” Use `mai_read_pdf` com `edition_id=42`, `start_page=2` e `page_count=3`. O padrão é uma página, o máximo é cinco. Para continuar uma página longa, repita a página com `offset` igual a `next_offset`.
- “Compare como os artigos 42 e 57 definem aprendizagem ativa e cite as páginas.” Use `mai_search_pdf` em cada edição com `query`. A busca literal ignora diferenças de caixa e espaços, mantém os acentos e retorna o primeiro trecho por página. Use `page_count` para limitar a busca (padrão e máximo de 50). Continue em `next_page` quando houver. Leia o contexto com `mai_read_pdf` antes de comparar.

As páginas são contadas desde a primeira folha do arquivo, inclusive a capa. Com vários anexos, escolha um `file_id` da lista `pdf_file_ids` de `mai_get`. A leitura exige um PDF anexado de até 64 MiB, sem DRM e com o hash da importação. O cadastro por DOI não baixa o PDF. Páginas sem texto extraível aparecem em `pages_without_text`. Não há OCR nessa ferramenta.

#### Editar uma referência

Na ficha, abra **Arquivo e metadados → Editar referência**. Os campos estão agrupados por obra, autoria, publicação e identificadores. Se outra pessoa ou um agente salvar primeiro, copie seu rascunho e reabra a ficha para comparar as mudanças.

Para autorizar leitura ampliada e edição por agentes, use `mai-mcp --allow-edit`. Com o desktop aberto, acrescente `,edit` ao modo da ponte, por exemplo `MAI_MCP=read,edit mai-desktop`. Essa autorização permite enviar ao modelo uma ficha por chamada, inclusive resumo e URL, que podem ficar no histórico. Para revogar, remova as opções e reinicie os processos.

Use `mai_get_bibliography` com `edition_id`. Passe o mesmo ID, a `revision` recebida e somente os campos alterados em `changes` para `mai_edit_bibliography`. Um texto vazio limpa o campo opcional. Em conflito, leia de novo e confira a alteração com o usuário.

#### Vínculo e origem de um PDF

Em **Arquivo e metadados**, use **Anexar PDF** para copiar ou **Vincular PDF** ou **Vincular EPUB** para manter o original em uma das **Outras pastas com livros** do acervo. O vínculo preserva a edição, o progresso e as sessões. Para EPUB, o leitor verifica o arquivo antes de vinculá-lo e aceita até 64 MiB, sem DRM e com capítulos HTML ou XHTML. O organizador ignora originais vinculados. A ficha identifica a procedência dos novos PDFs. A atualização do catálogo exige confirmação e cria um backup. O MCP só informa as origens com permissão de leitura de PDFs.

#### Anexar pelo MCP

Inicie `mai-mcp --allow-add --allow-pdf --allow-attach`. Se a janela ficar aberta, use `MAI_MCP=read,pdf,add,attach mai-desktop`. Cada processo com essa permissão pode copiar PDFs para o acervo selecionado. O agente não pode substituir ou desvincular arquivos. A cópia do acervo não expira. Desvincular pela ficha mantém o PDF em disco.

- Para `mai_attach_pdf`, crie a pasta `$XDG_DATA_HOME/MAI/entrada-mcp` (por padrão `~/.local/share/MAI/entrada-mcp`) com modo 0700. Coloque nela apenas PDFs que o projeto pode acessar. Informe `edition_id` e `filename`, como `revisao.pdf`. A cópia permanece na entrada até você removê-la.
- Para `mai_download_pdf`, passe `edition_id` e `identifier` da mesma ficha. A MAI online consulta o arXiv pelo ID. Para autorizar o envio de DOI ao OpenAlex, inclua `api.openalex.org` em `MAI_MCP_PDF_HOSTS`. Inclua também o domínio exato de cada repositório autorizado, separado por vírgula, nas duas pontas. Esses sites recebem seu IP. O servidor informa o domínio quando o pedido exige outra autorização.
- Para buscar um DOI no Europe PMC, selecione a opção no cadastro ou envie `source="europe_pmc"` em `mai_download_pdf`. No MCP, autorize `www.ebi.ac.uk,pmc-oa-opendata.s3.amazonaws.com` nas duas pontas. O primeiro recebe o DOI. O segundo recebe o PMCID e serve o PDF aberto da versão 1, que pode não ser a mais recente. Ambos veem seu IP. Essa opção não se aplica ao arXiv.

### Linha de comando e API

Banco criado por versão anterior: rode `mai-init-db --check` antes; mudar a estrutura exige autorização e pasta de
backup (`MAI_AUTHORIZE_DB_UPGRADE`, `MAI_BACKUP_DIR`; ver `tests/equivalence/MAPA.md`). Não abra o mesmo banco com
uma versão antiga do app: ela não respeita a trava nova.

```bash
cargo build --release --locked --workspace --bins --manifest-path rust/Cargo.toml
mkdir -m 700 "$HOME/mai-teste"
export MAI_DB_PATH="$HOME/mai-teste/mai.db"      # caminho ABSOLUTO; a pasta não pode ter escrita por outros
rust/target/release/mai-init-db --create         # só este comando cria o banco
rust/target/release/mai-import <pasta-de-livros>
rust/target/release/mai-api                      # API em http://127.0.0.1:8000
```

### Estantes personalizadas

Use **Organizar → Gerenciar estantes** na Biblioteca para criar, renomear ou excluir estantes, inclusive dentro de outra estante.
Na ficha, **Escolher estantes** permite marcar várias. A opção fica em **Planejamento** para itens em **Quero ler** e em **Visão geral** para os demais. Excluir uma estante remove as subestantes e os vínculos,
enquanto as edições e os arquivos permanecem no acervo.

## OCR (PDF escaneado)

Para PDFs escaneados (sem texto selecionável), o MAI pode usar OCR para tentar extrair ISBN nas primeiras páginas:
- Ative com `MAI_PDF_OCR_ENABLED=true` (veja `.env.example`).
- Requer `tesseract` e `pdftoppm` (Poppler) instalados no sistema.

## Contribuindo

Veja `CONTRIBUTING.md` para fluxo de branches/PRs, revisão, CODEOWNERS e configuração de proteção da `main`.

Os testes precisam de `pdftotext` (pacote `poppler-utils`); o teste de tela precisa de `gtk4-broadwayd`.

## Documentação

- Arquitetura: `docs/ARCHITECTURE.md`
- Processo (issues/PRs/DoD): `docs/PROCESS.md`
- Roadmap: `docs/ROADMAP.md`
- Social sync: `docs/SOCIAL_SYNC.md`

---
Para detalhes de implementação veja `db/schema.sql` (DDL completo) e o workspace `rust/`.

- Pré-visualize a organização com `mai-organize preview --root <destino>` ou `POST /organize/preview`, aplique com `mai-organize apply <manifesto>` / `POST /organize/apply/{id}` e reverta com `mai-organize rollback <manifesto>` / `POST /organize/rollback/{id}`.
- Em **Configurações** no desktop, **Organizador de arquivos → Ver prévia** compara os caminhos atuais com os sugeridos numa pasta de organização já configurada. A prévia só consulta o acervo. A aplicação pede confirmação. Para reverter, use **Desfazer** em **Organizações feitas**.

### Capturar no navegador

Carregue a pasta [integrations/chromium](integrations/chromium) como extensão sem compactação em um perfil Chromium. Abra uma página, clique na MAI e confira as URLs e os títulos. Para uma lista, desmarque a página e marque os resultados desejados. Os seletores cobrem modelos de páginas de Scholar, ScienceDirect, Springer, IEEE, ACM, arXiv, SciELO e PubMed. Listas podem fornecer apenas título e endereço. Alterações no site podem impedir a descoberta.

Se a página publicar referências com título e DOI, você pode selecioná-las na lista. Para salvar o resumo, selecione só a página atual, confira o texto e marque **Incluir resumo na ficha**. O limite é de 12 KiB.

Para a página atual, você pode revisar uma cópia textual de até 60 KiB e escolher um PDF local autorizado de até 12 MiB. A extensão remove parâmetros e fragmentos das URLs, o que pode alterar o destino em alguns sites. Não envia o conteúdo à MAI pela rede. Salve o arquivo, abra **Biblioteca → Adicionar → Importar referências → Captura do navegador** e confira a prévia. A cópia vira uma nota privada. O arquivo `.maiweb` pode conter conteúdo privado e continua em Downloads até você excluí-lo.

### Editores e acesso móvel

- [Word, LibreOffice e Google Docs](integrations/editors/README.md) usam marcadores editáveis e a saída local de `mai-cite`.
- [Bibliotecas de grupo](docs/grupos.md) sincronizam referências, PDFs e notas entre navegadores por meio do servidor opcional `mai-sync`. A transferência com o catálogo pessoal é explícita.
