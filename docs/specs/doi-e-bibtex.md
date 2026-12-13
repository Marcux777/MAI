# Importar por DOI ou arXiv e exportar BibTeX (SPEC-DB, v2)

Pedido do usuário (08/12/2026): colocar um artigo na MAI a partir do DOI ou de outro identificador, com o
PDF aberto quando houver, e exportar vários itens escolhidos num arquivo `.bib`, como o Zotero, para citar
em trabalhos. Decisões dele: "Dados + PDF aberto" e "seleção com caixas".

**Nível VSDD 2**: há rede para hosts fora da lista fechada M4/PLG-3 e um dado novo vai ao OpenAlex.
Revisão independente da spec antes do código e do candidato no fim. **Profundidade F0**: testes focados,
testes de propriedade no núcleo puro (identificadores, endereços, BibTeX) e teste manual com rede. F1
dispensado, porque o fluxo é sequencial e de uma tarefa por vez, sem estado concorrente novo.

**v2 (Challenge de 08/12/2026, `reviewer` + `security-reviewer`):**
- O PDF baixado é anexado direto à edição do DOI, sem extração, sem importação comum e sem mescla. Isso
  fecha a injeção de identificadores lidos do PDF, a mescla com backup e a edição órfã.
- Resolvedor com lista branca de endereços, `no_proxy` e sem descompressão.
- Redirecionamento para outro host pede nova confirmação.
- Caminho de gravação do CSL nomeado.
- Mapeamento BibTeX com campos obrigatórios e queda para `@misc`.
- Guarda do modo offline no serviço.
- Seleção definida sobre o filtro e a busca.

## Base existente

- `catalog_entry.rs`: `lookup_doi` (Crossref e, sem resultado, DataCite) e `register_book`. Este último
  continua como está, para o cadastro manual de livro.
- `mai-providers::scholarly::candidate_csl`: monta o `Csl` do candidato a partir do payload do catálogo.
- `mai-db::csl::set_csl_tx`: grava tipo, registro e colunas, e gera a chave de citação.
  `ensure_citation_key_tx` resolve as duplicatas por sufixo.
- `mai-runtime::fs_anchored`: `create_staged` (nome `.mai-upload-*.part`, que o watcher e os scanners
  ignoram, e que a limpeza da partida apaga quando órfão), `publish` e `settle_under_lock`.

## Parte A — importar por identificador

- **DB-1 (entrada, `mai-core::ids`, puro):** `parse_work_id(&str) -> Result<WorkId, IdError>`, com
  `WorkId::Doi(String)` ou `WorkId::Arxiv { id, version: Option<u32> }`.
  - DOI: o que `normalize_doi` aceita, com ou sem `doi:`, `https://doi.org/` ou `https://dx.doi.org/`.
    Um DOI `10.48550/arxiv.<id>` vira `Arxiv`.
  - arXiv:
    - forma nova `2401.12345` (4 ou 5 dígitos depois do ponto), forma antiga `hep-th/9901001`;
    - versão opcional `vN`;
    - prefixo opcional `arXiv:`;
    - URL `https://arxiv.org/abs/<id>` ou `https://arxiv.org/pdf/<id>[.pdf]`.
    O `id` sai como `normalize_arxiv` produz (a forma antiga leva só o arquivo, sem subcategoria, como
    `math/0309136`).
  - O resto é recusado com uma mensagem que traz um exemplo de cada formato.
  - O DOI de um arXiv é `10.48550/arXiv.<id>` (DataCite).
- **DB-2 (metadados, `mai-app`):** `lookup_work(config, online, &WorkId) -> Result<WorkMatch, AppError>`.
  - Com `online` falso, recusa antes de qualquer pedido (`AppError::Offline`).
  - Consulta o Crossref e, se não achar, o DataCite pelo cliente restrito.
  - `WorkMatch` traz o `Csl` completo (`candidate_csl`) e os campos de exibição: título, autores,
    publicação, ano e tipo.
  - Distingue "nenhum catálogo conhece" (os dois responderam sem resultado) de "catálogos indisponíveis"
    (falha de rede, `partial`).
  - A tela mostra o resultado antes de gravar e não grava nada sem a ação "Adicionar".
- **DB-3 (cadastro):** `register_work(&WorkMatch) -> Result<RegisterOutcome>`. Numa transação:
  - `register_edition_tx`;
  - os identificadores `DOI` e, se a entrada foi arXiv, `ARXIV`;
  - `set_csl_tx`, que grava `item_type` igual ao tipo CSL, o registro e a chave.
  - Duplicata é qualquer edição com o mesmo `DOI` ou o mesmo `ARXIV`. Nesse caso nada é gravado,
    `RegisterOutcome::Exists(edition_id)` volta, e a tela oferece abrir esse item.
