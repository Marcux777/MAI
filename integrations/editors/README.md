# Citações no corpo do documento

Trabalhe em uma cópia. Os conectores usam texto simples persistente. Mantenha uma versão editável com os marcadores e finalize outra cópia para enviar. Desative o controle de alterações na cópia e evite edições simultâneas. Não use tabelas, caixas de texto, cabeçalhos, notas de rodapé, campos nativos ou formatação interna nos marcadores. Os conectores não convertem campos do Zotero.

## Preparar

Configure chaves únicas na ficha, como `Costa2025`, e instale os estilos com `scripts/fetch-csl`. Use Pandoc com citeproc e prlimit. Compile com `cargo build --offline --locked --manifest-path rust/Cargo.toml -p mai-app --bin mai-cite`. Feche o desktop antes de usar o binário para liberar a trava do catálogo.

- **Writer** — crie dois módulos na sua biblioteca de macros, cole [Common.bas](Common.bas) e [Writer.bas](Writer.bas) separadamente, substituindo o texto inicial de cada módulo. Use o seletor de macros para executar os comandos.
- **Word para Windows** — em um modelo de teste habilitado para macros, crie dois módulos no editor VBA com [Common.bas](Common.bas) e [Word.bas](Word.bas). A leitura local UTF-8 exige ADODB.Stream. Mantenha as proteções de macros da organização.
- **Google Docs** — numa cópia privada, abra Extensões → Apps Script. Use [Code.gs](docs/Code.gs), [Response.html](docs/Response.html) e o manifesto [appsscript.json](docs/appsscript.json). Reabra o documento. O menu MAI solicita acesso ao documento atual e à interface. O código processa o corpo da aba ativa. Os colaboradores podem ter acesso ao código, ao resultado e ao histórico. Para revogar, remova a autorização pela conta Google. Remova também o script e as cópias que não quiser manter, conforme a política da conta. A revogação não apaga versões anteriores.

Nenhum conector exige serviço remoto da MAI. Só instale código revisado em ambiente autorizado. O teste local com Writer abriu um ODT salvo. Os testes do Docs usam objetos simulados e o Word ainda requer teste no aplicativo.

## Inserir, editar e atualizar

1. Use **MaiInsert** ou **Inserir marcador** no cursor. Digite uma chave ou grupo sem espaços. Também pode escrever diretamente `[[mai:Costa2025,Lima2022]]`. Adicione um único `[[mai:bib]]` depois das citações.
2. Use **MaiList** ou **Listar chaves**. Copie somente a lista para um arquivo UTF-8 privado `grupos.txt`, uma linha por grupo, sem BOM. Até 200 grupos e 50 obras distintas. Os comandos dos editores de desktop abrem a lista em outro documento. Volte ao manuscrito depois de salvar a lista.
3. Na raiz da MAI, em uma pasta de trabalho privada e com nomes de saída livres, execute `rust/target/debug/mai-cite ieee < grupos.txt > resposta.txt`. Pode trocar `ieee` por `abnt`, `apa`, `vancouver`, `chicago` ou `harvard`. O arquivo contém referências e pode incluir URLs privadas.
4. Confira a resposta local. Use **MaiUpdate** ou **Atualizar** no manuscrito e escolha o arquivo ou cole o conteúdo no Docs. O formato textual preserva as chaves. Para editar, substitua o marcador inteiro por outro, liste as chaves novamente e gere outra resposta. Para trocar de estilo, repita os passos 3 e 4.
5. Em uma cópia separada, use **MaiFinish** ou **Finalizar cópia** com a resposta atual. O comando remove os marcadores e expande os separadores ¶ da bibliografia. Confira o resultado antes de salvar. Uma falha do editor pode interromper a aplicação no meio. Desfaça ou restaure a cópia se isso ocorrer.

Os comandos validam as chaves e sua ordem. A origem e a atualidade da resposta ficam a cargo de quem a gerou. Escreva localizadores e prefixos fora dos marcadores. Não há formatação de locadores individuais, modo narrativo nem itálicos em texto simples.
