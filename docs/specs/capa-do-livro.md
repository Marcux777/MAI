# Capa opcional no cadastro e na ficha

Proposta para revisão, após o cadastro sem arquivo da [PR #10](https://github.com/Marcux777/MAI/pull/10).

Uma edição pode ser salva só com o título. A capa é opcional e pode ser definida no cadastro ou na ficha de um livro que já esteja no acervo.

| Ação | Resultado esperado |
| --- | --- |
| Escolher uma imagem | A leitora vê a prévia de um PNG ou JPEG e confirma a capa. O MAI guarda uma cópia local. |
| Buscar uma capa | A leitora aciona a busca por ISBN ou, quando ele estiver em branco, pelo título e autor disponíveis. Escolhe uma opção do Open Library ou do Google Books e confirma. |
| Remover a capa | A edição volta a mostrar a capa padrão do MAI. |

A prévia deixa a leitora distinguir capas de edições diferentes. Uma consulta sem resultados ou com erro de rede mantém o formulário preenchido e permite salvar o livro. Após a confirmação e a gravação da capa, ela deve aparecer também sem internet.

O desktop já lê capas locais pelo [`mai-app/src/files.rs`](../../rust/crates/mai-app/src/files.rs). A implementação deve reaproveitar os limites atuais de 2 MiB e 4096 pixels por lado e guardar a cópia numa pasta do acervo autorizada pelo MAI. Buscar ou pré-visualizar uma alternativa preserva a capa atual até a confirmação. Se a nova imagem for recusada ou se a atualização do catálogo falhar, a capa anterior fica disponível.

A busca envia só ISBN, título e autor necessários. A edição e a instalação da imagem ficam no acervo local. A abertura da biblioteca usa os arquivos já guardados, sem buscar capas por conta própria. A busca acontece fora da thread da interface e tem limite de tempo e de tamanho de resposta.

## Critérios para revisar a implementação

- Cadastrar só com título continua funcionando offline e mostra a capa padrão.
- Escolher uma imagem válida, fechar e abrir o aplicativo preserva a capa sem o arquivo de origem.
- Confirmar uma capa online torna a imagem disponível offline. Cancelar a busca, selecionar uma imagem inválida ou ter uma falha de rede permite seguir com o cadastro.
- Trocar ou remover uma capa de uma edição existente preserva a edição, o histórico de leitura e o arquivo original escolhido.

Antes da implementação, confirmar se uma capa anterior deve ser descartada logo após a troca ou preservada para desfazer. Isso altera o tratamento das cópias na pasta do acervo.
