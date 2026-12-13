# QA do desktop da MAI · série 0.7.x

Em 13/12/2026, abri a MAI em Linux com acervos descartáveis. Usei as janelas reais do GTK4 em um monitor virtual privado do Broadway. Testei cliques, atalhos, seleção de texto, menus, diálogos, cancelamento e reabertura. Também conferi os arquivos gravados e consultei os bancos de teste em modo de leitura. A rodada começou em `0d93524`.

## O que mudou na tela

| Situação | Antes | Depois |
| --- | --- | --- |
| Biblioteca com 40 itens | [Os filtros ocupavam a área das capas](screenshots/serie-07/qa/filtros-antes.png) | [Um filtro pesquisável deixa as estantes à vista](screenshots/serie-07/qa/filtros-depois.png) |
| Grade com 52 itens em 900 × 700 | [Três capas por linha](screenshots/serie-07/qa/grade-antes.png) | [Cinco capas por linha, com título e autoria maiores](screenshots/serie-07/qa/grade-depois.png) |
| Troca de acervo após marcar 53 itens | [Duas obras do segundo acervo apareceram marcadas e o aviso antigo continuou visível](screenshots/serie-07/qa/troca-antes.png) | [As duas obras abriram sem marcas e sem o aviso](screenshots/serie-07/qa/troca-depois.png) |

No [fichamento](screenshots/serie-07/qa/fichamento.png), quatro botões em cada linha deram lugar a **Abrir no leitor** e ao menu **Ações**. Editar, relacionar e excluir continuam disponíveis. A [ficha](screenshots/serie-07/qa/ficha.png) distingue o resumo da edição da sinopse da obra. Os campos sem valor ficam recolhidos.

## Verificações que podem ser repetidas

| Fluxo | O que conferir num acervo de teste | Commits |
| --- | --- | --- |
| Navegação | Trocar o tema sem perder a posição. Comparar o total de leituras com a prévia de 24. Conferir os totais por estante em Desafios, inclusive uma estante vazia. | `fa61349`, `39f2754`, `71ddf3f` |
| Biblioteca | Filtrar por tipo, etiqueta ou estante longa, marcar itens, mudar o filtro e ler a contagem fora da lista. Com 51 selecionados, a exportação continua disponível e a tela explica o limite de 50 para citar e fichar. | `228638a`, `c8ea753`, `a1c86f4`, `a7afc4c` |
| Livro e estantes | Criar a primeira estante a partir da ficha e associar o livro. Renomear com Enter. Conferir dados ausentes, resumo, sinopse e palavras-chave ao reabrir. | `a522554`, `e1e73f0`, `c3300e6`, `aac2304` |
| Edição | Alterar nota, referência, comentário ou cadastro. Fechar por Esc, botão ou X. [Continuar editando](screenshots/serie-07/qa/rascunho.png) preserva o texto. Conferir erro de validação, descarte e gravação única, inclusive com duplo clique. | `85d8dd3`, `fd197f9`, `95326e2` |
| Importação | Abrir o [seletor de PDF](screenshots/serie-07/qa/seletor.png) em português. Conferir um lote com dois novos, uma duplicata e uma falha. Com consultas externas desligadas, o atalho de DOI oferece importação local. | `93a4c53`, `33b457f`, `54782ed` |
| Intercâmbio e configurações | Cancelar a prévia, confirmar uma importação e repetir para detectar a duplicata. Conferir nome e conteúdo do arquivo exportado. Testar JSON e CSV com 18 itens. | `82e6cbe`, `61c6079` |
| [Busca nos anexos](screenshots/serie-07/qa/busca.png) | Pesquisar “Maria” nos três PDFs, restringir o ano a 2016 e conferir a redução de três resultados para um. Um ano inválido remove os resultados anteriores. Salvar a consulta, reabrir e limpar o índice. | `9dc2a14` |
| [Leitor](screenshots/serie-07/qa/leitor.png) | Abrir um PDF de três páginas, alternar texto e original, trocar o zoom, marcar a segunda página e retomar a leitura. Mudar a cor de um destaque e conferir a página aberta. Executar OCR local. | `86c795c`, `c031f6a` |
| Fichamento e relações | Com 20 resultados, a lista termina na primeira página. Com 21, o último aparece na segunda. Filtrar, relacionar uma obra, visitar a ficha e voltar à mesma página do leitor. | `2250652`, `a8bbd08`, `7ad165e`, `6934fe4` |
| Citações | Gerar os seis estilos com 14 registros de teste. Conferir separadamente o texto copiado como citação e como bibliografia. Sem Pandoc, a janela explica a dependência. | `d583976` |
| Mesclagem e lixeira | Cancelar pela opção inicial. Mesclar dois itens com anexos, conferir os dois PDFs no destino e a cópia anterior. Mover para a lixeira, cancelar a exclusão e restaurar. Testar a exclusão definitiva só na base descartável. | `0ac082a`, `c8bbac5` |
| Organizador | Sem destino, o atalho abre diretamente o campo de configuração. Com um ou vários destinos, conferir prévia, cancelamento, movimentação e reversão após reabrir a MAI. | `8e6b1c2`, `3c4de41` |
| Troca de acervo | Marcar todas as obras em A, abrir B com números de edição coincidentes e voltar a A. A seleção e o aviso de importação devem desaparecer a cada troca. | `393fb98` |
| Pastas | Mover a pasta do meio de uma lista com acentos no primeiro caminho. Abrir o acervo e substituir pelo teclado só o caminho recusado. Conferir as demais pastas ao reabrir. | `31333cc` |
| [Anexos](screenshots/serie-07/qa/anexos.png) | Ler o original vinculado e a cópia de outro PDF. Abrir cada menu **Ações**. Substituir um PDF, cancelar a desvinculação e depois confirmar. Conferir o outro vínculo, os arquivos em disco e a possibilidade de voltar a vinculá-los. | `51d5d08` |
| [Avisos](screenshots/serie-07/qa/aviso.png) | Selecionar um PDF desvinculado pelo caminho errado. Copiar a mensagem com o teclado e fechá-la com Enter. Provocar um erro de pasta, corrigir o texto e fechar o aviso com o mouse. O campo deve manter a correção. | `b393320` |

