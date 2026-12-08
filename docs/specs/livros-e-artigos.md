# Livros e artigos

Pedido do usuário em 08/12/2026: separar livros e artigos na biblioteca e classificar automaticamente.
Nível 1 do VSDD (mudança local de interface e importação, sem tocar autorização, segurança ou dados
existentes); F0.

O tipo já existe: a coluna `edition.item_type` guarda o tipo CSL, e o enriquecimento por DOI ou arXiv
grava o tipo que Crossref, DataCite ou OpenAlex informam. Esta spec acrescenta o agrupamento, o filtro, o
palpite na importação e a correção manual.

## Requisitos

- **LA-1 (grupo).** Cada tipo CSL cai em um grupo: **Artigo** para `article`, `article-journal`,
  `article-magazine`, `article-newspaper` e `paper-conference`; **Livro** para `book`, `classic` e
  `collection`; **Outro** para o resto (tese, relatório, capítulo etc.). Função pura em `mai-core::csl`.
- **LA-2 (filtro).** A tela Biblioteca mostra os chips "Livros N" e "Artigos N" (e "Outros N" quando houver)
  só quando o acervo tem mais de um grupo. Escolher um chip mostra só os itens do grupo. Edição sem tipo
  conhecido conta como Livro, que é o padrão da coluna.
- **LA-3 (palpite).** Na importação de um PDF sem candidato de catálogo aceito, o MAI grava
  `item_type = 'article'` quando:
  - não há ISBN nos identificadores extraídos; e
  - há um identificador arXiv, **ou** o PDF tem no máximo 60 páginas e uma das três primeiras páginas tem
    uma linha de resumo: `Abstract`, `Resumo`, `Resumen` ou `Résumé`, sem diferenciar
    maiúsculas, sozinha ou seguida de `:`, `.`, `—`, `–` ou `-`.

  Nos outros casos, o tipo continua `book`. O palpite usa o texto que a extração já lê, sem ler o arquivo
  de novo nem consultar a rede.
- **LA-4 (precedência).** O tipo vindo do registro CSL de um catálogo (DOI/arXiv) substitui o palpite,
  como já acontece hoje. O registro mínimo gravado quando o catálogo não acha o DOI mantém o palpite.
- **LA-5 (correção manual).** Na ficha do livro, ao lado de "Tipo", um botão troca o grupo: "Marcar como
  artigo" grava `article`, e "Marcar como livro" grava `book`; um item do grupo Outro mostra os dois. A troca atualiza também o `type` do
  `csl_json`, quando existe, para a exportação CSL não divergir da coluna.

Autodesafio (08/12/2026): `Summary` saiu da lista de LA-3 porque abre resumos executivos de relatórios;
faltava o botão para o grupo Outro (resolvido em LA-5); filtro de grupo que fica vazio cai na mensagem
"Nenhum livro com esse filtro" e o chip "Tudo" continua visível.

## Fora do escopo

- Reclassificar o acervo já importado (exigiria reler os arquivos). Os itens antigos mudam pelo
  enriquecimento CSL ou pela correção manual.
- Classificador estatístico e heurística para EPUB ou MOBI (artigos quase sempre chegam em PDF).
- Impedir que um enriquecimento CSL posterior substitua uma correção manual: ele roda uma vez por edição
  com DOI e, quando acha o registro, o tipo do catálogo é o mais confiável.

## Checagens

| Requisito | Checagem |
| --- | --- |
| LA-1 | testes de unidade de `csl::kind` |
| LA-2 | testes de `mai-desktop-core` (filtro e contagem por grupo; chips ocultos com um grupo só) |
| LA-3 | testes de unidade de `csl::guess_type` (positivos e negativos: ISBN, mais de 60 páginas, "Abstract algebra", sem texto) e teste de importação em `mai-runtime` com um extrator que devolve o palpite; execução real do `mai-import` com dois PDFs gerados (com e sem resumo) |
| LA-4 | checagem estática: `set_csl_tx` grava o tipo do catálogo e `mark_csl_done_tx` só grava `csl_json` (com o tipo atual, por `csl::minimal`), sem tocar `item_type`; os dois ficaram inalterados |
| LA-5 | teste de `mai-app` para `set_item_kind` (coluna e `csl_json`) |
| todos | `./scripts/check-architecture` e `./scripts/verify-project` |
