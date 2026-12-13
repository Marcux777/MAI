# A6 · Leitor interno local

Abrir pela ficha ou por um resultado da busca. Cada arquivo em uma aba do leitor do acervo atual. Usar texto selecionável de PDF, EPUB, HTML e TXT, com sumário gerado por unidade, navegação, zoom, marcadores e última unidade. Mostrar imagem da página do PDF para preservar o layout e permitir leitura de digitalizações. Não executar conteúdo ativo nem depender do índice persistente para ler.

Abrir somente descritor regular autorizado da edição, sem DRM e com hash conferido, nos limites da extração da busca. Processar fora do GTK. Recusar mudança de arquivo, hash, edição ou acervo durante o carregamento. Posição e marcadores persistem no banco local por arquivo e identidade de conteúdo, sem reaproveitamento ao substituir ou desvincular o anexo. Limpar abas ao fechar ou trocar de acervo.

Renderizar PDF por página com Poppler, dimensões limitadas e tempo máximo. OCR opcional de uma página por ação explícita com Tesseract local em português ou inglês, sem rede. Imagens temporárias em pasta privada com limpeza após a chamada. Identificar resultado de OCR e falhas de ferramenta ou idioma. Nem imagens nem texto reconhecido entram automaticamente no índice, no MCP ou nos backups. Testar navegação, retomada após reabertura, marcador, substituição, página inválida, cópia alterada e OCR com dados sintéticos.

Limites por página. Renderização de até 2000 × 2000 pixels em 12 segundos e OCR em 25 segundos. Cada processo limitado a 1 GiB de espaço virtual e 20 MiB por arquivo com prlimit. Saída de OCR acima de 256 KiB ou vazia indica falha. Em erro ou tempo excedido, descartar saídas e remover a pasta temporária. Fechar a aba descarta a resposta em curso. Revalidar o vínculo, a identidade de disco e o acervo ao navegar. Conferir SHA-256 ao abrir e a cada renderização.

Remover posição e marcadores do banco ativo ao substituir, excluir ou desvincular o arquivo. Preservar mudanças de pasta que mantêm o conteúdo. As cópias de segurança anteriores mantêm os dados até que sejam excluídas pelo usuário.