## O que conferi além da tela

- **Seleção e exportação.** Marquei 53 itens em A. Antes da correção, as obras 1 e 4 de B herdavam as marcas. Repeti a troca, selecionei apenas a obra 4 em B e abri o BibTeX exportado. O arquivo continha uma única entrada, `outro4`, com o título “Outra fonte”. O teste automatizado também força uma troca com diálogos abertos. A janela de citação antiga pode continuar visível nessa troca forçada. Um clique tardio em **Gerar** fecha a janela sem usar a nova base. O seletor de exportação antigo não grava um arquivo.
- **Cópia de segurança.** Consultei o banco original, a cópia e a base restaurada pelo desktop. Cada um tinha 22 edições, três registros de PDF, uma anotação, um marcador e três arquivos no índice. A cópia do banco guarda os registros dos anexos. Os arquivos em disco precisam de cópia própria.
- **Mesclagem e organização.** A mesclagem reduziu 20 edições a 19, preservou os dois PDFs no destino e deixou uma cópia com as 20 edições. Os dois bancos passaram em `PRAGMA integrity_check`. Mandei o organizador mover quatro arquivos. Após reabrir o aplicativo e desfazer a operação, os quatro voltaram aos caminhos originais com os tamanhos esperados.
- **Anexos.** Comparei o conteúdo dos dois originais e da cópia após substituir, desvincular e recuperar os vínculos. O comando **Abrir no sistema** entregou o PDF correto ao Okular 26.08.2. Consultei o próprio leitor pelo D-Bus de teste e conferi o caminho e a página 1 de 1. A associação de PDF só valeu no ambiente descartável.

## Como repetir a troca de acervo

Na raiz do projeto, com as dependências Rust em cache, GTK4, Broadway e Poppler instalados, execute o roteiro abaixo. Ele cria os dois acervos de teste e grava as capturas na pasta indicada ao fim.

```bash
set -e
saida=$(mktemp -d)
cargo build --manifest-path rust/Cargo.toml --offline --locked \
  -p mai-desktop --features shots --bin mai-desktop-shots
G_DEBUG=fatal-warnings scripts/vsdd/with-broadway.sh "$saida" \
  rust/target/debug/mai-desktop-shots "$saida/sessoes" --sessions
printf '%s\n' "$saida/sessoes"
```

Os critérios de [seleção por acervo](specs/selecao-por-acervo.md), [edição de formulários](specs/rascunhos-de-edicao.md) e [notas privadas](specs/intercambio.md#a4e--rascunho-de-nota-privada-no-desktop) detalham as proteções. O TLC explorou respectivamente 22, 51 e 25 estados distintos dos modelos. As variantes com falha intencional produziram contraexemplos. As provas em Lean dizem respeito aos modelos. Para verificar o comportamento da aplicação, usei as janelas GTK e os dados persistidos.

## Resultado e limites

Com o código em `b393320`, executei `./scripts/check-architecture` e `./scripts/verify-project` numa cópia limpa. As regras D1 a D5 e as seis etapas do verificador passaram. A execução local não inclui o selo de calibração do daemon.

| Etapa | Resultado |
| --- | --- |
| Testes do workspace | 539 passaram, quatro ignorados conforme [declaração](../scripts/vsdd/test-exclusions.json) |
| Testes com falhas simuladas | 139 passaram, quatro ignorados conforme a mesma declaração. Há sobreposição com o workspace. |
| Janela GTK do verificador | Um teste passou |
| Extração em processo protegido | Os sete testes de `managed_protection` passaram numa execução separada com `--include-ignored`, inclusive o OCR de uma página digitalizada com Tesseract |
| Roteiros GTK | Dez modos do [executável de testes](../rust/crates/mai-desktop/src/bin/mai-desktop-shots.rs) passaram com `G_DEBUG=fatal-warnings`. O roteiro geral cobre tela estreita, temas claro e escuro, foco e progresso de leitura em português e inglês. |

Também repeti os dois erros de aviso com `G_DEBUG=fatal-criticals`. A MAI permitiu fechar a mensagem e voltar a abrir o acervo. O processo terminou com código zero, sem novo diagnóstico do GTK.

A primeira sessão acionou a identificação automática com dados fictícios. Desativei as consultas na configuração de teste. Esta rodada não valida a cobertura dos catálogos externos. Usei Pandoc e seis arquivos CSL locais para testar a geração de citações. A conferência editorial dos estilos, a troca direta com o Zotero e os testes em Word, Google Docs e celular físico ficam fora desta rodada. Os testes anteriores de integração e seus limites estão no [escopo da série](serie-07.md).