- **DB-4 (onde está o PDF aberto):** só com a caixa "Baixar o PDF aberto, se houver" marcada. Ela vem
  marcada, com o texto: "o DOI vai ao OpenAlex; o site do PDF vê seu endereço IP".
  - Entrada arXiv: `https://arxiv.org/pdf/<id>[v<n>]`, sem OpenAlex.
  - DOI: `openalex::oa_pdf_url(&PluginHttp, doi)` em `mai-providers`.
    - Faz `GET https://api.openalex.org/works/doi:<doi codificado em percent>`.
    - Só roda com o plugin OpenAlex ligado e a MAI online.
    - Escolhe o primeiro `pdf_url` de `best_oa_location` e, depois, de `locations[]`, só onde `is_oa` é
      verdadeiro e a URL passa em DB-5 (a) e (b).
    - Ignora `pdf_url` de host `doi.org`, `dx.doi.org` ou `*.openalex.org`.
    - URL com mais de 2048 bytes é recusada.
  - Esta consulta só acontece neste fluxo, por ação da pessoa. A importação de arquivos continua sem
    mandar identificadores ao OpenAlex (PLG-4 `identifiers = []`), e há teste disso. `plugins.md` ganha
    uma nota: o envio do DOI ao OpenAlex vale só neste fluxo, por ação da pessoa.
  - Sem `pdf_url`: o cadastro fica sem arquivo e a tela diz "sem PDF aberto direto".
- **DB-5 (download, `mai-providers::download`):**
  - **Tipo e uso.** O cliente é o tipo `OpenDownload`, construído só por `mai-app`. Nenhum plugin o
    recebe: `PluginHttp` não o expõe, e há teste de arquitetura que proíbe o uso em `mai-providers/src/plugins`.
  - **Confirmação.** Antes do primeiro pedido a um host diferente de `arxiv.org`, a tela pergunta
    "Baixar o PDF de <host>?". O host aparece em ASCII. Com `xn--`, aparece também o aviso "este
    endereço usa letras de outro alfabeto". Recusar mantém o cadastro sem arquivo.
  - **Regras do cliente:**
    - (a) Só `https`, porta 443, sem usuário e senha na URL.
    - (b) O host segue o formato de `mai_core::plugin::valid_host`: sem IP literal, sem `localhost`.
    - (c) Redirecionamentos.
      - Até 5 saltos, cada um com (a) e (b).
      - Salto para outro host: o download para e devolve `Redirect(host)`. A tela pergunta de novo
        ("<host1> mandou para <host2>. Baixar de <host2>?"), e só então o pedido segue para a URL nova.
      - Salto dentro do mesmo host segue direto.
      - `arxiv.org` só pode redirecionar para `arxiv.org` e `export.arxiv.org`.
    - (d) Endereços. O cliente usa um resolvedor próprio (`reqwest::dns::Resolve`), e o conector conecta
      só aos endereços que ele devolve.
      - A resolução é recusada inteira se algum endereço não for público.
      - Endereço público é:
        - IPv4 unicast global, fora de: `0/8`, `10/8`, `100.64/10`, `127/8`, `169.254/16`, `172.16/12`,
          `192.0.0/24`, `192.0.2/24`, `192.168/16`, `198.18/15`, `198.51.100/24`, `203.0.113/24`,
          `224/4`, `240/4` (inclui o broadcast);
        - IPv6 em `2000::/3`, fora de `2001:db8::/32`, `2001::/32` (Teredo) e `2002::/16` (6to4).
      - `::ffff:a.b.c.d` e `64:ff9b::/96` são julgados pelo IPv4 embutido.
      - Fora isso, nenhum proxy (`no_proxy`).
    - (e) Tempo total de 60 s. Corpo de até 50 MB, gravado em disco enquanto chega. `Content-Length`
      acima do limite é recusado antes de ler. `Accept-Encoding: identity`, sem descompressão.
    - (f) Os primeiros bytes são `%PDF-`. Se não forem: "o site entregou uma página, não um PDF". Isso
      só separa HTML de PDF e não valida o conteúdo.
    - (g) Sem cookies e sem `Referer`. User-Agent `MAI`, sem versão.
    - (h) A MAI ficar offline durante o corpo interrompe o download no próximo pedaço lido; uma conexão
      parada só cai no teto de 60 s de (e).
    - Erros mostram o tipo da falha e o host, nunca a URL.
  - **Teste.** O cliente recebe a política (portas, esquemas, resolvedor) num valor. Os testes do próprio
    crate trocam a política por `cfg(test)` para falar com o `wiremock` em `127.0.0.1`. O caminho de
    produção não tem essa troca. `mai-app` recebe o baixador por uma porta (`PdfFetcher`) e testa com
    um falso.
