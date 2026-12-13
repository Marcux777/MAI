# Biblioteca de grupo e acesso móvel

A MAI oferece uma biblioteca de grupo opcional para navegadores de computador e celular. Cada dispositivo recebe uma credencial própria. Para uso individual em dois dispositivos, crie duas credenciais de edição do mesmo grupo. O catálogo pessoal do desktop permanece separado. Selecione as obras que quiser compartilhar.

## Preparar uma instância local

Em Linux, compile na raiz do projeto. Use uma pasta nova em um diretório pessoal confiável. O servidor não deve ler chaves de outro serviço nem usar a pasta do catálogo SQLite.

```bash
cargo build --offline --locked --manifest-path rust/Cargo.toml -p mai-api --bin mai-sync
bin="$PWD/rust/target/debug/mai-sync"
pasta="$HOME/.local/share/mai-grupos"
"$bin" init "$pasta"
"$bin" grant "$pasta" pesquisa editor
"$bin" grant "$pasta" pesquisa reader
"$bin" serve "$pasta"
```

Cada comando `grant` mostra o identificador e uma credencial secreta. Faça isso em terminal privado sem gravação. Guarde cada credencial em um gerenciador de senhas e entregue-a apenas ao destinatário. A pessoa com a credencial tem o acesso indicado. Use `"$bin" revoke "$pasta" ID` em outro terminal, com o identificador da concessão. É possível revogar sem reiniciar. A revogação bloqueia novas requisições. Uma gravação já autorizada pode terminar. Quem já recebeu arquivos pode manter cópias.

Abra `http://127.0.0.1:47831/` na mesma máquina. Para outro aparelho, o operador precisa de uma origem HTTPS dedicada, com proxy reverso para esse endereço, preservando Host, limitando requisições a 18 MiB e sem registrar cabeçalhos de autorização ou corpos. Configure o terceiro argumento de `serve` com a origem HTTPS sem barra final, porta explícita nem subpasta. Mantenha a porta do processo em loopback. Não use o endereço de loopback do celular para acessar o computador. A MAI não provisiona DNS, certificados ou hospedagem.

## Usar e resolver conflitos

1. Entre online uma vez com a credencial. O navegador precisa de service workers, IndexedDB, Web Crypto e Web Locks. Espere a sincronização terminar antes de sair da rede. Use uma aba por credencial. É possível adicionar o site à tela inicial em navegadores compatíveis.
2. Como editor, cadastre uma referência ou importe até 50 registros CSL-JSON da MAI ou uma captura individual `.maiweb`. Confira os dados antes de confirmar. Todos os campos, texto, notas e PDF incluídos ficarão disponíveis aos participantes. Reimportar cria outra cópia. Um leitor pode pesquisar, ler e baixar os dados do grupo.
3. Pesquise por título ou DOI. Abra a obra para ler o texto. Para PDF, use **Baixar PDF** e o leitor do dispositivo. Selecione somente arquivos confiáveis e que você possa compartilhar. As notas incluem página declarada pela pessoa. Não há verificação dessa página contra o conteúdo do PDF.
4. Quando a rede voltar, o cliente tenta enviar pendências. Use **Sincronizar** depois de fechar a ficha para receber mudanças de outros participantes. Uma revisão concorrente mostra as duas versões. **Preservar ambas** cria outra referência. Descartar a versão local mantém a cópia do grupo. Uma pendência rejeitada pode ser exportada antes de ser removida.
5. **Exportar para a MAI** gera uma captura privada. No desktop, use **Importar referências → Captura do navegador**. As notas ficam separadas com a página indicada. Importar não mescla registros com o mesmo DOI.

## Limites e privacidade

Até 500 registros e 512 MiB por grupo. Cada referência tem até 64 KiB de metadados, texto de até 60 KiB, um PDF de até 12 MiB e até 500 notas de até 4 KiB cada. O pacote para o desktop admite 16 MiB no total. A primeira versão não remove remotamente referências nem substitui o PDF de uma obra compartilhada.

O servidor guarda os dados em claro em uma pasta privada. Use disco protegido e backups adequados ao material. Defina com os participantes o prazo de retenção e o responsável por correções e remoções. As cópias locais e pendências ficam cifradas no navegador. **Sair** encerra a sessão. **Apagar cópias deste dispositivo** elimina também as pendências dessa credencial no navegador. A operação não remove downloads nem dados do servidor. A credencial ainda abre uma cópia offline mesmo após revogação. O navegador pode remover dados por falta de espaço. Exporte trabalho pendente importante antes de limpar dados ou trocar de aparelho.
