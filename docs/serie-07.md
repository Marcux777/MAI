# Pesquisa científica na MAI · série 0.7.x

Escopo de 12/12/2026. Os dois agrupamentos abaixo orientam a entrega. Cada linha descreve como reconhecer o resultado. Uma linha planejada não indica disponibilidade. Validar em acervos de teste, preservar a operação local sem conta e separar permissões para leitura, escrita e envio externo.

A [rodada de QA do desktop](qa-desktop-07.md) reúne as capturas de antes e depois, os fluxos testados, os resultados e os commits de cada alteração.

## 0.7.1 · Acervo, pesquisa e leitura

| ID | Entrega | Critério de aceite |
| --- | --- | --- |
| A1 | Desktop e MCP simultâneos | Consultar, ler e cadastrar com a janela aberta, refletir mudanças na tela e conservar a trava do banco e o modo offline. |
| A2 | Anexos e acesso aberto | Adicionar, vincular, listar, substituir e desvincular anexos pela ficha. Oferecer anexação e download de PDFs abertos pelo MCP, ampliar fontes, indicar origem e evitar duplicatas. |
| A3 | Editor bibliográfico | Editar por tipo, título, subtítulo, autores e papéis, resumo, palavras-chave, IDs (DOI, ISBN, ISSN, PMID), periódico ou evento, volume, número, páginas, data, URL, acesso e chave. Conferir persistência e edição via MCP. |
| A4 | Intercâmbio e migração do Zotero | Importar e exportar BibTeX, BibLaTeX, RIS, CSL-JSON e Zotero RDF. Testar ida e volta, acentos, coleções, notas, anexos e relatório de perdas. |
| A5 | Busca integral e avançada | Indexar localmente PDFs, EPUB, HTML e texto em segundo plano. Buscar por página, termo e relevância, mostrar contagens e lacunas, filtrar por coleção e metadados, salvar consultas dinâmicas. Expor busca integral ao agente. |
| A6 | Leitor interno | Ler em abas com sumário, zoom, navegação, seleção, marcadores e retomada de posição. Oferecer OCR local em digitalizações. |
| A7 | Destaques e notas | Criar, editar e localizar destaques coloridos, comentários e notas com link para a página. Gerar fichamento de uma ou várias fontes e permitir consultar e registrar anotações pelo MCP. |
| A8 | Organização e recuperação | Coleções pelo agente, relacionamentos entre itens, lixeira com restauração e exclusão definitiva separada. Preservar originais vinculados. |

## 0.7.2 · Escrita, captura e colaboração

| ID | Entrega | Critério de aceite |
| --- | --- | --- |
| B1 | Fichamento e síntese | Registrar problema, objetivo, método, algoritmos, dados, métricas, resultados, limitações, lacunas e relevância. Distinguir fonte, autor da nota e IA. Comparar trabalhos e gerar matriz de evidências com página e trecho pelo agente. |
| B2 | Citações | Gerar citações e bibliografias CSL em ABNT, APA, IEEE, Vancouver, Chicago e Harvard. Exportar BibTeX pelo agente e conferir o uso em LaTeX. |
| B3 | Captura pelo navegador | Extensão para capturar página, metadados, resultados múltiplos, cópia da página e PDF permitido. Cobrir Scholar, ScienceDirect, Springer, IEEE, ACM, arXiv, SciELO e PubMed. |
| B4 | Editores | Inserir, editar e atualizar citações e bibliografia no Word, LibreOffice e Google Docs. Validar após reabrir o documento e trocar o estilo. |
| B5 | Busca semântica e grafo | Embeddings locais, trabalhos semelhantes, referências e citações recebidas. Relações tipadas (cita, contesta, usa, melhora, reproduz) com evidência, origem e navegação pelo agente. |
| B6 | Sincronização e colaboração | Sincronizar dados e arquivos opcionalmente entre dispositivos. Resolver conflitos, trabalhar offline e validar isolamento, papéis e revogação em bibliotecas de grupo. |
| B7 | Acesso móvel | Consultar, capturar, ler e anotar em dispositivos móveis, com acesso offline e reconciliação ao reconectar. |

## Fechamento

Um commit por implementação verificada. Uma PR ao concluir o conjunto. As versões são metas de planejamento até a preparação da respectiva publicação.

## O que foi verificado na implementação local

Os testes usaram acervos de exemplo. Cada grupo abaixo indica até onde foi a verificação. Os recursos que exigem permissões, programas auxiliares ou instalação de conectores continuam opcionais.

| Entrega | Evidência e limites |
| --- | --- |
| A1–A3 | Cliente MCP e desktop em execução simultânea, operações sobre PDFs e edição com controle de revisão. As fontes externas dependem da disponibilidade de uma versão aberta. Consulte as [permissões](specs/mcp.md). |
| A4 | Importação e exportação dos cinco formatos. Pacotes de teste com coleções, notas e PDFs entre acervos MAI. O [subconjunto RDF](specs/intercambio.md) ainda precisa de validação cruzada com o Zotero. |
| A5–A6 | Testes do índice, filtros, consultas salvas e [leitor](screenshots/serie-07/leitor.png). A extração e o OCR dependem dos programas locais e da qualidade do documento. |
| A7–A8 e B1 | Testes de destaques, matriz de evidências, coleções, lixeira e relações. O SDK exercitou aceite e recusa de notas com diálogo simulado. O Zenity real foi testado por expiração. |
| B2 | [Citações no desktop](screenshots/serie-07/citacoes.png) nos seis estilos e compilação de uma referência exportada com BibTeX e LaTeX. |
| B3 | [Captura](specs/captura-07.md) em Chromium com páginas sintéticas dos oito portais. Falta conferir páginas reais e variações de acesso. |
| B4 | [Conectores](../integrations/editors/README.md) com marcadores e atualização por arquivo ou texto. Writer executado com ODT reaberto, Google Docs com objetos simulados e Word por inspeção do VBA. Faltam os testes nos dois últimos aplicativos. |
| B5 | Busca por tema e por obra com RI-256 e [grafo de evidências](specs/organizacao-07.md). As sugestões dependem do vocabulário local. O grafo só conhece as relações registradas. |
| B6–B7 | [Grupos](grupos.md) em servidor local e quatro clientes Chromium, incluindo [tela móvel emulada](screenshots/serie-07/grupo.png), fila offline, conflitos e revogação. O desktop troca pacotes explicitamente. Falta testar em celular físico e entre dispositivos por HTTPS. |