- **DB-6 (anexar, `mai-app::attach_pdf(edition_id, fetcher, url)`):**
  - O corpo vai para um arquivo de staging (`create_staged`, `.mai-upload-<uuid>.part`, `O_EXCL`,
    ancorado) na pasta de importação.
  - Depois de (f), recebe o nome final `<uuid>_<chave de citação ou "artigo">.pdf`. Nenhum nome vem do
    servidor.
  - Sob `op_lock`, numa transação:
    - calcula o SHA-256;
    - se já houver arquivo com esse hash, nada é gravado e a resposta nomeia a edição que o tem;
    - se não houver, insere `file(edition_id, path, ext='pdf', size_bytes, sha256)` e põe
      `format = 'pdf'` se estiver vazio.
  - O PDF não passa pelo extrator nem pelos catálogos. Os metadados vêm só de DB-3. A capa, se houver,
    vem do serviço de capas que já existe.
  - O cadastro de DB-3 é gravado antes do download e não depende dele. Falha em qualquer passo deixa o
    cadastro sem arquivo e apaga o staging (`settle_under_lock`; um staging órfão de um processo morto
    sai na limpeza da partida). A tela diz em que passo falhou.
  - A tela bloqueia um segundo "Adicionar" enquanto um fluxo está em andamento.

## Parte B — exportar BibTeX

- **DB-7 (seleção):** a Biblioteca ganha o botão "Selecionar".
  - No modo de seleção:
    - a Biblioteca mostra sempre a grade, sem prateleiras;
    - cada cartão ganha uma caixa, e clicar no cartão marca ou desmarca em vez de abrir;
    - a barra mostra o total marcado e quantos estão fora do filtro. "Marcar todos" inclui todos os resultados
      da busca e do filtro atuais e fica inativo quando todos eles já estão marcados.
    - "Limpar" desmarca tudo. "Exportar" inclui todos os marcados, inclusive os de fora do filtro. A partir de
      51 itens, a barra explica o limite de 50 no lugar de "Citar" e "Fichamento". "Sair da seleção" encerra o modo.
  - O estado da seleção (`mai-desktop-core::Selection`, conjunto de ids) sobrevive à troca de filtro e
    de busca e se apaga ao sair do modo.
  - A cada recarga do acervo, a seleção perde os ids que não existem mais.
  - Marcar e desmarcar atualiza só a caixa e a barra, sem reconstruir a página.
- **DB-8 (arquivo):** `mai-app::export_bibtex(ids, destino)`.
  - Garante as chaves de citação que faltam (DB-9). É a única escrita no banco.
  - Monta o texto (DB-9 e DB-10).
  - Grava no destino:
    - escreve primeiro num temporário com nome aleatório na pasta do destino, aberto com
      `O_EXCL | O_NOFOLLOW`; o modo é o do destino, se ele existir, ou `0644`;
    - faz `fsync` do arquivo, `rename` sobre o destino e `fsync` da pasta;
    - se o destino for um link simbólico, recusa ("o destino é um atalho; escolha o arquivo real").
  - Erro de escrita apaga o temporário e deixa o arquivo anterior intacto.
  - O diálogo de salvar sugere `referencias-mai.bib`. A tela confirma "N referências exportadas".
- **DB-9 (entradas, `mai-core::bibtex`, puro):** `entries(&[BibRef]) -> String`, em ordem de chave.
  - **`BibRef`** reúne:
    - `key`;
    - `item_type`;
    - o `csl_json` lido, se houver;
    - os campos da edição: título, autores literais, ano, editora, ISBN, DOI, ARXIV, ISSN, páginas;
    - as colunas `container_title`, `volume`, `issue`, `page` e `issued`.
    - O registro CSL tem prioridade, e os campos da edição preenchem o que falta.
  - **Chave:** a `citation_key` da edição.
    - Edição sem chave recebe uma em `mai-db::csl::ensure_key_from_edition_tx`, com base no primeiro
      autor, no ano e no título da própria edição (`citation_key_base`), o mesmo padrão já usado na MAI
      (`vaswani2017attention`).
    - A chave tem de casar com `[A-Za-z0-9:_-]+`. Chave fora disso deixa o item de fora, e a tela o
      nomeia.
  - **Tipos** (o campo indicado é obrigatório; sem ele, a entrada vira `@misc`):

    | CSL | BibTeX | Obrigatório |
    |---|---|---|
    | `article-journal`, `article-magazine`, `article-newspaper`, `article` | `@article` | `journal` |
    | qualquer um acima, sem periódico e com arXiv | `@misc` com `eprint`, `archivePrefix = {arXiv}` | — |
    | `paper-conference` | `@inproceedings` | `booktitle` |
    | `chapter` | `@incollection` | `booktitle` |
    | `book`, `classic`, `collection` | `@book` | `publisher` não é exigido |
    | `thesis` | `@phdthesis` (o CSL não separa mestrado de doutorado) | `school` (da editora) |
    | `report` | `@techreport` | `institution` (da editora) |
    | demais | `@misc` | — |

  - **Campos, quando houver:**
    - `author`: `Sobrenome, Nome` com `family`/`given`; cada parte ganha chaves só quando tem espaço,
      vírgula ou a palavra `and` (`{van der Berg}, Ana`); o nome literal vai inteiro entre chaves; os
      nomes se unem por ` and `.
    - `title`, `journal`/`booktitle`, `year`.
    - `month`: macro sem chaves, de `jan` a `dec`.
    - `volume`, `number`, `pages` (o hífen vira `--`), `publisher`, `doi`, `isbn`, `issn`.
    - `url = {https://arxiv.org/abs/<id>}` só para arXiv.
  - **Título:** palavras com maiúscula depois da primeira letra (`BERT`, `DNA`, `iPhone`) ficam entre
    chaves, para os estilos não as rebaixarem.
- **DB-10 (escape):** o valor de um campo nunca abre nem fecha uma entrada.
  - `\` vira `\textbackslash{}`. `{` vira `\textbraceleft{}` e `}` vira `\textbraceright{}`: o BibTeX
    clássico conta toda chave, mesmo depois de `\`, então `\}` fecharia o campo. `& % $ # _` levam `\`
    na frente. `~` vira `\textasciitilde{}` e `^` vira `\textasciicircum{}`.
  - Exceção: em `doi` e `url`, lidos literalmente pelos estilos, `\`, `{` e `}` são removidos e só `%`
    é escapado.
  - Caracteres de controle e os separadores e marcas de direção do Unicode (U+2028, U+2029, U+200E,
    U+200F, U+202A–U+202E, U+2066–U+2069) viram espaço.
  - O resto do não-ASCII fica em UTF-8.
  - Teste de propriedade: para quaisquer campos, o texto inteiro tem exatamente um `@` no início de
    linha por entrada, chaves balanceadas em cada entrada (contando todas, como o BibTeX), e nenhum valor
    fecha a entrada antes do fim.

## Fora do escopo

- BibLaTeX, RIS, CSL-JSON e outros formatos de exportação.
- Sincronizar com o Zotero.
- PDF fechado, acesso institucional ou por proxy.
- Unpaywall, que exige e-mail.
- Lista de hosts já aceitos.
- Exportar notas e anexos.
- Extrair texto ou metadados do PDF baixado.

## Checagens

| Req. | Checagem |
|---|---|
| DB-1 | Unitário e propriedade em `mai-core::ids`: formatos válidos, versão, URL, `10.48550/arxiv.`; inválidos recusados |
| DB-2, DB-3 | `wiremock` (Crossref e DataCite): CSL, `item_type`, identificadores e chave gravados; duplicata por DOI e por ARXIV não grava; offline não faz pedido; indisponível ≠ inexistente |
| DB-4 | `wiremock` do OpenAlex com payload real: `pdf_url` nulo, `is_oa` falso, host `doi.org` ignorado; plugin desligado não consulta; importação de arquivo não manda DOI |
| DB-5 | Unitário do classificador de endereços (cada faixa de (d), mapeado, NAT64), do validador de URL e do resolvedor falso (público + loopback → recusa); `wiremock` para limite, `Content-Length`, `%PDF-`, redirecionamento no mesmo host e em outro host; teste de arquitetura do uso de `OpenDownload` |
| DB-6 | `PdfFetcher` falso: anexa com hash; hash repetido nomeia a edição; falha não deixa staging nem linha em `file`; cadastro mantido |
| DB-7 | `mai-desktop-core`: seleção sobrevive ao filtro, "Marcar todos" usa o filtro e a busca, a poda remove ids sumidos; QA na janela real |
| DB-8 | Escrita atômica: falha não apaga o anterior; link simbólico recusado; chaves criadas |
| DB-9, DB-10 | Golden de uma entrada de cada tipo e queda para `@misc`; propriedade de DB-10; compilação real de um `.tex` com `bibtex` |
| Rede real | Manual, fora do `verify-project` offline: arXiv `1706.03762` e um DOI com PDF aberto |

Em aberto (8/12/2026), ainda sem teste automático:
- DB-4: o ramo "plugin desligado". Hoje nenhuma preferência de Dados desliga o OpenAlex (`enabled(&[])`), então
  o ramo não é alcançável pela interface.
- DB-6: falha de `publish` depois da linha gravada (a retirada da linha só tem leitura de código).
- DB-9: golden por tipo além de `@inproceedings`; os demais tipos são conferidos por trecho.
- DB-5(h): o corte offline durante o corpo tem teste de unidade (`copy_body`); a ligação ao interruptor do
  desktop só foi conferida por leitura.
